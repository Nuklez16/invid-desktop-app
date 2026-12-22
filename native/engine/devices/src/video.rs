//! Synchronous Media Foundation H.264 transforms. Each transform, its COM
//! apartment and all input/output samples stay on one codec thread.
use super::{Apartment, Result};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::GUID,
};

struct Foundation(Apartment);
impl Foundation {
    fn new() -> Result<Self> {
        let apartment = Apartment::open()?;
        // SAFETY: the worker owns a COM apartment until after MFShutdown.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? }
        Ok(Self(apartment))
    }
}
impl Drop for Foundation {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

pub struct Codec {
    transform: IMFTransform,
    encode: bool,
    width: u32,
    height: u32,
    fps: u32,
    _foundation: Foundation,
}

pub struct Frame {
    pub bytes: Vec<u8>,
    pub timestamp: u32,
    pub keyframe: bool,
}

/// A UINT32 VARIANT, for ICodecAPI.
fn variant(value: u32) -> windows::Win32::System::Variant::VARIANT {
    use windows::Win32::System::Variant::{VARIANT, VT_UI4};
    let mut variant = VARIANT::default();
    // SAFETY: a zeroed VARIANT given the VT_UI4 tag and its value.
    unsafe {
        let inner = &mut *variant.Anonymous.Anonymous;
        inner.vt = VT_UI4;
        inner.Anonymous.ulVal = value;
    }
    variant
}

fn pair(a: u32, b: u32) -> u64 {
    (u64::from(a) << 32) | u64::from(b)
}

fn format(subtype: &GUID, width: u32, height: u32, fps: u32) -> Result<IMFMediaType> {
    unsafe {
        let media = MFCreateMediaType()?;
        media.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        media.SetUINT64(&MF_MT_FRAME_SIZE, pair(width, height))?;
        media.SetUINT64(&MF_MT_FRAME_RATE, pair(fps, 1))?;
        media.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        media.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(media)
    }
}

fn sample(size: u32, data: Option<&[u8]>) -> Result<IMFSample> {
    unsafe {
        let sample = MFCreateSample()?;
        let buffer = MFCreateMemoryBuffer(size)?;
        if let Some(data) = data {
            if data.len() > size as usize {
                return Err("oversize sample".into());
            }
            let mut ptr = std::ptr::null_mut();
            buffer.Lock(&mut ptr, None, None)?;
            // SAFETY: the locked buffer has at least size bytes, is new
            // and cannot overlap this caller's input.
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(data.len() as u32)?;
        }
        sample.AddBuffer(&buffer)?;
        Ok(sample)
    }
}
impl Codec {
    pub fn new(encode: bool, width: u32, height: u32, fps: u32, bitrate: u32) -> Result<Self> {
        if width % 2 != 0
            || height % 2 != 0
            || !(16..=3840).contains(&width)
            || !(16..=2160).contains(&height)
            || !(1..=60).contains(&fps)
        {
            return Err("unsupported video format".into());
        }
        let foundation = Foundation::new()?;
        unsafe {
            let class = if encode {
                CLSID_MSH264EncoderMFT
            } else {
                CLSID_MSH264DecoderMFT
            };
            let transform: IMFTransform = CoCreateInstance(&class, None, CLSCTX_INPROC_SERVER)?;
            if let Ok(attributes) = transform.GetAttributes() {
                let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            let h264 = format(&MFVideoFormat_H264, width, height, fps)?;
            let raw = format(&MFVideoFormat_IYUV, width, height, fps)?;
            if encode {
                h264.SetUINT32(&MF_MT_AVG_BITRATE, bitrate.clamp(250_000, 6_000_000))?;
                h264.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
                transform.SetOutputType(0, &h264, 0)?;
                transform.SetInputType(0, &raw, 0)?;
            } else {
                transform.SetInputType(0, &h264, 0)?;
                transform.SetOutputType(0, &raw, 0)?;
            }
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                transform,
                encode,
                width,
                height,
                fps,
                _foundation: foundation,
            })
        }
    }

    pub fn push(&mut self, bytes: &[u8], timestamp: u32) -> Result<Option<Frame>> {
        let pixels = (self.width * self.height * 3 / 2) as usize;
        if bytes.is_empty()
            || (self.encode && bytes.len() != pixels)
            || (!self.encode && bytes.len() > 2048 * 1120)
        {
            return Err("invalid video sample".into());
        }
        unsafe {
            let input = sample(bytes.len().try_into()?, Some(bytes))?;
            input.SetSampleTime(i64::from(timestamp) * 10_000_000 / 90000)?;
            input.SetSampleDuration(10_000_000 / i64::from(self.fps))?;
            self.transform.ProcessInput(0, &input, 0)?;
            for _ in 0..3 {
                let info = self.transform.GetOutputStreamInfo(0)?;
                if info.cbSize > 32 * 1024 * 1024 {
                    return Err("oversize video buffer".into());
                }
                let supplied = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
                let mut out = MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(if supplied {
                        None
                    } else {
                        Some(sample(info.cbSize.max(pixels as u32), None)?)
                    }),
                    ..Default::default()
                };
                let mut status = 0;
                let result =
                    self.transform
                        .ProcessOutput(0, std::slice::from_mut(&mut out), &mut status);
                // Release both COM references on all return paths.
                let output = ManuallyDrop::take(&mut out.pSample);
                ManuallyDrop::drop(&mut out.pEvents);
                match result {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(None),
                    Err(e) if !self.encode && e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                        let raw = format(&MFVideoFormat_IYUV, self.width, self.height, self.fps)?;
                        self.transform.SetOutputType(0, &raw, 0)?;
                        continue;
                    }
                    other => other?,
                }
                let output = output.ok_or("missing video sample")?;
                let buffer = output.ConvertToContiguousBuffer()?;
                let len = buffer.GetCurrentLength()? as usize;
                if len == 0 || (!self.encode && len != pixels) || len > 32 * 1024 * 1024 {
                    return Err("invalid video output".into());
                }
                let mut ptr = std::ptr::null_mut();
                buffer.Lock(&mut ptr, None, None)?;
                // SAFETY: the transform released the output sample, and
                // GetCurrentLength describes this locked buffer.
                let bytes = std::slice::from_raw_parts(ptr, len).to_vec();
                buffer.Unlock()?;
                let keyframe = output.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
                let timestamp = output
                    .GetSampleTime()
                    .map(|t| ((t * 9 + 500) / 1000) as u32)
                    .unwrap_or(timestamp);
                return Ok(Some(Frame {
                    bytes,
                    timestamp,
                    keyframe,
                }));
            }
            Err("repeated video format changes".into())
        }
    }

    /// The encoder's codec settings (Windows 8 and later).
    fn codec_api(&self) -> Result<ICodecAPI> {
        Ok(windows::core::Interface::cast(&self.transform)?)
    }

    /// Changes a running encoder's average bitrate without a new IDR.
    pub fn set_bitrate(&mut self, bitrate: u32) -> Result<()> {
        let value = variant(bitrate.clamp(250_000, 6_000_000));
        // SAFETY: a COM call on this thread's transform with a valid VARIANT.
        unsafe { self.codec_api()?.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &value)? };
        Ok(())
    }

    /// The next picture an IDR, from the running encoder.
    pub fn force_keyframe(&mut self) -> Result<()> {
        let value = variant(1);
        // SAFETY: as above.
        unsafe { self.codec_api()?.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &value)? };
        Ok(())
    }
}

use windows::{
    Win32::{Foundation::HWND, Graphics::Gdi::*, UI::WindowsAndMessaging::*},
    core::w,
};

#[derive(Clone, Copy)]
pub struct Surface {
    pub parent: isize,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// The native child is owned by the video thread. Never accept a HWND
/// from a webpage, only the application window supplied by Tauri.
pub struct Display {
    window: HWND,
    pixels: Vec<u8>,
    rect: Surface,
}
impl Display {
    pub fn new(rect: Surface) -> Result<Self> {
        if rect.parent == 0 {
            return Err("missing parent".into());
        }
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!(""),
                WS_CHILD | WS_DISABLED,
                0,
                0,
                0,
                0,
                Some(HWND(rect.parent as _)),
                None,
                None,
                None,
            )?
        };
        let mut display = Self {
            window,
            pixels: Vec::new(),
            rect,
        };
        display.place(rect)?;
        Ok(display)
    }
    pub fn place(&mut self, rect: Surface) -> Result<()> {
        if rect.parent != self.rect.parent
            || rect.width < 1
            || rect.height < 1
            || rect.width > 16384
            || rect.height > 16384
        {
            return Err("invalid surface".into());
        }
        unsafe {
            SetWindowPos(
                self.window,
                Some(HWND_TOP),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?
        };
        self.rect = rect;
        Ok(())
    }
    pub fn pump(&self) {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, Some(self.window), 0, 0, PM_REMOVE).as_bool() {
                let _ = DispatchMessageW(&message);
            }
        }
    }
    fn draw(&mut self, picture: &Picture) -> Result<()> {
        let (width, height) = (picture.width, picture.height);
        picture.to_bgra(&mut self.pixels)?;
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width as i32;
        info.bmiHeader.biHeight = -(height as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let scale =
            (self.rect.width as f64 / width as f64).min(self.rect.height as f64 / height as f64);
        let w = (width as f64 * scale) as i32;
        let h = (height as f64 * scale) as i32;
        // SAFETY: top-down 32-bit DIB, exactly width*height*4 bytes. The DC
        // is acquired and released on this window's owning thread.
        unsafe {
            let dc = GetDC(Some(self.window));
            if dc.is_invalid() {
                return Err("display closed".into());
            }
            let _ = StretchDIBits(
                dc,
                (self.rect.width - w) / 2,
                (self.rect.height - h) / 2,
                w,
                h,
                0,
                0,
                width as i32,
                height as i32,
                Some(self.pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            ReleaseDC(Some(self.window), dc);
        }
        Ok(())
    }
}
impl Drop for Display {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

use crate::encoding::{Control, Pacing, ViewerStatus, fit_height, scale_i420};
use std::{
    sync::{
        Arc,
        mpsc::{SyncSender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

/// An attached tile. Ignore delta frames until the decoder has a clean
/// starting point. A sequence gap forces the same recovery: baseline H.264
/// is one chain of predicted frames, so the last good picture stays up and
/// `status` tells the engine to ask the sharer for an IDR.
enum Work {
    Place(Surface),
    Frame(u64, bool, Vec<u8>),
}
pub struct Viewer(SyncSender<Work>, Arc<ViewerStatus>);

type FrameSink = dyn Fn(u64, u32, u32, Vec<u8>) + Send + Sync;
static FRAME_SINK: std::sync::OnceLock<Box<FrameSink>> = std::sync::OnceLock::new();

/// Install the native shell's renderer. In that process, the surface's
/// parent identifies the person whose frame goes to the shell.
pub fn set_frame_sink(sink: impl Fn(u64, u32, u32, Vec<u8>) + Send + Sync + 'static) {
    let _ = FRAME_SINK.set(Box::new(sink));
}

pub fn has_frame_sink() -> bool {
    FRAME_SINK.get().is_some()
}

impl Viewer {
    pub fn open(rect: Surface) -> Result<Self> {
        let (tx, rx) = sync_channel(crate::encoding::VIEWER_QUEUE);
        let status = Arc::new(ViewerStatus::default());
        let seen = status.clone();
        let trace = cfg!(debug_assertions) && std::env::var_os("INVID_TRACE_VIEWER").is_some();
        std::thread::Builder::new()
            .name("invid-display".into())
            .spawn(move || {
                let sink = FRAME_SINK.get();
                let mut display = if sink.is_some() {
                    None
                } else {
                    match Display::new(rect) {
                        Ok(display) => Some(display),
                        Err(error) => {
                            if trace {
                                eprintln!("share viewer: display creation failed: {error}");
                            }
                            return;
                        }
                    }
                };
                if trace {
                    eprintln!("share viewer: display created");
                }
                let mut drew_frame = false;
                let mut decoder: Option<((u32, u32, u32), FileDecoder)> = None;
                let mut next = None;
                loop {
                    if let Some(display) = &display {
                        display.pump();
                    }
                    let item = match rx.try_recv() {
                        Ok(work) => work,
                        Err(TryRecvError::Empty) => {
                            std::thread::sleep(Duration::from_millis(5));
                            continue;
                        }
                        Err(TryRecvError::Disconnected) => break,
                    };
                    match item {
                        Work::Place(rect) => {
                            if let Some(display) = &mut display {
                                let _ = display.place(rect);
                            }
                        }
                        Work::Frame(sequence, keyframe, bytes) => {
                            if bytes.len() <= 5 {
                                continue;
                            }
                            let w = u16::from_be_bytes([bytes[0], bytes[1]]) as u32;
                            let h = u16::from_be_bytes([bytes[2], bytes[3]]) as u32;
                            let fps = bytes[4] as u32;
                            if next.is_some_and(|n| sequence < n) {
                                continue;
                            }
                            if next != Some(sequence)
                                || decoder
                                    .as_ref()
                                    .is_some_and(|(size, _)| *size != (w, h, fps))
                            {
                                decoder = None
                            }
                            next = sequence.checked_add(1);
                            if decoder.is_none() && keyframe {
                                let limits = FileLimits {
                                    max_width: 3840,
                                    max_height: 2160,
                                    max_pixels: 3840 * 2160,
                                };
                                match FileDecoder::new(w, h, fps, limits) {
                                    Ok(codec) => decoder = Some(((w, h, fps), codec)),
                                    Err(error) if trace => {
                                        eprintln!("share viewer: decoder creation failed: {error}");
                                    }
                                    Err(_) => {}
                                }
                            }
                            let Some((_, codec)) = &mut decoder else {
                                seen.stalled();
                                continue;
                            };
                            match codec.push(&bytes[5..]) {
                                Ok(pictures) => {
                                    for picture in pictures {
                                        seen.shown();
                                        let result = if let Some(sink) = sink {
                                            let mut pixels = Vec::new();
                                            picture.to_bgra(&mut pixels).map(|()| {
                                                sink(
                                                    rect.parent as u64,
                                                    picture.width,
                                                    picture.height,
                                                    pixels,
                                                );
                                            })
                                        } else if let Some(display) = &mut display {
                                            display.draw(&picture)
                                        } else {
                                            continue;
                                        };
                                        if trace && !drew_frame {
                                            eprintln!("share viewer: first draw: {result:?}");
                                            drew_frame = true;
                                        }
                                    }
                                }
                                Err(error) => {
                                    if trace {
                                        eprintln!("share viewer: decode failed: {error}");
                                    }
                                    decoder = None;
                                    seen.stalled();
                                }
                            }
                        }
                    }
                }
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
    pub fn frame(&self, seq: u64, _time: u32, key: bool, data: Vec<u8>) {
        let _ = self.0.try_send(Work::Frame(seq, key, data));
    }
}

/// The share's encoder thread: samples are `[1, width (LE), height (LE),
/// I420…]`; frames come out with a 5-byte header (width and height
/// big-endian, fps as chosen). `control` carries the quality ladder's
/// bitrate, frame rate and height and keyframe requests; [`Pacing`] decides
/// when a new encoder is made (a size change, and every 2 s on a server
/// without keyframe requests) and when an IDR is forced instead. The
/// bitrate changes on the running encoder (`CODECAPI_AVEncCommonMeanBitRate`);
/// the frame rate only by leaving pictures out, so the encoder's budget per
/// picture stays as chosen and fewer pictures use less of the bitrate.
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
        std::thread::Builder::new()
            .name("invid-encode".into())
            .spawn(move || {
                let mut encoder: Option<Codec> = None;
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
                        let Some(smaller) = scale_i420(&sample[9..], (w, h), (tw, th)) else {
                            continue;
                        };
                        scaled = smaller;
                        &scaled[..]
                    };
                    if plan.rebuild || encoder.is_none() {
                        match Codec::new(true, tw, th, fps, plan.bitrate.unwrap_or(cap)) {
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
                        // Without forcing, the next IDR is the 10 s one.
                        if plan.force && codec.force_keyframe().is_err() {
                            pacing.rebuild_next();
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

/// What a [`FileDecoder`] holds a stream to: the player's size limits,
/// which an in-band size change must also respect.
#[derive(Clone, Copy, Debug)]
pub struct FileLimits {
    pub max_width: u32,
    pub max_height: u32,
    pub max_pixels: u64,
}

/// One decoded picture from a [`FileDecoder`]: I420 planes in `bytes`, each
/// starting at the shown picture's top-left corner (the decoder's display
/// aperture is already applied), with their own strides.
pub struct Picture {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub y: usize,
    pub u: usize,
    pub v: usize,
    pub y_stride: usize,
    pub uv_stride: usize,
}

impl Picture {
    fn to_bgra(&self, pixels: &mut Vec<u8>) -> Result<()> {
        let image = yuv::YuvPlanarImage {
            width: self.width,
            height: self.height,
            y_plane: &self.bytes[self.y..],
            y_stride: self.y_stride as u32,
            u_plane: &self.bytes[self.u..],
            u_stride: self.uv_stride as u32,
            v_plane: &self.bytes[self.v..],
            v_stride: self.uv_stride as u32,
        };
        pixels.resize((self.width * self.height * 4) as usize, 0);
        yuv::yuv420_to_bgra(
            &image,
            pixels,
            self.width * 4,
            yuv::YuvRange::Limited,
            yuv::YuvStandardMatrix::Bt709,
        )?;
        Ok(())
    }
}

/// Where the shown picture sits in the decoder's output buffers.
#[derive(Clone, Copy, Debug)]
struct Layout {
    /// Coded rows (1080p is coded as 1088).
    rows: usize,
    stride: usize,
    left: usize,
    top: usize,
    width: u32,
    height: u32,
    /// Bytes one output picture needs: three planes of `rows`.
    needed: usize,
}

/// The smallest picture Media Foundation's H.264 decoder takes.
pub const FILE_MIN_SIDE: u32 = 48;
/// The most outputs taken after one input, or while draining (more than
/// any H.264 stream holds for reordering).
const FILE_OUTPUTS: usize = 34;
/// The largest output buffer accepted from the decoder.
const FILE_BUFFER: u32 = 64 * 1024 * 1024;
/// The largest input sample (the player allows 4 MiB plus parameter sets).
const FILE_INPUT: usize = 8 * 1024 * 1024;

/// Media Foundation's H.264 decoder for recorded files (video attachments),
/// beside screen share's [`Codec`], which it leaves as it is. Unlike share
/// it keeps B-frames in display order (no low-latency mode), takes every
/// picture an input releases, drains the held pictures at the end, flushes
/// on seek, and follows the decoder's own output type: coded size, stride
/// and display aperture, rather than forcing width × height.
pub struct FileDecoder {
    transform: IMFTransform,
    limits: FileLimits,
    layout: Layout,
    time: i64,
    duration: i64,
    _foundation: Foundation,
}

impl FileDecoder {
    /// A decoder for a stream showing `width` × `height` at about `fps`.
    /// Refuses sizes below the decoder's minimum or beyond `limits`.
    pub fn new(width: u32, height: u32, fps: u32, limits: FileLimits) -> Result<Self> {
        if width < FILE_MIN_SIDE
            || height < FILE_MIN_SIDE
            || width > limits.max_width
            || height > limits.max_height
            || u64::from(width) * u64::from(height) > limits.max_pixels
            || limits.max_width > 8192
            || limits.max_height > 8192
        {
            return Err("unsupported video size".into());
        }
        let fps = fps.clamp(1, 120);
        let foundation = Foundation::new()?;
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            // MF_LOW_LATENCY stays off: it lets the decoder release pictures
            // before reordering, and files have B-frames.
            let coded = |n: u32| n.div_ceil(16) * 16;
            let h264 = format(&MFVideoFormat_H264, coded(width), coded(height), fps)?;
            transform.SetInputType(0, &h264, 0)?;
            let mut this = Self {
                transform,
                limits,
                layout: Layout {
                    rows: 0,
                    stride: 0,
                    left: 0,
                    top: 0,
                    width: 0,
                    height: 0,
                    needed: 0,
                },
                time: 0,
                duration: 10_000_000 / i64::from(fps),
                _foundation: foundation,
            };
            this.choose_output()?;
            this.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            this.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(this)
        }
    }

    /// Decodes one access unit (Annex B) and returns every picture it
    /// releases, in display order.
    pub fn push(&mut self, unit: &[u8]) -> Result<Vec<Picture>> {
        if unit.is_empty() || unit.len() > FILE_INPUT {
            return Err("invalid video sample".into());
        }
        let mut out = Vec::new();
        unsafe {
            let input = sample(unit.len().try_into()?, Some(unit))?;
            input.SetSampleTime(self.time)?;
            input.SetSampleDuration(self.duration)?;
            self.time = self.time.saturating_add(self.duration);
            match self.transform.ProcessInput(0, &input, 0) {
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    // Pictures are waiting: take them, then the input.
                    self.outputs(&mut out)?;
                    self.transform.ProcessInput(0, &input, 0)?;
                }
                other => other?,
            }
        }
        self.outputs(&mut out)?;
        Ok(out)
    }

    /// The end of the stream: returns the pictures the decoder still holds.
    /// Call [`flush`](Self::flush) before decoding again.
    pub fn drain(&mut self) -> Result<Vec<Picture>> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        let mut out = Vec::new();
        self.outputs(&mut out)?;
        Ok(out)
    }

    /// Discards everything held (for a seek or a replay) and starts a new
    /// stream; the next input must be a keyframe with its parameter sets.
    pub fn flush(&mut self) -> Result<()> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
        }
        self.time = 0;
        Ok(())
    }

    /// Takes the decoder's I420 output type (its own, with its coded size
    /// and stride) and works out where the shown picture is.
    fn choose_output(&mut self) -> Result<()> {
        unsafe {
            let mut chosen = None;
            for index in 0..64 {
                let media = match self.transform.GetOutputAvailableType(0, index) {
                    Ok(media) => media,
                    Err(e) if e.code() == MF_E_NO_MORE_TYPES => break,
                    Err(e) => return Err(e.into()),
                };
                let subtype = media.GetGUID(&MF_MT_SUBTYPE)?;
                if subtype == MFVideoFormat_I420 || subtype == MFVideoFormat_IYUV {
                    chosen = Some(media);
                    break;
                }
            }
            let media = chosen.ok_or("no I420 output")?;
            self.transform.SetOutputType(0, &media, 0)?;
            let current = self.transform.GetOutputCurrentType(0)?;
            self.layout = self.layout_of(&current)?;
        }
        Ok(())
    }

    fn layout_of(&self, media: &IMFMediaType) -> Result<Layout> {
        let size = unsafe { media.GetUINT64(&MF_MT_FRAME_SIZE)? };
        let (coded_w, coded_h) = ((size >> 32) as u32, size as u32);
        // Coded sizes are whole macroblocks at most 15 past the shown size.
        if coded_w == 0
            || coded_h == 0
            || coded_w % 2 != 0
            || coded_h % 2 != 0
            || coded_w > self.limits.max_width + 16
            || coded_h > self.limits.max_height + 16
        {
            return Err("unsupported video size".into());
        }
        let stride = match unsafe { media.GetUINT32(&MF_MT_DEFAULT_STRIDE) } {
            // A negative stride (bottom-up) reads as a huge u32: refused.
            Ok(stride) => stride,
            Err(_) => coded_w,
        };
        if stride < coded_w || stride % 2 != 0 || stride > coded_w * 2 + 256 {
            return Err("unsupported video stride".into());
        }
        let (mut left, mut top, mut width, mut height) = (0, 0, coded_w, coded_h);
        if let Some((x, y, w, h)) = aperture(media, coded_w, coded_h) {
            (left, top, width, height) = (x, y, w, h);
        }
        // Chroma starts on even pixels; a crop at an odd one moves by one.
        left &= !1;
        top &= !1;
        if width > self.limits.max_width
            || height > self.limits.max_height
            || u64::from(width) * u64::from(height) > self.limits.max_pixels
        {
            return Err("video too large".into());
        }
        let (stride, rows) = (stride as usize, coded_h as usize);
        let needed = stride
            .checked_mul(rows)
            .and_then(|luma| luma.checked_add(luma / 2))
            .ok_or("video too large")?;
        Ok(Layout {
            rows,
            stride,
            left: left as usize,
            top: top as usize,
            width,
            height,
            needed,
        })
    }

    /// Takes output until the decoder needs more input.
    fn outputs(&mut self, out: &mut Vec<Picture>) -> Result<()> {
        let mut changes = 0;
        let mut taken = 0;
        loop {
            match self.output()? {
                Output::Picture(picture) => {
                    taken += 1;
                    if taken > FILE_OUTPUTS {
                        return Err("too many video outputs".into());
                    }
                    out.push(picture);
                }
                Output::Changed => {
                    changes += 1;
                    if changes > 3 {
                        return Err("repeated video format changes".into());
                    }
                    self.choose_output()?;
                }
                Output::NeedInput => return Ok(()),
            }
        }
    }

    fn output(&mut self) -> Result<Output> {
        let layout = self.layout;
        unsafe {
            let info = self.transform.GetOutputStreamInfo(0)?;
            if info.cbSize > FILE_BUFFER {
                return Err("oversize video buffer".into());
            }
            let supplied = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
            let size = info.cbSize.max(u32::try_from(layout.needed)?);
            if size > FILE_BUFFER {
                return Err("oversize video buffer".into());
            }
            let mut buffer = MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(if supplied {
                    None
                } else {
                    Some(sample(size, None)?)
                }),
                ..Default::default()
            };
            let mut status = 0;
            let result =
                self.transform
                    .ProcessOutput(0, std::slice::from_mut(&mut buffer), &mut status);
            // Release both COM references on all return paths.
            let output = ManuallyDrop::take(&mut buffer.pSample);
            ManuallyDrop::drop(&mut buffer.pEvents);
            match result {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
                    return Ok(Output::NeedInput);
                }
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => return Ok(Output::Changed),
                other => other?,
            }
            let output = output.ok_or("missing video sample")?;
            let contiguous = output.ConvertToContiguousBuffer()?;
            let length = contiguous.GetCurrentLength()? as usize;
            if length < layout.needed {
                return Err("short video output".into());
            }
            let mut ptr = std::ptr::null_mut();
            let mut max = 0u32;
            contiguous.Lock(&mut ptr, Some(&raw mut max), None)?;
            if ptr.is_null() || (max as usize) < layout.needed {
                let _ = contiguous.Unlock();
                return Err("short video output".into());
            }
            // SAFETY: the buffer is locked and holds at least `needed`
            // bytes, checked against both its current and its maximum
            // length; only those bytes are read.
            let bytes = std::slice::from_raw_parts(ptr, layout.needed).to_vec();
            contiguous.Unlock()?;
            Ok(Output::Picture(picture(bytes, &layout)?))
        }
    }
}

enum Output {
    Picture(Picture),
    Changed,
    NeedInput,
}

/// The planes of one I420 output, from the shown corner, checked to lie
/// inside `bytes`.
fn picture(bytes: Vec<u8>, layout: &Layout) -> Result<Picture> {
    let (stride, rows) = (layout.stride, layout.rows);
    let uv_stride = stride / 2;
    let u_plane = stride * rows;
    let v_plane = u_plane + uv_stride * (rows / 2);
    let (w, h) = (layout.width as usize, layout.height as usize);
    let y = layout.top * stride + layout.left;
    let chroma = (layout.top / 2) * uv_stride + layout.left / 2;
    let (u, v) = (u_plane + chroma, v_plane + chroma);
    // The last byte each plane's shown part reads.
    let fits = |start: usize, stride: usize, w: usize, h: usize, end: usize| {
        h.checked_sub(1)
            .and_then(|r| r.checked_mul(stride))
            .and_then(|o| o.checked_add(start))
            .and_then(|o| o.checked_add(w))
            .is_some_and(|last| w <= stride && last <= end)
    };
    if w == 0
        || h == 0
        || !fits(y, stride, w, h, u_plane)
        || !fits(u, uv_stride, w.div_ceil(2), h.div_ceil(2), v_plane)
        || !fits(v, uv_stride, w.div_ceil(2), h.div_ceil(2), bytes.len())
    {
        return Err("video aperture outside its buffer".into());
    }
    Ok(Picture {
        bytes,
        width: layout.width,
        height: layout.height,
        y,
        u,
        v,
        y_stride: stride,
        uv_stride,
    })
}

/// The decoder's display aperture (left, top, width, height) when it gives
/// one that lies inside the coded picture. MFVideoArea: two MFOffsets
/// (u16 fraction, i16 value) then a SIZE (two i32).
fn aperture(media: &IMFMediaType, coded_w: u32, coded_h: u32) -> Option<(u32, u32, u32, u32)> {
    for key in [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE] {
        let mut blob = [0u8; 16];
        let mut size = 0u32;
        if unsafe { media.GetBlob(key, &mut blob, Some(&raw mut size)) }.is_err() || size != 16 {
            continue;
        }
        let x = i16::from_le_bytes([blob[2], blob[3]]);
        let y = i16::from_le_bytes([blob[6], blob[7]]);
        let w = i32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]);
        let h = i32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
        let (Ok(x), Ok(y), Ok(w), Ok(h)) = (
            u32::try_from(x),
            u32::try_from(y),
            u32::try_from(w),
            u32::try_from(h),
        ) else {
            continue;
        };
        if w > 0 && h > 0 && x + w <= coded_w && y + h <= coded_h {
            return Some((x, y, w, h));
        }
    }
    None
}
