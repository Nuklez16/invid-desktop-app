//! Integration fixture for Watch together against the sibling server: two
//! native clients join one voice channel; the first starts a session, and
//! both follow it through joining, pausing, seeking, the queue, handing
//! over control and leaving, then through Twitch links on a server that
//! takes them. Credentials come from a disposable issuer over
//! stdin. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    migration::NativeProfile,
    session::{Error, Feed, Update, View},
    voice::Command,
    watch::Op,
};
use invid_engine::{handoff, identity};
use serde::Deserialize;
use serde_json::json;
use std::{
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
    clients: Vec<Client>,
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
                    Some(Update::Synchronising | Update::Reconnecting(_)) => {}
                    Some(Update::Ended(error)) => return Err(error),
                    None => return Err(Error::Transport),
                }
            }
            Ok(())
        };
        match tokio::time::timeout(Duration::from_secs(20), wait).await {
            Ok(result) => result,
            Err(_) => {
                eprintln!("timed out waiting for {what}: {:?}", self.view.voice.watch);
                Err(Error::Timeout)
            }
        }
    }

    fn ask(&self, op: Op) {
        self.feed.voice(Command::Together(op));
    }
}

const FIRST: &str = "https://youtu.be/M7lc1UVf-VE";
const SECOND: &str = "https://soundcloud.com/forss/flickermood";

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
        _root: root,
        _profile: profile,
    })
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    use invid_core::watch::Session;
    let channel = fixture.channel.clone();
    let (first, second) = (fixture.clients[0].account, fixture.clients[1].account);
    let session = |v: &View| v.voice.watch.session.clone();
    let joined = |v: &View| v.voice.secured && v.voice.channel.as_deref() == Some(&channel);
    let mut a = connect(&fixture, 0).await?;
    a.feed.voice(Command::Join(channel.clone(), None));
    a.until("a in voice", joined).await?;
    let mut b = connect(&fixture, 1).await?;
    b.feed.voice(Command::Join(channel.clone(), None));
    b.until("b in voice", joined).await?;
    a.until("the server's Watch together", |v| v.voice.watch.can_start)
        .await?;
    b.until("b's Watch together", |v| {
        v.voice.watch.can_start && v.voice.watch.session.is_none()
    })
    .await?;

    // a starts a session: in control, the item playing from the start.
    let media = invid_core::watch::parse(FIRST).unwrap();
    a.ask(Op::Add {
        url: media.url.clone(),
        title: "First".into(),
    });
    let started = move |s: &Session| {
        s.controller_id == first
            && s.viewers == [first]
            && s.playing
            && s.current
                .as_ref()
                .is_some_and(|i| i.title == "First" && i.media_id == "M7lc1UVf-VE")
    };
    a.until("a's session", |v| session(v).is_some_and(|s| started(&s)))
        .await?;
    b.until("the session at b", |v| {
        session(v).is_some_and(|s| started(&s))
            && v.voice
                .watch
                .notices
                .iter()
                .any(|n| n.started && n.user == first && n.title == "First")
    })
    .await?;
    println!("Started");
    println!("{}", synced(&mut a, &mut b).await?);

    // Only the person in control adds.
    b.ask(Op::Add {
        url: media.url.clone(),
        title: "Not yours".into(),
    });
    b.until("the refusal", |v| {
        v.voice
            .watch
            .refusal
            .as_ref()
            .is_some_and(|r| r.words.contains("is in control"))
    })
    .await?;
    b.ask(Op::Join);
    a.until("b watching", |v| {
        session(v).is_some_and(|s| s.viewers == [first, second])
    })
    .await?;

    // Pause and seek reach the other viewer, with the position.
    a.ask(Op::Pause(5_000));
    b.until("paused at 5 s", |v| {
        session(v).is_some_and(|s| !s.playing && s.position_ms == 5_000)
            && v.voice.watch.position_now(0) == Some(5_000)
    })
    .await?;
    a.ask(Op::Seek(90_000));
    b.until("at 90 s", |v| {
        session(v).is_some_and(|s| s.position_ms == 90_000)
    })
    .await?;
    b.ask(Op::Play(1));
    b.until("b's play refused", |v| {
        v.voice
            .watch
            .refusal
            .as_ref()
            .is_some_and(|r| r.serial >= 2)
    })
    .await?;
    println!("Followed");

    // The queue: a second link waits, then a skip plays it.
    let next = invid_core::watch::parse(SECOND).unwrap();
    a.ask(Op::Add {
        url: next.url.clone(),
        title: "Second".into(),
    });
    b.until("queued", |v| {
        session(v).is_some_and(|s| s.queue.len() == 1 && s.queue[0].provider == "soundcloud")
    })
    .await?;
    a.ask(Op::Skip);
    b.until("skipped", |v| {
        session(v).is_some_and(|s| {
            s.queue.is_empty() && s.current.as_ref().is_some_and(|i| i.title == "Second")
        })
    })
    .await?;
    let item = session(&b.view).unwrap().current.unwrap().id;
    b.ask(Op::Ended(item));
    a.until("ended", |v| {
        session(v).is_some_and(|s| s.current.is_none() && !s.playing)
    })
    .await?;
    println!("Queued");

    // Control passes by hand, then to the earliest viewer when its holder
    // leaves; the last to leave ends the session.
    a.ask(Op::HandOver(second));
    b.until("b in control", |v| v.voice.watch.controller(second))
        .await?;
    b.ask(Op::Leave);
    a.until("a in control again", |v| {
        session(v).is_some_and(|s| s.controller_id == first && s.viewers == [first])
    })
    .await?;
    a.ask(Op::Leave);
    a.until("the end at a", |v| v.voice.watch.session.is_none())
        .await?;
    b.until("the end at b", |v| v.voice.watch.session.is_none())
        .await?;
    println!("Handed");

    // The person in control stops it for everyone. A server with
    // `watch.stop` ends the session at once. On an older one nothing plays,
    // the queue is empty and they are out; the last viewer leaving ends it.
    for title in ["One", "Two", "Three"] {
        a.ask(Op::Add {
            url: media.url.clone(),
            title: title.into(),
        });
    }
    a.until("a queue of two", |v| {
        session(v).is_some_and(|s| s.current.is_some() && s.queue.len() == 2)
    })
    .await?;
    b.ask(Op::Join);
    a.until("b watching again", |v| {
        session(v).is_some_and(|s| s.viewers == [first, second])
    })
    .await?;
    let refused = a.view.voice.watch.refusal.clone();
    let ends = a.view.community.server.has(invid_core::watch::STOP);
    for op in session(&a.view).unwrap().stop(ends) {
        a.ask(op);
    }
    let stopped = move |s: &Session| {
        s.current.is_none()
            && !s.playing
            && s.queue.is_empty()
            && s.viewers == [second]
            && s.controller_id == second
    };
    if ends {
        b.until("ended at b", |v| v.voice.watch.session.is_none())
            .await?;
    } else {
        b.until("stopped at b", |v| session(v).is_some_and(|s| stopped(&s)))
            .await?;
        a.until("stopped at a", |v| session(v).is_some_and(|s| stopped(&s)))
            .await?;
        b.ask(Op::Leave);
    }
    a.until("the end after a stop", |v| v.voice.watch.session.is_none())
        .await?;
    if a.view.voice.watch.refusal != refused {
        return Err(Error::Invalid);
    }
    println!("{}", if ends { "Ended" } else { "Stopped" });
    if a.view.community.server.has(invid_core::watch::TWITCH) {
        twitch(&mut a, &mut b, second).await?;
    } else {
        println!("NoTwitch");
    }
    a.feed.disconnect().await?;
    b.feed.disconnect().await
}

/// Asks watch.mjs to do `what`, and waits until it has.
fn asks(what: &str) {
    println!("{what}");
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line).expect("stdin");
    assert_eq!(line.trim(), "done");
}

/// On a server with `watch.twitch`: a live channel, a recording, and
/// someone (watch.mjs's) whose app declares nothing. `second` is b.
async fn twitch(a: &mut Peer, b: &mut Peer, second: u64) -> Result<(), Error> {
    use invid_core::{watch::Session, whisper::Plan};
    const LIVE: &str = "https://www.twitch.tv/some_body";
    const VIDEO: &str = "https://www.twitch.tv/videos/2345678901";
    let session = |v: &View| v.voice.watch.session.clone();
    let add = |link: &str| Op::Add {
        url: invid_core::watch::parse(link).unwrap().url,
        title: "On Twitch".into(),
    };
    let current = |s: &Session, media: &str| {
        (s.current.as_ref()).is_some_and(|i| i.provider == "twitch" && i.media_id == media)
    };
    let live = |s: &Session| current(s, "channel/some_body");
    a.ask(add(LIVE));
    b.until("the channel at b", |v| session(v).is_some_and(|s| live(&s)))
        .await?;
    b.ask(Op::Join);
    b.until("b watching it", |v| {
        session(v).is_some_and(|s| s.watching(second))
    })
    .await?;
    // It plays and pauses, always at 0; a seek is taken and changes nothing.
    let seen = b.view.voice.watch.syncs;
    b.until("a sync of it", |v| v.voice.watch.syncs > seen)
        .await?;
    if b.view.voice.watch.position_now(local_ms()) != Some(0) {
        return Err(Error::Invalid);
    }
    a.ask(Op::Seek(90_000));
    for (op, playing) in [(Op::Pause(5_000), false), (Op::Play(7_000), true)] {
        a.ask(op);
        b.until("the channel paused, then playing", |v| {
            session(v).is_some_and(|s| live(&s) && s.playing == playing && s.position_ms == 0)
        })
        .await?;
    }
    // b takes no whispers now: everything it can do is declared again, and
    // without `watch.twitch` b would be out of the session.
    let caps = |v: &View| -> Vec<String> {
        (v.members.iter().find(|m| m.id == second)).map_or_else(Vec::new, |m| m.caps.clone())
    };
    let has = |v: &View, cap: &str| caps(v).iter().any(|c| c == cap);
    if !has(&a.view, "whisper") || !has(&a.view, "watch.twitch") {
        return Err(Error::Invalid);
    }
    b.feed.voice(Command::Whispers(Plan {
        lists: Vec::new(),
        allow: false,
    }));
    a.until("b's choice", |v| !has(v, "whisper")).await?;
    if !has(&a.view, "watch.twitch") || !session(&a.view).is_some_and(|s| s.watching(second)) {
        return Err(Error::Invalid);
    }
    println!("Live");

    // Offline: b's app says so, and the recording queued plays.
    a.ask(add(VIDEO));
    b.until("the recording queued", |v| {
        session(v).is_some_and(|s| s.queue.len() == 1)
    })
    .await?;
    b.ask(Op::Ended(session(&b.view).unwrap().current.unwrap().id));
    let recording = |s: &Session| current(s, "video/2345678901");
    b.until("the recording", |v| {
        session(v).is_some_and(|s| recording(&s) && s.playing)
    })
    .await?;
    a.ask(Op::Seek(90_000));
    b.until("the recording at 90 s", |v| {
        session(v).is_some_and(|s| recording(&s) && s.position_ms == 90_000)
    })
    .await?;
    if !(b.view.voice.watch.position_now(local_ms())).is_some_and(|at| at >= 90_000) {
        return Err(Error::Invalid);
    }
    a.ask(Op::Stop);
    b.until("the end", |v| session(v).is_none()).await?;
    println!("Recording");

    // Someone with an older app is in the channel: they can't add a Twitch
    // link, nor join a session with one.
    asks("Old app in");
    a.ask(add(LIVE));
    b.until("the channel again", |v| {
        session(v).is_some_and(|s| live(&s))
    })
    .await?;
    asks("Old app joins");
    a.ask(Op::Stop);
    b.until("the end again", |v| session(v).is_none()).await?;
    // They watch a YouTube video: a Twitch link is refused in their name.
    b.ask(add(FIRST));
    b.until("b's session", |v| session(v).is_some()).await?;
    asks("Old app watches");
    b.until("them watching", |v| {
        // Who they are comes with `presence`, a moment after.
        session(v).is_some_and(|s| s.viewers.len() == 2) && v.name_of(14).is_some()
    })
    .await?;
    let before = b.view.voice.watch.refusal.as_ref().map_or(0, |r| r.serial);
    b.ask(add(LIVE));
    b.until("the refusal", |v| {
        (v.voice.watch.refusal.as_ref()).is_some_and(|r| r.serial > before)
    })
    .await?;
    let words = b.view.voice.watch.refusal.clone().unwrap().words;
    if words != "probe14 needs to update Invid to watch this." {
        eprintln!("{words}");
        return Err(Error::Invalid);
    }
    println!("Named");
    Ok(())
}

fn local_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// On a server with `watch.sync`: the sync reaches b while a's item plays,
/// both agree where playback is, and b's player, knocked 2 s
/// ahead (the item has only just started), is brought back after a sync,
/// by a jump (no speeds offered) or a quarter slower (YouTube's speeds). "Unsynced" on older servers.
async fn synced(a: &mut Peer, b: &mut Peer) -> Result<&'static str, Error> {
    use invid_core::watch::{Action, Follow, Report, SETTLE_MS, SYNC};
    if !a.view.community.server.has(SYNC) {
        return Ok("Unsynced");
    }
    let seen = b.view.voice.watch.syncs;
    b.until("a watch.sync", |v| v.voice.watch.syncs > seen)
        .await?;
    let now = local_ms();
    let (at_a, at_b) = (
        a.view.voice.watch.position_now(now).unwrap_or(0),
        b.view.voice.watch.position_now(now).unwrap_or(0),
    );
    if at_a.abs_diff(at_b) > 250 {
        eprintln!("a at {at_a} ms, b at {at_b} ms");
        return Err(Error::Invalid);
    }
    // b's player is 2 s ahead of where the sync says playback is.
    let expected = b.view.voice.watch.position_now(local_ms()).unwrap_or(0);
    let ahead = Report {
        ms: expected + 2_000,
        playing: true,
        buffering: false,
    };
    let youtube = [25, 50, 75, 100, 125, 150, 175, 200];
    let nudged = Follow::new(0).heard(SETTLE_MS, ahead, true, expected, &youtube, false);
    let mut follow = Follow::new(0);
    let Action::Seek(to) = follow.heard(SETTLE_MS, ahead, true, expected, &[], false) else {
        return Err(Error::Invalid);
    };
    if nudged != Action::Rate(75) || to != expected {
        eprintln!("{nudged:?} {to} {expected}");
        return Err(Error::Invalid);
    }
    // The jump held: at the next sync b's player, running since, is on time.
    let jumped = std::time::Instant::now();
    let seen = b.view.voice.watch.syncs;
    b.until("the next watch.sync", |v| v.voice.watch.syncs > seen)
        .await?;
    let ran = jumped.elapsed().as_millis() as u64;
    let expected = b.view.voice.watch.position_now(local_ms()).unwrap_or(0);
    let on_time = Report {
        ms: to + ran,
        playing: true,
        buffering: false,
    };
    let after = follow.heard(SETTLE_MS * 2, on_time, true, expected, &[], false);
    if after != Action::None {
        eprintln!("{after:?}: player {} ms, shared {expected} ms", to + ran);
        return Err(Error::Invalid);
    }
    Ok("Synced")
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let mut input = String::new();
    io::stdin().lock().read_line(&mut input).expect("stdin");
    let fixture: Fixture = serde_json::from_str(input.trim()).expect("invalid fixture");
    match run(fixture).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
