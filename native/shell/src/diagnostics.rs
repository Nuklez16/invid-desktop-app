//! The diagnostics report (Settings' Advanced tab, and Voice audio's Copy
//! diagnostics as 1.0.0 had it): a fixed list of known values. Names,
//! addresses, device labels, keys, notices and messages never enter it.
use invid_core::{
    audio_profile::{AudioDevice, AudioPrefs},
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
        ("Microphone mode", audio.activation.label().into()),
        ("Microphones listed", capture.to_string()),
        ("Speakers listed", (devices.len() - capture).to_string()),
        ("Noise suppression", on_off(audio.noise_suppression).into()),
        ("Echo cancellation", on_off(audio.echo_cancellation).into()),
        ("Automatic gain", on_off(audio.auto_gain_control).into()),
    ]
    .into_iter()
    .chain(website_requests())
    .chain(invid_core::share::keyframe_diagnostics())
    .chain(desktop_lines())
    .collect()
}

/// The desktop session and how its screen sharing, share viewing and Watch
/// together player have fared (Linux): fixed words, the desktop's and
/// libraries' error messages, the home folder left out.
fn desktop_lines() -> Vec<(&'static str, String)> {
    #[cfg(target_os = "linux")]
    {
        let env = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
        let mut rows = session_lines(env);
        rows.push((
            "Watch together player",
            match invid_watch::linux::program() {
                Some(_) => "Installed".into(),
                None => "Missing".into(),
            },
        ));
        let errors = [
            ("Last player error", invid_watch::linux::last_error()),
            (
                "Last share view error",
                invid_core::share::viewer_last_error(),
            ),
        ];
        rows.extend(invid_core::share::capture_diagnostics::lines());
        rows.extend(
            errors
                .into_iter()
                .filter_map(|(label, value)| Some((label, value?))),
        );
        rows.into_iter()
            .map(|(label, value)| (label, without_home(&value)))
            .collect()
    }
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// The session's kind and desktop, from its environment.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn session_lines(env: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
    let kind = match (env("WAYLAND_DISPLAY"), env("DISPLAY")) {
        (Some(_), Some(_)) => "Wayland (with XWayland)",
        (Some(_), None) => "Wayland (no XWayland)",
        (None, Some(_)) => "X11",
        (None, None) => "No display",
    };
    let short = |value: Option<String>| {
        value
            .map(|v| v.chars().take(60).collect::<String>())
            .unwrap_or_else(|| "Not set".into())
    };
    vec![
        ("Session", kind.into()),
        ("XDG_SESSION_TYPE", short(env("XDG_SESSION_TYPE"))),
        ("Desktop", short(env("XDG_CURRENT_DESKTOP"))),
        (
            "Package",
            if env("APPIMAGE").is_some() {
                "AppImage"
            } else {
                "Installed"
            }
            .into(),
        ),
        ("GDK_BACKEND", short(env("GDK_BACKEND"))),
    ]
}

/// `text` with the home folder's path as "~", so no user name shows.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn without_home(text: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if home.len() > 1 => text.replace(&home, "~"),
        _ => text.to_string(),
    }
}

/// Requests to invid.au over the last minute, by kind: counts only.
fn website_requests() -> Vec<(&'static str, String)> {
    use invid_core::account::requests;
    let counts = requests::last_minute();
    let mut rows = vec![(
        "Website requests, last minute",
        counts.iter().sum::<usize>().to_string(),
    )];
    rows.extend(
        requests::KINDS
            .into_iter()
            .zip(counts)
            .filter(|(_, n)| *n > 0)
            .map(|(kind, n)| (kind, n.to_string())),
    );
    rows
}

/// The report Voice audio's Copy diagnostics gives: the same fixed list.
pub fn voice_diagnostics(
    session: bool,
    voice: &Voice,
    audio: &AudioPrefs,
    devices: &[AudioDevice],
) -> String {
    let mut text = format!(
        "Invid desktop diagnostics\nApp version: {}\n",
        env!("CARGO_PKG_VERSION")
    );
    for (label, value) in report(session, voice, audio, devices) {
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
        let rows = report(true, &voice, &audio, &devices);
        assert!(rows.contains(&("Voice", "End-to-end encryption active".into())));
        assert!(rows.contains(&("Microphones listed", "1".into())));
        assert!(rows.contains(&("Speakers listed", "0".into())));
        assert!(rows.iter().all(|(_, value)| !value.contains("private")));
        assert_eq!(voice_state(&Voice::default()), "No voice channel joined");
    }

    #[test]
    fn the_session_is_named_from_its_environment() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| *k == key)
                    .map(|(_, v)| v.to_string())
            }
        };
        let rows = session_lines(env(&[
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_SESSION_TYPE", "wayland"),
            ("XDG_CURRENT_DESKTOP", "KDE"),
            ("APPIMAGE", "/home/someone/Invid.AppImage"),
        ]));
        assert!(rows.contains(&("Session", "Wayland (no XWayland)".into())));
        assert!(rows.contains(&("Desktop", "KDE".into())));
        assert!(rows.contains(&("Package", "AppImage".into())));
        assert!(rows.contains(&("GDK_BACKEND", "Not set".into())));
        // The AppImage's path (and so the user's name) never shows.
        assert!(rows.iter().all(|(_, value)| !value.contains("someone")));
        let x11 = session_lines(env(&[("DISPLAY", ":0")]));
        assert!(x11.contains(&("Session", "X11".into())));
        assert!(x11.contains(&("Package", "Installed".into())));
    }
}
