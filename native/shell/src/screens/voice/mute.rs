//! Mute and deafen, as 1.0.0's `setMuted` and `setDeafened` did them: one
//! rule for the voice bar's buttons and the hotkeys.
use super::session::VoiceSession;
use invid_core::{session::View, voice::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Mute,
    Deafen,
}

/// The mute and deafen a toggle asks for, or None when it may not: an
/// admin's mute is theirs to lift. The microphone and the sound are
/// independent: unmuting while deafened leaves the sound off.
pub fn toggled(
    muted: bool,
    deafened: bool,
    server_muted: bool,
    toggle: Toggle,
) -> Option<(bool, bool)> {
    match toggle {
        Toggle::Mute if server_muted => None,
        Toggle::Mute => Some((!muted, deafened)),
        Toggle::Deafen => Some((muted, !deafened)),
    }
}

/// The sound for this person's own mute and deafen changing, as 1.0.0
/// played them: deafening is the headphones' sound, a change of mute the
/// microphone's (with a change of deafen at once included), and undeafening
/// alone the headphones' again.
pub fn sound(old: (bool, bool), new: (bool, bool)) -> Option<&'static str> {
    let ((was_muted, was_deaf), (muted, deaf)) = (old, new);
    if deaf && !was_deaf {
        Some("sound_muted")
    } else if muted != was_muted {
        Some(if muted { "mic_muted" } else { "mic_unmuted" })
    } else if deaf != was_deaf {
        Some("sound_unmuted")
    } else {
        None
    }
}

/// The live connection's view, wherever the person is looking: the voice
/// bar and the hotkeys act on the server voice is on.
pub fn live_view(session: &VoiceSession) -> Option<&View> {
    session
        .live
        .as_ref()
        .filter(|l| l.connected())
        .and_then(|l| l.view.as_ref())
}

impl VoiceSession {
    /// Mute or deafen toggled, from the voice bar or a hotkey.
    pub fn toggle(&self, toggle: Toggle) {
        let Some(v) = live_view(self).map(|v| &v.voice) else {
            return;
        };
        if let Some((muted, deafened)) = toggled(v.muted, v.deafened, v.server_muted, toggle) {
            self.send(Command::State { muted, deafened });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmuting_while_deafened_leaves_the_sound_off() {
        assert_eq!(
            toggled(true, true, false, Toggle::Mute),
            Some((false, true))
        );
        assert_eq!(
            toggled(true, false, false, Toggle::Mute),
            Some((false, false))
        );
    }

    #[test]
    fn muting_keeps_deafen_as_it_was() {
        assert_eq!(
            toggled(false, false, false, Toggle::Mute),
            Some((true, false))
        );
        assert_eq!(
            toggled(false, true, false, Toggle::Mute),
            Some((true, true))
        );
    }

    #[test]
    fn deafen_leaves_the_microphone_alone() {
        assert_eq!(
            toggled(false, false, false, Toggle::Deafen),
            Some((false, true))
        );
        assert_eq!(
            toggled(true, true, false, Toggle::Deafen),
            Some((true, false))
        );
        assert_eq!(
            toggled(false, true, false, Toggle::Deafen),
            Some((false, false))
        );
        // An admin's mute doesn't stop deafening.
        assert_eq!(
            toggled(false, false, true, Toggle::Deafen),
            Some((false, true))
        );
    }

    #[test]
    fn an_admins_mute_cannot_be_toggled() {
        for (muted, deafened) in [(false, false), (true, false), (true, true)] {
            assert_eq!(toggled(muted, deafened, true, Toggle::Mute), None);
        }
    }

    #[test]
    fn each_change_plays_1_0_0s_sound() {
        assert_eq!(sound((false, false), (true, false)), Some("mic_muted"));
        assert_eq!(sound((true, false), (false, false)), Some("mic_unmuted"));
        assert_eq!(sound((false, false), (false, true)), Some("sound_muted"));
        assert_eq!(sound((false, true), (false, false)), Some("sound_unmuted"));
        // Both lifted at once (coming back from away): the microphone's sound.
        assert_eq!(sound((true, true), (false, false)), Some("mic_unmuted"));
        // Muting and deafening at once (going away): deafened is last.
        assert_eq!(sound((false, false), (true, true)), Some("sound_muted"));
        assert_eq!(sound((true, true), (true, true)), None);
    }
}
