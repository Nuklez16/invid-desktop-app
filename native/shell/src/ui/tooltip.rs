//! The tooltip a control shows on hover, standing in for 1.0.0's `title`.
use crate::theme;
use crate::theme::sp;
use gpui::{AnyView, App, Context, IntoElement, Render, SharedString, Window, div, prelude::*};

pub struct Tooltip {
    text: SharedString,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .mt(sp(6.))
            .px(sp(8.))
            .py(sp(4.))
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::RAISED)
            .shadow(theme::shadow_pop())
            .text_size(theme::TEXT_META)
            .line_height(sp(18.))
            .text_color(theme::TEXT)
            .font(theme::ui_font(gpui::FontWeight::NORMAL))
            .relative()
            .child(super::cover::cover(theme::RADIUS_CONTROL))
            .child(self.text.clone())
    }
}

/// For `.tooltip(..)` on a stateful element.
pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
}
