//! Settings for the voice tabs' previews: plain values in memory, in place
//! of a signed-in profile (the preview has none). Nothing here reaches the
//! app; it is only built into the `preview` example.
use invid_core::{
    audio_profile::AudioPrefs,
    away,
    moderation::Keep,
    sounds,
    voice_settings::{Hotkey, HotkeyAction, ServerNotify, VoiceSettings},
};
use invid_shell::screens::voice::settings::{LogDeleted, Store};
use std::{
    cell::{Cell, RefCell},
    path::Path,
    rc::Rc,
};

/// The id of [`Sample::named_pack`]'s pack.
pub const NAMED_PACK: &str =
    "local:3fa9c1d2e4b5a6978877665544332211ffeeddccbbaa99887766554433221100";

pub struct Sample {
    audio: RefCell<AudioPrefs>,
    sounds: RefCell<sounds::Preferences>,
    packs: Vec<(String, String)>,
    voice: RefCell<VoiceSettings>,
    away: RefCell<away::Preferences>,
    log_keep: Cell<Keep>,
}

/// What 1.0.0's pictures were taken with: its defaults, and for some a
/// list of hotkeys or an added sound pack.
pub fn sample(tweak: impl FnOnce(&mut Sample)) -> Rc<dyn Store> {
    let mut s = Sample {
        audio: RefCell::new(AudioPrefs::default()),
        sounds: RefCell::new(sounds::Preferences::default()),
        packs: vec![
            ("tones".into(), "Tones".into()),
            ("spoken".into(), "Spoken (tones if unavailable)".into()),
            ("off".into(), "Off".into()),
        ],
        voice: RefCell::new(VoiceSettings::default()),
        log_keep: Cell::new(Keep::default()),
        away: RefCell::new(away::Preferences {
            minutes: 10,
            mute: false,
        }),
    };
    tweak(&mut s);
    Rc::new(s)
}

impl Sample {
    pub fn keeps_log(&mut self, keep: Keep) {
        self.log_keep.set(keep);
    }

    /// 29: push to talk on F8, mute on Ctrl + Shift + M.
    pub fn hotkeys(&mut self) {
        self.voice.get_mut().hotkeys = vec![
            Hotkey::new(HotkeyAction::PushToTalk, "F8"),
            Hotkey::new(HotkeyAction::ToggleMute, "Control+Shift+KeyM"),
        ];
    }

    /// Three whisper lists for the preview's server, two of them with keys.
    pub fn whispers(&mut self) {
        use invid_core::voice_settings::{WhisperList, WhisperTarget};
        use invid_shell::screens::voice::scenes::WHISPER_LISTS;
        let voice = self.voice.get_mut();
        let targets = [
            WhisperTarget::people([1, 3, 4]),
            WhisperTarget::Role("raider".into()),
            WhisperTarget::Channel("gaming".into()),
        ];
        let lists = (WHISPER_LISTS.iter().zip(targets))
            .map(|((id, name, _), target)| WhisperList {
                id: id.to_string(),
                name: name.to_string(),
                target,
            })
            .collect();
        voice.set_whisper_lists("fns", lists);
        for (id, _, keys) in WHISPER_LISTS {
            voice.bind_whisper(id, keys);
        }
    }

    /// Push to talk on Caps Lock; mute on Num Lock, which keeps its lock.
    pub fn lock_keys(&mut self) {
        let voice = self.voice.get_mut();
        voice.hotkeys = vec![
            Hotkey::new(HotkeyAction::PushToTalk, "CapsLock"),
            Hotkey::new(HotkeyAction::ToggleMute, "NumLock"),
        ];
        voice.set_keep_lock("NumLock", true);
    }

    /// 30: an added pack, chosen.
    pub fn tournament_pack(&mut self) {
        self.packs
            .push(("custom:tournament".into(), "Tournament pack".into()));
        self.sounds.get_mut().sound_pack = "custom:tournament".into();
    }

    /// 31: echo cancellation and automatic gain off, voices at half.
    pub fn playback(&mut self) {
        let a = self.audio.get_mut();
        a.activation = invid_core::audio_profile::Activation::Continuous;
        a.echo_cancellation = false;
        a.auto_gain_control = false;
        a.output_volume = 0.5;
        self.voice.get_mut().developer_stats = true;
    }

    /// A TeamSpeak pack just added, by its own name, chosen.
    pub fn named_pack(&mut self) {
        self.packs
            .push((NAMED_PACK.into(), "Teamspeak 2 SoundPack".into()));
        self.sounds.get_mut().sound_pack = NAMED_PACK.into();
        self.sounds.get_mut().set("file_done", true);
    }

    /// 33: no sounds.
    pub fn sounds_off(&mut self) {
        self.sounds.get_mut().sound_pack = "off".into();
    }
}

impl Store for Sample {
    fn audio(&self) -> AudioPrefs {
        self.audio.borrow().clone()
    }
    fn save_audio(&self, audio: &AudioPrefs) {
        *self.audio.borrow_mut() = audio.clone();
    }
    fn sounds(&self) -> sounds::Preferences {
        self.sounds.borrow().clone()
    }
    fn save_sounds(&self, prefs: &sounds::Preferences) {
        *self.sounds.borrow_mut() = prefs.clone();
    }
    fn sound_packs(&self) -> Vec<(String, String)> {
        self.packs.clone()
    }
    fn import_pack(&self, _: &Path) -> Result<sounds::Imported, String> {
        Err("Previews don't add packs.".into())
    }
    fn pack_info(&self, id: &str) -> Option<sounds::PackInfo> {
        (id == NAMED_PACK).then(|| sounds::PackInfo {
            name: "Teamspeak 2 SoundPack".into(),
            version: "1.0".into(),
            author: "Hunterpl".into(),
        })
    }
    fn remove_pack(&self, _: &str) -> Result<(), &'static str> {
        Err("Previews don't remove packs.")
    }
    fn voice(&self) -> VoiceSettings {
        self.voice.borrow().clone()
    }
    fn change_voice(&self, change: &mut dyn FnMut(&mut VoiceSettings)) {
        change(&mut self.voice.borrow_mut());
    }
    fn away(&self) -> away::Preferences {
        *self.away.borrow()
    }
    fn save_away(&self, prefs: away::Preferences) {
        *self.away.borrow_mut() = prefs;
    }
    fn notify(&self, _: &str) -> ServerNotify {
        ServerNotify::default()
    }
    fn log_keep(&self) -> Keep {
        self.log_keep.get()
    }
    fn set_log_keep(&self, keep: Keep) -> std::io::Result<LogDeleted> {
        self.log_keep.set(keep);
        Ok(Box::pin(std::future::ready(Ok(()))))
    }
}
