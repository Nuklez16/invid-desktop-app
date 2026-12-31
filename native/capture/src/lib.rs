//! What a share captures. Windows lists screens and
//! windows and captures the one picked (Windows Graphics Capture, WASAPI
//! loopback); on Linux the desktop's ScreenCast portal asks what to share
//! and the sound comes from an app the person picks. Frames go through the
//! engine's encoder (`publish`) into the voice session's capture queue, where
//! the engine seals them for the current group. Nothing here sends anything.
//! invid-core drives it (share.rs). Without the `desktop` feature there is
//! nothing to capture.
// These files came from the WebView app (1.0.0) and keep its formatting and
// lints for now.

#[cfg(feature = "desktop")]
#[rustfmt::skip]
#[allow(clippy::all)]
mod convert;
#[rustfmt::skip]
#[allow(clippy::all)]
pub mod feed;
#[rustfmt::skip]
#[allow(clippy::all)]
mod publish;

#[cfg(all(target_os = "linux", feature = "desktop"))]
#[rustfmt::skip]
#[allow(clippy::all)]
mod app_audio;
#[cfg(all(target_os = "linux", feature = "desktop"))]
#[rustfmt::skip]
#[allow(clippy::all)]
mod portal;

#[cfg(all(windows, feature = "desktop"))]
#[rustfmt::skip]
#[allow(clippy::all)]
mod audio;
#[cfg(all(windows, feature = "desktop"))]
#[rustfmt::skip]
#[allow(clippy::all)]
mod sources;
#[cfg(all(windows, feature = "desktop"))]
#[rustfmt::skip]
#[allow(clippy::all)]
mod video;

pub use publish::publish;

/// What `publish` takes from the share's settings, as the WebView app's
/// `capture_start` received it.
pub mod session {
    pub struct Native {
        pub(super) channel_id: String,
        pub(super) bitrate: u32,
    }
    impl Native {
        pub fn new(channel_id: String, bitrate: u32) -> Self {
            Self {
                channel_id,
                bitrate,
            }
        }
    }
}

/// The D-Bus connection the app's portal requests go on, registered with
/// the portal under the app's ID first (xdg-desktop-portal 1.19 and later),
/// so the desktop names the app in its picker and can remember what the
/// person allowed. A connection of its own: the portal refuses to register
/// one that has already made a request, and GPUI's (ashpd's shared one)
/// reads the desktop's settings at start. Registering also fails where the
/// app's desktop file isn't installed (the AppImage); the requests then go
/// unregistered, as before. None without a session bus.
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub async fn portal_connection() -> Option<ashpd::zbus::Connection> {
    static CONNECTION: tokio::sync::OnceCell<Option<ashpd::zbus::Connection>> =
        tokio::sync::OnceCell::const_new();
    CONNECTION
        .get_or_init(|| async {
            let connection = match ashpd::zbus::Connection::session().await {
                Ok(connection) => connection,
                Err(error) => {
                    diagnostics::set_registration(format!("No session bus ({error})"));
                    return None;
                }
            };
            let registered = match ashpd::AppID::try_from(APP_ID) {
                Ok(id) => ashpd::register_host_app_with_connection(connection.clone(), id)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            diagnostics::set_registration(match registered {
                Ok(()) => format!("Registered as {APP_ID}"),
                Err(error) => format!("Not registered ({error})"),
            });
            Some(connection)
        })
        .await
        .clone()
}

/// The app's ID, as its desktop file is named.
#[cfg(all(target_os = "linux", feature = "desktop"))]
const APP_ID: &str = "au.invid.desktop";

/// Reads what the desktop's ScreenCast portal offers, for the diagnostics.
/// Nothing is shared or asked. Linux only; elsewhere it does nothing.
pub async fn probe_portal() {
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    {
        use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
        let proxy = match portal_connection().await {
            Some(connection) => Screencast::with_connection(connection).await,
            None => Screencast::new().await,
        };
        let found = match proxy {
            Ok(proxy) => {
                let sources = proxy
                    .available_source_types()
                    .await
                    .unwrap_or(SourceType::empty());
                let cursors = proxy
                    .available_cursor_modes()
                    .await
                    .unwrap_or(CursorMode::empty());
                let names = |pairs: &[(bool, &str)]| {
                    let named: Vec<&str> = pairs
                        .iter()
                        .filter(|(on, _)| *on)
                        .map(|(_, name)| *name)
                        .collect();
                    if named.is_empty() {
                        "none".to_string()
                    } else {
                        named.join("+")
                    }
                };
                format!(
                    "version {}, sources {}, cursor {}",
                    proxy.version(),
                    names(&[
                        (sources.contains(SourceType::MONITOR), "screen"),
                        (sources.contains(SourceType::WINDOW), "window"),
                        (sources.contains(SourceType::VIRTUAL), "virtual"),
                    ]),
                    names(&[
                        (cursors.contains(CursorMode::HIDDEN), "hidden"),
                        (cursors.contains(CursorMode::EMBEDDED), "embedded"),
                        (cursors.contains(CursorMode::METADATA), "metadata"),
                    ]),
                )
            }
            Err(error) => format!("Not available ({error})"),
        };
        diagnostics::set_portal(found);
    }
}

/// What the diagnostics report says of screen capture: the desktop's
/// portal, and how the last capture went. Only the app's own words and the
/// desktop's error messages; nothing about what was shared.
pub mod diagnostics {
    use std::sync::Mutex;

    #[derive(Default)]
    struct Notes {
        portal: Option<String>,
        registration: Option<String>,
        capture: Option<String>,
    }

    static NOTES: Mutex<Notes> = Mutex::new(Notes {
        portal: None,
        registration: None,
        capture: None,
    });

    fn note(write: impl FnOnce(&mut Notes)) {
        if let Ok(mut notes) = NOTES.lock() {
            write(&mut notes);
        }
    }

    #[cfg_attr(not(all(target_os = "linux", feature = "desktop")), allow(dead_code))]
    pub(crate) fn set_portal(text: String) {
        note(|n| n.portal = Some(text));
    }

    #[cfg_attr(not(all(target_os = "linux", feature = "desktop")), allow(dead_code))]
    pub(crate) fn set_registration(text: String) {
        note(|n| n.registration = Some(text));
    }

    /// How the last capture went (started, failed, or why it ended).
    pub fn set_capture(text: impl Into<String>) {
        let text = text.into();
        note(|n| n.capture = Some(text));
    }

    /// The report's lines, those known so far.
    pub fn lines() -> Vec<(&'static str, String)> {
        let Ok(notes) = NOTES.lock() else {
            return Vec::new();
        };
        [
            ("ScreenCast portal", notes.portal.clone()),
            ("Portal app ID", notes.registration.clone()),
            ("Last screen capture", notes.capture.clone()),
        ]
        .into_iter()
        .filter_map(|(label, value)| Some((label, value?)))
        .collect()
    }
}

#[cfg(all(target_os = "linux", feature = "desktop"))]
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
#[cfg(all(windows, feature = "desktop"))]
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

#[cfg(all(windows, feature = "desktop"))]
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

#[cfg(all(target_os = "linux", feature = "desktop"))]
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

#[cfg(not(all(any(windows, target_os = "linux"), feature = "desktop")))]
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
    let started = platform(source, sound_from, bounds, fps, feed).await;
    match &started {
        Ok(Some(_)) => {}
        Ok(None) => diagnostics::set_capture("The picker was closed"),
        Err(error) => diagnostics::set_capture(format!("Couldn't start: {error}")),
    }
    started
}

#[cfg(all(target_os = "linux", feature = "desktop"))]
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

#[cfg(all(windows, feature = "desktop"))]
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

#[cfg(not(all(any(windows, target_os = "linux"), feature = "desktop")))]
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
