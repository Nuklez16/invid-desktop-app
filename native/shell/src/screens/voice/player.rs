//! The web view a provider's own player runs in (`invid_watch`), and what
//! everything that plays in it needs: starting and ending it, its volume,
//! and its place on screen. Watch together (`together.rs`) and the personal
//! player (`personal.rs`) each keep a [`Web`] and say what plays in it;
//! only one of the two has anything to play at a time.
//!
//! On Windows the player is a web view laid over its owner's box; a native
//! child window draws above everything, so it hides while a menu or dialog
//! is open or the voice screen isn't showing. On Linux it is its own window.

use super::pane::{self, Pane, Video};
use crate::{
    state::AppState,
    theme::{self, Z},
    ui::{Button, IconButton, layers::Layer},
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, Entity, Global, IntoElement,
    Pixels, SharedString, Task, Window, anchored, canvas, deferred, div, point, prelude::*, px,
};
use invid_watch::{Command as Play, Event, least_size};
use std::{cell::RefCell, rc::Rc};

/// The app's state, for whether the voice screen is the one showing.
pub struct AppMode(pub Entity<AppState>);

impl Global for AppMode {}

#[cfg(windows)]
fn voice_shown(cx: &App) -> bool {
    cx.try_global::<AppMode>()
        .is_none_or(|m| m.0.read(cx).mode == crate::state::Mode::Voice)
}

/// Set by previews and tests: sessions follow, but nothing plays.
pub struct NoPlayer;

impl Global for NoPlayer {}

/// Whether the player shows in the pane, as on Windows (a web view laid
/// over the video box), rather than in a window of its own.
#[cfg(not(any(test, feature = "preview")))]
pub const fn embedded() -> bool {
    cfg!(windows)
}

/// Previews on Linux lay the player out as on Windows with
/// `INVID_PREVIEW_EMBEDDED=1` (nothing plays: no player is made).
#[cfg(any(test, feature = "preview"))]
pub fn embedded() -> bool {
    #[cfg(test)]
    if super::together::tests::EMBEDDED.get() {
        return true;
    }
    static ONE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(windows)
        || *ONE.get_or_init(|| std::env::var("INVID_PREVIEW_EMBEDDED").is_ok_and(|v| v == "1"))
}

/// The player, wherever this platform keeps it.
pub enum Player {
    #[cfg(windows)]
    Embedded(invid_watch::windows::Embedded),
    #[cfg(target_os = "linux")]
    Helper(invid_watch::linux::Helper),
    /// Tests and other platforms: commands are kept, nothing plays.
    #[allow(dead_code)]
    Recorded(Vec<Play>),
}

impl Player {
    fn run(&mut self, command: Play) {
        match self {
            #[cfg(windows)]
            Player::Embedded(view) => view.run(&command),
            #[cfg(target_os = "linux")]
            Player::Helper(helper) => helper.run(&command),
            Player::Recorded(sent) => sent.push(command),
        }
    }
}

/// A view that plays something in a [`Web`].
pub trait Owner: Sized + 'static {
    fn web(&mut self) -> &mut Web;

    /// What the player said.
    fn heard(&mut self, event: Event, cx: &mut Context<Self>);

    /// Windows: whether there is anything of its to show now, on the
    /// voice screen.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn showing(&self, cx: &App) -> bool;

    /// Its box became too small for the provider, or large enough again
    /// ([`measured`]): what plays waits meanwhile.
    fn cramp(&mut self, cramped: bool, cx: &mut Context<Self>);
}

/// An owner's pane filling the window; the web view follows its place.
#[derive(Default)]
pub struct Full {
    /// While full: Escape leaves it, when the key reaches the app (not
    /// while the web view has the keyboard).
    layer: Option<Layer>,
    /// The window went full screen for this, so leaving undoes it.
    made: bool,
}

impl Full {
    pub fn on(&self) -> bool {
        self.layer.is_some()
    }

    /// Its own layer, which doesn't cover the player as a dialog's does.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn layer(&self) -> Option<&Layer> {
        self.layer.as_ref()
    }
}

/// Fills the window with `owner`'s pane.
pub fn enter_full<T: Owner>(owner: &mut T, window: &mut Window, cx: &mut Context<T>) {
    if owner.web().full.on() {
        return;
    }
    let this = cx.entity().downgrade();
    let layer = Layer::open(Z::Viewer, None, window, cx, move |window, cx| {
        let _ = this.update(cx, |t, cx| leave_full(t, window, cx));
    });
    let made = !window.is_fullscreen();
    if made {
        window.toggle_fullscreen();
    }
    owner.web().full = Full {
        layer: Some(layer),
        made,
    };
    cx.notify();
}

/// Back above the chat, and the window as it was before.
pub fn leave_full<T: Owner>(owner: &mut T, window: &mut Window, cx: &mut Context<T>) {
    let full = std::mem::take(&mut owner.web().full);
    let Some(layer) = full.layer else { return };
    layer.close(window, cx);
    if full.made && window.is_fullscreen() {
        window.toggle_fullscreen();
    }
    cx.notify();
}

/// [`leave_full`] where the window isn't at hand.
pub fn leave_full_later<T: Owner>(owner: &mut T, cx: &mut Context<T>) {
    let web = owner.web();
    let Some(window) = web.window.filter(|_| web.full.on()) else {
        return;
    };
    let this = cx.entity().downgrade();
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, cx| {
            this.update(cx, |t, cx| leave_full(t, window, cx))
        });
    });
}

/// The controls row's last button, where the player is in the pane: fills
/// the window, or goes back.
pub fn full_button<T: Owner>(
    id: &'static str,
    full: bool,
    cx: &mut Context<T>,
) -> Option<AnyElement> {
    let (icon, label, title) = if full {
        (
            "fullscreen_exit",
            "Exit full screen",
            "Exit full screen (Esc)",
        )
    } else {
        ("fullscreen", "Full screen", "Full screen")
    };
    embedded().then(|| {
        let button = IconButton::new(id, icon, label)
            .title(title)
            .on_click(cx.listener(move |this, _, window, cx| {
                if full {
                    leave_full(this, window, cx);
                } else {
                    enter_full(this, window, cx);
                }
            }));
        div()
            .flex_none()
            .debug_selector(move || id.into())
            .child(button)
            .into_any_element()
    })
}

/// A pane described while in full screen, over the whole window, as a
/// full-screen share is.
pub fn full_view(pane: Pane, window: &Window) -> AnyElement {
    let size = window.viewport_size();
    let tile = pane
        .build()
        .occlude()
        .w(size.width)
        .min_w(size.width)
        .max_w(size.width)
        .h(size.height);
    deferred(anchored().position(point(px(0.), px(0.))).child(tile)).into_any_element()
}

/// The room `provider`'s player asks for, in logical pixels, where that is
/// more than the pane and the tiles always have. None for the others, and
/// where the player has a window of its own, which keeps to it itself.
pub fn needs(provider: &str) -> Option<(f32, f32)> {
    let least = least_size(provider);
    (embedded() && least != least_size("")).then_some(least)
}

/// `video` filling its box, with what tells the owner whether that box is
/// large enough for `provider` ([`Owner::cramp`]).
pub fn measured<T: Owner>(video: Video, provider: &str, cx: &mut Context<T>) -> Video {
    let (content, (width, height)) = match (video, needs(provider)) {
        (Video::Frame(content), Some(least)) => (content, least),
        (video, _) => return video,
    };
    let this = cx.entity().downgrade();
    let measure = canvas(
        move |bounds, window, cx| {
            let cramped = bounds.size.width < px(width) || bounds.size.height < px(height);
            window.defer(cx, move |_, cx| {
                let _ = this.update(cx, |t, cx| t.cramp(cramped, cx));
            });
        },
        |_, _, _, _| {},
    );
    Video::Frame(
        div()
            .relative()
            .size_full()
            .child(measure.absolute().inset_0().size_full())
            .child(content)
            .into_any_element(),
    )
}

/// A web view and what is kept about it between frames.
pub struct Web {
    pub(super) player: Rc<RefCell<Option<Player>>>,
    /// The page is up and takes commands.
    pub(super) page_up: bool,
    /// Linux: the person closed the player window; it opens again on Show.
    pub(super) dismissed: bool,
    /// The player couldn't start at all, in words.
    pub(super) unavailable: Option<String>,
    /// The player's volume, 0 to 100, for this device only.
    pub(super) volume: u8,
    /// Muted, for this device only; unmuting goes back to `volume`.
    pub(super) muted: bool,
    /// Where the player's box was last laid out, for the web view.
    pub(super) area: Rc<RefCell<Option<Bounds<Pixels>>>>,
    pub(super) full: Full,
    /// The web view is shown (Windows).
    #[cfg_attr(not(windows), allow(dead_code))]
    shown: bool,
    window: Option<AnyWindowHandle>,
    /// What to say on a Windows without WebView2.
    #[cfg_attr(not(windows), allow(dead_code))]
    needs_webview2: &'static str,
    _events: Option<Task<()>>,
    _watch: Option<Task<()>>,
}

impl Web {
    pub fn new(needs_webview2: &'static str) -> Self {
        Self {
            player: Rc::new(RefCell::new(None)),
            page_up: false,
            dismissed: false,
            unavailable: None,
            volume: 100,
            muted: false,
            area: Rc::new(RefCell::new(None)),
            full: Full::default(),
            shown: false,
            window: None,
            needs_webview2,
            _events: None,
            _watch: None,
        }
    }

    pub fn running(&self) -> bool {
        self.player.borrow().is_some()
    }

    /// Whether [`start`] may be tried by itself: not after the person
    /// closed its window or it failed. Windows lays the player over the
    /// app's window, so not before that has drawn either.
    pub fn may_start(&self) -> bool {
        !self.dismissed && self.unavailable.is_none() && !(cfg!(windows) && self.window.is_none())
    }

    pub fn run(&self, command: Play) {
        if let Some(player) = self.player.borrow_mut().as_mut() {
            player.run(command);
        }
    }

    /// Ends the player, and forgets that its window was closed.
    pub fn end(&mut self) {
        if self.player.borrow_mut().take().is_some() {
            self._events = None;
            self._watch = None;
        }
        self.page_up = false;
        self.shown = false;
        self.dismissed = false;
    }

    /// The player has gone by itself (`Event::Closed`): because the person
    /// closed its window, or for `why`, in words.
    pub fn closed(&mut self, why: Option<String>) {
        self.player.borrow_mut().take();
        self._events = None;
        self.page_up = false;
        match why {
            Some(why) => self.unavailable = Some(why),
            None => self.dismissed = true,
        }
    }

    /// Show player, or Try again after the player couldn't start: brings a
    /// running one forward with `token` ([`raise_token`]). Says whether
    /// there was one; without, the owner starts it.
    pub fn show(&mut self, token: Option<String>) -> bool {
        self.dismissed = false;
        self.unavailable = None;
        self.run(Play::Show(token));
        self.running()
    }

    /// What the player is told to play at: nothing while muted.
    pub fn heard_volume(&self) -> u8 {
        if self.muted { 0 } else { self.volume }
    }

    /// A level unmutes.
    pub fn change_volume(&mut self, volume: u8) {
        self.volume = volume;
        self.muted = false;
        self.run(Play::Volume(volume));
    }

    /// Mutes, or goes back to the level before.
    pub fn change_mute(&mut self) {
        self.muted = !self.muted;
        self.run(Play::Volume(self.heard_volume()));
    }

    /// Readies the player's place for a frame, before anything is drawn:
    /// none, until its box is laid out. True the first time, when the
    /// window becomes known and the player can start on Windows.
    pub fn prepare(&mut self, window: &Window) -> bool {
        *self.area.borrow_mut() = None;
        self.window.replace(window.window_handle()).is_none()
    }

    /// What goes in the pane's box while it plays: the web view's place on
    /// Windows, a box with Show player on Linux, which `show` answers. In a
    /// `small` tile the column may scroll the box partly out of sight; the
    /// web view isn't clipped to the column, so it hides until all of its
    /// box shows.
    pub fn place(
        &self,
        small: bool,
        id: impl Into<SharedString>,
        show: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Video {
        if embedded() {
            let area = self.area.clone();
            return Video::Frame(
                canvas(
                    move |bounds, window, _| {
                        let whole = !small || {
                            let seen = window.content_mask().bounds;
                            // The box's border may be at the column's edge.
                            let edge = theme::scaled(2., window);
                            seen.top() <= bounds.top() + edge
                                && seen.bottom() + edge >= bounds.bottom()
                        };
                        *area.borrow_mut() = whole.then_some(bounds);
                    },
                    |_, _, _, _| {},
                )
                .size_full()
                .into_any_element(),
            );
        }
        let text = if self.dismissed {
            "The player window is closed."
        } else {
            "Playing in its own window."
        };
        let button: AnyElement = Button::new(id.into(), "Show player")
            .small()
            .on_click(show)
            .into_any_element();
        Video::Note(pane::own_window("open_in_new", text, [button]))
    }
}

/// Starts `owner`'s player, in a window titled `title` on Linux. Says
/// whether it did; if not, `Web::unavailable` says why.
pub fn start<T: Owner>(owner: &mut T, title: String, cx: &mut Context<T>) -> bool {
    let (send, mut receive) = futures_channel::mpsc::unbounded::<Event>();
    let started = if cx.has_global::<NoPlayer>() {
        Ok(Player::Recorded(Vec::new()))
    } else {
        open(owner, title, send, cx)
    };
    match started {
        Ok(player) => {
            let web = owner.web();
            *web.player.borrow_mut() = Some(player);
            web.page_up = false;
            web._events = Some(cx.spawn(async move |this, cx| {
                use futures_util::StreamExt;
                while let Some(event) = receive.next().await {
                    if this.update(cx, |t, cx| t.heard(event, cx)).is_err() {
                        break;
                    }
                }
            }));
            true
        }
        Err(why) => {
            owner.web().unavailable = Some(why);
            cx.notify();
            false
        }
    }
}

#[cfg(target_os = "linux")]
fn open<T: Owner>(
    owner: &mut T,
    title: String,
    send: futures_channel::mpsc::UnboundedSender<Event>,
    cx: &mut Context<T>,
) -> Result<Player, String> {
    // Opened beside the app the person is using, KWin would put it
    // behind the app without a token.
    let token = owner
        .web()
        .window
        .and_then(|window| {
            cx.update_window(window, |_, window, _| raise_token(window))
                .ok()
        })
        .flatten();
    invid_watch::linux::Helper::start(&title, token.as_deref(), move |event| {
        let _ = send.unbounded_send(event);
    })
    .map(Player::Helper)
}

#[cfg(windows)]
fn open<T: Owner>(
    owner: &mut T,
    _: String,
    send: futures_channel::mpsc::UnboundedSender<Event>,
    cx: &mut Context<T>,
) -> Result<Player, String> {
    let web = owner.web();
    let window = web.window.ok_or("The window isn't ready.")?;
    let area = web.area.borrow().map(rect).unwrap_or((0., 0., 1., 1.));
    let needs_webview2 = web.needs_webview2;
    let embedded = cx
        .update_window(window, |_, window, _| {
            invid_watch::windows::Embedded::new(window, area, move |event| {
                let _ = send.unbounded_send(event);
            })
        })
        .map_err(|_| "The window isn't ready.".to_string())?
        .map_err(|_| needs_webview2.to_string())?;
    embedded.set_visible(false);
    let web = owner.web();
    web.shown = false;
    web._watch = Some(watch_visibility(cx));
    Ok(Player::Embedded(embedded))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn open<T: Owner>(
    _: &mut T,
    _: String,
    _: futures_channel::mpsc::UnboundedSender<Event>,
    _: &mut Context<T>,
) -> Result<Player, String> {
    Err("Links don't play in the app on this system yet.".into())
}

/// Windows: shows the web view only while its box is on screen and nothing
/// is open above it.
#[cfg(windows)]
fn watch_visibility<T: Owner>(cx: &mut Context<T>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let alive = this.update(cx, |t, cx| follow_box(t, cx));
            if alive.is_err() {
                break;
            }
        }
    })
}

#[cfg(windows)]
fn follow_box<T: Owner>(owner: &mut T, cx: &mut Context<T>) {
    let Some(window) = owner.web().window else {
        return;
    };
    // Its own full screen's layer doesn't cover it; a menu or dialog
    // opened over full screen does.
    let own = owner.web().full.layer();
    let covered = cx
        .update_window(window, |_, window, cx| {
            crate::ui::layers::others_open(window, cx, own)
                || crate::ui::context_menu::is_open(window, cx)
        })
        .unwrap_or(true);
    let showing = owner.showing(cx);
    let web = owner.web();
    let area = *web.area.borrow();
    let show = !covered && area.is_some() && voice_shown(cx) && showing;
    let player = web.player.borrow();
    let Some(Player::Embedded(view)) = player.as_ref() else {
        return;
    };
    if let Some(area) = area {
        view.set_bounds(rect(area));
    }
    if show != web.shown {
        view.set_visible(show);
        web.shown = show;
    }
}

#[cfg(windows)]
fn rect(area: Bounds<Pixels>) -> (f32, f32, f32, f32) {
    (
        f32::from(area.origin.x),
        f32::from(area.origin.y),
        f32::from(area.size.width),
        f32::from(area.size.height),
    )
}

/// An xdg-activation token from the app's window while the person is using
/// it, for the player's window to come forward on Wayland: KWin keeps a
/// window that raises itself without one behind the app. None while they
/// are elsewhere, so the player doesn't take them away from it.
pub fn raise_token(window: &Window) -> Option<String> {
    #[cfg(target_os = "linux")]
    return window
        .is_window_active()
        .then(|| invid_watch::linux::activation::activation_token(window))
        .flatten();
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window;
        None
    }
}

/// Why the player called `name` couldn't start, as it said; WebKitGTK only
/// when that is what was missing.
pub fn couldnt_start(name: &str, why: &str) -> String {
    #[cfg(target_os = "linux")]
    if why == invid_watch::linux::NEEDS_WEBKIT {
        return format!("{name} couldn't start. {why}");
    }
    format!("{name} couldn't start: {why}")
}
