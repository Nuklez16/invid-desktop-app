//! An import error never selects a replacement profile.
use super::{Discovery, NativeProfile, integration, update};
use gpui::{
    AnyWindowHandle, App, Context, FocusHandle, IntoElement, Render, Window, div, prelude::*,
};
use invid_shell::{
    screens::boot::{self, Indicator},
    ui::Button,
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

pub type Worker = Rc<RefCell<Option<Arc<Discovery>>>>;

struct Startup {
    window: AnyWindowHandle,
    focus: FocusHandle,
    worker: Worker,
    updates: update::Gate,
    fresh: bool,
    busy: bool,
    failed: bool,
}

pub fn show(worker: Worker, fresh: bool, updates: update::Gate, cx: &mut App) {
    let window = cx.open_window(update::card_window_options(cx), move |win, cx| {
        invid_shell::root::match_frame(win);
        win.set_window_title(if fresh {
            "Set up Invid"
        } else {
            "Reopen Invid"
        });
        let focus = cx.focus_handle();
        win.focus(&focus, cx);
        let view = cx.new(|cx| {
            cx.on_focus_lost(win, |view: &mut Startup, window, cx| {
                window.focus(&view.focus, cx);
            })
            .detach();
            Startup {
                window: win.window_handle(),
                focus,
                worker,
                updates,
                fresh,
                busy: false,
                failed: false,
            }
        });
        let state = cx.new(|_| invid_shell::state::AppState::default());
        cx.new(|cx| invid_shell::root::Root::new(state, view.into(), None, cx))
    });
    cx.spawn(async move |cx| {
        if window.await.is_err() {
            cx.update(|app| app.quit());
        }
    })
    .detach();
    cx.activate(true);
}

impl Startup {
    fn proceed(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.failed = false;
        cx.notify();
        let fresh = self.fresh;
        let task = cx.background_executor().spawn(async move {
            if fresh {
                NativeProfile::first_install()
            } else {
                NativeProfile::open_installed()
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(profile) => view.updates.clone().begin(
                    profile,
                    false,
                    Some(view.window),
                    view.worker.clone(),
                    cx,
                ),
                Err(e) => {
                    view.busy = false;
                    view.failed = true;
                    // Existing data or ambiguous roots permanently disable creation
                    // for this attempt, even if a subsequent check fails.
                    view.fresh &= NativeProfile::can_offer_setup();
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && integration::installed_root()
                            .is_some_and(|root| integration::activate_running(&root).is_ok())
                    {
                        cx.quit();
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
impl Render for Startup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, detail, action) = if self.fresh {
            (
                "Welcome to Invid",
                "Create a protected profile on this computer. If you already use Invid, open version 1.0.0 under your original account to transfer your data first.",
                "Create profile",
            )
        } else {
            (
                "Reopen your profile",
                "Unlock the original keyring and check that the transfer from Invid 1.0.0 finished. Keep the original data in place. You can retry after restoring access.",
                "Try again",
            )
        };
        let (sub, indicator) = if self.busy {
            ("Opening protected profile…", Indicator::Spinner)
        } else if self.failed {
            (
                "Invid could not open the profile. Check access and try again.",
                Indicator::Failed("error"),
            )
        } else {
            (detail, Indicator::None)
        };
        let actions = if self.busy {
            Vec::new()
        } else {
            vec![
                Button::new("proceed", action)
                    .primary()
                    .block()
                    .on_click(cx.listener(|v, _, _, cx| v.proceed(cx)))
                    .into_any_element(),
                Button::new("quit", "Quit")
                    .block()
                    .on_click(cx.listener(|_, _, _, cx| cx.quit()))
                    .into_any_element(),
            ]
        };
        div()
            .id("startup-panel")
            .track_focus(&self.focus)
            .tab_group()
            .flex()
            .flex_1()
            .size_full()
            .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
                if v.busy || e.is_held {
                    return;
                }
                if crate::focus::key_down(e, &v.focus, false, window, cx) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "tab" if v.focus.is_focused(window) && !e.keystroke.modifiers.modified() => {
                        window.focus_next(cx);
                    }
                    "tab"
                        if v.focus.is_focused(window)
                            && e.keystroke.modifiers.shift
                            && e.keystroke.modifiers.number_of_modifiers() == 1 =>
                    {
                        window.focus_prev(cx);
                    }
                    "escape" => cx.quit(),
                    "enter"
                        if e.keystroke.modifiers.control
                            || (!v.fresh && v.focus.is_focused(window)) =>
                    {
                        v.proceed(cx)
                    }
                    _ => {}
                }
            }))
            .child(boot::card(title, sub, indicator, actions))
    }
}
