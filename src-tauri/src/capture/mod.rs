//! Screen sharing from a screen or window the person picks in the app.
//!
//! The WebView's own getDisplayMedia shows the system picker and cannot share
//! a window's sound, so on Windows the app lists the sources itself
//! (`capture_sources`) and captures the one picked (`capture_start`): video
//! through Windows Graphics Capture, sound through WASAPI process loopback.
//! Frames reach the page over a loopback WebSocket (socket.rs) that only the
//! page can open. Elsewhere the commands fail and the page falls back to
//! getDisplayMedia.

#[cfg(windows)]
mod audio;
#[cfg(any(windows, test))]
mod convert;
#[cfg(windows)]
mod session;
#[cfg(any(windows, test))]
mod socket;
#[cfg(windows)]
mod sources;
#[cfg(windows)]
mod video;

use tauri::WebviewWindow;

#[cfg(windows)]
use tauri::AppHandle;

#[cfg(windows)]
pub use session::Capture;

/// Nothing is ever shared here, so there is nothing to stop.
#[cfg(not(windows))]
#[derive(Default)]
pub struct Capture;

#[cfg(not(windows))]
impl Capture {
    pub fn stop(&self) {}
}

#[cfg(not(windows))]
const UNSUPPORTED: &str = "Screen capture is only available on Windows.";

/// Only the main window shares screens; the tray menu has no business here.
fn main_only(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" { Ok(()) } else { Err("Screen capture is only available in the main window.".into()) }
}

/// The screens and windows that can be shared, with a picture of each. Only
/// the ids of the latest listing can be started.
#[cfg(windows)]
#[tauri::command]
pub async fn capture_sources(app: AppHandle, window: WebviewWindow) -> Result<sources::Sources, String> {
    main_only(&window)?;
    session::list(app).await
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn capture_sources(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    Err(UNSUPPORTED.into())
}

/// Shares `source` scaled to fit inside `width` × `height` at up to `fps`
/// frames a second, replacing any share already running once it runs.
#[cfg(windows)]
#[tauri::command]
pub async fn capture_start(
    app: AppHandle,
    window: WebviewWindow,
    source: String,
    width: u32,
    height: u32,
    fps: u32,
    audio: bool,
) -> Result<session::Started, String> {
    main_only(&window)?;
    if !(16..=7680).contains(&width) || !(16..=4320).contains(&height) || !(1..=60).contains(&fps) {
        return Err("Those screen share settings are not valid.".into());
    }
    session::start(app, source, (width, height), fps, audio).await
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn capture_start(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    Err(UNSUPPORTED.into())
}

/// Stops the share `capture_start` answered with `url`. One already replaced
/// is left alone, so a late stop cannot end the share that followed it.
#[cfg(windows)]
#[tauri::command]
pub async fn capture_stop(app: AppHandle, window: WebviewWindow, url: String) -> Result<(), String> {
    main_only(&window)?;
    session::stop(app, url).await
}

#[cfg(not(windows))]
#[tauri::command]
pub async fn capture_stop(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)
}
