//! Choosing a colour for names: a role's, or the server's default. Swatches
//! and, for any other colour, a picker standing in for the system one that
//! 1.0.0's `<input type="color">` opened: a saturation and brightness
//! square, a hue strip and the hex value.
use super::{chat::IntoDismiss, style};
use crate::theme;
use crate::ui::{
    FieldEvent, Keyboard as _, Popover, TextField, popover::Placement, popover_surface,
};
use gpui::{
    App, Bounds, Context, Entity, EventEmitter, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, Point, Render, Rgba, Subscription, Window, canvas, div, linear_color_stop,
    linear_gradient, prelude::*,
};
use std::{cell::Cell, rc::Rc};

/// Colours offered as swatches (`ROLE_SWATCHES`); any other can be picked
/// from the last swatch.
const SWATCHES: [(&str, &str); 8] = [
    ("Red", "#e5484d"),
    ("Orange", "#f76b15"),
    ("Yellow", "#ffc53d"),
    ("Green", "#46a758"),
    ("Teal", "#12a594"),
    ("Blue", "#3e63dd"),
    ("Purple", "#8e4ec6"),
    ("Pink", "#d6409f"),
];

/// What the colour field shows without a colour (1.0.0's
/// `draft.colour ?? "#99aab5"`).
const CUSTOM_DEFAULT: &str = "#99aab5";

/// `#RRGGBB` typed in as the server keeps it, or None.
pub fn typed_colour(value: &str) -> Option<String> {
    let v = value.trim();
    let v = v.strip_prefix('#').unwrap_or(v);
    (v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("#{}", v.to_ascii_lowercase()))
}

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
struct Areas {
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
fn picker(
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
        .id("colour-picker-square")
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
        .id("colour-picker-hue")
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

/// `.vroles__swatch.is-active`: a 2px ring in the text colour, 2px out
/// (`outline-offset`), what is behind showing between.
fn active_ring(surface: Rgba, window: &Window) -> Vec<gpui::BoxShadow> {
    let ring = |colour: gpui::Rgba, spread: f32| gpui::BoxShadow {
        color: theme::colour(colour),
        offset: gpui::point(gpui::px(0.), gpui::px(0.)),
        blur_radius: gpui::px(0.),
        spread_radius: theme::scaled(spread, window),
        inset: false,
    };
    vec![ring(theme::TEXT, 4.), ring(surface, 2.)]
}

/// `.vroles__swatch.is-none`: a ring with a slash, in the control hover grey.
fn no_colour_mark() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |bounds: gpui::Bounds<gpui::Pixels>, _, window, _| {
            use gpui::{PathBuilder, point, px};
            // 1.0.0's 135° gradient band from 45% to 55%: a stripe a tenth
            // of the diagonal wide, from corner to corner, inside the ring.
            let side = bounds.size.width.as_f32();
            let c = bounds.center();
            let width = side * std::f32::consts::SQRT_2 * 0.1;
            let reach = px(side / 2. / std::f32::consts::SQRT_2);
            let mut path = PathBuilder::stroke(px(width));
            path.move_to(point(c.x - reach, c.y + reach));
            path.line_to(point(c.x + reach, c.y - reach));
            if let Ok(path) = path.build() {
                window.paint_path(path, theme::colour(theme::CONTROL_HOVER));
            }
        },
    )
    .absolute()
    .size_full()
}

/// The field's colour was changed by the person.
pub struct Picked;

/// A name colour being chosen, or none.
pub struct ColourField {
    colour: Option<String>,
    enabled: bool,
    /// What is behind it.
    surface: Rgba,
    custom: Entity<TextField>,
    /// The custom colour's picker is open, at this colour.
    picker: bool,
    hsv: Hsv,
    areas: Areas,
    _custom: Subscription,
}

impl EventEmitter<Picked> for ColourField {}

impl ColourField {
    pub fn new(surface: Rgba, cx: &mut Context<Self>) -> Self {
        let custom = cx.new(|cx| {
            TextField::new(cx)
                .placeholder(CUSTOM_DEFAULT)
                .label("Custom colour")
        });
        let subscription = cx.subscribe(&custom, |this: &mut Self, field, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Changed)
                && let Some(colour) = typed_colour(field.read(cx).value())
            {
                this.pick(Some(colour), cx);
            }
        });
        Self {
            colour: None,
            enabled: true,
            surface,
            custom,
            picker: false,
            hsv: shown(None),
            areas: Areas::default(),
            _custom: subscription,
        }
    }

    pub fn colour(&self) -> Option<&str> {
        self.colour.as_deref()
    }

    /// Shows another colour, without telling anyone it was picked.
    pub fn set(&mut self, colour: Option<String>, cx: &mut Context<Self>) {
        self.picker = false;
        self.show(colour, cx);
    }

    /// Takes effect when it next draws, which whoever says so is about to.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn show(&mut self, colour: Option<String>, cx: &mut Context<Self>) {
        // A colour the picker shows already (as after a drag) leaves it be:
        // a grey has no hue of its own.
        if colour.as_deref() != Some(self.hsv.hex().as_str()) {
            self.hsv = shown(colour.as_deref());
        }
        // Left empty without a colour: filling it in would pick one.
        let text = colour.clone().unwrap_or_default();
        self.colour = colour;
        self.custom.update(cx, |f, cx| {
            // The same colour typed another way is left as it is.
            if text.is_empty() || typed_colour(f.value()).as_deref() != Some(text.as_str()) {
                f.set_value(&text, cx);
            }
        });
        cx.notify();
    }

    fn pick(&mut self, colour: Option<String>, cx: &mut Context<Self>) {
        if self.enabled && self.colour != colour {
            self.show(colour, cx);
            cx.emit(Picked);
        }
    }
}

/// What the picker opens at.
fn shown(colour: Option<&str>) -> Hsv {
    Hsv::from_hex(colour.unwrap_or(CUSTOM_DEFAULT)).unwrap_or(Hsv {
        h: 0.,
        s: 0.,
        v: 0.6,
    })
}

impl Render for ColourField {
    /// `.vroles__swatches`: 28px circles 8px apart, then the custom colour
    /// (`.vroles__custom`, 36x30), which opens the picker.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.enabled;
        let ring = active_ring(self.surface, window);
        let swatch = |id: gpui::ElementId, label: &'static str, on: bool| {
            div()
                .id(id)
                .relative()
                .flex_none()
                .size(theme::sp(28.))
                .rounded_full()
                .when(on, |d| d.shadow(ring.clone()))
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .when(enabled, |d| d.cursor_pointer().keyboard())
        };
        let mut swatches = div()
            .id("colour-field")
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme::sp(8.))
            .role(gpui::Role::Group)
            .aria_label("Colour")
            .child(
                swatch("colour-none".into(), "No colour", self.colour.is_none())
                    .border_2()
                    .border_color(theme::CONTROL_HOVER)
                    .child(no_colour_mark())
                    .on_click(cx.listener(|this, _, _, cx| this.pick(None, cx))),
            );
        for (i, (label, hex)) in SWATCHES.iter().enumerate() {
            swatches = swatches.child(
                swatch(
                    ("colour-swatch", i).into(),
                    label,
                    self.colour() == Some(*hex),
                )
                .bg(style::hex_colour(hex).unwrap_or(theme::TEXT_3))
                .on_click(cx.listener(|this, _, _, cx| this.pick(Some((*hex).to_owned()), cx))),
            );
        }
        let custom_colour = self
            .colour()
            .and_then(style::hex_colour)
            .or_else(|| style::hex_colour(CUSTOM_DEFAULT))
            .unwrap_or(theme::TEXT_3);
        let open = self.picker && enabled;
        let trigger = div()
            .id("colour-custom")
            .keyboard()
            .flex_none()
            .w(theme::sp(36.))
            .h(theme::sp(30.))
            .rounded(theme::RADIUS_CONTROL)
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .bg(custom_colour)
            .role(gpui::Role::Button)
            .aria_label("Custom colour")
            .aria_expanded(open)
            .tooltip(crate::ui::tooltip("Custom colour"))
            .when(enabled, |d| d.cursor_pointer())
            .on_click(cx.listener(|this, _, _, cx| {
                this.picker = this.enabled && !this.picker;
                cx.notify();
            }));
        let mut custom = Popover::new(
            "colour-popover",
            open,
            trigger,
            cx.listener(|this, _: &(), _, cx| {
                this.picker = false;
                cx.notify();
            })
            .into_dismiss(),
        )
        .placement(Placement::BelowStart)
        .gap(theme::sp(6.));
        if open {
            custom = custom.content(
                popover_surface()
                    .id("colour-picker")
                    .w(theme::sp(232.))
                    .p(theme::sp(12.))
                    .flex()
                    .flex_col()
                    .gap(theme::sp(12.))
                    .role(gpui::Role::Dialog)
                    .aria_label("Custom colour")
                    .child(picker(
                        self.hsv,
                        &self.areas,
                        cx.listener(|this, hsv: &Hsv, _, cx| {
                            this.hsv = *hsv;
                            this.pick(Some(hsv.hex()), cx);
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(8.))
                            .child(
                                div()
                                    .flex_none()
                                    .size(theme::sp(30.))
                                    .rounded(theme::RADIUS_CONTROL)
                                    .border_1()
                                    .border_color(theme::CONTROL_BORDER)
                                    .bg(custom_colour),
                            )
                            .child(div().flex_1().min_w_0().child(self.custom.clone())),
                    ),
            );
        }
        swatches.child(custom)
    }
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
    fn typed_colours_are_kept_as_the_server_keeps_them() {
        assert_eq!(typed_colour(" #A1B2C3 "), Some("#a1b2c3".into()));
        assert_eq!(typed_colour("a1b2c3"), Some("#a1b2c3".into()));
        assert_eq!(typed_colour("#a1b2c"), None);
        assert_eq!(typed_colour("url(x)"), None);
    }

    #[gpui::test]
    fn only_a_picked_colour_is_told(cx: &mut gpui::TestAppContext) {
        let field = cx.new(|cx| ColourField::new(theme::CANVAS, cx));
        let told = Rc::new(Cell::new(0));
        let count = told.clone();
        let _told = cx
            .update(|cx| cx.subscribe(&field, move |_, _: &Picked, _| count.set(count.get() + 1)));
        let colour = |cx: &mut gpui::TestAppContext| field.read_with(cx, |f, _| f.colour.clone());
        field.update(cx, |f, cx| f.set(Some("#46a758".into()), cx));
        cx.run_until_parked();
        assert_eq!((colour(cx).as_deref(), told.get()), (Some("#46a758"), 0));
        // Typed, half typed and taken away.
        let custom = field.read_with(cx, |f, _| f.custom.clone());
        custom.update(cx, |f, cx| f.set_value("#E5484D", cx));
        cx.run_until_parked();
        assert_eq!((colour(cx).as_deref(), told.get()), (Some("#e5484d"), 1));
        custom.update(cx, |f, cx| f.set_value("#E5", cx));
        cx.run_until_parked();
        assert_eq!((colour(cx).as_deref(), told.get()), (Some("#e5484d"), 1));
        field.update(cx, |f, cx| f.pick(None, cx));
        cx.run_until_parked();
        assert_eq!((colour(cx), told.get()), (None, 2));
        custom.read_with(cx, |f, _| assert_eq!(f.value(), ""));
        field.update(cx, |f, cx| {
            f.set_enabled(false);
            f.pick(Some("#46a758".into()), cx);
        });
        assert_eq!(colour(cx), None);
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
