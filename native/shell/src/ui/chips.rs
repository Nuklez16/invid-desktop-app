//! `.chips` and `.chip` (messages.css): the recipient box of New message,
//! holding chosen people as chips beside a bare text field.
use crate::theme;
use crate::theme::sp;
use crate::ui::icon::Icon;
use gpui::{
    App, Div, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*,
};
use std::rc::Rc;

/// The box. Put chips and a `FieldChrome::Bare` text field inside; pass
/// whether the field has focus for the accent border.
pub fn chips_box(focused: bool) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(sp(6.))
        .min_h(theme::CONTROL_LG)
        .py(sp(6.))
        .px(sp(10.))
        .border_1()
        .border_color(if focused {
            theme::ACCENT
        } else {
            theme::CONTROL_BORDER
        })
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::SUNKEN)
        .when(focused, |d| d.shadow(theme::focus_ring()))
        .cursor_text()
}

#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    on_remove: Option<crate::ui::Handler>,
}

impl Chip {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            on_remove: None,
        }
    }

    pub fn on_remove(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_remove = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let label = self.label.clone();
        div()
            .id(self.id)
            .flex()
            .items_center()
            .gap(sp(4.))
            .h(theme::CONTROL_SM)
            .pl(sp(10.))
            .pr(sp(4.))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::MUTED_FILL)
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.label)
            .when_some(self.on_remove, |d, remove| {
                d.child(
                    div()
                        .id("remove")
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(format!("Remove {label}")))
                        .tab_index(0)
                        .flex()
                        .p(sp(2.))
                        .cursor_pointer()
                        .group("chip-remove")
                        .child(
                            Icon::new("close")
                                .size(sp(16.))
                                .color(theme::TEXT_3)
                                .hover_color("chip-remove", theme::TEXT),
                        )
                        .on_click(move |_, w, cx| remove(w, cx)),
                )
            })
    }
}
