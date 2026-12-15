//! Counts: `.count` (an unread count in a list) and `.tool__badge` (the
//! title bar's corner badge, ringed in the tools group's colour).
use crate::theme;
use gpui::{App, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*, px};

/// Shows "99+" past 99, as 1.0.0 did.
pub fn count_text(count: usize) -> SharedString {
    if count > 99 {
        "99+".into()
    } else {
        count.to_string().into()
    }
}

#[derive(IntoElement)]
pub struct Count {
    count: usize,
    muted: bool,
}

impl Count {
    pub fn new(count: usize) -> Self {
        Self {
            count,
            muted: false,
        }
    }

    /// `.count--muted`: for a muted conversation.
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }
}

impl RenderOnce for Count {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .justify_center()
            .min_w(px(18.))
            .h(px(18.))
            .px(px(5.))
            .rounded(theme::RADIUS_PILL)
            .bg(if self.muted {
                theme::CONTROL_HOVER
            } else {
                theme::ACCENT
            })
            .text_color(theme::WHITE)
            .text_size(theme::TEXT_OVERLINE)
            .font_weight(FontWeight::BOLD)
            .line_height(px(18.))
            .child(count_text(self.count))
    }
}

/// The corner badge on a title bar tool. Place inside a relative 36px button.
#[derive(IntoElement)]
pub struct ToolBadge {
    count: usize,
}

impl ToolBadge {
    pub fn new(count: usize) -> Self {
        Self { count }
    }
}

impl RenderOnce for ToolBadge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // A 2px ring in the tools group's colour, drawn as padding rather
        // than a border so the red cannot show at the corners.
        div()
            .absolute()
            .top(px(-5.))
            .right(px(-5.))
            .p(px(2.))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .min_w(px(20.))
                    .h(px(14.))
                    .px(px(3.))
                    .rounded(px(2.))
                    .bg(theme::ACCENT)
                    .text_color(theme::WHITE)
                    .text_size(theme::TEXT_OVERLINE)
                    .font_weight(FontWeight::BOLD)
                    .line_height(px(14.))
                    .child(count_text(self.count)),
            )
    }
}
