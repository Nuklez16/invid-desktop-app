//! Installer work owns the verified profile lock before the workspace opens.
mod install;

use super::{NativeProfile, ServerList, integration, launch, startup};
use crate::focus::KeyboardButton as _;
use futures_util::StreamExt;
use gpui::{
    AnyWindowHandle, App, Context, FocusHandle, Render, Window, WindowOptions, div, prelude::*, rgb,
};
use install::{Installation, Restart};
use invid_update::desktop::{self, Release};
use std::{
    cell::{Cell, RefCell},
    io,
    rc::Rc,
    time::{Duration, Instant},
};

const VERSION: &str = env!("CARGO_PKG_VERSION");
pub(super) const RECOVER: &str = "--update-recovery";

pub(super) fn acknowledge_restart() -> io::Result<()> {
    install::acknowledge_restart()
}

#[derive(Clone, Default)]
pub(super) struct Gate {
    installation: Option<Installation>,
    restart: Rc<RefCell<Option<Restart>>>,
    recovering: bool,
}

impl Gate {
    pub(super) fn new(installed: bool, recovering: bool) -> Self {
        Self {
            installation: installed.then(Installation::detect).flatten(),
            recovering,
            ..Default::default()
        }
    }

    pub(super) fn begin(
        self,
        profile: NativeProfile,
        installed: bool,
        hidden: bool,
        previous: Option<AnyWindowHandle>,
        worker: startup::Worker,
        cx: &mut App,
    ) {
        let Some(installation) = self.installation.clone() else {
            launch(profile, installed, hidden, previous, worker, None, cx);
            return;
        };
        if hidden {
            let package = installation.package;
            let work = cx
                .background_executor()
                .spawn(async move { desktop::check(VERSION, package) });
            cx.spawn(async move |cx| {
                let result = work.await;
                cx.update(|cx| {
                    if let Ok(Some(release)) = result {
                        Startup::show(
                            profile,
                            installation,
                            self,
                            previous,
                            worker,
                            Some(release),
                            cx,
                        );
                    } else {
                        // Preserve quiet sign-in on an offline desktop.
                        launch(
                            profile,
                            installed,
                            true,
                            previous,
                            worker,
                            Some(package),
                            cx,
                        );
                    }
                });
            })
            .detach();
        } else {
            Startup::show(profile, installation, self, previous, worker, None, cx);
        }
    }

    pub(super) fn finish(&self) -> Option<io::Result<()>> {
        self.restart.borrow_mut().take().map(Restart::start)
    }
}

#[derive(Clone, Copy)]
enum Failed {
    Check,
    Download,
    Verify,
    Install,
    Restart,
}

enum Phase {
    Checking,
    Downloading(u64, Option<u64>),
    Installing(String),
    Failed(Failed),
}

impl Phase {
    fn message(&self) -> (&'static str, String) {
        match self {
            Self::Checking => ("Checking for updates", String::new()),
            Self::Downloading(received, total) => {
                let mib = |size| size as f64 / 1_048_576.0;
                let received = mib(*received);
                let detail = match total {
                    Some(total) => format!("{received:.1} of {:.1} MB", mib(*total)),
                    None => format!("{received:.1} MB"),
                };
                ("Downloading update", detail)
            }
            Self::Installing(version) => ("Installing update", format!("v{VERSION} → v{version}")),
            Self::Failed(failure) => {
                let (title, detail) = match failure {
                    Failed::Check => (
                        "Couldn’t check for updates",
                        "Check your connection and try again.",
                    ),
                    Failed::Download => (
                        "Couldn’t download the update",
                        "Check your connection and available disk space, then try again.",
                    ),
                    Failed::Verify => (
                        "Couldn’t verify the update",
                        "Try again or continue with this version.",
                    ),
                    Failed::Install => (
                        "Couldn’t install the update",
                        "Check that you can install updates and try again.",
                    ),
                    Failed::Restart => (
                        "Couldn’t start the updated AppImage",
                        "Invid restored the previous version.",
                    ),
                };
                (title, detail.into())
            }
        }
    }
}

struct Startup {
    profile: Option<NativeProfile>,
    installation: Installation,
    gate: Gate,
    worker: startup::Worker,
    window: AnyWindowHandle,
    focus: FocusHandle,
    can_close: Rc<Cell<bool>>,
    phase: Phase,
}

impl Startup {
    fn show(
        profile: NativeProfile,
        installation: Installation,
        gate: Gate,
        previous: Option<AnyWindowHandle>,
        worker: startup::Worker,
        found: Option<Release>,
        cx: &mut App,
    ) {
        let open = cx.open_window(
            WindowOptions {
                app_id: Some(integration::APP_ID.into()),
                ..Default::default()
            },
            move |window, app| {
                if let Some(previous) = previous {
                    app.defer(move |app| {
                        let _ = previous.update(app, |_, window, _| window.remove_window());
                    });
                }
                window.set_window_title("Invid Desktop Update");
                let focus = app.focus_handle();
                window.focus(&focus, app);
                let recovering = gate.recovering;
                let can_close = Rc::new(Cell::new(recovering));
                let can_close_window = can_close.clone();
                window.on_window_should_close(app, move |_, _| can_close_window.get());
                app.new(|cx| {
                    let mut view = Self {
                        profile: Some(profile),
                        installation,
                        gate,
                        worker,
                        window: window.window_handle(),
                        focus,
                        can_close,
                        phase: if recovering {
                            Phase::Failed(Failed::Restart)
                        } else {
                            Phase::Checking
                        },
                    };
                    if !recovering {
                        view.run(found, cx);
                    }
                    view
                })
            },
        );
        cx.spawn(async move |cx| {
            if open.await.is_err() {
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    }

    fn run(&mut self, found: Option<Release>, cx: &mut Context<Self>) {
        self.phase = Phase::Checking;
        self.can_close.set(false);
        let installation = self.installation.clone();
        let (sender, mut progress) = futures_channel::mpsc::unbounded();
        let work = cx.background_executor().spawn(async move {
            let release = match found {
                Some(release) => Some(release),
                None => desktop::check(VERSION, installation.package).map_err(|_| Failed::Check)?,
            };
            let Some(release) = release else {
                return Ok(None);
            };
            let version = release.version().to_owned();
            let _ = sender.unbounded_send(Phase::Downloading(0, None));
            let mut last = Instant::now();
            let staged = release
                .download(|received, total| {
                    let now = Instant::now();
                    if received == 0
                        || Some(received) == total
                        || now.duration_since(last) >= Duration::from_millis(80)
                    {
                        let _ = sender.unbounded_send(Phase::Downloading(received, total));
                        last = now;
                    }
                })
                .map_err(|failure| match failure {
                    desktop::Failure::Signature => Failed::Verify,
                    _ => Failed::Download,
                })?;
            let _ = sender.unbounded_send(Phase::Installing(version));
            installation.install(staged).map(Some).map_err(|error| {
                eprintln!("Invid could not install the update: {error}");
                Failed::Install
            })
        });
        cx.spawn(async move |this, cx| {
            while let Some(phase) = progress.next().await {
                if this
                    .update(cx, |view, cx| {
                        view.phase = phase;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = work.await;
            let _ = this.update(cx, |view, cx| match result {
                Ok(Some(restart)) => {
                    *view.gate.restart.borrow_mut() = Some(restart);
                    drop(view.profile.take());
                    cx.quit();
                }
                Ok(None) => view.proceed(cx),
                Err(failure) => {
                    view.phase = Phase::Failed(failure);
                    view.can_close.set(true);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn proceed(&mut self, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile.take() {
            launch(
                profile,
                true,
                false,
                Some(self.window),
                self.worker.clone(),
                Some(self.installation.package),
                cx,
            );
        }
    }
}

impl Render for Startup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, detail) = self.phase.message();
        div()
            .id("update-startup")
            .role(gpui::Role::Group)
            .aria_label(title)
            .track_focus(&self.focus)
            .tab_group()
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap_4()
            .p_6()
            .bg(rgb(0x0b0b0c))
            .text_color(rgb(0xf4f4f5))
            .child(div().text_xl().child(title))
            .when(!detail.is_empty(), |d| {
                d.child(div().text_color(rgb(0xc3c3cb)).child(detail))
            })
            .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, window, cx| {
                if !matches!(v.phase, Phase::Failed(_))
                    || e.is_held
                    || crate::focus::key_down(e, &v.focus, false, window, cx)
                    || !v.focus.is_focused(window)
                {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "enter" => v.run(None, cx),
                    "tab" if e.keystroke.modifiers.shift => window.focus_prev(cx),
                    "tab" => window.focus_next(cx),
                    _ => {}
                }
            }))
            .when(matches!(self.phase, Phase::Failed(_)), |panel| {
                panel.child(
                    div()
                        .flex()
                        .gap_3()
                        .child(
                            div()
                                .id("retry-update")
                                .rounded_md()
                                .bg(rgb(0x334d82))
                                .p_2()
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label("Try again")
                                .child("Try again")
                                .on_click(cx.listener(|view, _, _, cx| view.run(None, cx))),
                        )
                        .child(
                            div()
                                .id("skip-update")
                                .rounded_md()
                                .p_2()
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label("Continue without updating")
                                .child("Continue without updating")
                                .on_click(cx.listener(|view, _, _, cx| view.proceed(cx))),
                        ),
                )
            })
    }
}

#[derive(Default)]
pub(super) enum Manual {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Failed,
}

impl Manual {
    pub(super) fn label(&self) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Checking => Some("Checking for updates…".into()),
            Self::Current => Some("Invid is up to date.".into()),
            Self::Available(version) => Some(format!(
                "Invid {version} is available. Quit and reopen Invid to install it."
            )),
            Self::Failed => Some("Couldn’t check for updates. Try again.".into()),
        }
    }
}

impl ServerList {
    pub(super) fn check_updates(&mut self, cx: &mut Context<Self>) {
        let Some(package) = self.updates else { return };
        if matches!(self.manual_update, Manual::Checking) {
            return;
        }
        self.manual_update = Manual::Checking;
        cx.notify();
        let check = cx
            .background_executor()
            .spawn(async move { desktop::check(VERSION, package) });
        cx.spawn(async move |this, cx| {
            let result = match check.await {
                Ok(Some(release)) => Manual::Available(release.version().to_owned()),
                Ok(None) => Manual::Current,
                Err(_) => Manual::Failed,
            };
            let _ = this.update(cx, |view, cx| {
                view.manual_update = result;
                cx.notify();
            });
        })
        .detach();
    }
}
