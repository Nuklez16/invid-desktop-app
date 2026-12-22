//! Make-before-break voice rotation against the real Invid Voice Server and
//! its QUIC relay. When the roster changes, the people who stay keep talking
//! under the previous generation until the next one is granted, then switch.
//! Gaps are measured from the engine's test-build frame hook
//! (`native.test.frame`): every speech frame that authenticated, with the
//! time, and whether the previous generation's keys opened it.
//!
//! Needs what tests/e2e_server.rs needs (Node 24, the server checkout with
//! bin/invid-relay). Skips, passing, without them.
//! Run: cargo test --features testing --test e2e_rotation
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signer, SigningKey};
use invid_engine::{
    groups::Result,
    session::{self, Input, Queues},
};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};

const WAIT: Duration = Duration::from_secs(30);
/// The longest silence allowed between two frames from someone talking
/// continuously (10 ms frames). Debug builds run the post-quantum MLS steps
/// unoptimised on the voice worker (up to ~100 ms against 1-5 ms in
/// release), so they get more room. Either is far below the gap a rotation
/// without make-before-break leaves when a member is slow (`Voice::Slow`).
const MAX_GAP_MS: u64 = if cfg!(debug_assertions) { 250 } else { 100 };
/// How late a slow member answers its roster: a slow device or link.
const SLOW: Duration = Duration::from_millis(1000);
/// Gaps are timing: one scenario at a time, so four servers and a dozen
/// engines do not compete for the CPU and read as gaps.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

fn server_dir() -> PathBuf {
    std::env::var_os("INVID_VOICE_SERVER_DIR").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../invid-voice-server")
    })
}

struct Server {
    child: Child,
    io: Mutex<(ChildStdin, BufReader<ChildStdout>)>,
    next: AtomicU64,
    id: String,
    cert: CertificateDer<'static>,
    initial_key: String,
    /// The default voice channel, for a control plane whose hello lists none.
    lobby: String,
}

impl Server {
    fn start() -> Option<Self> {
        let dir = server_dir();
        if !dir.join("src/app.ts").exists() || !dir.join("bin/invid-relay").exists() {
            eprintln!("skipped: no voice server with bin/invid-relay at {}", dir.display());
            return None;
        }
        let mut child = Command::new("node")
            .arg(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/e2e/server.ts"))
            .env("INVID_VOICE_SERVER_DIR", &dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("node");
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
            cert: CertificateDer::from_pem_slice(ready["cert"].as_str().unwrap().as_bytes())
                .unwrap()
                .into_owned(),
            initial_key: ready["initialKey"].as_str().unwrap().into(),
            lobby: ready["lobby"].as_str().unwrap_or_default().into(),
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
    fn drop(&mut self) {
        // Asked to stop, the script stops what it started (with
        // INVID_VOICE_NATIVE, an invid-control process) before exiting.
        drop(self.io.lock().map(|mut io| {
            let _ = writeln!(io.0, "{}", json!({"op":"stop"}));
            io.0.flush()
        }));
        for _ in 0..50 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(40));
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

/// How a client answers a voice roster, as its WebView would.
#[derive(Clone, Copy, PartialEq)]
enum Voice {
    Honest,
    /// Answers each roster `SLOW` late, holding the whole group up.
    Slow,
    /// Never answers: no key package, so the group cannot be confirmed.
    Stall,
}

/// A speech frame this engine authenticated: who from, when, and whether
/// the previous generation's keys opened it.
#[derive(Clone, Copy, Debug)]
struct Frame {
    user: u64,
    at: u64,
    previous: bool,
}

struct Client {
    user: u64,
    device: String,
    seed: String,
    local: mpsc::Sender<Input>,
    control: mpsc::Sender<String>,
    events: mpsc::UnboundedReceiver<Value>,
    seen: Vec<Value>,
    counter: u64,
    frames: Arc<Mutex<Vec<Frame>>>,
    /// When sound started coming out of this engine's mixer (µs since the epoch).
    onsets: Arc<Mutex<Vec<u64>>>,
    /// The last native.stats counters.
    stats: Arc<Mutex<Value>>,
    _task: JoinHandle<Result<()>>,
    lobby: String,
    /// The server's optional features, from hello.
    features: Vec<String>,
}

impl Client {
    async fn connect(server: &Server, user: u64, name: &str, voice: Voice) -> Self {
        let session = server.ask(json!({"op":"session","user":{"id":user,"name":name}}));
        let device = session["deviceId"].as_str().unwrap().to_owned();
        let seed = session["seed"].as_str().unwrap().to_owned();
        let (local, local_rx) = mpsc::channel(4096);
        let (control, control_rx) = mpsc::channel(256);
        let (_text, text_rx) = mpsc::channel(256);
        let (_capture, capture_rx) = mpsc::channel(8);
        let (tx, events) = mpsc::unbounded_channel();
        let frames = Arc::new(Mutex::new(Vec::new()));
        let answer = {
            let local = local.clone();
            let (server, device, seed) = (server.id.clone(), device.clone(), seed.clone());
            move |frame: &Value| {
                if frame["event"] != "voice.roster" || voice == Voice::Stall {
                    return;
                }
                let roster = json!({"op":"local.roster","server":server,"channelId":frame["channelId"],
                    "generation":frame["generation"],"roster":frame["roster"],"device":device,"testSeed":seed});
                let local = local.clone();
                let delay = if voice == Voice::Slow { SLOW } else { Duration::ZERO };
                tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let _ = local.send(Input::Local(roster.to_string())).await;
                });
            }
        };
        let log = frames.clone();
        let onsets = Arc::new(Mutex::new(Vec::new()));
        let stats = Arc::new(Mutex::new(Value::Null));
        let (onset_log, stats_log) = (onsets.clone(), stats.clone());
        let events_tx = move |data: String| -> Result<()> {
            let frame: Value = serde_json::from_str(&data)?;
            if frame["event"] == "native.test.onset" {
                onset_log.lock().unwrap().push(frame["at"].as_u64().unwrap());
                return Ok(());
            }
            if frame["event"] == "native.stats" {
                *stats_log.lock().unwrap() = frame["counters"].clone();
            }
            if frame["event"] == "native.test.frame" {
                log.lock().unwrap().push(Frame {
                    user: frame["user"].as_u64().unwrap(),
                    at: frame["at"].as_u64().unwrap(),
                    previous: frame["previous"] == true,
                });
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
            session::connect(([127, 0, 0, 1], port).into(), "localhost", verifier, ticket.into(), queues, events_tx)
                .await
        });
        let mut client = Self {
            user,
            device,
            seed,
            local,
            control,
            events,
            seen: Vec::new(),
            counter: 0,
            frames,
            onsets,
            stats,
            _task: task,
            lobby: String::new(),
            features: Vec::new(),
        };
        let hello = client.next(|f| f["event"] == "hello").await;
        client.lobby = hello["channels"][0]["id"]
            .as_str()
            .unwrap_or(&server.lobby)
            .to_owned();
        assert!(!client.lobby.is_empty(), "no channel: {hello}");
        client.features = hello["features"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| f.as_str().map(str::to_owned))
            .collect();
        let key = SigningKey::from_bytes(&B64.decode(&client.seed).unwrap().try_into().unwrap());
        let signed = format!(
            "invid-device-proof-v2\n{}",
            serde_json::to_string(&[&client.device, hello["challenge"].as_str().unwrap()]).unwrap()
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

    async fn join(&mut self, channel: &str) {
        self.join_with(channel, json!({})).await
    }

    /// Joins with further `local.config` fields.
    async fn join_with(&mut self, channel: &str, extra: Value) {
        let joined = self.ask(json!({"op":"channel.join","channelId":channel})).await;
        assert_eq!(joined["ok"], true, "{joined}");
        let mut config = json!({"op":"local.config","channelId":channel,"muted":false,"deafened":false,
            "mayTalk":true,"held":false,"pushMuted":false,"transmit":"continuous","sensitivity":-50,
            "voiceReleaseMs":300,"pttReleaseMs":100,"noiseSuppression":false,"echoCancellation":false,
            "autoGainControl":false,"outputVolume":1.0,"userVolume":{},"mutedUsers":[],"quietShares":[],
            "quietAll":false,"inputId":"","outputId":""});
        for (key, value) in extra.as_object().into_iter().flatten() {
            config[key] = value.clone();
        }
        self.local.send(Input::Local(config.to_string())).await.unwrap();
    }

    async fn secured(&mut self) {
        self.next(|f| f["event"] == "native.secured" && f["active"] == true).await;
    }

    /// A continuous tone into the microphone, in 5 ms blocks, until aborted.
    fn speak(&self) -> JoinHandle<()> {
        let local = self.local.clone();
        tokio::spawn(async move {
            let mut clock = 0f32;
            let mut tick = tokio::time::interval(Duration::from_millis(5));
            loop {
                tick.tick().await;
                let block: [f32; 240] = std::array::from_fn(|_| {
                    clock += 1.;
                    (clock * 440. * std::f32::consts::TAU / 48000.).sin() * 0.3
                });
                if local.send(Input::TestCapture(block)).await.is_err() {
                    return;
                }
            }
        })
    }

    fn heard(&self, user: u64) -> Vec<Frame> {
        self.frames.lock().unwrap().iter().filter(|f| f.user == user).copied().collect()
    }

    /// Waits until this engine has authenticated speech from `user` since `after`.
    async fn hears_since(&self, user: u64, after: u64) {
        timeout(WAIT, async {
            while !self.heard(user).iter().any(|f| f.at > after) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("user {} never heard user {user}", self.user));
    }

    /// The longest silence in frames from `user` between `from` and `to`,
    /// counting the edges, so missing frames at either end also count.
    fn longest_gap(&self, user: u64, from: u64, to: u64) -> u64 {
        let mut times: Vec<u64> = self
            .heard(user)
            .iter()
            .map(|f| f.at)
            .filter(|&at| at >= from && at <= to)
            .collect();
        times.sort_unstable();
        let mut last = from;
        let mut gap = 0;
        for at in times.into_iter().chain([to]) {
            gap = gap.max(at - last);
            last = at;
        }
        gap
    }
}

async fn settle(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// Ana and ben in voice, both talking, hearing each other.
async fn pair(server: &Server, ben_voice: Voice) -> (Client, Client, String, [JoinHandle<()>; 2]) {
    let mut ana = Client::connect(server, 1, "ana", Voice::Honest).await;
    let mut ben = Client::connect(server, 2, "ben", ben_voice).await;
    let lobby = ana.lobby.clone();
    ana.join(&lobby).await;
    ana.secured().await;
    ben.join(&lobby).await;
    ben.secured().await;
    let speaking = [ana.speak(), ben.speak()];
    let start = now_ms();
    ana.hears_since(2, start).await;
    ben.hears_since(1, start).await;
    // Past the roster ana's own join made, so only the rotation under test is measured.
    settle(500).await;
    (ana, ben, lobby, speaking)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_slow_newcomer_joins_while_two_keep_talking_without_a_gap() {
    let _serial = SERIAL.lock().await;
    let Some(server) = Server::start() else { return };
    let (ana, ben, lobby, speaking) = pair(&server, Voice::Honest).await;
    let from = now_ms();
    let mut cal = Client::connect(&server, 3, "cal", Voice::Slow).await;
    cal.join(&lobby).await;
    cal.secured().await;
    let cal_speaks = cal.speak();
    let joined = now_ms();
    ana.hears_since(3, joined).await;
    ben.hears_since(3, joined).await;
    cal.hears_since(1, joined).await;
    cal.hears_since(2, joined).await;
    // Past the switch and the grace that follows it.
    settle(1500).await;
    let to = now_ms();
    let (a, b) = (ana.longest_gap(2, from, to), ben.longest_gap(1, from, to));
    assert!(a <= MAX_GAP_MS && b <= MAX_GAP_MS, "gaps across the rotation: ana {a} ms, ben {b} ms");
    // The previous generation carried speech during the rotation, and the
    // new one carries it after.
    assert!(ana.heard(2).iter().any(|f| f.previous && f.at >= from), "no make-before-break");
    assert!(ana.heard(2).iter().filter(|f| f.at > to - 300).all(|f| !f.previous));
    for task in speaking.into_iter().chain([cal_speaks]) {
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn someone_leaves_and_the_others_keep_talking_without_a_gap() {
    let _serial = SERIAL.lock().await;
    let Some(server) = Server::start() else { return };
    // Ben is slow, so the rotation after the leave takes a second.
    let (ana, ben, lobby, speaking) = pair(&server, Voice::Slow).await;
    let mut cal = Client::connect(&server, 3, "cal", Voice::Honest).await;
    cal.join(&lobby).await;
    cal.secured().await;
    let cal_speaks = cal.speak();
    let joined = now_ms();
    ana.hears_since(3, joined).await;
    cal.hears_since(1, joined).await;
    settle(1500).await;

    let from = now_ms();
    let left = cal.ask(json!({"op":"channel.leave"})).await;
    assert_eq!(left["ok"], true, "{left}");
    let gone = now_ms();
    settle(2500).await;
    let to = now_ms();
    let (a, b) = (ana.longest_gap(2, from, to), ben.longest_gap(1, from, to));
    assert!(a <= MAX_GAP_MS && b <= MAX_GAP_MS, "gaps after a leave: ana {a} ms, ben {b} ms");
    // The leaver hears nobody after leaving, and nobody hears the leaver.
    let after = gone + 300;
    for user in [1, 2] {
        let late: Vec<_> = cal.heard(user).into_iter().filter(|f| f.at > after).collect();
        assert!(late.is_empty(), "cal still heard user {user}: {late:?}");
    }
    assert!(ana.heard(3).iter().all(|f| f.at <= after) && ben.heard(3).iter().all(|f| f.at <= after));
    for task in speaking.into_iter().chain([cal_speaks]) {
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_muted_by_the_server_mid_rotation_is_silent_at_once() {
    let _serial = SERIAL.lock().await;
    let Some(server) = Server::start() else { return };
    let (mut ana, ben, lobby, speaking) = pair(&server, Voice::Honest).await;
    let redeemed = ana.ask(json!({"op":"key.redeem","key":server.initial_key})).await;
    assert_eq!(redeemed["ok"], true, "{redeemed}");
    // Cal's join starts a rotation; ben is muted while it is negotiated.
    // Cal is slow, so the mute certainly lands while the rotation is negotiated.
    let mut cal = Client::connect(&server, 3, "cal", Voice::Slow).await;
    cal.join(&lobby).await;
    let muted = ana.ask(json!({"op":"member.mute","userId":ben.user,"muted":true})).await;
    assert_eq!(muted["ok"], true, "{muted}");
    let at = now_ms();
    cal.secured().await;
    settle(2000).await;
    // Frames already in flight may still land just after the mute.
    let late: Vec<_> = ana.heard(2).into_iter().filter(|f| f.at > at + 150).collect();
    assert!(late.is_empty(), "ben was heard after his mute: {} frames, first {:?}", late.len(), late.first());
    assert!(cal.heard(2).is_empty(), "cal heard ben, who was muted before she joined");
    // Ben still hears ana throughout.
    let gap = ben.longest_gap(1, at, now_ms());
    assert!(gap <= MAX_GAP_MS, "ben stopped hearing ana for {gap} ms");
    for task in speaking {
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_generation_that_never_confirms_keeps_the_held_one_then_drops_it() {
    let _serial = SERIAL.lock().await;
    let Some(server) = Server::start() else { return };
    let (ana, ben, lobby, speaking) = pair(&server, Voice::Honest).await;
    // Dan joins and never sends a key package: the next generation cannot
    // be confirmed. The server retries once, then releases dan, and ana
    // and ben confirm a generation without him.
    let mut dan = Client::connect(&server, 4, "dan", Voice::Stall).await;
    let from = now_ms();
    dan.join(&lobby).await;
    // Released after the stage and its retry (8 s each).
    let moved = dan.next(|f| f["event"] == "moved").await;
    let released = now_ms();
    assert!(released - from < 20_000, "dan was held past the 20 s cap: {moved}");
    settle(2500).await;
    let to = now_ms();
    // Voice between the others never stopped while held...
    let (a, b) = (ana.longest_gap(2, from, to), ben.longest_gap(1, from, to));
    assert!(a <= MAX_GAP_MS && b <= MAX_GAP_MS, "gaps while held: ana {a} ms, ben {b} ms");
    assert!(ana.heard(2).iter().any(|f| f.previous && f.at > from + 5_000), "the held generation did not carry voice");
    // ...and the held generation's keys are gone once the next one took over:
    // nothing opens with them after the switch and its grace.
    let last_held = ana.heard(2).iter().filter(|f| f.previous).map(|f| f.at).max().unwrap();
    assert!(to - last_held > 1_500, "the held generation is still in use");
    assert!(last_held - from < 20_000 + 1_500, "held past the 20 s cap");
    for task in speaking {
        task.abort();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn moving_to_another_voice_channel_keeps_everyone_hearing_each_other() {
    let _serial = SERIAL.lock().await;
    let Some(server) = Server::start() else { return };
    let (mut ana, mut ben, _lobby, speaking) = pair(&server, Voice::Honest).await;
    let redeemed = ana.ask(json!({"op":"key.redeem","key":server.initial_key})).await;
    assert_eq!(redeemed["ok"], true, "{redeemed}");
    let created = ana.ask(json!({"op":"channel.create","name":"Gaming","kind":"voice","bitrate":96000})).await;
    assert_eq!(created["ok"], true, "{created}");
    let gaming = created["channel"]["id"].as_str().unwrap().to_owned();
    // One after the other, as people do: ana first, then ben.
    let moved = now_ms();
    ana.join(&gaming).await;
    ana.next(|f| f["event"] == "native.secured" && f["active"] == true && f["channelId"] == gaming).await;
    ben.join(&gaming).await;
    ben.next(|f| f["event"] == "native.secured" && f["active"] == true && f["channelId"] == gaming).await;
    let both = now_ms();
    ana.hears_since(2, both).await;
    ben.hears_since(1, both).await;
    // And keep hearing each other, not just a first frame.
    settle(1000).await;
    let to = now_ms();
    let (a, b) = (ana.longest_gap(2, both + 500, to), ben.longest_gap(1, both + 500, to));
    assert!(a <= MAX_GAP_MS && b <= MAX_GAP_MS, "gaps in the new channel: ana {a} ms, ben {b} ms (moved at {moved})");
    // Developer statistics come with the stats each second.
    let stats = ana.stats.lock().unwrap().clone();
    let figures = &stats["diagnostics"];
    assert_eq!(figures["frameMs"], 10, "{stats}");
    for key in ["maxAudioTickUs", "jitterTargetMs", "lateTicks", "mostBlocksPerTick", "fecLossPercent", "rttMs", "playoutQueueMs", "bitrate"] {
        assert!(figures[key].is_number(), "{key} missing: {stats}");
    }
    for task in speaking {
        task.abort();
    }
}

fn now_us() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros() as u64
}

/// Silence then a tone, `count` times, in 5 ms blocks: returns when each tone began (µs).
async fn bursts(client: &Client, count: usize) -> Vec<u64> {
    let mut starts = Vec::new();
    let mut tick = tokio::time::interval(Duration::from_millis(5));
    let mut clock = 0f32;
    for _ in 0..count {
        for block in 0..100 {
            tick.tick().await;
            let tone = block >= 60;
            if block == 60 {
                starts.push(now_us());
            }
            let samples: [f32; 240] = std::array::from_fn(|_| {
                clock += 1.;
                if tone { (clock * 440. * std::f32::consts::TAU / 48000.).sin() * 0.3 } else { 0. }
            });
            client.local.send(Input::TestCapture(samples)).await.unwrap();
        }
    }
    starts
}

/// Microphone-to-playout latency through the real server and relay, devices
/// excluded, for 0.6.1's timer behaviour on Windows' 15.6 ms clock and for
/// 0.6.2's. A measurement, not a check: run with
/// `cargo test --features testing --test e2e_rotation latency -- --ignored --nocapture`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measurement"]
async fn latency_from_microphone_to_playout() {
    let _serial = SERIAL.lock().await;
    for (label, tick_us, one_block) in [
        ("0.6.1 on Windows' 15.6 ms clock (one block a tick)", Some(15_625), true),
        ("0.6.2 on Windows' 15.6 ms clock (catch-up)", Some(15_625), false),
        ("0.6.2 with 1 ms timers (5 ms tick)", None, false),
    ] {
        // Read by each engine as it starts; tests here run one at a time.
        unsafe {
            match tick_us {
                Some(us) => std::env::set_var("INVID_TEST_TICK_US", us.to_string()),
                None => std::env::remove_var("INVID_TEST_TICK_US"),
            }
            if one_block {
                std::env::set_var("INVID_TEST_ONE_BLOCK", "1");
            } else {
                std::env::remove_var("INVID_TEST_ONE_BLOCK");
            }
        }
        let Some(server) = Server::start() else { return };
        let mut ana = Client::connect(&server, 1, "ana", Voice::Honest).await;
        let mut ben = Client::connect(&server, 2, "ben", Voice::Honest).await;
        let lobby = ana.lobby.clone();
        ana.join(&lobby).await;
        ana.secured().await;
        ben.join(&lobby).await;
        ben.secured().await;
        settle(1000).await;
        let first_frame = ben.heard(1).len();
        let started = now_ms();
        let sent = bursts(&ana, 20).await;
        settle(1000).await;
        let elapsed_ms = now_ms() - started;
        let received = ben.heard(1).len() - first_frame;
        let onsets = ben.onsets.lock().unwrap().clone();
        let mut delays: Vec<f64> = sent
            .iter()
            .filter_map(|&s| onsets.iter().find(|&&o| o >= s && o < s + 450_000).map(|&o| (o - s) as f64 / 1000.))
            .collect();
        delays.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let pick = |q: f64| delays[((delays.len() - 1) as f64 * q).round() as usize];
        let stats = ben.stats.lock().unwrap().clone();
        println!(
            "LATENCY | {label} | heard {}/{} bursts | median {:.1} ms | p95 {:.1} ms | worst {:.1} ms | frames received {} in {} ms | jitter target {} ms | concealed {}",
            delays.len(), sent.len(), pick(0.5), pick(0.95), delays[delays.len() - 1],
            received, elapsed_ms,
            stats["diagnostics"]["jitterTargetMs"], stats["diagnostics"]["concealmentRequests"],
        );
        drop((ana, ben, server));
        settle(300).await;
    }
    unsafe {
        std::env::remove_var("INVID_TEST_TICK_US");
        std::env::remove_var("INVID_TEST_ONE_BLOCK");
    }
}

/// The relay's loss rig (`INVID_TEST_LOSS`, a test build of the server)
/// and the variables this test sets, cleared again when it ends.
struct TestEnv(&'static [&'static str]);
impl TestEnv {
    /// Safety: tests in this file run one at a time (`SERIAL`).
    fn set(vars: &'static [(&'static str, &'static str)]) -> Self {
        static NAMES: [&str; 4] =
            ["INVID_TEST_LOSS", "INVID_TEST_LOSS_KINDS", "INVID_TEST_UPLINK_LOSS", "INVID_TEST_JITTER_MS"];
        for (name, value) in vars {
            unsafe { std::env::set_var(name, value) };
        }
        Self(&NAMES)
    }
}
impl Drop for TestEnv {
    fn drop(&mut self) {
        for name in self.0 {
            unsafe { std::env::remove_var(name) };
        }
    }
}

/// Voice redundancy end to end: with RED on, each voice datagram carries
/// the frame before it. It must pass the relay's per-datagram size bound
/// and rate limit for the grant, so the listener hears every frame. Where
/// the server lists `voice.red`, both clients declare it (`client.caps`)
/// and presence shows it. Where the relay runs its loss rig, the listener
/// rebuilds frames the relay dropped from the copies.
///
/// The sender is told it loses 15 % (INVID_TEST_UPLINK_LOSS): the rig drops
/// datagrams after QUIC delivered them, which no sender can measure.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn red_passes_the_relay_and_repairs_what_it_drops() {
    let _serial = SERIAL.lock().await;
    let _env = TestEnv::set(&[
        ("INVID_TEST_UPLINK_LOSS", "15"),
        ("INVID_TEST_LOSS", "15"),
        ("INVID_TEST_LOSS_KINDS", "voice"),
    ]);
    let Some(server) = Server::start() else { return };
    let mut ana = Client::connect(&server, 1, "ana", Voice::Honest).await;
    let mut ben = Client::connect(&server, 2, "ben", Voice::Honest).await;
    let lobby = ana.lobby.clone();
    let negotiated = ana.features.iter().any(|f| f == "voice.red");
    if negotiated {
        for client in [&mut ana, &mut ben] {
            let answer = client.ask(json!({"op":"client.caps","caps":["voice.red"]})).await;
            assert_eq!(answer["ok"], true, "{answer}");
        }
    } else {
        eprintln!("note: this server does not list voice.red; RED is forced on in both engines to check the relay passes it");
    }
    // Both read and may send RED, as the app configures them where everyone can.
    let red = json!({"redCaps":true,"redPeers":true});
    ana.join_with(&lobby, red.clone()).await;
    ana.secured().await;
    ben.join_with(&lobby, red).await;
    ben.secured().await;
    if negotiated {
        // Presence lists each member's capabilities.
        let presence = ben
            .next(|f| {
                f["event"] == "presence"
                    && f["members"].as_array().is_some_and(|members| {
                        members.len() >= 2
                            && members.iter().all(|m| m["caps"].as_array().is_some_and(|c| c.contains(&json!("voice.red"))))
                    })
            })
            .await;
        assert!(presence["members"].is_array());
    }
    let speaking = ana.speak();
    ben.hears_since(1, now_ms()).await;
    // RED starts with the first stats second that reports the loss.
    settle(2500).await;
    let from = now_ms();
    let before = ben.stats.lock().unwrap().clone();
    settle(5000).await;
    let to = now_ms();
    let stats = ana.stats.lock().unwrap().clone();
    let figures = &stats["diagnostics"];
    assert_eq!(figures["red"], true, "{stats}");
    let grant = figures["bitrate"].as_u64().unwrap() as u32;
    let frame_ms = figures["frameMs"].as_u64().unwrap() as u32;
    let expected = invid_engine::protection::red_bitrate(grant, frame_ms).expect("a grant with room for RED");
    assert_eq!(figures["encodeBitrate"], expected, "{stats}");
    // Every datagram is a frame of the grant or less: the relay passes them.
    let heard = ben.heard(1).iter().filter(|f| f.at >= from && f.at < to).count();
    let sent = ((to - from) / u64::from(frame_ms)) as usize;
    let share = heard as f64 / sent as f64;
    assert!(share > 0.5, "the relay dropped RED datagrams: {heard} of about {sent}");
    let listener = ben.stats.lock().unwrap().clone();
    let repaired = listener["diagnostics"]["redRecoveries"].as_u64().unwrap_or(0)
        - before["diagnostics"]["redRecoveries"].as_u64().unwrap_or(0);
    if share > 0.97 {
        eprintln!("note: the relay dropped no voice ({heard} of about {sent} frames): no loss rig, so no repair to check");
        let gap = ben.longest_gap(1, from, to);
        assert!(gap <= MAX_GAP_MS, "ben stopped hearing ana for {gap} ms");
    } else {
        // About 15 % dropped: most single drops come back from the copies.
        let dropped = sent.saturating_sub(heard) as u64;
        println!("RED e2e: heard {heard} of about {sent} frames, {dropped} dropped, {repaired} rebuilt from copies");
        assert!(repaired * 2 >= dropped, "only {repaired} of {dropped} dropped frames rebuilt: {listener}");
    }
    speaking.abort();
}
