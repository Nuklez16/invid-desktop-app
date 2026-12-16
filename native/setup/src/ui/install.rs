//! Installing, updating in place or reinstalling, from 1.0.0's `Setup.tsx`:
//! the options, progress, then done, closed or failed.
use super::{Frame, call, card, work};
use crate::{Engine, Info, Options, PRODUCT, Progress, Relation, Stop};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, FontWeight, IntoElement, PathPromptOptions, Render,
    Window, div, prelude::*,
};
use invid_shell::{
    theme::{self, sp},
    ui::{Button, Checkbox, FieldChrome, Link, TextField},
};
use std::{path::PathBuf, sync::Arc, time::Duration};

const STEPS: [&str; 3] = ["Options", "Install", "Finish"];

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// Waiting for `Engine::info`.
    Preparing,
    /// `Engine::info` failed: setup can't run here.
    CantStart(String),
    Options,
    Installing(Progress),
    /// Installed, with any warning from the engine.
    Done(Option<String>),
    /// Cancelled from the options.
    Closed,
    Failed(String),
}

pub struct Install {
    engine: Arc<dyn Engine>,
    frame: Frame,
    info: Option<Info>,
    step: Step,
    dir: PathBuf,
    path: Entity<TextField>,
    /// The folder's last check; None while one runs.
    check: Option<Result<(), String>>,
    /// Counts checks, so only the latest one's answer is kept.
    checks: u64,
    startup: bool,
    shortcut: bool,
    /// Whether the finished install made a shortcut, for the done text.
    shortcut_made: bool,
    /// From the click until the install settles: one install per double click.
    starting: bool,
    /// The action of the step showing (Install, Launch, Start again).
    action: FocusHandle,
    /// Move the keyboard to `action` once the step has drawn.
    focus_action: bool,
}

impl Install {
    pub fn new(engine: Arc<dyn Engine>, frame: Frame, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| {
            TextField::new(cx)
                .label("Install location")
                .chrome(FieldChrome::Large)
                .text_size(theme::TEXT_CONTROL)
                .text_colour(theme::TEXT_2)
                .read_only()
        });
        let mut view = Self {
            engine,
            frame,
            info: None,
            step: Step::Preparing,
            dir: PathBuf::new(),
            path,
            check: None,
            checks: 0,
            startup: true,
            shortcut: true,
            shortcut_made: true,
            starting: false,
            action: cx.focus_handle(),
            focus_action: false,
        };
        view.load(cx);
        view
    }

    pub fn step(&self) -> &Step {
        &self.step
    }

    pub fn dir(&self) -> &PathBuf {
        &self.dir
    }

    /// The error under the folder, if it was refused.
    pub fn refused(&self) -> Option<&str> {
        match &self.check {
            Some(Err(message)) => Some(message),
            _ => None,
        }
    }

    /// Whether the keyboard is on the step's action.
    pub fn on_action(&self, window: &Window) -> bool {
        self.action.is_focused(window)
    }

    /// Asks the engine about this computer, again after Start again: an
    /// install that failed part-way can leave a registered copy behind.
    fn load(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        call(
            cx,
            move || engine.info(),
            |view, info, cx| {
                match info {
                    Ok(info) => {
                        let dir = match &info.existing {
                            Some(existing) => existing.dir.clone(),
                            None => info.default_dir.clone(),
                        };
                        // Start again keeps what the person chose.
                        if view.info.is_none() {
                            view.startup = info.startup;
                            view.shortcut = info.shortcut;
                        }
                        view.info = Some(info);
                        if view.step == Step::Preparing {
                            view.step = Step::Options;
                        }
                        view.set_dir(dir, cx);
                    }
                    Err(stop) => view.stop(Step::CantStart(stop.message.clone()), &stop, cx),
                }
                cx.notify();
            },
        );
    }

    pub fn set_startup(&mut self, on: bool, cx: &mut Context<Self>) {
        self.startup = on;
        cx.notify();
    }

    pub fn set_shortcut(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shortcut = on;
        cx.notify();
    }

    /// Shows `dir` and checks it.
    pub fn set_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let shown = dir.display().to_string();
        self.path
            .update(cx, |field, cx| field.set_value(&shown, cx));
        self.dir = dir;
        self.checks += 1;
        let checks = self.checks;
        self.show_check(None, cx);
        let (engine, dir) = (self.engine.clone(), self.dir.clone());
        call(
            cx,
            move || engine.check_dir(&dir),
            move |view, result, cx| {
                if view.checks == checks {
                    view.show_check(Some(result), cx);
                }
            },
        );
    }

    fn show_check(&mut self, check: Option<Result<(), String>>, cx: &mut Context<Self>) {
        let invalid = matches!(check, Some(Err(_)));
        self.check = check;
        self.path
            .update(cx, |field, cx| field.set_invalid(invalid, cx));
        cx.notify();
    }

    /// Opens the system's folder picker; a folder not already named for
    /// the app gets its own "Invid Desktop" folder inside.
    pub fn browse(&mut self, cx: &mut Context<Self>) {
        if self
            .info
            .as_ref()
            .is_none_or(|info| info.existing.is_some())
        {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |view, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(dir) = paths.into_iter().next() {
                        view.set_dir(product_dir(dir), cx);
                    }
                }
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => view.show_check(Some(Err(error.to_string())), cx),
            });
        })
        .detach();
    }

    /// Checks the folder again (a drive may have filled or gone), then
    /// installs with the options chosen.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        if self.starting || self.step != Step::Options || self.info.is_none() {
            return;
        }
        self.starting = true;
        self.frame.busy(true, cx);
        let (engine, dir) = (self.engine.clone(), self.dir.clone());
        call(
            cx,
            move || engine.check_dir(&dir),
            |view, result, cx| {
                if let Err(error) = result {
                    view.starting = false;
                    view.frame.busy(false, cx);
                    view.checks += 1;
                    view.show_check(Some(Err(error)), cx);
                    return;
                }
                view.show_check(Some(Ok(())), cx);
                view.run(cx);
            },
        );
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let options = Options {
            dir: self.dir.clone(),
            startup: self.startup,
            shortcut: self.shortcut,
        };
        self.shortcut_made = self.shortcut;
        self.step = Step::Installing(Progress::default());
        cx.notify();
        let engine = self.engine.clone();
        work(
            cx,
            move |progress| engine.install(&options, progress),
            |view, progress, cx| {
                // 100 waits for the engine's own answer.
                let progress = Progress {
                    percent: progress.percent.min(99),
                    ..progress
                };
                if let Step::Installing(shown) = &mut view.step
                    && progress.percent >= shown.percent
                {
                    *shown = progress;
                    cx.notify();
                }
            },
            |view, result, cx| match result {
                Ok(warning) => {
                    if let Step::Installing(shown) = &mut view.step {
                        shown.percent = 100;
                    }
                    view.frame.exit_with(0);
                    cx.notify();
                    // A moment on the full bar before the done screen.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(400))
                            .await;
                        let _ = this.update(cx, |view, cx| view.settle(Step::Done(warning), cx));
                    })
                    .detach();
                }
                Err(stop) => view.stop(Step::Failed(stop.message.clone()), &stop, cx),
            },
        );
    }

    fn settle(&mut self, step: Step, cx: &mut Context<Self>) {
        self.starting = false;
        self.frame.busy(false, cx);
        self.show(step, cx);
    }

    fn stop(&mut self, step: Step, stop: &Stop, cx: &mut Context<Self>) {
        self.frame.exit_with(stop.code);
        self.settle(step, cx);
    }

    fn show(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.focus_action = true;
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.step == Step::Options && !self.starting {
            self.frame.exit_with(1);
            self.show(Step::Closed, cx);
        }
    }

    pub fn start_again(&mut self, cx: &mut Context<Self>) {
        self.frame.exit_with(1);
        self.show(Step::Options, cx);
        self.load(cx);
    }

    pub fn launch(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        call(
            cx,
            move || engine.launch(),
            |view, result, cx| match result {
                Ok(()) => view.frame.finish(0, cx),
                Err(message) => view.show(Step::Failed(message), cx),
            },
        );
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.frame.finish(self.frame.exit.get(), cx);
    }

    fn title(&self) -> &'static str {
        if matches!(self.step, Step::Done(_)) {
            "Setup complete"
        } else {
            "Install Invid Desktop"
        }
    }

    fn options(&self, info: &Info, cx: &mut Context<Self>) -> [AnyElement; 2] {
        let note = match &info.existing {
            Some(existing) => {
                let installed = match existing.relation {
                    Relation::Older => format!("{PRODUCT} v{} is installed.", existing.version),
                    Relation::Same => format!("This version of {PRODUCT} is already installed."),
                };
                Some(format!(
                    "{installed} Setup installs into the same folder and keeps your sign-in and settings. If {PRODUCT} is open, quit it from the tray first."
                ))
            }
            None if info.returning => Some(format!(
                "{PRODUCT} will use the Invid account and settings already on this computer."
            )),
            None => None,
        };
        let refused = match &self.check {
            Some(Err(message)) => Some(message.clone()),
            _ => None,
        };
        let help = div()
            .id("install-path-help")
            .text_size(theme::TEXT_META)
            .when(refused.is_some(), |d| {
                d.role(gpui::Role::Alert).text_color(theme::DANGER_TEXT)
            })
            .when(refused.is_none(), |d| d.text_color(theme::TEXT_3))
            .child(refused.clone().unwrap_or_else(|| {
                format!(
                    "Needs {} MB of free space.",
                    card::megabytes(info.installed)
                )
            }));
        let fixed = info.existing.is_some();
        let field = div()
            .flex()
            .flex_col()
            .gap(sp(6.))
            .child(
                div()
                    .text_size(theme::TEXT_CONTROL)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::TEXT_2)
                    .child("Install location"),
            )
            .child(
                div()
                    .flex()
                    .gap(sp(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font(theme::mono_font())
                            .child(self.path.clone()),
                    )
                    .child(
                        Button::new("browse", "Browse")
                            .icon("folder_open")
                            .disabled(fixed)
                            .when(fixed, |b| {
                                b.title(
                                    "Uninstall Invid Desktop first to move it to another folder",
                                )
                            })
                            .on_click(cx.listener(|view, _, _, cx| view.browse(cx))),
                    ),
            )
            .child(help);
        let startup = cx.listener(|view, on: &bool, _, cx| view.set_startup(*on, cx));
        let shortcut = cx.listener(|view, on: &bool, _, cx| view.set_shortcut(*on, cx));
        let body = card::body()
            .child(card::intro(
                "Messages from invid.au, on your desktop. Your conversations and friends sync with your account.",
            ))
            .children(note.map(card::note))
            .child(field)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(12.))
                    .child(
                        Checkbox::new(
                            "startup",
                            self.startup,
                            "Open Invid Desktop when I sign in to my computer",
                        )
                        .hint(Some("Starts in the tray so you don't miss messages".into()))
                        .on_change(move |on, window, cx| startup(&on, window, cx)),
                    )
                    .child(
                        Checkbox::new("shortcut", self.shortcut, "Create a desktop shortcut")
                            .hint(None)
                            .on_change(move |on, window, cx| shortcut(&on, window, cx)),
                    ),
            );
        let engine = self.engine.clone();
        let terms = div()
            .flex()
            .flex_1()
            .min_w_0()
            .text_size(theme::TEXT_META)
            .text_color(theme::TEXT_3)
            .child("By installing you agree to the\u{a0}")
            .child(
                Link::new("terms", "Terms of Service")
                    .quiet()
                    .colour(theme::TEXT_2)
                    .underline(theme::TEXT_2)
                    .on_click(move |_, _, _| engine.open_terms()),
            )
            .child(".");
        let label = match info.existing.as_ref().map(|e| e.relation) {
            None => "Install",
            Some(Relation::Older) => "Update",
            Some(Relation::Same) => "Reinstall",
        };
        let foot = card::foot(
            Some(terms.into_any_element()),
            vec![
                Button::new("cancel", "Cancel")
                    .ghost()
                    .on_click(cx.listener(|view, _, _, cx| view.cancel(cx)))
                    .into_any_element(),
                Button::new("install", label)
                    .primary()
                    .icon("download")
                    .disabled(refused.is_some())
                    .track_focus(&self.action)
                    .on_click(cx.listener(|view, _, _, cx| view.install(cx)))
                    .into_any_element(),
            ],
        );
        [body.into_any_element(), foot.into_any_element()]
    }

    fn content(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let again = || {
            Button::new("start-again", "Start again")
                .icon("restart_alt")
                .track_focus(&self.action)
                .on_click(cx.listener(|view, _, _, cx| view.start_again(cx)))
                .into_any_element()
        };
        match (&self.step, &self.info) {
            (Step::CantStart(message), _) => vec![
                card::outcome(
                    card::Tone::Danger,
                    "error",
                    "Setup can't start",
                    message.clone(),
                    None,
                )
                .into_any_element(),
            ],
            (Step::Preparing, _) | (_, None) => {
                vec![card::loading("Preparing setup").into_any_element()]
            }
            (Step::Options, Some(info)) => self.options(info, cx).into(),
            (Step::Installing(progress), _) => vec![
                card::progress(
                    "Installing Invid Desktop",
                    progress.percent,
                    progress.file.as_deref(),
                )
                .into_any_element(),
                card::foot(
                    None,
                    vec![
                        Button::new("cancel", "Cancel")
                            .ghost()
                            .disabled(true)
                            .into_any_element(),
                    ],
                )
                .into_any_element(),
            ],
            (Step::Done(warning), _) => {
                let shortcut = if self.shortcut_made {
                    "A shortcut is on your desktop. "
                } else {
                    ""
                };
                vec![
                    card::outcome(
                        card::Tone::Success,
                        "check",
                        "Invid Desktop is installed",
                        format!("{shortcut}Updates install automatically when the app starts."),
                        warning.clone(),
                    )
                    .into_any_element(),
                    card::foot(
                        None,
                        vec![
                            Button::new("close", "Close")
                                .ghost()
                                .on_click(cx.listener(|view, _, _, cx| view.close(cx)))
                                .into_any_element(),
                            Button::new("launch", "Launch Invid Desktop")
                                .primary()
                                .trailing(
                                    invid_shell::ui::Icon::new("arrow_forward").color(theme::WHITE),
                                )
                                .track_focus(&self.action)
                                .on_click(cx.listener(|view, _, _, cx| view.launch(cx)))
                                .into_any_element(),
                        ],
                    )
                    .into_any_element(),
                ]
            }
            (Step::Closed, _) => vec![
                card::outcome(
                    card::Tone::Quiet,
                    "close",
                    "Setup closed",
                    "Nothing was installed.",
                    None,
                )
                .into_any_element(),
                card::foot(None, vec![again()]).into_any_element(),
            ],
            (Step::Failed(message), _) => vec![
                card::outcome(
                    card::Tone::Danger,
                    "error",
                    "Setup couldn't finish",
                    message.clone(),
                    None,
                )
                .into_any_element(),
                card::foot(None, vec![again()]).into_any_element(),
            ],
        }
    }

    /// The step bar's place: None once setup closed or failed.
    fn at(&self) -> Option<usize> {
        match self.step {
            Step::Preparing | Step::Options => Some(0),
            Step::Installing(_) => Some(1),
            Step::Done(_) => Some(2),
            Step::CantStart(_) | Step::Closed | Step::Failed(_) => None,
        }
    }
}

/// `dir`, or an "Invid Desktop" folder inside it when it isn't one.
pub fn product_dir(dir: PathBuf) -> PathBuf {
    let named = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(PRODUCT));
    if named { dir } else { dir.join(PRODUCT) }
}

impl Render for Install {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_action) {
            let action = self.action.clone();
            window.defer(cx, move |window, cx| window.focus(&action, cx));
        }
        let meta = self
            .info
            .as_ref()
            .map(|info| card::meta(Some(info.download)));
        let done = matches!(self.step, Step::Done(_));
        let content = self.content(cx);
        card::page(
            card::card(self.title())
                .child(card::head(self.title(), meta))
                .child(card::steps("Install steps", STEPS, self.at(), done))
                .children(content),
        )
    }
}
