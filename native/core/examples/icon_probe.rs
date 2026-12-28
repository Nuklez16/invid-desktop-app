//! Integration fixture for the server's own icon against the sibling
//! server: a member who may manage the server through a role sets it,
//! replaces it and removes it; everyone is told and fetches it; and a member
//! without the permission is refused.
mod kit;
use invid_core::{
    server_icon::{FEATURE, Picked},
    session::Error,
    text::ServerPicture,
    voice::Command,
};
use kit::{Fixture, Peer, connect};

/// A PNG of one colour.
fn picture(width: u32, height: u32, colour: [u8; 4]) -> Picked {
    let mut file = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(colour))
        .write_to(&mut file, image::ImageFormat::Png)
        .expect("a PNG");
    Picked::new(file.into_inner()).expect("a usable picture")
}

async fn set(peer: &Peer, picked: Option<Picked>) -> Result<(), String> {
    let (command, reply) = Command::server_icon(picked);
    peer.feed.voice(command);
    reply.await.expect("an answer")
}

/// The icon a peer is told of, fetched: its side and first pixel.
async fn fetched(peer: &Peer) -> (u32, u32, [u8; 4]) {
    let path = peer.view.community.server.icon.clone().expect("an icon");
    let (command, reply) = Command::picture(ServerPicture::Icon(path));
    peer.feed.voice(command);
    let icon = reply.await.expect("an answer").expect("the picture");
    (
        icon.width,
        icon.height,
        icon.rgba()[..4].try_into().unwrap(),
    )
}

/// The icon files this peer keeps.
fn kept(peer: &Peer) -> usize {
    std::fs::read_dir(peer.root.path().join("native-server-icons-v1")).map_or(0, |d| d.count())
}

async fn run(fixture: Fixture) -> Result<(), Error> {
    const RED: [u8; 4] = [200, 30, 30, 255];
    const BLUE: [u8; 4] = [30, 30, 200, 255];
    let mut admin = connect(&fixture, 0).await?;
    let mut manager = connect(&fixture, 1).await?;
    let mut member = connect(&fixture, 2).await?;
    for peer in [&admin, &manager, &member] {
        assert!(peer.view.community.server.has(FEATURE));
        assert_eq!(peer.view.community.server.icon, None);
    }

    set(&manager, Some(picture(700, 400, RED))).await.unwrap();
    for peer in [&mut admin, &mut manager, &mut member] {
        peer.until("the icon", 20, |v| v.community.server.icon.is_some())
            .await?;
        assert_eq!(fetched(peer).await, (256, 256, RED));
        assert_eq!(kept(peer), 1);
    }
    println!("Set");

    let first = member.view.community.server.icon.clone();
    set(&admin, Some(picture(64, 64, BLUE))).await.unwrap();
    for peer in [&mut admin, &mut manager, &mut member] {
        peer.until("the new icon", 20, |v| v.community.server.icon != first)
            .await?;
        assert_eq!(fetched(peer).await, (64, 64, BLUE));
        assert_eq!(kept(peer), 1);
    }
    println!("Replaced");

    let words = "You don't have permission to change this server's icon.";
    for picked in [Some(picture(64, 64, RED)), None] {
        assert_eq!(set(&member, picked).await, Err(words.into()));
    }
    println!("Refused");

    set(&manager, None).await.unwrap();
    for peer in [&mut admin, &mut manager, &mut member] {
        peer.until("no icon", 20, |v| v.community.server.icon.is_none())
            .await?;
    }
    println!("Removed");
    Ok(())
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(run(kit::fixture())).expect("the probe");
    println!("Done");
}
