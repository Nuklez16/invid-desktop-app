//! Integration fixture for recording against the sibling server: an admin,
//! and a member who may record through a role. Every way a recording ends is
//! taken, and each file is read back.
mod kit;
use invid_core::{
    community::Request,
    recording::{Start, Told, Why},
    session::Error,
    voice::Command,
};
use kit::{Fixture, Peer, connect, member, please};
use std::{path::Path, time::Duration};
use tokio::sync::mpsc;

struct Recordings {
    start: Start,
    told: mpsc::UnboundedReceiver<Told>,
}

impl Recordings {
    fn new(folder: &Path) -> Self {
        let (tell, told) = mpsc::unbounded_channel();
        Self {
            start: Start {
                folder: folder.join("Invid Recordings"),
                told: tell,
            },
            told,
        }
    }

    async fn told(&mut self) -> Told {
        tokio::time::timeout(Duration::from_secs(20), self.told.recv())
            .await
            .expect("nothing was told of the recording")
            .unwrap()
    }

    async fn refused(&mut self, peer: &Peer) -> String {
        peer.feed.voice(Command::Record(Some(self.start.clone())));
        match self.told().await {
            Told::Failed(words) => words,
            told => panic!("{told:?}"),
        }
    }

    /// Records until `peer` and `other` both show it, and two seconds more.
    async fn begin(&mut self, peer: &mut Peer, other: &mut Peer) -> Result<(), Error> {
        let me = peer.me;
        peer.feed.voice(Command::Record(Some(self.start.clone())));
        peer.until("recording", 20, |v| v.voice.recording.on())
            .await?;
        for peer in [&mut *peer, other] {
            peer.until("the mark", 20, |v| {
                member(v, me).is_some_and(|m| m.recording)
            })
            .await?;
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
        Ok(())
    }

    /// Why it ended, once its file has been looked at.
    async fn saved(&mut self) -> Why {
        let Told::Saved { path, seconds, why } = self.told().await else {
            panic!("nothing was saved");
        };
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.contains(" - ") && name.ends_with(".ogg"), "{name}");
        let bytes = std::fs::read(&path).unwrap();
        let last = (0..bytes.len() - 4)
            .rfind(|i| bytes[*i..].starts_with(b"OggS"))
            .unwrap();
        assert!(bytes.starts_with(b"OggS") && bytes[last + 5] == 4);
        let end = u64::from_le_bytes(bytes[last + 6..last + 14].try_into().unwrap());
        assert!((1.8..15.).contains(&seconds), "{seconds}");
        assert!((end as f64 / 48_000. - seconds).abs() < 0.02);
        eprintln!("{why:?}: {seconds:.2} s, {} bytes", bytes.len());
        why
    }
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let [lobby, studio] = fixture.channels.clone();
    let mut a = connect(&fixture, 0).await?;
    let mut b = connect(&fixture, 1).await?;
    let (admin, recorder) = (a.me, b.me);
    let mut mine = Recordings::new(b.root.path());

    // Only in a voice channel, and only with the permission.
    assert!(!b.view.voice.recording.can);
    let words = mine.refused(&b).await;
    assert_eq!(words, "Join a voice channel to record it.");
    for peer in [&mut a, &mut b] {
        peer.join(&lobby).await?;
        assert!(peer.view.voice.recording.can);
    }
    println!("Allowed");

    // Muted, and it stays so: the request repeats how things are.
    b.feed.voice(Command::State {
        muted: true,
        deafened: false,
    });
    mine.begin(&mut b, &mut a).await?;
    assert!(a.member(recorder).muted && !a.member(admin).recording);
    b.feed.voice(Command::Record(None));
    assert_eq!(mine.saved().await, Why::Stopped);
    for peer in [&mut a, &mut b] {
        peer.until("no mark", 20, |v| {
            member(v, recorder).is_some_and(|m| !m.recording)
        })
        .await?;
    }
    let log: Vec<String> = (a.view.board.log.entries.iter())
        .map(|e| e.line(admin))
        .filter(|l| l.contains("recording"))
        .collect();
    assert_eq!(log.len(), 2, "{log:?}");
    println!("Recorded");

    // Another channel: it ends with the old one.
    mine.begin(&mut b, &mut a).await?;
    b.join(&studio).await?;
    assert_eq!(mine.saved().await, Why::Left);
    b.join(&lobby).await?;
    println!("Left");

    // The role is taken away in the middle.
    mine.begin(&mut b, &mut a).await?;
    let taken = a.ask(Request::MemberRoles(recorder, vec![])).await?;
    assert!(taken.ok, "{}", taken.message);
    assert_eq!(mine.saved().await, Why::Permission);
    b.until("no right", 20, |v| !v.voice.recording.can).await?;
    let words = mine.refused(&b).await;
    assert_eq!(words, "You can't record in this channel.");
    let given = a
        .ask(Request::MemberRoles(recorder, vec![fixture.role.clone()]))
        .await?;
    assert!(given.ok, "{}", given.message);
    b.until("the right", 20, |v| v.voice.recording.can).await?;
    println!("Permission");

    // Someone comes whose app can't show it.
    mine.begin(&mut b, &mut a).await?;
    please("Old app in").await;
    assert_eq!(mine.saved().await, Why::Notice);
    let words = mine.refused(&b).await;
    assert!(
        words.starts_with("Can't record: probe14 has an older version"),
        "{words}"
    );
    b.until("nothing running", 20, |v| {
        !v.voice.recording.on() && !v.voice.recording.starting
    })
    .await?;
    please("Old app out").await;
    b.until("only the two", 20, |v| {
        member(v, 14).is_none_or(|m| m.channel_id.is_none())
    })
    .await?;
    println!("Notice");

    // The connection goes. What there is stays, and it doesn't start again.
    mine.begin(&mut b, &mut a).await?;
    please("Stop the server").await;
    assert_eq!(mine.saved().await, Why::Lost);
    let files = std::fs::read_dir(&mine.start.folder).unwrap().count();
    assert_eq!(files, 5);
    println!("Lost");
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    match run(kit::fixture()).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
    // The server is gone: nothing to leave.
    std::process::exit(0);
}
