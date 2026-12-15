//! Integration fixture for the sibling server repository: three native
//! clients and the community requests. The first holds the Admin role. It
//! lists everyone the server knows (one never connected), makes a role,
//! gives it, edits and deletes it; sees typing and an away message; bans
//! and unbans the third and removes its device; and sees the second leave.
//! The fixture is the first line of stdin. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    community::{KeyTrust, Kind, Outcome, Request, RoleChange, RoleDraft},
    migration::NativeProfile,
    moderation::Action,
    session::{Error, Feed, Update, View},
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
    /// Someone the server knows who never connected.
    offline: u64,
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

    /// Send a community request and wait for its answer.
    async fn ask(&mut self, request: Request) -> Result<Outcome, Error> {
        let before = self.view.community.result.as_ref().map_or(0, |r| r.0);
        self.feed.voice(Command::Community(request));
        self.until("an answer", 20, |v| {
            v.community.result.as_ref().is_some_and(|r| r.0 > before)
        })
        .await?;
        Ok(self.view.community.result.clone().unwrap().1)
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
    let (admin, member, third) = (
        fixture.clients[0].account,
        fixture.clients[1].account,
        fixture.clients[2].account,
    );
    let mut a = connect(&fixture, 0).await?;
    let mut b = connect(&fixture, 1).await?;
    let mut c = connect(&fixture, 2).await?;
    for peer in [&mut a, &mut b] {
        peer.until("everyone online", 30, |v| {
            [admin, member, third]
                .iter()
                .all(|id| v.members.iter().any(|m| m.id == *id))
        })
        .await?;
    }
    assert_eq!(a.view.community.server.id, fixture.server);
    assert!(!a.view.community.roles.is_empty());

    // Everyone the server knows, the one who never connected too.
    a.feed.voice(Command::Community(Request::ListMembers));
    a.until("the member list", 20, |v| {
        v.community.known.as_ref().is_some_and(|k| {
            [admin, member, third, fixture.offline]
                .iter()
                .all(|id| k.iter().any(|m| m.user_id == *id))
        })
    })
    .await?;
    let known = a.view.community.known.clone().unwrap();
    let offline = known.iter().find(|m| m.user_id == fixture.offline).unwrap();
    assert_eq!(offline.name, format!("probe{}", fixture.offline));
    assert!(
        known
            .iter()
            .find(|m| m.user_id == admin)
            .unwrap()
            .role_ids
            .contains(&"admin".to_owned())
    );
    a.until("connection quality", 20, |v| {
        v.community.quality.contains_key(&member)
    })
    .await?;
    println!("Listed");

    let made = a
        .ask(Request::CreateRole(RoleDraft {
            name: "Mods".into(),
            colour: Some("#33aa55".into()),
            permissions: vec!["member.kick".into()],
            mentionable: true,
            hoist: true,
        }))
        .await?;
    assert!(made.ok, "{}", made.message);
    let role = made.role.expect("the role made");
    assert_eq!(
        (role.name.as_str(), role.colour.as_deref(), role.hoist),
        ("Mods", Some("#33aa55"), true)
    );
    b.until("the new role", 20, |v| {
        v.community
            .role(&role.id)
            .is_some_and(|r| r.colour.as_deref() == Some("#33aa55"))
    })
    .await?;
    let given = a
        .ask(Request::MemberRoles(member, vec![role.id.clone()]))
        .await?;
    assert!(given.ok, "{}", given.message);
    b.until("the role given", 20, |v| {
        v.members
            .iter()
            .any(|m| m.id == member && m.roles.contains(&role.id))
    })
    .await?;
    a.until("the known entry updated", 20, |v| {
        v.community.known.as_ref().is_some_and(|k| {
            k.iter()
                .any(|m| m.user_id == member && m.role_ids.contains(&role.id))
        })
    })
    .await?;
    assert_eq!(
        b.view
            .community
            .name_colour(std::slice::from_ref(&role.id), false)
            .as_deref(),
        Some("#33aa55")
    );
    let changed = a
        .ask(Request::UpdateRole(
            role.id.clone(),
            RoleChange {
                colour: Some(None),
                ..Default::default()
            },
        ))
        .await?;
    assert!(changed.ok, "{}", changed.message);
    b.until("the colour removed", 20, |v| {
        v.community
            .role(&role.id)
            .is_some_and(|r| r.colour.is_none())
    })
    .await?;
    let refused = b.ask(Request::DeleteRole(role.id.clone())).await?;
    assert!(!refused.ok && refused.kind == Kind::DeleteRole);
    let deleted = a.ask(Request::DeleteRole(role.id.clone())).await?;
    assert!(deleted.ok, "{}", deleted.message);
    b.until("the role gone", 20, |v| {
        v.community.role(&role.id).is_none()
    })
    .await?;
    println!("Roles");

    b.feed.voice(Command::Community(Request::Typing(
        fixture.file_channel.clone(),
    )));
    a.until("typing", 20, |v| {
        v.community
            .typing_in(&fixture.file_channel)
            .contains(&member)
    })
    .await?;
    println!("Typing");

    b.feed
        .voice(Command::Community(Request::AwayMessage("back soon".into())));
    b.feed
        .voice(Command::Away(invid_core::away::Status::Manual, false));
    a.until("the away message", 20, |v| {
        v.members
            .iter()
            .any(|m| m.id == member && m.away && m.away_message == "back soon")
    })
    .await?;
    println!("Away");

    // Security codes: the one a sees for b is b's own; confirming it
    // trusts b's devices as they are, and a stale code is refused.
    b.feed
        .voice(Command::Community(Request::SecurityCode(member)));
    b.until("own code", 20, |v| v.community.security.own_code.is_some())
        .await?;
    let theirs = b.view.community.security.own_code.clone().unwrap();
    assert_eq!(b.view.community.security.own_devices.len(), 1);
    assert!(b.view.community.security.own_devices[0].current);
    a.feed
        .voice(Command::Community(Request::SecurityCode(member)));
    a.until("their code", 20, |v| {
        v.community
            .security
            .code
            .as_ref()
            .is_some_and(|c| c.0 == member)
    })
    .await?;
    let (_, seen, trust) = a.view.community.security.code.clone().unwrap();
    assert_eq!(seen.as_deref(), Some(theirs.as_str()));
    assert_eq!(trust, KeyTrust::Unverified);
    let wrong = a
        .ask(Request::ConfirmCode(
            member,
            "00000 ".repeat(12).trim().into(),
        ))
        .await?;
    assert!(!wrong.ok && wrong.kind == Kind::ConfirmCode);
    let confirmed = a.ask(Request::ConfirmCode(member, theirs)).await?;
    assert!(confirmed.ok, "{}", confirmed.message);
    assert_eq!(
        a.view.community.security.code.as_ref().map(|c| c.2),
        Some(KeyTrust::Verified)
    );
    println!("Security");

    let before = a.view.board.result.as_ref().map_or(0, |r| r.0);
    a.feed.voice(Command::Moderate {
        user: third,
        action: Action::Ban("spam".into()),
    });
    a.until("the ban", 20, |v| {
        v.board.result.as_ref().is_some_and(|r| r.0 > before)
    })
    .await?;
    match c.until("the ban", 20, |_| false).await {
        Err(Error::Banned(reason)) => assert_eq!(reason, "spam"),
        other => panic!("expected a ban, got {other:?}"),
    }
    let listed = a.ask(Request::ListBans).await?;
    assert!(listed.ok, "{}", listed.message);
    let bans = a.view.community.bans.clone().unwrap();
    let ban = bans
        .iter()
        .find(|b| b.member_id == third)
        .expect("the ban listed");
    assert_eq!(ban.reason, "spam");
    a.until("the banned forgotten", 20, |v| {
        v.community
            .known
            .as_ref()
            .is_some_and(|k| !k.iter().any(|m| m.user_id == third))
    })
    .await?;
    let removed = a
        .ask(Request::RemoveDevice(B64.encode([third as u8; 16])))
        .await?;
    assert!(removed.ok, "{}", removed.message);
    let lifted = a.ask(Request::Unban(third)).await?;
    assert!(lifted.ok, "{}", lifted.message);
    a.until("the ban list emptied", 20, |v| {
        v.community
            .bans
            .as_ref()
            .is_some_and(|b| !b.iter().any(|b| b.member_id == third))
    })
    .await?;
    println!("Banned");

    let left = b.ask(Request::Leave).await;
    match left {
        Ok(outcome) => {
            assert!(outcome.ok, "{}", outcome.message);
            match b.until("the end", 20, |_| false).await {
                Err(Error::Left) => {}
                other => panic!("expected to have left, got {other:?}"),
            }
        }
        Err(Error::Left) => {}
        Err(other) => panic!("expected to have left, got {other:?}"),
    }
    a.until("the leaver forgotten", 20, |v| {
        v.community
            .known
            .as_ref()
            .is_some_and(|k| !k.iter().any(|m| m.user_id == member))
    })
    .await?;
    println!("Left");
    a.feed.disconnect().await?;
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
