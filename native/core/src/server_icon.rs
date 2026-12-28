//! A voice server's own icon (feature `server.icon`): its path, checked as
//! strictly as a category picture's; the picture a person picks for it; and
//! the last one of each bookmark, kept on this computer so the server rail
//! shows it while the server isn't connected.
//!
//! The copies are plain picture files in a folder of the profile, one for
//! each bookmark, with names that don't tell the address. They hold nothing
//! private and are checked and decoded within bounds like any picture from
//! a server, so they aren't sealed: a launch reads them without the keyring.
use crate::{
    avatars::{self, Avatar},
    migration::{NativeProfile, exists, read, write_sealed},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io, path::Path, sync::Arc};

/// The server feature.
pub const FEATURE: &str = "server.icon";
/// The permission to change the icon.
pub const MANAGE: &str = "server.manage";
/// The largest picture a server takes: its `IMAGE_MAX`.
pub const MAX_BYTES: usize = 256 * 1024;
/// The longest side sent. A larger picture is made this size first.
pub const SIDE: u32 = 512;

pub(crate) const ROUTE: &str = "/api/server-icon";
const FOLDER: &str = "native-server-icons-v1";
/// The line before the picture in a kept file, at most.
const HEAD_MAX: usize = 1024;

const WRONG_TYPE: &str = "Choose a PNG, JPEG or WebP picture.";
const UNREADABLE: &str = "That picture can't be read. Choose another one.";

/// The icon's path on the server: exactly `/api/server-icon?v=<digits>`, so
/// a hostile server cannot point the session elsewhere.
pub(crate) fn path(value: &Value) -> Option<String> {
    let path = value.as_str()?;
    let version = path.strip_prefix(ROUTE)?.strip_prefix("?v=")?;
    let ok = (1..=15).contains(&version.len()) && version.bytes().all(|b| b.is_ascii_digit());
    ok.then(|| path.to_owned())
}

/// A picture ready to be a server's icon.
#[derive(Clone, PartialEq, Eq)]
pub struct Picked {
    bytes: Arc<[u8]>,
    mime: &'static str,
    /// How it will look: square, as every icon is shown.
    pub picture: Avatar,
}

impl std::fmt::Debug for Picked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picked({}, {} bytes)", self.mime, self.bytes.len())
    }
}

impl Picked {
    pub(crate) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn mime(&self) -> &'static str {
        self.mime
    }

    /// Reads and checks the picture at `path`; the error is for the person.
    /// It blocks: not for the UI thread.
    pub fn open(path: &Path) -> Result<Self, String> {
        use std::io::Read;
        let unread = |_| "That file can't be read.".to_owned();
        if !path.is_file() {
            return Err("That file can't be read.".into());
        }
        let mut data = Vec::new();
        std::fs::File::open(path)
            .map_err(unread)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(unread)?;
        Self::new(data)
    }

    /// Checks a picture's type, by its bytes, and its size. One that isn't
    /// square, or is larger than `SIDE`, is cut to its middle and made
    /// smaller, unless that makes too large a file: apps cut it when they
    /// show it, too.
    pub fn new(data: Vec<u8>) -> Result<Self, String> {
        let mime = match &data[..] {
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => "image/png",
            [0xff, 0xd8, 0xff, ..] => "image/jpeg",
            [
                b'R',
                b'I',
                b'F',
                b'F',
                _,
                _,
                _,
                _,
                b'W',
                b'E',
                b'B',
                b'P',
                ..,
            ] => "image/webp",
            _ => return Err(WRONG_TYPE.into()),
        };
        if data.len() > MAX_BYTES {
            return Err(too_large());
        }
        let fitted = avatars::squared(&data, SIDE).map_err(|_| UNREADABLE.to_owned())?;
        let (data, mime) = match fitted.and_then(|image| encoded(image, mime)) {
            Some(made) if made.0.len() <= MAX_BYTES => made,
            _ => (data, mime),
        };
        let picture = avatars::icon(&data).map_err(|_| UNREADABLE.to_owned())?;
        Ok(Self {
            bytes: data.into(),
            mime,
            picture,
        })
    }
}

fn too_large() -> String {
    format!(
        "That picture is too large. It can be up to {} KB.",
        MAX_BYTES / 1024
    )
}

/// A photo stays a JPEG; anything else keeps its transparency as a PNG.
fn encoded(image: image::RgbaImage, mime: &str) -> Option<(Vec<u8>, &'static str)> {
    let mut out = Vec::new();
    if mime == "image/jpeg" {
        let rgb = image::DynamicImage::ImageRgba8(image).into_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&rgb)
            .ok()?;
        return Some((out, "image/jpeg"));
    }
    image
        .write_to(&mut io::Cursor::new(&mut out), image::ImageFormat::Png)
        .ok()?;
    Some((out, "image/png"))
}

/// Why the server refused a change to its icon, for the person.
pub(crate) fn refusal(status: u16, body: &[u8]) -> String {
    let reply: Value = serde_json::from_slice(body).unwrap_or_default();
    match (reply["error"].as_str(), status) {
        (Some("forbidden"), _) => "You don't have permission to change this server's icon.".into(),
        (Some("invalid"), _) => {
            "The server couldn't use that picture. Choose a PNG, JPEG or WebP.".into()
        }
        (Some("too_large"), _) | (None, 413) => too_large(),
        // As when changed too often, or with file transfer turned off.
        _ => {
            let message = crate::community::display(&reply["message"], 300);
            if message.trim().is_empty() {
                "The server couldn't change its icon. Try again in a moment.".into()
            } else {
                message
            }
        }
    }
}

/// The server didn't answer.
pub(crate) const UNREACHED: &str =
    "Couldn't reach the server. Check your connection and try again.";

/// A bookmark's icon as it was last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    /// The bookmark's address.
    pub address: String,
    /// The identity of the server it is of: another one at the same address
    /// numbers its icons alike.
    pub server: String,
    /// Its path there, with the number that rises with each upload.
    pub path: String,
    pub picture: Avatar,
}

#[derive(Serialize, Deserialize)]
struct Head {
    server: String,
    path: String,
}

fn file(address: &str) -> String {
    format!(
        "{}.icon",
        crate::moderation::hashed(&address.to_ascii_lowercase())
    )
}

impl NativeProfile {
    /// Keeps `bytes`, which decoded, as the icon of the bookmark at
    /// `address`, in place of its last one. Nothing for a server that isn't
    /// bookmarked (any more).
    pub(crate) fn keep_server_icon(
        &self,
        address: &str,
        server: &str,
        path: &str,
        bytes: &[u8],
    ) -> io::Result<()> {
        let _guard = self.icons.lock().unwrap_or_else(|p| p.into_inner());
        if self.servers().at(address).is_none() || bytes.len() > MAX_BYTES {
            return Ok(());
        }
        let folder = self.root.join(FOLDER);
        if !exists(&folder)? {
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
            }
            #[cfg(not(unix))]
            std::fs::create_dir(&folder)?;
        }
        let head = Head {
            server: server.to_owned(),
            path: path.to_owned(),
        };
        let mut data = serde_json::to_vec(&head).map_err(|_| io::ErrorKind::InvalidData)?;
        if data.len() > HEAD_MAX {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        data.push(b'\n');
        data.extend_from_slice(bytes);
        // Written whole or not at all; there is nothing to seal.
        write_sealed(&folder, &file(address), &data)
    }

    /// Deletes the icon kept for the bookmark at `address`, if there is one.
    pub(crate) fn forget_server_icon(&self, address: &str) {
        let _guard = self.icons.lock().unwrap_or_else(|p| p.into_inner());
        let _ = std::fs::remove_file(self.root.join(FOLDER).join(file(address)));
    }

    /// Deletes the icons of bookmarks that are gone or have another address.
    /// After every change to the list.
    pub(crate) fn prune_server_icons(&self) {
        let _guard = self.icons.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(kept) = std::fs::read_dir(self.root.join(FOLDER)) else {
            return;
        };
        let wanted: Vec<String> = (self.servers().bookmarks().iter())
            .map(|b| file(&format!("{}:{}", b.host, b.port)))
            .collect();
        for found in kept.flatten() {
            if !(found.file_name().to_str()).is_some_and(|name| wanted.iter().any(|w| w == name)) {
                let _ = std::fs::remove_file(found.path());
            }
        }
    }

    /// The icons kept for the bookmarks. One that can't be read is as none.
    pub(crate) fn kept_server_icons(&self) -> Vec<Kept> {
        let folder = self.root.join(FOLDER);
        let one = |address: String| {
            let data = read(&folder.join(file(&address))).ok()?;
            let at = (data.iter().take(HEAD_MAX + 1)).position(|b| *b == b'\n')?;
            let head: Head = serde_json::from_slice(&data[..at]).ok()?;
            Some(Kept {
                address,
                path: path(&Value::String(head.path))?,
                server: head.server,
                picture: avatars::icon(&data[at + 1..]).ok()?,
            })
        };
        (self.servers().bookmarks().iter())
            .filter_map(|b| one(format!("{}:{}", b.host, b.port)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invite::tests::{profile, saved, servers};
    use serde_json::json;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_fn(width, height, |x, _| {
            // Red in the middle third, blue at the sides.
            let middle = (width / 3..width - width / 3).contains(&x);
            image::Rgba(if middle {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            })
        });
        encoded(image, "image/png").unwrap().0
    }

    #[test]
    fn the_icon_stays_on_its_path() {
        for good in ["/api/server-icon?v=0", "/api/server-icon?v=123456789012345"] {
            assert_eq!(path(&json!(good)).as_deref(), Some(good));
        }
        for bad in [
            json!(null),
            json!(7),
            json!(""),
            json!("/api/server-icon"),
            json!("/api/server-icon?v="),
            json!("/api/server-icon?v=1&token=x"),
            json!("/api/server-icon?v=1#x"),
            json!("/api/server-icon?v=-1"),
            json!("/api/server-icon?v=1x"),
            json!("/api/server-icon?v=1234567890123456"),
            json!("/api/server-icon?token=x&v=1"),
            json!("/api/server-icon/../files/x?v=1"),
            json!("/api/../api/server-icon?v=1"),
            json!("/api/server-icons?v=1"),
            json!(" /api/server-icon?v=1"),
            json!("/api/server-icon?v=1\r\nX: y"),
            json!("//evil.example/api/server-icon?v=1"),
            json!("https://evil.example/api/server-icon?v=1"),
            json!("/api/category-icons/a?v=1"),
        ] {
            assert_eq!(path(&bad), None, "{bad}");
        }
    }

    #[test]
    fn a_picture_of_another_type_or_too_large_is_refused_before_it_is_sent() {
        for bad in [&b""[..], b"GIF89a....", b"<svg/>", b"RIFF1234WAVE"] {
            assert_eq!(Picked::new(bad.to_vec()), Err(WRONG_TYPE.into()));
        }
        // It has the signature, and nothing more.
        let broken = b"\x89PNG\r\n\x1a\nnothing".to_vec();
        assert_eq!(Picked::new(broken), Err(UNREADABLE.into()));
        let mut large = png(64, 64);
        large.resize(MAX_BYTES + 1, 0);
        let words = "That picture is too large. It can be up to 256 KB.";
        assert_eq!(Picked::new(large.clone()), Err(words.into()));
        // Read from a file, whatever it is called.
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("icon.txt");
        std::fs::write(&at, &large).unwrap();
        assert_eq!(Picked::open(&at), Err(words.into()));
        std::fs::write(&at, png(64, 64)).unwrap();
        assert_eq!(Picked::open(&at).unwrap().mime(), "image/png");
        assert!(Picked::open(dir.path()).is_err());
        assert!(Picked::open(&dir.path().join("none.png")).is_err());
    }

    #[test]
    fn a_picture_is_cut_to_its_middle_and_made_small_enough() {
        // Square and small enough: sent as it is.
        let own = png(300, 300);
        let same = Picked::new(own.clone()).unwrap();
        assert_eq!(same.bytes(), own);
        // Wide: its middle, which is red.
        let wide = Picked::new(png(900, 300)).unwrap();
        let sent = image::load_from_memory(wide.bytes()).unwrap().into_rgba8();
        assert_eq!(sent.dimensions(), (300, 300));
        assert!(sent.pixels().all(|p| p.0 == [255, 0, 0, 255]));
        assert_eq!(wide.picture.width, wide.picture.height);
        // Large: made `SIDE`.
        let large = Picked::new(png(1200, 1000)).unwrap();
        let sent = image::load_from_memory(large.bytes()).unwrap();
        assert_eq!((sent.width(), sent.height()), (SIDE, SIDE));
        // A photo stays a JPEG.
        let photo = encoded(image::RgbaImage::new(700, 600), "image/jpeg").unwrap();
        assert_eq!(Picked::new(photo.0).unwrap().mime(), "image/jpeg");
    }

    #[test]
    fn refusals_are_in_plain_words() {
        let said = |status, body: Value| refusal(status, body.to_string().as_bytes());
        assert_eq!(
            said(403, json!({"error":"forbidden","message":"no"})),
            "You don't have permission to change this server's icon."
        );
        assert_eq!(
            said(400, json!({"error":"invalid"})),
            "The server couldn't use that picture. Choose a PNG, JPEG or WebP."
        );
        assert_eq!(
            said(413, json!({"error":"too_large"})),
            "That picture is too large. It can be up to 256 KB."
        );
        assert_eq!(refusal(413, b""), too_large());
        assert_eq!(
            said(429, json!({"error":"slow_down","message":"Too quickly."})),
            "Too quickly."
        );
        assert_eq!(
            refusal(500, b"<html>"),
            "The server couldn't change its icon. Try again in a moment."
        );
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn each_bookmark_keeps_its_own_last_icon() {
        const HOME: &str = "home:9987";
        const DEN: &str = "den:9987";
        let dir = tempfile::tempdir().unwrap();
        let profile = profile(dir.path());
        let list = |hosts: &[&str]| servers(hosts.iter().map(|h| saved(h, None, None)).collect());
        profile.replace_servers(list(&["home", "den"])).unwrap();
        assert!(profile.kept_server_icons().is_empty());
        let v = |n: u32| format!("{ROUTE}?v={n}");
        let keep = |address: &str, server: &str, n: u32, side: u32| {
            profile
                .keep_server_icon(address, server, &v(n), &png(side, side))
                .unwrap();
        };
        let kept = || -> Vec<(String, String, String, u32)> {
            (profile.kept_server_icons().into_iter())
                .map(|k| (k.address, k.server, k.path, k.picture.width))
                .collect()
        };
        let is = |a: &str, s: &str, n, side| (a.to_owned(), s.to_owned(), v(n), side);
        // Two servers number theirs alike.
        keep(HOME, "one", 1, 20);
        keep(DEN, "two", 1, 30);
        assert_eq!(kept(), [is(HOME, "one", 1, 20), is(DEN, "two", 1, 30)]);
        // A new one takes its place, in the same file.
        keep(HOME, "one", 2, 40);
        assert_eq!(kept(), [is(HOME, "one", 2, 40), is(DEN, "two", 1, 30)]);
        let folder = dir.path().join(FOLDER);
        let files = || std::fs::read_dir(&folder).unwrap().count();
        assert_eq!(files(), 2);
        // The names don't tell the addresses.
        for file in std::fs::read_dir(&folder).unwrap() {
            let name = file.unwrap().file_name().into_string().unwrap();
            assert!(!name.contains("home") && !name.contains("den"), "{name}");
        }
        // One that isn't bookmarked keeps nothing.
        keep("elsewhere:9987", "three", 1, 20);
        assert_eq!(files(), 2);
        // The server has none any more.
        profile.forget_server_icon(HOME);
        profile.forget_server_icon(HOME);
        assert_eq!(kept(), [is(DEN, "two", 1, 30)]);
        // It goes with its bookmark.
        keep(HOME, "one", 3, 20);
        profile.replace_servers(list(&["home"])).unwrap();
        assert_eq!(kept(), [is(HOME, "one", 3, 20)]);
        assert_eq!(files(), 1);
        // One that was damaged is as none.
        let at = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap();
        std::fs::write(at.path(), b"{}\nnothing").unwrap();
        assert!(kept().is_empty());
    }
}
