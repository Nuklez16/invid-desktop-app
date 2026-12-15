//! Local voice feedback. Event identifiers are shared with the 1.0.0 bridge.
mod decode;
mod import;
#[cfg(target_os = "windows")]
mod speech;
use crate::migration::NativeProfile;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

const PREF: &str = "native-sounds-v1.json";
const MAX: usize = 20 * 1024 * 1024;
pub struct Event {
    pub id: &'static str,
    pub label: &'static str,
    phrase: &'static str,
    hz: &'static [u16],
}
pub const EVENTS: &[Event] = &[
    Event {
        id: "connected",
        label: "Connected to a server",
        phrase: "Connected",
        hz: &[523, 659, 784],
    },
    Event {
        id: "disconnected",
        label: "Disconnected",
        phrase: "Disconnected",
        hz: &[784, 659, 523],
    },
    Event {
        id: "connection_lost",
        label: "Connection lost",
        phrase: "Connection lost",
        hz: &[440, 330, 220],
    },
    Event {
        id: "mic_muted",
        label: "Microphone muted",
        phrase: "Microphone muted",
        hz: &[520, 390],
    },
    Event {
        id: "mic_unmuted",
        label: "Microphone unmuted",
        phrase: "Microphone activated",
        hz: &[390, 520],
    },
    Event {
        id: "sound_muted",
        label: "Deafened",
        phrase: "Sound muted",
        hz: &[440, 294],
    },
    Event {
        id: "sound_unmuted",
        label: "Undeafened",
        phrase: "Sound resumed",
        hz: &[294, 440],
    },
    Event {
        id: "user_joined",
        label: "Someone joined your channel",
        phrase: "User joined your channel",
        hz: &[660, 880],
    },
    Event {
        id: "user_left",
        label: "Someone left your channel",
        phrase: "User left your channel",
        hz: &[880, 660],
    },
    Event {
        id: "channel_switched",
        label: "You changed channel",
        phrase: "Channel switched",
        hz: &[587, 740],
    },
    Event {
        id: "moved",
        label: "You were moved",
        phrase: "You were moved",
        hz: &[587, 494, 587],
    },
    Event {
        id: "kicked",
        label: "You were kicked",
        phrase: "You were kicked from the server",
        hz: &[392, 311, 233],
    },
    Event {
        id: "server_muted",
        label: "Muted by an admin",
        phrase: "You were muted",
        hz: &[349, 262],
    },
    Event {
        id: "poke",
        label: "You were poked",
        phrase: "You were poked",
        hz: &[988, 1319, 988, 1319],
    },
    Event {
        id: "message",
        label: "New text message",
        phrase: "Message received",
        hz: &[988],
    },
    Event {
        id: "share_started",
        label: "A screen share started",
        phrase: "Screen share started",
        hz: &[698, 880, 1047],
    },
    Event {
        id: "ptt_on",
        label: "Push-to-talk pressed",
        phrase: "",
        hz: &[1175],
    },
    Event {
        id: "ptt_off",
        label: "Push-to-talk released",
        phrase: "",
        hz: &[880],
    },
    Event {
        id: "mention",
        label: "You were mentioned",
        phrase: "You were mentioned",
        hz: &[784, 1175, 1568],
    },
];
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub sound_pack: String,
    pub sound_volume: f32,
    pub mention_volume: f32,
    pub mention_sound: bool,
    pub sounds_off: BTreeSet<String>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            sound_pack: "tones".into(),
            sound_volume: 0.6,
            mention_volume: 0.8,
            mention_sound: true,
            sounds_off: Default::default(),
        }
    }
}
impl Preferences {
    pub fn enabled(&self, id: &str) -> bool {
        if id == "mention" {
            return self.mention_sound;
        }
        matches!(id, "message" | "ptt_on" | "ptt_off") == self.sounds_off.contains(id)
    }
    pub fn toggle(&mut self, id: &str) {
        if id == "mention" {
            self.mention_sound = !self.mention_sound;
        } else if !self.sounds_off.remove(id) {
            self.sounds_off.insert(id.into());
        }
    }
    pub fn save(&self, profile: &NativeProfile) -> io::Result<()> {
        let mut f = tempfile::NamedTempFile::new_in(profile.folder())?;
        serde_json::to_writer(&mut f, self)?;
        f.flush()?;
        f.as_file().sync_all()?;
        f.persist(profile.folder().join(PREF))?;
        Ok(())
    }
}
impl NativeProfile {
    pub fn sounds(&self) -> Preferences {
        let saved = std::fs::File::open(self.folder().join(PREF))
            .ok()
            .and_then(|f| serde_json::from_reader(f.take(65536)).ok());
        let value: serde_json::Value = saved
            .or_else(|| {
                self.imported
                    .as_ref()?
                    .preferences
                    .get("invid.voice.prefs")
                    .and_then(|s| serde_json::from_str(s).ok())
            })
            .unwrap_or_default();
        let off = value["soundsEnabled"] == false;
        let mut prefs: Preferences = serde_json::from_value(value).unwrap_or_default();
        if off {
            prefs.sound_pack = "off".into();
        }
        prefs.sound_volume = prefs.sound_volume.clamp(0., 1.);
        prefs.mention_volume = prefs.mention_volume.clamp(0., 1.);
        prefs
    }
    pub fn sound_packs(&self) -> Vec<(String, String)> {
        let mut list = vec![
            ("tones".into(), "Tones".into()),
            ("spoken".into(), "Spoken (tones if unavailable)".into()),
            ("off".into(), "Off".into()),
        ];
        if let Some(profile) = &self.imported {
            list.extend(profile.packs.iter().map(|p| {
                (
                    format!("custom:{}", p.id),
                    p.name
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(40)
                        .collect(),
                )
            }));
        }
        list.extend(import::local(self.folder()));
        list
    }
    fn clip(&self, pack: &str, event: &str) -> Option<Vec<f32>> {
        let id = pack.strip_prefix("custom:")?;
        let file = self
            .imported
            .as_ref()?
            .packs
            .iter()
            .find(|p| p.id == id)?
            .files
            .iter()
            .find(|f| f.event == event)?;
        if file.data.len() > MAX * 4 / 3 + 4 {
            return None;
        }
        decode::decode(B64.decode(&file.data).ok()?)
    }
}

struct Request {
    event: &'static Event,
    /// Bundled audio to play instead of the event's clip (the message sound).
    clip: Option<&'static [u8]>,
    pack: String,
    volume: f32,
    output: String,
}
pub struct Player(Option<mpsc::SyncSender<Request>>);
impl Player {
    pub fn start(profile: &Arc<NativeProfile>) -> Self {
        let profile = Arc::downgrade(profile);
        let (tx, rx) = mpsc::sync_channel::<Request>(2);
        let worker = std::thread::Builder::new()
            .name("invid-sounds".into())
            .spawn(move || {
                let mut cache = import::Cache::default();
                while let Ok(r) = rx.recv() {
                    let Some(profile) = profile.upgrade() else {
                        break;
                    };
                    let samples = if let Some(clip) = r.clip {
                        decode::decode(clip.to_vec())
                    } else if r.pack == "spoken" {
                        speak(r.event.phrase)
                    } else if let Some(key) = r.pack.strip_prefix("local:") {
                        cache.clip(profile.folder(), key, r.event.id)
                    } else {
                        profile.clip(&r.pack, r.event.id)
                    }
                    .unwrap_or_else(|| decode::tones(r.event.hz));
                    drop(profile);
                    play(&r.output, &samples, r.volume);
                }
            });
        Self(worker.ok().map(|_| tx))
    }
    pub fn play(&self, p: &Preferences, id: &str, preview: bool, output: &str) {
        let Some(event) = EVENTS.iter().find(|e| e.id == id) else {
            return;
        };
        if !preview && !p.enabled(id) || id != "mention" && p.sound_pack == "off" {
            return;
        }
        let volume = if id == "mention" {
            p.mention_volume
        } else {
            p.sound_volume
        };
        if volume > 0.
            && let Some(tx) = &self.0
        {
            let _ = tx.try_send(Request {
                event,
                clip: None,
                pack: p.sound_pack.clone(),
                volume,
                output: output.into(),
            });
        }
    }
}

impl Player {
    /// Play bundled audio (an MP3, WAV or Ogg file's bytes) on an output at
    /// a volume from 0 to 1, as 1.0.0 played its message sound. The message
    /// event's tones stand in if it cannot be decoded.
    pub fn play_clip(&self, clip: &'static [u8], volume: f32, output: &str) {
        if volume > 0.
            && let (Some(tx), Some(event)) = (&self.0, EVENTS.iter().find(|e| e.id == "message"))
        {
            let _ = tx.try_send(Request {
                event,
                clip: Some(clip),
                pack: String::new(),
                volume: volume.min(1.),
                output: output.into(),
            });
        }
    }
}

fn speak(phrase: &str) -> Option<Vec<f32>> {
    if phrase.is_empty() {
        return None;
    }
    #[cfg(target_os = "windows")]
    if let Some(wav) = speech::wav(phrase) {
        return decode::decode(wav);
    }
    #[cfg(target_os = "linux")]
    for program in ["/usr/bin/espeak-ng", "/usr/bin/espeak"] {
        if let Ok(result) = std::process::Command::new(program)
            .args(["--stdout", phrase])
            .output()
            && result.status.success()
        {
            return decode::decode(result.stdout);
        }
    }
    None
}

/// The longest sound attachment played in the app; longer ones are saved
/// to listen to elsewhere.
pub const ATTACHMENT_SECONDS: usize = 5 * 60;

/// A sound attachment playing (1.0.0's inline audio player): decoded on its
/// own thread to 48 kHz stereo, then played to an output with pause, seek
/// and volume. Dropping it stops the sound.
pub struct Playback(Arc<PlayState>);

#[derive(Default)]
pub struct PlayState {
    /// Frames played, at 48 kHz.
    position: std::sync::atomic::AtomicU64,
    /// Frames in all; 0 until decoded.
    length: std::sync::atomic::AtomicU64,
    playing: std::sync::atomic::AtomicBool,
    failed: std::sync::atomic::AtomicBool,
    stop: std::sync::atomic::AtomicBool,
    /// f32 bits.
    volume: std::sync::atomic::AtomicU32,
    /// A frame to move to; u64::MAX for none.
    seek: std::sync::atomic::AtomicU64,
}

impl Playback {
    pub fn start(bytes: Vec<u8>, output: String, volume: f32) -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        let state = Arc::new(PlayState::default());
        state.volume.store(volume.clamp(0., 1.).to_bits(), Relaxed);
        state.seek.store(u64::MAX, Relaxed);
        state.playing.store(true, Relaxed);
        let shared = state.clone();
        let spawned = std::thread::Builder::new()
            .name("invid-audio-attachment".into())
            .spawn(move || {
                let Some(samples) = decode::decode_for(bytes, ATTACHMENT_SECONDS) else {
                    shared.failed.store(true, Relaxed);
                    shared.playing.store(false, Relaxed);
                    return;
                };
                shared.length.store(samples.len() as u64 / 2, Relaxed);
                run(&shared, &output, &samples);
            });
        if spawned.is_err() {
            state.failed.store(true, Relaxed);
        }
        Self(state)
    }
    pub fn playing(&self) -> bool {
        self.0.playing.load(std::sync::atomic::Ordering::Relaxed)
    }
    pub fn failed(&self) -> bool {
        self.0.failed.load(std::sync::atomic::Ordering::Relaxed)
    }
    /// Seconds played and in all (0 until decoded).
    pub fn times(&self) -> (f64, f64) {
        use std::sync::atomic::Ordering::Relaxed;
        (
            self.0.position.load(Relaxed) as f64 / 48_000.,
            self.0.length.load(Relaxed) as f64 / 48_000.,
        )
    }
    pub fn set_playing(&self, on: bool) {
        use std::sync::atomic::Ordering::Relaxed;
        // Playing again after the end starts over.
        if on && self.0.position.load(Relaxed) >= self.0.length.load(Relaxed) {
            self.0.seek.store(0, Relaxed);
        }
        self.0.playing.store(on, Relaxed);
    }
    pub fn seek(&self, seconds: f64) {
        let frame = (seconds.max(0.) * 48_000.) as u64;
        self.0
            .seek
            .store(frame, std::sync::atomic::Ordering::Relaxed);
    }
    pub fn set_volume(&self, volume: f32) {
        self.0.volume.store(
            volume.clamp(0., 1.).to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.0
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn run(state: &PlayState, output: &str, samples: &[f32]) {
    use std::sync::atomic::Ordering::Relaxed;
    let frames = samples.len() / 2;
    let mut stream: Option<invid_devices::Stream> = None;
    let mut due = Instant::now();
    while !state.stop.load(Relaxed) {
        let seek = state.seek.swap(u64::MAX, Relaxed);
        if seek != u64::MAX {
            state.position.store(seek.min(frames as u64), Relaxed);
        }
        let at = state.position.load(Relaxed) as usize;
        if !state.playing.load(Relaxed) || at >= frames {
            if at >= frames {
                state.playing.store(false, Relaxed);
            }
            // Pausing closes the output, as a paused player holds none.
            stream = None;
            std::thread::sleep(Duration::from_millis(20));
            due = Instant::now();
            continue;
        }
        if stream.is_none() {
            match invid_devices::Stream::start(output.into(), false, |_| {}) {
                Ok(s) => {
                    s.authorise(true);
                    stream = Some(s);
                }
                Err(_) => {
                    state.failed.store(true, Relaxed);
                    state.playing.store(false, Relaxed);
                    return;
                }
            }
        }
        let Some(s) = stream.as_ref() else { continue };
        if !s.current(1) {
            stream = None;
            continue;
        }
        let level = f32::from_bits(state.volume.load(Relaxed));
        let mut frame = [0.; 480];
        let chunk = &samples[at * 2..(at * 2 + 480).min(samples.len())];
        for (v, x) in frame.iter_mut().zip(chunk) {
            *v = x.clamp(-1., 1.) * level;
        }
        s.write(frame);
        state.position.store((at + chunk.len() / 2) as u64, Relaxed);
        due += Duration::from_millis(5);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}

fn play(id: &str, samples: &[f32], level: f32) {
    let Ok(stream) = invid_devices::Stream::start(id.into(), false, |_| {}) else {
        return;
    };
    stream.authorise(true);
    let mut due = Instant::now();
    for chunk in samples.chunks(480) {
        if !stream.current(1) {
            return;
        }
        let mut frame = [0.; 480];
        for (v, s) in frame.iter_mut().zip(chunk) {
            *v = s.clamp(-1., 1.) * level;
        }
        stream.write(frame);
        due += Duration::from_millis(5);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
    std::thread::sleep(Duration::from_millis(60));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_switches_and_levels() {
        let mut p: Preferences =
            serde_json::from_str(r#"{"soundsOff":["ptt_on","connected"],"soundVolume":0.3}"#)
                .unwrap();
        assert!(p.enabled("ptt_on"));
        assert!(!p.enabled("connected"));
        assert!(!p.enabled("message"));
        p.toggle("message");
        assert!(p.enabled("message"));
        assert_eq!(p.sound_volume, 0.3);
        assert_eq!(EVENTS.len(), 19);
    }
}
