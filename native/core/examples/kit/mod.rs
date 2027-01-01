//! What the probes for things done in voice share: two clients with test
//! identities from a disposable issuer, as the application connects them.
//! Never print a ticket or pass.
// Each probe uses some of it.
#![allow(dead_code)]
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    bot::Token,
    community::{Outcome, Request},
    discovery::{BotSession, Discovery},
    migration::NativeProfile,
    session::{Error, Feed, Member, Update, View},
    text::{Incoming, Missed},
    vault::KeyStore,
    voice::Command,
};
use invid_engine::{handoff, identity};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{self, BufRead},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
pub struct Fixture {
    port: u16,
    pin: String,
    server: String,
    /// Two voice channels.
    pub channels: [String; 2],
    /// The text channels the check asked for.
    #[serde(default)]
    pub texts: Vec<String>,
    /// A role with the permission being tried, which client 1 has.
    pub role: String,
    pub clients: Vec<Client>,
}
#[derive(Deserialize)]
pub struct Client {
    pub account: u64,
    /// One pass for each sign-in, in order.
    passes: Vec<String>,
}

pub struct Peer {
    pub feed: Feed,
    pub view: View,
    pub me: u64,
    pub root: tempfile::TempDir,
}

impl Peer {
    pub async fn until(
        &mut self,
        what: &str,
        seconds: u64,
        done: impl Fn(&View) -> bool,
    ) -> Result<(), Error> {
        until(&mut self.feed, &mut self.view, what, seconds, done).await
    }

    /// Someone as this client sees them.
    pub fn member(&self, id: u64) -> &Member {
        member(&self.view, id).expect("a member")
    }

    /// Joins a voice channel and waits until it is secured.
    pub async fn join(&mut self, channel: &str) -> Result<(), Error> {
        self.feed.voice(Command::Join(channel.into(), None));
        self.until("a secured channel", 30, |v| {
            v.voice.channel.as_deref() == Some(channel) && v.voice.secured
        })
        .await
    }

    /// Send a community request and wait for its answer.
    pub async fn ask(&mut self, request: Request) -> Result<Outcome, Error> {
        let before = self.view.community.result.as_ref().map_or(0, |r| r.0);
        self.feed.voice(Command::Community(request));
        self.until("an answer", 20, |v| {
            v.community.result.as_ref().is_some_and(|r| r.0 > before)
        })
        .await?;
        Ok(self.view.community.result.clone().unwrap().1)
    }
}

async fn until(
    feed: &mut Feed,
    view: &mut View,
    what: &str,
    seconds: u64,
    done: impl Fn(&View) -> bool,
) -> Result<(), Error> {
    let wait = async {
        while !done(view) {
            match feed.next().await {
                Some(Update::Ready(next)) => *view = next,
                Some(Update::Synchronising | Update::Reconnecting(_)) => {}
                Some(Update::Ended(error)) => return Err(error),
                None => return Err(Error::Transport),
            }
        }
        Ok(())
    };
    match tokio::time::timeout(Duration::from_secs(seconds), wait).await {
        Ok(result) => result,
        Err(_) => {
            eprintln!("timed out waiting for {what}");
            Err(Error::Timeout)
        }
    }
}

pub async fn connect(fixture: &Fixture, index: usize) -> Result<Peer, Error> {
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
    open(fixture, index, 0, profile, root).await
}

/// As `connect`, for a program without a desktop: the profile in `root` is
/// sealed with a key file, made there the first time, with a device of its
/// own making. `used` passes were used before.
pub async fn connect_headless(
    fixture: &Fixture,
    index: usize,
    used: usize,
    root: tempfile::TempDir,
) -> Result<Peer, Error> {
    let profile = headless_profile(fixture, root.path()).await?;
    open(fixture, index, used, profile, root).await
}

/// A profile sealed with a key file that has the server saved and trusted.
async fn headless_profile(fixture: &Fixture, root: &Path) -> Result<Arc<NativeProfile>, Error> {
    let profile = NativeProfile::open_with(root, KeyStore::File);
    let profile = Arc::new(profile.expect("a profile with a key file"));
    if profile.server_names().is_empty() {
        profile
            .add_server(&format!("127.0.0.1:{}", fixture.port), "Test")
            .expect("a saved server");
        let digits = fixture.pin.replace(':', "");
        let pin = std::array::from_fn(|i| {
            u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).expect("a fingerprint")
        });
        // Discovery has a runtime of its own, which can't end within another.
        let (saved, address) = (profile.clone(), format!("127.0.0.1:{}", fixture.port));
        tokio::task::spawn_blocking(move || {
            let discovery = saved.discovery().expect("discovery");
            tokio::runtime::Handle::current().block_on(discovery.trust(&address, pin))
        })
        .await
        .unwrap()
        .map_err(Error::Discovery)?;
    }
    Ok(profile)
}

/// A bot's own program: a profile sealed with a key file, and a token.
pub struct Bot {
    pub feed: Feed,
    pub view: View,
    pub messages: tokio::sync::mpsc::Receiver<Incoming>,
    pub missed: Missed,
    /// Where a check fails, it is left for the end of the process: dropping
    /// it there would panic in place of the reason.
    discovery: std::mem::ManuallyDrop<Discovery>,
}

impl Bot {
    /// Signs in as `invid-bot` does, on the device kept in `root`, if any.
    pub async fn sign_in(fixture: &Fixture, root: &Path, token: &Token) -> Result<Self, Error> {
        let profile = headless_profile(fixture, root).await?;
        let discovery = profile.discovery().expect("discovery");
        drop(profile);
        let address = format!("127.0.0.1:{}", fixture.port);
        let BotSession {
            mut feed,
            messages,
            missed,
            ..
        } = discovery.open_bot_session(address, token.clone());
        let view = tokio::time::timeout(Duration::from_secs(40), async {
            loop {
                match feed.next().await {
                    Some(Update::Ready(view)) => return Ok(view),
                    Some(Update::Ended(error)) => return Err(error),
                    None => return Err(Error::Transport),
                    Some(Update::Synchronising | Update::Reconnecting(_)) => {}
                }
            }
        });
        match view.await.map_err(|_| Error::Timeout).flatten() {
            Ok(view) => Ok(Self {
                feed,
                view,
                messages,
                missed,
                discovery: std::mem::ManuallyDrop::new(discovery),
            }),
            Err(error) => {
                drop(feed);
                close(discovery).await;
                Err(error)
            }
        }
    }

    /// Ends the program, so that the next can have its folder.
    pub async fn quit(self) -> Result<(), Error> {
        let ended = self.feed.disconnect().await;
        close(std::mem::ManuallyDrop::into_inner(self.discovery)).await;
        ended
    }

    pub async fn until(&mut self, what: &str, done: impl Fn(&View) -> bool) -> Result<(), Error> {
        until(&mut self.feed, &mut self.view, what, 30, done).await
    }

    /// The next message it is told of.
    pub async fn told(&mut self) -> Incoming {
        let next = tokio::time::timeout(Duration::from_secs(60), self.messages.recv());
        match next.await {
            Ok(message) => message.expect("a message"),
            Err(_) => panic!("nothing was told: {:?}", self.missed.counts()),
        }
    }

    /// How the feed ended by itself, which has to be soon.
    pub async fn ended(&mut self) -> Error {
        let end = async {
            loop {
                match self.feed.next().await {
                    Some(Update::Ended(error)) => return error,
                    Some(Update::Reconnecting(_)) => panic!("it tried again"),
                    None => panic!("no reason"),
                    _ => {}
                }
            }
        };
        let end = tokio::time::timeout(Duration::from_secs(20), end);
        let error = end.await.expect("an end");
        assert!(self.feed.next().await.is_none());
        error
    }
}

/// Opens the feed of a client whose profile has the server saved first,
/// signing in with the passes after the `used` ones.
async fn open(
    fixture: &Fixture,
    index: usize,
    used: usize,
    profile: Arc<NativeProfile>,
    root: tempfile::TempDir,
) -> Result<Peer, Error> {
    let client = &fixture.clients[index];
    let passes: Vec<_> = client.passes[used..].to_vec();
    let passes = Arc::new(Mutex::new(passes.into_iter()));
    let server = fixture.server.clone();
    let (source, tickets) = (profile.clone(), passes.clone());
    // As the application does: every connection signs in with a fresh pass.
    let account = client.account;
    let mut feed = Feed::open(move || {
        let (profile, passes, server) = (source.clone(), tickets.clone(), server.clone());
        async move {
            profile
                .connect_imported(0, account, None, |audience| {
                    let pass = passes.lock().unwrap().next().filter(|_| audience == server);
                    std::future::ready(pass.map(Zeroizing::new).ok_or(Error::Identity))
                })
                .await
                .map(|peer| peer.with_profile(profile.clone()))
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
        me: account,
        root,
    })
}

/// Discovery has a runtime of its own, which can't end within another.
async fn close(discovery: Discovery) {
    tokio::task::spawn_blocking(move || drop(discovery))
        .await
        .expect("an end");
}

pub fn member(view: &View, id: u64) -> Option<&Member> {
    view.members.iter().find(|m| m.id == id)
}

/// Tells the script to do something, and waits until it has.
pub async fn please(what: &str) {
    println!("{what}");
    answer().await;
}

/// The script's next line.
pub async fn answer() -> String {
    tokio::task::spawn_blocking(|| io::stdin().lock().lines().next())
        .await
        .unwrap()
        .expect("an answer")
        .expect("stdin")
}

/// The fixture is the first line of stdin.
pub fn fixture() -> Fixture {
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().read_line(&mut line).expect("stdin");
    serde_json::from_str(&line).expect("invalid fixture")
}
