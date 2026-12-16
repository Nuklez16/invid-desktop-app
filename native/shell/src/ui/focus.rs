//! Keyboard focus for stateless components: a focus handle kept across frames
//! under an element id, and the `:focus-visible` outline (2px accent, 2px
//! out from the element) that base.css draws around a control.
use crate::theme;
use crate::theme::sp;
use gpui::{App, Div, ElementId, FocusHandle, Rems, Window, div, prelude::*};

/// A tab stop that lives as long as the element with `id` keeps rendering.
pub fn handle(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(id, cx, |_, cx| cx.focus_handle().tab_stop(true))
        .read(cx)
        .clone()
}

/// A custom control that Tab reaches, as 1.0.0's `<button>` was: Enter and
/// Space click it, and the keyboard's focus shows as a ring around it.
pub trait Keyboard: InteractiveElement + Sized {
    fn keyboard(self) -> Self {
        self.tab_index(0)
            .focus_visible(|s| s.shadow(theme::keyboard_ring()))
    }
}

impl<T: InteractiveElement> Keyboard for T {}

/// Whether to draw the outline: focused, and the last input was the keyboard.
pub fn visible(handle: &FocusHandle, window: &Window) -> bool {
    handle.is_focused(window) && window.last_input_was_keyboard()
}

/// The outline, laid over a relatively positioned control of `radius`.
pub fn ring(radius: Rems) -> Div {
    outline(radius, sp(2.))
}

/// An outline `offset` outside the control (negative to draw inside it).
pub fn outline(radius: Rems, offset: Rems) -> Div {
    let inset = sp(-(theme::design(offset) + 2.));
    div()
        .absolute()
        .top(inset)
        .left(inset)
        .right(inset)
        .bottom(inset)
        .border_2()
        .border_color(theme::ACCENT)
        .rounded(sp(theme::design(radius) + theme::design(offset) + 2.))
}
