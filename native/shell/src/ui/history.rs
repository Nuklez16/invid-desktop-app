//! Older messages loaded above what is being read, as Discord does it: the
//! line being read stays where it was on screen, the new lines fade in
//! above it, and a turning ring shows while they load.
use crate::theme::{self, sp};
use gpui::{
    Animation, AnimationExt, AnyElement, App, ElementId, IntoElement, ListOffset, ListState,
    Pixels, Window, div, prelude::*, px,
};
use std::time::{Duration, Instant};

/// How long the loaded lines take to fade in.
pub const FADE: Duration = Duration::from_millis(220);

/// Where reading was before lines were added above it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    /// The line kept in place: the one at the top of the view, or the
    /// first below it that stays when the older lines arrive.
    pub item: usize,
    /// How far into that line the view's top is…
    pub into: Pixels,
    /// …or how far below the view's top the line starts.
    pub below: Pixels,
}

/// Where reading is now. `stays(ix)` says whether a line stays when the
/// older lines arrive (a message does; the load button and the
/// conversation's start do not); `height(ix)` gives a line's height on
/// screen, for those skipped above the one kept.
pub fn hold_at(
    top: ListOffset,
    count: usize,
    stays: impl Fn(usize) -> bool,
    height: impl Fn(usize) -> Option<Pixels>,
) -> Option<Held> {
    if stays(top.item_ix) {
        return (top.item_ix < count).then_some(Held {
            item: top.item_ix,
            into: top.offset_in_item,
            below: px(0.),
        });
    }
    let mut below = -top.offset_in_item;
    let mut ix = top.item_ix;
    while ix < count && !stays(ix) {
        below += height(ix)?;
        ix += 1;
    }
    (ix < count).then_some(Held {
        item: ix,
        into: px(0.),
        below: below.max(px(0.)),
    })
}

/// Where reading is in `list` now (see `hold_at`).
pub fn hold(list: &ListState, stays: impl Fn(usize) -> bool) -> Option<Held> {
    hold_at(list.logical_scroll_top(), list.item_count(), stays, |ix| {
        list.bounds_for_item(ix).map(|b| b.size.height)
    })
}

/// Puts the held line back where it was, now that it is line `item`. A
/// line that started below the top is put at the top, and `Shift` moves
/// it down again once the lines above it have been measured.
pub fn restore(list: &ListState, item: usize, held: Held, shift: &mut Shift) {
    list.scroll_to(ListOffset {
        item_ix: item,
        offset_in_item: held.into,
    });
    *shift = Shift {
        by: (held.below > px(0.)).then_some(held.below),
        drawn: false,
    };
}

/// The rest of a `restore`: call at the start of each render.
#[derive(Default)]
pub struct Shift {
    by: Option<Pixels>,
    drawn: bool,
}

impl Shift {
    /// The first frame lays out (and so measures) the lines above the one
    /// kept; the next moves the view up by the distance it started below
    /// the top, before it is laid out.
    pub fn apply(&mut self, list: &ListState, window: &mut Window) {
        let Some(by) = self.by else { return };
        if self.drawn {
            list.scroll_by(-by);
            *self = Self::default();
        } else {
            self.drawn = true;
            window.request_animation_frame();
        }
    }
}

/// Lines that just arrived, to fade in.
#[derive(Default)]
pub struct Fresh {
    keys: std::collections::HashSet<String>,
    at: Option<Instant>,
}

impl Fresh {
    pub fn set(&mut self, keys: impl IntoIterator<Item = String>) {
        self.keys = keys.into_iter().collect();
        self.at = Some(Instant::now());
    }

    /// The line, fading in if it just arrived (not under Reduce motion).
    pub fn wrap(&self, key: &str, line: AnyElement, cx: &App) -> AnyElement {
        let fading = self.at.is_some_and(|at| at.elapsed() < FADE * 2)
            && self.keys.contains(key)
            && !cx.reduce_motion();
        if !fading {
            return line;
        }
        div()
            .child(line)
            .with_animation(
                ElementId::Name(format!("history-fade-{key}").into()),
                Animation::new(FADE).with_max_fps(60.),
                |d, progress| d.opacity(progress),
            )
            .into_any_element()
    }
}

/// The row shown while older messages load: a small turning ring and what
/// it is doing.
pub fn loading_row(label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(sp(10.))
        .py(sp(10.))
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(crate::ui::Spinner::new().size(sp(18.)))
        .child(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(item_ix: usize, offset: f32) -> ListOffset {
        ListOffset {
            item_ix,
            offset_in_item: px(offset),
        }
    }

    #[test]
    fn a_message_at_the_top_is_kept_where_it_is() {
        let held = hold_at(at(3, 12.), 10, |_| true, |_| None).unwrap();
        assert_eq!((held.item, held.into, held.below), (3, px(12.), px(0.)));
    }

    #[test]
    fn below_the_load_button_the_first_message_keeps_its_gap() {
        // The button (48 high) is at the top, scrolled 8 into it: the first
        // message starts 40 below the view's top.
        let held = hold_at(at(0, 8.), 10, |ix| ix > 0, |_| Some(px(48.))).unwrap();
        assert_eq!((held.item, held.into, held.below), (1, px(0.), px(40.)));
        // Unmeasured lines above give up instead of guessing.
        assert!(hold_at(at(0, 0.), 10, |ix| ix > 0, |_| None).is_none());
        // Nothing stays.
        assert!(hold_at(at(0, 0.), 2, |_| false, |_| Some(px(10.))).is_none());
    }
}
