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
pub(crate) type StereoBlock = [f32; 480];

fn mono(block: &StereoBlock) -> Block {
    std::array::from_fn(|i| (block[2 * i] + block[2 * i + 1]) * 0.5)
}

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
    pending: Option<StereoBlock>,
    clock: u32,
    /// When capture last stopped, to carry the clock across the pause.
    stopped: Option<Instant>,
    active: Weak<()>,
    capturing: bool,
    mode: Mode,
    /// The bitrate encoded at now: the grant, or less while protecting.
    bitrate: u32,
    /// With RED on, the most one payload may hold (a frame of the grant).
    red_budget: Option<usize>,
    /// The last frame sent and its timestamp, for the next one to carry.
    last: Option<(u32, Vec<u8>)>,
    /// While recording: what went through the gate, 48 kHz stereo.
    heard: Option<Vec<f32>>,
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
            stopped: None,
            capturing: false,
            mode: Mode::Activation,
            bitrate,
            red_budget: None,
            last: None,
            heard: None,
        })
    }

    pub fn configure(
        &mut self,
        settings: Settings,
        suppress: bool,
        echo: bool,
        gain: bool,
        bitrate: u32,
        stereo: bool,
    ) -> Result<()> {
        let channels_changed = self.encoder.stereo() != stereo;
        if self.mode != settings.mode
            || self.suppression.is_some() != suppress
            || self.echo != echo
            || self.gain != gain
            || channels_changed
        {
            self.echo = echo;
            self.gain = gain;
            self.close()?;
            if channels_changed {
                // The encoder changes channels while the SFrame sender keeps its counter.
                self.encoder = VoiceEncoder::with_channels(self.size, bitrate, stereo)?;
            }
            self.suppression = suppress.then(|| Suppression::new(stereo));
        }
        self.mode = settings.mode;
        self.gate.configure(settings);
        self.encoder.bitrate(bitrate)?;
        self.bitrate = bitrate;
        Ok(())
    }

    /// Encode at `bitrate` from the next frame, and with `red_budget` carry
    /// the previous frame in each datagram while both fit it.
    pub fn protect(&mut self, bitrate: u32, red_budget: Option<usize>) -> Result<()> {
        if bitrate != self.bitrate {
            self.encoder.bitrate(bitrate)?;
            self.bitrate = bitrate;
        }
        self.red_budget = red_budget;
        Ok(())
    }
    /// The bitrate encoded at now.
    pub fn bitrate(&self) -> u32 {
        self.bitrate
    }
    /// Whether datagrams carry the previous frame now.
    pub fn red(&self) -> bool {
        self.red_budget.is_some()
    }

    /// Keep what goes through the gate from now on, or no longer, and give
    /// what was kept.
    pub(crate) fn heard(&mut self, keep: bool) -> Vec<f32> {
        let next = keep.then(Vec::new);
        std::mem::replace(&mut self.heard, next).unwrap_or_default()
    }

    fn close(&mut self) -> Result<()> {
        if self.capturing {
            self.stopped = Some(Instant::now());
        }
        self.capturing = false;
        self.pending = None;
        self.last = None;
        self.duplex = None;
        self.gate.authorise(false, false);
        if self.suppression.is_some() {
            self.suppression = Some(Suppression::new(self.encoder.stereo()))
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
            self.duplex = Some(Duplex::with_channels(
                self.echo,
                self.gain,
                self.encoder.stereo(),
            )?)
        }
        // The timestamp keeps real time through a pause, so listeners see
        // a new talk spurt rather than late packets.
        if let Some(stopped) = self.stopped.take() {
            self.clock = resume_clock(self.clock, stopped.elapsed(), self.size);
        }
        self.capturing = true;
        Ok(true)
    }

    /// Packet length in milliseconds.
    pub fn frame_ms(&self) -> usize {
        self.size.samples() / 48
    }
    pub fn stereo(&self) -> bool {
        self.encoder.stereo()
    }
    pub fn loss(&mut self, percent: i32) {
        self.encoder.loss(percent)
    }
    pub fn capturing(&self) -> bool {
        self.capturing
    }
    pub fn render(&mut self, block: Block) -> Result<()> {
        self.render_stereo(std::array::from_fn(|i| block[i / 2]))
    }

    pub(crate) fn render_stereo(&mut self, block: StereoBlock) -> Result<()> {
        if let Some(filter) = &mut self.duplex {
            if self.encoder.stereo() {
                filter.render_samples(&block)?
            } else {
                filter.render(mono(&block))?
            }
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
        self.capture_stereo(std::array::from_fn(|i| block[i / 2]), connection, valid)
    }

    pub(crate) fn capture_stereo(
        &mut self,
        mut block: StereoBlock,
        connection: &Connection,
        valid: impl Fn() -> bool,
    ) -> Result<()> {
        if !self.capturing {
            return Ok(());
        }
        if !valid() || self.active.strong_count() == 0 || connection.close_reason().is_some() {
            return self.close();
        }
        let channels = 1 + usize::from(self.encoder.stereo());
        let block_len = 240 * channels;
        if channels == 1 {
            let mono = mono(&block);
            block[..240].copy_from_slice(&mono);
        }
        let mut samples = [0.; 960];
        let count =
            if self.duplex.is_some() || self.suppression.is_some() || self.size.samples() == 480 {
                let Some(first) = self.pending.take() else {
                    self.pending = Some(block);
                    return Ok(());
                };
                samples[..block_len].copy_from_slice(&first[..block_len]);
                samples[block_len..2 * block_len].copy_from_slice(&block[..block_len]);
                let samples = &mut samples[..2 * block_len];
                if let Some(filter) = &mut self.duplex {
                    filter.capture(samples)?
                }
                if let Some(filter) = &mut self.suppression {
                    filter.process(samples)
                }
                2 * block_len
            } else {
                samples[..block_len].copy_from_slice(&block[..block_len]);
                block_len
            };
        for frame in samples[..count].chunks_exact_mut(self.size.samples() * channels) {
            let timestamp = self.clock;
            self.clock = self.clock.wrapping_add(self.size.samples() as u32);
            self.gate.process_channels(frame, channels);
            if let Some(heard) = &mut self.heard {
                let copies = 3 - channels;
                heard.extend(frame.iter().flat_map(|s| std::iter::repeat_n(*s, copies)));
            }
            if frame.iter().any(|s| *s != 0.) || self.gate.activity.open {
                let mut encoded = [0; 512];
                let n = self.encoder.encode(frame, &mut encoded)?;
                let current = &encoded[..n];
                let samples = self.size.samples() as u32;
                // The frame just before, sent in the datagram before this
                // one, while both fit one frame of the grant.
                let red = match (&self.last, self.red_budget) {
                    (Some((stamp, previous)), Some(budget))
                        if stamp.wrapping_add(samples) == timestamp
                            && crate::protection::RED_HEADER + previous.len() + n <= budget =>
                    {
                        crate::protection::red_pack(previous, current)
                    }
                    _ => None,
                };
                self.sender.seal(
                    red.as_deref().unwrap_or(current),
                    timestamp,
                    false,
                    |packet| {
                        if valid() {
                            connection.send_datagram(packet.to_vec().into())?
                        }
                        Ok(())
                    },
                )?;
                self.last = self.red_budget.map(|_| (timestamp, current.to_vec()));
            }
            if !self.gate.eligible() || !valid() {
                return self.close();
            }
        }
        Ok(())
    }
}

/// The capture clock after a pause of `paused`, in whole frames.
fn resume_clock(clock: u32, paused: Duration, size: FrameSize) -> u32 {
    let samples = size.samples() as u64;
    let frames = paused.as_micros() as u64 * u64::from(crate::audio::RATE) / 1_000_000 / samples;
    clock.wrapping_add((frames * samples) as u32)
}

/// What others are turned down to while a priority speaker is heard.
const DUCKED: f32 = 0.2;

/// Someone's voice, turned down smoothly under a priority speaker and back
/// up after.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Duck(f32);

impl Duck {
    /// How long the way down and the way back take, in samples.
    const DOWN: f32 = 4_800.;
    const UP: f32 = 14_400.;

    /// The gain of the next sample.
    fn next(&mut self, down: bool) -> f32 {
        let way = 1. - DUCKED;
        self.0 = if down {
            (self.0 - way / Self::DOWN).max(DUCKED)
        } else {
            (self.0 + way / Self::UP).min(1.)
        };
        self.0
    }
}

struct Incoming {
    receiver: Receiver,
    audio: Playout,
    volume: f32,
    meter: Option<Gate>,
    second: Option<StereoBlock>,
    speaking: bool,
    /// A priority speaker: others give way while they are heard.
    priority: bool,
    duck: Duck,
}

pub struct Mixer {
    active: Weak<()>,
    streams: HashMap<(u64, u8), Incoming>,
    size: FrameSize,
    mono_voice: bool,
    /// This device declared `voice.red`: voice payloads may be RED.
    red: bool,
    /// The last block mixed, before the output volume.
    mixed: StereoBlock,
}

/// What the mixer's playouts did, across every stream that has played.
#[derive(Debug, Default, Clone, Copy)]
pub struct Diagnostics {
    /// The longest playout delay aimed for, in milliseconds.
    pub target_ms: u128,
    /// The most sound held, in milliseconds.
    pub held_ms: usize,
    /// Frames synthesized in place of missing packets.
    pub concealed: u64,
    /// Packets that came too late to play.
    pub late: u64,
    /// Lost frames rebuilt from in-band FEC.
    pub fec_recovered: u64,
    /// Lost frames played whole from a RED copy.
    pub red_recovered: u64,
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
                        // Opus places mono packets in both output channels.
                        audio: {
                            let mut audio =
                                Playout::new(if kind == 2 { FrameSize::Ten } else { size }, true)?;
                            if kind == 2 {
                                audio.set_ceiling(crate::audio::SHARE_CEILING);
                            }
                            audio
                        },
                        volume: 1.,
                        meter,
                        second: None,
                        speaking: false,
                        priority: false,
                        duck: Duck(1.),
                    },
                );
            }
        }
        Ok(Self {
            active: group.lease()?,
            streams,
            size,
            mono_voice: false,
            red: false,
            mixed: [0.; 480],
        })
    }
    /// Whether this device declared `voice.red`, so voice payloads that
    /// start with the RED magic are read as RED.
    pub fn red(&mut self, declared: bool) {
        self.red = declared;
    }
    /// Voice mode also centers legacy stereo senders. Screen-share audio
    /// remains stereo in either mode.
    pub fn mono_voice(&mut self, enabled: bool) {
        self.mono_voice = enabled;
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
    /// Whether others in the channel give way to `peer`'s voice.
    pub fn priority(&mut self, peer: u64, on: bool) {
        if let Some(stream) = self.streams.get_mut(&(peer, 1)) {
            stream.priority = on;
        }
    }
    /// Take over from the mixer of the last generation: who was turned down
    /// stays so, rather than jumping up and going down again.
    pub(crate) fn follow(&mut self, last: &Self) {
        for (key, stream) in &mut self.streams {
            if let Some(last) = last.streams.get(key) {
                stream.duck = last.duck;
            }
        }
    }
    /// The last block rendered as it was before the output volume, which is
    /// the person's own and not part of a recording.
    pub(crate) fn mixed(&self) -> &StereoBlock {
        &self.mixed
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
            // Screen-share sound never carries RED.
            let red = self.red && packet[0] == 1;
            stream
                .audio
                .receive(frame.sequence, frame.timestamp, &frame.payload, now, red);
        }
        Ok(())
    }
    pub fn timing(&self, peer: u64) -> Option<(u32, Instant)> {
        self.streams.get(&(peer, 2))?.audio.played
    }
    pub fn diagnostics(&self) -> Diagnostics {
        self.streams
            .values()
            .filter(|s| s.audio.played.is_some())
            .fold(Diagnostics::default(), |d, s| Diagnostics {
                target_ms: d.target_ms.max(s.audio.target().as_millis()),
                held_ms: d.held_ms.max(s.audio.held_ms()),
                concealed: d.concealed + s.audio.concealed,
                late: d.late + s.audio.discarded,
                fec_recovered: d.fec_recovered + s.audio.fec_recovered,
                red_recovered: d.red_recovered + s.audio.red_recovered,
            })
    }
    pub fn render(
        &mut self,
        now: Instant,
        gain: f32,
        mut activity: impl FnMut(u64, bool),
    ) -> StereoBlock {
        let mut out = [0.; 480];
        let active = self.active.strong_count() > 0;
        // By what was heard up to the last block.
        let ducking = active && (self.streams.values()).any(|s| s.priority && s.speaking);
        for (&(peer, kind), stream) in &mut self.streams {
            if !active {
                if stream.speaking {
                    activity(peer, false);
                    stream.speaking = false
                }
                continue;
            }
            let mut block = stream.second.take().unwrap_or_else(|| {
                let mut pcm = [0.; 960];
                let len = if kind == 2 { 480 } else { self.size.samples() };
                if stream.audio.pull(now, &mut pcm[..len * 2]).ok() != Some(len) {
                    pcm.fill(0.)
                }
                if len == 480 {
                    stream.second = Some(pcm[480..].try_into().unwrap());
                }
                pcm[..480].try_into().unwrap()
            });
            if kind == 1 && self.mono_voice {
                for frame in block.chunks_exact_mut(2) {
                    let sample = (frame[0] + frame[1]) * 0.5;
                    frame[0] = sample;
                    frame[1] = sample;
                }
            }
            // Voices only: a share's sound stays as it is.
            let down = ducking && kind == 1 && !stream.priority;
            for (out, frame) in out.chunks_exact_mut(2).zip(block.chunks_exact(2)) {
                let volume = stream.volume * stream.duck.next(down);
                out[0] += frame[0] * volume;
                out[1] += frame[1] * volume;
            }
            if let Some(meter) = &mut stream.meter {
                meter.process_channels(&mut block, 2);
                if stream.speaking != meter.activity.speaking {
                    stream.speaking = meter.activity.speaking;
                    activity(peer, stream.speaking);
                }
            }
        }
        self.mixed = out;
        out.map(|sample| {
            if sample.is_finite() && gain.is_finite() {
                (sample * gain.clamp(0., 1.)).clamp(-1., 1.)
            } else {
                0.
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_carries_on_through_a_pause_in_whole_frames() {
        let ten = Duration::from_millis(10);
        assert_eq!(resume_clock(960, Duration::ZERO, FrameSize::Ten), 960);
        assert_eq!(
            resume_clock(960, ten * 3 + ten / 2, FrameSize::Ten),
            960 + 3 * 480
        );
        assert_eq!(resume_clock(0, ten * 3 + ten / 2, FrameSize::Five), 7 * 240);
        // It wraps as the timestamp does.
        assert_eq!(resume_clock(u32::MAX - 239, ten, FrameSize::Ten), 240);
    }

    #[test]
    fn a_ducked_voice_goes_to_a_fifth_in_100_ms_and_back_in_300() {
        let mut duck = Duck(1.);
        let gains: Vec<f32> = (0..4_800).map(|_| duck.next(true)).collect();
        assert!((gains[2_399] - 0.6).abs() < 0.001, "{}", gains[2_399]);
        assert!((gains[4_799] - DUCKED).abs() < 0.001, "{}", gains[4_799]);
        // No step large enough to click.
        assert!(gains.windows(2).all(|w| w[0] - w[1] < 0.000_2));
        assert_eq!((0..10).map(|_| duck.next(true)).last(), Some(DUCKED));
        let up: Vec<f32> = (0..14_400).map(|_| duck.next(false)).collect();
        assert!((up[7_199] - 0.6).abs() < 0.001, "{}", up[7_199]);
        assert!(up[14_399] > 0.999, "{}", up[14_399]);
        assert_eq!((0..10).map(|_| duck.next(false)).last(), Some(1.));
        // Turned round halfway, it goes on from where it was.
        for _ in 0..2_400 {
            duck.next(true);
        }
        let half = duck.0;
        assert!(duck.next(false) - half < 0.000_1);
    }
}
