//! Encrypted H.264 access units and separate 10 ms stereo Opus packets.
//! Keep the SFrame streams across source switches for the lifetime of a group.
use crate::{
    groups::{Device, Group, Result},
    media::{Receiver, Sender},
    transport::SEND_BUFFER,
};
#[cfg(devices)]
use invid_devices::video::{Surface, Viewer};
use opus::{Application, Bitrate, Channels, Encoder};
use quinn::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub struct Capture {
    pub channel: String,
    pub active: Weak<AtomicBool>,
    pub quality: std::sync::Arc<std::sync::atomic::AtomicU32>,
    pub time: u32,
    pub keyframe: bool,
    pub video: bool,
    pub data: Vec<u8>,
}
impl Capture {
    pub fn valid(&self) -> bool {
        self.active
            .upgrade()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }
}
struct Remote {
    user: u64,
    rx: Receiver,
    last: Option<Instant>,
    pending: std::collections::BTreeMap<u64, (Instant, crate::media::Decoded)>,
    #[cfg(devices)]
    viewer: Option<Viewer>,
}
/// The most video may hold of the datagram send buffer, as the relay
/// allows each receiver: voice queues behind no more than this.
pub const VIDEO_QUEUE: usize = 256 * 1024;

/// Bytes of datagrams waiting to leave.
pub fn queued(space: usize) -> usize {
    SEND_BUFFER.saturating_sub(space)
}

/// Whether a video frame of `len` bytes may join the send buffer with
/// `space` free. Sealing and fragmenting add up to a tenth. A frame larger
/// than the video allowance (a big keyframe) goes only into a near-empty
/// buffer, so the next one waits for it to drain.
fn video_fits(space: usize, len: usize) -> bool {
    let size = len * 110 / 100;
    let queued = queued(space);
    size + 65536 < space && (queued + size <= VIDEO_QUEUE || queued < 16 * 1024)
}

pub struct Shares {
    video: Sender,
    sound: Sender,
    encoder: Encoder,
    source: Weak<AtomicBool>,
    peers: HashMap<u64, Remote>,
    #[cfg(devices)]
    preview: Option<Viewer>,
    #[cfg(devices)]
    sequence: u64,
    pub allowed: bool,
    quality: u32,
    need_keyframe: bool,
}
impl Shares {
    pub fn new(
        group: &mut Group,
        device: &Device,
        local: u64,
        members: &HashMap<u64, u64>,
    ) -> Result<Self> {
        let mut peers = HashMap::new();
        for (&handle, &user) in members {
            peers.insert(
                handle,
                Remote {
                    user,
                    rx: Receiver::new(group, device, handle, 3)?,
                    last: None,
                    pending: Default::default(),
                    #[cfg(devices)]
                    viewer: None,
                },
            );
        }
        let mut encoder = Encoder::new(48000, Channels::Stereo, Application::Audio)?;
        encoder.set_bitrate(Bitrate::Bits(128000))?;
        encoder.set_complexity(10)?;
        Ok(Self {
            video: Sender::new(group, device, local, 3)?,
            sound: Sender::new(group, device, local, 2)?,
            encoder,
            source: Weak::new(),
            peers,
            #[cfg(devices)]
            preview: None,
            #[cfg(devices)]
            sequence: 0,
            allowed: false,
            quality: 100,
            need_keyframe: true,
        })
    }

    // Adjust at the next IDR, never interrupt a chain of predicted frames.
    pub fn adapt(&mut self, sent: u64, lost: u64, queued: bool) {
        if queued || (sent >= 20 && lost.saturating_mul(100) > sent.saturating_mul(3)) {
            self.quality = (self.quality * 3 / 4).max(20);
        } else if lost == 0 && sent > 0 {
            self.quality = (self.quality + 5).min(100);
        }
    }
    pub fn send(&mut self, frame: Capture, connection: &Connection) -> Result<()> {
        if !self.allowed || !frame.valid() {
            return Ok(());
        }
        if !self.source.ptr_eq(&frame.active) {
            self.encoder.reset_state()?;
            self.source = frame.active.clone();
            self.need_keyframe = true;
        }
        let transmit = |bytes: &[u8]| -> Result<()> {
            if frame.valid() {
                connection.send_datagram(bytes.to_vec().into())?
            }
            Ok(())
        };
        if frame.video {
            frame.quality.store(self.quality, Ordering::Relaxed);
            if self.need_keyframe && !frame.keyframe {
                return Ok(());
            }
            if frame.data.len() < 2048 * 1120 - 64
                && video_fits(connection.datagram_send_buffer_space(), frame.data.len())
            {
                self.need_keyframe = false;
                self.video
                    .seal(&frame.data, frame.time, frame.keyframe, transmit)?;
                #[cfg(devices)]
                if let Some(viewer) = &self.preview {
                    viewer.frame(self.sequence, frame.time, frame.keyframe, frame.data);
                    self.sequence = self.sequence.wrapping_add(1);
                }
            } else {
                self.need_keyframe = true;
            }
        } else if frame.data.len() == 960 * 4 && connection.datagram_send_buffer_space() > 16384 {
            let mut samples = [0.; 960];
            for (sample, bytes) in samples.iter_mut().zip(frame.data.chunks_exact(4)) {
                let value = f32::from_le_bytes(bytes.try_into()?);
                if value.is_finite() {
                    *sample = value.clamp(-1., 1.)
                }
            }
            let mut packet = [0; 1024];
            let n = self.encoder.encode_float(&samples, &mut packet)?;
            self.sound.seal(&packet[..n], frame.time, false, transmit)?;
        }
        Ok(())
    }
    pub fn receive(&mut self, bytes: &[u8], now: Instant, emit: &impl Fn(Value)) -> Result<()> {
        let id = u64::from_be_bytes(bytes.get(8..16).ok_or("missing sender")?.try_into()?);
        let remote = self.peers.get_mut(&id).ok_or("unknown sender")?;
        if let Some(_frame) = remote.rx.receive(bytes, now)? {
            if remote.last.replace(now).is_none() {
                emit(json!({"event":"native.share","user":remote.user,"active":true}));
            }
            remote.pending.insert(_frame.sequence, (now, _frame));
            while remote.pending.len() > 6 {
                remote.pending.pop_first();
            }
        }
        Ok(())
    }
    pub fn expire(&mut self, mixer: &crate::voice::Mixer, emit: &impl Fn(Value)) {
        let now = Instant::now();
        for (&id, remote) in &mut self.peers {
            while let Some((_, (arrival, frame))) = remote.pending.first_key_value() {
                let age = now.saturating_duration_since(*arrival);
                // Align with the actual Opus playout clock. Fall back to a short
                // reorder window when sharing video without system sound.
                let wait = mixer
                    .timing(id)
                    .and_then(|(stamp, played)| {
                        let elapsed = now.saturating_duration_since(played);
                        if elapsed > Duration::from_millis(150) {
                            return None;
                        }
                        let audio90 = (u64::from(stamp) * 90 / 48) as u32;
                        let delta = frame.timestamp.wrapping_sub(audio90) as i32;
                        (delta.unsigned_abs() < 45000)
                            .then_some(i64::from(delta) > elapsed.as_micros() as i64 * 90 / 1000)
                    })
                    .unwrap_or(age < Duration::from_millis(25));
                if wait && age < Duration::from_millis(120) {
                    break;
                }
                let (_, (_, _frame)) = remote.pending.pop_first().unwrap();
                #[cfg(devices)]
                if let Some(viewer) = &remote.viewer {
                    viewer.frame(
                        _frame.sequence,
                        _frame.timestamp,
                        _frame.keyframe,
                        _frame.payload,
                    )
                }
            }
            if remote
                .last
                .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
            {
                remote.last = None;
                #[cfg(devices)]
                {
                    remote.viewer = None;
                }
                emit(json!({"event":"native.share","user":remote.user,"active":false}));
            }
        }
    }
    #[cfg(devices)]
    pub fn display(&mut self, user: u64, rect: Option<Surface>) {
        let target = if user == 0 {
            &mut self.preview
        } else {
            let Some(remote) = self.peers.values_mut().find(|r| r.user == user) else {
                return;
            };
            &mut remote.viewer
        };
        match (&*target, rect) {
            (_, None) => *target = None,
            (Some(viewer), Some(rect)) => viewer.place(rect),
            (None, Some(rect)) => *target = Viewer::open(rect).ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_leaves_the_send_buffer_to_voice() {
        let empty = SEND_BUFFER;
        assert!(video_fits(empty, 100_000));
        // Up to the video allowance, then no more until it drains.
        assert!(video_fits(empty - 100_000, 100_000));
        assert!(!video_fits(empty - 200_000, 100_000));
        // A keyframe beyond the allowance waits for a near-empty buffer.
        assert!(video_fits(empty - 8_000, 600_000));
        assert!(!video_fits(empty - 40_000, 600_000));
        // Never beyond the buffer itself.
        assert!(!video_fits(empty, 1_000_000));
    }
}
