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
    pub fn draw(&mut self, width: u32, height: u32, planes: &[u8]) -> Result<()> {
        if width == 0
            || height == 0
            || width > 3840
            || height > 2160
            || width % 2 != 0
            || height % 2 != 0
        {
            return Err("invalid dimensions".into());
        }
        let len = (width * height) as usize;
        if planes.len() != len * 3 / 2 {
            return Err("invalid frame".into());
        }
        let image = yuv::YuvPlanarImage {
            width,
            height,
            y_plane: &planes[..len],
            y_stride: width,
            u_plane: &planes[len..len + len / 4],
            u_stride: width / 2,
            v_plane: &planes[len + len / 4..],
            v_stride: width / 2,
        };
        self.pixels.resize(len * 4, 0);
        yuv::yuv420_to_bgra(
            &image,
            &mut self.pixels,
            width * 4,
            yuv::YuvRange::Limited,
            yuv::YuvStandardMatrix::Bt709,
        )?;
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

use std::{
    sync::{
        Arc,
        mpsc::{SyncSender, TryRecvError, sync_channel},
    },
    time::{Duration, Instant},
};

/// An attached tile. Ignore delta frames until the decoder has a clean
/// starting point. A sequence gap forces the same recovery.
enum Work {
    Place(Surface),
    Frame(u64, u32, bool, Vec<u8>),
}
pub struct Viewer(SyncSender<Work>);
impl Viewer {
    pub fn open(rect: Surface) -> Result<Self> {
        let (tx, rx) = sync_channel(3);
        std::thread::Builder::new()
            .name("invid-display".into())
            .spawn(move || {
                let Ok(mut display) = Display::new(rect) else {
                    return;
                };
                let mut decoder: Option<((u32, u32, u32), Codec)> = None;
                let mut next = None;
                loop {
                    display.pump();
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
                            let _ = display.place(rect);
                        }
                        Work::Frame(sequence, time, keyframe, bytes) => {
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
                                decoder = Codec::new(false, w, h, fps, 0)
                                    .ok()
                                    .map(|codec| ((w, h, fps), codec));
                            }
                            let Some((_, codec)) = &mut decoder else {
                                continue;
                            };
                            match codec.push(&bytes[5..], time) {
                                Ok(Some(frame)) => {
                                    let _ = display.draw(w, h, &frame.bytes);
                                }
                                Ok(None) => {}
                                Err(_) => decoder = None,
                            }
                        }
                    }
                }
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

pub struct Encoder(SyncSender<(Arc<Vec<u8>>, u32)>);
impl Encoder {
    pub fn start(
        fps: u32,
        bitrate: u32,
        quality: Arc<std::sync::atomic::AtomicU32>,
        mut output: impl FnMut(Result<Frame>) -> bool + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = sync_channel::<(Arc<Vec<u8>>, u32)>(1);
        std::thread::Builder::new()
            .name("invid-encode".into())
            .spawn(move || {
                let mut encoder: Option<((u32, u32), Codec, Instant)> = None;
                for (sample, time) in rx {
                    if sample.len() <= 9 || sample[0] != 1 {
                        continue;
                    }
                    let w = u32::from_le_bytes(sample[1..5].try_into().unwrap());
                    let h = u32::from_le_bytes(sample[5..9].try_into().unwrap());
                    // Refresh parameter sets and an IDR for late joins and loss.
                    if encoder.as_ref().is_none_or(|(size, _, born)| {
                        *size != (w, h) || born.elapsed() >= Duration::from_secs(2)
                    }) {
                        let percent = quality
                            .load(std::sync::atomic::Ordering::Relaxed)
                            .clamp(20, 100);
                        let limit = bitrate.min(6_000_000) * percent / 100;
                        match Codec::new(true, w, h, fps, limit) {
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
