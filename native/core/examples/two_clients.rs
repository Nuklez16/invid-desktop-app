//! Two native clients through the native server, as two people would use
//! it: both connect, join one voice channel, talk in a text channel, one
//! mutes, and after the server restarts both come back by themselves, to
//! the same channel, still talking. Then one quits and launches again and
//! is back in the channel; launches again while its old
//! connection lingers and is back too; and a second device of the same
//! account, launching, leaves voice with the first. Driven by tests/two_clients.mjs, which
//! restarts the server when this says "Restart". Protected test identities
//! and passes from a disposable issuer come over stdin; nothing here
//! weakens a check. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    migration::NativeProfile,
    moderation::Keep,
    session::{Error, Feed, Update, View},
    text::Content,
    voice::Command,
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
    /// The voice channel both join.
    voice: String,
    /// The text channel they talk in.
    text: String,
    clients: Vec<Client>,
}

#[derive(Deserialize)]
struct Client {
    account: u64,
    /// The device this client is, when the account has more than one.
    #[serde(default)]
    device: Option<u8>,
    /// One pass for each sign-in, in order.
    passes: Vec<String>,
}

struct Peer {
    feed: Feed,
    view: View,
    reconnects: u32,
    root: Arc<tempfile::TempDir>,
    profile: Arc<NativeProfile>,
    passes: Arc<Mutex<std::vec::IntoIter<String>>>,
}

impl Peer {
    /// The first view within `seconds` that satisfies `done`.
    async fn until(
        &mut self,
        what: &str,
        seconds: u64,
        done: impl Fn(&View) -> bool,
    ) -> Result<(), Error> {
        let wait = async {
            while !done(&self.view) {
                match self.feed.next().await {
                    Some(Update::Ready(view)) => {
                        // Told by the session itself: while the other peer is
                        // waited for, "reconnecting" may pass unseen.
                        if view.voice.connection != self.view.voice.connection {
                            self.reconnects += 1;
                        }
                        self.view = view;
                    }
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
                eprintln!(
                    "timed out waiting for {what}: elsewhere {:?}, {:?} {:?} {:?}",
                    self.view.community.elsewhere,
                    (self.view.members.iter())
                        .map(|m| (m.id, m.devices, &m.channel_id, m.muted))
                        .collect::<Vec<_>>(),
                    self.view.voice,
                    self.view.text.notice
                );
                Err(Error::Timeout)
            }
        }
    }
}

/// Whether the open channel shows `body` from `author`, decrypted and verified.
fn shows(view: &View, author: u64, body: &str) -> bool {
    view.text.messages.iter().any(|m| {
        m.author_id == author
            && m.content
                == Content::Text {
                    body: body.into(),
                    verified: true,
                    attachments: 0,
                }
    })
}

/// A new client, connecting as `launch` does.
async fn connect(
    fixture: &Fixture,
    index: usize,
    back: Option<Option<String>>,
) -> Result<Peer, Error> {
    let client = &fixture.clients[index];
    let saved = json!([{"host":"127.0.0.1","name":"Test","port":fixture.port,
        "serverId":fixture.server,"pin":fixture.pin}])
    .to_string();
    let root = tempfile::tempdir().unwrap();
    // One device for each account: a device ID belongs to whoever registered it.
    let id = B64.encode([client.device.unwrap_or(client.account as u8); 16]);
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
    launch(
        fixture,
        client.account,
        Arc::new(root),
        profile,
        passes,
        back,
    )
    .await
}

/// Opens a session as the application does: every connection signs in with
/// a fresh pass. With `back`, as a launch going back to that voice channel.
async fn launch(
    fixture: &Fixture,
    account: u64,
    root: Arc<tempfile::TempDir>,
    profile: Arc<NativeProfile>,
    passes: Arc<Mutex<std::vec::IntoIter<String>>>,
    back: Option<Option<String>>,
) -> Result<Peer, Error> {
    let server = fixture.server.clone();
    let (source, tickets) = (profile.clone(), passes.clone());
    let login = move || {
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
    };
    let mut feed = match back {
        Some(channel) => Feed::open_on_launch(channel, login),
        None => Feed::open(login),
    };
    let view = loop {
        match feed.next().await {
            Some(Update::Ready(view)) => break view,
            Some(Update::Synchronising) => {}
            Some(Update::Ended(error)) => return Err(error),
            _ => return Err(Error::Invalid),
        }
    };
    Ok(Peer {
        feed,
        view,
        reconnects: 0,
        root,
        profile,
        passes,
    })
}

async fn run(
    fixture: Fixture,
    mut go: tokio::sync::mpsc::UnboundedReceiver<String>,
) -> Result<(), Error> {
    let (voice, text) = (fixture.voice.clone(), fixture.text.clone());
    let (first, second) = (fixture.clients[0].account, fixture.clients[1].account);
    let together = |other: u64| {
        let voice = voice.clone();
        move |v: &View| {
            v.voice.secured
                && v.voice.channel.as_deref() == Some(&voice)
                && (v.members.iter())
                    .any(|m| m.id == other && m.channel_id.as_deref() == Some(&voice))
        }
    };
    let opened = |v: &View| v.text.channel.as_deref() == Some(&text) && !v.text.loading;

    // Connect and join.
    let mut a = connect(&fixture, 0, None).await?;
    let mut b = connect(&fixture, 1, None).await?;
    // Chosen while connected: the lines so far are kept too.
    (a.profile.set_server_log_keep(Keep::AllTime))
        .map_err(|_| Error::Credential)?
        .await
        .map_err(|_| Error::Credential)?;
    a.feed.voice(Command::Join(voice.clone(), None));
    b.feed.voice(Command::Join(voice.clone(), None));
    a.until("b in the group", 30, together(second)).await?;
    b.until("a in the group", 30, together(first)).await?;
    println!("Joined");

    // Chat, end to end encrypted, both ways.
    for peer in [&mut a, &mut b] {
        peer.feed.voice(Command::OpenText(text.clone()));
        peer.until("the text channel", 20, opened).await?;
    }
    a.feed.voice(Command::SendText {
        channel: text.clone(),
        body: "hello from a".into(),
    });
    b.until("a's message", 60, |v| shows(v, first, "hello from a"))
        .await?;
    b.feed.voice(Command::SendText {
        channel: text.clone(),
        body: "hi from b".into(),
    });
    a.until("b's message", 60, |v| shows(v, second, "hi from b"))
        .await?;
    println!("Talked");

    // Mute reaches the other person through the server.
    a.feed.voice(Command::State {
        muted: true,
        deafened: false,
    });
    a.until("own mute", 20, |v| v.voice.muted).await?;
    b.until("a's mute", 20, |v| {
        v.members.iter().any(|m| m.id == first && m.muted)
    })
    .await?;
    println!("Muted");

    // The server restarts. Each client loses its session, reconnects with
    // a fresh pass and returns to the channel by itself.
    println!("Restart");
    if go.recv().await.as_deref() != Some("restarted") {
        return Err(Error::Invalid);
    }
    let back = |other: u64| together(other);
    // Followed side by side: one may lose and win back its session while
    // the other is waited for.
    let (lost_a, lost_b) = (a.view.voice.connection, b.view.voice.connection);
    let (a_back, b_back) = (back(second), back(first));
    tokio::try_join!(
        a.until("the channel again", 90, |v| {
            v.voice.connection != lost_a && a_back(v)
        }),
        b.until("the channel again", 90, |v| {
            v.voice.connection != lost_b && b_back(v)
        }),
    )?;
    if a.reconnects == 0 || b.reconnects == 0 {
        eprintln!("no reconnect seen: {} {}", a.reconnects, b.reconnects);
        return Err(Error::Invalid);
    }
    // The mute came back with the session, for both.
    a.until("own mute again", 20, |v| v.voice.muted).await?;
    b.until("a's mute again", 20, |v| {
        v.members.iter().any(|m| m.id == first && m.muted)
    })
    .await?;
    println!("Reconnected");

    // And the conversation goes on, with what was said before still there.
    for peer in [&mut a, &mut b] {
        peer.feed.voice(Command::OpenText(text.clone()));
        peer.until("the text channel again", 30, |v| {
            opened(v) && shows(v, first, "hello from a") && shows(v, second, "hi from b")
        })
        .await?;
    }
    b.feed.voice(Command::SendText {
        channel: text.clone(),
        body: "still here".into(),
    });
    a.until("b's message after the restart", 60, |v| {
        shows(v, second, "still here")
    })
    .await?;

    // Quit and launch again. The shell saved the place while connected
    // (VoiceSession::remember); the new launch finds it and goes back to
    // the same channel.
    a.profile
        .save_resume(Some((0, Some(&voice), Some("Lounge"))))
        .map_err(|_| Error::Credential)?;
    let (root, passes) = (a.root.clone(), a.passes.clone());
    a.feed.disconnect().await?;
    drop(a.profile);
    b.until("a gone", 20, |v| {
        !(v.members.iter()).any(|m| m.id == first && m.channel_id.is_some())
    })
    .await?;
    let profile = Arc::new(NativeProfile::open(root.path()).map_err(|_| Error::Credential)?);
    let target = profile.startup_target().ok_or(Error::Invalid)?;
    if (target.index, target.channel_id.as_deref()) != (0, Some(voice.as_str())) {
        return Err(Error::Invalid);
    }
    let mut a = launch(
        &fixture,
        first,
        root,
        profile,
        passes,
        Some(target.channel_id),
    )
    .await?;
    a.until("the channel after launching", 30, together(second))
        .await?;
    println!("Back");

    // The Server log kept on this computer: the earlier session's lines are
    // there, its drop and reconnect among them, apart from this session's.
    let kept = (a.profile.saved_server_log(&fixture.server, first).await)
        .map_err(|_| Error::Credential)?;
    let lines = |current: bool| -> Vec<String> {
        (kept.iter().filter(|l| l.current == current))
            .map(|l| l.entry.line(first))
            .collect()
    };
    let (earlier, now) = (lines(false), lines(true));
    let count =
        |lines: &[String], start: &str| lines.iter().filter(|l| l.starts_with(start)).count();
    if count(&earlier, "Connected to ") != 1
        || count(&earlier, "Reconnecting (attempt ") != 1
        || count(&earlier, "Reconnected to ") != 1
        || !earlier.iter().any(|l| l.contains(" joined "))
        || count(&now, "Connected to ") != 1
        || count(&now, "Reconnected to ") != 0
    {
        eprintln!("the kept log: {earlier:#?} now {now:#?}");
        return Err(Error::Invalid);
    }
    // The other person's app keeps nothing, as nobody asked it to.
    let theirs = (b.profile.saved_server_log(&fixture.server, second).await)
        .map_err(|_| Error::Credential)?;
    if !theirs.is_empty() || b.root.path().join("native-server-logs-v1").exists() {
        return Err(Error::Invalid);
    }
    println!("Kept");

    // Launch again while the old connection lingers (the app was killed and
    // the server hasn't noticed): the server lists this person in voice
    // until it replaces that connection, and that is not another device.
    let mut old = a;
    let mut a = launch(
        &fixture,
        first,
        old.root.clone(),
        old.profile.clone(),
        old.passes.clone(),
        Some(Some(voice.clone())),
    )
    .await?;
    a.until("the channel past the old connection", 30, together(second))
        .await?;
    if !matches!(
        old.until("replaced", 20, |_| false).await,
        Err(Error::Replaced)
    ) {
        return Err(Error::Invalid);
    }
    println!("Replaced");

    // The same account's other device launches going back to the channel:
    // it stays out, and the first keeps voice.
    let mut other = connect(&fixture, 2, Some(Some(voice.clone()))).await?;
    other
        .until("the member list to settle", 10, |v| !v.voice.back.pending)
        .await?;
    if other.view.voice.channel.is_some() || other.view.voice.joining {
        eprintln!("the other device took voice: {:?}", other.view.voice);
        return Err(Error::Invalid);
    }
    a.until("still in voice", 5, together(second)).await?;
    println!("Elsewhere");

    // Voice moves to it, and mute with it: its buttons follow the first
    // device until then, it comes in muted though it never was, and the
    // first shows what it does next and gets its own mute back at the end.
    let mute = |muted| Command::State {
        muted,
        deafened: false,
    };
    a.feed.voice(mute(true));
    a.until("own mute, as the server lists it", 20, |v| {
        v.voice.muted && v.members.iter().any(|m| m.id == first && m.muted)
    })
    .await?;
    other
        .until("the first device's mute", 20, |v| {
            v.community.elsewhere.is_some() && v.voice.muted
        })
        .await?;
    other.feed.voice(mute(false));
    other
        .until("why it can't be changed here", 20, |v| {
            v.voice.muted && v.voice.notice.is_some()
        })
        .await?;
    other.feed.voice(Command::Join(voice.clone(), None));
    let moved = together(second);
    other
        .until("voice, still muted", 30, |v| moved(v) && v.voice.muted)
        .await?;
    a.until("voice on the other device", 20, |v| {
        v.voice.channel.is_none() && v.community.elsewhere.is_some() && v.voice.muted
    })
    .await?;
    other.feed.voice(mute(false));
    b.until("the unmute", 20, |v| {
        v.members.iter().any(|m| m.id == first && !m.muted)
    })
    .await?;
    a.until("the other device's unmute", 20, |v| !v.voice.muted)
        .await?;
    other.feed.voice(Command::Leave);
    a.until("its own mute again", 20, |v| {
        v.community.elsewhere.is_none() && v.voice.muted
    })
    .await?;
    println!("Moved");
    for peer in [a, b, other] {
        peer.feed.disconnect().await?;
    }
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let stdin = io::stdin();
    let mut line = Zeroizing::new(String::new());
    stdin.lock().read_line(&mut line).unwrap();
    let fixture = serde_json::from_str(&line).expect("invalid fixture");
    drop(line);
    // The harness's go-aheads, read beside the runtime.
    let (said, go) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for word in stdin.lock().lines().map_while(Result::ok) {
            if said.send(word.trim().to_owned()).is_err() {
                break;
            }
        }
    });
    match run(fixture, go).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
