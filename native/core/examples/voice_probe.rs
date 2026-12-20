//! Integration fixture for the sibling server repository: two native
//! clients with protected test identities join one voice channel and wait
//! until both hold the same confirmed group. All credentials come from a
//! disposable issuer over stdin. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    migration::NativeProfile,
    session::{Error, Feed, Update, View},
    voice::Command,
};
use invid_engine::{handoff, identity};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{self, Read},
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Fixture {
    port: u16,
    pin: String,
    server: String,
    channel: String,
    clients: Vec<Client>,
    /// One client joins, says "Joined", and must be back in the same
    /// channel with a confirmed group after the server is restarted.
    #[serde(default)]
    resume: bool,
}
#[derive(Deserialize)]
struct Client {
    account: u64,
    /// One pass for each sign-in, in order.
    passes: Vec<String>,
}

struct Peer {
    feed: Feed,
    view: View,
    reconnects: u32,
    _root: tempfile::TempDir,
    _profile: Arc<NativeProfile>,
}

impl Peer {
    /// The first view within 20 seconds that satisfies `done`.
    async fn until(&mut self, what: &str, done: impl Fn(&View) -> bool) -> Result<(), Error> {
        let wait = async {
            while !done(&self.view) {
                match self.feed.next().await {
                    Some(Update::Ready(view)) => self.view = view,
                    Some(Update::Synchronising) => {}
                    Some(Update::Reconnecting(_)) => self.reconnects += 1,
                    Some(Update::Ended(error)) => return Err(error),
                    None => return Err(Error::Transport),
                }
            }
            Ok(())
        };
        match tokio::time::timeout(Duration::from_secs(20), wait).await {
            Ok(result) => result,
            Err(_) => {
                eprintln!("timed out waiting for {what}: {:?}", self.view.voice);
                Err(Error::Timeout)
            }
        }
    }
}

async fn connect(fixture: &Fixture, index: usize) -> Result<Peer, Error> {
    let client = &fixture.clients[index];
    let saved = json!([{"host":"127.0.0.1","name":"Test","port":fixture.port,
        "serverId":fixture.server,"pin":fixture.pin}])
    .to_string();
    let root = tempfile::tempdir().unwrap();
    // One device for each account: a device ID belongs to whoever registered it.
    let id = B64.encode([client.account as u8; 16]);
    let keys =
        identity::handle(json!({"op":"create","device":id})).map_err(|_| Error::Credential)?;
    let mut input = b"invid-e2ee-device-v1\n".to_vec();
    let fields = (
        1,
        client.account,
        &id,
        &keys["x25519"],
        &keys["mlkem"],
        &keys["ed25519"],
        1000,
    );
    serde_json::to_writer(&mut input, &fields).unwrap();
    let sig = identity::handle(
        json!({"op":"sign","device":id,"credential":keys["credential"],
        "data":B64.encode(input)}),
    )
    .map_err(|_| Error::Credential)?;
    let device = json!({"credential":keys["credential"],"bundle":{"v":1,"userId":client.account,
        "deviceId":id,"x25519":keys["x25519"],"mlkem":keys["mlkem"],"ed25519":keys["ed25519"],
        "createdAt":1000,"sig":sig}});
    let mut bytes = Zeroizing::new(
        serde_json::to_vec(&json!({"schema":1,"source":"1.0.0",
            "preferences":{"invid.voice.servers":saved},
            "records":[{"store":"devices","slot":format!("127.0.0.1:{}\0{}",fixture.port,client.account),
                "data":B64.encode(device.to_string())}],"packs":[]}))
        .unwrap(),
    );
    let sealed = handoff::seal(&mut bytes).map_err(|_| Error::Credential)?;
    std::fs::write(root.path().join(handoff::FILE), sealed.as_slice()).unwrap();
    let profile = Arc::new(NativeProfile::open(root.path()).map_err(|_| Error::Credential)?);
    let passes = Arc::new(Mutex::new(client.passes.clone().into_iter()));
    let (account, server) = (client.account, fixture.server.clone());
    let source = profile.clone();
    // As the application does: every connection signs in with a fresh pass.
    let mut feed = Feed::open(move || {
        let (profile, passes, server) = (source.clone(), passes.clone(), server.clone());
        async move {
            profile
                .connect_imported(0, account, None, |audience| {
                    let pass = passes.lock().unwrap().next().filter(|_| audience == server);
                    std::future::ready(pass.map(Zeroizing::new).ok_or(Error::Identity))
                })
                .await
        }
    });
    let view = match feed.next().await {
        Some(Update::Ready(view)) => view,
        Some(Update::Ended(error)) => return Err(error),
        _ => return Err(Error::Invalid),
    };
    Ok(Peer {
        feed,
        view,
        reconnects: 0,
        _root: root,
        _profile: profile,
    })
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let channel = fixture.channel.clone();
    let inside = |view: &View, user: u64, expected: Option<&str>| {
        view.members
            .iter()
            .any(|m| m.id == user && m.channel_id.as_deref() == expected)
    };
    let mut a = connect(&fixture, 0).await?;
    if fixture.resume {
        let joined = |v: &View| v.voice.secured && v.voice.channel.as_deref() == Some(&channel);
        a.feed.voice(Command::Join(channel.clone(), None));
        a.until("a group of one", joined).await?;
        println!("Joined");
        // The server goes away. The next view is a new session's, which
        // starts outside voice and returns to the channel by itself.
        a.until("the loss", |v| !joined(v)).await?;
        a.until("the channel again", joined).await?;
        assert!(a.reconnects > 0);
        return a.feed.disconnect().await;
    }
    let (first, second) = (fixture.clients[0].account, fixture.clients[1].account);
    // Alone, a device still forms and confirms a group of one.
    a.feed.voice(Command::Join(channel.clone(), None));
    a.until("a group of one", |v| {
        v.voice.secured && v.voice.channel.as_deref() == Some(&channel)
    })
    .await?;
    let mut b = connect(&fixture, 1).await?;
    b.feed.voice(Command::Join(channel.clone(), None));
    b.until("the joiner's group", |v| {
        v.voice.secured && inside(v, first, Some(&channel))
    })
    .await?;
    a.until("the leader's new group", |v| {
        v.voice.secured && inside(v, second, Some(&channel))
    })
    .await?;
    // The group holds: neither side reports a failure after it is confirmed.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    for peer in [&mut a, &mut b] {
        peer.until("a settled group", |v| v.voice.secured).await?;
        // A test host has no sound card; only a group failure matters here.
        assert_ne!(
            peer.view.voice.notice.as_deref(),
            Some("Securing voice again.")
        );
    }
    // Mute reaches the other person through the server.
    a.feed.voice(Command::State {
        muted: true,
        deafened: false,
    });
    b.until("mute", |v| {
        v.members.iter().any(|m| m.id == first && m.muted)
    })
    .await?;
    a.until("own mute", |v| v.voice.muted && v.voice.secured)
        .await?;
    // Leaving ends this device's group at once; the other forms a new one.
    a.feed.voice(Command::Leave);
    a.until("leaving", |v| v.voice.channel.is_none() && !v.voice.secured)
        .await?;
    b.until("the leaver's absence", |v| inside(v, first, None))
        .await?;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    b.until("a new group of one", |v| {
        v.voice.secured && v.voice.channel.as_deref() == Some(&channel)
    })
    .await?;
    // A channel that does not exist is refused without ending the session.
    a.feed.voice(Command::Join("missing".into(), None));
    a.until("a refusal", |v| {
        v.voice.notice.is_some() && v.voice.channel.is_none()
    })
    .await?;
    for peer in [a, b] {
        peer.feed.disconnect().await?;
    }
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let mut data = Zeroizing::new(Vec::new());
    io::stdin().take(65537).read_to_end(&mut data).unwrap();
    match run(serde_json::from_slice(&data).expect("invalid fixture")).await {
        Ok(()) => println!("Secured"),
        Err(error) => println!("{error:?}"),
    }
}
