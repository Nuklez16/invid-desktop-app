//! One person connected to two Voice servers at once from one process, as
//! the application holds several Connections (`Feed::open_in`), with a
//! friend on each. Driven by tests/two_servers.mjs, which restarts a server
//! when this asks. With `idle` in the fixture it only connects to every
//! server and reports what that costs. Test identities are made in throwaway
//! profiles and passes come from a disposable issuer; nothing here weakens a
//! check. Never print a ticket or pass.
use invid_core::{
    connections::Connections,
    migration::NativeProfile,
    session::{Error, Feed, Needs, Update, View},
    voice::Command,
};
use invid_engine::handoff;
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::HashMap,
    io::{self, BufRead},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Fixture {
    servers: Vec<Server>,
    /// Seconds to sit connected and measure.
    #[serde(default)]
    idle: u64,
}

#[derive(Deserialize, Clone)]
struct Server {
    port: u16,
    pin: String,
    id: String,
    /// A voice channel and a text channel.
    voice: String,
    text: String,
    /// The passes of each account, one for each sign-in.
    passes: HashMap<u64, Vec<String>>,
}

impl Server {
    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }
}

/// The person with both servers.
const ME: u64 = 31;

/// Someone's app: their profile and the Connections they have.
struct App {
    account: u64,
    profile: Arc<NativeProfile>,
    connections: Connections,
    _root: tempfile::TempDir,
}

impl App {
    fn new(account: u64, servers: &[Server]) -> Result<Self, Error> {
        let root = tempfile::tempdir().unwrap();
        let saved: Vec<_> = (servers.iter())
            .map(|s| {
                json!({"host":"127.0.0.1","port":s.port,"name":s.id,"serverId":s.id,"pin":s.pin})
            })
            .collect();
        let mut bytes = Zeroizing::new(
            serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","records":[],"packs":[],
                "preferences":{"invid.voice.servers":json!(saved).to_string()}}))
            .unwrap(),
        );
        let sealed = handoff::seal(&mut bytes).map_err(|_| Error::Credential)?;
        std::fs::write(root.path().join(handoff::FILE), sealed.as_slice()).unwrap();
        let profile = NativeProfile::open(root.path()).map_err(|_| Error::Credential)?;
        Ok(Self {
            account,
            profile: Arc::new(profile),
            connections: Default::default(),
            _root: root,
        })
    }

    /// Opens a Connection as the application does. `index` is the server's
    /// place among this app's bookmarks.
    fn open(&self, index: usize, server: &Server, background: bool) -> Peer {
        let passes = server.passes[&self.account].clone().into_iter();
        let passes = Arc::new(Mutex::new(passes));
        let (profile, account, id) = (self.profile.clone(), self.account, server.id.clone());
        let feed = Feed::open_in(
            &self.connections,
            &server.address(),
            background,
            move || {
                let (profile, passes, id) = (profile.clone(), passes.clone(), id.clone());
                async move {
                    let issue = |audience| {
                        let pass = passes.lock().unwrap().next().filter(|_| audience == id);
                        std::future::ready(pass.map(Zeroizing::new).ok_or(Error::Identity))
                    };
                    let peer = profile
                        .connect_imported(index, account, None, issue)
                        .await?;
                    Ok(peer.with_profile(profile.clone()))
                }
            },
        );
        Peer {
            feed,
            view: None,
            name: format!("{account} on {}", server.port),
            updates: 0,
        }
    }
}

struct Peer {
    feed: Feed,
    view: Option<View>,
    name: String,
    updates: u64,
}

impl Peer {
    async fn next(&mut self) -> Result<(), Error> {
        match self.feed.next().await {
            Some(Update::Ready(view)) => self.view = Some(view),
            Some(Update::Synchronising | Update::Reconnecting(_)) => {}
            Some(Update::Ended(error)) => return Err(error),
            None => return Err(Error::Transport),
        }
        self.updates += 1;
        Ok(())
    }

    /// Follows the feed until its view satisfies `done`.
    async fn until(&mut self, what: &str, done: impl Fn(&View) -> bool) -> Result<(), Error> {
        let wait = async {
            while !self.view.as_ref().is_some_and(&done) {
                self.next().await?;
            }
            Ok(())
        };
        match tokio::time::timeout(Duration::from_secs(60), wait).await {
            Ok(result) => result,
            Err(_) => {
                eprintln!("{}: timed out waiting for {what}", self.name);
                Err(Error::Timeout)
            }
        }
    }

    /// Follows the feed for `time`: `never` may not happen, and the
    /// connection may not be lost or replaced by another.
    async fn undisturbed(
        &mut self,
        time: Duration,
        what: &str,
        never: impl Fn(&View) -> bool,
    ) -> Result<(), Error> {
        let before = self.connection();
        let watch = async {
            loop {
                match self.feed.next().await {
                    Some(Update::Ready(view)) => self.view = Some(view),
                    _ => return,
                }
                if self.connection() != before || self.view.as_ref().is_some_and(&never) {
                    return;
                }
            }
        };
        if tokio::time::timeout(time, watch).await.is_ok() {
            eprintln!("{}: disturbed: {what}", self.name);
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn connection(&self) -> u64 {
        self.view.as_ref().map_or(0, |v| v.voice.connection)
    }

    /// Why the feed ended.
    async fn end(&mut self) -> Error {
        loop {
            if let Err(error) = self.next().await {
                return error;
            }
        }
    }
}

fn in_voice(user: u64, channel: &str) -> impl Fn(&View) -> bool {
    move |v| (v.members.iter()).any(|m| m.id == user && m.channel_id.as_deref() == Some(channel))
}

fn nowhere(user: u64) -> impl Fn(&View) -> bool {
    move |v| !(v.members.iter()).any(|m| m.id == user && m.channel_id.is_some())
}

fn secured(channel: &str) -> impl Fn(&View) -> bool {
    move |v| v.voice.secured && v.voice.channel.as_deref() == Some(channel)
}

fn mentioned(channel: &str, times: usize) -> impl Fn(&View) -> bool {
    move |v| (v.text.badges.get(channel)).is_some_and(|b| b.mentions >= times)
}

/// Tells the script to do something, and waits until it has.
async fn please(what: &str) {
    println!("{what}");
    tokio::task::spawn_blocking(|| io::stdin().lock().lines().next())
        .await
        .unwrap()
        .expect("an answer")
        .expect("stdin");
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let [first, second] = &fixture.servers[..] else {
        return Err(Error::Invalid);
    };
    let (a_friend, b_friend) = (32, 33);
    let me = App::new(ME, &fixture.servers)?;
    let a_app = App::new(a_friend, std::slice::from_ref(first))?;
    let b_app = App::new(b_friend, std::slice::from_ref(second))?;

    // Both servers at once, in the background: in voice on neither.
    let (mut a, mut b) = (me.open(0, first, true), me.open(1, second, true));
    let mut fa = a_app.open(0, first, false);
    let mut fb = b_app.open(0, second, false);
    for peer in [&mut a, &mut b, &mut fa, &mut fb] {
        peer.until("the first view", |_| true).await?;
    }
    let mut both = me.connections.addresses();
    both.sort();
    let mut expected = [first.address(), second.address()];
    expected.sort();
    assert_eq!(both, expected);
    println!("Connected");

    // Who is in voice on each, without being in it.
    fa.feed.voice(Command::Join(first.voice.clone(), None));
    fb.feed.voice(Command::Join(second.voice.clone(), None));
    a.until("a friend in voice", in_voice(a_friend, &first.voice))
        .await?;
    b.until("a friend in voice", in_voice(b_friend, &second.voice))
        .await?;
    fb.feed.voice(Command::Leave);
    b.until("the friend gone", nowhere(b_friend)).await?;
    fb.feed.voice(Command::Join(second.voice.clone(), None));
    b.until("the friend back", in_voice(b_friend, &second.voice))
        .await?;
    for peer in [&a, &b] {
        let voice = &peer.view.as_ref().unwrap().voice;
        assert!(voice.channel.is_none() && !voice.joining && !voice.back.pending);
    }
    println!("Seen");

    // A mention on each, with no channel open.
    for (friend, server) in [(&fa, first), (&fb, second)] {
        friend.feed.voice(Command::OpenText(server.text.clone()));
        friend.feed.voice(Command::SendText {
            channel: server.text.clone(),
            body: format!("<@{ME}> hello"),
        });
    }
    for (peer, server) in [(&mut a, first), (&mut b, second)] {
        // The count, and the opened message to tell of.
        peer.until("a mention", |v| {
            mentioned(&server.text, 1)(v)
                && (v.text.alert.as_ref()).is_some_and(|x| x.mentioned && x.text.contains("hello"))
        })
        .await?;
    }
    println!("Mentioned");

    // Voice on the first; the second is as it was.
    let b_before = b.connection();
    a.feed.voice(Command::Join(first.voice.clone(), None));
    a.until("voice on the first", secured(&first.voice)).await?;
    fa.until("them in voice", in_voice(ME, &first.voice))
        .await?;
    b.undisturbed(Duration::from_secs(2), "joining the first", |v| {
        v.voice.channel.is_some() || !nowhere(ME)(v)
    })
    .await?;
    assert_eq!(b.connection(), b_before);
    println!("Joined");

    // The first restarts: it comes back, to voice, beside an untouched
    // second that still tells of messages.
    let a_before = a.connection();
    please("Restart first").await;
    fb.feed.voice(Command::SendText {
        channel: second.text.clone(),
        body: format!("<@{ME}> still there?"),
    });
    let back = async {
        a.until("the first again", |v| {
            v.voice.connection != a_before && secured(&first.voice)(v)
        })
        .await
    };
    let calm = async {
        b.until("a mention meanwhile", mentioned(&second.text, 2))
            .await
    };
    tokio::try_join!(back, calm)?;
    assert_eq!(b.connection(), b_before);
    println!("Reconnected");

    // Voice on the second takes it from the first, which stays connected
    // and doesn't take it back when it is lost and won again.
    fa.until("the first friend back", |v| in_voice(ME, &first.voice)(v))
        .await?;
    b.feed.voice(Command::Join(second.voice.clone(), None));
    b.until("voice on the second", secured(&second.voice))
        .await?;
    a.until("out of voice on the first", |v| {
        v.voice.channel.is_none() && nowhere(ME)(v)
    })
    .await?;
    fa.until("them gone from the first", nowhere(ME)).await?;
    let a_before = a.connection();
    please("Restart first").await;
    a.until("the first once more", |v| v.voice.connection != a_before)
        .await?;
    a.undisturbed(Duration::from_secs(4), "voice went back", |v| {
        v.voice.channel.is_some() || v.voice.joining
    })
    .await?;
    b.undisturbed(Duration::from_secs(1), "the first restarted", |v| {
        !secured(&second.voice)(v)
    })
    .await?;
    assert_eq!(b.connection(), b_before);
    println!("Moved");

    // One server's Connection ends; the other goes on.
    drop(a);
    fa.until("them gone", |v| !v.members.iter().any(|m| m.id == ME))
        .await?;
    // It counts as connected until its goodbye is out.
    let closed = async {
        while me.connections.addresses() != [second.address()] {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    (tokio::time::timeout(Duration::from_secs(5), closed).await).expect("the first still open");
    b.undisturbed(Duration::from_secs(1), "the first was left", |v| {
        !secured(&second.voice)(v)
    })
    .await?;
    println!("Left");

    // What only the person can give ends a background one with a mark, once
    // and without asking.
    please("Password first").await;
    let mut quiet = me.open(0, first, true);
    assert_eq!(quiet.end().await.needs(), Some(Needs::Password));
    let mut strange = first.clone();
    strange.pin = "AB:".repeat(32).trim_end_matches(':').into();
    let changed = App::new(ME, std::slice::from_ref(&strange))?;
    let needs = changed.open(0, &strange, true).end().await.needs();
    assert!(matches!(needs, Some(Needs::Changed(_))), "{needs:?}");
    b.undisturbed(Duration::from_secs(1), "the quiet ones", |v| {
        !secured(&second.voice)(v)
    })
    .await?;
    println!("Quiet");
    for peer in [b, fa, fb] {
        peer.feed.disconnect().await?;
    }
    Ok(())
}

/// This process's CPU time in ms and threads, and the computer's UDP
/// datagrams out.
fn cost() -> (u64, usize, u64) {
    let read = |path| std::fs::read_to_string(path).unwrap_or_default();
    let stat = read("/proc/self/stat");
    let after = stat.rsplit(") ").next().unwrap_or_default();
    let field =
        |n: usize| -> u64 { (after.split(' ').nth(n)).map_or(0, |v| v.parse().unwrap_or(0)) };
    let udp = read("/proc/net/snmp");
    let out = (udp.lines().filter(|l| l.starts_with("Udp: ")).nth(1))
        .and_then(|l| l.split(' ').nth(4)?.parse().ok());
    // Clock ticks are 10 ms.
    (
        (field(11) + field(12)) * 10,
        field(17) as usize,
        out.unwrap_or(0),
    )
}

/// What sitting connected to every server costs.
async fn idle(fixture: Fixture) -> Result<(), Error> {
    let me = App::new(ME, &fixture.servers)?;
    let time = Duration::from_secs(fixture.idle);
    let (_, threads, before) = cost();
    tokio::time::sleep(time).await;
    let quiet = cost().2 - before;
    let begun = Instant::now();
    let mut peers: Vec<Peer> = (fixture.servers.iter().enumerate())
        .map(|(i, server)| me.open(i, server, true))
        .collect();
    let mut took = Vec::new();
    for peer in &mut peers {
        // Past the queue's first minute when there are many.
        while peer.view.is_none() {
            peer.next().await?;
        }
        took.push(begun.elapsed().as_millis());
    }
    let connecting = cost().0;
    // Let what follows a connection settle.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let (cpu, now, sent) = cost();
    let watched: Vec<_> = (peers.into_iter())
        .map(|mut peer| {
            tokio::spawn(async move {
                peer.updates = 0;
                let _ =
                    tokio::time::timeout(time, async { while peer.next().await.is_ok() {} }).await;
                peer
            })
        })
        .collect();
    let (mut updates, mut open) = (0, Vec::new());
    for job in watched {
        let peer = job.await.unwrap();
        updates += peer.updates;
        open.push(peer);
    }
    let (after, _, total) = cost();
    let memory = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let memory = memory
        .lines()
        .find(|l| l.starts_with("VmRSS"))
        .unwrap_or("");
    let seconds = fixture.idle as f64;
    println!(
        "{} idle: connected after {took:?} ms ({connecting} ms CPU so far); over {} s {:.2}% of a core, \
         {:.1} UDP datagrams/s out of this computer (servers included, {:.1} before), {:.2} views/s, \
         {} threads ({threads} before), {memory}",
        open.len(),
        fixture.idle,
        (after - cpu) as f64 / 10. / seconds,
        (total - sent) as f64 / seconds,
        quiet as f64 / seconds,
        updates as f64 / seconds,
        now,
    );
    Ok(())
}

fn main() {
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().read_line(&mut line).unwrap();
    let fixture: Fixture = serde_json::from_str(&line).expect("invalid fixture");
    drop(line);
    // As the application's: `Discovery::new`.
    let workers = std::env::var("INVID_TEST_WORKERS").ok();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers.and_then(|w| w.parse().ok()).unwrap_or(2))
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(async {
        // On a worker, as the application's sessions are.
        let work = if fixture.idle > 0 {
            tokio::spawn(idle(fixture))
        } else {
            tokio::spawn(run(fixture))
        };
        work.await.expect("a check failed")
    });
    match result {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
