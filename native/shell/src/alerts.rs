//! Only local counts cross into the window. System alerts contain no
//! account, server, sender, conversation or message text.
use super::ServerList;
use gpui::{AnyWindowHandle, App, Context, SystemNotification, Window};
use invid_core::{migration::NativeProfile, text::TextView};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

const CHANNEL: &str = "invid-channel";
use invid_shell::screens::messages::model::INBOX_TAG as INBOX;

pub(super) struct Alerts {
    pub sounds: crate::sounds::Sounds,
    window: AnyWindowHandle,
    pub focused: bool,
    pub quiet: bool,
    desktop: bool,
    flash: bool,
    played: Option<Instant>,
    sent: HashMap<String, u64>,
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
            flash: profile.flash_on_message(),
            played: None,
            sent: HashMap::new(),
        }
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
        let (window, flash) = (self.window, self.flash && !self.focused);
        if flash {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, w, _| w.request_attention());
            });
        }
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
    /// Mute or unmute every notification (Settings and the tray menu).
    pub(super) fn set_quiet(&mut self, quiet: bool, cx: &mut Context<Self>) {
        self.alerts.quiet = quiet;
        crate::tray::set_notifications_muted(cx, quiet);
        if quiet {
            for tag in [INBOX, CHANNEL] {
                cx.dismiss_system_notification(tag).detach();
            }
        }
        if save_quiet(self.profile.folder(), quiet).is_err() {
            self.status = "Could not save the notification preference.".into();
        }
        cx.notify();
    }
}

/// A chosen desktop notification brings the window forward; a message one
/// also opens its conversation, as `notify.ts` did.
pub fn listen(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.on_system_notification_response(move |reply, cx| match reply.tag.as_ref() {
        INBOX => {
            let _ = handle.update(cx, |_, w, cx| {
                invid_shell::screens::messages::model::notification_chosen(w, cx)
            });
        }
        CHANNEL => {
            let _ = handle.update(cx, |_, w, cx| {
                w.activate_window();
                cx.dismiss_system_notification(&reply.tag).detach();
            });
        }
        _ => {}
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
