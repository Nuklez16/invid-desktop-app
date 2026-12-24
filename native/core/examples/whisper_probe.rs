//! Integration fixture for whispers against the sibling server: three
//! clients whose microphones are test tones. What each hears is measured in
//! the sound its engine plays, so "hears nothing" means silence, not only
//! that no event came.
mod kit;
use invid_core::{
    community::Request,
    session::Error,
    voice::Command,
    voice_settings::{WhisperList, WhisperTarget},
    whisper::Plan,
};
use invid_engine::session::Input;
use kit::{Fixture, Peer, connect};
use std::{collections::BTreeMap, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle};

/// What the whisperer's microphone hears: to the channel before and after,
/// and while a whisper key is held.
const OPEN: f64 = 440.;
const WHISPERED: f64 = 1200.;

struct Client {
    peer: Peer,
    engine: mpsc::Sender<Input>,
}

impl std::ops::Deref for Client {
    type Target = Peer;
    fn deref(&self) -> &Peer {
        &self.peer
    }
}
impl std::ops::DerefMut for Client {
    fn deref_mut(&mut self) -> &mut Peer {
        &mut self.peer
    }
}

impl Client {
    async fn new(fixture: &Fixture, index: usize) -> Result<Self, Error> {
        let peer = connect(fixture, index).await?;
        let (tell, told) = tokio::sync::oneshot::channel();
        peer.feed.voice(Command::Engine(tell));
        let engine = told.await.map_err(|_| Error::Transport)?;
        Ok(Self { peer, engine })
    }

    /// A tone into the microphone, in 5 ms blocks, until aborted.
    fn sound(&self, hz: f64) -> JoinHandle<()> {
        let engine = self.engine.clone();
        tokio::spawn(async move {
            let mut clock = 0f64;
            let mut tick = tokio::time::interval(Duration::from_millis(5));
            loop {
                tick.tick().await;
                let block: [f32; 240] = std::array::from_fn(|_| {
                    clock += 1.;
                    ((clock * hz * std::f64::consts::TAU / 48_000.).sin() * 0.3) as f32
                });
                if engine.send(Input::TestCapture(block)).await.is_err() {
                    return;
                }
            }
        })
    }

    async fn lists(&mut self, lists: &[&WhisperList]) {
        self.feed.voice(Command::Whispers(Plan {
            lists: lists.iter().map(|list| (*list).clone()).collect(),
            allow: true,
        }));
        settle().await;
    }

    /// Presses the key of `list` and waits until it whispers.
    async fn whisper(&mut self, list: &WhisperList) -> Result<(), Error> {
        self.feed.remote().whisper(vec![list.id.clone()]);
        let id = Some(list.id.clone());
        self.until("a whisper", 10, |v| v.voice.whisper.to == id)
            .await
    }

    /// Presses it where it can't. Gives what the person is told.
    async fn refused(&mut self, list: &WhisperList) -> Result<String, Error> {
        let before = self.view.voice.whisper.refused.clone();
        self.feed.remote().whisper(vec![list.id.clone()]);
        self.until("a refusal", 10, |v| v.voice.whisper.refused != before)
            .await?;
        assert_eq!(self.view.voice.whisper.to, None);
        Ok(self.view.voice.whisper.refused.clone().unwrap().1)
    }

    async fn let_go(&mut self) -> Result<(), Error> {
        self.feed.remote().whisper(Vec::new());
        self.until("the end of a whisper", 10, |v| v.voice.whisper.to.is_none())
            .await?;
        settle().await;
        Ok(())
    }
}

/// Longer than everything on its way takes: keys, a new whisper after a
/// change, and what was said last.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(900)).await;
}

/// How loud `hz` is in `sound`: the amplitude of that tone.
fn level(sound: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0f64, 0f64);
    for (i, s) in sound.iter().enumerate() {
        let angle = i as f64 * hz * std::f64::consts::TAU / 48_000.;
        re += f64::from(*s) * angle.cos();
        im += f64::from(*s) * angle.sin();
    }
    2. * (re * re + im * im).sqrt() / sound.len().max(1) as f64
}

/// The left side of an Ogg Opus file as the engine writes it.
fn played(data: &[u8]) -> Vec<f32> {
    let mut decoder = opus::Decoder::new(48_000, opus::Channels::Stereo).unwrap();
    let (mut at, mut page, mut packet, mut pcm) = (0, 0, Vec::new(), Vec::new());
    while at < data.len() {
        assert_eq!(&data[at..at + 4], b"OggS");
        let laces = &data[at + 27..at + 27 + data[at + 26] as usize];
        let mut from = at + 27 + laces.len();
        for lace in laces {
            packet.extend_from_slice(&data[from..from + *lace as usize]);
            from += *lace as usize;
            if *lace < 255 {
                if page > 1 {
                    let mut frame = [0.; 2 * 5760];
                    let n = decoder.decode_float(&packet, &mut frame, false).unwrap();
                    pcm.extend(frame[..2 * n].iter().step_by(2));
                }
                packet.clear();
            }
        }
        (at, page) = (from, page + 1);
    }
    pcm
}

/// What a client heard: how loud each tone was, and the loudest sample.
#[derive(Clone, Copy, Debug)]
struct Heard {
    open: f64,
    whispered: f64,
    peak: f32,
}

impl Heard {
    fn is(self, tone: Tone) -> bool {
        let (there, not) = (0.2, 0.01);
        match tone {
            Tone::Open => self.open > there && self.whispered < not,
            Tone::Whispered => self.whispered > there && self.open < not,
            Tone::Nothing => self.peak < 0.001,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Tone {
    Open,
    Whispered,
    Nothing,
}

/// Records what `clients` play for a second, and measures it.
async fn hear(clients: &[(&str, &Client)]) -> BTreeMap<String, Heard> {
    let folder = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    for (name, client) in clients {
        let path = folder.path().join(format!("{name}.ogg"));
        let (tell, told) = tokio::sync::oneshot::channel();
        let channel = client.view.voice.channel.clone().expect("a channel");
        let file = std::fs::File::create(&path).unwrap();
        let tap = invid_engine::recording::start(file, channel, move |finished| {
            let _ = tell.send(finished.error.is_none());
        })
        .unwrap();
        let _ = client.engine.send(Input::Record(Some(tap))).await;
        files.push((name.to_string(), path, told));
    }
    tokio::time::sleep(Duration::from_millis(1_000)).await;
    for (_, client) in clients {
        let _ = client.engine.send(Input::Record(None)).await;
    }
    let mut heard = BTreeMap::new();
    for (name, path, told) in files {
        assert!(told.await.unwrap(), "the recording failed");
        let sound = played(&std::fs::read(path).unwrap());
        assert!(sound.len() > 38_000, "{} samples", sound.len());
        // Without the encoder's lead-in and the end.
        let sound = &sound[4_800..sound.len() - 4_800];
        let measured = Heard {
            open: level(sound, OPEN),
            whispered: level(sound, WHISPERED),
            peak: sound.iter().fold(0., |most, s| most.max(s.abs())),
        };
        heard.insert(name, measured);
    }
    heard
}

async fn expect(clients: &[(&str, &Client, Tone)]) {
    let who: Vec<(&str, &Client)> = clients.iter().map(|(n, c, _)| (*n, *c)).collect();
    let heard = hear(&who).await;
    eprintln!("  {heard:.4?}");
    for (name, _, tone) in clients {
        assert!(heard[*name].is(*tone), "{name} should hear {tone:?}");
    }
}

fn list(name: &str, target: WhisperTarget) -> WhisperList {
    WhisperList::new(name, target).expect("a list")
}

/// B is told that A whispers, and C that A says nothing.
async fn shown(b: &mut Client, c: &mut Client, a: u64) -> Result<(), Error> {
    b.until("who whispers", 10, |v| v.voice.whisper.from == [a])
        .await?;
    c.until("a silent whisperer", 10, |v| !v.voice.speaking.contains(&a))
        .await?;
    assert!(c.view.voice.whisper.from.is_empty());
    Ok(())
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    use Tone::*;
    let [lobby, studio] = fixture.channels.clone();
    let mut a = Client::new(&fixture, 0).await?;
    let mut b = Client::new(&fixture, 1).await?;
    let mut c = Client::new(&fixture, 2).await?;
    let (ana, ben, cat) = (a.me, b.me, c.me);
    for client in [&mut a, &mut b, &mut c] {
        client.join(&lobby).await?;
    }
    assert!(a.view.voice.whisper.offered && a.view.voice.whisper.can);
    let to_ben = list("Ben", WhisperTarget::people([ben]));
    a.lists(&[&to_ben]).await;

    // To the channel, as ever; then whispered; then to the channel again.
    let mut tone = a.sound(OPEN);
    for client in [&mut b, &mut c] {
        client
            .until("speech", 20, |v| v.voice.speaking.contains(&ana))
            .await?;
    }
    settle().await;
    expect(&[("b", &b, Open), ("c", &c, Open)]).await;
    a.whisper(&to_ben).await?;
    tone.abort();
    tone = a.sound(WHISPERED);
    settle().await;
    expect(&[("b", &b, Whispered), ("c", &c, Nothing)]).await;
    shown(&mut b, &mut c, ana).await?;
    tone.abort();
    a.let_go().await?;
    tone = a.sound(OPEN);
    settle().await;
    expect(&[("b", &b, Open), ("c", &c, Open)]).await;
    b.until("no whisper", 10, |v| v.voice.whisper.from.is_empty())
        .await?;
    println!("Same channel");

    b.join(&studio).await?;
    settle().await;
    expect(&[("b", &b, Nothing), ("c", &c, Open)]).await;
    a.whisper(&to_ben).await?;
    tone.abort();
    tone = a.sound(WHISPERED);
    settle().await;
    expect(&[("b", &b, Whispered), ("c", &c, Nothing)]).await;
    shown(&mut b, &mut c, ana).await?;
    a.let_go().await?;
    println!("Other channel");

    // Everyone in Crew and more: C comes back into voice under a held key.
    let both = list("Both", WhisperTarget::people([ben, cat]));
    a.lists(&[&both]).await;
    c.feed.voice(Command::Leave);
    c.until("out of voice", 20, |v| v.voice.channel.is_none())
        .await?;
    settle().await;
    a.whisper(&both).await?;
    c.join(&lobby).await?;
    // A key no more often than every three seconds.
    tokio::time::sleep(Duration::from_secs(3)).await;
    settle().await;
    expect(&[("b", &b, Whispered), ("c", &c, Whispered)]).await;
    println!("New key");

    // The same list without B, under the same press.
    let mut less = both.clone();
    less.target = WhisperTarget::people([cat]);
    a.lists(&[&less]).await;
    a.until("a new whisper", 10, |v| v.voice.whisper.to.is_some())
        .await?;
    settle().await;
    expect(&[("b", &b, Nothing), ("c", &c, Whispered)]).await;
    println!("Cut off");

    // Both C's: the channel A is in and the target.
    for muted in [true, false] {
        a.feed.voice(Command::State {
            muted,
            deafened: false,
        });
        a.until("the mute", 10, |v| v.voice.muted == muted).await?;
        settle().await;
        assert_eq!(a.view.voice.whisper.to, None);
        expect(&[("b", &b, Nothing), ("c", &c, Nothing)]).await;
    }
    a.let_go().await?;
    // A's microphone is the channel's again.
    let heard = hear(&[("c", &c)]).await;
    assert!(heard["c"].whispered > 0.2, "{heard:?}");
    tone.abort();
    println!("Muted");

    // B has no such permission, wherever the others are.
    b.join(&lobby).await?;
    assert!(!b.view.voice.whisper.can);
    let to_ana = list("Ana", WhisperTarget::people([ana, cat]));
    b.lists(&[&to_ana]).await;
    let said = b.refused(&to_ana).await?;
    assert_eq!(said, "You can't whisper from this channel.");
    let theirs = b.sound(WHISPERED);
    settle().await;
    expect(&[("a", &a, Nothing), ("c", &c, Nothing)]).await;
    theirs.abort();
    b.let_go().await?;
    println!("Forbidden");

    // C takes none; B still does.
    a.lists(&[&both]).await;
    c.feed.voice(Command::Whispers(Plan {
        lists: Vec::new(),
        allow: false,
    }));
    a.until("the choice", 10, |v| {
        kit::member(v, cat).is_some_and(|m| !m.caps.iter().any(|cap| cap == "whisper"))
    })
    .await?;
    tokio::time::sleep(Duration::from_secs(3)).await;
    a.whisper(&both).await?;
    tone = a.sound(WHISPERED);
    settle().await;
    expect(&[("b", &b, Whispered), ("c", &c, Nothing)]).await;
    a.let_go().await?;
    a.lists(&[&less]).await;
    let said = a.refused(&less).await?;
    assert!(said.starts_with("Nobody on"), "{said}");
    settle().await;
    expect(&[("b", &b, Nothing), ("c", &c, Nothing)]).await;
    a.let_go().await?;
    println!("No whispers");

    // The role goes while the key is held.
    a.lists(&[&both]).await;
    a.whisper(&both).await?;
    let taken = c.ask(Request::MemberRoles(ana, vec![])).await?;
    assert!(taken.ok, "{}", taken.message);
    a.until("no whisper", 10, |v| {
        v.voice.whisper.to.is_none() && !v.voice.whisper.can
    })
    .await?;
    settle().await;
    expect(&[("b", &b, Nothing), ("c", &c, Nothing)]).await;
    a.let_go().await?;
    tone.abort();
    println!("Lost");
    for client in [a, b, c] {
        client.peer.feed.disconnect().await?;
    }
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    match run(kit::fixture()).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
