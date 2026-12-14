//! `invid-desktop-app --smoke-test`: start, draw text and emoji, and exit.
//!
//! CI runs it under Xvfb on Fedora and Ubuntu with a COLRv1 emoji font
//! installed (linux-release.yml), so a WebKitGTK that can't draw what the app
//! shows fails the build instead of a user's first launch: the 0.6.5 AppImage
//! stopped at once on systems with Google's COLRv1 Noto Color Emoji
//! (see fonts.rs).
//!
//! `--smoke-test=video` checks screen share tiles: Cisco's codec downloads
//! and checks out, and a tile drawn over the page shows while clicks still
//! reach the page (scripts/smoke-linux-video.sh looks and clicks).
//!
//! `--smoke-test=share` checks sharing: the desktop's ScreenCast portal picks
//! the screen, its PipeWire frames are captured and encoded, and an app's
//! sound is recorded (scripts/smoke-linux-share.sh runs a desktop for it).
//!
//! `--smoke-test=voice` also checks Linux voice from inside the app, through
//! the same commands the app calls: the sound server's devices, a voice key
//! created in the keyring and signed with, and the microphone test running
//! (scripts/smoke-linux-voice.sh sets up PipeWire and a keyring for it).
//!
//! It opens one window on smoke.html, with none of the app's own windows,
//! tray, plugins or network. The page draws text in the app's fonts and emoji
//! both through the app's font and through the system's fallback, waits until
//! they are painted, then navigates to `invid-smoke://ok` (or `…/failed?why`),
//! which ends the process with 0 (or 1). A page that crashes or never reports
//! ends it with 2 after a minute.

use std::time::Duration;
use tauri::{WebviewUrl, WebviewWindowBuilder};

pub const FLAG: &str = "--smoke-test";
const VOICE_FLAG: &str = "--smoke-test=voice";
const VIDEO_FLAG: &str = "--smoke-test=video";
const SHARE_FLAG: &str = "--smoke-test=share";

/// Whether the arguments ask for a smoke test, of either kind.
pub fn asked() -> bool {
    std::env::args().any(|arg| [FLAG, VOICE_FLAG, VIDEO_FLAG, SHARE_FLAG].contains(&arg.as_str()))
}
const SCHEME: &str = "invid-smoke";
const WAIT: Duration = Duration::from_secs(60);

pub fn run(mut context: tauri::Context<tauri::Wry>) {
    context.config_mut().app.windows.clear();
    let voice = std::env::args().any(|arg| arg == VOICE_FLAG);
    let video = std::env::args().any(|arg| arg == VIDEO_FLAG);
    let share = std::env::args().any(|arg| arg == SHARE_FLAG);
    let started = std::time::Instant::now();
    tauri::Builder::default()
        .manage(crate::native_session::Monitor::default())
        // Voice's commands answer only the main window, so the voice check's
        // window is called that; nothing else of the app's runs here.
        .invoke_handler(tauri::generate_handler![
            crate::native_session::voice_native_devices,
            crate::native_session::voice_identity,
            crate::native_session::voice_monitor_start,
            crate::native_session::voice_monitor,
            crate::video_codec::voice_video_codec,
            smoke_tile,
            smoke_share,
        ])
        .setup(move |app| {
            let (label, page) = match (voice, video, share) {
                (true, ..) => ("main", "smoke.html?voice"),
                (_, true, _) => ("main", "smoke.html?video"),
                (.., true) => ("main", "smoke.html?share"),
                _ => ("smoke", "smoke.html"),
            };
            WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.into()))
                .title("Invid Desktop smoke test")
                .inner_size(640.0, 360.0)
                .on_navigation(move |url| {
                    if url.scheme() != SCHEME {
                        return true;
                    }
                    let passed = url.host_str() == Some("ok");
                    eprintln!(
                        "smoke test {} after {:.1} s: {url}",
                        if passed { "passed" } else { "failed" },
                        started.elapsed().as_secs_f32()
                    );
                    std::process::exit(if passed { 0 } else { 1 });
                })
                .build()?;
            if video && let Some(window) = tauri::Manager::get_webview_window(app, "main") {
                crate::video_overlay::install(&window);
            }
            std::thread::spawn(|| {
                std::thread::sleep(WAIT);
                eprintln!("smoke test failed: no answer in {} s (the page crashed or never drew)", WAIT.as_secs());
                std::process::exit(2);
            });
            Ok(())
        })
        .run(context)
        .expect("failed to start the smoke test");
}

/// `--smoke-test=video`: one solid frame drawn over the page at `rect`
/// (device pixels), through the same presenter screen shares use.
#[tauri::command]
fn smoke_tile(window: tauri::WebviewWindow, rect: [i32; 4], colour: [u8; 3]) -> Result<(), String> {
    let presenter = invid_engine::video::presenter().ok_or("no presenter")?;
    let [x, y, width, height] = rect;
    presenter.place(1, invid_engine::video::Surface { parent: 0, x, y, width, height });
    let [r, g, b] = colour;
    presenter.show(1, 64, 36, [b, g, r, 255].repeat(64 * 36));
    // The script (smoke-linux-video.sh) waits for this title to look and click.
    window.set_title("Invid smoke: click the tile").map_err(|error| error.to_string())
}

/// `--smoke-test=share`: sharing through the share's own code (capture/mod.rs).
#[tauri::command]
async fn smoke_share(app: tauri::AppHandle, sound_from: String) -> Result<String, String> {
    // The encoder needs Cisco's codec, as a real share does.
    crate::video_codec::voice_video_codec(app).await?;
    crate::capture::smoke_share(sound_from).await
}
