//! Local voice feedback. Event identifiers are shared with the 1.0.0 bridge.
mod decode;
mod import;
#[cfg(target_os = "windows")]
mod speech;
mod stretch;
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
    /// Every event on or off (1.0.0's `everyEvent`): what differs from
    /// each event's default is listed. The mention sound has its own switch.
    pub fn set_all(&mut self, on: bool) {
        self.sounds_off = EVENTS
            .iter()
            .map(|e| e.id)
            .filter(|id| *id != "mention" && matches!(*id, "message" | "ptt_on" | "ptt_off") == on)
            .map(str::to_owned)
            .collect();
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
    /// The base64 audio an imported pack holds for an event.
    fn clip_data(&self, pack: &str, event: &str) -> Option<String> {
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
        (file.data.len() <= MAX * 4 / 3 + 4).then(|| file.data.clone())
    }
}

struct Request {
    event: &'static Event,
    /// Bundled audio to play instead of the event's clip (the message sound).
    clip: Option<&'static [u8]>,
    pack: String,
    volume: f32,
    output: String,
    /// When the event asked for the sound, for the timing figures.
    at: Instant,
}
enum Message {
    Play(Request),
    /// Decode these events' sounds and open the output ahead of the first.
    Warm {
        pack: String,
        events: Vec<&'static Event>,
        output: String,
    },
}

/// Decoded sounds, kept so each is decoded once. Keyed by what they are made
/// from, so a changed pack or a re-imported file is decoded afresh.
#[derive(Default)]
struct Clips {
    map: std::collections::HashMap<String, Arc<Vec<f32>>>,
    /// How many decodes were done, for tests.
    decodes: usize,
}
impl Clips {
    /// More than every event of a few packs: start again rather than grow.
    const MAX: usize = 96;

    fn get(
        &mut self,
        key: String,
        make: impl FnOnce() -> Option<Vec<f32>>,
    ) -> Option<Arc<Vec<f32>>> {
        if let Some(hit) = self.map.get(&key) {
            return Some(hit.clone());
        }
        let decoded = Arc::new(make()?);
        self.decodes += 1;
        if self.map.len() >= Self::MAX {
            self.map.clear();
        }
        self.map.insert(key, decoded.clone());
        Some(decoded)
    }
}

fn digest(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// The output kept open between sounds: opening one is the slow part of a
/// sound. Dropped after a quiet spell.
struct Open {
    id: String,
    stream: invid_devices::Stream,
    used: Instant,
}
const KEEP_OPEN: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Worker {
    cache: import::Cache,
    clips: Clips,
    open: Option<Open>,
}
impl Worker {
    fn samples(
        &mut self,
        profile: &NativeProfile,
        pack: &str,
        event: &'static Event,
        clip: Option<&'static [u8]>,
    ) -> Arc<Vec<f32>> {
        let key = |kind: &str| format!("{kind}/{pack}/{}", event.id);
        let found = if let Some(clip) = clip {
            self.clips.get(
                format!("bundled/{:p}/{}", clip.as_ptr(), clip.len()),
                || decode::decode(clip.to_vec()),
            )
        } else if pack == "spoken" {
            self.clips.get(key("spoken"), || speak(event.phrase))
        } else if let Some(local) = pack.strip_prefix("local:") {
            let cache = &mut self.cache;
            self.clips.get(key("local"), || {
                cache.clip(profile.folder(), local, event.id)
            })
        } else if let Some(data) = profile.clip_data(pack, event.id) {
            self.clips
                .get(format!("{}/{:x}", key("custom"), digest(&data)), || {
                    decode::decode(B64.decode(&data).ok()?)
                })
        } else {
            None
        };
        found.unwrap_or_else(|| {
            self.clips
                .get(format!("tones/{}", event.id), || {
                    Some(decode::tones(event.hz))
                })
                .unwrap_or_default()
        })
    }

    /// The output for `id`, opened now if it is not already.
    fn output(&mut self, id: &str) -> Option<&invid_devices::Stream> {
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.id != id || !o.stream.current(1))
        {
            self.open = None;
        }
        if self.open.is_none() {
            let stream = invid_devices::Stream::start(id.into(), false, |_| {}).ok()?;
            stream.authorise(true);
            self.open = Some(Open {
                id: id.into(),
                stream,
                used: Instant::now(),
            });
        }
        let open = self.open.as_mut()?;
        open.used = Instant::now();
        Some(&open.stream)
    }

    fn handle(&mut self, profile: &NativeProfile, message: Message) {
        match message {
            Message::Warm {
                pack,
                events,
                output,
            } => {
                for event in events {
                    self.samples(profile, &pack, event, None);
                }
                self.output(&output);
            }
            Message::Play(r) => {
                let samples = self.samples(profile, &r.pack, r.event, r.clip);
                if let Some(stream) = self.output(&r.output) {
                    play(stream, &samples, r.volume, r.at);
                }
            }
        }
    }

    fn idle(&mut self) {
        if self
            .open
            .as_ref()
            .is_some_and(|o| o.used.elapsed() > KEEP_OPEN)
        {
            self.open = None;
        }
    }
}

/// Microseconds from the event asking for a sound to its first audio being
/// handed to the output, for the last sound played (0 before any).
pub static LAST_START_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub struct Player(Option<mpsc::SyncSender<Message>>);
impl Player {
    pub fn start(profile: &Arc<NativeProfile>) -> Self {
        let profile = Arc::downgrade(profile);
        let (tx, rx) = mpsc::sync_channel::<Message>(8);
        let worker = std::thread::Builder::new()
            .name("invid-sounds".into())
            .spawn(move || {
                let mut worker = Worker::default();
                loop {
                    match rx.recv_timeout(Duration::from_secs(5)) {
                        Ok(message) => {
                            let Some(profile) = profile.upgrade() else {
                                break;
                            };
                            worker.handle(&profile, message);
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => worker.idle(),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
        Self(worker.ok().map(|_| tx))
    }

    /// Get ready for the first sound: decode the enabled events' sounds and
    /// open the output, so that sound starts at once.
    pub fn warm(&self, p: &Preferences, output: &str) {
        if p.sound_pack == "off" || p.sound_volume <= 0. {
            return;
        }
        if let Some(tx) = &self.0 {
            let _ = tx.try_send(Message::Warm {
                pack: p.sound_pack.clone(),
                events: EVENTS.iter().filter(|e| p.enabled(e.id)).collect(),
                output: output.into(),
            });
        }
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
            let _ = tx.try_send(Message::Play(Request {
                event,
                clip: None,
                pack: p.sound_pack.clone(),
                volume,
                output: output.into(),
                at: Instant::now(),
            }));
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
            let _ = tx.try_send(Message::Play(Request {
                event,
                clip: Some(clip),
                pack: String::new(),
                volume: volume.min(1.),
                output: output.into(),
                at: Instant::now(),
            }));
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

/// Decoded sound held ahead of an attachment playing: about a second.
const AHEAD: usize = 48_000 * 2;

/// A sound attachment playing (1.0.0's inline audio player, which had no
/// length limit): decoded on its own thread as it plays, a second ahead at
/// most, to 48 kHz stereo, and played to an output with pause, seek and
/// volume. Dropping it stops the sound.
pub struct Playback(Arc<PlayState>);

#[derive(Default)]
pub struct PlayState {
    /// Frames played, at 48 kHz.
    position: std::sync::atomic::AtomicU64,
    /// Frames in all; 0 until known (from the file, or once played to the end).
    length: std::sync::atomic::AtomicU64,
    playing: std::sync::atomic::AtomicBool,
    failed: std::sync::atomic::AtomicBool,
    stop: std::sync::atomic::AtomicBool,
    /// f32 bits.
    volume: std::sync::atomic::AtomicU32,
    /// A frame to move to; u64::MAX for none.
    seek: std::sync::atomic::AtomicU64,
    /// Playback speed, f32 bits; the pitch is kept.
    rate: std::sync::atomic::AtomicU32,
}

/// A speed for [`Playback::set_rate`]: 0.5 to 2, or 1 if not a number.
fn clamp_rate(rate: f32) -> f32 {
    if rate.is_finite() {
        rate.clamp(0.5, 2.)
    } else {
        1.
    }
}

impl Playback {
    pub fn start(bytes: Vec<u8>, output: String, volume: f32) -> Self {
        use std::sync::atomic::Ordering::Relaxed;
        let state = Arc::new(PlayState::default());
        state.volume.store(volume.clamp(0., 1.).to_bits(), Relaxed);
        state.seek.store(u64::MAX, Relaxed);
        state.rate.store(1f32.to_bits(), Relaxed);
        state.playing.store(true, Relaxed);
        let shared = state.clone();
        let spawned = std::thread::Builder::new()
            .name("invid-audio-attachment".into())
            .spawn(move || {
                let Some(source) = decode::Streaming::new(bytes) else {
                    shared.failed.store(true, Relaxed);
                    shared.playing.store(false, Relaxed);
                    return;
                };
                shared.length.store(source.length.unwrap_or(0), Relaxed);
                run(&shared, &output, source);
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
        let length = self.0.length.load(Relaxed);
        if on && length > 0 && self.0.position.load(Relaxed) >= length {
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
    /// Plays faster or slower (0.5 to 2 times; the website offers 1, 1.5 and
    /// 2) with the pitch kept. Takes effect within a few milliseconds.
    pub fn set_rate(&self, rate: f32) {
        self.0.rate.store(
            clamp_rate(rate).to_bits(),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
    pub fn rate(&self) -> f32 {
        f32::from_bits(self.0.rate.load(std::sync::atomic::Ordering::Relaxed))
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        self.0
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn run(state: &PlayState, output: &str, mut source: decode::Streaming) {
    use std::sync::atomic::Ordering::Relaxed;
    // Twice the room, for a second ahead at double speed.
    let mut ahead = std::collections::VecDeque::with_capacity(2 * AHEAD + 12_000);
    let mut stretcher = stretch::Stretcher::new();
    let mut ended = false;
    let mut stream: Option<invid_devices::Stream> = None;
    let mut due = Instant::now();
    while !state.stop.load(Relaxed) {
        let seek = state.seek.swap(u64::MAX, Relaxed);
        if seek != u64::MAX {
            ahead.clear();
            stretcher.clear();
            let length = state.length.load(Relaxed);
            let target = if length > 0 { seek.min(length) } else { seek };
            match source.seek(target) {
                Some(at) => {
                    state.position.store(at, Relaxed);
                    ended = false;
                }
                // A file that cannot seek starts over and plays on to there.
                None => {
                    if let Some(at) = source.seek(0) {
                        state.position.store(at, Relaxed);
                        ended = false;
                        let mut skip = target;
                        while skip > 0 && source.next(&mut ahead) {
                            let frames = (ahead.len() / 2) as u64;
                            let drop = frames.min(skip);
                            ahead.drain(..(drop * 2) as usize);
                            skip -= drop;
                            state.position.fetch_add(drop, Relaxed);
                        }
                    }
                }
            }
        }
        let rate = f32::from_bits(state.rate.load(Relaxed));
        if rate == 1. && !stretcher.idle() {
            // Back to normal speed: what the stretcher took but has not
            // played goes back ahead.
            state
                .position
                .fetch_add(stretcher.release(&mut ahead), Relaxed);
        }
        let want = if rate > 1. {
            (AHEAD as f32 * rate) as usize
        } else {
            AHEAD
        };
        while !ended && ahead.len() < want {
            if !source.next(&mut ahead) {
                ended = true;
            }
        }
        let drained = ended && ahead.is_empty() && stretcher.idle();
        if drained {
            // The end: its length is now known.
            state.length.store(state.position.load(Relaxed), Relaxed);
        }
        if !state.playing.load(Relaxed) || drained {
            if drained {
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
        let played = if rate == 1. {
            let n = ahead.len().min(480);
            for (v, x) in frame.iter_mut().zip(ahead.drain(..n)) {
                *v = x * level;
            }
            n as u64 / 2
        } else {
            let (_, played) = stretcher.process(rate, &mut ahead, ended, &mut frame);
            for v in &mut frame {
                *v *= level;
            }
            played
        };
        s.write(frame);
        let at = state.position.fetch_add(played, Relaxed) + played;
        // A file that misstated its length grows to what plays.
        if state.length.load(Relaxed) < at {
            state.length.store(at, Relaxed);
        }
        due += Duration::from_millis(5);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}

fn play(stream: &invid_devices::Stream, samples: &[f32], level: f32, asked: Instant) {
    let mut due = Instant::now();
    let mut first = true;
    for chunk in samples.chunks(480) {
        if !stream.current(1) {
            return;
        }
        let mut frame = [0.; 480];
        for (v, s) in frame.iter_mut().zip(chunk) {
            *v = s.clamp(-1., 1.) * level;
        }
        stream.write(frame);
        if std::mem::take(&mut first) {
            let us = asked.elapsed().as_micros() as u64;
            LAST_START_US.store(us, std::sync::atomic::Ordering::Relaxed);
            if std::env::var_os("INVID_SOUND_TIMING").is_some() {
                eprintln!("sound: first audio {us} us after the event");
            }
        }
        due += Duration::from_millis(5);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_is_decoded_once_and_again_when_its_source_changes() {
        let mut clips = Clips::default();
        let make = || Some(vec![0.5; 4]);
        let a = clips.get("spoken/connected".into(), make).unwrap();
        let b = clips
            .get("spoken/connected".into(), || panic!("decoded twice"))
            .unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert_eq!(clips.decodes, 1);
        // Another pack, or the same pack with other audio: decoded afresh.
        clips.get("custom/p/connected/1".into(), make).unwrap();
        clips.get("custom/p/connected/2".into(), make).unwrap();
        assert_eq!(clips.decodes, 3);
        assert_ne!(digest("AAA"), digest("AAB"));
        // One that fails to decode is tried again, not remembered.
        assert!(clips.get("bad".into(), || None).is_none());
        assert!(clips.get("bad".into(), || Some(vec![0.])).is_some());
    }

    #[test]
    fn the_cache_does_not_grow_without_end() {
        let mut clips = Clips::default();
        for i in 0..(Clips::MAX * 2) {
            clips.get(format!("k{i}"), || Some(vec![0.])).unwrap();
        }
        assert!(clips.map.len() <= Clips::MAX);
    }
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

    #[test]
    fn every_event_switches_on_and_off_leaving_the_mention_sound() {
        let mut p = Preferences::default();
        let events = || EVENTS.iter().filter(|e| e.id != "mention");
        p.set_all(true);
        assert!(events().all(|e| p.enabled(e.id)));
        p.set_all(false);
        assert!(events().all(|e| !p.enabled(e.id)));
        assert!(p.mention_sound);
        // As saved, the quiet-by-default events are left out when off.
        assert!(!p.sounds_off.contains("message") && p.sounds_off.contains("connected"));
    }

    #[test]
    fn speeds_are_clamped() {
        assert_eq!(clamp_rate(1.5), 1.5);
        assert_eq!(clamp_rate(3.), 2.);
        assert_eq!(clamp_rate(0.1), 0.5);
        assert_eq!(clamp_rate(f32::NAN), 1.);
        assert_eq!(clamp_rate(f32::INFINITY), 1.);
    }
}
