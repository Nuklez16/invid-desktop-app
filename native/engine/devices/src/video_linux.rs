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
    encoding::{Control, KEYFRAMES, VIEWER_QUEUE, Pacing, QP_COARSEST, QP_FINEST, Quantiser, ViewerStatus, fit_height, scale_i420},
};
use openh264::{
    OpenH264API,
    decoder::{Decoder, DecoderConfig},
    encoder::{BitRate, EncoderConfig, FrameRate, FrameType, Profile, QpRange, RateControlMode, UsageType},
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

/// How long frames may come without a keyframe arriving whole before the
/// tile says so, and what it says.
const STARVED: std::time::Duration = std::time::Duration::from_secs(5);
const STARVED_TEXT: &str = "No full picture has arrived for 5 seconds. The connection may be too slow for it.";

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
        let (tx, rx) = sync_channel(VIEWER_QUEUE);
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
            // Since when frames have come with none to start from: no
            // keyframe has arrived whole.
            let mut starved: Option<Instant> = None;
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
                            if starved.get_or_insert_with(Instant::now).elapsed() >= STARVED {
                                report(&*presenter, id, &mut said, Some(STARVED_TEXT.into()));
                            }
                            continue;
                        };
                        match codec.push(&bytes[5..]) {
                            Ok(Some((width, height))) => {
                                presenter.show(id, width, height, codec.pixels.clone());
                                seen.shown();
                                errors = 0;
                                starved = None;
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

/// One H.264 encoder for frames of one size, its rate control off: each
/// frame's QP comes from the [`Quantiser`].
struct Encode {
    encoder: openh264::encoder::Encoder,
    width: u32,
    height: u32,
    /// The QP set for the next picture.
    qp: u8,
}
impl Encode {
    fn new(width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self> {
        if !width.is_multiple_of(2) || !height.is_multiple_of(2) || !(16..=3840).contains(&width) || !(16..=2160).contains(&height) || !(1..=60).contains(&fps) {
            return Err("unsupported video format".into());
        }
        // Constrained baseline, as Windows sends: every receiver's decoder
        // takes it. Screen content mode keeps text sharp. OpenH264's rate
        // control can't keep a keyframe small enough to arrive, so it is
        // off: the encoder thread sets each frame's QP.
        let config = EncoderConfig::new()
            .profile(Profile::Baseline)
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Off)
            .bitrate(BitRate::from_bps(bitrate.clamp(250_000, 6_000_000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .qp(QpRange::new(QP_FINEST, QP_COARSEST))
            // OpenH264 has neither for screen content, and says so each time
            // the QP is set otherwise.
            .adaptive_quantization(false)
            .background_detection(false)
            .skip_frames(false);
        let mut encoder = openh264::encoder::Encoder::with_api_config(api()?, config)?;
        // OpenH264 sets itself up on its first picture: a flat one, never
        // sent, so that the first picture sent has the QP chosen for it.
        let (w, h) = (width as usize, height as usize);
        let flat = vec![128u8; w * h * 3 / 2];
        encoder.encode(&YUVSlices::new((&flat[..w * h], &flat[w * h..w * h * 5 / 4], &flat[w * h * 5 / 4..]), (w, h), (w, w / 2, w / 2)))?;
        Ok(Self { encoder, width, height, qp: 0 })
    }
    /// The QP for the next picture, on the running encoder (OpenH264 takes
    /// a layer's QP without starting again).
    fn set_qp(&mut self, qp: u8) -> Result<()> {
        if qp == self.qp {
            return Ok(());
        }
        // SAFETY: the encoder is initialised (it encoded a picture). It
        // copies its parameters out into, and in from, an SEncParamExt,
        // during the calls only.
        unsafe {
            let mut params: openh264_sys2::SEncParamExt = std::mem::zeroed();
            if self.encoder.raw_api().get_option(openh264_sys2::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut params).cast()) != 0 {
                return Err("encoder settings unavailable".into());
            }
            params.sSpatialLayers[0].iDLayerQp = std::os::raw::c_int::from(qp);
            if self.encoder.raw_api().set_option(openh264_sys2::ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut params).cast()) != 0 {
                return Err("QP not changed".into());
            }
        }
        self.qp = qp;
        Ok(())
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
    /// The picture as an IDR within the budget: at the QP the last keyframe
    /// suggests, then coarser (at most four tries, the last at QP 51).
    /// `Some((frame, qp, fits))`; `fits` is false only at QP 51.
    fn keyframe(&mut self, planes: &[u8], timestamp: u32, quantiser: &mut Quantiser) -> Result<Option<(Frame, u8, bool)>> {
        let pixels = u64::from(self.width) * u64::from(self.height);
        let mut qp = quantiser.keyframe_qp(pixels);
        let mut attempt = 0;
        loop {
            attempt += 1;
            self.set_qp(qp)?;
            self.encoder.force_intra_frame();
            let Some(frame) = self.push(planes, timestamp)? else { return Ok(None) };
            match quantiser.keyframe_tried(qp, frame.bytes.len(), pixels) {
                Ok(()) => return Ok(Some((frame, qp, true))),
                Err(None) => return Ok(Some((frame, qp, false))),
                Err(Some(next)) => {
                    KEYFRAMES.remade.fetch_add(1, Ordering::Relaxed);
                    qp = if attempt >= 3 { QP_COARSEST } else { next };
                }
            }
        }
    }
}

/// What the encoder made of a picture.
enum Made {
    Nothing,
    Delta(Frame),
    Keyframe(Frame, u8),
    /// A keyframe over the budget even at QP 51.
    TooLarge(Frame, u8),
}

/// The smallest picture height a keyframe that doesn't fit steps down to,
/// and how long a smaller picture is kept before the full size is tried
/// again.
const SHRINK_FLOOR: u32 = 360;
const SHRINK_FOR: std::time::Duration = std::time::Duration::from_secs(30);

/// The share's encoder thread, as on Windows: samples are `[1, width (LE),
/// height (LE), I420…]`; frames come out with a 5-byte header (width and
/// height big-endian, fps as chosen). `control` carries the quality ladder's
/// bitrate, frame rate and height and keyframe requests; [`Pacing`] decides
/// when a new encoder is made (a size change, and every 2 s on a server
/// without keyframe requests) and when an IDR is forced instead. The
/// [`Quantiser`] keeps every frame within the keyframe budget: a delta
/// frame over it is made again as a keyframe, and a keyframe over it even
/// at QP 51 makes the picture smaller (3/4 of its height, down to 360p)
/// for 30 s.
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
            let mut quantiser = Quantiser::new(cap, fps);
            let (mut rate_bps, mut rate_fps) = (cap, fps);
            let mut shrink: Option<(u32, Instant)> = None;
            for (sample, time) in rx {
                if sample.len() <= 9 || sample[0] != 1 {
                    continue;
                }
                let w = u32::from_le_bytes(sample[1..5].try_into().unwrap());
                let h = u32::from_le_bytes(sample[5..9].try_into().unwrap());
                control.set_source_height(h);
                let now = Instant::now();
                let mut tallest = control.targets().height;
                match shrink {
                    Some((_, until)) if now >= until => {
                        shrink = None;
                        KEYFRAMES.shrunk_to.store(0, Ordering::Relaxed);
                    }
                    Some((height, _)) => tallest = if tallest == 0 { height } else { tallest.min(height) },
                    None => {}
                }
                let (tw, th) = fit_height((w, h), tallest);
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
                rate_bps = plan.bitrate.unwrap_or(rate_bps);
                rate_fps = plan.fps.unwrap_or(rate_fps);
                quantiser.set_rate(rate_bps, rate_fps);
                let fresh = plan.rebuild || encoder.is_none();
                if fresh {
                    match Encode::new(tw, th, rate_fps, rate_bps) {
                        Ok(codec) => encoder = Some(codec),
                        Err(error) => {
                            output(Err(error));
                            break;
                        }
                    }
                }
                let codec = encoder.as_mut().unwrap();
                let made = if fresh || plan.force {
                    codec.keyframe(planes, time, &mut quantiser)
                } else {
                    let delta_qp = quantiser.delta_qp();
                    codec.set_qp(delta_qp).and_then(|()| codec.push(planes, time)).and_then(|frame| match frame {
                        None => Ok(None),
                        Some(frame) if !frame.keyframe && quantiser.delta_made(frame.bytes.len()) => Ok(Some((frame, delta_qp, true))),
                        // The encoder's own keyframe (a new scene) that fits.
                        Some(frame) if frame.keyframe && frame.bytes.len() <= quantiser.budget() => {
                            let pixels = u64::from(tw) * u64::from(th);
                            let _ = quantiser.keyframe_tried(delta_qp, frame.bytes.len(), pixels);
                            Ok(Some((frame, delta_qp, true)))
                        }
                        // Too large to arrive: the same picture as a keyframe
                        // that fits.
                        Some(_) => {
                            KEYFRAMES.remade.fetch_add(1, Ordering::Relaxed);
                            codec.keyframe(planes, time, &mut quantiser)
                        }
                    })
                }
                .map(|made| match made {
                    None => Made::Nothing,
                    Some((frame, qp, true)) if frame.keyframe => Made::Keyframe(frame, qp),
                    Some((frame, _, true)) => Made::Delta(frame),
                    Some((frame, qp, false)) => Made::TooLarge(frame, qp),
                });
                let mut frame = match made {
                    Ok(Made::Nothing) => continue,
                    Ok(Made::Delta(frame)) => frame,
                    Ok(Made::TooLarge(frame, qp)) if th * 3 / 4 < SHRINK_FLOOR => {
                        // As small as it goes: send it all the same.
                        quantiser.keyframe_sent(qp, frame.bytes.len());
                        KEYFRAMES.sent(frame.bytes.len(), qp);
                        pacing.keyframe(now);
                        frame
                    }
                    Ok(Made::TooLarge(..)) => {
                        // A smaller picture from the next one; this one is
                        // left out (nothing after it can follow it).
                        let height = (th * 3 / 4) & !1;
                        shrink = Some((height, now + SHRINK_FOR));
                        KEYFRAMES.shrunk_to.store(height, Ordering::Relaxed);
                        pacing.rebuild_next();
                        continue;
                    }
                    Ok(Made::Keyframe(frame, qp)) => {
                        quantiser.keyframe_sent(qp, frame.bytes.len());
                        KEYFRAMES.sent(frame.bytes.len(), qp);
                        pacing.keyframe(now);
                        frame
                    }
                    Err(error) => {
                        output(Err(error));
                        break;
                    }
                };
                let mut payload = Vec::with_capacity(5 + frame.bytes.len());
                payload.extend_from_slice(&(tw as u16).to_be_bytes());
                payload.extend_from_slice(&(th as u16).to_be_bytes());
                payload.push(fps as u8);
                payload.append(&mut frame.bytes);
                frame.bytes = payload;
                if !output(Ok(frame)) {
                    break;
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

    /// The luma PSNR of a decoded picture against the source, in dB.
    fn psnr(decoded: &openh264::decoder::DecodedYUV<'_>, source: &[u8], w: usize, h: usize) -> f64 {
        let (stride, _, _) = decoded.strides();
        let y = decoded.y();
        let mut sum = 0f64;
        for row in 0..h {
            for col in 0..w {
                let d = f64::from(y[row * stride + col]) - f64::from(source[row * w + col]);
                sum += d * d;
            }
        }
        10. * (255f64 * 255. / (sum / (w * h) as f64).max(1e-9)).log10()
    }

    /// The first keyframe OpenH264's own rate control makes of `picture`,
    /// as the encoder was set before: how large keyframes were.
    fn keyframe_as_before(picture: &[u8], (w, h): (usize, usize), fps: u32, bitrate: u32) -> usize {
        let config = EncoderConfig::new()
            .profile(Profile::Baseline)
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(bitrate))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .adaptive_quantization(false)
            .skip_frames(false);
        let mut encoder = openh264::encoder::Encoder::with_api_config(api().unwrap(), config).unwrap();
        let source = YUVSlices::new((&picture[..w * h], &picture[w * h..w * h * 5 / 4], &picture[w * h * 5 / 4..]), (w, h), (w, w / 2, w / 2));
        encoder.encode(&source).unwrap().to_vec().len()
    }

    /// Each share setting's keyframes on a detailed screen, through the
    /// encoder thread: every frame within the budget, the first a keyframe
    /// that decodes, and the picture's detail back within about a second.
    /// Needs INVID_OPENH264 (Cisco's OpenH264 2.7.0); skips without it.
    #[test]
    fn keyframes_of_a_detailed_screen_fit_every_setting() {
        let Some(library) = std::env::var_os("INVID_OPENH264") else {
            eprintln!("skipped: INVID_OPENH264 names Cisco's OpenH264 2.7.0");
            return;
        };
        set_codec_library(library.into());
        // As core's Choice::bitrate: 720p and 1080p at 15, 30 and 60 fps.
        let settings = [
            (720u32, 15u32, 1_500_000u32),
            (720, 30, 2_500_000),
            (720, 60, 3_500_000),
            (1080, 15, 2_500_000),
            (1080, 30, 4_000_000),
            (1080, 60, 6_000_000),
        ];
        // A 1440p screen as the 1080p settings send it: scaled down, its
        // text denser.
        let big = crate::encoding::detailed_screen(2560, 1440, 0);
        let scaled = scale_i420(&big, (2560, 1440), (1920, 1080)).unwrap();
        for (source, (height, fps, bitrate)) in settings.iter().map(|s| ("screen", *s)).chain([("1440p screen", (1080, 30, 4_000_000))]) {
            let (w, h) = ((height * 16).div_ceil(9), height);
            let pictures: Vec<Vec<u8>> = (0..4u32)
                .map(|i| if source == "screen" { crate::encoding::detailed_screen(w, h, i * 15) } else { scaled.clone() })
                .collect();
            let before = keyframe_as_before(&pictures[0], (w as usize, h as usize), fps, bitrate);
            let control = Arc::new(Control::default());
            let (tx, rx) = std::sync::mpsc::channel();
            let encoder = Encoder::start(fps, bitrate, control.clone(), move |frame| tx.send(frame.unwrap()).is_ok()).unwrap();
            let mut decoder = Decoder::with_api_config(api().unwrap(), DecoderConfig::new()).unwrap();
            let budget = crate::encoding::keyframe_budget(bitrate);
            let (mut keyframes, mut largest_delta, mut first_psnr, mut last_psnr, mut total) = (Vec::new(), 0, 0., 0., 0usize);
            let started = Instant::now();
            for i in 0..90u32 {
                if i == 60 {
                    control.request_keyframe();
                }
                let picture = &pictures[(i / 30) as usize % 4];
                let mut sample = vec![1u8];
                sample.extend(w.to_le_bytes());
                sample.extend(h.to_le_bytes());
                sample.extend_from_slice(picture);
                encoder.push(Arc::new(sample), i * 90_000 / fps);
                let frame = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("a frame");
                let bytes = frame.bytes.len() - 5;
                total += bytes;
                assert!(bytes <= budget, "{source} {height}p{fps}: frame {i} is {bytes} bytes, over {budget}");
                if i == 0 {
                    assert!(frame.keyframe, "the first frame is a keyframe");
                }
                if frame.keyframe {
                    keyframes.push(bytes);
                } else {
                    largest_delta = largest_delta.max(bytes);
                }
                let decoded = decoder.decode(&frame.bytes[5..]).unwrap().expect("a picture");
                let quality = psnr(&decoded, picture, w as usize, h as usize);
                if i == 0 {
                    first_psnr = quality;
                }
                if i == 29 {
                    last_psnr = quality;
                }
            }
            let took = started.elapsed() / 90;
            println!(
                "KEYFRAMES | {source} {height}p{fps} {} kbps | before: {} kB | now: {:?} kB (budget {} kB), largest delta {} kB, {} kbps | luma PSNR {first_psnr:.1} dB at the keyframe, {last_psnr:.1} dB a second on | {} ms a frame",
                bitrate / 1000,
                before.div_ceil(1000),
                keyframes.iter().map(|b| b.div_ceil(1000)).collect::<Vec<_>>(),
                budget / 1000,
                largest_delta.div_ceil(1000),
                total as u64 * 8 * u64::from(fps) / 90 / 1000,
                took.as_millis()
            );
            assert!(keyframes.len() >= 2, "the requested keyframe came: {keyframes:?}");
            // Delta frames bring the detail back.
            assert!(last_psnr > first_psnr + 3., "{first_psnr:.1} dB, then {last_psnr:.1} dB");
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
