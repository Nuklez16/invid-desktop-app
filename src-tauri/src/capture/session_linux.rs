//! The running share on Linux: the desktop's picker for the picture
//! (portal.rs), an app the person picks for the sound (app_audio.rs), and
//! the same encoding and sending as Windows (publish.rs). Starts and stops
//! take turns, a new share replaces the old only once it runs, and a late
//! stop can't end the share that followed it, as on Windows.
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::app_audio::{self, App};
use super::portal::{Kind, Video};
use super::publish::publish;
use super::feed;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Native {
    pub(super) port: u16,
    pub(super) channel_id: String,
    pub(super) bitrate: u32,
}

#[derive(Debug, Serialize)]
pub struct Started {
    /// Opaque handle used by capture_stop.
    pub url: String,
    /// The first frames' size.
    pub width: u32,
    pub height: u32,
    /// Whether sound is being captured.
    pub audio: bool,
    /// What the person picked in the desktop's picker.
    pub kind: &'static str,
}

/// What the share menu offers on Linux: no list of screens and windows (the
/// desktop's picker shows them), and the apps whose sound can be shared.
#[derive(Serialize)]
pub struct Sources {
    pub sources: [(); 0],
    pub audio: bool,
    pub apps: Vec<App>,
    /// The desktop asks what to share.
    pub portal: bool,
}

#[derive(Default)]
pub struct Capture {
    session: Mutex<Option<Session>>,
    turn: tokio::sync::Mutex<()>,
}

struct Session {
    url: String,
    server: tauri::async_runtime::JoinHandle<()>,
    video: Video,
    audio: Option<app_audio::Audio>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Capture {
    pub fn stop(&self) {
        let session = lock(&self.session).take();
        if let Some(session) = session {
            session.stop();
        }
    }
    fn stop_url(&self, url: &str) {
        let session = lock(&self.session).take_if(|session| session.url == url);
        if let Some(session) = session {
            session.stop();
        }
    }
}

impl Session {
    fn stop(self) {
        self.server.abort();
        if let Some(audio) = self.audio {
            audio.stop();
        }
        self.video.stop();
    }
}

pub async fn list() -> Result<Sources, String> {
    let apps = tauri::async_runtime::spawn_blocking(app_audio::apps).await.map_err(|error| error.to_string())?.unwrap_or_default();
    Ok(Sources { sources: [], audio: true, apps, portal: true })
}

/// Asks the desktop what to share and starts sharing it, with app
/// `sound_from`'s sound if given. `Ok(None)` when the person closed the
/// desktop's picker: whatever was being shared goes on.
pub async fn start(
    app: AppHandle,
    bounds: (u32, u32),
    fps: u32,
    sound_from: Option<String>,
    native: Native,
) -> Result<Option<Started>, String> {
    let capture = app.state::<Capture>();
    let _turn = capture.turn.lock().await;
    let direct = app.state::<crate::tunnel::Tunnels>().native_capture(native.port)?;
    let url = feed::new_handle()?;
    let (feed, receivers) = feed::feed();
    let sound = feed.audio.clone();
    let Some((video, size, kind)) = Video::start(bounds, fps, feed).await? else { return Ok(None) };
    let audio = match sound_from {
        Some(id) => tauri::async_runtime::spawn_blocking(move || app_audio::Audio::start(&id, sound)).await.ok().flatten(),
        None => None,
    };
    let started = Started {
        url: url.clone(),
        width: size.0,
        height: size.1,
        audio: audio.is_some(),
        kind: if kind == Kind::Window { "window" } else { "screen" },
    };
    let replaced = {
        let mut slot = lock(&capture.session);
        let ended = app.clone();
        let served = url.clone();
        let server = tauri::async_runtime::spawn(async move {
            use tauri::Emitter;
            publish(direct, native, fps, receivers).await;
            let _ = ended.emit_to("main", "voice-capture-ended", &served);
            let _ = tauri::async_runtime::spawn_blocking(move || ended.state::<Capture>().stop_url(&served)).await;
        });
        slot.replace(Session { url, server, video, audio })
    };
    if let Some(old) = replaced {
        tauri::async_runtime::spawn_blocking(move || old.stop()).await.map_err(|error| error.to_string())?;
    }
    Ok(Some(started))
}

pub async fn stop(app: AppHandle, url: String) -> Result<(), String> {
    let capture = app.state::<Capture>();
    let _turn = capture.turn.lock().await;
    let background = app.clone();
    tauri::async_runtime::spawn_blocking(move || background.state::<Capture>().stop_url(&url))
        .await
        .map_err(|error| error.to_string())
}
