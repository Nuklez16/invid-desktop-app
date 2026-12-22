//! Integration fixture for the sibling server repository: three native
//! clients and moderation. The first holds the Admin role. It pokes the
//! second with a sealed note and is poked back; a member without the keys
//! is refused; it server-mutes and times out the third; and it kicks the
//! second with a reason, which that client's session reports as the reason.
//! The fixture is the first line of stdin. Credentials come from a
//! disposable issuer. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    migration::NativeProfile,
    moderation::{Action, LogKind, Outcome},
    session::{Error, Feed, Update, View},
    sidebar::{Change, ChannelEdit, FileTransfer, Kind, NumberField, Override, Row, TextField},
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
    #[serde(rename = "fileChannel")]
    file_channel: String,
    pin: String,
    server: String,
    clients: Vec<Client>,
}
#[derive(Deserialize)]
struct Client {
    account: u64,
    passes: Vec<String>,
}

struct Peer {
    feed: Feed,
    view: View,
    _root: tempfile::TempDir,
    _profile: Arc<NativeProfile>,
}

impl Peer {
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
                eprintln!("timed out waiting for {what}");
                Err(Error::Timeout)
            }
        }
    }

    fn seq(&self) -> u64 {
        self.view.board.result.as_ref().map_or(0, |r| r.0)
    }

    async fn change(
        &mut self,
        snapshot: Arc<Vec<Row>>,
        ticket: u64,
        change: Change,
    ) -> Result<Option<&'static str>, Error> {
        for attempt in 0..3 {
            let ticket = ticket + attempt * 100;
            self.feed.voice(Command::ManageChannels {
                snapshot: snapshot.clone(),
                ticket,
                change: change.clone(),
            });
            self.until("channel change answer", 12, |view| {
                view.voice
                    .channel_change
                    .as_ref()
                    .is_some_and(|reply| reply.ticket == ticket)
            })
            .await?;
            let error = self
                .view
                .voice
                .channel_change
                .as_ref()
                .and_then(|reply| reply.error);
            if error != Some("The server is busy. Try again shortly.") || attempt == 2 {
                return Ok(error);
            }
            // The server restores one channel-change token per second.
            tokio::time::sleep(Duration::from_millis(1_100)).await;
        }
        unreachable!()
    }

    async fn transfer_result(&self, transfer: FileTransfer) -> Result<Result<(), String>, Error> {
        let (command, answer) = Command::transfer_file(transfer);
        self.feed.voice(command);
        match tokio::time::timeout(Duration::from_secs(85), answer).await {
            Ok(Ok(result)) => Ok(result),
            _ => Err(Error::Timeout),
        }
    }

    async fn transfer(&self, transfer: FileTransfer) -> Result<(), Error> {
        self.transfer_result(transfer)
            .await?
            .expect("channel file transfer failed");
        Ok(())
    }

    /// Do something to someone and wait for the answer to it.
    async fn act(&mut self, user: u64, action: Action) -> Result<Outcome, Error> {
        let before = self.seq();
        self.feed.voice(Command::Moderate { user, action });
        self.until("an answer", 20, |v| {
            v.board.result.as_ref().is_some_and(|r| r.0 > before)
        })
        .await?;
        Ok(self.view.board.result.clone().unwrap().1)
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
        _root: root,
        _profile: profile,
    })
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let (admin, victim, third) = (
        fixture.clients[0].account,
        fixture.clients[1].account,
        fixture.clients[2].account,
    );
    let mut a = connect(&fixture, 0).await?;
    let mut b = connect(&fixture, 1).await?;
    let mut c = connect(&fixture, 2).await?;
    for (peer, ids) in [(&mut a, [victim, third]), (&mut b, [admin, third])] {
        peer.until("everyone online", 30, |v| {
            ids.iter().all(|id| v.members.iter().any(|m| m.id == *id))
        })
        .await?;
    }
    use invid_core::away::Status;
    let before = (a.view.voice.muted, a.view.voice.deafened);
    a.feed.voice(Command::Away(Status::Manual, true));
    b.until("away", 15, |v| {
        v.members
            .iter()
            .any(|m| m.id == admin && m.away && m.muted && m.deafened)
    })
    .await?;
    a.feed.voice(Command::Away(Status::Here, false));
    b.until("returned", 15, |v| {
        v.members
            .iter()
            .any(|m| m.id == admin && !m.away && (m.muted, m.deafened) == before)
    })
    .await?;
    use invid_core::sidebar::Destination;
    let voices = |v: &View| {
        v.channels
            .iter()
            .filter_map(|row| match row {
                Row::Voice { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let old = voices(&a.view);
    assert!(old.len() >= 2);
    b.feed.voice(Command::Reorder(
        b.view.channels.clone(),
        old[0].clone(),
        Destination::Down,
    ));
    b.until("denied", 10, |v| {
        v.voice.notice.as_deref() == Some("You cannot reorder channels.")
    })
    .await?;
    let stale = a.view.channels.clone();
    a.feed.voice(Command::Reorder(
        stale.clone(),
        old[0].clone(),
        Destination::Down,
    ));
    b.until("channel order", 15, |v| voices(v).first() == Some(&old[1]))
        .await?;
    a.until("updated order", 15, |v| {
        voices(v).first() == Some(&old[1])
            && v.voice.notice.as_deref() == Some("Channel order updated.")
    })
    .await?;
    a.feed
        .voice(Command::Reorder(stale, old[0].clone(), Destination::Up));
    a.until("stale order", 10, |v| {
        v.voice
            .notice
            .as_deref()
            .is_some_and(|n| n.contains("list changed"))
    })
    .await?;
    println!("Reordered");
    afk(&mut a, &mut b, &mut c).await?;
    println!("Afk");
    let initial = a.view.channels.clone();
    let create_group = Change::CreateCategory {
        name: "Fixture category".into(),
        icon: None,
    };
    assert_eq!(
        b.change(b.view.channels.clone(), 1, create_group.clone())
            .await?,
        Some("You do not have permission to manage channels."),
    );
    assert_eq!(a.change(initial.clone(), 2, create_group).await?, None);
    let group = |view: &View| {
        view.channels.iter().find_map(|row| match row {
            Row::Category { id, name, .. } if name == "Fixture category" => Some(id.clone()),
            _ => None,
        })
    };
    a.until("the category ID", 12, |view| group(view).is_some())
        .await?;
    let group_id = group(&a.view).unwrap();
    assert_eq!(
        a.change(
            initial,
            3,
            Change::RenameCategory {
                id: group_id.clone(),
                name: "Stale category edit".into(),
            }
        )
        .await?,
        Some("The channel list changed. Reopen the editor.")
    );
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            4,
            Change::CreateChannel {
                name: "Fixture channel".into(),
                category: Some(group_id.clone()),
                kind: Kind::Text,
                setup: Default::default(),
            }
        )
        .await?,
        None
    );
    let channel = |view: &View| {
        view.channels.iter().find_map(|row| match row {
            Row::Text {
                id, name, details, ..
            } if name == "Fixture channel" && details.category.as_ref() == Some(&group_id) => {
                Some(id.clone())
            }
            _ => None,
        })
    };
    a.until("the new text channel in its category", 12, |view| {
        channel(view).is_some()
    })
    .await?;
    let channel_id = channel(&a.view).unwrap();
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            5,
            Change::EditChannel {
                id: channel_id.clone(),
                edit: ChannelEdit::Text(TextField::Topic, "Fixture topic".into()),
            }
        )
        .await?,
        None
    );
    a.until("the updated topic", 12, |view| {
        view.channels.iter().any(|row| matches!(
        row, Row::Text { id, details, .. } if id == &channel_id && details.topic == "Fixture topic"
    ))
    })
    .await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            6,
            Change::EditChannel {
                id: channel_id.clone(),
                edit: ChannelEdit::Text(TextField::Name, "Renamed channel".into()),
            }
        )
        .await?,
        None
    );
    a.until("the renamed channel", 12, |view| {
        view.channels.iter().any(|row| {
            matches!(
                row, Row::Text { id, name, .. } if id == &channel_id && name == "Renamed channel"
            )
        })
    })
    .await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            7,
            Change::RenameCategory {
                id: group_id.clone(),
                name: "Renamed category".into(),
            }
        )
        .await?,
        None
    );
    a.until("the renamed category", 12, |view| {
        view.channels.iter().any(|row| {
            matches!(
                row, Row::Category { id, name, .. } if id == &group_id && name == "Renamed category"
            )
        })
    })
    .await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            8,
            Change::CategoryIcon {
                id: group_id.clone(),
                icon: "star".into(),
            }
        )
        .await?,
        None
    );
    b.until("another member sees the edited category and channel", 12, |view| {
        view.channels.iter().any(|row| matches!(
            row, Row::Category { id, name, icon } if id == &group_id && name == "Renamed category" && icon == "star"
        )) && view.channels.iter().any(|row| matches!(
            row, Row::Text { id, name, details, .. } if id == &channel_id && name == "Renamed channel"
                && details.topic == "Fixture topic" && details.category.as_ref() == Some(&group_id)
        ))
    }).await?;
    println!("Managed");
    let everyone = Change::Permissions {
        id: channel_id.clone(),
        entry: Override {
            target: "everyone".into(),
            deny: vec!["text.send".into()],
            allow: vec![],
        },
    };
    assert_eq!(a.change(a.view.channels.clone(), 9, everyone).await?, None);
    b.until("the channel's text restriction", 12, |view| {
        view.channels.iter().any(|row| matches!(row,
            Row::Text { id, can_send: false, details, .. } if id == &channel_id
                && details.overrides.iter().any(|entry| entry.target == "everyone" && entry.deny == ["text.send"])))
    }).await?;
    a.until("the saved override", 12, |view| {
        view.channels.iter().any(|row| {
            matches!(row,
        Row::Text { id, details, .. } if id == &channel_id && !details.overrides.is_empty())
        })
    })
    .await?;

    let voice_id = a
        .view
        .channels
        .iter()
        .find_map(|row| match row {
            Row::Voice { id, details, .. }
                if id != &fixture.file_channel && !details.is_default =>
            {
                Some(id.clone())
            }
            _ => None,
        })
        .or_else(|| {
            a.view.channels.iter().find_map(|row| match row {
                Row::Voice { id, details, .. } if !details.is_default => Some(id.clone()),
                _ => None,
            })
        })
        .unwrap();
    let edit_voice = |edit| Change::EditChannel {
        id: voice_id.clone(),
        edit,
    };
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            10,
            edit_voice(ChannelEdit::Number(NumberField::UserLimit, 3))
        )
        .await?,
        None
    );
    let has_limit = |view: &View, limit| {
        view.channels.iter().any(|row| {
            matches!(row,
        Row::Voice { id, details, .. } if id == &voice_id && details.user_limit == limit)
        })
    };
    b.until("the voice limit", 12, |view| has_limit(view, 3))
        .await?;
    a.until("the saved voice limit", 12, |view| has_limit(view, 3))
        .await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            11,
            edit_voice(ChannelEdit::Default)
        )
        .await?,
        Some("Choose a voice channel with no user limit.")
    );
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            12,
            edit_voice(ChannelEdit::Number(NumberField::UserLimit, 0))
        )
        .await?,
        None
    );
    a.until("the removed voice limit", 12, |view| has_limit(view, 0))
        .await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            13,
            edit_voice(ChannelEdit::Default)
        )
        .await?,
        None
    );
    let is_default = |view: &View| {
        view.channels.iter().any(|row| {
            matches!(row,
        Row::Voice { id, details, .. } if id == &voice_id && details.is_default)
        })
    };
    a.until("the saved default", 12, is_default).await?;
    b.until("the changed default", 12, is_default).await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            14,
            Change::DeleteChannel { id: voice_id }
        )
        .await?,
        Some("Make another voice channel the default before deleting this one.")
    );

    let files = Change::ListFiles {
        channel: fixture.file_channel.clone(),
    };
    assert_eq!(
        b.change(b.view.channels.clone(), 15, files.clone()).await?,
        None
    );
    let listed = b
        .view
        .voice
        .channel_change
        .as_ref()
        .unwrap()
        .files
        .as_ref()
        .unwrap();
    assert_eq!(listed.files.len(), 1);
    assert_eq!(listed.files[0].name, "fixture.txt");
    assert_eq!(listed.files[0].uploader.id, victim);
    let plaintext_path = b._root.path().join("refused-plaintext-file");
    assert_eq!(
        b.transfer_result(FileTransfer::Download {
            file: listed.files[0].clone(),
            path: plaintext_path.clone(),
        })
        .await?,
        Err("This file has no verifiable encryption record.".into())
    );
    assert!(!plaintext_path.exists());

    assert_eq!(
        a.change(
            a.view.channels.clone(),
            16,
            Change::DeleteFile {
                channel: fixture.file_channel.clone(),
                file: listed.files[0].id.clone(),
            }
        )
        .await?,
        None
    );
    assert_eq!(b.change(b.view.channels.clone(), 17, files).await?, None);
    assert!(
        b.view
            .voice
            .channel_change
            .as_ref()
            .unwrap()
            .files
            .as_ref()
            .unwrap()
            .files
            .is_empty()
    );

    // b has the channel's Files dialog open before a uploads: its list must
    // change on its own, without another listing.
    b.feed
        .voice(Command::WatchFiles(Some(fixture.file_channel.clone())));
    b.until("the open files dialog's empty list", 12, |v| {
        v.voice.files.as_ref().is_some_and(|f| {
            f.channel == fixture.file_channel
                && f.files.as_ref().is_some_and(|l| l.files.is_empty())
        })
    })
    .await?;
    let content = b"shared channel file from the native desktop";
    let source = a._root.path().join("fixture-source.txt");
    std::fs::write(&source, content).unwrap();
    a.transfer(FileTransfer::Upload {
        channel: fixture.file_channel.clone(),
        path: source,
        max_bytes: 1_000_000,
        progress: None,
    })
    .await?;
    b.until("the upload to show in the open list", 12, |v| {
        v.voice.files.as_ref().is_some_and(|f| {
            f.channel == fixture.file_channel
                && f.files.as_ref().is_some_and(|l| l.files.len() == 1)
        })
    })
    .await?;
    let listed = b.view.voice.files.as_ref().unwrap().files.as_ref().unwrap();
    assert_eq!(listed.files.len(), 1);
    let encrypted = listed.files[0].clone();
    // The server stores the literal name `file`; people see the real one.
    assert_eq!(encrypted.name, "file");
    assert_eq!(encrypted.display, "fixture-source.txt");
    assert!(!encrypted.meta.is_null());
    assert_eq!(encrypted.size, content.len() as u64 + 16);
    let mut wrong_uploader = encrypted.clone();
    wrong_uploader.uploader.id = third;
    let refused = b._root.path().join("refused-file-identity");
    assert_eq!(
        b.transfer_result(FileTransfer::Download {
            file: wrong_uploader,
            path: refused.clone(),
        })
        .await?,
        Err("Could not verify this file's encryption record.".into())
    );
    assert!(!refused.exists());
    let saved = b._root.path().join("downloaded-channel-file.txt");
    b.transfer(FileTransfer::Download {
        file: encrypted,
        path: saved.clone(),
    })
    .await?;
    assert_eq!(std::fs::read(saved).unwrap(), content);
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            18,
            Change::DeleteCategory {
                id: group_id.clone()
            }
        )
        .await?,
        None
    );
    let ungrouped = |view: &View| {
        !view
            .channels
            .iter()
            .any(|row| matches!(row, Row::Category { id, .. } if id == &group_id))
            && view.channels.iter().any(|row| {
                matches!(row, Row::Text { id, details, .. }
                if id == &channel_id && details.category.is_none())
            })
    };
    b.until("category removed and channel preserved", 12, ungrouped)
        .await?;
    a.until("the saved category deletion", 12, ungrouped)
        .await?;
    assert_eq!(
        a.change(
            a.view.channels.clone(),
            19,
            Change::DeleteChannel {
                id: channel_id.clone()
            }
        )
        .await?,
        None
    );
    b.until("the deleted channel", 12, |view| {
        !view
            .channels
            .iter()
            .any(|row| matches!(row, Row::Text { id, .. } if id == &channel_id))
    })
    .await?;
    println!("Administered");
    // What each may do, from the roles the server sent.
    let rank = |peer: &Peer, user: u64| {
        let member = peer.view.members.iter().find(|m| m.id == user).unwrap();
        peer.view.board.standing.allowed(member, None, 0)
    };
    assert!(rank(&a, victim).kick && rank(&a, victim).ban && rank(&a, victim).poke);
    assert!(rank(&b, admin).poke && !rank(&b, admin).kick && !rank(&b, admin).ban);
    assert!(
        a.view
            .board
            .log
            .entries
            .iter()
            .any(|entry| entry.kind == LogKind::People && entry.line(0) == "probe12 connected")
    );
    println!("Allowed");

    // A poke with a sealed note arrives with its sender and words.
    let outcome = a.act(victim, Action::Poke(Some("wake up".into()))).await?;
    assert_eq!(
        outcome,
        Outcome::Done("Poked probe12.".into()),
        "{outcome:?}"
    );
    b.until("the poke", 20, |v| !v.board.pokes.is_empty())
        .await?;
    let poke = b.view.board.pokes[0].clone();
    assert_eq!(poke.text(), "probe11 poked you: wake up");
    assert!(!poke.unreadable);
    assert!(
        b.view.board.log.entries.iter().any(
            |entry| entry.kind == LogKind::People && entry.text == "probe11 poked you: wake up"
        )
    );
    // And one without a note, the other way.
    b.act(admin, Action::Poke(None)).await?;
    a.until("the poke back", 20, |v| !v.board.pokes.is_empty())
        .await?;
    assert_eq!(a.view.board.pokes[0].text(), "probe12 poked you.");
    println!("Poked");

    // Without the key, the action is refused before it is sent.
    let outcome = b.act(third, Action::Kick("no".into())).await?;
    assert_eq!(
        outcome,
        Outcome::Refused("You don't have permission to do that.".into())
    );
    println!("Refused");

    // Server mute reaches the muted person's own view; a time-out their standing.
    assert_eq!(
        a.act(third, Action::ServerMute(true)).await?,
        Outcome::Done("Server-muted probe13.".into())
    );
    c.until("the server mute", 20, |v| v.voice.server_muted)
        .await?;
    assert_eq!(
        a.act(third, Action::Timeout(5)).await?,
        Outcome::Done("Timed out probe13 for 5 min.".into())
    );
    c.until("the time-out", 20, |v| {
        v.board.standing.timeout_until.is_some()
    })
    .await?;
    assert!(c.view.board.standing.timed_out(0));
    assert!(!rank(&c, admin).poke, "a timed-out member may not poke");
    let info = a.act(victim, Action::Info).await?;
    assert!(
        matches!(&info, Outcome::Info(i) if i.username == "probe12"),
        "{info:?}"
    );
    println!("Muted");

    // A kick ends the other session and says why.
    assert_eq!(
        a.act(victim, Action::Kick("bye".into())).await?,
        Outcome::Done("Kicked probe12.".into())
    );
    match b.until("the kick", 20, |_| false).await {
        Err(Error::Kicked(reason)) => assert_eq!(reason, "bye"),
        other => panic!("expected a kick, got {other:?}"),
    }
    println!("Kicked");
    // A server that says how people went (`member.gone`) names who kicked
    // them and why; others only show that they disconnected.
    let gone = a.view.community.server.has("member.gone");
    eprintln!("The server lists member.gone: {gone}");
    let kicked = |line: &str| {
        if gone {
            line.starts_with("probe12 was kicked by ") && line.ends_with(": bye")
        } else {
            line == "probe12 disconnected"
        }
    };
    a.until("presence and server log entries", 20, |view| {
        view.board.log.entries.iter().any(|entry| {
            entry.kind == LogKind::Status && entry.line(0) == "probe13 was muted by an admin"
        }) && view
            .board
            .log
            .entries
            .iter()
            .any(|entry| entry.kind == LogKind::People && kicked(&entry.line(0)))
    })
    .await?;
    if gone {
        a.until("the kicked member's presence", 20, |v| {
            !v.members.iter().any(|m| m.id == victim)
        })
        .await?;
        let lines: Vec<_> = a.view.board.log.entries.iter().map(|e| e.line(0)).collect();
        assert!(
            !lines.iter().any(|l| l == "probe12 disconnected"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l == "probe12 was kicked by probe11: bye"),
            "{lines:?}"
        );
    }
    println!("Logged");
    // Someone who simply leaves (closes the app) is logged too.
    c.feed.disconnect().await?;
    a.until("a plain disconnect in the server log", 30, |view| {
        view.board
            .log
            .entries
            .iter()
            .any(|entry| entry.kind == LogKind::People && entry.line(0) == "probe13 disconnected")
    })
    .await?;
    if gone {
        // The presence after `member.gone` adds no second line.
        a.until("the leaver's presence", 20, |v| {
            !v.members.iter().any(|m| m.id == third)
        })
        .await?;
        let count = (a.view.board.log.entries.iter())
            .filter(|e| e.line(0) == "probe13 disconnected")
            .count();
        assert_eq!(count, 1);
    }
    println!("Left");
    a.feed.disconnect().await?;
    Ok(())
}

/// The AFK channel (`channel.afk`), on servers that have it: the Admin
/// makes one, a plain member may not. With `INVID_TEST_AFK_UNIT_MS` (a
/// short test "minute"), a member who reported activity once and went
/// quiet is moved there and told why, while one still reporting stays.
async fn afk(a: &mut Peer, b: &mut Peer, c: &mut Peer) -> Result<(), Error> {
    if !a.view.community.server.has("channel.afk") {
        eprintln!("The server has no AFK channel; skipped.");
        return Ok(());
    }
    let find = |v: &View, default: bool| {
        v.channels.iter().find_map(|row| match row {
            Row::Voice { id, details, .. }
                if details.is_default == default && !details.has_password =>
            {
                Some(id.clone())
            }
            _ => None,
        })
    };
    let (lobby, away) = (
        find(&a.view, true).expect("a default channel"),
        find(&a.view, false).expect("another voice channel"),
    );
    let make = |minutes| Change::UpdateChannel {
        id: away.clone(),
        edits: vec![ChannelEdit::Afk(true), ChannelEdit::AfkMinutes(minutes)],
    };
    assert_eq!(
        b.change(b.view.channels.clone(), 901, make(2)).await?,
        Some("You do not have permission to manage channels."),
    );
    assert_eq!(a.change(a.view.channels.clone(), 902, make(2)).await?, None);
    let is_afk = |id: &str, minutes: u32| {
        let id = id.to_owned();
        move |v: &View| {
            v.channels.iter().any(|row| {
                matches!(row, Row::Voice { id: found, details, .. }
                    if *found == id && details.afk == Some(minutes))
            })
        }
    };
    b.until("the AFK channel", 15, is_afk(&away, 2)).await?;
    let unit = std::env::var("INVID_TEST_AFK_UNIT_MS")
        .ok()
        .and_then(|ms| ms.parse::<u64>().ok());
    if let Some(unit) = unit {
        let joined = |id: &str| {
            let id = id.to_owned();
            move |v: &View| v.voice.channel.as_deref() == Some(id.as_str())
        };
        b.feed.voice(Command::Join(lobby.clone(), None));
        c.feed.voice(Command::Join(lobby.clone(), None));
        b.until("b in voice", 30, joined(&lobby)).await?;
        c.until("c in voice", 30, joined(&lobby)).await?;
        // c reports once, then goes quiet; b keeps reporting.
        c.feed.voice(Command::Activity);
        let limit = Duration::from_millis(2 * unit);
        let started = tokio::time::Instant::now();
        let (quiet, busy) = (c.view.board.standing.me, b.view.board.standing.me);
        let moved = |v: &View, who: u64| {
            v.members
                .iter()
                .any(|m| m.id == who && m.channel_id.as_deref() == Some(away.as_str()))
        };
        loop {
            b.feed.voice(Command::Activity);
            let _ = tokio::time::timeout(Duration::from_millis(unit / 4), a.feed.next())
                .await
                .map(|update| {
                    if let Some(Update::Ready(view)) = update {
                        a.view = view;
                    }
                });
            if moved(&a.view, quiet) {
                break;
            }
            assert!(
                started.elapsed() < limit * 10 + Duration::from_secs(20),
                "the quiet member was never moved"
            );
        }
        assert!(started.elapsed() >= limit, "moved before the timeout");
        assert!(!moved(&a.view, busy), "the active member was moved");
        let says = |v: &View, line: &str| {
            v.board
                .log
                .entries
                .iter()
                .any(|e| e.kind == LogKind::Moves && e.line(0) == line)
        };
        let away_name = a
            .view
            .channels
            .iter()
            .find_map(|row| match row {
                Row::Voice { id, name, .. } if *id == away => Some(name.clone()),
                _ => None,
            })
            .unwrap();
        let theirs = format!("probe13 was moved to {away_name}: away too long");
        a.until("the AFK move in the server log", 15, |v| says(v, &theirs))
            .await?;
        let own = format!("You were moved to {away_name} for being away");
        c.until("c told why it was moved", 15, |v| says(v, &own))
            .await?;
        // Another stretch past the limit: still reporting, still here.
        for _ in 0..8 {
            b.feed.voice(Command::Activity);
            tokio::time::sleep(Duration::from_millis(unit / 2)).await;
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            while let Some(Update::Ready(view)) = a.feed.next().await {
                a.view = view;
            }
        })
        .await;
        assert!(!moved(&a.view, busy), "the active member was moved");
        for peer in [&mut *b, &mut *c] {
            peer.feed.voice(Command::Leave);
            peer.until("out of voice", 20, |v| v.voice.channel.is_none())
                .await?;
        }
        eprintln!("AFK: the quiet member was moved, the active one stayed.");
    } else {
        eprintln!("INVID_TEST_AFK_UNIT_MS unset: the AFK move wasn't waited for.");
    }
    // Stop using it, so the checks that follow see plain channels.
    let stop = Change::EditChannel {
        id: away.clone(),
        edit: ChannelEdit::Afk(false),
    };
    assert_eq!(a.change(a.view.channels.clone(), 903, stop).await?, None);
    b.until("no AFK channel", 15, |v| {
        v.channels
            .iter()
            .all(|row| !matches!(row, Row::Voice { details, .. } if details.afk.is_some()))
    })
    .await?;
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let mut lines = io::stdin().lock().lines();
    let fixture = Zeroizing::new(lines.next().expect("a fixture").expect("stdin"));
    let fixture: Fixture = serde_json::from_str(&fixture).expect("invalid fixture");
    match run(fixture).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
