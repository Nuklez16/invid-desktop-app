//! A share's sound through WASAPI process loopback.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc::Sender;
use tokio::sync::mpsc::error::TrySendError;
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

use super::feed::{audio_message, sound_ended_message};

const RATE: u32 = 48_000;
const CHANNELS: u8 = 2;
/// Bytes in a 10 ms chunk of 48 kHz stereo f32.
const CHUNK: usize = (RATE as usize / 100) * CHANNELS as usize * 4;
/// How often the thread looks at its stop flag while no sound comes.
const WAIT_MS: u32 = 100;
/// Windows answers an activation at once; a share does not wait longer than
/// this for its sound, and goes on without it.
const ACTIVATE_WAIT: Duration = Duration::from_secs(3);

pub struct Audio {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Audio {
    /// Captures the sound of `process` and its children (`include_tree`), or
    /// of everything except them. None when Windows refuses or does not
    /// answer in time. If the sound fails later the page is told (type 4).
    pub fn start(process: u32, include_tree: bool, sound: Sender<Vec<u8>>) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, started) = mpsc::channel();
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let _ = wasapi::initialize_mta();
            let Ok(mut client) = open(process, include_tree) else {
                let _ = ready.send(false);
                return;
            };
            // Nobody waits any more: the share went on without sound.
            if ready.send(true).is_err() {
                let _ = client.0.stop_stream();
                return;
            }
            if run(&mut client, &flag, &sound).is_err() {
                tell(&sound, &flag, sound_ended_message());
            }
            let _ = client.0.stop_stream();
        });
        match started.recv_timeout(ACTIVATE_WAIT) {
            Ok(true) => Some(Self { stop, thread }),
            Ok(false) | Err(RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                None
            }
            // Left to finish by itself; it sees the flag and stops.
            Err(RecvTimeoutError::Timeout) => {
                stop.store(true, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.thread.join();
    }
}

struct Client(AudioClient, wasapi::AudioCaptureClient, wasapi::Handle);

fn open(process: u32, include_tree: bool) -> Result<Client, wasapi::WasapiError> {
    let format = WaveFormat::new(32, 32, SampleType::Float, RATE as usize, CHANNELS as usize, None);
    let mut client = AudioClient::new_application_loopback_client(process, include_tree)?;
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 };
    client.initialize_client(&format, Direction::Capture, mode, None)?;
    let event = client.set_get_eventhandle()?;
    let capture = client.get_audiocaptureclient()?;
    client.start_stream()?;
    Ok(Client(client, capture, event))
}

/// Sends 10 ms chunks until stopped. A chunk the encoder queue has no room for is
/// dropped, as late sound is no use.
fn run(client: &mut Client, stop: &AtomicBool, sound: &Sender<Vec<u8>>) -> Result<(), wasapi::WasapiError> {
    let mut pending: Vec<u8> = Vec::with_capacity(CHUNK * 4);
    let mut packet = Vec::new();
    while !stop.load(Ordering::Relaxed) && !sound.is_closed() {
        // A timeout only means nothing is playing.
        let _ = client.2.wait_for_event(WAIT_MS);
        while let Some(frames) = client.1.get_next_packet_size()?.filter(|&frames| frames > 0) {
            packet.resize(frames as usize * CHANNELS as usize * 4, 0);
            let (read, _) = client.1.read_from_device(&mut packet)?;
            pending.extend_from_slice(&packet[..read as usize * CHANNELS as usize * 4]);
        }
        let whole = pending.len() / CHUNK * CHUNK;
        for chunk in pending[..whole].chunks_exact(CHUNK) {
            let _ = sound.try_send(audio_message(RATE, CHANNELS, chunk));
        }
        pending.drain(..whole);
    }
    Ok(())
}

/// Sends a message that must not be dropped, waiting for room in the queue
/// unless the share stops first.
fn tell(sound: &Sender<Vec<u8>>, stop: &AtomicBool, mut message: Vec<u8>) {
    while !stop.load(Ordering::Relaxed) {
        match sound.try_send(message) {
            Err(TrySendError::Full(again)) => message = again,
            _ => return,
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
