//! Uninstalling, made from the setup card's parts: a question, progress,
//! then done or failed. The person's profile always stays.
use super::{Frame, card, work};
use crate::{Engine, Progress};
use gpui::{AnyElement, Context, FocusHandle, IntoElement, Render, Window, prelude::*};
use invid_shell::ui::Button;
use std::sync::Arc;

const STEPS: [&str; 3] = ["Confirm", "Uninstall", "Finish"];
const KEPT: &str = "Your sign-in, messages and settings on this computer are kept.";

#[derive(Clone, Debug, PartialEq)]
pub enum UninstallStep {
    Question,
    Removing(Progress),
    Done,
    Failed(String),
}

pub struct Uninstall {
    engine: Arc<dyn Engine>,
    frame: Frame,
    step: UninstallStep,
    action: FocusHandle,
    focus_action: bool,
}

impl Uninstall {
    pub fn new(engine: Arc<dyn Engine>, frame: Frame, cx: &mut Context<Self>) -> Self {
        Self {
            engine,
            frame,
            step: UninstallStep::Question,
            action: cx.focus_handle(),
            focus_action: false,
        }
    }

    pub fn step(&self) -> &UninstallStep {
        &self.step
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.step == UninstallStep::Question {
            self.frame.finish(1, cx);
        }
    }

    pub fn uninstall(&mut self, cx: &mut Context<Self>) {
        if self.step != UninstallStep::Question {
            return;
        }
        self.step = UninstallStep::Removing(Progress::default());
        self.frame.busy(true, cx);
        cx.notify();
        let engine = self.engine.clone();
        work(
            cx,
            move |progress| engine.uninstall(progress),
            |view, progress, cx| {
                if let UninstallStep::Removing(shown) = &mut view.step
                    && progress.percent >= shown.percent
                {
                    *shown = progress;
                    cx.notify();
                }
            },
            |view, result, cx| {
                let step = match result {
                    Ok(()) => {
                        view.frame.exit_with(0);
                        UninstallStep::Done
                    }
                    Err(stop) => {
                        view.frame.exit_with(stop.code);
                        UninstallStep::Failed(stop.message)
                    }
                };
                view.frame.busy(false, cx);
                view.step = step;
                view.focus_action = true;
                cx.notify();
            },
        );
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.frame.finish(self.frame.exit.get(), cx);
    }

    fn content(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let close = || {
            Button::new("close", "Close")
                .track_focus(&self.action)
                .on_click(cx.listener(|view, _, _, cx| view.close(cx)))
                .into_any_element()
        };
        match &self.step {
            UninstallStep::Question => vec![
                card::body()
                    .child(card::intro(
                        "This removes Invid Desktop, its shortcuts and its start-up entry from this computer.",
                    ))
                    .child(card::note(KEPT))
                    .into_any_element(),
                card::foot(
                    None,
                    vec![
                        Button::new("cancel", "Cancel")
                            .ghost()
                            .on_click(cx.listener(|view, _, _, cx| view.cancel(cx)))
                            .into_any_element(),
                        Button::new("uninstall", "Uninstall")
                            .icon("delete")
                            .danger(true)
                            .track_focus(&self.action)
                            .on_click(cx.listener(|view, _, _, cx| view.uninstall(cx)))
                            .into_any_element(),
                    ],
                )
                .into_any_element(),
            ],
            UninstallStep::Removing(progress) => vec![
                card::progress(
                    "Uninstalling Invid Desktop",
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
            UninstallStep::Done => vec![
                card::outcome(
                    card::Tone::Success,
                    "check",
                    "Invid Desktop is uninstalled",
                    KEPT,
                    None,
                )
                .into_any_element(),
                card::foot(None, vec![close()]).into_any_element(),
            ],
            UninstallStep::Failed(message) => vec![
                card::outcome(
                    card::Tone::Danger,
                    "error",
                    "Uninstall couldn't finish",
                    message.clone(),
                    None,
                )
                .into_any_element(),
                card::foot(None, vec![close()]).into_any_element(),
            ],
        }
    }
}

impl Render for Uninstall {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_action) {
            let action = self.action.clone();
            window.defer(cx, move |window, cx| window.focus(&action, cx));
        }
        let (title, at) = match self.step {
            UninstallStep::Question => ("Uninstall Invid Desktop", Some(0)),
            UninstallStep::Removing(_) => ("Uninstall Invid Desktop", Some(1)),
            UninstallStep::Done => ("Uninstall complete", Some(2)),
            UninstallStep::Failed(_) => ("Uninstall Invid Desktop", None),
        };
        let done = self.step == UninstallStep::Done;
        let content = self.content(cx);
        card::page(
            card::card(title)
                .child(card::head(title, Some(card::meta(None))))
                .child(card::steps("Uninstall steps", STEPS, at, done))
                .children(content),
        )
    }
}
