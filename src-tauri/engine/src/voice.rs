//! One epoch's audio on the codec worker. All capture blocks are 5 ms.
//! Keep the SFrame counter across changes to devices, preferences and mute.
use crate::{
    audio::{
        Activity, Duplex, FrameSize, Gate, Mode, Playout, Settings, Suppression, VoiceEncoder,
    },
    groups::{Device, Group, Result},
    media::{Receiver, Sender},
};
use quinn::Connection;
use std::{
    collections::HashMap,
    sync::Weak,
    time::{Duration, Instant},
};

pub type Block = [f32; 240];

#[derive(Default, Clone, Copy)]
pub struct Permission {
    pub joined: bool,
    pub can_speak: bool,
    pub server_muted: bool,
    pub muted: bool,
    pub deafened: bool,
    pub push_mute: bool,
    pub push_talk: bool,
}
impl Permission {
    fn allows(self) -> bool {
        self.joined
            && self.can_speak
            && !self.server_muted
            && !self.muted
            && !self.deafened
            && !self.push_mute
    }
}

pub struct Microphone {
    sender: Sender,
    gate: Gate,
    encoder: VoiceEncoder,
    size: FrameSize,
    duplex: Option<Duplex>,
    echo: bool,
    gain: bool,
    suppression: Option<Suppression>,
    pending: Option<Block>,
    clock: u32,
    active: Weak<()>,
    capturing: bool,
    mode: Mode,
}

impl Microphone {
    pub fn new(
        group: &mut Group,
        device: &Device,
        handle: u64,
        size: FrameSize,
        bitrate: u32,
    ) -> Result<Self> {
        Ok(Self {
            active: group.lease()?,
            encoder: VoiceEncoder::new(size, bitrate)?,
            size,
            sender: Sender::new(group, device, handle, 1)?,
            gate: Gate::default(),
            duplex: None,
            echo: false,
            gain: false,
            suppression: None,
            pending: None,
            clock: 0,
            capturing: false,
            mode: Mode::Activation,
        })
    }

    pub fn configure(
        &mut self,
        settings: Settings,
        suppress: bool,
        echo: bool,
        gain: bool,
        bitrate: u32,
    ) -> Result<()> {
        if self.mode != settings.mode
            || self.suppression.is_some() != suppress
            || self.echo != echo
            || self.gain != gain
        {
            self.echo = echo;
            self.gain = gain;
            self.close()?;
            self.suppression = suppress.then(Suppression::default);
        }
        self.mode = settings.mode;
        self.gate.configure(settings);
        self.encoder.bitrate(bitrate)?;
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        self.capturing = false;
        self.pending = None;
        self.duplex = None;
        self.gate.authorise(false, false);
        if self.suppression.is_some() {
            self.suppression = Some(Suppression::default())
        }
        self.encoder.reset()?;
        Ok(())
    }

    /// Apply before taking the next device block. A false return invalidates
    /// the endpoint queue even if transmission was open a moment ago.
    pub fn authorise(&mut self, permission: Permission) -> Result<bool> {
        let allowed = permission.allows() && self.active.strong_count() > 0;
        self.gate.authorise(allowed, permission.push_talk);
        if !self.gate.eligible() {
            if self.capturing {
                self.close()?
            }
            return Ok(false);
        }
        if !self.capturing && (self.echo || self.gain) {
            self.duplex = Some(Duplex::new(self.echo, self.gain)?)
        }
        self.capturing = true;
        Ok(true)
    }

    /// Packet length in milliseconds.
    pub fn frame_ms(&self) -> usize {
        self.size.samples() / 48
    }
    pub fn loss(&mut self, percent: i32) {
        self.encoder.loss(percent)
    }
    pub fn capturing(&self) -> bool {
        self.capturing
    }
    pub fn render(&mut self, block: Block) -> Result<()> {
        if let Some(filter) = &mut self.duplex {
            filter.render(block)?
        }
        Ok(())
    }
    pub(crate) fn input_level(&self) -> f32 {
        if self.capturing && self.active.strong_count() > 0 {
            self.gate.rms()
        } else {
            0.
        }
    }

    pub fn activity(&self) -> Activity {
        if self.active.strong_count() == 0 {
            Activity::default()
        } else {
            self.gate.activity
        }
    }

    pub fn capture(
        &mut self,
        block: Block,
        connection: &Connection,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        if !self.capturing {
            return Ok(());
        }
        if !valid() || self.active.strong_count() == 0 || connection.close_reason().is_some() {
            return self.close();
        }
        let mut samples = [0.; 480];
        let count =
            if self.duplex.is_some() || self.suppression.is_some() || self.size.samples() == 480 {
                let Some(first) = self.pending.take() else {
                    self.pending = Some(block);
                    return Ok(());
                };
                samples[..240].copy_from_slice(&first);
                samples[240..].copy_from_slice(&block);
                if let Some(filter) = &mut self.duplex {
                    filter.capture(&mut samples)?
                }
                if let Some(filter) = &mut self.suppression {
                    filter.process(&mut samples)
                }
                480
            } else {
                samples[..240].copy_from_slice(&block);
                240
            };
        for frame in samples[..count].chunks_exact_mut(self.size.samples()) {
            let timestamp = self.clock;
            self.clock = self.clock.wrapping_add(frame.len() as u32);
            self.gate.process(frame);
            if frame.iter().any(|s| *s != 0.) || self.gate.activity.open {
                let mut encoded = [0; 512];
                let n = self.encoder.encode(frame, &mut encoded)?;
                self.sender
                    .seal(&encoded[..n], timestamp, false, |packet| {
                        if valid() {
                            connection.send_datagram(packet.to_vec().into())?
                        }
                        Ok(())
                    })?;
            }
            if !self.gate.eligible() || !valid() {
                return self.close();
            }
        }
        Ok(())
    }
}

struct Incoming {
    receiver: Receiver,
    audio: Playout,
    volume: f32,
    meter: Option<Gate>,
    second: Option<[f32; 480]>,
    speaking: bool,
}

pub struct Mixer {
    active: Weak<()>,
    streams: HashMap<(u64, u8), Incoming>,
    size: FrameSize,
}
impl Mixer {
    pub fn new(group: &mut Group, device: &Device, peers: &[u64], size: FrameSize) -> Result<Self> {
        let mut streams = HashMap::new();
        for &peer in peers {
            for kind in [1, 2] {
                let meter = (kind == 1).then(|| {
                    let mut gate = Gate::default();
                    gate.configure(Settings {
                        mode: Mode::Continuous,
                        ..Settings::default()
                    });
                    gate.authorise(true, false);
                    gate
                });
                streams.insert(
                    (peer, kind),
                    Incoming {
                        receiver: Receiver::new(group, device, peer, kind)?,
                        audio: Playout::new(
                            if kind == 2 { FrameSize::Ten } else { size },
                            kind == 2,
                        )?,
                        volume: 1.,
                        meter,
                        second: None,
                        speaking: false,
                    },
                );
            }
        }
        Ok(Self {
            active: group.lease()?,
            streams,
            size,
        })
    }
    pub fn volume(&mut self, peer: u64, share: bool, gain: f32) {
        if let Some(stream) = self.streams.get_mut(&(peer, if share { 2 } else { 1 })) {
            stream.volume = if gain.is_finite() {
                gain.clamp(0., 2.)
            } else {
                0.
            };
        }
    }
    /// The playout delay voice streams start from: the voice profile's
    /// jitter target. Shared screen audio keeps its own, as it follows video.
    pub fn jitter_target(&mut self, base: Duration) {
        for (&(_, kind), stream) in &mut self.streams {
            if kind == 1 {
                stream.audio.set_base(base)
            }
        }
    }
    pub fn receive(&mut self, packet: &[u8], now: Instant) -> Result<()> {
        let id = u64::from_be_bytes(packet.get(8..16).ok_or("short datagram")?.try_into()?);
        let stream = self
            .streams
            .get_mut(&(id, packet[0]))
            .ok_or("unknown stream")?;
        if let Some(frame) = stream.receiver.receive(packet, now)? {
            stream
                .audio
                .push(frame.sequence, frame.timestamp, frame.payload, now);
        }
        Ok(())
    }
    pub fn timing(&self, peer: u64) -> Option<(u32, Instant)> {
        self.streams.get(&(peer, 2))?.audio.played
    }
    pub fn diagnostics(&self) -> (u128, u64) {
        self.streams
            .values()
            .filter(|s| s.audio.played.is_some())
            .fold((0, 0), |(delay, lost), s| {
                (
                    delay.max(s.audio.target().as_millis()),
                    lost + s.audio.concealed,
                )
            })
    }
    pub fn render(
        &mut self,
        now: Instant,
        gain: f32,
        mut activity: impl FnMut(u64, bool),
    ) -> [f32; 480] {
        let mut out = [0.; 480];
        let active = self.active.strong_count() > 0;
        for (&(peer, kind), stream) in &mut self.streams {
            if !active {
                if stream.speaking {
                    activity(peer, false);
                    stream.speaking = false
                }
                continue;
            }
            let block = stream.second.take().unwrap_or_else(|| {
                let mut pcm = [0.; 960];
                let channels = if kind == 2 { 2 } else { 1 };
                let len = if kind == 2 { 480 } else { self.size.samples() };
                if stream.audio.pull(now, &mut pcm[..len * channels]).ok() != Some(len) {
                    pcm.fill(0.)
                }
                if len == 480 {
                    stream.second = Some(std::array::from_fn(|i| {
                        pcm[240 * channels + i * channels / 2]
                    }))
                }
                std::array::from_fn(|i| pcm[i * channels / 2])
            });
            for (out, sample) in out.iter_mut().zip(block) {
                *out += sample * stream.volume
            }
            if let Some(meter) = &mut stream.meter {
                let mut mono: [f32; 240] = std::array::from_fn(|i| block[i * 2]);
                meter.process(&mut mono);
                if stream.speaking != meter.activity.speaking {
                    stream.speaking = meter.activity.speaking;
                    activity(peer, stream.speaking);
                }
            }
        }
        out.map(|sample| {
            if sample.is_finite() && gain.is_finite() {
                (sample * gain.clamp(0., 1.)).clamp(-1., 1.)
            } else {
                0.
            }
        })
    }
}
