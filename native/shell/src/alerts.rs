//! Only local counts cross into the window. System alerts contain no
//! account, server, sender, conversation or message text.
use super::ServerList;
use crate::focus::KeyboardButton as _;
use gpui::{
    AnyWindowHandle, App, Context, IntoElement, SystemNotification, Window, div, prelude::*,
};
use invid_core::{migration::NativeProfile, text::TextView};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const CHANNEL: &str = "invid-channel";
const INBOX: &str = "invid-inbox";

pub(super) struct Alerts {
    pub sounds: crate::sounds::Sounds,
    window: AnyWindowHandle,
    pub focused: bool,
    pub quiet: bool,
    desktop: bool,
    sound: bool,
    flash: bool,
    played: Option<Instant>,
    sent: HashMap<String, u64>,
    inbox: Option<HashMap<String, u64>>,
}

const PREF: &str = "native-mute-notifications-v1";

pub(super) fn load_quiet(root: &std::path::Path) -> Option<bool> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(root.join(PREF))
        .ok()?
        .take(2)
        .read_to_end(&mut data)
        .ok()?;
    match data.as_slice() {
        b"1" => Some(true),
        b"0" => Some(false),
        _ => None,
    }
}

pub(super) fn save_quiet(root: &std::path::Path, quiet: bool) -> std::io::Result<()> {
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(if quiet { b"1" } else { b"0" })?;
    tmp.as_file().sync_all()?;
    tmp.persist(root.join(PREF))?;
    Ok(())
}

fn unseen(sent: &mut HashMap<String, u64>, channel: &str, id: u64) -> bool {
    let last = sent.entry(channel.to_owned()).or_default();
    if id <= *last {
        return false;
    }
    *last = id;
    true
}

impl Alerts {
    pub fn new(window: &Window, profile: &std::sync::Arc<NativeProfile>) -> Self {
        Self {
            sounds: crate::sounds::Sounds::new(profile),
            window: window.window_handle(),
            focused: window.is_window_active(),
            quiet: load_quiet(profile.folder()).unwrap_or_else(|| profile.mute_notifications()),
            desktop: profile.desktop_notifications(),
            sound: profile.message_sound(),
            flash: profile.flash_on_message(),
            played: None,
            sent: HashMap::new(),
            inbox: None,
        }
    }
    pub fn clear_inbox(&mut self, cx: &mut App) {
        crate::tray::set_unread(cx, 0);
        self.inbox = None;
        cx.dismiss_system_notification(INBOX).detach();
    }
    pub fn reset(&mut self, cx: &mut App) {
        self.sent.clear();
        cx.dismiss_system_notification(CHANNEL).detach();
    }
    fn announce(&mut self, tag: &'static str, body: &'static str, cx: &mut Context<ServerList>) {
        if self.quiet {
            return;
        }
        if self.desktop {
            cx.show_system_notification(SystemNotification {
                tag: tag.into(),
                title: "Invid".into(),
                body: body.into(),
                actions: Vec::new(),
            });
        }
        if self
            .played
            .is_some_and(|at| at.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.played = Some(Instant::now());
        let (window, flash, sound) = (
            self.window,
            self.flash && !self.focused,
            tag == INBOX && self.sound && !self.focused,
        );
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, _| {
                if flash {
                    w.request_attention();
                }
                if sound {
                    w.play_system_bell();
                }
            });
        });
    }
    pub fn channels(
        &mut self,
        view: &TextView,
        visible: Option<&str>,
        cx: &mut Context<ServerList>,
    ) {
        let mut alert = None;
        for (channel, badge) in view.badges.iter() {
            if let Some(id) = badge.alert
                && unseen(&mut self.sent, channel, id)
                && !(self.focused && visible == Some(channel))
            {
                alert = Some(alert.unwrap_or(false) || badge.mentions > 0);
            }
        }
        if let Some(mention) = alert {
            if !self.quiet {
                self.sounds
                    .play(if mention { "mention" } else { "message" });
            }
            self.announce(
                CHANNEL,
                if mention {
                    "You were mentioned in a channel."
                } else {
                    "New channel message."
                },
                cx,
            );
        } else if view.badges.is_empty() {
            cx.dismiss_system_notification(CHANNEL).detach();
        }
    }
}

impl ServerList {
    pub(super) fn check_inbox_alerts(&mut self, cx: &mut Context<Self>) {
        let current: HashMap<String, u64> = self
            .inbox
            .rows
            .iter()
            .filter_map(|r| Some((r.id.clone(), r.last_message_id?)))
            .collect();
        if self.inbox.unread() == 0 {
            cx.dismiss_system_notification(INBOX).detach();
        }
        if self.alerts.inbox.as_ref() == Some(&current) {
            return;
        }
        let Some(previous) = self.alerts.inbox.replace(current) else {
            return;
        };
        let newest = previous.values().max().copied().unwrap_or_default();
        if self.inbox.rows.iter().any(|r| {
            !r.muted
                && !r.archived
                && !r.last_system
                && r.unread > 0
                && r.last_message_id
                    .is_some_and(|id| id > previous.get(&r.id).copied().unwrap_or(newest))
                && !(self.alerts.focused
                    && self.inbox.open
                    && self.inbox.thread.as_ref().is_some_and(|t| t.id == r.id))
        }) {
            self.alerts.announce(INBOX, "New inbox message.", cx);
        }
    }
    pub(super) fn badge_label(&self, id: &str, label: &str) -> String {
        let Some(b) = self.text_view.badges.get(id) else {
            return label.into();
        };
        if b.mentions > 0 {
            format!("{label} · @{}", b.mentions)
        } else {
            format!("{label} · {} unread", b.unread)
        }
    }
    pub(super) fn alerts_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let label = if self.alerts.quiet {
            "Unmute alerts"
        } else {
            "Mute alerts"
        };
        div()
            .id("quiet-alerts")
            .cursor_pointer()
            .text_sm()
            .child(label)
            .keyboard_button()
            .aria_label(label)
            .on_click(cx.listener(|v, _, _, cx| v.toggle_alerts(cx)))
    }
    pub(super) fn toggle_alerts(&mut self, cx: &mut Context<Self>) {
        self.alerts.quiet = !self.alerts.quiet;
        crate::tray::set_notifications_muted(cx, self.alerts.quiet);
        if self.alerts.quiet {
            for tag in [INBOX, CHANNEL] {
                cx.dismiss_system_notification(tag).detach();
            }
        }
        if save_quiet(self.profile.folder(), self.alerts.quiet).is_err() {
            self.status = "Could not save the notification preference.".into();
        }
        cx.notify();
    }
}

pub fn listen(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.on_system_notification_response(move |reply, cx| {
        if !matches!(reply.tag.as_ref(), CHANNEL | INBOX) {
            return;
        }
        let _ = handle.update(cx, |_, w, cx| {
            w.activate_window();
            cx.dismiss_system_notification(&reply.tag).detach();
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_do_not_disturb_persists_on_this_profile() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_quiet(dir.path()), None);
        for quiet in [true, false] {
            save_quiet(dir.path(), quiet).unwrap();
            assert_eq!(load_quiet(dir.path()), Some(quiet));
        }
    }
    #[test]
    fn notifications_are_once_per_channel_message() {
        let mut seen = HashMap::new();
        assert!(unseen(&mut seen, "first", 5));
        assert!(!unseen(&mut seen, "first", 5));
        assert!(!unseen(&mut seen, "first", 4));
        assert!(unseen(&mut seen, "second", 4));
        assert!(unseen(&mut seen, "first", 6));
    }
}
