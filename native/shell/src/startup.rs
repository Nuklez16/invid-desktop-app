//! An import error never selects a replacement profile.
use super::{Discovery, NativeProfile, integration, launch};
use gpui::{
    AnyWindowHandle, App, Context, FocusHandle, IntoElement, Render, Window, WindowOptions, div,
    prelude::*, rgb,
};
use std::{cell::RefCell, rc::Rc, sync::Arc};

pub type Worker = Rc<RefCell<Option<Arc<Discovery>>>>;

struct Startup {
    window: AnyWindowHandle,
    focus: FocusHandle,
    worker: Worker,
    fresh: bool,
    busy: bool,
    failed: bool,
}

pub fn show(worker: Worker, fresh: bool, cx: &mut App) {
    let window = cx.open_window(
        WindowOptions {
            app_id: Some(integration::APP_ID.into()),
            ..Default::default()
        },
        move |win, cx| {
            win.set_window_title(if fresh {
                "Set up Invid"
            } else {
                "Reopen Invid"
            });
            let focus = cx.focus_handle();
            win.focus(&focus, cx);
            cx.new(|_| Startup {
                window: win.window_handle(),
                focus,
                worker,
                fresh,
                busy: false,
                failed: false,
            })
        },
    );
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
                Ok(profile) => launch(
                    profile,
                    true,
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
                "Create profile · Ctrl+Enter",
            )
        } else {
            (
                "Reopen your profile",
                "Unlock the original keyring and check that the transfer from Invid 1.0.0 finished. Keep the original data in place. You can retry after restoring access.",
                "Retry · Enter",
            )
        };
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap_4()
            .p_6()
            .bg(rgb(0x0b0b0c))
            .text_color(rgb(0xf4f4f5))
            .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, _, cx| {
                if v.busy || e.is_held {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => cx.quit(),
                    "enter" if !v.fresh || e.keystroke.modifiers.control => v.proceed(cx),
                    _ => {}
                }
            }))
            .child(div().text_xl().child(title))
            .child(div().text_color(rgb(0xc3c3cb)).child(detail))
            .when(self.failed, |d| {
                d.child(
                    div()
                        .text_color(rgb(0xffaaaa))
                        .child("Invid could not open the profile. Check access and try again."),
                )
            })
            .when(self.busy, |d| d.child("Opening protected profile…"))
            .when(!self.busy, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .id("proceed")
                                .rounded_md()
                                .bg(rgb(0x334d82))
                                .p_2()
                                .cursor_pointer()
                                .child(action)
                                .on_click(cx.listener(|v, _, _, cx| v.proceed(cx))),
                        )
                        .child(
                            div()
                                .id("quit")
                                .rounded_md()
                                .p_2()
                                .cursor_pointer()
                                .child("Quit · Esc")
                                .on_click(cx.listener(|_, _, _, cx| cx.quit())),
                        ),
                )
            })
    }
}
