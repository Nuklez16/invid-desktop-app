//! Integration fixture for priority speakers against the sibling server: a
//! member with the permission through a role holds the key, everyone sees it,
//! and it ends with the key, a mute, another channel and the permission.
mod kit;
use invid_core::{
    audio_profile::{Activation, AudioPrefs},
    community::Request,
    session::{Error, View},
    voice::Command,
};
use kit::{Fixture, Peer, connect, member};
use std::time::Duration;

async fn shows(peers: [&mut Peer; 2], id: u64, on: bool) -> Result<(), Error> {
    for peer in peers {
        let what = if on { "the mark" } else { "no mark" };
        peer.until(what, 20, |v| {
            member(v, id).is_some_and(|m| m.priority == on)
        })
        .await?;
    }
    Ok(())
}

/// The key was let go for them: pressed again is needed, so nothing comes.
async fn quiet(peer: &mut Peer, id: u64) -> Result<(), Error> {
    let on = |v: &View| member(v, id).is_some_and(|m| m.priority);
    let wait = tokio::time::timeout(Duration::from_secs(1), peer.until("nothing", 20, on)).await;
    assert!(wait.is_err(), "a priority speaker came back by itself");
    Ok(())
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let [lobby, studio] = fixture.channels.clone();
    let mut a = connect(&fixture, 0).await?;
    let mut b = connect(&fixture, 1).await?;
    let speaker = b.me;
    for peer in [&mut a, &mut b] {
        peer.join(&lobby).await?;
    }
    assert!(b.view.voice.can_priority);

    b.feed.remote().priority(true);
    shows([&mut a, &mut b], speaker, true).await?;
    b.feed.remote().priority(false);
    shows([&mut a, &mut b], speaker, false).await?;
    println!("Held");

    // A release is applied however many requests wait.
    let remote = b.feed.remote();
    remote.priority(true);
    shows([&mut a, &mut b], speaker, true).await?;
    // Each changes nothing: this person is not muted.
    let nothing = || Command::State {
        muted: false,
        deafened: false,
    };
    while remote.try_voice(nothing()) {}
    remote.priority(false);
    shows([&mut a, &mut b], speaker, false).await?;
    println!("Let go");

    // With push to talk it opens the microphone as well.
    b.feed.voice(Command::Audio(AudioPrefs {
        activation: Activation::Ptt,
        ptt_key: "F8".into(),
        ..Default::default()
    }));
    b.until("push to talk", 20, |v| {
        v.voice.audio.activation == Activation::Ptt
    })
    .await?;
    assert!(!b.view.voice.ptt_open);
    b.feed.remote().priority(true);
    b.until("an open microphone", 20, |v| v.voice.ptt_open)
        .await?;
    b.feed.remote().priority(false);
    b.until("a closed one", 20, |v| !v.voice.ptt_open).await?;
    println!("Talked");

    // A mute lets the key go, and unmuting doesn't press it.
    b.feed.remote().priority(true);
    shows([&mut a, &mut b], speaker, true).await?;
    for muted in [true, false] {
        b.feed.voice(Command::State {
            muted,
            deafened: false,
        });
        shows([&mut a, &mut b], speaker, false).await?;
    }
    quiet(&mut a, speaker).await?;
    println!("Muted");

    // So does another channel.
    b.feed.remote().priority(true);
    shows([&mut a, &mut b], speaker, true).await?;
    b.join(&studio).await?;
    shows([&mut a, &mut b], speaker, false).await?;
    quiet(&mut a, speaker).await?;
    b.feed.remote().priority(true);
    shows([&mut a, &mut b], speaker, true).await?;
    println!("Moved");

    // Without the permission the key only talks.
    let taken = a.ask(Request::MemberRoles(speaker, vec![])).await?;
    assert!(taken.ok, "{}", taken.message);
    shows([&mut a, &mut b], speaker, false).await?;
    b.until("no right", 20, |v| !v.voice.can_priority).await?;
    b.feed.remote().priority(false);
    b.until("a closed microphone", 20, |v| !v.voice.ptt_open)
        .await?;
    b.feed.remote().priority(true);
    b.until("an open microphone", 20, |v| v.voice.ptt_open)
        .await?;
    quiet(&mut a, speaker).await?;
    println!("Refused");
    b.feed.disconnect().await?;
    a.feed.disconnect().await?;
    Ok(())
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    match run(kit::fixture()).await {
        Ok(()) => println!("Done"),
        Err(error) => println!("{error:?}"),
    }
}
