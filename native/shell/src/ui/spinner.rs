//! `.spinner` and `Spinner` (`.busy`) from ui.tsx: a 36px ring with an accent
//! quarter turning every 0.8s (still under reduced motion), over a label.
use crate::theme;
use crate::theme::sp;
use crate::ui::label::overline;
use gpui::{
    App, IntoElement, RenderOnce, SharedString, TimedTransformation, Transformation, Window, div,
    prelude::*, radians, svg,
};
use std::time::Duration;

const TRACK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><circle cx="18" cy="18" r="16.5" fill="none" stroke="#000" stroke-width="3"/></svg>"##;
// The top border of a round box: a quarter of the ring, centred on the top.
const ARC: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 36 36"><path d="M6.33 6.33A16.5 16.5 0 0 1 29.67 6.33" fill="none" stroke="#000" stroke-width="3"/></svg>"##;

#[derive(IntoElement)]
pub struct Spinner {
    size: gpui::Rems,
}

impl Spinner {
    pub fn new() -> Self {
        Self { size: sp(36.) }
    }

    pub fn size(mut self, size: gpui::Rems) -> Self {
        self.size = size;
        self
    }
}

impl Default for Spinner {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderOnce for Spinner {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .relative()
            .flex_none()
            .size(self.size)
            .child(
                svg()
                    .data(TRACK)
                    .absolute()
                    .size(self.size)
                    .text_color(theme::CONTROL_BORDER),
            )
            .child(
                svg()
                    .data(ARC)
                    .absolute()
                    .size(self.size)
                    .text_color(theme::ACCENT)
                    .with_timed_transformation(TimedTransformation::rotation(
                        Duration::from_millis(800),
                        Transformation::rotate(radians(0.)),
                    )),
            )
    }
}

/// `Spinner` from ui.tsx: the ring over an overline label, `role="status"`.
#[derive(IntoElement)]
pub struct Busy {
    label: SharedString,
}

impl Busy {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
        }
    }
}

impl RenderOnce for Busy {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .id("busy")
            .role(gpui::Role::Status)
            .aria_label(self.label.clone())
            .flex()
            .flex_col()
            .items_center()
            .gap(sp(14.))
            .child(Spinner::new())
            .child(overline(self.label).color(theme::TEXT_2))
    }
}
