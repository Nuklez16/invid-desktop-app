//! `invid-desktop-app --smoke-test`: start, draw text and emoji, and exit.
//!
//! CI runs it under Xvfb on Fedora and Ubuntu with a COLRv1 emoji font
//! installed (linux-release.yml), so a WebKitGTK that can't draw what the app
//! shows fails the build instead of a user's first launch: the 0.6.5 AppImage
//! stopped at once on systems with Google's COLRv1 Noto Color Emoji
//! (see fonts.rs).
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
const SCHEME: &str = "invid-smoke";
const WAIT: Duration = Duration::from_secs(60);

pub fn run(mut context: tauri::Context<tauri::Wry>) {
    context.config_mut().app.windows.clear();
    let started = std::time::Instant::now();
    tauri::Builder::default()
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "smoke", WebviewUrl::App("smoke.html".into()))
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
