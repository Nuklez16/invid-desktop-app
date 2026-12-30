//! Integration fixture for the sibling server repository: native clients
//! with protected test identities exchange encrypted text in one channel.
//! Two open it and talk through the live MLS group and the archive; a third
//! arrives later and reads the history once a member shares the keys
//! (`e2ee.need`); after the harness removes that device, the server asks a
//! member for a new epoch (`e2ee.rekey`) and the next message uses it.
//! The fixture is the first line of stdin; later lines are the harness's
//! go-aheads. Credentials come from a disposable issuer. Never print a
//! ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    migration::NativeProfile,
    session::{Error, Feed, Update, View},
    text::{
        Action, Content, MediaKind, NewPoll, Post, Sending, Show, Threads, VoiceInfo, VoiceUpload,
        Write,
    },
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
    channel: String,
    archive: String,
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
    synced: u32,
}

impl Peer {
    /// Change the notification settings and wait until the session has
    /// applied them, so messages sent next are judged by the new ones. A
    /// search with an unknown filter is handled after them and answers at
    /// once.
    async fn notify(
        &mut self,
        settings: invid_core::voice_settings::ServerNotify,
    ) -> Result<(), Error> {
        self.synced += 1;
        let marker = format!("has:applied{}", self.synced);
        self.feed.voice(Command::Notify(settings));
        self.feed.voice(Command::Search(marker.clone()));
        self.until("notification settings applied", 20, |v| {
            v.text.search.query == marker && v.text.search.error.is_some()
        })
        .await?;
        self.feed.voice(Command::ClearSearch);
        self.until("search cleared", 20, |v| v.text.search.query.is_empty())
            .await
    }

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
                    Some(Update::Ready(view)) => self.view = view,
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
                eprintln!("timed out waiting for {what}: {:?}", self.view.text);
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

fn opened(view: &View, channel: &str) -> bool {
    view.text.channel.as_deref() == Some(channel) && !view.text.loading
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
        _root: root,
        _profile: profile,
        synced: 0,
    })
}

async fn run(fixture: Fixture, mut go: impl FnMut() -> String) -> Result<(), Error> {
    let channel = fixture.channel.clone();
    let (first, second) = (fixture.clients[0].account, fixture.clients[1].account);
    let mut a = connect(&fixture, 0).await?;
    let archive = &fixture.archive;
    a.feed.voice(Command::OpenText(archive.clone()));
    a.until("first history page", 20, |v| opened(v, archive))
        .await?;
    assert!(a.view.text.has_before);
    assert_eq!(a.view.text.last_read, 17);
    assert_eq!(a.view.text.messages.len(), 50);
    a.feed.voice(Command::OlderText(archive.clone()));
    a.until("oldest page", 20, |v| {
        v.text.messages.len() == 53 && !v.text.has_before
    })
    .await?;
    assert!(
        a.view
            .text
            .messages
            .iter()
            .enumerate()
            .all(|(i, m)| m.id == i as u64 + 1)
    );
    a.feed.voice(Command::MarkRead(archive.clone(), 53));
    a.until("read marker", 20, |v| v.text.last_read == 53)
        .await?;
    let mut b = connect(&fixture, 1).await?;
    // Straight to a message further back than the first page, then to one
    // that isn't there.
    let show = |message, number| {
        Command::ShowText(Show {
            channel: archive.clone(),
            parent: None,
            message,
            number,
        })
    };
    b.feed.voice(show(2, 1));
    b.until("a message far back", 20, |v| v.text.reached == 1)
        .await?;
    assert!(opened(&b.view, archive) && b.view.text.messages.iter().any(|m| m.id == 2));
    assert_eq!(b.view.text.messages.len(), 53);
    b.feed.voice(show(999_999, 2));
    b.until("a message that isn't there", 20, |v| v.text.reached == 2)
        .await?;
    for peer in [&mut a, &mut b] {
        peer.feed.voice(Command::OpenText(channel.clone()));
        peer.until("the empty channel", 20, |v| opened(v, &channel))
            .await?;
        assert!(peer.view.text.messages.is_empty());
    }
    a.feed.voice(Command::SendText {
        channel: channel.clone(),
        body: "x".repeat(4001),
    });
    a.until("oversized write refused", 20, |v| {
        v.text.completed == 1 && !v.text.write_ok && v.text.notice.is_some()
    })
    .await?;
    // The first message makes epoch 1 and the channel's live group.
    a.feed.voice(Command::SendText {
        channel: channel.clone(),
        body: "hello from a".into(),
    });
    b.until("a's message", 60, |v| shows(v, first, "hello from a"))
        .await?;
    a.until("a's own message", 20, |v| {
        shows(v, first, "hello from a") && !v.text.sending
    })
    .await?;
    assert_eq!(a.view.text.notice, None);
    assert!(a.view.text.write_ok);
    assert!(!a.view.text.badges.contains_key(&channel));
    assert_eq!(b.view.text.badges[&channel].unread, 1);
    assert!(b.view.text.badges[&channel].alert.is_none());
    let original = a.view.text.messages[0].id;
    b.feed.voice(Command::WriteText(
        channel.clone(),
        "reply from b ✓ <@11>".into(),
        Write::Reply(original),
    ));
    a.until("b's reply", 60, |v| {
        shows(v, second, "reply from b ✓ <@11>")
    })
    .await?;
    assert_eq!(a.view.text.messages[1].reply_to, Some(original));
    let tagged = a.view.text.messages[1].id;
    assert_eq!(a.view.text.badges[&channel].mentions, 1);
    assert_eq!(a.view.text.badges[&channel].alert, Some(tagged));
    a.feed.voice(Command::MarkRead(channel.clone(), tagged));
    a.until("read clears badge", 20, |v| {
        v.text.last_read == tagged && !v.text.badges.contains_key(&channel)
    })
    .await?;
    a.feed.voice(Command::WriteText(
        channel.clone(),
        "edited by a".into(),
        Write::Edit(original),
    ));
    b.until("verified edit", 30, |v| {
        shows(v, first, "edited by a") && v.text.messages[0].edited
    })
    .await?;
    b.feed.voice(Command::ActText(
        channel.clone(),
        original,
        Action::Reaction {
            emoji: "👍".into(),
            add: true,
        },
    ));
    a.until("reaction", 20, |v| {
        v.text.messages[0]
            .reactions
            .iter()
            .any(|(e, n, _)| e == "👍" && *n == 1)
    })
    .await?;
    // Who reacted, for the reaction's tooltip.
    assert_eq!(a.view.text.messages[0].reactors, [vec![second]]);
    assert!(
        a.view.text.messages[1]
            .quote
            .as_ref()
            .is_some_and(|q| q.words.ends_with("edited by a"))
    );
    a.feed.voice(Command::ActText(
        channel.clone(),
        original,
        Action::Pin(true),
    ));
    b.until("pinned", 20, |v| v.text.messages[0].pinned).await?;
    b.feed.voice(Command::TextPins(channel.clone(), true));
    b.until("list", 20, |v| {
        v.text
            .pins
            .as_ref()
            .is_some_and(|p| p.len() == 1 && p[0].id == original)
    })
    .await?;
    a.feed.voice(Command::ActText(
        channel.clone(),
        original,
        Action::Pin(false),
    ));
    b.until("unpin", 20, |v| {
        v.text.pins.as_ref().is_some_and(|p| p.is_empty())
    })
    .await?;

    // The server's own emoji: listed on joining, and its picture opens.
    let topkek = b
        .view
        .community
        .emojis
        .iter()
        .find(|e| e.name == "topkek")
        .expect("the server's emoji is listed")
        .id
        .clone();
    let (command, answer) = Command::picture(invid_core::text::ServerPicture::Emoji(topkek));
    b.feed.voice(command);
    let picture = tokio::time::timeout(Duration::from_secs(30), answer)
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Transport)?
        .expect("the emoji's picture decodes");
    assert!(picture.width > 0 && picture.height > 0);

    // Polls: in plain text on the server, with who chose what.
    assert!(a.view.text.can_poll);
    a.feed.voice(Command::Poll(
        channel.clone(),
        NewPoll {
            question: "Which map?".into(),
            answers: vec!["Harbour".into(), "Foundry".into()],
            multi: false,
            hours: 1,
        },
    ));
    b.until("the poll", 30, |v| {
        v.text
            .messages
            .iter()
            .any(|m| m.poll.as_ref().is_some_and(|p| p.question == "Which map?"))
    })
    .await?;
    let poll = b
        .view
        .text
        .messages
        .iter()
        .find(|m| m.poll.is_some())
        .unwrap()
        .clone();
    assert_eq!(poll.author_id, first);
    assert_eq!(poll.content, Content::Unencrypted("Which map?".into()));
    let ends = poll.poll.as_ref().unwrap().ends_at;
    assert!(ends > poll.created_at && ends - poll.created_at <= 3_600_000 + 5_000);
    b.feed.voice(Command::ActText(
        channel.clone(),
        poll.id,
        Action::Vote(vec![1]),
    ));
    let voted = |v: &View, answer: usize, who: &[u64]| {
        v.text.messages.iter().any(|m| {
            m.poll
                .as_ref()
                .is_some_and(|p| p.answers.get(answer).is_some_and(|x| x.voters == who))
        })
    };
    a.until("b's vote", 20, |v| voted(v, 1, &[second])).await?;
    b.feed.voice(Command::ActText(
        channel.clone(),
        poll.id,
        Action::Vote(vec![0]),
    ));
    a.until("b's changed vote", 20, |v| {
        voted(v, 0, &[second]) && voted(v, 1, &[])
    })
    .await?;
    // One answer only: two are refused, and the vote stands.
    b.feed.voice(Command::ActText(
        channel.clone(),
        poll.id,
        Action::Vote(vec![0, 1]),
    ));
    b.until("refused double vote", 20, |v| v.text.notice.is_some())
        .await?;
    a.feed
        .voice(Command::ActText(channel.clone(), poll.id, Action::EndPoll));
    b.until("the poll closed", 20, |v| {
        v.text
            .messages
            .iter()
            .any(|m| m.poll.as_ref().is_some_and(|p| p.ended) && voted(v, 0, &[second]))
    })
    .await?;
    b.feed.voice(Command::ActText(
        channel.clone(),
        poll.id,
        Action::Vote(Vec::new()),
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    a.until("a closed poll keeps its votes", 5, |v| {
        voted(v, 0, &[second])
    })
    .await?;

    // A voice message: Ogg Opus with its length and waveform, sealed with
    // the attachment's details.
    let mut ogg = b"OggS".to_vec();
    ogg.resize(600, 7);
    a.feed.voice(Command::SendVoice(
        channel.clone(),
        Write::New,
        VoiceUpload {
            ogg,
            info: VoiceInfo {
                duration_ms: 3_400,
                waveform: vec![10, 60, 100],
            },
        },
    ));
    b.until("the voice message", 60, |v| {
        v.text.messages.iter().any(|m| {
            m.author_id == first
                && m.attachments.first().is_some_and(|x| {
                    x.kind == MediaKind::Audio
                        && x.voice
                            == Some(VoiceInfo {
                                duration_ms: 3_400,
                                waveform: vec![10, 60, 100],
                            })
                })
        })
    })
    .await?;
    // The server takes eight messages a member in ten seconds; let a's
    // window clear so the checks below aren't refused as spam.
    tokio::time::sleep(Duration::from_secs(11)).await;
    println!("Exchanged");

    // A newcomer has no wrap for epoch 1: a member shares it on request.
    let mut c = connect(&fixture, 2).await?;
    c.feed.voice(Command::OpenText(channel.clone()));
    c.until("the history, shared", 90, |v| {
        shows(v, first, "edited by a") && shows(v, second, "reply from b ✓ <@11>")
    })
    .await?;
    a.feed
        .voice(Command::ActText(channel.clone(), original, Action::Delete));
    b.until("deleted", 20, |v| {
        v.text.messages[0].content == Content::Deleted
    })
    .await?;
    println!("Shared");
    c.feed.disconnect().await?;
    // The harness removes the newcomer's device; the server asks a member
    // still here for a new epoch, which the next message uses.
    assert_eq!(go(), "removed");
    tokio::time::sleep(Duration::from_secs(3)).await;
    a.feed.voice(Command::SendText {
        channel: channel.clone(),
        body: "after the rekey".into(),
    });
    b.until("the message after the rekey", 60, |v| {
        shows(v, first, "after the rekey")
    })
    .await?;
    let origin = b.view.text.messages.last().unwrap().id;
    a.feed.voice(Command::Threads(
        channel.clone(),
        Threads::Create("Side topic".into(), Some(origin)),
    ));
    a.until("thread creation", 20, |v| {
        v.text
            .threads
            .as_ref()
            .is_some_and(|ts| ts.len() == 1 && ts[0].origin_id == Some(origin))
    })
    .await?;
    let child = a.view.text.threads.as_ref().unwrap()[0].id.clone();
    b.feed
        .voice(Command::Threads(channel.clone(), Threads::List(false)));
    b.until("thread listing", 20, |v| {
        v.text
            .threads
            .as_ref()
            .is_some_and(|ts| ts.len() == 1 && ts[0].id == child)
    })
    .await?;
    for peer in [&mut a, &mut b] {
        peer.feed.voice(Command::OpenText(child.clone()));
        peer.until("open child", 20, |v| {
            opened(v, &child) && v.text.parent.as_ref() == Some(&channel)
        })
        .await?;
        assert!(peer.view.text.messages.is_empty());
    }
    a.feed.voice(Command::SendText {
        channel: child.clone(),
        body: "child message".into(),
    });
    a.until("thread send", 20, |v| v.text.completed == 1)
        .await?;
    assert!(a.view.text.write_ok, "{:?}", a.view.text.notice);
    b.until("thread message", 20, |v| shows(v, first, "child message"))
        .await?;
    assert!(a.view.text.can_manage && a.view.text.started_thread);
    assert!(!b.view.text.can_manage && !b.view.text.started_thread);
    for (lock, archive) in [(true, false), (true, true), (false, true), (false, false)] {
        let action = if b.view.text.thread.as_ref().unwrap().locked != lock {
            Threads::Lock(lock)
        } else {
            Threads::Archive(archive)
        };
        a.feed.voice(Command::Threads(child.clone(), action));
        b.until("live thread status", 20, |v| {
            v.text
                .thread
                .as_ref()
                .is_some_and(|t| t.locked == lock && t.archived == archive)
        })
        .await?;
    }
    let files = tempfile::tempdir().unwrap();
    let sample=base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=").unwrap();
    let input = files.path().join("private-name.png");
    std::fs::write(&input, &sample).unwrap();
    assert!(a.view.text.can_attach);
    a.feed.voice(Command::Attach(
        child.clone(),
        "attached".into(),
        Write::New,
        vec![input],
    ));
    a.until("attachment send", 30, |v| v.text.completed == 2)
        .await?;
    assert!(a.view.text.write_ok, "{:?}", a.view.text.notice);
    b.until("verified attachment", 20, |v| {
        v.text
            .messages
            .last()
            .is_some_and(|m| !m.filenames.is_empty())
    })
    .await?;
    let message_id = b.view.text.messages.last().unwrap().id;
    a.feed.voice(Command::WriteText(
        child.clone(),
        "new caption".into(),
        Write::Edit(message_id),
    ));
    b.until("attachment after edit", 20, |v| {
        v.text
            .messages
            .last()
            .is_some_and(|m| m.edited && m.id == message_id && m.filenames == ["attachment.png"])
    })
    .await?;
    let message = b.view.text.messages.last().unwrap();
    let output = files.path().join("download.png");
    b.feed.voice(Command::SaveAttachment(
        child.clone(),
        message.id,
        0,
        output.clone(),
    ));
    b.until("saved attachment", 20, |v| {
        !v.text.saving && v.text.notice.is_some()
    })
    .await?;
    assert_eq!(b.view.text.notice.as_deref(), Some("Attachment saved."));
    assert_eq!(std::fs::read(output).unwrap(), sample);
    // Shown inline: described, then decrypted in memory and decoded.
    let message = b.view.text.messages.last().unwrap();
    assert_eq!(message.attachments.len(), 1);
    let described = &message.attachments[0];
    assert_eq!(
        (
            described.kind,
            described.mime.as_str(),
            described.size,
            described.name.as_str()
        ),
        (
            MediaKind::Image,
            "image/png",
            sample.len(),
            "private-name.png"
        )
    );
    let (command, answer) = Command::media(child.clone(), message.id, 0);
    b.feed.voice(command);
    let media = tokio::time::timeout(Duration::from_secs(30), answer)
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Transport)?
        .expect("the attachment opens in memory");
    assert_eq!(media.kind, MediaKind::Image);
    assert_eq!(media.bytes.as_slice(), sample.as_slice());
    let picture = media.picture.as_ref().expect("a decoded picture");
    assert_eq!((picture.width, picture.height), (1, 1));
    let attached_id = message.id;
    let (command, answer) = Command::media(child.clone(), message.id, 1);
    b.feed.voice(command);
    assert!(answer.await.unwrap().is_err());
    b.feed.voice(Command::OpenText(channel.clone()));
    b.until("back to parent", 20, |v| opened(v, &channel))
        .await?;
    // A numbered post: followed by its number through its upload to the
    // message it became.
    let posted = files.path().join("posted.png");
    std::fs::write(&posted, &sample).unwrap();
    a.feed.voice(Command::Post(Post {
        nonce: 77,
        channel: child.clone(),
        body: "numbered".into(),
        reply: None,
        paths: vec![posted],
        voice: None,
        preview: None,
    }));
    a.until("post taken", 30, |v| {
        matches!(v.text.sends.get(&77), Some(Sending::Sent(_)))
    })
    .await?;
    let Some(Sending::Sent(post_id)) = a.view.text.sends.get(&77).cloned() else {
        unreachable!()
    };
    assert!(post_id > attached_id);
    a.until("post listed", 20, |v| {
        v.text
            .messages
            .iter()
            .any(|m| m.id == post_id && m.mine && m.attachments.len() == 1)
    })
    .await?;
    // Nothing to send is refused at once, by number.
    a.feed.voice(Command::Post(Post {
        nonce: 78,
        channel: child.clone(),
        body: "  ".into(),
        reply: None,
        paths: Vec::new(),
        voice: None,
        preview: None,
    }));
    a.until("empty post refused", 20, |v| {
        matches!(v.text.sends.get(&78), Some(Sending::Failed(_)))
    })
    .await?;
    // Starting a thread counts towards the server's eight messages in ten
    // seconds too: let a's window clear again before the notification checks.
    tokio::time::sleep(Duration::from_secs(11)).await;
    a.feed.voice(Command::SendText {
        channel: child.clone(),
        body: "background <@12>".into(),
    });
    b.until("mention in background thread", 30, |v| {
        v.text
            .badges
            .get(&child)
            .is_some_and(|b| b.mentions == 1 && b.alert.is_some())
    })
    .await?;
    // The notification says who wrote what, as 1.0.0's did.
    let alert = b.view.text.alert.clone().expect("an alert");
    assert_eq!(
        (
            alert.channel.as_str(),
            alert.author.as_str(),
            alert.text.as_str(),
            alert.mentioned
        ),
        (
            child.as_str(),
            format!("probe{first}").as_str(),
            "background <@12>",
            true
        )
    );
    // Notification levels: nothing still counts unread, a muted channel
    // counts nothing, and all messages notifies without a mention.
    use invid_core::voice_settings::{ChannelNotify, NotifyLevel, ServerNotify};
    let unread = |v: &View| v.text.badges.get(&child).map_or(0, |b| b.unread);
    let before = unread(&b.view);
    b.notify(ServerNotify {
        level: NotifyLevel::Nothing,
        ..Default::default()
    })
    .await?;
    a.feed.voice(Command::SendText {
        channel: child.clone(),
        body: "quiet <@12>".into(),
    });
    b.until("unread without an alert", 30, |v| unread(v) == before + 1)
        .await?;
    assert_eq!(b.view.text.alert.as_ref().map(|a| a.seq), Some(alert.seq));
    let mut muted = ServerNotify::default();
    muted.set_channel(
        &child,
        ChannelNotify {
            level: None,
            muted: true,
        },
    );
    b.notify(muted).await?;
    a.feed.voice(Command::SendText {
        channel: child.clone(),
        body: "muted <@12>".into(),
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    b.notify(ServerNotify {
        level: NotifyLevel::All,
        ..Default::default()
    })
    .await?;
    a.feed.voice(Command::SendText {
        channel: child.clone(),
        body: "plain words".into(),
    });
    b.until("an alert at all messages", 30, |v| {
        v.text
            .alert
            .as_ref()
            .is_some_and(|a| a.text == "plain words")
    })
    .await?;
    let last = b.view.text.alert.clone().unwrap();
    assert!(!last.mentioned && last.seq == alert.seq + 1);
    // The muted message was never counted.
    assert_eq!(unread(&b.view), before + 2);
    // Mark as read, from the menu of a channel that isn't open, clears
    // its unread messages and mentions.
    b.feed.voice(Command::MarkChannelRead(child.clone()));
    b.until("a channel marked read from its menu", 20, |v| {
        !v.text.badges.contains_key(&child)
    })
    .await?;
    // Searching every channel: words, filters, and a stop.
    b.feed.voice(Command::Search("rekey".into()));
    b.until("a word search", 60, |v| {
        !v.text.search.running && v.text.search.done
    })
    .await?;
    let found = &b.view.text.search;
    assert!(found.error.is_none(), "{:?}", found.error);
    assert!(
        found.results.iter().any(|hit| hit.channel_id == channel
            && hit.author_id == first
            && hit.snippet == "after the rekey"
            && hit.ranges == [(10, 15)]),
        "{:?}",
        found.results
    );
    assert!(found.channels >= 2 && found.searched > 0);
    b.feed.voice(Command::Search(format!(
        "from:probe{first} has:image in:\"Side topic\""
    )));
    b.until("a filtered search", 60, |v| {
        !v.text.search.running && v.text.search.query.starts_with("from:")
    })
    .await?;
    let found = &b.view.text.search;
    // The caption's picture and the numbered post's, newest first.
    assert_eq!(found.results.len(), 2, "{:?}", found.results);
    assert_eq!(found.results[0].snippet, "numbered");
    let hit = &found.results[1];
    assert_eq!(
        (hit.channel_id.as_str(), hit.attachments),
        (child.as_str(), 1)
    );
    assert_eq!(
        hit.thread.as_ref().map(|t| t.1.as_str()),
        Some("Side topic")
    );
    b.feed.voice(Command::Search("has:pdf".into()));
    b.until("a refused search", 20, |v| {
        v.text.search.query == "has:pdf" && v.text.search.error.is_some()
    })
    .await?;
    b.feed.voice(Command::ClearSearch);
    b.until("a cleared search", 20, |v| v.text.search.query.is_empty())
        .await?;
    // Link previews: a's card goes sealed with the message and its picture
    // as an encrypted upload, on a server that carries them; b reads it
    // verified, the picture decrypts, history brings it back, and an edit
    // takes it away. Elsewhere the message goes without it.
    link_previews(&mut a, &mut b, &channel, archive).await?;
    // Someone whose connection drops (a crash, a lost network) shows in the
    // server log: as having lost connection on a server that says how
    // people went (`member.gone`), else as disconnected.
    let gone = b.view.community.server.has("member.gone");
    eprintln!("The server lists member.gone: {gone}");
    let line = if gone {
        "keeper lost connection"
    } else {
        "keeper disconnected"
    };
    println!("Drop");
    assert_eq!(go(), "dropped");
    b.until("a dropped connection in the server log", 60, |v| {
        v.board.log.entries.iter().any(|e| e.line(0) == line)
    })
    .await?;
    if gone {
        // Told once: the presence after it adds no second line.
        b.until("the keeper's presence", 60, |v| {
            !v.members.iter().any(|m| m.username == "keeper")
        })
        .await?;
        let lines = b.view.board.log.entries.iter().map(|e| e.line(0));
        assert!(
            !lines.clone().any(|l| l == "keeper disconnected"),
            "{:?}",
            lines.collect::<Vec<_>>()
        );
    }
    for peer in [a, b] {
        peer.feed.disconnect().await?;
    }
    Ok(())
}

async fn link_previews(a: &mut Peer, b: &mut Peer, child: &str, away: &str) -> Result<(), Error> {
    use invid_core::link_preview::{Card, Thumbnail};
    use invid_core::text::{LinkPreview, PREVIEW};
    let carried = a.view.community.server.has("link.preview");
    eprintln!("The server lists link.preview: {carried}");
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(64, 36, image::Rgb([20, 120, 200]))
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let url = "https://example.com/a";
    let body = format!("a card for {url}");
    a.feed.voice(Command::Post(Post {
        nonce: 90,
        channel: child.to_owned(),
        body: body.clone(),
        reply: None,
        paths: Vec::new(),
        voice: None,
        preview: Some(Card {
            url: url.into(),
            title: "Example page".into(),
            description: Some("What it is about.".into()),
            site: Some("Example".into()),
            image: Some(Thumbnail {
                jpeg: Arc::new(jpeg.clone()),
                width: 64,
                height: 36,
            }),
        }),
    }));
    a.until("the post with a card taken", 30, |v| {
        matches!(v.text.sends.get(&90), Some(Sending::Sent(_)))
    })
    .await?;
    let Some(Sending::Sent(id)) = a.view.text.sends.get(&90).cloned() else {
        unreachable!()
    };
    let expected = LinkPreview {
        url: url.into(),
        title: "Example page".into(),
        description: Some("What it is about.".into()),
        site: Some("Example".into()),
        image: Some((64, 36)),
    };
    let card_of = |v: &View| {
        v.text
            .messages
            .iter()
            .find(|m| m.id == id)
            .map(|m| (m.preview.clone(), m.content.clone(), m.edited))
    };
    b.feed.voice(Command::OpenText(child.to_owned()));
    b.until("the message with a card", 30, |v| {
        opened(v, child) && card_of(v).is_some()
    })
    .await?;
    let (preview, content, _) = card_of(&b.view).unwrap();
    assert_eq!(
        content,
        Content::Text {
            body: body.clone(),
            verified: true,
            attachments: 0
        }
    );
    if !carried {
        // An older server: the message went without its card.
        assert_eq!(preview, None);
        println!("Sent without a link preview");
        return Ok(());
    }
    assert_eq!(preview.as_ref(), Some(&expected));
    let picture = |peer: &mut Peer| {
        let (command, answer) = Command::media(child.to_owned(), id, PREVIEW);
        peer.feed.voice(command);
        answer
    };
    let answer = picture(b);
    let media = tokio::time::timeout(Duration::from_secs(30), answer)
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Transport)?
        .expect("the card's picture decrypts");
    assert_eq!(media.kind, MediaKind::Image);
    assert_eq!(media.bytes.as_slice(), jpeg.as_slice());
    let decoded = media.picture.as_ref().expect("a decoded picture");
    assert_eq!((decoded.width, decoded.height), (64, 36));
    // The card is not one of its attachments.
    let message = b.view.text.messages.iter().find(|m| m.id == id).unwrap();
    assert!(message.attachments.is_empty() && message.filenames.is_empty());
    // Read again from the history.
    let parent = b.view.text.parent.clone();
    b.feed.voice(Command::OpenText(away.to_owned()));
    b.until("away to another channel", 20, |v| opened(v, away))
        .await?;
    // A thread opens from another channel, by the message.
    b.feed.voice(Command::ShowText(Show {
        channel: child.to_owned(),
        parent,
        message: id,
        number: 3,
    }));
    b.until("the card from history", 30, |v| {
        opened(v, child) && card_of(v).is_some_and(|c| c.0.as_ref() == Some(&expected))
    })
    .await?;
    // An edit that keeps the link keeps the card, signed again; a edits
    // from the open channel, as the app does.
    a.feed.voice(Command::OpenText(child.to_owned()));
    a.until("a's card", 30, |v| {
        opened(v, child) && card_of(v).is_some_and(|c| c.0.as_ref() == Some(&expected))
    })
    .await?;
    let kept = format!("still a card for {url}");
    a.feed.voice(Command::WriteText(
        child.to_owned(),
        kept.clone(),
        Write::Edit(id),
    ));
    b.until("an edit keeping the card", 30, |v| {
        card_of(v).is_some_and(|(p, c, edited)| {
            edited
                && p.as_ref() == Some(&expected)
                && matches!(c, Content::Text { body, verified: true, .. } if body == kept)
        })
    })
    .await?;
    // Remove preview: the same text without its card.
    a.feed.voice(Command::RemovePreview {
        channel: child.to_owned(),
        id,
        body: kept.clone(),
    });
    b.until("the card removed", 30, |v| {
        card_of(v).is_some_and(|(p, c, _)| {
            p.is_none() && matches!(c, Content::Text { body, verified: true, .. } if body == kept)
        })
    })
    .await?;
    println!("Sent and removed a link preview");
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let mut lines = io::stdin().lock().lines();
    let fixture = Zeroizing::new(lines.next().expect("a fixture").expect("stdin"));
    let fixture: Fixture = serde_json::from_str(&fixture).expect("invalid fixture");
    let go = move || lines.next().and_then(Result::ok).unwrap_or_default();
    match run(fixture, go).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
