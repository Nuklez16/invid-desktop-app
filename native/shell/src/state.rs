//! What the frame shows, kept apart from the views so a change in one screen
//! (typing, a poll) redraws only what observes it. Screens own their own
//! entities; this holds what the title bar and the root view need.
use gpui::{App, Context, EventEmitter, Global};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Messages,
    Voice,
}

/// How voice is altogether: the server voice acts on, or the unread mentions
/// on every connected server. Each server's own is
/// `VoiceSession::server_signal`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VoiceSignal {
    #[default]
    Idle,
    Connected,
    /// Connecting or reconnecting.
    Waiting,
    /// Waiting for the computer to come back online.
    Offline,
    /// Reconnecting gave up.
    Lost,
    Mentions(usize),
}

/// What the tray icon says about voice (1.0.0's `TrayVoice`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum TrayVoice {
    /// Not in a voice channel with voice working: the app's own picture.
    #[default]
    Off,
    /// In voice, not speaking.
    Silent,
    Speaking,
    /// Muted, held muted, or not allowed to speak.
    Muted,
    Deafened,
}

impl TrayVoice {
    pub const ALL: [Self; 5] = [
        Self::Off,
        Self::Silent,
        Self::Speaking,
        Self::Muted,
        Self::Deafened,
    ];

    /// Back from the number kept for the tray.
    pub fn from_u8(n: u8) -> Self {
        Self::ALL.get(usize::from(n)).copied().unwrap_or_default()
    }
}

#[derive(Default)]
pub struct AppState {
    pub mode: Mode,
    /// Signed in to Invid.au: the title bar shows its tools, and the server rail
    /// shows.
    pub signed_in: bool,
    pub messages_unread: usize,
    pub notifications_unread: usize,
    /// None where this build cannot do voice.
    pub voice: Option<VoiceSignal>,
    pub notifications_open: bool,
    /// Draws the window buttons even where the system frames the window
    /// (the preview, captured under X11 without a compositor).
    pub force_window_controls: bool,
    /// Whether the close button may close the window now (the update
    /// window refuses while it installs); None always may. A refused close
    /// button is drawn disabled. Notify the state when it changes.
    pub may_close: Option<Rc<Cell<bool>>>,
    /// The close button's tooltip while closing is refused.
    pub close_wait: Option<gpui::SharedString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateEvent {
    ModeChanged(Mode),
    /// The brand mark was clicked: back to the conversation list.
    Home,
}

impl EventEmitter<StateEvent> for AppState {}

impl AppState {
    pub fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            cx.emit(StateEvent::ModeChanged(mode));
        }
        cx.notify();
    }
}

/// Whether the window's close button hides it to the tray (when a tray icon
/// is showing) rather than closing it. Set by the tray integration.
#[derive(Clone, Default)]
pub struct CloseToTray(pub Rc<Cell<bool>>);

impl Global for CloseToTray {}

pub fn close_to_tray(cx: &App) -> bool {
    cx.try_global::<CloseToTray>().is_some_and(|c| c.0.get())
}

/// Set each time the person closes the window to the tray, for what goes
/// with the window (the personal player). Minimising it isn't closing it.
#[derive(Clone, Copy, Default)]
pub struct ClosedToTray;

impl Global for ClosedToTray {}

/// The interface scale (1.0 is 100%). The root sets each window's rem size to
/// `theme::REM * scale`; everything sized with `theme::sp` follows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiScale(pub f32);

impl gpui::Global for UiScale {}

impl UiScale {
    pub fn get(cx: &gpui::App) -> f32 {
        cx.try_global::<Self>().map_or(1., |s| s.0)
    }

    /// Changes the scale and redraws every window.
    pub fn set(scale: f32, cx: &mut gpui::App) {
        if Self::get(cx) != scale {
            cx.set_global(Self(scale));
            cx.refresh_windows();
        }
    }
}
