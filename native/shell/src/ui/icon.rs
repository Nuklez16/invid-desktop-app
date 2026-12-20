//! `Icon` from ui.tsx: a Material Symbols outline (or filled) drawing, or one
//! of glyphs.tsx's own, tinted by its colour. Default 20px, like `.icon`.
use crate::{assets, theme};
use gpui::{
    AbsoluteLength, AnyElement, App, Bounds, Hsla, IntoElement, LineCap, PathBuilder, PathStyle,
    Pixels, RenderOnce, SharedString, StrokeOptions, Window, canvas, div, point, prelude::*, svg,
};

#[derive(IntoElement)]
pub struct Icon {
    name: SharedString,
    size: AbsoluteLength,
    fill: bool,
    colour: Hsla,
    hover: Option<(SharedString, Hsla)>,
}

impl Icon {
    pub fn new(name: impl Into<SharedString>) -> Self {
        let name = name.into();
        debug_assert!(assets::has_icon(&name), "no icon named {name}");
        Self {
            name,
            size: theme::ICON.into(),
            fill: false,
            colour: theme::colour(theme::TEXT),
            hover: None,
        }
    }

    pub fn size(mut self, size: impl Into<AbsoluteLength>) -> Self {
        self.size = size.into();
        self
    }

    /// The filled drawing (`.icon--fill`).
    pub fn fill(mut self, fill: bool) -> Self {
        self.fill = fill;
        self
    }

    pub fn color(mut self, colour: impl Into<Hsla>) -> Self {
        self.colour = colour.into();
        self
    }

    /// The colour while the pointer is over the element named `group`, for an
    /// icon inside a button whose text colour changes on hover.
    pub fn hover_color(mut self, group: impl Into<SharedString>, colour: impl Into<Hsla>) -> Self {
        self.hover = Some((group.into(), colour.into()));
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        svg()
            .path(assets::icon_path(&self.name, self.fill))
            .flex_none()
            .size(self.size)
            .text_color(self.colour)
            .when_some(self.hover, |icon, (group, colour)| {
                icon.group_hover(group, move |style| style.text_color(colour))
            })
    }
}

/// 1.0.0's `.icon-off::after`: a 2px slash across 84% of the icon from
/// bottom left to top right, ringed 1.5px in `gap`, the colour behind it.
/// It fills its parent, which should be the icon's size.
pub fn slash(colour: Hsla, gap: Hsla) -> AnyElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let c = bounds.center();
            let k = theme::scaled(1., window).as_f32();
            // 1.0.0's slash is a rounded 2px bar 84% of the icon long, its
            // ring 1.5px beyond that. A round cap reaches past a stroke's end
            // by half its width, so both strokes stop 1px short of the bar's
            // ends to reach as far as 1.0.0's did.
            let half = gpui::px((bounds.size.width.as_f32() * 0.42 - k) / std::f32::consts::SQRT_2);
            let line = |width: f32, colour: Hsla, window: &mut Window| {
                let mut path = PathBuilder::stroke(gpui::px(width * k)).with_style(
                    PathStyle::Stroke(StrokeOptions {
                        line_width: width * k,
                        line_cap: LineCap::Round,
                        ..Default::default()
                    }),
                );
                path.move_to(point(c.x - half, c.y + half));
                path.line_to(point(c.x + half, c.y - half));
                if let Ok(path) = path.build() {
                    window.paint_path(path, colour);
                }
            };
            line(5., gap, window);
            line(2., colour, window);
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
    .into_any_element()
}

/// `OffIcon` inside a button: the icon crossed out, its colours and the
/// slash's gap switching while the pointer is over `group`, since the
/// button's background changes then.
pub(crate) fn off_in_button(
    icon: Icon,
    group: SharedString,
    rest: (Hsla, Hsla),
    hover: (Hsla, Hsla),
) -> AnyElement {
    let size = icon.size;
    let layer = |visible: bool, (colour, gap): (Hsla, Hsla)| {
        let shown = group.clone();
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .when(!visible, |d| d.invisible())
            .group_hover(
                shown,
                move |s| if visible { s.invisible() } else { s.visible() },
            )
            .child(slash(colour, gap))
    };
    div()
        .relative()
        .flex_none()
        .size(size)
        .child(icon.color(rest.0).hover_color(group.clone(), hover.0))
        .child(layer(true, rest))
        .child(layer(false, hover))
        .into_any_element()
}
