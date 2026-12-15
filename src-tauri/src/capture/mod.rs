//! Screen sharing from a screen or window the person picks in the app.
//!
//! The WebView's own getDisplayMedia shows the system picker and cannot share
//! a window's sound, so on Windows the app lists the sources itself
//! (`capture_sources`) and captures the one picked (`capture_start`): video
//! through Windows Graphics Capture, sound through WASAPI process loopback.
//! On Linux the desktop's ScreenCast portal asks what to share and sends the
//! picture through PipeWire (portal.rs), and the sound comes from an app the
//! person picks (app_audio.rs); `capture_sources` lists those apps.
//! Frames stay in native bounded queues until encrypted for the current group.

#[cfg(windows)]
mod audio;
#[cfg(any(windows, target_os = "linux", test))]
mod convert;
#[cfg(any(windows, target_os = "linux", test))]
mod feed;
#[cfg(any(windows, target_os = "linux"))]
mod publish;
#[cfg(windows)]
mod session;
#[cfg(windows)]
mod sources;
#[cfg(windows)]
mod video;

#[cfg(target_os = "linux")]
mod app_audio;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
#[path = "session_linux.rs"]
mod session;

// What portal.rs needs from the app around it. The native app
// (native/core/src/capture.rs) shares portal.rs and gives its own.
#[cfg(target_os = "linux")]
use crate::portal::register_app;
#[cfg(target_os = "linux")]
use tauri::async_runtime::spawn;

use tauri::WebviewWindow;

#[cfg(any(windows, target_os = "linux"))]
use tauri::AppHandle;

#[cfg(any(windows, target_os = "linux"))]
pub use session::Capture;

/// Nothing is ever shared here, so there is nothing to stop.
#[cfg(not(any(windows, target_os = "linux")))]
#[derive(Default)]
pub struct Capture;

#[cfg(not(any(windows, target_os = "linux")))]
impl Capture {
    pub fn stop(&self) {}
}

#[cfg(not(any(windows, target_os = "linux")))]
const UNSUPPORTED: &str = "Screen capture is only available on Windows and Linux.";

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

/// On Linux: no screens or windows (the desktop's picker shows them), and the
/// apps whose sound can be shared.
#[cfg(target_os = "linux")]
#[tauri::command]
pub async fn capture_sources(window: WebviewWindow) -> Result<session::Sources, String> {
    main_only(&window)?;
    session::list().await
}

#[cfg(not(any(windows, target_os = "linux")))]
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
    native: session::Native,
) -> Result<session::Started, String> {
    main_only(&window)?;
    if !(16..=7680).contains(&width) || !(16..=4320).contains(&height) || !(1..=60).contains(&fps) {
        return Err("Those screen share settings are not valid.".into());
    }
    session::start(app, source, (width, height), fps, audio, native).await
}

/// On Linux the desktop asks what to share; `sound_from` names the app whose
/// sound goes with it. `None` when the person closed the desktop's picker.
#[cfg(target_os = "linux")]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn capture_start(
    app: AppHandle,
    window: WebviewWindow,
    width: u32,
    height: u32,
    fps: u32,
    audio: bool,
    sound_from: Option<String>,
    native: session::Native,
) -> Result<Option<session::Started>, String> {
    main_only(&window)?;
    if !(16..=7680).contains(&width) || !(16..=4320).contains(&height) || !(1..=60).contains(&fps) {
        return Err("Those screen share settings are not valid.".into());
    }
    session::start(app, (width, height), fps, sound_from.filter(|_| audio), native).await
}

#[cfg(not(any(windows, target_os = "linux")))]
#[tauri::command]
pub async fn capture_start(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)?;
    Err(UNSUPPORTED.into())
}

/// Stops the share `capture_start` answered with `url`. One already replaced
/// is left alone, so a late stop cannot end the share that followed it.
#[cfg(any(windows, target_os = "linux"))]
#[tauri::command]
pub async fn capture_stop(app: AppHandle, window: WebviewWindow, url: String) -> Result<(), String> {
    main_only(&window)?;
    session::stop(app, url).await
}

#[cfg(not(any(windows, target_os = "linux")))]
#[tauri::command]
pub async fn capture_stop(window: WebviewWindow) -> Result<(), String> {
    main_only(&window)
}

/// `--smoke-test=share` (smoke.rs): the desktop's portal picks what to
/// share, frames are counted and encoded, and app `sound_from`'s sound is
/// recorded, all through the share's own code, for three seconds.
#[cfg(target_os = "linux")]
pub async fn smoke_share(sound_from: String) -> Result<String, String> {
    use std::sync::{Arc, Mutex, atomic::AtomicU32};
    use std::time::{Duration, Instant};
    let (feed, mut receivers) = feed::feed();
    let sound = feed.audio.clone();
    let (video, size, kind) = portal::Video::start((1280, 720), 30, feed).await?.ok_or("the desktop's picker was closed")?;
    let apps = tauri::async_runtime::spawn_blocking(app_audio::apps).await.map_err(|e| e.to_string())??;
    let audio = if let Some(app) = apps.iter().find(|app| app.id == sound_from || app.name == sound_from) {
        let id = app.id.clone();
        tauri::async_runtime::spawn_blocking(move || app_audio::Audio::start(&id, sound)).await.ok().flatten()
    } else {
        None
    };
    let encoded = Arc::new(Mutex::new((0usize, 0usize)));
    let counted = encoded.clone();
    let encoder = invid_engine::video::Encoder::start(30, 2_000_000, Arc::new(AtomicU32::new(100)), move |frame| {
        let Ok(frame) = frame else { return false };
        let mut counts = counted.lock().unwrap();
        counts.0 += 1;
        counts.1 += usize::from(frame.keyframe);
        true
    })
    .map_err(|e| e.to_string())?;
    let (mut frames, mut sizes, mut packets, mut energy, mut samples) = (0usize, None, 0usize, 0f64, 0usize);
    let start = Instant::now();
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => break,
            changed = receivers.video.changed() => {
                if changed.is_err() { break }
                if let Some(message) = receivers.video.borrow_and_update().clone() {
                    frames += 1;
                    sizes = Some((u32::from_le_bytes(message[1..5].try_into().unwrap()), u32::from_le_bytes(message[5..9].try_into().unwrap())));
                    encoder.push(message, (start.elapsed().as_micros() * 90 / 1000) as u32);
                }
            }
            Some(bytes) = receivers.audio.recv() => {
                if bytes.first() == Some(&feed::AUDIO) {
                    packets += 1;
                    for chunk in bytes[6..].chunks_exact(4) {
                        let value = f32::from_le_bytes(chunk.try_into().unwrap()) as f64;
                        energy += value * value;
                        samples += 1;
                    }
                }
            }
        }
    }
    let ended = receivers.ended.borrow().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(audio) = audio {
            audio.stop();
        }
        video.stop();
    })
    .await
    .map_err(|e| e.to_string())?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (encoded, keyframes) = *encoded.lock().unwrap();
    let rms = (energy / samples.max(1) as f64).sqrt();
    if let Some(reason) = ended {
        return Err(format!("the share ended: {reason}"));
    }
    if frames < 5 || encoded < 5 || keyframes < 1 {
        return Err(format!("{frames} frames captured, {encoded} encoded, {keyframes} keyframes"));
    }
    if packets < 100 || rms < 0.05 {
        return Err(format!("sound from {sound_from}: {packets} packets, rms {rms:.3} (apps: {apps:?})"));
    }
    Ok(format!(
        "{kind:?} {}x{} announced, frames {}x{}; {frames} frames captured, {encoded} encoded, {keyframes} keyframes; sound from {sound_from}: {packets} packets, rms {rms:.2}",
        size.0,
        size.1,
        sizes.map_or(0, |s| s.0),
        sizes.map_or(0, |s| s.1)
    ))
}
