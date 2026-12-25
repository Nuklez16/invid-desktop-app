//! The title bar (`TitleBar.tsx`, `window.tsx`, `.titlebar` in shell.css):
//! the brand, a drag area, the tools group with its badges, and the window
//! controls. Double-clicking the drag area maximises, unless the window has
//! a fixed size (setup's), which has no maximise button either.
//!
//! On Windows the system does the dragging and the buttons through
//! `window_control_area`. On Linux the app moves the window itself and draws
//! its own buttons, unless GPUI reports the system's own frame (X11 without
//! a compositor), where the buttons are left to that frame.
use crate::state::{AppState, ClosedToTray, Mode, StateEvent, VoiceSignal, close_to_tray};
use crate::theme;
use crate::theme::sp;
use crate::ui::{Icon, Popover, Spaced, ToolBadge, focus, popover::Placement, tooltip::tooltip};
use gpui::{
    AnyView, App, Context, Decorations, Entity, FontWeight, IntoElement, MouseButton, Render, Rgba,
    SharedString, Window, WindowControlArea, div, img, prelude::*,
};

pub struct TitleBar {
    state: Entity<AppState>,
    /// The notifications panel, supplied by the messages side.
    notifications: Option<AnyView>,
    /// Pressed on the drag area and not yet moved or released.
    pressed: bool,
}

impl TitleBar {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        cx.observe(&state, |_, _, cx| cx.notify()).detach();
        Self {
            state,
            notifications: None,
            pressed: false,
        }
    }

    pub fn set_notifications(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.notifications = Some(view);
        cx.notify();
    }

    fn tool(
        id: &'static str,
        icon: &'static str,
        label: &'static str,
        title: SharedString,
        lit: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Stateful<gpui::Div> {
        let handle = focus::handle(id, window, cx);
        let ring = focus::visible(&handle, window);
        div()
            .id(id)
            .group(id)
            .track_focus(&handle)
            .role(gpui::Role::Button)
            .aria_label(label)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size(theme::CONTROL)
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .when(lit, |d| d.bg(theme::RAISED))
            .hover(|s| s.bg(theme::RAISED))
            .tooltip(tooltip(title))
            .child(
                Icon::new(icon)
                    .color(if lit { theme::TEXT } else { theme::TEXT_2 })
                    .hover_color(id, theme::TEXT),
            )
            .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
    }

    fn tools(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let state = self.state.read(cx);
        if !state.signed_in {
            return None;
        }
        let (mode, unread, notes, voice, open) = (
            state.mode,
            state.messages_unread,
            state.notifications_unread,
            state.voice,
            state.notifications_open,
        );
        let messages = Self::tool(
            "tool-messages",
            "chat_bubble",
            "Messages",
            "Messages (Ctrl+1)".into(),
            mode == Mode::Messages,
            window,
            cx,
        )
        .when(unread > 0, |d| d.child(ToolBadge::new(unread)))
        .on_click(cx.listener(|bar, _, _, cx| {
            // As the brand does: back to the conversation list.
            bar.state.update(cx, |s, cx| {
                s.set_mode(Mode::Messages, cx);
                cx.emit(StateEvent::Home);
            })
        }));
        let voice_tool = voice.map(|signal| {
            let status = match signal {
                VoiceSignal::Lost => " · connection lost",
                VoiceSignal::Offline => " · waiting for internet",
                VoiceSignal::Waiting => " · connecting",
                _ => "",
            };
            let title: SharedString = match signal {
                VoiceSignal::Mentions(n) => format!(
                    "Voice (Ctrl+2): {n} unread {}",
                    if n == 1 { "mention" } else { "mentions" }
                )
                .into(),
                _ => format!("Voice (Ctrl+2){status}").into(),
            };
            let dot: Option<Rgba> = match signal {
                VoiceSignal::Connected => Some(theme::ONLINE),
                VoiceSignal::Waiting => Some(theme::WARN),
                VoiceSignal::Offline => Some(theme::TEXT_3),
                VoiceSignal::Lost => Some(theme::DANGER_TEXT),
                VoiceSignal::Idle | VoiceSignal::Mentions(_) => None,
            };
            Self::tool(
                "tool-voice",
                "lan",
                "Voice",
                title,
                mode == Mode::Voice,
                window,
                cx,
            )
            .map(|d| match signal {
                VoiceSignal::Mentions(n) => d.child(ToolBadge::new(n)),
                _ => d.children(dot.map(|colour| {
                    div()
                        .absolute()
                        .top(sp(5.))
                        .right(sp(5.))
                        .size(sp(12.))
                        .border_2()
                        .border_color(theme::SUNKEN)
                        .rounded(theme::RADIUS_PILL)
                        .bg(colour)
                })),
            })
            .on_click(cx.listener(|bar, _, _, cx| {
                bar.state.update(cx, |s, cx| s.set_mode(Mode::Voice, cx))
            }))
        });
        let bell = Self::tool(
            "tool-notifications",
            "notifications",
            "Notifications",
            "Notifications".into(),
            open,
            window,
            cx,
        )
        .aria_expanded(open)
        .when(notes > 0, |d| d.child(ToolBadge::new(notes)))
        .on_click(cx.listener(|bar, _, _, cx| {
            bar.state.update(cx, |s, cx| {
                s.notifications_open = !s.notifications_open;
                cx.notify();
            })
        }));
        let close_state = self.state.clone();
        let panel = self.notifications.clone();
        let bell = Popover::new("notifications", open, bell, move |_, cx| {
            close_state.update(cx, |s, cx| {
                s.notifications_open = false;
                cx.notify();
            })
        })
        .placement(Placement::BelowEnd)
        .gap(sp(13.))
        .shift(sp(8.))
        .when_some(panel, |p, panel| p.content(panel));
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(sp(2.))
                .p(sp(3.))
                .border_1()
                .border_color(theme::BORDER)
                .rounded(theme::RADIUS_CONTROL)
                .bg(theme::SUNKEN)
                .child(messages)
                .children(voice_tool)
                .child(bell),
        )
    }
}

/// One of the window buttons: 36x36, a 10px line drawing.
fn window_button(
    id: &'static str,
    icon: &'static str,
    label: &'static str,
    area: WindowControlArea,
    close: bool,
) -> gpui::Stateful<gpui::Div> {
    let hover_bg = if close { theme::ACCENT } else { theme::RAISED };
    let hover_fg = if close { theme::WHITE } else { theme::TEXT };
    div()
        .id(id)
        .group(id)
        .role(gpui::Role::Button)
        .aria_label(label)
        .flex()
        .items_center()
        .justify_center()
        .size(theme::CONTROL)
        .rounded(theme::RADIUS_CONTROL)
        .hover(move |s| s.bg(hover_bg))
        .when(!close, |d| d.tooltip(tooltip(label)))
        .map(|d| {
            if cfg!(windows) {
                d.window_control_area(area)
            } else {
                d.cursor_pointer()
            }
        })
        .child(
            Icon::new(icon)
                .size(sp(10.))
                .color(theme::TEXT_2)
                .hover_color(id, hover_fg),
        )
}

/// The close button while the window refuses to close (`:disabled`).
fn refused_close(title: Option<SharedString>) -> gpui::Stateful<gpui::Div> {
    div()
        .id("close")
        .role(gpui::Role::Button)
        .aria_label("Close")
        .flex()
        .items_center()
        .justify_center()
        .size(theme::CONTROL)
        .rounded(theme::RADIUS_CONTROL)
        .cursor(gpui::CursorStyle::OperationNotAllowed)
        .when_some(title, |d, title| d.tooltip(tooltip(title)))
        .child(
            Icon::new("window_close")
                .size(sp(10.))
                .color(theme::DISABLED),
        )
}

/// Minimise, maximise (only for a window that can be resized) and close.
fn window_controls(
    refused: bool,
    tray: bool,
    wait: Option<SharedString>,
    window: &Window,
    cx: &mut Context<TitleBar>,
) -> impl IntoElement + use<> {
    let linux = !cfg!(windows);
    let close = if refused {
        refused_close(wait)
    } else {
        window_button(
            "close",
            "window_close",
            "Close",
            WindowControlArea::Close,
            true,
        )
        .when(tray, |d| d.tooltip(tooltip("Close to tray")))
        .when(linux, |d| {
            d.on_click(cx.listener(move |bar, _, window, cx| {
                let refused = bar
                    .state
                    .read(cx)
                    .may_close
                    .as_ref()
                    .is_some_and(|may| !may.get());
                if refused {
                    return;
                }
                if tray {
                    cx.set_global(ClosedToTray);
                    window.minimize_window();
                } else {
                    window.remove_window();
                }
            }))
        })
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(sp(2.))
        .pr(sp(14.))
        .child(
            window_button(
                "minimise",
                "window_minimise",
                if cfg!(windows) && tray {
                    "Minimise to tray"
                } else {
                    "Minimise"
                },
                WindowControlArea::Min,
                false,
            )
            .when(linux, |d| {
                d.on_click(|_, window, _| window.minimize_window())
            }),
        )
        .when(window.is_resizable(), |d| {
            d.child(
                window_button(
                    "maximise",
                    "window_maximise",
                    "Maximise",
                    WindowControlArea::Max,
                    false,
                )
                .when(linux, |d| d.on_click(|_, window, _| window.zoom_window())),
            )
        })
        .child(close)
}

/// `BrandMark` from window.tsx: logo, wordmark and Beta tag.
pub fn brand() -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(sp(12.))
        .child(
            img(crate::ui::images::logo(36.))
                .h(sp(36.))
                .w(sp(36. * 900. / 903.)),
        )
        .child(
            Spaced::new("Invid.au")
                .uppercase()
                .font(theme::brand_font())
                .brand_subpixel()
                .size(sp(18.))
                .line_height(sp(18.))
                .tracking(0.1),
        )
        .child(
            div()
                .flex()
                .items_center()
                .h(sp(20.))
                .px(sp(8.))
                .border_1()
                .border_color(theme::CONTROL_BORDER)
                .rounded(theme::RADIUS_CONTROL)
                .child(
                    Spaced::new("Beta")
                        .uppercase()
                        .weight(FontWeight::SEMIBOLD)
                        .size(theme::TEXT_OVERLINE)
                        .line_height(theme::TEXT_OVERLINE)
                        .tracking(0.1)
                        .color(theme::TEXT_2),
                ),
        )
}

impl TitleBar {
    /// Part of the bar that moves the window, and maximises it on a double click.
    fn drag_area(
        &self,
        id: &'static str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div().id(id).h_full().map(|d| {
            if cfg!(windows) {
                d.window_control_area(WindowControlArea::Drag)
            } else {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|bar, _, _, _| bar.pressed = true),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|bar, _, _, _| bar.pressed = false),
                )
                .on_mouse_move(cx.listener(|bar, _, window, _| {
                    if std::mem::take(&mut bar.pressed) {
                        window.start_window_move();
                    }
                }))
                .on_click(|event, window, _| {
                    if event.click_count() == 2 && window.is_resizable() {
                        window.zoom_window();
                    }
                })
            }
        })
    }
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let own_buttons = cfg!(windows)
            || self.state.read(cx).force_window_controls
            || matches!(window.window_decorations(), Decorations::Client { .. });
        let state = self.state.read(cx);
        let refused = state.may_close.as_ref().is_some_and(|may| !may.get());
        let wait = state.close_wait.clone();
        // A window with its own rule (the update card) closes for good.
        let tray = state.may_close.is_none() && close_to_tray(cx);
        let tools = self.tools(window, cx);
        let tools = tools.map(|tools| {
            div()
                .flex()
                .flex_none()
                .h_full()
                .items_center()
                .child(tools)
                .child(
                    self.drag_area("titlebar-drag-end", window, cx)
                        .w(sp(32.))
                        .flex_none(),
                )
        });
        div()
            .id("titlebar")
            .role(gpui::Role::Navigation)
            .aria_label("Main")
            .flex()
            .flex_none()
            .items_center()
            .h(theme::NAV_HEIGHT)
            .pl(sp(24.))
            .border_b_1()
            .border_color(theme::BORDER)
            .bg(theme::CANVAS)
            .child(
                div()
                    .id("brand")
                    .role(gpui::Role::Button)
                    .aria_label("Invid.au home")
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .on_click(cx.listener(|bar, _, _, cx| {
                        bar.state.update(cx, |s, cx| {
                            s.set_mode(Mode::Messages, cx);
                            cx.emit(StateEvent::Home);
                        })
                    }))
                    .child(brand()),
            )
            .child(
                self.drag_area("titlebar-drag", window, cx)
                    .flex_1()
                    .pl(sp(32.))
                    .when(tools.is_some(), |d| d.pr(sp(32.))),
            )
            .children(tools)
            .when(own_buttons, |d| {
                d.child(window_controls(refused, tray, wait, window, cx))
            })
            .when(!own_buttons, |d| d.pr(sp(14.)))
    }
}
