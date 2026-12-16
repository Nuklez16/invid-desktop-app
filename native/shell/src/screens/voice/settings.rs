//! The voice tabs of Settings (`VoiceSettings.tsx`, `DeveloperStats.tsx`):
//! Voice audio, Voice sounds, Hotkeys, Away, Notifications and Security,
//! with the developer figures under Security. The Settings dialog's frame
//! draws the tab list; each tab here is an id, a label, an icon and a
//! function that draws its panel ([`tabs`]).
use super::{hotkeys, model, session::VoiceSession, style};
use crate::{
    theme,
    ui::{Button, Icon, Segmented, Select, Slider, Switch},
};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, KeyDownEvent, Render, SharedString,
    Subscription, Window, div, prelude::*,
};
use invid_core::{
    audio_profile::{Activation, AudioPrefs},
    community::Request,
    voice::Command,
    voice_settings::{HotkeyAction, NotifyLevel},
};
use std::rc::Rc;

/// Draws a tab's panel.
pub type Panel = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One tab: its id, label and icon as 1.0.0 named them.
pub struct Tab {
    pub id: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    pub panel: Panel,
}

pub const TABS: [(&str, &str, &str); 6] = [
    ("audio", "Voice audio", "mic"),
    ("sounds", "Voice sounds", "music_note"),
    ("hotkeys", "Hotkeys", "keyboard"),
    ("away", "Away", "schedule"),
    ("notifications", "Notifications", "notifications"),
    ("security", "Security", "lock"),
];

/// The voice tabs for the Settings dialog, drawn by one view.
pub fn tabs(session: Entity<VoiceSession>, cx: &mut App) -> Vec<Tab> {
    tabs_of(cx.new(|cx| VoicePrefs::new(session, cx)))
}

/// The tabs drawn by `view` (previews keep the view to arrange it).
pub fn tabs_of(view: Entity<VoicePrefs>) -> Vec<Tab> {
    TABS.iter()
        .map(|&(id, label, icon)| {
            let view = view.clone();
            Tab {
                id,
                label,
                icon,
                panel: Rc::new(move |window, cx| {
                    view.update(cx, |v, cx| {
                        v.tab = id;
                        cx.notify();
                    });
                    let _ = window;
                    view.clone().into_any_element()
                }),
            }
        })
        .collect()
}

/// `.vsettings__group`: a legend, then its rows 12px apart.
/// `.vsettings__group > legend`: 12px bold capitals, 0.06em apart.
pub fn legend(text: &'static str) -> impl IntoElement {
    crate::ui::Spaced::new(text)
        .uppercase()
        .weight(FontWeight::BOLD)
        .size(theme::sp(12.))
        .line_height(theme::sp(18.))
        .tracking(0.06)
        .color(theme::TEXT_3)
}

pub fn group(title: &'static str, rows: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .child(div().mb(theme::sp(8.)).child(legend(title)))
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(theme::sp(12.))
                .children(rows),
        )
        .into_any_element()
}

fn hint(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(text.into())
        .into_any_element()
}

/// The quietest and loudest levels the meter and the activation slider
/// span, in dBFS.
const METER_MIN: f32 = -70.;
const METER_MAX: f32 = 0.;
const MIC_FAILED: &str = "The microphone could not be opened.";

/// How far along the meter `db` sits, 0 to 1.
fn meter_share(db: f32) -> f32 {
    ((db - METER_MIN) / (METER_MAX - METER_MIN)).clamp(0., 1.)
}

/// The microphone test while it runs.
struct MicTest {
    meter: invid_core::audio_profile::Meter,
    run: Option<invid_core::audio_profile::MicTest>,
    /// dBFS, for the meter.
    level: f32,
    /// Over the activation level, so transmitting.
    open: bool,
    _tick: Option<gpui::Task<()>>,
}

/// `.field`: a 13px label 6px above its control.
fn field(label: impl Into<SharedString>, control: impl IntoElement) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .child(super::screen::field_label(label))
        .child(control)
        .into_any_element()
}

/// `.voice-form__hint` and `.vmode small`: 12px, quiet.
fn small(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_size(theme::sp(12.))
        .line_height(theme::sp(18.))
        .text_color(theme::TEXT_3)
        .child(text.into())
        .into_any_element()
}

/// `.vsettings__row > span`: 13px, the row's free width.
fn row_text(text: gpui::Div) -> gpui::Div {
    text.flex_1()
        .min_w_0()
        .text_size(theme::TEXT_CONTROL)
        .text_color(theme::TEXT_2)
}

pub struct VoicePrefs {
    session: Entity<VoiceSession>,
    pub tab: &'static str,
    test: Option<MicTest>,
    test_error: Option<String>,
    /// The action whose keys are being recorded.
    recording: Option<HotkeyAction>,
    focus: gpui::FocusHandle,
    _observe: Subscription,
}

impl VoicePrefs {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_: &mut Self, _, cx| cx.notify());
        Self {
            session,
            tab: "audio",
            test: None,
            test_error: None,
            recording: None,
            focus: cx.focus_handle(),
            _observe: observe,
        }
    }

    fn audio(&self, cx: &App) -> AudioPrefs {
        let s = self.session.read(cx);
        s.connected_view()
            .map(|v| (*v.voice.audio).clone())
            .or_else(|| s.profile().map(|p| p.audio_prefs()))
            .unwrap_or_default()
    }

    /// Applies audio settings: to the session when connected, else saved.
    fn set_audio(&self, audio: AudioPrefs, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        if s.connected_view().is_some() {
            s.send(Command::Audio(audio));
        } else if let Some(p) = s.profile() {
            let _ = p.save_audio_prefs(&audio);
        }
        self.session.update(cx, |s, cx| s.bind_hotkeys(cx));
        cx.notify();
    }

    /// Begins or stops the microphone test: the microphone played back
    /// through the speakers, its level on the meter.
    fn toggle_test(&mut self, cx: &mut Context<Self>) {
        if self.test.take().is_some() {
            cx.notify();
            return;
        }
        self.test_error = None;
        let audio = self.audio(cx);
        let devices = self.devices(cx);
        let meter = invid_core::audio_profile::Meter::default();
        match meter.test(&audio, &devices) {
            Ok(run) => {
                let tick = cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(60))
                            .await;
                        let Ok(going) = this.update(cx, |this, cx| this.read_meter(cx)) else {
                            break;
                        };
                        if !going {
                            break;
                        }
                    }
                });
                self.test = Some(MicTest {
                    meter,
                    run: Some(run),
                    level: METER_MIN,
                    open: false,
                    _tick: Some(tick),
                });
            }
            Err(_) => self.test_error = Some(MIC_FAILED.into()),
        }
        cx.notify();
    }

    /// The test's level now; false once it has ended.
    fn read_meter(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(test) = self.test.as_mut() else {
            return false;
        };
        if test.run.as_ref().is_some_and(|r| r.ended()) {
            self.test = None;
            self.test_error = Some(MIC_FAILED.into());
            cx.notify();
            return false;
        }
        // The meter's 0 to 100 spans -70 to 0 dBFS, as the slider does.
        test.level = METER_MIN + f32::from(test.meter.percent()) / 100. * (METER_MAX - METER_MIN);
        let audio = self.audio(cx);
        if let Some(test) = self.test.as_mut() {
            test.open =
                audio.activation != Activation::Voice || test.level >= f32::from(audio.sensitivity);
        }
        cx.notify();
        true
    }

    /// Previews: the test as if running, at `level` dB, transmitting or not.
    pub fn show_test(&mut self, level: f32, open: bool) {
        self.test = Some(MicTest {
            meter: Default::default(),
            run: None,
            level,
            open,
            _tick: None,
        });
    }

    fn devices(&self, cx: &App) -> Vec<invid_core::audio_profile::AudioDevice> {
        self.session
            .read(cx)
            .connected_view()
            .and_then(|v| v.voice.devices.clone())
            .unwrap_or_else(invid_core::audio_profile::list_devices)
    }

    /// `VoiceAudio`: the microphone, when it transmits, a test, processing,
    /// the speakers and troubleshooting.
    fn audio_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let audio = self.audio(cx);
        let devices = self.devices(cx);
        let pick = |capture: bool, current: &str| {
            let list: Vec<_> = devices.iter().filter(|d| d.capture == capture).collect();
            let mut names = vec!["System default".to_string()];
            names.extend(list.iter().map(|d| d.label.clone()));
            let ids: Vec<String> = list.iter().map(|d| d.id.clone()).collect();
            let at = ids.iter().position(|i| i == current).map_or(0, |i| i + 1);
            (names, ids, at)
        };
        let (in_names, in_ids, in_at) = pick(true, &audio.input_id);
        let (out_names, out_ids, out_at) = pick(false, &audio.output_id);
        // Each control changes one field of the current choices.
        let change = |f: fn(&mut AudioPrefs, f32)| {
            let audio = audio.clone();
            style::owned(cx.listener(move |this: &mut Self, v: &f32, _, cx| {
                let mut a = audio.clone();
                f(&mut a, *v);
                this.set_audio(a, cx);
            }))
        };
        let toggle = |f: fn(&mut AudioPrefs, bool)| {
            let audio = audio.clone();
            style::owned(cx.listener(move |this: &mut Self, on: &bool, _, cx| {
                let mut a = audio.clone();
                f(&mut a, *on);
                this.set_audio(a, cx);
            }))
        };

        let a = audio.clone();
        let microphone = group(
            "Microphone",
            [field(
                "Microphone",
                Select::new("vs-input", in_names, in_at)
                    .large()
                    .label("Microphone")
                    .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                        let mut a = a.clone();
                        a.input_id = i
                            .checked_sub(1)
                            .and_then(|i| in_ids.get(i).cloned())
                            .unwrap_or_default();
                        this.set_audio(a, cx);
                    }))),
            )],
        );

        let modes = [
            (
                Activation::Voice,
                "Voice activation",
                "Transmits when you speak above the level below.",
            ),
            (
                Activation::Ptt,
                "Push to talk",
                "Transmits only while you hold a key.",
            ),
            (
                Activation::Continuous,
                "Continuous",
                "Always transmits while you are unmuted.",
            ),
        ];
        let mut cards = div()
            .id("vs-modes")
            .role(gpui::Role::RadioGroup)
            .aria_label("When the microphone transmits")
            .flex()
            .flex_col()
            .gap(theme::sp(6.));
        for (i, (mode, label, about)) in modes.into_iter().enumerate() {
            let on = audio.activation == mode;
            let a = audio.clone();
            cards = cards.child(
                div()
                    .id(("vs-mode", i))
                    .role(gpui::Role::RadioButton)
                    .aria_toggled(gpui::Toggled::from(on))
                    .aria_label(label)
                    .flex()
                    .items_start()
                    .gap(theme::sp(10.))
                    .py(theme::sp(10.))
                    .px(theme::sp(12.))
                    .rounded(theme::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if on {
                        theme::ACCENT_LINE
                    } else {
                        theme::BORDER
                    })
                    .when(on, |d| d.bg(theme::ACCENT_TINT))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut a = a.clone();
                        a.activation = mode;
                        this.set_audio(a, cx);
                    }))
                    .child(
                        div()
                            .mt(theme::sp(3.5))
                            .child(super::channel_form::radio(on)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(theme::TEXT_BODY)
                                    .line_height(theme::sp(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT)
                                    .child(label),
                            )
                            .child(small(about)),
                    ),
            );
        }
        let mut transmit = vec![cards.into_any_element()];
        let level = self.test.as_ref().map_or(METER_MIN, |t| t.level);
        let open = self.test.as_ref().is_some_and(|t| t.open);
        match audio.activation {
            Activation::Voice => {
                let mark = meter_share(f32::from(audio.sensitivity));
                transmit.push(field(
                    format!("Voice activation level: {} dB", audio.sensitivity),
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .child(
                            // `.vmeter__bar`: the level behind the marker.
                            div()
                                .id("vs-meter")
                                .role(gpui::Role::Meter)
                                .aria_label("Microphone level")
                                .relative()
                                .h(theme::sp(10.))
                                .rounded(theme::sp(5.))
                                .overflow_hidden()
                                .bg(theme::RAISED)
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left_0()
                                        .w(gpui::relative(meter_share(level)))
                                        .bg(if open { theme::ONLINE } else { theme::TEXT_3 }),
                                )
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .left(gpui::relative(mark))
                                        .w(theme::sp(2.))
                                        .bg(theme::TEXT),
                                ),
                        )
                        .child(
                            Slider::new(
                                "vs-sensitivity",
                                f32::from(audio.sensitivity),
                                METER_MIN,
                                METER_MAX,
                            )
                            .step(1.)
                            .label("Voice activation level")
                            .on_change(change(|a, v| a.sensitivity = v.round() as i16)),
                        )
                        // The hint is the field's own, 6px below.
                        .child(small(
                            "Speech should pass the marker and background noise should stay below it. Begin the test to see your level.",
                        )),
                ));
                transmit.push(field(
                    format!(
                        "Voice activation release delay: {} ms",
                        audio.voice_release_ms
                    ),
                    Slider::new(
                        "vs-voice-release",
                        f32::from(audio.voice_release_ms),
                        50.,
                        1500.,
                    )
                    .step(10.)
                    .label("Voice activation release delay")
                    .on_change(change(|a, v| a.voice_release_ms = v.round() as u16)),
                ));
            }
            Activation::Ptt => {
                let key = (!audio.ptt_key.is_empty()).then(|| model::hotkey_label(&audio.ptt_key));
                transmit.push(
                    row_text(
                        div()
                            .child("Push-to-talk key: ")
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .child(key.clone().unwrap_or_else(|| "not set".into())),
                            )
                            .flex(),
                    )
                    .into_any_element(),
                );
                if key.is_none() {
                    transmit.push(
                        crate::ui::Alert::new(
                            "info",
                            "Nobody will hear you until a push-to-talk key is set.",
                        )
                        .kind(crate::ui::alert::AlertKind::Info)
                        .into_any_element(),
                    );
                }
                transmit.push(field(
                    format!(
                        "Keep transmitting after release: {} ms",
                        audio.ptt_release_ms
                    ),
                    Slider::new("vs-ptt-release", f32::from(audio.ptt_release_ms), 0., 1000.)
                        .step(50.)
                        .label("Keep transmitting after release")
                        .on_change(change(|a, v| a.ptt_release_ms = v.round() as u16)),
                ));
            }
            Activation::Continuous => {}
        }
        let transmit = group("Transmit", transmit);

        let testing = self.test.is_some();
        let lamp = if testing {
            if open {
                "Transmitting: you should hear yourself"
            } else {
                "Not transmitting"
            }
        } else {
            "The test plays your microphone back to you. Use headphones to avoid echo."
        };
        let lit = open;
        let mut test_rows = vec![
            div()
                .flex()
                .items_center()
                .gap(theme::sp(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .child(
                            div()
                                .flex_none()
                                .size(theme::sp(8.))
                                .rounded_full()
                                .bg(if lit { theme::ONLINE } else { theme::TEXT_3 }),
                        )
                        .child(lamp),
                )
                .child({
                    let b =
                        Button::new("vs-test", if testing { "Stop test" } else { "Begin test" })
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_test(cx)));
                    if testing { b } else { b.primary() }
                })
                .into_any_element(),
        ];
        if let Some(error) = &self.test_error {
            test_rows.push(
                crate::ui::Alert::new("error", error.clone())
                    .kind(crate::ui::alert::AlertKind::Danger)
                    .into_any_element(),
            );
        }

        let mut processing = vec![
            Switch::new(
                "vs-noise",
                audio.noise_suppression,
                "Remove background noise",
            )
            .hint("Uses RNNoise to filter out keyboards, fans and other background noise.")
            .on_change(toggle(|a, on| a.noise_suppression = on))
            .into_any_element(),
            Switch::new("vs-echo", audio.echo_cancellation, "Echo cancellation")
                .hint("Stops your speakers feeding back into your microphone.")
                .on_change(toggle(|a, on| a.echo_cancellation = on))
                .into_any_element(),
        ];
        if audio.activation == Activation::Voice {
            processing.push(
                Switch::new("vs-auto", audio.auto_sensitivity, "Automatic sensitivity")
                    .hint("Raise the activation level above steady background noise. The slider sets the lowest level.")
                    .on_change(toggle(|a, on| a.auto_sensitivity = on))
                    .into_any_element(),
            );
        }
        processing.push(
            Switch::new("vs-gain", audio.auto_gain_control, "Automatic gain")
                .hint("Evens out your volume as you move closer to or further from the microphone.")
                .on_change(toggle(|a, on| a.auto_gain_control = on))
                .into_any_element(),
        );

        let a = audio.clone();
        let mut playback = vec![
            field(
                "Speakers",
                Select::new("vs-output", out_names, out_at)
                    .large()
                    .label("Speakers")
                    .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                        let mut a = a.clone();
                        a.output_id = i
                            .checked_sub(1)
                            .and_then(|i| out_ids.get(i).cloned())
                            .unwrap_or_default();
                        this.set_audio(a, cx);
                    }))),
            ),
            field(
                format!("Voice volume: {}%", (audio.output_volume * 100.).round()),
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(6.))
                    .child(
                        Slider::new("vs-volume", audio.output_volume, 0., 1.)
                            .step(0.05)
                            .label("Voice volume")
                            .on_change(change(|a, v| a.output_volume = v)),
                    )
                    .child(small(
                        "Everyone in the channel and their screen shares. Right-click a person to turn only them down.",
                    )),
            ),
        ];
        let session = self.session.read(cx);
        if let Some(profile) = session.profile().cloned() {
            let prefs = profile.sounds();
            let volume = prefs.sound_volume;
            playback.push(field(
                format!("Sound pack volume: {}%", (volume * 100.).round()),
                Slider::new("vs-sound-volume", volume, 0., 1.)
                    .step(0.05)
                    .label("Sound pack volume")
                    .on_change(style::owned(cx.listener(move |this, v: &f32, _, cx| {
                        let mut p = prefs.clone();
                        p.sound_volume = *v;
                        let _ = p.save(&profile);
                        this.session.update(cx, |s, _| {
                            if let Some(sounds) = s.sounds.as_mut() {
                                sounds.prefs.sound_volume = *v;
                            }
                        });
                        cx.notify();
                    }))),
            ));
        }
        if session.sounds.is_some() {
            playback.push(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(10.))
                    .child(row_text(
                        div().child("Check that the speakers above are the ones you hear."),
                    ))
                    .child(
                        Button::new("vs-test-sound", "Play test sound")
                            .small()
                            .icon("volume_up")
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = this.session.read(cx).sounds.as_ref() {
                                    s.player.play(&s.prefs, "connected", true, &s.output);
                                }
                            })),
                    )
                    .into_any_element(),
            );
        }

        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(microphone)
            .child(transmit)
            .child(group("Test", test_rows))
            .child(group("Processing", processing))
            .child(group("Playback", playback))
            .into_any_element()
    }

    fn sounds_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(profile) = self.session.read(cx).profile().cloned() else {
            return hint("Sign in to change sounds.");
        };
        let prefs = profile.sounds();
        let packs = profile.sound_packs();
        let mut names: Vec<String> = packs.iter().map(|(_, n)| n.clone()).collect();
        let ids: Vec<String> = packs.iter().map(|(i, _)| i.clone()).collect();
        if names.is_empty() {
            names.push("Tones".into());
        }
        let at = ids.iter().position(|i| *i == prefs.sound_pack).unwrap_or(0);
        let save = {
            let profile = profile.clone();
            move |p: invid_core::sounds::Preferences| {
                let _ = p.save(&profile);
            }
        };
        let (s1, s2, s3) = (save.clone(), save.clone(), save.clone());
        let (p1, p2, p3) = (prefs.clone(), prefs.clone(), prefs.clone());
        let mut events = Vec::new();
        for (i, e) in invid_core::sounds::EVENTS.iter().enumerate() {
            let on = prefs.enabled(e.id);
            let p = prefs.clone();
            let save = save.clone();
            let id = e.id;
            events.push(
                Switch::new(("vs-sound", i), on, e.label)
                    .on_change(style::owned(cx.listener(move |_, _: &bool, _, cx| {
                        let mut p = p.clone();
                        p.toggle(id);
                        save(p);
                        cx.notify();
                    })))
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group(
                "Sound pack",
                [
                    Select::new("vs-pack", names, at)
                        .large()
                        .label("Sound pack")
                        .on_change(style::owned(cx.listener(move |_, i: &usize, _, cx| {
                            let mut p = p1.clone();
                            if let Some(id) = ids.get(*i) {
                                p.sound_pack = id.clone();
                            }
                            s1(p);
                            cx.notify();
                        })))
                        .into_any_element(),
                    Slider::new("vs-sound-volume", prefs.sound_volume * 100., 0., 100.)
                        .label("Sound volume")
                        .on_change(style::owned(cx.listener(move |_, v: &f32, _, cx| {
                            let mut p = p2.clone();
                            p.sound_volume = v / 100.;
                            s2(p);
                            cx.notify();
                        })))
                        .into_any_element(),
                    Slider::new("vs-mention-volume", prefs.mention_volume * 100., 0., 100.)
                        .label("Mention volume")
                        .on_change(style::owned(cx.listener(move |_, v: &f32, _, cx| {
                            let mut p = p3.clone();
                            p.mention_volume = v / 100.;
                            s3(p);
                            cx.notify();
                        })))
                        .into_any_element(),
                ],
            ))
            .child(group("Play a sound when", events))
            .into_any_element()
    }

    fn hotkeys_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(profile) = self.session.read(cx).profile().cloned() else {
            return hint("Sign in to change hotkeys.");
        };
        let settings = profile.voice_settings();
        let audio = self.audio(cx);
        let keys: Vec<(usize, String)> = HotkeyAction::ALL
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let k = settings.keys_for(*a).map(str::to_owned).unwrap_or_else(|| {
                    if *a == HotkeyAction::PushToTalk {
                        audio.ptt_key.clone()
                    } else {
                        String::new()
                    }
                });
                (i, k)
            })
            .collect();
        let refs: Vec<(usize, &str)> = keys.iter().map(|(i, k)| (*i, k.as_str())).collect();
        let conflicts = model::hotkey_conflicts(&refs);
        let status = self.session.read(cx).hotkeys.status.clone();
        let global = settings.global_hotkeys;
        let mut rows = Vec::new();
        for (i, action) in HotkeyAction::ALL.iter().enumerate() {
            let action = *action;
            let k = &keys[i].1;
            let recording = self.recording == Some(action);
            let clash = conflicts.contains(&i);
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(8.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(theme::TEXT_CONTROL)
                            .child(action.label()),
                    )
                    .when(clash, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(theme::sp(4.))
                                .text_size(theme::TEXT_META)
                                .text_color(theme::WARN)
                                .child(Icon::new("warning").size(theme::sp(14.)).color(theme::WARN))
                                .child("Also used by another action"),
                        )
                    })
                    .child(
                        Button::new(
                            ("vs-hotkey", i),
                            if recording {
                                "Press keys…".to_string()
                            } else if k.is_empty() {
                                "Set".to_string()
                            } else {
                                model::hotkey_label(k)
                            },
                        )
                        .small()
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.recording = Some(action);
                                window.focus(&this.focus, cx);
                                cx.notify();
                            },
                        )),
                    )
                    .when(!k.is_empty(), |d| {
                        d.child(
                            crate::ui::IconButton::new(
                                ("vs-hotkey-clear", i),
                                "close",
                                format!("Clear {}", action.label()),
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.set_hotkey(action, "", cx)),
                            ),
                        )
                    })
                    .into_any_element(),
            );
        }
        let p = profile.clone();
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group(
                "Hotkeys",
                [
                    Switch::new("vs-global", global, "Work while Invid isn't focused")
                        .hint(if status.is_empty() {
                            SharedString::default()
                        } else {
                            status.into()
                        })
                        .on_change(style::owned(cx.listener(move |this, on: &bool, _, cx| {
                            let mut s = p.voice_settings();
                            s.global_hotkeys = *on;
                            let _ = p.save_voice_settings(&s);
                            this.session.update(cx, |s, cx| s.bind_hotkeys(cx));
                            cx.notify();
                        })))
                        .into_any_element(),
                    hint("Click a hotkey, then press the keys. Escape cancels; Backspace clears."),
                ],
            ))
            .child(group("Actions", rows))
            .into_any_element()
    }

    /// Binds an action; push to talk also sets the audio settings' key.
    fn set_hotkey(&mut self, action: HotkeyAction, keys: &str, cx: &mut Context<Self>) {
        let Some(profile) = self.session.read(cx).profile().cloned() else {
            return;
        };
        let mut s = profile.voice_settings();
        hotkeys::bind(&mut s, action, keys);
        let _ = profile.save_voice_settings(&s);
        if action == HotkeyAction::PushToTalk {
            let mut a = self.audio(cx);
            a.ptt_key = keys.to_owned();
            self.set_audio(a, cx);
        } else {
            self.session.update(cx, |s, cx| s.bind_hotkeys(cx));
        }
        self.recording = None;
        cx.notify();
    }

    fn record(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.recording else { return };
        if event.is_held {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => {
                self.recording = None;
                cx.notify();
            }
            "backspace" => self.set_hotkey(action, "", cx),
            _ => {
                if let Some(keys) = hotkeys::shortcut(&event.keystroke) {
                    self.set_hotkey(action, &keys, cx);
                }
            }
        }
        cx.stop_propagation();
    }

    fn away_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(profile) = self.session.read(cx).profile().cloned() else {
            return hint("Sign in to change away settings.");
        };
        let prefs = profile.away_preferences();
        let choices: [(u16, &str); 6] = [
            (0, "Never"),
            (5, "5 minutes"),
            (10, "10 minutes"),
            (15, "15 minutes"),
            (30, "30 minutes"),
            (60, "1 hour"),
        ];
        let at = choices
            .iter()
            .position(|(m, _)| *m == prefs.minutes)
            .unwrap_or(2);
        let (pa, pb) = (profile.clone(), profile.clone());
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group(
                "Away",
                [
                    Select::new("vs-away", choices.map(|(_, l)| l), at)
                        .large()
                        .label("Go away after no activity for")
                        .on_change(style::owned(cx.listener(move |_, i: &usize, _, cx| {
                            let mut p = pa.away_preferences();
                            p.minutes = choices[*i].0;
                            let _ = pa.save_away_preferences(p);
                            cx.notify();
                        })))
                        .into_any_element(),
                    Switch::new("vs-away-mute", prefs.mute, "Mute my microphone while away")
                        .on_change(style::owned(cx.listener(move |_, on: &bool, _, cx| {
                            let mut p = pb.away_preferences();
                            p.mute = *on;
                            let _ = pb.save_away_preferences(p);
                            cx.notify();
                        })))
                        .into_any_element(),
                ],
            ))
            .into_any_element()
    }

    fn notifications_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return hint("Connect to a server to choose its notifications.");
        };
        let Some(profile) = session.profile().cloned() else {
            return hint("");
        };
        let server = view.community.server.id.clone();
        let name = view.community.server.name.clone();
        let prefs = profile.server_notify(&server);
        let at = match prefs.level {
            NotifyLevel::All => 0,
            NotifyLevel::Mentions => 1,
            NotifyLevel::Nothing => 2,
        };
        let send = {
            let session = self.session.clone();
            move |p: invid_core::voice_settings::ServerNotify, cx: &mut App| {
                session.read(cx).send(Command::Notify(p));
            }
        };
        let (s1, s2, s3, s4) = (send.clone(), send.clone(), send.clone(), send.clone());
        let (p1, p2, p3, p4) = (prefs.clone(), prefs.clone(), prefs.clone(), prefs.clone());
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group(
                "This server",
                [
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name)
                        .into_any_element(),
                    Segmented::new(
                        "vs-notify",
                        ["All messages", "Only @mentions", "Nothing"],
                        at,
                    )
                    .on_change(style::owned(cx.listener(move |_, i: &usize, _, cx| {
                        let mut p = p1.clone();
                        p.level = match i {
                            0 => NotifyLevel::All,
                            1 => NotifyLevel::Mentions,
                            _ => NotifyLevel::Nothing,
                        };
                        s1(p, cx);
                    })))
                    .into_any_element(),
                    Switch::new(
                        "vs-everyone",
                        prefs.suppress_everyone,
                        "Suppress @everyone and @here",
                    )
                    .on_change(style::owned(cx.listener(move |_, on: &bool, _, cx| {
                        let mut p = p2.clone();
                        p.suppress_everyone = *on;
                        s2(p, cx);
                    })))
                    .into_any_element(),
                    Switch::new(
                        "vs-roles",
                        prefs.suppress_roles,
                        "Suppress all role @mentions",
                    )
                    .on_change(style::owned(cx.listener(move |_, on: &bool, _, cx| {
                        let mut p = p3.clone();
                        p.suppress_roles = *on;
                        s3(p, cx);
                    })))
                    .into_any_element(),
                    Switch::new("vs-mute-server", prefs.muted, "Mute this server")
                        .on_change(style::owned(cx.listener(move |_, on: &bool, _, cx| {
                            let mut p = p4.clone();
                            p.muted = *on;
                            s4(p, cx);
                        })))
                        .into_any_element(),
                ],
            ))
            .into_any_element()
    }

    fn security_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return hint("Connect to a server to see its security codes and your devices there.");
        };
        let security = view.community.security.clone();
        let developer = view.community.developer.clone();
        let on = view.community.developer_on;
        let stats = view.community.stats;
        let mut rows = vec![
            hint(
                "Others compare your security code with what their app shows for you. If they match, nobody is in between.",
            ),
            super::screen::fingerprint_box(
                security
                    .own_code
                    .clone()
                    .unwrap_or_else(|| "Loading…".into()),
            )
            .into_any_element(),
        ];
        for d in &security.own_devices {
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(8.))
                    .text_size(theme::TEXT_META)
                    .child(
                        Icon::new("devices")
                            .size(theme::sp(16.))
                            .color(theme::TEXT_3),
                    )
                    .child(
                        div()
                            .flex_1()
                            .font(style::mono_font())
                            .truncate()
                            .child(d.device_id.clone()),
                    )
                    .when(d.current, |e| {
                        e.child(div().text_color(theme::ONLINE).child("This device"))
                    })
                    .into_any_element(),
            );
        }
        let mut dev = vec![
            Switch::new("vs-dev", on, "Show developer figures")
                .on_change(style::owned(cx.listener(|this, on: &bool, _, cx| {
                    this.session
                        .update(cx, |s, _| s.request(Request::DeveloperStats(*on)));
                })))
                .into_any_element(),
        ];
        if on {
            if let Some(s) = stats {
                dev.push(
                    div()
                        .flex()
                        .flex_col()
                        .text_size(theme::TEXT_META)
                        .font(style::mono_font())
                        .child(format!(
                            "sent {} ({}/s), loss {}",
                            model::format_bytes(s.bytes_sent),
                            model::format_bytes(s.rate_sent as u64),
                            model::percent(s.loss_sent)
                        ))
                        .child(format!(
                            "received {} ({}/s), loss {}",
                            model::format_bytes(s.bytes_received),
                            model::format_bytes(s.rate_received as u64),
                            model::percent(s.loss_received)
                        ))
                        .child(format!("voice bitrate {} kbps", s.voice_bitrate / 1000))
                        .into_any_element(),
                );
            }
            for (k, v) in developer {
                dev.push(
                    div()
                        .flex()
                        .justify_between()
                        .text_size(theme::TEXT_META)
                        .font(style::mono_font())
                        .child(k)
                        .child(format!("{v}"))
                        .into_any_element(),
                );
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group("Your security code", rows))
            .child(group("Developer", dev))
            .into_any_element()
    }
}

impl Render for VoicePrefs {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            "sounds" => self.sounds_tab(cx),
            "hotkeys" => self.hotkeys_tab(cx),
            "away" => self.away_tab(cx),
            "notifications" => self.notifications_tab(cx),
            "security" => self.security_tab(cx),
            _ => self.audio_tab(cx),
        };
        div()
            .id("voice-settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::record))
            .w_full()
            .child(body)
    }
}

#[cfg(test)]
mod meter_tests {
    use super::*;

    #[test]
    fn the_meter_and_the_activation_slider_share_one_scale() {
        assert_eq!(meter_share(METER_MIN), 0.);
        assert_eq!(meter_share(METER_MAX), 1.);
        assert_eq!(meter_share(-35.), 0.5);
        assert_eq!(meter_share(-100.), 0.);
        assert_eq!(meter_share(6.), 1.);
    }
}
