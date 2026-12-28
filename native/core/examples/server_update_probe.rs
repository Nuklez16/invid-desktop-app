//! Integration fixture for a server's name and default name colour against
//! the sibling server: a member who may manage the server through a role
//! changes them, everyone is told, and a member without the permission is
//! refused.
mod kit;
use invid_core::{
    community::{Kind, RENAMES, Request, ServerChange},
    session::{Error, View},
    voice::Command,
};
use kit::{Fixture, Peer, connect};

fn last(view: &View) -> u64 {
    view.community.result.as_ref().map_or(0, |(seq, _)| *seq)
}

/// Asks for a change: Err is what the person is told.
async fn change(peer: &mut Peer, change: ServerChange) -> Result<Result<(), String>, Error> {
    let before = last(&peer.view);
    let request = Request::UpdateServer(change);
    peer.feed.voice(Command::Community(request));
    peer.until("an answer", 20, |v| last(v) > before).await?;
    let (_, outcome) = peer.view.community.result.clone().unwrap();
    assert_eq!(outcome.kind, Kind::UpdateServer);
    Ok(outcome.ok.then_some(()).ok_or(outcome.message))
}

fn name(text: &str) -> ServerChange {
    ServerChange {
        name: Some(text.into()),
        ..Default::default()
    }
}

fn colour(hex: Option<&str>) -> ServerChange {
    ServerChange {
        name_colour: Some(hex.map(str::to_owned)),
        ..Default::default()
    }
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    let mut admin = connect(&fixture, 0).await?;
    let mut manager = connect(&fixture, 1).await?;
    let mut member = connect(&fixture, 2).await?;
    let server = manager.view.community.server.clone();
    assert!(server.has(RENAMES));

    // Cleaned as it is typed, and nothing else is lost with the answer.
    change(&mut manager, name(" The\u{202e} Den "))
        .await?
        .unwrap();
    for peer in [&mut admin, &mut manager, &mut member] {
        peer.until("the name", 20, |v| v.community.server.name == "The Den")
            .await?;
        let now = &peer.view.community.server;
        assert_eq!((&now.id, &now.version), (&server.id, &server.version));
        assert!(now.has(RENAMES));
    }
    println!("Renamed");

    let green = "#46a758";
    change(&mut admin, colour(Some(green))).await?.unwrap();
    for peer in [&mut admin, &mut manager, &mut member] {
        peer.until("the colour", 20, |v| {
            v.community.server.name_colour.as_deref() == Some(green)
        })
        .await?;
        assert_eq!(peer.view.community.server.name, "The Den");
    }
    change(&mut manager, colour(None)).await?.unwrap();
    for peer in [&mut admin, &mut manager, &mut member] {
        peer.until("no colour", 20, |v| {
            v.community.server.name_colour.is_none()
        })
        .await?;
    }
    println!("Coloured");

    // Both ends count alike: the longest the core sends is taken.
    change(&mut manager, name(&"\u{1f980}".repeat(30)))
        .await?
        .unwrap();
    change(&mut manager, name(&"\u{1f980}".repeat(31)))
        .await?
        .unwrap_err();
    change(&mut manager, name("The Den")).await?.unwrap();
    let refused = change(&mut member, name("Mine")).await?.unwrap_err();
    println!("Refused: {refused}");

    // Ten a minute: the manager has sent four.
    for _ in 0..6 {
        change(&mut manager, name("The Den")).await?.unwrap();
    }
    let slow = change(&mut manager, name("Cave")).await?.unwrap_err();
    assert!(slow.contains("Try again in "), "{slow}");
    assert_eq!(admin.view.community.server.name_colour, None);
    println!("Slowed");
    Ok(())
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run(kit::fixture())).expect("the probe");
    println!("Done");
}
