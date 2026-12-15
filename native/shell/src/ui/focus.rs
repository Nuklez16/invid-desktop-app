//! Keyboard focus for stateless components: a focus handle kept across frames
//! under an element id, and the `:focus-visible` outline (2px accent, 2px
//! out from the element) that base.css draws around a control.
use crate::theme;
use gpui::{App, Div, ElementId, FocusHandle, Pixels, Window, div, prelude::*, px};

/// A tab stop that lives as long as the element with `id` keeps rendering.
pub fn handle(id: impl Into<ElementId>, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(id, cx, |_, cx| cx.focus_handle().tab_stop(true))
        .read(cx)
        .clone()
}

/// Whether to draw the outline: focused, and the last input was the keyboard.
pub fn visible(handle: &FocusHandle, window: &Window) -> bool {
    handle.is_focused(window) && window.last_input_was_keyboard()
}

/// The outline, laid over a relatively positioned control of `radius`.
pub fn ring(radius: Pixels) -> Div {
    outline(radius, px(2.))
}

/// An outline `offset` outside the control (negative to draw inside it).
pub fn outline(radius: Pixels, offset: Pixels) -> Div {
    let inset = -(offset + px(2.));
    div()
        .absolute()
        .top(inset)
        .left(inset)
        .right(inset)
        .bottom(inset)
        .border_2()
        .border_color(theme::ACCENT)
        .rounded(radius + offset + px(2.))
}
