//! Messages-mode states, each set up like its 1.0.0 reference image.
use crate::{
    Built,
    messages::{self, GROUP, PRAXIS},
};
use gpui::{AnyView, App, AppContext, Entity, Window, point, px};
use invid_shell::screens::voice::overlay::{OverlayView, SupportForTest};
use invid_shell::{
    screens::{
        messages::{logic::FriendTab, login::Login, model::View, screen::MessagesScreen},
        settings,
    },
    state::AppState,
    ui::{Toast, toast},
};
use std::rc::Rc;

fn signed_out(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> (AnyView, Entity<Login>) {
    state.update(cx, |s, _| {
        s.signed_in = false;
        s.messages_unread = 0;
        s.notifications_unread = 0;
    });
    let s = state.clone();
    let screen = cx.new(|cx| MessagesScreen::fixture_login(s, window, cx));
    let login = screen.read(cx).login().cloned().expect("log-in card");
    (screen.into(), login)
}

pub fn login(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    Built::view(signed_out(state, window, cx).0)
}

pub fn login_error(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (view, login) = signed_out(state, window, cx);
    login.update(cx, |l, _| l.show_error("Invalid credentials"));
    Built::view(view)
}

pub fn login_two_factor(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (view, login) = signed_out(state, window, cx);
    login.update(cx, |l, cx| l.show_two_factor("totp", window, cx));
    Built::view(view)
}

fn view(screen: &Entity<MessagesScreen>) -> AnyView {
    screen.clone().into()
}

pub fn thread(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), Some(14))),
        window,
        cx,
    );
    Built::view(view(&screen))
}

pub fn friends(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, messenger) = messages::screen(state, None, window, cx);
    messenger.update(cx, |m, cx| m.show(View::Friends, cx));
    screen.update(cx, |s, cx| s.sync_view(&messenger, window, cx));
    Built::view(view(&screen))
}

fn friend_added(cx: &mut App) {
    toast::show(
        Toast::info("Friend added", "dez is now on your friends list."),
        cx,
    );
}

pub fn compose(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, messenger) = messages::screen(state, None, window, cx);
    messenger.update(cx, |m, cx| {
        m.show(
            View::Compose {
                to: vec![messages::praxis()],
                add_to: None,
            },
            cx,
        )
    });
    screen.update(cx, |s, cx| s.sync_view(&messenger, window, cx));
    if let Some(c) = screen.read(cx).compose().cloned() {
        c.update(cx, |c, cx| c.set_message("Scrim Wednesday?", window, cx));
    }
    friend_added(cx);
    Built::view(view(&screen))
}

pub fn notifications(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, messenger) = messages::screen(
        state,
        Some((
            PRAXIS,
            messages::direct_thread(PRAXIS, messages::praxis()),
            None,
        )),
        window,
        cx,
    );
    state.update(cx, |s, _| s.notifications_open = true);
    friend_added(cx);
    let panel = messages::notifications_view(&messenger, cx);
    Built {
        view: view(&screen),
        notifications: Some(panel),
        after: None,
        bare: false,
    }
}

pub fn conversation_menu(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(state, None, window, cx);
    let sidebar = screen.read(cx).sidebar().cloned();
    Built {
        view: view(&screen),
        notifications: None,
        bare: false,
        after: Some(Box::new(move |window, cx| {
            if let Some(sidebar) = sidebar {
                sidebar.update(cx, |s, cx| {
                    s.show_row_menu(GROUP, point(px(149.), px(247.)), window, cx)
                });
            }
        })),
    }
}

pub fn message_menu(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), None)),
        window,
        cx,
    );
    let thread = screen.read(cx).thread().cloned();
    Built {
        view: view(&screen),
        notifications: None,
        bare: false,
        after: Some(Box::new(move |window, cx| {
            if let Some(thread) = thread {
                thread.update(cx, |t, cx| {
                    t.show_message_menu(14, point(px(480.), px(388.)), window, cx)
                });
            }
        })),
    }
}

pub fn account_menu(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(state, None, window, cx);
    if let Some(sidebar) = screen.read(cx).sidebar().cloned() {
        let footer = sidebar.read(cx).account.clone();
        footer.update(cx, |f, cx| f.show_menu(cx));
    }
    Built::view(view(&screen))
}

/// The six voice tabs as the voice screens will register them.
fn voice_tabs(cx: &mut App) {
    for id in [
        "audio",
        "sounds",
        "hotkeys",
        "overlay",
        "away",
        "notifications",
    ] {
        settings::register(id, Rc::new(|_, _| gpui::Empty.into_any_element()), cx);
    }
}

/// Settings on one of voice's own tabs, registered from a voice session
/// that is not connected, as on a computer that has not joined a server.
fn settings_voice(
    tab: &'static str,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    use invid_shell::screens::voice::settings as voice_settings;
    let (screen, _) = messages::screen(state, None, window, cx);
    let session = invid_shell::screens::voice::fixtures::session("voice-empty", cx);
    let store = crate::settings_store::sample(|_| {});
    let prefs = cx.new(|cx| voice_settings::VoicePrefs::new(session, cx).with_store(store));
    for t in voice_settings::tabs_of(prefs) {
        settings::register(t.id, t.panel, cx);
    }
    screen.update(cx, |s, cx| s.open_settings(tab, window, cx));
    Built::view(view(&screen))
}

/// Settings over voice mode (28 and 29): the messages screen holds them.
fn settings_over_voice(
    name: &str,
    tab: &'static str,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_over_voice_with(name, tab, |_| {}, None, state, window, cx)
}

/// As [`settings_over_voice`], with the settings `tweak` makes and the
/// panel scrolled down by `scroll` pixels.
fn settings_over_voice_with(
    name: &str,
    tab: &'static str,
    tweak: impl FnOnce(&mut crate::settings_store::Sample),
    scroll: Option<f32>,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    use invid_shell::screens::voice::settings as voice_settings;
    let (screen, _) = messages::screen(state, None, window, cx);
    let session = invid_shell::screens::voice::fixtures::session(name, cx);
    let store = crate::settings_store::sample(|s| {
        if tab == "hotkeys" {
            s.hotkeys();
        }
        tweak(s);
    });
    let prefs = cx.new(|cx| voice_settings::VoicePrefs::new(session, cx).with_store(store));
    if tab == "audio" {
        // 28: the test running, and transmitting.
        prefs.update(cx, |p, _| p.show_test(-70., true));
    }
    for t in voice_settings::tabs_of(prefs) {
        settings::register(t.id, t.panel, cx);
    }
    screen.update(cx, |s, cx| s.open_settings(tab, window, cx));
    let mut built = Built::view(view(&screen));
    // 28 had scrolled to the test.
    let scroll = scroll.or((tab == "audio").then_some(308.));
    if let Some(down) = scroll {
        built.after = Some(Box::new(move |window: &mut Window, cx: &mut App| {
            if let Some(settings) = screen.read(cx).settings_dialog() {
                let scroll = settings.read(cx).scroll().clone();
                scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-down)));
            }
            window.refresh();
        }));
    }
    built
}

/// The end of the Audio tab: priority speakers and where recordings go.
pub fn settings_recordings(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_over_voice_with(
        "voice-settings-capture",
        "audio",
        |_| {},
        Some(1000.),
        state,
        window,
        cx,
    )
}

/// The Hotkeys tab with whisper lists, scrolled down by `scroll` pixels;
/// `edit` opens one's editor.
fn whispers(
    edit: Option<usize>,
    scroll: f32,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    use invid_shell::screens::voice::{fixtures, settings as voice_settings};
    let (screen, _) = messages::screen(state, None, window, cx);
    let session = fixtures::session("whisper-lists", cx);
    let store = crate::settings_store::sample(|s| {
        s.hotkeys();
        s.whispers();
    });
    let list = edit.and_then(|at| store.voice().whisper_lists("fns").get(at).cloned());
    let prefs = cx.new(|cx| voice_settings::VoicePrefs::new(session, cx).with_store(store));
    if list.is_some() {
        prefs.update(cx, |p, cx| p.edit_whispers("fns".into(), list, cx));
    }
    for t in voice_settings::tabs_of(prefs) {
        settings::register(t.id, t.panel, cx);
    }
    screen.update(cx, |s, cx| s.open_settings("hotkeys", window, cx));
    let mut built = Built::view(view(&screen));
    built.after = Some(Box::new(move |window: &mut Window, cx: &mut App| {
        if let Some(settings) = screen.read(cx).settings_dialog() {
            let handle = settings.read(cx).scroll().clone();
            handle.set_offset(gpui::point(gpui::px(0.), gpui::px(-scroll)));
        }
        window.refresh();
    }));
    built
}

pub fn whisper_lists(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    whispers(None, 0., state, window, cx)
}

/// The same scrolled down: a list without a key, and who may whisper here.
pub fn whisper_lists_end(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    whispers(None, 260., state, window, cx)
}

pub fn whisper_editor(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    whispers(Some(0), 0., state, window, cx)
}

pub fn whisper_editor_role(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    whispers(Some(1), 0., state, window, cx)
}

/// The overlay while cara whispers from another channel.
pub fn whisper_overlay(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    let session = invid_shell::screens::voice::fixtures::session("whisper-other", cx);
    session.update(cx, |s, _| s.overlay = overlay_prefs());
    let list = cx.new(|cx| OverlayView::new(session, true, cx));
    game(Some(list), cx)
}

/// 30: an added sound pack chosen.
pub fn voice_settings_sounds(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_over_voice_with(
        "voice-settings-capture",
        "sounds",
        |s| s.tournament_pack(),
        None,
        state,
        window,
        cx,
    )
}

/// A TeamSpeak pack just added by its own name: what it brought and left
/// out, and the events by group.
pub fn voice_settings_sounds_pack(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    sounds_pack(None, state, window, cx)
}

/// The same, scrolled down the grouped events.
pub fn voice_settings_sounds_events(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    sounds_pack(Some(1130.), state, window, cx)
}

fn sounds_pack(
    scroll: Option<f32>,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    use invid_shell::screens::voice::settings as voice_settings;
    let (screen, _) = messages::screen(state, None, window, cx);
    let session = invid_shell::screens::voice::fixtures::session("voice-settings-capture", cx);
    let store = crate::settings_store::sample(|s| s.named_pack());
    let prefs = cx.new(|cx| voice_settings::VoicePrefs::new(session, cx).with_store(store));
    prefs.update(cx, |p, _| {
        p.show_import(
            invid_core::sounds::Imported {
                id: crate::settings_store::NAMED_PACK.into(),
                events: vec!["connected"; 15],
                teamspeak: true,
                unmatched: vec!["OTHER_WHISPERLIST_EMPTY".into()],
                skipped: vec![
                    "CLIENT_MOVED_TO_CURRENT_CHANNEL_APPEARS: cannot find neutral_moved_tocurrentchannel.wav".into(),
                ],
                ..Default::default()
            },
            true,
        )
    });
    for t in voice_settings::tabs_of(prefs) {
        settings::register(t.id, t.panel, cx);
    }
    screen.update(cx, |s, cx| s.open_settings("sounds", window, cx));
    let mut built = Built::view(view(&screen));
    if let Some(down) = scroll {
        built.after = Some(Box::new(move |window: &mut Window, cx: &mut App| {
            if let Some(settings) = screen.read(cx).settings_dialog() {
                let scroll = settings.read(cx).scroll().clone();
                scroll.set_offset(gpui::point(gpui::px(0.), gpui::px(-down)));
            }
            window.refresh();
        }));
    }
    built
}

/// 31: Voice audio scrolled to Playback and Troubleshooting.
pub fn voice_settings_playback(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_over_voice_with(
        "voice-empty",
        "audio",
        |s| s.playback(),
        Some(PLAYBACK_SCROLL),
        state,
        window,
        cx,
    )
}

/// How far 31 had scrolled.
const PLAYBACK_SCROLL: f32 = 589.;

/// 33: No sounds.
pub fn voice_settings_sounds_off(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_over_voice_with(
        "voice-settings-capture",
        "sounds",
        |s| s.sounds_off(),
        None,
        state,
        window,
        cx,
    )
}

pub fn voice_settings_capture(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_over_voice("voice-settings-capture", "audio", state, window, cx)
}

pub fn voice_settings_hotkeys(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_over_voice("voice-settings-hotkeys", "hotkeys", state, window, cx)
}

/// Push to talk on Caps Lock (on now) and mute on Num Lock, which keeps
/// its lock, as Windows shows them.
pub fn voice_settings_lock_keys(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    cx.set_global(invid_shell::screens::voice::settings::LocksForTest {
        on: vec!["CapsLock"],
    });
    settings_over_voice_with(
        "voice-settings-hotkeys",
        "hotkeys",
        |s| s.lock_keys(),
        None,
        state,
        window,
        cx,
    )
}

pub fn settings_audio(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_voice("audio", state, window, cx)
}

pub fn settings_sounds(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_voice("sounds", state, window, cx)
}

pub fn settings_hotkeys(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_voice("hotkeys", state, window, cx)
}

pub fn settings_overlay(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    cx.set_global(SupportForTest(Ok(())));
    settings_voice("overlay", state, window, cx)
}

/// On a desktop that can't show one, as GNOME under Wayland.
pub fn settings_overlay_unavailable(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    cx.set_global(SupportForTest(Err(
        invid_shell::screens::voice::overlay::NO_LAYER_SHELL,
    )));
    settings_voice("overlay", state, window, cx)
}

/// Stands in for a game under the overlay. It counts the clicks that reach
/// it, to try the real window by hand (`overlay-window`).
struct Game {
    clicks: usize,
    /// The list drawn in this window, for captures; the real window can't
    /// be captured with it.
    overlay: Option<gpui::Entity<OverlayView>>,
}

impl gpui::Render for Game {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        use invid_shell::theme;
        gpui::div()
            .id("game")
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(gpui::rgb(0x7fb2d9), 0.),
                gpui::linear_color_stop(gpui::rgb(0x4d7a3a), 1.),
            ))
            .font_family("Invid Inter")
            .text_color(theme::WHITE)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.clicks += 1;
                    window.set_window_title(&format!("Clicks: {}", this.clicks));
                    cx.notify();
                }),
            )
            .child(format!("A game. Clicks: {}", self.clicks))
            .children(self.overlay.clone().map(|overlay| {
                gpui::div()
                    .absolute()
                    .inset_0()
                    .p(theme::sp(16.))
                    .child(overlay)
            }))
    }
}

/// The overlay's settings from INVID_PREVIEW_OVERLAY, any of: a corner
/// (top-right, bottom-left, bottom-right), small, large, talking.
fn overlay_prefs() -> invid_core::voice_settings::Overlay {
    use invid_core::voice_settings::{Overlay, OverlayCorner, OverlaySize};
    let mut prefs = Overlay {
        on: true,
        ..Default::default()
    };
    let asked = std::env::var("INVID_PREVIEW_OVERLAY").unwrap_or_default();
    for word in asked.split_whitespace() {
        match word {
            "top-right" => prefs.corner = OverlayCorner::TopRight,
            "bottom-left" => prefs.corner = OverlayCorner::BottomLeft,
            "bottom-right" => prefs.corner = OverlayCorner::BottomRight,
            "small" => prefs.size = OverlaySize::Small,
            "large" => prefs.size = OverlaySize::Large,
            "talking" => prefs.only_talking = true,
            other => eprintln!("INVID_PREVIEW_OVERLAY: {other}?"),
        }
    }
    prefs
}

fn game(overlay: Option<gpui::Entity<OverlayView>>, cx: &mut App) -> Built {
    let mut built = Built::view(cx.new(|_| Game { clicks: 0, overlay }).into());
    built.bare = true;
    built
}

/// The overlay's list over a game, drawn in one window.
pub fn overlay(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    let session = invid_shell::screens::voice::fixtures::overlay_session(overlay_prefs(), cx);
    // Cara records, and ana is a priority speaker.
    session.update(cx, |s, _| {
        if let Some(view) = s.live_mut().and_then(|l| l.view.as_mut()) {
            for m in std::sync::Arc::make_mut(&mut view.members) {
                m.recording = m.id == 3;
                m.priority = m.id == 1;
            }
        }
    });
    let list = cx.new(|cx| OverlayView::new(session, true, cx));
    game(Some(list), cx)
}

/// The overlay's own window over a game, where the desktop can show it.
pub fn overlay_window(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    use invid_shell::screens::voice::{fixtures, overlay};
    let session = fixtures::overlay_session(overlay_prefs(), cx);
    overlay::start(&session, cx);
    if let Some(why) = overlay::problem(cx) {
        eprintln!("{why}");
    }
    game(None, cx)
}

pub fn settings_away(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_voice("away", state, window, cx)
}

pub fn settings_notifications(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_voice("notifications", state, window, cx)
}

/// Notifications scrolled to Server Log Settings, `presses` made in turn.
fn server_log_settings(
    presses: &'static [(f32, f32)],
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    use invid_core::moderation::Keep;
    let mut built = settings_over_voice_with(
        "voice-settings-capture",
        "notifications",
        |s| s.keeps_log(Keep::Days7),
        Some(2000.),
        state,
        window,
        cx,
    );
    let scrolled = built.after.take();
    built.after = Some(Box::new(move |window: &mut Window, cx: &mut App| {
        if let Some(scrolled) = scrolled {
            scrolled(window, cx);
        }
        press_each(presses, window);
    }));
    built
}

fn press_each(presses: &'static [(f32, f32)], window: &mut Window) {
    let Some(((x, y), rest)) = presses.split_first() else {
        return;
    };
    let at = gpui::point(gpui::px(*x), gpui::px(*y));
    invid_shell::screens::voice::scenes::press_soon(at, gpui::MouseButton::Left, window);
    // After the press has been made and drawn.
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, _| {
                window.refresh();
                press_each(rest, window)
            });
        });
    });
}

pub fn settings_server_log(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    server_log_settings(&[], state, window, cx)
}

pub fn settings_server_log_open(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    server_log_settings(&[(800., 648.)], state, window, cx)
}

pub fn settings_server_log_stop(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    server_log_settings(&[(800., 648.), (620., 730.)], state, window, cx)
}

/// A phone and two computers on one account.
pub fn settings_devices(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    use invid_shell::screens::devices;
    devices::register(devices::answering(devices::sample()), cx);
    settings_over_voice("voice-client-info-self", "devices", state, window, cx)
}

/// Signed out, connected to a voice server: this person's keys there.
pub fn settings_devices_keys(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    settings_over_voice("voice-client-info-self", "devices", state, window, cx)
}

/// Signed out, with no voice server connected.
pub fn settings_devices_alone(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    settings_voice("devices", state, window, cx)
}

pub fn settings_devices_rename(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    let mut built = settings_devices(state, window, cx);
    built.after = Some(Box::new(|window: &mut Window, _: &mut App| {
        // The first lands on nothing, while the list arrives.
        press_each(&[(800., 771.), (1063., 383.)], window);
    }));
    built
}

pub fn settings_messages(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(state, None, window, cx);
    voice_tabs(cx);
    screen.update(cx, |s, cx| s.open_settings("messages", window, cx));
    Built::view(view(&screen))
}

/// 24: messages mode with nothing open, ana in Lobby: the voice bar sits
/// above the account row.
pub fn voice_bar_in_messages(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    use invid_shell::screens::voice::{VoiceScreen, fixtures, session};
    let voice_session = fixtures::session("voice-settings-capture", cx);
    let signal = session::signal(voice_session.read(cx));
    state.update(cx, |s, _| {
        s.messages_unread = 0;
        s.notifications_unread = 0;
        s.voice = Some(signal);
    });
    // Ana, with nobody on her friends list yet.
    let messenger = messages::messenger_as("ana", state, Vec::new(), Default::default(), cx);
    let s = state.clone();
    let screen = cx.new(|cx| MessagesScreen::fixture(messenger, s, window, cx));
    let voice = cx.new(|cx| VoiceScreen::new(voice_session, window, cx));
    voice.update(cx, |v, cx| v.follow_app(state.clone(), cx));
    let bar = voice.read(cx).bar().clone();
    if let Some(sidebar) = screen.read(cx).sidebar().cloned() {
        sidebar.update(cx, |s, cx| {
            s.voice_bar = Some(bar.into());
            cx.notify();
        });
    }
    // The preview's window keeps the voice screen for its whole life.
    std::mem::forget(voice);
    Built::view(view(&screen))
}

pub fn empty_inbox(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    state.update(cx, |s, _| {
        s.messages_unread = 0;
        s.notifications_unread = 0;
    });
    let messenger = messages::messenger(state, Vec::new(), cx);
    let s = state.clone();
    let screen = cx.new(|cx| MessagesScreen::fixture(messenger, s, window, cx));
    Built::view(view(&screen))
}

pub fn inbox(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(state, None, window, cx);
    Built::view(view(&screen))
}

pub fn confirm(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let screen = with_photo(state, window, cx);
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| t.show_delete(12, cx));
    }
    friend_added(cx);
    Built::view(view(&screen))
}

pub fn emoji_picker(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let screen = with_photo(state, window, cx);
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| t.show_picker(cx));
    }
    friend_added(cx);
    Built::view(view(&screen))
}

/// The group after lockjaw's photo, open, as in the later extra-* images.
fn with_photo(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<MessagesScreen> {
    let (thread, media) = messages::group_thread_with_photo();
    let messenger = messages::messenger(state, messages::rows_after_photo(Some(GROUP)), cx);
    let (screen, _) = messages::screen_over(
        state,
        messenger,
        Some((GROUP, thread, Some(14))),
        window,
        cx,
    );
    if let Some(t) = screen.read(cx).thread().cloned() {
        let (photo, image) = messages::photo();
        t.update(cx, |t, _| t.fixture_picture(&media, image, photo));
    }
    screen
}

pub fn toast(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    // dez accepted: no requests left, the Pending tab empty.
    let mut people = messages::people();
    people.requests.clear();
    let messenger = messages::messenger_with(state, messages::rows_after_photo(None), people, cx);
    let (screen, messenger) = messages::screen_over(state, messenger, None, window, cx);
    messenger.update(cx, |m, cx| m.show(View::Friends, cx));
    screen.update(cx, |s, cx| s.sync_view(&messenger, window, cx));
    if let Some(f) = screen.read(cx).friends().cloned() {
        f.update(cx, |f, _| f.set_tab(FriendTab::Pending));
    }
    friend_added(cx);
    Built::view(view(&screen))
}

use gpui::IntoElement as _;

/// The start-up card in one state.
struct Boot(fn(&mut App) -> gpui::AnyElement);

impl gpui::Render for Boot {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        (self.0)(cx)
    }
}

fn boot(state: &Entity<AppState>, card: fn(&mut App) -> gpui::AnyElement, cx: &mut App) -> Built {
    state.update(cx, |s, _| {
        s.signed_in = false;
        s.messages_unread = 0;
        s.notifications_unread = 0;
    });
    Built::view(cx.new(|_| Boot(card)).into())
}

use invid_shell::{
    screens::boot::{self as card, Indicator},
    ui::Button,
};

pub fn update_download(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    boot(
        state,
        |_| {
            card::card(
                "Downloading update",
                "2.0 of 4.0 MB",
                Indicator::Progress(0.5),
                Vec::new(),
            )
            .into_any_element()
        },
        cx,
    )
}

pub fn update_install(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    boot(
        state,
        |_| {
            card::card(
                "Installing update",
                "v1.0.0 → v1.0.1",
                Indicator::Spinner,
                Vec::new(),
            )
            .into_any_element()
        },
        cx,
    )
}

pub fn boot_checking(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    boot(
        state,
        |_| {
            card::card("Checking for updates", "", Indicator::Spinner, Vec::new())
                .into_any_element()
        },
        cx,
    )
}

pub fn update_error(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    boot(
        state,
        |_| {
            card::card(
                "Couldn't check for updates",
                "Check your connection and try again.",
                Indicator::Failed("wifi_off"),
                vec![
                    Button::new("retry", "Try again")
                        .primary()
                        .block()
                        .icon("refresh")
                        .into_any_element(),
                    Button::new("skip", "Continue without updating")
                        .block()
                        .into_any_element(),
                ],
            )
            .into_any_element()
        },
        cx,
    )
}

pub fn tray_menu(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    use invid_shell::screens::tray_menu::{TrayItems, TrayMenu};
    let items = TrayItems {
        muted: true,
        autostart: Some(true),
        updates: true,
    };
    let mut built = Built::view(cx.new(|cx| TrayMenu::new(items, |_, _, _| {}, cx)).into());
    built.bare = true;
    built
}

/// Three 120x120 photos decoded like message photos, side by side at
/// (40, 40), (200, 40) and (360, 40) on the surface colour: solid
/// #c83c1e PNG, solid #1e78dc JPEG (quality 100) and #00c800 at 50% alpha.
pub fn photo_colours(_: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    use invid_shell::screens::messages::photo;
    let encode = |rgba: [u8; 4], format: image::ImageFormat| {
        let image = image::RgbaImage::from_pixel(120, 120, image::Rgba(rgba));
        let mut bytes = Vec::new();
        if format == image::ImageFormat::Jpeg {
            let rgb = image::DynamicImage::ImageRgba8(image).into_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 100)
                .encode_image(&rgb)
                .expect("JPEG");
        } else {
            image::DynamicImage::ImageRgba8(image)
                .write_to(&mut std::io::Cursor::new(&mut bytes), format)
                .expect("PNG");
        }
        let p = invid_core::inbox::Photo::from_bytes(bytes).expect("photo");
        photo::decode(&p, photo::INLINE_SIDE, true).expect("decoded")
    };
    let shots = [
        encode([0xc8, 0x3c, 0x1e, 0xff], image::ImageFormat::Png),
        encode([0x1e, 0x78, 0xdc, 0xff], image::ImageFormat::Jpeg),
        encode([0x00, 0xc8, 0x00, 0x80], image::ImageFormat::Png),
    ];
    let view = cx.new(|_| PhotoColours(shots));
    let mut built = Built::view(view.into());
    built.bare = true;
    built
}

struct PhotoColours([std::sync::Arc<gpui::RenderImage>; 3]);

impl gpui::Render for PhotoColours {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .bg(invid_shell::theme::SURFACE)
            .flex()
            .gap(gpui::px(40.))
            .p(gpui::px(40.))
            .children(self.0.iter().map(|i| {
                gpui::img(gpui::ImageSource::Render(i.clone()))
                    .w(gpui::px(120.))
                    .h(gpui::px(120.))
            }))
    }
}

/// The panther logo as an attached photo (13-attach used the app icon).
fn logo_photo() -> (String, invid_core::inbox::Photo) {
    let bytes = include_bytes!("../../../icons/128x128.png").to_vec();
    (
        "icon.png".into(),
        invid_core::inbox::Photo::from_bytes(bytes).expect("logo"),
    )
}

fn danger_toast(title: &'static str, detail: &'static str, cx: &mut App) {
    toast::show(Toast::danger(title, detail), cx);
}

/// Two photos and a line waiting to be sent, after a file that wasn't one.
pub fn attach(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), Some(14))),
        window,
        cx,
    );
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| {
            t.fixture_attach(
                vec![logo_photo(), logo_photo()],
                "Lineup and bracket for tonight",
                cx,
            )
        });
        let focus = t.read(cx).composer_focus(cx);
        window.focus(&focus, cx);
    }
    danger_toast(
        "Only photos can be attached",
        "Use JPG, PNG, WebP or GIF.",
        cx,
    );
    Built::view(view(&screen))
}

/// A picture of `width` by `height` with a gradient, as a PNG photo.
fn shaped_photo(name: &str, width: u32, height: u32) -> (String, invid_core::inbox::Photo) {
    let picture = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            (40 + x * 180 / width) as u8,
            (30 + y * 120 / height) as u8,
            90,
            255,
        ])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("png");
    (
        name.into(),
        invid_core::inbox::Photo::from_bytes(bytes.into_inner()).expect("photo"),
    )
}

/// Photos of every shape waiting to be sent: a tall screenshot, a wide
/// one and a square, each in its own card.
pub fn dm_photo_tray(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), Some(14))),
        window,
        cx,
    );
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| {
            t.fixture_attach(
                vec![
                    shaped_photo("Screenshot 2026-12-21 101512.png", 360, 1400),
                    shaped_photo("bracket-wide.png", 1600, 400),
                    logo_photo(),
                ],
                "do you reckon this is okay?",
                cx,
            )
        });
        let focus = t.read(cx).composer_focus(cx);
        window.focus(&focus, cx);
    }
    Built::view(view(&screen))
}

/// A photo and a line sent from the box, shown pending at `stage`.
fn dm_photo_at(
    stage: invid_shell::outbox::Stage,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut App,
) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), Some(14))),
        window,
        cx,
    );
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| {
            t.fixture_attach(
                vec![shaped_photo("lineup.png", 1200, 800)],
                "lineup for tonight, check the bracket",
                cx,
            );
            t.fixture_send(stage, cx);
        });
        let focus = t.read(cx).composer_focus(cx);
        window.focus(&focus, cx);
    }
    Built::view(view(&screen))
}

pub fn dm_photo_sending(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    dm_photo_at(invid_shell::outbox::Stage::Uploading(42), state, window, cx)
}

pub fn dm_photo_failed(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    dm_photo_at(
        invid_shell::outbox::Stage::Failed(Some(
            "Upload limit reached. Try again in 30 seconds.".into(),
        )),
        state,
        window,
        cx,
    )
}

/// Files dragged over the conversation, after a photo over the limit.
pub fn drop(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), Some(14))),
        window,
        cx,
    );
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| {
            t.fixture_attach(
                vec![logo_photo(), logo_photo()],
                "Lineup and bracket for tonight",
                cx,
            );
            t.fixture_dragging(cx);
        });
    }
    danger_toast(
        "That photo is too large",
        "Photos can be up to 10 MB each.",
        cx,
    );
    Built::view(view(&screen))
}

/// Replying to NuKleZ's message with "hello" typed (12-menu-text before its
/// right-click).
pub fn reply(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let (screen, _) = messages::screen(
        state,
        Some((GROUP, messages::group_thread(), None)),
        window,
        cx,
    );
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| t.fixture_reply(12, "hello", window, cx));
    }
    Built::view(view(&screen))
}

/// The group after lockjaw's photo with nothing open over it (15-menu-photo
/// and extra-photo-lightbox before their clicks).
pub fn photo_thread(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let screen = with_photo(state, window, cx);
    friend_added(cx);
    Built::view(view(&screen))
}

pub fn polish_dm(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    signed_in_as_ana(state, cx);
    let screen = messages::polish_dm(state, window, cx);
    Built::view(view(&screen))
}

pub fn polish_dm_reply(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    signed_in_as_ana(state, cx);
    let screen = messages::polish_dm(state, window, cx);
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| t.fixture_reply(2, "answering that", window, cx));
    }
    Built::view(view(&screen))
}

pub fn polish_dm_photo_emoji(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    signed_in_as_ana(state, cx);
    let screen = messages::polish_dm(state, window, cx);
    if let Some(t) = screen.read(cx).thread().cloned() {
        let red = image::RgbaImage::from_pixel(44, 44, image::Rgba([0x8b, 0, 0, 0xff]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(red)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .expect("PNG");
        let photo = invid_core::inbox::Photo::from_bytes(png).expect("photo");
        t.update(cx, |t, cx| {
            t.fixture_reply(2, "answering that", window, cx);
            t.fixture_attach(vec![("red.png".into(), photo)], "answering that", cx);
            t.show_picker(cx);
        });
    }
    Built::view(view(&screen))
}

/// No unread counts: the polish images had none.
fn signed_in_as_ana(state: &Entity<AppState>, cx: &mut App) {
    state.update(cx, |s, _| {
        s.messages_unread = 0;
        s.notifications_unread = 0;
    });
}

/// 1.0.0's card when protecting data for an upgrade failed (native has no
/// such stage yet; the card is checked against extra-boot-upgrade-paused).
pub fn upgrade_paused(state: &Entity<AppState>, _: &mut Window, cx: &mut App) -> Built {
    boot(
        state,
        |_| {
            card::card(
                "Upgrade paused",
                "Couldn’t protect your data. Unlock your keyring and retry, or continue on this version.",
                Indicator::Failed("wifi_off"),
                vec![
                    Button::new("retry", "Try again")
                        .primary()
                        .block()
                        .icon("refresh")
                        .into_any_element(),
                    Button::new("skip", "Continue without updating")
                        .block()
                        .into_any_element(),
                ],
            )
            .into_any_element()
        },
        cx,
    )
}

/// A long conversation, scrolled back from its newest message.
pub fn dm_jump(state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Built {
    let mut thread = messages::group_thread();
    let people = [messages::lockjaw(), messages::snowman(), messages::me()];
    for i in 0..40u64 {
        let from = &people[(i % 3) as usize];
        thread.messages.push(messages::message(
            100 + i,
            from,
            1_700_000_000 + (i as i64) * 60,
            "a message that fills the conversation so it can be scrolled back",
        ));
    }
    let (screen, _) = messages::screen(state, Some((GROUP, thread, None)), window, cx);
    if let Some(t) = screen.read(cx).thread().cloned() {
        t.update(cx, |t, cx| t.fixture_scroll_back(cx));
    }
    Built::view(view(&screen))
}
