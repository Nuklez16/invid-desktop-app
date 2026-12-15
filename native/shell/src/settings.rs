//! Display preferences and the diagnostics snapshot that Settings' Advanced
//! tab offers.
mod appearance;

pub(super) use appearance::{DisplayPreferences, SCALES};

use super::ServerList;
use invid_core::{
    audio_profile::{AudioDevice, AudioPrefs, Profile},
    voice::Voice,
};

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

fn voice_state(voice: &Voice) -> &'static str {
    if voice.joining {
        "Joining a voice channel"
    } else if voice.channel.is_none() {
        "No voice channel joined"
    } else if voice.secured {
        "End-to-end encryption active"
    } else {
        "Confirming voice encryption"
    }
}

/// Construct the report from a fixed list of known values. Names, addresses,
/// device labels, notices and arbitrary strings from sessions never enter it.
fn report(
    session: bool,
    voice: &Voice,
    current: Profile,
    audio: &AudioPrefs,
    devices: &[AudioDevice],
) -> Vec<(&'static str, String)> {
    let capture = devices.iter().filter(|device| device.capture).count();
    [
        (
            "Platform",
            format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        ),
        (
            "Server session",
            if session { "Open" } else { "Closed" }.into(),
        ),
        ("Voice", voice_state(voice).into()),
        ("Selected audio profile", current.label().into()),
        ("Microphone mode", audio.activation.label().into()),
        ("Microphones listed", capture.to_string()),
        ("Speakers listed", (devices.len() - capture).to_string()),
        ("Noise suppression", on_off(audio.noise_suppression).into()),
        ("Echo cancellation", on_off(audio.echo_cancellation).into()),
        ("Automatic gain", on_off(audio.auto_gain_control).into()),
    ]
    .into()
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_only_use_allowlisted_values() {
        let voice = Voice {
            channel: Some("private channel".into()),
            notice: Some("private server response".into()),
            secured: true,
            ..Default::default()
        };
        let audio = AudioPrefs {
            input_id: "private device ID".into(),
            ..Default::default()
        };
        let devices = [AudioDevice {
            id: "private device ID".into(),
            label: "private device label".into(),
            capture: true,
        }];
        let rows = report(true, &voice, Profile::Balanced, &audio, &devices);
        assert!(rows.contains(&("Voice", "End-to-end encryption active".into())));
        assert!(rows.contains(&("Microphones listed", "1".into())));
        assert!(rows.contains(&("Speakers listed", "0".into())));
        assert!(rows.iter().all(|(_, value)| !value.contains("private")));
        assert_eq!(voice_state(&Voice::default()), "No voice channel joined");
    }
}
