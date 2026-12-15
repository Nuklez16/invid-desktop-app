//! Settings sections and keyboard navigation. Audio choices are saved through
//! the same profile and live session used by the voice controls.
mod appearance;
mod details;

use appearance::AppearanceRow;
pub(super) use appearance::{DisplayPreferences, SCALES};

use super::{ServerList, integration};
use crate::focus::KeyboardButton as _;
use gpui::{Context, KeyDownEvent, div, prelude::*, px, rgb};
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
    AutoSensitivity,
    Sensitivity,
    QuietAll,
    Quiet(u64),
    Autostart,
}

const CONTROLS: [Row; 11] = [
    Row::Input,
    Row::Output,
    Row::Volume,
    Row::Noise,
    Row::Echo,
    Row::Gain,
    Row::Activation,
    Row::Release,
    Row::AutoSensitivity,
    Row::Sensitivity,
    Row::QuietAll,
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
    Autostart,
    Back,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Audio,
    Appearance,
    Sounds,
    Shortcuts,
    Security,
    Away,
    Diagnostics,
}

impl Section {
    const ALL: [Self; 7] = [
        Self::Audio,
        Self::Appearance,
        Self::Sounds,
        Self::Shortcuts,
        Self::Security,
        Self::Away,
        Self::Diagnostics,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Audio => "Audio",
            Self::Appearance => "Appearance",
            Self::Sounds => "Sound",
            Self::Shortcuts => "Shortcuts",
            Self::Security => "Security",
            Self::Away => "Away",
            Self::Diagnostics => "Diagnostics",
        }
    }

    fn next(self, backwards: bool) -> Self {
        let at = Self::ALL
            .iter()
            .position(|section| *section == self)
            .unwrap();
        let advance = if backwards { Self::ALL.len() - 1 } else { 1 };
        Self::ALL[(at + advance) % Self::ALL.len()]
    }
}

pub struct Settings {
    section: Section,
    pub(super) remove_pack: Option<String>,
    details_scroll: gpui::ScrollHandle,
    appearance_row: AppearanceRow,
    display_error: bool,
    copied: bool,
    /// Index into the rows of the highlighted row.
    pub row: usize,
    pub scroll: gpui::ScrollHandle,
    row_focus: Vec<gpui::FocusHandle>,
    /// The profile in effect, marked in the list.
    pub current: Profile,
    pub audio: AudioPrefs,
    /// The endpoints listed when the panel opened.
    pub devices: Vec<AudioDevice>,
    sharers: Vec<u64>,
    meter: invid_core::audio_profile::Meter,
    test: Option<invid_core::audio_profile::MicTest>,
    failed: bool,
    subscribed: bool,
    level: u8,
    refresh: Option<gpui::Task<()>>,
    autostart: Option<bool>,
    autostart_error: Option<&'static str>,
}

impl Settings {
    pub(super) fn prepare_row_focus(&mut self, cx: &mut Context<ServerList>) {
        if self.section != Section::Audio {
            return;
        }
        let count = self.rows().len();
        self.row_focus
            .resize_with(count, || cx.focus_handle().tab_stop(true));
    }

    pub(super) fn reveal_focused_row(&self, window: &gpui::Window) {
        if let Some(index) = self
            .row_focus
            .iter()
            .position(|focus| focus.is_focused(window))
        {
            self.scroll.scroll_to_item(index);
        }
    }

    /// Open with the current profile highlighted.
    pub fn new(current: Profile, audio: AudioPrefs, devices: Vec<AudioDevice>) -> Self {
        let row = Profile::ALL.iter().position(|p| *p == current).unwrap_or(0);
        Self {
            section: Section::Audio,
            remove_pack: None,
            details_scroll: Default::default(),
            appearance_row: AppearanceRow::Scale,
            display_error: false,
            copied: false,
            row,
            scroll: Default::default(),
            row_focus: Vec::new(),
            current,
            audio,
            devices,
            sharers: vec![],
            meter: Default::default(),
            test: None,
            failed: false,
            subscribed: false,
            level: 0,
            refresh: None,
            autostart: None,
            autostart_error: None,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut all = rows();
        all.extend(self.sharers.iter().copied().map(Row::Quiet));
        if self.autostart.is_some() || self.autostart_error.is_some() {
            all.push(Row::Autostart);
        }
        all
    }
    /// Map a key to an action. Held Enter does not re-choose; Left and Right
    /// adjust a control and may repeat.
    pub fn key(&self, key: &str, held: bool) -> Option<Action> {
        let last = row_count()
            + self.sharers.len()
            + usize::from(self.autostart.is_some() || self.autostart_error.is_some())
            - 1;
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
        match self.rows().get(index)? {
            Row::Profile(p) => Some(Action::Choose(*p)),
            Row::AutoSensitivity
            | Row::QuietAll
            | Row::Quiet(_)
            | Row::Input
            | Row::Output
            | Row::Activation
            | Row::Noise
            | Row::Echo
            | Row::Gain => self.adjust(index, 1),
            Row::Autostart => Some(Action::Autostart),
            Row::Sensitivity | Row::Volume | Row::Release => None,
        }
    }

    /// Left or Right (`delta` -1 or 1) on a row.
    pub fn adjust(&self, index: usize, delta: i32) -> Option<Action> {
        let mut a = self.audio.clone();
        match self.rows().get(index)? {
            Row::Profile(_) => return None,
            Row::Autostart => {
                return (self.autostart != Some(delta > 0)).then_some(Action::Autostart);
            }
            Row::Input => a.input_id = cycle_device(&a.input_id, &self.devices, true, delta),
            Row::Output => a.output_id = cycle_device(&a.output_id, &self.devices, false, delta),
            Row::Volume => {
                a.output_volume =
                    ((a.output_volume * 20.0).round() / 20.0 + 0.05 * delta as f32).clamp(0.0, 1.0)
            }
            Row::AutoSensitivity => a.auto_sensitivity = !a.auto_sensitivity,
            Row::Sensitivity if a.auto_sensitivity => return None,
            Row::Sensitivity => a.sensitivity += delta.signum() as i16,
            Row::QuietAll => a.quiet.all = !a.quiet.all,
            Row::Quiet(id) => {
                if !a.quiet.users.remove(id) {
                    a.quiet.users.insert(*id);
                }
            }
            Row::Noise => a.noise_suppression = !a.noise_suppression,
            Row::Echo => a.echo_cancellation = !a.echo_cancellation,
            Row::Gain => a.auto_gain_control = !a.auto_gain_control,
            Row::Activation => a.activation = a.activation.other(),
            Row::Release if a.activation == Activation::Ptt => {
                a.ptt_release_ms = (a.ptt_release_ms as i32 + delta * 50).clamp(0, 1000) as u16
            }
            Row::Release if a.activation == Activation::Continuous => return None,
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
        "{} {} · {} kbps · {} ms jitter",
        if current { "●" } else { "○" },
        profile.label(),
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
        Row::Autostart => String::new(),
        Row::Input => format!("Microphone: {}", device_name(&a.input_id, devices, true)),
        Row::Output => format!("Speakers: {}", device_name(&a.output_id, devices, false)),
        Row::Volume => format!("Output volume: {}%", (a.output_volume * 100.0).round()),
        Row::AutoSensitivity => format!("Automatic sensitivity: {}", on_off(a.auto_sensitivity)),
        Row::Sensitivity if a.auto_sensitivity => "Voice threshold: automatic".into(),
        Row::Sensitivity => format!("Voice threshold: {} dB", a.sensitivity),
        Row::QuietAll => format!("Mute all share audio: {}", on_off(a.quiet.all)),
        Row::Quiet(id) => format!("Mute share audio: {}", on_off(a.quiet.users.contains(&id))),
        Row::Noise => format!("Noise suppression: {}", on_off(a.noise_suppression)),
        Row::Echo => format!("Echo cancellation: {}", on_off(a.echo_cancellation)),
        Row::Gain => format!("Automatic gain: {}", on_off(a.auto_gain_control)),
        Row::Activation => format!("Microphone: {}", a.activation.label()),
        Row::Release => match a.activation {
            Activation::Ptt => format!("Push-to-talk release: {} ms", a.ptt_release_ms),
            Activation::Voice => format!("Voice release: {} ms", a.voice_release_ms),
            Activation::Continuous => "Voice release: not used when always on".into(),
        },
    }
}

impl ServerList {
    pub(super) fn settings_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(settings) = &mut self.settings else {
            return false;
        };
        let key = &event.keystroke;
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return true;
        }
        let pressed = key.key.as_str();
        if pressed == "tab" && !event.is_held {
            let section = settings.section.next(key.modifiers.shift);
            self.show_settings_section(section, cx);
        } else if pressed == "escape" && settings.section != Section::Audio {
            self.close_settings(cx);
        } else if settings.section == Section::Appearance {
            self.appearance_key(pressed, event.is_held, cx);
        } else if settings.section == Section::Sounds {
            if !event.is_held && pressed != "tab" {
                self.sound_key(pressed, cx);
            }
        } else if settings.section == Section::Audio {
            match settings.key(pressed, event.is_held) {
                Some(Action::Move(row)) => {
                    settings.row = row;
                    settings.scroll.scroll_to_item(row);
                }
                Some(Action::Choose(profile)) => self.choose_profile(profile, cx),
                Some(Action::Audio(audio)) => self.set_audio(audio, cx),
                Some(Action::Autostart) => self.toggle_autostart(cx),
                Some(Action::Back) => self.close_settings(cx),
                None => return true,
            }
            cx.notify();
        } else {
            match pressed {
                "m" if !event.is_held && settings.section == Section::Away => {
                    self.change_away(true, cx)
                }
                "enter" | "space" if !event.is_held => match settings.section {
                    Section::Shortcuts => self.record(cx),
                    Section::Away => self.change_away(false, cx),
                    Section::Diagnostics => self.copy_diagnostics(cx),
                    Section::Audio | Section::Appearance | Section::Sounds | Section::Security => {}
                },
                "up" | "down" | "pageup" | "pagedown" | "home" | "end" => {
                    let scroll = &settings.details_scroll;
                    let mut offset = scroll.offset();
                    let page = scroll.bounds().size.height;
                    let limit = -scroll.max_offset().y;
                    offset.y = match pressed {
                        "up" => offset.y + px(32.),
                        "down" => offset.y - px(32.),
                        "pageup" => offset.y + page,
                        "pagedown" => offset.y - page,
                        "home" => px(0.),
                        _ => limit,
                    }
                    .clamp(limit, px(0.));
                    scroll.set_offset(offset);
                    cx.notify();
                }
                _ => {}
            }
        }
        true
    }

    fn show_settings_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        if settings.section == section {
            return;
        }
        settings.remove_pack = None;
        settings.section = section;
        settings.details_scroll = Default::default();
        settings.copied = false;
        settings.test = None;
        if self.recording {
            let audio = settings.audio.clone();
            self.recording = false;
            self.bind(&audio, cx);
        }
        cx.notify();
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings.take()
            && self.recording
        {
            self.recording = false;
            self.bind(&settings.audio, cx);
        }
        cx.notify();
    }

    /// Only one scan is in flight. A failed scan leaves the last list
    /// intact and a full command queue is retried on the next scan.
    pub(super) fn watch_devices(cx: &mut Context<Self>) {
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(active) = this.read_with(cx, |v, _| {
                    v.settings.is_some() || v.voice.channel.is_some() || v.voice.joining
                }) else {
                    return;
                };
                if active {
                    let devices = timer
                        .spawn(async { invid_core::audio_profile::scan_devices() })
                        .await;
                    if let Some(devices) = devices
                        && this
                            .update(cx, |v, cx| v.devices_changed(devices, cx))
                            .is_err()
                    {
                        return;
                    }
                }
                timer
                    .timer(std::time::Duration::from_secs(if active { 2 } else { 1 }))
                    .await;
            }
        })
        .detach();
    }

    fn devices_changed(&mut self, devices: Vec<AudioDevice>, cx: &mut Context<Self>) {
        if let Some(s) = &mut self.settings
            && s.devices != devices
        {
            s.devices = devices.clone();
            cx.notify();
        }
        if self.voice.devices.as_ref() != Some(&devices)
            && (self.voice.channel.is_some() || self.voice.joining || self.settings.is_some())
        {
            self.say(invid_core::voice::Command::Devices(devices), cx);
        }
    }

    pub(super) fn settings_panel(&mut self, cx: &mut Context<Self>) -> Settings {
        let devices = self.voice.devices.clone().unwrap_or_default();
        let audio = if self.remote.is_some() && self.connected {
            (*self.voice.audio).clone()
        } else {
            self.profile.audio_prefs()
        };
        let mut panel = Settings::new(self.profile.voice_profile(), audio, devices);
        if self.installed && integration::autostart_available() {
            match integration::autostart_enabled() {
                Ok(enabled) => panel.autostart = Some(enabled),
                Err(_) => panel.autostart_error = Some("Cannot read startup settings"),
            }
        }
        let timer = cx.background_executor().clone();
        panel.refresh = Some(cx.spawn(async move |this, cx| {
            loop {
                timer.timer(std::time::Duration::from_millis(80)).await;
                if this.update(cx, |v, cx| v.refresh_meter(cx)).is_err() {
                    return;
                }
            }
        }));
        panel
    }

    pub(super) fn toggle_autostart(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.settings else { return };
        let changed = s.autostart.map(|on| integration::set_autostart(!on));
        match integration::autostart_enabled() {
            Ok(enabled) => {
                s.autostart = Some(enabled);
                s.autostart_error = changed
                    .is_some_and(|result| result.is_err())
                    .then_some("Cannot change startup settings");
            }
            Err(_) => {
                s.autostart = None;
                s.autostart_error = Some("Cannot read startup settings");
            }
        }
        cx.notify();
    }

    fn refresh_meter(&mut self, cx: &mut Context<Self>) {
        let Some(s) = &mut self.settings else { return };
        if s.section != Section::Audio {
            return;
        }
        if self.voice.joining || self.voice.channel.is_some() {
            if s.test.take().is_some() {
                cx.notify();
            }
            if !s.subscribed {
                s.subscribed = self
                    .remote
                    .as_ref()
                    .is_some_and(|r| r.try_voice(s.meter.subscribe()));
            }
        } else {
            s.subscribed = false;
            if s.test.as_ref().is_some_and(|t| t.ended()) {
                s.test = None;
                s.failed = true;
                cx.notify();
            }
        }
        if s.sharers != self.voice.share.sharers {
            s.sharers.clone_from(&self.voice.share.sharers);
            s.row = s.row.min(row_count() + s.sharers.len() - 1);
            cx.notify();
        }
        let level = s.meter.percent();
        if s.level != level {
            s.level = level;
            cx.notify();
        }
    }

    fn toggle_test(&mut self, cx: &mut Context<Self>) {
        if self.voice.joining || self.voice.channel.is_some() {
            return;
        }
        let Some(s) = &mut self.settings else { return };
        s.failed = false;
        if s.test.take().is_none() {
            s.test = s.meter.test(&s.audio, &s.devices).ok();
            s.failed = s.test.is_none();
        }
        cx.notify();
    }

    pub(super) fn record(&mut self, cx: &mut Context<Self>) {
        self.recording = true;
        self.bind(&AudioPrefs::default(), cx);
        cx.notify();
    }

    /// Save and apply new audio choices: a live session does both itself.
    pub(super) fn set_audio(&mut self, audio: AudioPrefs, cx: &mut Context<Self>) {
        self.recording = false;
        if let Some(remote) = self.remote.as_ref().filter(|_| self.connected) {
            if !remote.try_voice(invid_core::voice::Command::Audio(audio.clone())) {
                self.status = "Audio change failed · try again".into();
                self.bind(&self.voice.audio.clone(), cx);
                cx.notify();
                return;
            }
        } else if self.profile.save_audio_prefs(&audio).is_err() {
            self.status = "Cannot save the audio settings".into();
        }
        self.bind(&audio, cx);
        if let Some(s) = &mut self.settings {
            s.test = None;
            s.failed = false;
            s.audio = audio.sanitised();
        }
        cx.notify();
    }
}

pub(super) fn view(
    owner: &ServerList,
    settings: &Settings,
    cx: &mut Context<ServerList>,
) -> gpui::Div {
    let tabs = Section::ALL.map(|section| {
        div()
            .id(section.label())
            .px_2()
            .py_1()
            .cursor_pointer()
            .when(section == settings.section, |tab| tab.bg(rgb(0x303036)))
            .hover(|tab| tab.bg(rgb(0x44444c)))
            .keyboard_button()
            .role(gpui::Role::Tab)
            .aria_label(section.label())
            .aria_selected(section == settings.section)
            .on_click(cx.listener(move |view, _, _, cx| view.show_settings_section(section, cx)))
            .child(section.label())
    });
    let content = match settings.section {
        Section::Audio => audio_view(owner, settings, cx),
        section => details::view(section, owner, settings, cx),
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(
            div()
                .id("settings-back")
                .text_sm()
                .cursor_pointer()
                .keyboard_button()
                .aria_label("Back")
                .on_click(cx.listener(|view, _, _, cx| view.close_settings(cx)))
                .child("◂ Back · Esc"),
        )
        .child(
            div()
                .id("settings-tabs")
                .role(gpui::Role::TabList)
                .aria_label("Settings sections")
                .flex()
                .flex_wrap()
                .gap_1()
                .children(tabs),
        )
        .child(content)
        .when(!owner.recording, |panel| {
            panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xc3c3cb))
                    .child("Tab and Shift+Tab switch sections"),
            )
        })
}

fn audio_view(owner: &ServerList, settings: &Settings, cx: &mut Context<ServerList>) -> gpui::Div {
    let line = |index: usize, row: Row, cx: &mut Context<ServerList>| {
        let slider = matches!(row, Row::Volume | Row::Sensitivity | Row::Release);
        let enabled = match row {
            Row::Release => settings.audio.activation != Activation::Continuous,
            Row::Sensitivity => !settings.audio.auto_sensitivity,
            _ => true,
        };
        div()
            .id(("setting", index))
            .h_8()
            .flex_none()
            .px_3()
            .flex()
            .items_center()
            .cursor_pointer()
            .when(index == settings.row, |row| row.bg(rgb(0x303036)))
            .hover(|style| style.bg(rgb(0x44444c)))
            .when(enabled, |row| {
                row.track_focus(&settings.row_focus[index])
                    .keyboard_button()
                    .when(slider, |control| control.role(gpui::Role::Slider))
                    .on_key_down(cx.listener(move |view, event: &KeyDownEvent, _, cx| {
                        let key = &event.keystroke;
                        if matches!(key.key.as_str(), "left" | "right")
                            && !key.modifiers.modified()
                            && let Some(settings) = &mut view.settings
                        {
                            settings.row = index;
                            view.settings_key(event, cx);
                            cx.stop_propagation();
                        }
                    }))
            })
    };
    let mut items = Vec::new();
    for (index, row) in settings.rows().into_iter().enumerate() {
        match row {
            Row::Profile(profile) => {
                let label = row_label(profile, profile == settings.current);
                items.push(
                    line(index, row, cx)
                        .aria_label(label.clone())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(s) = &mut view.settings {
                                s.row = index;
                            }
                            view.choose_profile(profile, cx)
                        }))
                        .child(label),
                );
            }
            Row::Autostart => {
                let label = match (settings.autostart, settings.autostart_error) {
                    (Some(on), None) => format!("Open Invid at sign-in: {}", on_off(on)),
                    (_, Some(error)) => format!("Open Invid at sign-in · {error} · retry"),
                    (None, None) => unreachable!(),
                };
                items.push(
                    line(index, row, cx)
                        .aria_label(label.clone())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(s) = &mut view.settings {
                                s.row = index;
                            }
                            view.toggle_autostart(cx);
                        }))
                        .child(label),
                );
            }
            _ => {
                let next = settings.activate(index);
                let mut label = control_label(row, &settings.audio, &settings.devices);
                if let Row::Quiet(id) = row {
                    let name = owner
                        .members
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.username.clone())
                        .unwrap_or_else(|| id.to_string());
                    label = format!("{name} · {label}");
                }
                items.push(
                    line(index, row, cx)
                        .aria_label(label.clone())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            if let Some(s) = &mut view.settings {
                                s.row = index;
                            }
                            cx.notify();
                            if let Some(Action::Audio(a)) = next.clone() {
                                view.set_audio(a, cx)
                            }
                        }))
                        .child(label),
                )
            }
        }
    }
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .child(
            div()
                .text_sm()
                .child(format!("Input level · {}%", settings.level)),
        )
        .child(
            div().w_full().h_2().bg(rgb(0x303036)).child(
                div()
                    .h_full()
                    .w(gpui::relative(settings.level as f32 / 100.))
                    .bg(rgb(0x52cc94)),
            ),
        )
        .when(!owner.voice.joining && owner.voice.channel.is_none(), |d| {
            let label = if settings.failed {
                "Mic test failed · retry"
            } else if settings.test.is_some() {
                "Stop microphone test"
            } else {
                "Test microphone · hear yourself locally (use headphones)"
            };
            d.child(
                div()
                    .id("test-mic")
                    .cursor_pointer()
                    .text_sm()
                    .keyboard_button()
                    .aria_label(label)
                    .on_click(cx.listener(|v, _, _, cx| v.toggle_test(cx)))
                    .child(label),
            )
        })
        .child(
            div()
                .id("audio-scroll")
                .track_scroll(&settings.scroll)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(items),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(0xc3c3cb))
                .child("↑ ↓ Move · Enter Choose · ← → Adjust"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_sections_cycle_in_both_directions() {
        assert_eq!(Section::Audio.next(true), Section::Diagnostics);
        assert_eq!(Section::Diagnostics.next(false), Section::Audio);
        assert_eq!(Section::Audio.next(false), Section::Appearance);
        assert_eq!(Section::Appearance.next(false), Section::Sounds);
        assert_eq!(Section::Sounds.next(false), Section::Shortcuts);
        assert_eq!(Section::Shortcuts.next(false), Section::Security);
        assert_eq!(Section::Security.next(true), Section::Shortcuts);
    }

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
        assert!(on.contains("64 kbps") && on.contains("20 ms jitter"));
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
    fn push_to_talk_has_a_separate_bounded_release() {
        let mut s = Settings::new(
            Profile::Balanced,
            AudioPrefs {
                activation: Activation::Ptt,
                ..Default::default()
            },
            vec![],
        );
        at(&mut s, Row::Release);
        let Some(Action::Audio(a)) = s.key("left", false) else {
            panic!()
        };
        assert_eq!((a.ptt_release_ms, a.voice_release_ms), (150, 500));
        assert_eq!(a.engine_fields(None)["transmit"], "ptt");
        s.audio.ptt_release_ms = 1000;
        assert_eq!(s.key("right", false), None);
        s.audio.ptt_release_ms = 0;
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
    fn threshold_and_quiet_shares_are_independent() {
        let mut s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        at(&mut s, Row::Sensitivity);
        let Some(Action::Audio(a)) = s.key("left", false) else {
            panic!()
        };
        assert_eq!(a.sensitivity, -46);
        s.audio = a;
        s.audio.auto_sensitivity = true;
        assert_eq!(s.key("left", false), None);
        s.sharers = vec![33];
        let Some(Action::Audio(a)) = s.activate(row_count()) else {
            panic!()
        };
        assert_eq!(
            a.engine_fields(None)["quietShares"],
            serde_json::json!([33])
        );
        assert!(a.muted_users.is_empty());
        assert!(serde_json::to_value(&a).unwrap().get("quiet").is_none());
        s.audio = a;
        at(&mut s, Row::QuietAll);
        let Some(Action::Audio(a)) = s.key("enter", false) else {
            panic!()
        };
        assert!(a.quiet.all && a.quiet.users.contains(&33));
    }

    #[test]
    fn every_row_is_reachable_by_end() {
        let s = Settings::new(Profile::Balanced, AudioPrefs::default(), vec![]);
        assert_eq!(s.key("end", false), Some(Action::Move(row_count() - 1)));
        assert_eq!(row_count(), rows().len());
    }
}
