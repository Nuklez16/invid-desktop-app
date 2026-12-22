//! Needs Cisco's OpenH264 binary, so ignored by default:
//! INVID_OPENH264=/path/libopenh264-2.7.0-linux64.8.so \
//!   cargo test --release -p invid-devices --test video_codec -- --ignored --test-threads=1
//! (one at a time: the presenter is installed once a process, and shared.)
//! Encodes test frames with the same library and checks what `Viewer`
//! presents: size, colour, nothing before a keyframe, recovery after a gap.
#![cfg(target_os = "linux")]
use invid_devices::video::{Presenter, Surface, Viewer, set_codec_library, set_presenter};
use openh264::{
    OpenH264API,
    encoder::{Encoder, EncoderConfig},
    formats::{RgbSliceU8, YUVBuffer},
};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct Recorder(Mutex<Vec<(u64, u32, u32, [u8; 4])>>);

/// The process's one presenter, emptied for the test calling.
fn recorder() -> Arc<Recorder> {
    static ONE: std::sync::OnceLock<Arc<Recorder>> = std::sync::OnceLock::new();
    let recorder = ONE
        .get_or_init(|| {
            let recorder = Arc::new(Recorder::default());
            set_presenter(recorder.clone());
            recorder
        })
        .clone();
    recorder.0.lock().unwrap().clear();
    recorder
}
impl Presenter for Recorder {
    fn place(&self, _: u64, _: Surface) {}
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>) {
        let middle = ((height / 2 * width + width / 2) * 4) as usize;
        self.0.lock().unwrap().push((id, width, height, bgra[middle..middle + 4].try_into().unwrap()));
    }
    fn close(&self, _: u64) {}
}

/// Access units with Windows' 5-byte header (width, height, fps), each
/// marked whether it is a keyframe.
fn stream(library: &str, frames: usize) -> Vec<(bool, Vec<u8>)> {
    let (w, h) = (320usize, 180usize);
    let api = OpenH264API::from_blob_path(library).unwrap();
    let mut encoder = Encoder::with_api_config(api, EncoderConfig::new()).unwrap();
    // Orange: BGR in the output reads (0x00, 0x80, 0xff) roughly.
    let rgb: Vec<u8> = (0..w * h).flat_map(|_| [255u8, 128, 0]).collect();
    let yuv = YUVBuffer::from_rgb_source(RgbSliceU8::new(&rgb, (w, h)));
    (0..frames)
        .map(|i| {
            if i == frames / 2 {
                encoder.force_intra_frame();
            }
            let bits = encoder.encode(&yuv).unwrap();
            let key = matches!(bits.frame_type(), openh264::encoder::FrameType::IDR | openh264::encoder::FrameType::I);
            let mut unit = vec![(w >> 8) as u8, w as u8, (h >> 8) as u8, h as u8, 30];
            unit.extend(bits.to_vec());
            (key, unit)
        })
        .collect()
}

#[test]
#[ignore = "needs Cisco's OpenH264 binary (INVID_OPENH264)"]
fn decodes_presents_and_recovers() {
    let library = std::env::var("INVID_OPENH264").expect("INVID_OPENH264");
    set_codec_library(library.clone().into());
    let recorder = recorder();
    let units = stream(&library, 20);
    assert!(units[0].0 && units[10].0, "keyframes first and at the middle");
    let rect = Surface { parent: 0, x: 0, y: 0, width: 640, height: 360 };
    let viewer = Viewer::open(rect).unwrap();
    // Delta frames before any keyframe are dropped.
    viewer.frame(100, 0, false, units[1].1.clone());
    std::thread::sleep(Duration::from_millis(200));
    assert!(recorder.0.lock().unwrap().is_empty(), "nothing drawn before a keyframe");
    let send = |range: std::ops::Range<usize>, first: u64| {
        for (n, i) in range.enumerate() {
            viewer.frame(first + n as u64, 0, units[i].0, units[i].1.clone());
            std::thread::sleep(Duration::from_millis(15));
        }
    };
    send(0..5, 200);
    // A gap (frames 5..8 lost): nothing until the next keyframe, at 10.
    let before = wait(&recorder, 5);
    assert_eq!(before, 5, "every picture before the gap");
    send(8..10, 208);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(recorder.0.lock().unwrap().len(), before, "no pictures from after a gap");
    send(10..20, 210);
    let shown = wait(&recorder, before + 10);
    assert_eq!(shown, before + 10, "every picture from the keyframe after the gap");
    let frames = recorder.0.lock().unwrap();
    eprintln!("{shown} pictures; last {:?}", frames.last());
    let (_, width, height, [b, g, r, _]) = *frames.last().unwrap();
    assert_eq!((width, height), (320, 180));
    assert!(r > 220 && (100..160).contains(&g) && b < 40, "orange, got r{r} g{g} b{b}");
}

fn wait(recorder: &Recorder, count: usize) -> usize {
    let deadline = Instant::now() + Duration::from_secs(5);
    while recorder.0.lock().unwrap().len() < count && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    recorder.0.lock().unwrap().len()
}

#[test]
#[ignore = "needs Cisco's OpenH264 binary (INVID_OPENH264)"]
fn encoder_thread_round_trip() {
    use invid_devices::{encoding::Control, video::Encoder};
    let library = std::env::var("INVID_OPENH264").expect("INVID_OPENH264");
    set_codec_library(library.into());
    let recorder = recorder();
    let viewer = Viewer::open(Surface { parent: 0, x: 0, y: 0, width: 640, height: 360 }).unwrap();
    let (w, h) = (640u32, 360u32);
    let frames = Arc::new(Mutex::new(Vec::<(bool, usize)>::new()));
    let seen = frames.clone();
    let mut sequence = 0u64;
    let encoder = Encoder::start(30, 2_000_000, Arc::new(Control::default()), move |result| {
        let frame = result.expect("encoded");
        assert_eq!(&frame.bytes[..5], &[2, 128, 1, 104, 30], "header: 640, 360, 30 fps");
        seen.lock().unwrap().push((frame.keyframe, frame.bytes.len()));
        viewer.frame(sequence, frame.timestamp, frame.keyframe, frame.bytes);
        sequence += 1;
        true
    })
    .unwrap();
    // Limited-range BT.709 teal: Y 100, U 150, V 70.
    let luma = (w * h) as usize;
    let mut sample = vec![1u8];
    sample.extend(w.to_le_bytes());
    sample.extend(h.to_le_bytes());
    sample.extend(std::iter::repeat_n(100u8, luma));
    sample.extend(std::iter::repeat_n(150u8, luma / 4));
    sample.extend(std::iter::repeat_n(70u8, luma / 4));
    let sample = Arc::new(sample);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(2600) {
        encoder.push(sample.clone(), (start.elapsed().as_millis() * 90) as u32);
        std::thread::sleep(Duration::from_millis(33));
    }
    std::thread::sleep(Duration::from_millis(300));
    let frames = frames.lock().unwrap();
    let keys = frames.iter().filter(|(key, _)| *key).count();
    eprintln!("{} frames, {keys} keyframes, first {:?}", frames.len(), frames.first());
    assert!(frames.len() > 60, "about 30 a second");
    assert!(frames[0].0, "starts with a keyframe");
    assert!(keys >= 2, "a fresh keyframe every 2 s");
    let shown = recorder.0.lock().unwrap();
    let (_, width, height, [b, g, r, _]) = *shown.last().expect("pictures shown");
    eprintln!("{} shown; last pixel r{r} g{g} b{b}", shown.len());
    assert_eq!((width, height), (640, 360));
    // Y 100, U 150, V 70 in BT.709 limited range is about rgb(31, 123, 165).
    assert!(r < 60 && (100..150).contains(&g) && (140..190).contains(&b), "teal, got r{r} g{g} b{b}");
}

/// Busy 640×360 I420 pictures, so the encoder spends its whole budget: a
/// still page with a band through the middle that changes every frame, like
/// a video playing (a whole picture changing at once reads as a scene cut).
fn busy(frame: u32) -> Arc<Vec<u8>> {
    let (w, h) = (640u32, 360u32);
    let mut sample = vec![1u8];
    sample.extend(w.to_le_bytes());
    sample.extend(h.to_le_bytes());
    let mut state = 0x2545_f491_u32 ^ frame.wrapping_mul(0x9e37_79b9);
    for y in 0..h {
        for x in 0..w {
            let page = ((x / 4).wrapping_mul(0x9e37_79b9) ^ (y / 4).wrapping_mul(0x85eb_ca6b)) >> 26;
            let grain = if (120..240).contains(&y) {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state >> 27
            } else {
                0
            };
            sample.push((96 + page + grain) as u8);
        }
    }
    sample.extend(std::iter::repeat_n(128u8, (w * h / 2) as usize));
    Arc::new(sample)
}

#[test]
#[ignore = "needs Cisco's OpenH264 binary (INVID_OPENH264)"]
fn bitrate_and_keyframes_change_on_the_running_encoder() {
    use invid_devices::{
        encoding::{Control, Targets},
        video::Encoder,
    };
    let library = std::env::var("INVID_OPENH264").expect("INVID_OPENH264");
    set_codec_library(library.into());
    let control = Arc::new(Control::default());
    // A server with keyframe requests, and viewers who all ask: no encoder
    // rebuild every 2 s.
    control.set_feedback(true);
    control.set_viewers_ask(true);
    let frames = Arc::new(Mutex::new(Vec::<(Instant, bool, usize)>::new()));
    let seen = frames.clone();
    let encoder = Encoder::start(30, 2_000_000, control.clone(), move |result| {
        let frame = result.expect("encoded");
        seen.lock().unwrap().push((Instant::now(), frame.keyframe, frame.bytes.len()));
        true
    })
    .unwrap();
    let start = Instant::now();
    let push = |from: u32, to: u32| {
        for frame in from..to {
            encoder.push(busy(frame), frame * 3000);
            std::thread::sleep(Duration::from_millis(33));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    push(0, 60);
    let lowered = Instant::now();
    control.set_targets(Targets { percent: 20, fps: 0, height: 0 });
    push(60, 120);
    let asked = Instant::now();
    control.request_keyframe();
    push(120, 150);
    let frames = frames.lock().unwrap();
    let bytes = |from: Instant, to: Instant| {
        let sizes: Vec<usize> = (frames.iter())
            .filter(|(at, key, _)| *at > from && *at <= to && !key)
            .map(|(_, _, len)| *len)
            .collect();
        sizes.iter().sum::<usize>() / sizes.len().max(1)
    };
    // Let rate control settle for half a second after each change.
    let before = bytes(start + Duration::from_millis(500), lowered);
    let after = bytes(lowered + Duration::from_millis(500), asked);
    let keys: Vec<f64> = (frames.iter())
        .filter(|(_, key, _)| *key)
        .map(|(at, ..)| at.duration_since(start).as_secs_f64())
        .collect();
    eprintln!("delta frames {before} bytes at 2 Mbps, {after} at 20 %; keyframes at {keys:?} s");
    assert!(after * 3 < before * 2, "the lower bitrate took no effect: {before} → {after}");
    // The first keyframe, then only the one asked for: lowering the bitrate
    // made no new encoder, and no 2 s rebuild came.
    assert_eq!(keys.len(), 2, "{keys:?}");
    let forced = (frames.iter())
        .find(|(at, key, _)| *key && *at > asked)
        .map(|(at, ..)| at.duration_since(asked))
        .expect("the requested keyframe");
    assert!(forced < Duration::from_millis(150), "{forced:?}");
}
