//! The layer stack from 1.0.0's `src/components/layers.ts`. Dialogs, viewers
//! and popovers register while open. One Escape closes only the newest; the
//! right-click menu sits above them all and handles its own keys. When a
//! layer closes, focus goes back to what had it before, unless the person has
//! since moved it somewhere else.
//!
//! Paint order comes from `theme::Z` (layers draw through `deferred` with
//! that priority); the Escape order is the order they opened in.
use crate::theme::Z;
use gpui::{App, FocusHandle, Global, Window, WindowId};
use std::rc::{Rc, Weak};

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

struct Entry {
    id: u64,
    window: WindowId,
    kind: Z,
    close: Close,
    return_to: Option<FocusHandle>,
    region: Option<FocusHandle>,
    /// It leaves its place in [`super::cover`], so a player needn't go.
    beside_players: bool,
    alive: Weak<()>,
}

#[derive(Default)]
struct Stack {
    entries: Vec<Entry>,
    next: u64,
}

impl Global for Stack {}

/// An open layer. Keep it while the layer shows; `close` it (or drop it with
/// the view that owns it) when it goes.
pub struct Layer {
    id: u64,
    _alive: Rc<()>,
}

impl Layer {
    /// Registers a layer in `window`. `close` runs when Escape reaches it and
    /// should hide the layer and call [`Layer::close`]. `region` is the
    /// layer's own focus handle, if it takes focus.
    pub fn open(
        kind: Z,
        region: Option<&FocusHandle>,
        window: &mut Window,
        cx: &mut App,
        close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Layer {
        let alive = Rc::new(());
        let return_to = window.focused(cx);
        let stack = cx.default_global::<Stack>();
        stack.next += 1;
        let id = stack.next;
        stack.entries.push(Entry {
            id,
            window: window.window_handle().window_id(),
            kind,
            close: Rc::new(close),
            return_to,
            region: region.cloned(),
            beside_players: false,
            alive: Rc::downgrade(&alive),
        });
        Layer { id, _alive: alive }
    }

    /// This layer says where it is drawn ([`super::cover::cover`]):
    /// [`others_open`] leaves it out.
    pub fn beside_players(&self, cx: &mut App) {
        let stack = cx.default_global::<Stack>();
        if let Some(entry) = stack.entries.iter_mut().find(|e| e.id == self.id) {
            entry.beside_players = true;
        }
    }

    /// Removes the layer and gives focus back.
    pub fn close(self, window: &mut Window, cx: &mut App) {
        let Some(entry) = take(cx, |e| e.id == self.id) else {
            return;
        };
        restore(entry, window, cx);
    }
}

fn take(cx: &mut App, matches: impl Fn(&Entry) -> bool) -> Option<Entry> {
    let stack = cx.try_global::<Stack>()?;
    let index = stack.entries.iter().position(matches)?;
    Some(cx.global_mut::<Stack>().entries.remove(index))
}

fn restore(entry: Entry, window: &mut Window, cx: &mut App) {
    let Some(target) = entry.return_to else {
        return;
    };
    let lost = match window.focused(cx) {
        None => true,
        Some(current) => entry
            .region
            .as_ref()
            .is_some_and(|region| current == *region || region.contains_focused(window, cx)),
    };
    if lost {
        window.focus(&target, cx);
    }
}

/// The newest live layer of `window` that Escape reaches (not the
/// right-click menu, which handles its own keys).
fn newest<W: PartialEq>(
    entries: impl DoubleEndedIterator<Item = (u64, W, Z, bool)>,
    window: W,
) -> Option<u64> {
    entries
        .rev()
        .find(|(_, w, kind, alive)| *w == window && *alive && *kind != Z::Menu)
        .map(|(id, ..)| id)
}

fn top(window: &Window, cx: &App) -> Option<u64> {
    let entries = &cx.try_global::<Stack>()?.entries;
    newest(
        entries
            .iter()
            .map(|e| (e.id, e.window, e.kind, e.alive.strong_count() > 0)),
        window.window_handle().window_id(),
    )
}

/// Whether `window` has a layer open that Escape would close.
pub fn any_open(window: &Window, cx: &App) -> bool {
    top(window, cx).is_some()
}

/// Escape: closes the newest open layer in `window`. Returns whether one closed.
pub fn escape(window: &mut Window, cx: &mut App) -> bool {
    let Some(id) = top(window, cx) else {
        return false;
    };
    let close = cx
        .global::<Stack>()
        .entries
        .iter()
        .find(|e| e.id == id)
        .map(|e| e.close.clone());
    match close {
        Some(close) => {
            close(window, cx);
            // A close handler that forgot to remove its layer still loses it.
            if let Some(entry) = take(cx, |e| e.id == id) {
                restore(entry, window, cx);
            }
            true
        }
        None => false,
    }
}

/// The highest kind among the live layers open in `window`, leaving out
/// the right-click menu: a popover opened now must paint above it (a
/// select's list inside a dialog).
pub fn highest(window: &Window, cx: &App) -> Option<Z> {
    let id = window.window_handle().window_id();
    cx.try_global::<Stack>()?
        .entries
        .iter()
        .filter(|e| e.window == id && e.alive.strong_count() > 0 && e.kind != Z::Menu)
        .map(|e| e.kind)
        .max_by_key(|z| z.priority())
}

/// Whether `window` has a live layer open other than `own` (the right-click
/// menu left out, as in [`highest`], and those that say where they are
/// drawn): something that may be drawn where a
/// view that registered `own` shows.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn others_open(window: &Window, cx: &App, own: Option<&Layer>) -> bool {
    let id = window.window_handle().window_id();
    cx.try_global::<Stack>().is_some_and(|stack| {
        stack.entries.iter().any(|e| {
            e.window == id
                && e.alive.strong_count() > 0
                && e.kind != Z::Menu
                && !e.beside_players
                && own.is_none_or(|own| own.id != e.id)
        })
    })
}

/// Forgets layers whose owners went away without closing them, giving focus
/// back if it was lost with them. The root view calls this every frame.
pub fn sweep(window: &mut Window, cx: &mut App) {
    let id = window.window_handle().window_id();
    while let Some(entry) = take(cx, |e| e.window == id && e.alive.strong_count() == 0) {
        restore(entry, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_reaches_the_newest_live_layer_of_its_own_window() {
        let entries = [
            (1, 'a', Z::Dialog, true),
            (2, 'b', Z::Dialog, true),
            (3, 'a', Z::Popover, true),
            (4, 'a', Z::Dialog, false),
            (5, 'a', Z::Menu, true),
        ];
        assert_eq!(newest(entries.into_iter(), 'a'), Some(3));
        assert_eq!(newest(entries.into_iter(), 'b'), Some(2));
        assert_eq!(newest(entries[..1].iter().copied(), 'b'), None);
        assert_eq!(newest(entries[3..].iter().copied(), 'a'), None);
    }

    #[gpui::test]
    fn a_layer_does_not_cover_its_own_view(cx: &mut gpui::TestAppContext) {
        let cx = cx.add_empty_window();
        cx.update(|window, cx| {
            assert!(!others_open(window, cx, None));
            let own = Layer::open(Z::Viewer, None, window, cx, |_, _| {});
            assert!(!others_open(window, cx, Some(&own)));
            assert!(others_open(window, cx, None));
            let dialog = Layer::open(Z::Dialog, None, window, cx, |_, _| {});
            assert!(others_open(window, cx, Some(&own)));
            dialog.close(window, cx);
            assert!(!others_open(window, cx, Some(&own)));
            own.close(window, cx);
        });
    }
}
