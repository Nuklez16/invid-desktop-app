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
    let view = cx.new(|cx| VoicePrefs::new(session, cx));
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

pub struct VoicePrefs {
    session: Entity<VoiceSession>,
    pub tab: &'static str,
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

    fn audio_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let audio = self.audio(cx);
        let devices = self
            .session
            .read(cx)
            .connected_view()
            .and_then(|v| v.voice.devices.clone())
            .unwrap_or_else(invid_core::audio_profile::list_devices);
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
        let a1 = audio.clone();
        let a2 = audio.clone();
        let a3 = audio.clone();
        let a4 = audio.clone();
        let a5 = audio.clone();
        let a6 = audio.clone();
        let a7 = audio.clone();
        let a8 = audio.clone();
        let activation = match audio.activation {
            Activation::Voice => 0,
            Activation::Ptt => 1,
            Activation::Continuous => 2,
        };
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(24.))
            .child(group(
                "Devices",
                [
                    Select::new("vs-input", in_names, in_at)
                        .large()
                        .label("Microphone")
                        .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                            let mut a = a1.clone();
                            a.input_id = i
                                .checked_sub(1)
                                .and_then(|i| in_ids.get(i).cloned())
                                .unwrap_or_default();
                            this.set_audio(a, cx);
                        })))
                        .into_any_element(),
                    Select::new("vs-output", out_names, out_at)
                        .large()
                        .label("Speakers")
                        .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                            let mut a = a2.clone();
                            a.output_id = i
                                .checked_sub(1)
                                .and_then(|i| out_ids.get(i).cloned())
                                .unwrap_or_default();
                            this.set_audio(a, cx);
                        })))
                        .into_any_element(),
                    Slider::new("vs-volume", audio.output_volume * 100., 0., 100.)
                        .step(1.)
                        .label("Output volume")
                        .on_change(style::owned(cx.listener(move |this, v: &f32, _, cx| {
                            let mut a = a3.clone();
                            a.output_volume = v / 100.;
                            this.set_audio(a, cx);
                        })))
                        .into_any_element(),
                ],
            ))
            .child(group(
                "Input mode",
                [
                    Segmented::new(
                        "vs-activation",
                        ["Voice activity", "Push to talk", "Always on"],
                        activation,
                    )
                    .on_change(style::owned(cx.listener(move |this, i: &usize, _, cx| {
                        let mut a = a4.clone();
                        a.activation = match i {
                            1 => Activation::Ptt,
                            2 => Activation::Continuous,
                            _ => Activation::Voice,
                        };
                        this.set_audio(a, cx);
                    })))
                    .into_any_element(),
                    if audio.activation == Activation::Voice {
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::sp(8.))
                            .child(
                                Switch::new(
                                    "vs-auto",
                                    audio.auto_sensitivity,
                                    "Set sensitivity automatically",
                                )
                                .on_change(style::owned(
                                    cx.listener(move |this, on: &bool, _, cx| {
                                        let mut a = a5.clone();
                                        a.auto_sensitivity = *on;
                                        this.set_audio(a, cx);
                                    }),
                                )),
                            )
                            .when(!audio.auto_sensitivity, |d| {
                                d.child(
                                    Slider::new(
                                        "vs-sensitivity",
                                        f32::from(audio.sensitivity),
                                        -100.,
                                        0.,
                                    )
                                    .step(1.)
                                    .label("Sensitivity (dB)")
                                    .on_change(style::owned(cx.listener(
                                        move |this, v: &f32, _, cx| {
                                            let mut a = a6.clone();
                                            a.sensitivity = *v as i16;
                                            this.set_audio(a, cx);
                                        },
                                    ))),
                                )
                            })
                            .into_any_element()
                    } else if audio.activation == Activation::Ptt {
                        let keys = if audio.ptt_key.is_empty() {
                            "Not set".to_string()
                        } else {
                            model::hotkey_label(&audio.ptt_key)
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(8.))
                            .child(
                                div()
                                    .text_size(theme::TEXT_CONTROL)
                                    .child(format!("Push to talk: {keys}")),
                            )
                            .child(hint("Change it under Hotkeys."))
                            .into_any_element()
                    } else {
                        hint("Your microphone is always sending while you aren't muted.")
                    },
                ],
            ))
            .child(group(
                "Processing",
                [
                    Switch::new("vs-noise", audio.noise_suppression, "Noise suppression")
                        .on_change(style::owned(cx.listener(move |this, on: &bool, _, cx| {
                            let mut a = a7.clone();
                            a.noise_suppression = *on;
                            this.set_audio(a, cx);
                        })))
                        .into_any_element(),
                    Switch::new("vs-echo", audio.echo_cancellation, "Echo cancellation")
                        .on_change(style::owned(cx.listener(move |this, on: &bool, _, cx| {
                            let mut a = a8.clone();
                            a.echo_cancellation = *on;
                            this.set_audio(a, cx);
                        })))
                        .into_any_element(),
                ],
            ))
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
