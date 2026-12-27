//! Counts: `.count` (an unread count in a list) and `.tool__badge` (the
//! title bar's corner badge, ringed in the tools group's colour).
use crate::theme;
use crate::theme::sp;
use gpui::{App, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*};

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
            .min_w(sp(18.))
            .h(sp(18.))
            .px(sp(5.))
            .rounded(theme::RADIUS_PILL)
            .bg(if self.muted {
                theme::CONTROL_HOVER
            } else {
                theme::ACCENT
            })
            .text_color(theme::WHITE)
            .text_size(theme::TEXT_OVERLINE)
            .font_weight(FontWeight::BOLD)
            .line_height(sp(18.))
            .whitespace_nowrap()
            .child(count_text(self.count))
    }
}

/// The corner badge on a button of the server rail, ringed in the rail's
/// colour. Place inside a relative button.
#[derive(IntoElement)]
pub struct RailBadge(pub usize);

impl RenderOnce for RailBadge {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        // The ring is padding, as in `ToolBadge`.
        div()
            .absolute()
            .top(sp(-5.))
            .right(sp(-8.))
            .p(sp(2.))
            .rounded(theme::RADIUS_PILL)
            .bg(theme::CANVAS)
            .text_color(theme::TEXT)
            .child(Count::new(self.0))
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
            .top(sp(-5.))
            .right(sp(-5.))
            .p(sp(2.))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .child(
                div()
                    .flex()
                    .justify_center()
                    .min_w(sp(20.))
                    .h(sp(14.))
                    .px(sp(3.))
                    .rounded(sp(2.))
                    .bg(theme::ACCENT)
                    .text_color(theme::WHITE)
                    .text_size(theme::TEXT_OVERLINE)
                    .font_weight(FontWeight::BOLD)
                    .line_height(sp(14.))
                    .whitespace_nowrap()
                    .child(count_text(self.count)),
            )
    }
}
