//! Local voice feedback. Event identifiers are shared with the 1.0.0 bridge.
mod decode;
mod events;
mod import;
mod pack;
#[cfg(target_os = "windows")]
mod speech;
mod stretch;
use crate::migration::NativeProfile;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

const PREF: &str = "native-sounds-v1.json";
const MAX: usize = 20 * 1024 * 1024;
pub use events::{EVENTS, Event, Fallback, Group, event};
pub use import::Imported;
pub use pack::{Info as PackInfo, PACK_FILE, template as pack_template};
#[derive(Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    pub sound_pack: String,
    pub sound_volume: f32,
    pub mention_volume: f32,
    pub mention_sound: bool,
    /// Events switched away from their default (for most, off; for the
    /// ones off by default, on).
    pub sounds_off: BTreeSet<String>,
    /// Events with a parent switched by themselves; the rest follow their
    /// parent's switch.
    pub sounds_set: BTreeMap<String, bool>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            sound_pack: "tones".into(),
            sound_volume: 0.6,
            mention_volume: 0.8,
            mention_sound: true,
            sounds_off: Default::default(),
            sounds_set: Default::default(),
        }
    }
}
impl Preferences {
    pub fn enabled(&self, id: &str) -> bool {
        if id == "mention" {
            return self.mention_sound;
        }
        let Some(e) = event(id) else {
            return false;
        };
        if let Some(parent) = e.parent() {
            return self
                .sounds_set
                .get(id)
                .copied()
                .unwrap_or_else(|| self.enabled(parent.id));
        }
        e.on_by_default() != self.sounds_off.contains(id)
    }
    /// Whether an event with a parent was switched by itself rather than
    /// following its parent.
    pub fn follows_parent(&self, id: &str) -> bool {
        event(id).is_some_and(|e| e.parent().is_some()) && !self.sounds_set.contains_key(id)
    }
    /// Every event on or off (1.0.0's `everyEvent`): what differs from
    /// each event's default is listed. The mention sound has its own switch;
    /// events with a parent follow it again.
    pub fn set_all(&mut self, on: bool) {
        self.sounds_off = EVENTS
            .iter()
            .filter(|e| e.id != "mention" && e.parent().is_none() && e.on_by_default() != on)
            .map(|e| e.id.to_owned())
            .collect();
        self.sounds_set.clear();
    }
    pub fn toggle(&mut self, id: &str) {
        let on = self.enabled(id);
        self.set(id, !on);
    }
    pub fn set(&mut self, id: &str, on: bool) {
        let Some(e) = event(id) else {
            return;
        };
        if id == "mention" {
            self.mention_sound = on;
        } else if e.parent().is_some() {
            self.sounds_set.insert(id.into(), on);
        } else if on == e.on_by_default() {
            self.sounds_off.remove(id);
        } else {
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
        let local = import::local(self.folder());
        // A pack's own name, with its id's start only where two share one.
        for (id, name) in &local {
            let shared = list.iter().chain(&local).filter(|(_, n)| n == name).count() > 1;
            let key = id.strip_prefix("local:").unwrap_or(id);
            let name = if shared && !name.starts_with("Imported pack ") {
                format!("{name} ({})", &key[..6.min(key.len())])
            } else {
                name.clone()
            };
            list.push((id.clone(), name));
        }
        list
    }
    /// An added pack's name, version and author as its pack file gave them.
    pub fn sound_pack_info(&self, id: &str) -> Option<PackInfo> {
        import::info(self.folder(), id.strip_prefix("local:")?)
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
    /// Bundled audio for an event whose fallback is [`Fallback::Bundled`].
    bundled: Option<&'static [u8]>,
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
/// What a pack itself says for one event.
enum Own<T> {
    Clip(T),
    /// The pack makes this event silent.
    Silent,
    /// Nothing: the event's fallback decides.
    Unset,
}

/// Where an event's sound comes from, once its fallbacks are followed.
#[derive(Debug, PartialEq)]
enum Resolved<T> {
    Clip(T),
    Tone(&'static Event),
    Bundled,
    Silent,
}

/// Follows an event's fallbacks until the pack (`own`) or a fallback gives
/// a sound or silence.
fn resolve<T>(start: &'static Event, mut own: impl FnMut(&'static Event) -> Own<T>) -> Resolved<T> {
    let mut at = start;
    // Parents have tones, so this ends by the second step.
    for _ in 0..EVENTS.len() {
        match own(at) {
            Own::Clip(found) => return Resolved::Clip(found),
            Own::Silent => return Resolved::Silent,
            Own::Unset => {}
        }
        match at.fallback {
            Fallback::Tone => return Resolved::Tone(at),
            Fallback::Parent(id) => match event(id) {
                Some(parent) => at = parent,
                None => return Resolved::Silent,
            },
            Fallback::Silent => return Resolved::Silent,
            Fallback::Bundled => return Resolved::Bundled,
        }
    }
    Resolved::Silent
}

impl Worker {
    /// The sound for an event: the pack's own, else its fallback's. None
    /// for silence.
    fn samples(
        &mut self,
        profile: &NativeProfile,
        pack: &str,
        event: &'static Event,
        clip: Option<&'static [u8]>,
        bundled: Option<&'static [u8]>,
    ) -> Option<Arc<Vec<f32>>> {
        if let Some(clip) = clip {
            return self.bundled(clip);
        }
        match resolve(event, |at| self.own(profile, pack, at)) {
            Resolved::Clip(samples) => Some(samples),
            Resolved::Tone(at) => self
                .clips
                .get(format!("tones/{}", at.id), || Some(decode::tones(at.hz))),
            Resolved::Bundled => self.bundled(bundled?),
            Resolved::Silent => None,
        }
    }

    fn bundled(&mut self, clip: &'static [u8]) -> Option<Arc<Vec<f32>>> {
        self.clips.get(
            format!("bundled/{:p}/{}", clip.as_ptr(), clip.len()),
            || decode::decode(clip.to_vec()),
        )
    }

    /// What the pack has for this event itself.
    fn own(
        &mut self,
        profile: &NativeProfile,
        pack: &str,
        event: &'static Event,
    ) -> Own<Arc<Vec<f32>>> {
        let key = |kind: &str| format!("{kind}/{pack}/{}", event.id);
        let found = if pack == "spoken" {
            self.clips.get(key("spoken"), || speak(event.phrase))
        } else if let Some(local) = pack.strip_prefix("local:") {
            let cache = &mut self.cache;
            match cache.lookup(&profile.root, local, event.id) {
                import::Lookup::Silent => return Own::Silent,
                import::Lookup::Unset => None,
                import::Lookup::Clip(data) => self
                    .clips
                    .get(format!("{}/{:x}", key("local"), digest(data)), || {
                        decode::decode(B64.decode(data).ok()?)
                    }),
            }
        } else if let Some(data) = profile.clip_data(pack, event.id) {
            self.clips
                .get(format!("{}/{:x}", key("custom"), digest(&data)), || {
                    decode::decode(B64.decode(&data).ok()?)
                })
        } else {
            None
        };
        found.map_or(Own::Unset, Own::Clip)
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
                    self.samples(profile, &pack, event, None, None);
                }
                self.output(&output);
            }
            Message::Play(r) => {
                let Some(samples) = self.samples(profile, &r.pack, r.event, r.clip, r.bundled)
                else {
                    return;
                };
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
                bundled: None,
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
                bundled: None,
                pack: String::new(),
                volume: volume.min(1.),
                output: output.into(),
                at: Instant::now(),
            }));
        }
    }
}

impl Player {
    /// A direct message's sound: the pack's `dm_received` sound when it has
    /// one and the event is on, else `bundled`, as before, at `volume`.
    pub fn play_direct(&self, p: &Preferences, bundled: &'static [u8], volume: f32, output: &str) {
        let Some(event) = event("dm_received") else {
            return;
        };
        let pack = if p.enabled(event.id) && p.sound_pack != "off" {
            p.sound_pack.clone()
        } else {
            String::new()
        };
        if volume > 0.
            && let Some(tx) = &self.0
        {
            let _ = tx.try_send(Message::Play(Request {
                event,
                clip: None,
                bundled: Some(bundled),
                pack,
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

/// How long to wait before an output that stopped by itself is opened again:
/// hardly at first, as after a change of device, and half a second at most
/// while it keeps failing.
fn reopen_after(failures: u32) -> Duration {
    Duration::from_millis((20 << failures.min(5)).min(500))
}

fn run(state: &PlayState, output: &str, mut source: decode::Streaming) {
    use std::sync::atomic::Ordering::Relaxed;
    // Twice the room, for a second ahead at double speed.
    let mut ahead = std::collections::VecDeque::with_capacity(2 * AHEAD + 12_000);
    let mut stretcher = stretch::Stretcher::new();
    let mut ended = false;
    let mut stream: Option<invid_devices::Stream> = None;
    let mut failures = 0;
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
            std::thread::sleep(reopen_after(failures));
            failures += 1;
            due = Instant::now();
            continue;
        }
        if s.stable() {
            failures = 0;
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
    fn a_failing_output_is_not_opened_in_a_tight_loop() {
        let waits = [0, 1, 4, 5, 100, u32::MAX].map(|n| reopen_after(n).as_millis());
        assert_eq!(waits, [20, 40, 320, 500, 500, 500]);
    }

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
        assert_eq!(EVENTS.len(), 43);
    }

    #[test]
    fn preferences_from_before_keep_every_sound_as_it_was() {
        // Saved before the new events: user_left and kicked off.
        let mut p: Preferences =
            serde_json::from_str(r#"{"soundsOff":["user_left","kicked"],"soundPack":"tones"}"#)
                .unwrap();
        // Their more precise events follow them; the rest keep theirs.
        assert!(!p.enabled("member_lost_connection") && !p.enabled("banned"));
        assert!(p.enabled("member_moved_in") && p.enabled("test"));
        // Events with no sound but a pack's start off.
        assert!(!p.enabled("file_done") && !p.enabled("message_sent"));
        assert!(p.enabled("dm_received"));
        // Switching one by itself leaves its parent alone, and stays.
        p.toggle("member_kicked");
        assert!(p.enabled("member_kicked") && !p.enabled("user_left"));
        assert!(!p.follows_parent("member_kicked") && p.follows_parent("member_banned"));
        p.toggle("file_done");
        assert!(p.enabled("file_done"));
        let saved = serde_json::to_string(&p).unwrap();
        let back: Preferences = serde_json::from_str(&saved).unwrap();
        assert!(back.enabled("member_kicked") && back.enabled("file_done"));
        assert!(!back.enabled("member_banned"));
        // All on: everything, and the precise events follow again.
        p.set_all(true);
        assert!(p.follows_parent("member_kicked"));
        assert!(EVENTS.iter().all(|e| p.enabled(e.id)));
        p.set_all(false);
        assert!(
            EVENTS
                .iter()
                .filter(|e| e.id != "mention")
                .all(|e| !p.enabled(e.id))
        );
    }

    #[test]
    fn fallbacks_keep_old_packs_sounding_the_same() {
        let ev = |id| event(id).unwrap();
        // The standard pack: new events with a parent play its tone, the
        // others nothing, direct messages the bundled sound.
        let none = |_: &'static Event| Own::<&str>::Unset;
        assert_eq!(
            resolve(ev("member_lost_connection"), none),
            Resolved::Tone(ev("user_left"))
        );
        assert_eq!(resolve(ev("banned"), none), Resolved::Tone(ev("kicked")));
        assert_eq!(resolve(ev("test"), none), Resolved::Tone(ev("connected")));
        assert_eq!(
            resolve(ev("user_left"), none),
            Resolved::Tone(ev("user_left"))
        );
        assert_eq!(resolve(ev("file_done"), none), Resolved::Silent);
        assert_eq!(resolve(ev("dm_received"), none), Resolved::Bundled);
        // An old pack with a user_left sound: it plays for every departure.
        let old = |e: &'static Event| match e.id {
            "user_left" => Own::Clip("left.wav"),
            _ => Own::Unset,
        };
        for id in [
            "member_kicked",
            "member_disconnected",
            "member_moved_out",
            "user_left",
        ] {
            assert_eq!(resolve(ev(id), old), Resolved::Clip("left.wav"), "{id}");
        }
        assert_eq!(
            resolve(ev("member_moved_in"), old),
            Resolved::Tone(ev("user_joined"))
        );
        // A new pack's own sound wins; its silence is silence, also for
        // the events that fall back to a silenced one.
        let new = |e: &'static Event| match e.id {
            "member_kicked" => Own::Clip("kick.wav"),
            "user_left" => Own::Silent,
            "file_done" => Own::Clip("done.wav"),
            _ => Own::Unset,
        };
        assert_eq!(
            resolve(ev("member_kicked"), new),
            Resolved::Clip("kick.wav")
        );
        assert_eq!(resolve(ev("member_banned"), new), Resolved::Silent);
        assert_eq!(resolve(ev("file_done"), new), Resolved::Clip("done.wav"));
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
