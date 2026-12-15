//! Opens one named state of the UI from fixture data, with no account,
//! keyring or server, for development and for scripts/capture-native-ui.sh.
//!
//!     cargo run -p invid-shell --example preview -- <state> [WIDTHxHEIGHT]
//!
//! Run it with no state to list them.
#![forbid(unsafe_code)]

#[path = "preview/gallery.rs"]
mod gallery;
#[path = "preview/overlays.rs"]
mod overlays;
#[path = "preview/thread.rs"]
mod thread;
#[path = "preview/voice.rs"]
mod voice;

use gpui::{AnyView, App, AppContext, Bounds, WindowBounds, point, px, size};
use invid_shell::{
    assets::Assets,
    root::{Root, window_options},
    state::{AppState, VoiceSignal},
    theme, ui,
};

type Build = fn(&mut gpui::Window, &mut App) -> AnyView;

/// Every state: its name, what it shows, and how to build it.
const STATES: &[(&str, &str, Build)] = &[
    (
        "thread",
        "Title bar and the conversation of 02-thread.png",
        thread::build,
    ),
    ("gallery", "Every component in its states", gallery::build),
    (
        "dialog",
        "A confirm dialog over the gallery",
        overlays::dialog,
    ),
    (
        "menu",
        "A right-click menu over the gallery",
        overlays::menu,
    ),
    (
        "toast",
        "A toast with a button over the gallery",
        overlays::toast,
    ),
    ("lightbox", "The photo viewer's frame", overlays::lightbox),
];

fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap_or_default();
    let voice_state = invid_shell::screens::voice::fixtures::STATES.contains(&name.as_str());
    let found = STATES.iter().find(|(n, ..)| *n == name).map(|s| s.2);
    let Some(build) = found.or(voice_state.then_some(thread::build as Build)) else {
        eprintln!("usage: preview <state> [WIDTHxHEIGHT]\n\nstates:");
        for (name, about, _) in STATES {
            eprintln!("  {name:10} {about}");
        }
        for name in invid_shell::screens::voice::fixtures::STATES {
            eprintln!("  {name:10} Voice mode");
        }
        std::process::exit(2);
    };
    let (width, height) = args
        .next()
        .and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?))
        })
        .unwrap_or(theme::WINDOW_DEFAULT);

    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            ui::init(cx);
            // Captures must not depend on where a caret blink or a spinner was.
            cx.set_reduce_motion(true);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
            let mut options = window_options(WindowBounds::Windowed(bounds), None);
            options.window_min_size = None;
            let opening = cx.open_window(options, move |window, cx| {
                window.set_window_title(&format!("Invid preview: {name}"));
                let state = cx.new(|_| fixture_state());
                let content = build(window, cx);
                let voice = voice::build(&name, window, cx);
                if let Some((_, signal)) = &voice {
                    let signal = *signal;
                    state.update(cx, |s, _| {
                        s.mode = invid_shell::state::Mode::Voice;
                        s.voice = Some(signal);
                    });
                }
                cx.new(|cx| {
                    let mut root = Root::new(state, content, None, cx);
                    if let Some((voice, _)) = voice {
                        root.set_voice(voice, cx);
                    }
                    root
                })
            });
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    eprintln!("Cannot open the preview window: {error}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.activate(true);
        });
}

/// What the title bar shows in 02-thread.png: signed in, three unread
/// conversations, two notifications, voice idle.
fn fixture_state() -> AppState {
    AppState {
        signed_in: true,
        messages_unread: 3,
        notifications_unread: 2,
        voice: Some(VoiceSignal::Idle),
        force_window_controls: true,
        ..Default::default()
    }
}
