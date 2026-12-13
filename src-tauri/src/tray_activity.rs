// The tray icon for each voice state, as drawn in the app's icon design and
// converted by scripts/tray-icons.py. Outside voice it is the logo, with the
// unread dot at bottom right when there are unread messages. In voice and
// while speaking it is an orb alone: unread messages show on the taskbar
// badge and in the tooltip instead. Muted and deafened keep the unread dot.

const NORMAL: &[u8] = include_bytes!("../icons/tray.rgba");
const UNREAD: &[u8] = include_bytes!("../icons/tray-unread.rgba");
const VOICE: &[u8] = include_bytes!("../icons/tray-voice.rgba");
const SPEAKING: &[u8] = include_bytes!("../icons/tray-speaking.rgba");
const MUTED: &[u8] = include_bytes!("../icons/tray-muted.rgba");
const MUTED_UNREAD: &[u8] = include_bytes!("../icons/tray-muted-unread.rgba");
const DEAFENED: &[u8] = include_bytes!("../icons/tray-deafened.rgba");
const DEAFENED_UNREAD: &[u8] = include_bytes!("../icons/tray-deafened-unread.rgba");

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Voice {
    #[default]
    Off,
    Silent,
    Speaking,
    Muted,
    Deafened,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub struct Activity {
    pub count: u32,
    pub voice: Voice,
}

impl Activity {
    pub fn tooltip(self) -> String {
        let voice = match self.voice {
            Voice::Off => "",
            Voice::Silent => " — In voice",
            Voice::Speaking => " — Speaking",
            Voice::Muted => " — Microphone muted",
            Voice::Deafened => " — Deafened",
        };
        let unread = match self.count {
            0 => String::new(),
            1 => " — 1 unread message".to_string(),
            n => format!(" — {n} unread messages"),
        };
        format!("Invid Desktop{voice}{unread}")
    }

    /// The icon's 32 by 32 RGBA pixels.
    pub fn pixels(self) -> &'static [u8] {
        let unread = self.count > 0;
        match self.voice {
            Voice::Off if unread => UNREAD,
            Voice::Off => NORMAL,
            Voice::Silent => VOICE,
            Voice::Speaking => SPEAKING,
            Voice::Muted if unread => MUTED_UNREAD,
            Voice::Muted => MUTED,
            Voice::Deafened if unread => DEAFENED_UNREAD,
            Voice::Deafened => DEAFENED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Voice; 5] = [
        Voice::Off,
        Voice::Silent,
        Voice::Speaking,
        Voice::Muted,
        Voice::Deafened,
    ];

    fn icon(voice: Voice, count: u32) -> &'static [u8] {
        Activity { count, voice }.pixels()
    }

    #[test]
    fn every_icon_is_32_by_32() {
        for voice in ALL {
            for count in [0, 1] {
                assert_eq!(icon(voice, count).len(), 32 * 32 * 4);
            }
        }
    }

    #[test]
    fn the_unread_dot_shows_outside_voice_and_when_muted_or_deafened() {
        for voice in [Voice::Off, Voice::Muted, Voice::Deafened] {
            assert_ne!(icon(voice, 0), icon(voice, 1));
            assert_eq!(icon(voice, 1), icon(voice, 23));
        }
        assert_eq!(icon(Voice::Off, 0), NORMAL);
        assert_eq!(icon(Voice::Off, 1), UNREAD);
    }

    #[test]
    fn in_voice_and_speaking_hide_the_unread_dot() {
        for voice in [Voice::Silent, Voice::Speaking] {
            assert_eq!(icon(voice, 0), icon(voice, 5));
        }
    }

    #[test]
    fn each_voice_state_has_its_own_icon() {
        for (i, a) in ALL.iter().enumerate() {
            for b in &ALL[i + 1..] {
                assert_ne!(icon(*a, 0), icon(*b, 0));
            }
        }
    }

    #[test]
    fn the_tooltip_still_counts_unread_in_voice() {
        let tip = Activity {
            count: 2,
            voice: Voice::Speaking,
        }
        .tooltip();
        assert_eq!(tip, "Invid Desktop — Speaking — 2 unread messages");
    }
}
