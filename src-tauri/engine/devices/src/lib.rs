//! WASAPI endpoints. Open and operate COM objects only on their own thread.
//! Queues carry 5 ms of mono capture or interleaved stereo PCM at a time with the current authorisation era.
use crossbeam_queue::ArrayQueue;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WasapiError, WaveFormat};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
pub type Block = [f32; 240];
pub struct Endpoint {
    pub id: String,
    pub label: String,
    pub capture: bool,
}
/// Wakes this process's timers every millisecond while held, instead of on
/// Windows' 15.6 ms clock, so a 5 ms audio tick comes on time. Since Windows
/// 10 2004 this applies to this process only; it ends when dropped.
pub struct TimerResolution(bool);
impl TimerResolution {
    pub fn new() -> Self {
        // TIMERR_NOERROR is 0.
        Self(unsafe { windows::Win32::Media::timeBeginPeriod(1) } == 0)
    }
    pub fn active(&self) -> bool {
        self.0
    }
}
impl Default for TimerResolution {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for TimerResolution {
    fn drop(&mut self) {
        if self.0 {
            unsafe { windows::Win32::Media::timeEndPeriod(1) };
        }
    }
}

/// Registers the calling thread with the Multimedia Class Scheduler
/// Service while held, so audio keeps its timing when the machine is busy
/// (a game running, say). MMCSS still leaves other work a share of the CPU.
/// Without the service (it can be disabled) the thread runs as before.
pub struct AudioPriority(Option<windows::Win32::Foundation::HANDLE>);
impl AudioPriority {
    /// "Pro Audio" for device threads, which only move samples; "Audio" for
    /// the voice worker, which also runs codecs and MLS.
    pub fn new(pro: bool) -> Self {
        let mut index = 0u32;
        let task = if pro { windows::core::w!("Pro Audio") } else { windows::core::w!("Audio") };
        Self(unsafe { windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW(task, &mut index) }.ok())
    }
    pub fn active(&self) -> bool {
        self.0.is_some()
    }
}
impl Drop for AudioPriority {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            let _ = unsafe { windows::Win32::System::Threading::AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

struct Apartment;
impl Apartment {
    fn open() -> Result<Self> {
        wasapi::initialize_mta().ok()?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: created and dropped in a single worker's stack frame, after
        // every COM interface owned by the worker has been released.
        unsafe { wasapi::deinitialize() }
    }
}
pub fn endpoints() -> Result<Vec<Endpoint>> {
    let _com = Apartment::open()?;
    let api = DeviceEnumerator::new()?;
    let mut items = Vec::new();
    for direction in [Direction::Capture, Direction::Render] {
        let devices = api.get_device_collection(direction)?;
        for i in 0..devices.get_nbr_devices()? {
            let device = devices.get_device_at_index(i)?;
            items.push(Endpoint {
                id: device.get_id()?,
                label: device.get_friendlyname()?,
                capture: direction == Direction::Capture,
            });
        }
    }
    Ok(items)
}

struct Audio {
    stop: AtomicBool,
    era: AtomicU64,
    queue: ArrayQueue<(u64, [f32; 480])>,
}
impl Default for Audio {
    fn default() -> Self {
        Self {
            stop: AtomicBool::new(false),
            era: AtomicU64::new(0),
            queue: ArrayQueue::new(8),
        }
    }
}
impl Audio {
    fn take(&self) -> Option<(u64, [f32; 480])> {
        while let Some((era, block)) = self.queue.pop() {
            if era & 1 == 1 && era == self.era.load(Ordering::Acquire) {
                return Some((era, block));
            }
        }
        None
    }
    fn enqueue(&self, era: u64, block: [f32; 480]) {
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
                if let Err(error) = run(&id, capture, &worker) {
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
        if self.capture {
            self.audio
                .take()
                .map(|(era, pcm)| (era, pcm[..240].try_into().unwrap()))
        } else {
            None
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

fn run(id: &str, capture: bool, audio: &Audio) -> Result<()> {
    let _priority = AudioPriority::new(true);
    let _com = Apartment::open()?;
    let api = DeviceEnumerator::new()?;
    let direction = if capture {
        Direction::Capture
    } else {
        Direction::Render
    };
    let device = if id.is_empty() {
        api.get_default_device(direction)?
    } else {
        api.get_device(id)?
    };
    if device.get_direction() != direction {
        return Err("wrong device direction".into());
    }
    let selected = device.get_id()?;
    let mut client = device.get_iaudioclient()?;
    let format = WaveFormat::new(
        32,
        32,
        SampleType::Float,
        48000,
        if capture { 1 } else { 2 },
        None,
    );
    client.initialize_client(
        &format,
        direction,
        StreamMode::EventsShared {
            autoconvert: true,
            buffer_duration_hns: 0,
        },
        None,
    )?;
    let event = client.set_get_eventhandle()?;
    let mut bytes = vec![0; client.get_buffer_size()? as usize * 8];
    let input = if capture {
        Some(client.get_audiocaptureclient()?)
    } else {
        None
    };
    let output = if capture {
        None
    } else {
        Some(client.get_audiorenderclient()?)
    };
    let mut era = 0;
    let mut block = [0.; 480];
    let mut index = 0;
    let mut checked = std::time::Instant::now();
    client.start_stream()?;
    while !audio.stop.load(Ordering::Acquire) {
        match event.wait_for_event(50) {
            Ok(()) | Err(WasapiError::EventTimeout) => {}
            Err(err) => return Err(err.into()),
        }
        if id.is_empty() && checked.elapsed() > Duration::from_secs(1) {
            checked = std::time::Instant::now();
            if api.get_default_device(direction)?.get_id()? != selected {
                return Err("default audio device changed".into());
            }
        }
        if let Some(input) = &input {
            while input.get_next_packet_size()?.unwrap_or(0) > 0 {
                let (frames, info) = input.read_from_device(&mut bytes)?;
                let now = audio.era.load(Ordering::Acquire);
                if era != now || info.flags.data_discontinuity {
                    era = now;
                    index = 0;
                    // A device packet can straddle an authorisation change.
                    continue;
                }
                if era & 1 == 0 {
                    continue;
                }
                for chunk in bytes[..frames as usize * 4].chunks_exact(4) {
                    block[index] = if info.flags.silent {
                        0.
                    } else {
                        f32::from_le_bytes(chunk.try_into()?)
                    };
                    index += 1;
                    if index == 240 {
                        audio.enqueue(era, block);
                        index = 0;
                    }
                }
            }
        }
        if let Some(output) = &output {
            let size = client.get_available_space_in_frames()? as usize * 8;
            if size == 0 {
                continue;
            }
            for chunk in bytes[..size].chunks_exact_mut(8) {
                if era != audio.era.load(Ordering::Acquire) {
                    index = 0;
                }
                if index == 0 {
                    if let Some((next, samples)) = audio.take() {
                        era = next;
                        block = samples;
                    } else {
                        chunk.fill(0);
                        continue;
                    }
                }
                chunk[..4].copy_from_slice(&block[index].to_le_bytes());
                chunk[4..].copy_from_slice(&block[index + 1].to_le_bytes());
                index = (index + 2) % block.len();
            }
            output.write_to_device(&bytes[..size], None)?;
        }
    }
    client.stop_stream()?;
    Ok(())
}
pub mod protection;
pub mod video;
