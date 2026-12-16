//! `.check` from base.css: an 18px box, accent and ticked when checked.
use crate::theme;
use crate::theme::sp;
use crate::ui::{focus, icon::Icon};
use gpui::{
    AnyElement, App, ElementId, IntoElement, RenderOnce, SharedString, Window, div, prelude::*,
};
use std::rc::Rc;

type Change = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    checked: bool,
    label: SharedString,
    /// Laid out as `.setup__option`, with this line under the label.
    hint: Option<Option<SharedString>>,
    /// Drawn between the box and the label, such as a role's colour dot.
    lead: Option<AnyElement>,
    disabled: bool,
    on_change: Option<Change>,
}

impl Checkbox {
    pub fn new(id: impl Into<ElementId>, checked: bool, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            checked,
            label: label.into(),
            hint: None,
            lead: None,
            disabled: false,
            on_change: None,
        }
    }

    /// Lays the label out as setup's options (`.setup__option`): the box by
    /// its first line, and any hint under it in small grey text.
    pub fn hint(mut self, hint: Option<SharedString>) -> Self {
        self.hint = Some(hint);
        self
    }

    /// Something between the box and the label.
    pub fn lead(mut self, element: impl IntoElement) -> Self {
        self.lead = Some(element.into_any_element());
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

impl RenderOnce for Checkbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = focus::handle(self.id.clone(), window, cx);
        let ring = focus::visible(&handle, window);
        let checked = self.checked;
        let change = self.on_change.filter(|_| !self.disabled);
        let hinted = self.hint.is_some();
        let label = match self.hint {
            None => self.label.clone().into_any_element(),
            Some(hint) => div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .line_height(gpui::relative(1.25))
                .child(self.label.clone())
                .children(hint.map(|hint| {
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(hint)
                }))
                .into_any_element(),
        };
        div()
            .id(self.id)
            .track_focus(&handle)
            .role(gpui::Role::CheckBox)
            .aria_label(self.label.clone())
            .aria_toggled(if checked {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .flex()
            .when(!hinted, |d| d.items_center())
            .when(hinted, |d| d.items_start())
            .gap(sp(12.))
            .when(!self.disabled, |d| d.cursor_pointer())
            .when(self.disabled, |d| d.opacity(0.5))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(sp(18.))
                    .when(hinted, |d| d.mt(sp(1.)))
                    .border_1()
                    .border_color(if checked {
                        theme::ACCENT
                    } else {
                        theme::CONTROL_HOVER
                    })
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(if checked {
                        theme::ACCENT
                    } else {
                        theme::SUNKEN
                    })
                    .when(checked, |d| {
                        d.child(Icon::new("check").size(sp(16.)).color(theme::WHITE))
                    })
                    .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL))),
            )
            .children(self.lead)
            .child(label)
            .when_some(change, |d, change| {
                d.on_click(move |_, window, cx| change(!checked, window, cx))
            })
    }
}
