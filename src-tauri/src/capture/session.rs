//! The running share on Windows: what can be shared, starting, switching and
//! stopping.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::sources::{self, Sources, Target};
use super::{audio, socket, video};

#[derive(Debug, Serialize)]
pub struct Started {
    /// `ws://127.0.0.1:PORT/TOKEN`, a new one for every start. It also names
    /// the share to `capture_stop`.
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
    /// Starts and stops take turns: a stop asked for during a start waits for
    /// it, and two quick starts cannot both end up running.
    turn: tokio::sync::Mutex<()>,
    /// The ids the latest listing offered; only those can be started.
    listed: Mutex<HashSet<String>>,
}

struct Session {
    url: String,
    server: tauri::async_runtime::JoinHandle<()>,
    media: Media,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Capture {
    /// Stops the share, whichever it is. Blocks until its capture threads
    /// have finished.
    pub fn stop(&self) {
        let session = lock(&self.session).take();
        if let Some(session) = session {
            session.stop();
        }
    }

    /// Stops the share if it is still the one started at `url`; a share that
    /// has since been replaced is left alone.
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
        self.media.stop();
    }
}

fn joined(error: tauri::Error) -> String {
    error.to_string()
}

pub async fn list(app: AppHandle) -> Result<Sources, String> {
    let found = tauri::async_runtime::spawn_blocking(sources::list).await.map_err(joined)?;
    *lock(&app.state::<Capture>().listed) = found.sources.iter().map(|source| source.id.clone()).collect();
    Ok(found)
}

/// Starts sharing `source`, replacing the running share only once the new one
/// runs: a source that cannot be shared leaves the running share as it was.
pub async fn start(app: AppHandle, source: String, bounds: (u32, u32), fps: u32, audio: bool) -> Result<Started, String> {
    let capture = app.state::<Capture>();
    let _turn = capture.turn.lock().await;
    let gone = || "That screen or window is no longer available.".to_string();
    if !lock(&capture.listed).contains(&source) {
        return Err(gone());
    }
    let target = Target::parse(&source).ok_or_else(gone)?;

    let failed = |_| "Could not start screen capture.".to_string();
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.map_err(failed)?;
    let port = listener.local_addr().map_err(failed)?.port();
    let token = socket::new_token()?;
    let url = format!("ws://127.0.0.1:{port}/{token}");
    let (feed, receivers) = socket::feed();

    let media = tauri::async_runtime::spawn_blocking(move || Media::start(target, bounds, fps, audio, feed))
        .await
        .map_err(joined)??;
    let started = Started { url: url.clone(), width: media.size.0, height: media.size.1, audio: media.audio.is_some() };

    // Held until the session is stored, so a share that ends at once still
    // finds it to stop.
    let replaced = {
        let mut slot = lock(&capture.session);
        let ended = app.clone();
        let served = url.clone();
        let server = tauri::async_runtime::spawn(async move {
            socket::serve(listener, token, receivers).await;
            // The page went away or the share ended: nothing is left to send to.
            let _ = tauri::async_runtime::spawn_blocking(move || ended.state::<Capture>().stop_url(&served)).await;
        });
        slot.replace(Session { url, server, media })
    };
    if let Some(old) = replaced {
        tauri::async_runtime::spawn_blocking(move || old.stop()).await.map_err(joined)?;
    }
    Ok(started)
}

/// Stops the share started at `url`, after any start in progress.
pub async fn stop(app: AppHandle, url: String) -> Result<(), String> {
    let capture = app.state::<Capture>();
    let _turn = capture.turn.lock().await;
    let background = app.clone();
    tauri::async_runtime::spawn_blocking(move || background.state::<Capture>().stop_url(&url)).await.map_err(joined)
}

/// The capture threads of a share.
struct Media {
    size: (u32, u32),
    video: video::Video,
    audio: Option<audio::Audio>,
}

impl Media {
    fn start(target: Target, bounds: (u32, u32), fps: u32, with_audio: bool, feed: socket::Feed) -> Result<Self, String> {
        let sound = feed.audio.clone();
        let (video, size) = video::Video::start(target, bounds, fps, feed)?;
        // A window brings its app's sound; a screen brings everything but
        // this app's own, so the call is not sent back to itself. A share
        // whose sound cannot start goes on without it.
        let audio = match target {
            _ if !with_audio || !sources::audio_supported() => None,
            Target::Window(_) => target.process().and_then(|process| audio::Audio::start(process, true, sound)),
            Target::Screen(_) => audio::Audio::start(std::process::id(), false, sound),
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
