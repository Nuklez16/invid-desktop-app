//! Only local counts cross into the window. System alerts contain no
//! account, server, sender, conversation or message text.
use super::ServerList;
use gpui::{App, Context, Window};
use invid_core::migration::NativeProfile;

use invid_shell::screens::messages::model::INBOX_TAG as INBOX;

pub(super) struct Alerts {
    pub quiet: bool,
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

impl Alerts {
    pub fn new(profile: &NativeProfile) -> Self {
        Self {
            quiet: load_quiet(profile.folder()).unwrap_or_else(|| profile.mute_notifications()),
        }
    }
}

impl ServerList {
    /// Mute or unmute every notification (Settings and the tray menu).
    pub(super) fn set_quiet(&mut self, quiet: bool, cx: &mut Context<Self>) {
        self.alerts.quiet = quiet;
        crate::tray::set_notifications_muted(cx, quiet);
        if quiet {
            cx.dismiss_system_notification(INBOX).detach();
        }
        // Nothing shows a failure here; the next change saves again.
        let _ = save_quiet(self.profile.folder(), quiet);
        cx.notify();
    }
}

/// A chosen message notification brings the window forward and opens its
/// conversation, as `notify.ts` did.
pub fn listen(window: &Window, cx: &mut App) {
    let handle = window.window_handle();
    cx.on_system_notification_response(move |reply, cx| {
        if reply.tag.as_ref() == INBOX {
            let _ = handle.update(cx, |_, w, cx| {
                invid_shell::screens::messages::model::notification_chosen(w, cx)
            });
        }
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
}
