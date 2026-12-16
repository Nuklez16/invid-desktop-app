//! Opens one named state of setup's window over a stand-in engine that
//! changes nothing, for development and for scripts/capture-native-ui.sh.
//!
//!     cargo run -p invid-setup --example preview -- <state>
//!
//! Run it with no state to list them. `--size <state>` prints the size the
//! state's window opens at.
#![forbid(unsafe_code)]

use gpui::{App, Entity, WindowHandle};
use invid_setup::{
    Engine, Existing, Info, Options, Progress, Relation, Stop, Task,
    ui::{self, Install, Uninstall, Update},
};
use invid_shell::{assets::Assets, root::Root};
use std::{cell::Cell, path::Path, rc::Rc, sync::Arc, time::Duration};

/// What the stand-in engine answers.
#[derive(Clone)]
struct Fake {
    /// None never answers (setup stays on "Preparing").
    info: Option<Result<Info, Stop>>,
    check: Result<(), String>,
    work: Work,
}

#[derive(Clone)]
enum Work {
    /// Reports this and never finishes.
    Stall(u8),
    Finish,
    Fail(&'static str),
}

impl Fake {
    fn new() -> Self {
        Self {
            info: Some(Ok(info(None, false))),
            check: Ok(()),
            work: Work::Finish,
        }
    }

    fn work(&self, file: &str, progress: &dyn Fn(Progress)) -> Result<(), Stop> {
        match self.work {
            Work::Stall(percent) => {
                progress(Progress {
                    percent,
                    file: Some(file.into()),
                });
                loop {
                    std::thread::park();
                }
            }
            Work::Finish => Ok(()),
            Work::Fail(message) => Err(Stop {
                code: 2,
                message: message.into(),
            }),
        }
    }
}

impl Engine for Fake {
    fn info(&self) -> Result<Info, Stop> {
        match &self.info {
            Some(info) => info.clone(),
            None => loop {
                std::thread::park();
            },
        }
    }

    fn check_dir(&self, _: &Path) -> Result<(), String> {
        self.check.clone()
    }

    fn install(&self, _: &Options, progress: &dyn Fn(Progress)) -> Result<Option<String>, Stop> {
        self.work("invid-desktop-app.exe", progress).map(|()| None)
    }

    fn uninstall(&self, progress: &dyn Fn(Progress)) -> Result<(), Stop> {
        self.work("resources\\icon.png", progress)
    }

    fn launch(&self) -> Result<(), String> {
        Ok(())
    }

    fn open_terms(&self) {}
}

/// The same machine as 1.0.0's setup.spec.ts.
fn info(existing: Option<(&str, Relation)>, returning: bool) -> Info {
    Info {
        download: 5_662_310,
        installed: 15_938_355,
        default_dir: r"C:\Users\Player\AppData\Local\Invid Desktop".into(),
        existing: existing.map(|(version, relation)| Existing {
            version: version.into(),
            dir: r"D:\Apps\Invid Desktop".into(),
            relation,
        }),
        returning,
        startup: true,
        shortcut: true,
    }
}

/// What a state does once the window shows its first screen.
#[derive(Clone, Copy)]
enum Act {
    Nothing,
    Install,
    InstallWithoutShortcut,
    Cancel,
    Uninstall,
}

struct State {
    name: &'static str,
    about: &'static str,
    task: Task,
    act: Act,
    engine: fn() -> Fake,
}

const STATES: &[State] = &[
    State {
        name: "install-preparing",
        about: "looking at the computer",
        task: Task::Install,
        act: Act::Nothing,
        engine: || Fake {
            info: None,
            ..Fake::new()
        },
    },
    State {
        name: "install-options",
        about: "01-options.png",
        task: Task::Install,
        act: Act::Nothing,
        engine: Fake::new,
    },
    State {
        name: "install-options-older",
        about: "08-already-installed-older.png",
        task: Task::Install,
        act: Act::Nothing,
        engine: || Fake {
            info: Some(Ok(info(Some(("1.2.0", Relation::Older)), false))),
            ..Fake::new()
        },
    },
    State {
        name: "install-options-same",
        about: "09-already-installed-same.png",
        task: Task::Install,
        act: Act::Nothing,
        engine: || {
            let mut same = info(Some((invid_setup::VERSION, Relation::Same)), false);
            if let Some(existing) = &mut same.existing {
                existing.dir = same.default_dir.clone();
            }
            Fake {
                info: Some(Ok(same)),
                ..Fake::new()
            }
        },
    },
    State {
        name: "install-options-returning",
        about: "a profile from an earlier install",
        task: Task::Install,
        act: Act::Nothing,
        engine: || Fake {
            info: Some(Ok(info(None, true))),
            ..Fake::new()
        },
    },
    State {
        name: "install-bad-folder",
        about: "07-not-enough-space.png",
        task: Task::Install,
        act: Act::Nothing,
        engine: || Fake {
            check: Err(
                "Not enough free space: Invid.au needs 16 MB and the drive has 3 MB free.".into(),
            ),
            ..Fake::new()
        },
    },
    State {
        name: "install-progress",
        about: "02-installing-40.png",
        task: Task::Install,
        act: Act::Install,
        engine: || Fake {
            work: Work::Stall(40),
            ..Fake::new()
        },
    },
    State {
        name: "install-done",
        about: "03-done-with-shortcut.png",
        task: Task::Install,
        act: Act::Install,
        engine: Fake::new,
    },
    State {
        name: "install-done-no-shortcut",
        about: "04-done-without-shortcut.png",
        task: Task::Install,
        act: Act::InstallWithoutShortcut,
        engine: Fake::new,
    },
    State {
        name: "install-closed",
        about: "05-cancelled.png",
        task: Task::Install,
        act: Act::Cancel,
        engine: Fake::new,
    },
    State {
        name: "install-failed",
        about: "06-error.png",
        task: Task::Install,
        act: Act::Install,
        engine: || Fake {
            work: Work::Fail("The installer stopped before finishing (exit code 2)."),
            ..Fake::new()
        },
    },
    State {
        name: "install-cant-start",
        about: "Engine::info refused",
        task: Task::Install,
        act: Act::Nothing,
        engine: || Fake {
            info: Some(Err(Stop {
                code: 3,
                message: "A newer version of Invid Desktop is installed.".into(),
            })),
            ..Fake::new()
        },
    },
    State {
        name: "update-progress",
        about: "installing an update",
        task: Task::Update,
        act: Act::Nothing,
        engine: || Fake {
            info: Some(Ok(info(Some(("1.2.0", Relation::Older)), true))),
            work: Work::Stall(40),
            ..Fake::new()
        },
    },
    State {
        name: "update-failed",
        about: "the update failed",
        task: Task::Update,
        act: Act::Nothing,
        engine: || Fake {
            info: Some(Ok(info(Some(("1.2.0", Relation::Older)), true))),
            work: Work::Fail(
                "Invid Desktop couldn't be replaced. The previous version is back in place.",
            ),
            ..Fake::new()
        },
    },
    State {
        name: "uninstall-question",
        about: "what uninstalling removes",
        task: Task::Uninstall,
        act: Act::Nothing,
        engine: Fake::new,
    },
    State {
        name: "uninstall-progress",
        about: "removing the app",
        task: Task::Uninstall,
        act: Act::Uninstall,
        engine: || Fake {
            work: Work::Stall(40),
            ..Fake::new()
        },
    },
    State {
        name: "uninstall-done",
        about: "removed",
        task: Task::Uninstall,
        act: Act::Uninstall,
        engine: Fake::new,
    },
    State {
        name: "uninstall-failed",
        about: "removing failed",
        task: Task::Uninstall,
        act: Act::Uninstall,
        engine: || Fake {
            work: Work::Fail("Close Invid Desktop, then try again."),
            ..Fake::new()
        },
    },
];

fn main() {
    let mut args = std::env::args().skip(1);
    let mut name = args.next().unwrap_or_default();
    let size = name == "--size";
    if size {
        name = args.next().unwrap_or_default();
    }
    let Some(state) = STATES.iter().find(|s| s.name == name) else {
        eprintln!("usage: preview <state>\n\nstates:");
        for state in STATES {
            eprintln!("  {:26} {}", state.name, state.about);
        }
        std::process::exit(2);
    };
    if size {
        println!(
            "{}",
            if state.task == Task::Update {
                "1280x800"
            } else {
                "640x700"
            }
        );
        return;
    }
    let (task, act) = (state.task, state.act);
    let engine: Arc<dyn Engine> = Arc::new((state.engine)());
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            invid_shell::ui::init(cx);
            // Captures must not depend on where a caret blink or a spinner was.
            cx.set_reduce_motion(true);
            let opening = ui::open(task, engine, Rc::new(Cell::new(1)), cx);
            cx.spawn(async move |cx| {
                let window = match opening.await {
                    Ok(window) => window,
                    Err(error) => {
                        eprintln!("Cannot open the preview window: {error}");
                        cx.update(|cx| cx.quit());
                        return;
                    }
                };
                cx.update(|cx| show(window, name, act, cx));
            })
            .detach();
            cx.activate(true);
        });
}

/// Names the window for the capture script, draws its own window buttons
/// (the capture's X server frames nothing), and plays the state's part.
fn show(window: WindowHandle<Root>, name: String, act: Act, cx: &mut App) {
    let _ = window.update(cx, |root, window, cx| {
        window.set_window_title(&format!("Invid preview: {name}"));
        root.state().update(cx, |s, cx| {
            s.force_window_controls = true;
            cx.notify();
        });
    });
    let Ok(view) = window.read_with(cx, |root, _| root.messages().clone()) else {
        return;
    };
    if view.clone().downcast::<Update>().is_ok() {
        return;
    }
    if let Ok(uninstall) = view.clone().downcast::<Uninstall>() {
        if let Act::Uninstall = act {
            uninstall.update(cx, |v, cx| v.uninstall(cx));
        }
        return;
    }
    let Ok(install) = view.downcast::<Install>() else {
        return;
    };
    // The options appear once the engine has answered, off this thread.
    when_ready(install, cx, move |install, cx| match act {
        Act::Install => install.install(cx),
        Act::InstallWithoutShortcut => {
            install.set_shortcut(false, cx);
            install.install(cx);
        }
        Act::Cancel => install.cancel(cx),
        Act::Nothing | Act::Uninstall => {}
    });
}

fn when_ready(
    install: Entity<Install>,
    cx: &mut App,
    act: impl FnOnce(&mut Install, &mut gpui::Context<Install>) + 'static,
) {
    cx.spawn(async move |cx| {
        loop {
            let ready = install.read_with(cx, |v, _| *v.step() == ui::Step::Options);
            if ready {
                install.update(cx, act);
                return;
            }
            cx.background_executor()
                .timer(Duration::from_millis(20))
                .await;
        }
    })
    .detach();
}
