//! Video attachments played inline (1.0.0's `<video controls
//! preload="metadata">`): H.264 in MP4 or QuickTime, with its AAC sound.
//! Anything else is refused up front with a reason, and the interface shows
//! the file's Save card instead.
//!
//! The bytes are decrypted content: they stay in memory, shared with the
//! caller and never copied whole or written anywhere. Decoding runs on two
//! threads per player (pictures, sound) that hold only a few decoded frames
//! ahead and end when the `Player` is dropped.
//!
//! Sound is the clock when there is sound to play; otherwise a monotonic
//! clock is. Frames whose time has passed are dropped rather than shown
//! late, so pictures never drift from the sound.
mod audio;
#[cfg_attr(not(feature = "desktop"), path = "video/headless.rs")]
mod decoder;
mod h264;
mod mp4;
mod picture;
#[cfg(all(test, feature = "desktop"))]
mod tests;

pub use mp4::Refusal;
pub use picture::Frame;
use std::{
    collections::{BinaryHeap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Every bound the player puts on a file.
pub mod limits {
    /// Widest and tallest picture decoded; larger (4K) shows the Save card.
    pub const MAX_WIDTH: u32 = 1920;
    pub const MAX_HEIGHT: u32 = 1920;
    /// Most pixels in a picture: 1920 × 1088.
    pub const MAX_PIXELS: u32 = 1920 * 1088;
    /// Longest video, in seconds: three hours.
    pub const MAX_DURATION: f64 = 3. * 3600.;
    /// Most samples in one track (three hours of 48 kHz AAC is 506,250).
    pub const MAX_SAMPLES: usize = 600_000;
    /// Largest coded picture.
    pub const MAX_VIDEO_SAMPLE: usize = 4 * 1024 * 1024;
    /// Largest coded sound frame (AAC's own limit is 768 bytes a channel).
    pub const MAX_AUDIO_SAMPLE: usize = 16 * 1024;
    /// Decoded frames held ahead of the one shown.
    pub const QUEUE: usize = 3;
    /// Pictures a decoder may hold for reordering before the player gives
    /// up waiting for them (H.264 allows 16).
    pub const REORDER: usize = 32;
    /// Undecodable pictures in a row before the rest of the video is
    /// skipped.
    pub const BAD_RUN: usize = 60;
    /// Pictures decoded looking for the first one before giving up.
    pub const POSTER_SEARCH: usize = 300;
}
use limits::*;

/// The decrypted bytes of a file, shared and never copied whole.
pub type Bytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// What a playable file is.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    /// The picture as shown: upright, in pixels.
    pub width: u32,
    pub height: u32,
    /// Shown width over height, with the pixel aspect.
    pub aspect: f32,
    /// Seconds.
    pub duration: f64,
    pub sound: Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    None,
    /// AAC the player plays.
    Plays,
    /// Sound in a format the player does not decode: the picture plays
    /// silent.
    Silent,
}

/// Whether a file plays, without decoding anything: its container, codec,
/// size and length.
pub fn inspect(data: &[u8]) -> Result<Info, Refusal> {
    Ok(Parsed::read(data)?.info)
}

/// A file's tracks, read and checked.
struct Parsed {
    movie: mp4::Movie,
    config: h264::Config,
    info: Info,
    fps: u32,
}

impl Parsed {
    fn read(data: &[u8]) -> Result<Self, Refusal> {
        let movie = mp4::read(data)?;
        let video = movie.video.as_ref().ok_or(Refusal::NoVideo)?;
        let mp4::Entry::Avc { config } = &video.entry else {
            return Err(Refusal::Codec);
        };
        let config = h264::Config::read(config)?;
        let sps = config.info;
        let aspect_px = video.pixel_aspect.or(sps.aspect).unwrap_or((1, 1));
        let mut aspect =
            sps.width as f32 * aspect_px.0 as f32 / (sps.height as f32 * aspect_px.1 as f32);
        let (mut width, mut height) = (sps.width, sps.height);
        if video.rotation % 180 == 90 {
            (width, height) = (height, width);
            aspect = 1. / aspect;
        }
        if !aspect.is_finite() || !(0.05..=20.).contains(&aspect) {
            aspect = width as f32 / height as f32;
        }
        let sound = match &movie.audio {
            None => Sound::None,
            Some(track) => match audio::Sound::new(track) {
                Some(_) => Sound::Plays,
                None => Sound::Silent,
            },
        };
        let duration = movie.duration();
        let seconds = video.duration().max(1. / 60.);
        let fps = (video.samples.len() as f64 / seconds)
            .round()
            .clamp(1., 60.) as u32;
        let info = Info {
            width,
            height,
            aspect,
            duration,
            sound,
        };
        Ok(Self {
            movie,
            config,
            info,
            fps,
        })
    }

    fn video(&self) -> &mp4::Track {
        // Checked in `read`.
        self.movie.video.as_ref().expect("video track")
    }
}

/// How a player is set up.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The output device's id, as attachment sounds use it ("" for the
    /// system's default).
    pub output: String,
    /// The profile folder, beside which the H.264 codec is kept on Linux
    /// (`NativeProfile::folder`); None for the app's data folder.
    pub codec_home: Option<PathBuf>,
    pub volume: f32,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Getting the codec or decoding the first picture.
    Loading,
    /// The first picture is decoded; the video plays.
    Ready,
    /// The video cannot be played here: show the Save card.
    Failed(Refusal),
}

/// What the interface needs to know after each frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Frames handed to the interface.
    pub shown: u64,
    /// Frames dropped because their time had passed.
    pub dropped: u64,
    /// The largest lateness of a shown frame, in seconds.
    pub worst_late: f64,
}

/// A video attachment playing. Dropping it stops both threads.
pub struct Player {
    shared: Arc<Shared>,
}

struct Shared {
    stop: AtomicBool,
    status: Mutex<Status>,
    info: Mutex<Option<Info>>,
    poster: Mutex<Option<Frame>>,
    control: Mutex<Control>,
    /// Wakes the picture thread: a seek, play, stop, or room in the queue.
    wake: Condvar,
    frames: Mutex<VecDeque<Frame>>,
    clock: Mutex<Clock>,
    /// Device pixels the player is drawn at, `width << 32 | height`.
    target: AtomicU64,
    volume: AtomicU32,
    muted: AtomicBool,
    stats: Mutex<Stats>,
}

#[derive(Default)]
struct Control {
    playing: bool,
    ended: bool,
    /// A seek for the picture thread, and one for the sound thread.
    seek: Option<f64>,
    sound_seek: Option<f64>,
    /// Bumped on every seek, so frames from before it are not shown.
    generation: u64,
    /// The picture thread has decoded every frame.
    video_done: bool,
}

/// The playing position.
struct Clock {
    /// Seconds at `since`.
    at: f64,
    since: Instant,
    running: bool,
    /// The sound thread moves the clock; it only runs between its updates.
    sound: bool,
}

/// Seconds of output latency (the sound server keeps about 20 ms, the
/// device queue a block or two more).
const LATENCY: f64 = 0.03;
/// How far past the sound thread's last update the clock may run.
const SOUND_SLACK: f64 = 0.012;

impl Clock {
    fn now(&self) -> f64 {
        if !self.running {
            return self.at;
        }
        let run = self.since.elapsed().as_secs_f64();
        self.at
            + if self.sound {
                run.min(SOUND_SLACK)
            } else {
                run
            }
    }
    fn set(&mut self, at: f64) {
        self.at = at;
        self.since = Instant::now();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Player {
    /// Starts reading and decoding `bytes` (paused, at the start). The first
    /// picture becomes the poster; `status` turns Ready or Failed.
    pub fn open(bytes: Bytes, options: Options) -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            status: Mutex::new(Status::Loading),
            info: Mutex::new(None),
            poster: Mutex::new(None),
            control: Mutex::new(Control::default()),
            wake: Condvar::new(),
            frames: Mutex::new(VecDeque::new()),
            clock: Mutex::new(Clock {
                at: 0.,
                since: Instant::now(),
                running: false,
                sound: false,
            }),
            target: AtomicU64::new(0),
            volume: AtomicU32::new(options.volume.clamp(0., 1.).to_bits()),
            muted: AtomicBool::new(options.muted),
            stats: Mutex::new(Stats::default()),
        });
        let worker = shared.clone();
        let spawned = std::thread::Builder::new()
            .name("invid-video".into())
            .spawn(move || {
                if let Err(refusal) = pictures(&worker, bytes, options) {
                    *lock(&worker.status) = Status::Failed(refusal);
                }
                worker.stop.store(true, Relaxed);
            });
        if spawned.is_err() {
            *lock(&shared.status) = Status::Failed(Refusal::Decoder);
        }
        Self { shared }
    }

    pub fn status(&self) -> Status {
        *lock(&self.shared.status)
    }
    pub fn info(&self) -> Option<Info> {
        lock(&self.shared.info).clone()
    }
    /// The first picture, once (the interface keeps it).
    pub fn take_poster(&self) -> Option<Frame> {
        lock(&self.shared.poster).take()
    }
    pub fn playing(&self) -> bool {
        lock(&self.shared.control).playing
    }
    pub fn ended(&self) -> bool {
        lock(&self.shared.control).ended
    }
    /// Seconds played.
    pub fn position(&self) -> f64 {
        let duration = self.info().map_or(0., |i| i.duration);
        lock(&self.shared.clock).now().clamp(0., duration)
    }
    pub fn stats(&self) -> Stats {
        *lock(&self.shared.stats)
    }

    /// Plays; after the end, plays again from the start.
    pub fn play(&self) {
        if self.status() != Status::Ready {
            return;
        }
        let mut c = lock(&self.shared.control);
        if c.ended {
            c.ended = false;
            drop(c);
            self.seek(0.);
            c = lock(&self.shared.control);
        }
        c.playing = true;
        let sound = self.has_sound();
        let mut clock = lock(&self.shared.clock);
        let at = clock.now();
        clock.set(at);
        clock.running = true;
        clock.sound = sound;
        // With sound, the clock waits for the first block to go out.
        if sound {
            clock.running = false;
        }
        drop(clock);
        drop(c);
        self.shared.wake.notify_all();
    }

    pub fn pause(&self) {
        let mut c = lock(&self.shared.control);
        c.playing = false;
        let mut clock = lock(&self.shared.clock);
        let at = clock.now();
        clock.set(at);
        clock.running = false;
        drop(clock);
        drop(c);
        self.shared.wake.notify_all();
    }

    /// Moves to `seconds`: decoding starts again at the keyframe before it
    /// and runs forward to the frame showing then.
    pub fn seek(&self, seconds: f64) {
        let duration = self.info().map_or(0., |i| i.duration);
        let at = if seconds.is_finite() {
            seconds.clamp(0., duration)
        } else {
            0.
        };
        let mut c = lock(&self.shared.control);
        c.seek = Some(at);
        c.sound_seek = Some(at);
        c.generation += 1;
        c.ended = false;
        c.video_done = false;
        lock(&self.shared.frames).clear();
        let mut clock = lock(&self.shared.clock);
        clock.set(at);
        if clock.sound {
            // The sound thread starts the clock again from there.
            clock.running = false;
        }
        drop(clock);
        drop(c);
        self.shared.wake.notify_all();
    }

    pub fn set_volume(&self, volume: f32) {
        self.shared
            .volume
            .store(volume.clamp(0., 1.).to_bits(), Relaxed);
    }
    pub fn set_muted(&self, muted: bool) {
        self.shared.muted.store(muted, Relaxed);
    }

    /// The size the player is drawn at, in device pixels: frames are
    /// shrunk by a whole factor down to it.
    pub fn set_target(&self, width: u32, height: u32) {
        self.shared
            .target
            .store(u64::from(width) << 32 | u64::from(height), Relaxed);
    }

    /// The frame to show now, if a new one is due; frames whose time has
    /// passed are dropped. Also notices the end.
    pub fn take_frame(&self) -> Option<Frame> {
        let now = lock(&self.shared.clock).now();
        let mut frames = lock(&self.shared.frames);
        let mut chosen: Option<Frame> = None;
        let mut dropped = 0;
        while frames.front().is_some_and(|f| f.time <= now + 0.004) {
            if chosen.is_some() {
                dropped += 1;
            }
            chosen = frames.pop_front();
        }
        let empty = frames.is_empty();
        drop(frames);
        if chosen.is_some() || dropped > 0 {
            let mut stats = lock(&self.shared.stats);
            stats.dropped += dropped;
            if let Some(f) = &chosen {
                stats.shown += 1;
                stats.worst_late = stats.worst_late.max(now - f.time);
            }
            drop(stats);
            self.shared.wake.notify_all();
        }
        // The end: every frame shown and the clock at the duration.
        let duration = self.info().map_or(0., |i| i.duration);
        let mut c = lock(&self.shared.control);
        if c.playing && c.video_done && empty && now >= duration - 0.001 {
            c.playing = false;
            c.ended = true;
            let mut clock = lock(&self.shared.clock);
            clock.set(duration);
            clock.running = false;
        }
        chosen
    }

    fn has_sound(&self) -> bool {
        self.info().is_some_and(|i| i.sound == Sound::Plays)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        // Take the lock so a thread between its check and its wait sees it.
        drop(lock(&self.shared.control));
        self.shared.wake.notify_all();
    }
}

/// The codec library to decode with (Linux): the kept copy when it checks
/// out, else Cisco's download.
fn library(options: &Options) -> Result<Option<PathBuf>, Refusal> {
    #[cfg(target_os = "linux")]
    {
        let folder =
            crate::video_codec::folder(options.codec_home.as_deref()).ok_or(Refusal::Decoder)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Refusal::Decoder)?;
        runtime
            .block_on(crate::video_codec::prepare(Some(folder.clone())))
            .map_err(|_| Refusal::Decoder)?;
        Ok(Some(crate::video_codec::library(&folder)))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = options;
        Ok(None)
    }
}

/// The picture thread: reads the file, decodes the poster, then keeps a few
/// frames decoded ahead of the clock, following seeks.
fn pictures(shared: &Arc<Shared>, bytes: Bytes, options: Options) -> Result<(), Refusal> {
    let data: &[u8] = (*bytes).as_ref();
    let parsed = Parsed::read(data)?;
    let library = library(&options)?;
    if shared.stop.load(Relaxed) {
        return Ok(());
    }
    let mut stream = Stream::new(&parsed, data, library)?;
    // The poster: the picture showing at the start.
    stream.start(0.)?;
    let mut found = None;
    for _ in 0..POSTER_SEARCH {
        if shared.stop.load(Relaxed) {
            return Ok(());
        }
        let mut out = Vec::new();
        if !stream.step(shared, &mut out) && out.is_empty() {
            break;
        }
        if let Some(first) = out.into_iter().next() {
            found = Some(first);
            break;
        }
    }
    let poster = found.ok_or(Refusal::Decoder)?;
    *lock(&shared.info) = Some(parsed.info.clone());
    *lock(&shared.poster) = Some(poster.clone());
    lock(&shared.frames).push_back(poster);
    *lock(&shared.status) = Status::Ready;

    if parsed.info.sound == Sound::Plays {
        let worker = shared.clone();
        let sound_bytes = bytes.clone();
        let output = options.output.clone();
        let _ = std::thread::Builder::new()
            .name("invid-video-sound".into())
            .spawn(move || sound(&worker, sound_bytes, &output));
    }

    let mut generation = 0;
    loop {
        let mut c = lock(&shared.control);
        if shared.stop.load(Relaxed) {
            return Ok(());
        }
        if let Some(at) = c.seek.take() {
            generation = c.generation;
            drop(c);
            stream.start(at)?;
            continue;
        }
        let full = lock(&shared.frames).len() >= QUEUE;
        if full || c.video_done {
            let _ = shared.wake.wait_timeout(c, Duration::from_millis(50));
            continue;
        }
        drop(c);
        let mut out = Vec::new();
        let more = stream.step(shared, &mut out);
        let mut c = lock(&shared.control);
        // A seek came in meanwhile: these frames are from before it.
        if c.generation != generation {
            continue;
        }
        lock(&shared.frames).extend(out);
        if !more {
            c.video_done = true;
        }
    }
}

/// Decoding position in the video track.
struct Stream<'a> {
    parsed: &'a Parsed,
    data: &'a [u8],
    library: Option<PathBuf>,
    decoder: Option<decoder::Decoder>,
    converter: picture::Converter,
    unit: Vec<u8>,
    /// The next sample to decode.
    next: usize,
    /// Presentation times of samples given to the decoder whose pictures
    /// have not come out yet (smallest first).
    pending: BinaryHeap<std::cmp::Reverse<i64>>,
    /// Pictures before this presentation time are decoded but not shown.
    show_from: i64,
    /// Undecodable samples in a row.
    bad: usize,
}

impl<'a> Stream<'a> {
    fn new(parsed: &'a Parsed, data: &'a [u8], library: Option<PathBuf>) -> Result<Self, Refusal> {
        let mut stream = Self {
            parsed,
            data,
            library,
            decoder: None,
            converter: Default::default(),
            unit: Vec::new(),
            next: 0,
            pending: BinaryHeap::new(),
            show_from: 0,
            bad: 0,
        };
        // Fail now, not at the first picture, when there is no decoder.
        stream.reset()?;
        Ok(stream)
    }

    fn reset(&mut self) -> Result<(), Refusal> {
        let sps = &self.parsed.config.info;
        // Media Foundation flushes and keeps its decoder; OpenH264 starts a
        // new one.
        if !self.decoder.as_mut().is_some_and(|d| d.restart()) {
            self.decoder = None;
            self.decoder = Some(decoder::Decoder::new(
                self.library.as_deref(),
                sps.width,
                sps.height,
                self.parsed.fps,
            )?);
        }
        self.pending.clear();
        Ok(())
    }

    /// Starts decoding at the keyframe before `seconds`, showing from the
    /// frame that is on screen at `seconds`.
    fn start(&mut self, seconds: f64) -> Result<(), Refusal> {
        let track = self.parsed.video();
        let target = track.media_time(seconds);
        // The frame on screen then: the latest at or before it, else the
        // first.
        self.show_from = track
            .samples
            .iter()
            .map(|s| s.pts)
            .filter(|&p| p <= target)
            .max()
            .or_else(|| track.samples.iter().map(|s| s.pts).min())
            .unwrap_or(0);
        // Decoding starts at the last keyframe whose decode position comes
        // before every sample presented from there on.
        let first_needed = track
            .samples
            .iter()
            .position(|s| s.pts >= self.show_from)
            .unwrap_or(0);
        self.next = track.samples[..=first_needed]
            .iter()
            .rposition(|s| s.sync)
            .unwrap_or(0);
        self.bad = 0;
        self.reset()
    }

    /// Decodes the next sample; shown frames go to `out`. False once there
    /// is nothing more to decode.
    fn step(&mut self, shared: &Shared, out: &mut Vec<Frame>) -> bool {
        let track = self.parsed.video();
        let Some(sample) = track.samples.get(self.next).copied() else {
            self.finish(shared, out);
            return false;
        };
        self.next += 1;
        let duration = self.parsed.info.duration;
        let bytes = usize::try_from(sample.offset)
            .ok()
            .and_then(|at| self.data.get(at..at.checked_add(sample.size as usize)?));
        let ok = bytes.is_some_and(|b| {
            self.parsed
                .config
                .annex_b(b, sample.sync, &mut self.unit)
                .is_ok()
        });
        let decoded = ok && {
            let Some(decoder) = self.decoder.as_mut() else {
                return false;
            };
            let mut pictures = Vec::new();
            let target = shared.target.load(Relaxed);
            let target = ((target >> 32) as u32, target as u32);
            let rotation = track.rotation;
            let colour = self.parsed.config.info.colour();
            let pending = &mut self.pending;
            pending.push(std::cmp::Reverse(sample.pts));
            let show_from = self.show_from;
            let converter = &mut self.converter;
            let result = decoder.push(&self.unit, &mut |p| {
                let Some(std::cmp::Reverse(pts)) = pending.pop() else {
                    return;
                };
                if pts < show_from {
                    return;
                }
                let shape = picture::Shape {
                    colour,
                    rotation,
                    shrink: picture::shrink_for(p.width as u32, p.height as u32, rotation, target),
                };
                if let Some(f) = converter.convert(p, shape, track.seconds(pts)) {
                    pictures.push(f);
                }
            });
            if result.is_ok() {
                out.extend(pictures.into_iter().filter(|f| f.time <= duration + 0.001));
            }
            result.is_ok()
        };
        if decoded {
            self.bad = 0;
            // A decoder that keeps everything is not giving pictures back.
            while self.pending.len() > REORDER {
                self.pending.pop();
            }
            return true;
        }
        // Damaged: start again at the next keyframe, as players do.
        self.bad += 1;
        if self.bad > BAD_RUN {
            self.finish(shared, out);
            return false;
        }
        match track.samples[self.next..].iter().position(|s| s.sync) {
            Some(skip) => {
                self.next += skip;
                self.reset().is_ok()
            }
            None => {
                self.next = track.samples.len();
                false
            }
        }
    }

    /// The pictures still held at the end.
    fn finish(&mut self, shared: &Shared, out: &mut Vec<Frame>) {
        let Some(decoder) = self.decoder.as_mut() else {
            return;
        };
        let track = self.parsed.video();
        let target = shared.target.load(Relaxed);
        let target = ((target >> 32) as u32, target as u32);
        let colour = self.parsed.config.info.colour();
        let duration = self.parsed.info.duration;
        let (pending, converter, show_from) =
            (&mut self.pending, &mut self.converter, self.show_from);
        decoder.flush(&mut |p| {
            let Some(std::cmp::Reverse(pts)) = pending.pop() else {
                return;
            };
            let time = track.seconds(pts);
            if pts < show_from || time > duration + 0.001 {
                return;
            }
            let shape = picture::Shape {
                colour,
                rotation: track.rotation,
                shrink: picture::shrink_for(
                    p.width as u32,
                    p.height as u32,
                    track.rotation,
                    target,
                ),
            };
            out.extend(converter.convert(p, shape, time));
        });
        pending.clear();
        self.decoder = None;
    }
}

/// Decoded sound held ahead of the output: 0.2 s.
const SOUND_AHEAD: usize = 48_000 * 2 / 5;

/// The sound thread: decodes ahead a little and writes 5 ms blocks to the
/// output on time, moving the clock as each goes out.
fn sound(shared: &Shared, bytes: Bytes, output: &str) {
    let data: &[u8] = (*bytes).as_ref();
    let Ok(movie) = mp4::read(data) else { return };
    let Some(track) = movie.audio.as_ref() else {
        return;
    };
    let Some(mut decoder) = audio::Sound::new(track) else {
        return;
    };
    let failed = Arc::new(AtomicBool::new(false));
    let mut out = Output::new(output, failed.clone());
    let mut ahead = VecDeque::with_capacity(SOUND_AHEAD + 12_000);
    let mut ended = false;
    // Silence to play before the sound starts (an empty edit).
    let mut wait = (track.delay * 48_000.).round() as u64;
    // Seconds of the movie at the next block written.
    let mut position = 0.;
    let mut due = Instant::now();
    decoder.seek(track, 0.);
    while !shared.stop.load(Relaxed) {
        let (playing, seek) = {
            let mut c = lock(&shared.control);
            (c.playing, c.sound_seek.take())
        };
        if let Some(at) = seek {
            decoder.seek(track, at);
            ahead.clear();
            ended = false;
            position = at;
            wait = ((track.delay - at).max(0.) * 48_000.).round() as u64;
        }
        if !playing || failed.load(Relaxed) {
            if failed.load(Relaxed) {
                // No output: the clock runs on its own from here.
                let mut clock = lock(&shared.clock);
                if clock.sound {
                    let at = clock.now();
                    clock.set(at);
                    clock.sound = false;
                    clock.running = playing;
                }
            }
            out.close();
            std::thread::sleep(Duration::from_millis(20));
            due = Instant::now();
            continue;
        }
        while !ended && ahead.len() < SOUND_AHEAD {
            if !decoder.next(track, data, &mut ahead) {
                ended = true;
            }
        }
        let mut block = [0f32; 480];
        let silent = wait.min(240) as usize;
        wait -= silent as u64;
        let take = ahead.len().min(480 - silent * 2);
        for (v, x) in block[silent * 2..].iter_mut().zip(ahead.drain(..take)) {
            *v = x;
        }
        let level = if shared.muted.load(Relaxed) {
            0.
        } else {
            f32::from_bits(shared.volume.load(Relaxed))
        };
        for v in &mut block {
            *v *= level;
        }
        if !out.write(block) {
            continue;
        }
        position += 240. / 48_000.;
        {
            let c = lock(&shared.control);
            // A seek or pause since this block was made: its time is stale.
            if c.sound_seek.is_none() && c.playing {
                let mut clock = lock(&shared.clock);
                if clock.sound {
                    clock.set((position - LATENCY).max(0.));
                    clock.running = true;
                }
            }
        }
        due += Duration::from_millis(5);
        let now = Instant::now();
        if due + Duration::from_millis(50) < now {
            // Fell far behind (the machine was busy): carry on from now.
            due = now;
        }
        std::thread::sleep(due.saturating_duration_since(now));
    }
}

/// The output device, opened while playing.
struct Output {
    id: String,
    failed: Arc<AtomicBool>,
    stream: Option<invid_devices::Stream>,
    #[cfg(test)]
    #[cfg_attr(not(feature = "desktop"), allow(dead_code))]
    written: u64,
}

impl Output {
    fn new(id: &str, failed: Arc<AtomicBool>) -> Self {
        Self {
            id: id.into(),
            failed,
            stream: None,
            #[cfg(test)]
            written: 0,
        }
    }
    fn close(&mut self) {
        self.stream = None;
    }
    /// Writes a block; false when the output is not there.
    fn write(&mut self, block: [f32; 480]) -> bool {
        // Tests play to nowhere, paced the same way.
        #[cfg(all(test, feature = "desktop"))]
        if self.id == tests::NULL_OUTPUT {
            self.written += 1;
            return true;
        }
        if self.stream.is_none() {
            let failed = self.failed.clone();
            match invid_devices::Stream::start(self.id.clone(), false, move |_| {
                failed.store(true, Relaxed)
            }) {
                Ok(s) => {
                    s.authorise(true);
                    self.stream = Some(s);
                }
                Err(_) => {
                    self.failed.store(true, Relaxed);
                    return false;
                }
            }
        }
        let Some(s) = self.stream.as_ref() else {
            return false;
        };
        if !s.current(1) {
            self.stream = None;
            self.failed.store(true, Relaxed);
            return false;
        }
        s.write(block);
        true
    }
}
