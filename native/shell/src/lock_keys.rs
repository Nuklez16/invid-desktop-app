//! Caps Lock, Scroll Lock, Num Lock and Pause as keystrokes.
//!
//! GPUI on Windows never sends a key-down or key-up for these: Caps Lock
//! only changes a modifier, and the others are dropped. The window is
//! subclassed to see them (`invid_taskbar::watch_lock_keys`), and each press
//! and release goes to the handlers here, recorders first.

use gpui::{App, Global, Keystroke, Modifiers};

/// What a handler did with a press: `Taken` stops it there, `Passed` lets
/// later handlers see it, `Gone` drops the handler (its view has closed).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handled {
    Taken,
    Passed,
    Gone,
}

type Handler = Box<dyn FnMut(&Keystroke, bool, &mut App) -> Handled>;

#[derive(Default)]
struct Handlers {
    first: Vec<Handler>,
    rest: Vec<Handler>,
}

impl Global for Handlers {}

/// Run `handler` for each lock-key press (`true`) and release (`false`).
/// `first` handlers, the shortcut recorders, run before the others.
pub fn on_key(
    first: bool,
    handler: impl FnMut(&Keystroke, bool, &mut App) -> Handled + 'static,
    cx: &mut App,
) {
    let handlers = cx.default_global::<Handlers>();
    let list = if first {
        &mut handlers.first
    } else {
        &mut handlers.rest
    };
    list.push(Box::new(handler));
}

/// Hand a press or release to the handlers, as GPUI would have.
pub fn dispatch(keystroke: &Keystroke, down: bool, cx: &mut App) {
    let mut handlers = std::mem::take(cx.default_global::<Handlers>());
    let mut taken = false;
    for list in [&mut handlers.first, &mut handlers.rest] {
        list.retain_mut(|handler| {
            if taken {
                return true;
            }
            match handler(keystroke, down, cx) {
                Handled::Taken => {
                    taken = true;
                    true
                }
                Handled::Passed => true,
                Handled::Gone => false,
            }
        });
    }
    // Handlers added while these ran go after them.
    let added = std::mem::take(cx.default_global::<Handlers>());
    handlers.first.extend(added.first);
    handlers.rest.extend(added.rest);
    cx.set_global(handlers);
}

/// The keystroke GPUI would report for `key` with these modifiers.
pub fn keystroke(key: &str, control: bool, alt: bool, shift: bool, platform: bool) -> Keystroke {
    Keystroke {
        modifiers: Modifiers {
            control,
            alt,
            shift,
            platform,
            function: false,
        },
        key: key.into(),
        key_char: None,
    }
}

/// Start reporting lock keys pressed in `window`. Windows only; elsewhere
/// GPUI's own events are all there is.
pub fn install(window: &gpui::Window, cx: &mut App) {
    #[cfg(windows)]
    {
        use raw_window_handle::HasWindowHandle;
        let (send, mut receive) = futures_channel::mpsc::unbounded();
        let Ok(handle) = HasWindowHandle::window_handle(window) else {
            return;
        };
        // The window procedure only queues; the app handles it in turn.
        if !invid_taskbar::watch_lock_keys(handle, move |event| {
            let _ = send.unbounded_send(event);
        }) {
            return;
        }
        cx.spawn(async move |cx| {
            use futures_util::StreamExt;
            while let Some(event) = receive.next().await {
                let keystroke = keystroke(
                    event.key.name(),
                    event.control,
                    event.alt,
                    event.shift,
                    event.platform,
                );
                cx.update(|cx| dispatch(&keystroke, event.down, cx));
            }
        })
        .detach();
    }
    #[cfg(not(windows))]
    let _ = (window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[gpui::test]
    fn recorders_take_presses_before_hotkeys(cx: &mut gpui::TestAppContext) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let recording = Rc::new(std::cell::Cell::new(true));
        cx.update(|cx| {
            let (s, r) = (seen.clone(), recording.clone());
            on_key(
                true,
                move |k, down, _| {
                    if !r.get() {
                        return Handled::Passed;
                    }
                    s.borrow_mut().push(format!("record {} {down}", k.key));
                    Handled::Taken
                },
                cx,
            );
            let s = seen.clone();
            on_key(
                false,
                move |k, down, _| {
                    s.borrow_mut().push(format!("hotkey {} {down}", k.key));
                    Handled::Passed
                },
                cx,
            );
            let caps = keystroke("caps_lock", false, false, false, false);
            dispatch(&caps, true, cx);
            recording.set(false);
            dispatch(&caps, true, cx);
            dispatch(&caps, false, cx);
        });
        assert_eq!(
            *seen.borrow(),
            [
                "record caps_lock true",
                "hotkey caps_lock true",
                "hotkey caps_lock false"
            ]
        );
    }

    #[gpui::test]
    fn closed_views_drop_their_handlers(cx: &mut gpui::TestAppContext) {
        let calls = Rc::new(std::cell::Cell::new(0));
        cx.update(|cx| {
            let c = calls.clone();
            on_key(
                false,
                move |_, _, _| {
                    c.set(c.get() + 1);
                    Handled::Gone
                },
                cx,
            );
            let pause = keystroke("pause", false, false, false, false);
            dispatch(&pause, true, cx);
            dispatch(&pause, true, cx);
        });
        assert_eq!(calls.get(), 1);
    }
}
