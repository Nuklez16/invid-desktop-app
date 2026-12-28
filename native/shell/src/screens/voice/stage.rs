//! The screen shares in the channel you are in. `panes.rs` lays them out
//! above the chat: the large one is drawn here as a pane (`pane.rs`), with
//! its viewer count, volume, full screen and own window, and the others as
//! small tiles. The core and the engine do all media work. The viewer
//! decodes on its own thread and puts its newest picture in a store any
//! number of views read without taking it: the pane or tile, the
//! full-screen view, picture-in-picture and the share popover's preview.
use super::{
    model::{self, CantPlay, Remedy},
    pane::{self, Others, Pane, SmallTile, Swap, Video},
    pip::Pip,
    session::VoiceSession,
    viewers,
};
use crate::{
    theme::{self, Z},
    ui::{Button, IconButton, layers::Layer},
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, Entity, FocusHandle, IntoElement, ObjectFit,
    RenderImage, SharedString, Subscription, Task, Window, anchored, deferred, div, img, point,
    prelude::*, px,
};
use invid_core::{session::View, voice::Command};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// The height of a small tile's video, 16:9 at the tile's 300px width.
const SMALL_VIDEO: f32 = 169.;

/// How long full screen's controls stay after the pointer stops.
const CONTROLS_LINGER: Duration = Duration::from_millis(2500);

/// The most a share tried again is taken as still open while it stops and
/// starts.
const RESTART: Duration = Duration::from_secs(2);

// ---- The newest pictures ------------------------------------------------------

/// Whose share on which server: two servers number their people alike.
type Whose = (Arc<str>, u64);

/// The newest picture of each share shown, by whose share it is. Writers
/// replace; readers clone the `Arc`, so nobody takes a picture from another.
#[cfg(not(test))]
fn store() -> &'static Mutex<HashMap<Whose, Arc<RenderImage>>> {
    static ONE: OnceLock<Mutex<HashMap<Whose, Arc<RenderImage>>>> = OnceLock::new();
    ONE.get_or_init(Default::default)
}

/// Each test has its own, as `failures`: another's stage forgets the pictures
/// it doesn't show.
#[cfg(test)]
fn store() -> &'static Mutex<HashMap<Whose, Arc<RenderImage>>> {
    thread_local! {
        static ONE: &'static Mutex<HashMap<Whose, Arc<RenderImage>>> =
            Box::leak(Default::default());
    }
    ONE.with(|one| *one)
}

/// The address of the server the shares shown are on: the one with voice.
/// The engine names only the person.
#[cfg(not(test))]
fn server() -> &'static Mutex<Arc<str>> {
    static ONE: OnceLock<Mutex<Arc<str>>> = OnceLock::new();
    ONE.get_or_init(|| Mutex::new("".into()))
}

/// Each test has its own, as `failures`.
#[cfg(test)]
fn server() -> &'static Mutex<Arc<str>> {
    thread_local! {
        static ONE: &'static Mutex<Arc<str>> = Box::leak(Box::new(Mutex::new("".into())));
    }
    ONE.with(|one| *one)
}

fn whose(user: u64) -> Whose {
    let server = server().lock().map_or_else(|_| "".into(), |s| s.clone());
    (server, user)
}

/// Voice is on the server at `address`: pictures are of its shares from now
/// on.
pub fn voice_on(address: &str) {
    if let Ok(mut server) = server().lock()
        && **server != *address
    {
        *server = address.into();
    }
}

/// Grows with every picture stored, so a view can tell cheaply whether
/// anything new arrived since it last looked.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The newest picture of `user`'s share, if one was shown.
pub fn latest(user: u64) -> Option<Arc<RenderImage>> {
    store().lock().ok()?.get(&whose(user)).cloned()
}

/// The count of pictures stored so far.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Stores `frame` as `user`'s newest picture (previews put theirs here).
pub fn put(user: u64, frame: Arc<RenderImage>) {
    if let Ok(mut store) = store().lock() {
        store.insert(whose(user), frame);
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Forgets the pictures of shares no longer shown.
fn keep_only(users: &[u64]) {
    if let Ok(mut store) = store().lock() {
        let (server, _) = whose(0);
        store.retain(|(on, user), _| *on == server && users.contains(user));
    }
    if let Ok(mut failures) = failures().lock() {
        let (server, _) = whose(0);
        failures.retain(|(on, user), _| *on == server && users.contains(user));
    }
}

/// Why a share watched can't be shown, by whose share it is: the engine's
/// viewer says so rather than leave its tile black.
#[cfg(not(test))]
fn failures() -> &'static Mutex<HashMap<Whose, String>> {
    static ONE: OnceLock<Mutex<HashMap<Whose, String>>> = OnceLock::new();
    ONE.get_or_init(Default::default)
}

/// Each test has its own: another's stage would clear what it doesn't show.
#[cfg(test)]
fn failures() -> &'static Mutex<HashMap<Whose, String>> {
    thread_local! {
        static ONE: &'static Mutex<HashMap<Whose, String>> = Box::leak(Default::default());
    }
    ONE.with(|one| *one)
}

/// Notes (or with `None`, clears) why `user`'s share can't be shown.
pub(super) fn set_failure(user: u64, why: Option<&str>) {
    if let Ok(mut failures) = failures().lock() {
        match why {
            Some(why) => failures.insert(
                whose(user),
                format!("This screen share can't be shown. {why}"),
            ),
            None => failures.remove(&whose(user)),
        };
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// What a share without a picture says: why it can't show one, or that
/// it waits for the first.
fn cant_show(user: u64, name: &str) -> CantPlay {
    let failed = failures()
        .lock()
        .ok()
        .and_then(|f| f.get(&whose(user)).cloned());
    model::share_cant_show(name, failed.as_deref())
}

/// Its words alone, for the share's own window.
pub fn waiting_text(user: u64, name: &str) -> String {
    cant_show(user, name).words
}

/// A decoded BGRA picture from a viewer thread, made drawable there. One
/// too large to draw says so, rather than leave the tile black.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn arrived(user: u64, width: u32, height: u32, bgra: Vec<u8>) {
    match crate::video_frame(width, height, bgra) {
        Some(frame) => put(user, frame),
        None => set_failure(
            user,
            Some(&format!(
                "Its pictures are {width} × {height}, larger than this app shows."
            )),
        ),
    }
}

/// The engine's viewers on Linux name a tile; the core names the person as
/// the tile's parent.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Presenter {
    tiles: Mutex<HashMap<u64, u64>>,
}

#[cfg(target_os = "linux")]
impl invid_core::share::Presenter for Presenter {
    fn place(&self, id: u64, rect: invid_core::share::Surface) {
        if let Ok(mut tiles) = self.tiles.lock() {
            tiles.insert(id, rect.parent as u64);
        }
    }
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>) {
        let user = self.tiles.lock().ok().and_then(|t| t.get(&id).copied());
        if let Some(user) = user {
            arrived(user, width, height, bgra);
        }
    }
    fn close(&self, id: u64) {
        if let Ok(mut tiles) = self.tiles.lock()
            && let Some(user) = tiles.remove(&id)
        {
            set_failure(user, None);
        }
    }
    fn failed(&self, id: u64, why: Option<&str>) {
        let user = self.tiles.lock().ok().and_then(|t| t.get(&id).copied());
        if let Some(user) = user {
            set_failure(user, why);
        }
    }
}

/// Installs the process's one picture sink, the first time.
fn install() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        #[cfg(target_os = "linux")]
        invid_core::share::set_presenter(Arc::new(Presenter::default()));
        #[cfg(windows)]
        invid_core::share::set_frame_sink(arrived);
    });
}

/// What one view has drawn of each share, so it can let go of a picture in
/// its own window once a newer one replaces it.
#[derive(Default)]
pub struct Drawn {
    shown: HashMap<u64, Arc<RenderImage>>,
    retired: Vec<Arc<RenderImage>>,
}

impl Drawn {
    /// The newest picture of `user`'s share, retiring the one drawn before.
    pub fn picture(&mut self, user: u64) -> Option<Arc<RenderImage>> {
        let newest = latest(user);
        match (&newest, self.shown.get(&user)) {
            (Some(new), Some(old)) if Arc::ptr_eq(new, old) => {}
            (Some(new), _) => {
                if let Some(old) = self.shown.insert(user, new.clone()) {
                    self.retired.push(old);
                }
            }
            (None, _) => {
                if let Some(old) = self.shown.remove(&user) {
                    self.retired.push(old);
                }
            }
        }
        newest
    }

    /// Lets go of pictures of shares not in `users`.
    pub fn keep(&mut self, users: &[u64]) {
        let retired = &mut self.retired;
        self.shown.retain(|user, image| {
            users.contains(user) || {
                retired.push(image.clone());
                false
            }
        });
    }

    /// Frees retired pictures from `window`'s atlas. Call at each render.
    pub fn sweep(&mut self, window: &mut Window) {
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
    }
}

/// A share's sound is muted, for you only.
fn quiet(view: &View, user: u64) -> bool {
    view.voice.audio.quiet.all || view.voice.audio.quiet.users.contains(&user)
}

/// Mutes or unmutes `user`'s share's sound, for you only.
pub fn toggle_quiet(session: &VoiceSession, user: u64) {
    if let Some(v) = session.voice_view() {
        let mut audio = (*v.voice.audio).clone();
        if !audio.quiet.users.remove(&user) {
            audio.quiet.users.insert(user);
        }
        session.send(Command::Audio(audio));
    }
}

/// `user`'s screen share sound, 0 to 2, for you only.
fn share_volume(view: &View, user: u64) -> f32 {
    view.voice.audio.share_volume_of(user)
}

/// Sets `user`'s screen share sound, for you only. Turning it unmutes the
/// stream, as Discord's slider does.
pub fn set_share_volume(session: &VoiceSession, user: u64, volume: f32) {
    if let Some(v) = session.voice_view() {
        let mut audio = (*v.voice.audio).clone();
        audio.set_share_volume(user, volume);
        audio.quiet.users.remove(&user);
        if audio != *v.voice.audio {
            session.send(Command::Audio(audio));
        }
    }
}

/// The name to show for a person, or their number when the server hasn't
/// said who they are.
pub fn name_of(view: &View, user: u64) -> String {
    view.name_of(user)
        .map_or_else(|| format!("#{user}"), str::to_owned)
}

/// The shares this device shows, the first watched one first, without your
/// own preview (1.0.0's stage listed only the shares arriving from others).
pub fn watched(view: &View) -> Vec<u64> {
    let share = &view.voice.share;
    let me = view.board.standing.me;
    let mut watched: Vec<u64> = share.watching.into_iter().collect();
    watched.extend(
        share
            .tiles
            .iter()
            .copied()
            .filter(|u| Some(*u) != share.watching),
    );
    watched.retain(|u| *u != me);
    watched
}

// ---- Full screen ----------------------------------------------------------------

/// One share filling the window: its pane's three rows, the rows hiding
/// while the pointer rests.
struct FullScreen {
    user: u64,
    /// Escape closes it, as the newest layer.
    layer: Layer,
    /// The window went full screen for this, so leaving undoes it. A
    /// window already full screen stays so.
    made: bool,
    /// When the pointer last moved over it.
    moved: Instant,
    /// The pointer is over the title or controls row, which keeps them.
    on_controls: bool,
}

impl FullScreen {
    fn controls(&self, frozen: bool) -> bool {
        frozen || self.on_controls || self.moved.elapsed() < CONTROLS_LINGER
    }
}

// ---- The stage --------------------------------------------------------------------

pub struct Stage {
    session: Entity<VoiceSession>,
    drawn: Drawn,
    full: Option<FullScreen>,
    /// Whether full screen's rows showed at the last draw.
    controls_drawn: bool,
    /// The full-screen view's focus, for F and Escape.
    focus: FocusHandle,
    /// The share in its own small window, and the window this stage is in.
    pip: Option<(Pip, AnyWindowHandle)>,
    /// The share whose volume slider shows whatever the pointer does
    /// (previews).
    volume_shown: Option<u64>,
    /// The share being tried again, and since when ([`Stage::watched`]).
    restarted: Option<(u64, Instant)>,
    poll: Option<Task<()>>,
    seen: u64,
    _observe: Subscription,
}

impl Stage {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        install();
        let observe = cx.observe(&session, |_: &mut Self, _, cx| cx.notify());
        Self {
            session,
            drawn: Drawn::default(),
            full: None,
            controls_drawn: false,
            focus: cx.focus_handle(),
            pip: None,
            volume_shown: None,
            restarted: None,
            poll: None,
            seen: 0,
            _observe: observe,
        }
    }

    /// Redraws when a new picture arrives, and when full screen's rows
    /// should hide, while any share is shown.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.poll.is_some() {
            return;
        }
        self.poll = Some(cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().clone();
            loop {
                timer.timer(Duration::from_millis(16)).await;
                let alive = this.update(cx, |stage, cx| {
                    let now = generation();
                    let frozen = stage.session.read(cx).frozen.is_some();
                    let controls = stage.full.as_ref().is_some_and(|f| f.controls(frozen));
                    let settled = (stage.restarted.as_ref())
                        .is_some_and(|(_, since)| since.elapsed() >= RESTART);
                    if settled {
                        stage.restarted = None;
                    }
                    if settled || now != stage.seen || controls != stage.controls_drawn {
                        stage.seen = now;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Shows `frame` as `user`'s newest picture (previews put theirs here).
    pub fn put(&mut self, user: u64, frame: Arc<RenderImage>) {
        put(user, frame);
    }

    fn watch(&self, user: u64, on: bool, first: bool, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        session.send(if first {
            Command::Watch {
                user: on.then_some(user),
                area: None,
            }
        } else {
            Command::Tile {
                user,
                shown: on,
                area: None,
            }
        });
    }

    /// Starts watching `user`'s share: the first share shown is watched, the
    /// others are tiles beside it. Nothing happens when as many are shown
    /// as can be, or when it already shows (`Panes::open` makes it the
    /// large one).
    pub fn open(&mut self, user: u64, cx: &mut Context<Self>) {
        let Some(view) = self.session.read(cx).voice_view() else {
            return;
        };
        let watched = watched(view);
        if watched.contains(&user) || watched.len() >= invid_core::share::MAX_TILES {
            return;
        }
        self.watch(user, true, watched.is_empty(), cx);
    }

    /// The shares shown here ([`watched`]), with one that stopped only to
    /// start again: it keeps its place, its own window and full screen.
    pub fn watched(&self, view: &View) -> Vec<u64> {
        let mut watched = watched(view);
        if let Some((user, since)) = self.restarted
            && since.elapsed() < RESTART
            && !watched.contains(&user)
            && view.voice.share.sharers.contains(&user)
        {
            watched.push(user);
        }
        watched
    }

    /// Try again: stops watching `user`'s share and starts again, as the
    /// first share or a further one, whichever it was.
    pub fn try_again(&mut self, user: u64, cx: &mut Context<Self>) {
        let Some(view) = self.session.read(cx).voice_view() else {
            return;
        };
        if !watched(view).contains(&user) {
            return;
        }
        let first = view.voice.share.watching == Some(user);
        self.restarted = Some((user, Instant::now()));
        self.watch(user, false, first, cx);
        self.watch(user, true, first, cx);
        // It waits for a picture again.
        set_failure(user, None);
        cx.notify();
    }

    /// Stops watching `user`'s share, wherever it shows.
    pub fn stop_watching(&mut self, user: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.full.as_ref().is_some_and(|f| f.user == user) {
            self.leave_full(window, cx);
        }
        self.unwatch(user, cx);
    }

    /// Stops watching `user`'s share, from a view without this window
    /// (picture-in-picture's close). Full screen ends at the next draw.
    pub fn unwatch(&mut self, user: u64, cx: &mut Context<Self>) {
        self.restarted = None;
        self.close_pip_of(user, cx);
        let first = self
            .session
            .read(cx)
            .voice_view()
            .is_some_and(|v| v.voice.share.watching == Some(user));
        self.watch(user, false, first, cx);
    }

    /// Fills the window with `user`'s share.
    pub fn enter_full(&mut self, user: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.full.as_ref().is_some_and(|f| f.user == user) {
            return;
        }
        if self.full.is_some() {
            self.leave_full(window, cx);
        }
        self.close_pip_of(user, cx);
        let this = cx.entity().downgrade();
        let layer = Layer::open(
            Z::Viewer,
            Some(&self.focus),
            window,
            cx,
            move |window, cx| {
                let _ = this.update(cx, |stage, cx| stage.leave_full(window, cx));
            },
        );
        let made = !window.is_fullscreen();
        if made {
            window.toggle_fullscreen();
        }
        self.full = Some(FullScreen {
            user,
            layer,
            made,
            moved: Instant::now(),
            on_controls: false,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Whose share fills the window, if any.
    pub fn full(&self) -> Option<u64> {
        self.full.as_ref().map(|f| f.user)
    }

    /// Back above the chat, and the window as it was before.
    pub fn leave_full(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(full) = self.full.take() else {
            return;
        };
        full.layer.close(window, cx);
        if full.made && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    fn toggle_full(&mut self, user: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.full.as_ref().is_some_and(|f| f.user == user) {
            self.leave_full(window, cx);
        } else {
            self.enter_full(user, window, cx);
        }
    }

    /// Shows `user`'s volume slider as if the pointer were on it, for
    /// previews.
    pub fn point_at(&mut self, user: u64) {
        self.volume_shown = Some(user);
    }

    /// Whose share is in its own small window, if any.
    pub fn popped_out(&self) -> Option<u64> {
        self.pip.as_ref().map(|(p, _)| p.user)
    }

    /// Moves `user`'s share into its own small window that stays on top.
    /// It stays watched; its pane shows a box meanwhile.
    pub fn pop_out(&mut self, user: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.popped_out() == Some(user) {
            return;
        }
        if self.full.as_ref().is_some_and(|f| f.user == user) {
            self.leave_full(window, cx);
        }
        if let Some((old, _)) = self.pip.take() {
            old.close(cx);
        }
        let pip = Pip::open(
            self.session.clone(),
            cx.entity().downgrade(),
            user,
            window,
            cx,
        );
        self.pip = Some((pip, window.window_handle()));
        cx.notify();
    }

    /// Picture-in-picture's "Return to app", and the pane's Show here: the
    /// share back in its pane, and this window in front.
    pub fn return_from_pip(&mut self, cx: &mut Context<Self>) {
        if let Some((pip, main)) = self.pip.take() {
            pip.close(cx);
            let _ = main.update(cx, |_, window, _| window.activate_window());
        }
        cx.notify();
    }

    /// Picture-in-picture closed by its window (the system's close).
    pub fn pip_closed(&mut self, user: u64, cx: &mut Context<Self>) {
        if self.popped_out() == Some(user) {
            self.pip = None;
            cx.notify();
        }
    }

    fn close_pip_of(&mut self, user: u64, cx: &mut App) {
        if self.popped_out() == Some(user)
            && let Some((pip, _)) = self.pip.take()
        {
            pip.close(cx);
        }
    }

    /// Readies the shares `watched` for a frame, before any is drawn: lets
    /// go of the pictures of the others, and of their own window.
    pub fn prepare(
        &mut self,
        view: Option<&View>,
        watched: &[u64],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drawn.sweep(window);
        self.drawn.keep(watched);
        if let Some(view) = view {
            // Your own preview stays for the share popover.
            keep_only(&[watched, &[view.board.standing.me]].concat());
        }
        // The share ended, watching stopped, or the channel or server was
        // left.
        if let Some(user) = self.popped_out().filter(|u| !watched.contains(u)) {
            self.close_pip_of(user, cx);
        }
        if watched.is_empty() {
            self.poll = None;
        } else {
            self.follow(cx);
        }
    }

    /// The share's video in its pane's video box: the picture letterboxed,
    /// never cropped or stretched, or why there is none. Above the chat it
    /// takes focus, so F fills the window with it; a double click does in
    /// either place.
    fn video(
        &mut self,
        user: u64,
        name: &str,
        full: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picture = self.picture(user, name, false, cx);
        let focus =
            (!full).then(|| crate::ui::focus::handle(("vstage-focus", user as usize), window, cx));
        let ring = focus
            .as_ref()
            .is_some_and(|f| crate::ui::focus::visible(f, window));
        let key = if full { "vfull-video" } else { "vstage-tile" };
        div()
            .id((key, user as usize))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::RADIUS_PANEL)
            .when(ring, |d| d.border_2().border_color(theme::ACCENT))
            .when_some(focus.clone(), |d, focus| {
                d.track_focus(&focus)
                    .role(gpui::Role::Group)
                    .aria_label(SharedString::from(format!("{name}'s screen")))
                    // F fills the window with this share.
                    .on_key_down(
                        cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                            if e.keystroke.key == "f" && !e.keystroke.modifiers.modified() {
                                this.enter_full(user, window, cx);
                                cx.stop_propagation();
                            }
                        }),
                    )
            })
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                if e.click_count() == 2 {
                    this.toggle_full(user, window, cx);
                } else if let Some(focus) = &focus {
                    // So F reaches it.
                    window.focus(focus, cx);
                }
            }))
            .child(picture)
            .into_any_element()
    }

    /// The share's newest picture, letterboxed in the room it gets, or why
    /// there is none.
    fn picture(
        &mut self,
        user: u64,
        name: &str,
        small: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match self.drawn.picture(user) {
            Some(p) => img(p)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => {
                let state = cant_show(user, name);
                let button = (state.remedy).map(|r| self.remedy(r, user, name, cx));
                pane::notice(&state, small, button)
            }
        }
    }

    /// The button under why `user`'s share can't be shown.
    fn remedy(&self, remedy: Remedy, user: u64, name: &str, cx: &mut Context<Self>) -> AnyElement {
        pane::remedy_button(
            format!("share-retry-{user}"),
            remedy,
            format!("Try again to show {name}'s screen"),
            cx.listener(move |this, _, _, cx| {
                // The press isn't one on the video, which twice in a row
                // changes full screen.
                cx.stop_propagation();
                this.try_again(user, cx);
            }),
        )
    }

    /// The box in the place of a share in its own window. Without a
    /// picture there, it says why.
    fn in_own_window(&self, user: u64, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let state = latest(user).is_none().then(|| cant_show(user, name));
        let show = Button::new(
            SharedString::from(format!("vstage-return-{user}")),
            "Show here",
        )
        .small()
        .title(format!("Show {name}'s screen here"))
        .on_click(cx.listener(|this, _, _, cx| this.return_from_pip(cx)))
        .into_any_element();
        let retry = (state.as_ref())
            .and_then(|s| s.remedy)
            .map(|r| self.remedy(r, user, name, cx));
        let (icon, words) = state.map_or(
            ("open_in_new", "Playing in its own window.".to_owned()),
            |s| (s.icon, s.words),
        );
        pane::own_window(icon, words, retry.into_iter().chain([show]))
    }

    /// `user`'s share as a pane: above the chat, with `others` beside its
    /// video, or filling the window. It is `width` wide inside, in 100%
    /// pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn pane(
        &mut self,
        view: &View,
        user: u64,
        full: bool,
        mut others: Others,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Pane {
        let name = name_of(view, user);
        let in_pip = !full && self.popped_out() == Some(user);
        let quiet = quiet(view, user);
        let names = viewers::watching(view, user);
        let subtitle = match &names {
            Some(names) => format!("Screen share · {}", viewers::label(names.len())),
            None => "Screen share".to_string(),
        };
        let key = if full { "vfull" } else { "vstage" };
        let id = |what: &str| SharedString::from(format!("{key}-{what}-{user}"));
        let video = if in_pip {
            Video::Note(self.in_own_window(user, &name, cx))
        } else {
            Video::Frame(self.video(user, &name, full, window, cx))
        };
        // How it arrives here, from the engine's figures each second.
        let figures = view.voice.share.arriving.get(&user).map(|a| {
            pane::figures(
                id("arriving"),
                &super::share::arriving_text(a),
                super::share::arriving_poor(a),
            )
        });
        let level = share_volume(view, user) * 100.;
        let stage = cx.entity().downgrade();
        let changed = stage.clone();
        let volume = pane::Volume::new(id("volume"), quiet, level, 200.)
            .step(5.)
            .labels(
                format!("Mute {name}'s screen share"),
                format!("Unmute {name}'s screen share"),
                format!("Volume of {name}'s screen share"),
            )
            .shown(self.volume_shown == Some(user))
            .slider(width >= model::SLIDER_FROM)
            .on_toggle(move |_, cx| {
                if let Some(stage) = stage.upgrade() {
                    toggle_quiet(stage.read(cx).session.read(cx), user);
                }
            })
            .on_change(move |v, _, cx| {
                if let Some(stage) = changed.upgrade() {
                    set_share_volume(stage.read(cx).session.read(cx), user, v / 100.);
                }
            });
        let own_window = IconButton::new(
            id("pip"),
            "picture_in_picture_alt",
            if in_pip {
                format!("Show {name}'s screen here")
            } else {
                format!("Play {name}'s screen in its own window")
            },
        )
        .pressed(in_pip)
        .title(if in_pip {
            "Back from its own window"
        } else {
            "Its own window: a small window that stays on top"
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            if this.popped_out() == Some(user) {
                this.return_from_pip(cx);
            } else {
                this.pop_out(user, window, cx);
            }
        }));
        let full_button = IconButton::new(
            id("full"),
            if full {
                "fullscreen_exit"
            } else {
                "fullscreen"
            },
            if full {
                "Exit full screen".to_string()
            } else {
                format!("Watch {name}'s screen full screen")
            },
        )
        .title(if full {
            "Exit full screen (Esc)"
        } else {
            "Full screen (F)"
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.toggle_full(user, window, cx);
        }));
        let rows_hidden = full && !self.controls_drawn;
        let (others_button, chat_button) = (others.button.take(), others.chat.take());
        let pane = Pane::new(
            (key, user as usize),
            format!("{name}'s screen"),
            "cast",
            format!("{name}'s screen"),
            subtitle,
            video,
        )
        .subtitle_tooltip(names.as_deref().map(viewers::names_line))
        .action(
            Button::new(id("leave"), "Leave")
                .small()
                .title(format!("Stop watching {name}'s screen"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.stop_watching(user, window, cx);
                })),
        )
        .control(div().flex().flex_1().min_w_0().children(figures))
        .control(volume)
        .controls(others_button)
        .control(own_window)
        .controls(chat_button)
        .control(full_button)
        .side(others.side(None, &Default::default()))
        .full(full)
        .rows_hidden(rows_hidden);
        if !full {
            return pane;
        }
        let this = cx.entity().downgrade();
        pane.on_rows_hover(move |on, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = this.full.as_mut() {
                    f.on_controls = on;
                    f.moved = Instant::now();
                }
                cx.notify();
            });
        })
    }

    /// `user`'s share as a small tile. One in its own window stays there:
    /// its tile is the bar alone.
    pub fn small_tile(
        &mut self,
        view: &View,
        user: u64,
        swap: Swap,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = name_of(view, user);
        let video = (self.popped_out() != Some(user)).then(|| {
            let picture = div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(self.picture(user, &name, true, cx))
                .into_any_element();
            (SMALL_VIDEO, picture)
        });
        SmallTile {
            key: format!("share-{user}"),
            icon: "cast",
            name: format!("{name}'s screen").into(),
            tip: None,
            video,
            extra: None,
            muted: quiet(view, user),
            swap,
            on_mute: Box::new(cx.listener(move |this, _, _, cx| {
                toggle_quiet(this.session.read(cx), user);
            })),
            leave: format!("Stop watching {name}'s screen"),
            on_leave: Box::new(cx.listener(move |this, _, window, cx| {
                this.stop_watching(user, window, cx);
            })),
        }
        .build()
    }

    /// The whole window as the share's pane; its rows hide after the
    /// pointer rests.
    pub fn full_view(
        &mut self,
        view: &View,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let user = self.full.as_ref()?.user;
        let frozen = self.session.read(cx).frozen.is_some();
        self.controls_drawn = self.full.as_ref().is_some_and(|f| f.controls(frozen));
        let name = name_of(view, user);
        let viewport = window.viewport_size();
        let width = viewport.width / theme::scaled(1., window) - 2. * pane::PADDING;
        let body = self
            .pane(view, user, true, Others::default(), width, window, cx)
            .build()
            .occlude()
            .track_focus(&self.focus)
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("{name}'s screen, full screen")))
            .w(viewport.width)
            .h(viewport.height)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "f" && !e.keystroke.modifiers.modified() {
                    this.leave_full(window, cx);
                    cx.stop_propagation();
                } else if let Some(f) = this.full.as_mut() {
                    f.moved = Instant::now();
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if let Some(f) = this.full.as_mut() {
                    f.moved = Instant::now();
                }
                cx.notify();
            }));
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(body))
                .priority(Z::Viewer.priority())
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Arc<RenderImage> {
        crate::video_frame(1, 1, vec![0, 0, 0, 255]).unwrap()
    }

    #[test]
    fn a_picture_too_large_to_draw_says_so() {
        let user = 9_000_003;
        arrived(user, 3840, 2160, vec![0; 3840 * 2160 * 4]);
        assert_eq!(
            waiting_text(user, "Sam"),
            "This screen share can't be shown. Its pictures are 3840 × 2160, larger than this app shows."
        );
        assert!(latest(user).is_none());
        set_failure(user, None);
    }

    #[test]
    fn a_share_that_cant_be_shown_says_why_instead_of_waiting() {
        let user = 9_000_002;
        assert_eq!(waiting_text(user, "Sam"), "Waiting for Sam's screen…");
        let before = generation();
        set_failure(user, Some("The video codec couldn't start: no library"));
        assert!(generation() > before);
        assert_eq!(
            waiting_text(user, "Sam"),
            "This screen share can't be shown. The video codec couldn't start: no library"
        );
        // A picture again: waiting for the next.
        set_failure(user, None);
        assert_eq!(waiting_text(user, "Sam"), "Waiting for Sam's screen…");
    }

    #[test]
    fn every_view_reads_the_newest_picture_without_taking_it() {
        let user = 9_000_001;
        let before = generation();
        let first = frame();
        put(user, first.clone());
        assert!(generation() > before);
        // Two readers (the stage and picture-in-picture) both see it.
        let (mut stage, mut pip) = (Drawn::default(), Drawn::default());
        assert!(Arc::ptr_eq(&stage.picture(user).unwrap(), &first));
        assert!(Arc::ptr_eq(&pip.picture(user).unwrap(), &first));
        // A newer one retires the old one in each reader's own window.
        let second = frame();
        put(user, second.clone());
        assert!(Arc::ptr_eq(&stage.picture(user).unwrap(), &second));
        assert_eq!(stage.retired.len(), 1);
        assert!(pip.retired.is_empty());
        assert!(Arc::ptr_eq(&pip.picture(user).unwrap(), &second));
        assert_eq!(pip.retired.len(), 1);
        // A share no longer shown lets go everywhere.
        keep_only(&[]);
        assert!(latest(user).is_none());
        stage.keep(&[]);
        assert!(stage.shown.is_empty());
    }
}
