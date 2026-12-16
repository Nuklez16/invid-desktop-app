//! The diagnostics report (Settings' Advanced tab, and Voice audio's Copy
//! diagnostics as 1.0.0 had it): a fixed list of known values. Names,
//! addresses, device labels, keys, notices and messages never enter it.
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
pub fn report(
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

/// The report Voice audio's Copy diagnostics gives: the same fixed list.
pub fn voice_diagnostics(
    session: bool,
    voice: &Voice,
    current: Profile,
    audio: &AudioPrefs,
    devices: &[AudioDevice],
) -> String {
    let mut text = format!(
        "Invid desktop diagnostics\nApp version: {}\n",
        env!("CARGO_PKG_VERSION")
    );
    for (label, value) in report(session, voice, current, audio, devices) {
        text.push_str(&format!("{label}: {value}\n"));
    }
    text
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
