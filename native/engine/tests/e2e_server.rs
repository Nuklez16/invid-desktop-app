//! End to end against the real Invid Voice Server and its QUIC relay: HTTPS
//! session, QUIC with a pinned certificate, device proof, MLS voice and text
//! groups, and SFrame audio between engines, through `session::connect`, the
//! same connection code the app runs. Only the WebView's part is played here:
//! approving rosters, driving text groups, and a test signal for a microphone.
//!
//! Needs Node 24 and the server checkout (INVID_VOICE_SERVER_DIR, or
//! ../invid-voice-server beside this repo) with bin/invid-relay built
//! (`npm ci && npm run build:relay` there). Skips, passing, without them.
//! Run: cargo test --features testing --test e2e_server
//! With INVID_VOICE_NATIVE=<invid-control binary> the Rust control plane
//! serves instead; every case runs against it.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ed25519_dalek::{Signer, SigningKey};
use invid_engine::{
    groups::Result,
    identity,
    session::{self, Input, Queues},
    whisper::{Hold, Order},
    text::Groups,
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
    time::Duration,
};
use tokio::{sync::mpsc, task::JoinHandle, time::timeout};

const WAIT: Duration = Duration::from_secs(20);

fn server_dir() -> PathBuf {
    std::env::var_os("INVID_VOICE_SERVER_DIR").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../invid-voice-server")
    })
}

/// The real server, started by tests/e2e/server.ts.
struct Server {
    child: Child,
    io: Mutex<(ChildStdin, BufReader<ChildStdout>)>,
    next: AtomicU64,
    id: String,
    cert: CertificateDer<'static>,
    initial_key: String,
    lobby: String,
}

impl Server {
    /// None, with a note, when the server checkout or relay is missing.
    fn start() -> Option<Self> {
        let dir = server_dir();
        let native = std::env::var_os("INVID_VOICE_NATIVE").is_some();
        if !dir.join("src/app.ts").exists() || !(native || dir.join("bin/invid-relay").exists()) {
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
            lobby: ready["lobby"].as_str().unwrap().into(),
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
        // Ask the fixture to stop the server it started, so none is left
        // running; end it by force only if it does not go.
        if let Ok(mut io) = self.io.lock() {
            let _ = writeln!(io.0, "{}", json!({"id":0,"op":"stop"}));
            let _ = io.0.flush();
        }
        for _ in 0..100 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

include!("e2e/pinned.rs");

/// How a client answers a voice roster, as its WebView would.
#[derive(Clone, Copy, PartialEq)]
enum Voice {
    /// Approves it and hands it to the engine.
    Honest,
    /// A modified app: answers with a key package that is not one.
    Corrupt,
}

struct Client {
    user: u64,
    device: String,
    seed: String,
    server: String,
    local: mpsc::Sender<Input>,
    control: mpsc::Sender<String>,
    text: mpsc::Sender<String>,
    events: mpsc::UnboundedReceiver<Value>,
    seen: Vec<Value>,
    counter: u64,
    groups: Groups,
    task: JoinHandle<Result<()>>,
    /// The first channel in this connection's hello.
    lobby: String,
}

impl Client {
    async fn connect(server: &Server, user: u64, name: &str, voice: Voice) -> Self {
        let session = server.ask(json!({"op":"session","user":{"id":user,"name":name}}));
        let device = session["deviceId"].as_str().unwrap().to_owned();
        let seed = session["seed"].as_str().unwrap().to_owned();
        let (local, local_rx) = mpsc::channel(1024);
        let (control, control_rx) = mpsc::channel(256);
        let (text, text_rx) = mpsc::channel(256);
        let (_capture, capture_rx) = mpsc::channel(8);
        let (tx, events) = mpsc::unbounded_channel();
        // The WebView's answer to a voice roster: approve it and give it to
        // the engine with this device's key, or (corrupt) a junk package.
        let answer = {
            let (local, control) = (local.clone(), control.clone());
            let (server, device, seed) = (server.id.clone(), device.clone(), seed.clone());
            move |frame: &Value| {
                if frame["event"] != "voice.roster" {
                    return;
                }
                let (channel, generation) = (&frame["channelId"], &frame["generation"]);
                if voice == Voice::Corrupt {
                    let junk = json!({"op":"voice.package","id":"native","channelId":channel,
                        "generation":generation,"package":B64.encode([0u8; 48])});
                    let _ = control.try_send(junk.to_string());
                } else {
                    let roster = json!({"op":"local.roster","server":server,"channelId":channel,
                        "generation":generation,"roster":frame["roster"],"device":device,"testSeed":seed});
                    let _ = local.try_send(Input::Local(roster.to_string()));
                }
            }
        };
        let events_tx = move |data: String| -> Result<()> {
            let frame: Value = serde_json::from_str(&data)?;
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
            device,
            seed,
            server: server.id.clone(),
            local,
            control,
            text,
            events,
            seen: Vec::new(),
            counter: 0,
            groups: Groups::new(identity::Protection::System),
            task,
            lobby: String::new(),
        };
        // Device proof, as the app sends on every connect.
        let hello = client.next(|f| f["event"] == "hello").await;
        // The Rust control plane sends channels after registration instead.
        client.lobby = hello["channels"][0]["id"].as_str().unwrap_or(&server.lobby).to_owned();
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

    /// Takes the first event, already seen or still to come, that matches.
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
        let queue = if request["op"].as_str().unwrap().starts_with("text.") {
            &self.text
        } else {
            &self.control
        };
        queue.send(request.to_string()).await.unwrap();
        self.next(|f| f["re"] == id).await
    }

    async fn join(&mut self, channel: &str) {
        let joined = self.ask(json!({"op":"channel.join","channelId":channel})).await;
        assert_eq!(joined["ok"], true, "{joined}");
        // Settings as the WebView sends them: an open microphone, no filters.
        let config = json!({"op":"local.config","channelId":channel,"muted":false,"deafened":false,
            "mayTalk":true,"held":false,"pushMuted":false,"transmit":"continuous","sensitivity":-50,
            "voiceReleaseMs":300,"pttReleaseMs":100,"noiseSuppression":false,"echoCancellation":false,
            "autoGainControl":false,"outputVolume":1.0,"userVolume":{},"mutedUsers":[],"quietShares":[],
            "quietAll":false,"inputId":"","outputId":""});
        self.local.send(Input::Local(config.to_string())).await.unwrap();
    }

    /// Waits until the engine holds a confirmed voice group with media keys.
    async fn secured(&mut self) {
        self.next(|f| f["event"] == "native.secured" && f["active"] == true).await;
    }

    /// A tone into the microphone for a while, in 5 ms blocks.
    fn speak(&self, millis: u64) -> JoinHandle<()> {
        self.sound(millis, 440.)
    }

    fn sound(&self, millis: u64, hz: f32) -> JoinHandle<()> {
        let local = self.local.clone();
        tokio::spawn(async move {
            let mut clock = 0f32;
            let mut tick = tokio::time::interval(Duration::from_millis(5));
            for _ in 0..millis / 5 {
                tick.tick().await;
                let block: [f32; 240] = std::array::from_fn(|_| {
                    clock += 1.;
                    (clock * hz * std::f32::consts::TAU / 48000.).sin() * 0.3
                });
                if local.send(Input::TestCapture(block)).await.is_err() {
                    return;
                }
            }
        })
    }

    /// Waits until this engine has decrypted and played speech from `user`.
    async fn hears(&mut self, user: u64) {
        self.next(|f| f["event"] == "native.speech" && f["user"] == user && f["speaking"] == true)
            .await;
    }

    /// Answers this client's text group events, as nativeText.ts does, until
    /// the channel's group is ready. Returns the ready generation.
    async fn text_group(&mut self, channel: &str) -> String {
        loop {
            let frame = self
                .next(|f| {
                    f["channelId"] == channel
                        && matches!(
                            f["event"].as_str(),
                            Some("text.roster" | "text.packages" | "text.welcome" | "text.ready" | "text.failed")
                        )
                })
                .await;
            let event = frame["event"].as_str().unwrap();
            let generation = frame["generation"].clone();
            let context = json!({"channelId":channel,"generation":generation});
            match event {
                "text.ready" => return generation.as_str().unwrap().to_owned(),
                "text.failed" => panic!("text group failed: {frame}"),
                "text.roster" => {
                    let reply = self
                        .groups
                        .handle(json!({"op":"roster","channelId":channel,"generation":generation,
                            "server":self.server,"roster":frame["roster"],"device":self.device,"testSeed":self.seed}))
                        .unwrap();
                    let sent = self
                        .ask(json!({"op":"text.package","package":reply["package"]}).merged(&context))
                        .await;
                    assert_eq!(sent["ok"], true, "{sent}");
                    if !reply["confirmation"].is_null() {
                        let sent = self
                            .ask(json!({"op":"text.confirm","confirmation":reply["confirmation"]}).merged(&context))
                            .await;
                        assert_eq!(sent["ok"], true, "{sent}");
                    }
                }
                _ => {
                    let reply = self
                        .groups
                        .handle(json!({"op":&event[5..],"channelId":channel,"generation":generation,
                            "packages":frame["packages"],"welcome":frame["welcome"]}))
                        .unwrap();
                    if !reply["welcome"].is_null() {
                        let sent = self
                            .ask(json!({"op":"text.welcome","welcome":reply["welcome"]}).merged(&context))
                            .await;
                        assert_eq!(sent["ok"], true, "{sent}");
                    }
                    let sent = self
                        .ask(json!({"op":"text.confirm","confirmation":reply["confirmation"]}).merged(&context))
                        .await;
                    assert_eq!(sent["ok"], true, "{sent}");
                }
            }
        }
    }
}

trait Merge {
    fn merged(self, other: &Value) -> Value;
}
impl Merge for Value {
    fn merged(mut self, other: &Value) -> Value {
        for (key, value) in other.as_object().unwrap() {
            self[key] = value.clone();
        }
        self
    }
}

/// A connected, registered client and the server's first channel.
async fn connected(server: &Server, user: u64, name: &str, voice: Voice) -> (Client, String) {
    let client = Client::connect(server, user, name, voice).await;
    let lobby = client.lobby.clone();
    (client, lobby)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_engines_secure_voice_and_hear_each_other() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    ana.join(&lobby).await;
    ben.join(&lobby).await;
    ana.secured().await;
    ben.secured().await;
    let speaking = (ana.speak(3000), ben.speak(3000));
    ben.hears(1).await;
    ana.hears(2).await;
    speaking.0.abort();
    speaking.1.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn channel_audio_mode_changes_on_next_join() {
    if std::env::var_os("INVID_VOICE_NATIVE").is_none() {
        return;
    }
    let Some(server) = Server::start() else {
        return;
    };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let redeemed = ana
        .ask(json!({"op":"key.redeem","key":server.initial_key}))
        .await;
    assert_eq!(redeemed["ok"], true, "{redeemed}");
    let updated = ana
        .ask(json!({"op":"channel.update","channelId":lobby,"audioMode":"music"}))
        .await;
    assert_eq!(updated["channel"]["audioMode"], "music", "{updated}");
    ana.join(&lobby).await;
    ana.secured().await;
    ana.next(|f| f["event"] == "native.stats" && f["counters"]["audioMode"] == "music")
        .await;
    let updated = ana
        .ask(json!({"op":"channel.update","channelId":lobby,"audioMode":"voice"}))
        .await;
    assert_eq!(updated["channel"]["audioMode"], "voice", "{updated}");
    ana.next(|f| f["event"] == "voice.grant" && f["audioMode"] == "voice" && f["epoch"] == 1)
        .await;
    ana.seen.retain(|f| f["event"] != "native.stats");
    ana.next(|f| f["event"] == "native.stats" && f["counters"]["audioMode"] == "music")
        .await;
    assert_eq!(ana.ask(json!({"op":"channel.leave"})).await["ok"], true);
    ana.local
        .send(Input::Local(json!({"op":"local.leave"}).to_string()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    ana.seen.clear();
    ana.join(&lobby).await;
    ana.secured().await;
    ana.next(|f| f["event"] == "native.stats" && f["counters"]["audioMode"] == "voice")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn live_text_round_trips_through_the_mls_group_and_is_authenticated() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;

    // The archive epoch the live message is sealed under (the app's AES layer).
    let devices = ana.next(|f| f["event"] == "devices" && f["devices"].as_array().is_some_and(|d| d.len() == 2)).await;
    let recipients: Vec<Value> = devices["devices"].as_array().unwrap().iter().map(|d| d["deviceId"].clone()).collect();
    let commit = server.ask(json!({"op":"commit","device":ana.device,"channelId":lobby,"epoch":1,"recipients":recipients}));
    let made = ana.ask(json!({"op":"e2ee.commit","commit":commit["commit"]})).await;
    assert_eq!(made["ok"], true, "{made}");

    let prepared = ana.ask(json!({"op":"text.prepare","channelId":lobby})).await;
    assert_eq!(prepared["ok"], true, "{prepared}");
    let (a, b) = tokio::join!(ana.text_group(&lobby), ben.text_group(&lobby));
    assert_eq!(a, b);
    let generation = a;

    let channel = lobby.clone();
    let say = async |ana: &mut Client, text: &[u8]| -> (String, Value) {
        let body = B64.encode(text);
        let mls = ana
            .groups
            .handle(json!({"op":"seal","channelId":channel,"generation":generation,"epoch":1,"body":body}))
            .unwrap()["mls"]
            .clone();
        let mut sealed = server.ask(json!({"op":"sealed","device":ana.device,"epoch":1}))["sealed"].clone();
        sealed["v"] = json!(2);
        sealed["generation"] = json!(generation);
        sealed["mls"] = mls;
        let sent = ana.ask(json!({"op":"text.send","channelId":channel,"sealed":sealed})).await;
        assert_eq!(sent["ok"], true, "{sent}");
        (body, sent["message"]["id"].clone())
    };
    let open = |groups: &mut Groups, got: &Value, device: &Value, mls: &Value| {
        groups.handle(json!({"op":"open","channelId":lobby,"generation":got["generation"],
            "device":device,"epoch":got["epoch"],"mls":mls}))
    };

    let (body, id) = say(&mut ana, b"meet at eight").await;
    let got = ben.next(|f| f["event"] == "message" && f["message"]["id"] == id).await["message"]["sealed"].clone();
    assert_eq!(got["device"], ana.device);
    // A changed record does not open, and does not spoil the real one.
    let mut bytes = B64.decode(got["mls"].as_str().unwrap()).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    assert!(open(&mut ben.groups, &got, &got["device"], &json!(B64.encode(bytes))).is_err());
    let opened = open(&mut ben.groups, &got, &got["device"], &got["mls"]).unwrap();
    assert_eq!(opened["body"], body);
    // The same record again is a replay.
    assert!(open(&mut ben.groups, &got, &got["device"], &got["mls"]).is_err());

    // A record whose claimed device is not its MLS sender is refused.
    let (_, id) = say(&mut ana, b"second").await;
    let got = ben.next(|f| f["event"] == "message" && f["message"]["id"] == id).await["message"]["sealed"].clone();
    assert!(open(&mut ben.groups, &got, &json!(ben.device), &got["mls"]).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupt_key_package_releases_only_its_sender_and_the_rest_still_talk() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    let (mut mal, _) = connected(&server, 3, "mal", Voice::Corrupt).await;
    // Ana joins first, so she leads and checks the others' packages.
    ana.join(&lobby).await;
    ana.secured().await;
    ben.join(&lobby).await;
    mal.join(&lobby).await;
    // The leader names mal's device; the server moves mal out of voice.
    let moved = mal.next(|f| f["event"] == "moved").await;
    assert!(moved["channelId"].is_null(), "{moved}");
    // Ana and ben form a new group without mal, on the same connections.
    let roster = ana
        .next(|f| {
            f["event"] == "voice.roster"
                && f["roster"].as_array().is_some_and(|r| {
                    r.len() == 2 && r.iter().all(|m| m["device"] != json!(mal.device))
                })
        })
        .await;
    assert_eq!(roster["channelId"], lobby);
    ben.secured().await;
    let speaking = (ana.speak(3000), ben.speak(3000));
    ben.hears(1).await;
    ana.hears(2).await;
    speaking.0.abort();
    speaking.1.abort();
    assert!(!ana.task.is_finished() && !ben.task.is_finished() && !mal.task.is_finished());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_kicked_member_gets_the_reason_before_the_connection_ends() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    ana.join(&lobby).await;
    ben.join(&lobby).await;
    ana.secured().await;
    ben.secured().await;
    let redeemed = ana.ask(json!({"op":"key.redeem","key":server.initial_key})).await;
    assert_eq!(redeemed["ok"], true, "{redeemed}");
    let kicked = ana.ask(json!({"op":"member.kick","userId":ben.user,"reason":"round is over"})).await;
    assert_eq!(kicked["ok"], true, "{kicked}");
    let told = ben.next(|f| f["event"] == "kicked").await;
    assert_eq!(told["reason"], "round is over");
    // The connection then ends cleanly, after the reason arrived.
    let ended = timeout(WAIT, &mut ben.task).await.expect("connection ends").unwrap();
    assert!(ended.is_ok(), "{ended:?}");
    assert!(!ana.task.is_finished());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_the_server_drops_roles_and_the_list_entry_then_ends_the_connection() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    ana.join(&lobby).await;
    ben.join(&lobby).await;
    ana.secured().await;
    ben.secured().await;
    // Ben holds Admin, then leaves of his own accord.
    let redeemed = ben.ask(json!({"op":"key.redeem","key":server.initial_key})).await;
    assert_eq!(redeemed["ok"], true, "{redeemed}");
    let left = ben.ask(json!({"op":"member.leave"})).await;
    assert_eq!(left["ok"], true, "{left}");
    // The reply comes first, then "left", then a clean end.
    ben.next(|f| f["event"] == "left").await;
    let ended = timeout(WAIT, &mut ben.task).await.expect("connection ends").unwrap();
    assert!(ended.is_ok(), "{ended:?}");
    // Everyone else drops him from the User List, and he is no longer listed.
    ana.next(|f| f["event"] == "member.forgotten" && f["userId"] == ben.user).await;
    let list = ana.ask(json!({"op":"member.list"})).await;
    let listed: Vec<u64> = list["members"].as_array().unwrap().iter().filter_map(|m| m["userId"].as_u64()).collect();
    assert_eq!(listed, vec![ana.user], "{list}");
    assert!(!ana.task.is_finished());
    // Back again: listed as a new member with no roles.
    let (_ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    let list = ana.ask(json!({"op":"member.list"})).await;
    let again = list["members"].as_array().unwrap().iter().find(|m| m["userId"] == 2).cloned().expect("listed again");
    assert_eq!(again["roleIds"], json!([]), "{again}");
}

/// Why opening failed, as the app gets it.
async fn open_failure(port: u16, verifier: Arc<dyn ServerCertVerifier>, ticket: &str) -> invid_engine::transport::OpenFailure {
    let opened = invid_engine::transport::Transport::open(([127, 0, 0, 1], port).into(), "localhost", verifier, ticket.to_owned().into()).await;
    let error = opened.err().expect("the connection should not open");
    *error.downcast_ref::<invid_engine::transport::OpenFailure>().unwrap_or_else(|| panic!("unclassified: {error}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_connection_that_cannot_open_says_why() {
    use invid_engine::transport::OpenFailure;
    let Some(server) = Server::start() else { return };
    let session = server.ask(json!({"op":"session","user":{"id":71,"name":"why"}}));
    let port = session["port"].as_u64().unwrap() as u16;
    let pinned: Arc<dyn ServerCertVerifier> = Arc::new(Pinned(server.cert.clone()));

    // A ticket the relay never issued: the server drops it.
    assert_eq!(open_failure(port, pinned.clone(), &"ab".repeat(32)).await, OpenFailure::Refused);

    // A certificate other than the one confirmed: refused before any ticket is sent.
    let other: Arc<dyn ServerCertVerifier> = Arc::new(Pinned(CertificateDer::from(vec![0u8; 8])));
    assert_eq!(open_failure(port, other, session["ticket"].as_str().unwrap()).await, OpenFailure::Certificate);

    // Nothing answers over UDP (only TCP forwarded, or a firewall): unreachable.
    let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let silent_port = silent.local_addr().unwrap().port();
    assert_eq!(open_failure(silent_port, pinned, &"cd".repeat(32)).await, OpenFailure::Unreachable);
    drop(silent);
}

/// How loud `hz` is in `sound`: the amplitude of that tone.
fn level(sound: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0f64, 0f64);
    for (i, s) in sound.iter().enumerate() {
        let angle = i as f64 * hz * std::f64::consts::TAU / 48_000.;
        re += f64::from(*s) * angle.cos();
        im += f64::from(*s) * angle.sin();
    }
    2. * (re * re + im * im).sqrt() / sound.len() as f64
}

/// The sound of an Ogg Opus file, as stereo.
fn played(data: &[u8]) -> Vec<f32> {
    let mut decoder = opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap();
    let (mut at, mut page, mut end, mut skip, mut pcm) = (0, 0, 0, 0, Vec::new());
    while at < data.len() {
        assert_eq!(&data[at..at + 4], b"OggS");
        end = u64::from_le_bytes(data[at + 6..at + 14].try_into().unwrap()) as usize;
        let laces = &data[at + 27..at + 27 + data[at + 26] as usize];
        let mut from = at + 27 + laces.len();
        if page == 0 {
            assert_eq!(data[from + 9], 2);
            skip = u16::from_le_bytes(data[from + 10..from + 12].try_into().unwrap()) as usize;
        }
        let mut packet = Vec::new();
        for lace in laces {
            packet.extend_from_slice(&data[from..from + *lace as usize]);
            from += *lace as usize;
            if *lace < 255 {
                if page > 1 {
                    let mut frame = [0.; 2 * 5760];
                    let n = decoder.decode_float(&packet, &mut frame, false).unwrap();
                    pcm.extend_from_slice(&frame[..2 * n]);
                }
                packet.clear();
            }
        }
        (at, page) = (from, page + 1);
    }
    pcm.truncate(2 * end);
    pcm.drain(..2 * skip);
    pcm
}

/// Ana records ben and carl with her own voice in it, and ben, a priority
/// speaker, turns carl down while he speaks. INVID_RECORDING names a file to
/// keep.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_recording_has_both_sides_and_a_priority_speaker_over_the_rest() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    let (mut carl, _) = connected(&server, 3, "carl", Voice::Honest).await;
    for client in [&mut ana, &mut ben, &mut carl] {
        client.join(&lobby).await;
    }
    // The group everyone is in: each hears both others.
    let hello = [ana.sound(20_000, 440.), ben.sound(20_000, 1200.), carl.sound(20_000, 800.)];
    for (client, others) in [(&mut ana, [2, 3]), (&mut ben, [1, 3]), (&mut carl, [1, 2])] {
        for other in others {
            client.hears(other).await;
        }
    }
    for task in hello {
        task.abort();
    }
    let config = json!({"op":"local.config","channelId":lobby,"muted":false,"deafened":false,
        "mayTalk":true,"held":false,"pushMuted":false,"transmit":"continuous","sensitivity":-50,
        "voiceReleaseMs":300,"pttReleaseMs":100,"noiseSuppression":false,"echoCancellation":false,
        "autoGainControl":false,"outputVolume":0.5,"userVolume":{},"mutedUsers":[],"quietShares":[],
        "quietAll":false,"inputId":"","outputId":"","priority":[2]});
    ana.local.send(Input::Local(config.to_string())).await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    let keep = std::env::var_os("INVID_RECORDING").map(PathBuf::from);
    let path = keep.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("invid-e2e-recording-{}.ogg", std::process::id()))
    });
    let (tell, told) = tokio::sync::oneshot::channel();
    let tap = invid_engine::recording::start(
        std::fs::File::create(&path).unwrap(),
        lobby.clone(),
        move |finished| {
            let _ = tell.send(finished);
        },
    )
    .unwrap();
    ana.local.send(Input::Record(Some(tap))).await.unwrap();
    // Carl speaks for six seconds, ben from two to four, ana from the start
    // to three.
    let carls = carl.sound(6_000, 800.);
    let anas = ana.sound(3_000, 440.);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let bens = ben.sound(2_000, 1200.);
    for task in [carls, anas, bens] {
        task.await.unwrap();
    }
    ana.local.send(Input::Record(None)).await.unwrap();
    let finished = timeout(WAIT, told).await.unwrap().unwrap();
    assert!(finished.error.is_none(), "{:?}", finished.error);
    assert!((5.8..7.).contains(&finished.seconds), "{finished:?}");
    assert!(finished.lost < Duration::from_millis(500), "{finished:?}");

    let pcm = played(&std::fs::read(&path).unwrap());
    let sound: Vec<f32> = pcm.iter().step_by(2).copied().collect();
    let part = |ms: usize, hz| level(&sound[ms * 48..(ms + 800) * 48], hz);
    let table = [800., 1200., 440.].map(|hz| [900, 2_900, 4_900].map(|ms| part(ms, hz)));
    eprintln!("carl, ben and ana before, during and after ben: {table:.3?}");
    eprintln!("{finished:?}, {} bytes", std::fs::metadata(&path).unwrap().len());
    let [carl, ben, _] = table;
    // Recorded at its own strength, not at the output volume of a half.
    assert!(carl[0] > 0.2);
    let ratio = carl[1] / carl[0];
    assert!((0.15..0.25).contains(&ratio), "{ratio}");
    assert!((carl[2] / carl[0] - 1.).abs() < 0.1);
    assert!(ben[0] < 0.01 && ben[1] > 0.2 && ben[2] < 0.01);
    assert!(part(900, 440.) > 0.2 && part(4_900, 440.) < 0.01);
    if keep.is_none() {
        std::fs::remove_file(path).unwrap();
    }
}

/// Records what `client` plays in `channel` until the tap is dropped.
async fn record(client: &Client, channel: &str) -> (PathBuf, tokio::sync::oneshot::Receiver<()>) {
    let name = format!("invid-e2e-whisper-{}-{}.ogg", client.user, std::process::id());
    let path = std::env::temp_dir().join(name);
    let (tell, told) = tokio::sync::oneshot::channel();
    let file = std::fs::File::create(&path).unwrap();
    let tap = invid_engine::recording::start(file, channel.into(), move |finished| {
        assert!(finished.error.is_none(), "{:?}", finished.error);
        let _ = tell.send(());
    })
    .unwrap();
    client.local.send(Input::Record(Some(tap))).await.unwrap();
    (path, told)
}

/// The loudest `hz` gets in any 100 ms from `from` to `to` ms.
fn peak(sound: &[f32], hz: f64, from: usize, to: usize) -> f64 {
    sound[from * 48..to * 48].as_chunks::<4_800>().0.iter().map(|part| level(part, hz)).fold(0., f64::max)
}

/// Ana whispers to ben, beside her, and dan, in another channel. Carl, beside
/// her too, hears nothing of it and not her either meanwhile: judged by the
/// sound each plays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_whisper_is_played_to_its_targets_and_to_nobody_else() {
    let Some(server) = Server::start() else { return };
    let (mut ana, lobby) = connected(&server, 1, "ana", Voice::Honest).await;
    let features = ana.ask(json!({"op":"key.redeem","key":server.initial_key})).await;
    assert_eq!(features["ok"], true, "{features}");
    let (mut ben, _) = connected(&server, 2, "ben", Voice::Honest).await;
    let (mut carl, _) = connected(&server, 3, "carl", Voice::Honest).await;
    let (mut dan, _) = connected(&server, 4, "dan", Voice::Honest).await;
    let made = ana.ask(json!({"op":"channel.create","name":"Studio","kind":"voice"})).await;
    assert_eq!(made["ok"], true, "{made}");
    let studio = made["channel"]["id"].as_str().unwrap().to_owned();
    for client in [&mut ana, &mut ben, &mut carl, &mut dan] {
        let told = client.ask(json!({"op":"client.caps","caps":["voice.red","whisper"]})).await;
        assert_eq!(told["ok"], true, "{told}");
    }
    dan.join(&studio).await;
    dan.secured().await;
    for client in [&mut ana, &mut ben, &mut carl] {
        client.join(&lobby).await;
    }
    let hello = ana.speak(20_000);
    ben.hears(1).await;
    carl.hears(1).await;
    hello.abort();

    let found = ana.ask(json!({"op":"whisper.targets","users":[2, 4]})).await;
    if found["error"] == "unknown_op" || std::env::var_os("INVID_VOICE_NATIVE").is_none() {
        eprintln!("skipped: this server has no whispers");
        return;
    }
    assert_eq!(found["ok"], true, "{found}");
    let id = found["id"].as_u64().unwrap();
    let sender = {
        let grant = ana.next(|f| f["event"] == "voice.grant" && f["epoch"] == 1).await;
        grant["sender"].as_u64().unwrap()
    };
    let commit = |epoch: u8| {
        server.ask(json!({"op":"commit","device":ana.device,"scope":"whisper",
            "channelId":format!("whisper:{id}"),"epoch":epoch,"recipients":[ben.device, dan.device]}))["commit"]
            .take()
    };
    let commits = [commit(1), commit(2)];
    let opened = ana.ask(json!({"op":"whisper.open","commit":commits[0]})).await;
    assert_eq!(opened["to"], json!([2, 4]), "{opened}");
    let first = opened["mediaEpoch"].as_u64().unwrap() as u32;
    let key = |n: u8| zeroize::Zeroizing::new([n; 32]);
    let hear = |epoch, n, last| Order::Hear { user: 1, sender, epoch, key: key(n), last };
    let own = |epoch, n| Order::Own { id, sender, epoch, key: key(n), red: true };
    for client in [&mut ben, &mut dan] {
        let told = client.next(|f| f["event"] == "whisper.key").await;
        assert_eq!((told["from"].as_u64(), told["sender"].as_u64()), (Some(1), Some(sender)));
        client.local.send(Input::Whisper(hear(first, 1, None))).await.unwrap();
    }
    assert!(!carl.seen.iter().any(|f| f["event"] == "whisper.key"));
    ana.local.send(Input::Whisper(own(first, 1))).await.unwrap();

    let mut tapes = Vec::new();
    for (client, channel) in [(&ben, &lobby), (&carl, &lobby), (&dan, &studio)] {
        tapes.push(record(client, channel).await);
    }
    // To the channel at 440 Hz, whispering at 1200, and to the channel again.
    ana.sound(1_500, 440.).await.unwrap();
    ana.local.send(Input::Whisper(Order::Hold(Some(Hold::Whisper(id))))).await.unwrap();
    ana.sound(1_000, 1200.).await.unwrap();
    // The next key comes in the middle of the whisper.
    let opened = ana.ask(json!({"op":"whisper.open","whisperId":id,"commit":commits[1]})).await;
    let next = opened["mediaEpoch"].as_u64().unwrap() as u32;
    for client in [&ben, &dan] {
        client.local.send(Input::Whisper(hear(next, 2, Some(first)))).await.unwrap();
    }
    ana.local.send(Input::Whisper(own(next, 2))).await.unwrap();
    ana.sound(1_000, 1200.).await.unwrap();
    ana.local.send(Input::Whisper(Order::Hold(None))).await.unwrap();
    // The whisper goes on for the 100 ms of the push-to-talk release. What is
    // said up to there must not reach the channel after; what follows starts
    // only once it is over, so it is the channel's alone.
    ana.sound(90, 1200.).await.unwrap();
    tokio::time::sleep(Duration::from_millis(60)).await;
    ana.sound(1_500, 440.).await.unwrap();
    for client in [&ben, &carl, &dan] {
        client.local.send(Input::Record(None)).await.unwrap();
    }

    let mut sounds = Vec::new();
    for (path, done) in tapes {
        timeout(WAIT, done).await.unwrap().unwrap();
        let pcm = played(&std::fs::read(&path).unwrap());
        std::fs::remove_file(path).unwrap();
        sounds.push(pcm.iter().step_by(2).copied().collect::<Vec<f32>>());
    }
    let all = |sound: &[f32], hz| peak(sound, hz, 0, sound.len() / 48);
    let table: Vec<[f64; 3]> = (sounds.iter())
        .map(|s| [all(s, 1200.), peak(s, 440., 2_000, 3_300), peak(s, 440., 200, 1_300)])
        .collect();
    eprintln!("ben, carl and dan; the whisper, ana to the channel meanwhile and before: {table:.4?}");
    let [ben_heard, carl_heard, dan_heard] = [table[0], table[1], table[2]];
    // Ben hears both, the whisper instead of the channel's.
    assert!(ben_heard[0] > 0.2 && ben_heard[1] < 0.01 && ben_heard[2] > 0.2);
    // Carl hears ana before, and then nothing at all.
    assert!(carl_heard[2] > 0.2, "{carl_heard:?}");
    assert!(carl_heard[0] < 0.01, "carl heard the whisper");
    let silence = sounds[1][2_000 * 48..3_300 * 48].iter().fold(0f32, |m, s| m.max(s.abs()));
    assert!(silence < 0.001, "carl heard something: {silence}");
    // Dan, elsewhere, hears the whisper alone.
    assert!(dan_heard[0] > 0.2 && all(&sounds[2], 440.) < 0.01, "{dan_heard:?}");
    // Both targets hear it through the change of key.
    for sound in [&sounds[0], &sounds[2]] {
        let parts: Vec<f64> = (1_900..3_200).step_by(100).map(|at| peak(sound, 1200., at, at + 100)).collect();
        assert!(parts.iter().all(|part| *part > 0.1), "{parts:.3?}");
    }
    for client in [&mut ben, &mut dan] {
        for active in [true, false] {
            client.next(|f| f["event"] == "native.whisper" && f["user"] == 1 && f["active"] == active).await;
        }
    }
}
