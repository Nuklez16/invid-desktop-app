//! The chosen voice profile, kept beside the native profile. It is a
//! preference, not trust material, so it is stored as plain JSON and a
//! missing or unreadable file means the default (Balanced).
use crate::migration::{NativeProfile, exists, read};
pub use invid_engine::profile::Profile;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, ErrorKind, Write},
    path::Path,
};

const FILE: &str = "native-voice-v1.json";

/// One audio endpoint the engine can open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: String,
    pub label: String,
    pub capture: bool,
}

/// The endpoints now present, inputs and outputs. Empty where this build has
/// no native audio or the system's audio service cannot be asked.
pub fn list_devices() -> Vec<AudioDevice> {
    scan_devices().unwrap_or_default()
}

/// A failed scan must not displace the last good device list.
pub fn scan_devices() -> Option<Vec<AudioDevice>> {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        invid_devices::endpoints()
            .map(|items| {
                items
                    .into_iter()
                    .map(|e| AudioDevice {
                        id: e.id,
                        label: e.label,
                        capture: e.capture,
                    })
                    .collect()
            })
            .ok()
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    None
}

/// When the microphone sends.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Activation {
    /// Only while speech is heard, held open for the release time.
    #[default]
    Voice,
    Ptt,
    Continuous,
}

impl Activation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Voice => "Voice activation",
            Self::Ptt => "Push to talk",
            Self::Continuous => "Always on",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Voice => Self::Continuous,
            Self::Continuous => Self::Ptt,
            Self::Ptt => Self::Voice,
        }
    }

    fn engine(self) -> &'static str {
        match self {
            Self::Voice => "voice",
            Self::Ptt => "ptt",
            Self::Continuous => "continuous",
        }
    }
}

pub const RELEASE_MIN: u16 = 50;
pub const RELEASE_MAX: u16 = 1500;
pub const SENSITIVITY_MIN: i16 = -70;
pub const USER_VOLUME_MAX: f32 = 2.0;

/// What the person chose for audio, kept across restarts. Device IDs are
/// the engine's; "" is the system default. A saved device that is gone stays
/// saved (it may come back) but the default is used meanwhile.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioPrefs {
    pub input_id: String,
    pub output_id: String,
    /// 0 to 1, as in the 1.0.0 client.
    pub output_volume: f32,
    /// Per member, 0 to 2, keyed by user ID.
    pub user_volume: BTreeMap<u64, f32>,
    /// Members muted for this device only.
    pub muted_users: BTreeSet<u64>,
    pub noise_suppression: bool,
    pub echo_cancellation: bool,
    pub auto_gain_control: bool,
    pub activation: Activation,
    pub ptt_key: String,
    /// The push-to-talk key switches the microphone on with one press and
    /// off with the next, instead of being held. Older saves have none.
    pub ptt_toggle: bool,
    pub ptt_release_ms: u16,
    pub voice_release_ms: u16,
    /// dB, the voice activation threshold.
    pub sensitivity: i16,
    pub auto_sensitivity: bool,
    /// Kept across restarts; older saves have none.
    #[serde(default)]
    pub quiet: QuietShares,
    /// Per sharer, 0 to 2: their screen share's sound, apart from their
    /// voice. Older saves have none.
    #[serde(default)]
    pub share_volume: BTreeMap<u64, f32>,
    /// Others are turned down while a priority speaker is heard. Older
    /// saves have none: on.
    pub duck_priority: bool,
}

/// Stream sound turned off for this device: every share's, or some
/// people's. Saved with the other audio choices.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuietShares {
    pub all: bool,
    pub users: BTreeSet<u64>,
}

impl Default for AudioPrefs {
    fn default() -> Self {
        Self {
            input_id: String::new(),
            output_id: String::new(),
            output_volume: 1.0,
            user_volume: BTreeMap::new(),
            muted_users: BTreeSet::new(),
            noise_suppression: true,
            echo_cancellation: true,
            auto_gain_control: true,
            activation: Activation::Voice,
            ptt_key: String::new(),
            ptt_toggle: false,
            ptt_release_ms: 200,
            voice_release_ms: 500,
            sensitivity: -45,
            auto_sensitivity: false,
            quiet: Default::default(),
            share_volume: BTreeMap::new(),
            duck_priority: true,
        }
    }
}

impl AudioPrefs {
    /// Clamp what a file or caller supplied into the ranges the engine and
    /// the 1.0.0 client accept; a non-finite number becomes the default.
    pub fn sanitised(mut self) -> Self {
        let fix = |v: f32, max: f32, default: f32| {
            if v.is_finite() {
                v.clamp(0.0, max)
            } else {
                default
            }
        };
        self.output_volume = fix(self.output_volume, 1.0, 1.0);
        self.user_volume = (self.user_volume.into_iter())
            .map(|(u, v)| (u, fix(v, USER_VOLUME_MAX, 1.0)))
            .filter(|(_, v)| *v != 1.0)
            .collect();
        self.share_volume = (self.share_volume.into_iter())
            .map(|(u, v)| (u, fix(v, USER_VOLUME_MAX, 1.0)))
            .filter(|(_, v)| *v != 1.0)
            .collect();
        self.ptt_release_ms = self.ptt_release_ms.min(1000);
        self.voice_release_ms = self.voice_release_ms.clamp(RELEASE_MIN, RELEASE_MAX);
        self.sensitivity = self.sensitivity.clamp(SENSITIVITY_MIN, 0);
        self
    }

    pub fn volume_of(&self, user: u64) -> f32 {
        self.user_volume.get(&user).copied().unwrap_or(1.0)
    }

    pub fn set_user_volume(&mut self, user: u64, volume: f32) {
        let v = if volume.is_finite() {
            volume.clamp(0.0, USER_VOLUME_MAX)
        } else {
            1.0
        };
        if v == 1.0 {
            self.user_volume.remove(&user);
        } else {
            self.user_volume.insert(user, v);
        }
    }

    /// `user`'s screen share sound, 0 to 2.
    pub fn share_volume_of(&self, user: u64) -> f32 {
        self.share_volume.get(&user).copied().unwrap_or(1.0)
    }

    pub fn set_share_volume(&mut self, user: u64, volume: f32) {
        let v = if volume.is_finite() {
            volume.clamp(0.0, USER_VOLUME_MAX)
        } else {
            1.0
        };
        if v == 1.0 {
            self.share_volume.remove(&user);
        } else {
            self.share_volume.insert(user, v);
        }
    }

    /// Toggle local mute; returns whether the member is now muted for me.
    pub fn toggle_user_mute(&mut self, user: u64) -> bool {
        if !self.muted_users.remove(&user) {
            self.muted_users.insert(user);
        }
        self.muted_users.contains(&user)
    }

    /// The saved choice if that device is still present, else the system
    /// default (""), as `deviceSelection.ts` does when a device is not found.
    pub fn resolve<'a>(&'a self, devices: &[AudioDevice], capture: bool) -> &'a str {
        let id = if capture {
            &self.input_id
        } else {
            &self.output_id
        };
        let present = devices.iter().any(|d| d.capture == capture && d.id == *id);
        if present { id } else { "" }
    }

    /// `resolve` before any device list exists: the saved choice stands.
    pub fn resolve_opt<'a>(&'a self, devices: Option<&[AudioDevice]>, capture: bool) -> &'a str {
        match devices {
            Some(list) => self.resolve(list, capture),
            None if capture => &self.input_id,
            None => &self.output_id,
        }
    }

    /// The fields of `local.config` this struct owns. `devices` is the last
    /// list seen; before any list the saved choice is passed through.
    pub fn engine_fields(&self, devices: Option<&[AudioDevice]>) -> serde_json::Value {
        let (input, output) = match devices {
            Some(list) => (self.resolve(list, true), self.resolve(list, false)),
            None => (self.input_id.as_str(), self.output_id.as_str()),
        };
        let users: serde_json::Map<String, serde_json::Value> = (self.user_volume.iter())
            .map(|(u, v)| (u.to_string(), serde_json::json!(v)))
            .collect();
        let shares: serde_json::Map<String, serde_json::Value> = (self.share_volume.iter())
            .map(|(u, v)| (u.to_string(), serde_json::json!(v)))
            .collect();
        serde_json::json!({
            "autoSensitivity":self.auto_sensitivity,"quietAll":self.quiet.all,"quietShares":self.quiet.users,
            "transmit": self.activation.engine(), "sensitivity": self.sensitivity,
            "pttReleaseMs":self.ptt_release_ms, "voiceReleaseMs": self.voice_release_ms,
            "noiseSuppression": self.noise_suppression,
            "echoCancellation": self.echo_cancellation,
            "autoGainControl": self.auto_gain_control,
            "outputVolume": self.output_volume,
            "userVolume": users, "mutedUsers": self.muted_users, "shareVolume": shares,
            "inputId": input, "outputId": output,
        })
    }
}

/// The next (or previous, `delta` < 0) device in the list after `current`,
/// the system default ("") being one step before the first. Wraps.
pub fn cycle_device(current: &str, devices: &[AudioDevice], capture: bool, delta: i32) -> String {
    let ids: Vec<&str> = std::iter::once("")
        .chain(
            devices
                .iter()
                .filter(|d| d.capture == capture)
                .map(|d| d.id.as_str()),
        )
        .collect();
    let at = ids.iter().position(|id| *id == current).unwrap_or(0) as i32;
    ids[(at + delta).rem_euclid(ids.len() as i32) as usize].to_owned()
}

/// What `native-voice-v1.json` holds. Older files have only `profile`.
struct Saved {
    profile: Profile,
    audio: AudioPrefs,
}

impl NativeProfile {
    /// The folder the profile lives in, for the app's own plain preferences
    /// (window placement). Never for keys or trust material.
    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// The audio choices last saved, else the defaults.
    pub fn audio_prefs(&self) -> AudioPrefs {
        load(&self.root).audio
    }

    pub fn save_audio_prefs(&self, audio: &AudioPrefs) -> io::Result<()> {
        self.set_audio_now(audio.clone().sanitised());
        let saved = load(&self.root);
        store(
            &self.root,
            &Saved {
                audio: audio.clone().sanitised(),
                ..saved
            },
        )
    }
}

fn load(root: &Path) -> Saved {
    let path = root.join(FILE);
    let value = if exists(&path).unwrap_or(false) {
        read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
    } else {
        None
    };
    let Some(value) = value else {
        return Saved {
            profile: Profile::default(),
            audio: AudioPrefs::default(),
        };
    };
    Saved {
        profile: value["profile"]
            .as_str()
            .and_then(|p| p.parse().ok())
            .unwrap_or_default(),
        // A damaged "audio" part costs only the audio choices.
        audio: serde_json::from_value::<AudioPrefs>(value["audio"].clone())
            .unwrap_or_default()
            .sanitised(),
    }
}

fn store(root: &Path, saved: &Saved) -> io::Result<()> {
    let plain = serde_json::to_vec(&serde_json::json!({
        "profile": saved.profile, "audio": saved.audio,
    }))
    .map_err(|_| ErrorKind::InvalidData)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&plain)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(FILE)).map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(root)?.sync_all()?;
    Ok(())
}

impl AudioPrefs {
    /// No voice processing at all, for a good microphone and headphones.
    pub fn studio(&self) -> bool {
        !(self.noise_suppression || self.echo_cancellation || self.auto_gain_control)
    }

    pub fn set_studio(&mut self, on: bool) {
        self.noise_suppression = !on;
        self.echo_cancellation = !on;
        self.auto_gain_control = !on;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_studio_microphone_turns_all_processing_off_and_back_on() {
        let mut audio = AudioPrefs::default();
        assert!(!audio.studio());
        audio.set_studio(true);
        assert!(audio.studio() && !audio.noise_suppression && !audio.auto_gain_control);
        // One of them back on is no longer the preset.
        audio.echo_cancellation = true;
        assert!(!audio.studio());
        audio.set_studio(true);
        audio.set_studio(false);
        assert_eq!(audio, AudioPrefs::default());
    }

    use super::*;

    fn save(root: &Path, profile: Profile) {
        let saved = load(root);
        store(root, &Saved { profile, ..saved }).unwrap();
    }

    fn dev(id: &str, capture: bool) -> AudioDevice {
        AudioDevice {
            id: id.into(),
            label: id.into(),
            capture,
        }
    }

    #[test]
    fn balanced_until_another_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).profile, Profile::Balanced);
        for profile in Profile::ALL {
            save(dir.path(), profile);
            assert_eq!(load(dir.path()).profile, profile);
        }
    }

    #[test]
    fn an_unreadable_choice_falls_back_to_balanced() {
        let dir = tempfile::tempdir().unwrap();
        for bad in [&b"{\"profile\":\"loud\"}"[..], b"not json", b"{}", b"[]"] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            assert_eq!(load(dir.path()).profile, Profile::Balanced);
            assert_eq!(load(dir.path()).audio, AudioPrefs::default());
        }
        std::fs::write(dir.path().join(FILE), b"{\"profile\":\"studio\"}").unwrap();
        assert_eq!(load(dir.path()).profile, Profile::Studio);
    }

    #[test]
    fn an_old_file_keeps_its_profile_and_gets_default_audio() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"{\"profile\":\"competitive\"}").unwrap();
        let saved = load(dir.path());
        assert_eq!(saved.profile, Profile::Competitive);
        assert_eq!(saved.audio, AudioPrefs::default());
        // Saving the profile again does not lose later audio choices, and
        // saving audio does not lose the profile.
        let mut audio = saved.audio;
        audio.output_volume = 0.4;
        store(dir.path(), &Saved { audio, ..saved }).unwrap();
        save(dir.path(), Profile::Studio);
        let again = load(dir.path());
        assert_eq!(
            (again.profile, again.audio.output_volume),
            (Profile::Studio, 0.4)
        );
    }

    #[test]
    fn others_give_way_to_priority_speakers_unless_turned_off() {
        let old: AudioPrefs = serde_json::from_str(r#"{"output_volume":0.5}"#).unwrap();
        assert!(old.duck_priority);
        let dir = tempfile::tempdir().unwrap();
        let audio = AudioPrefs {
            duck_priority: false,
            ..old
        };
        let saved = Saved {
            audio: audio.clone(),
            ..load(dir.path())
        };
        store(dir.path(), &saved).unwrap();
        assert_eq!(load(dir.path()).audio, audio);
    }

    #[test]
    fn audio_choices_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut audio = AudioPrefs {
            input_id: "mic".into(),
            output_id: "spk".into(),
            noise_suppression: false,
            activation: Activation::Continuous,
            voice_release_ms: 800,
            sensitivity: -30,
            ..Default::default()
        };
        audio.set_user_volume(7, 1.5);
        assert!(audio.toggle_user_mute(9));
        // Stream sound turned off stays off after a restart.
        audio.quiet = QuietShares {
            all: true,
            users: [4].into(),
        };
        store(
            dir.path(),
            &Saved {
                profile: Profile::Balanced,
                audio: audio.clone(),
            },
        )
        .unwrap();
        assert_eq!(load(dir.path()).audio, audio);
    }

    #[test]
    fn partial_and_hostile_audio_is_filled_and_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let file = br#"{"profile":"balanced","audio":{"output_volume":7,"voice_release_ms":1,
            "sensitivity":-500,"user_volume":{"3":9,"4":1.0},"echo_cancellation":false}}"#;
        std::fs::write(dir.path().join(FILE), file).unwrap();
        let a = load(dir.path()).audio;
        assert_eq!(
            (a.output_volume, a.voice_release_ms, a.sensitivity),
            (1.0, 50, -70)
        );
        assert_eq!(a.user_volume.get(&3), Some(&2.0));
        assert!(!a.user_volume.contains_key(&4));
        assert!(!a.echo_cancellation && a.noise_suppression && a.auto_gain_control);
        // A wrongly typed audio part loses only the audio choices.
        std::fs::write(dir.path().join(FILE), br#"{"profile":"studio","audio":5}"#).unwrap();
        let saved = load(dir.path());
        assert_eq!(
            (saved.profile, saved.audio),
            (Profile::Studio, AudioPrefs::default())
        );
    }

    #[test]
    fn a_missing_device_falls_back_to_the_default() {
        let list = [dev("mic1", true), dev("spk1", false)];
        let mut prefs = AudioPrefs {
            input_id: "mic1".into(),
            output_id: "spk1".into(),
            ..Default::default()
        };
        assert_eq!(prefs.resolve(&list, true), "mic1");
        assert_eq!(prefs.resolve(&list, false), "spk1");
        // An output ID is not an input, and an unplugged device is not used.
        prefs.input_id = "spk1".into();
        prefs.output_id = "gone".into();
        assert_eq!(prefs.resolve(&list, true), "");
        assert_eq!(prefs.resolve(&list, false), "");
        let fields = prefs.engine_fields(Some(&list));
        assert_eq!(
            (fields["inputId"].as_str(), fields["outputId"].as_str()),
            (Some(""), Some(""))
        );
        // The choice is kept, so it applies again when the device returns.
        assert_eq!(prefs.output_id, "gone");
        assert_eq!(prefs.engine_fields(None)["outputId"], "gone");
    }

    #[test]
    fn engine_fields_carry_every_control() {
        let mut p = AudioPrefs {
            output_volume: 0.5,
            activation: Activation::Continuous,
            voice_release_ms: 250,
            auto_gain_control: false,
            ..Default::default()
        };
        p.set_user_volume(12, 0.25);
        p.toggle_user_mute(5);
        let f = p.engine_fields(None);
        assert_eq!(f["transmit"], "continuous");
        assert_eq!(f["voiceReleaseMs"], 250);
        assert_eq!(f["outputVolume"], 0.5);
        assert_eq!(f["autoGainControl"], false);
        assert_eq!(f["userVolume"]["12"], 0.25);
        assert_eq!(f["mutedUsers"], serde_json::json!([5]));
        assert_eq!(f["noiseSuppression"], true);
    }

    #[test]
    fn user_volume_and_mute_toggle() {
        let mut p = AudioPrefs::default();
        assert_eq!(p.volume_of(3), 1.0);
        p.set_user_volume(3, 5.0);
        assert_eq!(p.volume_of(3), 2.0);
        p.set_user_volume(3, 1.0);
        assert!(p.user_volume.is_empty());
        assert!(p.toggle_user_mute(3));
        assert!(!p.toggle_user_mute(3));
    }

    #[test]
    fn a_streams_volume_is_kept_apart_from_the_voice() {
        let mut p = AudioPrefs::default();
        assert_eq!(p.share_volume_of(3), 1.0);
        p.set_user_volume(3, 0.5);
        p.set_share_volume(3, 1.5);
        assert_eq!((p.volume_of(3), p.share_volume_of(3)), (0.5, 1.5));
        p.set_share_volume(4, f32::NAN);
        p.set_share_volume(5, 9.0);
        assert_eq!((p.share_volume_of(4), p.share_volume_of(5)), (1.0, 2.0));
        let fields = p.engine_fields(None);
        assert_eq!(
            fields["shareVolume"],
            serde_json::json!({"3": 1.5, "5": 2.0})
        );
        // Saved and read back; older saves have none.
        let back: AudioPrefs = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back.share_volume_of(3), 1.5);
        let old: AudioPrefs = serde_json::from_str(r#"{"output_volume":0.8}"#).unwrap();
        assert!(old.share_volume.is_empty());
        // A hostile save is clamped.
        let bad: AudioPrefs = serde_json::from_str(r#"{"share_volume":{"3":40}}"#).unwrap();
        assert_eq!(bad.sanitised().share_volume_of(3), 2.0);
    }

    #[test]
    fn cycling_visits_default_then_each_device_of_its_kind() {
        let list = [dev("a", true), dev("o", false), dev("b", true)];
        assert_eq!(cycle_device("", &list, true, 1), "a");
        assert_eq!(cycle_device("a", &list, true, 1), "b");
        assert_eq!(cycle_device("b", &list, true, 1), "");
        assert_eq!(cycle_device("", &list, true, -1), "b");
        assert_eq!(cycle_device("gone", &list, false, 1), "o");
    }
}

/// One sample shared with the audio thread. A stopped source decays to zero
/// on the next read. No PCM or level is put on the network.
#[derive(Default)]
pub struct Meter(std::sync::Arc<std::sync::atomic::AtomicU32>);

impl Meter {
    pub fn subscribe(&self) -> crate::voice::Command {
        crate::voice::Command::Meter(std::sync::Arc::downgrade(&self.0))
    }

    pub fn percent(&self) -> u8 {
        let rms = f32::from_bits(self.0.swap(0, std::sync::atomic::Ordering::Relaxed));
        if !rms.is_finite() || rms <= 0.0 {
            return 0;
        }
        ((1.0 + 20.0 * rms.log10() / 70.0).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    /// Explicit local loopback. Dropping the handle disconnects the worker.
    pub fn test(&self, prefs: &AudioPrefs, devices: &[AudioDevice]) -> io::Result<MicTest> {
        let mut config = prefs.engine_fields(Some(devices));
        config["allowed"] = true.into();
        config["held"] = true.into();
        config["transmit"] = "continuous".into();
        let options = serde_json::from_value(config)?;
        let (tx, rx) = std::sync::mpsc::channel();
        let slot = self.0.clone();
        let worker = std::thread::Builder::new()
            .name("invid-mic-test".into())
            .spawn(move || {
                let _ = invid_engine::monitor::run(options, rx, |_, _, rms| {
                    slot.store(rms.to_bits(), std::sync::atomic::Ordering::Relaxed);
                    true
                });
            })?;
        Ok(MicTest { _stop: tx, worker })
    }
}
pub struct MicTest {
    _stop: std::sync::mpsc::Sender<invid_engine::monitor::Options>,
    worker: std::thread::JoinHandle<()>,
}
impl MicTest {
    pub fn ended(&self) -> bool {
        self.worker.is_finished()
    }
}

#[test]
fn meter_is_bounded_and_clears_when_input_stops() {
    let m = Meter::default();
    for (value, expected) in [(0., 0), (f32::NAN, 0), (0.01, 43), (1., 100), (2., 100)] {
        m.0.store(value.to_bits(), std::sync::atomic::Ordering::Relaxed);
        assert_eq!(m.percent(), expected);
        assert_eq!(m.percent(), 0);
    }
}
