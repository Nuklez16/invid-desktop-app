//! Voice-server settings kept on this computer, as 1.0.0 kept them in local
//! storage: notification levels per server and channel, folded categories,
//! hotkey bindings, the last screen share choices and whether mute and
//! deafen carry over. They start from the imported 1.0.0 values and are
//! saved in the sealed settings file (`settings.rs`). Each stored field is
//! checked; anything odd is the default, as 1.0.0's `clean*` functions did.
use crate::migration::NativeProfile;
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, io};

/// What a server notifies about.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotifyLevel {
    All,
    /// Only messages that mention this person (the default).
    #[default]
    Mentions,
    Nothing,
}

impl NotifyLevel {
    fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Mentions => "mentions",
            Self::Nothing => "nothing",
        }
    }
    fn read(value: &Value) -> Option<Self> {
        Some(match value.as_str()? {
            "all" => Self::All,
            "mentions" => Self::Mentions,
            "nothing" => Self::Nothing,
            _ => return None,
        })
    }
}

/// One channel's own settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelNotify {
    /// None follows the server.
    pub level: Option<NotifyLevel>,
    /// No notifications and no unread highlight.
    pub muted: bool,
}

/// A server's notification settings.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerNotify {
    pub level: NotifyLevel,
    /// @everyone and @here do not count as mentioning this person.
    pub suppress_everyone: bool,
    /// Mentions of this person's roles do not count.
    pub suppress_roles: bool,
    /// No notifications and no unread highlights anywhere on the server.
    pub muted: bool,
    /// Channels set apart from the server, by id.
    pub channels: BTreeMap<String, ChannelNotify>,
}

/// The most hotkey rows kept.
const MAX_HOTKEYS: usize = 64;
/// The most channels with their own settings kept for one server.
const MAX_CHANNELS: usize = 1000;
/// The most folded categories kept for one server.
const MAX_COLLAPSED: usize = 500;

fn id_ok(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

impl ServerNotify {
    /// Read stored settings, field by field.
    pub(crate) fn from_json(value: &Value) -> Self {
        let bool_of = |v: &Value| v.as_bool().unwrap_or(false);
        let channels = value["channels"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(id, _)| id_ok(id))
            .filter_map(|(id, c)| {
                let channel = ChannelNotify {
                    level: NotifyLevel::read(&c["level"]),
                    muted: bool_of(&c["muted"]),
                };
                (channel != ChannelNotify::default()).then(|| (id.clone(), channel))
            })
            .take(MAX_CHANNELS)
            .collect();
        Self {
            level: NotifyLevel::read(&value["level"]).unwrap_or_default(),
            suppress_everyone: bool_of(&value["suppressEveryone"]),
            suppress_roles: bool_of(&value["suppressRoles"]),
            muted: bool_of(&value["muted"]),
            channels,
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let channels: Map<String, Value> = self
            .channels
            .iter()
            .filter(|(id, c)| id_ok(id) && **c != ChannelNotify::default())
            .take(MAX_CHANNELS)
            .map(|(id, c)| {
                let level = c.level.map_or("default", NotifyLevel::id);
                (id.clone(), json!({"level": level, "muted": c.muted}))
            })
            .collect();
        json!({"level": self.level.id(), "suppressEveryone": self.suppress_everyone,
            "suppressRoles": self.suppress_roles, "muted": self.muted, "channels": channels})
    }

    /// A channel's own settings (the default when it has none).
    pub fn channel(&self, id: &str) -> ChannelNotify {
        self.channels.get(id).copied().unwrap_or_default()
    }

    /// The level that applies in a channel: its own, or the server's.
    pub fn level_in(&self, channel: &str) -> NotifyLevel {
        self.channel(channel).level.unwrap_or(self.level)
    }

    /// Whether a channel is muted, itself or through its server.
    pub fn muted_in(&self, channel: &str) -> bool {
        self.muted || self.channel(channel).muted
    }

    /// Change one channel's settings; one back at the default is dropped.
    pub fn set_channel(&mut self, id: &str, channel: ChannelNotify) {
        if channel == ChannelNotify::default() {
            self.channels.remove(id);
        } else if id_ok(id) {
            self.channels.insert(id.to_owned(), channel);
        }
    }
}

/// What a hotkey does, as 1.0.0's `HOTKEY_ACTIONS` listed them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HotkeyAction {
    /// Held: transmit while down.
    PushToTalk,
    /// Held: silence the microphone while down.
    PushToMute,
    ToggleMute,
    ToggleDeafen,
    NextInput,
    NextOutput,
    ToggleTransmit,
    ToggleStreams,
    VolumeUp,
    VolumeDown,
    ToggleShare,
    ToggleAway,
    Disconnect,
    /// Turns the overlay's setting on or off (`Overlay::on`).
    ToggleOverlay,
    /// Starts recording the voice channel, or stops.
    ToggleRecording,
    /// Held: speak over the others in the channel.
    PrioritySpeaker,
}

impl HotkeyAction {
    /// Every action, in 1.0.0's order, then those added since.
    pub const ALL: [Self; 16] = [
        Self::PushToTalk,
        Self::PushToMute,
        Self::ToggleMute,
        Self::ToggleDeafen,
        Self::NextInput,
        Self::NextOutput,
        Self::ToggleTransmit,
        Self::ToggleStreams,
        Self::VolumeUp,
        Self::VolumeDown,
        Self::ToggleShare,
        Self::ToggleAway,
        Self::Disconnect,
        Self::ToggleOverlay,
        Self::ToggleRecording,
        Self::PrioritySpeaker,
    ];

    /// The id 1.0.0 stored it under.
    pub fn id(self) -> &'static str {
        match self {
            Self::PushToTalk => "ptt",
            Self::PushToMute => "push_mute",
            Self::ToggleMute => "toggle_mute",
            Self::ToggleDeafen => "toggle_deafen",
            Self::NextInput => "next_input",
            Self::NextOutput => "next_output",
            Self::ToggleTransmit => "toggle_transmit",
            Self::ToggleStreams => "toggle_streams",
            Self::VolumeUp => "volume_up",
            Self::VolumeDown => "volume_down",
            Self::ToggleShare => "toggle_share",
            Self::ToggleAway => "toggle_away",
            Self::Disconnect => "disconnect",
            Self::ToggleOverlay => "toggle_overlay",
            Self::ToggleRecording => "toggle_recording",
            Self::PrioritySpeaker => "priority_speaker",
        }
    }

    /// The label 1.0.0 showed.
    pub fn label(self) -> &'static str {
        match self {
            Self::PushToTalk => "Push to talk",
            Self::PushToMute => "Push to mute",
            Self::ToggleMute => "Mute or unmute microphone",
            Self::ToggleDeafen => "Deafen or undeafen",
            Self::NextInput => "Switch to the next microphone",
            Self::NextOutput => "Switch to the next speakers",
            Self::ToggleTransmit => "Switch between voice activation and push to talk",
            Self::ToggleStreams => "Mute or unmute screen share sound",
            Self::VolumeUp => "Volume up",
            Self::VolumeDown => "Volume down",
            Self::ToggleShare => "Open screen share, or stop sharing",
            Self::ToggleAway => "Go away or come back",
            Self::Disconnect => "Disconnect from the server",
            Self::ToggleOverlay => "Show or hide overlay",
            Self::ToggleRecording => "Start or stop recording",
            Self::PrioritySpeaker => "Priority speaker",
        }
    }

    /// Acts while the key is held rather than once per press.
    pub fn held(self) -> bool {
        matches!(
            self,
            Self::PushToTalk | Self::PushToMute | Self::PrioritySpeaker
        )
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// A key combination bound to an action: modifiers then a key code, as in
/// `Control+Shift+KeyM` (1.0.0's form); empty while unset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub action: HotkeyAction,
    pub keys: String,
}

/// The lock keys, as stored.
pub const LOCK_KEYS: [&str; 3] = ["CapsLock", "NumLock", "ScrollLock"];

/// Whether a stored key combination has the expected form.
pub fn keys_ok(keys: &str) -> bool {
    !keys.is_empty() && keys_form(keys)
}

/// A row's keys as stored: a combination, or empty while unset.
fn row_keys_ok(keys: &str) -> bool {
    keys.is_empty() || keys_form(keys)
}

fn keys_form(keys: &str) -> bool {
    keys.len() <= 64
        && keys
            .split('+')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// The corner of the screen the overlay sits in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlayCorner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl OverlayCorner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopRight => "top_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomRight => "bottom_right",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top left",
            Self::TopRight => "Top right",
            Self::BottomLeft => "Bottom left",
            Self::BottomRight => "Bottom right",
        }
    }
}

/// How large the overlay is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverlaySize {
    Small,
    #[default]
    Medium,
    Large,
}

impl OverlaySize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    fn id(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }
}

/// The overlay: who is talking in this person's voice channel, over other
/// windows. Versions before 1.10.0 don't know it, and drop it when they save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overlay {
    pub on: bool,
    pub corner: OverlayCorner,
    pub size: OverlaySize,
    /// In percent, from [`Overlay::FAINTEST`] to 100.
    pub opacity: u8,
    /// Leaves out people who aren't talking.
    pub only_talking: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            on: false,
            corner: OverlayCorner::default(),
            size: OverlaySize::default(),
            opacity: 90,
            only_talking: false,
        }
    }
}

impl Overlay {
    /// The lowest opacity, so it can't be made invisible by accident.
    pub const FAINTEST: u8 = 20;

    fn from_json(value: &Value) -> Self {
        let d = Self::default();
        Self {
            on: value["on"].as_bool().unwrap_or(d.on),
            corner: OverlayCorner::ALL
                .into_iter()
                .find(|c| value["corner"] == c.id())
                .unwrap_or(d.corner),
            size: OverlaySize::ALL
                .into_iter()
                .find(|s| value["size"] == s.id())
                .unwrap_or(d.size),
            opacity: value["opacity"]
                .as_u64()
                .map_or(d.opacity, |o| o.clamp(u64::from(Self::FAINTEST), 100) as u8),
            only_talking: value["onlyTalking"].as_bool().unwrap_or(d.only_talking),
        }
    }

    fn to_json(self) -> Value {
        json!({"on": self.on, "corner": self.corner.id(), "size": self.size.id(),
            "opacity": self.opacity.clamp(Self::FAINTEST, 100), "onlyTalking": self.only_talking})
    }
}

/// The voice settings 1.0.0 kept in `invid.voice.prefs` that the native
/// audio settings (`audio_profile`) do not already hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceSettings {
    /// The Hotkeys list as 1.0.0 kept it, in its order: an action may have
    /// several rows, rows may share keys (each action runs), and a row just
    /// added has no keys yet. An older version keeps the first bound row of
    /// each action and drops the rest when it saves.
    pub hotkeys: Vec<Hotkey>,
    /// Hotkeys work while another app has the focus.
    pub global_hotkeys: bool,
    /// Lock keys ("CapsLock", "NumLock", "ScrollLock") that still switch
    /// their lock while bound as a system-wide hotkey on Windows. The
    /// others are kept from Windows, so push to talk on Caps Lock doesn't
    /// switch capitals; Shift and the key still switch them.
    pub keep_locks: Vec<String>,
    /// Mute and deafen are kept for the next connection.
    pub remember_mute: bool,
    pub muted: bool,
    pub deafened: bool,
    /// The last share: 720 or 1080 lines, 15, 30 or 60 frames, with sound.
    pub share_height: u32,
    pub share_fps: u32,
    pub share_audio: bool,
    /// The server log panel is open beside the chat.
    pub show_log: bool,
    /// The Members panel is open beside the chat.
    pub show_users: bool,
    /// The Members panel groups people by role rather than status.
    pub group_by_role: bool,
    /// The away message last used (up to 80 characters).
    pub away_message: String,
    /// The custom status last set, sent after each connection.
    pub status: Option<crate::status::CustomStatus>,
    /// The voice engine's timing figures are shown in Voice audio and
    /// added to Copy diagnostics (1.0.0's `developerStats`).
    pub developer_stats: bool,
    pub overlay: Overlay,
    /// Where recordings are saved; None is the usual folder
    /// (`recording::default_folder`).
    pub recordings: Option<std::path::PathBuf>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            hotkeys: Vec::new(),
            global_hotkeys: true,
            keep_locks: Vec::new(),
            remember_mute: true,
            muted: false,
            deafened: false,
            share_height: 1080,
            share_fps: 30,
            share_audio: true,
            show_log: false,
            show_users: false,
            group_by_role: false,
            away_message: String::new(),
            status: None,
            developer_stats: false,
            overlay: Overlay::default(),
            recordings: None,
        }
    }
}

impl VoiceSettings {
    pub(crate) fn from_json(value: &Value) -> Self {
        let d = Self::default();
        let flag = |key: &str, fallback: bool| value[key].as_bool().unwrap_or(fallback);
        let mut hotkeys: Vec<Hotkey> = Vec::new();
        for item in value["hotkeys"].as_array().into_iter().flatten() {
            let (Some(action), Some(keys)) = (
                item["action"].as_str().and_then(HotkeyAction::from_id),
                item["keys"].as_str().filter(|k| row_keys_ok(k)),
            ) else {
                continue;
            };
            if hotkeys.len() == MAX_HOTKEYS {
                break;
            }
            hotkeys.push(Hotkey {
                action,
                keys: keys.to_owned(),
            });
        }
        let height = value["shareHeight"].as_u64().map(|h| h as u32);
        let fps = value["shareFps"].as_u64().map(|f| f as u32);
        Self {
            hotkeys,
            global_hotkeys: flag("globalHotkeys", d.global_hotkeys),
            keep_locks: LOCK_KEYS
                .into_iter()
                .filter(|k| {
                    value["keepLocks"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|v| v == *k))
                })
                .map(str::to_owned)
                .collect(),
            remember_mute: flag("rememberMute", d.remember_mute),
            muted: flag("muted", false),
            deafened: flag("deafened", false),
            share_height: height
                .filter(|h| [720, 1080].contains(h))
                .unwrap_or(d.share_height),
            share_fps: fps
                .filter(|f| [15, 30, 60].contains(f))
                .unwrap_or(d.share_fps),
            share_audio: flag("shareAudio", d.share_audio),
            show_log: flag("showLog", false),
            show_users: flag("showUsers", false),
            group_by_role: value["membersGroup"] == "role",
            away_message: value["awayMessage"]
                .as_str()
                .map(|t| crate::inbox::display_text(t.trim(), crate::community::AWAY_MAX))
                .unwrap_or_default(),
            status: crate::status::CustomStatus::read(&value["status"]),
            developer_stats: flag("developerStats", false),
            overlay: Overlay::from_json(&value["overlay"]),
            recordings: value["recordings"]
                .as_str()
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_absolute()),
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        let hotkeys: Vec<Value> = self
            .hotkeys
            .iter()
            .filter(|h| row_keys_ok(&h.keys))
            .map(|h| json!({"action": h.action.id(), "keys": h.keys}))
            .collect();
        let clean = Self::from_json(&json!({
            "hotkeys": hotkeys, "globalHotkeys": self.global_hotkeys, "keepLocks": self.keep_locks,
            "rememberMute": self.remember_mute, "muted": self.muted, "deafened": self.deafened,
            "shareHeight": self.share_height, "shareFps": self.share_fps, "shareAudio": self.share_audio,
            "showLog": self.show_log, "showUsers": self.show_users,
            "membersGroup": if self.group_by_role { "role" } else { "status" },
            "awayMessage": self.away_message, "status": self.status.as_ref().map(|s| s.to_json()),
            "developerStats": self.developer_stats,
            "overlay": self.overlay.to_json(),
            "recordings": self.recordings.as_ref().and_then(|p| p.to_str()),
        }));
        let hotkeys: Vec<Value> = clean
            .hotkeys
            .iter()
            .map(|h| json!({"action": h.action.id(), "keys": h.keys}))
            .collect();
        json!({
            "hotkeys": hotkeys, "globalHotkeys": clean.global_hotkeys, "keepLocks": clean.keep_locks,
            "rememberMute": clean.remember_mute, "muted": clean.muted, "deafened": clean.deafened,
            "shareHeight": clean.share_height, "shareFps": clean.share_fps, "shareAudio": clean.share_audio,
            "showLog": clean.show_log, "showUsers": clean.show_users,
            "membersGroup": if clean.group_by_role { "role" } else { "status" },
            "awayMessage": clean.away_message, "status": clean.status.as_ref().map(|s| s.to_json()),
            "developerStats": clean.developer_stats,
            "overlay": clean.overlay.to_json(),
            "recordings": clean.recordings.as_ref().and_then(|p| p.to_str()),
        })
    }

    /// Whether a lock key ("CapsLock") still switches its lock while bound.
    pub fn keeps_lock(&self, key: &str) -> bool {
        self.keep_locks.iter().any(|k| k == key)
    }

    /// Choose whether a lock key still switches its lock while bound.
    pub fn set_keep_lock(&mut self, key: &str, keep: bool) {
        let kept = |k: &str| if k == key { keep } else { self.keeps_lock(k) };
        self.keep_locks = LOCK_KEYS
            .into_iter()
            .filter(|k| kept(k))
            .map(str::to_owned)
            .collect();
    }

    /// The keys bound to an action, if any.
    pub fn keys_for(&self, action: HotkeyAction) -> Option<&str> {
        self.hotkeys
            .iter()
            .find(|h| h.action == action && !h.keys.is_empty())
            .map(|h| h.keys.as_str())
    }

    /// The rows the Hotkeys tab lists: the saved ones, after a push-to-talk
    /// key the audio settings hold that no row has (one set before hotkeys
    /// were a list), so saving the list keeps it.
    pub fn rows(&self, ptt_key: &str) -> Vec<Hotkey> {
        let mut rows = self.hotkeys.clone();
        if keys_ok(ptt_key) && !rows.iter().any(|h| h.action == HotkeyAction::PushToTalk) {
            rows.insert(
                0,
                Hotkey {
                    action: HotkeyAction::PushToTalk,
                    keys: ptt_key.to_owned(),
                },
            );
        }
        rows
    }

    /// The action a new row starts with: the first without a row, as
    /// 1.0.0 chose it.
    pub fn unused_action(rows: &[Hotkey]) -> HotkeyAction {
        HotkeyAction::ALL
            .into_iter()
            .find(|a| !rows.iter().any(|h| h.action == *a))
            .unwrap_or(HotkeyAction::PushToTalk)
    }

    /// Bind (or with empty keys, unbind) one action.
    pub fn bind(&mut self, action: HotkeyAction, keys: &str) {
        self.hotkeys.retain(|h| h.action != action);
        if !keys.is_empty() && keys_ok(keys) {
            self.hotkeys.push(Hotkey {
                action,
                keys: keys.to_owned(),
            });
        }
    }
}

impl NativeProfile {
    fn saved_or_imported(&self, saved: &str, imported: &str) -> Value {
        self.setting(saved)
            .or_else(|| self.imported_json(imported))
            .unwrap_or_default()
    }

    /// A server's notification settings, by the server's id.
    pub fn server_notify(&self, server_id: &str) -> ServerNotify {
        if !id_ok(server_id) {
            return ServerNotify::default();
        }
        ServerNotify::from_json(&self.saved_or_imported(
            &format!("notify.{server_id}"),
            &format!("invid.voice.notify.{server_id}"),
        ))
    }

    /// Save a server's notification settings (sealed).
    pub fn save_server_notify(&self, server_id: &str, notify: &ServerNotify) -> io::Result<()> {
        if !id_ok(server_id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.save_setting(&format!("notify.{server_id}"), notify.to_json())
    }

    /// The categories folded on a server, by id.
    pub fn collapsed(&self, server_id: &str) -> Vec<String> {
        if !id_ok(server_id) {
            return Vec::new();
        }
        let value = self.saved_or_imported(
            &format!("collapsed.{server_id}"),
            &format!("invid.voice.collapsed.{server_id}"),
        );
        let mut ids: Vec<String> = Vec::new();
        for id in value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if id_ok(id) && !ids.iter().any(|i| i == id) && ids.len() < MAX_COLLAPSED {
                ids.push(id.to_owned());
            }
        }
        ids
    }

    /// Save the categories folded on a server.
    pub fn save_collapsed(&self, server_id: &str, ids: &[String]) -> io::Result<()> {
        if !id_ok(server_id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let ids: Vec<&String> = ids
            .iter()
            .filter(|i| id_ok(i))
            .take(MAX_COLLAPSED)
            .collect();
        self.save_setting(&format!("collapsed.{server_id}"), json!(ids))
    }

    /// Hotkeys, share choices, panels and whether mute carries over.
    pub fn voice_settings(&self) -> VoiceSettings {
        VoiceSettings::from_json(&self.saved_or_imported("voice", "invid.voice.prefs"))
    }

    /// Save them (sealed).
    pub fn save_voice_settings(&self, settings: &VoiceSettings) -> io::Result<()> {
        self.save_setting("voice", settings.to_json())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_hotkeys_survive_settings_round_trip() {
        for key in ["CapsLock", "ScrollLock", "NumLock", "Control+NumLock"] {
            let settings = VoiceSettings::from_json(
                &json!({"hotkeys": [{"action": "toggle_mute", "keys": key}]}),
            );
            let read = VoiceSettings::from_json(&settings.to_json());
            assert_eq!(read.keys_for(HotkeyAction::ToggleMute), Some(key));
        }
    }

    #[test]
    fn kept_lock_keys_round_trip_and_older_settings_keep_none() {
        let old =
            VoiceSettings::from_json(&json!({"hotkeys": [{"action": "ptt", "keys": "CapsLock"}]}));
        assert!(old.keep_locks.is_empty() && !old.keeps_lock("CapsLock"));
        let mut s = old.clone();
        s.set_keep_lock("ScrollLock", true);
        s.set_keep_lock("CapsLock", true);
        s.set_keep_lock("ScrollLock", false);
        s.set_keep_lock("KeyV", true);
        s.set_keep_lock("NumLock", true);
        s.set_keep_lock("NumLock", false);
        assert_eq!(s.keep_locks, ["CapsLock"]);
        let read = VoiceSettings::from_json(&s.to_json());
        assert!(read.keeps_lock("CapsLock") && !read.keeps_lock("NumLock"));
        assert_eq!(read, s);
        let junk = VoiceSettings::from_json(&json!({"keepLocks": ["KeyV", 3, "ScrollLock"]}));
        assert_eq!(junk.keep_locks, ["ScrollLock"]);
    }

    #[test]
    fn the_overlay_starts_off_and_its_choices_round_trip() {
        // Settings saved before the overlay existed.
        let old = VoiceSettings::from_json(&json!({"rememberMute": false}));
        assert_eq!(old.overlay, Overlay::default());
        assert!(!old.overlay.on && !old.overlay.only_talking);
        assert_eq!(old.overlay.corner, OverlayCorner::TopLeft);
        assert_eq!(old.overlay.size, OverlaySize::Medium);
        for corner in OverlayCorner::ALL {
            for size in OverlaySize::ALL {
                let mut s = old.clone();
                s.overlay = Overlay {
                    on: true,
                    corner,
                    size,
                    opacity: 45,
                    only_talking: true,
                };
                assert_eq!(VoiceSettings::from_json(&s.to_json()), s);
            }
        }
        // Each odd field is its default; the others are kept.
        let odd = VoiceSettings::from_json(&json!({"overlay": {"on": true, "corner": "middle",
            "size": 3, "opacity": 0, "onlyTalking": "yes"}}));
        assert_eq!(
            odd.overlay,
            Overlay {
                on: true,
                opacity: Overlay::FAINTEST,
                ..Default::default()
            }
        );
        let junk = VoiceSettings::from_json(&json!({"overlay": 7}));
        assert_eq!(junk.overlay, Overlay::default());
    }

    #[test]
    fn a_custom_status_round_trips_and_older_settings_have_none() {
        let old = VoiceSettings::from_json(&json!({"awayMessage": "lunch"}));
        assert_eq!(old.status, None);
        let mut s = old.clone();
        s.status = crate::status::CustomStatus::new("Playing ranked", Some("🎮"), Some(9)).unwrap();
        assert!(s.status.is_some());
        assert_eq!(VoiceSettings::from_json(&s.to_json()), s);
        let odd = VoiceSettings::from_json(&json!({"status": 7, "awayMessage": "lunch"}));
        assert_eq!(odd, old);
    }

    #[test]
    fn notification_settings_read_as_1_0_0_cleaned_them() {
        let read = ServerNotify::from_json(&json!({"level":"all","suppressEveryone":true,
            "suppressRoles":"yes","muted":false,"channels":{
                "a":{"level":"nothing"},"b":{"level":"default","muted":true},
                "c":{"level":"default"},"d":{"level":"loud"},"\u{7}":{"muted":true}}}));
        assert_eq!(read.level, NotifyLevel::All);
        assert!(read.suppress_everyone && !read.suppress_roles);
        assert_eq!(read.channels.len(), 2);
        assert_eq!(read.level_in("a"), NotifyLevel::Nothing);
        assert_eq!(read.level_in("c"), NotifyLevel::All);
        assert!(read.muted_in("b") && !read.muted_in("a"));
        assert_eq!(ServerNotify::from_json(&read.to_json()), read);
        assert_eq!(
            ServerNotify::from_json(&json!("junk")),
            ServerNotify::default()
        );
        let mut edit = read.clone();
        edit.set_channel("a", ChannelNotify::default());
        assert!(!edit.channels.contains_key("a"));
    }

    #[test]
    fn voice_settings_keep_known_actions_and_valid_choices() {
        let read = VoiceSettings::from_json(&json!({"hotkeys":[
            {"action":"ptt","keys":"Control+KeyT"},{"action":"ptt","keys":"KeyX"},
            {"action":"disconnect","keys":"F9"},{"action":"launch","keys":"KeyL"},
            {"action":"toggle_mute","keys":"Control+\n"},{"action":"volume_up"}],
            "rememberMute":false,"muted":true,"shareHeight":480,"shareFps":60,
            "membersGroup":"role","awayMessage":"  back\u{202e} soon "}));
        // Both push-to-talk rows are kept; the first one binds.
        assert_eq!(read.hotkeys.len(), 3);
        assert_eq!(read.hotkeys[1].keys, "KeyX");
        assert_eq!(
            read.keys_for(HotkeyAction::PushToTalk),
            Some("Control+KeyT")
        );
        assert_eq!(read.keys_for(HotkeyAction::Disconnect), Some("F9"));
        assert!(!read.remember_mute && read.muted);
        assert_eq!((read.share_height, read.share_fps), (1080, 60));
        assert!(read.group_by_role && read.global_hotkeys);
        assert_eq!(read.away_message, "back soon");
        assert!(!read.developer_stats);
        assert!(VoiceSettings::from_json(&json!({"developerStats": true})).developer_stats);
        assert_eq!(VoiceSettings::from_json(&read.to_json()), read);
        let mut edit = read.clone();
        edit.bind(HotkeyAction::Disconnect, "");
        edit.bind(HotkeyAction::VolumeUp, "Alt+ArrowUp");
        edit.bind(HotkeyAction::VolumeDown, "Alt+ bad");
        assert_eq!(edit.keys_for(HotkeyAction::Disconnect), None);
        assert_eq!(edit.keys_for(HotkeyAction::VolumeUp), Some("Alt+ArrowUp"));
        assert_eq!(edit.keys_for(HotkeyAction::VolumeDown), None);
        assert_eq!(HotkeyAction::ALL.len(), 16);
        for action in HotkeyAction::ALL {
            assert_eq!(HotkeyAction::from_id(action.id()), Some(action));
        }
    }

    #[test]
    fn hotkeys_are_1_0_0_s_list_and_older_versions_keep_what_they_knew() {
        let saved = json!({"hotkeys":[
            {"action":"toggle_mute","keys":"Control+KeyM"},
            {"action":"ptt","keys":""},
            {"action":"toggle_mute","keys":"F7"},
            {"action":"disconnect","keys":"Control+KeyM"},
            {"action":"ptt","keys":"F8"},
            {"action":"launch","keys":"KeyL"},
            {"action":"volume_up","keys":"Alt+ bad"}]});
        let read = VoiceSettings::from_json(&saved);
        let rows: Vec<(HotkeyAction, &str)> = read
            .hotkeys
            .iter()
            .map(|h| (h.action, h.keys.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (HotkeyAction::ToggleMute, "Control+KeyM"),
                (HotkeyAction::PushToTalk, ""),
                (HotkeyAction::ToggleMute, "F7"),
                (HotkeyAction::Disconnect, "Control+KeyM"),
                (HotkeyAction::PushToTalk, "F8"),
            ]
        );
        assert_eq!(VoiceSettings::from_json(&read.to_json()), read);
        // The first bound row of each action is the binding an older
        // version read (it skipped unset rows and later repeats).
        assert_eq!(read.keys_for(HotkeyAction::PushToTalk), Some("F8"));
        assert_eq!(
            read.keys_for(HotkeyAction::ToggleMute),
            Some("Control+KeyM")
        );
        let stored = read.to_json();
        let first_bound = |id: &str| {
            stored["hotkeys"]
                .as_array()
                .unwrap()
                .iter()
                .find(|h| h["action"] == id && h["keys"] != "")
                .map(|h| h["keys"].as_str().unwrap().to_owned())
        };
        assert_eq!(first_bound("ptt").as_deref(), Some("F8"));
        assert_eq!(first_bound("toggle_mute").as_deref(), Some("Control+KeyM"));
        assert_eq!(first_bound("disconnect").as_deref(), Some("Control+KeyM"));

        assert_eq!(
            VoiceSettings::unused_action(&read.hotkeys),
            HotkeyAction::PushToMute
        );
        let every: Vec<Hotkey> = HotkeyAction::ALL
            .into_iter()
            .map(|action| Hotkey {
                action,
                keys: String::new(),
            })
            .collect();
        assert_eq!(
            VoiceSettings::unused_action(&every),
            HotkeyAction::PushToTalk
        );

        // A push-to-talk key from the audio settings shows as a row until
        // the list has one of its own.
        let none = VoiceSettings::default();
        let rows = none.rows("F9");
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (rows[0].action, rows[0].keys.as_str()),
            (HotkeyAction::PushToTalk, "F9")
        );
        assert!(none.rows("").is_empty());
        assert_eq!(read.rows("F9"), read.hotkeys);

        // At most 64 rows are kept.
        let many: Vec<Value> = (0..100)
            .map(|_| json!({"action":"volume_up","keys":""}))
            .collect();
        assert_eq!(
            VoiceSettings::from_json(&json!({ "hotkeys": many }))
                .hotkeys
                .len(),
            64
        );
    }

    #[test]
    fn the_recordings_folder_is_kept_and_older_settings_have_none() {
        let old = VoiceSettings::from_json(&json!({"muted":true}));
        assert_eq!(old.recordings, None);
        assert_eq!(VoiceSettings::from_json(&old.to_json()), old);
        let folder = std::env::temp_dir().join("Talks");
        let mine = VoiceSettings {
            recordings: Some(folder.clone()),
            ..old
        };
        let read = VoiceSettings::from_json(&mine.to_json());
        assert_eq!(read.recordings, Some(folder));
        // Not a whole path, or not one at all.
        for odd in [json!("Talks"), json!(""), json!(7)] {
            let read = VoiceSettings::from_json(&json!({"recordings":odd}));
            assert_eq!(read.recordings, None);
        }
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn voice_settings_start_from_1_0_0_and_stay_sealed() {
        use invid_engine::handoff;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut raw = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{
            "invid.voice.prefs": r#"{"hotkeys":[{"action":"toggle_mute","keys":"Control+KeyM"}],"muted":true,"shareFps":15}"#,
            "invid.voice.notify.srv1": r#"{"level":"all","channels":{"c1":{"muted":true}}}"#,
            "invid.voice.collapsed.srv1": r#"["cat1","cat1",7,"cat2"]"#},"records":[],"packs":[]}))
        .unwrap();
        std::fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        let profile = NativeProfile::open(root).unwrap();
        let voice = profile.voice_settings();
        assert_eq!(
            voice.keys_for(HotkeyAction::ToggleMute),
            Some("Control+KeyM")
        );
        assert_eq!(voice.share_fps, 15);
        assert_eq!(profile.starts_muted(), (true, false));
        let notify = profile.server_notify("srv1");
        assert_eq!(notify.level, NotifyLevel::All);
        assert!(notify.muted_in("c1"));
        assert_eq!(profile.server_notify("other"), ServerNotify::default());
        assert_eq!(profile.collapsed("srv1"), ["cat1", "cat2"]);
        // Saved here, sealed, and read back after a restart.
        let mut voice = voice;
        voice.bind(HotkeyAction::Disconnect, "Control+KeyD");
        profile.save_voice_settings(&voice).unwrap();
        let mut notify = notify;
        notify.level = NotifyLevel::Nothing;
        profile.save_server_notify("srv1", &notify).unwrap();
        profile.save_collapsed("srv1", &["cat3".into()]).unwrap();
        profile.remember_mute(false, true);
        assert!(profile.save_server_notify("bad\nid", &notify).is_err());
        drop(profile);
        let sealed = std::fs::read(root.join(crate::settings::FILE)).unwrap();
        assert!(!sealed.windows(12).any(|w| w == b"Control+KeyD"));
        let reopened = NativeProfile::open(root).unwrap();
        assert_eq!(
            reopened.voice_settings().keys_for(HotkeyAction::Disconnect),
            Some("Control+KeyD")
        );
        assert_eq!(reopened.server_notify("srv1").level, NotifyLevel::Nothing);
        assert_eq!(reopened.collapsed("srv1"), ["cat3"]);
        assert_eq!(reopened.starts_muted(), (true, true));
    }
}
