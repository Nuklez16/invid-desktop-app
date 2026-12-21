//! Voice hotkeys (`hotkeys.ts`): the 13 actions, held or pressed, while
//! Invid has the focus and, when allowed, system-wide. Push to talk keeps
//! `AudioPrefs::ptt_key` and the hotkey list in step. System-wide keys use
//! the global-hotkey crate, or on Wayland the desktop's GlobalShortcuts
//! portal (`portal.rs`), every bound key as 1.0.0 did.
use super::session::VoiceSession;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use gpui::{Context, Keystroke, Task};
use invid_core::{
    audio_profile::Activation,
    voice::Command,
    voice_settings::{HotkeyAction, VoiceSettings},
};

/// A keystroke as stored ("Control+Shift+KeyT", "F8", "Space").
pub fn shortcut(k: &Keystroke) -> Option<String> {
    let key = k.key.as_str();
    let mut s = String::new();
    for (on, name) in [
        (k.modifiers.control, "Control+"),
        (k.modifiers.alt, "Alt+"),
        (k.modifiers.shift, "Shift+"),
        (k.modifiers.platform, "Super+"),
    ] {
        if on {
            s.push_str(name);
        }
    }
    // Linux/XKB uses underscored names for lock keys.
    let named = match key.to_ascii_lowercase().as_str() {
        "caps_lock" | "capslock" => Some("CapsLock"),
        "scroll_lock" | "scrolllock" => Some("ScrollLock"),
        "num_lock" | "numlock" => Some("NumLock"),
        "pause" => Some("Pause"),
        "insert" => Some("Insert"),
        "delete" => Some("Delete"),
        "home" => Some("Home"),
        "end" => Some("End"),
        "pageup" => Some("PageUp"),
        "pagedown" => Some("PageDown"),
        "space" | " " => Some("Space"),
        _ => None,
    };
    if let Some(name) = named {
        s.push_str(name);
    } else if key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
    {
        s.push_str(&key.to_ascii_uppercase());
    } else if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() {
        s.push_str("Key");
        s.push_str(&key.to_ascii_uppercase());
    } else if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() {
        s.push_str("Digit");
        s.push_str(key);
    } else {
        return None;
    }
    Some(s)
}

/// 1.0.0's `isBareKey`: a combination without a modifier (and not a
/// function key), so typing that key would set it off.
pub fn bare(keys: &str) -> bool {
    // Lock keys and Pause type nothing.
    let typeless = matches!(keys, "CapsLock" | "ScrollLock" | "NumLock" | "Pause");
    !keys.is_empty() && !keys.contains('+') && !typeless && {
        let f = keys.strip_prefix('F');
        !f.is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
    }
}

struct Grab {
    manager: GlobalHotKeyManager,
    keys: Vec<HotKey>,
    _task: Task<()>,
}

impl Drop for Grab {
    fn drop(&mut self) {
        for k in &self.keys {
            let _ = self.manager.unregister(*k);
        }
    }
}

/// The bound hotkeys while a server is connected.
#[derive(Default)]
pub struct Hotkeys {
    bound: Vec<(String, HotkeyAction)>,
    global: bool,
    grab: Option<Grab>,
    /// Shown under the setting: "System-wide", or why not.
    pub status: String,
    /// Why no combination is system-wide (the desktop offers no portal),
    /// shown over the list as 1.0.0's `note`.
    pub note: Option<String>,
    /// Combinations the system or the desktop did not take, which only
    /// work while Invid has the focus.
    pub failed: Vec<String>,
    /// The trigger the desktop chose for a combination, when it differs.
    pub triggers: Vec<(String, String)>,
    down: Vec<HotkeyAction>,
    /// The portal's binding; dropping it lets go of the keys.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    portal: Option<futures_channel::oneshot::Sender<()>>,
    /// The combinations the portal bound, which the window then leaves to it.
    portal_keys: Vec<String>,
    /// Counts bindings, so a late answer for an old one is ignored.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    generation: u64,
}

impl Hotkeys {
    /// Binds what the settings say, if it changed.
    pub fn apply(
        &mut self,
        settings: &VoiceSettings,
        ptt_key: &str,
        activation: Activation,
        cx: &mut Context<VoiceSession>,
    ) {
        let mut bound: Vec<(String, HotkeyAction)> = settings
            .hotkeys
            .iter()
            .filter(|h| !h.keys.is_empty())
            .map(|h| (h.keys.clone(), h.action))
            .collect();
        if activation == Activation::Ptt
            && !ptt_key.is_empty()
            && !bound.iter().any(|(_, a)| *a == HotkeyAction::PushToTalk)
        {
            bound.push((ptt_key.to_owned(), HotkeyAction::PushToTalk));
        }
        if bound == self.bound && settings.global_hotkeys == self.global {
            return;
        }
        let released = self.release();
        if !released.is_empty() {
            // Let go of what was held under the old bindings.
            let session = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = session.update(cx, |s, cx| {
                    for action in released {
                        s.hotkey(action, false, cx);
                    }
                });
            });
        }
        self.bound = bound;
        self.global = settings.global_hotkeys;
        self.grab = None;
        self.portal = None;
        self.portal_keys.clear();
        self.note = None;
        self.failed.clear();
        self.triggers.clear();
        self.generation += 1;
        if !self.global || self.bound.is_empty() {
            self.status = if self.global {
                String::new()
            } else {
                "While Invid has the focus".into()
            };
            return;
        }
        #[cfg(target_os = "linux")]
        if super::portal::wayland() {
            self.bind_portal(cx);
            return;
        }
        let Ok(manager) = GlobalHotKeyManager::new() else {
            self.status = "Global shortcuts unavailable · Invid must have focus".into();
            return;
        };
        // Each combination once; every action bound to it runs.
        let mut keys = Vec::new();
        let mut ids: Vec<(u32, HotkeyAction)> = Vec::new();
        let mut combinations: Vec<&String> = Vec::new();
        for (k, _) in &self.bound {
            if !combinations.contains(&k) {
                combinations.push(k);
            }
        }
        for k in combinations {
            match k.parse::<HotKey>() {
                Ok(h) if manager.register(h).is_ok() => {
                    keys.push(h);
                    ids.extend(
                        self.bound
                            .iter()
                            .filter(|(bound, _)| bound == k)
                            .map(|(_, a)| (h.id(), *a)),
                    );
                }
                _ => self.failed.push(k.clone()),
            }
        }
        if keys.is_empty() {
            self.status = "Global shortcuts unavailable · Invid must have focus".into();
            return;
        }
        let events = GlobalHotKeyEvent::receiver();
        while events.try_recv().is_ok() {}
        let timer = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                timer.timer(std::time::Duration::from_millis(10)).await;
                while let Ok(e) = events.try_recv() {
                    let pressed = e.state() == HotKeyState::Pressed;
                    let actions: Vec<HotkeyAction> = ids
                        .iter()
                        .filter(|(id, _)| *id == e.id())
                        .map(|(_, a)| *a)
                        .collect();
                    for action in actions {
                        if this
                            .update(cx, |s, cx| s.hotkey(action, pressed, cx))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
        });
        self.grab = Some(Grab {
            manager,
            keys,
            _task: task,
        });
        self.status = "System-wide".into();
    }

    /// Binds every combination through the desktop's portal (`bindPortal`).
    #[cfg(target_os = "linux")]
    fn bind_portal(&mut self, cx: &mut Context<VoiceSession>) {
        let mut shortcuts: Vec<(String, String)> = Vec::new();
        for (keys, action) in &self.bound {
            match shortcuts.iter_mut().find(|(k, _)| k == keys) {
                Some((_, label)) => {
                    label.push_str(", ");
                    label.push_str(action.label());
                }
                None => shortcuts.push((keys.clone(), action.label().to_owned())),
            }
        }
        let (stop, stopped) = futures_channel::oneshot::channel();
        self.portal = Some(stop);
        self.status = "Waiting for desktop permission…".into();
        let generation = self.generation;
        let (answer, answered) = futures_channel::oneshot::channel();
        let (send, mut events) = futures_channel::mpsc::unbounded();
        cx.background_executor()
            .spawn(super::portal::run(
                shortcuts,
                stopped,
                move |bound| {
                    let _ = answer.send(bound);
                },
                move |keys, pressed| send.unbounded_send((keys, pressed)).is_ok(),
            ))
            .detach();
        cx.spawn(async move |this, cx| {
            use futures_util::StreamExt;
            let Ok(bound) = answered.await else {
                return;
            };
            let current = this
                .update(cx, |s, cx| {
                    let h = &mut s.hotkeys;
                    if h.generation != generation {
                        return false;
                    }
                    match bound {
                        super::portal::Bound::Keys(keys) => {
                            let triggers: Vec<String> = keys
                                .iter()
                                .filter(|(_, t)| !t.is_empty())
                                .map(|(_, t)| t.clone())
                                .collect();
                            h.triggers = keys
                                .iter()
                                .filter(|(_, t)| !t.is_empty())
                                .cloned()
                                .collect();
                            h.portal_keys = keys.into_iter().map(|(k, _)| k).collect();
                            h.failed = h
                                .bound
                                .iter()
                                .map(|(k, _)| k.clone())
                                .filter(|k| !h.portal_keys.contains(k))
                                .collect();
                            h.failed.dedup();
                            h.status = if h.portal_keys.is_empty() {
                                "The desktop bound none of these · Invid must have focus".into()
                            } else if triggers.is_empty() {
                                "System-wide".into()
                            } else {
                                format!("System-wide · {}", triggers.join(", "))
                            };
                        }
                        super::portal::Bound::Unavailable => {
                            h.portal = None;
                            h.status = "Your desktop doesn't offer system-wide hotkeys to apps, so these work while Invid has the focus. KDE Plasma and GNOME 48 or later offer them.".into();
                            h.note = Some("Your desktop doesn't offer system-wide hotkeys to apps, so these work while Invid Desktop has the focus. KDE Plasma and GNOME 48 or later offer them.".into());
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            while let Some((keys, pressed)) = events.next().await {
                let alive = this.update(cx, |s, cx| {
                    if s.hotkeys.generation != generation || !s.hotkeys.portal_keys.contains(&keys)
                    {
                        return;
                    }
                    let actions: Vec<HotkeyAction> = s
                        .hotkeys
                        .bound
                        .iter()
                        .filter(|(k, _)| *k == keys)
                        .map(|(_, a)| *a)
                        .collect();
                    for action in actions {
                        s.hotkey(action, pressed, cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// The held keys let go of (bindings changed, focus lost): the caller
    /// runs each one's release.
    pub fn release(&mut self) -> Vec<HotkeyAction> {
        std::mem::take(&mut self.down)
            .into_iter()
            .filter(|a| a.held())
            .collect()
    }

    /// Whether keys are grabbed system-wide, so focus does not matter.
    pub fn system_wide(&self) -> bool {
        self.grab.is_some() || !self.portal_keys.is_empty()
    }

    /// A key pressed in the window: the actions bound to it (each runs,
    /// as 1.0.0 ran them), when the system-wide grab does not already see
    /// it.
    pub fn key(&self, k: &Keystroke) -> Vec<HotkeyAction> {
        let Some(s) = shortcut(k) else {
            return Vec::new();
        };
        let grabbed = self
            .grab
            .as_ref()
            .is_some_and(|_| !self.failed.contains(&s));
        if grabbed || self.portal_keys.contains(&s) {
            return Vec::new();
        }
        self.bound
            .iter()
            .filter(|(keys, _)| *keys == s)
            .map(|(_, a)| *a)
            .collect()
    }

    /// Release the physical key even if its modifiers were released first.
    pub fn key_up(&self, k: &Keystroke) -> Vec<HotkeyAction> {
        let Some(key) = shortcut(&Keystroke {
            modifiers: Default::default(),
            ..k.clone()
        }) else {
            return self.key(k);
        };
        self.bound
            .iter()
            .filter(|(keys, action)| {
                keys.rsplit('+').next() == Some(key.as_str())
                    && self.down.contains(action)
                    && !self.portal_keys.contains(keys)
                    && (self.grab.is_none() || self.failed.contains(keys))
            })
            .map(|(_, action)| *action)
            .collect()
    }

    /// The push-to-mute key is held (1.0.0's `pushMuted`).
    pub fn push_muted(&self) -> bool {
        self.down.contains(&HotkeyAction::PushToMute)
    }

    pub fn mark(&mut self, action: HotkeyAction, pressed: bool) -> bool {
        let was = self.down.contains(&action);
        if pressed {
            if was {
                return false;
            }
            self.down.push(action);
        } else {
            self.down.retain(|a| *a != action);
        }
        true
    }
}

impl VoiceSession {
    /// Runs a hotkey's action (`runHotkey`).
    pub fn hotkey(&mut self, action: HotkeyAction, pressed: bool, cx: &mut Context<Self>) {
        if !self.hotkeys.mark(action, pressed) {
            return;
        }
        let Some(view) = super::mute::live_view(self).cloned() else {
            return;
        };
        let voice = &view.voice;
        match action {
            HotkeyAction::PushToTalk => {
                if voice.audio.activation == Activation::Ptt {
                    self.push_to_talk(Some(pressed));
                    // No click while muted, as 1.0.0.
                    if let Some(s) = &self.sounds
                        && !self.quiet
                        && !voice.muted
                    {
                        s.play(if pressed { "ptt_on" } else { "ptt_off" });
                    }
                }
            }
            // Closes the microphone while held without changing the mute
            // others see, and without a sound (1.0.0's `setMuteKey`).
            HotkeyAction::PushToMute => {
                self.send(Command::PushMute(pressed));
                cx.notify();
            }
            _ if !pressed => {}
            HotkeyAction::ToggleMute => self.toggle(super::mute::Toggle::Mute),
            HotkeyAction::ToggleDeafen => self.toggle(super::mute::Toggle::Deafen),
            HotkeyAction::NextInput | HotkeyAction::NextOutput => {
                let capture = action == HotkeyAction::NextInput;
                let devices: Vec<String> = voice
                    .devices
                    .iter()
                    .flatten()
                    .filter(|d| d.capture == capture)
                    .map(|d| d.id.clone())
                    .collect();
                if !devices.is_empty() {
                    let mut audio = (*voice.audio).clone();
                    let current = if capture {
                        &audio.input_id
                    } else {
                        &audio.output_id
                    };
                    let at = devices
                        .iter()
                        .position(|d| d == current)
                        .map_or(0, |i| (i + 1) % devices.len());
                    if capture {
                        audio.input_id = devices[at].clone();
                    } else {
                        audio.output_id = devices[at].clone();
                    }
                    self.send(Command::Audio(audio));
                }
            }
            HotkeyAction::ToggleTransmit => {
                let mut audio = (*voice.audio).clone();
                audio.activation = if audio.activation == Activation::Ptt {
                    Activation::Voice
                } else {
                    Activation::Ptt
                };
                self.send(Command::Audio(audio));
            }
            HotkeyAction::ToggleStreams => {
                let mut audio = (*voice.audio).clone();
                audio.quiet.all = !audio.quiet.all;
                self.send(Command::Audio(audio));
            }
            HotkeyAction::VolumeUp | HotkeyAction::VolumeDown => {
                let mut audio = (*voice.audio).clone();
                let step = if action == HotkeyAction::VolumeUp {
                    0.1
                } else {
                    -0.1
                };
                audio.output_volume = (audio.output_volume + step).clamp(0., 1.);
                self.send(Command::Audio(audio));
            }
            HotkeyAction::ToggleShare => {
                if matches!(voice.share.local, invid_core::share::Local::Idle) {
                    cx.emit(super::session::SessionEvent::OpenShare);
                } else {
                    self.send(Command::StopShare);
                }
            }
            HotkeyAction::ToggleAway => {
                let here = voice.away == invid_core::away::Status::Here;
                self.send(Command::Away(
                    if here {
                        invid_core::away::Status::Manual
                    } else {
                        invid_core::away::Status::Here
                    },
                    false,
                ));
            }
            HotkeyAction::Disconnect => self.disconnect(cx),
        }
    }

    /// Binds the hotkeys the saved settings name.
    pub fn bind_hotkeys(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile().cloned() else {
            return;
        };
        let settings = profile.voice_settings();
        let (ptt, activation) = self
            .connected_view()
            .map(|v| (v.voice.audio.ptt_key.clone(), v.voice.audio.activation))
            .unwrap_or_else(|| {
                let a = profile.audio_prefs();
                (a.ptt_key, a.activation)
            });
        let mut hotkeys = std::mem::take(&mut self.hotkeys);
        hotkeys.apply(&settings, &ptt, activation, cx);
        self.hotkeys = hotkeys;
    }

    /// The window lost the focus: keys held in it are let go of, so push to
    /// talk never stays on (system-wide keys still see their release).
    pub fn window_blurred(&mut self, cx: &mut Context<Self>) {
        if self.hotkeys.system_wide() {
            return;
        }
        for action in self.hotkeys.release() {
            self.hotkey(action, false, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_hotkeys_capture_match_and_release() {
        for (key, stored, label) in [
            ("caps_lock", "CapsLock", "Caps Lock"),
            ("scroll_lock", "ScrollLock", "Scroll Lock"),
            ("num_lock", "NumLock", "Num Lock"),
            ("pause", "Pause", "Pause"),
            ("pageup", "PageUp", "Page Up"),
            ("home", "Home", "Home"),
        ] {
            for (prefix, modifiers) in [
                ("", ""),
                ("ctrl-", "Control+"),
                ("alt-", "Alt+"),
                ("shift-", "Shift+"),
                ("super-", "Super+"),
            ] {
                let stroke = Keystroke::parse_with_os(
                    &format!("{prefix}{key}"),
                    gpui::OperatingSystem::Linux,
                )
                .unwrap();
                let name = format!("{modifiers}{stored}");
                assert_eq!(shortcut(&stroke), Some(name.clone()));
                assert!(name.parse::<HotKey>().is_ok());
                assert!(invid_core::voice_settings::keys_ok(&name));
                let mut hotkeys = Hotkeys {
                    bound: vec![
                        (name, HotkeyAction::ToggleMute),
                        (format!("{modifiers}{stored}"), HotkeyAction::PushToTalk),
                    ],
                    ..Default::default()
                };
                for _ in 0..2 {
                    let actions = hotkeys.key(&stroke);
                    assert_eq!(
                        actions,
                        [HotkeyAction::ToggleMute, HotkeyAction::PushToTalk]
                    );
                    for action in actions {
                        assert!(hotkeys.mark(action, true));
                        assert!(!hotkeys.mark(action, true));
                        assert!(
                            hotkeys
                                .key_up(&Keystroke::parse(key).unwrap())
                                .contains(&action)
                        );
                        assert!(hotkeys.mark(action, false));
                    }
                }
                assert!(hotkeys.release().is_empty());
            }
            assert_eq!(super::super::model::hotkey_label(stored), label);
            assert_eq!(
                shortcut(
                    &Keystroke::parse_with_os(&key.replace('_', ""), gpui::OperatingSystem::Linux)
                        .unwrap()
                )
                .as_deref(),
                Some(stored)
            );
        }
    }

    #[test]
    fn shortcuts_round_trip_for_single_keys_and_combinations() {
        for (key, expected) in [
            ("f8", "F8"),
            ("ctrl-shift-t", "Control+Shift+KeyT"),
            ("alt-x", "Alt+KeyX"),
            ("ctrl-5", "Control+Digit5"),
            ("x", "KeyX"),
            ("5", "Digit5"),
            ("shift-x", "Shift+KeyX"),
            ("space", "Space"),
            ("ctrl-space", "Control+Space"),
        ] {
            let name = shortcut(&Keystroke::parse(key).unwrap()).unwrap();
            assert_eq!(name, expected);
            assert!(name.parse::<HotKey>().is_ok(), "{name}");
            assert!(invid_core::voice_settings::keys_ok(&name));
        }
        assert!(shortcut(&Keystroke::parse("shift").unwrap()).is_none());
    }

    #[test]
    fn one_combination_runs_every_action_bound_to_it() {
        let hotkeys = Hotkeys {
            bound: vec![
                ("Control+KeyM".into(), HotkeyAction::ToggleMute),
                ("F8".into(), HotkeyAction::PushToTalk),
                ("Control+KeyM".into(), HotkeyAction::ToggleDeafen),
            ],
            ..Default::default()
        };
        let ctrl_m = Keystroke::parse("ctrl-m").unwrap();
        assert_eq!(
            hotkeys.key(&ctrl_m),
            [HotkeyAction::ToggleMute, HotkeyAction::ToggleDeafen]
        );
        assert_eq!(
            hotkeys.key(&Keystroke::parse("f8").unwrap()),
            [HotkeyAction::PushToTalk]
        );
        assert!(hotkeys.key(&Keystroke::parse("f9").unwrap()).is_empty());
        assert!(bare("KeyM") && bare("Space") && !bare("F8") && !bare("F12"));
        assert!(!bare("Control+KeyM") && !bare(""));
        assert!(!bare("CapsLock") && !bare("Pause") && bare("Home"));
    }
}
