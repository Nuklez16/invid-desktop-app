//! The screen shares in the channel you are in, above its chat (`Stage` in
//! `ChannelHeader.tsx`): one tile per share watched, each with its own
//! sound mute, viewer count, full screen and pop-out. The core and the
//! engine do all media work. The viewer decodes on its own thread and puts
//! its newest picture in a store any number of views read without taking
//! it: the stage, the full-screen view, picture-in-picture and the share
//! popover's preview.
use super::{pip::Pip, session::VoiceSession, viewers};
use crate::{
    theme::{self, Z},
    ui::{Button, Icon, IconButton, layers::Layer},
};
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, Entity, FocusHandle, FontWeight, IntoElement,
    ObjectFit, Pixels, Render, RenderImage, SharedString, Subscription, Task, Window, anchored,
    deferred, div, img, point, prelude::*, px,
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

/// How long full screen's controls stay after the pointer stops.
const CONTROLS_LINGER: Duration = Duration::from_millis(2500);

/// The dark caption under a tile's name and buttons.
const CAPTION: gpui::Rgba = gpui::Rgba {
    r: 0.043,
    g: 0.043,
    b: 0.047,
    a: 0.85,
};

// ---- The newest pictures ------------------------------------------------------

/// The newest picture of each share shown, by whose share it is. Writers
/// replace; readers clone the `Arc`, so nobody takes a picture from another.
fn store() -> &'static Mutex<HashMap<u64, Arc<RenderImage>>> {
    static ONE: OnceLock<Mutex<HashMap<u64, Arc<RenderImage>>>> = OnceLock::new();
    ONE.get_or_init(Default::default)
}

/// Grows with every picture stored, so a view can tell cheaply whether
/// anything new arrived since it last looked.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The newest picture of `user`'s share, if one was shown.
pub fn latest(user: u64) -> Option<Arc<RenderImage>> {
    store().lock().ok()?.get(&user).cloned()
}

/// The count of pictures stored so far.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Stores `frame` as `user`'s newest picture (previews put theirs here).
pub fn put(user: u64, frame: Arc<RenderImage>) {
    if let Ok(mut store) = store().lock() {
        store.insert(user, frame);
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Forgets the pictures of shares no longer shown.
fn keep_only(users: &[u64]) {
    if let Ok(mut store) = store().lock() {
        store.retain(|user, _| users.contains(user));
    }
    if let Ok(mut failures) = failures().lock() {
        failures.retain(|user, _| users.contains(user));
    }
}

/// Why a share watched can't be shown, by whose share it is: the engine's
/// viewer says so rather than leave its tile black.
fn failures() -> &'static Mutex<HashMap<u64, String>> {
    static ONE: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    ONE.get_or_init(Default::default)
}

/// Notes (or with `None`, clears) why `user`'s share can't be shown.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn set_failure(user: u64, why: Option<&str>) {
    if let Ok(mut failures) = failures().lock() {
        match why {
            Some(why) => failures.insert(user, format!("This screen share can't be shown. {why}")),
            None => failures.remove(&user),
        };
    }
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// What a tile without a picture says: why it can't show one, or that
/// it waits for the first.
pub fn waiting_text(user: u64, name: &str) -> String {
    let failed = failures().lock().ok().and_then(|f| f.get(&user).cloned());
    failed.unwrap_or_else(|| format!("Waiting for {name}'s screen…"))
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
    if let Some(v) = session.connected_view() {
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
    if let Some(v) = session.connected_view() {
        let mut audio = (*v.voice.audio).clone();
        audio.set_share_volume(user, volume);
        audio.quiet.users.remove(&user);
        if audio != *v.voice.audio {
            session.send(Command::Audio(audio));
        }
    }
}

/// The slider beside a stream's mute button: 0 to 200%.
fn volume_slider(
    id: impl Into<gpui::ElementId>,
    view: &View,
    user: u64,
    name: &str,
    width: f32,
    cx: &mut Context<Stage>,
) -> impl IntoElement {
    let level = if quiet(view, user) {
        0.
    } else {
        share_volume(view, user) * 100.
    };
    let stage = cx.entity().downgrade();
    div().flex_none().w(theme::sp(width)).child(
        crate::ui::Slider::new(id, level, 0., 200.)
            .step(5.)
            .track(gpui::rgb(0x5f5f66))
            .label(format!("Volume of {name}'s stream"))
            .on_change(move |v, _, cx| {
                if let Some(stage) = stage.upgrade() {
                    set_share_volume(stage.read(cx).session.read(cx), user, v / 100.);
                }
            }),
    )
}

/// A person's name, from the members connected.
pub fn name_of(view: &View, user: u64) -> String {
    (view.members.iter())
        .find(|m| m.id == user)
        .map_or_else(|| format!("#{user}"), |m| m.username.clone())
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

/// One share filling the window: only the video, letterboxed on black,
/// under controls that hide while the pointer rests.
struct FullScreen {
    user: u64,
    /// Escape closes it, as the newest layer.
    layer: Layer,
    /// The window went full screen for this, so leaving undoes it. A
    /// window already full screen stays so.
    made: bool,
    /// When the pointer last moved over it.
    moved: Instant,
    /// The pointer is over the controls, which keeps them.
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
    /// Whether full screen's controls showed at the last draw.
    controls_drawn: bool,
    /// The full-screen view's focus, for F and Escape.
    focus: FocusHandle,
    /// The share in its own small window, and the window this stage is in.
    pip: Option<(Pip, AnyWindowHandle)>,
    /// The tile under the pointer, which shows its Stop watching button.
    hovered: Option<u64>,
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
            hovered: None,
            poll: None,
            seen: 0,
            _observe: observe,
        }
    }

    /// Redraws when a new picture arrives, and when full screen's controls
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
                    if now != stage.seen || controls != stage.controls_drawn {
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
        self.close_pip_of(user, cx);
        let first = self
            .session
            .read(cx)
            .connected_view()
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

    /// Back to the stage, and the window as it was before.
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

    /// Whose share is in picture-in-picture, if any.
    /// As if the pointer were over `user`'s tile, for previews.
    pub fn point_at(&mut self, user: u64) {
        self.hovered = Some(user);
    }

    pub fn popped_out(&self) -> Option<u64> {
        self.pip.as_ref().map(|(p, _)| p.user)
    }

    /// Moves `user`'s share into its own small window that stays on top.
    /// It stays watched; the stage shows a placeholder meanwhile.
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

    /// Picture-in-picture's "Return to app": the share back on the stage,
    /// and this window in front.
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

    /// Ends full screen and picture-in-picture for shares no longer shown:
    /// the share ended, watching stopped, or the channel or server was left.
    fn settle(&mut self, watched: &[u64], window: &mut Window, cx: &mut Context<Self>) {
        if self
            .full
            .as_ref()
            .is_some_and(|f| !watched.contains(&f.user))
        {
            let this = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |stage, cx| stage.leave_full(window, cx));
            });
        }
        if let Some(user) = self.popped_out().filter(|u| !watched.contains(u)) {
            self.close_pip_of(user, cx);
        }
    }

    /// The whole window as the share: the video letterboxed on black, and
    /// controls that hide after the pointer rests.
    fn full_view(
        &mut self,
        view: &View,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let user = self.full.as_ref()?.user;
        let frozen = self.session.read(cx).frozen.is_some();
        let controls = self.full.as_ref().is_some_and(|f| f.controls(frozen));
        self.controls_drawn = controls;
        let name = name_of(view, user);
        let picture = self.drawn.picture(user);
        let quiet = quiet(view, user);
        let names = viewers::watching(view, user);
        let viewport = window.viewport_size();
        let bar = div()
            .id("vfull-controls")
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .gap(theme::sp(12.))
            .px(theme::sp(20.))
            .py(theme::sp(14.))
            .bg(theme::VIDEO_SHADE)
            .role(gpui::Role::Toolbar)
            .aria_label(SharedString::from(format!("{name}'s screen")))
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                if let Some(f) = this.full.as_mut() {
                    f.on_controls = *on;
                    f.moved = Instant::now();
                }
                cx.notify();
            }))
            // A click on the controls isn't a click on the video.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(Icon::new("cast").size(theme::sp(18.)).color(theme::TEXT))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::TEXT_BODY)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::TEXT)
                    .child(format!("{name}'s screen")),
            )
            .children(viewers::on_video("vfull-viewers", names.as_deref()))
            .child(div().flex_1())
            .child(
                IconButton::new(
                    "vfull-mute",
                    if quiet { "volume_off" } else { "volume_up" },
                    if quiet {
                        format!("Unmute {name}'s stream")
                    } else {
                        format!("Mute {name}'s stream")
                    },
                )
                .medium()
                .pressed(quiet)
                .color(theme::colour(theme::TEXT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    toggle_quiet(this.session.read(cx), user);
                })),
            )
            .child(volume_slider("vfull-volume", view, user, &name, 96., cx))
            .child(
                IconButton::new(
                    "vfull-pip",
                    "picture_in_picture_alt",
                    "Pop out into picture-in-picture",
                )
                .medium()
                .color(theme::colour(theme::TEXT))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.pop_out(user, window, cx);
                })),
            )
            .child(
                IconButton::new("vfull-exit", "fullscreen_exit", "Exit full screen")
                    .medium()
                    .title("Exit full screen (Esc)")
                    .color(theme::colour(theme::TEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.leave_full(window, cx))),
            );
        let body = div()
            .id("vfull")
            .occlude()
            .track_focus(&self.focus)
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("{name}'s screen, full screen")))
            .relative()
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(theme::VIDEO_BACKDROP)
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
            }))
            .on_click(cx.listener(|this, e: &gpui::ClickEvent, window, cx| {
                if e.click_count() == 2 {
                    this.leave_full(window, cx);
                }
            }))
            .child(match picture {
                // The controls lie along the video's bottom edge, over it,
                // wherever letterboxing puts that edge.
                Some(p) => {
                    let (w, h) = fitted(p.size(0), viewport);
                    div()
                        .relative()
                        .flex_none()
                        .w(w)
                        .h(h)
                        .child(img(p).size_full().object_fit(ObjectFit::Fill))
                        .when(controls, |d| d.child(bar))
                        .into_any_element()
                }
                None => div()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(theme::TEXT_BODY)
                    .text_color(theme::TEXT_3)
                    .child(waiting_text(user, &name))
                    .when(controls, |d| d.child(bar))
                    .into_any_element(),
            });
        Some(
            deferred(anchored().position(point(px(0.), px(0.))).child(body))
                .priority(Z::Viewer.priority())
                .into_any_element(),
        )
    }
}

/// The size a picture of `size` is drawn at to fill as much of `room` as
/// it can without cropping or stretching.
fn fitted(size: gpui::Size<gpui::DevicePixels>, room: gpui::Size<Pixels>) -> (Pixels, Pixels) {
    let (w, h) = (size.width.0.max(1) as f32, size.height.0.max(1) as f32);
    let (rw, rh) = (f32::from(room.width), f32::from(room.height));
    let scale = (rw / w).min(rh / h);
    (px(w * scale), px(h * scale))
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.sweep(window);
        let Some(view) = self.session.read(cx).connected_view().cloned() else {
            self.poll = None;
            self.settle(&[], window, cx);
            self.drawn.keep(&[]);
            return div().into_any_element();
        };
        let share = &view.voice.share;
        let in_channel = view.voice.channel.is_some();
        let me = view.board.standing.me;
        let watched = if in_channel {
            watched(&view)
        } else {
            Vec::new()
        };
        self.settle(&watched, window, cx);
        // Your own preview stays for the share popover.
        keep_only(&[watched.as_slice(), &[me]].concat());
        self.drawn.keep(&watched);
        let sharers: Vec<(u64, String)> = (share.sharers.iter())
            .filter(|u| **u != me)
            .map(|u| (*u, name_of(&view, *u)))
            .collect();
        if !in_channel || (sharers.is_empty() && watched.is_empty()) {
            self.poll = None;
            return div().into_any_element();
        }
        if !watched.is_empty() {
            self.follow(cx);
        } else {
            self.poll = None;
        }
        let full_view = self.full_view(&view, window, cx);
        // `.stage`: equal columns, at most 55% of the column; a tile's
        // video at most 46% of the window's height.
        // In 100% pixels, as the sizes below are written.
        let viewport =
            f32::from(window.viewport_size().height) / theme::scaled(1., window).as_f32();
        let column = (viewport - 64. - 72.).max(120.);
        let cap = (column * 0.55 - 24.).min(viewport * 0.46).max(80.) - 2.;
        let mut row = div()
            .flex()
            .flex_none()
            .gap(theme::sp(8.))
            .px(theme::sp(16.))
            .py(theme::sp(12.))
            .border_b_1()
            .border_color(theme::BORDER)
            .bg(theme::SUNKEN)
            .id("vrole-2-197")
            .role(gpui::Role::Region)
            .aria_label("Screen shares");
        let first = share.watching;
        let full = self.full.as_ref().map(|f| f.user);
        let popped = self.popped_out();
        let hovered = self.hovered;
        for user in watched.iter().copied() {
            let name = name_of(&view, user);
            let in_pip = popped == Some(user);
            let picture = if in_pip {
                None
            } else {
                self.drawn.picture(user)
            };
            let quiet = quiet(&view, user);
            let is_first = first == Some(user);
            let names = viewers::watching(&view, user);
            // How it arrives here, from the engine's figures each second.
            let arriving = share.arriving.get(&user).filter(|_| !in_pip).map(|a| {
                (
                    super::share::arriving_text(a),
                    super::share::arriving_poor(a),
                )
            });
            let focus = crate::ui::focus::handle(("vstage-focus", user as usize), window, cx);
            let ring = crate::ui::focus::visible(&focus, window);
            let tile_focus = focus.clone();
            let video = div()
                .flex_1()
                .flex()
                .items_start()
                .justify_center()
                .map(|d| match (in_pip, picture) {
                    (true, _) => d.items_center().child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(theme::sp(8.))
                            .p(theme::sp(12.))
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(
                                Icon::new("picture_in_picture_alt")
                                    .size(theme::sp(28.))
                                    .color(theme::TEXT_3),
                            )
                            .child("Watching in picture-in-picture")
                            .child(
                                Button::new(("vstage-return", user as usize), "Show here")
                                    .small()
                                    .on_click(
                                        cx.listener(|this, _, _, cx| this.return_from_pip(cx)),
                                    ),
                            ),
                    ),
                    (false, Some(p)) => d
                        .items_center()
                        .child(img(p).size_full().object_fit(ObjectFit::Contain)),
                    (false, None) => d
                        .p(theme::sp(12.))
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(waiting_text(user, &name)),
                });
            let caption = div()
                .absolute()
                .left(theme::sp(8.))
                .bottom(theme::sp(8.))
                .flex()
                .items_center()
                .gap(theme::sp(6.))
                .pl(theme::sp(8.))
                .pr(theme::sp(4.))
                .py(theme::sp(2.))
                .rounded(theme::RADIUS_CONTROL)
                .bg(CAPTION)
                .text_size(theme::TEXT_META)
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new("cast").size(theme::sp(16.)).color(theme::TEXT))
                .child(format!("{name}'s screen"))
                .children(viewers::on_video(
                    ("vstage-viewers", user as usize),
                    names.as_deref(),
                ))
                .when_some(arriving, |d, (figures, poor)| {
                    d.child(
                        div()
                            .id(("vstage-arriving", user as usize))
                            .flex_none()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(if poor { theme::WARN } else { theme::TEXT_2 })
                            .role(gpui::Role::Status)
                            .aria_label(SharedString::from(format!("Arriving at {figures}")))
                            .child(figures),
                    )
                })
                .child(
                    IconButton::new(
                        ("vstage-mute", user as usize),
                        if quiet { "volume_off" } else { "volume_up" },
                        if quiet {
                            format!("Unmute {name}'s stream")
                        } else {
                            format!("Mute {name}'s stream")
                        },
                    )
                    // 1.0.0 styled `.is-off` only in the voice bar: here
                    // the icon alone says it.
                    .pressed(quiet)
                    .title(if quiet {
                        "Unmute this stream's sound"
                    } else {
                        "Mute this stream's sound, for you only"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        toggle_quiet(this.session.read(cx), user);
                    })),
                )
                // While the tile is pointed at or focused, so small tiles
                // keep their caption short.
                .when(hovered == Some(user) || ring, |d| {
                    d.child(volume_slider(
                        ("vstage-volume", user as usize),
                        &view,
                        user,
                        &name,
                        72.,
                        cx,
                    ))
                })
                .child(
                    IconButton::new(
                        ("vstage-pip", user as usize),
                        "picture_in_picture_alt",
                        if in_pip {
                            format!("Show {name}'s screen here")
                        } else {
                            format!("Pop out {name}'s screen")
                        },
                    )
                    .pressed(in_pip)
                    .title(if in_pip {
                        "Back from picture-in-picture"
                    } else {
                        "Picture-in-picture: a small window that stays on top"
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.popped_out() == Some(user) {
                            this.return_from_pip(cx);
                        } else {
                            this.pop_out(user, window, cx);
                        }
                    })),
                )
                .child(
                    IconButton::new(
                        ("vstage-full", user as usize),
                        if full == Some(user) {
                            "fullscreen_exit"
                        } else {
                            "fullscreen"
                        },
                        if full == Some(user) {
                            "Exit full screen".to_string()
                        } else {
                            format!("Watch {name}'s screen full screen")
                        },
                    )
                    .title("Full screen (F)")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_full(user, window, cx);
                    })),
                );
            let tile = div()
                .id(("vstage-tile", user as usize))
                .track_focus(&focus)
                .role(gpui::Role::Group)
                .aria_label(SharedString::from(format!("{name}'s screen")))
                .relative()
                .flex()
                .flex_1()
                .min_w_0()
                .h(theme::sp(cap))
                .rounded(theme::RADIUS_PANEL)
                .border_1()
                .border_color(if ring {
                    theme::ACCENT
                } else {
                    theme::CONTROL_BORDER
                })
                .overflow_hidden()
                .bg(gpui::black())
                .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                    this.hovered = if *on {
                        Some(user)
                    } else {
                        this.hovered.filter(|u| *u != user)
                    };
                    cx.notify();
                }))
                // F, or a double click, fills the window with this share.
                .on_key_down(
                    cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                        if e.keystroke.key == "f" && !e.keystroke.modifiers.modified() && !in_pip {
                            this.enter_full(user, window, cx);
                            cx.stop_propagation();
                        }
                    }),
                )
                .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                    if e.click_count() == 2 && this.popped_out() != Some(user) {
                        this.enter_full(user, window, cx);
                    } else {
                        // So F reaches it.
                        window.focus(&tile_focus, cx);
                    }
                }))
                .child(video)
                .child(caption)
                .when(hovered == Some(user), |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(theme::sp(8.))
                            .right(theme::sp(8.))
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(CAPTION)
                            .child(
                                IconButton::new(
                                    ("vstage-close", user as usize),
                                    "close",
                                    format!("Stop watching {name}'s screen"),
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.stop_watching(user, window, cx);
                                    },
                                )),
                            ),
                    )
                });
            row = row.child(tile);
            let _ = is_first;
        }
        // Shares not watched yet.
        let waiting: Vec<&(u64, String)> = sharers
            .iter()
            .filter(|(u, _)| !watched.contains(u))
            .collect();
        if !waiting.is_empty() {
            let max = invid_core::share::MAX_TILES;
            let room = watched.len() < max;
            let mut list = div().flex().flex_col().gap(theme::sp(6.)).justify_center();
            for (user, name) in waiting {
                let user = *user;
                let none_yet = watched.is_empty();
                list = list.child(
                    Button::new(
                        ("vstage-watch", user as usize),
                        format!("Watch {name}'s screen"),
                    )
                    .small()
                    .icon("cast")
                    .disabled(!room)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.watch(user, true, none_yet, cx)),
                    ),
                );
            }
            row = row.child(list);
        }
        row.children(full_view).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Arc<RenderImage> {
        crate::video_frame(1, 1, vec![0, 0, 0, 255]).unwrap()
    }

    #[test]
    fn full_screen_video_fills_the_window_without_cropping() {
        let room = gpui::size(px(1280.), px(800.));
        let wide = gpui::size(gpui::DevicePixels(1920), gpui::DevicePixels(1080));
        assert_eq!(fitted(wide, room), (px(1280.), px(720.)));
        let tall = gpui::size(gpui::DevicePixels(1000), gpui::DevicePixels(1000));
        assert_eq!(fitted(tall, room), (px(800.), px(800.)));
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
