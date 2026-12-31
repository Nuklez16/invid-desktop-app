//! Audio endpoints: WASAPI on Windows (wasapi.rs), PulseAudio on Linux
//! (pulse.rs), which PipeWire also serves. Each stream runs on its own thread.
//! Queues carry 5 ms of interleaved stereo PCM with the current authorisation era.
use crossbeam_queue::ArrayQueue;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub type Block = [f32; 240];
pub struct Endpoint {
    pub id: String,
    pub label: String,
    pub capture: bool,
}
#[cfg(all(windows, feature = "desktop"))]
mod wasapi_audio;
#[cfg(all(windows, feature = "desktop"))]
pub(crate) use wasapi_audio::Apartment;
#[cfg(all(windows, feature = "desktop"))]
pub use wasapi_audio::{AudioPriority, TimerResolution, endpoints};
#[cfg(all(windows, feature = "desktop"))]
use wasapi_audio::run;

#[cfg(all(target_os = "linux", feature = "desktop"))]
mod pulse;
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub use pulse::{AudioPriority, TimerResolution, endpoints};
#[cfg(all(target_os = "linux", feature = "desktop"))]
use pulse::run;

#[cfg(not(feature = "desktop"))]
mod headless;
#[cfg(not(feature = "desktop"))]
pub use headless::{AudioPriority, TimerResolution, endpoints, video};
#[cfg(not(feature = "desktop"))]
use headless::run;

pub(crate) struct Audio {
    pub(crate) stop: AtomicBool,
    pub(crate) era: AtomicU64,
    queue: ArrayQueue<(u64, [f32; 480])>,
    /// The device's buffer and how often it asks, in microseconds; 0 until open.
    pub(crate) buffer: AtomicU32,
    pub(crate) period: AtomicU32,
}

/// What a stream adds to latency, in milliseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Figures {
    pub buffer: f64,
    pub period: f64,
    /// Sound waiting between the engine and the device.
    pub queued: f64,
}
impl Default for Audio {
    fn default() -> Self {
        Self {
            stop: AtomicBool::new(false),
            era: AtomicU64::new(0),
            queue: ArrayQueue::new(8),
            buffer: AtomicU32::new(0),
            period: AtomicU32::new(0),
        }
    }
}
impl Audio {
    pub(crate) fn take(&self) -> Option<(u64, [f32; 480])> {
        while let Some((era, block)) = self.queue.pop() {
            if era & 1 == 1 && era == self.era.load(Ordering::Acquire) {
                return Some((era, block));
            }
        }
        None
    }
    pub(crate) fn enqueue(&self, era: u64, block: [f32; 480]) {
        if era & 1 == 1 && era == self.era.load(Ordering::Acquire) {
            self.queue.force_push((era, block));
        }
    }
}

pub struct Stream {
    started: std::time::Instant,
    audio: Arc<Audio>,
    thread: Option<JoinHandle<()>>,
    capture: bool,
}
impl Stream {
    pub fn start(
        id: String,
        capture: bool,
        failed: impl FnOnce(String) + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start_with_stereo(id, capture, false, failed)
    }
    /// Prefer two capture channels. Mono endpoints provide the same signal on both channels.
    pub fn start_with_stereo(
        id: String,
        capture: bool,
        stereo: bool,
        failed: impl FnOnce(String) + Send + 'static,
    ) -> std::io::Result<Self> {
        // Said at once: a stream that failed on its thread would be retried.
        if !cfg!(feature = "desktop") {
            let why = "this build has no sound devices";
            return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, why));
        }
        let audio = Arc::new(Audio::default());
        let worker = audio.clone();
        let handle = thread::Builder::new()
            .name(
                if capture {
                    "invid-input"
                } else {
                    "invid-output"
                }
                .into(),
            )
            .spawn(move || {
                if let Err(error) = run(&id, capture, stereo, &worker) {
                    worker.stop.store(true, Ordering::Release);
                    worker.era.fetch_and(!1, Ordering::AcqRel);
                    failed(error.to_string());
                }
            })?;
        Ok(Self {
            audio,
            thread: Some(handle),
            started: std::time::Instant::now(),
            capture,
        })
    }
    /// Revocation and reopening each invalidate pending and partial blocks.
    pub fn authorise(&self, allowed: bool) {
        let _ = self
            .audio
            .era
            .try_update(Ordering::AcqRel, Ordering::Acquire, |era| {
                (allowed != (era & 1 == 1)).then(|| era.wrapping_add(1))
            });
    }
    pub fn read(&self) -> Option<(u64, Block)> {
        self.read_stereo().map(|(era, pcm)| {
            (
                era,
                std::array::from_fn(|i| (pcm[2 * i] + pcm[2 * i + 1]) * 0.5),
            )
        })
    }
    pub fn read_stereo(&self) -> Option<(u64, [f32; 480])> {
        if self.capture {
            self.audio.take()
        } else {
            None
        }
    }
    pub fn figures(&self) -> Figures {
        let ms = |value: &AtomicU32| f64::from(value.load(Ordering::Relaxed)) / 1000.;
        Figures {
            buffer: ms(&self.audio.buffer),
            period: ms(&self.audio.period),
            queued: self.audio.queue.len() as f64 * 5.,
        }
    }
    pub fn stable(&self) -> bool {
        self.started.elapsed() > Duration::from_secs(5) && !self.audio.stop.load(Ordering::Acquire)
    }
    pub fn current(&self, era: u64) -> bool {
        era & 1 == 1
            && self.audio.era.load(Ordering::Acquire) == era
            && !self.audio.stop.load(Ordering::Acquire)
    }
    pub fn write(&self, pcm: [f32; 480]) {
        if !self.capture {
            self.audio
                .enqueue(self.audio.era.load(Ordering::Acquire), pcm)
        }
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.authorise(false);
        self.audio.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What the system seals secrets with: DPAPI on Windows, the desktop's
/// keyring on Linux.
#[cfg(windows)]
pub mod protection;
#[cfg(all(target_os = "linux", feature = "desktop"))]
#[path = "protection_linux.rs"]
pub mod protection;
#[cfg(all(target_os = "linux", not(feature = "desktop")))]
pub use headless::protection;
/// That, or a key file: the profile's choice.
pub mod sealing;
#[cfg(all(windows, feature = "desktop"))]
pub mod video;
#[cfg(all(target_os = "linux", feature = "desktop"))]
#[path = "video_linux.rs"]
pub mod video;
/// The share encoder's controls and pacing, shared by both platforms' video.
pub mod encoding;
