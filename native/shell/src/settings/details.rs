use super::{Section, ServerList, Settings, on_off};
use crate::focus::KeyboardButton as _;
use gpui::{ClipboardItem, Context, Div, div, prelude::*, rgb};
use invid_core::voice::Voice;

pub(super) fn view(
    section: Section,
    owner: &ServerList,
    settings: &Settings,
    cx: &mut Context<ServerList>,
) -> Div {
    match section {
        Section::Audio => unreachable!(),
        Section::Appearance => super::appearance::view(owner, settings, cx),
        Section::Sounds => owner.sound_settings(cx),
        Section::Away => owner.away_settings(cx),
        Section::Shortcuts => shortcuts(owner, settings, cx),
        Section::Security => security(owner, settings),
        Section::Diagnostics => diagnostics(owner, settings, cx),
    }
}

pub(super) fn scroll(settings: &Settings) -> gpui::Stateful<Div> {
    div()
        .id("settings-details")
        .track_scroll(&settings.details_scroll)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap_2()
        .text_sm()
}

fn heading(label: &'static str) -> Div {
    div().font_weight(gpui::FontWeight::SEMIBOLD).child(label)
}

fn shortcuts(owner: &ServerList, settings: &Settings, cx: &mut Context<ServerList>) -> Div {
    let key = settings.audio.ptt_key.as_str();
    let label = if key.is_empty() {
        "Record push-to-talk shortcut · Enter".into()
    } else {
        format!("Change push-to-talk shortcut ({key}) · Enter")
    };
    let body = scroll(settings)
        .child(heading("Push to talk"))
        .child(
            div()
                .id("record-ptt-shortcut")
                .cursor_pointer()
                .text_color(rgb(0x9bbafa))
                .keyboard_button()
                .aria_label(label.clone())
                .on_click(cx.listener(|view, _, _, cx| view.record(cx)))
                .child(label),
        )
        .when(owner.recording, |body| {
            body.child("Press F1–F24 or Ctrl/Alt/Super + letter. Backspace clears and Esc cancels.")
        })
        .when(!owner.recording && !owner.ptt.status.is_empty(), |body| {
            body.child(owner.ptt.status.clone())
        })
        .when(
            settings.audio.activation != invid_core::audio_profile::Activation::Ptt,
            |body| body.child("Choose Push to talk in Audio to use this shortcut."),
        )
        .child(heading("Keyboard navigation"))
        .children([
            "F6 or Shift+F6 · Move focus to the next or previous control",
            "Tab or Shift+Tab · Continue through focused controls",
            "Enter or Space · Activate the focused control",
            "Esc · Return to the panel shortcuts and typing",
        ])
        .child(heading("Servers and voice"))
        .children([
            "Ctrl+Enter · Connect to the selected server",
            "Ctrl+N · Add a server",
            "Ctrl+M · Mute or unmute",
            "Ctrl+D · Deafen or undeafen",
            "Ctrl+H · Leave voice",
            "Ctrl+F · Search loaded channel messages",
            "Page Up · Load older channel messages",
        ])
        .child(heading("Inbox"))
        .children([
            "Ctrl+I · Switch between Inbox and Servers",
            "Alt+N · Start a new conversation from the inbox",
            "Alt+R · Reply to the selected message",
            "Shift+Enter · Insert a line break in the draft",
        ]);
    div().flex().flex_col().flex_1().min_h_0().child(body)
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

fn security(owner: &ServerList, settings: &Settings) -> Div {
    let body = scroll(settings)
        .child(heading("Voice-server identity"))
        .child("Voice-server connections use a pinned TLS certificate and Protocol 2. A new or changed server identity requires your approval.")
        .child(heading("Voice encryption"))
        .child(voice_state(&owner.voice))
        .child("Voice starts after the devices in the call confirm the same encryption group.")
        .child(heading("Local protection"))
        .child("This device keeps voice-server keys, saved sign-in credentials and trust decisions in protected local storage.")
        .when(
            owner.connected && owner.text_view.channel.is_some() && owner.text_view.operator_reads,
            |body| {
                body.child(heading("Current channel history"))
                    .child("This server uses a history device. Its operator can read this channel’s message history.")
            },
        );
    div().flex().flex_col().flex_1().min_h_0().child(body)
}

/// Construct the report from a fixed list of known values. Names, addresses,
/// device labels, notices and arbitrary strings from sessions never enter it.
fn report(session: bool, voice: &Voice, settings: &Settings) -> Vec<(&'static str, String)> {
    let capture = settings
        .devices
        .iter()
        .filter(|device| device.capture)
        .count();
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
        ("Selected audio profile", settings.current.label().into()),
        ("Microphone mode", settings.audio.activation.label().into()),
        ("Microphones listed", capture.to_string()),
        (
            "Speakers listed",
            (settings.devices.len() - capture).to_string(),
        ),
        (
            "Noise suppression",
            on_off(settings.audio.noise_suppression).into(),
        ),
        (
            "Echo cancellation",
            on_off(settings.audio.echo_cancellation).into(),
        ),
        (
            "Automatic gain",
            on_off(settings.audio.auto_gain_control).into(),
        ),
    ]
    .into()
}

fn diagnostics(owner: &ServerList, settings: &Settings, cx: &mut Context<ServerList>) -> Div {
    let body = scroll(settings)
        .when(owner.updates.is_some(), |body| {
            let checking = matches!(owner.manual_update, crate::update::Manual::Checking);
            body.child(heading("Updates"))
                .when(!checking, |body| {
                    body.child(
                        div()
                            .id("check-updates")
                            .cursor_pointer()
                            .text_color(rgb(0x9bbafa))
                            .keyboard_button()
                            .aria_label("Check for updates")
                            .on_click(cx.listener(|view, _, _, cx| view.check_updates(cx)))
                            .child("Check for updates"),
                    )
                })
                .children(owner.manual_update.label())
        })
        .child("Copy this snapshot when reporting a connection or audio problem.")
        .child(
            div()
                .id("copy-diagnostics")
                .cursor_pointer()
                .text_color(rgb(0x9bbafa))
                .keyboard_button()
                .aria_label("Copy diagnostics")
                .on_click(cx.listener(|view, _, _, cx| view.copy_diagnostics(cx)))
                .child("Copy diagnostics · Enter"),
        )
        .when(settings.copied, |body| {
            body.child("Diagnostics copied to clipboard")
        })
        .children(
            report(owner.connected, &owner.voice, settings)
                .into_iter()
                .map(|(label, value)| div().child(format!("{label} · {value}"))),
        );
    div().flex().flex_col().flex_1().min_h_0().child(body)
}

impl ServerList {
    /// The diagnostics snapshot as text, for Settings' Advanced tab.
    pub(crate) fn diagnostics(&self) -> String {
        let devices = self.voice.devices.clone().unwrap_or_default();
        let snapshot = Settings::new(
            self.profile.voice_profile(),
            self.profile.audio_prefs(),
            devices,
        );
        let mut text = String::from("Invid desktop diagnostics\n");
        for (label, value) in report(self.connected, &self.voice, &snapshot) {
            text.push_str(&format!("{label}: {value}\n"));
        }
        text
    }

    pub(super) fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        let mut text = String::from("Invid desktop diagnostics\n");
        for (label, value) in report(self.connected, &self.voice, settings) {
            text.push_str(&format!("{label}: {value}\n"));
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        settings.copied = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use invid_core::audio_profile::{AudioDevice, AudioPrefs, Profile};

    #[test]
    fn diagnostics_only_use_allowlisted_values() {
        let voice = Voice {
            channel: Some("private channel".into()),
            notice: Some("private server response".into()),
            secured: true,
            ..Default::default()
        };
        let settings = Settings::new(
            Profile::Balanced,
            AudioPrefs {
                input_id: "private device ID".into(),
                ..Default::default()
            },
            vec![AudioDevice {
                id: "private device ID".into(),
                label: "private device label".into(),
                capture: true,
            }],
        );
        let rows = report(true, &voice, &settings);
        assert!(rows.contains(&("Voice", "End-to-end encryption active".into())));
        assert!(rows.contains(&("Microphones listed", "1".into())));
        assert!(rows.contains(&("Speakers listed", "0".into())));
        assert!(rows.iter().all(|(_, value)| !value.contains("private")));
        assert_eq!(voice_state(&Voice::default()), "No voice channel joined");
    }
}
