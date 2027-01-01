//! Stdio adapter for the Playwright preview. The only target is the loopback
//! server selected by the test runner. Its certificate is pinned before launch.
use invid_engine::{
    groups::Result,
    identity,
    session::{self, Input, Queues},
    text::Groups,
};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject},
};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Read},
    sync::Arc,
    time::Duration,
};
use tokio::sync::mpsc;
include!("../tests/e2e/pinned.rs");

#[cfg(target_os = "linux")]
#[path = "preview/video.rs"]
mod video;

struct Peer {
    capture: mpsc::Sender<invid_engine::share::Capture>,
    sharing: Option<tokio::task::JoinHandle<()>>,
    port: u16,
    cert: CertificateDer<'static>,
    local: mpsc::Sender<Input>,
    control: mpsc::Sender<String>,
    text: mpsc::Sender<String>,
    groups: Groups,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Peer {
    fn handle(&mut self, method: &str, mut args: Value) -> Result<Value> {
        if method == "voice_identity" {
            return identity::handle(args["request"].take());
        }
        if args["port"] != self.port {
            return Err("invalid test port".into());
        }
        match method {
            #[cfg(target_os = "linux")]
            "capture_start" => {
                let channel = args["channelId"].as_str().ok_or("channel")?.to_owned();
                let task = video::start(channel, self.capture.clone())?;
                if let Some(old) = self.sharing.replace(task) {
                    old.abort();
                }
                return Ok(json!({"url":"preview:screen","kind":"screen","audio":false}));
            }
            #[cfg(target_os = "linux")]
            "voice_video_codec" if invid_engine::video::codec_ready() => {}
            "voice_tunnel_close" => {
                if let Some(old) = self.sharing.take() {
                    old.abort();
                }
                if let Some(old) = self.task.take() {
                    old.abort();
                }
                self.groups = Groups::new(identity::Protection::System);
            }
            "capture_stop" => {
                if let Some(old) = self.sharing.take() {
                    old.abort();
                }
            }
            #[cfg(target_os = "linux")]
            "voice_native_surface" => {
                let user = args["user"].as_u64().ok_or("user")?;
                self.local
                    .try_send(Input::Surface(user, video::surface(&args)?))
                    .map_err(|_| "surface queue")?;
            }
            "voice_native_open" => {
                let ticket = args["ticket"].as_str().ok_or("ticket")?.to_owned();
                let channel = args["channel"].as_u64().ok_or("channel")?;
                if let Some(task) = self.task.take() {
                    task.abort();
                }
                self.groups = Groups::new(identity::Protection::System);
                let (local, local_rx) = mpsc::channel(1024);
                let (control, control_rx) = mpsc::channel(256);
                let (text, text_rx) = mpsc::channel(256);
                let (capture, capture_rx) = mpsc::channel(8);
                self.capture = capture;
                self.local = local.clone();
                self.control = control.clone();
                self.text = text;
                let queues = Queues {
                    local: local.clone(),
                    local_rx,
                    control,
                    control_rx,
                    text_rx,
                    capture_rx,
                };
                let verifier = Arc::new(Pinned(self.cert.clone()));
                let addr = ([127, 0, 0, 1], self.port).into();
                self.task = Some(tokio::spawn(async move {
                    let signal = async {
                        let mut timer = tokio::time::interval(Duration::from_millis(5));
                        // Unrelated senders should not sound like a copy of the
                        // playback reference to the native echo canceller.
                        let hz = std::env::var("INVID_TEST_TONE_HZ")
                            .ok()
                            .and_then(|s| s.parse::<u16>().ok())
                            .filter(|hz| (300..=1400).contains(hz))
                            .unwrap_or(440) as f32;
                        let mut t = 0usize;
                        loop {
                            timer.tick().await;
                            let block = std::array::from_fn(|_| {
                                // The one-second stats tick must sample both speech and silence.
                                t = (t + 1) % 36000;
                                if t < 16800 {
                                    (t as f32 * std::f32::consts::TAU * hz / 48000.).sin() * 0.3
                                } else {
                                    0.
                                }
                            });
                            if local.send(Input::TestCapture(block)).await.is_err() {
                                break;
                            }
                        }
                    };
                    let connection = session::connect(
                        addr,
                        "localhost",
                        verifier,
                        ticket.into(),
                        queues,
                        move |data| {
                            println!("{}", json!({"channel":channel,"message":data}));
                            Ok(())
                        },
                    );
                    tokio::select! {_ = connection=>{}, _ = signal=>{}}
                    println!("{}", json!({"channel":channel,"message":null}));
                }));
            }
            "voice_native_send" => {
                let record = args["record"].as_str().ok_or("record")?.to_owned();
                if args["local"] == true {
                    self.local
                        .try_send(Input::Local(record))
                        .map_err(|_| "local queue")?;
                } else if args["text"] == true {
                    self.text.try_send(record)?;
                } else {
                    self.control.try_send(record)?;
                }
            }
            "voice_native_text" => return self.groups.handle(args["command"].take()),
            _ => return Err("unknown preview command".into()),
        }
        Ok(Value::Null)
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let port = args.next().ok_or("port")?.parse()?;
    let cert =
        CertificateDer::from_pem_slice(&std::fs::read(args.next().ok_or("cert")?)?)?.into_owned();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let _guard = runtime.enter();
    #[cfg(target_os = "linux")]
    video::init()?;
    let mut peer = Peer {
        capture: mpsc::channel(1).0,
        sharing: None,
        port,
        cert,
        local: mpsc::channel(1).0,
        control: mpsc::channel(1).0,
        text: mpsc::channel(1).0,
        groups: Groups::new(identity::Protection::System),
        task: None,
    };
    let mut input = io::stdin().lock();
    loop {
        let mut line = String::new();
        if input.by_ref().take(4 * 1024 * 1024).read_line(&mut line)? == 0 {
            // Allow Quinn to transmit its close before dropping the runtime.
            if let Some(task) = peer.task.take() {
                task.abort();
                runtime.block_on(async {
                    let _ = task.await;
                    tokio::time::sleep(Duration::from_millis(100)).await;
                });
            }
            break;
        }
        if !line.ends_with('\n') {
            return Err("oversized command".into());
        }
        let mut request: Value = serde_json::from_str(&line)?;
        let args = request["args"].take();
        let response = match peer.handle(request["method"].as_str().ok_or("method")?, args) {
            Ok(value) => json!({"id":request["id"],"value":value}),
            Err(_) => json!({"id":request["id"],"error":true}),
        };
        println!("{response}");
    }
    Ok(())
}
