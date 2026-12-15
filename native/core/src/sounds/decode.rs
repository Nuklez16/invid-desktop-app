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
}
