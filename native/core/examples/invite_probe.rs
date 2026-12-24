//! Integration fixture for invite links against the sibling server, which
//! has a password: an admin makes a link for one use. A member with an empty
//! profile joins by it without the password, connects again with the invite
//! kept, and is asked for the password once the invite is revoked. A third
//! person finds the link used up, and a link naming another certificate is
//! refused before anything is sent. With their server saved, a dead link
//! stops nobody it let in and a live one stands in for the password; one
//! they don't need spends no use, and leads to its channel only for who came
//! in with it. An invite whose maker may not invite for a while is refused,
//! not sent again by itself, and works again when its link is opened after
//! that. Then the admin leaves, and their other link still lets someone new in.
//! With `short`, the first link is a short one, made on the website and read
//! back from it, and is gone from there once the invite is revoked.
//! The fixture is the first line of stdin. Never print a ticket, pass or
//! invite.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_core::{
    community::{Outcome, Request},
    invite::{Invite, JoinError, Link, Preview, State},
    invite_link::{self, LinkError, Short},
    migration::NativeProfile,
    session::{Error, Feed, Update, View},
    voice::Command,
};
use invid_engine::{handoff, identity};
use serde::Deserialize;
use serde_json::json;
use std::{
    io,
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Fixture {
    port: u16,
    pin: String,
    server: String,
    password: String,
    /// With a website to make short links on (short_link.mjs): the file
    /// that the first one is written to.
    #[serde(default)]
    short: Option<std::path::PathBuf>,
    /// The admin, the member, the one who comes too late, and the one who
    /// comes after the admin left.
    clients: Vec<Client>,
}
#[derive(Deserialize)]
struct Client {
    account: u64,
    /// One pass for each sign-in, in order.
    passes: Vec<String>,
}

type Passes = Arc<Mutex<std::vec::IntoIter<String>>>;

/// How a connection is let in.
#[derive(Clone)]
enum By {
    Password(String),
    Link(Arc<Preview>),
    /// As a bookmark is opened: with the invite kept, if there is one.
    Saved,
    /// A link to the server saved first.
    Opened(Link),
}

struct Peer {
    feed: Feed,
    view: View,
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

/// Someone's application: its profile and the passes it can still use.
struct App {
    account: u64,
    server: String,
    profile: Arc<NativeProfile>,
    passes: Passes,
    _root: Option<tempfile::TempDir>,
}

impl App {
    /// As first installed, with no servers and no devices. There can be one:
    /// invite.mjs gives this process data folders of its own.
    fn installed(fixture: &Fixture, index: usize) -> Result<Self, Error> {
        let profile = NativeProfile::first_install().map_err(|_| Error::Credential)?;
        assert!(profile.is_unconfigured());
        Ok(Self::with(fixture, index, profile, None))
    }

    /// Updated from an older version, with no servers saved and no devices.
    fn empty(fixture: &Fixture, index: usize) -> Result<Self, Error> {
        Self::open(fixture, index, json!([]), json!([]))
    }

    fn open(
        fixture: &Fixture,
        index: usize,
        servers: serde_json::Value,
        records: serde_json::Value,
    ) -> Result<Self, Error> {
        let root = tempfile::tempdir().unwrap();
        let mut bytes = Zeroizing::new(
            serde_json::to_vec(&json!({"schema":1,"source":"1.0.0",
                "preferences":{"invid.voice.servers":servers.to_string()},
                "records":records,"packs":[]}))
            .unwrap(),
        );
        let sealed = handoff::seal(&mut bytes).map_err(|_| Error::Credential)?;
        std::fs::write(root.path().join(handoff::FILE), sealed.as_slice()).unwrap();
        let profile = NativeProfile::open(root.path()).map_err(|_| Error::Credential)?;
        Ok(Self::with(fixture, index, profile, Some(root)))
    }

    fn with(
        fixture: &Fixture,
        index: usize,
        profile: NativeProfile,
        root: Option<tempfile::TempDir>,
    ) -> Self {
        let client = &fixture.clients[index];
        Self {
            account: client.account,
            server: fixture.server.clone(),
            profile: Arc::new(profile),
            passes: Arc::new(Mutex::new(client.passes.clone().into_iter())),
            _root: root,
        }
    }

    async fn connect(&self, by: By) -> Result<Peer, Error> {
        let (account, server) = (self.account, self.server.clone());
        let (source, tickets) = (self.profile.clone(), self.passes.clone());
        // As the application does: every connection signs in with a fresh pass.
        let mut feed = Feed::open(move || {
            let (profile, passes) = (source.clone(), tickets.clone());
            let (server, by) = (server.clone(), by.clone());
            async move {
                let issue = |audience: String| {
                    let pass = (audience == server)
                        .then(|| passes.lock().unwrap().next())
                        .flatten();
                    std::future::ready(pass.map(Zeroizing::new).ok_or(Error::Identity))
                };
                match by {
                    By::Password(password) => {
                        profile
                            .connect_saved(0, account, Some(&password), issue)
                            .await
                    }
                    By::Link(preview) => profile.connect_link(&preview, account, issue).await,
                    By::Saved => profile.connect_saved(0, account, None, issue).await,
                    By::Opened(link) => profile.connect_opened(0, account, &link, issue).await,
                }
            }
        });
        match feed.next().await {
            Some(Update::Ready(view)) => Ok(Peer { feed, view }),
            Some(Update::Ended(error)) => Err(error),
            _ => Err(Error::Invalid),
        }
    }
}

/// The admin's application: the server saved and trusted already.
fn seeded(fixture: &Fixture, index: usize) -> Result<App, Error> {
    let client = &fixture.clients[index];
    let saved = json!([{"host":"127.0.0.1","name":"Test","port":fixture.port,
        "serverId":fixture.server,"pin":fixture.pin}]);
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
    let records = json!([{"store":"devices","slot":format!("127.0.0.1:{}\0{}",fixture.port,client.account),
        "data":B64.encode(device.to_string())}]);
    App::open(fixture, index, saved, records)
}

/// The link as someone reads it from the short one they were sent. Asking
/// twice gives the same one. Waits for a line, so that short_link.mjs can
/// look at it in the panel and a browser meanwhile.
async fn shortened(app: &App, link: Link, invite: &Invite, file: &std::path::Path) -> Link {
    let url = app.profile.short_link(&link, invite.expires_at).await;
    let url = url.expect("the website makes a link");
    let again = app.profile.short_link(&link, invite.expires_at).await;
    assert!(again.as_ref() == Ok(&url), "the same link again");
    std::fs::write(file, &url).unwrap();
    println!("Shortened");
    let _ = io::stdin().lines().next();
    let pasted = Short::parse(&url).expect("the app reads its own link");
    let read = invite_link::resolve(&pasted).await;
    assert!(read == Ok(link), "it stands for the invite's link");
    read.unwrap()
}

/// Makes an invite with no end, and gives its link and token. Waits for the
/// list with it too, which the application asks for by itself.
async fn invite(
    peer: &mut Peer,
    channel: Option<&String>,
    max_uses: Option<u32>,
) -> Result<(Link, String), Error> {
    let made = |v: &View| v.community.made_invite.as_ref().map(|i| i.token.clone());
    let before = made(&peer.view);
    peer.feed.voice(Command::Community(Request::CreateInvite {
        channel: channel.cloned(),
        hours: None,
        max_uses,
    }));
    peer.until("an invite", 20, |v| {
        let token = made(v).filter(|token| Some(token) != before.as_ref());
        let mut listed = v.community.invites.iter().flatten();
        token.is_some_and(|token| listed.any(|i| i.token == token))
    })
    .await?;
    let token = made(&peer.view).unwrap();
    let reached = peer.view.community.reached.as_ref();
    let link = reached.and_then(|reached| reached.link(&token));
    Ok((link.expect("a link"), token))
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let member_id = fixture.clients[1].account;
    let admin_app = seeded(&fixture, 0)?;
    let mut admin = admin_app
        .connect(By::Password(fixture.password.clone()))
        .await?;
    assert!(admin.view.community.server.has("invite"));
    let channel = admin
        .view
        .channels
        .iter()
        .find_map(|row| match row {
            invid_core::sidebar::Row::Voice { id, .. } => Some(id.clone()),
            _ => None,
        })
        .expect("a voice channel");
    let made = admin
        .ask(Request::CreateInvite {
            channel: Some(channel.clone()),
            hours: Some(1),
            max_uses: Some(1),
        })
        .await?;
    assert!(made.ok, "{}", made.message);
    admin
        .until("the invite listed", 20, |v| {
            (v.community.invites.as_ref()).is_some_and(|list| list.len() == 1)
        })
        .await?;
    let community = &admin.view.community;
    let made_invite = community.made_invite.clone().unwrap();
    let token = made_invite.token.clone();
    let link = (community.reached.as_ref())
        .and_then(|reached| reached.link(&token))
        .expect("a link");
    // What is sent to someone, read again as the application does.
    let link = Link::parse(&link.url()).expect("the link is read back");
    println!("Made");
    let link = match &fixture.short {
        Some(file) => shortened(&admin_app, link, &made_invite, file).await,
        None => link,
    };

    // Another certificate: refused, and never offered to be trusted.
    let member = App::installed(&fixture, 1)?;
    let mut other = link.fingerprint;
    other[0] ^= 1;
    let wrong = Link::new(&link.host, link.port, other, &token).unwrap();
    assert!(matches!(
        member.profile.preview(wrong).await,
        Err(JoinError::Changed)
    ));
    println!("Refused");

    let preview = member.profile.preview(link.clone()).await;
    let preview = Arc::new(preview.expect("the server answers"));
    // Neither the refusal nor asking has saved anything.
    assert_eq!(preview.saved, None);
    let mut joined = member.connect(By::Link(preview)).await?;
    assert_eq!(
        joined.view.community.invite_channel.as_deref(),
        Some(channel.as_str())
    );
    let saved = member.profile.preview(link.clone()).await;
    assert_eq!(
        saved.expect("the server answers").saved,
        Some(format!("127.0.0.1:{}", fixture.port))
    );
    println!("Joined");

    // Its one use is spent: for others it is over, for this person it isn't.
    let late = App::empty(&fixture, 2)?;
    let preview = late.profile.preview(link.clone()).await;
    let preview = Arc::new(preview.expect("the server answers"));
    assert!(matches!(
        late.connect(By::Link(preview)).await,
        Err(Error::InviteInvalid(_))
    ));
    let unsaved = late.profile.preview(link.clone()).await;
    assert_eq!(unsaved.expect("the server answers").saved, None);
    println!("Used up");

    joined.feed.disconnect().await?;
    joined = member.connect(By::Saved).await?;
    assert_eq!(joined.view.community.invite_channel, None);
    println!("Again");

    let revoked = admin
        .ask(Request::RevokeInvite(Zeroizing::new(token.clone())))
        .await?;
    assert!(revoked.ok, "{}", revoked.message);
    admin
        .until("the invite revoked", 20, |v| {
            (v.community.invites.iter().flatten()).any(|i| i.state(0) == State::Revoked)
        })
        .await?;
    if let Some(file) = &fixture.short {
        admin_app.profile.drop_short_links(&[token]).await;
        let short = Short::parse(&std::fs::read_to_string(file).unwrap()).unwrap();
        let gone = invite_link::resolve(&short).await;
        assert_eq!(gone.err(), Some(LinkError::Gone));
        println!("Taken down");
    }
    // It lets nobody in again, but puts nobody out.
    let here = |v: &View| v.members.iter().any(|m| m.id == member_id);
    admin.until("the member still here", 20, here).await?;
    joined.feed.disconnect().await?;
    // The password is asked for: the first time saying why, and later
    // without sending the invite again.
    let bookmark = member.profile.server_names();
    assert_eq!(bookmark.len(), 1);
    for expected in [Error::InviteOver, Error::PasswordRequired] {
        assert_eq!(member.connect(By::Saved).await.err(), Some(expected));
        assert_eq!(member.profile.server_names(), bookmark);
    }
    joined = member
        .connect(By::Password(fixture.password.clone()))
        .await?;
    joined.feed.disconnect().await?;
    println!("Revoked");

    // Opening the dead link again asks for the password too, and a new one
    // stands in for it from then on. The bookmark stays the one it was.
    let over = member.connect(By::Opened(link.clone())).await.err();
    assert_eq!(over, Some(Error::InviteOver));
    let (open, _) = invite(&mut admin, None, None).await?;
    for by in [By::Opened(open.clone()), By::Saved] {
        joined = member.connect(by).await?;
        joined.feed.disconnect().await?;
    }
    // Someone the server lets in anyway: whether the link works is nothing
    // to them.
    joined = member.connect(By::Opened(link)).await?;
    joined.feed.disconnect().await?;
    assert_eq!(member.profile.server_names(), bookmark);
    println!("Saved");

    // A member spends no use of one they open, and is led to its channel.
    let spare = invite(&mut admin, Some(&channel), Some(5)).await?;
    joined = member.connect(By::Opened(spare.0.clone())).await?;
    assert!(joined.view.community.server.has("invite.member"));
    assert_eq!(
        joined.view.community.invite_channel.as_deref(),
        Some(channel.as_str())
    );
    let listed = admin.ask(Request::ListInvites).await?;
    assert!(listed.ok, "{}", listed.message);
    let uses = |v: &View| {
        let mut all = v.community.invites.iter().flatten();
        all.find(|i| i.token == spare.1).map(|i| i.uses)
    };
    assert_eq!(uses(&admin.view), Some(0));
    println!("Unspent");

    // The member may make invites for a while, and lets the late one in.
    let admit = |on| Request::MemberAdmin(member_id, on);
    let done = admin.ask(admit(true)).await?;
    assert!(done.ok, "{}", done.message);
    let may = |v: &View| v.board.standing.permissions.iter().any(|p| p == "*");
    joined.until("the Admin role", 20, may).await?;
    let (theirs, _) = invite(&mut joined, Some(&channel), Some(1)).await?;
    let preview = late.profile.preview(theirs.clone()).await;
    let preview = Arc::new(preview.expect("the server answers"));
    let leads = |peer: &Peer| peer.view.community.invite_channel.clone();
    let mut guest = late.connect(By::Link(preview)).await?;
    guest.feed.disconnect().await?;
    guest = late.connect(By::Opened(theirs.clone())).await?;
    assert_eq!(leads(&guest).as_deref(), Some(channel.as_str()));
    guest.feed.disconnect().await?;
    let done = admin.ask(admit(false)).await?;
    assert!(done.ok, "{}", done.message);
    for expected in [Error::InviteOver, Error::PasswordRequired] {
        assert_eq!(late.connect(By::Saved).await.err(), Some(expected));
    }
    guest = late.connect(By::Password(fixture.password.clone())).await?;
    guest.feed.disconnect().await?;
    // Back in force, it waits for its day or for the person to open it.
    let done = admin.ask(admit(true)).await?;
    assert!(done.ok, "{}", done.message);
    let held = late.connect(By::Saved).await.err();
    assert_eq!(held, Some(Error::PasswordRequired));
    guest = late.connect(By::Opened(theirs)).await?;
    assert_eq!(leads(&guest).as_deref(), Some(channel.as_str()));
    guest.feed.disconnect().await?;
    guest = late.connect(By::Saved).await?;
    guest.feed.disconnect().await?;
    joined.feed.disconnect().await?;
    println!("Paused");

    // Its maker leaves, and it lets in someone new.
    admin.feed.voice(Command::Community(Request::Leave));
    let left = admin.until("leaving", 20, |_| false).await;
    assert_eq!(left, Err(Error::Left));
    let after = App::empty(&fixture, 3)?;
    let preview = after.profile.preview(open).await;
    let preview = Arc::new(preview.expect("the server answers"));
    joined = after.connect(By::Link(preview)).await?;
    joined.feed.disconnect().await?;
    joined = after.connect(By::Saved).await?;
    joined.feed.disconnect().await?;
    println!("Left");
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    // The lock goes with this statement: `shortened` reads stdin too.
    let fixture = Zeroizing::new(
        io::stdin()
            .lines()
            .next()
            .expect("a fixture")
            .expect("stdin"),
    );
    let fixture: Fixture = serde_json::from_str(&fixture).expect("invalid fixture");
    match run(fixture).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
