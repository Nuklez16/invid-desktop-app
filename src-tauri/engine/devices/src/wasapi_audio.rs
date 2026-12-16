//! WASAPI endpoints. Open and operate COM objects only on their own thread.
use crate::{Audio, Endpoint, Result};
use std::{sync::atomic::Ordering, time::Duration};
use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WasapiError, WaveFormat};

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

pub(crate) struct Apartment;
impl Apartment {
    pub(crate) fn open() -> Result<Self> {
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

pub(crate) fn run(id: &str, capture: bool, stereo: bool, audio: &Audio) -> Result<()> {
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
    let initialise = |mut client: wasapi::AudioClient, channels| {
        let format = WaveFormat::new(32, 32, SampleType::Float, 48000, channels, None);
        client.initialize_client(
            &format,
            direction,
            StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: 0,
            },
            None,
        )?;
        Ok::<_, WasapiError>(client)
    };
    let client = device.get_iaudioclient()?;
    let mut channels = if !capture
        || (stereo
            && client
                .get_mixformat()
                .is_ok_and(|format| format.get_nchannels() > 1))
    {
        2
    } else {
        1
    };
    let client = match initialise(client, channels) {
        Err(_) if capture && channels == 2 => {
            channels = 1;
            initialise(device.get_iaudioclient()?, channels)?
        }
        result => result?,
    };
    let sample_bytes = channels * 4;
    let event = client.set_get_eventhandle()?;
    let frames = client.get_buffer_size()?;
    audio.buffer.store((u64::from(frames) * 1000 / 48) as u32, Ordering::Relaxed);
    if let Ok((period, _)) = client.get_device_period() {
        // In units of 100 ns.
        audio.period.store((period / 10) as u32, Ordering::Relaxed);
    }
    let mut bytes = vec![0; frames as usize * 8];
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
                for chunk in bytes[..frames as usize * sample_bytes].chunks_exact(sample_bytes) {
                    let (left, right) = if info.flags.silent {
                        (0., 0.)
                    } else {
                        let left = f32::from_le_bytes(chunk[..4].try_into()?);
                        let right = if channels == 2 {
                            f32::from_le_bytes(chunk[4..].try_into()?)
                        } else {
                            left
                        };
                        (left, right)
                    };
                    block[index] = left;
                    block[index + 1] = right;
                    index += 2;
                    if index == block.len() {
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
