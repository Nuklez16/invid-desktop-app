//! A video attachment played in the chat, as 1.0.0's `<video controls
//! preload="metadata">` in `.vattach--video` (media.css): at most 480 × 320
//! on black inside a bordered figure, with the file's name and size under
//! it. The controls follow Chromium's own player (which 1.0.0 showed) in
//! the app's colours: a big play button on the poster, then play/pause,
//! time, volume and mute, Save and full screen, over a timeline.
//!
//! The core (`invid_core::video`) decodes; this view only shows its newest
//! frame, freeing each old one from the atlas. Files the player cannot play
//! (WebM, HEVC, 4K, damaged…) show the Save card instead.
//!
//! Keys, with the player focused: Space or K play and pause, ← and → move
//! 5 s, J and L 10 s, Home and End, ↑ and ↓ the volume, M mute, F full
//! screen; Escape leaves full screen.
use crate::theme::{self, Z, sp};
use crate::ui::{Button, Icon, IconButton, Slider, focus, layers::Layer};
use gpui::{
    AnyElement, App, AppContext, Context, ElementId, Entity, FocusHandle, FontWeight, Global,
    IntoElement, KeyDownEvent, ObjectFit, ParentElement, Render, RenderImage, RenderOnce,
    SharedString, Styled, Task, WeakEntity, Window, anchored, deferred, div, img, point,
    prelude::*, px, relative,
};
use invid_core::video::{self, Frame, Info, Options, Player, Refusal, Sound, Status};
use std::{
    cell::Cell,
    collections::HashMap,
    future::Future,
    pin::Pin,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// 1.0.0's largest video in the chat.
const MAX_W: f32 = 480.;
const MAX_H: f32 = 320.;
/// Narrower videos are letterboxed so the controls fit.
const MIN_W: f32 = 240.;
/// Not drawn for this long while playing: paused.
const PAUSE_UNSEEN: Duration = Duration::from_secs(1);
/// Not drawn for this long: dropped, ending its threads.
const DROP_UNSEEN: Duration = Duration::from_secs(30);
/// The controls hide this long after the pointer stops, while playing.
const CONTROLS_LINGER: Duration = Duration::from_millis(2500);

/// Where the bytes come from and how to play them.
pub struct Opening {
    pub bytes: Pin<Box<dyn Future<Output = Result<video::Bytes, String>>>>,
    pub options: Options,
}

type Open = Rc<dyn Fn(&mut App) -> Opening>;
type Save = Rc<dyn Fn(&mut App)>;

/// A video in the chat: keeps its player across frames, and drops it once
/// it has not been drawn for a while (scrolled away, or its channel left).
#[derive(IntoElement)]
pub struct InlineVideo {
    id: ElementId,
    name: SharedString,
    size: u64,
    open: Open,
    save: Save,
}

impl InlineVideo {
    /// `open` is called once, when the video first shows: it fetches the
    /// decrypted bytes and names the output device and codec folder.
    /// `save` asks where to save the file.
    pub fn new(
        id: impl Into<ElementId>,
        name: impl Into<SharedString>,
        size: u64,
        open: impl Fn(&mut App) -> Opening + 'static,
        save: impl Fn(&mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            size,
            open: Rc::new(open),
            save: Rc::new(save),
        }
    }
}

/// The players shown recently, by element id.
#[derive(Default)]
struct Players(HashMap<ElementId, (Entity<VideoPlayer>, Rc<Cell<Instant>>)>);
impl Global for Players {}

impl RenderOnce for InlineVideo {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let known = cx
            .default_global::<Players>()
            .0
            .get(&self.id)
            .map(|(e, drawn)| (e.clone(), drawn.clone()));
        let (player, drawn) = match known {
            Some(p) => p,
            None => {
                let drawn = Rc::new(Cell::new(Instant::now()));
                let (id, open, save) = (self.id.clone(), self.open.clone(), self.save.clone());
                let (name, size, seen) = (self.name.clone(), self.size, drawn.clone());
                let player =
                    cx.new(|cx| VideoPlayer::open(name, size, open, save, Some((id, seen)), cx));
                cx.default_global::<Players>()
                    .0
                    .insert(self.id.clone(), (player.clone(), drawn.clone()));
                (player, drawn)
            }
        };
        drawn.set(Instant::now());
        player
    }
}

enum Phase {
    /// Fetching the bytes.
    Fetching(#[allow(dead_code)] Task<()>),
    /// Getting the codec and the first picture.
    Opening(Player),
    Ready(Player),
    /// A preview: a fixed picture, as if at `position`.
    Still {
        playing: bool,
        position: f64,
    },
    /// Not playable here: the Save card.
    Failed(Option<Refusal>),
}

pub struct VideoPlayer {
    name: SharedString,
    size: u64,
    save: Save,
    phase: Phase,
    info: Option<Info>,
    picture: Option<Arc<RenderImage>>,
    /// Pictures replaced since the last draw, to free from the atlas.
    retired: Vec<Arc<RenderImage>>,
    volume: f32,
    muted: bool,
    fullscreen: Option<Layer>,
    /// Full screen made the window full screen, so leaving it restores it.
    made_fullscreen: bool,
    focus: FocusHandle,
    hovered: bool,
    volume_hovered: bool,
    moved: Instant,
    /// What the last draw showed, to redraw only on a change.
    shown: (i64, bool, bool),
    /// The registry key and last draw, for players shown in the chat.
    slot: Option<(ElementId, Rc<Cell<Instant>>)>,
    _tick: Option<Task<()>>,
}

impl VideoPlayer {
    fn base(name: SharedString, size: u64, save: Save, phase: Phase, cx: &mut App) -> Self {
        Self {
            name,
            size,
            save,
            phase,
            info: None,
            picture: None,
            retired: Vec::new(),
            volume: 1.,
            muted: false,
            fullscreen: None,
            made_fullscreen: false,
            focus: cx.focus_handle().tab_stop(true),
            hovered: false,
            volume_hovered: false,
            moved: Instant::now(),
            shown: (-1, false, false),
            slot: None,
            _tick: None,
        }
    }

    /// Fetches the bytes, then decodes the poster. No autoplay.
    fn open(
        name: SharedString,
        size: u64,
        open: Open,
        save: Save,
        slot: Option<(ElementId, Rc<Cell<Instant>>)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let opening = open(cx);
        let options = opening.options;
        let fetch = cx.spawn(async move |this: WeakEntity<Self>, cx| {
            let bytes = opening.bytes.await;
            let _ = this.update(cx, move |p, cx| {
                match bytes {
                    Ok(bytes) => {
                        let options = Options {
                            volume: p.volume,
                            muted: p.muted,
                            ..options
                        };
                        p.phase = Phase::Opening(Player::open(bytes, options));
                        p.start_ticking(cx);
                    }
                    Err(_) => p.phase = Phase::Failed(None),
                }
                cx.notify();
            });
        });
        let mut this = Self::base(name, size, save, Phase::Fetching(fetch), cx);
        this.slot = slot;
        this
    }

    /// A player for previews: a still picture shown as a poster, playing or
    /// paused at `position`.
    pub fn still(
        name: impl Into<SharedString>,
        size: u64,
        frame: Frame,
        info: Info,
        playing: bool,
        position: f64,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::base(
            name.into(),
            size,
            Rc::new(|_| {}),
            Phase::Still { playing, position },
            cx,
        );
        this.picture = picture(frame);
        this.info = Some(info);
        // A preview shows its controls as if the pointer were over it.
        this.hovered = playing;
        this
    }

    /// The Save card, as a file the player refuses shows it.
    pub fn refused(
        name: impl Into<SharedString>,
        size: u64,
        save: impl Fn(&mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::base(
            name.into(),
            size,
            Rc::new(save),
            Phase::Failed(Some(Refusal::Codec)),
            cx,
        )
    }

    fn start_ticking(&mut self, cx: &mut Context<Self>) {
        self._tick = Some(cx.spawn(async move |this: WeakEntity<Self>, cx| {
            loop {
                let Ok((wait, drop_me)) = this.update(cx, |p, cx| p.tick(cx)) else {
                    break;
                };
                if let Some(id) = drop_me {
                    // Its last draw was long ago: let it go.
                    cx.update(|cx| {
                        cx.default_global::<Players>().0.remove(&id);
                    });
                    break;
                }
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    /// Takes a new frame or status; how long until the next look, and the
    /// key to drop it by once it has gone unseen.
    fn tick(&mut self, cx: &mut Context<Self>) -> (Duration, Option<ElementId>) {
        let unseen = self
            .slot
            .as_ref()
            .map_or(Duration::ZERO, |(_, drawn)| drawn.get().elapsed());
        if unseen > DROP_UNSEEN {
            if let Phase::Ready(p) | Phase::Opening(p) = &self.phase {
                p.pause();
            }
            return (Duration::ZERO, self.slot.as_ref().map(|(id, _)| id.clone()));
        }
        match &self.phase {
            Phase::Opening(player) => match player.status() {
                Status::Loading => {}
                Status::Ready => {
                    self.info = player.info();
                    if let Some(poster) = player.take_poster() {
                        self.show(poster);
                    }
                    let Phase::Opening(player) =
                        std::mem::replace(&mut self.phase, Phase::Failed(None))
                    else {
                        unreachable!()
                    };
                    self.phase = Phase::Ready(player);
                    cx.notify();
                }
                Status::Failed(reason) => {
                    self.phase = Phase::Failed(Some(reason));
                    self.leave_fullscreen_later(cx);
                    cx.notify();
                }
            },
            Phase::Ready(player) => {
                if unseen > PAUSE_UNSEEN && player.playing() && self.fullscreen.is_none() {
                    player.pause();
                }
                let frame = player.take_frame();
                let state = (
                    player.position().floor() as i64,
                    player.playing(),
                    player.ended(),
                );
                let lingering = self.hovered
                    && self.moved.elapsed() < CONTROLS_LINGER + Duration::from_millis(100);
                if let Some(frame) = frame {
                    self.show(frame);
                    cx.notify();
                } else if state != self.shown || lingering {
                    cx.notify();
                }
                self.shown = state;
                let wait = if state.1 { 8 } else { 100 };
                return (Duration::from_millis(wait), None);
            }
            _ => {}
        }
        (Duration::from_millis(50), None)
    }

    fn show(&mut self, frame: Frame) {
        if let Some(new) = picture(frame) {
            self.retired.extend(self.picture.replace(new));
        }
    }

    fn player(&self) -> Option<&Player> {
        match &self.phase {
            Phase::Ready(p) => Some(p),
            _ => None,
        }
    }

    fn playing(&self) -> bool {
        match &self.phase {
            Phase::Ready(p) => p.playing(),
            Phase::Still { playing, .. } => *playing,
            _ => false,
        }
    }

    fn position(&self) -> f64 {
        match &self.phase {
            Phase::Ready(p) => p.position(),
            Phase::Still { position, .. } => *position,
            _ => 0.,
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.player() {
            if p.playing() {
                p.pause();
            } else {
                p.play();
            }
        }
        self.moved = Instant::now();
        cx.notify();
    }

    fn seek_by(&mut self, seconds: f64, cx: &mut Context<Self>) {
        if let Some(p) = self.player() {
            p.seek(p.position() + seconds);
        }
        cx.notify();
    }

    fn seek_to(&mut self, seconds: f64, cx: &mut Context<Self>) {
        if let Some(p) = self.player() {
            p.seek(seconds);
        }
        cx.notify();
    }

    fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume.clamp(0., 1.);
        self.muted = self.volume == 0.;
        if let Some(p) = self.player() {
            p.set_volume(self.volume);
            p.set_muted(self.muted);
        }
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if !self.muted && self.volume == 0. {
            self.volume = 1.;
        }
        if let Some(p) = self.player() {
            p.set_volume(self.volume);
            p.set_muted(self.muted);
        }
        cx.notify();
    }

    fn toggle_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fullscreen.is_some() {
            self.leave_fullscreen(window, cx);
            return;
        }
        let this = cx.entity().downgrade();
        let layer = Layer::open(
            Z::Viewer,
            Some(&self.focus),
            window,
            cx,
            move |window, cx| {
                let _ = this.update(cx, |p, cx| p.leave_fullscreen(window, cx));
            },
        );
        self.fullscreen = Some(layer);
        self.made_fullscreen = !window.is_fullscreen();
        if self.made_fullscreen {
            window.toggle_fullscreen();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn leave_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(layer) = self.fullscreen.take() {
            layer.close(window, cx);
        }
        if std::mem::take(&mut self.made_fullscreen) && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        cx.notify();
    }

    /// From a tick, which has no window: leaves at the next draw.
    fn leave_fullscreen_later(&mut self, cx: &mut Context<Self>) {
        if self.fullscreen.is_some() {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                if let Some(window) = cx.active_window() {
                    let _ = window.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |p, cx| p.leave_fullscreen(window, cx));
                    });
                }
            });
        }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.player().is_none() {
            return;
        }
        // Space (and Enter) on the focused player arrive as a click, which
        // plays and pauses; on a focused button they press the button.
        match event.keystroke.key.as_str() {
            "k" => self.toggle(cx),
            "left" => self.seek_by(-5., cx),
            "right" => self.seek_by(5., cx),
            "j" => self.seek_by(-10., cx),
            "l" => self.seek_by(10., cx),
            "home" => self.seek_to(0., cx),
            "end" => self.seek_to(f64::MAX, cx),
            "up" => self.set_volume(self.volume + 0.1, cx),
            "down" => self.set_volume(self.volume - 0.1, cx),
            "m" => self.toggle_mute(cx),
            "f" => self.toggle_fullscreen(window, cx),
            _ => return,
        }
        self.moved = Instant::now();
        cx.stop_propagation();
    }

    /// The video's box in the chat, at 100% scale: 1.0.0's limits, at
    /// least wide enough for the controls.
    fn inline_size(&self) -> (f32, f32) {
        let Some(info) = &self.info else {
            return (MIN_W, MIN_W * 9. / 16.);
        };
        let aspect = info.aspect.max(0.05);
        let mut w = (info.width as f32).min(MAX_W);
        let mut h = w / aspect;
        if h > MAX_H {
            h = MAX_H;
            w = h * aspect;
        }
        (w.max(MIN_W).round(), h.max(1.).round())
    }

    /// The picture with its controls, `w` × `h` (100% pixels).
    fn stage(
        &mut self,
        w: f32,
        h: f32,
        full: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(p) = self.player() {
            let device = window.rem_size().as_f32() / theme::REM * window.scale_factor();
            p.set_target((w * device) as u32, (h * device) as u32);
        }
        let playing = self.playing();
        let ended = matches!(&self.phase, Phase::Ready(p) if p.ended());
        let duration = self.info.as_ref().map_or(0., |i| i.duration);
        let position = self.position();
        let at_start = position <= 0.;
        let controls = !playing
            || self.volume_hovered
            || self.focus.contains_focused(window, cx)
            || (self.hovered && self.moved.elapsed() < CONTROLS_LINGER);
        let ring = focus::visible(&self.focus, window);
        let fit = match &self.info {
            // The box has the video's shape: fill it, which also applies
            // a pixel aspect.
            Some(i) if ((w / h) - i.aspect).abs() < 0.02 => ObjectFit::Fill,
            _ => ObjectFit::Contain,
        };
        let id = if full { "video-full" } else { "video-inline" };
        let white = theme::colour(theme::TEXT);
        div()
            .id(id)
            .track_focus(&self.focus)
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!("Video: {}", self.name)))
            .relative()
            .w(sp(w))
            .h(sp(h))
            .when(!full, |d| d.max_w_full())
            .bg(theme::VIDEO_BACKDROP)
            .overflow_hidden()
            .on_key_down(cx.listener(Self::key))
            .on_hover(cx.listener(|p, hovered: &bool, _, cx| {
                p.hovered = *hovered;
                p.moved = Instant::now();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|p, _, _, cx| {
                p.moved = Instant::now();
                if p.playing() {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(|p, e: &gpui::ClickEvent, window, cx| {
                // A click on the picture plays and pauses; a double click
                // goes full screen, as in Chromium.
                if e.click_count() == 2 {
                    p.toggle_fullscreen(window, cx);
                } else {
                    p.toggle(cx);
                }
                window.focus(&p.focus, cx);
            }))
            .children(
                self.picture
                    .clone()
                    .map(|pic| img(pic).size_full().object_fit(fit).into_any_element()),
            )
            // The big play button on the poster, and replay at the end.
            .when(!playing && (at_start || ended), |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .size(sp(56.))
                                .rounded(theme::RADIUS_PILL)
                                .bg(theme::VIDEO_SHADE)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    Icon::new(if ended { "restart_alt" } else { "play_arrow" })
                                        .fill(true)
                                        .size(sp(32.))
                                        .color(white),
                                ),
                        ),
                )
            })
            .when(controls, |d| {
                d.child(self.controls(duration, position, playing, ended, full, cx))
            })
            .when(ring, |d| {
                d.child(focus::outline(theme::RADIUS_PANEL, sp(-2.)))
            })
            .into_any_element()
    }

    fn controls(
        &self,
        duration: f64,
        position: f64,
        playing: bool,
        ended: bool,
        full: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let white = theme::colour(theme::TEXT);
        let silent = self.info.as_ref().is_some_and(|i| i.sound != Sound::Plays);
        let muted = self.muted || self.volume == 0. || silent;
        let step = (duration / 200.).clamp(1. / 30., 5.) as f32;
        let suffix = if full { "-full" } else { "" };
        let button = |id: &str, icon: &'static str, label: &'static str| {
            IconButton::new(SharedString::from(format!("{id}{suffix}")), icon, label)
                .medium()
                .icon_size(sp(24.))
                .fill(true)
                .color(white)
        };
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .px(sp(8.))
            .pb(sp(4.))
            .pt(sp(16.))
            .bg(gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(theme::colour(theme::VIDEO_SHADE_CLEAR), 0.),
                gpui::linear_color_stop(theme::colour(theme::VIDEO_SHADE), 1.),
            ))
            // Clicks on the controls do not reach the picture.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(2.))
                    .child(
                        button(
                            "video-play",
                            if playing {
                                "pause"
                            } else if ended {
                                "restart_alt"
                            } else {
                                "play_arrow"
                            },
                            if playing {
                                "Pause (k)"
                            } else if ended {
                                "Replay (k)"
                            } else {
                                "Play (k)"
                            },
                        )
                        .on_click(cx.listener(|p, _, _, cx| p.toggle(cx))),
                    )
                    .child(
                        div()
                            .px(sp(6.))
                            .text_size(theme::TEXT_CONTROL)
                            .line_height(relative(1.))
                            .text_color(theme::TEXT)
                            .whitespace_nowrap()
                            .child(format!("{} / {}", clock(position), clock(duration))),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(SharedString::from(format!("video-volume{suffix}")))
                            .flex()
                            .items_center()
                            .gap(sp(4.))
                            .on_hover(cx.listener(|p, hovered: &bool, _, cx| {
                                p.volume_hovered = *hovered;
                                cx.notify();
                            }))
                            .when(self.volume_hovered && !silent, |d| {
                                d.child(
                                    div().w(sp(64.)).child(
                                        Slider::new(
                                            SharedString::from(format!("video-level{suffix}")),
                                            if self.muted { 0. } else { self.volume },
                                            0.,
                                            1.,
                                        )
                                        .step(0.05)
                                        .label("Volume")
                                        .on_change({
                                            let this = cx.entity().downgrade();
                                            move |v, _, cx| {
                                                let _ =
                                                    this.update(cx, |p, cx| p.set_volume(v, cx));
                                            }
                                        }),
                                    ),
                                )
                            })
                            .child(
                                button(
                                    "video-mute",
                                    if muted { "volume_off" } else { "volume_up" },
                                    if silent {
                                        "This video's sound can't be played"
                                    } else if muted {
                                        "Unmute (m)"
                                    } else {
                                        "Mute (m)"
                                    },
                                )
                                .on_click(cx.listener(|p, _, _, cx| p.toggle_mute(cx))),
                            ),
                    )
                    .child({
                        let save = self.save.clone();
                        button("video-save", "download", "Save").on_click(move |_, _, cx| save(cx))
                    })
                    .child(
                        button(
                            "video-full",
                            if full {
                                "fullscreen_exit"
                            } else {
                                "fullscreen"
                            },
                            if full {
                                "Exit full screen (f)"
                            } else {
                                "Full screen (f)"
                            },
                        )
                        .on_click(cx.listener(|p, _, window, cx| p.toggle_fullscreen(window, cx))),
                    ),
            )
            .child(
                div().px(sp(4.)).child(
                    Slider::new(
                        SharedString::from(format!("video-time{suffix}")),
                        position as f32,
                        0.,
                        duration.max(0.001) as f32,
                    )
                    .step(step)
                    .label("Video position")
                    .on_change({
                        let this = cx.entity().downgrade();
                        move |v, _, cx| {
                            let _ = this.update(cx, |p, cx| p.seek_to(f64::from(v), cx));
                        }
                    }),
                ),
            )
            .into_any_element()
    }

    /// The Save card: the film icon, name, size and Save (the same card the
    /// chat shows for video it does not play).
    fn card(&self, reason: Option<Refusal>) -> AnyElement {
        let save = self.save.clone();
        div()
            .flex()
            .items_center()
            .gap(sp(10.))
            .w(sp(400.))
            .max_w_full()
            .p(sp(10.))
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .child(Icon::new("movie").size(sp(24.)).color(theme::TEXT_3))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(format_bytes(self.size)),
                    ),
            )
            .child(
                Button::new("video-card-save", "Save")
                    .small()
                    .icon("download")
                    .title(refusal_text(reason))
                    .on_click(move |_, _, cx| save(cx)),
            )
            .into_any_element()
    }
}

impl Render for VideoPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for image in self.retired.drain(..) {
            let _ = window.drop_image(image);
        }
        if let Phase::Failed(reason) = self.phase {
            return self.card(reason);
        }
        let (w, h) = self.inline_size();
        let loading = matches!(self.phase, Phase::Fetching(_) | Phase::Opening(_));
        let body = if loading {
            // 1.0.0's `.vmedia-loading`, without its shimmer (reduced
            // motion is the rule for previews and costs nothing here).
            div()
                .w(sp(w))
                .h(sp(h))
                .max_w_full()
                .bg(theme::MUTED_FILL)
                .flex()
                .items_center()
                .justify_center()
                .child(crate::ui::Spinner::new())
                .into_any_element()
        } else if self.fullscreen.is_some() {
            // The picture is in the full-screen layer; this keeps its place.
            let viewport = window.viewport_size();
            let rem = window.rem_size().as_f32() / theme::REM;
            let (vw, vh) = (
                viewport.width.as_f32() / rem,
                viewport.height.as_f32() / rem,
            );
            let stage = self.stage(vw, vh, true, window, cx);
            div()
                .w(sp(w))
                .h(sp(h))
                .max_w_full()
                .bg(theme::VIDEO_BACKDROP)
                .child(
                    deferred(
                        anchored().position(point(px(0.), px(0.))).child(
                            div()
                                .id("video-fullscreen")
                                .occlude()
                                .w(viewport.width)
                                .h(viewport.height)
                                .bg(theme::VIDEO_BACKDROP)
                                .child(stage),
                        ),
                    )
                    .priority(Z::Viewer.priority()),
                )
                .into_any_element()
        } else {
            self.stage(w, h, false, window, cx)
        };
        // `.vattach`: a bordered figure with the name and size under it, as
        // wide as the video (1.0.0's attachments sat in a wrapping row).
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(sp(w + 2.))
            .max_w_full()
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SUNKEN)
            .overflow_hidden()
            .child(body)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(6.))
                    .px(sp(8.))
                    .py(sp(6.))
                    .text_size(theme::TEXT_META)
                    .line_height(relative(theme::LINE_HEIGHT))
                    .text_color(theme::TEXT_2)
                    .child(Icon::new("movie").size(sp(16.)).color(theme::TEXT_2))
                    .child(div().flex_1().min_w_0().truncate().child(self.name.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_color(theme::TEXT_3)
                            .child(format_bytes(self.size)),
                    ),
            )
            .into_any_element()
    }
}

/// A frame as a GPUI image (BGRA, as the atlas takes it).
fn picture(frame: Frame) -> Option<Arc<RenderImage>> {
    crate::video_frame(frame.width, frame.height, frame.bgra)
}

/// Chromium's time: 0:07, 1:02:03.
pub fn clock(seconds: f64) -> String {
    let s = if seconds.is_finite() {
        seconds.max(0.).floor() as u64
    } else {
        0
    };
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// 1.0.0's `formatBytes`.
pub fn format_bytes(count: u64) -> String {
    if count < 1024 {
        return format!("{count} B");
    }
    let units = ["KB", "MB", "GB", "TB"];
    let mut value = count as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit < units.len() - 1 {
        value /= 1024.;
        unit += 1;
    }
    if value >= 100. {
        format!("{} {}", value.round(), units[unit])
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

fn refusal_text(reason: Option<Refusal>) -> &'static str {
    match reason {
        Some(Refusal::NotMp4 | Refusal::Codec) => "This video's format can't be played here",
        Some(Refusal::TooLarge) => "This video is too large to play here",
        Some(Refusal::TooLong) => "This video is too long to play here",
        Some(Refusal::Profile) => "This kind of H.264 can't be played here",
        Some(Refusal::Fragmented) => "Streaming video files can't be played here",
        Some(Refusal::Damaged | Refusal::NoVideo) => "This video is damaged",
        Some(Refusal::Decoder) | None => "This video can't be played here",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_chromium_shows_them() {
        assert_eq!(clock(0.), "0:00");
        assert_eq!(clock(7.9), "0:07");
        assert_eq!(clock(62.), "1:02");
        assert_eq!(clock(3723.), "1:02:03");
        assert_eq!(clock(f64::NAN), "0:00");
        assert_eq!(format_bytes(1536), "1.5 KB");
    }
}
