//! `ConfirmDialog` from confirm.tsx: a question, Cancel, and the action as the
//! primary button, which takes focus. The owner runs the action, shows
//! `busy` while it does, and closes the dialog when it is done.
use crate::ui::{
    button::Button,
    dialog::{Dialog, dialog_text},
    focus,
};
use gpui::{App, ElementId, IntoElement, RenderOnce, SharedString, Window};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub title: SharedString,
    pub body: SharedString,
    pub label: SharedString,
}

impl Confirm {
    /// The question before deleting a message. Holding Shift on Delete skips it.
    pub fn delete_message() -> Self {
        Self {
            title: "Delete message".into(),
            body: "Delete this message for everyone? Hold Shift when you click Delete to skip this question.".into(),
            label: "Delete".into(),
        }
    }
}

type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct ConfirmDialog {
    id: ElementId,
    confirm: Confirm,
    busy: bool,
    on_close: Handler,
    on_confirm: Handler,
}

impl ConfirmDialog {
    pub fn new(
        id: impl Into<ElementId>,
        confirm: Confirm,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            confirm,
            busy: false,
            on_close: Rc::new(on_close),
            on_confirm: Rc::new(on_confirm),
        }
    }

    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

impl RenderOnce for ConfirmDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let primary_id = SharedString::from(format!("{:?}-confirm", self.id));
        let primary = focus::handle(primary_id.clone(), window, cx);
        let (close, cancel, confirm) = (
            self.on_close.clone(),
            self.on_close.clone(),
            self.on_confirm.clone(),
        );
        Dialog::new(self.id, self.confirm.title, move |w, cx| close(w, cx))
            .autofocus(&primary)
            .child(dialog_text(self.confirm.body))
            .footer(
                Button::new("confirm-cancel", "Cancel")
                    .ghost()
                    .on_click(move |_, w, cx| cancel(w, cx)),
            )
            .footer(
                Button::new(primary_id, self.confirm.label)
                    .primary()
                    .disabled(self.busy)
                    .track_focus(&primary)
                    .on_click(move |_, w, cx| confirm(w, cx)),
            )
    }
}
