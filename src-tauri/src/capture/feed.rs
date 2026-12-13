//! Bounded queues between capture and the native encoder. The current
//! picture replaces its predecessor. Audio uses 10 ms packets.
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

/// About 320 ms of 10 ms audio chunks.
pub const AUDIO_QUEUE: usize = 32;

pub const VIDEO: u8 = 1;
pub const AUDIO: u8 = 2;
pub const SOUND_ENDED: u8 = 4;
/// Type, width and height.
pub const VIDEO_HEADER: usize = 1 + 4 + 4;

pub type Packet = Arc<Vec<u8>>;

/// The capture side of a share: video and audio threads send here.
#[derive(Clone)]
pub struct Feed {
    pub video: watch::Sender<Option<Packet>>,
    pub audio: mpsc::Sender<Vec<u8>>,
    pub ended: watch::Sender<Option<String>>,
}

/// The encoder side of a share.
pub struct Receivers {
    pub(super) video: watch::Receiver<Option<Packet>>,
    pub(super) audio: mpsc::Receiver<Vec<u8>>,
    pub(super) ended: watch::Receiver<Option<String>>,
}

pub fn feed() -> (Feed, Receivers) {
    let (video, video_rx) = watch::channel(None);
    let (audio, audio_rx) = mpsc::channel(AUDIO_QUEUE);
    let (ended, ended_rx) = watch::channel(None);
    (
        Feed { video, audio, ended },
        Receivers {
            video: video_rx,
            audio: audio_rx,
            ended: ended_rx,
        },
    )
}

impl Feed {
    /// Ends the share with a reason the page can show. The first reason wins.
    pub fn end(&self, reason: &str) {
        self.ended.send_if_modified(|current| {
            if current.is_some() {
                return false;
            }
            *current = Some(reason.to_string());
            true
        });
    }
}

/// The start of a video message; the I420 planes follow.
pub fn video_header(width: u32, height: u32) -> [u8; VIDEO_HEADER] {
    let mut header = [0u8; VIDEO_HEADER];
    header[0] = VIDEO;
    header[1..5].copy_from_slice(&width.to_le_bytes());
    header[5..9].copy_from_slice(&height.to_le_bytes());
    header
}

/// An audio message from interleaved f32 samples, already little-endian.
pub fn audio_message(sample_rate: u32, channels: u8, samples: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(6 + samples.len());
    message.push(AUDIO);
    message.extend_from_slice(&sample_rate.to_le_bytes());
    message.push(channels);
    message.extend_from_slice(samples);
    message
}

/// Tells the page the sound stopped; it goes through the audio queue, after
/// the last sound sent.
pub fn sound_ended_message() -> Vec<u8> {
    vec![SOUND_ENDED]
}

/// An opaque handle so a late stop cannot cancel a newer share.
pub fn new_handle() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    ::aws_lc_rs::rand::fill(&mut bytes).map_err(|_| "Could not start screen capture.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
