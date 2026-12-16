//! PulseAudio endpoints, which PipeWire also serves through pipewire-pulse
//! (Fedora, Ubuntu 22.10 and later, Debian 12 and later). Each stream is a
//! blocking simple-API connection on its own thread: a read returns 5 ms of
//! capture, a write takes 5 ms of stereo playback. A stream on the
//! default device (an empty id) follows the system's default as it changes.
use crate::{Audio, Endpoint, Result};
use libpulse_binding::{
    callbacks::ListResult,
    context::{Context, FlagSet, State},
    def::BufferAttr,
    mainloop::standard::{IterateResult, Mainloop},
    sample::{Format, Spec},
    stream::Direction,
};
use libpulse_simple_binding::Simple;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

const APP: &str = "Invid Desktop";
/// Frames in one block: 5 ms at 48 kHz, as on Windows.
const FRAMES: usize = 240;
/// Playback kept queued in the sound server: four blocks.
const PLAYBACK_BUFFER: u32 = (4 * FRAMES * 8) as u32;

/// Linux timers already wake on time (high-resolution timers), so there is
/// nothing to ask for. Kept so the engine reads the same on both systems.
pub struct TimerResolution;
impl TimerResolution {
    pub fn new() -> Self {
        Self
    }
    pub fn active(&self) -> bool {
        true
    }
}
impl Default for TimerResolution {
    fn default() -> Self {
        Self::new()
    }
}

/// Raises the calling thread's priority while held, through RTKit (the
/// service PipeWire and PulseAudio use), so audio keeps its timing when the
/// machine is busy. Only a higher scheduling priority, never real-time: a
/// real-time thread that overran would have the kernel stop the process.
/// Without RTKit the thread runs as before.
pub struct AudioPriority(Option<(libc::pid_t, i32)>);
impl AudioPriority {
    /// -11 for device threads, which only move samples; -8 for the voice
    /// worker, which also runs codecs and MLS.
    pub fn new(pro: bool) -> Self {
        let thread = unsafe { libc::gettid() };
        // getpriority can return -1 as a real value; errno says which.
        let before = unsafe {
            *libc::__errno_location() = 0;
            libc::getpriority(libc::PRIO_PROCESS, thread as libc::id_t)
        };
        if unsafe { *libc::__errno_location() } != 0 {
            return Self(None);
        }
        let granted = rtkit_high_priority(thread, if pro { -11 } else { -8 }).is_ok();
        Self(granted.then_some((thread, before)))
    }
    pub fn active(&self) -> bool {
        self.0.is_some()
    }
}
impl Drop for AudioPriority {
    fn drop(&mut self) {
        // Lowering one's own priority again needs no permission.
        if let Some((thread, before)) = self.0.take()
            && unsafe { libc::gettid() } == thread
        {
            unsafe { libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, before) };
        }
    }
}

fn rtkit_high_priority(thread: libc::pid_t, nice: i32) -> Result<()> {
    let bus = zbus::blocking::Connection::system()?;
    bus.call_method(
        Some("org.freedesktop.RealtimeKit1"),
        "/org/freedesktop/RealtimeKit1",
        Some("org.freedesktop.RealtimeKit1"),
        "MakeThreadHighPriority",
        &(thread as u64, nice),
    )?;
    Ok(())
}

/// Connects to the sound server and runs `body` once the context is ready.
fn with_context<T>(body: impl FnOnce(&mut Mainloop, &Context) -> Result<T>) -> Result<T> {
    let mut mainloop = Mainloop::new().ok_or("no PulseAudio main loop")?;
    let mut context = Context::new(&mainloop, APP).ok_or("no PulseAudio context")?;
    context.connect(None, FlagSet::NOAUTOSPAWN, None)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let IterateResult::Quit(_) | IterateResult::Err(_) = mainloop.iterate(false) {
            return Err("the sound server's connection failed".into());
        }
        match context.get_state() {
            State::Ready => break,
            State::Failed | State::Terminated => {
                return Err("no sound server: PipeWire (with pipewire-pulse) or PulseAudio must be running".into());
            }
            _ if Instant::now() > deadline => return Err("the sound server did not answer".into()),
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let result = body(&mut mainloop, &context);
    context.disconnect();
    result
}

/// Microphones first, then speakers, as on Windows. Monitors of outputs are
/// left out: they are not microphones.
pub fn endpoints() -> Result<Vec<Endpoint>> {
    with_context(|mainloop, context| {
        let items = Rc::new(RefCell::new(Vec::new()));
        let outputs = Rc::new(RefCell::new(Vec::new()));
        let done = Rc::new(Cell::new(0u8));
        let introspect = context.introspect();
        {
            let (items, done) = (items.clone(), done.clone());
            introspect.get_source_info_list(move |result| match result {
                ListResult::Item(source) => {
                    if source.monitor_of_sink.is_none()
                        && let Some(name) = &source.name
                    {
                        items.borrow_mut().push(Endpoint {
                            id: name.to_string(),
                            label: source.description.as_deref().unwrap_or(name).to_string(),
                            capture: true,
                        });
                    }
                }
                ListResult::End => done.set(done.get() + 1),
                ListResult::Error => done.set(3),
            });
        }
        {
            let (outputs, done) = (outputs.clone(), done.clone());
            introspect.get_sink_info_list(move |result| match result {
                ListResult::Item(sink) => {
                    if let Some(name) = &sink.name {
                        outputs.borrow_mut().push(Endpoint {
                            id: name.to_string(),
                            label: sink.description.as_deref().unwrap_or(name).to_string(),
                            capture: false,
                        });
                    }
                }
                ListResult::End => done.set(done.get() + 1),
                ListResult::Error => done.set(3),
            });
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while done.get() < 2 {
            if let IterateResult::Quit(_) | IterateResult::Err(_) = mainloop.iterate(false) {
                return Err("the sound server's connection failed".into());
            }
            if Instant::now() > deadline {
                return Err("the sound server did not list its devices".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        if done.get() != 2 {
            return Err("the sound server returned an incomplete device list".into());
        }
        let mut items = items.take();
        items.append(&mut outputs.take());
        Ok(items)
    })
}

pub(crate) fn run(id: &str, capture: bool, stereo: bool, audio: &Audio) -> Result<()> {
    let _priority = AudioPriority::new(true);
    // u32::MAX leaves a value to the server. Capture asks for one block at a
    // time; playback keeps four blocks queued and wants one block of room.
    let open = |channels| {
        let spec = Spec {
            format: Format::F32le,
            rate: 48000,
            channels,
        };
        let attr = if capture {
            BufferAttr {
                maxlength: u32::MAX,
                tlength: u32::MAX,
                prebuf: u32::MAX,
                minreq: u32::MAX,
                fragsize: (FRAMES * 4 * usize::from(channels)) as u32,
            }
        } else {
            BufferAttr {
                maxlength: u32::MAX,
                tlength: PLAYBACK_BUFFER,
                prebuf: u32::MAX,
                minreq: (FRAMES * 8) as u32,
                fragsize: u32::MAX,
            }
        };
        Simple::new(
            None,
            APP,
            if capture {
                Direction::Record
            } else {
                Direction::Playback
            },
            (!id.is_empty()).then_some(id),
            if capture { "Voice input" } else { "Voice" },
            &spec,
            None,
            Some(&attr),
        )
    };
    let mut channels = if !capture || stereo { 2 } else { 1 };
    let mut stream = open(channels);
    if stream.is_err() && capture && channels == 2 {
        channels = 1;
        stream = open(channels);
    }
    let stream = stream.map_err(|error| format!("could not open the audio device: {error}"))?;
    // What was asked for; the server may round it to its own period.
    let block = (FRAMES * 1000 / 48) as u32;
    audio.buffer.store(if capture { block } else { 4 * block }, Ordering::Relaxed);
    audio.period.store(block, Ordering::Relaxed);
    if capture {
        record(&stream, audio, usize::from(channels))
    } else {
        play(&stream, audio)
    }
}

fn record(stream: &Simple, audio: &Audio, channels: usize) -> Result<()> {
    let mut bytes = [0u8; FRAMES * 8];
    let bytes = &mut bytes[..FRAMES * 4 * channels];
    let mut block = [0.; 480];
    let mut era = 0;
    while !audio.stop.load(Ordering::Acquire) {
        stream
            .read(bytes)
            .map_err(|error| format!("the microphone stopped: {error}"))?;
        let now = audio.era.load(Ordering::Acquire);
        if era != now {
            era = now;
            // A block can straddle an authorisation change.
            continue;
        }
        if era & 1 == 0 {
            continue;
        }
        for (frame, chunk) in block
            .chunks_exact_mut(2)
            .zip(bytes.chunks_exact(4 * channels))
        {
            frame[0] = f32::from_le_bytes(chunk[..4].try_into()?);
            frame[1] = if channels == 2 {
                f32::from_le_bytes(chunk[4..].try_into()?)
            } else {
                frame[0]
            };
        }
        audio.enqueue(era, block);
    }
    Ok(())
}

fn play(stream: &Simple, audio: &Audio) -> Result<()> {
    let mut bytes = [0u8; FRAMES * 8];
    while !audio.stop.load(Ordering::Acquire) {
        match audio.take() {
            Some((_, block)) => {
                for (chunk, sample) in bytes.chunks_exact_mut(4).zip(block) {
                    chunk.copy_from_slice(&sample.to_le_bytes());
                }
            }
            // Silence keeps the server's buffer, and so the delay, steady.
            None => bytes.fill(0),
        }
        // Blocks while the server's buffer is full: this paces the loop.
        stream.write(&bytes).map_err(|error| format!("the speakers stopped: {error}"))?;
    }
    Ok(())
}
