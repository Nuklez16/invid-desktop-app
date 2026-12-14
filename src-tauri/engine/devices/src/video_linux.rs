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
    formats::YUVSource,
};
use std::{
    path::PathBuf,
    sync::{
        Arc, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{SyncSender, sync_channel},
    },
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
