//! Integration fixture for screen sharing (tests/share.mjs): two native
//! clients with protected test identities join one voice channel; the first
//! shares the test pattern, the second watches it. The pattern crosses the
//! engine's real encoder (OpenH264), SFrame with the voice group's keys, the
//! relay, decryption and the decoder before the presenter here sees a
//! picture. Then the share stops, and in a channel without screen sharing
//! the first client is refused before anything is captured.
//! The fixture is the first line of stdin. Credentials come from a
//! disposable issuer. Never print a ticket or pass.
//! Needs INVID_OPENH264: Cisco's OpenH264 2.7.0 (checked by the engine).
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    migration::NativeProfile,
    session::{Error, Feed, Update, View},
    share::{Choice, Local, Presenter, Surface, TEST_SOURCE},
    voice::Command,
};
use invid_engine::{handoff, identity};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{self, BufRead},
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
    /// A voice channel with screen sharing turned off.
    quiet: String,
    clients: Vec<Client>,
}
#[derive(Deserialize)]
struct Client {
    account: u64,
    passes: Vec<String>,
}

/// Whose share, the picture's width and height, its centre (BGRA), and when.
type Shown = (isize, u32, u32, [u8; 4], std::time::Instant);

/// What the engine's viewers presented: for each tile, whose share it
/// shows (the tile's parent on Linux), and its pictures' size and centre.
#[derive(Default)]
struct Recorder {
    tiles: Mutex<HashMap<u64, isize>>,
    shown: Mutex<Vec<Shown>>,
}
impl Presenter for Recorder {
    fn place(&self, id: u64, rect: Surface) {
        self.tiles.lock().unwrap().insert(id, rect.parent);
    }
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>) {
        let Some(user) = self.tiles.lock().unwrap().get(&id).copied() else {
            return;
        };
        let middle = ((height / 2 * width + width / 2) * 4) as usize;
        let pixel = bgra[middle..middle + 4].try_into().unwrap();
        self.shown
            .lock()
            .unwrap()
            .push((user, width, height, pixel, std::time::Instant::now()));
    }
    fn close(&self, id: u64) {
        self.tiles.lock().unwrap().remove(&id);
    }
}

struct Peer {
    feed: Feed,
    view: View,
    _root: tempfile::TempDir,
    _profile: Arc<NativeProfile>,
}

impl Peer {
    async fn until(&mut self, what: &str, done: impl Fn(&View) -> bool) -> Result<(), Error> {
        let wait = async {
            while !done(&self.view) {
                match self.feed.next().await {
                    Some(Update::Ready(view)) => self.view = view,
                    Some(Update::Synchronising | Update::Reconnecting(_)) => {}
                    Some(Update::Ended(error)) => return Err(error),
                    None => return Err(Error::Transport),
                }
            }
            Ok(())
        };
        match tokio::time::timeout(Duration::from_secs(30), wait).await {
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
        _root: root,
        _profile: profile,
    })
}

fn pattern() -> Choice {
    Choice {
        source: Some(TEST_SOURCE.into()),
        sound_from: None,
        height: 720,
        fps: 15,
        audio: false,
    }
}

async fn run(fixture: Fixture, recorder: Arc<Recorder>) -> Result<String, Error> {
    let channel = fixture.channel.clone();
    let (first, second) = (fixture.clients[0].account, fixture.clients[1].account);
    let together = |other: u64| {
        let channel = channel.clone();
        move |v: &View| {
            v.voice.secured
                && v.voice.channel.as_deref() == Some(&channel)
                && (v.members.iter())
                    .any(|m| m.id == other && m.channel_id.as_ref() == Some(&channel))
        }
    };
    let mut a = connect(&fixture, 0).await?;
    let mut b = connect(&fixture, 1).await?;
    // Outside voice there is nothing to share into.
    a.feed.voice(Command::StartShare(pattern()));
    a.until("a refusal outside voice", |v| {
        v.voice.share.notice.is_some()
    })
    .await?;
    assert_eq!(a.view.voice.share.local, Local::Idle);
    a.feed.voice(Command::Join(channel.clone(), None));
    b.feed.voice(Command::Join(channel.clone(), None));
    a.until("the group", together(second)).await?;
    b.until("the group", together(first)).await?;
    // The grant allows it once the group is confirmed.
    a.until("the grant", |v| v.voice.share.refusal.is_none())
        .await?;
    a.feed.voice(Command::StartShare(pattern()));
    a.until("the share", |v| {
        matches!(v.voice.share.local, Local::Sharing { .. })
    })
    .await?;
    b.until("the share arriving", |v| {
        v.voice.share.sharers.contains(&first)
    })
    .await?;
    // Join mid-share, well after the share's first keyframe: on a server
    // with share.feedback the viewer asks for one and has a picture within
    // a second; without, it waits for the next 2 s encoder rebuild.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let feedback = b.view.community.server.has("share.feedback");
    let watched = std::time::Instant::now();
    b.feed.voice(Command::Watch {
        user: Some(first),
        area: None,
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let count = || {
        (recorder.shown.lock().unwrap().iter())
            .filter(|(user, ..)| *user == first as isize)
            .count()
    };
    while count() < 10 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let pictures = count();
    let (_, width, height, [blue, green, red, _], _) = *(recorder.shown.lock().unwrap().iter())
        .rfind(|(user, ..)| *user == first as isize)
        .ok_or(Error::Timeout)?;
    let first_picture = (recorder.shown.lock().unwrap().iter())
        .find(|(user, ..)| *user == first as isize)
        .map(|shown| shown.4.duration_since(watched))
        .ok_or(Error::Timeout)?;
    let limit = Duration::from_millis(if feedback { 1000 } else { 3000 });
    if first_picture > limit {
        eprintln!("first picture {first_picture:?} after watching (share.feedback: {feedback})");
        return Err(Error::Timeout);
    }
    // Y 100, U 150, V 70 in BT.709 limited range is about rgb(31, 123, 165).
    let teal = red < 60 && (100..150).contains(&green) && (140..190).contains(&blue);
    if pictures < 10 || (width, height) != (1280, 720) || !teal {
        eprintln!("{pictures} pictures, {width}x{height}, r{red} g{green} b{blue}");
        return Err(Error::Invalid);
    }
    let summary = format!(
        "{pictures} pictures of {width}x{height}, centre rgb({red}, {green}, {blue}), first {} ms after watching mid-share ({})",
        first_picture.as_millis(),
        if feedback {
            "keyframe requested, share.feedback"
        } else {
            "waited for the 2 s rebuild, no share.feedback"
        }
    );
    // The sharer's view has the quality ladder's figures (on every server),
    // at the chosen setting on this clean link, and the watcher's has how
    // the share arrives.
    a.until("the ladder's figures", |v| v.voice.share.sending.is_some())
        .await?;
    let sending = a.view.voice.share.sending.ok_or(Error::Invalid)?;
    if sending.reduced() || sending.fps != 15 || sending.height != 720 {
        eprintln!("sending {sending:?}");
        return Err(Error::Invalid);
    }
    b.until("the watched figures", |v| {
        v.voice.share.arriving.contains_key(&first)
    })
    .await?;
    // Stopping ends the share for the watcher too.
    a.feed.voice(Command::StopShare);
    a.until("the share stopping", |v| v.voice.share.local == Local::Idle)
        .await?;
    b.until("the share ending", |v| v.voice.share.sharers.is_empty())
        .await?;
    // A channel with sharing turned off is refused before any capture.
    let quiet = fixture.quiet.clone();
    a.feed.voice(Command::Join(quiet.clone(), None));
    a.until("the quiet channel", |v| {
        v.voice.secured && v.voice.channel.as_deref() == Some(&quiet)
    })
    .await?;
    let off = "Screen sharing is turned off in this channel.";
    a.until("the refusal", |v| {
        v.voice.share.refusal.as_deref() == Some(off)
    })
    .await?;
    a.feed.voice(Command::StartShare(pattern()));
    a.until("the refusal notice", |v| {
        v.voice.share.notice.as_deref() == Some(off)
    })
    .await?;
    assert_eq!(a.view.voice.share.local, Local::Idle);
    for peer in [a, b] {
        peer.feed.disconnect().await?;
    }
    Ok(summary)
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let library = std::env::var_os("INVID_OPENH264").expect("INVID_OPENH264");
    invid_engine::video::set_codec_library(library.into());
    let recorder = Arc::new(Recorder::default());
    invid_core::share::set_presenter(recorder.clone());
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().read_line(&mut line).unwrap();
    match run(
        serde_json::from_str(&line).expect("invalid fixture"),
        recorder,
    )
    .await
    {
        Ok(summary) => println!("Shared {summary}"),
        Err(error) => println!("{error:?}"),
    }
}
