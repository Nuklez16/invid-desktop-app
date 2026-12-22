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
        // In-band FEC at every packet length. Opus only carries it in SILK
        // and hybrid packets: 5 ms packets are always CELT and carry none,
        // so there it costs nothing and redundancy (RED) protects instead.
        encoder.set_inband_fec(true)?;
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
        let _ = self.encoder.set_packet_loss_perc(percent.clamp(5, 30));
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

/// The most delay playout adds to absorb a path's jitter.
pub const CEILING: Duration = Duration::from_millis(300);
/// The most a screen share's sound may wait: as long as its picture waits
/// for it (`share.rs`, 120 ms after a frame arrives) and one frame more.
/// Sound held any longer than video's longest wait plays behind the
/// picture, so on a bad link sound gives way (it conceals or skips) rather
/// than drift out of step with the lips.
pub const SHARE_CEILING: Duration = Duration::from_millis(130);
/// Seconds of arrivals the delay estimate remembers, one bucket each.
const HISTORY: usize = 8;
/// Concealment longer than this fades to silence; Opus's own fades by then.
const CONCEAL: Duration = Duration::from_millis(40);
/// Below this level (-45 dBFS) a frame can be dropped or repeated unheard.
const QUIET: f32 = 0.0056;
/// Further above the target than this, playout also catches up in sound,
/// a frame at a time at most every `LOUD_GAP`.
const LOUD_EXCESS: Duration = Duration::from_millis(20);
const LOUD_GAP: Duration = Duration::from_millis(300);

struct Queued {
    stamp: u32,
    /// The timestamp unwrapped, in samples.
    media: i64,
    packet: Vec<u8>,
    /// A copy carried by the next packet (RED), not the packet itself.
    redundant: bool,
}

/// Whether an Opus packet carries in-band FEC for the frame before it.
fn has_fec(packet: &[u8]) -> bool {
    let Ok(len) = i32::try_from(packet.len()) else {
        return false;
    };
    // SAFETY: reads `len` bytes of `packet`, which outlives the call.
    !packet.is_empty() && unsafe { opusic_sys::opus_packet_has_lbrr(packet.as_ptr(), len) } > 0
}

/// Transit time of recent packets relative to the sender's clock, as the
/// smallest and largest in each second of arrivals. Late and reordered
/// packets count too, as they show how late the path can be.
#[derive(Default)]
struct Transit {
    buckets: std::collections::VecDeque<(f64, f64)>,
    count: usize,
}
impl Transit {
    fn observe(&mut self, transit: f64, per_bucket: usize) {
        match self.buckets.back_mut() {
            Some((low, high)) if !self.count.is_multiple_of(per_bucket) => {
                *low = low.min(transit);
                *high = high.max(transit);
            }
            _ => {
                self.buckets.push_back((transit, transit));
                if self.buckets.len() > HISTORY {
                    self.buckets.pop_front();
                }
            }
        }
        self.count += 1;
    }
    /// The fastest recent transit: the path's delay without jitter.
    fn floor(&self) -> f64 {
        self.buckets
            .iter()
            .map(|b| b.0)
            .reduce(f64::min)
            .unwrap_or(0.)
    }
    /// How much later than the fastest a recent packet arrived.
    fn depth(&self) -> f64 {
        self.buckets
            .iter()
            .map(|b| b.1)
            .reduce(f64::max)
            .unwrap_or(0.)
            - self.floor()
    }
}

/// One playout queue per authenticated audio stream. Run on a decode worker,
/// ahead of the output callback. Only insert authenticated packets.
///
/// Packets play at their timestamp plus an offset. The offset is chosen at
/// the start of each talk spurt so the delay over the fastest recent
/// transit matches the target: the base plus the largest recent lateness.
/// Within a spurt the delay grows by concealing while a late packet is
/// awaited, never skipping it, and shrinks by merging two frames into one:
/// in quiet sound where it can't be heard, or now and then if far behind.
pub struct Playout {
    decoder: Decoder,
    size: FrameSize,
    queued: BTreeMap<u64, Queued>,
    channels: usize,
    pub played: Option<(u32, Instant)>,
    /// Frames synthesized in place of a missing packet.
    pub concealed: u64,
    /// Received packets never played: they came after their turn.
    pub discarded: u64,
    /// Frames added to deepen the queue, and frames merged to shorten it.
    pub stretched: u64,
    pub dropped: u64,
    /// Lost frames rebuilt from the next packet's in-band FEC.
    pub fec_recovered: u64,
    /// Lost frames played whole from the copy the next packet carried.
    pub red_recovered: u64,
    /// The most delay this playout adds: `CEILING`, less for share sound.
    ceiling: Duration,
    /// The delay playout starts from, before measured jitter is added.
    base: Duration,
    origin: Option<Instant>,
    /// The last packet's timestamp and its unwrapped position.
    last: Option<(u32, i64)>,
    transit: Transit,
    /// The next packet to play and its expected position.
    next: Option<u64>,
    media: i64,
    /// While playing: local time less media time, in seconds.
    offset: Option<f64>,
    /// Frames synthesized in a row.
    missing: usize,
    /// Frames since the queue was last deepened or shortened.
    since: usize,
    quiet: bool,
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
            discarded: 0,
            stretched: 0,
            dropped: 0,
            fec_recovered: 0,
            red_recovered: 0,
            ceiling: CEILING,
            size,
            queued: BTreeMap::new(),
            base: Self::BASE,
            origin: None,
            last: None,
            transit: Transit::default(),
            next: None,
            media: 0,
            offset: None,
            missing: 0,
            since: 0,
            quiet: false,
        })
    }
    /// The starting delay without a voice profile.
    pub const BASE: Duration = Duration::from_millis(25);
    /// Set the delay playout starts from (a voice profile's jitter target).
    pub fn set_base(&mut self, base: Duration) {
        self.base = base.clamp(Duration::from_millis(20), Duration::from_millis(120));
    }
    /// Lower the most delay this playout adds (share sound follows video).
    pub fn set_ceiling(&mut self, ceiling: Duration) {
        self.ceiling = ceiling.clamp(Duration::from_millis(40), CEILING);
        self.base = self.base.min(self.ceiling);
    }
    /// The delay aimed for: the base plus the latest any packet arrived
    /// in the last few seconds, up to the ceiling.
    pub fn target(&self) -> Duration {
        let base = self.base.as_secs_f64();
        Duration::from_secs_f64(
            (base + self.transit.depth()).clamp(base, self.ceiling.as_secs_f64().max(base)),
        )
    }
    fn frame(&self) -> f64 {
        self.size.duration().as_secs_f64()
    }
    /// The most a packet may lag the fastest transit and still play, with
    /// a frame's slack, as pulls come a frame apart.
    fn limit(&self) -> f64 {
        self.ceiling.as_secs_f64() + self.frame()
    }
    fn seconds(&self, media: i64) -> f64 {
        media as f64 / f64::from(RATE)
    }
    /// Queue a voice payload. With `red` (this device declared `voice.red`)
    /// a RED payload's current frame is queued, and its copy of the frame
    /// before fills that frame's place if it is missing and still to play.
    /// A RED copy never replaces a packet that came, and a frame whose turn
    /// has passed is never queued again, so nothing plays twice.
    pub fn receive(&mut self, seq: u64, timestamp: u32, payload: &[u8], now: Instant, red: bool) {
        use crate::protection::{Payload, red_unpack};
        let (previous, current) = match red.then(|| red_unpack(payload)) {
            None | Some(Payload::Plain(_)) => (None, payload),
            Some(Payload::Red(previous, current)) => (Some(previous), current),
            Some(Payload::Malformed) => return,
        };
        self.push(seq, timestamp, current.to_vec(), now);
        let Some(previous) = previous.filter(|p| !p.is_empty() && p.len() <= 1120) else {
            return;
        };
        let (Some(seq), Some((stamp, media))) = (seq.checked_sub(1), self.last) else {
            return;
        };
        if stamp != timestamp || self.next.is_some_and(|next| seq < next) {
            return;
        }
        let samples = self.size.samples();
        self.queued.entry(seq).or_insert(Queued {
            stamp: timestamp.wrapping_sub(samples as u32),
            media: media - samples as i64,
            packet: previous.to_vec(),
            redundant: true,
        });
    }
    pub fn push(&mut self, seq: u64, timestamp: u32, packet: Vec<u8>, now: Instant) {
        if packet.is_empty() || packet.len() > 1120 {
            return;
        }
        let origin = *self.origin.get_or_insert(now);
        let media = self.last.map_or(i64::from(timestamp), |(stamp, media)| {
            media + i64::from(timestamp.wrapping_sub(stamp) as i32)
        });
        self.last = Some((timestamp, media));
        let transit = now.saturating_duration_since(origin).as_secs_f64() - self.seconds(media);
        let per_second = 1000 / self.size.duration().as_millis() as usize;
        let late = self.next.is_some_and(|n| seq < n);
        let limit = self.transit.floor() + self.limit();
        if self.transit.buckets.is_empty() {
            self.transit.observe(transit, per_second);
        } else if transit > limit && !late {
            // Later than playout ever waits, yet still to come: the path
            // stalled for long, or the sender's clock paused (older
            // clients pause it between pushes to talk). Measure afresh.
            self.transit = Transit::default();
            self.transit.observe(transit, per_second);
            self.offset = None;
        } else {
            self.transit.observe(transit.min(limit), per_second);
        }
        if late {
            self.discarded += 1;
            return;
        }
        let queued = self.queued.entry(seq).or_insert(Queued {
            stamp: timestamp,
            media,
            packet: Vec::new(),
            redundant: true,
        });
        // The packet itself is preferred to a copy that came first.
        if queued.redundant {
            *queued = Queued {
                stamp: timestamp,
                media,
                packet,
                redundant: false,
            };
        }
        // Only a sender far ahead of the clock fills this.
        while self.queued.len()
            > 4 * (CEILING.as_millis() / self.size.duration().as_millis()) as usize
        {
            self.queued.pop_first();
            self.discarded += 1;
        }
    }
    /// Start playing the oldest packet held once its time comes, past any
    /// later than the ceiling allows.
    fn begin(&mut self, now: f64) -> bool {
        let floor = self.transit.floor();
        let ceiling = self.limit();
        while let Some((_, q)) = self.queued.first_key_value()
            && now - self.seconds(q.media) - floor > ceiling
        {
            self.queued.pop_first();
            self.discarded += 1;
        }
        let Some((&seq, q)) = self.queued.first_key_value() else {
            return false;
        };
        let offset = floor + self.target().as_secs_f64();
        let late = now - self.seconds(q.media);
        if late + 1e-6 < offset {
            return false;
        }
        self.offset = Some(offset.max(late));
        self.next = Some(seq);
        self.media = q.media;
        true
    }
    /// The next packet held is not where the one playing leads: a new talk
    /// spurt, or the sender's clock moved.
    fn new_spurt(&self, next: u64) -> bool {
        let samples = self.size.samples() as i64;
        self.queued.range(next..).next().is_some_and(|(&seq, q)| {
            let expected = self.media + (seq - next) as i64 * samples;
            (q.media - expected).abs() > samples / 2
        })
    }
    fn advance(&mut self, frames: u64) {
        if let Some(next) = &mut self.next {
            *next += frames;
        }
        self.media += frames as i64 * self.size.samples() as i64;
    }
    /// Concealment for one frame: from the next packet's redundancy where
    /// there is one, fading to silence after `CONCEAL`. After quiet sound,
    /// such as the end of a talk spurt, silence is concealment enough.
    fn conceal(&mut self, out: &mut [f32], fec: Option<u64>) -> opus::Result<usize> {
        self.missing += 1;
        if (fec.is_none() && self.quiet)
            || self.missing as f64 * self.frame() > CONCEAL.as_secs_f64()
        {
            return Ok(0);
        }
        self.concealed += 1;
        match fec.and_then(|seq| self.queued.get(&seq)) {
            Some(q) => {
                if has_fec(&q.packet) {
                    self.fec_recovered += 1;
                }
                self.decoder.decode_float(&q.packet, out, true)
            }
            None => self.decoder.decode_float(&[], out, false),
        }
    }
    fn quiet(pcm: &[f32]) -> bool {
        let energy: f32 = pcm.iter().map(|s| s * s).sum();
        energy < QUIET * QUIET * pcm.len().max(1) as f32
    }
    pub fn pull(&mut self, now: Instant, out: &mut [f32]) -> opus::Result<usize> {
        out.fill(0.);
        let Some(origin) = self.origin else {
            return Ok(0);
        };
        if out.len() != self.size.samples() * self.channels {
            return Ok(0);
        }
        let now_s = now.saturating_duration_since(origin).as_secs_f64();
        // A new talk spurt, or faster packets than any before showing the
        // delay is past the ceiling: start over on a new schedule.
        if self
            .offset
            .is_some_and(|offset| offset - self.transit.floor() > self.limit())
            || (self.offset.is_some() && self.next.is_some_and(|next| self.new_spurt(next)))
        {
            self.offset = None;
        }
        if self.offset.is_none() && !self.begin(now_s) {
            return Ok(0);
        }
        let (Some(next), Some(offset)) = (self.next, self.offset) else {
            return Ok(0);
        };
        let frame = self.frame();
        let floor = self.transit.floor();
        let delay = offset - floor;
        let target = self.target().as_secs_f64();
        let ceiling = self.ceiling.as_secs_f64();
        self.since += 1;
        if self.queued.contains_key(&next) {
            // Deepen the queue toward the target in quiet sound.
            if self.quiet && self.since > 2 && delay <= target - 1.5 * frame {
                self.offset = Some(offset + frame);
                self.stretched += 1;
                self.since = 0;
                return self.decoder.decode_float(&[], out, false);
            }
            let q = self.queued.remove(&next).unwrap();
            self.red_recovered += u64::from(q.redundant);
            let n = self.decoder.decode_float(&q.packet, out, false)?;
            self.played = Some((q.stamp, now));
            self.missing = 0;
            self.advance(1);
            self.quiet = Self::quiet(&out[..n * self.channels]);
            // Shorten the queue toward the target: merge this frame into
            // the next, in quiet sound, or now and then if far behind.
            let excess = delay - target;
            if excess >= 1.5 * frame
                && self.since > 1
                && (self.quiet
                    || (excess >= LOUD_EXCESS.as_secs_f64()
                        && self.since as f64 * frame >= LOUD_GAP.as_secs_f64()))
                && !self.new_spurt(next + 1)
                && let Some(q) = self.queued.remove(&(next + 1))
            {
                self.red_recovered += u64::from(q.redundant);
                let mut second = [0.; 960];
                let second = &mut second[..out.len()];
                if self.decoder.decode_float(&q.packet, second, false)? == n {
                    let len = out.len() as f32;
                    for (i, (a, b)) in out.iter_mut().zip(second.iter()).enumerate() {
                        let w = i as f32 / len;
                        *a = *a * (1. - w) + b * w;
                    }
                }
                self.played = Some((q.stamp, now));
                self.quiet = self.quiet && Self::quiet(second);
                self.advance(1);
                self.offset = Some(offset - frame);
                self.dropped += 1;
                self.since = 0;
            }
            return Ok(n);
        }
        let later = self.queued.range(next..).next().map(|(&seq, _)| seq);
        match later {
            // Nothing held: the sender paused, or the path stalled. Wait
            // for what may still come, up to the ceiling.
            None if delay + frame > ceiling => {
                self.offset = None;
                Ok(0)
            }
            None => {
                self.offset = Some(offset + frame);
                self.stretched += 1;
                self.since = 0;
                self.conceal(out, None)
            }
            // Packets this late arrived recently: wait for this one too.
            Some(_) if self.transit.depth() > delay && delay + frame <= ceiling => {
                self.offset = Some(offset + frame);
                self.stretched += 1;
                self.since = 0;
                self.conceal(out, None)
            }
            // Lost. Skip further lost packets while that leaves the target.
            Some(seq) => {
                let n = self.conceal(out, Some(next + 1).filter(|&s| s == seq))?;
                let skip = (((delay - target) / frame).floor().max(0.) as u64).min(seq - next - 1);
                self.advance(1 + skip);
                self.offset = Some(offset - skip as f64 * frame);
                Ok(n)
            }
        }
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
mod playout_traces;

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

    /// Packets of a speech-like tone at `loss` percent carrying in-band FEC.
    fn with_fec(size: FrameSize, loss: i32) -> usize {
        let mut encoder = VoiceEncoder::new(size, 48_000).unwrap();
        encoder.loss(loss);
        let samples = size.samples();
        (0..200)
            .filter(|frame| {
                let level = if frame * samples / 9600 % 2 == 0 {
                    1.
                } else {
                    0.5
                };
                let pcm: Vec<f32> = (0..samples)
                    .map(|i| ((frame * samples + i) as f32 * 0.05).sin() * 0.3 * level)
                    .collect();
                let mut out = [0; 512];
                let n = encoder.encode(&pcm, &mut out).unwrap();
                super::has_fec(&out[..n])
            })
            .count()
    }

    #[test]
    fn only_10_ms_packets_can_carry_in_band_fec() {
        // FEC is on at both lengths, but 5 ms packets are always CELT.
        assert_eq!(with_fec(FrameSize::Five, 15), 0);
        // Hybrid 10 ms packets carry it in every other packet.
        let ten = with_fec(FrameSize::Ten, 15);
        assert!((80..=100).contains(&ten), "{ten}");
    }

    #[test]
    fn red_payloads_are_read_only_when_declared() -> opus::Result<()> {
        let start = Instant::now();
        let (first, second) = (packet(), packet());
        let red = crate::protection::red_pack(&first, &second).unwrap();
        // Undeclared: the payload is queued as it is (and would not decode).
        let mut playout = Playout::new(FrameSize::Ten, false)?;
        playout.receive(1, 480, &red, start, false);
        assert_eq!(playout.queued.len(), 1);
        assert_eq!(playout.queued[&1].packet, red);
        // Declared: the frame and its predecessor, in their places.
        let mut playout = Playout::new(FrameSize::Ten, false)?;
        playout.receive(1, 480, &red, start, true);
        assert_eq!(playout.queued.len(), 2);
        assert_eq!(
            (playout.queued[&0].stamp, playout.queued[&0].redundant),
            (0, true)
        );
        assert_eq!(playout.queued[&0].packet, first);
        assert_eq!(playout.queued[&1].packet, second);
        // The packet itself replaces its copy; a later copy changes nothing.
        playout.receive(0, 0, &first, start, true);
        assert!(!playout.queued[&0].redundant);
        // Malformed RED plays nothing.
        let mut playout = Playout::new(FrameSize::Ten, false)?;
        playout.receive(5, 2400, &red[..7], start, true);
        assert!(playout.queued.is_empty());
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
        // target above the base, up to the ceiling.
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
        assert!(playout.target() <= super::CEILING);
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
