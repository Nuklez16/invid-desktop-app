//! Voice hotkeys (`hotkeys.ts`): the actions, held or pressed, while
//! Invid has the focus and, when allowed, system-wide. Push to talk keeps
//! `AudioPrefs::ptt_key` and the hotkey list in step. System-wide keys use
//! keyboard and mouse hooks on Windows (`invid_taskbar::hotkeys`), the
//! global-hotkey crate on X11, or on Wayland the desktop's GlobalShortcuts
//! portal (`portal.rs`), every bound key as 1.0.0 did.
//!
//! Push to talk and push to mute start when their key goes down with at
//! least their own modifiers held, and last until that key goes up: Shift
//! or Alt held in a game, and other keys pressed meanwhile, change nothing.
//! The other actions need exactly their modifiers.
use super::session::VoiceSession;
use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};
use gpui::{Context, Keystroke, Task};
use invid_core::{
    audio_profile::Activation,
    voice::Command,
    voice_settings::{Hotkey, HotkeyAction, VoiceSettings},
};
use std::collections::BTreeMap;

/// What a bound key does: an action and, for a whisper, the list it is for.
/// Several whisper keys can be held at once, each of its own list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    action: HotkeyAction,
    list: Option<String>,
}

impl Job {
    #[cfg(any(test, feature = "preview"))]
    pub fn whisper(list: &str) -> Self {
        Self {
            action: HotkeyAction::Whisper,
            list: Some(list.to_owned()),
        }
    }

    /// Lasts while its key is held.
    fn held(&self) -> bool {
        self.action.held()
    }
}

impl From<HotkeyAction> for Job {
    fn from(action: HotkeyAction) -> Self {
        Self { action, list: None }
    }
}

impl From<&Hotkey> for Job {
    fn from(key: &Hotkey) -> Self {
        Self {
            action: key.action,
            list: key.list.clone(),
        }
    }
}

impl PartialEq<HotkeyAction> for Job {
    fn eq(&self, action: &HotkeyAction) -> bool {
        self.action == *action
    }
}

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

/// A mouse button that can be bound: the middle button and the two side
/// buttons. Left and right are left to the app.
pub fn button_name(button: gpui::MouseButton) -> Option<&'static str> {
    use gpui::{MouseButton, NavigationDirection};
    match button {
        MouseButton::Middle => Some("Mouse3"),
        MouseButton::Navigate(NavigationDirection::Back) => Some("Mouse4"),
        MouseButton::Navigate(NavigationDirection::Forward) => Some("Mouse5"),
        _ => None,
    }
}

/// A mouse button with the modifiers held, as stored ("Alt+Mouse4").
pub fn button_shortcut(button: gpui::MouseButton, m: gpui::Modifiers) -> Option<String> {
    let name = button_name(button)?;
    let mut s = String::new();
    for (on, modifier) in [
        (m.control, "Control+"),
        (m.alt, "Alt+"),
        (m.shift, "Shift+"),
        (m.platform, "Super+"),
    ] {
        if on {
            s.push_str(modifier);
        }
    }
    s.push_str(name);
    Some(s)
}

/// A stored combination's key, without its modifiers.
fn key_of(keys: &str) -> &str {
    keys.rsplit('+').next().unwrap_or(keys)
}

/// Whether `pressed` (a key with everything held) sets off `bound`. A held
/// action needs its own modifiers among those held; the others need
/// exactly theirs.
fn sets_off(bound: &str, held: bool, pressed: &str) -> bool {
    if !held {
        return bound == pressed;
    }
    let (mut wanted, mut have) = (bound.rsplit('+'), pressed.rsplit('+'));
    if wanted.next() != have.next() {
        return false;
    }
    let have: Vec<&str> = have.collect();
    wanted.all(|modifier| have.contains(&modifier))
}

/// 1.0.0's `isBareKey`: a combination without a modifier (and not a
/// function key), so typing that key would set it off.
pub fn bare(keys: &str) -> bool {
    // Lock keys, Pause and mouse buttons type nothing.
    let typeless = matches!(
        keys,
        "CapsLock" | "ScrollLock" | "NumLock" | "Pause" | "Mouse3" | "Mouse4" | "Mouse5"
    );
    !keys.is_empty() && !keys.contains('+') && !typeless && {
        let f = keys.strip_prefix('F');
        !f.is_some_and(|n| (1..=2).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
    }
}

/// Whether a combination's key is one of the locks.
pub fn lock_key(keys: &str) -> bool {
    matches!(key_of(keys), "CapsLock" | "ScrollLock" | "NumLock")
}

/// What a bound lock key's note under its row says, on Windows, where the
/// hooks keep the key from Windows (`invid_taskbar::hotkeys`). `None` for
/// other keys. `bound` is every bound combination, `on` whether the lock
/// is on now.
pub fn lock_note(keys: &str, bound: &[&str], on: bool) -> Option<String> {
    use invid_taskbar::hotkeys::{parse, pass_modifiers};
    if !lock_key(keys) {
        return None;
    }
    let key = key_of(keys);
    let (name, job) = lock_job(key);
    let mods = bound
        .iter()
        .filter(|b| key_of(b) == key)
        .filter_map(|b| parse(b))
        .map(|(m, _)| m);
    // The pass is Ctrl + Shift, unless that is a binding too.
    let mut note = match pass_modifiers(mods) {
        Some(_) => format!("Ctrl + Shift + {name} still {job}."),
        None => format!(
            "Ctrl + Shift + {name} is bound too, so to switch {name}, turn on \"{name} also {job}\"."
        ),
    };
    if on {
        note.push_str(&format!(" {name} is on now."));
    }
    Some(note)
}

/// A lock key's name and what it does ("turns capitals on and off").
pub fn lock_job(key: &str) -> (&'static str, &'static str) {
    match key {
        "NumLock" => ("Num Lock", "turns the number pad on and off"),
        "ScrollLock" => ("Scroll Lock", "toggles Scroll Lock"),
        _ => ("Caps Lock", "turns capitals on and off"),
    }
}

/// A lock key's Windows virtual key ("CapsLock" is 0x14).
pub fn lock_virtual_key(key: &str) -> Option<u16> {
    lock_key(key)
        .then(|| invid_taskbar::hotkeys::parse(key_of(key)))
        .flatten()
        .map(|(_, vk)| vk)
}

/// Whether the global-hotkey crate grabs this combination's own key on
/// X11. It grabs F1 for Num Lock, so Num Lock is left to the window.
#[cfg_attr(windows, allow(dead_code))]
fn x11_grabs(keys: &str) -> bool {
    key_of(keys) != "NumLock"
}

#[cfg_attr(windows, allow(dead_code))]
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
    bound: Vec<(String, Job)>,
    /// The names of the connected server's whisper lists, by id.
    whispers: BTreeMap<String, String>,
    global: bool,
    /// Lock keys that still switch their lock while bound (Windows).
    keep_locks: Vec<String>,
    grab: Option<Grab>,
    /// Windows' keyboard and mouse hooks, and the task that runs what they
    /// hear.
    #[cfg(windows)]
    hook: Option<(invid_taskbar::hotkeys::Hook, Task<()>)>,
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
    /// The held keys' jobs, the last pressed last.
    down: Vec<Job>,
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
    /// Binds what the settings say, if it changed. Whisper keys only for
    /// the lists of `server`, the one connected to.
    pub fn apply(
        &mut self,
        settings: &VoiceSettings,
        server: Option<&str>,
        ptt_key: &str,
        activation: Activation,
        cx: &mut Context<VoiceSession>,
    ) {
        let lists = server.map_or(&[][..], |id| settings.whisper_lists(id));
        self.whispers = (lists.iter())
            .map(|list| (list.id.clone(), list.name.clone()))
            .collect();
        let here =
            |list: &Option<String>| (list.as_ref()).is_none_or(|id| self.whispers.contains_key(id));
        let mut bound: Vec<(String, Job)> = settings
            .hotkeys
            .iter()
            .filter(|h| !h.keys.is_empty() && here(&h.list))
            .map(|h| (h.keys.clone(), h.into()))
            .collect();
        if activation == Activation::Ptt
            && !ptt_key.is_empty()
            && !bound.iter().any(|(_, a)| *a == HotkeyAction::PushToTalk)
        {
            bound.push((ptt_key.to_owned(), HotkeyAction::PushToTalk.into()));
        }
        if bound == self.bound
            && settings.global_hotkeys == self.global
            && settings.keep_locks == self.keep_locks
        {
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
        self.keep_locks = settings.keep_locks.clone();
        self.grab = None;
        #[cfg(windows)]
        {
            self.hook = None;
        }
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
        #[cfg(windows)]
        self.bind_hooks(cx);
        #[cfg(not(windows))]
        self.bind_manager(cx);
    }

    /// Binds every combination through Windows' keyboard and mouse hooks.
    #[cfg(windows)]
    fn bind_hooks(&mut self, cx: &mut Context<VoiceSession>) {
        use invid_taskbar::hotkeys::{Combo, Hook, Tracker, parse};
        let mut combos = Vec::new();
        let mut actions = Vec::new();
        for (keys, action) in &self.bound {
            match parse(keys) {
                Some((modifiers, key)) => {
                    combos.push(Combo {
                        modifiers,
                        key,
                        held: action.held(),
                    });
                    actions.push(action.clone());
                }
                None if !self.failed.contains(keys) => self.failed.push(keys.clone()),
                None => {}
            }
        }
        let (send, mut heard) = futures_channel::mpsc::unbounded();
        let hook = (!combos.is_empty())
            .then(|| {
                let kept = self.keep_locks.iter().filter_map(|k| lock_virtual_key(k));
                Hook::start(Tracker::new(combos).keeping(kept), move |index, pressed| {
                    let _ = send.unbounded_send((index, pressed));
                })
            })
            .flatten();
        let Some(hook) = hook else {
            self.status = "Global shortcuts unavailable · Invid must have focus".into();
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            use futures_util::StreamExt;
            while let Some((index, pressed)) = heard.next().await {
                let Some(action) = actions.get(index).cloned() else {
                    continue;
                };
                if this
                    .update(cx, |s, cx| s.hotkey(action, pressed, cx))
                    .is_err()
                {
                    return;
                }
            }
        });
        self.hook = Some((hook, task));
        self.status = "System-wide".into();
    }

    /// Binds every combination with the global-hotkey crate (X11).
    #[cfg(not(windows))]
    fn bind_manager(&mut self, cx: &mut Context<VoiceSession>) {
        use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
        let Ok(manager) = GlobalHotKeyManager::new() else {
            self.status = "Global shortcuts unavailable · Invid must have focus".into();
            return;
        };
        // Each combination once; every action bound to it runs.
        let mut keys = Vec::new();
        let mut ids: Vec<(u32, Job)> = Vec::new();
        let mut combinations: Vec<&String> = Vec::new();
        for (k, _) in &self.bound {
            if !combinations.contains(&k) {
                combinations.push(k);
            }
        }
        for k in combinations {
            match k.parse::<HotKey>() {
                Ok(h) if x11_grabs(k) && manager.register(h).is_ok() => {
                    keys.push(h);
                    ids.extend(
                        self.bound
                            .iter()
                            .filter(|(bound, _)| bound == k)
                            .map(|(_, a)| (h.id(), a.clone())),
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
                    let actions: Vec<Job> = ids
                        .iter()
                        .filter(|(id, _)| *id == e.id())
                        .map(|(_, a)| a.clone())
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
                    label.push_str(&self.label(action));
                }
                None => shortcuts.push((keys.clone(), self.label(action))),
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
                    let actions: Vec<Job> = s
                        .hotkeys
                        .bound
                        .iter()
                        .filter(|(k, _)| *k == keys)
                        .map(|(_, a)| a.clone())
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
    pub fn release(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.down)
            .into_iter()
            .filter(|a| a.held())
            .collect()
    }

    /// The held keys let go of as the window loses the focus: all but those
    /// heard system-wide, whose release is still seen.
    fn blurred(&mut self) -> Vec<Job> {
        let (kept, lost) = std::mem::take(&mut self.down).into_iter().partition(|job| {
            (self.bound.iter()).any(|(keys, bound)| bound == job && self.heard_elsewhere(keys))
        });
        self.down = kept;
        lost.into_iter().filter(Job::held).collect()
    }

    /// What a key's job is called where the desktop lists shortcuts.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn label(&self, job: &Job) -> String {
        match job.list.as_deref().and_then(|id| self.whisper_name(id)) {
            Some(name) => format!("{} to {name}", job.action.label()),
            None => job.action.label().to_owned(),
        }
    }

    /// The name of a whisper list of the connected server.
    pub fn whisper_name(&self, list: &str) -> Option<&str> {
        self.whispers.get(list).map(String::as_str)
    }

    /// The whisper lists whose keys are held, the last pressed last.
    fn whispering(&self) -> Vec<String> {
        self.down.iter().filter_map(|j| j.list.clone()).collect()
    }

    /// Previews and tests: whisper lists by id and name, each on its keys.
    #[cfg(any(test, feature = "preview"))]
    pub fn whispers_for_preview(&mut self, lists: &[(&str, &str, &str)]) {
        for (id, name, keys) in lists {
            self.whispers.insert(id.to_string(), name.to_string());
            self.bound.push((keys.to_string(), Job::whisper(id)));
        }
    }

    /// Whether keys are heard system-wide by this app itself, not a portal.
    fn grabbed(&self) -> bool {
        #[cfg(windows)]
        if self.hook.is_some() {
            return true;
        }
        self.grab.is_some()
    }

    /// Whether a bound combination is heard system-wide, so the window
    /// leaves it alone.
    fn heard_elsewhere(&self, keys: &str) -> bool {
        (self.grabbed() && !self.failed.iter().any(|f| f == keys))
            || self.portal_keys.iter().any(|p| p == keys)
    }

    /// The actions a combination (a key or button with everything held)
    /// sets off in the window.
    fn pressed(&self, pressed: &str) -> Vec<Job> {
        self.bound
            .iter()
            .filter(|(keys, action)| {
                sets_off(keys, action.held(), pressed) && !self.heard_elsewhere(keys)
            })
            .map(|(_, a)| a.clone())
            .collect()
    }

    /// The actions that end as a key or button (without modifiers) goes up
    /// in the window.
    fn released(&self, key: &str) -> Vec<Job> {
        self.bound
            .iter()
            .filter(|(keys, action)| {
                key_of(keys) == key && self.down.contains(action) && !self.heard_elsewhere(keys)
            })
            .map(|(_, action)| action.clone())
            .collect()
    }

    /// A mouse button pressed or let go in the window: the actions bound
    /// to it, as [`Hotkeys::key`] and [`Hotkeys::key_up`].
    pub fn button(
        &self,
        button: gpui::MouseButton,
        modifiers: gpui::Modifiers,
        pressed: bool,
    ) -> Vec<Job> {
        match (pressed, button_name(button)) {
            (_, None) => Vec::new(),
            (true, _) => button_shortcut(button, modifiers)
                .map(|s| self.pressed(&s))
                .unwrap_or_default(),
            (false, Some(name)) => self.released(name),
        }
    }

    /// A key pressed in the window: the actions bound to it (each runs,
    /// as 1.0.0 ran them), when the system-wide grab does not already see
    /// it.
    pub fn key(&self, k: &Keystroke) -> Vec<Job> {
        shortcut(k).map(|s| self.pressed(&s)).unwrap_or_default()
    }

    /// Release the physical key even if its modifiers were released first.
    pub fn key_up(&self, k: &Keystroke) -> Vec<Job> {
        shortcut(&Keystroke {
            modifiers: Default::default(),
            ..k.clone()
        })
        .map(|key| self.released(&key))
        .unwrap_or_default()
    }

    /// The push-to-mute key is held (1.0.0's `pushMuted`).
    pub fn push_muted(&self) -> bool {
        self.down.iter().any(|job| *job == HotkeyAction::PushToMute)
    }

    pub fn mark(&mut self, action: impl Into<Job>, pressed: bool) -> bool {
        let action = action.into();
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
    pub fn hotkey(&mut self, job: impl Into<Job>, pressed: bool, cx: &mut Context<Self>) {
        let job = job.into();
        let action = job.action;
        if !self.hotkeys.mark(job, pressed) {
            return;
        }
        // Told at once, reconnecting or not: a release is never lost, and
        // while a key is held the microphone is kept from the channel.
        match action {
            HotkeyAction::Whisper => self.whisper(self.hotkeys.whispering()),
            // Talks like push to talk, and over the others where this person
            // may. Always held, whatever push to talk does.
            HotkeyAction::PrioritySpeaker => self.priority(pressed),
            // Closes the microphone while held without changing the mute
            // others see, and without a sound (1.0.0's `setMuteKey`).
            HotkeyAction::PushToMute => {
                self.push_mute(pressed);
                cx.notify();
            }
            _ => {}
        }
        let Some(view) = self.voice_view().cloned() else {
            return;
        };
        let voice = &view.voice;
        match action {
            HotkeyAction::PushToTalk => {
                if voice.audio.activation == Activation::Ptt {
                    self.push_to_talk(Some(pressed));
                    // As a switch each press flips it and the release does
                    // nothing; the core keeps the state (`ptt_open`).
                    let on = match (voice.audio.ptt_toggle, pressed) {
                        (false, _) => Some(pressed),
                        (true, true) => Some(!voice.ptt_open),
                        (true, false) => None,
                    };
                    // No click while muted, as 1.0.0.
                    if let Some(s) = &self.sounds
                        && let Some(on) = on
                        && !self.quiet
                        && !voice.muted
                    {
                        s.play(if on { "ptt_on" } else { "ptt_off" });
                    }
                }
            }
            HotkeyAction::PrioritySpeaker => {
                if let Some(s) = &self.sounds
                    && voice.audio.activation == Activation::Ptt
                    && !self.quiet
                    && !voice.muted
                {
                    s.play(if pressed { "ptt_on" } else { "ptt_off" });
                }
            }
            _ if !pressed => {}
            HotkeyAction::Whisper | HotkeyAction::PushToMute => {}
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
            HotkeyAction::Disconnect => self.leave_voice(cx),
            HotkeyAction::ToggleOverlay => self.toggle_overlay(cx),
            HotkeyAction::ToggleRecording => self.toggle_recording(cx),
        }
    }

    /// Binds the hotkeys the saved settings name, and gives every server its
    /// whisper lists: each has its own, and who may whisper to this person
    /// is told to all.
    pub fn bind_hotkeys(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = self.profile().map(|p| p.voice_settings()) {
            for live in self.connections() {
                if let Some(view) = &live.view {
                    let plan = settings.whisper_plan(&view.community.server.id);
                    self.send_to(&live.address, Command::Whispers(plan));
                }
            }
        }
        self.bind_keys(cx);
    }

    /// The binding alone, also as voice goes to another server.
    pub(super) fn bind_keys(&mut self, cx: &mut Context<Self>) {
        // Only while connected: nothing listens for keys, or keeps Caps
        // Lock from its lock, once no server is connected.
        if self.connections().next().is_none() {
            self.unbind_hotkeys();
            return;
        }
        let Some(profile) = self.profile().cloned() else {
            return;
        };
        let settings = profile.voice_settings();
        // The keys are for the lists of the server with voice. Kept through
        // a reconnect, so that whisper keys are too.
        let server = (self.voice_live())
            .and_then(|l| l.view.as_ref())
            .map(|v| v.community.server.id.clone());
        let (ptt, activation) = self
            .voice_view()
            .map(|v| (v.voice.audio.ptt_key.clone(), v.voice.audio.activation))
            .unwrap_or_else(|| {
                let a = profile.audio_prefs();
                (a.ptt_key, a.activation)
            });
        let mut hotkeys = std::mem::take(&mut self.hotkeys);
        hotkeys.apply(&settings, server.as_deref(), &ptt, activation, cx);
        self.hotkeys = hotkeys;
    }

    /// Lets go of every hotkey, as after a disconnect.
    pub fn unbind_hotkeys(&mut self) {
        if self.hotkeys.bound.is_empty() && !self.hotkeys.status.is_empty() {
            return;
        }
        self.hotkeys = Hotkeys {
            status: "Starts when you connect to a server".into(),
            ..Default::default()
        };
    }

    /// The window lost the focus: keys held in it are let go of, so push to
    /// talk never stays on (system-wide keys still see their release).
    pub fn window_blurred(&mut self, cx: &mut Context<Self>) {
        for action in self.hotkeys.blurred() {
            self.hotkey(action, false, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bound_lock_key_says_how_to_switch_its_lock() {
        assert_eq!(
            lock_note("CapsLock", &["CapsLock", "Control+KeyM"], false).as_deref(),
            Some("Ctrl + Shift + Caps Lock still turns capitals on and off.")
        );
        assert_eq!(
            lock_note("CapsLock", &["CapsLock"], true).as_deref(),
            Some("Ctrl + Shift + Caps Lock still turns capitals on and off. Caps Lock is on now.")
        );
        assert_eq!(
            lock_note("Alt+NumLock", &["Alt+NumLock"], false).as_deref(),
            Some("Ctrl + Shift + Num Lock still turns the number pad on and off.")
        );
        assert_eq!(
            lock_note("ScrollLock", &["ScrollLock"], true).as_deref(),
            Some("Ctrl + Shift + Scroll Lock still toggles Scroll Lock. Scroll Lock is on now.")
        );
        // Shift + Caps Lock bound changes nothing.
        for keys in ["Shift+CapsLock", "CapsLock"] {
            assert_eq!(
                lock_note(keys, &["Shift+CapsLock", "CapsLock"], false).as_deref(),
                Some("Ctrl + Shift + Caps Lock still turns capitals on and off.")
            );
        }
        assert_eq!(
            lock_note(
                "Shift+CapsLock",
                &["Shift+CapsLock", "Control+Shift+CapsLock"],
                false
            )
            .as_deref(),
            Some(
                "Ctrl + Shift + Caps Lock is bound too, so to switch Caps Lock, \
                 turn on \"Caps Lock also turns capitals on and off\"."
            )
        );
        assert_eq!(lock_note("F8", &["F8"], true), None);
        assert_eq!(lock_virtual_key("Shift+CapsLock"), Some(0x14));
        assert_eq!(lock_virtual_key("NumLock"), Some(0x90));
        assert_eq!(lock_virtual_key("F8"), None);
    }

    #[test]
    fn num_lock_is_not_grabbed_on_x11() {
        // global-hotkey 0.8 grabs F1 for it.
        assert!(!x11_grabs("NumLock") && !x11_grabs("Control+NumLock"));
        assert!(x11_grabs("CapsLock") && x11_grabs("F1") && x11_grabs("ScrollLock"));
    }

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
                        (name, HotkeyAction::ToggleMute.into()),
                        (
                            format!("{modifiers}{stored}"),
                            HotkeyAction::PushToTalk.into(),
                        ),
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
                        assert!(hotkeys.mark(action.clone(), true));
                        assert!(!hotkeys.mark(action.clone(), true));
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
    fn push_to_talk_starts_with_other_modifiers_held_and_ends_with_its_key() {
        let mut hotkeys = Hotkeys {
            bound: vec![
                ("CapsLock".into(), HotkeyAction::PushToTalk.into()),
                ("CapsLock".into(), HotkeyAction::ToggleMute.into()),
                ("Alt+KeyV".into(), HotkeyAction::PushToMute.into()),
            ],
            ..Default::default()
        };
        let stroke = |s: &str| Keystroke::parse_with_os(s, gpui::OperatingSystem::Linux).unwrap();
        // Alone, both; with Alt or Shift held, push to talk still starts
        // and the toggle (which needs exactly its modifiers) doesn't.
        assert_eq!(
            hotkeys.key(&stroke("caps_lock")),
            [HotkeyAction::PushToTalk, HotkeyAction::ToggleMute]
        );
        for held in [
            "alt-caps_lock",
            "shift-caps_lock",
            "ctrl-alt-shift-caps_lock",
        ] {
            assert_eq!(hotkeys.key(&stroke(held)), [HotkeyAction::PushToTalk]);
        }
        // A held action still needs its own modifiers.
        assert!(hotkeys.key(&stroke("v")).is_empty());
        assert!(hotkeys.key(&stroke("shift-v")).is_empty());
        assert_eq!(
            hotkeys.key(&stroke("alt-shift-v")),
            [HotkeyAction::PushToMute]
        );
        // Other keys going up don't end it; its own key does, whatever is
        // held by then.
        hotkeys.mark(HotkeyAction::PushToTalk, true);
        assert!(hotkeys.key_up(&stroke("w")).is_empty());
        assert!(hotkeys.key_up(&stroke("alt-v")).is_empty());
        assert_eq!(
            hotkeys.key_up(&stroke("alt-caps_lock")),
            [HotkeyAction::PushToTalk]
        );
    }

    #[test]
    fn mouse_buttons_bind_like_keys() {
        use gpui::{Modifiers, MouseButton, NavigationDirection};
        let back = MouseButton::Navigate(NavigationDirection::Back);
        let alt = Modifiers {
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            button_shortcut(back, Modifiers::default()).as_deref(),
            Some("Mouse4")
        );
        assert_eq!(button_shortcut(back, alt).as_deref(), Some("Alt+Mouse4"));
        assert_eq!(
            button_shortcut(
                MouseButton::Navigate(NavigationDirection::Forward),
                Modifiers::default()
            )
            .as_deref(),
            Some("Mouse5")
        );
        assert_eq!(
            button_shortcut(MouseButton::Middle, Modifiers::default()).as_deref(),
            Some("Mouse3")
        );
        assert!(button_shortcut(MouseButton::Left, alt).is_none());
        assert!(button_shortcut(MouseButton::Right, alt).is_none());
        for name in ["Mouse3", "Mouse4", "Alt+Mouse5"] {
            assert!(invid_core::voice_settings::keys_ok(name));
        }
        assert!(!bare("Mouse4") && !lock_key("Mouse4") && lock_key("Alt+CapsLock"));
        assert_eq!(
            super::super::model::hotkey_label("Alt+Mouse4"),
            "Alt + Mouse 4"
        );
        assert_eq!(super::super::model::hotkey_label("Mouse3"), "Middle mouse");

        let mut hotkeys = Hotkeys {
            bound: vec![
                ("Mouse4".into(), HotkeyAction::PushToTalk.into()),
                ("Mouse5".into(), HotkeyAction::ToggleMute.into()),
            ],
            ..Default::default()
        };
        assert_eq!(hotkeys.button(back, alt, true), [HotkeyAction::PushToTalk]);
        assert!(hotkeys.button(MouseButton::Left, alt, true).is_empty());
        hotkeys.mark(HotkeyAction::PushToTalk, true);
        assert_eq!(hotkeys.button(back, alt, false), [HotkeyAction::PushToTalk]);
        // A toggle needs exactly its modifiers.
        let forward = MouseButton::Navigate(NavigationDirection::Forward);
        assert!(hotkeys.button(forward, alt, true).is_empty());
        assert_eq!(
            hotkeys.button(forward, Modifiers::default(), true),
            [HotkeyAction::ToggleMute]
        );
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
                ("Control+KeyM".into(), HotkeyAction::ToggleMute.into()),
                ("F8".into(), HotkeyAction::PushToTalk.into()),
                ("Control+KeyM".into(), HotkeyAction::ToggleDeafen.into()),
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

    #[gpui::test]
    fn whisper_keys_are_bound_on_their_own_server_only(cx: &mut gpui::TestAppContext) {
        use invid_core::voice_settings::{WhisperList, WhisperTarget};
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let mut settings = VoiceSettings {
            global_hotkeys: false,
            ..Default::default()
        };
        let list = |name| WhisperList::new(name, WhisperTarget::people([1])).unwrap();
        let (here, there) = (list("Leads"), list("Others"));
        settings.set_whisper_lists("fns", vec![here.clone()]);
        settings.set_whisper_lists("other", vec![there.clone()]);
        settings.bind(HotkeyAction::PushToTalk, "F8");
        settings.bind_whisper(&here.id, "F9");
        settings.bind_whisper(&there.id, "F9");
        let f9 = Keystroke::parse("f9").unwrap();
        session.update(cx, |_, cx| {
            let mut hotkeys = Hotkeys::default();
            let voice = Activation::Voice;
            hotkeys.apply(&settings, Some("fns"), "", voice, cx);
            assert_eq!(hotkeys.key(&f9), [Job::whisper(&here.id)]);
            assert_eq!(hotkeys.label(&Job::whisper(&here.id)), "Whisper to Leads");
            hotkeys.apply(&settings, Some("other"), "", voice, cx);
            assert_eq!(hotkeys.key(&f9), [Job::whisper(&there.id)]);
            // Before the server is known, none; the others work on.
            hotkeys.apply(&settings, None, "", voice, cx);
            assert!(hotkeys.key(&f9).is_empty());
            assert_eq!(
                hotkeys.key(&Keystroke::parse("f8").unwrap()),
                [HotkeyAction::PushToTalk]
            );
        });
    }

    #[test]
    fn losing_the_focus_lets_go_of_what_only_the_window_hears() {
        let mut hotkeys = Hotkeys {
            bound: vec![
                ("F6".into(), Job::whisper("a")),
                ("F8".into(), HotkeyAction::PushToTalk.into()),
            ],
            // The desktop took F8 and not F6.
            portal_keys: vec!["F8".into()],
            ..Default::default()
        };
        hotkeys.mark(Job::whisper("a"), true);
        hotkeys.mark(HotkeyAction::PushToTalk, true);
        assert_eq!(hotkeys.blurred(), [Job::whisper("a")]);
        assert_eq!(hotkeys.down, [HotkeyAction::PushToTalk]);
    }
}
