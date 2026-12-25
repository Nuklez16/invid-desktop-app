//! The floating pill over a message list that is scrolled well back from its
//! newest message: "You're viewing older messages" and a "Jump to present"
//! chip, or the count of messages that arrived meanwhile.
use crate::theme;
use crate::theme::sp;
use crate::ui::focus::Keyboard;
use gpui::{
    AnyElement, App, ClickEvent, ElementId, FontWeight, IntoElement, ListState, RenderOnce,
    SharedString, Window, div, prelude::*,
};

/// How far (px) from the newest message the list must be before the pill
/// shows: about 6 to 7 notches of a mouse wheel.
pub const JUMP_AFTER: f32 = 400.;

/// How far the list is from its newest message, in pixels.
pub fn distance_from_end(list: &ListState) -> f32 {
    // The scroll offset is negative by how far the content has moved.
    let away = list.max_offset_for_scrollbar().y + list.scroll_px_offset_for_scrollbar().y;
    f32::from(away).max(0.)
}

/// Whether the pill shows: far from the end, or with messages not yet seen.
pub fn wanted(list: &ListState, unseen: usize) -> bool {
    unseen > 0 || distance_from_end(list) > JUMP_AFTER
}

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct JumpPill {
    id: ElementId,
    unseen: usize,
    on_click: Option<Click>,
    over: Option<AnyElement>,
}

impl JumpPill {
    pub fn new(id: impl Into<ElementId>, unseen: usize) -> Self {
        Self {
            id: id.into(),
            unseen,
            on_click: None,
            over: None,
        }
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(f));
        self
    }

    /// Drawn behind it, as large as it is.
    pub fn over(mut self, element: impl IntoElement) -> Self {
        self.over = Some(element.into_any_element());
        self
    }

    fn text(&self) -> SharedString {
        match self.unseen {
            0 => "You're viewing older messages".into(),
            1 => "1 new message".into(),
            n => format!("{n} new messages").into(),
        }
    }
}

impl RenderOnce for JumpPill {
    /// Absolutely placed: the caller's container is the positioned one, and
    /// the pill sits 8px above its bottom edge, centred.
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let text = self.text();
        let click = self.on_click;
        div()
            .absolute()
            .bottom(sp(8.))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(10.))
                    .py(sp(6.))
                    .pl(sp(12.))
                    .pr(sp(6.))
                    .rounded(theme::RADIUS_PILL)
                    .border_1()
                    .border_color(theme::CONTROL_BORDER)
                    .bg(theme::RAISED)
                    .shadow(theme::shadow_pop())
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_2)
                    .whitespace_nowrap()
                    .relative()
                    .children(self.over)
                    .child(text)
                    .child(
                        div()
                            .id(self.id)
                            .keyboard()
                            .px(sp(12.))
                            .py(sp(4.))
                            .rounded(theme::RADIUS_PILL)
                            .bg(theme::ACCENT)
                            .hover(|s| s.bg(theme::ACCENT_HOVER))
                            .text_color(theme::WHITE)
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .when_some(click, |d, f| d.on_click(move |e, w, cx| f(e, w, cx)))
                            .child("Jump to present"),
                    ),
            )
    }
}
