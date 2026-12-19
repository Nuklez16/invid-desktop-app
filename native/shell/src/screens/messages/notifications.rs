//! The title bar's notifications panel (`Notifications` in TitleBar.tsx,
//! `.notifications` in shell.css): website notifications, newest first,
//! loaded each time the panel opens or the unread count changes.
use super::model::{Messenger, fail, open_site};
use crate::theme::sp;
use crate::{
    assets, theme,
    ui::{Icon, Link, focus, popover_surface},
};
use gpui::{
    Context, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent, Render, SharedString,
    Task, Window, div, prelude::*, relative,
};
use invid_core::inbox::{Error, Notification, site_path};

pub struct Notifications {
    messenger: Entity<Messenger>,
    items: Option<Vec<Notification>>,
    error: Option<Error>,
    loaded_for: Option<(bool, u32)>,
    load: Option<Task<()>>,
    rows: Vec<FocusHandle>,
}

impl Notifications {
    pub fn new(messenger: Entity<Messenger>, cx: &mut Context<Self>) -> Self {
        cx.observe(&messenger, |this, _, cx| this.refresh(cx))
            .detach();
        let state = messenger.read(cx).state.clone();
        cx.observe(&state, |this, _, cx| this.refresh(cx)).detach();
        Self {
            messenger,
            items: None,
            error: None,
            loaded_for: None,
            load: None,
            rows: Vec::new(),
        }
    }

    /// Fixture rows for the preview.
    pub fn fixture(messenger: Entity<Messenger>, items: Vec<Notification>) -> Self {
        Self {
            messenger,
            items: Some(items),
            error: None,
            loaded_for: Some((true, 0)),
            load: None,
            rows: Vec::new(),
        }
    }

    /// Load when the panel opens, and again when the count changes while open.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let m = self.messenger.read(cx);
        let open = m.state.read(cx).notifications_open;
        let key = (open, m.summary.notifications);
        if !open {
            self.loaded_for = None;
            return;
        }
        if self.loaded_for == Some(key) {
            return;
        }
        self.loaded_for = Some(key);
        self.error = None;
        let Some(job) = m.inbox().map(|i| i.notifications()) else {
            return;
        };
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(items) => this.items = Some(items),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn activate(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(item) = self.items.iter_mut().flatten().find(|n| n.id == id) else {
            return;
        };
        if let Some(path) = item.link.as_deref().and_then(site_path) {
            open_site(&path, cx);
        }
        item.unread = false;
        cx.notify();
        let messenger = self.messenger.clone();
        if let Some(job) = messenger.read(cx).inbox().map(|i| i.open_notification(id)) {
            cx.spawn(async move |_, cx| {
                if job.await.is_ok() {
                    messenger.update(cx, |m, cx| m.refresh_summary(cx));
                }
            })
            .detach();
        }
    }

    fn read_all(&mut self, cx: &mut Context<Self>) {
        let messenger = self.messenger.clone();
        let Some(job) = messenger
            .read(cx)
            .inbox()
            .map(|i| i.read_all_notifications())
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(()) => {
                    for item in this.items.iter_mut().flatten() {
                        item.unread = false;
                    }
                    messenger.update(cx, |m, cx| m.refresh_summary(cx));
                    cx.notify();
                }
                Err(e) => fail("Couldn't mark notifications read", e, cx),
            });
        })
        .detach();
    }

    fn note(text: impl Into<SharedString>) -> impl IntoElement {
        div()
            .py(sp(24.))
            .px(sp(10.))
            .text_color(theme::TEXT_3)
            .text_size(theme::TEXT_CONTROL)
            .text_center()
            .child(text.into())
    }
}

impl Render for Notifications {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let unread = self.messenger.read(cx).summary.notifications > 0;
        let count = self.items.as_ref().map_or(0, Vec::len);
        while self.rows.len() < count {
            self.rows.push(cx.focus_handle().tab_stop(true));
        }
        let rows: Vec<_> = self
            .items
            .iter()
            .flatten()
            .zip(self.rows.clone())
            .enumerate()
            .map(|(i, (item, handle))| {
                let ring = focus::visible(&handle, window);
                let id = item.id;
                let icon = item
                    .icon
                    .clone()
                    .filter(|name| assets::has_icon(name))
                    .unwrap_or_else(|| "notifications".into());
                let text = item
                    .text
                    .clone()
                    .unwrap_or_else(|| "You have a new notification.".into());
                let when = item
                    .created_at
                    .map(invid_core::local_time::relative_time)
                    .unwrap_or_default();
                div()
                    .id(("notification", i))
                    .track_focus(&handle)
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(text.clone()))
                    .flex()
                    .items_start()
                    .gap(sp(12.))
                    .w_full()
                    .p(sp(10.))
                    .rounded(theme::RADIUS_CONTROL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::RAISED))
                    .when(ring, |d| d.bg(theme::RAISED))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(sp(32.))
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(theme::ACCENT_TINT)
                            .child(
                                Icon::new(icon)
                                    .size(sp(18.))
                                    .fill(true)
                                    .color(theme::ACCENT),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            // The panel is laid out at its content's size, so
                            // the text gets its width here to wrap: 380 less
                            // the list and row padding, the icon and the gaps.
                            .w(sp(if item.unread { 282. } else { 302. }))
                            .flex_col()
                            .gap(sp(2.))
                            .min_w_0()
                            .text_color(theme::TEXT_2)
                            .line_height(relative(1.45))
                            .child(
                                div()
                                    .w_full()
                                    .whitespace_normal()
                                    .text_size(theme::TEXT_BODY)
                                    .when(item.unread, |d| d.text_color(theme::TEXT))
                                    .child(text),
                            )
                            .child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(when),
                            ),
                    )
                    .when(item.unread, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .size(sp(8.))
                                .mt(sp(6.))
                                .rounded(theme::RADIUS_PILL)
                                .bg(theme::ACCENT),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(id, cx)))
                    .into_any_element()
            })
            .collect();
        let body = if let Some(error) = self.error {
            Self::note(crate::debug::error(
                cx,
                "Notifications could not be loaded.",
                format_args!("Inbox::Notifications: {error:?}"),
            ))
            .into_any_element()
        } else if self.items.is_none() {
            Self::note("Loading…").into_any_element()
        } else if count == 0 {
            Self::note("You're all caught up.").into_any_element()
        } else {
            div().w_full().children(rows).into_any_element()
        };
        popover_surface()
            .id("notifications-panel")
            .role(gpui::Role::Dialog)
            .aria_label("Notifications")
            .flex()
            .flex_col()
            .w(sp(380.))
            .overflow_hidden()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let step: isize = match e.keystroke.key.as_str() {
                    "down" => 1,
                    "up" => -1,
                    _ => return,
                };
                cx.stop_propagation();
                let n = this.rows.len().min(this.items.as_ref().map_or(0, Vec::len));
                if n == 0 {
                    return;
                }
                let at = this.rows.iter().position(|h| h.is_focused(window));
                let next = match at {
                    Some(i) => (i as isize + step).clamp(0, n as isize - 1) as usize,
                    None => 0,
                };
                window.focus(&this.rows[next], cx);
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(sp(12.))
                    .py(sp(12.))
                    .px(sp(16.))
                    .border_b_1()
                    .border_color(theme::BORDER)
                    .text_size(sp(16.))
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.3))
                    .child("Notifications")
                    .when(unread, |d| {
                        d.child(
                            Link::new("read-all", "Mark all read")
                                .on_click(cx.listener(|this, _, _, cx| this.read_all(cx))),
                        )
                    }),
            )
            .child(
                div()
                    .id("notifications-list")
                    .w_full()
                    .max_h(sp(380.))
                    .pt(sp(4.))
                    .px(sp(6.))
                    .pb(sp(6.))
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}
