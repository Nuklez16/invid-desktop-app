//! Installer work owns the verified profile lock before the workspace opens.
mod install;

use super::{NativeProfile, ServerList, integration, launch, startup};
use futures_util::StreamExt;
use gpui::{AnyWindowHandle, App, Context, FocusHandle, Render, Window, div, prelude::*};
use install::{Installation, Restart};
use invid_shell::{
    screens::boot::{self, Indicator},
    ui::Button,
};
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
    /// The invite link the app was opened with.
    link: Option<String>,
}

impl Gate {
    pub(super) fn new(installed: bool, recovering: bool, link: Option<String>) -> Self {
        Self {
            link,
            installation: installed.then(Installation::detect).flatten(),
            recovering,
            ..Default::default()
        }
    }

    pub(super) fn begin(
        self,
        profile: NativeProfile,
        hidden: bool,
        previous: Option<AnyWindowHandle>,
        worker: startup::Worker,
        cx: &mut App,
    ) {
        // Left beside the profile, so that it is still opened by the app that
        // starts after an update.
        if let Some(link) = &self.link
            && let Err(error) = integration::leave_link(profile.folder(), link)
        {
            eprintln!("Could not keep the invite link: {error}");
        }
        let Some(installation) = self.installation.clone() else {
            launch(profile, hidden, previous, worker, None, cx);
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
                            Some(profile),
                            installation,
                            self,
                            previous,
                            Some(worker),
                            Some(release),
                            cx,
                        );
                    } else {
                        // Preserve quiet sign-in on an offline desktop.
                        launch(profile, true, previous, worker, Some(package), cx);
                    }
                });
            })
            .detach();
        } else {
            Startup::show(
                Some(profile),
                installation,
                self,
                previous,
                Some(worker),
                None,
                cx,
            );
        }
    }

    /// This is the installed app, as its installer registered it.
    #[cfg(windows)]
    pub(super) fn installed(&self) -> bool {
        self.installation.is_some()
    }

    /// An update is installed and waits for the app to close to restart it.
    pub(super) fn restarting(&self) -> bool {
        self.restart.borrow().is_some()
    }

    pub(super) fn finish(&self) -> Option<io::Result<()>> {
        self.restart.borrow_mut().take().map(Restart::start)
    }
}

/// The gate of the running app, for the tray's Check for updates.
pub(super) struct Updates(pub(super) Gate);
impl gpui::Global for Updates {}

/// Where the tray's Check for updates is.
#[derive(Default)]
enum TrayCheck {
    #[default]
    Idle,
    Checking,
    /// The update card is showing.
    Card(AnyWindowHandle),
}
impl gpui::Global for TrayCheck {}

const NOTIFICATION_TAG: &str = "invid-update";

/// One check at a time: a click while checking does nothing, and one while
/// the card shows brings it forward. Otherwise the check starts.
fn starts_check(cx: &mut App) -> bool {
    match cx.default_global::<TrayCheck>() {
        TrayCheck::Checking => return false,
        TrayCheck::Card(card) => {
            let card = *card;
            if card.update(cx, |_, w, _| w.activate_window()).is_ok() {
                return false;
            }
        }
        TrayCheck::Idle => {}
    }
    cx.set_global(TrayCheck::Checking);
    true
}

/// What the tray's check says when there is nothing to install: that this
/// is the latest version, or that the check failed.
fn tray_notice(checked: bool) -> (&'static str, String) {
    if checked {
        (
            "You’re up to date",
            format!("Invid Desktop v{VERSION} is the latest version."),
        )
    } else {
        (
            "Couldn’t check for updates",
            "Check your connection and try again.".into(),
        )
    }
}

/// The tray's Check for updates, as the owner asked: "instead of opening
/// the menu just update it if there is one". It checks without opening
/// the window. An update is downloaded and verified while the app goes
/// on, then installed, and the app restarts by itself, showing progress on
/// the update card. Otherwise a system notification says it is up to date
/// or that the check failed.
pub(super) fn check_from_tray(cx: &mut App) {
    let Some(gate) = cx.try_global::<Updates>().map(|u| u.0.clone()) else {
        return;
    };
    let Some(installation) = gate.installation.clone() else {
        return;
    };
    if !starts_check(cx) {
        return;
    }
    let package = installation.package;
    let work = cx
        .background_executor()
        .spawn(async move { desktop::check(VERSION, package) });
    cx.spawn(async move |cx| {
        let result = work.await;
        cx.update(|cx| {
            let release = match result {
                Ok(Some(release)) => release,
                other => {
                    cx.set_global(TrayCheck::Idle);
                    let (title, body) = tray_notice(other.is_ok());
                    let body = match other {
                        Err(error) => invid_shell::debug::error(
                            cx,
                            body,
                            format_args!("Update::check: {error:?}"),
                        ),
                        _ => body,
                    };
                    cx.show_system_notification(gpui::SystemNotification {
                        tag: NOTIFICATION_TAG.into(),
                        title: title.into(),
                        body: body.into(),
                        actions: Vec::new(),
                    });
                    return;
                }
            };
            Startup::show(None, installation, gate, None, None, Some(release), cx);
        });
    })
    .detach();
}

enum Failed {
    Check(desktop::Failure),
    Download(desktop::Failure),
    Verify(desktop::Failure),
    Install(io::Error),
    Restart,
}

enum Phase {
    Checking,
    Downloading(u64, Option<u64>),
    Installing(String),
    Failed(Failed),
}

impl Phase {
    fn message(&self, cx: &App) -> (&'static str, String) {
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
                    Failed::Check(_) => (
                        "Couldn’t check for updates",
                        "Check your connection and try again.",
                    ),
                    Failed::Download(_) => (
                        "Couldn’t download the update",
                        "Check your connection and available disk space, then try again.",
                    ),
                    Failed::Verify(_) => (
                        "Couldn’t verify the update",
                        "Try again or continue with this version.",
                    ),
                    Failed::Install(_) => (
                        "Couldn’t install the update",
                        "Check that you can install updates and try again.",
                    ),
                    Failed::Restart => (
                        "Couldn’t start the updated AppImage",
                        "Invid restored the previous version.",
                    ),
                };
                use invid_shell::debug;
                let detail = match failure {
                    Failed::Check(error) => {
                        debug::error(cx, detail, format_args!("Update::check: {error:?}"))
                    }
                    Failed::Download(error) | Failed::Verify(error) => {
                        debug::error(cx, detail, format_args!("Update::download: {error:?}"))
                    }
                    Failed::Install(error) => debug::io_error(cx, detail, "Update::install", error),
                    Failed::Restart => debug::error(
                        cx,
                        detail,
                        format_args!("Update::restart: previous AppImage restored"),
                    ),
                };
                (title, detail)
            }
        }
    }
}

/// The update card: at launch before the workspace opens, or from the
/// tray's Check for updates while the app runs (`running`).
struct Startup {
    profile: Option<NativeProfile>,
    /// Updating the running app: its session stays up until the update is
    /// installed, and nothing else opens from here.
    running: bool,
    installation: Installation,
    gate: Gate,
    worker: startup::Worker,
    window: AnyWindowHandle,
    focus: FocusHandle,
    can_close: Rc<Cell<bool>>,
    phase: Phase,
}

impl Startup {
    /// Without a profile, updates the running app (the tray).
    fn show(
        profile: Option<NativeProfile>,
        installation: Installation,
        gate: Gate,
        previous: Option<AnyWindowHandle>,
        worker: Option<startup::Worker>,
        found: Option<Release>,
        cx: &mut App,
    ) {
        let running = profile.is_none();
        let open = cx.open_window(card_window_options(cx), move |window, app| {
            if let Some(previous) = previous {
                app.defer(move |app| {
                    let _ = previous.update(app, |_, window, _| window.remove_window());
                });
            }
            window.set_window_title("Invid Desktop Update");
            invid_shell::root::match_frame(window);
            let focus = app.focus_handle();
            window.focus(&focus, app);
            let recovering = gate.recovering;
            let can_close = Rc::new(Cell::new(recovering));
            let can_close_window = can_close.clone();
            window.on_window_should_close(app, move |_, _| can_close_window.get());
            let state = app.new(|_| invid_shell::state::AppState {
                may_close: Some(can_close.clone()),
                ..Default::default()
            });
            let view = app.new(|cx| {
                let mut view = Self {
                    profile,
                    running,
                    installation,
                    gate,
                    worker: worker.unwrap_or_default(),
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
            });
            app.new(|cx| invid_shell::root::Root::new(state, view.into(), None, cx))
        });
        cx.spawn(async move |cx| {
            let opened = open.await;
            cx.update(|cx| match opened {
                Ok(card) if running => cx.set_global(TrayCheck::Card(card.into())),
                // The running app goes on without its card.
                Err(_) if running => cx.set_global(TrayCheck::Idle),
                Err(_) => cx.quit(),
                Ok(_) => {}
            });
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
                None => desktop::check(VERSION, installation.package).map_err(Failed::Check)?,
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
                    desktop::Failure::Signature => Failed::Verify(failure),
                    _ => Failed::Download(failure),
                })?;
            let _ = sender.unbounded_send(Phase::Installing(version));
            installation.install(staged).map(Some).map_err(|error| {
                eprintln!("Invid could not install the update: {error}");
                Failed::Install(error)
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
                    // main() stops the session, if one runs, and lets the
                    // profile go before restarting.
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
        if self.running {
            // The app was never left: the card just goes.
            let window = self.window;
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, w, _| w.remove_window());
            });
            return;
        }
        if let Some(profile) = self.profile.take() {
            launch(
                profile,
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
        let (title, detail) = self.phase.message(cx);
        let failed = matches!(self.phase, Phase::Failed(_));
        let indicator = match &self.phase {
            Phase::Failed(_) => Indicator::Failed("wifi_off"),
            Phase::Downloading(received, Some(total)) if *total > 0 => {
                Indicator::Progress(*received as f32 / *total as f32)
            }
            _ => Indicator::Spinner,
        };
        let actions = if failed {
            vec![
                Button::new("retry-update", "Try again")
                    .primary()
                    .block()
                    .icon("refresh")
                    .on_click(cx.listener(|view, _, _, cx| view.run(None, cx)))
                    .into_any_element(),
                Button::new("skip-update", "Continue without updating")
                    .block()
                    .on_click(cx.listener(|view, _, _, cx| view.proceed(cx)))
                    .into_any_element(),
            ]
        } else {
            Vec::new()
        };
        div()
            .id("update-startup")
            .track_focus(&self.focus)
            .tab_group()
            .flex()
            .flex_1()
            .size_full()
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
            .child(boot::card(title, detail, indicator, actions))
    }
}

/// The start-up windows: the app's frame at its default size, centred.
pub(super) fn card_window_options(cx: &App) -> gpui::WindowOptions {
    let (w, h) = invid_shell::theme::WINDOW_DEFAULT;
    let bounds = gpui::Bounds::centered(None, gpui::size(gpui::px(w), gpui::px(h)), cx);
    invid_shell::root::window_options(
        gpui::WindowBounds::Windowed(bounds),
        Some(integration::APP_ID.into()),
    )
}

#[derive(Default)]
pub(super) enum Manual {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Failed(desktop::Failure),
}

impl Manual {
    pub(super) fn label(&self, cx: &App) -> Option<String> {
        match self {
            Self::Idle => None,
            Self::Checking => Some("Checking for updates…".into()),
            Self::Current => Some("Invid is up to date.".into()),
            Self::Available(version) => Some(format!(
                "Invid {version} is available. Quit and reopen Invid to install it."
            )),
            Self::Failed(error) => Some(invid_shell::debug::error(
                cx,
                "Couldn’t check for updates. Try again.",
                format_args!("Update::check: {error:?}"),
            )),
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
                Err(error) => Manual::Failed(error),
            };
            let _ = this.update(cx, |view, cx| {
                view.manual_update = result;
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_tray_checks_once_at_a_time(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            assert!(starts_check(cx));
            // A second click while it checks does nothing.
            assert!(!starts_check(cx));
            assert!(matches!(cx.global::<TrayCheck>(), TrayCheck::Checking));
        });
        // While the card shows, a click brings it forward; once it has
        // closed, a click checks again.
        let card = cx.add_window(|_, _| gpui::EmptyView);
        cx.update(|cx| {
            cx.set_global(TrayCheck::Card(card.into()));
            assert!(!starts_check(cx));
        });
        card.update(cx, |_, w, _| w.remove_window()).unwrap();
        cx.update(|cx| assert!(starts_check(cx)));
    }

    #[test]
    fn the_tray_says_what_it_found() {
        assert_eq!(
            tray_notice(true),
            (
                "You’re up to date",
                format!("Invid Desktop v{VERSION} is the latest version.")
            )
        );
        assert_eq!(tray_notice(false).0, "Couldn’t check for updates");
    }
}
