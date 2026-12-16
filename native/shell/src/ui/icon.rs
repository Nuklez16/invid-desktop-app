//! `Icon` from ui.tsx: a Material Symbols outline (or filled) drawing, or one
//! of glyphs.tsx's own, tinted by its colour. Default 20px, like `.icon`.
use crate::{assets, theme};
use gpui::{
    AbsoluteLength, App, Hsla, IntoElement, RenderOnce, SharedString, Window, prelude::*, svg,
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
