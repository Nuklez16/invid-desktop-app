//! Screen sharing from a screen or window the person picks in the app.
//!
//! The WebView's own getDisplayMedia shows the system picker and cannot share
//! a window's sound, so on Windows the app lists the sources itself
//! (`capture_sources`) and captures the one picked (`capture_start`): video
//! through Windows Graphics Capture, sound through WASAPI process loopback.
//! Frames reach the page over a loopback WebSocket (socket.rs) that only the
//! page can open. Elsewhere the commands fail and the page falls back to
//! getDisplayMedia.

// Elsewhere the types and the session are declared but never filled in.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
mod audio;
#[cfg(any(windows, test))]
mod convert;
mod socket;
#[cfg(windows)]
mod sources;
#[cfg(windows)]
mod video;

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewWindow};

#[cfg(not(windows))]
const UNSUPPORTED: &str = "Screen capture is only available on Windows.";

#[derive(Debug, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Screen,
    Window,
}

#[derive(Debug, Serialize)]
pub struct Source {
    /// `screen:<HMONITOR>` or `window:<HWND>`, valid while the source exists.
    pub id: String,
    pub kind: Kind,
    /// "Screen 1", or the window's title.
    pub name: String,
    /// "2560 × 1440 · Main", or the app the window belongs to.
    pub detail: String,
    /// A JPEG about 320 pixels wide; None when the picture could not be taken.
    pub thumbnail: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
pub struct Sources {
    pub sources: Vec<Source>,
    /// Whether this Windows can capture an app's sound on its own.
    pub audio: bool,
}

#[derive(Debug, Serialize)]
pub struct Started {
    /// `ws://127.0.0.1:PORT/TOKEN`, a new one for every start.
    pub url: String,
    /// The first frame's size; frames of a resized window may differ.
    pub width: u32,
    pub height: u32,
    /// Whether sound is being captured.
    pub audio: bool,
}

/// The running share, if any.
#[derive(Default)]
pub struct Capture {
    session: Mutex<Option<Session>>,
    /// Starts one at a time, so two quick starts cannot both end up running.
    starting: tokio::sync::Mutex<u64>,
}

struct Session {
    generation: u64,
    server: tauri::async_runtime::JoinHandle<()>,
    #[cfg(windows)]
    media: Media,
}

impl Capture {
    /// Stops the share. Blocks until the capture threads have finished.
    pub fn stop(&self) {
        let session = self.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take();
        if let Some(session) = session {
            session.stop();
        }
    }

    /// Stops the share if it is still the one started as `generation`.
    fn stop_generation(&self, generation: u64) {
        let session = {
            let mut slot = self.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            slot.take_if(|session| session.generation == generation)
        };
        if let Some(session) = session {
            session.stop();
        }
    }
}

impl Session {
    fn stop(self) {
        self.server.abort();
        #[cfg(windows)]
        self.media.stop();
    }
}

/// Only the main window shares screens; the tray menu has no business here.
fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" { Ok(()) } else { Err("Screen capture is only available in the main window.".into()) }
}

#[tauri::command]
pub async fn capture_sources(window: WebviewWindow) -> Result<Sources, String> {
    main_only(&window)?;
    #[cfg(windows)]
    {
        tauri::async_runtime::spawn_blocking(sources::list).await.map_err(|error| error.to_string())
    }
    #[cfg(not(windows))]
    Err(UNSUPPORTED.into())
}

/// Shares `source` scaled to fit inside `width` × `height` at up to `fps`
/// frames a second, replacing any share already running.
#[tauri::command]
pub async fn capture_start(
    app: AppHandle,
    window: WebviewWindow,
    source: String,
    width: u32,
    height: u32,
    fps: u32,
    audio: bool,
) -> Result<Started, String> {
    main_only(&window)?;
    if !(16..=7680).contains(&width) || !(16..=4320).contains(&height) || !(1..=60).contains(&fps) {
        return Err("Those screen share settings are not valid.".into());
    }
    #[cfg(windows)]
    {
        start(app, source, (width, height), fps, audio).await
    }
    #[cfg(not(windows))]
    {
        let _ = (app, source, audio);
        Err(UNSUPPORTED.into())
    }
}

#[tauri::command]
pub async fn capture_stop(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    tauri::async_runtime::spawn_blocking(move || app.state::<Capture>().stop()).await.map_err(|error| error.to_string())
}

#[cfg(windows)]
async fn start(app: AppHandle, source: String, bounds: (u32, u32), fps: u32, audio: bool) -> Result<Started, String> {
    let capture = app.state::<Capture>();
    let mut generation = capture.starting.lock().await;
    *generation += 1;
    let generation = *generation;

    let background = app.clone();
    tauri::async_runtime::spawn_blocking(move || background.state::<Capture>().stop())
        .await
        .map_err(|error| error.to_string())?;

    let failed = |_| "Could not start screen capture.".to_string();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(failed)?;
    let port = listener.local_addr().map_err(failed)?.port();
    let token = socket::new_token()?;
    let (feed, receivers) = socket::feed();

    let media = tauri::async_runtime::spawn_blocking(move || Media::start(&source, bounds, fps, audio, feed))
        .await
        .map_err(|error| error.to_string())??;
    let started = Started {
        url: format!("ws://127.0.0.1:{port}/{token}"),
        width: media.size.0,
        height: media.size.1,
        audio: media.audio.is_some(),
    };

    // Held until the session is stored, so a share that ends at once still
    // finds it to stop.
    let mut slot = capture.session.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let ended = app.clone();
    let server = tauri::async_runtime::spawn(async move {
        socket::serve(listener, token, receivers).await;
        // The page went away or the share ended: nothing is left to send to.
        let _ =
            tauri::async_runtime::spawn_blocking(move || ended.state::<Capture>().stop_generation(generation)).await;
    });
    *slot = Some(Session { generation, server, media });
    Ok(started)
}

/// The capture threads of a share.
#[cfg(windows)]
struct Media {
    size: (u32, u32),
    video: video::Video,
    audio: Option<audio::Audio>,
}

#[cfg(windows)]
impl Media {
    fn start(source: &str, bounds: (u32, u32), fps: u32, with_audio: bool, feed: socket::Feed) -> Result<Self, String> {
        let target = sources::Target::parse(source).ok_or("That screen or window is no longer available.")?;
        let sound = feed.audio.clone();
        let (video, size) = video::Video::start(target, bounds, fps, feed)?;
        // A window brings its app's sound; a screen brings everything but
        // this app's own, so the call is not sent back to itself. A share
        // whose sound cannot start goes on without it.
        let audio = match target {
            _ if !with_audio || !sources::audio_supported() => None,
            sources::Target::Window(_) => {
                target.process().and_then(|process| audio::Audio::start(process, true, sound))
            }
            sources::Target::Screen(_) => audio::Audio::start(std::process::id(), false, sound),
        };
        Ok(Self { size, video, audio })
    }

    fn stop(self) {
        if let Some(audio) = self.audio {
            audio.stop();
        }
        self.video.stop();
    }
}
