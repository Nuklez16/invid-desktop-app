//! Display preferences and the diagnostics snapshot that Settings' Advanced
//! tab offers.
mod appearance;

pub(super) use appearance::{DisplayPreferences, SCALES};

use super::ServerList;
use invid_core::voice::Voice;
use invid_shell::diagnostics::report;

impl ServerList {
    /// The diagnostics snapshot as text, for Settings' Advanced tab. This
    /// list holds no voice session, so none is reported.
    pub(crate) fn diagnostics(&self) -> String {
        let mut text = String::from("Invid desktop diagnostics\n");
        let rows = report(
            false,
            &Voice::default(),
            self.profile.voice_profile(),
            &self.profile.audio_prefs(),
            &[],
        );
        for (label, value) in rows {
            text.push_str(&format!("{label}: {value}\n"));
        }
        text
    }
}
