//! A colour picker for the Roles dialog's last swatch, standing in for the
//! system picker 1.0.0's `<input type="color">` opened: a saturation and
//! brightness square, a hue strip and the hex value.
use crate::theme;
use gpui::{
    App, Bounds, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, canvas,
    div, linear_color_stop, linear_gradient, prelude::*,
};
use std::{cell::Cell, rc::Rc};

/// Hue in degrees (0 to 360), saturation and value (0 to 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

impl Hsv {
    pub fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let n = u32::from_str_radix(hex, 16).ok()?;
        let [r, g, b] = [(n >> 16) & 0xff, (n >> 8) & 0xff, n & 0xff].map(|c| c as f32 / 255.);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let h = if d == 0. {
            0.
        } else if max == r {
            60. * ((g - b) / d).rem_euclid(6.)
        } else if max == g {
            60. * ((b - r) / d + 2.)
        } else {
            60. * ((r - g) / d + 4.)
        };
        Some(Self {
            h,
            s: if max == 0. { 0. } else { d / max },
            v: max,
        })
    }

    pub fn rgb(self) -> [u8; 3] {
        let h = self.h.rem_euclid(360.) / 60.;
        let c = self.v * self.s;
        let x = c * (1. - (h % 2. - 1.).abs());
        let (r, g, b) = match h as u32 {
            0 => (c, x, 0.),
            1 => (x, c, 0.),
            2 => (0., c, x),
            3 => (0., x, c),
            4 => (x, 0., c),
            _ => (c, 0., x),
        };
        let m = self.v - c;
        [r, g, b].map(|n| ((n + m) * 255.).round().clamp(0., 255.) as u8)
    }

    pub fn hex(self) -> String {
        let [r, g, b] = self.rgb();
        format!("#{r:02x}{g:02x}{b:02x}")
    }

    fn colour(self) -> Rgba {
        let [r, g, b] = self.rgb();
        gpui::rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
    }
}

/// Where the picker's two areas are on screen, for the pointer maths.
#[derive(Clone, Default)]
pub struct Areas {
    square: Rc<Cell<Bounds<Pixels>>>,
    strip: Rc<Cell<Bounds<Pixels>>>,
    /// Which area the pressed pointer is moving: 1 the square, 2 the strip.
    dragging: Rc<Cell<u8>>,
}

fn fraction(at: Pixels, start: Pixels, length: Pixels) -> f32 {
    if length <= gpui::px(0.) {
        return 0.;
    }
    ((at - start) / length).clamp(0., 1.)
}

impl Areas {
    fn square_at(&self, hsv: Hsv, p: Point<Pixels>) -> Hsv {
        let b = self.square.get();
        Hsv {
            h: hsv.h,
            s: fraction(p.x, b.origin.x, b.size.width),
            v: 1. - fraction(p.y, b.origin.y, b.size.height),
        }
    }

    fn strip_at(&self, hsv: Hsv, p: Point<Pixels>) -> Hsv {
        let b = self.strip.get();
        Hsv {
            h: 360. * fraction(p.x, b.origin.x, b.size.width),
            ..hsv
        }
    }
}

const SQUARE_HEIGHT: f32 = 128.;
const STRIP_HEIGHT: f32 = 12.;
const HUES: [f32; 7] = [0., 60., 120., 180., 240., 300., 360.];

fn hue(h: f32) -> Hsla {
    Hsv { h, s: 1., v: 1. }.colour().into()
}

/// The square and the strip for `hsv`; `change` gets each new colour while
/// the pointer presses or drags.
pub fn picker(
    hsv: Hsv,
    areas: &Areas,
    change: impl Fn(&Hsv, &mut gpui::Window, &mut App) + 'static,
) -> impl IntoElement {
    let change = Rc::new(change);
    let record = |cell: Rc<Cell<Bounds<Pixels>>>| {
        canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {})
            .absolute()
            .size_full()
    };
    let knob = |x: f32, y_fraction: Option<f32>| {
        let side = theme::sp(14.);
        div()
            .absolute()
            .left(gpui::relative(x))
            .ml(theme::sp(-7.))
            .map(|d| match y_fraction {
                Some(y) => d.top(gpui::relative(y)).mt(theme::sp(-7.)),
                None => d.top(theme::sp(-1.)),
            })
            .size(side)
            .rounded_full()
            .border_2()
            .border_color(theme::WHITE)
            .shadow(theme::shadow_pop())
    };
    let (a, c) = (areas.clone(), change.clone());
    let (a2, c2) = (areas.clone(), change.clone());
    let (a3, c3) = (areas.clone(), change.clone());
    let (a4, c4) = (areas.clone(), change);
    let square = div()
        .id("vrole-picker-square")
        .relative()
        .w_full()
        .h(theme::sp(SQUARE_HEIGHT))
        .rounded(theme::RADIUS_CONTROL)
        .bg(hue(hsv.h))
        .cursor_crosshair()
        .role(gpui::Role::Slider)
        .aria_label("Saturation and brightness")
        .child(record(areas.square.clone()))
        .child(
            div()
                .absolute()
                .size_full()
                .rounded(theme::RADIUS_CONTROL)
                .bg(linear_gradient(
                    90.,
                    linear_color_stop(theme::colour(theme::WHITE), 0.),
                    linear_color_stop(theme::colour(theme::WHITE).opacity(0.), 1.),
                )),
        )
        .child(
            div()
                .absolute()
                .size_full()
                .rounded(theme::RADIUS_CONTROL)
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(gpui::black().opacity(0.), 0.),
                    linear_color_stop(gpui::black(), 1.),
                )),
        )
        .child(knob(hsv.s, Some(1. - hsv.v)))
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, cx| {
            a.dragging.set(1);
            c(&a.square_at(hsv, e.position), w, cx);
        })
        .on_mouse_move(move |e: &MouseMoveEvent, w, cx| {
            if e.pressed_button == Some(MouseButton::Left) && a2.dragging.get() == 1 {
                c2(&a2.square_at(hsv, e.position), w, cx);
            }
        });
    let mut bands = div()
        .absolute()
        .size_full()
        .flex()
        .rounded(theme::RADIUS_PILL)
        .overflow_hidden();
    for pair in HUES.windows(2) {
        bands = bands.child(div().flex_1().h_full().bg(linear_gradient(
            90.,
            linear_color_stop(hue(pair[0]), 0.),
            linear_color_stop(hue(pair[1]), 1.),
        )));
    }
    let strip = div()
        .id("vrole-picker-hue")
        .relative()
        .w_full()
        .h(theme::sp(STRIP_HEIGHT))
        .cursor_pointer()
        .role(gpui::Role::Slider)
        .aria_label("Hue")
        .child(record(areas.strip.clone()))
        .child(bands)
        .child(knob(hsv.h / 360., None))
        .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, w, cx| {
            a3.dragging.set(2);
            c3(&a3.strip_at(hsv, e.position), w, cx);
        })
        .on_mouse_move(move |e: &MouseMoveEvent, w, cx| {
            if e.pressed_button == Some(MouseButton::Left) && a4.dragging.get() == 2 {
                c4(&a4.strip_at(hsv, e.position), w, cx);
            }
        });
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(12.))
        .child(square)
        .child(strip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_through_hsv() {
        for hex in [
            "#000000", "#ffffff", "#99aab5", "#46a758", "#e5484d", "#3e63dd", "#d6409f", "#ffc53d",
            "#808080",
        ] {
            assert_eq!(Hsv::from_hex(hex).unwrap().hex(), hex);
        }
        assert_eq!(Hsv::from_hex("#46A758").unwrap().hex(), "#46a758");
        assert!(Hsv::from_hex("46a758").is_none());
        assert!(Hsv::from_hex("#46a75").is_none());
        assert!(Hsv::from_hex("#gggggg").is_none());
    }

    #[test]
    fn pure_hues_and_greys() {
        let red = Hsv::from_hex("#ff0000").unwrap();
        assert_eq!((red.h, red.s, red.v), (0., 1., 1.));
        assert_eq!(
            Hsv {
                h: 120.,
                s: 1.,
                v: 1.
            }
            .hex(),
            "#00ff00"
        );
        assert_eq!(
            Hsv {
                h: 240.,
                s: 1.,
                v: 1.
            }
            .hex(),
            "#0000ff"
        );
        assert_eq!(
            Hsv {
                h: 360.,
                s: 1.,
                v: 1.
            }
            .hex(),
            "#ff0000"
        );
        assert_eq!(
            Hsv {
                h: 200.,
                s: 0.,
                v: 0.5
            }
            .hex(),
            "#808080"
        );
    }
}
