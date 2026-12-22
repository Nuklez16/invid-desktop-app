//! Watch together in the voice screen: the session's card, its player, its
//! controls and its queue, under the screen shares.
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

use super::{session::VoiceSession, stage};
use crate::{
    state::AppState,
    theme,
    ui::{
        Button, Icon, IconButton,
        context_menu::{self, Item},
        slider::Slider,
        toast::{self, Toast},
    },
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Bounds, Context, Entity, FontWeight, Global, IntoElement,
    Pixels, Render, SharedString, Subscription, Task, Window, anchored, canvas, deferred, div,
    point, prelude::*, px,
};
use invid_core::{
    session::View,
    voice::Command,
    watch::{Action, Follow, Item as WatchItem, Op, Provider, Report},
};
use invid_watch::{Command as Play, Event, Load};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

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
    /// Why the current item doesn't play here.
    error: Option<String>,
    /// Linux: the person closed the player window; it opens again on Show.
    dismissed: bool,
    /// Linux: the player couldn't start at all.
    unavailable: Option<String>,
    volume: u8,
    /// Filling the voice screen in place of the chat.
    full: bool,
    /// Where the tile's player area was last laid out, for the web view.
    area: Rc<RefCell<Option<Bounds<Pixels>>>>,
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
            full: false,
            area: Rc::new(RefCell::new(None)),
            shown: false,
            window: None,
            refusal_seen: Default::default(),
            told_control: Instant::now() - Duration::from_secs(60),
            _events: None,
            _watch: None,
            _observe: observe,
        }
    }

    /// Fills the voice screen, in place of the shares and the chat.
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
            self.run(Play::Volume(self.volume));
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
            .map_err(|_| "Install Microsoft Edge WebView2 to watch together.".to_string())?;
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
        let covered = cx
            .update_window(window, |_, window, cx| {
                crate::ui::layers::highest(window, cx).is_some()
                    || context_menu::is_open(window, cx)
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
            Event::Ready => {}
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
                self.error = Some(error_words(&code));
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

    fn set_volume(&mut self, volume: u8, cx: &mut Context<Self>) {
        self.volume = volume;
        self.run(Play::Volume(volume));
        cx.notify();
    }

    fn toggle_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.full = !self.full;
        if self.full != window.is_fullscreen() {
            window.toggle_fullscreen();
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
    }

    fn hand_over_menu(
        &mut self,
        at: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.view(cx) else { return };
        let me = view.board.standing.me;
        let Some(session) = view.voice.watch.session.as_ref() else {
            return;
        };
        let session_entity = self.session.clone();
        let items: Vec<Item> = session
            .viewers
            .iter()
            .filter(|u| **u != me)
            .map(|u| {
                let (user, s) = (*u, session_entity.clone());
                Item::action(
                    format!("Hand control to {}", stage::name_of(view, user)),
                    move |_, cx| {
                        s.read(cx).send(Command::Together(Op::HandOver(user)));
                    },
                )
                .icon("swap_horiz")
            })
            .collect();
        if items.is_empty() {
            toast::show(
                Toast::info(
                    "Watch together",
                    "Nobody else is watching to hand control to.",
                ),
                cx,
            );
            return;
        }
        context_menu::open(at, items, window, cx);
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

/// The player's error, in words.
/// Why the player couldn't start, as it said; WebKitGTK only when that is
/// what was missing.
fn couldnt_start(why: &str) -> String {
    #[cfg(target_os = "linux")]
    if why == invid_watch::linux::NEEDS_WEBKIT {
        return format!("The Watch together player couldn't start. {why}");
    }
    format!("The Watch together player couldn't start: {why}")
}

fn error_words(code: &str) -> String {
    match code {
        "youtube-101" | "youtube-150" | "youtube-153" => {
            "Its owner doesn't allow it to play outside YouTube.".into()
        }
        "youtube-100" => "This video was removed or made private.".into(),
        "youtube-2" | "youtube-5" => "YouTube couldn't play this video.".into(),
        "unreachable" => "The player couldn't reach the site.".into(),
        _ => "This can't be played here.".into(),
    }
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

impl Render for Together {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
        let Some(view) = self.view(cx).cloned() else {
            self.full = false;
            return div().into_any_element();
        };
        let watch = &view.voice.watch;
        let me = view.board.standing.me;
        let Some(session) = watch
            .session
            .clone()
            .filter(|_| view.voice.channel.is_some())
        else {
            self.full = false;
            *self.area.borrow_mut() = None;
            return div().into_any_element();
        };
        let watching = session.watching(me);
        let controller = session.controller_id == me;
        let controller_name = stage::name_of(&view, session.controller_id);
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
        let header = div()
            .flex()
            .items_center()
            .gap(theme::sp(8.))
            .child(
                Icon::new("smart_display")
                    .size(theme::sp(20.))
                    .color(theme::ACCENT),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(title.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .truncate()
                            .child(if provider.is_empty() {
                                format!("Watch together · {in_control}")
                            } else {
                                format!("Watch together · {provider} · {in_control}")
                            }),
                    ),
            );
        let card = div()
            .id("watch-together")
            .role(gpui::Role::Region)
            .aria_label("Watch together")
            .flex()
            .flex_col()
            .flex_none()
            .gap(theme::sp(10.))
            .px(theme::sp(16.))
            .py(theme::sp(12.))
            .border_b_1()
            .border_color(theme::BORDER)
            .bg(theme::SUNKEN);
        if !watching {
            *self.area.borrow_mut() = None;
            self.full = false;
            let viewers = session.viewers.len();
            return card
                .child(
                    header.child(
                        Button::new("watch-join", "Join")
                            .primary()
                            .small()
                            .icon("play_arrow")
                            .title(format!(
                                "Watch with {viewers} {}",
                                if viewers == 1 { "other" } else { "others" }
                            ))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dismissed = false;
                                this.unavailable = None;
                                this.ask(Op::Join, cx);
                            })),
                    ),
                )
                .into_any_element();
        }
        let player = self.player_area(&current, window, cx);
        let controls = self.controls(&view, &session, controller, cx);
        if self.full {
            // Over the whole window, as a full-screen share is; the web view
            // follows the player's place.
            let size = window.viewport_size();
            let tile = card
                .occlude()
                .w(size.width)
                .min_w(size.width)
                .max_w(size.width)
                .h(size.height)
                .border_b_0()
                .child(header)
                .child(player)
                .child(controls);
            return div()
                .child(deferred(
                    anchored().position(point(px(0.), px(0.))).child(tile),
                ))
                .into_any_element();
        }
        let queue = self.queue(&view, &session, controller, cx);
        card.child(header)
            .child(player)
            .child(controls)
            .children(queue)
            .into_any_element()
    }
}

impl Together {
    /// Where the player shows: the web view's place on Windows, a note on
    /// Linux, or why it can't play.
    fn player_area(
        &mut self,
        current: &Option<WatchItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let viewport =
            f32::from(window.viewport_size().height) / theme::scaled(1., window).as_f32();
        let height = if self.full {
            None
        } else {
            Some((viewport * 0.42).clamp(160., 480.))
        };
        let note = |icon: &'static str, text: String| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(theme::sp(8.))
                .p(theme::sp(12.))
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .child(Icon::new(icon).size(theme::sp(28.)).color(theme::TEXT_3))
                .child(div().text_center().child(text))
        };
        let frame = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .rounded(theme::RADIUS_PANEL)
            .overflow_hidden()
            .bg(gpui::black())
            .map(|d| match height {
                Some(h) => d.h(theme::sp(h)),
                None => d.flex_1().min_h(theme::sp(160.)),
            });
        if current.is_none() {
            *self.area.borrow_mut() = None;
            return frame
                .child(note(
                    "playlist_play",
                    "The queue is empty. Add a link with /watch.".into(),
                ))
                .into_any_element();
        }
        if let Some(why) = self.unavailable.clone() {
            *self.area.borrow_mut() = None;
            return frame
                .child(note("warning", why).child(
                    Button::new("watch-retry", "Try again").small().on_click(
                        cx.listener(|this, _, window, cx| {
                            this.show_player(raise_token(window), cx)
                        }),
                    ),
                ))
                .into_any_element();
        }
        if let Some(why) = self.error.clone() {
            *self.area.borrow_mut() = None;
            return frame.child(note("warning", why)).into_any_element();
        }
        if cfg!(windows) {
            let area = self.area.clone();
            return frame
                .child(
                    canvas(
                        move |bounds, _, _| {
                            *area.borrow_mut() = Some(bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .size_full(),
                )
                .into_any_element();
        }
        *self.area.borrow_mut() = None;
        let text = if self.dismissed {
            "The player window is closed.".to_string()
        } else {
            "Playing in the Watch together window.".to_string()
        };
        frame
            .h(theme::sp(96.))
            .child(note("open_in_new", text).child(
                Button::new("watch-show", "Show player").small().on_click(
                    cx.listener(|this, _, window, cx| this.show_player(raise_token(window), cx)),
                ),
            ))
            .into_any_element()
    }

    fn controls(
        &mut self,
        view: &View,
        session: &invid_core::watch::Session,
        controller: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let watch = &view.voice.watch;
        let position = watch.position_now(now_ms()).unwrap_or(0);
        let duration = self.heard.map_or(0, |h| h.duration);
        let playing = session.playing;
        let has_item = session.current.is_some();
        let not_yours = (!controller).then(|| {
            format!(
                "{} is in control",
                stage::name_of(view, session.controller_id)
            )
        });
        let gate = |label: &str| -> SharedString {
            not_yours.clone().unwrap_or_else(|| label.to_owned()).into()
        };
        let play = IconButton::new(
            "watch-play",
            if playing { "pause" } else { "play_arrow" },
            if playing { "Pause" } else { "Play" },
        )
        .disabled(!controller || !has_item)
        .title(gate(if playing {
            "Pause for everyone"
        } else {
            "Play for everyone"
        }))
        .on_click(cx.listener(move |this, _, _, cx| {
            let at = this
                .view(cx)
                .and_then(|v| v.voice.watch.position_now(now_ms()))
                .unwrap_or(0);
            this.ask(if playing { Op::Pause(at) } else { Op::Play(at) }, cx);
        }));
        let skip = IconButton::new("watch-skip", "skip_next", "Skip")
            .disabled(!controller || !has_item)
            .title(gate("Skip to the next in the queue"))
            .on_click(cx.listener(|this, _, _, cx| this.ask(Op::Skip, cx)));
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
            .label("Position")
            .disabled(!controller || duration == 0)
            .on_change({
                let this = cx.entity().downgrade();
                move |seconds, _, cx| {
                    let _ = this.update(cx, |t, cx| t.ask(Op::Seek((seconds * 1000.) as u64), cx));
                }
            });
        let times = format!(
            "{} / {}",
            clock(position),
            if duration == 0 {
                "–".into()
            } else {
                clock(duration)
            }
        );
        let volume = Slider::new("watch-volume", self.volume as f32, 0., 100.)
            .label("Volume, for you")
            .on_change({
                let this = cx.entity().downgrade();
                move |value, _, cx| {
                    let _ = this.update(cx, |t, cx| t.set_volume(value.round() as u8, cx));
                }
            });
        let can_take = watch.can_take && !controller;
        let more = IconButton::new("watch-hand", "swap_horiz", "Hand over control")
            .disabled(!controller)
            .title(gate("Hand control to someone watching"))
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, window, cx| {
                if context_menu::toggle("watch-hand", e, window, cx) {
                    this.hand_over_menu(e.position(), window, cx);
                    context_menu::opened_by("watch-hand", cx);
                }
            }));
        div()
            .flex()
            .items_center()
            .gap(theme::sp(8.))
            .child(play)
            .child(skip)
            .child(div().flex_1().min_w(theme::sp(80.)).child(seek))
            .child(
                div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(times),
            )
            .child(
                Icon::new("volume_up")
                    .size(theme::sp(18.))
                    .color(theme::TEXT_3),
            )
            .child(div().w(theme::sp(88.)).child(volume))
            .child(more)
            .when(can_take, |d| {
                d.child(
                    Button::new("watch-take", "Take control")
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.ask(Op::Take, cx))),
                )
            })
            .when(cfg!(windows), |d| {
                d.child(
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
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_full(window, cx))),
                )
            })
            .when(controller, |d| {
                d.child(
                    Button::new("watch-stop", "Stop")
                        .small()
                        .title("End Watch together for everyone (/watch stop)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.full {
                                this.toggle_full(window, cx);
                            }
                            let ops = this
                                .view(cx)
                                .and_then(|v| {
                                    let ends = v.community.server.has(invid_core::watch::STOP);
                                    Some(v.voice.watch.session.as_ref()?.stop(ends))
                                })
                                .unwrap_or_default();
                            for op in ops {
                                this.ask(op, cx);
                            }
                        })),
                )
            })
            .child(
                Button::new("watch-leave", "Leave")
                    .small()
                    .title("Stop watching; the others carry on")
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.full {
                            this.toggle_full(window, cx);
                        }
                        this.ask(Op::Leave, cx);
                    })),
            )
            .into_any_element()
    }

    fn queue(
        &mut self,
        view: &View,
        session: &invid_core::watch::Session,
        controller: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if session.queue.is_empty() || self.full {
            return None;
        }
        let rows = session.queue.iter().enumerate().map(|(index, item)| {
            let (remove_id, up_id) = (item.id.clone(), item.id.clone());
            let by = stage::name_of(view, item.added_by);
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .py(theme::sp(2.))
                .child(
                    div()
                        .w(theme::sp(20.))
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(format!("{}", index + 1)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme::TEXT_CONTROL)
                        .child(item.title.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(by),
                )
                .when(controller, |d| {
                    d.when(index > 0, |d| {
                        d.child(
                            IconButton::new(("watch-up", index), "arrow_upward", "Move up")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ask(Op::Move(up_id.clone(), index - 1), cx)
                                })),
                        )
                    })
                    .child(
                        IconButton::new(("watch-remove", index), "close", "Remove from the queue")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.ask(Op::Remove(remove_id.clone()), cx)
                            })),
                    )
                })
        });
        Some(
            div()
                .id("watch-queue")
                .flex()
                .flex_col()
                .gap(theme::sp(2.))
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::TEXT_3)
                        .child(format!("Up next · {}", session.queue.len())),
                )
                .children(rows)
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn player_errors_in_words() {
        assert!(error_words("youtube-150").contains("outside YouTube"));
        assert!(error_words("youtube-100").contains("removed"));
        assert_eq!(error_words("x"), "This can't be played here.");
    }
}
