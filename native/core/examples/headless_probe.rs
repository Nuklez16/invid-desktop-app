//! Integration fixture for the headless core against the sibling server: two
//! clients whose profiles are sealed with key files, as `invid-bot` runs on a
//! machine without a desktop, exchange sealed messages, and one comes back
//! with the device and keys it kept. Signs in as people, with passes from a
//! disposable issuer. Build it with --no-default-features.
mod kit;
use invid_core::{
    session::{Error, View},
    text::Content,
    voice::Command,
};
use kit::{Fixture, Peer, connect_headless};

fn shows(view: &View, author: u64, text: &str) -> bool {
    view.text.messages.iter().any(|m| {
        m.author_id == author
            && matches!(&m.content, Content::Text { body, verified: true, .. } if body == text)
    })
}

async fn open(peer: &mut Peer, channel: &str) -> Result<(), Error> {
    peer.feed.voice(Command::OpenText(channel.into()));
    peer.until("an open channel", 20, |v| {
        v.text.channel.as_deref() == Some(channel) && !v.text.loading
    })
    .await
}

/// Sends from one and waits until the other has opened and verified it.
async fn say(from: &mut Peer, to: &mut Peer, channel: &str, text: &str) -> Result<(), Error> {
    from.feed.voice(Command::SendText {
        channel: channel.into(),
        body: text.into(),
    });
    let author = from.me;
    from.until("the sent message", 60, |v| shows(v, author, text))
        .await?;
    to.until("the message", 60, |v| shows(v, author, text))
        .await
}

fn folder() -> tempfile::TempDir {
    tempfile::tempdir().expect("a folder")
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let channel = &fixture.texts[0];
    let mut a = connect_headless(&fixture, 0, 0, folder()).await?;
    let mut b = connect_headless(&fixture, 1, 0, folder()).await?;
    println!("Connected");

    open(&mut a, channel).await?;
    open(&mut b, channel).await?;
    say(&mut a, &mut b, channel, "from a key file").await?;
    say(&mut b, &mut a, channel, "and back").await?;
    println!("Talked");

    // Voice is refused here, before the server is asked.
    b.feed
        .voice(Command::Join(fixture.channels[0].clone(), None));
    b.until("a refusal", 10, |v| {
        v.voice.notice.as_deref() == Some("This device cannot join voice.")
    })
    .await?;
    assert!(b.view.voice.channel.is_none() && !b.view.voice.joining);
    println!("No voice");

    // The next start: what was said is read with the keys kept in the folder,
    // while nobody else is there to give them.
    a.feed.disconnect().await?;
    let Peer { feed, root, me, .. } = b;
    feed.disconnect().await?;
    let mut b = connect_headless(&fixture, 1, 1, root).await?;
    open(&mut b, channel).await?;
    b.until("the kept keys", 20, |v| {
        shows(v, 11, "from a key file") && shows(v, me, "and back")
    })
    .await?;
    println!("Came back");
    Ok(())
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run(kit::fixture())).expect("the probe");
    println!("Done");
}
