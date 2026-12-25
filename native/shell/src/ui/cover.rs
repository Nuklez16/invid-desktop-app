//! What the app draws over other things in a window: toasts, tooltips, the
//! buttons and pickers over the messages. On Windows a link's player is a
//! child window above all of it, so each leaves its place here ([`cover`])
//! and the player is cut out there. Menus and dialogs need none of this: the
//! player goes away under them.

use gpui::{App, Bounds, Global, IntoElement, Pixels, Window, WindowId, canvas, prelude::*};
use std::collections::HashMap;

/// For each window that has asked ([`new_frame`]), what covers it in the
/// frame it last drew.
#[derive(Default)]
struct Covers(HashMap<WindowId, Vec<Bounds<Pixels>>>);

impl Global for Covers {}

/// `window` is drawing another frame, before anything in it.
pub fn new_frame(window: &Window, cx: &mut App) {
    let covers = &mut cx.default_global::<Covers>().0;
    covers
        .entry(window.window_handle().window_id())
        .or_default()
        .clear();
}

/// What covers `window`.
pub fn covers(window: WindowId, cx: &App) -> &[Bounds<Pixels>] {
    cx.try_global::<Covers>()
        .and_then(|covers| covers.0.get(&window))
        .map_or(&[], Vec::as_slice)
}

/// Goes in something drawn over other things, which has to be the box it is
/// placed by (`relative` or `absolute`).
pub fn cover() -> impl IntoElement {
    canvas(
        |bounds, window, cx| {
            let window = window.window_handle().window_id();
            // Other windows draw some of these too, and nobody asks there.
            if cx.has_global::<Covers>()
                && let Some(covers) = cx.global_mut::<Covers>().0.get_mut(&window)
            {
                covers.push(bounds);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}
