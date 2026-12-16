//! A video's AAC sound, decoded with symphonia as sound attachments are
//! (sounds/decode.rs), to 48 kHz stereo for the output device. The resampler
//! keeps its phase across packets so 44.1 kHz sound has no seams.
use super::limits::MAX_AUDIO_SAMPLE;
use super::mp4::{Entry, Track};
use std::collections::VecDeque;
use symphonia::core::{
    codecs::audio::{AudioCodecParameters, AudioDecoder, well_known::CODEC_ID_AAC},
    packet::PacketRef,
};

pub const RATE: u32 = 48_000;

pub struct Sound {
    decoder: Box<dyn AudioDecoder>,
    /// The next sample to decode.
    next: usize,
    /// Frames still to drop before the wanted time (seek and edit start).
    skip: u64,
    resampler: Resampler,
    scratch: Vec<f32>,
}

impl Sound {
    /// A decoder for the track's AAC; None for any other sound, or AAC
    /// symphonia does not take (HE-AAC, more than two channels).
    pub fn new(track: &Track) -> Option<Self> {
        let Entry::Aac {
            config,
            channels,
            rate,
        } = &track.entry
        else {
            return None;
        };
        // The container's numbers are only a hint (the config decides), but
        // numbers far out are a damaged file.
        if *channels > 8 || *rate != 0 && !(8_000..=96_000).contains(rate) {
            return None;
        }
        let mut params = AudioCodecParameters::new();
        params
            .for_codec(CODEC_ID_AAC)
            .with_extra_data(config.clone().into_boxed_slice());
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &Default::default())
            .ok()?;
        Some(Self {
            decoder,
            next: 0,
            skip: 0,
            resampler: Resampler::default(),
            scratch: Vec::new(),
        })
    }

    /// Moves to `seconds` of the movie: decoding starts a few packets early
    /// (AAC overlaps each frame with the last) and drops what comes before.
    pub fn seek(&mut self, track: &Track, seconds: f64) {
        let target = track.media_time(seconds.max(0.));
        let at = track
            .samples
            .partition_point(|s| s.pts <= target)
            .saturating_sub(1);
        let from = at.saturating_sub(2);
        self.next = from;
        let start = track.samples.get(from).map_or(target, |s| s.pts);
        let early = (target - start).max(0) as f64 / f64::from(track.timescale);
        self.skip = (early * f64::from(RATE)).round() as u64;
        // A movie that starts later than its sound (an empty edit) waits.
        self.decoder.reset();
        self.resampler = Resampler::default();
    }

    /// Adds the next packet's sound to `out` (interleaved 48 kHz stereo).
    /// False at the end of the track or when the rest cannot be decoded.
    pub fn next(&mut self, track: &Track, data: &[u8], out: &mut VecDeque<f32>) -> bool {
        // Damaged packets are skipped, as players do; many in a row end it.
        for _ in 0..32 {
            let Some(s) = track.samples.get(self.next) else {
                return false;
            };
            self.next += 1;
            if s.size as usize > MAX_AUDIO_SAMPLE {
                continue;
            }
            let Some(bytes) = usize::try_from(s.offset)
                .ok()
                .and_then(|at| data.get(at..at.checked_add(s.size as usize)?))
            else {
                return false;
            };
            let packet = PacketRef::new(0, s.pts.into(), 0u64.into(), bytes);
            let Ok(audio) = self.decoder.decode_ref(&packet) else {
                continue;
            };
            let rate = audio.spec().rate();
            let channels = audio.spec().channels().count();
            if !(8_000..=96_000).contains(&rate) || !(1..=2).contains(&channels) {
                return false;
            }
            if audio.frames() == 0 {
                continue;
            }
            self.scratch.resize(audio.samples_interleaved(), 0.);
            audio.copy_to_slice_interleaved(&mut self.scratch);
            let before = out.len();
            self.resampler.push(&self.scratch, channels, rate, out);
            // Drop what lies before the wanted time.
            let made = (out.len() - before) as u64 / 2;
            let drop = made.min(self.skip);
            if drop > 0 {
                out.drain(before..before + drop as usize * 2);
                self.skip -= drop;
            }
            return true;
        }
        false
    }
}

/// Linear resampling to 48 kHz stereo that carries its position and last
/// frame from one packet to the next.
#[derive(Default)]
struct Resampler {
    /// Position of the next output frame, in input frames after `last`
    /// (0 = at `last`), as a fraction of `RATE`.
    phase: u64,
    last: Option<[f32; 2]>,
    rate: u32,
}

impl Resampler {
    fn push(&mut self, input: &[f32], channels: usize, rate: u32, out: &mut VecDeque<f32>) {
        if rate != self.rate {
            *self = Self {
                rate,
                ..Self::default()
            };
        }
        let frame = |i: usize| -> [f32; 2] {
            let l = finite(input[i * channels]);
            let r = finite(input[i * channels + channels - 1]);
            [l, r]
        };
        let frames = input.len() / channels;
        if frames == 0 {
            return;
        }
        let whole = u64::from(RATE);
        if self.last.is_none() {
            // The first packet starts at its first frame.
            self.phase = whole;
        }
        if rate == RATE {
            for i in 0..frames {
                out.extend(frame(i));
            }
            self.last = Some(frame(frames - 1));
            return;
        }
        // Input frame k is `last` for k = 0, then input[k - 1].
        let at = |k: usize, last: Option<[f32; 2]>| -> [f32; 2] {
            match k {
                0 => last.unwrap_or(frame(0)),
                k => frame(k - 1),
            }
        };
        let step = u64::from(rate);
        let available = frames as u64;
        loop {
            let k = self.phase / whole;
            if k >= available {
                break;
            }
            let f = (self.phase % whole) as f32 / whole as f32;
            let (a, b) = (at(k as usize, self.last), at(k as usize + 1, self.last));
            out.extend([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
            self.phase += step;
        }
        self.phase -= available * whole;
        self.last = Some(frame(frames - 1));
    }
}

/// Noise from a damaged file is never passed on as NaN or infinity.
fn finite(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_without_seams() {
        // A 44.1 kHz ramp in packets of 1024 comes out as a smooth ramp at
        // 48 kHz with the right number of frames.
        let mut r = Resampler::default();
        let mut out = VecDeque::new();
        let total = 44_100;
        let ramp: Vec<f32> = (0..total).map(|i| i as f32 / total as f32).collect();
        for chunk in ramp.chunks(1024) {
            r.push(chunk, 1, 44_100, &mut out);
        }
        let frames = out.len() / 2;
        assert!(frames.abs_diff(48_000) <= 2, "{frames}");
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let step = 1. / 48_000.;
        for pair in left.windows(2).skip(1) {
            let d = pair[1] - pair[0];
            assert!((d - step).abs() < step * 0.2, "{d}");
        }
    }

    #[test]
    fn passes_48k_through_and_cleans() {
        let mut r = Resampler::default();
        let mut out = VecDeque::new();
        r.push(&[0.5, -0.5, f32::NAN, 2.], 2, 48_000, &mut out);
        assert_eq!(out, [0.5, -0.5, 0., 1.]);
    }
}
