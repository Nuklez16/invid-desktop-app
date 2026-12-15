//! Account status and Invid.au presence. The service chooses the idle timeout.
use super::{Prompt, ServerList, Step};
use crate::focus::KeyboardButton as _;
use gpui::{Context, IntoElement, Task, div, prelude::*, rgb};
use invid_core::account::User;
use std::time::{Duration, Instant};

pub struct Identity {
    pub menu: bool,
    user: Option<User>,
    input: Instant,
    poll: Option<Task<()>>,
}
impl Default for Identity {
    fn default() -> Self {
        Self {
            menu: false,
            user: None,
            input: Instant::now(),
            poll: None,
        }
    }
}

fn due(idle: Duration, last: Option<(Duration, bool)>) -> Option<bool> {
    if let Some((age, active)) = last
        && age < Duration::from_secs(60)
        && (active || idle >= Duration::from_secs(10))
    {
        return None;
    }
    Some(idle < Duration::from_secs(65))
}
impl Identity {
    pub fn input(&mut self) {
        self.input = Instant::now();
    }
    pub fn auth_button(&self, cx: &mut Context<ServerList>) -> impl IntoElement + use<> {
        div()
            .id(if self.menu {
                "menu-auth"
            } else {
                "account-auth"
            })
            .cursor_pointer()
            .child(if self.user.is_some() {
                "Sign out · Ctrl+O"
            } else {
                "Sign in · Ctrl+L"
            })
            .keyboard_button()
            .aria_label(if self.user.is_some() {
                "Sign out"
            } else {
                "Sign in"
            })
            .on_click(cx.listener(|v, _, _, cx| {
                v.identity.menu = false;
                v.prompt = Some(Prompt::new(if v.identity.user.is_some() {
                    Step::Logout
                } else {
                    Step::Username
                }));
                cx.notify();
            }))
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}
impl ServerList {
    pub fn restore_identity(&mut self, cx: &mut Context<Self>) {
        let me = self.discovery.inbox().me();
        self.identity.poll = Some(cx.spawn(async move |this, cx| {
            if let Ok(Some(user)) = me.await {
                let _ = this.update(cx, |view, cx| view.signed_in(user, cx));
            }
        }));
    }
    pub fn signed_in(&mut self, user: User, cx: &mut Context<Self>) {
        let id = user.id;
        self.identity.user = Some(user);
        self.identity.menu = false;
        self.start_inbox(id, cx);
        let api = self.discovery.inbox();
        let timer = cx.background_executor().clone();
        self.identity.poll = Some(cx.spawn(async move |this, cx| {
            let mut last: Option<(Instant, bool)> = None;
            loop {
                let Ok(idle) = this.update(cx, |view, _| view.identity.input.elapsed()) else {
                    return;
                };
                if let Some(active) = due(idle, last.map(|(at, active)| (at.elapsed(), active))) {
                    last = Some((Instant::now(), active));
                    if api.heartbeat(id, active).await == Err(invid_core::inbox::Error::SignedOut) {
                        let _ = this.update(cx, |view, cx| view.signed_out(cx));
                        return;
                    }
                }
                timer.timer(Duration::from_secs(5)).await;
            }
        }));
        cx.notify();
    }
    pub fn signed_out(&mut self, cx: &mut Context<Self>) {
        self.identity.clear();
        self.inbox = Default::default();
        self.alerts.clear_inbox(cx);
        cx.notify();
    }
    fn set_account_menu(&mut self, open: bool, cx: &mut Context<Self>) {
        if !open || (self.prompt.is_none() && !self.account_busy && self.settings.is_none()) {
            self.identity.menu = open;
            cx.notify();
        }
    }

    pub fn account_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut button = div()
            .id("account-menu")
            .cursor_pointer()
            .text_sm()
            .child(if self.identity.menu {
                "Account ▴"
            } else {
                "Account ▾"
            })
            .keyboard_button()
            .aria_label("Account")
            .aria_expanded(self.identity.menu)
            .on_click(cx.listener(|view, _, _, cx| {
                view.set_account_menu(!view.identity.menu, cx);
            }));
        // UI Automation exposes ExpandCollapse instead of Invoke for this control.
        for (action, open) in [
            (gpui::AccessibleAction::Expand, true),
            (gpui::AccessibleAction::Collapse, false),
        ] {
            let view = cx.weak_entity();
            button = button.on_a11y_action(action, move |_, _, app| {
                let _ = view.update(app, |view, cx| view.set_account_menu(open, cx));
            });
        }
        button
    }

    pub fn account_menu(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let user = self.identity.user.as_ref();
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_3()
            .p_2()
            .bg(rgb(0x232329))
            .rounded_md()
            .text_sm()
            .child(user.map_or_else(
                || "Signed out".to_string(),
                |u| format!("Signed in as {}", u.username),
            ))
            .when(self.connected, |row| row.child(self.away_button(cx)))
            .when(self.pending.is_none() && !self.inbox.open, |row| {
                row.child(self.identity.auth_button(cx))
            })
            .child(
                div()
                    .id("account-minimize")
                    .cursor_pointer()
                    .child("Minimize")
                    .keyboard_button()
                    .aria_label("Minimize")
                    .on_click(cx.listener(|v, _, w, cx| {
                        v.identity.menu = false;
                        w.minimize_window();
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("account-quit")
                    .cursor_pointer()
                    .child("Quit Invid")
                    .keyboard_button()
                    .aria_label("Quit Invid")
                    .on_click(cx.listener(|_, _, _, cx| cx.quit())),
            )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_heartbeat_and_early_return() {
        let s = Duration::from_secs;
        assert_eq!(due(s(0), None), Some(true));
        assert_eq!(due(s(60), Some((s(60), true))), Some(true));
        assert_eq!(due(s(65), Some((s(5), true))), None);
        assert_eq!(due(s(120), Some((s(60), true))), Some(false));
        assert_eq!(due(s(125), Some((s(5), false))), None);
        assert_eq!(due(s(1), Some((s(10), false))), Some(true));
    }
}
