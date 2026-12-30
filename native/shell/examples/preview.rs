//! Opens one named state of the UI from fixture data, with no account,
//! keyring or server, for development and for scripts/capture-native-ui.sh.
//!
//!     cargo run -p invid-shell --features preview --example preview -- <state> [WIDTHxHEIGHT]
//!
//! Run it with no state to list them.
#![forbid(unsafe_code)]

#[path = "preview/gallery.rs"]
mod gallery;
#[path = "preview/messages.rs"]
mod messages;
#[path = "preview/overlays.rs"]
mod overlays;
#[path = "preview/screens.rs"]
mod screens;
#[path = "preview/settings_store.rs"]
mod settings_store;
#[path = "preview/video.rs"]
mod video;
#[path = "preview/voice.rs"]
mod voice;

use gpui::{AnyView, App, AppContext, Bounds, Entity, WindowBounds, point, px, size};
use invid_shell::{
    assets::Assets,
    root::{Root, window_options},
    state::{AppState, VoiceSignal},
    theme, ui,
};

/// What a state shows, and what it does once the frame exists.
pub type After = Box<dyn FnOnce(&mut gpui::Window, &mut App)>;

pub struct Built {
    pub view: AnyView,
    /// The title bar's notifications panel.
    pub notifications: Option<AnyView>,
    /// Run after the first frame (menus open at a place on screen).
    pub after: Option<After>,
    /// Shown alone, without the app frame (the tray menu's own window).
    pub bare: bool,
}

impl Built {
    pub fn view(view: AnyView) -> Self {
        Self {
            view,
            notifications: None,
            after: None,
            bare: false,
        }
    }
}

type Build = fn(&Entity<AppState>, &mut gpui::Window, &mut App) -> Built;

/// Every state: its name, what it shows, and how to build it.
const STATES: &[(&str, &str, Build)] = &[
    ("login", "01-login.png", screens::login),
    ("login-error", "extra-login-error.png", screens::login_error),
    (
        "login-two-factor",
        "extra-login-two-factor.png",
        screens::login_two_factor,
    ),
    ("thread", "02-thread.png", screens::thread),
    ("friends", "03-friends.png", screens::friends),
    ("compose", "04-compose.png", screens::compose),
    (
        "notifications",
        "05-notifications.png",
        screens::notifications,
    ),
    (
        "conversation-menu",
        "10-menu-conversation.png",
        screens::conversation_menu,
    ),
    ("message-menu", "11-menu-message.png", screens::message_menu),
    ("account-menu", "17-account-menu.png", screens::account_menu),
    (
        "settings-messages",
        "19-settings-messages.png",
        screens::settings_messages,
    ),
    (
        "settings-voice-audio",
        "extra-settings-voice-audio.png (at 1440x900)",
        screens::settings_audio,
    ),
    (
        "settings-voice-sounds",
        "extra-settings-voice-sounds.png (at 1440x900)",
        screens::settings_sounds,
    ),
    (
        "settings-hotkeys",
        "extra-settings-hotkeys.png (at 1440x900)",
        screens::settings_hotkeys,
    ),
    (
        "settings-recordings",
        "no 1.0.0 picture: playback and recordings in Voice audio",
        screens::settings_recordings,
    ),
    (
        "whisper-lists",
        "no 1.0.0 picture: whisper lists and their keys, in Hotkeys",
        screens::whisper_lists,
    ),
    (
        "whisper-lists-end",
        "The same scrolled down: a list without a key, and who may whisper here",
        screens::whisper_lists_end,
    ),
    (
        "whisper-editor",
        "no 1.0.0 picture: a whisper list's editor, with people ticked",
        screens::whisper_editor,
    ),
    (
        "whisper-editor-role",
        "The same for a role",
        screens::whisper_editor_role,
    ),
    (
        "whisper-overlay",
        "The overlay while cara whispers from another channel",
        screens::whisper_overlay,
    ),
    (
        "settings-overlay",
        "no 1.0.0 picture: the overlay's settings",
        screens::settings_overlay,
    ),
    (
        "settings-overlay-unavailable",
        "The same where the desktop can't show an overlay",
        screens::settings_overlay_unavailable,
    ),
    (
        "overlay",
        "The overlay's list over a game (INVID_PREVIEW_OVERLAY=\"bottom-right large talking\")",
        screens::overlay,
    ),
    (
        "overlay-window",
        "The overlay's own window over a game that counts clicks, to try by hand",
        screens::overlay_window,
    ),
    (
        "settings-away",
        "extra-settings-away.png (at 1440x900)",
        screens::settings_away,
    ),
    (
        "settings-notifications",
        "extra-settings-notifications.png (at 1440x900)",
        screens::settings_notifications,
    ),
    (
        "settings-server-log",
        "no 1.0.0 picture: how long the Server log is kept",
        screens::settings_server_log,
    ),
    (
        "settings-server-log-open",
        "The same with its list open",
        screens::settings_server_log_open,
    ),
    (
        "settings-server-log-stop",
        "On Connection chosen while lines are saved",
        screens::settings_server_log_stop,
    ),
    (
        "settings-devices",
        "A phone and two computers signed in to the account",
        screens::settings_devices,
    ),
    (
        "settings-devices-rename",
        "The same, naming this computer",
        screens::settings_devices_rename,
    ),
    (
        "settings-devices-keys",
        "Signed out, with keys on a voice server",
        screens::settings_devices_keys,
    ),
    (
        "settings-devices-alone",
        "Signed out, with no voice server connected",
        screens::settings_devices_alone,
    ),
    (
        "voice-settings-capture",
        "28-voice-settings-capture.png",
        screens::voice_settings_capture,
    ),
    (
        "voice-settings-hotkeys",
        "29-voice-settings-hotkeys.png",
        screens::voice_settings_hotkeys,
    ),
    (
        "voice-settings-lock-keys",
        "no 1.0.0 picture: lock keys bound, as on Windows",
        screens::voice_settings_lock_keys,
    ),
    (
        "voice-settings-sounds",
        "30-voice-settings-sounds.png",
        screens::voice_settings_sounds,
    ),
    (
        "voice-settings-playback",
        "31-voice-settings-playback.png",
        screens::voice_settings_playback,
    ),
    (
        "voice-settings-sounds-pack",
        "extra-voice-settings-sounds-pack.png",
        screens::voice_settings_sounds_pack,
    ),
    (
        "voice-settings-sounds-events",
        "extra-voice-settings-sounds-events.png",
        screens::voice_settings_sounds_events,
    ),
    (
        "voice-settings-sounds-off",
        "33-voice-settings-sounds-off.png",
        screens::voice_settings_sounds_off,
    ),
    (
        "voice-bar-in-messages",
        "24-voice-bar-in-messages.png",
        screens::voice_bar_in_messages,
    ),
    ("empty-inbox", "extra-empty-inbox.png", screens::empty_inbox),
    (
        "inbox",
        "extra-940x600-inbox.png (at 940x600)",
        screens::inbox,
    ),
    ("confirm", "extra-confirm-dialog.png", screens::confirm),
    (
        "emoji-picker",
        "extra-emoji-picker.png",
        screens::emoji_picker,
    ),
    ("toast", "extra-toast.png", screens::toast),
    (
        "tray-menu",
        "16-tray-menu.png (at 248x250)",
        screens::tray_menu,
    ),
    ("update-error", "07-update-error.png", screens::update_error),
    (
        "update-download",
        "08-update-download.png",
        screens::update_download,
    ),
    (
        "update-install",
        "09-update-install.png",
        screens::update_install,
    ),
    (
        "boot-checking",
        "extra-boot-checking.png",
        screens::boot_checking,
    ),
    ("gallery", "Every component in its states", |_, w, cx| {
        Built::view(gallery::build(w, cx))
    }),
    ("dialog", "A confirm dialog over the gallery", |_, w, cx| {
        Built::view(overlays::dialog(w, cx))
    }),
    ("menu", "A right-click menu over the gallery", |_, w, cx| {
        Built::view(overlays::menu(w, cx))
    }),
    (
        "component-toast",
        "A toast with a button over the gallery",
        |_, w, cx| Built::view(overlays::toast(w, cx)),
    ),
    ("lightbox", "The photo viewer's frame", |_, w, cx| {
        Built::view(overlays::lightbox(w, cx))
    }),
    (
        "reply",
        "Replying with \"hello\" (12-menu-text before the right-click)",
        screens::reply,
    ),
    ("attach", "13-attach.png", screens::attach),
    (
        "dm-photo-tray",
        "Photos of every shape in the message box",
        screens::dm_photo_tray,
    ),
    (
        "dm-jump",
        "The conversation scrolled back, with the Jump to present pill",
        screens::dm_jump,
    ),
    (
        "dm-photo-sending",
        "A photo just sent, going up (42%), the box already empty",
        screens::dm_photo_sending,
    ),
    (
        "dm-photo-failed",
        "A photo that couldn't be sent, with Retry and Remove",
        screens::dm_photo_failed,
    ),
    ("drop", "14-drop.png", screens::drop),
    (
        "photo-thread",
        "The group with lockjaw's photo (15-menu-photo, extra-photo-lightbox before the click)",
        screens::photo_thread,
    ),
    (
        "upgrade-paused",
        "extra-boot-upgrade-paused.png",
        screens::upgrade_paused,
    ),
    (
        "polish-dm",
        "polish-dm-grouped.png (at 1280x800)",
        screens::polish_dm,
    ),
    (
        "polish-dm-reply",
        "polish-dm-composer-reply.png (at 1280x800)",
        screens::polish_dm_reply,
    ),
    (
        "polish-dm-photo-emoji",
        "polish-dm-composer-photo-emoji.png (at 1280x800)",
        screens::polish_dm_photo_emoji,
    ),
    (
        "photo-colours",
        "Solid PNG, JPEG and half-transparent PNG photos, for colour checks",
        screens::photo_colours,
    ),
    (
        "video-poster",
        "An inline video's poster, before it plays",
        |_, w, cx| Built::view(video::poster(w, cx)),
    ),
    (
        "video-playing",
        "An inline video playing, its controls showing",
        |_, w, cx| Built::view(video::playing(w, cx)),
    ),
    (
        "video-paused",
        "An inline video paused part way",
        |_, w, cx| Built::view(video::paused(w, cx)),
    ),
    (
        "video-card",
        "The Save card for a video the app does not play",
        |_, w, cx| Built::view(video::card(w, cx)),
    ),
    (
        "video-live",
        "Plays INVID_PREVIEW_VIDEO (codec from INVID_PREVIEW_CODEC_HOME)",
        |_, w, cx| Built::view(video::live(w, cx)),
    ),
];

fn main() {
    let mut args = std::env::args().skip(1);
    let mut name = args.next().unwrap_or_default();
    // `preview --pointer <state>`: where the capture leaves the pointer.
    if name == "--pointer" {
        name = args.next().unwrap_or_default();
        if let Some((x, y)) = invid_shell::screens::voice::fixtures::pointer(&name) {
            println!("{x} {y}");
        }
        return;
    }
    let voice_state = invid_shell::screens::voice::fixtures::states().contains(&name.as_str());
    let found = STATES.iter().find(|(n, ..)| *n == name).map(|s| s.2);
    let Some(build) = found.or(voice_state.then_some(voice_frame as Build)) else {
        eprintln!("usage: preview <state> [WIDTHxHEIGHT]\n\nstates:");
        for (name, about, _) in STATES {
            eprintln!("  {name:18} {about}");
        }
        for name in invid_shell::screens::voice::fixtures::states() {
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
            // Watch together's player stays shut in pictures. INVID_PREVIEW_PLAYER=1
            // plays the session, to try the player by hand.
            if std::env::var_os("INVID_PREVIEW_PLAYER").is_none() {
                cx.set_global(invid_shell::screens::voice::together::NoPlayer);
            }
            // INVID_PREVIEW_SCALE=150 shows the state at the 150% interface size.
            if let Some(scale) = std::env::var("INVID_PREVIEW_SCALE")
                .ok()
                .and_then(|s| s.parse::<f32>().ok())
            {
                invid_shell::state::UiScale::set(scale / 100., cx);
            }
            // Captures must not depend on where a caret blink or a spinner was.
            cx.set_reduce_motion(true);
            let bounds = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
            let mut options = window_options(WindowBounds::Windowed(bounds), None);
            options.window_min_size = None;
            let opening = cx.open_window(options, move |window, cx| {
                window.set_window_title(&format!("Invid preview: {name}"));
                invid_shell::root::match_frame(window);
                invid_shell::lock_keys::install(window, cx);
                let state = cx.new(|_| fixture_state());
                let built = build(&state, window, cx);
                if built.bare {
                    return cx.new(|_| Bare(built.view));
                }
                let voice = voice::build(&name, window, cx);
                if let Some((_, signal)) = &voice {
                    let signal = *signal;
                    // The voice references' title bars show no unread counts.
                    state.update(cx, |s, _| {
                        s.mode = invid_shell::state::Mode::Voice;
                        s.voice = Some(signal);
                        s.messages_unread = 0;
                        s.notifications_unread = 0;
                    });
                }
                let root = cx.new(|cx| {
                    let mut root = Root::new(state, built.view, None, cx);
                    if let Some((voice, _)) = voice {
                        root.set_voice(voice, cx);
                    }
                    root
                });
                if let Some(panel) = built.notifications {
                    let bar = root.read(cx).titlebar().clone();
                    bar.update(cx, |b, cx| b.set_notifications(panel, cx));
                }
                if let Some(after) = built.after {
                    window.on_next_frame(move |window, cx| after(window, cx));
                }
                cx.new(|_| Bare(root.into()))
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

/// Messages mode's place in a voice state, never shown.
fn voice_frame(_: &Entity<AppState>, _: &mut gpui::Window, cx: &mut App) -> Built {
    Built::view(cx.new(|_| gpui::EmptyView).into())
}

/// The window's root: the frame, or a state shown alone.
struct Bare(AnyView);

impl gpui::Render for Bare {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div().size_full().child(self.0.clone())
    }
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
