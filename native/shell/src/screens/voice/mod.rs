//! Voice mode (`src/features/voice` in 1.0.0): the Connections to every
//! Bookmark that stays connected, with voice on one of them at a time; the
//! screen that shows one server, All servers or the bookmark manager; the
//! voice bar shown on every screen; and the voice tabs of Settings.
pub mod bookmarks;
pub mod bots;
pub mod browse;
pub mod channel_form;
pub mod channels;
pub mod chat;
pub mod colour;
pub mod dialogs;
pub mod files;
#[cfg(any(test, feature = "preview"))]
pub mod fixtures;
pub mod hotkeys;
pub mod invites;
pub mod lines;
pub mod media;
pub mod menus;
pub mod model;
pub mod mute;
pub mod overlay;
#[cfg(target_os = "linux")]
mod overlay_linux;
pub mod pane;
pub mod panels;
pub mod panes;
pub mod personal;
pub mod pictures;
pub mod pip;
pub mod player;
#[cfg(target_os = "linux")]
pub mod portal;
pub mod recording;
pub mod roles;
#[cfg(any(test, feature = "preview"))]
pub mod scenes;
pub mod screen;
pub mod seen;
pub mod server_icon;
pub mod server_settings;
pub mod session;
pub mod settings;
pub mod share;
pub mod sidebar;
pub mod sounds;
pub mod stage;
pub mod status;
pub mod style;
pub mod together;
pub mod video;
pub mod viewers;
pub mod voice_bar;
pub mod webhooks;
pub mod whisper;

pub use screen::VoiceScreen;
pub use session::VoiceSession;
pub use voice_bar::VoiceBar;

use crate::state::{AppState, Mode};
use gpui::{App, AppContext, Entity, Window};
use invid_core::{discovery::Discovery, migration::NativeProfile};
use std::sync::Arc;

/// The app's voice session, made before any window so a launch into the
/// tray connects too: the title bar's voice signal kept in step, the voice
/// tabs of Settings, and connecting on startup (or back to where the app
/// was when it closed).
pub fn session(
    profile: Arc<NativeProfile>,
    discovery: Arc<Discovery>,
    state: &Entity<AppState>,
    cx: &mut App,
) -> Entity<VoiceSession> {
    crate::spelling::install(profile.clone(), cx);
    crate::link_previews::install(profile.clone(), cx);
    crate::formatting::install(profile.clone(), cx);
    profile.start_server_logs();
    let session = cx.new(|cx| VoiceSession::new(profile, discovery, cx));
    let signal_state = state.clone();
    cx.observe(&session, move |session, cx| {
        let signal = session::signal(session.read(cx));
        signal_state.update(cx, |s, cx| {
            if s.voice != Some(signal) {
                s.voice = Some(signal);
                cx.notify();
            }
        });
    })
    .detach();
    state.update(cx, |s, cx| {
        s.voice = Some(crate::state::VoiceSignal::Idle);
        cx.notify();
    });
    // An invite link's dialog is in Voice mode, wherever the person was.
    let mode_state = state.clone();
    cx.subscribe(&session, move |_, event: &session::SessionEvent, cx| {
        if *event == session::SessionEvent::LinkOpened {
            mode_state.update(cx, |s, cx| s.set_mode(Mode::Voice, cx));
        }
    })
    .detach();
    overlay::start(&session, cx);
    // The tabs voice owns in the shared Settings dialog.
    for tab in settings::tabs(session.clone(), cx) {
        crate::screens::settings::register(tab.id, tab.panel, cx);
    }
    session.update(cx, |s, cx| s.connect_on_startup(cx));
    session
}

/// Voice mode in the app's window, over the app's session: its screen and
/// the voice bar opening Voice mode.
pub fn start(
    session: Entity<VoiceSession>,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<VoiceScreen> {
    let active = window.is_window_active();
    session.update(cx, |s, _| s.focused = active);
    let screen = cx.new(|cx| {
        let mut screen = VoiceScreen::new(session, window, cx);
        screen.follow_app(state.clone(), cx);
        screen
    });
    let mode_state = state.clone();
    let bar = screen.read(cx).bar().clone();
    cx.subscribe(
        &bar,
        move |_, event: &voice_bar::BarEvent, cx| match event {
            // The status dialog is the screen's, which opens it.
            voice_bar::BarEvent::Open | voice_bar::BarEvent::Status => {
                mode_state.update(cx, |s, cx| s.set_mode(Mode::Voice, cx))
            }
        },
    )
    .detach();
    screen
}
