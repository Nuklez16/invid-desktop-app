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
/// conversation, as `notify.ts` did. Before there is a window (a launch
/// into the tray), it opens one first.
pub fn listen(cx: &mut App) {
    cx.on_system_notification_response(move |reply, cx| {
        if reply.tag.as_ref() != INBOX {
            return;
        }
        match cx
            .try_global::<crate::integration::MainWindow>()
            .map(|w| w.0)
        {
            Some(handle) => {
                let _ = handle.update(cx, |_, w, cx| {
                    invid_shell::screens::messages::model::notification_chosen(w, cx)
                });
            }
            None => {
                cx.set_global(ChosenWhileHidden);
                crate::integration::request_open(cx);
            }
        }
    });
}

/// A notification was chosen before the window opened: it opens the
/// conversation once the window is there.
pub struct ChosenWhileHidden;
impl gpui::Global for ChosenWhileHidden {}

/// Called with the new window: carries out a choice made before it opened.
pub fn opened(window: &mut Window, cx: &mut App) {
    if cx.has_global::<ChosenWhileHidden>() {
        cx.remove_global::<ChosenWhileHidden>();
        invid_shell::screens::messages::model::notification_chosen(window, cx);
    }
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
