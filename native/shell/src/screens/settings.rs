//! The Settings dialog (`Settings.tsx`, `.vsettings` in voice/settings.css):
//! a tab list on the left and the chosen tab's panel. Each side registers
//! its own tabs: Messages here, the seven voice tabs in
//! `screens/voice/settings.rs`, and Advanced (what 1.0.0 did not have) from
//! the app. A tab nobody registered is not shown.
use crate::theme::sp;
use crate::{
    theme,
    ui::{Button, Dialog, Icon, focus},
};
use gpui::{
    AnyElement, App, Context, FocusHandle, FontWeight, Global, IntoElement, KeyDownEvent, Render,
    SharedString, Window, div, prelude::*, relative,
};
use std::rc::Rc;

/// 1.0.0's tabs in order, with Overlay among them, then Advanced.
pub const ORDER: [(&str, &str, &str); 9] = [
    ("messages", "Messages", "chat_bubble"),
    ("devices", "Devices", "devices"),
    ("audio", "Voice audio", "mic"),
    ("sounds", "Voice sounds", "music_note"),
    ("hotkeys", "Hotkeys", "keyboard"),
    ("overlay", "Overlay", "sports_esports"),
    ("away", "Away", "schedule"),
    ("notifications", "Notifications", "notifications"),
    ("advanced", "Advanced", "tune"),
];

/// The rest of the Devices tab, under the account's devices: this person's
/// keys on the voice server on screen. Each half shows without the other.
pub const SERVER_KEYS: &str = "server-keys";

/// The panels a tab is made of, in order.
fn parts(tab: &str) -> [&str; 2] {
    [tab, if tab == "devices" { SERVER_KEYS } else { "" }]
}

/// Draws a tab's panel under its title.
pub type Panel = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// The registered panels by tab id.
#[derive(Default, Clone)]
pub struct Tabs(pub Vec<(&'static str, Panel)>);

impl Global for Tabs {}

/// Add (or replace) the panel for one of the tabs in [`ORDER`], or
/// [`SERVER_KEYS`].
pub fn register(id: &'static str, panel: Panel, cx: &mut App) {
    let tabs = cx.default_global::<Tabs>();
    tabs.0.retain(|(t, _)| *t != id);
    tabs.0.push((id, panel));
}

/// A tab asked for by a tab's own control (Voice audio's "Change in
/// Hotkeys"): the open dialog switches to it when it next draws.
#[derive(Default)]
struct Requested(Option<&'static str>);

impl Global for Requested {}

/// Switches the open Settings dialog to tab `id`.
pub fn request_tab(id: &'static str, cx: &mut App) {
    cx.set_global(Requested(Some(id)));
    cx.refresh_windows();
}

/// A tab to open Settings on, asked for from outside the dialog.
#[derive(Default)]
struct Asked(Option<&'static str>);

impl Global for Asked {}

/// Opens Settings on tab `id`, from anywhere in the app.
pub fn open_at(id: &'static str, cx: &mut App) {
    cx.set_global(Asked(Some(id)));
}

/// Runs `open` with the tab each time `open_at` is called.
pub fn on_open_at<T: 'static>(
    cx: &mut Context<T>,
    open: impl Fn(&mut T, &'static str, &mut Context<T>) + 'static,
) -> gpui::Subscription {
    cx.default_global::<Asked>();
    cx.observe_global::<Asked>(move |this, cx| {
        if let Some(tab) = cx.global::<Asked>().0 {
            cx.set_global(Asked(None));
            open(this, tab, cx);
        }
    })
}

pub fn unregister(id: &'static str, cx: &mut App) {
    cx.default_global::<Tabs>().0.retain(|(t, _)| *t != id);
}

/// Counts each time a tab comes into view, so a panel with something to
/// fetch does it then and not on every draw.
#[derive(Default)]
struct Shown(u64);

impl Global for Shown {}

/// Changes when the tab being drawn has just come into view.
pub fn showing(cx: &App) -> u64 {
    cx.try_global::<Shown>().map_or(0, |s| s.0)
}

/// The tabs that have a panel, in 1.0.0's order.
pub fn shown(cx: &App) -> Vec<(&'static str, &'static str, &'static str)> {
    let tabs = cx.try_global::<Tabs>();
    ORDER
        .iter()
        .filter(|(id, ..)| tabs.is_some_and(|t| t.0.iter().any(|(r, _)| parts(id).contains(r))))
        .copied()
        .collect()
}

/// `.vsettings__group`: a legend, 8px, then its rows 12px apart.
pub fn group(legend: &'static str, rows: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .child(
            div().mb(sp(8.)).child(
                crate::ui::Spaced::new(legend)
                    .uppercase()
                    .tracking(0.06)
                    .size(sp(12.))
                    .weight(FontWeight::BOLD)
                    .color(theme::TEXT_3),
            ),
        )
        .child(div().flex().flex_col().w_full().gap(sp(12.)).children(rows))
        .into_any_element()
}

/// A row of a column of tabs: this dialog's, and the server settings page's.
pub fn tab_row(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    icon: &'static str,
    active: bool,
    handle: &FocusHandle,
    window: &Window,
) -> gpui::Stateful<gpui::Div> {
    let colour = if active { theme::TEXT } else { theme::TEXT_2 };
    div()
        .id(id)
        .track_focus(handle)
        .role(gpui::Role::Tab)
        .aria_label(label)
        .aria_selected(active)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(sp(10.))
        .min_w_0()
        .min_h(theme::CONTROL)
        .px(sp(10.))
        .rounded(theme::RADIUS_CONTROL)
        .text_color(colour)
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(active, |d| d.bg(theme::RAISED))
        .hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
        .child(Icon::new(icon).size(sp(18.)).color(colour))
        .child(div().min_w_0().truncate().child(label))
        .when(focus::visible(handle, window), |d| {
            d.child(focus::ring(theme::RADIUS_CONTROL))
        })
}

/// Where a key pressed on tab `at` of `n` leads, if it moves among them.
pub fn tab_step(key: &str, at: usize, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    Some(match key {
        "down" | "right" => (at + 1) % n,
        "up" | "left" => (at + n - 1) % n,
        "home" => 0,
        "end" => n - 1,
        _ => return None,
    })
}

pub struct Settings {
    tab: &'static str,
    /// The tab last drawn.
    drawn: &'static str,
    /// The open tab's scrolling, with the gutter 1.0.0 kept for its bar.
    scroll: gpui::ScrollHandle,
    tabs: Vec<FocusHandle>,
    on_close: crate::ui::Handler,
}

impl Settings {
    /// Opens on `tab`, or Messages where that tab is not shown.
    pub fn new(
        tab: &'static str,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> Self {
        let shown = shown(cx);
        let tab = if shown.iter().any(|(id, ..)| *id == tab) {
            tab
        } else {
            "messages"
        };
        Self {
            tab,
            drawn: "",
            scroll: gpui::ScrollHandle::new(),
            tabs: Vec::new(),
            on_close: Rc::new(on_close),
        }
    }

    pub fn tab(&self) -> &'static str {
        self.tab
    }

    /// The open tab's scrolling (previews start part way down).
    pub fn scroll(&self) -> &gpui::ScrollHandle {
        &self.scroll
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = shown(cx);
        if let Some(id) = cx.try_global::<Requested>().and_then(|r| r.0) {
            cx.set_global(Requested(None));
            if shown.iter().any(|(t, ..)| *t == id) {
                self.tab = id;
                self.scroll
                    .set_offset(gpui::point(gpui::px(0.), gpui::px(0.)));
            }
        }
        while self.tabs.len() < shown.len() {
            self.tabs.push(cx.focus_handle().tab_stop(true));
        }
        let at = shown
            .iter()
            .position(|(id, ..)| *id == self.tab)
            .unwrap_or(0);
        let (_, label, _) = shown.get(at).copied().unwrap_or(ORDER[0]);
        if self.drawn != self.tab {
            self.drawn = self.tab;
            cx.default_global::<Shown>().0 += 1;
        }
        let tabs = cx.try_global::<Tabs>().cloned().unwrap_or_default();
        let body: Vec<AnyElement> = (parts(self.tab).iter())
            .filter_map(|part| tabs.0.iter().find(|(id, _)| id == part))
            .map(|(_, panel)| panel(window, cx))
            .collect();
        let tabs = div()
            .id("settings-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Settings sections")
            .flex()
            .flex_col()
            .flex_none()
            .gap(sp(2.))
            .w(sp(180.))
            .min_w_0()
            .py(sp(12.))
            .px(sp(8.))
            .border_r_1()
            .border_color(theme::BORDER)
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, window, cx| {
                let n = s.tabs.len().min(shown_len(cx));
                let Some(next) = tab_step(&e.keystroke.key, at, n) else {
                    return;
                };
                cx.stop_propagation();
                s.tab = shown_ids(cx)[next];
                window.focus(&s.tabs[next], cx);
                cx.notify();
            }))
            .children(shown.iter().enumerate().map(|(n, (id, label, icon))| {
                let id = *id;
                let row = SharedString::from(format!("settings-tab-{id}"));
                tab_row(row, label, icon, n == at, &self.tabs[n], window).on_click(cx.listener(
                    move |s, _, _, cx| {
                        s.tab = id;
                        cx.notify();
                    },
                ))
            }));
        // `.vsettings__panel`: 20px 14px 24px 24px inside a stable
        // scrollbar gutter (15px as Chromium kept it, the bar 10px of it);
        // its blocks keep their height and scroll.
        let panel = div()
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                div()
                    .id("settings-panel")
                    .role(gpui::Role::TabPanel)
                    .aria_label(label)
                    .track_scroll(&self.scroll)
                    .size_full()
                    .pt(sp(20.))
                    .pr(sp(29.))
                    .pb(sp(24.))
                    .pl(sp(24.))
                    .overflow_y_scroll()
                    .line_height(relative(theme::LINE_HEIGHT))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap(sp(24.))
                            .child(
                                div()
                                    .text_size(sp(16.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(label),
                            )
                            .children(body),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(sp(3.))
                    .w(sp(10.))
                    .child(crate::ui::Scrollbar::new("settings-panel-bar", &self.scroll).wide()),
            );
        let close = self.on_close.clone();
        let done = self.on_close.clone();
        let autofocus = self.tabs.get(at).cloned();
        let mut dialog = Dialog::new("settings", "Settings", move |w, cx| close(w, cx))
            .width(sp(820.))
            .framed(sp(640.))
            .child(div().flex().size_full().min_h_0().child(tabs).child(panel))
            .footer(
                div()
                    .mr_auto()
                    .text_size(sp(12.))
                    .text_color(theme::TEXT_3)
                    .child("Changes save as you make them."),
            )
            .footer(
                Button::new("settings-done", "Done")
                    .primary()
                    .on_click(move |_, w, cx| done(w, cx)),
            );
        if let Some(handle) = &autofocus {
            dialog = dialog.autofocus(handle);
        }
        dialog
    }
}

fn shown_len(cx: &App) -> usize {
    shown(cx).len()
}

fn shown_ids(cx: &App) -> Vec<&'static str> {
    shown(cx).into_iter().map(|(id, ..)| id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn devices_shows_with_either_half_and_opens_from_elsewhere(cx: &mut TestAppContext) {
        let empty = || -> Panel { Rc::new(|_, _| gpui::Empty.into_any_element()) };
        let ids = |cx: &mut TestAppContext| cx.update(|cx| shown_ids(cx));
        // Signed out, a voice server's keys are still there.
        cx.update(|cx| register(SERVER_KEYS, empty(), cx));
        assert_eq!(ids(cx), ["devices"]);
        cx.update(|cx| register("devices", empty(), cx));
        assert_eq!(ids(cx), ["devices"]);
        cx.update(|cx| {
            unregister("devices", cx);
            unregister(SERVER_KEYS, cx);
        });
        assert!(ids(cx).is_empty());

        struct Holder(Vec<&'static str>);
        let holder = cx.new(|cx| {
            on_open_at(cx, |h: &mut Holder, tab, _| h.0.push(tab)).detach();
            Holder(Vec::new())
        });
        for _ in 0..2 {
            cx.update(|cx| open_at("devices", cx));
            cx.run_until_parked();
        }
        holder.read_with(cx, |h, _| assert_eq!(h.0, ["devices", "devices"]));
    }
}
