//! Toasts from toast.tsx: one at a time under the title bar's right end, for
//! five seconds (eight when it has a button). The region stays in the
//! accessibility tree so each new toast is announced.
use crate::theme::sp;
use crate::theme::{self, Z};
use crate::ui::icon::Icon;
use gpui::{
    AnyElement, App, FontWeight, Global, IntoElement, SharedString, Task, Window, anchored,
    deferred, div, point, prelude::*, relative,
};
use std::{rc::Rc, time::Duration};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastKind {
    #[default]
    Info,
    Danger,
    Success,
}

#[derive(Clone)]
pub struct ToastAction {
    pub label: SharedString,
    pub run: crate::ui::Handler,
}

#[derive(Clone)]
pub struct Toast {
    pub title: SharedString,
    pub message: SharedString,
    pub kind: ToastKind,
    pub action: Option<ToastAction>,
}

impl Toast {
    pub fn info(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            kind: ToastKind::Info,
            action: None,
        }
    }

    pub fn danger(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            kind: ToastKind::Danger,
            ..Self::info(title, message)
        }
    }

    /// Something finished, such as an upload, with an optional button.
    pub fn done(title: impl Into<SharedString>, message: impl Into<SharedString>) -> Self {
        Self {
            kind: ToastKind::Success,
            ..Self::info(title, message)
        }
    }

    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.action = Some(ToastAction {
            label: label.into(),
            run: Rc::new(run),
        });
        self
    }
}

#[derive(Default)]
struct Toasts {
    current: Option<(u64, Toast)>,
    next: u64,
    timer: Option<Task<()>>,
}

impl Global for Toasts {}

/// Shows a toast, replacing the current one.
pub fn show(toast: Toast, cx: &mut App) {
    let wait = if toast.action.is_some() { 8 } else { 5 };
    let state = cx.default_global::<Toasts>();
    state.next += 1;
    let id = state.next;
    state.current = Some((id, toast));
    let timer = cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_secs(wait))
            .await;
        cx.update(|cx| dismiss_if(id, cx));
    });
    cx.global_mut::<Toasts>().timer = Some(timer);
    cx.refresh_windows();
}

fn dismiss_if(id: u64, cx: &mut App) {
    let state = cx.default_global::<Toasts>();
    if state
        .current
        .as_ref()
        .is_some_and(|(current, _)| *current == id)
    {
        state.current = None;
        state.timer = None;
        cx.refresh_windows();
    }
}

/// The toast showing now, for tests.
#[cfg(test)]
pub fn showing(cx: &App) -> Option<Toast> {
    cx.try_global::<Toasts>()
        .and_then(|t| t.current.as_ref())
        .map(|(_, toast)| toast.clone())
}

pub fn dismiss(cx: &mut App) {
    if let Some(id) = cx
        .try_global::<Toasts>()
        .and_then(|t| t.current.as_ref())
        .map(|(id, _)| *id)
    {
        dismiss_if(id, cx);
    }
}

/// From the window's bottom to a toast: the message box, 62px with the space
/// under it, and 12px more.
const OVER_BOX: f32 = 74.;

/// The toast region, drawn by the root view over everything.
pub fn render_host(window: &mut Window, cx: &mut App) -> AnyElement {
    let current = cx.try_global::<Toasts>().and_then(|t| t.current.clone());
    let width = window.viewport_size().width;
    let region =
        div()
            .id("toast-region")
            .role(gpui::Role::Status)
            .when_some(current, |d, (id, toast)| {
                let (icon, colour) = match toast.kind {
                    ToastKind::Info => ("info", theme::INFO),
                    ToastKind::Danger => ("error", theme::DANGER_TEXT),
                    ToastKind::Success => ("check_circle", theme::ONLINE),
                };
                d.aria_label(toast.title.clone()).child(
                    div()
                        .debug_selector(|| "toast".into())
                        .relative()
                        .child(super::cover::cover(theme::RADIUS_PANEL))
                        .flex()
                        .items_start()
                        .gap(sp(12.))
                        .max_w(sp(380.))
                        .py(sp(14.))
                        .px(sp(16.))
                        .border_1()
                        .border_color(theme::CONTROL_BORDER)
                        .rounded(theme::RADIUS_PANEL)
                        .bg(theme::RAISED)
                        .shadow(theme::shadow_pop())
                        .child(Icon::new(icon).color(colour))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(sp(2.))
                                .min_w_0()
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_2)
                                .child(
                                    div()
                                        .text_color(theme::TEXT)
                                        .text_size(theme::TEXT_BODY)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(toast.title.clone()),
                                )
                                .when(!toast.message.is_empty(), |d| {
                                    d.child(toast.message.clone())
                                })
                                .when_some(toast.action.clone(), |d, action| {
                                    d.child(
                                        div()
                                            .id("toast-action")
                                            .role(gpui::Role::Button)
                                            .tab_index(0)
                                            .mt(sp(6.))
                                            .self_start()
                                            .px(sp(10.))
                                            .py(sp(4.))
                                            .border_1()
                                            .border_color(theme::CONTROL_BORDER)
                                            .rounded(theme::RADIUS_CONTROL)
                                            .bg(theme::SURFACE)
                                            .text_color(theme::TEXT)
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .cursor_pointer()
                                            .hover(|s| s.bg(theme::CONTROL_HOVER))
                                            .focus_visible(|s| s.bg(theme::CONTROL_HOVER))
                                            .on_click(move |_, window, cx| {
                                                (action.run)(window, cx);
                                                dismiss_if(id, cx);
                                            })
                                            .child(action.label.clone()),
                                    )
                                }),
                        ),
                )
            });
    // Over the message box, clear of the headers and their menus. A dialog
    // has its buttons at the bottom, so there it stays at the top.
    let dialog =
        super::layers::highest(window, cx).is_some_and(|z| z.priority() >= Z::Dialog.priority());
    let (y, anchor) = if dialog {
        let under_bar = theme::design(theme::NAV_HEIGHT) + 12.;
        (theme::scaled(under_bar, window), gpui::Anchor::TopRight)
    } else {
        let over_box = window.viewport_size().height - theme::scaled(OVER_BOX, window);
        (over_box, gpui::Anchor::BottomRight)
    };
    deferred(
        anchored()
            .position(point(width - theme::scaled(16., window), y))
            .anchor(anchor)
            .child(region.line_height(relative(theme::LINE_HEIGHT))),
    )
    .priority(Z::Toast.priority())
    .into_any_element()
}
