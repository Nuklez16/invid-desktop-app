use nnnoiseless::DenoiseState;
use opus::{Application, Bitrate, Channels, Decoder, Encoder, Signal};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub const RATE: u32 = 48000;
/// The channel's audio policy, sent in a voice grant. Missing on older
/// servers means mono voice; unknown advertised values are rejected.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChannelAudio {
    #[default]
    Voice,
    Music,
}
const WINDOW: usize = 256;
const VISUAL: usize = 7200;
#[derive(Copy, Clone, Eq, PartialEq)]
pub enum Mode {
    Activation,
    Continuous,
    PushToTalk,
}
#[derive(Copy, Clone)]
pub struct Settings {
    pub mode: Mode,
    pub db: i16,
    pub automatic: bool,
    pub release_ms: u16,
    pub push_release_ms: u16,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Activation,
            db: -45,
            automatic: false,
            release_ms: 500,
            push_release_ms: 200,
        }
    }
}
#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub struct Activity {
    pub open: bool,
    pub speaking: bool,
}

pub struct Gate {
    settings: Settings,
    threshold: f64,
    floor: f64,
    minimum: f64,
    windows: usize,
    allowed: bool,
    pressed: bool,
    remaining: usize,
    squares: [f64; WINDOW],
    sum: f64,
    cursor: usize,
    quiet: usize,
    gain: f32,
    pub activity: Activity,
}

impl Default for Gate {
    fn default() -> Self {
        let mut gate = Self {
            settings: Settings::default(),
            threshold: 0.,
            floor: 0.,
            minimum: f64::INFINITY,
            windows: 0,
            allowed: false,
            pressed: false,
            remaining: 0,
            squares: [0.; WINDOW],
            sum: 0.,
            cursor: 0,
            quiet: usize::MAX,
            gain: 0.,
            activity: Activity::default(),
        };
        gate.configure(Settings::default());
        gate
    }
}
impl Gate {
    pub fn configure(&mut self, settings: Settings) {
        if self.settings.mode != settings.mode || self.settings.automatic != settings.automatic {
            self.reset();
        }
        self.settings = settings;
        let db = if settings.mode == Mode::Activation {
            settings.db.clamp(-70, 0)
        } else {
            -40
        };
        self.threshold = 10f64.powf(f64::from(db) / 10.) * WINDOW as f64;
    }
    fn reset(&mut self) {
        self.remaining = 0;
        self.squares.fill(0.);
        self.floor = 0.;
        self.minimum = f64::INFINITY;
        self.windows = 0;
        self.cursor = 0;
        self.sum = 0.;
        self.quiet = usize::MAX;
        self.gain = 0.;
        self.activity = Activity::default();
    }
    /// Revoke before queuing any asynchronous device or network changes.
    pub fn authorise(&mut self, allowed: bool, pressed: bool) {
        if !allowed {
            self.reset();
        } else if self.allowed && self.pressed && !pressed && self.settings.mode == Mode::PushToTalk
        {
            self.remaining = usize::from(self.settings.push_release_ms.min(1000)) * 48;
            if self.remaining == 0 {
                self.reset();
            }
        }
        self.pressed = pressed;
        self.allowed = allowed;
    }
    pub fn eligible(&self) -> bool {
        self.allowed
            && (self.settings.mode != Mode::PushToTalk || self.pressed || self.remaining > 0)
    }
    pub fn rms(&self) -> f32 {
        (self.sum.max(0.) / WINDOW as f64).sqrt() as f32
    }
    pub fn process(&mut self, pcm: &mut [f32]) {
        self.process_channels(pcm, 1);
    }
    pub(crate) fn process_channels(&mut self, pcm: &mut [f32], channels: usize) {
        let mode = self.settings.mode;
        let hold = usize::from(self.settings.release_ms.clamp(50, 1500)) * 48;
        for frame in pcm.chunks_exact_mut(channels) {
            if !self.allowed || (mode == Mode::PushToTalk && !self.pressed && self.remaining == 0) {
                if self.activity.open {
                    self.reset();
                }
                frame.fill(0.);
                continue;
            }
            if !self.pressed {
                self.remaining = self.remaining.saturating_sub(1);
            }
            let mut energy = 0.;
            for sample in &mut *frame {
                if !sample.is_finite() {
                    *sample = 0.;
                }
                energy += f64::from(*sample).powi(2);
            }
            let sq = energy / channels as f64;
            self.sum += sq - self.squares[self.cursor];
            self.squares[self.cursor] = sq;
            self.cursor = (self.cursor + 1) % WINDOW;
            // A one-second minimum rejects brief peaks in the noise estimate.
            // Limit adaptation to -30 dBFS and retain the user's minimum.
            if self.settings.automatic && mode == Mode::Activation && self.cursor == 0 {
                self.minimum = self.minimum.min(self.sum);
                self.windows += 1;
                if self.windows * WINDOW >= RATE as usize {
                    self.floor = (4. * self.minimum).min(0.001 * WINDOW as f64);
                    self.minimum = f64::INFINITY;
                    self.windows = 0;
                }
            }
            let threshold = self.threshold.max(self.floor) * if self.quiet == 0 { 0.5 } else { 1. };
            self.quiet = if self.sum >= threshold {
                0
            } else {
                self.quiet.saturating_add(1)
            };
            self.activity.open = mode != Mode::Activation || self.quiet < hold;
            self.activity.speaking = self.activity.open && self.quiet < VISUAL;
            // Opens in 1.5 ms so first syllables aren't clipped; closes over
            // 70 ms so the end of a phrase fades out rather than cutting off.
            self.gain = if self.activity.open {
                (self.gain + 1. / 72.).min(1.)
            } else {
                (self.gain - 1. / 3360.).max(0.)
            };
            for sample in frame {
                *sample *= self.gain;
            }
        }
    }
}

/// RNNoise has a 10 ms input block even when encoding two 5 ms packets.
pub struct Suppression {
    first: Box<DenoiseState<'static>>,
    second: Option<Box<DenoiseState<'static>>>,
}
impl Default for Suppression {
    fn default() -> Self {
        Self::new(false)
    }
}
impl Suppression {
    pub(crate) fn new(stereo: bool) -> Self {
        Self {
            first: DenoiseState::new(),
            second: stereo.then(DenoiseState::new),
        }
    }
    pub fn process(&mut self, pcm: &mut [f32]) {
        if let Some(right) = &mut self.second {
            for (channel, filter) in [self.first.as_mut(), right.as_mut()]
                .into_iter()
                .enumerate()
            {
                let mut samples = std::array::from_fn(|i| pcm[2 * i + channel]);
                Self::denoise(filter, &mut samples);
                for (frame, sample) in pcm.chunks_exact_mut(2).zip(samples) {
                    frame[channel] = sample;
                }
            }
        } else {
            Self::denoise(&mut self.first, pcm.try_into().unwrap());
        }
    }
    fn denoise(filter: &mut DenoiseState<'static>, pcm: &mut [f32; 480]) {
        let input = pcm.map(|v| v.clamp(-1., 1.) * 32767.);
        filter.process_frame(pcm, &input);
        for v in pcm {
            *v /= 32767.;
        }
    }
}

#[derive(Clone, Copy, Default)]
pub enum FrameSize {
    Five,
    #[default]
    Ten,
}
impl FrameSize {
    pub fn samples(self) -> usize {
        match self {
            Self::Five => 240,
            Self::Ten => 480,
        }
    }
    fn duration(self) -> Duration {
        Duration::from_millis(self.samples() as u64 / 48)
    }
}

pub struct VoiceEncoder {
    encoder: Encoder,
    size: FrameSize,
    stereo: bool,
}
impl VoiceEncoder {
    pub fn new(size: FrameSize, bitrate: u32) -> opus::Result<Self> {
        Self::with_channels(size, bitrate, false)
    }
    pub fn with_channels(size: FrameSize, bitrate: u32, stereo: bool) -> opus::Result<Self> {
        let channels = if stereo {
            Channels::Stereo
        } else {
            Channels::Mono
        };
        let mut encoder = Encoder::new(
            RATE,
            channels,
            if stereo {
                Application::Audio
            } else {
                Application::Voip
            },
        )?;
        if stereo {
            encoder.set_force_channels(Some(channels))?;
        }
        // Best quality at every bitrate; negligible on a desktop CPU.
        encoder.set_complexity(10)?;
        encoder.set_signal(if stereo { Signal::Music } else { Signal::Voice })?;
        // Constant bitrate: packet sizes that follow speech can reveal what
        // is said even though the packets are encrypted.
        encoder.set_vbr(false)?;
        encoder.set_dtx(matches!(size, FrameSize::Ten))?;
        encoder.set_inband_fec(matches!(size, FrameSize::Ten))?;
        encoder.set_packet_loss_perc(5)?;
        let mut result = Self {
            encoder,
            size,
            stereo,
        };
        result.bitrate(bitrate)?;
        Ok(result)
    }
    pub fn reset(&mut self) -> opus::Result<()> {
        self.encoder.reset_state()
    }
    pub(crate) fn stereo(&self) -> bool {
        self.stereo
    }
    pub fn loss(&mut self, percent: i32) {
        if matches!(self.size, FrameSize::Ten) {
            let _ = self.encoder.set_packet_loss_perc(percent.clamp(5, 30));
        }
    }
    pub fn bitrate(&mut self, bitrate: u32) -> opus::Result<()> {
        self.encoder
            .set_bitrate(Bitrate::Bits(bitrate.clamp(16000, 128000) as i32))
    }
    pub fn encode(&mut self, samples: &[f32], output: &mut [u8; 512]) -> opus::Result<usize> {
        if samples.len() != self.size.samples() * (1 + usize::from(self.stereo)) {
            return Ok(0);
        }
        self.encoder.encode_float(samples, output)
    }
}

/// One playout queue per authenticated audio stream. Run on a decode worker,
/// ahead of the output callback. Only insert authenticated packets.
pub struct Playout {
    decoder: Decoder,
    size: FrameSize,
    queued: BTreeMap<u64, (u32, Vec<u8>)>,
    channels: usize,
    pub played: Option<(u32, Instant)>,
    pub concealed: u64,
    next: Option<u64>,
    start: Option<Instant>,
    last: Option<(u64, Instant, u32)>,
    jitter: f64,
    /// The delay playout starts from, before measured jitter is added.
    base: Duration,
    missing: usize,
}
impl Playout {
    /// Sound received and not yet played, in milliseconds.
    pub fn held_ms(&self) -> usize {
        self.queued.len() * self.size.samples() / 48
    }
    pub fn new(size: FrameSize, stereo: bool) -> opus::Result<Self> {
        Ok(Self {
            decoder: Decoder::new(
                RATE,
                if stereo {
                    Channels::Stereo
                } else {
                    Channels::Mono
                },
            )?,
            channels: if stereo { 2 } else { 1 },
            played: None,
            concealed: 0,
            size,
            queued: BTreeMap::new(),
            next: None,
            start: None,
            last: None,
            jitter: 0.,
            base: Self::BASE,
            missing: 0,
        })
    }
    /// The starting delay without a voice profile.
    pub const BASE: Duration = Duration::from_millis(25);
    /// Set the delay playout starts from (a voice profile's jitter target).
    /// It applies from the next talk spurt; one under way keeps its timing.
    pub fn set_base(&mut self, base: Duration) {
        self.base = base.clamp(Duration::from_millis(20), Duration::from_millis(120));
    }
    pub fn target(&self) -> Duration {
        Duration::from_secs_f64((self.base.as_secs_f64() + 4. * self.jitter).clamp(0.02, 0.12))
    }
    pub fn push(&mut self, seq: u64, timestamp: u32, packet: Vec<u8>, now: Instant) {
        if packet.is_empty() || packet.len() > 1120 {
            return;
        }
        // The SFrame counter pauses during silence. A timestamp gap starts
        // a new talk spurt even if concealment advanced past its first packet.
        if let Some((prev, _, stamp)) = self.last
            && seq > prev
            && timestamp.wrapping_sub(stamp) as u64
                > (seq - prev).saturating_mul(self.size.samples() as u64)
        {
            self.queued.clear();
            self.next = None;
            self.start = None;
            self.missing = 0;
            self.last = None;
        }
        if self.next.is_some_and(|n| seq < n) || self.queued.contains_key(&seq) {
            return;
        }
        if let Some((prev, time, _)) = self.last {
            if seq > prev {
                let transit = now.saturating_duration_since(time).as_secs_f64();
                let expected = (seq - prev) as f64 * self.size.duration().as_secs_f64();
                self.jitter += ((transit - expected).abs().min(0.2) - self.jitter) / 16.;
            }
        }
        if self.last.is_none_or(|(prev, _, _)| seq > prev) {
            self.last = Some((seq, now, timestamp));
        }
        if self.start.is_none() {
            self.start = Some(now + self.target());
        }
        self.queued.insert(seq, (timestamp, packet));
        while self.queued.len() > 32 {
            self.queued.pop_first();
        }
    }
    pub fn pull(&mut self, now: Instant, out: &mut [f32]) -> opus::Result<usize> {
        out.fill(0.);
        if out.len() != self.size.samples() * self.channels || self.start.is_none_or(|t| now < t) {
            return Ok(0);
        }
        let target = (self.target().as_millis() / self.size.duration().as_millis()) as usize;
        if self.queued.len() > target + 4 {
            self.queued.pop_first();
            self.next = self.queued.keys().next().copied();
        }
        let Some(seq) = self.next.or_else(|| self.queued.keys().next().copied()) else {
            return Ok(0);
        };
        self.next = seq.checked_add(1);
        if let Some((stamp, packet)) = self.queued.remove(&seq) {
            self.played = Some((stamp, now));
            self.missing = 0;
            return self.decoder.decode_float(&packet, out, false);
        }
        self.missing += 1;
        self.concealed += 1;
        if self.missing > 6 {
            self.next = None;
            self.start = self.queued.first_key_value().map(|_| now + self.target());
            self.missing = 0;
            self.decoder.reset_state()?;
            return Ok(0);
        }
        if let Some((_, next)) = self.next.and_then(|n| self.queued.get(&n)) {
            return self.decoder.decode_float(next, out, true);
        }
        self.decoder.decode_float(&[], out, false)
    }
}

/// The render reference is the actual downmix after per-user gain.
pub struct Duplex {
    pipeline: aec3::pipelines::linear::LinearPipeline,
    first: Option<[f32; 480]>,
    block_samples: usize,
}
impl Duplex {
    pub fn new(echo: bool, gain: bool) -> crate::groups::Result<Self> {
        Self::with_channels(echo, gain, false)
    }
    pub(crate) fn with_channels(
        echo: bool,
        gain: bool,
        stereo: bool,
    ) -> crate::groups::Result<Self> {
        use aec3::{graph::NodeControlState, nodes::audio::AudioFormat, pipelines::linear};
        let channels = 1 + u16::from(stereo);
        let format = AudioFormat::ten_ms(RATE, channels);
        let mut pipeline = linear::builder(format, format)
            .enable_noise_suppression(false)
            .enable_post_filter(false)
            .enable_gain_controller2(gain)
            .build()?;
        if !echo {
            pipeline.set_node_state(
                pipeline.handles().aec3.node_id(),
                NodeControlState::Bypassed,
            )?;
        }
        Ok(Self {
            pipeline,
            first: None,
            block_samples: 240 * usize::from(channels),
        })
    }
    pub fn render(&mut self, block: [f32; 240]) -> crate::groups::Result<()> {
        self.render_samples(&block)
    }
    pub(crate) fn render_samples(&mut self, block: &[f32]) -> crate::groups::Result<()> {
        let len = self.block_samples;
        debug_assert_eq!(block.len(), len);
        let Some(first) = self.first.take() else {
            let mut first = [0.; 480];
            first[..len].copy_from_slice(block);
            self.first = Some(first);
            return Ok(());
        };
        let mut render = [0.; 960];
        render[..len].copy_from_slice(&first[..len]);
        render[len..2 * len].copy_from_slice(block);
        self.pipeline.handle_render_frame(&render[..2 * len])?;
        Ok(())
    }
    pub fn capture(&mut self, samples: &mut [f32]) -> crate::groups::Result<()> {
        let mut input = [0.; 960];
        input[..samples.len()].copy_from_slice(samples);
        if !self
            .pipeline
            .process_capture_frame(&input[..samples.len()], samples)?
        {
            samples.fill(0.)
        }
        Ok(())
    }
}

#[cfg(test)]
mod playout_tests {
    use super::{FrameSize, Playout, VoiceEncoder};
    use std::time::{Duration, Instant};

    /// One encoded 10 ms packet.
    fn packet() -> Vec<u8> {
        let mut encoder = VoiceEncoder::new(FrameSize::Ten, 48_000).unwrap();
        let mut out = [0; 512];
        let tone: Vec<f32> = (0..480).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let n = encoder.encode(&tone, &mut out).unwrap();
        out[..n].to_vec()
    }

    #[test]
    fn stereo_packets_respect_the_grant_at_the_default_and_minimum_bitrates() -> opus::Result<()> {
        for size in [FrameSize::Five, FrameSize::Ten] {
            for bitrate in [16_000, 64_000] {
                let mut encoder = VoiceEncoder::with_channels(size, bitrate, true)?;
                let mut packet = [0; 512];
                let pcm = [0.3, 0.].repeat(size.samples());
                let len = encoder.encode(&pcm, &mut packet)?;
                assert_eq!(len, bitrate as usize * size.samples() / 48_000 / 8);
                assert_eq!(
                    opus::packet::get_nb_channels(&packet[..len])?,
                    opus::Channels::Stereo
                );
            }
        }
        Ok(())
    }

    #[test]
    fn the_target_starts_from_the_base_and_adds_jitter() -> opus::Result<()> {
        let mut playout = Playout::new(FrameSize::Ten, false)?;
        assert_eq!(playout.target(), Playout::BASE);
        for (ms, expected) in [(20, 20), (35, 35), (60, 60), (5, 20), (500, 120)] {
            playout.set_base(Duration::from_millis(ms));
            assert_eq!(playout.target(), Duration::from_millis(expected));
        }
        // Packets 10 ms apart that arrive 15 ms apart: jitter raises the
        // target above the base, up to 120 ms.
        playout.set_base(Duration::from_millis(35));
        let start = Instant::now();
        for seq in 0..20u64 {
            let now = start + Duration::from_millis(seq * 15);
            playout.push(seq, seq as u32 * 480, packet(), now);
        }
        assert!(
            playout.target() > Duration::from_millis(35),
            "{:?}",
            playout.target()
        );
        assert!(playout.target() <= Duration::from_millis(120));
        Ok(())
    }

    #[test]
    fn a_new_talk_spurt_waits_for_the_profile_target() -> opus::Result<()> {
        for (ms, pulls) in [(20, 2), (35, 4), (60, 6)] {
            let mut playout = Playout::new(FrameSize::Ten, false)?;
            playout.set_base(Duration::from_millis(ms));
            let start = Instant::now();
            playout.push(0, 0, packet(), start);
            let mut out = [0.; 480];
            // Nothing plays until the target has passed.
            let waited = (0..10)
                .take_while(|i| {
                    let now = start + Duration::from_millis(i * 10);
                    playout.pull(now, &mut out).unwrap() == 0
                })
                .count();
            assert_eq!(waited, pulls, "{ms} ms");
        }
        Ok(())
    }
}

#[cfg(test)]
mod gate_tests {
    use super::{Duplex, Gate, Mode, Settings, Suppression};

    #[test]
    fn stereo_gate_uses_both_channels_and_counts_time_per_frame() {
        let mut gate = Gate::default();
        gate.configure(Settings {
            mode: Mode::PushToTalk,
            push_release_ms: 5,
            ..Settings::default()
        });
        gate.authorise(true, true);
        let mut stereo = [0.1, -0.1].repeat(480);
        gate.process_channels(&mut stereo, 2);
        assert!(gate.activity.speaking);
        gate.authorise(true, false);
        gate.process_channels(&mut stereo[..480], 2);
        assert!(stereo[478] > 0. && stereo[479] < 0.);
        gate.process_channels(&mut stereo[480..], 2);
        assert!(stereo[480..].iter().all(|&sample| sample == 0.));
        assert!(!gate.eligible());
    }

    #[test]
    fn stereo_filters_process_interleaved_channels() -> crate::groups::Result<()> {
        let mut duplex = Duplex::with_channels(true, true, true)?;
        let mut noise = Suppression::new(true);
        let mut peak = [0.0f32; 2];
        for frame in 0..12 {
            duplex.render_samples(&[0.; 480])?;
            duplex.render_samples(&[0.; 480])?;
            let mut pcm: [f32; 960] = std::array::from_fn(|i| {
                if i % 2 == 0 {
                    0.
                } else {
                    ((frame * 480 + i / 2) as f32 * 0.08).sin() * 0.3
                }
            });
            duplex.capture(&mut pcm)?;
            noise.process(&mut pcm);
            for (i, sample) in pcm.into_iter().enumerate() {
                assert!(sample.is_finite());
                peak[i % 2] = peak[i % 2].max(sample.abs());
            }
        }
        assert!(peak[1] > 0.0001, "{peak:?}");
        assert!(peak[0] < peak[1] * 0.01, "{peak:?}");
        Ok(())
    }

    /// Gain on a steady quiet signal, `ms` after the gate stopped hearing speech.
    fn gain_after(release_ms: u16, ms: usize) -> f32 {
        let mut gate = Gate::default();
        gate.configure(Settings {
            release_ms,
            db: -60,
            ..Settings::default()
        });
        gate.authorise(true, false);
        let mut speech = vec![0.1f32; 4800];
        gate.process(&mut speech);
        // The 256-sample level window empties first, then the hold counts.
        let mut quiet = vec![0.0001f32; 256 + ms * 48];
        gate.process(&mut quiet);
        quiet.last().unwrap() / 0.0001
    }

    #[test]
    fn the_hold_keeps_the_gate_open_then_it_fades_over_70_ms() {
        assert_eq!(gain_after(500, 480), 1.);
        let midway = gain_after(500, 535);
        assert!((0.4..0.6).contains(&midway), "{midway}");
        assert_eq!(gain_after(500, 575), 0.);
        // A short hold fades the same way.
        let early = gain_after(50, 60);
        assert!((0.8..0.9).contains(&early), "{early}");
    }

    #[test]
    fn the_hold_is_limited_to_1500_ms() {
        assert_eq!(gain_after(3000, 1490), 1.);
        assert_eq!(gain_after(3000, 1580), 0.);
    }
}
