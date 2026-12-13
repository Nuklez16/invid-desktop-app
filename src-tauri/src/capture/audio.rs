//! A share's sound through WASAPI process loopback.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;

use tokio::sync::mpsc::Sender;
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};

use super::socket::audio_message;

const RATE: u32 = 48_000;
const CHANNELS: u8 = 2;
/// Bytes in a 10 ms chunk of 48 kHz stereo f32.
const CHUNK: usize = (RATE as usize / 100) * CHANNELS as usize * 4;
/// How often the thread looks at its stop flag while no sound comes.
const WAIT_MS: u32 = 100;

pub struct Audio {
    stop: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Audio {
    /// Captures the sound of `process` and its children (`include_tree`), or
    /// of everything except them. None when Windows refuses.
    pub fn start(process: u32, include_tree: bool, sound: Sender<Vec<u8>>) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, started) = mpsc::channel();
        let flag = stop.clone();
        let thread = std::thread::spawn(move || {
            let _ = wasapi::initialize_mta();
            let mut client = match open(process, include_tree) {
                Ok(client) => client,
                Err(_) => {
                    let _ = ready.send(false);
                    return;
                }
            };
            let _ = ready.send(true);
            let _ = run(&mut client, &flag, &sound);
            let _ = client.0.stop_stream();
        });
        if started.recv().unwrap_or(false) {
            Some(Self { stop, thread })
        } else {
            let _ = thread.join();
            None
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

/// Sends 10 ms chunks until stopped. A chunk the socket has no room for is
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
