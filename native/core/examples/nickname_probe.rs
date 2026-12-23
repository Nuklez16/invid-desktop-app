//! Integration fixture for nicknames and custom statuses against the
//! sibling server: an admin and a member without permissions. The member
//! names itself and sets a status, which the admin sees; may not name the
//! admin; is renamed by the admin, as is someone who never connected; and
//! its status comes back after connecting again and ends on time. Timed out,
//! a status it sets waits for the time-out's end, over a new connection too.
//! The fixture is the first line of stdin. Never print a ticket or pass.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    community::{Outcome, Request},
    migration::NativeProfile,
    moderation::Action,
    session::{Error, Feed, Update, View},
    status::CustomStatus,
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
    /// Someone the server knows who never connected.
    offline: u64,
}
#[derive(Deserialize)]
struct Client {
    account: u64,
    /// One pass for each sign-in, in order.
    passes: Vec<String>,
}

type Passes = Arc<Mutex<std::vec::IntoIter<String>>>;

struct Peer {
    feed: Feed,
    view: View,
    root: tempfile::TempDir,
    profile: Arc<NativeProfile>,
    passes: Passes,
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
    start(fixture, client.account, root, profile, passes).await
}

/// Connects with a profile made before, as starting the app again does.
async fn start(
    fixture: &Fixture,
    account: u64,
    root: tempfile::TempDir,
    profile: Arc<NativeProfile>,
    passes: Passes,
) -> Result<Peer, Error> {
    let server = fixture.server.clone();
    let (source, tickets) = (profile.clone(), passes.clone());
    // As the application does: every connection signs in with a fresh pass.
    let mut feed = Feed::open(move || {
        let (profile, passes, server) = (source.clone(), tickets.clone(), server.clone());
        async move {
            profile
                .connect_imported(0, account, None, |audience| {
                    let pass = passes.lock().unwrap().next().filter(|_| audience == server);
                    std::future::ready(pass.map(Zeroizing::new).ok_or(Error::Identity))
                })
                .await
                // The status is saved with it, for the next connection.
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
        root,
        profile,
        passes,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let (admin, member) = (fixture.clients[0].account, fixture.clients[1].account);
    let account = format!("probe{member}");
    let mut a = connect(&fixture, 0).await?;
    let mut b = connect(&fixture, 1).await?;
    for peer in [&mut a, &mut b] {
        peer.until("everyone online", 30, |v| {
            [admin, member]
                .iter()
                .all(|id| v.members.iter().any(|m| m.id == *id))
        })
        .await?;
        let server = &peer.view.community.server;
        assert!(server.has("member.nickname") && server.has("member.status"));
    }
    a.feed.voice(Command::Community(Request::ListMembers));
    a.until("the member list", 20, |v| {
        v.name_of(fixture.offline) == Some(format!("probe{}", fixture.offline).as_str())
    })
    .await?;

    // Its own name, cleaned as the server cleans it.
    let named = b
        .ask(Request::Nickname(member, Some("  Night Owl ".into())))
        .await?;
    assert!(named.ok, "{}", named.message);
    for peer in [&mut a, &mut b] {
        peer.until("the nickname", 20, |v| {
            v.name_of(member) == Some("Night Owl")
        })
        .await?;
        assert_eq!(peer.view.account_behind(member), Some(account.as_str()));
    }
    println!("Named");

    // Setting a status must not change how the member is muted.
    b.feed.voice(Command::State {
        muted: true,
        deafened: false,
    });
    a.until("b muted", 20, |v| {
        v.members.iter().any(|m| m.id == member && m.muted)
    })
    .await?;
    let playing = CustomStatus::new("Playing ranked", Some("🎮"), None).unwrap();
    // Its answer is waited for, so it isn't taken for the next request's.
    let set = b.ask(Request::Status(playing.clone())).await?;
    assert!(set.ok, "{}", set.message);
    let shows = |v: &View, status: &Option<CustomStatus>| {
        v.members
            .iter()
            .any(|m| m.id == member && m.muted && m.status == *status)
    };
    a.until("the status", 20, |v| shows(v, &playing)).await?;
    println!("Status");

    let refused = b.ask(Request::Nickname(admin, Some("Boss".into()))).await?;
    assert!(!refused.ok && !refused.message.is_empty());
    assert_eq!(b.view.account_behind(admin), None);
    println!("Refused");

    // The admin renames the member, and someone who isn't connected.
    for (user, name) in [(member, "Captain"), (fixture.offline, "Moss")] {
        let renamed = a.ask(Request::Nickname(user, Some(name.into()))).await?;
        assert!(renamed.ok, "{}", renamed.message);
        a.until("the new name", 20, |v| v.name_of(user) == Some(name))
            .await?;
    }
    b.until("its new name", 20, |v| v.name_of(member) == Some("Captain"))
        .await?;
    let removed = a.ask(Request::Nickname(member, None)).await?;
    assert!(removed.ok, "{}", removed.message);
    b.until("the nickname removed", 20, |v| {
        v.name_of(member) == Some(account.as_str())
    })
    .await?;
    println!("Renamed");

    // Connected again with the same profile: the saved status is sent, and
    // the nickname is the server's to keep.
    let named = b
        .ask(Request::Nickname(member, Some("Night Owl".into())))
        .await?;
    assert!(named.ok, "{}", named.message);
    b.feed.disconnect().await?;
    a.until("b gone", 20, |v| !v.members.iter().any(|m| m.id == member))
        .await?;
    let mut b = start(&fixture, member, b.root, b.profile, b.passes).await?;
    a.until("the status and the name again", 30, |v| {
        v.members
            .iter()
            .any(|m| m.id == member && m.status == playing && m.shown() == "Night Owl")
    })
    .await?;
    println!("Again");

    // Timed out: told once that a new status waits, and nothing is said when
    // connecting again sends it. It goes out when the time-out is lifted.
    let timeout = |minutes| Command::Moderate {
        user: member,
        action: Action::Timeout(minutes),
    };
    a.feed.voice(timeout(5));
    b.until("the time-out", 20, |v| {
        v.board.standing.timeout_until.is_some()
    })
    .await?;
    let waiting = CustomStatus::new("Back soon", None, None).unwrap();
    let refused = b.ask(Request::Status(waiting.clone())).await?;
    assert!(!refused.ok && refused.message.contains("while you're timed out"));
    assert_eq!(b.view.community.status, waiting);
    b.feed.disconnect().await?;
    a.until("b gone", 20, |v| !v.members.iter().any(|m| m.id == member))
        .await?;
    let mut b = start(&fixture, member, b.root, b.profile, b.passes).await?;
    a.until("b back", 30, |v| v.members.iter().any(|m| m.id == member))
        .await?;
    // An answer to a later request: the status was answered before it.
    let listed = b.ask(Request::Info(member)).await?;
    assert!(listed.ok, "{}", listed.message);
    let said = b.view.community.result.as_ref().unwrap();
    assert_eq!(said.0, 1, "the refusal was said");
    assert_eq!(b.view.community.status, waiting);
    a.feed.voice(timeout(0));
    a.until("the status that waited", 20, |v| {
        v.members
            .iter()
            .any(|m| m.id == member && m.status == waiting)
    })
    .await?;
    println!("Waited");

    let short = CustomStatus::new("Nearly done", None, Some(now_ms() + 4_000)).unwrap();
    b.feed
        .voice(Command::Community(Request::Status(short.clone())));
    a.until("the short status", 20, |v| {
        v.members
            .iter()
            .any(|m| m.id == member && m.status == short)
    })
    .await?;
    b.until("its end here", 20, |v| v.community.status.is_none())
        .await?;
    // The server looks every 15 seconds.
    a.until("its end there", 40, |v| {
        v.members
            .iter()
            .any(|m| m.id == member && m.status.is_none())
    })
    .await?;
    println!("Over");
    b.feed.disconnect().await?;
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
