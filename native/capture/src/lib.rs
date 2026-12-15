//! What a share captures: the WebView app's own capture code
//! (src-tauri/src/capture), shared file for file. Windows lists screens and
//! windows and captures the one picked (Windows Graphics Capture, WASAPI
//! loopback); on Linux the desktop's ScreenCast portal asks what to share
//! and the sound comes from an app the person picks. Frames go through the
//! engine's encoder (`publish`) into the voice session's capture queue, where
//! the engine seals them for the current group. Nothing here sends anything.
//! invid-core drives it (share.rs).
#![allow(dead_code)]
// The shared files keep the WebView app's formatting and are linted with
// its toolchain (src-tauri), so neither is applied again here.

#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/convert.rs"]
mod convert;
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/feed.rs"]
pub mod feed;
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/publish.rs"]
mod publish;

#[cfg(target_os = "linux")]
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/app_audio.rs"]
mod app_audio;
#[cfg(target_os = "linux")]
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/portal.rs"]
mod portal;

#[cfg(windows)]
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/audio.rs"]
mod audio;
#[cfg(windows)]
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/sources.rs"]
mod sources;
#[cfg(windows)]
#[rustfmt::skip]
#[allow(clippy::all)]
#[path = "../../../src-tauri/src/capture/video.rs"]
mod video;

pub use publish::publish;

/// What `publish` takes from the share's settings, as the WebView app's
/// `capture_start` received it.
pub mod session {
    pub struct Native {
        pub(super) port: u16,
        pub(super) channel_id: String,
        pub(super) bitrate: u32,
    }
    impl Native {
        pub fn new(channel_id: String, bitrate: u32) -> Self {
            Self {
                port: 0,
                channel_id,
                bitrate,
            }
        }
    }
}

/// portal.rs: registers the app's ID with the portal once per run, so the
/// desktop can remember what the person allowed (not sandboxed).
#[cfg(target_os = "linux")]
async fn register_app() {
    static REGISTERED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    REGISTERED
        .get_or_init(|| async {
            if let Ok(id) = ashpd::AppID::try_from("au.invid.desktop") {
                let _ = ashpd::register_host_app(id).await;
            }
        })
        .await;
}
#[cfg(target_os = "linux")]
use tokio::spawn;

/// What can be shared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Screen,
    Window,
    /// An app whose sound can go with the picture (Linux).
    App,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// What starts it (Windows: valid while the screen or window exists).
    pub id: String,
    pub kind: Kind,
    /// "Screen 1", a window's title or an app's name.
    pub name: String,
    pub detail: String,
}

/// The latest listing of what can be shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sources {
    /// Screens and windows (Windows). Empty where the desktop picks.
    pub screens: Vec<Source>,
    /// Apps whose sound can be shared (Linux).
    pub apps: Vec<Source>,
    /// Whether sound can go with a share.
    pub audio: bool,
    /// The desktop's own picker asks what to share (Linux).
    pub portal: bool,
    /// A small JPEG picture of each screen or window that could be taken,
    /// by source id (Windows, about 320 pixels wide). None on Linux, where
    /// the desktop's picker shows its own, as in 1.0.0.
    pub thumbnails: std::collections::BTreeMap<String, std::sync::Arc<[u8]>>,
}

/// The largest thumbnail kept.
const THUMBNAIL_MAX: usize = 1024 * 1024;

/// A source only test builds offer: a flat picture of a known colour,
/// through the same encoder, encryption and relay as a real screen.
#[cfg(feature = "test-source")]
pub const TEST_SOURCE: &str = "test:pattern";

/// What can be shared now. Blocking: run it off the session's loop.
pub fn list() -> Result<Sources, String> {
    #[allow(unused_mut)]
    let mut sources = list_platform()?;
    #[cfg(feature = "test-source")]
    sources.screens.push(Source {
        id: TEST_SOURCE.into(),
        kind: Kind::Screen,
        name: "Test pattern".into(),
        detail: String::new(),
    });
    Ok(sources)
}

#[cfg(windows)]
fn list_platform() -> Result<Sources, String> {
    use base64::Engine as _;
    let found = sources::list();
    let thumbnails = (found.sources.iter())
        .filter_map(|source| {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(source.thumbnail.as_deref()?)
                .ok()
                .filter(|bytes| bytes.len() <= THUMBNAIL_MAX)?;
            Some((source.id.clone(), std::sync::Arc::from(bytes)))
        })
        .collect();
    Ok(Sources {
        thumbnails,
        screens: (found.sources.into_iter())
            .map(|source| Source {
                kind: match source.kind {
                    sources::Kind::Screen => Kind::Screen,
                    sources::Kind::Window => Kind::Window,
                },
                id: source.id,
                name: source.name,
                detail: source.detail,
            })
            .collect(),
        apps: Vec::new(),
        audio: found.audio,
        portal: false,
    })
}

#[cfg(target_os = "linux")]
fn list_platform() -> Result<Sources, String> {
    // No sound server only means no app sound to offer.
    let apps = app_audio::apps().unwrap_or_default();
    Ok(Sources {
        screens: Vec::new(),
        apps: (apps.into_iter())
            .map(|app| Source {
                id: app.id,
                kind: Kind::App,
                name: app.name,
                detail: String::new(),
            })
            .collect(),
        audio: true,
        portal: true,
        thumbnails: Default::default(),
    })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn list_platform() -> Result<Sources, String> {
    Err("Screen sharing is only available on Windows and Linux.".into())
}

/// The capture threads of a running share.
pub struct Media {
    stop: Box<dyn FnOnce() + Send>,
    /// The first frames' size.
    pub size: (u32, u32),
    /// Whether sound is captured with the picture.
    pub audio: bool,
    /// What is shared, in words for the person.
    pub name: String,
}

impl Media {
    /// Stops capturing. Blocking: joins the capture threads.
    pub fn stop(self) {
        (self.stop)()
    }
}

/// Starts capturing what `source` names (Linux: whatever the desktop's
/// picker returns; `source` is ignored) with `sound_from`'s sound, scaled
/// to fit `bounds`, at up to `fps`. `Ok(None)` when the person closed the
/// desktop's picker.
pub async fn start(
    source: Option<String>,
    sound_from: Option<String>,
    bounds: (u32, u32),
    fps: u32,
    feed: feed::Feed,
) -> Result<Option<Media>, String> {
    #[cfg(feature = "test-source")]
    if source.as_deref() == Some(TEST_SOURCE) {
        return Ok(Some(pattern(bounds, fps, feed)));
    }
    platform(source, sound_from, bounds, fps, feed).await
}

#[cfg(target_os = "linux")]
async fn platform(
    _source: Option<String>,
    sound_from: Option<String>,
    bounds: (u32, u32),
    fps: u32,
    feed: feed::Feed,
) -> Result<Option<Media>, String> {
    let sound = feed.audio.clone();
    let Some((video, size, kind)) = portal::Video::start(bounds, fps, feed).await? else {
        return Ok(None);
    };
    let audio = match sound_from {
        Some(id) => tokio::task::spawn_blocking(move || app_audio::Audio::start(&id, sound))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    Ok(Some(Media {
        size,
        audio: audio.is_some(),
        name: if kind == portal::Kind::Window {
            "A window".into()
        } else {
            "Your screen".into()
        },
        stop: Box::new(move || {
            if let Some(audio) = audio {
                audio.stop();
            }
            video.stop();
        }),
    }))
}

#[cfg(windows)]
async fn platform(
    source: Option<String>,
    sound_from: Option<String>,
    bounds: (u32, u32),
    fps: u32,
    feed: feed::Feed,
) -> Result<Option<Media>, String> {
    use sources::Target;
    let gone = || "That screen or window is no longer available.".to_string();
    let source = source.ok_or("Choose a screen or window to share.")?;
    let target = Target::parse(&source).ok_or_else(gone)?;
    let with_audio = sound_from.is_some();
    tokio::task::spawn_blocking(move || {
        let sound = feed.audio.clone();
        let (video, size) = video::Video::start(target, bounds, fps, feed)?;
        // As the WebView app: a window brings its app's sound; a screen
        // brings everything but this app's own.
        let audio = match target {
            _ if !with_audio || !sources::audio_supported() => None,
            Target::Window(_) => target
                .process()
                .and_then(|process| audio::Audio::start(process, true, sound)),
            Target::Screen(_) => audio::Audio::start(std::process::id(), false, sound),
        };
        Ok(Some(Media {
            size,
            audio: audio.is_some(),
            name: match target {
                Target::Window(_) => "A window".into(),
                Target::Screen(_) => "Your screen".into(),
            },
            stop: Box::new(move || {
                if let Some(audio) = audio {
                    audio.stop();
                }
                video.stop();
            }),
        }))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(not(any(windows, target_os = "linux")))]
async fn platform(
    _: Option<String>,
    _: Option<String>,
    _: (u32, u32),
    _: u32,
    _: feed::Feed,
) -> Result<Option<Media>, String> {
    Err("Screen sharing is only available on Windows and Linux.".into())
}

/// The test pattern: flat limited-range BT.709 teal (Y 100, U 150, V 70),
/// sent as the capture code sends a screen's frames.
#[cfg(feature = "test-source")]
fn pattern(bounds: (u32, u32), fps: u32, feed: feed::Feed) -> Media {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let size = convert::fit((1280, 720), bounds);
    let running = Arc::new(AtomicBool::new(true));
    let alive = running.clone();
    let thread = std::thread::spawn(move || {
        let (w, h) = size;
        let luma = (w * h) as usize;
        let mut frame = feed::video_header(w, h).to_vec();
        frame.extend(std::iter::repeat_n(100u8, luma));
        frame.extend(std::iter::repeat_n(150u8, luma / 4));
        frame.extend(std::iter::repeat_n(70u8, luma / 4));
        let frame = Arc::new(frame);
        let interval = std::time::Duration::from_secs(1) / fps.max(1);
        while alive.load(Ordering::Acquire) {
            feed.video.send_replace(Some(frame.clone()));
            std::thread::sleep(interval);
        }
        feed.end("Screen sharing was stopped.");
    });
    Media {
        size,
        audio: false,
        name: "Test pattern".into(),
        stop: Box::new(move || {
            running.store(false, Ordering::Release);
            let _ = thread.join();
        }),
    }
}
