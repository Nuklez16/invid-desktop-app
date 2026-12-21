//! The picture viewer (`.lightbox`): a dark backdrop under the title bar
//! with the picture centred, and a toolbar in the corner to zoom, copy,
//! save and close. The wheel, Ctrl and +/- zoom up to four times the fitted
//! size around the pointer; dragging moves a zoomed picture, and a double
//! click switches between fitted and twice as large. Left and Right step
//! through the message's pictures. Escape (as the newest layer) and a
//! click on the backdrop close it. Voice channels and direct messages
//! both show pictures here; GIFs play.
use crate::theme::sp;
use crate::theme::{self, Z};
use crate::ui::{Keyboard as _, icon_button::IconButton, layers::Layer};
use gpui::{
    AnyElement, App, ElementId, FocusHandle, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, RenderImage, RenderOnce, Rgba, ScrollEvent,
    SharedString, Window, anchored, deferred, div, img, point, prelude::*, px,
};
use std::{rc::Rc, sync::Arc};

/// `rgb(0 0 0 / 85%)`.
const BACKDROP: Rgba = Rgba {
    r: 0.,
    g: 0.,
    b: 0.,
    a: 0.85,
};
pub const MAX_ZOOM: f32 = 4.;
const STEP: f32 = 1.25;

type Handler = crate::ui::Handler;
type Go = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type Step = Rc<dyn Fn(isize, &mut Window, &mut App)>;
type Menu = Rc<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Lightbox {
    id: ElementId,
    image: Arc<RenderImage>,
    label: SharedString,
    on_close: Handler,
    on_copy: Option<Handler>,
    on_save: Option<Handler>,
    on_menu: Option<Menu>,
    /// This picture's place among the message's, their count, and a way to
    /// show another.
    paging: Option<(usize, usize, Go)>,
}

/// The viewer's zoom and where the picture has been moved to, kept while
/// it is open.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    /// From the centre.
    pub pan: Point<Pixels>,
    /// Where a drag started, and the pan then.
    drag: Option<(Point<Pixels>, Point<Pixels>)>,
    /// The picture these apply to; another resets them.
    shown: usize,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 1.,
            pan: Point::default(),
            drag: None,
            shown: 0,
        }
    }
}

/// How far a picture `size` large can move inside `frame` either way.
fn room(size: (f32, f32), frame: (f32, f32)) -> (f32, f32) {
    (
        ((size.0 - frame.0) / 2.).max(0.),
        ((size.1 - frame.1) / 2.).max(0.),
    )
}

impl View {
    /// Zooms to `to` keeping the point `at` (from the frame's centre) still,
    /// for a picture `fit` large at 1x in a `frame`.
    pub fn zoom_at(&mut self, to: f32, at: Point<Pixels>, fit: (f32, f32), frame: (f32, f32)) {
        let to = to.clamp(1., MAX_ZOOM);
        let k = to / self.zoom;
        let x = f32::from(at.x) - (f32::from(at.x) - f32::from(self.pan.x)) * k;
        let y = f32::from(at.y) - (f32::from(at.y) - f32::from(self.pan.y)) * k;
        self.zoom = to;
        self.pan = point(px(x), px(y));
        self.clamp(fit, frame);
    }

    /// Keeps the picture over the frame: no gap opens at an edge.
    pub fn clamp(&mut self, fit: (f32, f32), frame: (f32, f32)) {
        let (rx, ry) = room((fit.0 * self.zoom, fit.1 * self.zoom), frame);
        self.pan = point(
            px(f32::from(self.pan.x).clamp(-rx, rx)),
            px(f32::from(self.pan.y).clamp(-ry, ry)),
        );
    }
}

/// The size a picture is drawn at 1x: as large as fits inside 48px of
/// padding under the title bar, never larger than itself.
pub fn fit(image: &RenderImage, window: &Window) -> (f32, f32) {
    let (fw, fh) = frame(window);
    let s = image.size(0);
    let (w, h) = (s.width.0 as f32, s.height.0 as f32);
    if w <= 0. || h <= 0. {
        return (fw.max(1.), fh.max(1.));
    }
    let scale = (fw / w).min(fh / h).min(1.);
    (w * scale, h * scale)
}

fn frame(window: &Window) -> (f32, f32) {
    let size = window.viewport_size();
    let nav = theme::NAV_HEIGHT.to_pixels(window.rem_size());
    (
        (f32::from(size.width) - 96.).max(1.),
        (f32::from(size.height - nav) - 96.).max(1.),
    )
}

impl Lightbox {
    pub fn new(
        id: impl Into<ElementId>,
        image: Arc<RenderImage>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            image,
            label: "Picture".into(),
            on_close: Rc::new(on_close),
            on_copy: None,
            on_save: None,
            on_menu: None,
            paging: None,
        }
    }

    /// The picture's accessible name.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn on_copy(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_copy = Some(Rc::new(f));
        self
    }

    pub fn on_save(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_save = Some(Rc::new(f));
        self
    }

    /// A right click on the picture.
    pub fn on_menu(mut self, f: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_menu = Some(Rc::new(f));
        self
    }

    /// Picture `at` of `count`; `go` shows another.
    pub fn paging(
        mut self,
        at: usize,
        count: usize,
        go: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        if count > 1 {
            self.paging = Some((at.min(count - 1), count, Rc::new(go)));
        }
        self
    }
}

struct State {
    layer: Option<Layer>,
    focus: FocusHandle,
    view: View,
}

fn tool(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> IconButton {
    IconButton::new(id, icon, label)
        .background(theme::colour(theme::SURFACE))
        .on_click(move |_, window, cx| run(window, cx))
}

impl RenderOnce for Lightbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| State {
            layer: None,
            focus: cx.focus_handle(),
            view: View::default(),
        });
        if state.read(cx).layer.is_none() {
            let close = self.on_close.clone();
            let focus = state.read(cx).focus.clone();
            let opened = Layer::open(Z::Viewer, Some(&focus), window, cx, move |w, cx| {
                close(w, cx)
            });
            state.update(cx, |s, _| s.layer = Some(opened));
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
        }
        // Another picture starts fitted.
        let shown = self.paging.as_ref().map_or(0, |p| p.0);
        state.update(cx, |s, _| {
            if s.view.shown != shown {
                s.view = View {
                    shown,
                    ..View::default()
                };
            }
        });
        let fitted = fit(&self.image, window);
        let framed = frame(window);
        let view = state.read(cx).view.clone();
        let focus = state.read(cx).focus.clone();
        let viewport = window.viewport_size();
        let nav = theme::NAV_HEIGHT.to_pixels(window.rem_size());
        // The frame's centre in the window, for zooming around the pointer.
        let centre = point(viewport.width / 2., nav + (viewport.height - nav) / 2.);
        let zoom_by = {
            let state = state.clone();
            move |k: f32, at: Option<Point<Pixels>>, cx: &mut App| {
                state.update(cx, |s, cx| {
                    let at = at.map_or(Point::default(), |p| p - centre);
                    let to = s.view.zoom * k;
                    s.view.zoom_at(to, at, fitted, framed);
                    cx.notify();
                });
            }
        };
        let (w, h) = (fitted.0 * view.zoom, fitted.1 * view.zoom);
        let zoomed = view.zoom > 1.001;
        let paging = self.paging.clone();
        let step: Step = Rc::new(move |by: isize, window: &mut Window, cx: &mut App| {
            if let Some((at, count, go)) = &paging {
                let next = (*at as isize + by).rem_euclid(*count as isize) as usize;
                go(next, window, cx);
            }
        });
        let picture = {
            let (wheel, double) = (zoom_by.clone(), zoom_by.clone());
            let (press, moved, release) = (state.clone(), state.clone(), state.clone());
            let menu = self.on_menu.clone();
            div()
                .id("lightbox-picture")
                .absolute()
                .left(centre.x - px(w / 2.) + view.pan.x)
                .top(centre.y - nav - px(h / 2.) + view.pan.y)
                .w(px(w))
                .h(px(h))
                .when(zoomed, |d| d.cursor_grab())
                .when(view.drag.is_some(), |d| d.cursor_grabbing())
                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(move |e: &ScrollEvent, _, cx| {
                    let dy = f32::from(e.delta.pixel_delta(px(16.)).y);
                    if dy != 0. {
                        cx.stop_propagation();
                        wheel(if dy > 0. { 1. / 1.1 } else { 1.1 }, Some(e.position), cx);
                    }
                })
                .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if e.click_count >= 2 {
                        let to: f32 = if press.read(cx).view.zoom > 1.001 {
                            0.
                        } else {
                            2.
                        };
                        double(
                            to.max(1.) / press.read(cx).view.zoom.max(1.),
                            Some(e.position),
                            cx,
                        );
                        return;
                    }
                    press.update(cx, |s, cx| {
                        if s.view.zoom > 1.001 {
                            s.view.drag = Some((e.position, s.view.pan));
                            cx.notify();
                        }
                    });
                })
                .on_mouse_move(move |e: &MouseMoveEvent, _, cx| {
                    moved.update(cx, |s, cx| {
                        let Some((from, pan)) = s.view.drag else {
                            return;
                        };
                        if e.pressed_button != Some(MouseButton::Left) {
                            s.view.drag = None;
                        } else {
                            s.view.pan = pan + (e.position - from);
                            s.view.clamp(fitted, framed);
                        }
                        cx.notify();
                    });
                })
                .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                    release.update(cx, |s, cx| {
                        if s.view.drag.take().is_some() {
                            cx.notify();
                        }
                    });
                })
                .when_some(menu, |d, menu| {
                    d.on_mouse_down(MouseButton::Right, move |e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        menu(e.position, window, cx)
                    })
                })
                .child(
                    img(self.image.clone())
                        .size_full()
                        .rounded(theme::RADIUS_PANEL)
                        .when(!zoomed, |d| d.shadow(theme::shadow_dialog())),
                )
        };
        let (zoom_out, zoom_in, reset) = (zoom_by.clone(), zoom_by.clone(), zoom_by.clone());
        let close = self.on_close.clone();
        let mut toolbar = div()
            .absolute()
            .top(sp(16.))
            .right(sp(16.))
            .flex()
            .items_center()
            .gap(sp(8.))
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                tool("lightbox-zoom-out", "zoom_out", "Zoom out", move |_, cx| {
                    zoom_out(1. / STEP, None, cx)
                })
                .disabled(!zoomed),
            )
            .child(
                div()
                    .id("lightbox-zoom")
                    .keyboard()
                    .role(gpui::Role::Button)
                    .aria_label("Fit to window")
                    .min_w(sp(48.))
                    .h(sp(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(theme::SURFACE)
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| reset(0., None, cx))
                    .child(format!("{}%", (view.zoom * 100.).round())),
            )
            .child(
                tool("lightbox-zoom-in", "zoom_in", "Zoom in", move |_, cx| {
                    zoom_in(STEP, None, cx)
                })
                .disabled(view.zoom >= MAX_ZOOM - 0.001),
            );
        if let Some(copy) = self.on_copy.clone() {
            toolbar = toolbar.child(tool(
                "lightbox-copy",
                "content_copy",
                "Copy picture",
                move |w, cx| copy(w, cx),
            ));
        }
        if let Some(save) = self.on_save.clone() {
            toolbar = toolbar.child(tool(
                "lightbox-save",
                "download",
                "Save picture",
                move |w, cx| save(w, cx),
            ));
        }
        toolbar = toolbar.child(tool("lightbox-close", "close", "Close", move |w, cx| {
            close(w, cx)
        }));
        let pager = self.paging.as_ref().map(|(at, count, _)| {
            let (back, forward) = (step.clone(), step.clone());
            let side =
                |id: &'static str, icon: &'static str, label: &'static str, by: isize, go: Step| {
                    div()
                        .absolute()
                        .top(px(f32::from(viewport.height - nav) / 2. - 20.))
                        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            IconButton::new(id, icon, label)
                                .background(theme::colour(theme::SURFACE))
                                .on_click(move |_, w, cx| go(by, w, cx)),
                        )
                };
            vec![
                div()
                    .absolute()
                    .top(sp(16.))
                    .left(sp(16.))
                    .px(sp(10.))
                    .h(sp(32.))
                    .flex()
                    .items_center()
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(theme::SURFACE)
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT)
                    .child(format!("{} / {count}", at + 1))
                    .into_any_element(),
                side(
                    "lightbox-prev",
                    "chevron_left",
                    "Previous picture",
                    -1,
                    back,
                )
                .left(sp(16.))
                .into_any_element(),
                side("lightbox-next", "chevron_right", "Next picture", 1, forward)
                    .right(sp(16.))
                    .into_any_element(),
            ]
        });
        let keys = zoom_by.clone();
        let backdrop = self.on_close.clone();
        let label = self.label.clone();
        deferred(
            anchored().position(point(px(0.), nav)).child(
                div()
                    .id(self.id)
                    .track_focus(&focus)
                    .role(gpui::Role::Dialog)
                    .aria_label(label)
                    .occlude()
                    .relative()
                    .w(viewport.width)
                    .h(viewport.height - nav)
                    .overflow_hidden()
                    .bg(BACKDROP)
                    .on_key_down(move |e: &KeyDownEvent, window, cx| {
                        match e.keystroke.key.as_str() {
                            "left" => step(-1, window, cx),
                            "right" => step(1, window, cx),
                            "+" | "=" => keys(STEP, None, cx),
                            "-" => keys(1. / STEP, None, cx),
                            "0" => keys(0., None, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    })
                    .on_mouse_up(MouseButton::Left, move |_, window, cx| backdrop(window, cx))
                    .child(picture)
                    .child(toolbar)
                    .children(pager.into_iter().flatten()),
            ),
        )
        .priority(Z::Viewer.priority())
    }
}

/// A picture element for callers that only need the fitted size.
pub fn fitted(image: Arc<RenderImage>, window: &Window) -> AnyElement {
    let (w, h) = fit(&image, window);
    img(image)
        .w(px(w))
        .h(px(h))
        .rounded(theme::RADIUS_PANEL)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zooming_keeps_the_pointer_still_and_the_picture_over_the_frame() {
        let (fit, frame) = ((400., 300.), (800., 600.));
        let mut v = View::default();
        v.zoom_at(2., point(px(100.), px(0.)), fit, frame);
        assert_eq!(v.zoom, 2.);
        // 800 wide in an 800 frame: nowhere to move.
        assert_eq!(v.pan, point(px(0.), px(0.)));
        v.zoom_at(4., point(px(100.), px(50.)), fit, frame);
        // 1600x1200: up to 400 and 300 either way; the pointer stays put.
        assert_eq!(v.pan, point(px(-100.), px(-50.)));
        v.pan = point(px(9999.), px(-9999.));
        v.clamp(fit, frame);
        assert_eq!(v.pan, point(px(400.), px(-300.)));
        v.zoom_at(0., Point::default(), fit, frame);
        assert_eq!((v.zoom, v.pan), (1., Point::default()));
        v.zoom_at(99., Point::default(), fit, frame);
        assert_eq!(v.zoom, MAX_ZOOM);
    }
}
