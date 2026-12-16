//! The window over a fake engine.
use super::*;
use crate::{Existing, Info, Options, Relation, Stop};
use gpui::{AnyView, TestAppContext, VisualTestContext};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const DEFAULT_DIR: &str = r"C:\Users\Player\AppData\Local\Invid Desktop";
const EXISTING_DIR: &str = r"D:\Apps\Invid Desktop";

/// Answers as set, and remembers what it was asked.
struct Fake {
    existing: bool,
    check: Mutex<Result<(), String>>,
    result: Mutex<Result<Option<String>, Stop>>,
    removed: Mutex<Result<(), Stop>>,
    infos: Mutex<usize>,
    installs: Mutex<Vec<Options>>,
    uninstalls: Mutex<usize>,
    launches: Mutex<usize>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            existing: false,
            check: Mutex::new(Ok(())),
            result: Mutex::new(Ok(None)),
            removed: Mutex::new(Ok(())),
            infos: Mutex::new(0),
            installs: Mutex::new(Vec::new()),
            uninstalls: Mutex::new(0),
            launches: Mutex::new(0),
        })
    }

    fn installs(&self) -> Vec<Options> {
        self.installs.lock().unwrap().clone()
    }
}

fn stop(code: i32, message: &str) -> Stop {
    Stop {
        code,
        message: message.into(),
    }
}

impl Engine for Fake {
    fn info(&self) -> Result<Info, Stop> {
        *self.infos.lock().unwrap() += 1;
        Ok(Info {
            download: 5_662_310,
            installed: 15_938_355,
            default_dir: DEFAULT_DIR.into(),
            existing: self.existing.then(|| Existing {
                version: "1.2.0".into(),
                dir: EXISTING_DIR.into(),
                relation: Relation::Older,
            }),
            returning: false,
            startup: !self.existing,
            shortcut: true,
        })
    }

    fn check_dir(&self, _: &Path) -> Result<(), String> {
        self.check.lock().unwrap().clone()
    }

    fn install(
        &self,
        options: &Options,
        progress: &dyn Fn(Progress),
    ) -> Result<Option<String>, Stop> {
        self.installs.lock().unwrap().push(options.clone());
        progress(Progress {
            percent: 50,
            file: Some("invid-desktop-app.exe".into()),
        });
        self.result.lock().unwrap().clone()
    }

    fn uninstall(&self, progress: &dyn Fn(Progress)) -> Result<(), Stop> {
        *self.uninstalls.lock().unwrap() += 1;
        progress(Progress::default());
        self.removed.lock().unwrap().clone()
    }

    fn launch(&self) -> Result<(), String> {
        *self.launches.lock().unwrap() += 1;
        Ok(())
    }

    fn open_terms(&self) {}
}

/// A window for `task` as `run` opens it, its view, and its exit code.
struct Opened<V> {
    view: Entity<V>,
    window: AnyWindowHandle,
    exit: Rc<Cell<i32>>,
}

impl<V: 'static> Opened<V> {
    fn open(task: Task, engine: Arc<Fake>, cx: &mut TestAppContext) -> Self {
        cx.update(invid_shell::ui::init);
        let exit = Rc::new(Cell::new(1));
        let opening = cx.update(|cx| open(task, engine, exit.clone(), cx));
        cx.run_until_parked();
        let window = cx.foreground_executor().block_test(opening).unwrap();
        let view: AnyView = window
            .read_with(cx, |root, _| root.messages().clone())
            .unwrap();
        Self {
            view: view.downcast::<V>().ok().unwrap(),
            window: window.into(),
            exit,
        }
    }

    /// Asks to close the window as the system's close button does.
    fn may_close(&self, cx: &TestAppContext) -> bool {
        VisualTestContext::from_window(self.window, cx).simulate_close()
    }

    fn is_open(&self, cx: &mut TestAppContext) -> bool {
        cx.update(|cx| cx.windows().contains(&self.window))
    }
}

/// Presses and releases `key`: a focused button clicks on the release.
fn press(window: &mut VisualTestContext, key: &'static str) {
    window.simulate_keystrokes(key);
    window.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
    });
}

fn finish_wait(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
}

#[gpui::test]
fn options_lead_to_done_with_the_choices_made(cx: &mut TestAppContext) {
    let engine = Fake::new();
    let setup = Opened::<Install>::open(Task::Install, engine.clone(), cx);
    setup.view.read_with(cx, |v, _| {
        assert_eq!(*v.step(), Step::Options);
        assert_eq!(v.dir(), &PathBuf::from(DEFAULT_DIR));
    });
    setup.view.update(cx, |v, cx| {
        v.set_shortcut(false, cx);
        v.install(cx);
    });
    cx.run_until_parked();
    // A full bar for a moment, still closed to the system.
    setup.view.read_with(cx, |v, _| {
        assert!(matches!(v.step(), Step::Installing(p) if p.percent == 100))
    });
    assert!(!setup.may_close(cx));
    finish_wait(cx);
    setup
        .view
        .read_with(cx, |v, _| assert_eq!(*v.step(), Step::Done(None)));
    assert_eq!(
        engine.installs(),
        [Options {
            dir: DEFAULT_DIR.into(),
            startup: true,
            shortcut: false,
        }]
    );
    assert_eq!(setup.exit.get(), 0);
    let mut window = VisualTestContext::from_window(setup.window, cx);
    window.run_until_parked();
    let focused = window.update(|w, cx| setup.view.read(cx).on_action(w));
    assert!(focused, "Launch has the keyboard");
    // Enter on Launch opens the app and closes setup.
    press(&mut window, "enter");
    cx.run_until_parked();
    assert_eq!(*engine.launches.lock().unwrap(), 1);
    assert!(!setup.is_open(cx));
    assert_eq!(setup.exit.get(), 0);
}

#[gpui::test]
fn a_double_click_starts_one_install(cx: &mut TestAppContext) {
    let engine = Fake::new();
    let setup = Opened::<Install>::open(Task::Install, engine.clone(), cx);
    setup.view.update(cx, |v, cx| {
        v.install(cx);
        v.install(cx);
    });
    cx.run_until_parked();
    setup.view.update(cx, |v, cx| v.install(cx));
    finish_wait(cx);
    assert_eq!(engine.installs().len(), 1);
}

#[gpui::test]
fn a_refused_folder_blocks_installing(cx: &mut TestAppContext) {
    let engine = Fake::new();
    *engine.check.lock().unwrap() = Err("Not enough free space.".into());
    let setup = Opened::<Install>::open(Task::Install, engine.clone(), cx);
    setup.view.read_with(cx, |v, _| {
        assert_eq!(v.refused(), Some("Not enough free space."))
    });
    setup.view.update(cx, |v, cx| v.install(cx));
    cx.run_until_parked();
    assert!(engine.installs().is_empty());

    // A folder fine when shown is checked again just before installing.
    *engine.check.lock().unwrap() = Ok(());
    setup
        .view
        .update(cx, |v, cx| v.set_dir(DEFAULT_DIR.into(), cx));
    cx.run_until_parked();
    setup
        .view
        .read_with(cx, |v, _| assert_eq!(v.refused(), None));
    *engine.check.lock().unwrap() = Err("The drive is gone.".into());
    setup.view.update(cx, |v, cx| v.install(cx));
    cx.run_until_parked();
    assert!(engine.installs().is_empty());
    setup.view.read_with(cx, |v, _| {
        assert_eq!(*v.step(), Step::Options);
        assert_eq!(v.refused(), Some("The drive is gone."));
    });
    assert!(setup.may_close(cx));
}

#[gpui::test]
fn a_failure_shows_the_message_and_starts_again(cx: &mut TestAppContext) {
    let engine = Fake::new();
    *engine.result.lock().unwrap() = Err(stop(7, "The installer stopped."));
    let setup = Opened::<Install>::open(Task::Install, engine.clone(), cx);
    setup.view.update(cx, |v, cx| v.install(cx));
    cx.run_until_parked();
    setup.view.read_with(cx, |v, _| {
        assert_eq!(*v.step(), Step::Failed("The installer stopped.".into()))
    });
    assert_eq!(setup.exit.get(), 7);
    assert!(setup.may_close(cx));

    let mut window = VisualTestContext::from_window(setup.window, cx);
    window.run_until_parked();
    // Enter on Start again, then on Install, which then has the keyboard.
    press(&mut window, "enter");
    setup
        .view
        .read_with(&window, |v, _| assert_eq!(*v.step(), Step::Options));
    assert_eq!(setup.exit.get(), 1);
    assert_eq!(*engine.infos.lock().unwrap(), 2);
    *engine.result.lock().unwrap() = Ok(Some("The desktop shortcut could not be made.".into()));
    press(&mut window, "enter");
    finish_wait(cx);
    setup.view.read_with(cx, |v, _| {
        assert_eq!(
            *v.step(),
            Step::Done(Some("The desktop shortcut could not be made.".into()))
        )
    });
    assert_eq!(engine.installs().len(), 2);
    assert_eq!(setup.exit.get(), 0);
}

#[gpui::test]
fn closing_is_refused_while_installing(cx: &mut TestAppContext) {
    let engine = Fake::new();
    let setup = Opened::<Install>::open(Task::Install, engine, cx);
    assert!(setup.may_close(cx));
    setup.view.update(cx, |v, cx| v.install(cx));
    assert!(!setup.may_close(cx));
    cx.run_until_parked();
    assert!(!setup.may_close(cx));
    finish_wait(cx);
    assert!(setup.may_close(cx));
}

#[gpui::test]
fn cancel_installs_nothing(cx: &mut TestAppContext) {
    let engine = Fake::new();
    let setup = Opened::<Install>::open(Task::Install, engine.clone(), cx);
    setup.view.update(cx, |v, cx| v.cancel(cx));
    setup
        .view
        .read_with(cx, |v, _| assert_eq!(*v.step(), Step::Closed));
    assert!(engine.installs().is_empty());
    assert_eq!(setup.exit.get(), 1);
}

#[gpui::test]
fn an_existing_install_keeps_its_folder(cx: &mut TestAppContext) {
    let engine = Arc::new(Fake {
        existing: true,
        ..Arc::into_inner(Fake::new()).unwrap()
    });
    let setup = Opened::<Install>::open(Task::Install, engine.clone(), cx);
    setup.view.update(cx, |v, cx| {
        assert_eq!(v.dir(), &PathBuf::from(EXISTING_DIR));
        v.install(cx);
    });
    finish_wait(cx);
    assert_eq!(engine.installs()[0].dir, PathBuf::from(EXISTING_DIR));
}

#[test]
fn a_picked_folder_gets_its_own_product_folder() {
    assert_eq!(
        install::product_dir(r"D:\Games".into()),
        Path::new(r"D:\Games").join(crate::PRODUCT)
    );
    let named = Path::new("D:").join("invid desktop");
    assert_eq!(install::product_dir(named.clone()), named);
}

#[gpui::test]
fn an_update_closes_by_itself(cx: &mut TestAppContext) {
    let engine = Arc::new(Fake {
        existing: true,
        ..Arc::into_inner(Fake::new()).unwrap()
    });
    cx.update(invid_shell::ui::init);
    let exit = Rc::new(Cell::new(1));
    let (code, fake) = (exit.clone(), engine.clone());
    let window = cx.add_window(|window, cx| {
        let frame = Frame::new(Task::Update, code, window, cx);
        // Working from the start, so closed to the system and title bar.
        let view = cx.new(|cx| Update::new(fake, frame.clone(), cx));
        assert!(!frame.may_close.get());
        Root::new(frame.state, view.into(), None, cx)
    });
    cx.run_until_parked();
    assert!(!cx.update(|cx| cx.windows().contains(&window.into())));
    assert_eq!(exit.get(), 0);
    assert_eq!(engine.installs()[0].dir, PathBuf::from(EXISTING_DIR));
}

#[gpui::test]
fn a_failed_update_waits_and_returns_the_engine_code(cx: &mut TestAppContext) {
    let engine = Fake::new();
    *engine.result.lock().unwrap() = Err(stop(5, "Invid Desktop couldn't be replaced."));
    let update = Opened::<Update>::open(Task::Update, engine, cx);
    update.view.read_with(cx, |v, _| {
        assert_eq!(v.failed(), Some("Invid Desktop couldn't be replaced."))
    });
    assert!(update.is_open(cx));
    assert!(update.may_close(cx));
    assert_eq!(update.exit.get(), 5);
    update.view.update(cx, |v, cx| v.close(cx));
    cx.run_until_parked();
    assert!(!update.is_open(cx));
    assert_eq!(update.exit.get(), 5);
}

#[gpui::test]
fn uninstall_can_be_cancelled(cx: &mut TestAppContext) {
    let engine = Fake::new();
    let setup = Opened::<Uninstall>::open(Task::Uninstall, engine.clone(), cx);
    setup.view.update(cx, |v, cx| v.cancel(cx));
    cx.run_until_parked();
    assert!(!setup.is_open(cx));
    assert_eq!(setup.exit.get(), 1);
    assert_eq!(*engine.uninstalls.lock().unwrap(), 0);
}

#[gpui::test]
fn uninstall_removes_once_confirmed(cx: &mut TestAppContext) {
    let engine = Fake::new();
    let setup = Opened::<Uninstall>::open(Task::Uninstall, engine.clone(), cx);
    setup.view.update(cx, |v, cx| v.uninstall(cx));
    assert!(!setup.may_close(cx));
    cx.run_until_parked();
    setup
        .view
        .read_with(cx, |v, _| assert_eq!(*v.step(), UninstallStep::Done));
    assert_eq!(*engine.uninstalls.lock().unwrap(), 1);
    assert_eq!(setup.exit.get(), 0);
    assert!(setup.may_close(cx));

    // A failure returns the engine's code.
    let engine = Fake::new();
    *engine.removed.lock().unwrap() = Err(stop(4, "Close Invid Desktop, then try again."));
    let failed = Opened::<Uninstall>::open(Task::Uninstall, engine, cx);
    failed.view.update(cx, |v, cx| v.uninstall(cx));
    cx.run_until_parked();
    assert_eq!(failed.exit.get(), 4);
}
