//! `CopyButton`: a 28px [`IconButton`] that puts a text on the clipboard and
//! shows a check for a moment, for a block of code.
use crate::ui::IconButton;
use gpui::{
    App, ClipboardItem, ElementId, FocusHandle, IntoElement, MouseButton, RenderOnce, SharedString,
    Task, Window, div, prelude::*,
};
use std::time::Duration;

/// How long the check stays after a copy.
const SHOWN: Duration = Duration::from_millis(1500);

/// Something was just copied, until the timer ends.
#[derive(Default)]
struct Copied(Option<Task<()>>);

#[derive(IntoElement)]
pub struct CopyButton {
    id: ElementId,
    label: SharedString,
    text: String,
    focus: Option<FocusHandle>,
}

impl CopyButton {
    /// Copies `text`; `label` names the button and is its tooltip.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        text: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            text: text.into(),
            focus: None,
        }
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let copied = window.use_keyed_state(self.id.clone(), cx, |_, _| Copied::default());
        let done = copied.read(cx).0.is_some();
        let icon = if done { "check" } else { "content_copy" };
        let text = self.text;
        div()
            .debug_selector(move || if done { "copy-done" } else { "copy" }.into())
            // A press here is not one on the text around it, which would
            // clear what is selected there.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                IconButton::new(self.id, icon, self.label)
                    .icon_size(crate::theme::sp(18.))
                    .when_some(self.focus, |b, handle| b.track_focus(&handle))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        copied.update(cx, |state, cx| {
                            state.0 = Some(cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(SHOWN).await;
                                let _ = this.update(cx, |state, cx| {
                                    state.0 = None;
                                    cx.notify();
                                });
                            }));
                            cx.notify();
                        });
                    }),
            )
    }
}
