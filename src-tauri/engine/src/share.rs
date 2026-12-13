//! Encrypted H.264 access units and separate 10 ms stereo Opus packets.
//! Keep the SFrame streams across source switches for the lifetime of a group.
use crate::{
    groups::{Device, Group, Result},
    media::{Receiver, Sender},
};
#[cfg(windows)]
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
    #[cfg(windows)]
    viewer: Option<Viewer>,
}
pub struct Shares {
    video: Sender,
    sound: Sender,
    encoder: Encoder,
    source: Weak<AtomicBool>,
    peers: HashMap<u64, Remote>,
    #[cfg(windows)]
    preview: Option<Viewer>,
    #[cfg(windows)]
    sequence: u64,
    pub allowed: bool,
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
                    #[cfg(windows)]
                    viewer: None,
                },
            );
        }
        let mut encoder = Encoder::new(48000, Channels::Stereo, Application::Audio)?;
        encoder.set_bitrate(Bitrate::Bits(128000))?;
        Ok(Self {
            video: Sender::new(group, device, local, 3)?,
            sound: Sender::new(group, device, local, 2)?,
            encoder,
            source: Weak::new(),
            peers,
            #[cfg(windows)]
            preview: None,
            #[cfg(windows)]
            sequence: 0,
            allowed: false,
        })
    }

    pub fn send(&mut self, frame: Capture, connection: &Connection) -> Result<()> {
        if !self.allowed || !frame.valid() {
            return Ok(());
        }
        if !self.source.ptr_eq(&frame.active) {
            self.encoder.reset_state()?;
            self.source = frame.active.clone();
        }
        let transmit = |bytes: &[u8]| -> Result<()> {
            if frame.valid() {
                connection.send_datagram(bytes.to_vec().into())?
            }
            Ok(())
        };
        if frame.video {
            if frame.data.len() < 2048 * 1120 - 64
                && connection.datagram_send_buffer_space() > frame.data.len() * 105 / 100 + 128
            {
                self.video
                    .seal(&frame.data, frame.time, frame.keyframe, transmit)?;
                #[cfg(windows)]
                if let Some(viewer) = &self.preview {
                    viewer.frame(self.sequence, frame.time, frame.keyframe, frame.data);
                    self.sequence = self.sequence.wrapping_add(1);
                }
            }
        } else if frame.data.len() == 960 * 4 {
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
            #[cfg(windows)]
            if let Some(viewer) = &remote.viewer {
                viewer.frame(
                    _frame.sequence,
                    _frame.timestamp,
                    _frame.keyframe,
                    _frame.payload,
                )
            }
        }
        Ok(())
    }
    pub fn expire(&mut self, emit: &impl Fn(Value)) {
        for remote in self.peers.values_mut() {
            if remote
                .last
                .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
            {
                remote.last = None;
                #[cfg(windows)]
                {
                    remote.viewer = None;
                }
                emit(json!({"event":"native.share","user":remote.user,"active":false}));
            }
        }
    }
    #[cfg(windows)]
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
