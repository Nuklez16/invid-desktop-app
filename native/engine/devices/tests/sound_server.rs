//! Against a running sound server (PipeWire or PulseAudio), so ignored by
//! default: `cargo test -p invid-devices -- --ignored`. Plays a tone through
//! the default speakers and records it back from their monitor, both through
//! `Stream`, to check level, pitch and that blocks arrive every 5 ms.
#![cfg(target_os = "linux")]
use invid_devices::{Stream, endpoints};
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs a running sound server"]
fn lists_microphones_then_speakers() {
    let items = endpoints().expect("endpoints");
    assert!(items.iter().any(|e| e.capture) && items.iter().any(|e| !e.capture), "a microphone and speakers");
    let first_output = items.iter().position(|e| !e.capture).unwrap();
    assert!(items[first_output..].iter().all(|e| !e.capture), "microphones come first");
    assert!(items.iter().all(|e| !e.id.ends_with(".monitor")), "no monitors listed as microphones");
}

#[test]
#[ignore = "needs a running sound server"]
fn tone_round_trip() {
    let speakers = std::env::var("INVID_TEST_SINK").unwrap_or_default();
    let monitor = format!("{}.monitor", if speakers.is_empty() { "@DEFAULT_SINK@".into() } else { speakers.clone() });
    let output = Stream::start(speakers, false, |e| panic!("output failed: {e}")).unwrap();
    let input = Stream::start(monitor, true, |e| panic!("input failed: {e}")).unwrap();
    output.authorise(true);
    input.authorise(true);
    let (mut phase, mut blocks, mut heard) = (0f32, 0usize, Vec::new());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        // Keep the output queue topped up with 1 kHz at -6 dBFS.
        let mut pcm = [0f32; 480];
        for frame in pcm.chunks_exact_mut(2) {
            let s = 0.5 * (phase * std::f32::consts::TAU).sin();
            phase = (phase + 1000. / 48000.).fract();
            frame.fill(s);
        }
        output.write(pcm);
        while let Some((_, block)) = input.read() {
            blocks += 1;
            if start.elapsed() > Duration::from_secs(1) {
                heard.extend_from_slice(&block);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let seconds = start.elapsed().as_secs_f32();
    let rate = blocks as f32 / seconds;
    let rms = (heard.iter().map(|s| s * s).sum::<f32>() / heard.len().max(1) as f32).sqrt();
    let crossings = heard.windows(2).filter(|w| w[0] < 0. && w[1] >= 0.).count() as f32;
    let pitch = crossings / (heard.len() as f32 / 48000.);
    eprintln!("blocks/s {rate:.0}, rms {rms:.3}, pitch {pitch:.0} Hz");
    assert!((150. ..=230.).contains(&rate), "about 200 blocks a second, got {rate}");
    assert!(rms > 0.2, "the tone came back, rms {rms}");
    assert!((950. ..=1050.).contains(&pitch), "at 1 kHz, got {pitch}");
}

#[test]
#[ignore = "needs a running sound server and a stereo sink"]
fn stereo_capture_keeps_left_and_right_separate() {
    let speakers = std::env::var("INVID_TEST_SINK").expect("set INVID_TEST_SINK to a stereo sink");
    let input = Stream::start_with_stereo(format!("{speakers}.monitor"), true, true, |e| {
        panic!("input failed: {e}")
    })
    .unwrap();
    let output = Stream::start(speakers, false, |e| panic!("output failed: {e}")).unwrap();
    input.authorise(true);
    output.authorise(true);
    let mut phase = 0f32;
    let mut peaks = [0f32; 2];
    let mut blocks = 0;
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        let mut pcm = [0.; 480];
        for frame in pcm.chunks_exact_mut(2) {
            frame[1] = 0.5 * (phase * std::f32::consts::TAU).sin();
            phase = (phase + 1000. / 48000.).fract();
        }
        output.write(pcm);
        while let Some((_, block)) = input.read_stereo() {
            if start.elapsed() > Duration::from_secs(1) {
                blocks += 1;
                for (i, sample) in block.into_iter().enumerate() {
                    peaks[i % 2] = peaks[i % 2].max(sample.abs());
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        (150..230).contains(&blocks),
        "captured {blocks} blocks in a second"
    );
    assert!(peaks[1] > 0.2 && peaks[0] < 0.01, "channel peaks {peaks:?}");
}
