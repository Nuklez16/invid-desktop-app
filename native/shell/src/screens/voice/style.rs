//! Small pieces Voice mode draws in many places: server tiles, the slashed
//! "off" icon, signal bars, counts, the connection ring, dots.
use crate::{theme, ui::Icon};
use gpui::{
    AnyElement, Bounds, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, Hsla,
    IntoElement, LineCap, PathBuilder, PathStyle, Pixels, Rgba, SharedString, StrokeOptions,
    canvas, div, point, prelude::*,
};

/// `--ui-font-mono`: the system's monospace face, as 1.0.0's WebView chose it.
/// A by-value handler (`on_change(usize, ..)`) from a listener taking a
/// reference, as `cx.listener` makes.
pub fn owned<T: 'static>(
    f: impl Fn(&T, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl Fn(T, &mut gpui::Window, &mut gpui::App) + 'static {
    move |v, w, cx| f(&v, w, cx)
}

pub fn mono_font() -> Font {
    Font {
        family: if cfg!(windows) {
            "Consolas".into()
        } else {
            "DejaVu Sans Mono".into()
        },
        features: FontFeatures::default(),
        fallbacks: Some(FontFallbacks::from_fonts(vec![
            "monospace".into(),
            crate::assets::FONT_EMOJI.into(),
        ])),
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    }
}

/// Parses a role or server colour `#rrggbb`; anything else is None.
pub fn hex_colour(value: &str) -> Option<Rgba> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Rgba {
        r: ((v >> 16) & 0xff) as f32 / 255.,
        g: ((v >> 8) & 0xff) as f32 / 255.,
        b: (v & 0xff) as f32 / 255.,
        a: 1.,
    })
}

pub fn with_alpha(mut colour: Rgba, a: f32) -> Rgba {
    colour.a = a;
    colour
}

/// `.vtile`: a square standing for a server, with its initials.
pub fn tile(
    initials: impl Into<SharedString>,
    side: f32,
    font: f32,
    radius: gpui::Rems,
) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(theme::sp(side))
        .rounded(radius)
        .bg(theme::MUTED_FILL)
        .child(
            crate::ui::Spaced::new(initials)
                .font(theme::display_font())
                .size(theme::sp(font))
                .line_height(theme::sp(font))
                .tracking(0.04),
        )
}

/// An icon with 1.0.0's slash across it (`OffIcon`), the slash ringed in
/// the surface it sits on.
pub fn off_icon(
    name: impl Into<SharedString>,
    size: f32,
    colour: Hsla,
    surface: Rgba,
) -> AnyElement {
    let side = theme::sp(size);
    div()
        .relative()
        .flex_none()
        .size(side)
        .child(Icon::new(name).size(side).color(colour))
        .child(crate::ui::icon::slash(colour, theme::colour(surface)))
        .into_any_element()
}

/// Three signal bars (`.vsignal`), coloured by level.
pub fn signal(level: u8) -> impl IntoElement {
    let colour = match level {
        3 => theme::ONLINE,
        2 => Rgba {
            r: 0xf0 as f32 / 255.,
            g: 0xa7 as f32 / 255.,
            b: 0x3a as f32 / 255.,
            a: 1.,
        },
        _ => theme::DANGER_TEXT,
    };
    let bar = |n: u8, h: f32| {
        let lit = match level {
            3 => true,
            2 => n <= 2,
            _ => n == 1,
        };
        div()
            .w(theme::sp(3.))
            .h(theme::sp(h))
            .rounded(theme::sp(1.))
            .bg(if lit {
                colour
            } else {
                with_alpha(theme::TEXT_3, 0.35)
            })
    };
    div()
        .flex()
        .flex_none()
        .items_end()
        .gap(theme::sp(1.))
        .h(theme::sp(12.))
        .child(bar(1, 5.))
        .child(bar(2, 8.))
        .child(bar(3, 11.))
}

/// `.count` in its square (unread) or mention (pill) form.
pub fn count(text: impl Into<SharedString>, mention: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(theme::sp(20.))
        .h(theme::sp(20.))
        .px(theme::sp(6.))
        .rounded(if mention {
            theme::RADIUS_PILL
        } else {
            theme::RADIUS_CONTROL
        })
        .bg(if mention {
            theme::ACCENT
        } else {
            theme::CONTROL_HOVER
        })
        .text_color(theme::WHITE)
        .text_size(theme::sp(11.))
        .font_weight(FontWeight::BOLD)
        .line_height(theme::sp(20.))
        .whitespace_nowrap()
        .child(text.into())
}

/// A round dot.
pub fn dot(size: f32, colour: Rgba) -> gpui::Div {
    div()
        .flex_none()
        .size(theme::sp(size))
        .rounded_full()
        .bg(colour)
}

/// How a server's Connection is, at the bottom right corner of its button
/// or tile, ringed in `surface`: a dot in the state's colour, or the voice
/// sign on the server voice is on. Nothing for one that isn't connected and
/// needs nothing. Place inside a relative box. It reaches 3px below, and
/// `RailBadge` 5px above: the rail's gap, so neither covers the other.
pub fn server_mark(
    signal: &super::session::ServerSignal,
    surface: Rgba,
) -> Option<gpui::Stateful<gpui::Div>> {
    use super::session::ServerState;
    let (name, colour) = match signal.state {
        ServerState::Off => return None,
        ServerState::Connected if signal.voice => ("voice", theme::ONLINE),
        ServerState::Connected => ("connected", theme::ONLINE),
        ServerState::Waiting => ("waiting", theme::WARN),
        ServerState::Offline => ("offline", theme::TEXT_3),
        ServerState::Needs => ("needs", theme::WARN),
        ServerState::Lost => ("lost", theme::DANGER_TEXT),
    };
    let mark = div()
        .id(name)
        .absolute()
        .rounded(theme::RADIUS_PILL)
        .bg(surface);
    Some(if name == "voice" {
        mark.right(theme::sp(-8.))
            .bottom(theme::sp(-3.))
            .p(theme::sp(2.))
            .child(
                Icon::new("graphic_eq")
                    .size(theme::sp(16.))
                    .color(theme::ONLINE),
            )
    } else {
        // The ring is padding, so the colour can't show at its edge.
        mark.right(theme::sp(-5.))
            .bottom(theme::sp(-3.))
            .p(theme::sp(3.))
            .child(dot(10., colour))
    })
}

/// The circle round a server's initials (`.vstate__ring`): its track, and
/// an arc from the top for `fraction` of the way round (1 is full).
pub fn ring(side: f32, stroke: f32, fraction: f32, start: f32, tone: Rgba) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let c = bounds.center();
            let k = theme::scaled(1., window).as_f32();
            let _ = side;
            let r = bounds.size.width.as_f32() / 2. - 4. * k;
            let px = gpui::px;
            let circle = |from: f32, sweep: f32, colour: Hsla, window: &mut gpui::Window| {
                let mut path = PathBuilder::stroke(px(stroke * k)).with_style(PathStyle::Stroke(
                    StrokeOptions {
                        line_width: stroke * k,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    },
                ));
                let at = |t: f32| {
                    let a = (t * 360. - 90.).to_radians();
                    point(c.x + px(r * a.cos()), c.y + px(r * a.sin()))
                };
                if sweep >= 0.999 {
                    path.move_to(at(0.));
                    path.arc_to(point(px(r), px(r)), px(0.), true, true, at(0.5));
                    path.arc_to(point(px(r), px(r)), px(0.), true, true, at(0.9999));
                    path.close();
                } else if sweep > 0. {
                    path.move_to(at(from));
                    path.arc_to(
                        point(px(r), px(r)),
                        px(0.),
                        sweep > 0.5,
                        true,
                        at(from + sweep),
                    );
                } else {
                    return;
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            };
            circle(0., 1., theme::colour(theme::BORDER), window);
            circle(start, fraction, theme::colour(tone), window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size(theme::sp(side))
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn role_colours_parse_only_hex() {
        assert!(hex_colour("#ff00aa").is_some());
        assert!(hex_colour("ff00aa").is_none());
        assert!(hex_colour("#ff00a").is_none());
        assert!(hex_colour("red").is_none());
        assert!(hex_colour("#gg0000").is_none());
    }
}
