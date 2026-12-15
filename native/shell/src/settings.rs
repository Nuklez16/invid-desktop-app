//! The settings panel: the audio profile and audio controls. The pure parts
//! (row movement, key mapping, edits, label text) are separate so they can
//! be tested without a window.
use super::ServerList;
use gpui::{Context, div, prelude::*, rgb};
use invid_core::audio_profile::{
    Activation, AudioDevice, AudioPrefs, Profile, RELEASE_MAX, RELEASE_MIN, cycle_device,
};

/// One row of the panel, in order: the four profiles, then the controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Profile(Profile),
    Input,
    Output,
    Volume,
    Noise,
    Echo,
    Gain,
    Activation,
    Release,
}

const CONTROLS: [Row; 8] = [
    Row::Input,
    Row::Output,
    Row::Volume,
    Row::Noise,
    Row::Echo,
    Row::Gain,
    Row::Activation,
    Row::Release,
];

fn rows() -> Vec<Row> {
    (Profile::ALL.into_iter().map(Row::Profile))
        .chain(CONTROLS)
        .collect()
}

pub fn row_count() -> usize {
    Profile::ALL.len() + CONTROLS.len()
}

/// What a key press asks of the panel.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Move(usize),
    Choose(Profile),
    /// New audio choices to save and apply.
    Audio(AudioPrefs),
    Back,
}

pub struct Settings {
    /// Index into the rows of the highlighted row.
    pub row: usize,
    /// The profile in effect, marked in the list.
    pub current: Profile,
    pub audio: AudioPrefs,
    /// The endpoints listed when the panel opened.
    pub devices: Vec<AudioDevice>,
}

impl Settings {
    /// Open with the current profile highlighted.
    pub fn new(current: Profile, audio: AudioPrefs, devices: Vec<AudioDevice>) -> Self {
        let row = Profile::ALL.iter().position(|p| *p == current).unwrap_or(0);
        Self {
            row,
            current,
            audio,
            devices,
        }
    }

    /// Map a key to an action. Held Enter does not re-choose; Left and Right
    /// adjust a control and may repeat.
    pub fn key(&self, key: &str, held: bool) -> Option<Action> {
        let last = row_count() - 1;
        match key {
            "up" => Some(Action::Move(self.row.saturating_sub(1))),
            "down" => Some(Action::Move((self.row + 1).min(last))),
            "home" => Some(Action::Move(0)),
            "end" => Some(Action::Move(last)),
            "enter" | "space" if !held => self.activate(self.row),
            "left" => self.adjust(self.row, -1),
            "right" => self.adjust(self.row, 1),
            "escape" => Some(Action::Back),
            _ => None,
        }
    }

    /// Enter, Space or a click on a row.
    pub fn activate(&self, index: usize) -> Option<Action> {
        match rows().get(index)? {
            Row::Profile(p) => Some(Action::Choose(*p)),
            Row::Input | Row::Output | Row::Activation | Row::Noise | Row::Echo | Row::Gain => {
                self.adjust(index, 1)
            }
            Row::Volume | Row::Release => None,
        }
    }

    /// Left or Right (`delta` -1 or 1) on a row.
    pub fn adjust(&self, index: usize, delta: i32) -> Option<Action> {
        let mut a = self.audio.clone();
        match rows().get(index)? {
            Row::Profile(_) => return None,
            Row::Input => a.input_id = cycle_device(&a.input_id, &self.devices, true, delta),
            Row::Output => a.output_id = cycle_device(&a.output_id, &self.devices, false, delta),
            Row::Volume => {
                a.output_volume =
                    ((a.output_volume * 20.0).round() / 20.0 + 0.05 * delta as f32).clamp(0.0, 1.0)
            }
            Row::Noise => a.noise_suppression = !a.noise_suppression,
            Row::Echo => a.echo_cancellation = !a.echo_cancellation,
            Row::Gain => a.auto_gain_control = !a.auto_gain_control,
            Row::Activation => a.activation = a.activation.other(),
            Row::Release => {
                a.voice_release_ms = (a.voice_release_ms as i32 + 50 * delta)
                    .clamp(RELEASE_MIN as i32, RELEASE_MAX as i32)
                    as u16
            }
        }
        let a = a.sanitised();
        (a != self.audio).then_some(Action::Audio(a))
    }
}

/// The text of one profile row: a mark for the current profile, its name,
/// then the values the profile prefers.
pub fn row_label(profile: Profile, current: bool) -> String {
    format!(
        "{} {} · {} ms frames · {} kbps · {} ms jitter",
        if current { "●" } else { "○" },
        profile.label(),
        profile.preferred_frame_ms(),
        profile.preferred_bitrate() / 1000,
        profile.jitter_target().as_millis(),
    )
}

fn device_name(id: &str, devices: &[AudioDevice], capture: bool) -> String {
    if id.is_empty() {
        return "System default".into();
    }
    match devices.iter().find(|d| d.capture == capture && d.id == id) {
        Some(d) => d.label.clone(),
        None => "System default (chosen device not found)".into(),
    }
}

fn on_off(on: bool) -> &'static str {
    if on { "On" } else { "Off" }
}

/// The text of one control row.
pub fn control_label(row: Row, a: &AudioPrefs, devices: &[AudioDevice]) -> String {
    match row {
        Row::Profile(_) => String::new(),
        Row::Input => format!("Microphone: {}", device_name(&a.input_id, devices, true)),
        Row::Output => format!("Speakers: {}", device_name(&a.output_id, devices, false)),
        Row::Volume => format!("Output volume: {}%", (a.output_volume * 100.0).round()),
        Row::Noise => format!("Noise suppression: {}", on_off(a.noise_suppression)),
        Row::Echo => format!("Echo cancellation: {}", on_off(a.echo_cancellation)),
        Row::Gain => format!("Automatic gain: {}", on_off(a.auto_gain_control)),
        Row::Activation => format!("Microphone: {}", a.activation.label()),
        Row::Release => match a.activation {
            Activation::Voice => format!("Voice release: {} ms", a.voice_release_ms),
            Activation::Continuous => "Voice release: not used when always on".into(),
        },
    }
}

impl ServerList {
    /// A panel for the current choices, with the endpoints present now (the
    /// list is read each time Settings opens) handed to a live session too.
    pub(super) fn settings_panel(&mut self, cx: &mut Context<Self>) -> Settings {
        let devices = invid_core::audio_profile::list_devices();
        let live = self.remote.is_some() && self.connected;
        let audio = if live {
            self.say(invid_core::voice::Command::Devices(devices.clone()), cx);
            (*self.voice.audio).clone()
        } else {
            self.profile.audio_prefs()
        };
        Settings::new(self.profile.voice_profile(), audio, devices)
    }

    /// Save and apply new audio choices: a live session does both itself.
    pub(super) fn set_audio(&mut self, audio: AudioPrefs, cx: &mut Context<Self>) {
        if self.remote.is_some() && self.connected {
            self.say(invid_core::voice::Command::Audio(audio.clone()), cx);
        } else if self.profile.save_audio_prefs(&audio).is_err() {
            self.status = "Cannot save the audio settings".into();
        }
        if let Some(s) = &mut self.settings {
            s.audio = audio.sanitised();
        }
        cx.notify();
    }
}

/// Draw the panel. `back`, `choose` and `change` are called on clicks; a
/// click also highlights the row.
pub fn view<T: 'static>(
    settings: &Settings,
    cx: &mut Context<T>,
    back: fn(&mut T, &mut Context<T>),
    choose: fn(&mut T, Profile, &mut Context<T>),
    change: fn(&mut T, AudioPrefs, &mut Context<T>),
) -> gpui::Div {
    let line = |index: usize| {
        div()
            .id(("setting", index))
            .h_8()
            .px_3()
            .flex()
            .items_center()
            .cursor_pointer()
            .when(index == settings.row, |row| row.bg(rgb(0x303036)))
            .hover(|style| style.bg(rgb(0x44444c)))
    };
    let mut profiles = div().flex().flex_col();
    let mut controls = div().flex().flex_col();
    for (index, row) in rows().into_iter().enumerate() {
        match row {
            Row::Profile(profile) => {
                profiles = profiles.child(
                    line(index)
                        .on_click(cx.listener(move |view, _, _, cx| choose(view, profile, cx)))
                        .child(row_label(profile, profile == settings.current)),
                )
            }
            _ => {
                let next = settings.activate(index);
                controls = controls.child(
                    line(index)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(Action::Audio(a)) = next.clone() {
                                change(view, a, cx)
                            }
                        }))
                        .child(control_label(row, &settings.audio, &settings.devices)),
                )
            }
        }
    }
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .id("settings-back")
                .text_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, cx| back(view, cx)))
                .child("◂ Back · Esc"),
        )
        .child(div().text_lg().child("Settings"))
        .child(div().text_sm().text_color(rgb(0xc3c3cb)).child("Audio"))
        .child(profiles)
        .child(controls)
        .child(div().text_sm().text_color(rgb(0xc3c3cb)).child(
            "Up/Down to move, Enter to choose or switch, Left/Right to adjust. Applies to a voice session at once. Push to talk is not available yet.",
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_on_the_current_profile() {
        for (i, p) in Profile::ALL.into_iter().enumerate() {
            assert_eq!(Settings::new(p, AudioPrefs::default(), vec![]).row, i);
        }
    }

    #[test]
    fn movement_stops_at_the_ends() {
        let mut s = Settings::new(Profile::ALL[0], AudioPrefs::default(), vec![]);
        assert_eq!(s.key("up", false), Some(Action::Move(0)));
        s.row = row_count() - 1;
        assert_eq!(s.key("down", false), Some(Action::Move(s.row)));
        assert_eq!(s.key("home", false), Some(Action::Move(0)));
        assert_eq!(s.key("up", true), Some(Action::Move(s.row - 1)));
    }

    #[test]
    fn enter_chooses_the_highlighted_row_once() {
        let mut s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        s.row = 2;
        assert_eq!(s.key("enter", false), Some(Action::Choose(Profile::ALL[2])));
        assert_eq!(s.key("enter", true), None);
        assert_eq!(s.key("escape", false), Some(Action::Back));
        assert_eq!(s.key("x", false), None);
    }

    #[test]
    fn labels_mark_the_current_profile_and_show_values() {
        let on = row_label(Profile::Competitive, true);
        assert!(on.starts_with('●') && on.contains("Competitive"));
        assert!(
            on.contains("5 ms frames") && on.contains("64 kbps") && on.contains("20 ms jitter")
        );
        assert!(row_label(Profile::Studio, false).starts_with('○'));
        assert!(row_label(Profile::Studio, false).contains("128 kbps"));
    }

    fn dev(id: &str, capture: bool) -> AudioDevice {
        AudioDevice {
            id: id.into(),
            label: format!("{id} name"),
            capture,
        }
    }

    fn at(s: &mut Settings, row: Row) {
        s.row = rows().iter().position(|r| *r == row).unwrap();
    }

    #[test]
    fn toggles_flip_on_enter_and_arrows() {
        let mut s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        at(&mut s, Row::Noise);
        let Some(Action::Audio(a)) = s.key("enter", false) else {
            panic!()
        };
        assert!(!a.noise_suppression && a.echo_cancellation);
        assert_eq!(s.key("enter", true), None);
        at(&mut s, Row::Activation);
        let Some(Action::Audio(a)) = s.key("right", false) else {
            panic!()
        };
        assert_eq!(a.activation, Activation::Continuous);
    }

    #[test]
    fn volume_steps_and_stops_at_the_ends() {
        let mut s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        at(&mut s, Row::Volume);
        assert_eq!(s.key("right", false), None);
        let Some(Action::Audio(a)) = s.key("left", false) else {
            panic!()
        };
        assert!((a.output_volume - 0.95).abs() < 1e-6);
        assert_eq!(s.key("enter", false), None);
        s.audio.output_volume = 0.0;
        assert_eq!(s.key("left", false), None);
    }

    #[test]
    fn release_moves_in_fifty_ms_within_range() {
        let mut s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        at(&mut s, Row::Release);
        let Some(Action::Audio(a)) = s.key("right", false) else {
            panic!()
        };
        assert_eq!(a.voice_release_ms, 550);
        s.audio.voice_release_ms = RELEASE_MIN;
        assert_eq!(s.key("left", false), None);
    }

    #[test]
    fn devices_cycle_and_a_missing_one_is_named_as_default() {
        let list = vec![dev("m1", true), dev("m2", true), dev("s1", false)];
        let mut s = Settings::new(Profile::Balanced, AudioPrefs::default(), list.clone());
        at(&mut s, Row::Input);
        let Some(Action::Audio(a)) = s.key("right", false) else {
            panic!()
        };
        assert_eq!(a.input_id, "m1");
        s.audio = a;
        let Some(Action::Audio(a)) = s.key("left", false) else {
            panic!()
        };
        assert_eq!(a.input_id, "");
        assert!(control_label(Row::Output, &s.audio, &list).ends_with("System default"));
        s.audio.output_id = "unplugged".into();
        assert!(control_label(Row::Output, &s.audio, &list).contains("not found"));
        s.audio.output_id = "s1".into();
        assert!(control_label(Row::Output, &s.audio, &list).contains("s1 name"));
    }

    #[test]
    fn every_row_is_reachable_by_end() {
        let s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        assert_eq!(s.key("end", false), Some(Action::Move(row_count() - 1)));
        assert_eq!(row_count(), rows().len());
    }
}
