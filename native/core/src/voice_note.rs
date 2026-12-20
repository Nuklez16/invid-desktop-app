//! Voice notes for direct messages: recorded from the microphone and
//! encoded as Ogg Opus, as the website's recorder sends them.
//!
//! The website stops by itself at two minutes, refuses takes under a second,
//! shows a level of min(1, RMS × 3) read every 100 ms, and sends a waveform
//! of 64 bars from 0 to 100 made from those readings. This does the same.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};

/// The longest take: recording stops by itself here.
pub const MAX_SECONDS: f64 = 120.0;
/// The shortest take worth sending; the caller decides what to do with less.
pub const MIN_SECONDS: f64 = 1.0;
/// The type a voice note is sent as.
pub const MIME: &str = "audio/ogg";
/// The file extension a voice note is sent with.
pub const EXTENSION: &str = "ogg";

const RATE: usize = 48_000;
/// 20 ms at 48 kHz.
const FRAME: usize = 960;
const BITRATE: i32 = 32_000;
/// libopus's lookahead at 48 kHz, should the encoder not say.
const PRE_SKIP: usize = 312;
const BARS: usize = 64;
/// One level reading: 100 ms at 48 kHz.
const WINDOW: usize = RATE / 10;
const LIMIT: usize = MAX_SECONDS as usize * RATE;
const SERIAL: u32 = 0x696e_7664;
/// Packets on one Ogg page at most (a second of sound).
const PAGE_PACKETS: usize = 50;

/// Why recording could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordError {
    /// No microphone, or not the one asked for.
    NoDevice,
    /// The microphone would not open.
    Failed,
}

/// A finished take, ready to upload.
#[derive(Clone)]
pub struct Recording {
    /// The Ogg Opus file.
    pub ogg: Vec<u8>,
    /// Its length in seconds.
    pub seconds: f64,
    /// 64 bars from 0 to 100, as the website shows them.
    pub waveform: Vec<u8>,
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recording")
            .field("bytes", &self.ogg.len())
            .field("seconds", &self.seconds)
            .field("waveform", &self.waveform)
            .finish()
    }
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Dropped rather than finished: nothing is encoded.
    discard: AtomicBool,
    /// f32 bits of the latest reading.
    level: AtomicU32,
    samples: AtomicU64,
    at_limit: AtomicBool,
    failed: AtomicBool,
}

/// A take in progress. Dropping it stops capture and discards the take.
pub struct Recorder {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<Option<Recording>>>,
}

impl Recorder {
    /// Start capturing from `input` (an invid_devices endpoint id; "" = system default) on its own thread.
    pub fn start(input: String) -> Result<Recorder, RecordError> {
        // A list that cannot be read is no reason not to try.
        if let Ok(endpoints) = invid_devices::endpoints() {
            let mut inputs = endpoints.iter().filter(|e| e.capture);
            let found = if input.is_empty() {
                inputs.next().is_some()
            } else {
                inputs.any(|e| e.id == input)
            };
            if !found {
                return Err(RecordError::NoDevice);
            }
        }
        let shared = Arc::new(Shared::default());
        let flag = shared.clone();
        let stream = invid_devices::Stream::start(input, true, move |_| {
            flag.failed.store(true, Relaxed);
        })
        .map_err(|_| RecordError::Failed)?;
        stream.authorise(true);
        let worker = shared.clone();
        let thread = std::thread::Builder::new()
            .name("invid-voice-note".into())
            .spawn(move || capture(&worker, stream))
            .map_err(|_| RecordError::Failed)?;
        Ok(Recorder {
            shared,
            thread: Some(thread),
        })
    }

    /// 0..=1, the latest 100 ms reading.
    pub fn level(&self) -> f32 {
        f32::from_bits(self.shared.level.load(Relaxed))
    }

    /// Seconds captured so far.
    pub fn elapsed(&self) -> f64 {
        self.shared.samples.load(Relaxed) as f64 / RATE as f64
    }

    /// Reached MAX_SECONDS and stopped capturing by itself.
    pub fn at_limit(&self) -> bool {
        self.shared.at_limit.load(Relaxed)
    }

    /// The device failed or vanished.
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Relaxed)
    }

    /// Stop and encode. None if it failed or nothing was captured. Takes
    /// under MIN_SECONDS still come back; refusing them is the caller's.
    /// Blocks while the capture thread encodes (well under a second for a
    /// full two minutes in a release build).
    pub fn finish(mut self) -> Option<Recording> {
        self.shared.stop.store(true, Relaxed);
        self.thread.take()?.join().ok().flatten()
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared.discard.store(true, Relaxed);
        self.shared.stop.store(true, Relaxed);
    }
}

/// The capture thread: gathers mono 48 kHz sound and its 100 ms levels until
/// stopped, then encodes unless discarded.
fn capture(shared: &Shared, stream: invid_devices::Stream) -> Option<Recording> {
    let mut stream = Some(stream);
    let mut samples: Vec<f32> = Vec::with_capacity(RATE * 10);
    let mut levels = Vec::new();
    let mut square = 0f64;
    let mut counted = 0;
    while !shared.stop.load(Relaxed) {
        let Some(s) = stream.as_ref() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        if !s.current(1) {
            shared.failed.store(true, Relaxed);
            stream = None;
            continue;
        }
        let Some((era, block)) = s.read() else {
            std::thread::sleep(Duration::from_millis(2));
            continue;
        };
        if !s.current(era) {
            continue;
        }
        let room = LIMIT - samples.len();
        let block = &block[..block.len().min(room)];
        for &v in block {
            let v = if v.is_finite() { v.clamp(-1., 1.) } else { 0. };
            samples.push(v);
            square += f64::from(v * v);
            counted += 1;
            if counted == WINDOW {
                let level = ((square / WINDOW as f64).sqrt() as f32 * 3.).min(1.);
                levels.push(level);
                shared.level.store(level.to_bits(), Relaxed);
                square = 0.;
                counted = 0;
            }
        }
        shared.samples.store(samples.len() as u64, Relaxed);
        if samples.len() >= LIMIT {
            shared.at_limit.store(true, Relaxed);
            shared.level.store(0f32.to_bits(), Relaxed);
            stream = None;
        }
    }
    drop(stream);
    if shared.discard.load(Relaxed) || shared.failed.load(Relaxed) || samples.is_empty() {
        return None;
    }
    Some(Recording {
        ogg: encode(&samples)?,
        seconds: samples.len() as f64 / RATE as f64,
        waveform: waveform(&levels),
    })
}

/// Encode 48 kHz mono samples as Ogg Opus (public so it can be tested without a microphone).
/// None for no samples at all, or should the encoder fail; any other
/// length, however short, makes a whole file.
pub fn encode(samples: &[f32]) -> Option<Vec<u8>> {
    if samples.is_empty() {
        return None;
    }
    let mut encoder =
        opus::Encoder::new(RATE as u32, opus::Channels::Mono, opus::Application::Voip).ok()?;
    encoder.set_bitrate(opus::Bitrate::Bits(BITRATE)).ok()?;
    encoder.set_signal(opus::Signal::Voice).ok()?;
    let pre_skip = encoder
        .get_lookahead()
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= u16::MAX as usize)
        .unwrap_or(PRE_SKIP);
    let mut ogg = Ogg::default();
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1);
    head.push(1);
    head.extend_from_slice(&(pre_skip as u16).to_le_bytes());
    head.extend_from_slice(&(RATE as u32).to_le_bytes());
    head.extend_from_slice(&0i16.to_le_bytes());
    head.push(0);
    ogg.packet(&head);
    ogg.flush(0, BOS);
    let mut tags = Vec::new();
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&5u32.to_le_bytes());
    tags.extend_from_slice(b"invid");
    tags.extend_from_slice(&0u32.to_le_bytes());
    ogg.packet(&tags);
    ogg.flush(0, 0);
    // Enough frames that the decoder, after skipping pre_skip, has them all.
    let end = (samples.len() + pre_skip) as u64;
    let frames = (samples.len() + pre_skip).div_ceil(FRAME);
    let mut pcm = [0f32; FRAME];
    let mut packet = [0u8; 4000];
    for k in 0..frames {
        let from = (k * FRAME).min(samples.len());
        let to = ((k + 1) * FRAME).min(samples.len());
        pcm.fill(0.);
        pcm[..to - from].copy_from_slice(&samples[from..to]);
        let n = encoder.encode_float(&pcm, &mut packet).ok()?;
        ogg.packet(&packet[..n]);
        let granule = (((k + 1) * FRAME) as u64).min(end);
        if k + 1 == frames {
            ogg.flush(granule, EOS);
        } else if ogg.packets == PAGE_PACKETS || ogg.lacing.len() > 255 - 17 {
            ogg.flush(granule, 0);
        }
    }
    Some(ogg.out)
}

const BOS: u8 = 2;
const EOS: u8 = 4;

/// An Ogg stream of one logical bitstream whose packets never span pages.
#[derive(Default)]
struct Ogg {
    out: Vec<u8>,
    sequence: u32,
    lacing: Vec<u8>,
    body: Vec<u8>,
    packets: usize,
}

impl Ogg {
    fn packet(&mut self, data: &[u8]) {
        // A packet that is a whole number of 255s ends with a 0 lace.
        self.lacing
            .extend(std::iter::repeat_n(255, data.len() / 255));
        self.lacing.push((data.len() % 255) as u8);
        self.body.extend_from_slice(data);
        self.packets += 1;
    }

    fn flush(&mut self, granule: u64, flags: u8) {
        let start = self.out.len();
        self.out.extend_from_slice(b"OggS");
        self.out.push(0);
        self.out.push(flags);
        self.out.extend_from_slice(&granule.to_le_bytes());
        self.out.extend_from_slice(&SERIAL.to_le_bytes());
        self.out.extend_from_slice(&self.sequence.to_le_bytes());
        self.out.extend_from_slice(&[0; 4]);
        self.out.push(self.lacing.len() as u8);
        self.out.extend_from_slice(&self.lacing);
        self.out.extend_from_slice(&self.body);
        let crc = crc(&self.out[start..]);
        self.out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
        self.sequence += 1;
        self.lacing.clear();
        self.body.clear();
        self.packets = 0;
    }
}

const CRC: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            r = if r & 0x8000_0000 != 0 {
                (r << 1) ^ 0x04c1_1db7
            } else {
                r << 1
            };
            bit += 1;
        }
        table[i] = r;
        i += 1;
    }
    table
};

/// Ogg's CRC-32: polynomial 0x04c11db7, unreflected, starting from 0.
fn crc(data: &[u8]) -> u32 {
    data.iter()
        .fold(0, |c, &b| (c << 8) ^ CRC[((c >> 24) as u8 ^ b) as usize])
}

/// The 64-bar waveform from 100 ms levels.
/// Each bar is the loudest reading in its share of the take (fewer readings
/// than bars repeat), scaled so the loudest bar is 100; silence is all 0.
pub fn waveform(levels: &[f32]) -> Vec<u8> {
    let n = levels.len();
    if n == 0 {
        return vec![0; BARS];
    }
    let bars: Vec<f32> = (0..BARS)
        .map(|i| {
            let from = i * n / BARS;
            let to = ((i + 1) * n / BARS).max(from + 1).min(n);
            levels[from..to]
                .iter()
                .map(|v| if v.is_finite() { v.max(0.) } else { 0. })
                .fold(0., f32::max)
        })
        .collect();
    let peak = bars.iter().copied().fold(0., f32::max);
    if peak <= 0. {
        return vec![0; BARS];
    }
    bars.iter()
        .map(|v| (v / peak * 100.).round().clamp(0., 100.) as u8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use symphonia::core::{
        codecs::audio::well_known::CODEC_ID_OPUS,
        formats::{TrackType, probe::Hint},
        io::MediaSourceStream,
    };

    fn sine(seconds: f64) -> Vec<f32> {
        (0..(seconds * RATE as f64) as usize)
            .map(|i| (i as f32 * 440. * std::f32::consts::TAU / RATE as f32).sin() * 0.5)
            .collect()
    }

    /// Pages as (flags, granule, body), checking each page's CRC.
    fn pages(mut data: &[u8]) -> Vec<(u8, u64, Vec<u8>)> {
        let mut out = Vec::new();
        while !data.is_empty() {
            assert_eq!(&data[..4], b"OggS");
            assert_eq!(data[4], 0);
            let segments = data[26] as usize;
            let body: usize = data[27..27 + segments].iter().map(|&v| v as usize).sum();
            let len = 27 + segments + body;
            let mut page = data[..len].to_vec();
            let stored = u32::from_le_bytes(page[22..26].try_into().unwrap());
            page[22..26].fill(0);
            assert_eq!(crc(&page), stored, "page {} CRC", out.len());
            assert_eq!(u32::from_le_bytes(page[14..18].try_into().unwrap()), SERIAL);
            assert_eq!(
                u32::from_le_bytes(page[18..22].try_into().unwrap()),
                out.len() as u32
            );
            let granule = u64::from_le_bytes(page[6..14].try_into().unwrap());
            out.push((page[5], granule, page[27 + segments..].to_vec()));
            data = &data[len..];
        }
        out
    }

    /// Decodes with symphonia's Ogg reader and libopus, as sounds/decode.rs
    /// does, dropping the pre-skip and anything past the end granule.
    fn decode(bytes: Vec<u8>) -> Vec<f32> {
        let input =
            MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
        let mut reader = symphonia::default::get_probe()
            .probe(&Hint::new(), input, Default::default(), Default::default())
            .unwrap();
        let track = reader.default_track(TrackType::Audio).unwrap();
        let params = track.codec_params.as_ref().unwrap().audio().unwrap();
        assert_eq!(params.codec, CODEC_ID_OPUS);
        let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
        let mut out = Vec::new();
        let mut frame = vec![0f32; 5760];
        while let Ok(Some(packet)) = reader.next_packet() {
            let n = decoder
                .decode_float(&packet.data, &mut frame, false)
                .unwrap();
            out.extend_from_slice(&frame[..n]);
        }
        out
    }

    #[test]
    fn a_sine_survives_the_round_trip() {
        let ogg = encode(&sine(3.)).unwrap();
        let pages = pages(&ogg);
        let pre_skip = u16::from_le_bytes(pages[0].2[10..12].try_into().unwrap()) as usize;
        let end = pages.last().unwrap().1 as usize;
        assert_eq!(end, pre_skip + 3 * RATE);
        let decoded = decode(ogg);
        let audible = &decoded[pre_skip.min(decoded.len())..end.min(decoded.len())];
        let seconds = audible.len() as f64 / RATE as f64;
        assert!((seconds - 3.).abs() <= 0.06, "{seconds} s");
        let rms = (audible.iter().map(|v| v * v).sum::<f32>() / audible.len() as f32).sqrt();
        assert!(rms > 0.1, "rms {rms}");
    }

    #[test]
    fn the_pages_are_well_formed() {
        let ogg = encode(&sine(2.5)).unwrap();
        let pages = pages(&ogg);
        assert!(pages.len() >= 4);
        assert_eq!(pages[0].0, BOS);
        assert_eq!(&pages[0].2[..8], b"OpusHead");
        assert_eq!(pages[0].2.len(), 19);
        assert_eq!(pages[1].0, 0);
        assert_eq!(&pages[1].2[..8], b"OpusTags");
        assert_eq!(pages.last().unwrap().0, EOS);
        for page in &pages[1..pages.len() - 1] {
            assert_eq!(page.0, 0);
        }
        let granules: Vec<u64> = pages[2..].iter().map(|p| p.1).collect();
        assert!(granules.windows(2).all(|w| w[0] < w[1]));
        // Roughly 32 kbit/s plus framing.
        assert!(ogg.len() < 15_000, "{} bytes", ogg.len());
    }

    #[test]
    fn a_packet_of_255_bytes_ends_with_a_zero_lace() {
        let mut ogg = Ogg::default();
        ogg.packet(&[7; 255]);
        ogg.packet(&[8; 3]);
        assert_eq!(ogg.lacing, [255, 0, 3]);
        ogg.flush(0, EOS);
        assert_eq!(pages(&ogg.out)[0].2.len(), 258);
    }

    #[test]
    fn the_crc_matches_ogg() {
        // CRC-32/POSIX's check value without its final inversion.
        assert_eq!(crc(b""), 0);
        assert_eq!(crc(b"123456789"), 0x89a1_897f);
    }

    #[test]
    fn nothing_makes_no_file_and_a_little_makes_a_whole_one() {
        assert!(encode(&[]).is_none());
        let ogg = encode(&[0.25; 10]).unwrap();
        let pages = pages(&ogg);
        assert_eq!(pages.last().unwrap().0, EOS);
        let pre_skip = u16::from_le_bytes(pages[0].2[10..12].try_into().unwrap()) as u64;
        assert_eq!(pages.last().unwrap().1, pre_skip + 10);
        assert!(!decode(ogg).is_empty());
    }

    #[test]
    fn the_waveform_has_64_bars_up_to_100() {
        let levels: Vec<f32> = (0..300).map(|i| (i % 7) as f32 / 20.).collect();
        let bars = waveform(&levels);
        assert_eq!(bars.len(), 64);
        assert_eq!(*bars.iter().max().unwrap(), 100);
        assert_eq!(waveform(&[0.; 50]), vec![0; 64]);
        assert_eq!(waveform(&[]), vec![0; 64]);
        let short = waveform(&[0.1, 0.2]);
        assert_eq!(short.len(), 64);
        assert_eq!(&short[..32], &[50; 32]);
        assert_eq!(&short[32..], &[100; 32]);
        // More readings than bars: each bar is its bucket's loudest.
        let mut many = vec![0.1; 128];
        many[1] = 0.4;
        let bars = waveform(&many);
        assert_eq!(bars[0], 100);
        assert_eq!(bars[1], 25);
    }
}
