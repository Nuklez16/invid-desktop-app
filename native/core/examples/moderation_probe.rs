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
    sidebar::{Change, ChannelEdit, Kind, Row, TextField},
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
        self.feed.voice(Command::ManageChannels {
            snapshot,
            ticket,
            change,
        });
        self.until("channel change answer", 12, |view| {
            view.voice
                .channel_change
                .as_ref()
                .is_some_and(|reply| reply.ticket == ticket)
        })
        .await?;
        Ok(self
            .view
            .voice
            .channel_change
            .as_ref()
            .and_then(|reply| reply.error))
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
    let initial = a.view.channels.clone();
    let create_group = Change::CreateCategory {
        name: "Fixture category".into(),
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
            .any(|entry| entry.kind == LogKind::People && entry.text == "probe12 connected")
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
    a.until("presence and server log entries", 20, |view| {
        view.board.log.entries.iter().any(|entry| {
            entry.kind == LogKind::Status && entry.text == "probe13 was muted by an admin"
        }) && view
            .board
            .log
            .entries
            .iter()
            .any(|entry| entry.kind == LogKind::People && entry.text == "probe12 disconnected")
    })
    .await?;
    println!("Logged");
    a.feed.disconnect().await?;
    c.feed.disconnect().await?;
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
