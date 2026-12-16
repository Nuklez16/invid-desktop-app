//! `Switch` from ui.tsx (`.switch`): a labelled on/off track with an optional
//! hint under the label.
use crate::theme;
use crate::theme::sp;
use crate::ui::focus;
use gpui::{App, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*};
use std::rc::Rc;

type Change = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    checked: bool,
    label: SharedString,
    hint: Option<SharedString>,
    hint_font: Option<gpui::Font>,
    disabled: bool,
    on_change: Option<Change>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            checked,
            label: label.into(),
            hint: None,
            hint_font: None,
            disabled: false,
            on_change: None,
        }
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// The hint's face: monospace for a `<code>` hint (a sound's id).
    pub fn hint_font(mut self, font: gpui::Font) -> Self {
        self.hint_font = Some(font);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

/// The 36x20 track and its knob, alone, for rows that lay out their own text.
pub fn track(checked: bool) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .w(sp(36.))
        .h(sp(20.))
        .rounded(theme::RADIUS_PILL)
        .bg(if checked {
            theme::ACCENT
        } else {
            theme::CONTROL_HOVER
        })
        .child(
            div()
                .absolute()
                .top(sp(2.))
                .left(if checked { sp(18.) } else { sp(2.) })
                .size(sp(16.))
                .rounded(theme::RADIUS_PILL)
                .bg(theme::WHITE),
        )
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = focus::handle(self.id.clone(), window, cx);
        let ring = focus::visible(&handle, window);
        let checked = self.checked;
        let change = self.on_change.filter(|_| !self.disabled);
        div()
            .id(self.id)
            .track_focus(&handle)
            .role(gpui::Role::Switch)
            .aria_label(self.label.clone())
            .aria_toggled(if checked {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .flex()
            .items_center()
            .gap(sp(12.))
            .when(!self.disabled, |d| d.cursor_pointer())
            // 1.0.0's `.switch` drew a disabled switch as any other; its
            // hint says why it cannot change.
            .child(track(checked).when(ring, |t| t.child(focus::ring(theme::RADIUS_PILL))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(sp(2.))
                    .child(self.label)
                    .when_some(self.hint, |d, hint| {
                        d.child(
                            div()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .when_some(self.hint_font, |d, font| d.font(font))
                                .child(hint),
                        )
                    }),
            )
            .when_some(change, |d, change| {
                d.on_click(move |_, window, cx| change(!checked, window, cx))
            })
    }
}
