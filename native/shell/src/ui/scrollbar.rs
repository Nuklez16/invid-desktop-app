//! The thin overlay scrollbar every scrolling area had in 1.0.0
//! (`scrollbar-width: thin`, thumb `--ui-control-hover`, no track). Lay it
//! over a relative container beside its scrolling child; it follows a
//! `ScrollHandle` (a div with `track_scroll`) or a `ListState`, and its
//! thumb can be dragged.
use crate::theme;
use gpui::{
    App, Bounds, DispatchPhase, IntoElement, ListState, MouseButton, MouseMoveEvent, MouseUpEvent,
    Pixels, RenderOnce, ScrollHandle, SharedString, Window, canvas, div, point, prelude::*, px,
};

const WIDTH: Pixels = px(8.);
const MIN_THUMB: Pixels = px(24.);

#[derive(Clone)]
pub enum Source {
    Scroll(ScrollHandle),
    List(ListState),
}

impl Source {
    /// How far it is scrolled (positive) and how far it can scroll.
    fn metrics(&self) -> (Pixels, Pixels, Pixels) {
        match self {
            Source::Scroll(handle) => (
                -handle.offset().y,
                handle.max_offset().y,
                handle.bounds().size.height,
            ),
            Source::List(list) => (
                -list.scroll_px_offset_for_scrollbar().y,
                list.max_offset_for_scrollbar().y,
                list.viewport_bounds().size.height,
            ),
        }
    }

    fn set(&self, scrolled: Pixels) {
        match self {
            Source::Scroll(handle) => handle.set_offset(point(handle.offset().x, -scrolled)),
            Source::List(list) => list.set_offset_from_scrollbar(point(px(0.), -scrolled)),
        }
    }
}

struct Drag {
    track: Bounds<Pixels>,
    grab: Option<Pixels>,
}

#[derive(IntoElement)]
pub struct Scrollbar {
    id: SharedString,
    source: Source,
}

impl Scrollbar {
    pub fn new(id: impl Into<SharedString>, handle: &ScrollHandle) -> Self {
        Self {
            id: id.into(),
            source: Source::Scroll(handle.clone()),
        }
    }

    pub fn list(id: impl Into<SharedString>, list: &ListState) -> Self {
        Self {
            id: id.into(),
            source: Source::List(list.clone()),
        }
    }
}

/// The thumb's top and height for a track of `track` pixels.
pub fn thumb(
    scrolled: Pixels,
    max: Pixels,
    viewport: Pixels,
    track: Pixels,
) -> Option<(Pixels, Pixels)> {
    if max <= px(0.) || viewport <= px(0.) || track <= px(0.) {
        return None;
    }
    let height = (track * (viewport / (viewport + max)))
        .max(MIN_THUMB)
        .min(track);
    let top = (track - height) * (scrolled / max).clamp(0., 1.);
    Some((top, height))
}

impl RenderOnce for Scrollbar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let drag = window.use_keyed_state(self.id.clone(), cx, |_, _| Drag {
            track: Bounds::default(),
            grab: None,
        });
        let (scrolled, max, viewport) = self.source.metrics();
        let track = drag.read(cx).track.size.height;
        let Some((top, height)) = thumb(scrolled, max, viewport, track) else {
            return div()
                .absolute()
                .top_0()
                .right_0()
                .bottom_0()
                .w(WIDTH)
                .child(
                    canvas(
                        move |bounds, _, cx| drag.update(cx, |d, _| d.track = bounds),
                        |_, _, _, _| {},
                    )
                    .size_full(),
                );
        };
        let dragging = drag.read(cx).grab.is_some();
        let (recorder, mover, down) = (drag.clone(), drag.clone(), drag.clone());
        let source = self.source.clone();
        div()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(WIDTH)
            .child(
                canvas(
                    move |bounds, _, cx| recorder.update(cx, |d, _| d.track = bounds),
                    move |_, _, window, _| {
                        let (moving, ending) = (mover.clone(), mover.clone());
                        let source = source.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            let d = moving.read(cx);
                            let Some(grab) = d.grab else { return };
                            if phase != DispatchPhase::Bubble || !event.dragging() {
                                return;
                            }
                            let (_, max, viewport) = source.metrics();
                            let track = d.track;
                            if let Some((_, height)) =
                                thumb(px(0.), max, viewport, track.size.height)
                            {
                                let room = track.size.height - height;
                                let at =
                                    (event.position.y - track.top() - grab).clamp(px(0.), room);
                                let share = if room > px(0.) { at / room } else { 0. };
                                source.set(max * share);
                                window.refresh();
                            }
                        });
                        window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                            ending.update(cx, |d, _| d.grab = None);
                        });
                    },
                )
                .size_full(),
            )
            .child(
                div()
                    .id("thumb")
                    .absolute()
                    .top(top)
                    .right(px(1.))
                    .w(px(6.))
                    .h(height)
                    .rounded(theme::RADIUS_PILL)
                    .bg(theme::CONTROL_HOVER)
                    .when(dragging, |d| d.bg(theme::DISABLED))
                    .hover(|s| s.bg(theme::DISABLED))
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        cx.stop_propagation();
                        down.update(cx, |d, _| {
                            let thumb_top = d.track.top() + top;
                            d.grab = Some(event.position.y - thumb_top);
                        });
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumb_shrinks_with_content_and_tracks_the_offset() {
        assert_eq!(thumb(px(0.), px(0.), px(100.), px(100.)), None);
        assert_eq!(
            thumb(px(0.), px(100.), px(100.), px(100.)),
            Some((px(0.), px(50.)))
        );
        assert_eq!(
            thumb(px(100.), px(100.), px(100.), px(100.)),
            Some((px(50.), px(50.)))
        );
        let (_, height) = thumb(px(0.), px(100_000.), px(100.), px(100.)).unwrap();
        assert_eq!(height, MIN_THUMB);
    }
}
