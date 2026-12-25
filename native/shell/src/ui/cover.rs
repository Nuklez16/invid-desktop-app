//! What the app draws over other things in a window: toasts, tooltips, the
//! buttons and pickers over the messages. On Windows a link's player is a
//! child window above all of it, so each leaves its place here ([`cover`])
//! and the player is cut out there. Menus and dialogs need none of this: the
//! player goes away under them.

use gpui::{
    App, Bounds, Global, IntoElement, Pixels, Rems, Window, WindowId, canvas, prelude::*, px,
};
use std::collections::HashMap;

/// A box of a window that something is drawn over, and how round its corners
/// are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cover {
    pub bounds: Bounds<Pixels>,
    /// What of it is drawn: a message's buttons end where the messages do.
    pub seen: Bounds<Pixels>,
    pub radius: Pixels,
}

/// For each window that has asked ([`new_frame`]), what covers it in the
/// frame it last drew.
#[derive(Default)]
struct Covers(HashMap<WindowId, Vec<Cover>>);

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
pub fn covers(window: WindowId, cx: &App) -> &[Cover] {
    cx.try_global::<Covers>()
        .and_then(|covers| covers.0.get(&window))
        .map_or(&[], Vec::as_slice)
}

/// Goes in something drawn over other things, which has to be the box it is
/// placed by (`relative` or `absolute`), with a border of 1px and corners of
/// this `radius`.
pub fn cover(radius: Rems) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let seen = window.content_mask().bounds.intersect(&bounds);
            if seen.is_empty() {
                return;
            }
            let round = radius.to_pixels(window.rem_size());
            let window = window.window_handle().window_id();
            // Other windows draw some of these too, and nobody asks there.
            if cx.has_global::<Covers>()
                && let Some(covers) = cx.global_mut::<Covers>().0.get_mut(&window)
            {
                let half = bounds.size.width.min(bounds.size.height) / 2.;
                covers.push(Cover {
                    bounds,
                    seen,
                    radius: round.min(half),
                });
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    // Placed inside the border, which it covers too.
    .inset(px(-1.))
}
