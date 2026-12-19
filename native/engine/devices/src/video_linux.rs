//! Screen share video on Linux: H.264 through Cisco's OpenH264, loaded at
//! run time from the binary Cisco publishes (Cisco pays the H.264 patent
//! royalties for that binary, not for one compiled into the app). The app
//! downloads it, checks it and names it with `set_codec_library`; the
//! openh264 crate checks its SHA-256 again before loading it.
//!
//! Decoded frames never go to the WebView. Each viewer decodes on its own
//! thread and hands BGRA frames to the presenter the app installs
//! (`set_presenter`), which draws them over the page with GTK. GTK lives on
//! the app's main thread, so it stays out of this crate.
use crate::Result;
use openh264::{
    OpenH264API,
    decoder::{Decoder, DecoderConfig},
    encoder::{BitRate, EncoderConfig, FrameRate, FrameType, Profile, RateControlMode, UsageType},
    formats::{YUVSlices, YUVSource},
};
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU32, AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

/// Where a tile sits, in the window's device pixels. `parent` is Windows'
/// window handle; Linux has one window for shares, so it is ignored here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Surface {
    pub parent: isize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Draws tiles over the page. Called from viewer threads: an implementation
/// passes the work to its own (GTK) thread.
pub trait Presenter: Send + Sync {
    /// Moves or sizes tile `id`, creating it the first time.
    fn place(&self, id: u64, rect: Surface);
    /// A frame for tile `id`: `width` × `height` BGRA, 4 bytes a pixel.
    fn show(&self, id: u64, width: u32, height: u32, bgra: Vec<u8>);
    /// Tile `id` is gone.
    fn close(&self, id: u64);
}

static PRESENTER: OnceLock<Arc<dyn Presenter>> = OnceLock::new();
static LIBRARY: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Installs the app's presenter, once.
pub fn set_presenter(presenter: Arc<dyn Presenter>) {
    let _ = PRESENTER.set(presenter);
}

/// The installed presenter, for the app's smoke test.
pub fn presenter() -> Option<Arc<dyn Presenter>> {
    PRESENTER.get().cloned()
}

/// Names the checked OpenH264 library to load decoders and encoders from.
pub fn set_codec_library(path: PathBuf) {
    if let Ok(mut library) = LIBRARY.write() {
        *library = Some(path);
    }
}

/// Whether a codec library has been named.
pub fn codec_ready() -> bool {
    LIBRARY.read().is_ok_and(|library| library.is_some())
}

fn api() -> Result<OpenH264API> {
    let path = LIBRARY.read().map_err(|_| "codec unavailable")?.clone().ok_or("video codec not downloaded yet")?;
    Ok(OpenH264API::from_blob_path(path)?)
}

/// One H.264 stream's decoder, giving BGRA frames.
struct Decode {
    decoder: Decoder,
    pixels: Vec<u8>,
}
impl Decode {
    fn new() -> Result<Self> {
        Ok(Self { decoder: Decoder::with_api_config(api()?, DecoderConfig::new())?, pixels: Vec::new() })
    }
    /// Decodes one access unit (Annex B). `Some` with the frame's size once
    /// a picture comes out; the pixels are then in `self.pixels`.
    fn push(&mut self, unit: &[u8]) -> Result<Option<(u32, u32)>> {
        let Some(picture) = self.decoder.decode(unit)? else { return Ok(None) };
        let (width, height) = picture.dimensions();
        let (y_stride, u_stride, v_stride) = picture.strides();
        if width == 0 || height == 0 || width > 3840 || height > 2160 {
            return Err("invalid dimensions".into());
        }
        let (width, height) = (width as u32, height as u32);
        let image = yuv::YuvPlanarImage {
            width,
            height,
            y_plane: picture.y(),
            y_stride: y_stride as u32,
            u_plane: picture.u(),
            u_stride: u_stride as u32,
            v_plane: picture.v(),
            v_stride: v_stride as u32,
        };
        self.pixels.resize((width * height * 4) as usize, 0);
        yuv::yuv420_to_bgra(&image, &mut self.pixels, width * 4, yuv::YuvRange::Limited, yuv::YuvStandardMatrix::Bt709)?;
        Ok(Some((width, height)))
    }
}

enum Work {
    Place(Surface),
    Frame(u64, u32, bool, Vec<u8>),
}

/// An attached tile, as on Windows: delta frames are ignored until the
/// decoder has a clean starting point, and a sequence gap forces the same.
pub struct Viewer(SyncSender<Work>);
impl Viewer {
    pub fn open(rect: Surface) -> Result<Self> {
        let presenter = PRESENTER.get().cloned().ok_or("no presenter")?;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(3);
        presenter.place(id, rect);
        std::thread::Builder::new().name("invid-display".into()).spawn(move || {
            let mut decoder: Option<((u32, u32, u32), Decode)> = None;
            let mut next = None;
            for work in rx {
                match work {
                    Work::Place(rect) => presenter.place(id, rect),
                    Work::Frame(sequence, _time, keyframe, bytes) => {
                        if bytes.len() <= 5 {
                            continue;
                        }
                        let w = u16::from_be_bytes([bytes[0], bytes[1]]) as u32;
                        let h = u16::from_be_bytes([bytes[2], bytes[3]]) as u32;
                        let fps = bytes[4] as u32;
                        if next.is_some_and(|n| sequence < n) {
                            continue;
                        }
                        if next != Some(sequence) || decoder.as_ref().is_some_and(|(size, _)| *size != (w, h, fps)) {
                            decoder = None
                        }
                        next = sequence.checked_add(1);
                        if decoder.is_none() && keyframe {
                            decoder = Decode::new().ok().map(|codec| ((w, h, fps), codec));
                        }
                        let Some((_, codec)) = &mut decoder else { continue };
                        match codec.push(&bytes[5..]) {
                            Ok(Some((width, height))) => presenter.show(id, width, height, codec.pixels.clone()),
                            Ok(None) => {}
                            Err(_) => decoder = None,
                        }
                    }
                }
            }
            presenter.close(id);
        })?;
        Ok(Self(tx))
    }
    pub fn place(&self, rect: Surface) {
        let _ = self.0.try_send(Work::Place(rect));
    }
    pub fn frame(&self, seq: u64, time: u32, key: bool, data: Vec<u8>) {
        let _ = self.0.try_send(Work::Frame(seq, time, key, data));
    }
}

/// An encoded access unit, as Windows' codec gives it.
pub struct Frame {
    pub bytes: Vec<u8>,
    pub timestamp: u32,
    pub keyframe: bool,
}

/// One H.264 encoder for frames of one size.
struct Encode {
    encoder: openh264::encoder::Encoder,
    width: u32,
    height: u32,
}
impl Encode {
    fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self> {
        if width % 2 != 0 || height % 2 != 0 || !(16..=3840).contains(&width) || !(16..=2160).contains(&height) || !(1..=60).contains(&fps) {
            return Err("unsupported video format".into());
        }
        // Constrained baseline, as Windows sends: every receiver's decoder
        // takes it. Screen content mode keeps text sharp.
        let config = EncoderConfig::new()
            .profile(Profile::Baseline)
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(bitrate.clamp(250_000, 6_000_000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            // OpenH264 has no adaptive quantisation for screen content.
            .adaptive_quantization(false)
            .skip_frames(false);
        Ok(Self { encoder: openh264::encoder::Encoder::with_api_config(api()?, config)?, width, height })
    }
    /// One I420 picture (no padding) in, one access unit (Annex B) out.
    fn push(&mut self, planes: &[u8], timestamp: u32) -> Result<Option<Frame>> {
        let (w, h) = (self.width as usize, self.height as usize);
        let luma = w * h;
        if planes.len() != luma * 3 / 2 {
            return Err("invalid video sample".into());
        }
        let source = YUVSlices::new(
            (&planes[..luma], &planes[luma..luma + luma / 4], &planes[luma + luma / 4..]),
            (w, h),
            (w, w / 2, w / 2),
        );
        let encoded = self.encoder.encode(&source)?;
        let keyframe = matches!(encoded.frame_type(), FrameType::IDR | FrameType::I);
        let bytes = encoded.to_vec();
        Ok((!bytes.is_empty()).then_some(Frame { bytes, timestamp, keyframe }))
    }
}

/// The share's encoder thread, as on Windows: samples are `[1, width (LE),
/// height (LE), I420…]`; frames come out with a 5-byte header (width and
/// height big-endian, fps). A new encoder every 2 s (and on a size change)
/// brings parameter sets and an IDR for late joiners and loss, and takes up
/// the current quality.
pub struct Encoder(SyncSender<(Arc<Vec<u8>>, u32)>);
impl Encoder {
    pub fn start(
        fps: u32,
        bitrate: u32,
        quality: Arc<AtomicU32>,
        mut output: impl FnMut(Result<Frame>) -> bool + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = sync_channel::<(Arc<Vec<u8>>, u32)>(1);
        std::thread::Builder::new().name("invid-encode".into()).spawn(move || {
            let mut encoder: Option<((u32, u32), Encode, Instant)> = None;
            for (sample, time) in rx {
                if sample.len() <= 9 || sample[0] != 1 {
                    continue;
                }
                let w = u32::from_le_bytes(sample[1..5].try_into().unwrap());
                let h = u32::from_le_bytes(sample[5..9].try_into().unwrap());
                if encoder.as_ref().is_none_or(|(size, _, born)| *size != (w, h) || born.elapsed() >= Duration::from_secs(2)) {
                    let percent = quality.load(Ordering::Relaxed).clamp(20, 100);
                    let limit = bitrate.min(6_000_000) * percent / 100;
                    match Encode::new(w, h, fps, limit) {
                        Ok(codec) => encoder = Some(((w, h), codec, Instant::now())),
                        Err(error) => {
                            output(Err(error));
                            break;
                        }
                    }
                }
                match encoder.as_mut().unwrap().1.push(&sample[9..], time) {
                    Ok(Some(mut frame)) => {
                        let mut payload = Vec::with_capacity(5 + frame.bytes.len());
                        payload.extend_from_slice(&(w as u16).to_be_bytes());
                        payload.extend_from_slice(&(h as u16).to_be_bytes());
                        payload.push(fps as u8);
                        payload.append(&mut frame.bytes);
                        frame.bytes = payload;
                        if !output(Ok(frame)) {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        output(Err(error));
                        break;
                    }
                }
            }
        })?;
        Ok(Self(tx))
    }
    pub fn push(&self, frame: Arc<Vec<u8>>, time: u32) {
        let _ = self.0.try_send((frame, time));
    }
}
