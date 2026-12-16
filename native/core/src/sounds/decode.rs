//! Decode only local sound-pack clips. Keep the playback queue at 48 kHz stereo.
use symphonia::core::{
    codecs::audio::well_known::CODEC_ID_OPUS,
    formats::{TrackType, probe::Hint},
    io::MediaSourceStream,
};

const SECONDS: usize = 10;
const RATE: usize = 48000;
pub(super) fn decode(bytes: Vec<u8>) -> Option<Vec<f32>> {
    decode_for(bytes, SECONDS)
}

/// Decodes up to `seconds` of sound to 48 kHz stereo; None past that, or
/// for anything that is not sound.
pub(super) fn decode_for(bytes: Vec<u8>, seconds: usize) -> Option<Vec<f32>> {
    let input = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let mut reader = symphonia::default::get_probe()
        .probe(&Hint::new(), input, Default::default(), Default::default())
        .ok()?;
    let track = reader.default_track(TrackType::Audio)?;
    let id = track.id;
    let params = track.codec_params.as_ref()?.audio()?;
    let mut out = Vec::new();
    let mut packet_count = 0;
    let mut opus = if params.codec == CODEC_ID_OPUS {
        if params.channels.as_ref()?.count() > 2 {
            return None;
        }
        Some(opus::Decoder::new(48000, opus::Channels::Stereo).ok()?)
    } else {
        None
    };
    let mut decoder = if opus.is_some() {
        None
    } else {
        Some(
            symphonia::default::get_codecs()
                .make_audio_decoder(params, &Default::default())
                .ok()?,
        )
    };
    let mut frame = Vec::new();
    while let Some(packet) = reader.next_packet().ok()? {
        packet_count += 1;
        if packet_count > 8192.max(seconds * 100) {
            return None;
        }
        if packet.track_id != id {
            continue;
        }
        if let Some(opus) = opus.as_mut() {
            frame.resize(5760 * 2, 0.);
            let n = opus.decode_float(&packet.data, &mut frame, false).ok()?;
            out.extend_from_slice(&frame[..n * 2]);
        } else {
            let audio = decoder.as_mut()?.decode(&packet).ok()?;
            let rate = audio.spec().rate() as usize;
            let channels = audio.spec().channels().count();
            if !(8000..=192000).contains(&rate)
                || !(1..=2).contains(&channels)
                || audio.frames() > rate * seconds
            {
                return None;
            }
            frame.resize(audio.samples_interleaved(), 0.);
            audio.copy_to_slice_interleaved(&mut frame);
            for i in 0..audio.frames() * RATE / rate {
                let pos = i * rate;
                let a = pos / RATE;
                let b = (a + 1).min(audio.frames() - 1);
                let f = (pos % RATE) as f32 / RATE as f32;
                for c in [0, channels - 1] {
                    out.push(frame[a * channels + c] * (1. - f) + frame[b * channels + c] * f);
                }
            }
        }
        if out.len() > RATE * seconds * 2 {
            return None;
        }
    }
    (!out.is_empty() && out.iter().all(|v| v.is_finite())).then_some(out)
}

/// A sound decoded as it plays (sound attachments, 1.0.0's `<audio>` with
/// no length limit): only the file and a little decoded sound ahead are
/// held, so memory stays bounded however long it runs.
pub(super) struct Streaming {
    reader: Box<dyn symphonia::core::formats::FormatReader + 'static>,
    track: u32,
    opus: Option<opus::Decoder>,
    decoder: Option<Box<dyn symphonia::core::codecs::audio::AudioDecoder>>,
    time_base: Option<symphonia::core::units::TimeBase>,
    /// Frames in all at 48 kHz, when the file says.
    pub length: Option<u64>,
    frame: Vec<f32>,
    ended: bool,
}

impl Streaming {
    pub(super) fn new(bytes: Vec<u8>) -> Option<Self> {
        let input =
            MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
        let reader = symphonia::default::get_probe()
            .probe(&Hint::new(), input, Default::default(), Default::default())
            .ok()?;
        let track = reader.default_track(TrackType::Audio)?;
        let id = track.id;
        let time_base = track.time_base;
        let params = track.codec_params.as_ref()?.audio()?.clone();
        let length = match (time_base, track.duration) {
            (Some(base), Some(d)) => base
                .calc_duration(d)
                .map(|t| (t.as_secs_f64().max(0.) * RATE as f64) as u64),
            _ => track.num_frames.and_then(|n| {
                let rate = params.sample_rate? as u64;
                (rate > 0).then(|| n * RATE as u64 / rate)
            }),
        };
        let (opus, decoder) = if params.codec == CODEC_ID_OPUS {
            if params.channels.as_ref()?.count() > 2 {
                return None;
            }
            (
                Some(opus::Decoder::new(48000, opus::Channels::Stereo).ok()?),
                None,
            )
        } else {
            (
                None,
                Some(
                    symphonia::default::get_codecs()
                        .make_audio_decoder(&params, &Default::default())
                        .ok()?,
                ),
            )
        };
        Some(Self {
            reader,
            track: id,
            opus,
            decoder,
            time_base,
            length,
            frame: Vec::new(),
            ended: false,
        })
    }

    /// Adds the next packet's sound to `out` at 48 kHz stereo. False at the
    /// end, or when the rest cannot be decoded.
    pub(super) fn next(&mut self, out: &mut std::collections::VecDeque<f32>) -> bool {
        while !self.ended {
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                _ => {
                    self.ended = true;
                    break;
                }
            };
            if packet.track_id != self.track {
                continue;
            }
            if let Some(opus) = self.opus.as_mut() {
                self.frame.resize(5760 * 2, 0.);
                let Ok(n) = opus.decode_float(&packet.data, &mut self.frame, false) else {
                    self.ended = true;
                    break;
                };
                out.extend(self.frame[..n * 2].iter().map(|v| finite(*v)));
                return true;
            }
            let Some(decoder) = self.decoder.as_mut() else {
                self.ended = true;
                break;
            };
            let audio = match decoder.decode(&packet) {
                Ok(a) => a,
                // A damaged packet is skipped, as players do.
                Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
                Err(_) => {
                    self.ended = true;
                    break;
                }
            };
            let rate = audio.spec().rate() as usize;
            let channels = audio.spec().channels().count();
            if !(8000..=192000).contains(&rate) || !(1..=2).contains(&channels) {
                self.ended = true;
                break;
            }
            if audio.frames() == 0 {
                continue;
            }
            self.frame.resize(audio.samples_interleaved(), 0.);
            audio.copy_to_slice_interleaved(&mut self.frame);
            let frames = audio.frames();
            for i in 0..frames * RATE / rate {
                let pos = i * rate;
                let a = pos / RATE;
                let b = (a + 1).min(frames - 1);
                let f = (pos % RATE) as f32 / RATE as f32;
                for c in [0, channels - 1] {
                    out.push_back(finite(
                        self.frame[a * channels + c] * (1. - f) + self.frame[b * channels + c] * f,
                    ));
                }
            }
            return true;
        }
        false
    }

    /// Moves to `frame` (48 kHz); the frame it reached, if it could.
    pub(super) fn seek(&mut self, frame: u64) -> Option<u64> {
        use symphonia::core::formats::{SeekMode, SeekTo};
        let time = symphonia::core::units::Time::from_millis_u64(frame * 1000 / RATE as u64);
        let to = self
            .reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track),
                },
            )
            .ok()?;
        if let Some(d) = self.decoder.as_mut() {
            d.reset();
        }
        if let Some(o) = self.opus.as_mut() {
            let _ = o.reset_state();
        }
        self.ended = false;
        let at = self
            .time_base
            .and_then(|b| b.calc_time(to.actual_ts))
            .map_or(frame, |t| (t.as_secs_f64().max(0.) * RATE as f64) as u64);
        Some(at)
    }
}

/// Noise from a damaged file is never passed on as NaN or infinity.
fn finite(v: f32) -> f32 {
    if v.is_finite() { v.clamp(-1., 1.) } else { 0. }
}

pub(super) fn tones(hz: &[u16]) -> Vec<f32> {
    let mut samples = Vec::with_capacity(hz.len() * 9600);
    for freq in hz {
        for n in 0..4800 {
            let gain = (n.min(4800 - n) as f32 / 480.).min(1.);
            let sample =
                (std::f32::consts::TAU * *freq as f32 * n as f32 / 48000.).sin() * gain * 0.18;
            samples.extend([sample, sample]);
        }
    }
    samples
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mono_wav_and_invalid_input() {
        let mut wav=b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x04\0\0\0".to_vec();
        wav.extend([0, 0, 0, 64]);
        assert_eq!(
            decode(wav).unwrap(),
            [0., 0., 0.25, 0.25, 0.5, 0.5, 0.5, 0.5]
        );
        assert!(decode(vec![0; 50]).is_none());
    }

    /// A mono 24 kHz WAV of `frames` frames, each sample its index.
    fn wav(frames: u32) -> Vec<u8> {
        let data = frames * 2;
        let mut w = b"RIFF".to_vec();
        w.extend((36 + data).to_le_bytes());
        w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        w.extend(24000u32.to_le_bytes());
        w.extend(48000u32.to_le_bytes());
        w.extend(b"\x02\0\x10\0data");
        w.extend(data.to_le_bytes());
        for i in 0..frames {
            w.extend(((i % 30000) as i16).to_le_bytes());
        }
        w
    }

    #[test]
    fn streams_long_sound_in_bounded_pieces() {
        // Ten minutes at 24 kHz: past 1.0.0's nothing and the old 5-minute cut.
        let frames = 24000 * 600;
        let mut s = Streaming::new(wav(frames)).unwrap();
        assert_eq!(s.length, Some(48000 * 600));
        let mut out = std::collections::VecDeque::new();
        let mut most = 0;
        let mut total = 0;
        while s.next(&mut out) {
            most = most.max(out.len());
            total += out.len();
            out.clear();
        }
        // Each piece is one packet: a few thousand samples, never the file.
        assert!(most < 48000, "{most}");
        assert_eq!(total, 48000 * 600 * 2);
        // Seeking to five minutes and on plays from there.
        let at = s.seek(48000 * 300).unwrap();
        assert!(at.abs_diff(48000 * 300) < 48000, "{at}");
        assert!(s.next(&mut out));
        assert!(!out.is_empty());
    }

    #[test]
    fn rubbish_does_not_stream() {
        assert!(Streaming::new(vec![0; 50]).is_none());
        assert!(Streaming::new(b"RIFF\0\0\0\0WAVE".to_vec()).is_none());
    }
}
