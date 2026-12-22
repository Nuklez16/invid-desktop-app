//! Picture-in-picture: one screen share in its own small window, so it can
//! be watched over other apps. It opens at the bottom right of the screen
//! (or where the last one was), moves by dragging the video and resizes
//! from its corner. Hovering shows who is sharing, how many watch, and
//! buttons to go back to the app or stop watching. The share stays watched
//! meanwhile; it closes when the share ends, watching stops, or the channel
//! or server is left.
//!
//! On Windows the window stays above other windows. On Linux it is an
//! ordinary window: GPUI's always-on-top kind there is an X11
//! override-redirect window, which no window manager would let you move.
use super::{session::VoiceSession, stage, viewers};
use crate::{theme, ui::IconButton};
use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, IntoElement, ObjectFit, Pixels, Point,
    Render, ResizeEdge, SharedString, Size, Task, TitlebarOptions, WeakEntity, Window,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions, div, img, point,
    prelude::*, px, size,
};
use std::{cell::RefCell, rc::Rc, sync::Mutex, time::Duration};

/// The first size, 16:9.
const DEFAULT: (f32, f32) = (480., 270.);
/// The smallest it can be made.
const MIN: (f32, f32) = (240., 135.);
/// Gap from the screen's edges, the first time.
const MARGIN: f32 = 24.;

/// Where the last picture-in-picture window was, for this run of the app.
static LAST: Mutex<Option<Bounds<Pixels>>> = Mutex::new(None);

/// Where a new window goes: where the last one was, else the bottom right
/// of `screen` (its area without the taskbar).
pub fn placement(screen: Bounds<Pixels>, last: Option<Bounds<Pixels>>) -> Bounds<Pixels> {
    if let Some(last) = last {
        return last;
    }
    let size = size(px(DEFAULT.0), px(DEFAULT.1));
    let origin = point(
        screen.origin.x + screen.size.width - size.width - px(MARGIN),
        screen.origin.y + screen.size.height - size.height - px(MARGIN),
    );
    Bounds::new(
        point(origin.x.max(screen.origin.x), origin.y.max(screen.origin.y)),
        size,
    )
}

/// A picture-in-picture window, opening or open.
pub struct Pip {
    pub user: u64,
    handle: Rc<RefCell<Option<WindowHandle<PipView>>>>,
    _opening: Task<()>,
}

impl Pip {
    /// Opens `user`'s share in a new window. `stage` hears "Return to app"
    /// and the window closing.
    pub fn open(
        session: Entity<VoiceSession>,
        stage: WeakEntity<stage::Stage>,
        user: u64,
        window: &Window,
        cx: &mut App,
    ) -> Self {
        let screen = window
            .display(cx)
            .or_else(|| cx.primary_display())
            .map(|d| d.visible_bounds());
        let last = LAST.lock().ok().and_then(|l| *l);
        let bounds = match screen {
            Some(screen) => placement(screen, last),
            None => last.unwrap_or(Bounds::new(
                point(px(0.), px(0.)),
                size(px(DEFAULT.0), px(DEFAULT.1)),
            )),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Invid picture-in-picture".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: true,
            show: true,
            kind: if cfg!(windows) {
                WindowKind::PopUp
            } else {
                WindowKind::Normal
            },
            is_movable: true,
            is_resizable: true,
            is_minimizable: false,
            window_min_size: Some(size(px(MIN.0), px(MIN.1))),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opening = cx.open_window(options, move |window, cx| {
            let view = cx.new(|cx| PipView::new(session, stage.clone(), user, cx));
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            window.on_window_should_close(cx, move |_, cx| {
                // The system's close button: back to the stage, still watched.
                let _ = stage.update(cx, |s, cx| s.pip_closed(user, cx));
                true
            });
            view
        });
        let handle = Rc::new(RefCell::new(None));
        let slot = handle.clone();
        let task = cx.spawn(async move |_| {
            if let Ok(opened) = opening.await {
                *slot.borrow_mut() = Some(opened);
            }
        });
        Self {
            user,
            handle,
            _opening: task,
        }
    }

    /// Closes the window, remembering where it was. Deferred, as the
    /// window itself may be the one asking.
    pub fn close(self, cx: &mut App) {
        if let Some(handle) = self.handle.borrow_mut().take() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| {
                    remember(window);
                    window.remove_window();
                });
            });
        }
    }
}

fn remember(window: &Window) {
    if let Ok(mut last) = LAST.lock() {
        *last = Some(window.bounds());
    }
}

/// The window's view: the share, filling it, letterboxed on black.
pub struct PipView {
    session: Entity<VoiceSession>,
    stage: WeakEntity<stage::Stage>,
    user: u64,
    drawn: stage::Drawn,
    hovered: bool,
    seen: u64,
    /// Windows: a resize from the corner under way, from where and what size.
    resizing: Option<(Point<Pixels>, Size<Pixels>)>,
    /// Takes Escape, which goes back to the app.
    focus: gpui::FocusHandle,
    _poll: Task<()>,
}

impl PipView {
    fn new(
        session: Entity<VoiceSession>,
        stage: WeakEntity<stage::Stage>,
        user: u64,
        cx: &mut Context<Self>,
    ) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            let timer = cx.background_executor().clone();
            loop {
                timer.timer(Duration::from_millis(16)).await;
                let alive = this.update(cx, |pip, cx| {
                    let now = stage::generation();
                    if now != pip.seen {
                        pip.seen = now;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        Self {
            session,
            stage,
            user,
            drawn: stage::Drawn::default(),
            hovered: false,
            seen: 0,
            resizing: None,
            focus: cx.focus_handle(),
            _poll: poll,
        }
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        let _ = self.stage.update(cx, |s, cx| s.return_from_pip(cx));
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let user = self.user;
        remember(window);
        let _ = self.stage.update(cx, |s, cx| {
            s.pip_closed(user, cx);
            s.unwatch(user, cx);
        });
        window.remove_window();
    }
}

impl Render for PipView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        window.set_rem_size(px(theme::REM * crate::state::UiScale::get(cx)));
        self.drawn.sweep(window);
        remember(window);
        let user = self.user;
        let view = self.session.read(cx).connected_view().cloned();
        let name = view
            .as_ref()
            .map_or_else(|| format!("#{user}"), |v| stage::name_of(v, user));
        let names = view.as_ref().and_then(|v| viewers::watching(v, user));
        let picture = self.drawn.picture(user);
        let frozen = self.session.read(cx).frozen.is_some();
        let overlay = self.hovered || frozen;
        let video = div()
            .id("vpip-video")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(match picture {
                Some(p) => img(p)
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(super::stage::waiting_text(user, &name))
                    .into_any_element(),
            });
        // Dragging the video moves the window: Windows through its caption
        // hit test, elsewhere by asking the window manager.
        #[cfg(windows)]
        let video = video.window_control_area(gpui::WindowControlArea::Drag);
        #[cfg(not(windows))]
        let video = video.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
            window.start_window_move()
        });
        let head = div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .flex()
            .items_center()
            .gap(theme::sp(6.))
            .px(theme::sp(10.))
            .py(theme::sp(6.))
            .bg(theme::VIDEO_SHADE)
            .text_size(theme::TEXT_META)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::TEXT)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{name}'s screen")),
            )
            .children(viewers::on_video("vpip-viewers", names.as_deref()))
            .child(
                IconButton::new("vpip-return", "open_in_full", "Return to app")
                    .title("Back to the app, on the stage")
                    .color(theme::colour(theme::TEXT))
                    .on_click(cx.listener(|this, _, _, cx| this.back(cx))),
            )
            .child(
                IconButton::new(
                    "vpip-close",
                    "close",
                    format!("Stop watching {name}'s screen"),
                )
                .color(theme::colour(theme::TEXT))
                .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx))),
            );
        let grip = div()
            .id("vpip-resize")
            .absolute()
            .right_0()
            .bottom_0()
            .size(theme::sp(20.))
            .cursor(gpui::CursorStyle::ResizeUpLeftDownRight)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if cfg!(windows) {
                        // A Windows pop-up has no frame to resize by.
                        this.resizing = Some((e.position, window.bounds().size));
                    } else {
                        window.start_window_resize(ResizeEdge::BottomRight);
                    }
                }),
            )
            .child(
                crate::ui::Icon::new("resize")
                    .size(theme::sp(16.))
                    .color(theme::TEXT_2),
            );
        div()
            .id("vpip")
            .track_focus(&self.focus)
            .role(gpui::Role::Group)
            .aria_label(SharedString::from(format!(
                "{name}'s screen, picture-in-picture"
            )))
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(theme::VIDEO_BACKDROP)
            .font_family("Invid Inter")
            .on_hover(cx.listener(|this, on: &bool, _, cx| {
                this.hovered = *on;
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| {
                if let Some((from, start)) = this.resizing {
                    if e.pressed_button != Some(gpui::MouseButton::Left) {
                        this.resizing = None;
                        return;
                    }
                    let to = size(
                        (start.width + e.position.x - from.x).max(px(MIN.0)),
                        (start.height + e.position.y - from.y).max(px(MIN.1)),
                    );
                    window.resize(to);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.resizing = None),
            )
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.back(cx);
                }
            }))
            .child(video)
            .when(overlay, |d| d.child(head).child(grip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_bottom_right_then_where_it_was() {
        let screen = Bounds::new(point(px(0.), px(0.)), size(px(1920.), px(1040.)));
        let first = placement(screen, None);
        assert_eq!(first.size, size(px(480.), px(270.)));
        assert_eq!(first.origin, point(px(1416.), px(746.)));
        // A second screen to the left keeps its own coordinates.
        let left = Bounds::new(point(px(-1280.), px(0.)), size(px(1280.), px(720.)));
        assert_eq!(placement(left, None).origin, point(px(-504.), px(426.)));
        // Too small a screen: pinned to its corner.
        let tiny = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(200.)));
        assert_eq!(placement(tiny, None).origin, point(px(0.), px(0.)));
        let moved = Bounds::new(point(px(10.), px(20.)), size(px(640.), px(360.)));
        assert_eq!(placement(screen, Some(moved)), moved);
    }
}
