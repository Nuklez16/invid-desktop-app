//! An update started by the app's updater, in the app's start-up card so it
//! looks like the same window carrying on: no questions, only progress. It
//! closes by itself once done; a failure waits for Close.
use super::{Frame, call, work};
use crate::{Engine, Options, Progress, Stop, VERSION};
use gpui::{Context, FocusHandle, IntoElement, Render, SharedString, Window, div, prelude::*};
use invid_shell::{
    screens::boot::{self, Indicator},
    ui::Button,
};
use std::sync::Arc;

pub struct Update {
    engine: Arc<dyn Engine>,
    frame: Frame,
    /// The installed version, once known.
    from: Option<String>,
    percent: u8,
    failed: Option<String>,
    close: FocusHandle,
}

impl Update {
    pub fn new(engine: Arc<dyn Engine>, frame: Frame, cx: &mut Context<Self>) -> Self {
        frame.busy(true, cx);
        let view = Self {
            engine: engine.clone(),
            frame,
            from: None,
            percent: 0,
            failed: None,
            close: cx.focus_handle(),
        };
        call(
            cx,
            move || engine.info(),
            |view: &mut Self, info, cx| match info {
                Ok(info) => {
                    // The engine keeps the person's own choices on an update;
                    // only the folder comes from here.
                    let dir = match info.existing {
                        Some(existing) => {
                            view.from = Some(existing.version);
                            existing.dir
                        }
                        None => info.default_dir,
                    };
                    cx.notify();
                    view.install(
                        Options {
                            dir,
                            startup: false,
                            shortcut: false,
                        },
                        cx,
                    );
                }
                Err(stop) => view.fail(stop, cx),
            },
        );
        view
    }

    pub fn failed(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    fn install(&mut self, options: Options, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        work(
            cx,
            move |progress| engine.install(&options, progress),
            |view, progress: Progress, cx| {
                view.percent = view.percent.max(progress.percent.min(100));
                cx.notify();
            },
            |view, result, cx| match result {
                Ok(_) => {
                    view.percent = 100;
                    view.frame.finish(0, cx);
                }
                Err(stop) => view.fail(stop, cx),
            },
        );
    }

    fn fail(&mut self, stop: Stop, cx: &mut Context<Self>) {
        self.frame.exit_with(stop.code);
        self.frame.busy(false, cx);
        self.failed = Some(stop.message);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.failed.is_some() {
            self.frame.finish(self.frame.exit.get(), cx);
        }
    }
}

impl Render for Update {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let version = format!("v{VERSION}");
        let card = match &self.failed {
            Some(message) => {
                if !self.close.contains_focused(window, cx) {
                    let close = self.close.clone();
                    window.defer(cx, move |window, cx| window.focus(&close, cx));
                }
                boot::card_for(
                    version,
                    "Couldn’t install the update",
                    SharedString::from(message.clone()),
                    Indicator::Failed("error"),
                    vec![
                        Button::new("close-update", "Close")
                            .primary()
                            .block()
                            .track_focus(&self.close)
                            .on_click(cx.listener(|view, _, _, cx| view.close(cx)))
                            .into_any_element(),
                    ],
                )
                .into_any_element()
            }
            None => {
                let sub = match &self.from {
                    Some(from) => format!("v{from} → v{VERSION}"),
                    None => version.clone(),
                };
                boot::card_for(
                    version,
                    "Installing update",
                    sub,
                    Indicator::Progress(f32::from(self.percent) / 100.),
                    Vec::new(),
                )
                .into_any_element()
            }
        };
        div().flex().flex_1().size_full().child(card)
    }
}
