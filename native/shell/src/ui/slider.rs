//! `Range` from ui.tsx (`input[type="range"]` in base.css): a 4px track
//! filled in the accent up to the value, and a 14px thumb. Dragging, a click
//! on the track, and the arrow, Page, Home and End keys change it.
use crate::theme;
use crate::theme::sp;
use crate::ui::focus;
use gpui::{
    App, Bounds, BoxShadow, DispatchPhase, ElementId, IntoElement, KeyDownEvent, MouseButton,
    MouseMoveEvent, MouseUpEvent, Pixels, RenderOnce, SharedString, Window, canvas, div, point,
    prelude::*, relative,
};
use std::rc::Rc;

type Change = Rc<dyn Fn(f32, &mut Window, &mut App)>;

struct State {
    track: Bounds<Pixels>,
    dragging: bool,
}

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    label: SharedString,
    disabled: bool,
    track: gpui::Rgba,
    on_change: Option<Change>,
}

impl Slider {
    pub fn new(id: impl Into<ElementId>, value: f32, min: f32, max: f32) -> Self {
        Self {
            id: id.into(),
            value,
            min,
            max,
            step: 1.,
            label: SharedString::default(),
            disabled: false,
            track: theme::CONTROL_BORDER,
            on_change: None,
        }
    }

    /// The unfilled track's colour, for a slider on a fill of that colour.
    pub fn track(mut self, colour: gpui::Rgba) -> Self {
        self.track = colour;
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

/// The value's share of the range, 0 to 1.
pub fn fraction(value: f32, min: f32, max: f32) -> f32 {
    if max > min {
        ((value - min) / (max - min)).clamp(0., 1.)
    } else {
        0.
    }
}

/// The value at a share of the range, rounded to the step.
pub fn snap(fraction: f32, min: f32, max: f32, step: f32) -> f32 {
    let raw = min + fraction.clamp(0., 1.) * (max - min);
    let stepped = if step > 0. {
        min + ((raw - min) / step).round() * step
    } else {
        raw
    };
    stepped.clamp(min.min(max), max.max(min))
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = focus::handle(self.id.clone(), window, cx);
        let ring = focus::visible(&handle, window);
        let state = window.use_keyed_state(
            SharedString::from(format!("{:?}-drag", self.id)),
            cx,
            |_, _| State {
                track: Bounds::default(),
                dragging: false,
            },
        );
        let track = self.track;
        let share = fraction(self.value, self.min, self.max);
        let (min, max, step, value) = (self.min, self.max, self.step, self.value);
        let change = self.on_change.filter(|_| !self.disabled);
        let thumb_shadow = if ring {
            vec![BoxShadow {
                color: theme::colour(theme::ACCENT_LINE),
                offset: point(gpui::px(0.), gpui::px(0.)),
                blur_radius: gpui::px(0.),
                spread_radius: theme::scaled(3., window),
                inset: false,
            }]
        } else {
            vec![BoxShadow {
                color: theme::colour(gpui::Rgba {
                    r: 0.,
                    g: 0.,
                    b: 0.,
                    a: 0.5,
                }),
                offset: point(gpui::px(0.), theme::scaled(1., window)),
                blur_radius: theme::scaled(1.5, window),
                spread_radius: gpui::px(0.),
                inset: false,
            }]
        };
        let set = {
            let change = change.clone();
            move |x: Pixels, track: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                if let Some(change) = &change {
                    let inner = track.size.width - theme::scaled(14., window);
                    let share = if inner > gpui::px(0.) {
                        (x - track.left() - theme::scaled(7., window)) / inner
                    } else {
                        0.
                    };
                    change(snap(share, min, max, step), window, cx);
                }
            }
        };
        let (down_state, paint_state) = (state.clone(), state.clone());
        let down_set = set.clone();
        let keys = change.clone();
        div()
            .id(self.id)
            .track_focus(&handle)
            .role(gpui::Role::Slider)
            .aria_label(self.label)
            .aria_numeric_value(value as f64)
            .aria_min_numeric_value(min as f64)
            .aria_max_numeric_value(max as f64)
            .relative()
            .w_full()
            .h(sp(18.))
            .when(self.disabled, |d| d.opacity(0.5))
            .when(!self.disabled, |d| d.cursor_pointer())
            .group("slider")
            .child(
                div()
                    .absolute()
                    .top(sp(7.))
                    .left_0()
                    .right_0()
                    .h(sp(4.))
                    .rounded(theme::RADIUS_PILL)
                    .bg(track)
                    .child(
                        div()
                            .h_full()
                            .w(relative(share))
                            .rounded(theme::RADIUS_PILL)
                            .bg(theme::ACCENT),
                    ),
            )
            .child(
                div().absolute().top(sp(2.)).left_0().right(sp(14.)).child(
                    div()
                        .absolute()
                        .left(relative(share))
                        .size(sp(14.))
                        .rounded(theme::RADIUS_PILL)
                        .bg(theme::TEXT)
                        .group_hover("slider", |s| s.bg(theme::WHITE))
                        .shadow(thumb_shadow),
                ),
            )
            .child(
                canvas(
                    move |bounds, _, cx| paint_state.update(cx, |s, _| s.track = bounds),
                    move |_, _, window, _| {
                        let (moving, ending) = (state.clone(), state.clone());
                        let set = set.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            let s = moving.read(cx);
                            if phase == DispatchPhase::Bubble && s.dragging && event.dragging() {
                                let track = s.track;
                                set(event.position.x, track, window, cx);
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            ending.update(cx, |s, _| s.dragging = false);
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let track = down_state.update(cx, |s, _| {
                    s.dragging = true;
                    s.track
                });
                down_set(event.position.x, track, window, cx);
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let Some(change) = &keys else { return };
                let page = ((max - min) / 10.).abs().max(step);
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => value - step,
                    "right" | "up" => value + step,
                    "pageup" => value + page,
                    "pagedown" => value - page,
                    "home" => min,
                    "end" => max,
                    _ => return,
                };
                cx.stop_propagation();
                change(next.clamp(min.min(max), max.max(min)), window, cx);
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_map_to_stepped_values_inside_the_range() {
        assert_eq!(fraction(50., 0., 200.), 0.25);
        assert_eq!(fraction(5., 10., 10.), 0.);
        assert_eq!(snap(0.26, 0., 200., 10.), 50.);
        assert_eq!(snap(1.5, 0., 100., 1.), 100.);
        assert_eq!(snap(-1., -20., 20., 0.5), -20.);
    }
}
