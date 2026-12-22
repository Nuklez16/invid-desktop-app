//! Screen share under loss, against the native Invid Voice Server (its
//! debug build's loss rig) and two engines in this process: one shares a
//! synthetic screen through the real OpenH264 encoder, the other watches
//! it decoded through a recording presenter. Measures how long the picture
//! freezes after lost frames with and without keyframe requests
//! (`share.feedback`), and checks the quality ladder steps down under
//! sustained loss and back up once it stops.
//!
//! Needs Node 24, the server checkout (INVID_VOICE_SERVER_DIR, or
//! ../invid-voice-server beside this repo) with its debug invid-control
//! built (or INVID_VOICE_NATIVE naming one), and INVID_OPENH264 naming
//! Cisco's OpenH264 2.7.0. Skips, passing, without them.
//! Run: cargo test --features testing --test e2e_share -- --nocapture
#![cfg(target_os = "linux")]
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signer, SigningKey};
use invid_engine::{
    encoding::Control,
    session::{self, Input, Queues},
    share::Capture,
    video::{Encoder, Presenter, Surface},
};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};

const WAIT: Duration = Duration::from_secs(60);
/// One scenario at a time: they share the presenter and the loss knob.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn server_dir() -> PathBuf {
    std::env::var_os("INVID_VOICE_SERVER_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../invid-voice-server")
        })
}

/// The control plane: INVID_VOICE_NATIVE, else the checkout's debug build
/// (the loss rig is in debug builds only).
fn control_binary() -> Option<PathBuf> {
    std::env::var_os("INVID_VOICE_NATIVE")
        .map(PathBuf::from)
        .or_else(|| Some(server_dir().join("native/target/debug/invid-control")))
        .filter(|path| path.exists())
}

struct Server {
    child: Child,
    io: Mutex<(ChildStdin, BufReader<ChildStdout>)>,
    next: AtomicU64,
    id: String,
    lobby: String,
    cert: CertificateDer<'static>,
}

impl Server {
    /// The server with the relay's test conditions in `env`.
    fn start(env: &[(&str, &str)]) -> Option<Self> {
        let dir = server_dir();
        let control = control_binary()?;
        if !dir.join("src/app.ts").exists() {
            return None;
        }
        let mut command = Command::new("node");
        command
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/server.ts"))
            .env("INVID_VOICE_SERVER_DIR", &dir)
            .env("INVID_VOICE_NATIVE", control)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        for name in [
            "INVID_TEST_LOSS",
            "INVID_TEST_LOSS_KINDS",
            "INVID_TEST_DELAY_MS",
            "INVID_TEST_JITTER_MS",
            "INVID_TEST_RATE_KBPS",
        ] {
            command.env_remove(name);
        }
        for (name, value) in env {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("node");
        let stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).expect("server output");
        let ready: Value = serde_json::from_str(&line).expect("server ready");
        Some(Self {
            child,
            io: Mutex::new((stdin, stdout)),
            next: AtomicU64::new(1),
            id: ready["serverId"].as_str().unwrap().into(),
            lobby: ready["lobby"].as_str().unwrap().into(),
            cert: CertificateDer::from_pem_slice(ready["cert"].as_str().unwrap().as_bytes())
                .unwrap()
                .into_owned(),
        })
    }

    fn ask(&self, mut command: Value) -> Value {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        command["id"] = json!(id);
        let mut io = self.io.lock().unwrap();
        writeln!(io.0, "{command}").unwrap();
        loop {
            let mut line = String::new();
            io.1.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).expect("server reply");
            if reply["re"] == id {
                assert!(reply.get("error").is_none(), "{reply}");
                return reply;
            }
        }
    }
}

impl Drop for Server {
    /// Asks server.ts to stop, so it stops the control plane it started,
    /// rather than leave that running.
    fn drop(&mut self) {
        if let Ok(mut io) = self.io.lock() {
            let _ = writeln!(io.0, "{}", json!({"op":"stop"}));
            let _ = io.0.flush();
        }
        for _ in 0..60 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Debug)]
struct Pinned(CertificateDer<'static>);
impl ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if cert.as_ref() == self.0.as_ref() {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("certificate changed".into()))
        }
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".into()))
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// When each tile showed a picture, and whose share it is (the tile's parent).
#[derive(Default)]
struct Recorder {
    tiles: Mutex<HashMap<u64, isize>>,
    shown: Mutex<Vec<(isize, Instant)>>,
}
impl Presenter for Recorder {
    fn place(&self, id: u64, rect: Surface) {
        self.tiles.lock().unwrap().insert(id, rect.parent);
    }
    fn show(&self, id: u64, _: u32, _: u32, _: Vec<u8>) {
        if let Some(user) = self.tiles.lock().unwrap().get(&id).copied() {
            self.shown.lock().unwrap().push((user, Instant::now()));
        }
    }
    fn close(&self, id: u64) {
        self.tiles.lock().unwrap().remove(&id);
    }
}

fn recorder() -> Arc<Recorder> {
    static RECORDER: OnceLock<Arc<Recorder>> = OnceLock::new();
    RECORDER
        .get_or_init(|| {
            let recorder = Arc::new(Recorder::default());
            invid_engine::video::set_presenter(recorder.clone());
            recorder
        })
        .clone()
}

struct Client {
    user: u64,
    local: mpsc::Sender<Input>,
    control: mpsc::Sender<String>,
    capture: mpsc::Sender<Capture>,
    events: mpsc::UnboundedReceiver<Value>,
    seen: Vec<Value>,
    counter: u64,
    /// The latest native.stats counters.
    stats: Arc<Mutex<Value>>,
    _task: JoinHandle<invid_engine::groups::Result<()>>,
    lobby: String,
}

impl Client {
    async fn connect(server: &Server, user: u64, name: &str) -> Self {
        let session = server.ask(json!({"op":"session","user":{"id":user,"name":name}}));
        let device = session["deviceId"].as_str().unwrap().to_owned();
        let seed = session["seed"].as_str().unwrap().to_owned();
        let (local, local_rx) = mpsc::channel(4096);
        let (control, control_rx) = mpsc::channel(256);
        let (_text, text_rx) = mpsc::channel(256);
        let (capture, capture_rx) = mpsc::channel(8);
        let (tx, events) = mpsc::unbounded_channel();
        let answer = {
            let local = local.clone();
            let (server, device, seed) = (server.id.clone(), device.clone(), seed.clone());
            move |frame: &Value| {
                if frame["event"] != "voice.roster" {
                    return;
                }
                let roster = json!({"op":"local.roster","server":server,"channelId":frame["channelId"],
                    "generation":frame["generation"],"roster":frame["roster"],"device":device,"testSeed":seed});
                let _ = local.try_send(Input::Local(roster.to_string()));
            }
        };
        let stats = Arc::new(Mutex::new(Value::Null));
        let stats_log = stats.clone();
        let events_tx = move |data: String| -> invid_engine::groups::Result<()> {
            let frame: Value = serde_json::from_str(&data)?;
            if frame["event"] == "native.stats" {
                *stats_log.lock().unwrap() = frame["counters"].clone();
                return Ok(());
            }
            answer(&frame);
            tx.send(frame).map_err(|_| "test ended".into())
        };
        let queues = Queues {
            local: local.clone(),
            local_rx,
            capture_rx,
            control: control.clone(),
            control_rx,
            text_rx,
        };
        let verifier = Arc::new(Pinned(server.cert.clone()));
        let ticket = session["ticket"].as_str().unwrap().to_owned();
        let port = session["port"].as_u64().unwrap() as u16;
        let task = tokio::spawn(async move {
            session::connect(
                ([127, 0, 0, 1], port).into(),
                "localhost",
                verifier,
                ticket.into(),
                queues,
                events_tx,
            )
            .await
        });
        let mut client = Self {
            user,
            local,
            control,
            capture,
            events,
            seen: Vec::new(),
            counter: 0,
            stats,
            _task: task,
            lobby: String::new(),
        };
        let hello = client.next(|f| f["event"] == "hello").await;
        client.lobby = server.lobby.clone();
        let features = hello["features"].as_array().cloned().unwrap_or_default();
        assert!(
            features.iter().any(|f| f == "share.feedback"),
            "a server without share.feedback"
        );
        let key = SigningKey::from_bytes(&B64.decode(&seed).unwrap().try_into().unwrap());
        let signed = format!(
            "invid-device-proof-v2\n{}",
            serde_json::to_string(&[&device, hello["challenge"].as_str().unwrap()]).unwrap()
        );
        let proof = B64.encode(key.sign(signed.as_bytes()).to_bytes());
        let registered = client
            .ask(json!({"op":"device.register","proof":proof,"bundle":session["bundle"]}))
            .await;
        assert_eq!(registered["ok"], true, "{registered}");
        client
    }

    async fn next(&mut self, check: impl Fn(&Value) -> bool) -> Value {
        if let Some(i) = self.seen.iter().position(&check) {
            return self.seen.remove(i);
        }
        timeout(WAIT, async {
            loop {
                let frame = self.events.recv().await.expect("connection ended");
                if check(&frame) {
                    return frame;
                }
                self.seen.push(frame);
                if self.seen.len() > 2000 {
                    self.seen.drain(..1000);
                }
            }
        })
        .await
        .expect("timed out waiting for an event")
    }

    async fn ask(&mut self, mut request: Value) -> Value {
        self.counter += 1;
        let id = self.counter;
        request["id"] = json!(id);
        self.control.send(request.to_string()).await.unwrap();
        self.next(|f| f["re"] == id).await
    }

    /// Joins the lobby, telling the engine whether the server relays share
    /// feedback (as invid-core does from the hello's features).
    async fn join(&mut self, feedback: bool) {
        let channel = self.lobby.clone();
        let joined = self
            .ask(json!({"op":"channel.join","channelId":channel}))
            .await;
        assert_eq!(joined["ok"], true, "{joined}");
        let config = json!({"op":"local.config","channelId":channel,"muted":true,"deafened":false,
            "mayTalk":true,"held":false,"pushMuted":false,"transmit":"continuous","sensitivity":-50,
            "voiceReleaseMs":300,"pttReleaseMs":100,"noiseSuppression":false,"echoCancellation":false,
            "autoGainControl":false,"outputVolume":1.0,"userVolume":{},"mutedUsers":[],"quietShares":[],
            "quietAll":false,"inputId":"","outputId":"","shareFeedback":feedback,
            // Both are this app, which asks for keyframes (`share.keyframe`).
            "shareKeyframePeers":feedback});
        self.local
            .send(Input::Local(config.to_string()))
            .await
            .unwrap();
        self.next(|f| f["event"] == "native.secured" && f["active"] == true)
            .await;
    }

    fn sending(&self) -> Value {
        self.stats.lock().unwrap()["share"]["sending"].clone()
    }
}

/// A synthetic screen at 30 fps: a flat background with a moving block,
/// so delta frames are small and keyframes a few datagrams, as a mostly
/// still screen gives. Runs until dropped.
struct Screen {
    _life: Arc<AtomicBool>,
    task: JoinHandle<()>,
    control: Arc<Control>,
}
impl Drop for Screen {
    fn drop(&mut self) {
        self.task.abort();
    }
}

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

fn share(client: &Client, channel: String) -> Screen {
    let life = Arc::new(AtomicBool::new(true));
    let active = Arc::downgrade(&life);
    let control = Arc::new(Control::default());
    let tx = client.capture.clone();
    let encoder_control = control.clone();
    let encoder = Encoder::start(30, 1_500_000, control.clone(), move |frame| {
        let Ok(frame) = frame else { return false };
        let _ = tx.try_send(Capture {
            channel: channel.clone(),
            active: active.clone(),
            control: encoder_control.clone(),
            time: frame.timestamp,
            keyframe: frame.keyframe,
            video: true,
            data: frame.bytes,
        });
        !tx.is_closed()
    })
    .expect("encoder");
    let task = tokio::spawn(async move {
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(33));
        let (w, h) = (WIDTH as usize, HEIGHT as usize);
        for frame in 0u64.. {
            tick.tick().await;
            let mut sample = vec![1u8];
            sample.extend(WIDTH.to_le_bytes());
            sample.extend(HEIGHT.to_le_bytes());
            let mut luma = vec![100u8; w * h];
            let x0 = (frame as usize * 7) % (w - 64);
            let y0 = (frame as usize * 3) % (h - 64);
            for y in y0..y0 + 64 {
                for x in x0..x0 + 64 {
                    luma[y * w + x] = ((x * 3 + y * 5 + frame as usize) % 200 + 30) as u8;
                }
            }
            sample.extend(luma);
            sample.extend(std::iter::repeat_n(128u8, w * h / 2));
            encoder.push(
                Arc::new(sample),
                (start.elapsed().as_micros() * 90 / 1000) as u32,
            );
        }
    });
    Screen {
        _life: life,
        task,
        control,
    }
}

/// A detailed 1080p screen (encoding::detailed_screen: small text, a
/// photograph's grain) at `fps` and at most `bitrate`, as the 1080p
/// settings send one. Its keyframes are as large as a busy desktop's.
fn share_detailed(client: &Client, channel: String, fps: u32, bitrate: u32) -> Screen {
    let (width, height) = (1920u32, 1080u32);
    let life = Arc::new(AtomicBool::new(true));
    let active = Arc::downgrade(&life);
    let control = Arc::new(Control::default());
    let tx = client.capture.clone();
    let encoder_control = control.clone();
    let encoder = Encoder::start(fps, bitrate, control.clone(), move |frame| {
        let Ok(frame) = frame else { return false };
        let _ = tx.try_send(Capture {
            channel: channel.clone(),
            active: active.clone(),
            control: encoder_control.clone(),
            time: frame.timestamp,
            keyframe: frame.keyframe,
            video: true,
            data: frame.bytes,
        });
        !tx.is_closed()
    })
    .expect("encoder");
    // The text scrolls a line a second and a cursor blinks: four pictures.
    let pictures: Vec<Arc<Vec<u8>>> = (0..4u32)
        .map(|i| {
            let mut sample = vec![1u8];
            sample.extend(width.to_le_bytes());
            sample.extend(height.to_le_bytes());
            sample.extend(invid_engine::encoding::detailed_screen(
                width,
                height,
                i * fps / 2,
            ));
            Arc::new(sample)
        })
        .collect();
    let task = tokio::spawn(async move {
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs(1) / fps);
        for frame in 0u64..=u64::MAX {
            tick.tick().await;
            let picture = pictures[(frame / u64::from(fps / 2).max(1)) as usize % 4].clone();
            encoder.push(picture, (start.elapsed().as_micros() * 90 / 1000) as u32);
        }
    });
    Screen {
        _life: life,
        task,
        control,
    }
}

/// Picture freezes in `shown`: gaps between pictures above 100 ms, sorted.
fn freezes(shown: &[Instant]) -> Vec<u64> {
    let mut gaps: Vec<u64> = shown
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_millis() as u64)
        .filter(|ms| *ms > 100)
        .collect();
    gaps.sort_unstable();
    gaps
}

fn percentile(sorted: &[u64], p: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[(sorted.len() * p).div_ceil(100).max(1) - 1]
}

struct Measured {
    pictures: usize,
    freezes: Vec<u64>,
    keyframes_asked: u64,
}

/// Ana shares, ben watches for `seconds` under the relay's `loss` percent
/// of video datagrams, with or without `feedback`.
async fn watch_under_loss(loss: u32, feedback: bool, seconds: u64) -> Option<Measured> {
    let percent = loss.to_string();
    let server = Server::start(&[
        ("INVID_TEST_LOSS", &percent),
        ("INVID_TEST_LOSS_KINDS", "video"),
    ])?;
    let recorder = recorder();
    let mut ana = Client::connect(&server, 1, "ana").await;
    let mut ben = Client::connect(&server, 2, "ben").await;
    ana.join(feedback).await;
    ben.join(feedback).await;
    let lobby = ana.lobby.clone();
    let screen = share(&ana, lobby);
    ben.next(|f| f["event"] == "native.share" && f["active"] == true && f["user"] == ana.user)
        .await;
    let tile = Surface {
        parent: ana.user as isize,
        x: 0,
        y: 0,
        width: 640,
        height: 360,
    };
    let opened = Instant::now();
    ben.local
        .send(Input::Surface(ana.user, Some(tile)))
        .await
        .unwrap();
    let first = timeout(Duration::from_secs(15), async {
        loop {
            if let Some((_, at)) = recorder
                .shown
                .lock()
                .unwrap()
                .iter()
                .find(|(u, at)| *u == 1 && *at >= opened)
            {
                return *at;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no first picture");
    let asked_before = screen.control.keyframe_requests();
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    let end = Instant::now();
    let shown: Vec<Instant> = recorder
        .shown
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, at)| *u == 1 && *at >= first && *at <= end)
        .map(|(_, at)| *at)
        .collect();
    // The end of the window counts as a picture, so a freeze at the end shows.
    let mut timeline = shown.clone();
    timeline.push(end);
    let measured = Measured {
        pictures: shown.len(),
        freezes: freezes(&timeline),
        keyframes_asked: u64::from(
            screen
                .control
                .keyframe_requests()
                .wrapping_sub(asked_before),
        ),
    };
    println!(
        "SHARE | loss {loss}% video | feedback {feedback} | first picture {} ms after watching | {} pictures in {seconds} s | {} freezes > 100 ms: median {} ms, p90 {} ms, worst {} ms | keyframes asked of the encoder {}",
        first.duration_since(opened).as_millis(),
        measured.pictures,
        measured.freezes.len(),
        percentile(&measured.freezes, 50),
        percentile(&measured.freezes, 90),
        measured.freezes.last().copied().unwrap_or(0),
        measured.keyframes_asked,
    );
    ben.local
        .send(Input::Surface(ana.user, None))
        .await
        .unwrap();
    drop(screen);
    drop((ana, ben, server));
    tokio::time::sleep(Duration::from_millis(300)).await;
    Some(measured)
}

fn codec() -> bool {
    let Some(library) = std::env::var_os("INVID_OPENH264") else {
        eprintln!("skipped: INVID_OPENH264 names Cisco's OpenH264 2.7.0");
        return false;
    };
    invid_engine::video::set_codec_library(library.into());
    recorder();
    if control_binary().is_none() || !server_dir().join("src/app.ts").exists() {
        eprintln!(
            "skipped: no native voice server build at {}",
            server_dir().display()
        );
        return false;
    }
    true
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_frame_is_repaired_by_a_requested_keyframe() {
    let _serial = SERIAL.lock().await;
    if !codec() {
        return;
    }
    // A relay whose debug rig predates link rates (INVID_TEST_RATE_KBPS)
    // would give an unlimited link, which proves nothing here.
    let relay = std::fs::read(control_binary().unwrap()).unwrap_or_default();
    if !relay.windows(20).any(|w| w == b"INVID_TEST_RATE_KBPS") {
        eprintln!("skipped: the relay's test rig has no INVID_TEST_RATE_KBPS");
        return;
    }
    invid_engine::share::test_loss::set(0);
    let mut results = Vec::new();
    for loss in [5, 15] {
        for feedback in [false, true] {
            let measured = watch_under_loss(loss, feedback, 12).await.expect("server");
            results.push((loss, feedback, measured));
        }
    }
    for (loss, feedback, measured) in &results {
        assert!(
            measured.pictures > 0,
            "no pictures at {loss}% with feedback {feedback}"
        );
        if *feedback {
            assert!(
                measured.keyframes_asked > 0,
                "no keyframe was asked for at {loss}%"
            );
        }
    }
    let at5 = &results[1].2;
    // With requests, most freezes at 5 % end within 500 ms: those where the
    // requested IDR arrives. One that is lost too is asked for again 500 ms
    // later, so a few take up to about 800 ms.
    assert!(
        percentile(&at5.freezes, 50) <= 500,
        "freezes at 5 % with feedback: {:?}",
        at5.freezes
    );
    // Never as long as waiting for the 2 s rebuild did.
    for (without, with) in [(&results[0].2, at5), (&results[2].2, &results[3].2)] {
        let (without, with) = (
            without.freezes.last().copied().unwrap_or(0),
            with.freezes.last().copied().unwrap_or(0),
        );
        assert!(
            with < without,
            "worst freeze {with} ms with feedback, {without} ms without"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_ladder_steps_down_under_loss_and_climbs_back() {
    let _serial = SERIAL.lock().await;
    if !codec() {
        return;
    }
    // Sustained loss at the relay: viewers' reports take the share down.
    let server = Server::start(&[
        ("INVID_TEST_LOSS", "15"),
        ("INVID_TEST_LOSS_KINDS", "video"),
    ])
    .expect("server");
    let mut ana = Client::connect(&server, 1, "ana").await;
    let mut ben = Client::connect(&server, 2, "ben").await;
    ana.join(true).await;
    ben.join(true).await;
    let screen = share(&ana, ana.lobby.clone());
    ben.next(|f| f["event"] == "native.share" && f["active"] == true)
        .await;
    let tile = Surface {
        parent: 1,
        x: 0,
        y: 0,
        width: 640,
        height: 360,
    };
    ben.local
        .send(Input::Surface(ana.user, Some(tile)))
        .await
        .unwrap();
    let started = Instant::now();
    let mut levels = Vec::new();
    while started.elapsed() < Duration::from_secs(8) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        levels.push(ana.sending()["level"].as_u64().unwrap_or(0));
    }
    let sending = ana.sending();
    println!("LADDER | relay 15% video loss | level each second {levels:?} | now {sending}");
    assert!(
        sending["level"].as_u64().unwrap() >= 3,
        "{levels:?} {sending}"
    );
    assert_eq!(sending["reason"], "viewers", "{sending}");
    assert!(sending["kbps"].as_u64().unwrap() < sending["capKbps"].as_u64().unwrap());
    assert_eq!(
        screen.control.targets().percent as u64 * sending["capKbps"].as_u64().unwrap() / 100,
        sending["kbps"].as_u64().unwrap()
    );
    drop(screen);
    drop((ana, ben, server));
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Loss that starts and stops while the share runs (dropped on arrival
    // at the viewer, by the engine's test knob).
    let server = Server::start(&[]).expect("server");
    let mut ana = Client::connect(&server, 1, "ana").await;
    let mut ben = Client::connect(&server, 2, "ben").await;
    ana.join(true).await;
    ben.join(true).await;
    let screen = share(&ana, ana.lobby.clone());
    ben.next(|f| f["event"] == "native.share" && f["active"] == true)
        .await;
    ben.local
        .send(Input::Surface(ana.user, Some(tile)))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        ana.sending()["level"],
        0,
        "a clean link stays at the setting"
    );
    invid_engine::share::test_loss::set(15);
    let mut down = Vec::new();
    let lossy = Instant::now();
    while lossy.elapsed() < Duration::from_secs(6) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        down.push(ana.sending()["level"].as_u64().unwrap_or(0));
    }
    invid_engine::share::test_loss::set(0);
    let lowest = *down.last().unwrap();
    let mut up = Vec::new();
    let clean = Instant::now();
    while clean.elapsed() < Duration::from_secs(22) {
        tokio::time::sleep(Duration::from_secs(1)).await;
        up.push(ana.sending()["level"].as_u64().unwrap_or(0));
    }
    println!("LADDER | 15% loss at the viewer for 6 s, then none | down {down:?} | up {up:?}");
    assert!(lowest >= 3, "did not step down: {down:?}");
    // The viewer's report (each second), the server's `share.reports` (each
    // second) and the sharer's ladder (each second) are not in step: the
    // first step down comes within 4 s of the loss starting.
    assert!(
        down.iter().take(4).any(|l| *l > 0),
        "slow to step down: {down:?}"
    );
    // One rung per 5 clean seconds: four rungs back in 22 s.
    let last = *up.last().unwrap();
    assert!(last + 3 <= lowest, "did not climb back: {up:?}");
    assert!(
        up.windows(2).all(|w| w[1] <= w[0]),
        "climbing went down again: {up:?}"
    );
    drop(screen);
    drop((ana, ben, server));
}

/// What a viewer saw of a detailed share over a slow link.
struct FirstPicture {
    /// After opening the tile, if one came.
    first_ms: Option<u64>,
    pictures: usize,
}

/// Ana shares a detailed 1080p screen at 30 fps and 4 Mbps (the 1080p30
/// setting); ben watches through a relay that gives him a `kbps` link
/// 20 ms away, as an old viewer (150 ms to put a frame's datagrams
/// together) or not, with or without keyframe requests.
async fn detailed_over_a_slow_link(
    kbps: u32,
    feedback: bool,
    old_viewer: bool,
    seconds: u64,
) -> FirstPicture {
    let rate = kbps.to_string();
    let server = Server::start(&[
        ("INVID_TEST_RATE_KBPS", &rate),
        ("INVID_TEST_DELAY_MS", "20"),
    ])
    .expect("server");
    invid_engine::media::test_window::old_viewer(old_viewer);
    let recorder = recorder();
    let mut ana = Client::connect(&server, 1, "ana").await;
    let mut ben = Client::connect(&server, 2, "ben").await;
    ana.join(feedback).await;
    ben.join(feedback).await;
    let screen = share_detailed(&ana, ana.lobby.clone(), 30, 4_000_000);
    ben.next(|f| f["event"] == "native.share" && f["active"] == true && f["user"] == ana.user)
        .await;
    // Not just as the share starts with a keyframe: one has to come for
    // this viewer (asked for, or the next of the 2 s cadence).
    tokio::time::sleep(Duration::from_millis(1300)).await;
    let tile = Surface {
        parent: ana.user as isize,
        x: 0,
        y: 0,
        width: 960,
        height: 540,
    };
    let opened = Instant::now();
    ben.local
        .send(Input::Surface(ana.user, Some(tile)))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(seconds)).await;
    let shown: Vec<Instant> = recorder
        .shown
        .lock()
        .unwrap()
        .iter()
        .filter(|(u, at)| *u == 1 && *at >= opened)
        .map(|(_, at)| *at)
        .collect();
    let seen = FirstPicture {
        first_ms: shown
            .first()
            .map(|at| at.duration_since(opened).as_millis() as u64),
        pictures: shown.len(),
    };
    let sending = ana.sending();
    let watching = ben.stats.lock().unwrap()["share"]["watching"].clone();
    println!(
        "DETAILED | 1080p30 4 Mbps | link {kbps} kbps + 20 ms | feedback {feedback} | old viewer {old_viewer} | first picture {} | {} pictures in {seconds} s | sending {sending} | watching {watching}",
        seen.first_ms
            .map_or("never".into(), |ms| format!("{ms} ms")),
        seen.pictures,
    );
    ben.local
        .send(Input::Surface(ana.user, None))
        .await
        .unwrap();
    drop(screen);
    drop((ana, ben, server));
    invid_engine::media::test_window::old_viewer(false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detailed_screen_shows_within_a_second_over_a_slow_link() {
    let _serial = SERIAL.lock().await;
    if !codec() {
        return;
    }
    invid_engine::share::test_loss::set(0);
    let mut results = Vec::new();
    for (feedback, old_viewer) in [(false, false), (true, false), (false, true), (true, true)] {
        let seen = detailed_over_a_slow_link(12_000, feedback, old_viewer, 6).await;
        results.push((feedback, old_viewer, seen));
    }
    for (feedback, old_viewer, seen) in &results {
        // The first keyframe is asked for (or comes with the 2 s cadence)
        // once the tile opens: within about a second, and pictures after.
        let first = seen.first_ms.unwrap_or(u64::MAX);
        let limit = if *feedback { 1000 } else { 2600 };
        assert!(
            first <= limit,
            "first picture after {first} ms (feedback {feedback}, old viewer {old_viewer})"
        );
        assert!(
            seen.pictures >= 30,
            "{} pictures (feedback {feedback}, old viewer {old_viewer})",
            seen.pictures
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_sharers_own_preview_shows_when_opened_mid_share() {
    let _serial = SERIAL.lock().await;
    if !codec() {
        return;
    }
    invid_engine::share::test_loss::set(0);
    let server = Server::start(&[]).expect("server");
    let recorder = recorder();
    let mut ana = Client::connect(&server, 1, "ana").await;
    let mut ben = Client::connect(&server, 2, "ben").await;
    // Keyframes only when asked for (every 10 s otherwise).
    ana.join(true).await;
    ben.join(true).await;
    let screen = share(&ana, ana.lobby.clone());
    ben.next(|f| f["event"] == "native.share" && f["active"] == true)
        .await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    // The share popover opens: the engine's preview (user 0), its tile
    // named for ana as the core names it.
    let tile = Surface {
        parent: 1,
        x: 0,
        y: 0,
        width: 320,
        height: 180,
    };
    let opened = Instant::now();
    ana.local.send(Input::Surface(0, Some(tile))).await.unwrap();
    let first = timeout(Duration::from_secs(5), async {
        loop {
            if let Some((_, at)) = recorder
                .shown
                .lock()
                .unwrap()
                .iter()
                .find(|(u, at)| *u == 1 && *at >= opened)
            {
                return *at;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no preview picture");
    let ms = first.duration_since(opened).as_millis();
    println!(
        "PREVIEW | opened 1.5 s into a share with keyframes on request | first picture {ms} ms"
    );
    assert!(ms < 1000, "{ms} ms");
    ana.local.send(Input::Surface(0, None)).await.unwrap();
    drop(screen);
    drop((ana, ben, server));
    tokio::time::sleep(Duration::from_millis(300)).await;
}
