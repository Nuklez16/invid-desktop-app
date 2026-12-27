//! Choices a person makes in the app, kept in one file sealed under the
//! operating system's protection like the rest of the profile. Each setting
//! starts from the value 1.0.0 had saved (imported once), else its default.
//!
//! A file that exists but cannot be opened (a locked keyring, damage) is
//! never overwritten: reads fall back to the imported values and saves fail
//! with the storage error, so nothing saved earlier is lost.
use crate::migration::{NativeProfile, exists, read};
use invid_devices::protection::protect;
use serde_json::{Map, Value, json};
use std::{
    io::{self, ErrorKind, Write},
    path::Path,
};

pub(crate) const FILE: &str = "native-settings-v1.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:native-settings:v1";
/// The largest settings file read.
const MAX_BYTES: usize = 1024 * 1024;

/// Direct message alerts and the spelling check, as 1.0.0's `invid.prefs`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MessagePrefs {
    /// Silences sounds, desktop notifications and taskbar flashes.
    pub muted: bool,
    /// Play a sound when a message arrives.
    pub sound: bool,
    /// Also play it while the window has focus.
    pub sound_focused: bool,
    /// Show a desktop notification while the window is not in front.
    pub desktop: bool,
    /// Flash the taskbar button while the window is not in front.
    pub flash: bool,
    /// Underline misspelt words in message boxes.
    pub spellcheck: bool,
}

impl Default for MessagePrefs {
    fn default() -> Self {
        Self {
            muted: false,
            sound: true,
            sound_focused: false,
            desktop: true,
            flash: true,
            spellcheck: true,
        }
    }
}

impl MessagePrefs {
    /// Read 1.0.0's stored shape; a field missing or of the wrong kind keeps its default.
    pub fn from_json(v: &Value) -> Self {
        let d = Self::default();
        let flag = |key: &str, default: bool| v[key].as_bool().unwrap_or(default);
        Self {
            muted: flag("muted", d.muted),
            sound: flag("sound", d.sound),
            sound_focused: flag("soundFocused", d.sound_focused),
            desktop: flag("desktop", d.desktop),
            flash: flag("flash", d.flash),
            spellcheck: flag("spellcheck", d.spellcheck),
        }
    }

    pub fn to_json(self) -> Value {
        json!({
            "muted": self.muted, "sound": self.sound, "soundFocused": self.sound_focused,
            "desktop": self.desktop, "flash": self.flash, "spellcheck": self.spellcheck,
        })
    }

    /// Whether a new message plays the sound, as 1.0.0's `playMessageSound`.
    pub fn plays_sound(self, focused: bool) -> bool {
        !self.muted && self.sound && (!focused || self.sound_focused)
    }
}

fn load(root: &Path) -> io::Result<Map<String, Value>> {
    let path = root.join(FILE);
    if !exists(&path)? {
        return Ok(Map::new());
    }
    let mut sealed = read(&path)?;
    let plain = protect(&mut sealed, &mut DOMAIN.to_vec(), false)?;
    if plain.len() > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    match serde_json::from_slice(&plain) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

fn store(root: &Path, all: &Map<String, Value>) -> io::Result<()> {
    let mut plain = serde_json::to_vec(all).map_err(|_| ErrorKind::InvalidData)?;
    if plain.len() > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let sealed = protect(&mut plain, &mut DOMAIN.to_vec(), true)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&sealed)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(FILE)).map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(root)?.sync_all()?;
    Ok(())
}

/// The cached file: None until first read, `Err` when it could not be opened.
pub(crate) type Cached = Option<Result<Map<String, Value>, ErrorKind>>;

impl NativeProfile {
    /// A saved setting, or None when nothing was saved here (or the file
    /// cannot be opened).
    pub(crate) fn setting(&self, key: &str) -> Option<Value> {
        let mut cached = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        let all = cached.get_or_insert_with(|| load(&self.root).map_err(|e| e.kind()));
        all.as_ref().ok()?.get(key).cloned()
    }

    /// Save one setting, keeping the others. Refuses when the file exists
    /// but could not be opened, rather than replace it.
    pub(crate) fn save_setting(&self, key: &str, value: Value) -> io::Result<()> {
        let mut cached = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        if !matches!(*cached, Some(Ok(_))) {
            *cached = Some(load(&self.root).map_err(|e| e.kind()));
        }
        let Some(Ok(all)) = cached.as_ref() else {
            return Err(cached
                .as_ref()
                .and_then(|c| c.as_ref().err().copied())
                .unwrap_or(ErrorKind::Other)
                .into());
        };
        let mut next = all.clone();
        if value.is_null() {
            next.remove(key);
        } else {
            next.insert(key.to_owned(), value);
        }
        store(&self.root, &next)?;
        *cached = Some(Ok(next));
        Ok(())
    }

    /// A value 1.0.0 kept in local storage, parsed as JSON.
    pub(crate) fn imported_json(&self, key: &str) -> Option<Value> {
        self.imported
            .as_ref()?
            .preferences
            .get(key)
            .and_then(|s| serde_json::from_str(s).ok())
    }

    /// A value 1.0.0 kept in local storage, as its text.
    pub(crate) fn imported_text(&self, key: &str) -> Option<&str> {
        self.imported
            .as_ref()?
            .preferences
            .get(key)
            .map(String::as_str)
    }

    /// Direct message alert and spelling choices.
    pub fn message_prefs(&self) -> MessagePrefs {
        self.setting("messages")
            .or_else(|| self.imported_json("invid.prefs"))
            .map_or_else(MessagePrefs::default, |v| MessagePrefs::from_json(&v))
    }

    pub fn save_message_prefs(&self, prefs: MessagePrefs) -> io::Result<()> {
        self.save_setting("messages", prefs.to_json())
    }

    /// Whether the conversation details panel was last left open (1.0.0: open
    /// unless closed).
    pub fn details_open(&self) -> bool {
        match self.setting("detailsOpen") {
            Some(v) => v != false,
            None => self.imported_text("invid.details") != Some("closed"),
        }
    }

    pub fn save_details_open(&self, open: bool) -> io::Result<()> {
        self.save_setting("detailsOpen", Value::Bool(open))
    }

    /// Whether link previews are made, sent and shown in channel chat
    /// (on unless turned off).
    pub fn link_previews(&self) -> bool {
        self.setting("linkPreviews") != Some(Value::Bool(false))
    }

    pub fn save_link_previews(&self, on: bool) -> io::Result<()> {
        self.save_setting("linkPreviews", Value::Bool(on))
    }

    /// Whether channel chat's message box shows formatting as it is typed
    /// (on unless turned off).
    pub fn formatting_as_typed(&self) -> bool {
        self.setting("formattingAsTyped") != Some(Value::Bool(false))
    }

    pub fn save_formatting_as_typed(&self, on: bool) -> io::Result<()> {
        self.save_setting("formattingAsTyped", Value::Bool(on))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_prefs_read_1_0_0_and_fill_gaps() {
        assert_eq!(MessagePrefs::from_json(&json!({})), MessagePrefs::default());
        let p = MessagePrefs::from_json(
            &json!({"muted":true,"sound":false,"soundFocused":true,"desktop":"yes","flash":false,"spellcheck":false}),
        );
        assert!(p.muted && !p.sound && p.sound_focused && p.desktop && !p.flash && !p.spellcheck);
        assert_eq!(MessagePrefs::from_json(&p.to_json()), p);
        assert_eq!(
            MessagePrefs::from_json(&json!("not an object")),
            MessagePrefs::default()
        );
    }

    #[test]
    fn sound_follows_1_0_0_rules() {
        let p = MessagePrefs::default();
        assert!(p.plays_sound(false));
        assert!(!p.plays_sound(true));
        assert!(
            MessagePrefs {
                sound_focused: true,
                ..p
            }
            .plays_sound(true)
        );
        assert!(!MessagePrefs { muted: true, ..p }.plays_sound(false));
        assert!(!MessagePrefs { sound: false, ..p }.plays_sound(false));
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn settings_start_from_1_0_0_and_stay_sealed() {
        use invid_engine::handoff;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut raw = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{
            "invid.prefs": r#"{"muted":true,"sound":false,"spellcheck":false}"#,
            "invid.details": "closed"},"records":[],"packs":[]}))
        .unwrap();
        std::fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        let profile = NativeProfile::open(root).unwrap();
        let imported = profile.message_prefs();
        assert!(imported.muted && !imported.sound && !imported.spellcheck && imported.desktop);
        assert!(!profile.details_open());
        let chosen = MessagePrefs {
            muted: false,
            sound_focused: true,
            ..imported
        };
        profile.save_message_prefs(chosen).unwrap();
        profile.save_details_open(true).unwrap();
        assert!(profile.formatting_as_typed());
        profile.save_formatting_as_typed(false).unwrap();
        drop(profile);
        let sealed = std::fs::read(root.join(FILE)).unwrap();
        assert!(!sealed.windows(12).any(|w| w == b"soundFocused"));
        let reopened = NativeProfile::open(root).unwrap();
        assert_eq!(reopened.message_prefs(), chosen);
        assert!(reopened.details_open());
        assert!(!reopened.formatting_as_typed());
        drop(reopened);
        // A damaged file is never replaced; reads fall back to the import.
        std::fs::write(root.join(FILE), b"damaged").unwrap();
        let damaged = NativeProfile::open(root).unwrap();
        assert_eq!(damaged.message_prefs(), imported);
        assert!(damaged.save_details_open(false).is_err());
        assert_eq!(std::fs::read(root.join(FILE)).unwrap(), b"damaged");
    }
}
