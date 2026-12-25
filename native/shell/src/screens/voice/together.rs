//! Watch together in the voice screen: its pane (`pane.rs`) with the
//! player, its controls and its queue, or its small tile while something
//! else open is the large one. `panes.rs` decides which and lays it out.
//!
//! The server's state is the truth (`invid_core::watch`). This device's
//! player follows it: the item, playing or paused, and the position. Small
//! drift is caught up by playing a little faster or slower where the player
//! allows it, larger drift by a jump (`watch::Follow`). What the person does
//! in the provider's own controls steers the session if they are in
//! control, and is undone if not.
//!
//! On Windows the player is a web view laid over the tile; a native child
//! window draws above everything, so it hides while a menu or dialog is
//! open or the voice screen isn't showing. On Linux it is its own window.

use super::{
    model::{self, ColumnPart, Remedy},
    pane::{self, Others, Pane, Side, SmallTile, Swap, Video},
    session::VoiceSession,
    stage,
};
use crate::{
    state::AppState,
    theme::{self, Z},
    ui::{
        Button, Confirm, ConfirmDialog, IconButton, Scrollbar,
        context_menu::{self, Item},
        layers::Layer,
        slider::Slider,
        toast::{self, Toast},
    },
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, ClickEvent, Context, Entity, EventEmitter,
    FocusHandle, FontWeight, Global, IntoElement, Pixels, ScrollHandle, SharedString, Subscription,
    Task, Window, anchored, canvas, deferred, div, point, prelude::*, px, relative,
};
use invid_core::{
    session::View,
    voice::Command,
    watch::{Action, Follow, Item as WatchItem, Op, Provider, Report},
};
use invid_watch::{Command as Play, Event, Load};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};

/// The height of the small tile's player. YouTube asks for a player of at
/// least 200 × 200.
const SMALL_PLAYER: f32 = 200.;

/// The app's state, for whether the voice screen is the one showing.
pub struct AppMode(pub Entity<AppState>);

impl Global for AppMode {}

/// Add a link was pressed: the chat puts `/watch ` in the message box.
pub struct AddLink;

impl EventEmitter<AddLink> for Together {}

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
const fn embedded() -> bool {
    cfg!(windows)
}

/// Previews on Linux lay Watch together out as on Windows with
/// `INVID_PREVIEW_EMBEDDED=1` (nothing plays: no player is made).
#[cfg(any(test, feature = "preview"))]
fn embedded() -> bool {
    #[cfg(test)]
    if tests::EMBEDDED.get() {
        return true;
    }
    static ONE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(windows)
        || *ONE.get_or_init(|| std::env::var("INVID_PREVIEW_EMBEDDED").is_ok_and(|v| v == "1"))
}

/// What of the session the player was last given: the item, playing, and
/// the line its position runs on (where it was at the server's 0 while
/// playing, else where it is held). A `watch.sync` that only moves the
/// anchor along the same line is the same state.
fn shape(item: &str, playing: bool, position: u64, at: i64) -> (String, bool, i64) {
    let line = if playing {
        position as i64 - at
    } else {
        position as i64
    };
    (item.to_owned(), playing, line)
}

/// Whether this device watches together in its voice channel.
pub fn watching(view: &View) -> bool {
    view.voice.channel.is_some()
        && (view.voice.watch.session.as_ref()).is_some_and(|s| s.watching(view.board.standing.me))
}

/// This device's clock, in ms since 1970, as the core reads it.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// The player, wherever this platform keeps it.
enum Player {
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

/// What the player last told that the controls show.
#[derive(Clone, Copy, Debug)]
struct Heard {
    duration: u64,
}

pub struct Together {
    session: Entity<VoiceSession>,
    player: Rc<RefCell<Option<Player>>>,
    /// The page is up and takes commands.
    page_up: bool,
    /// The item the player has.
    loaded: Option<String>,
    /// The session as last put to the player ([`shape`]).
    applied: Option<(String, bool, i64)>,
    heard: Option<Heard>,
    /// Keeps the player on the shared position.
    follow: Follow,
    /// The speeds the player offers for the loaded item, in percent.
    rates: Vec<u16>,
    /// Where [`Together::mono`] counts from.
    born: Instant,
    /// The item whose end this device told.
    ended: Option<String>,
    /// The player's error code for the current item, which doesn't play here.
    error: Option<String>,
    /// Linux: the person closed the player window; it opens again on Show.
    dismissed: bool,
    /// Linux: the player couldn't start at all.
    unavailable: Option<String>,
    /// The player's volume, 0 to 100, for this device only.
    volume: u8,
    /// Muted, for this device only; unmuting goes back to `volume`.
    muted: bool,
    /// Filling the voice screen in place of the chat.
    full: bool,
    /// While full: Escape leaves it, when the key reaches the app (not
    /// while the player's web view has the keyboard).
    full_layer: Option<Layer>,
    /// The window went full screen for this, so leaving undoes it.
    full_made: bool,
    /// "Stop for everyone?" is open.
    stopping: bool,
    /// Where the ⋯ button was last laid out, for its menu.
    more_at: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Where the tile's player area was last laid out, for the web view.
    area: Rc<RefCell<Option<Bounds<Pixels>>>>,
    /// Whether the person opened or closed the queue while watching this
    /// session; `None` until they do.
    queue_choice: Option<bool>,
    /// The voice channel whose session that choice is for, while watching.
    queue_for: Option<String>,
    queue_focus: FocusHandle,
    queue_scroll: ScrollHandle,
    /// The web view is shown (Windows).
    shown: bool,
    window: Option<AnyWindowHandle>,
    refusal_seen: super::seen::Seen,
    /// The last "X is in control" told, so it isn't repeated at once.
    told_control: Instant,
    _events: Option<Task<()>>,
    _watch: Option<Task<()>>,
    _observe: Subscription,
}

impl Together {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |this: &mut Self, _, cx| {
            this.follow(cx);
            cx.notify();
        });
        Self {
            session,
            player: Rc::new(RefCell::new(None)),
            page_up: false,
            loaded: None,
            applied: None,
            heard: None,
            follow: Follow::new(0),
            rates: Vec::new(),
            born: Instant::now(),
            ended: None,
            error: None,
            dismissed: false,
            unavailable: None,
            volume: 100,
            muted: false,
            full: false,
            full_layer: None,
            full_made: false,
            stopping: false,
            more_at: Rc::new(Cell::new(None)),
            area: Rc::new(RefCell::new(None)),
            queue_choice: None,
            queue_for: None,
            queue_focus: cx.focus_handle().tab_stop(true),
            queue_scroll: ScrollHandle::new(),
            shown: false,
            window: None,
            refusal_seen: Default::default(),
            told_control: Instant::now() - Duration::from_secs(60),
            _events: None,
            _watch: None,
            _observe: observe,
        }
    }

    /// Fills the voice screen, in place of the chat.
    pub fn full(&self) -> bool {
        self.full
    }

    /// Ms since this view was made, for [`Follow`]: never goes back.
    fn mono(&self) -> i64 {
        self.born.elapsed().as_millis() as i64
    }

    fn view<'a>(&self, cx: &'a App) -> Option<&'a View> {
        self.session.read(cx).connected_view()
    }

    /// Joins the session in this device's voice channel, as its card in
    /// the chat and its icon in the channel list do; a player closed or
    /// failed before opens again. Nothing happens while already watching
    /// (`Panes::open` makes it the large one).
    pub fn join(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.view(cx) else {
            return;
        };
        let me = view.board.standing.me;
        let Some(session) = view.voice.watch.session.as_ref() else {
            return;
        };
        if session.watching(me) {
            return;
        }
        self.dismissed = false;
        self.unavailable = None;
        self.ask(Op::Join, cx);
    }

    fn ask(&self, op: Op, cx: &App) {
        self.session.read(cx).send(Command::Together(op));
    }

    /// The session's current item while this device watches it.
    fn watched(&self, cx: &App) -> Option<(WatchItem, bool, u64, i64)> {
        let view = self.view(cx)?;
        let me = view.board.standing.me;
        let session = view.voice.watch.session.as_ref()?;
        if !session.watching(me) {
            return None;
        }
        let item = session.current.clone()?;
        Some((item, session.playing, session.position_ms, session.at_ms))
    }

    /// Puts the session to the player: the item, then playing or paused
    /// at the shared position. Starts or ends the player as needed.
    fn follow(&mut self, cx: &mut Context<Self>) {
        self.refusals(cx);
        self.keep_choice(cx);
        let Some((item, playing, position, at)) = self.watched(cx) else {
            self.end_player();
            return;
        };
        if self.player.borrow().is_none() {
            // Windows lays the player over the window, once it has drawn.
            if self.dismissed
                || self.unavailable.is_some()
                || (cfg!(windows) && self.window.is_none())
            {
                return;
            }
            self.start_player(&item, cx);
            return;
        }
        if !self.page_up {
            return;
        }
        let Some(now) = self
            .view(cx)
            .and_then(|v| v.voice.watch.position_now(now_ms()))
        else {
            return;
        };
        let shape = shape(&item.id, playing, position, at);
        if self.loaded.as_deref() != Some(&item.id) {
            self.run(Play::Load(Load {
                provider: item.provider.clone(),
                media_id: item.media_id.clone(),
                url: item.url.clone(),
                start_ms: now,
                playing,
            }));
            self.run(Play::Volume(self.heard_volume()));
            self.loaded = Some(item.id.clone());
            self.error = None;
            self.heard = None;
            self.rates.clear();
            self.applied = Some(shape);
            // A new item plays at normal speed.
            self.follow.changed(self.mono());
            return;
        }
        if self.applied.as_ref() != Some(&shape) {
            if self.follow.changed(self.mono()) {
                self.run(Play::Rate(100));
            }
            self.run(if playing {
                Play::Play(now)
            } else {
                Play::Pause(now)
            });
            self.applied = Some(shape);
        }
    }

    fn run(&self, command: Play) {
        if let Some(player) = self.player.borrow_mut().as_mut() {
            player.run(command);
        }
    }

    fn start_player(&mut self, item: &WatchItem, cx: &mut Context<Self>) {
        let (send, mut receive) = futures_channel::mpsc::unbounded::<Event>();
        let started = if cx.has_global::<NoPlayer>() {
            Ok(Player::Recorded(Vec::new()))
        } else {
            self.open_player(item, send, cx)
        };
        match started {
            Ok(player) => {
                *self.player.borrow_mut() = Some(player);
                self.page_up = false;
                self.loaded = None;
                self.applied = None;
                self.follow = Follow::new(self.mono());
                self.rates.clear();
                self._events = Some(cx.spawn(async move |this, cx| {
                    use futures_util::StreamExt;
                    while let Some(event) = receive.next().await {
                        if this.update(cx, |t, cx| t.heard(event, cx)).is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(why) => {
                self.unavailable = Some(why);
                cx.notify();
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn open_player(
        &mut self,
        item: &WatchItem,
        send: futures_channel::mpsc::UnboundedSender<Event>,
        cx: &mut Context<Self>,
    ) -> Result<Player, String> {
        let title = format!("{} · Watch together", item.title);
        // Opened beside the app the person is using, KWin would put it
        // behind the app without a token.
        let token = self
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
    fn open_player(
        &mut self,
        _: &WatchItem,
        send: futures_channel::mpsc::UnboundedSender<Event>,
        cx: &mut Context<Self>,
    ) -> Result<Player, String> {
        let window = self.window.ok_or("The window isn't ready.")?;
        let area = self.area.borrow().map(rect).unwrap_or((0., 0., 1., 1.));
        let embedded = cx
            .update_window(window, |_, window, _| {
                invid_watch::windows::Embedded::new(window, area, move |event| {
                    let _ = send.unbounded_send(event);
                })
            })
            .map_err(|_| "The window isn't ready.".to_string())?
            .map_err(|_| model::NEEDS_WEBVIEW2.to_string())?;
        embedded.set_visible(false);
        self.shown = false;
        self.watch_visibility(cx);
        Ok(Player::Embedded(embedded))
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn open_player(
        &mut self,
        _: &WatchItem,
        _: futures_channel::mpsc::UnboundedSender<Event>,
        _: &mut Context<Self>,
    ) -> Result<Player, String> {
        Err("Watch together doesn't play on this system yet.".into())
    }

    /// Windows: shows the web view only while the tile is on screen and
    /// nothing is open above it.
    #[cfg(windows)]
    fn watch_visibility(&mut self, cx: &mut Context<Self>) {
        self._watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let alive = this.update(cx, |t, cx| t.place(cx));
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    #[cfg(windows)]
    fn place(&mut self, cx: &mut Context<Self>) {
        let Some(window) = self.window else { return };
        // Its own full screen's layer doesn't cover it; a menu or dialog
        // opened over full screen does.
        let own = self.full_layer.as_ref();
        let covered = cx
            .update_window(window, |_, window, cx| {
                crate::ui::layers::others_open(window, cx, own) || context_menu::is_open(window, cx)
            })
            .unwrap_or(true);
        let area = *self.area.borrow();
        let show = !covered && area.is_some() && voice_shown(cx) && self.watched(cx).is_some();
        let player = self.player.borrow();
        let Some(Player::Embedded(view)) = player.as_ref() else {
            return;
        };
        if let Some(area) = area {
            view.set_bounds(rect(area));
        }
        if show != self.shown {
            view.set_visible(show);
            self.shown = show;
        }
    }

    fn end_player(&mut self) {
        if self.player.borrow_mut().take().is_some() {
            self._events = None;
            self._watch = None;
        }
        self.page_up = false;
        self.loaded = None;
        self.applied = None;
        self.heard = None;
        self.error = None;
        self.shown = false;
        self.dismissed = false;
    }

    /// What the player said.
    fn heard(&mut self, event: Event, cx: &mut Context<Self>) {
        let controller = self.controller(cx);
        match event {
            Event::Loaded => {
                self.page_up = true;
                self.loaded = None;
                self.follow(cx);
            }
            // Everything it plays can be steered and tells where it is.
            Event::Ready | Event::Can(_) | Event::State { .. } => {}
            Event::Time {
                ms,
                playing,
                buffering,
                duration,
            } => {
                self.heard = Some(Heard { duration });
                self.fix_drift(
                    Report {
                        ms,
                        playing,
                        buffering,
                    },
                    cx,
                );
                cx.notify();
            }
            Event::Rates(rates) => self.rates = rates,
            Event::Ended => {
                if let Some((item, ..)) = self.watched(cx)
                    && self.ended.as_deref() != Some(&item.id)
                {
                    self.ended = Some(item.id.clone());
                    self.ask(Op::Ended(item.id), cx);
                }
            }
            Event::Error(code) => {
                self.error = Some(code);
                cx.notify();
            }
            Event::UserPlay(ms) | Event::UserPause(ms) | Event::UserSeek(ms) if controller => {
                self.ask(
                    match event {
                        Event::UserPlay(_) => Op::Play(ms),
                        Event::UserPause(_) => Op::Pause(ms),
                        _ => Op::Seek(ms),
                    },
                    cx,
                );
            }
            Event::UserPlay(_) | Event::UserPause(_) | Event::UserSeek(_) => {
                // Not theirs to change: back to the session.
                self.applied = None;
                self.follow(cx);
                self.tell_control(cx);
            }
            Event::Closed(why) => {
                self.player.borrow_mut().take();
                self._events = None;
                self.page_up = false;
                self.loaded = None;
                // A new player may play it.
                self.error = None;
                match why {
                    Some(why) => self.unavailable = Some(couldnt_start(&why)),
                    None => self.dismissed = true,
                }
                cx.notify();
            }
        }
    }

    /// Brings the player back to the shared position when it has wandered
    /// from it: faster or slower for a small drift, a jump for a large one.
    /// The person in control's player only jumps, as before.
    fn fix_drift(&mut self, report: Report, cx: &mut Context<Self>) {
        let Some((_, shared_playing, ..)) = self.watched(cx) else {
            return;
        };
        let Some(expected) = self
            .view(cx)
            .and_then(|v| v.voice.watch.position_now(now_ms()))
        else {
            return;
        };
        let controller = self.controller(cx);
        let now = self.mono();
        match (self.follow).heard(
            now,
            report,
            shared_playing,
            expected,
            &self.rates,
            controller,
        ) {
            Action::None => {}
            Action::Rate(rate) => self.run(Play::Rate(rate)),
            Action::Seek(to) => self.run(Play::Seek(to)),
            Action::Reapply => {
                self.applied = None;
                self.follow(cx);
            }
        }
    }

    fn controller(&self, cx: &App) -> bool {
        self.view(cx)
            .is_some_and(|v| v.voice.watch.controller(v.board.standing.me))
    }

    fn controller_name(&self, cx: &App) -> Option<String> {
        let view = self.view(cx)?;
        let id = view.voice.watch.session.as_ref()?.controller_id;
        Some(stage::name_of(view, id))
    }

    fn tell_control(&mut self, cx: &mut Context<Self>) {
        if self.told_control.elapsed() < Duration::from_secs(5) {
            return;
        }
        self.told_control = Instant::now();
        if let Some(name) = self.controller_name(cx) {
            toast::show(
                Toast::info(
                    "Watch together",
                    format!("{name} is in control. Only they can play, pause or seek."),
                ),
                cx,
            );
        }
    }

    /// The server's refusals, as toasts.
    fn refusals(&mut self, cx: &mut Context<Self>) {
        let Some((connection, refusal)) = self
            .view(cx)
            .and_then(|v| Some((v.voice.connection, v.voice.watch.refusal.clone()?)))
        else {
            return;
        };
        if !self.refusal_seen.take(connection, refusal.serial) {
            return;
        }
        toast::show(Toast::danger("Watch together", refusal.words), cx);
    }

    /// What the player is told to play at: nothing while muted.
    fn heard_volume(&self) -> u8 {
        if self.muted { 0 } else { self.volume }
    }

    /// The slider: a level unmutes.
    fn set_volume(&mut self, volume: u8, cx: &mut Context<Self>) {
        self.volume = volume;
        self.muted = false;
        self.run(Play::Volume(volume));
        cx.notify();
    }

    /// The volume icon: mutes, or goes back to the level before.
    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        self.run(Play::Volume(self.heard_volume()));
        cx.notify();
    }

    fn toggle_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.full {
            self.leave_full(window, cx);
        } else {
            self.enter_full(window, cx);
        }
    }

    /// Fills the window with the pane (Windows: the web view follows).
    fn enter_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.full {
            return;
        }
        let this = cx.entity().downgrade();
        self.full_layer = Some(Layer::open(
            Z::Viewer,
            None,
            window,
            cx,
            move |window, cx| {
                let _ = this.update(cx, |t, cx| t.leave_full(window, cx));
            },
        ));
        self.full = true;
        self.full_made = !window.is_fullscreen();
        if self.full_made {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    /// Back above the chat, and the window as it was before.
    pub fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.full {
            return;
        }
        self.full = false;
        if let Some(layer) = self.full_layer.take() {
            layer.close(window, cx);
        }
        if self.full_made && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.full_made = false;
        cx.notify();
    }

    /// Leave: stops watching here; the others carry on.
    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave_full(window, cx);
        self.ask(Op::Leave, cx);
    }

    /// "Stop for everyone" confirmed: what `Session::stop` gives for this
    /// server.
    fn stop_for_everyone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stopping = false;
        self.leave_full(window, cx);
        let ops = self
            .view(cx)
            .and_then(|v| {
                let ends = v.community.server.has(invid_core::watch::STOP);
                Some(v.voice.watch.session.as_ref()?.stop(ends))
            })
            .unwrap_or_default();
        for op in ops {
            self.ask(op, cx);
        }
        cx.notify();
    }

    /// Show player, or Try again after the player couldn't start. `token`
    /// lets the player's window come forward on Wayland ([`raise_token`]).
    fn show_player(&mut self, token: Option<String>, cx: &mut Context<Self>) {
        self.dismissed = false;
        self.unavailable = None;
        if self.player.borrow().is_some() {
            self.run(Play::Show(token));
        } else {
            self.follow(cx);
        }
        cx.notify();
    }

    /// Why there is no video to show, if there is none.
    fn cant_play(&self, view: &View) -> Option<model::CantPlay> {
        let session = view.voice.watch.session.as_ref()?;
        let theirs = (session.controller_id != view.board.standing.me)
            .then(|| stage::name_of(view, session.controller_id));
        model::together_cant_play(model::TogetherNow {
            item: session.current.is_some(),
            controller: theirs.as_deref(),
            unavailable: self.unavailable.as_deref(),
            error: self.error.as_deref(),
        })
    }

    /// The button under why it can't play.
    fn remedy(&self, remedy: Remedy, cx: &mut Context<Self>) -> AnyElement {
        match remedy {
            Remedy::Skip => pane::remedy_button(
                "watch-notice-skip",
                remedy,
                "Skip to the next in the queue",
                cx.listener(|this, _, _, cx| this.ask(Op::Skip, cx)),
            ),
            Remedy::AddLink => pane::remedy_button(
                "watch-add-link",
                remedy,
                "Add a link with /watch",
                cx.listener(|this, _, window, cx| {
                    // The message box isn't drawn in full screen.
                    this.leave_full(window, cx);
                    cx.emit(AddLink);
                }),
            ),
            Remedy::TryAgain => pane::remedy_button(
                "watch-retry",
                remedy,
                "Try again to start the player",
                cx.listener(|this, _, window, cx| this.show_player(raise_token(window), cx)),
            ),
        }
    }

    /// Forgets the choice about the queue once this device has left the
    /// session it was for: Leave, its end, or another voice channel. Not
    /// while the server can't be reached, which says nothing of either.
    fn keep_choice(&mut self, cx: &App) {
        let Some(view) = self.view(cx) else {
            return;
        };
        let me = view.board.standing.me;
        let watching = (view.voice.watch.session.as_ref()).is_some_and(|s| s.watching(me));
        let channel = view.voice.channel.clone().filter(|_| watching);
        if self.queue_for != channel {
            self.queue_for = channel;
            self.queue_choice = None;
        }
    }

    /// How the queue shows now in a pane `width` wide inside, in 100%
    /// pixels.
    pub fn queue_panel(&self, width: f32, cx: &App) -> ColumnPart {
        let queued = self
            .view(cx)
            .and_then(|v| v.voice.watch.session.as_ref())
            .map_or(0, |s| s.queue.len());
        model::queue_panel(width, self.queue_choice, queued)
    }

    /// The player has a window of its own, so its pane holds only the box
    /// that says so.
    pub fn in_own_window(&self, cx: &App) -> bool {
        !embedded()
            && (self.view(cx))
                .is_some_and(|v| v.voice.watch.session.is_some() && self.cant_play(v).is_none())
    }

    /// Opens or closes the queue, for as long as this session is watched.
    fn choose_queue(&mut self, open: bool, cx: &mut Context<Self>) {
        self.keep_choice(cx);
        self.queue_choice = Some(open);
        cx.notify();
    }

    /// Show queue, after "ana added …" in the chat. Nothing happens when
    /// it already shows.
    pub fn show_queue(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.queue_panel(width, cx) == ColumnPart::Closed {
            self.choose_queue(true, cx);
        }
    }

    /// The person's choice about the queue, for previews.
    #[cfg(any(test, feature = "preview"))]
    pub fn choose_queue_for_preview(&mut self, open: bool, cx: &mut Context<Self>) {
        self.choose_queue(open, cx);
    }

    /// The ⋯ menu: for the person in control, hand control to each other
    /// viewer, then Stop for everyone; for someone who may take control,
    /// Take control.
    fn menu_items(&self, cx: &mut Context<Self>) -> Vec<Item> {
        let Some(view) = self.view(cx) else {
            return Vec::new();
        };
        let me = view.board.standing.me;
        let Some(session) = view.voice.watch.session.as_ref() else {
            return Vec::new();
        };
        let this = cx.entity().downgrade();
        if session.controller_id != me {
            if !view.voice.watch.can_take {
                return Vec::new();
            }
            return vec![
                Item::action("Take control", move |_, cx| {
                    let _ = this.update(cx, |t, cx| t.ask(Op::Take, cx));
                })
                .icon("swap_horiz"),
            ];
        }
        let mut items: Vec<Item> = (session.viewers.iter())
            .filter(|u| **u != me)
            .map(|u| {
                let (user, this) = (*u, this.clone());
                Item::action(
                    format!("Hand control to {}", stage::name_of(view, user)),
                    move |_, cx| {
                        let _ = this.update(cx, |t, cx| t.ask(Op::HandOver(user), cx));
                    },
                )
                .icon("swap_horiz")
            })
            .collect();
        if !items.is_empty() {
            items.push(Item::Separator);
        }
        items.push(
            Item::action("Stop for everyone", move |_, cx| {
                let _ = this.update(cx, |t, cx| {
                    t.stopping = true;
                    cx.notify();
                });
            })
            .icon("stop")
            .danger(true),
        );
        items
    }

    /// Opens the ⋯ menu under its button.
    pub fn open_menu(&mut self, keyboard: bool, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.menu_items(cx);
        if items.is_empty() {
            return;
        }
        match self.more_at.get() {
            Some(under) => context_menu::open_under(under, items, keyboard, window, cx),
            None => context_menu::open(window.mouse_position(), items, window, cx),
        }
    }

    /// The question before Stop for everyone, for previews.
    #[cfg(any(test, feature = "preview"))]
    pub fn ask_to_stop(&mut self, cx: &mut Context<Self>) {
        self.stopping = true;
        cx.notify();
    }

    /// As if the player couldn't start (`unavailable`, in words) or had
    /// told `error`, for previews.
    #[cfg(any(test, feature = "preview"))]
    pub fn cant_play_for_preview(
        &mut self,
        unavailable: Option<&str>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        self.unavailable = unavailable.map(Into::into);
        self.error = error.map(Into::into);
        cx.notify();
    }

    /// As if the player had said how long the item is, for previews.
    #[cfg(any(test, feature = "preview"))]
    pub fn heard_for_preview(&mut self, duration: u64, cx: &mut Context<Self>) {
        self.heard = Some(Heard { duration });
        cx.notify();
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
fn raise_token(window: &Window) -> Option<String> {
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

/// Why the player couldn't start, as it said; WebKitGTK only when that is
/// what was missing.
fn couldnt_start(why: &str) -> String {
    #[cfg(target_os = "linux")]
    if why == invid_watch::linux::NEEDS_WEBKIT {
        return format!("The Watch together player couldn't start. {why}");
    }
    format!("The Watch together player couldn't start: {why}")
}

/// "1:05" or "1:02:03".
pub fn clock(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

impl Together {
    /// Readies the player's place for a frame, before anything is drawn:
    /// none, until its box is laid out. Unless this is the `large` one, its
    /// question goes.
    pub fn prepare(&mut self, large: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Windows can open the player only once the window is known: follow
        // the session then, as a quiet channel may not change again.
        if self.window.replace(window.window_handle()).is_none() {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = this.update(cx, |t, cx| {
                    t.follow(cx);
                    cx.notify();
                });
            });
        }
        *self.area.borrow_mut() = None;
        if !large || !self.controller(cx) {
            self.stopping = false;
        }
    }

    /// Watch together as the large one: its pane, `width` wide inside, in
    /// 100% pixels, with `others` and the queue in its side column.
    pub fn pane(
        &mut self,
        view: &View,
        mut others: Others,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Pane> {
        let watch = &view.voice.watch;
        let me = view.board.standing.me;
        let session = watch.session.clone()?;
        let controller = session.controller_id == me;
        let controller_name = stage::name_of(view, session.controller_id);
        let current = session.current.clone();
        let title: SharedString = current
            .as_ref()
            .map_or("Nothing playing".into(), |i| i.title.clone().into());
        let provider = current
            .as_ref()
            .and_then(|i| i.provider())
            .map(Provider::label)
            .unwrap_or("");
        let in_control = if controller {
            "You're in control".to_string()
        } else {
            format!("{controller_name} is in control")
        };
        let subtitle = if provider.is_empty() {
            format!("Watch together · {in_control}")
        } else {
            format!("Watch together · {provider} · {in_control}")
        };
        let queue = if others.covered {
            ColumnPart::Empty
        } else {
            self.queue_panel(width, cx)
        };
        let mut video = self.player_area(view, false, cx);
        let buttons = [others.button.take(), others.chat.take()];
        let queue_side = queue.open().then(|| {
            let place = match (&video, queue) {
                // The player is in its own window: there is room under the
                // box that says so.
                (Video::Note(_), _) => Side::Under,
                (_, ColumnPart::Instead) => Side::Instead,
                _ => Side::Beside,
            };
            (place, self.queue(view, &session, controller, cx))
        });
        let side = others.side(queue_side, &self.queue_scroll);
        if matches!(side, Some((Side::Instead, _))) {
            // Nothing is laid out for the web view to follow, so it hides
            // (`place`); it is kept, and its sound carries on.
            video = Video::Frame(div().into_any_element());
        }
        let controls = self.controls(
            view, &session, controller, queue, buttons, width, window, cx,
        );
        let mut pane = Pane::new(
            "watch-together",
            "Watch together",
            "smart_display",
            title,
            subtitle,
            video,
        )
        .side(side)
        .controls(controls)
        .full(self.full);
        if controller || watch.can_take {
            let this = cx.entity().downgrade();
            pane = pane.action(pane::more_button(
                "watch-more",
                "More Watch together options",
                self.more_at.clone(),
                move |keyboard, window, cx| {
                    let _ = this.update(cx, |t, cx| t.open_menu(keyboard, window, cx));
                },
                cx,
            ));
        }
        Some(
            pane.action(
                div().debug_selector(|| "watch-leave".into()).child(
                    Button::new("watch-leave", "Leave")
                        .small()
                        .title("Stop watching; the others carry on")
                        .on_click(cx.listener(|this, _, window, cx| this.leave(window, cx))),
                ),
            ),
        )
    }

    /// "Stop for everyone?", while it is asked.
    pub fn question(&self, view: &View, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = view.voice.watch.session.as_ref()?;
        let ends = view.community.server.has(invid_core::watch::STOP);
        self.stopping.then(|| {
            ConfirmDialog::new(
                "watch-stop",
                Confirm {
                    title: "Stop for everyone?".into(),
                    body: model::stop_question(session.viewers.len(), session.queue.len(), ends)
                        .into(),
                    label: "Stop for everyone".into(),
                },
                {
                    let this = cx.entity().downgrade();
                    move |_: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |t, cx| {
                            t.stopping = false;
                            cx.notify();
                        });
                    }
                },
                {
                    let this = cx.entity().downgrade();
                    move |window: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |t, cx| t.stop_for_everyone(window, cx));
                    }
                },
            )
            .into_any_element()
        })
    }

    /// Its pane, described while in full screen, over the whole window, as
    /// a full-screen share is; the web view follows the player's place.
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

    /// Watch together as a small tile: the player's box over the bar. The
    /// web view follows its box there. Where the player has a window of
    /// its own, the tile is the bar alone, with Show player, unless it can't
    /// play: the box over the bar then says why.
    pub fn small_tile(
        &mut self,
        view: &View,
        swap: Swap,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let current = view.voice.watch.session.as_ref()?.current.clone();
        let tip = current.as_ref().map(|item| item.title.clone().into());
        // Why it can't play needs the box, wherever the player is.
        let (video, extra) = if embedded() || self.cant_play(view).is_some() {
            let (Video::Frame(player) | Video::Note(player)) = self.player_area(view, true, cx);
            (Some((SMALL_PLAYER, player)), None)
        } else {
            let show = IconButton::new("tile-show-player", "open_in_new", "Show player")
                .icon_size(theme::sp(18.))
                .on_click(
                    cx.listener(|this, _, window, cx| this.show_player(raise_token(window), cx)),
                );
            let show = div()
                .debug_selector(|| "tile-show-player".into())
                .child(show)
                .into_any_element();
            (None, Some(show))
        };
        let tile = SmallTile {
            key: "watch".into(),
            icon: "smart_display",
            name: "Watch together".into(),
            tip,
            video,
            extra,
            muted: self.muted,
            swap,
            on_mute: Box::new(cx.listener(|this, _, _, cx| this.toggle_mute(cx))),
            leave: "Leave Watch together".into(),
            on_leave: Box::new(cx.listener(|this, _, window, cx| this.leave(window, cx))),
        };
        Some(tile.build())
    }

    /// What the pane shows in the video's place: the web view's place on
    /// Windows, a box with Show player on Linux, or why it can't play. In
    /// the small tile the column may scroll the box partly out of sight;
    /// the web view isn't clipped to the column, so it hides until all of
    /// its box shows.
    fn player_area(&mut self, view: &View, small: bool, cx: &mut Context<Self>) -> Video {
        if let Some(state) = self.cant_play(view) {
            // Nothing is laid out for the web view to follow, so it hides
            // (`place`): it would cover the words.
            let button = state.remedy.map(|r| self.remedy(r, cx));
            return Video::Frame(pane::notice(&state, small, button));
        }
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
        let show = Button::new("watch-show", "Show player")
            .small()
            .on_click(cx.listener(|this, _, window, cx| this.show_player(raise_token(window), cx)));
        Video::Note(pane::own_window(
            "open_in_new",
            text,
            [show.into_any_element()],
        ))
    }

    /// The controls row: pause or play and skip for the person in
    /// control, the position (only they can move it), the time, the
    /// volume, the queue while something waits in it, `buttons` (the
    /// others', the chat's), and full screen on Windows. In a row `width`
    /// wide without room for them, the time and the volume's slider go.
    #[allow(clippy::too_many_arguments)]
    fn controls(
        &mut self,
        view: &View,
        session: &invid_core::watch::Session,
        controller: bool,
        queue: ColumnPart,
        buttons: [Option<AnyElement>; 2],
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let watch = &view.voice.watch;
        let position = watch.position_now(now_ms()).unwrap_or(0);
        let duration = self.heard.map_or(0, |h| h.duration);
        let playing = session.playing;
        let has_item = session.current.is_some();
        let mut controls = Vec::new();
        if controller {
            controls.push(
                IconButton::new(
                    "watch-play",
                    if playing { "pause" } else { "play_arrow" },
                    if playing { "Pause" } else { "Play" },
                )
                .disabled(!has_item)
                .title(if playing {
                    "Pause for everyone"
                } else {
                    "Play for everyone"
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let at = this
                        .view(cx)
                        .and_then(|v| v.voice.watch.position_now(now_ms()))
                        .unwrap_or(0);
                    this.ask(if playing { Op::Pause(at) } else { Op::Play(at) }, cx);
                }))
                .into_any_element(),
            );
            controls.push(
                IconButton::new("watch-skip", "skip_next", "Skip")
                    .disabled(!has_item)
                    .title("Skip to the next in the queue")
                    .on_click(cx.listener(|this, _, _, cx| this.ask(Op::Skip, cx)))
                    .into_any_element(),
            );
        }
        // Live streams and items still loading have no length to seek in.
        let (at, end) = if duration == 0 {
            (0., 1.)
        } else {
            (
                position.min(duration) as f32 / 1000.,
                duration as f32 / 1000.,
            )
        };
        let seek = Slider::new("watch-seek", at, 0., end)
            .label(if controller {
                "Position".to_string()
            } else {
                format!(
                    "Position. {} is in control",
                    stage::name_of(view, session.controller_id)
                )
            })
            .disabled(!controller || duration == 0)
            .on_change({
                let this = cx.entity().downgrade();
                move |seconds, _, cx| {
                    let _ = this.update(cx, |t, cx| t.ask(Op::Seek((seconds * 1000.) as u64), cx));
                }
            });
        controls.push(
            div()
                .flex_1()
                .min_w(theme::sp(if width < model::SLIDER_FROM {
                    20.
                } else {
                    40.
                }))
                .child(seek)
                .into_any_element(),
        );
        let times = format!(
            "{} / {}",
            clock(position),
            if duration == 0 {
                "–".into()
            } else {
                clock(duration)
            }
        );
        if width >= model::TIME_FROM {
            controls.push(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(times)
                    .into_any_element(),
            );
        }
        let (toggled, changed) = (cx.entity().downgrade(), cx.entity().downgrade());
        controls.push(
            pane::Volume::new("watch-volume", self.muted, self.volume as f32, 100.)
                .slider(width >= model::SLIDER_FROM)
                .labels(
                    "Mute Watch together, for you",
                    "Unmute Watch together",
                    "Volume, for you",
                )
                .on_toggle(move |_, cx| {
                    let _ = toggled.update(cx, |t, cx| t.toggle_mute(cx));
                })
                .on_change(move |value, _, cx| {
                    let _ = changed.update(cx, |t, cx| t.set_volume(value.round() as u8, cx));
                })
                .into_any_element(),
        );
        if queue != ColumnPart::Empty {
            let open = queue.open();
            let label = if open {
                "Hide the queue"
            } else {
                "Show the queue"
            };
            controls.push(pane::count_button(
                "watch-queue-button",
                "playlist_play",
                session.queue.len(),
                label,
                format!("{label}, {} up next", session.queue.len()),
                open,
                &self.queue_focus,
                cx.listener(move |this, _, _, cx| this.choose_queue(!open, cx)),
                window,
            ));
        }
        controls.extend(buttons.into_iter().flatten());
        if embedded() {
            controls.push(
                div()
                    .flex_none()
                    .debug_selector(|| "watch-full".into())
                    .child(
                        IconButton::new(
                            "watch-full",
                            if self.full {
                                "fullscreen_exit"
                            } else {
                                "fullscreen"
                            },
                            if self.full {
                                "Exit full screen"
                            } else {
                                "Full screen"
                            },
                        )
                        .title(if self.full {
                            "Exit full screen (Esc)"
                        } else {
                            "Full screen"
                        })
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_full(window, cx))),
                    )
                    .into_any_element(),
            );
        }
        controls
    }

    /// The queue's panel, for the pane's side column: how many wait, a
    /// close button, and the items in a list that scrolls. Only the person
    /// in control can move or remove them.
    fn queue(
        &self,
        view: &View,
        session: &invid_core::watch::Session,
        controller: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let queued = session.queue.len();
        // Two figures need more room; every title starts at the same place.
        let number = theme::sp(if queued > 9 { 16. } else { 12. });
        let rows =
            session.queue.iter().enumerate().map(|(index, item)| {
                let (remove_id, up_id) = (item.id.clone(), item.id.clone());
                let title = SharedString::from(item.title.clone());
                let by = format!("Added by {}", stage::name_of(view, item.added_by));
                div()
                    .id(("watch-queue-row", index))
                    .debug_selector(move || format!("watch-queue-row-{index}"))
                    .role(gpui::Role::ListItem)
                    .aria_label(SharedString::from(format!("{}. {title}. {by}", index + 1)))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(theme::sp(8.))
                    .py(theme::sp(6.))
                    .pl(theme::sp(12.))
                    .pr(theme::sp(6.))
                    .line_height(relative(1.5))
                    .child(
                        div()
                            .flex_none()
                            .w(number)
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child((index + 1).to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme::TEXT_CONTROL)
                                    .text_color(theme::TEXT)
                                    .child(title.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(by),
                            ),
                    )
                    .when(controller, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .when(index > 0, |d| {
                                    d.child(
                                        div()
                                            .debug_selector(move || format!("watch-up-{index}"))
                                            .child(
                                                IconButton::new(
                                                    ("watch-up", index),
                                                    "arrow_upward",
                                                    format!("Move {title} up"),
                                                )
                                                .icon_size(theme::sp(18.))
                                                .title("Move up")
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.ask(Op::Move(up_id.clone(), index - 1), cx)
                                                })),
                                            ),
                                    )
                                })
                                .child(
                                    div()
                                        .debug_selector(move || format!("watch-remove-{index}"))
                                        .child(
                                            IconButton::new(
                                                ("watch-remove", index),
                                                "close",
                                                format!("Remove {title} from the queue"),
                                            )
                                            .icon_size(theme::sp(18.))
                                            .title("Remove from the queue")
                                            .on_click(
                                                cx.listener(move |this, _, _, cx| {
                                                    this.ask(Op::Remove(remove_id.clone()), cx)
                                                }),
                                            ),
                                        ),
                                ),
                        )
                    })
            });
        let rows: Vec<_> = rows.collect();
        div()
            .id("watch-queue")
            .debug_selector(|| "watch-queue".into())
            .role(gpui::Role::Group)
            .aria_label("Up next")
            .flex()
            .flex_col()
            .flex_grow_1()
            .min_h_0()
            .rounded(theme::RADIUS_PANEL)
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .bg(theme::SURFACE)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(theme::sp(40.))
                    .pl(theme::sp(12.))
                    .pr(theme::sp(6.))
                    .border_b_1()
                    .border_color(theme::BORDER)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::TEXT_CONTROL)
                            .line_height(relative(1.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT)
                            .child(format!("Up next · {queued}")),
                    )
                    .child(
                        div().debug_selector(|| "watch-queue-close".into()).child(
                            IconButton::new("watch-queue-close", "close", "Close the queue")
                                .icon_size(theme::sp(18.))
                                .on_click(cx.listener(|this, e, window, cx| {
                                    if matches!(e, ClickEvent::Keyboard(_)) {
                                        // This button goes: the keyboard
                                        // stays at the one that reopens it.
                                        window.focus(&this.queue_focus, cx);
                                    }
                                    this.choose_queue(false, cx);
                                })),
                        ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .child(
                        div()
                            .id("watch-queue-list")
                            .role(gpui::Role::List)
                            .aria_label("Up next")
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .py(theme::sp(4.))
                            .overflow_y_scroll()
                            .track_scroll(&self.queue_scroll)
                            .children(rows),
                    )
                    .child(Scrollbar::new("watch-queue-scrollbar", &self.queue_scroll)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::panes::Panes;
    use super::*;
    use gpui::Render;

    thread_local! {
        /// Lays the pane out as on Windows, for this test's thread.
        pub static EMBEDDED: Cell<bool> = const { Cell::new(false) };
    }

    #[test]
    fn clocks_read_like_players() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(65_400), "1:05");
        assert_eq!(clock(3_723_000), "1:02:03");
    }

    #[test]
    fn a_player_that_couldnt_start_says_why() {
        assert_eq!(
            couldnt_start("Address already in use (os error 98)"),
            "The Watch together player couldn't start: Address already in use (os error 98)"
        );
        #[cfg(target_os = "linux")]
        assert_eq!(
            couldnt_start(invid_watch::linux::NEEDS_WEBKIT),
            "The Watch together player couldn't start. It needs WebKitGTK 4.1 (libwebkit2gtk-4.1)."
        );
    }

    #[gpui::test]
    fn trying_again_clears_a_failed_start(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| cx.set_global(NoPlayer));
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let together = cx.new(|cx| Together::new(session, cx));
        together.update(cx, |t, cx| {
            t.heard(Event::Closed(Some("no window".into())), cx);
            assert_eq!(
                t.unavailable.as_deref(),
                Some("The Watch together player couldn't start: no window")
            );
            assert!(!t.dismissed);
            t.show_player(None, cx);
            assert!(t.unavailable.is_none());
            // Closed with no reason: the person closed the window.
            t.heard(Event::Closed(None), cx);
            assert!(t.dismissed && t.unavailable.is_none());
        });
    }

    #[test]
    fn a_sync_along_the_same_line_is_the_same_state() {
        // Playing from 60 s at 10 s on the server's clock, then the same
        // playback anchored 10 s later (a watch.sync): nothing to apply.
        assert_eq!(
            shape("w1", true, 60_000, 10_000),
            shape("w1", true, 70_000, 20_000)
        );
        assert_ne!(
            shape("w1", true, 60_000, 10_000),
            shape("w1", true, 72_000, 20_000)
        );
        // Paused, only the position held counts.
        assert_ne!(
            shape("w1", false, 60_000, 10_000),
            shape("w1", false, 61_000, 10_000)
        );
        assert_eq!(
            shape("w1", false, 60_000, 10_000),
            shape("w1", false, 60_000, 20_000)
        );
        assert_ne!(shape("w1", true, 0, 0), shape("w2", true, 0, 0));
    }

    /// What is open above the chat, with the window's menus, as the app's
    /// root shows them.
    struct Host(Entity<Panes>);

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.0.clone())
                .children(context_menu::render_host(window, cx))
        }
    }

    fn open<'a>(
        state: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        Entity<Together>,
        Entity<VoiceSession>,
        &'a mut gpui::VisualTestContext,
    ) {
        let (panes, session, cx) = open_panes(state, cx);
        let together = panes.read_with(cx, |p, _| p.together.clone());
        (together, session, cx)
    }

    pub fn open_panes<'a>(
        state: &str,
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        Entity<Panes>,
        Entity<VoiceSession>,
        &'a mut gpui::VisualTestContext,
    ) {
        cx.update(crate::ui::init);
        cx.update(|cx| cx.set_global(NoPlayer));
        let session = cx.update(|cx| super::super::fixtures::session(state, cx));
        let panes = cx.new(|cx| Panes::new(session.clone(), cx));
        let shown = panes.clone();
        let (_, cx) = cx.add_window_view(|_, _| Host(shown));
        frame(cx);
        (panes, session, cx)
    }

    pub fn frame(cx: &mut gpui::VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    pub fn click(at: &'static str, cx: &mut gpui::VisualTestContext) {
        let bounds = cx
            .debug_bounds(at)
            .unwrap_or_else(|| panic!("{at} on screen"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        frame(cx);
    }

    fn menu_open(cx: &mut gpui::VisualTestContext) -> bool {
        cx.update(|window, cx| context_menu::is_open(window, cx))
    }

    pub fn asked(session: &Entity<VoiceSession>, cx: &mut gpui::VisualTestContext) -> Vec<Op> {
        session.read_with(cx, |s, _| s.together.borrow().clone())
    }

    #[gpui::test]
    fn the_more_button_closes_its_menu_when_pressed_again(cx: &mut gpui::TestAppContext) {
        let (_, _, cx) = open("voice-watch", cx);
        click("watch-more", cx);
        assert!(menu_open(cx));
        click("watch-more", cx);
        assert!(!menu_open(cx));
        click("watch-more", cx);
        assert!(menu_open(cx));
    }

    #[gpui::test]
    fn the_person_in_control_hands_it_over_from_the_menu(cx: &mut gpui::TestAppContext) {
        use super::super::fixtures::BEN;
        let (_, session, cx) = open("voice-watch", cx);
        click("watch-more", cx);
        // Hand control to ben, a rule, Stop for everyone.
        cx.simulate_keystrokes("down enter");
        frame(cx);
        assert_eq!(asked(&session, cx), [Op::HandOver(BEN)]);
        assert!(!menu_open(cx));
    }

    #[gpui::test]
    fn someone_who_may_take_control_takes_it_from_the_menu(cx: &mut gpui::TestAppContext) {
        let (_, session, cx) = open("voice-watch-viewer", cx);
        // Ben is in control and ana may not take it: no menu.
        assert!(cx.debug_bounds("watch-more").is_none());
        session.update(cx, |s, cx| {
            let view = s.live.as_mut().unwrap().view.as_mut().unwrap();
            view.voice.watch.can_take = true;
            cx.notify();
        });
        frame(cx);
        click("watch-more", cx);
        cx.simulate_keystrokes("down enter");
        frame(cx);
        assert_eq!(asked(&session, cx), [Op::Take]);
    }

    #[gpui::test]
    fn stop_for_everyone_asks_first_then_ends_it(cx: &mut gpui::TestAppContext) {
        // A server with watch.stop: Op::Stop.
        let (together, session, cx) = open("voice-watch-stop", cx);
        click("watch-more", cx);
        cx.simulate_keystrokes("end enter");
        frame(cx);
        // Asked, nothing sent yet.
        assert!(together.read_with(cx, |t, _| t.stopping));
        assert!(asked(&session, cx).is_empty());
        // What the question's button runs.
        together.update_in(cx, |t, window, cx| t.stop_for_everyone(window, cx));
        frame(cx);
        assert_eq!(asked(&session, cx), [Op::Stop]);
        assert!(together.read_with(cx, |t, _| !t.stopping));
    }

    #[gpui::test]
    fn stop_for_everyone_without_watch_stop_clears_and_leaves(cx: &mut gpui::TestAppContext) {
        let (together, session, cx) = open("voice-watch-queue", cx);
        let expected = session.read_with(cx, |s, _| {
            s.connected_view()
                .unwrap()
                .voice
                .watch
                .session
                .as_ref()
                .unwrap()
                .stop(false)
        });
        assert_eq!(expected.last(), Some(&Op::Leave));
        click("watch-more", cx);
        cx.simulate_keystrokes("end enter");
        frame(cx);
        assert!(together.read_with(cx, |t, _| t.stopping));
        assert!(asked(&session, cx).is_empty());
        // What the question's button runs.
        together.update_in(cx, |t, window, cx| t.stop_for_everyone(window, cx));
        assert_eq!(asked(&session, cx), expected);
    }

    #[gpui::test]
    fn leave_stops_watching_here(cx: &mut gpui::TestAppContext) {
        let (_, session, cx) = open("voice-watch-viewer", cx);
        click("watch-leave", cx);
        assert_eq!(asked(&session, cx), [Op::Leave]);
    }

    #[gpui::test]
    fn unmuting_goes_back_to_the_level_before(cx: &mut gpui::TestAppContext) {
        let (together, _, cx) = open("voice-watch", cx);
        together.update(cx, |t, cx| {
            t.set_volume(40, cx);
            t.toggle_mute(cx);
            assert_eq!(t.heard_volume(), 0);
            assert!(matches!(
                t.player.borrow().as_ref(),
                Some(Player::Recorded(sent)) if sent.last() == Some(&Play::Volume(0))
            ));
            t.toggle_mute(cx);
            assert_eq!(t.heard_volume(), 40);
            assert!(matches!(
                t.player.borrow().as_ref(),
                Some(Player::Recorded(sent)) if sent.last() == Some(&Play::Volume(40))
            ));
            // Moving the slider while muted unmutes, at the new level.
            t.toggle_mute(cx);
            t.set_volume(70, cx);
            assert!(!t.muted);
            assert_eq!(t.heard_volume(), 70);
        });
    }

    #[gpui::test]
    fn escape_leaves_full_screen(cx: &mut gpui::TestAppContext) {
        let (together, _, cx) = open("voice-watch", cx);
        together.update_in(cx, |t, window, cx| t.enter_full(window, cx));
        assert!(together.read_with(cx, |t, _| t.full()));
        // Its own layer doesn't hide the player; a dialog over it would.
        cx.update(|window, cx| {
            let own = together.read(cx).full_layer.as_ref();
            assert!(!crate::ui::layers::others_open(window, cx, own));
        });
        cx.update(|window, cx| assert!(crate::ui::layers::escape(window, cx)));
        frame(cx);
        assert!(together.read_with(cx, |t, _| !t.full() && t.full_layer.is_none()));
    }

    /// Changes the fixture's session, as the server would, and redraws.
    fn change(
        session: &Entity<VoiceSession>,
        cx: &mut gpui::VisualTestContext,
        f: impl FnOnce(&mut invid_core::watch::Session),
    ) {
        session.update(cx, |s, cx| {
            let view = s.live.as_mut().unwrap().view.as_mut().unwrap();
            f(view.voice.watch.session.as_mut().unwrap());
            cx.notify();
        });
        frame(cx);
    }

    /// What the player was told, first to last.
    pub fn told(together: &Entity<Together>, cx: &mut gpui::VisualTestContext) -> Vec<Play> {
        together.read_with(cx, |t, _| match t.player.borrow().as_ref() {
            Some(Player::Recorded(sent)) => sent.clone(),
            _ => panic!("no player"),
        })
    }

    /// As if the player's page came up, so it is given the item.
    pub fn page_up(together: &Entity<Together>, cx: &mut gpui::VisualTestContext) {
        together.update(cx, |t, cx| t.heard(Event::Loaded, cx));
    }

    /// The place laid out for the web view, if any.
    pub fn area(
        together: &Entity<Together>,
        cx: &mut gpui::VisualTestContext,
    ) -> Option<Bounds<Pixels>> {
        together.read_with(cx, |t, _| *t.area.borrow())
    }

    /// The window at a width whose pane is `content` wide inside.
    pub fn widen(content: f32, cx: &mut gpui::VisualTestContext) {
        cx.simulate_resize(gpui::size(px(content + 2. * pane::PADDING), px(800.)));
        frame(cx);
    }

    #[gpui::test]
    fn the_queue_button_opens_and_closes_the_panel(cx: &mut gpui::TestAppContext) {
        EMBEDDED.set(true);
        let (together, _, cx) = open("voice-watch-queue", cx);
        widen(948., cx);
        let panel = cx.debug_bounds("watch-queue").expect("open: it fits");
        let video = together.read_with(cx, |t, _| t.area.borrow().unwrap());
        // Beside the video: 300px, 8px from it, as high.
        assert_eq!(panel.size.width, px(300.));
        assert_eq!(panel.left() - video.right(), px(8.));
        assert_eq!((panel.top(), panel.bottom()), (video.top(), video.bottom()));
        let row = cx.debug_bounds("watch-queue-button").unwrap();
        click("watch-queue-button", cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
        // The video takes the room; nothing under it moves.
        let wide = together.read_with(cx, |t, _| t.area.borrow().unwrap());
        assert_eq!(wide.size.width, px(948.));
        assert_eq!(wide.size.height, video.size.height);
        assert_eq!(
            cx.debug_bounds("watch-queue-button").unwrap().top(),
            row.top()
        );
        click("watch-queue-button", cx);
        assert!(cx.debug_bounds("watch-queue").is_some());
        click("watch-queue-close", cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
    }

    /// Enter, pressed and let go, on what has the keyboard.
    pub fn press_enter(cx: &mut gpui::VisualTestContext) {
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        frame(cx);
    }

    #[gpui::test]
    fn the_queue_opens_from_the_keyboard(cx: &mut gpui::TestAppContext) {
        let (together, _, cx) = open("voice-watch-queue", cx);
        widen(608., cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
        together.update_in(cx, |t, window, cx| window.focus(&t.queue_focus, cx));
        frame(cx);
        press_enter(cx);
        assert!(cx.debug_bounds("watch-queue").is_some());
        // Closed again from there, and the keyboard stays on the button.
        press_enter(cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
        together.update_in(cx, |t, window, _| {
            assert!(t.queue_focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn the_choice_about_the_queue_lasts_until_leave(cx: &mut gpui::TestAppContext) {
        use super::super::fixtures::ANA;
        let (_, session, cx) = open("voice-watch-queue", cx);
        widen(948., cx);
        click("watch-queue-button", cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
        // Paused, seeked, one played: still closed.
        change(&session, cx, |s| {
            s.playing = !s.playing;
            s.position_ms += 5_000;
            s.queue.remove(0);
        });
        assert!(cx.debug_bounds("watch-queue").is_none());
        // Left, then opened again: open where it fits, as at first.
        click("watch-leave", cx);
        assert_eq!(asked(&session, cx), [Op::Leave]);
        change(&session, cx, |s| s.viewers.retain(|u| *u != ANA));
        assert!(cx.debug_bounds("watch-queue-button").is_none());
        change(&session, cx, |s| s.viewers.push(ANA));
        assert!(cx.debug_bounds("watch-queue").is_some());
    }

    #[gpui::test]
    fn an_empty_queue_has_no_button_and_closes(cx: &mut gpui::TestAppContext) {
        let (_, session, cx) = open("voice-watch-queue", cx);
        widen(948., cx);
        assert!(cx.debug_bounds("watch-queue").is_some());
        change(&session, cx, |s| s.queue.clear());
        assert!(cx.debug_bounds("watch-queue").is_none());
        assert!(cx.debug_bounds("watch-queue-button").is_none());
    }

    #[gpui::test]
    fn the_person_in_control_moves_and_removes_from_the_queue(cx: &mut gpui::TestAppContext) {
        let (_, session, cx) = open("voice-watch-queue", cx);
        widen(948., cx);
        // The first has nowhere to go up to.
        assert!(cx.debug_bounds("watch-up-0").is_none());
        click("watch-up-1", cx);
        click("watch-remove-0", cx);
        assert_eq!(
            asked(&session, cx),
            [Op::Move("w3".into(), 0), Op::Remove("w2".into())]
        );
    }

    #[gpui::test]
    fn a_viewer_sees_the_queue_but_cant_change_it(cx: &mut gpui::TestAppContext) {
        let (_, _, cx) = open("voice-watch-viewer", cx);
        widen(948., cx);
        assert!(cx.debug_bounds("watch-queue-row-1").is_some());
        assert!(cx.debug_bounds("watch-up-1").is_none());
        assert!(cx.debug_bounds("watch-remove-1").is_none());
    }

    #[gpui::test]
    fn in_a_narrow_pane_the_queue_takes_the_videos_place(cx: &mut gpui::TestAppContext) {
        EMBEDDED.set(true);
        let (together, _, cx) = open("voice-watch-queue", cx);
        together.update(cx, |t, cx| t.heard(Event::Loaded, cx));
        widen(608., cx);
        let video = together.read_with(cx, |t, _| t.area.borrow().expect("the video"));
        let before = told(&together, cx);
        assert!(!before.is_empty());
        click("watch-queue-button", cx);
        assert_eq!(cx.debug_bounds("watch-queue"), Some(video));
        // No place for the web view, so it hides; the player is kept and
        // told nothing, so its sound carries on.
        assert!(together.read_with(cx, |t, _| t.area.borrow().is_none()));
        assert_eq!(told(&together, cx), before);
        click("watch-queue-button", cx);
        assert_eq!(together.read_with(cx, |t, _| *t.area.borrow()), Some(video));
        assert_eq!(told(&together, cx), before);
    }

    #[gpui::test]
    fn the_queue_goes_under_the_box_when_the_player_has_its_own_window(
        cx: &mut gpui::TestAppContext,
    ) {
        if embedded() {
            return;
        }
        let (_, session, cx) = open("voice-watch-queue", cx);
        change(&session, cx, |s| {
            let more = s.queue.clone();
            s.queue.extend(more);
        });
        for width in [948., 608.] {
            widen(width, cx);
            if cx.debug_bounds("watch-queue").is_none() {
                click("watch-queue-button", cx);
            }
            let panel = cx.debug_bounds("watch-queue").unwrap();
            assert_eq!(panel.size, gpui::size(px(width), px(160.)));
        }
    }

    #[gpui::test]
    fn the_queue_is_reachable_in_full_screen(cx: &mut gpui::TestAppContext) {
        EMBEDDED.set(true);
        let (together, _, cx) = open("voice-watch-queue", cx);
        widen(948., cx);
        together.update_in(cx, |t, window, cx| t.enter_full(window, cx));
        frame(cx);
        let panel = cx.debug_bounds("watch-queue").expect("still open");
        let video = together.read_with(cx, |t, _| t.area.borrow().unwrap());
        assert_eq!(panel.size.height, video.size.height);
        assert_eq!(panel.left() - video.right(), px(8.));
        click("watch-queue-button", cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
        assert!(together.read_with(cx, |t, _| t.full()));
    }

    fn blocked(together: &Entity<Together>, cx: &mut gpui::VisualTestContext) {
        together.update(cx, |t, cx| t.heard(Event::Error("youtube-150".into()), cx));
        frame(cx);
    }

    #[gpui::test]
    fn a_blocked_video_hides_the_player_until_the_next_plays(cx: &mut gpui::TestAppContext) {
        EMBEDDED.set(true);
        let (together, session, cx) = open("voice-watch", cx);
        page_up(&together, cx);
        frame(cx);
        let video = area(&together, cx).expect("the video");
        let before = told(&together, cx);
        blocked(&together, cx);
        // No place for the web view, which would cover the words; the
        // player is kept, and told nothing.
        assert!(area(&together, cx).is_none());
        assert!(cx.debug_bounds("pane-notice").is_some());
        assert_eq!(told(&together, cx), before);
        click("watch-notice-skip", cx);
        assert_eq!(asked(&session, cx), [Op::Skip]);
        change(&session, cx, |s| s.current = Some(s.queue.remove(0)));
        // The same player, given the next.
        let after = told(&together, cx);
        assert_eq!(after[..before.len()], before);
        assert!(matches!(&after[before.len()], Play::Load(l) if l.media_id == "aqz-KE-bpKQ"));
        assert!(cx.debug_bounds("pane-notice").is_none());
        assert_eq!(area(&together, cx), Some(video));
    }

    #[gpui::test]
    fn only_the_person_in_control_gets_skip_and_add_a_link(cx: &mut gpui::TestAppContext) {
        use super::super::fixtures::{ANA, BEN};
        let (together, session, cx) = open("voice-watch-viewer", cx);
        blocked(&together, cx);
        assert!(cx.debug_bounds("pane-notice").is_some());
        assert!(cx.debug_bounds("watch-notice-skip").is_none());
        // Handed over: the button comes.
        change(&session, cx, |s| s.controller_id = ANA);
        assert!(cx.debug_bounds("watch-notice-skip").is_some());
        change(&session, cx, |s| {
            s.current = None;
            s.queue.clear();
        });
        assert!(cx.debug_bounds("watch-notice-skip").is_none());
        assert!(cx.debug_bounds("watch-add-link").is_some());
        change(&session, cx, |s| s.controller_id = BEN);
        assert!(cx.debug_bounds("watch-add-link").is_none());
        assert!(cx.debug_bounds("pane-notice").is_some());
    }

    #[gpui::test]
    fn try_again_starts_the_player(cx: &mut gpui::TestAppContext) {
        EMBEDDED.set(true);
        let (together, _, cx) = open("voice-watch", cx);
        together.update(cx, |t, cx| {
            t.player.borrow_mut().take();
            t.unavailable = Some(model::NEEDS_WEBVIEW2.into());
            cx.notify();
        });
        frame(cx);
        assert!(area(&together, cx).is_none());
        click("watch-retry", cx);
        assert!(together.read_with(cx, |t, _| t.player.borrow().is_some()));
        assert!(cx.debug_bounds("watch-retry").is_none());
        assert!(area(&together, cx).is_some());
    }

    #[gpui::test]
    fn a_closed_player_window_offers_show_player_after_an_error(cx: &mut gpui::TestAppContext) {
        if embedded() {
            return;
        }
        let (together, _, cx) = open("voice-watch", cx);
        page_up(&together, cx);
        blocked(&together, cx);
        assert!(together.read_with(cx, |t, cx| !t.in_own_window(cx)));
        together.update(cx, |t, cx| t.heard(Event::Closed(None), cx));
        frame(cx);
        assert!(together.read_with(cx, |t, cx| t.dismissed && t.in_own_window(cx)));
        assert!(cx.debug_bounds("pane-notice").is_none());
    }
}
