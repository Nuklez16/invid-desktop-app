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
use crate::{
    Result,
    encoding::{Control, Pacing, ViewerStatus, fit_height, scale_i420},
};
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
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
    time::Instant,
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
    /// Tile `id` can't show pictures, for this reason (the codec wouldn't
    /// load, or its pictures don't decode), instead of staying black
    /// without a word. `None` once a picture shows again.
    fn failed(&self, _id: u64, _why: Option<&str>) {}
}

/// The last reason a share couldn't be shown, for the app's diagnostics.
static LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The last reason a watched share couldn't be decoded, if one couldn't.
pub fn last_error() -> Option<String> {
    LAST_ERROR.lock().ok()?.clone()
}

/// Says why tile `id` shows nothing, once per reason, and keeps it.
fn report(presenter: &dyn Presenter, id: u64, said: &mut Option<String>, why: Option<String>) {
    if *said == why {
        return;
    }
    if let (Some(why), Ok(mut last)) = (&why, LAST_ERROR.lock()) {
        *last = Some(why.clone());
    }
    presenter.failed(id, why.as_deref());
    *said = why;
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
/// Baseline H.264 here is one chain of predicted frames, so nothing after
/// a lost frame decodes correctly until the next IDR: the last good picture
/// stays up meanwhile, and `status` tells the engine to ask for one.
pub struct Viewer(SyncSender<Work>, Arc<ViewerStatus>);
impl Viewer {
    pub fn open(rect: Surface) -> Result<Self> {
        let presenter = PRESENTER.get().cloned().ok_or("no presenter")?;
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(3);
        let status = Arc::new(ViewerStatus::default());
        let seen = status.clone();
        presenter.place(id, rect);
        std::thread::Builder::new().name("invid-display".into()).spawn(move || {
            let mut decoder: Option<((u32, u32, u32), Decode)> = None;
            let mut next = None;
            // What the tile was last told of failures; decode errors only
            // count once a few have come in a row (a lost frame is normal).
            let mut said: Option<String> = None;
            let mut errors = 0u32;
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
                            match Decode::new() {
                                Ok(codec) => decoder = Some(((w, h, fps), codec)),
                                Err(error) => report(&*presenter, id, &mut said, Some(format!("The video codec couldn't start: {error}"))),
                            }
                        }
                        let Some((_, codec)) = &mut decoder else {
                            seen.stalled();
                            continue;
                        };
                        match codec.push(&bytes[5..]) {
                            Ok(Some((width, height))) => {
                                presenter.show(id, width, height, codec.pixels.clone());
                                seen.shown();
                                errors = 0;
                                report(&*presenter, id, &mut said, None);
                            }
                            Ok(None) => {}
                            Err(error) => {
                                decoder = None;
                                seen.stalled();
                                errors += 1;
                                if errors >= 3 {
                                    report(&*presenter, id, &mut said, Some(format!("The share's video couldn't be decoded: {error}")));
                                }
                            }
                        }
                    }
                }
            }
            presenter.close(id);
        })?;
        Ok(Self(tx, status))
    }
    /// What the engine reads for keyframe requests and reports.
    pub fn status(&self) -> &ViewerStatus {
        &self.1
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

/// OpenH264's `SBitrateInfo`, for `SetOption`.
#[repr(C)]
struct BitrateInfo {
    layer: std::os::raw::c_int,
    bitrate: std::os::raw::c_int,
}
/// `ENCODER_OPTION_FRAME_RATE`, `_BITRATE`, `_MAX_BITRATE` and
/// `SPATIAL_LAYER_ALL` in OpenH264's codec_app_def.h.
const OPTION_FRAME_RATE: std::os::raw::c_int = 4;
const OPTION_BITRATE: std::os::raw::c_int = 5;
const OPTION_MAX_BITRATE: std::os::raw::c_int = 6;
const ALL_LAYERS: std::os::raw::c_int = 4;

/// One H.264 encoder for frames of one size.
struct Encode {
    encoder: openh264::encoder::Encoder,
    width: u32,
    height: u32,
}
impl Encode {
    /// Changes the bitrate of a running encoder (one that has encoded a
    /// picture), without a new IDR. OpenH264 applies it from the next frame.
    fn set_bitrate(&mut self, bitrate: u32) -> Result<()> {
        let bitrate = bitrate.clamp(250_000, 6_000_000) as std::os::raw::c_int;
        for option in [OPTION_MAX_BITRATE, OPTION_BITRATE] {
            let mut info = BitrateInfo { layer: ALL_LAYERS, bitrate };
            // SAFETY: the encoder is initialised (it encoded a picture) and
            // reads an SBitrateInfo for these options, during the call only.
            let code = unsafe { self.encoder.raw_api().set_option(option, (&raw mut info).cast()) };
            if code != 0 {
                return Err("bitrate not changed".into());
            }
        }
        Ok(())
    }
    /// The frame rate the rate control budgets for, when pictures are left out.
    fn set_rate(&mut self, fps: u32) -> Result<()> {
        let mut rate = fps as f32;
        // SAFETY: as above; this option reads a float.
        let code = unsafe { self.encoder.raw_api().set_option(OPTION_FRAME_RATE, (&raw mut rate).cast()) };
        if code != 0 {
            return Err("frame rate not changed".into());
        }
        Ok(())
    }
    /// The next picture an IDR, from the running encoder.
    fn force_keyframe(&mut self) {
        self.encoder.force_intra_frame();
    }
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
/// height big-endian, fps as chosen). `control` carries the quality ladder's
/// bitrate, frame rate and height and keyframe requests; [`Pacing`] decides
/// when a new encoder is made (a size change, and every 2 s on a server
/// without keyframe requests) and when an IDR is forced instead. Bitrate
/// and frame rate change on the running encoder.
pub struct Encoder(SyncSender<(Arc<Vec<u8>>, u32)>);
impl Encoder {
    pub fn start(
        fps: u32,
        bitrate: u32,
        control: Arc<Control>,
        mut output: impl FnMut(Result<Frame>) -> bool + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = sync_channel::<(Arc<Vec<u8>>, u32)>(1);
        let cap = bitrate.min(6_000_000);
        control.started(cap, fps);
        std::thread::Builder::new().name("invid-encode".into()).spawn(move || {
            let mut encoder: Option<Encode> = None;
            let mut pacing = Pacing::default();
            for (sample, time) in rx {
                if sample.len() <= 9 || sample[0] != 1 {
                    continue;
                }
                let w = u32::from_le_bytes(sample[1..5].try_into().unwrap());
                let h = u32::from_le_bytes(sample[5..9].try_into().unwrap());
                control.set_source_height(h);
                let (tw, th) = fit_height((w, h), control.targets().height);
                let now = Instant::now();
                let plan = pacing.plan(now, (tw, th), time, fps, cap, &control);
                if plan.skip {
                    continue;
                }
                let scaled;
                let planes = if (tw, th) == (w, h) {
                    &sample[9..]
                } else {
                    let Some(smaller) = scale_i420(&sample[9..], (w, h), (tw, th)) else { continue };
                    scaled = smaller;
                    &scaled[..]
                };
                if plan.rebuild || encoder.is_none() {
                    match Encode::new(tw, th, plan.fps.unwrap_or(fps), plan.bitrate.unwrap_or(cap)) {
                        Ok(codec) => encoder = Some(codec),
                        Err(error) => {
                            output(Err(error));
                            break;
                        }
                    }
                } else if let Some(codec) = encoder.as_mut() {
                    if let Some(bitrate) = plan.bitrate
                        && codec.set_bitrate(bitrate).is_err()
                    {
                        pacing.rebuild_next();
                    }
                    if let Some(rate) = plan.fps {
                        let _ = codec.set_rate(rate);
                    }
                    if plan.force {
                        codec.force_keyframe();
                    }
                }
                match encoder.as_mut().unwrap().push(planes, time) {
                    Ok(Some(mut frame)) => {
                        if frame.keyframe {
                            pacing.keyframe(now);
                        }
                        let (w, h) = (tw, th);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Told(Mutex<Vec<Option<String>>>);
    impl Presenter for Told {
        fn place(&self, _: u64, _: Surface) {}
        fn show(&self, _: u64, _: u32, _: u32, _: Vec<u8>) {}
        fn close(&self, _: u64) {}
        fn failed(&self, _: u64, why: Option<&str>) {
            self.0.lock().unwrap().push(why.map(str::to_owned));
        }
    }

    #[test]
    fn a_tile_hears_each_failure_once_and_when_it_recovers() {
        let told = Told::default();
        let mut said = None;
        // Nothing wrong yet: nothing said.
        report(&told, 1, &mut said, None);
        let codec = || Some("The video codec couldn't start: no library".to_string());
        report(&told, 1, &mut said, codec());
        report(&told, 1, &mut said, codec());
        report(&told, 1, &mut said, None);
        assert_eq!(*told.0.lock().unwrap(), [codec(), None]);
        // Shared with the other test, which fails the same way.
        assert!(last_error().unwrap().starts_with("The video codec couldn't start"));
    }

    #[test]
    fn a_viewer_without_a_codec_says_so() {
        // No library named: the first keyframe can't make a decoder, and
        // the tile hears why instead of staying black.
        let told = Arc::new(Told::default());
        set_presenter(told.clone());
        let viewer = Viewer::open(Surface { parent: 7, x: 0, y: 0, width: 1, height: 1 }).unwrap();
        viewer.frame(1, 0, true, vec![0, 16, 0, 16, 30, 0, 0, 0, 1, 0x65]);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while told.0.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let heard = told.0.lock().unwrap().clone();
        assert_eq!(heard.len(), 1);
        assert!(heard[0].as_deref().unwrap().starts_with("The video codec couldn't start"), "{heard:?}");
    }
}
