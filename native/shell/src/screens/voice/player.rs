//! The web view a provider's own player runs in (`invid_watch`), and what
//! everything that plays in it needs: starting and ending it, its volume,
//! and its place on screen. Watch together (`together.rs`) and the personal
//! player (`personal.rs`) each keep a [`Web`] and say what plays in it;
//! only one of the two has anything to play at a time.
//!
//! On Windows the player is a web view laid over its owner's box; a native
//! child window draws above everything, so it shows only where the frame on
//! screen has painted that box, and goes off the window while a menu or
//! dialog is open. On Linux it is its own window.
//!
//! Making a web view handles Windows' messages until it is there, and a
//! message that finds the app borrowed ends the app. So a player starts in a
//! task of its own, with nothing of the app held ([`start`]).

use super::pane::{self, Pane, Video};
use crate::{
    theme::{self, Z},
    ui::{Button, IconButton, layers::Layer},
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, Global, IntoElement, Pixels,
    SharedString, Task, Window, WindowId, anchored, canvas, deferred, div, point, prelude::*, px,
};
use invid_watch::{Command as Play, Event, least_size};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

/// Counts the frames of each window. A web view shows only while the last
/// one of its own window painted its box, whatever else is on screen
/// instead; other windows, such as the update card, draw their own.
#[derive(Default)]
struct Frames(HashMap<WindowId, u64>);

impl Global for Frames {}

/// `window` is drawing another frame, before anything in it.
pub fn new_frame(window: &Window, cx: &mut App) {
    let frames = &mut cx.default_global::<Frames>().0;
    *frames
        .entry(window.window_handle().window_id())
        .or_default() += 1;
}

fn frame_now(window: WindowId, cx: &App) -> u64 {
    let frames = cx.try_global::<Frames>();
    (frames.and_then(|frames| frames.0.get(&window)).copied()).unwrap_or(0)
}

/// Set by previews and tests: sessions follow, but nothing plays.
pub struct NoPlayer;

impl Global for NoPlayer {}

/// Tests: each start waits until its sender is used.
#[cfg(test)]
pub struct SlowPlayer(pub Rc<RefCell<Vec<futures_channel::oneshot::Sender<()>>>>);

#[cfg(test)]
impl Global for SlowPlayer {}

/// Whether the player shows in the app, as on Windows (a web view laid
/// over its box), rather than in a window of its own.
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

    /// Linux: how large its player's window opens.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn window_size(&self) -> (u32, u32) {
        invid_watch::WINDOW
    }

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
    let web = owner.web();
    web.full = Full {
        layer: Some(layer),
        made,
    };
    // For Escape.
    web.focus_app();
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
    /// The frame that did ([`Frames`]).
    painted: Rc<Cell<u64>>,
    /// The part of it in sight, when it is partly scrolled away.
    pub(super) seen: Rc<Cell<Bounds<Pixels>>>,
    pub(super) full: Full,
    /// The web view is off the window (Windows).
    pub(super) away: bool,
    pub(super) window: Option<AnyWindowHandle>,
    /// What to say on a Windows without WebView2.
    #[cfg_attr(not(windows), allow(dead_code))]
    needs_webview2: &'static str,
    /// The start under way, if any: what [`start`] made for another has
    /// come too late.
    starting: Option<u64>,
    starts: u64,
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
            area: Default::default(),
            painted: Default::default(),
            seen: Default::default(),
            full: Full::default(),
            away: false,
            window: None,
            needs_webview2,
            starting: None,
            starts: 0,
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

    /// Whether the web view is off the window now, as under a menu: nobody
    /// can press anything in it, whatever its page says they did.
    pub fn hidden(&self) -> bool {
        self.away
    }

    fn focus_app(&self) {
        #[cfg(windows)]
        if let Some(Player::Embedded(view)) = self.player.borrow().as_ref() {
            view.focus_app();
        }
    }

    /// Whether the app's window is minimised.
    pub fn minimized(&self) -> bool {
        #[cfg(windows)]
        if let Some(Player::Embedded(view)) = self.player.borrow().as_ref() {
            return view.minimized();
        }
        false
    }

    /// Ends the player, and forgets that its window was closed.
    pub fn end(&mut self) {
        // A player that was clicked has the keyboard, and would take it
        // along.
        self.focus_app();
        if self.player.borrow_mut().take().is_some() {
            self._events = None;
            self._watch = None;
        }
        self.starting = None;
        self.page_up = false;
        self.away = false;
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

    /// Where its box is in the frame on screen, if that has it.
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    pub fn painted(&self, cx: &App) -> Option<Bounds<Pixels>> {
        let window = self.window?.window_id();
        (*self.area.borrow()).filter(|_| self.painted.get() == frame_now(window, cx))
    }

    /// What goes in the pane's box while it plays: the web view's place on
    /// Windows, a box with Show player on Linux, which `show` answers. In a
    /// `small` tile the column may scroll the box partly out of sight: it
    /// hides until all of its box shows. Elsewhere the part in sight shows.
    pub fn place(
        &self,
        small: bool,
        id: impl Into<SharedString>,
        show: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Video {
        if embedded() {
            let (area, seen) = (self.area.clone(), self.seen.clone());
            let painted = self.painted.clone();
            return Video::Frame(
                canvas(
                    move |bounds, window, cx| {
                        painted.set(frame_now(window.window_handle().window_id(), cx));
                        let mask = window.content_mask().bounds;
                        let part = mask.intersect(&bounds);
                        let shows = if small {
                            // The box's border may be at the column's edge.
                            let edge = theme::scaled(2., window);
                            mask.top() <= bounds.top() + edge
                                && mask.bottom() + edge >= bounds.bottom()
                        } else {
                            !part.is_empty()
                        };
                        seen.set(part);
                        *area.borrow_mut() = shows.then_some(bounds);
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
        let id = id.into();
        let selector = id.to_string();
        let button = div()
            .debug_selector(move || selector)
            .child(Button::new(id, "Show player").small().on_click(show))
            .into_any_element();
        Video::Note(pane::own_window("open_in_new", text, [button]))
    }
}

/// Starts `owner`'s player, in a window titled `title` on Linux, unless it
/// is starting already. It comes a moment later, or `Web::unavailable` says
/// why not.
pub fn start<T: Owner>(owner: &mut T, title: String, cx: &mut Context<T>) {
    if owner.web().starting.is_some() {
        return;
    }
    let (send, receive) = futures_channel::mpsc::unbounded::<Event>();
    #[cfg(test)]
    let slow = cx.try_global::<SlowPlayer>().map(|slow| {
        let (made, wait) = futures_channel::oneshot::channel();
        slow.0.borrow_mut().push(made);
        wait
    });
    #[cfg(test)]
    let at_once = slow.is_none() && cx.has_global::<NoPlayer>();
    #[cfg(not(test))]
    let at_once = cx.has_global::<NoPlayer>();
    if at_once {
        installed(owner, Player::Recorded(Vec::new()), receive, cx);
        return;
    }
    let web = owner.web();
    web.starts += 1;
    let turn = web.starts;
    web.starting = Some(turn);
    // Often asked for by a click, while the window is in use, so its part
    // waits for the task too.
    cx.spawn(async move |this, cx| {
        #[cfg(test)]
        if let Some(slow) = slow {
            let _ = slow.await;
            let _ = this.update(cx, |t, cx| {
                come(t, turn, Ok(Player::Recorded(Vec::new())), receive, cx)
            });
            return;
        }
        let Ok(place) = this.update(cx, |t, cx| place(t, title, cx)) else {
            return;
        };
        // Nothing of the app is borrowed here.
        let made = match place {
            Ok(place) => open(place, send),
            Err(why) => Err(why),
        };
        let _ = this.update(cx, |t, cx| come(t, turn, made, receive, cx));
    })
    .detach();
}

/// What start `turn` made has come, or why it didn't.
fn come<T: Owner>(
    owner: &mut T,
    turn: u64,
    made: Result<Player, String>,
    receive: futures_channel::mpsc::UnboundedReceiver<Event>,
    cx: &mut Context<T>,
) {
    let web = owner.web();
    if web.starting != Some(turn) {
        return; // ended meanwhile, and what was made goes with it
    }
    web.starting = None;
    match made {
        Ok(player) => installed(owner, player, receive, cx),
        Err(why) => {
            web.unavailable = Some(why);
            cx.notify();
        }
    }
}

/// The player is there: from now on what it says is heard.
fn installed<T: Owner>(
    owner: &mut T,
    player: Player,
    mut receive: futures_channel::mpsc::UnboundedReceiver<Event>,
    cx: &mut Context<T>,
) {
    let web = owner.web();
    *web.player.borrow_mut() = Some(player);
    web.page_up = false;
    web.away = false;
    web._events = Some(cx.spawn(async move |this, cx| {
        use futures_util::StreamExt;
        while let Some(event) = receive.next().await {
            let heard = this.update(cx, |t, cx| match event {
                Event::Escape => leave_full_later(t, cx),
                event => t.heard(event, cx),
            });
            if heard.is_err() {
                break;
            }
        }
    }));
    #[cfg(windows)]
    {
        owner.web()._watch = Some(watch_visibility(cx));
    }
    cx.notify();
}

/// What a player needs of the app's window to open.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
struct Place {
    #[cfg(not(windows))]
    title: String,
    #[cfg(not(windows))]
    size: (u32, u32),
    #[cfg(windows)]
    parent: invid_watch::windows::Parent,
    #[cfg(windows)]
    needs_webview2: &'static str,
    /// Opened beside the app the person is using, KWin would put it behind
    /// the app without one.
    #[cfg(not(windows))]
    token: Option<String>,
}

fn place<T: Owner>(owner: &mut T, title: String, cx: &mut Context<T>) -> Result<Place, String> {
    const NOT_READY: &str = "The window isn't ready.";
    #[cfg(not(windows))]
    let size = owner.window_size();
    let web = owner.web();
    #[cfg(windows)]
    {
        let parent = (web.window)
            .and_then(|window| {
                cx.update_window(window, |_, window, _| {
                    invid_watch::windows::Parent::of(window)
                })
                .ok()
            })
            .flatten()
            .ok_or(NOT_READY)?;
        let _ = title; // it has no window of its own
        Ok(Place {
            parent,
            needs_webview2: web.needs_webview2,
        })
    }
    #[cfg(not(windows))]
    {
        let token = match web.window {
            Some(window) => cx
                .update_window(window, |_, window, _| raise_token(window))
                .map_err(|_| NOT_READY)?,
            None => None,
        };
        Ok(Place { title, size, token })
    }
}

#[cfg(target_os = "linux")]
fn open(
    place: Place,
    send: futures_channel::mpsc::UnboundedSender<Event>,
) -> Result<Player, String> {
    let token = place.token.as_deref();
    invid_watch::linux::Helper::start(&place.title, place.size, token, move |event| {
        let _ = send.unbounded_send(event);
    })
    .map(Player::Helper)
}

#[cfg(windows)]
fn open(
    place: Place,
    send: futures_channel::mpsc::UnboundedSender<Event>,
) -> Result<Player, String> {
    invid_watch::windows::Embedded::new(&place.parent, move |event| {
        let _ = send.unbounded_send(event);
    })
    .map(Player::Embedded)
    .map_err(|_| place.needs_webview2.to_string())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn open(_: Place, _: futures_channel::mpsc::UnboundedSender<Event>) -> Result<Player, String> {
    Err("Links don't play in the app on this system yet.".into())
}

/// Windows: moves the web view to where the frame now being drawn has its
/// box, once that frame is on screen, so it goes along as the chat scrolls.
pub fn follow_frame<T: Owner>(window: &Window, cx: &mut Context<T>) {
    #[cfg(windows)]
    {
        let this = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            let _ = this.update(cx, |t, cx| follow_box(t, window, cx));
        });
    }
    #[cfg(not(windows))]
    let _ = (window, cx);
}

/// As `follow_frame`, for a frame `owner` isn't drawn in: its web view hides.
pub fn follow_frame_of<T: Owner>(owner: &gpui::Entity<T>, window: &Window, cx: &mut gpui::App) {
    owner.update(cx, |_, cx| follow_frame(window, cx));
}

/// Windows: shows the web view only while its box is on screen and nothing
/// is open above it. Frames move it ([`follow_frame`]); this sees what
/// opens and closes without one.
#[cfg(windows)]
fn watch_visibility<T: Owner>(cx: &mut Context<T>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            let alive = this.update(cx, |t, cx| {
                let Some(window) = t.web().window else { return };
                let this = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, cx| {
                        this.update(cx, |t, cx| follow_box(t, window, cx))
                    });
                });
            });
            if alive.is_err() {
                break;
            }
        }
    })
}

#[cfg(windows)]
fn follow_box<T: Owner>(owner: &mut T, window: &mut Window, cx: &mut Context<T>) {
    // Its own full screen's layer doesn't cover it; a menu or dialog
    // opened over full screen does.
    let own = owner.web().full.layer();
    let covered = crate::ui::layers::others_open(window, cx, own)
        || crate::ui::context_menu::is_open(window, cx);
    let web = owner.web();
    let area = web.painted(cx);
    let show = area.filter(|_| !covered);
    {
        let player = web.player.borrow();
        let Some(Player::Embedded(view)) = player.as_ref() else {
            return;
        };
        if let Some(area) = show {
            let over = crate::ui::cover::covers(window.window_handle().window_id(), cx);
            let over: Vec<_> = (over.iter().copied())
                .filter(|cover| cover.seen.intersects(&area))
                .map(|cover| invid_watch::Over {
                    at: rect(cover.bounds),
                    seen: rect(cover.seen),
                    radius: f32::from(cover.radius),
                })
                .collect();
            view.place(
                rect(area),
                rect(web.seen.get()),
                &over,
                window.scale_factor(),
            );
        } else {
            view.hide();
        }
    }
    web.away = show.is_none();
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
