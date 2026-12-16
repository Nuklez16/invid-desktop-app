//! The tray icon for each voice state (1.0.0's `tray_activity.rs`), drawn
//! in the app's icon design and converted by scripts/tray-icons.py. Outside
//! voice it is the taskbar's picture, with the unread dot at bottom right
//! when there are unread messages. In voice and while speaking it is an orb
//! alone: unread messages show in the tooltip instead. Muted and deafened
//! keep the unread dot.
use invid_shell::state::TrayVoice;

type Pixels = [u8; 32 * 32 * 4];

const APP: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-app.rgba");
const APP_UNREAD: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-app-unread.rgba");
const VOICE: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-voice.rgba");
const SPEAKING: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-speaking.rgba");
const MUTED: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-muted.rgba");
const MUTED_UNREAD: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-muted-unread.rgba");
const DEAFENED: &Pixels = include_bytes!("../../../../src-tauri/icons/tray-deafened.rgba");
const DEAFENED_UNREAD: &Pixels =
    include_bytes!("../../../../src-tauri/icons/tray-deafened-unread.rgba");

/// What the tray shows: the unread count and the voice state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Activity {
    pub count: u64,
    pub voice: TrayVoice,
}

impl Activity {
    pub fn tooltip(self) -> String {
        let voice = match self.voice {
            TrayVoice::Off => "",
            TrayVoice::Silent => " — In voice",
            TrayVoice::Speaking => " — Speaking",
            TrayVoice::Muted => " — Microphone muted",
            TrayVoice::Deafened => " — Deafened",
        };
        let unread = match super::unread_description(self.count) {
            text if text.is_empty() => text,
            text => format!(" — {text}"),
        };
        format!("{}{voice}{unread}", super::TITLE)
    }

    /// The icon's 32 by 32 RGBA pixels. Compare with `std::ptr::eq` to
    /// tell whether the picture changed.
    pub fn pixels(self) -> &'static Pixels {
        let unread = self.count > 0;
        match self.voice {
            TrayVoice::Off if unread => APP_UNREAD,
            TrayVoice::Off => APP,
            TrayVoice::Silent => VOICE,
            TrayVoice::Speaking => SPEAKING,
            TrayVoice::Muted if unread => MUTED_UNREAD,
            TrayVoice::Muted => MUTED,
            TrayVoice::Deafened if unread => DEAFENED_UNREAD,
            TrayVoice::Deafened => DEAFENED,
        }
    }

    /// Whether going to `next` changes the picture. Linux leaves this to
    /// ksni, which compares what it would send.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn new_picture(self, next: Self) -> bool {
        !std::ptr::eq(self.pixels(), next.pixels())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [TrayVoice; 5] = TrayVoice::ALL;

    fn icon(voice: TrayVoice, count: u64) -> &'static [u8] {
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
        for voice in [TrayVoice::Off, TrayVoice::Muted, TrayVoice::Deafened] {
            assert_ne!(icon(voice, 0), icon(voice, 1));
            assert_eq!(icon(voice, 1), icon(voice, 23));
        }
        // Outside voice, the taskbar's picture, as before.
        assert_eq!(icon(TrayVoice::Off, 0), APP);
        assert_eq!(icon(TrayVoice::Off, 1), APP_UNREAD);
    }

    #[test]
    fn in_voice_and_speaking_hide_the_unread_dot() {
        for voice in [TrayVoice::Silent, TrayVoice::Speaking] {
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
            voice: TrayVoice::Speaking,
        }
        .tooltip();
        assert_eq!(tip, "Invid Desktop — Speaking — 2 unread messages");
        let quiet = Activity::default().tooltip();
        assert_eq!(quiet, "Invid Desktop");
        let one = Activity {
            count: 1,
            voice: TrayVoice::Off,
        };
        assert_eq!(one.tooltip(), "Invid Desktop — 1 unread message");
    }

    #[test]
    fn only_a_new_picture_rebuilds_the_icon() {
        let at = |count, voice| Activity { count, voice };
        // More unread in voice, or another count beside the dot: same picture.
        assert!(!at(0, TrayVoice::Silent).new_picture(at(4, TrayVoice::Silent)));
        assert!(!at(1, TrayVoice::Muted).new_picture(at(9, TrayVoice::Muted)));
        assert!(at(0, TrayVoice::Muted).new_picture(at(1, TrayVoice::Muted)));
        assert!(at(0, TrayVoice::Silent).new_picture(at(0, TrayVoice::Speaking)));
        assert!(at(3, TrayVoice::Speaking).new_picture(at(3, TrayVoice::Off)));
    }

    #[test]
    fn the_state_survives_the_trip_through_its_number() {
        for voice in ALL {
            assert_eq!(TrayVoice::from_u8(voice as u8), voice);
        }
        assert_eq!(TrayVoice::from_u8(200), TrayVoice::Off);
    }
}
