//! Setup's window. See `Engine` in lib.rs for what it calls.
mod card;
mod install;
#[cfg(test)]
mod tests;
mod uninstall;
mod update;

pub use install::{Install, Step};
pub use uninstall::{Uninstall, UninstallStep};
pub use update::Update;

use crate::{Engine, Progress, Task};
use futures_util::StreamExt;
use gpui::{
    AnyWindowHandle, App, AppContext, Bounds, Context, Entity, TitlebarOptions, Window,
    WindowBounds, WindowHandle, size,
};
use invid_shell::{assets::Assets, root::Root, screens::boot, state::AppState, ui};
use std::{cell::Cell, rc::Rc, sync::Arc};

/// The install and uninstall window, as 1.0.0's setup.
const SIZE: (f32, f32) = (640., 700.);
const TITLE: &str = "Invid.au Setup";
/// The update window carries on from the app's own "Downloading update"
/// card, so it takes the app's title and identity.
const UPDATE_TITLE: &str = "Invid Desktop Update";
const APP_ID: &str = "au.invid.desktop";

/// Shows the window for `task` until it closes; returns the exit code: 0
/// once the work is done, 1 when the person cancelled, the engine's
/// `Stop::code` when it failed. An update closes by itself on success.
/// `Err` means no window could be opened and nothing was started, so the
/// caller can do an update without one.
pub fn run(task: Task, engine: Arc<dyn Engine>) -> Result<i32, String> {
    let exit = Rc::new(Cell::new(1));
    let failure = Rc::new(Cell::new(None));
    let (code, failed) = (exit.clone(), failure.clone());
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            if task == Task::Update {
                cx.set_app_identity(APP_ID, "Invid");
            }
            ui::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let opening = open(task, engine, exit, cx);
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    failure.set(Some(error.to_string()));
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.activate(true);
        });
    match failed.take() {
        Some(error) => Err(error),
        None => Ok(code.get()),
    }
}

/// Opens the window for `task` over `engine`; `exit` follows the code the
/// process should end with. The preview example opens its states this way.
pub fn open(
    task: Task,
    engine: Arc<dyn Engine>,
    exit: Rc<Cell<i32>>,
    cx: &mut App,
) -> gpui::Task<gpui::Result<WindowHandle<Root>>> {
    let options = if task == Task::Update {
        boot::window_options(Some(APP_ID.into()), cx)
    } else {
        window_options(cx)
    };
    cx.open_window(options, move |window, cx| {
        let frame = Frame::new(task, exit, window, cx);
        let state = frame.state.clone();
        let view = match task {
            Task::Install => cx.new(|cx| Install::new(engine, frame, cx)).into(),
            Task::Update => cx.new(|cx| Update::new(engine, frame, cx)).into(),
            Task::Uninstall => cx.new(|cx| Uninstall::new(engine, frame, cx)).into(),
        };
        cx.new(|cx| Root::new(state, view, None, cx))
    })
}

/// 640x700 in the middle of the screen, frameless, of a fixed size.
fn window_options(cx: &App) -> gpui::WindowOptions {
    let bounds = Bounds::centered(None, size(gpui::px(SIZE.0), gpui::px(SIZE.1)), cx);
    gpui::WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(TITLE.into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        window_min_size: None,
        is_resizable: false,
        ..invid_shell::root::window_options(WindowBounds::Windowed(bounds), None)
    }
}

/// What every view shares with its window: the title bar's state, whether
/// the window may close, and the exit code if it closed now.
#[derive(Clone)]
pub struct Frame {
    state: Entity<AppState>,
    may_close: Rc<Cell<bool>>,
    exit: Rc<Cell<i32>>,
    window: AnyWindowHandle,
}

impl Frame {
    /// Titles `window` for `task` and keeps it open while the work runs,
    /// whether the title bar or the system asks to close it.
    pub fn new(task: Task, exit: Rc<Cell<i32>>, window: &mut Window, cx: &mut App) -> Self {
        window.set_window_title(if task == Task::Update {
            UPDATE_TITLE
        } else {
            TITLE
        });
        let may_close = Rc::new(Cell::new(true));
        let may = may_close.clone();
        window.on_window_should_close(cx, move |_, _| may.get());
        let state = cx.new(|_| AppState {
            may_close: Some(may_close.clone()),
            close_wait: Some("Wait for setup to finish".into()),
            ..Default::default()
        });
        Self {
            state,
            may_close,
            exit,
            window: window.window_handle(),
        }
    }

    fn busy(&self, busy: bool, cx: &mut App) {
        self.may_close.set(!busy);
        self.state.update(cx, |_, cx| cx.notify());
    }

    fn exit_with(&self, code: i32) {
        self.exit.set(code);
    }

    /// Closes the window with `code`.
    fn finish(&self, code: i32, cx: &mut App) {
        self.exit.set(code);
        self.may_close.set(true);
        let window = self.window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        });
    }
}

/// Runs an engine call that reports progress off the window's thread,
/// passing each report to `progress` and the result to `done`.
fn work<V: 'static, R: Send + 'static>(
    cx: &mut Context<V>,
    call: impl FnOnce(&dyn Fn(Progress)) -> R + Send + 'static,
    progress: impl Fn(&mut V, Progress, &mut Context<V>) + 'static,
    done: impl FnOnce(&mut V, R, &mut Context<V>) + 'static,
) {
    let (sender, mut reports) = futures_channel::mpsc::unbounded();
    let call = cx.background_executor().spawn(async move {
        call(&move |report| {
            let _ = sender.unbounded_send(report);
        })
    });
    cx.spawn(async move |this, cx| {
        while let Some(report) = reports.next().await {
            if this
                .update(cx, |view, cx| progress(view, report, cx))
                .is_err()
            {
                return;
            }
        }
        let result = call.await;
        let _ = this.update(cx, |view, cx| done(view, result, cx));
    })
    .detach();
}

/// Runs a blocking engine call off the window's thread.
fn call<V: 'static, R: Send + 'static>(
    cx: &mut Context<V>,
    call: impl FnOnce() -> R + Send + 'static,
    done: impl FnOnce(&mut V, R, &mut Context<V>) + 'static,
) {
    let call = cx.background_executor().spawn(async move { call() });
    cx.spawn(async move |this, cx| {
        let result = call.await;
        let _ = this.update(cx, |view, cx| done(view, result, cx));
    })
    .detach();
}
