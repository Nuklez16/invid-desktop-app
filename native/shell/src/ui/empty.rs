//! `EmptyState` from ui.tsx (`.empty`): an icon, a title and a line under it.
use crate::theme;
use crate::theme::sp;
use crate::ui::icon::Icon;
use gpui::{App, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*};

#[derive(IntoElement)]
pub struct EmptyState {
    icon: SharedString,
    title: SharedString,
    sub: SharedString,
}

impl EmptyState {
    pub fn new(
        icon: impl Into<SharedString>,
        title: impl Into<SharedString>,
        sub: impl Into<SharedString>,
    ) -> Self {
        Self {
            icon: icon.into(),
            title: title.into(),
            sub: sub.into(),
        }
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .max_w_full()
            .items_center()
            .gap(sp(6.))
            .px(sp(24.))
            .py(sp(48.))
            .text_center()
            .text_color(theme::TEXT_3)
            .child(Icon::new(self.icon).size(sp(32.)).color(theme::TEXT_3))
            .child(
                div()
                    .text_color(theme::TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .child(
                div()
                    .max_w_full()
                    .text_size(theme::TEXT_META)
                    .child(self.sub),
            )
    }
}
