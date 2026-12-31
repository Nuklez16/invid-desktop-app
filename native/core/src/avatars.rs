//! Profile pictures from Invid.au, fetched only from the fixed origin's
//! `/uploads/avatars/` folder without credentials, bounded in size and
//! dimensions, decoded here and kept in memory for the run.
//!
//! The UI never decodes website bytes itself: it draws the RGBA pixels of an
//! `Avatar`. A picture that fails is remembered for a while so a broken one
//! is not fetched again on every redraw; the UI shows the default picture.
use crate::account::Site;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// The largest picture file accepted.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
/// The largest source width or height decoded.
const MAX_SIDE: u32 = 4096;
/// Pictures are reduced to fit this many pixels a side.
pub const SIZE: u32 = 256;
/// Pictures kept at once; the oldest is dropped first.
const MAX_CACHED: usize = 512;
/// How long a failed picture is left before it is tried again.
const RETRY: Duration = Duration::from_secs(300);
const SITE: &str = "https://invid.au";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a picture path on the website's avatar folder.
    Rejected,
    Network,
    /// Too large, not a picture, or a picture that does not decode.
    Invalid,
    Cancelled,
}

/// A decoded picture: `width * height` RGBA pixels, at most `SIZE` a side.
#[derive(Clone, PartialEq, Eq)]
pub struct Avatar {
    pub width: u32,
    pub height: u32,
    rgba: Arc<[u8]>,
}

impl std::fmt::Debug for Avatar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Avatar({}x{})", self.width, self.height)
    }
}

impl Avatar {
    /// Pixels in RGBA order, row by row.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Pixels in BGRA order, as GPUI's render images take them.
    pub fn bgra(&self) -> Vec<u8> {
        let mut out = self.rgba.to_vec();
        for px in out.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
        }
        out
    }
}

/// A website avatar URL or path reduced to a request path, or None for
/// anything off the avatar folder, the default picture, or ambiguous paths.
pub fn avatar_path(url: &str) -> Option<String> {
    let path = url.strip_prefix(SITE).unwrap_or(url);
    let lower = path.to_ascii_lowercase();
    let ok = path.len() <= 512
        && path.starts_with("/uploads/avatars/")
        && path.len() > "/uploads/avatars/".len()
        && path != "/uploads/avatars/default.png"
        && !path.contains("..")
        && !path.contains("//")
        && !["%2e", "%2f", "%5c", "%00"]
            .iter()
            .any(|bad| lower.contains(bad))
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/_-.%".contains(&c));
    ok.then(|| path.to_owned())
}

/// Decode a picture's bytes into a bounded RGBA image. Only PNG, JPEG, WebP
/// and GIF (first frame) are read, with the decoder's size limits set.
pub fn decode(data: &[u8]) -> Result<Avatar, Error> {
    bounded(data, MAX_BYTES, MAX_SIDE, SIZE)
}

/// The largest side of a decoded attachment picture.
pub const PICTURE: u32 = 2048;

/// Decode an image attachment as `decode` does, for larger pictures: up to
/// 8192 pixels a side in, scaled to at most `PICTURE` a side.
pub fn picture(data: &[u8]) -> Result<Avatar, Error> {
    bounded(data, 64 * 1024 * 1024, 8192, PICTURE)
}

/// The largest file the server fetches for a webhook's message, and the most
/// pixels one may have.
pub(crate) const FETCHED_BYTES: usize = 2 * 1024 * 1024;
const FETCHED_PIXELS: u64 = 20_000_000;

/// How many of these pictures are decoded at once, here and in the shell.
static DECODES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// Leave to decode a picture the server fetched, held until that is done.
pub struct DecodeTurn(#[allow(dead_code)] tokio::sync::SemaphorePermit<'static>);

/// Waits for a turn to decode one: a message brings several, and a channel
/// may show many such messages at once.
pub async fn decode_turn() -> DecodeTurn {
    DecodeTurn(DECODES.acquire().await.expect("never closed"))
}

/// Whether a picture the server fetched for a webhook's message decodes as
/// `picture` has it. Anyone who may post chooses it and the server looks at
/// its first bytes alone, so how much it unpacks to is held down as well: by
/// its pixels, and to a byte for each of their colours. The caller has its
/// [`decode_turn`].
pub(crate) fn fetched(data: &[u8]) -> Result<(), Error> {
    use image::ImageDecoder;
    let decoder = reader(data, FETCHED_BYTES, 8192)?
        .into_decoder()
        .map_err(|_| Error::Invalid)?;
    let (width, height) = decoder.dimensions();
    let colour = decoder.color_type();
    if !(1..=FETCHED_PIXELS).contains(&(u64::from(width) * u64::from(height)))
        || colour.bytes_per_pixel() > colour.channel_count()
    {
        return Err(Error::Invalid);
    }
    let image = image::DynamicImage::from_decoder(decoder);
    image.map(drop).map_err(|_| Error::Invalid)
}

/// Decode a link preview's picture (`crate::link_preview`): up to 5 MiB
/// and 4096 pixels a side in, scaled to at most 960 a side.
pub(crate) fn preview_source(data: &[u8]) -> Result<Avatar, Error> {
    bounded(data, 5 * 1024 * 1024, 4096, 960)
}

/// Decode a server's icon: the square in the middle of the picture, at most
/// `SIZE` a side.
pub fn icon(data: &[u8]) -> Result<Avatar, Error> {
    let image = open(data, MAX_BYTES, MAX_SIDE)?;
    let side = image.width().min(image.height());
    let image = if image.width() != image.height() || side > SIZE {
        let side = side.min(SIZE);
        image.resize_to_fill(side, side, image::imageops::FilterType::Triangle)
    } else {
        image
    };
    Ok(pixels(image))
}

/// The square in the middle of a picture, at most `side` a side; None when
/// it is that already.
pub(crate) fn squared(data: &[u8], side: u32) -> Result<Option<image::RgbaImage>, Error> {
    let image = open(data, MAX_BYTES, MAX_SIDE)?;
    let (width, height) = (image.width(), image.height());
    if width == height && width <= side {
        return Ok(None);
    }
    let side = side.min(width).min(height);
    let filter = image::imageops::FilterType::Lanczos3;
    Ok(Some(image.resize_to_fill(side, side, filter).into_rgba8()))
}

fn bounded(data: &[u8], max_bytes: usize, max_side: u32, out: u32) -> Result<Avatar, Error> {
    let image = open(data, max_bytes, max_side)?;
    Ok(pixels(if image.width() > out || image.height() > out {
        image.thumbnail(out, out)
    } else {
        image
    }))
}

/// A picture of a type read here, decoded within bounds.
fn open(data: &[u8], max_bytes: usize, max_side: u32) -> Result<image::DynamicImage, Error> {
    let image = reader(data, max_bytes, max_side)?
        .decode()
        .map_err(|_| Error::Invalid)?;
    if image.width() == 0 || image.height() == 0 {
        return Err(Error::Invalid);
    }
    Ok(image)
}

fn reader(
    data: &[u8],
    max_bytes: usize,
    max_side: u32,
) -> Result<image::ImageReader<std::io::Cursor<&[u8]>>, Error> {
    use image::{ImageFormat, ImageReader, Limits};
    if data.len() > max_bytes {
        return Err(Error::Invalid);
    }
    let format = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if data.starts_with(b"\xff\xd8\xff") {
        ImageFormat::Jpeg
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        ImageFormat::WebP
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        ImageFormat::Gif
    } else {
        return Err(Error::Invalid);
    };
    let mut reader = ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(320 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader)
}

fn pixels(image: image::DynamicImage) -> Avatar {
    let rgba = image.into_rgba8();
    let (width, height) = rgba.dimensions();
    Avatar {
        width,
        height,
        rgba: rgba.into_raw().into(),
    }
}

enum Entry {
    Ready(Arc<Avatar>),
    Failed(Instant),
}

#[derive(Default)]
struct Cache {
    entries: HashMap<String, Entry>,
    order: VecDeque<String>,
}

impl Cache {
    fn put(&mut self, path: String, entry: Entry) {
        if self.entries.insert(path.clone(), entry).is_none() {
            self.order.push_back(path);
        }
        while self.order.len() > MAX_CACHED {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
    }
}

/// The run's picture cache. Clones share it.
#[derive(Clone)]
pub struct Avatars {
    runtime: tokio::runtime::Handle,
    cache: Arc<Mutex<Cache>>,
}

impl Avatars {
    pub(crate) fn new(runtime: tokio::runtime::Handle) -> Self {
        Self {
            runtime,
            cache: Default::default(),
        }
    }

    /// A picture already fetched, without waiting; None while it loads or
    /// when it failed (the UI draws the default picture).
    pub fn cached(&self, url: &str) -> Option<Arc<Avatar>> {
        let path = avatar_path(url)?;
        let cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        match cache.entries.get(&path) {
            Some(Entry::Ready(a)) => Some(a.clone()),
            _ => None,
        }
    }

    /// Fetch and decode a picture, or return the cached one. A failure is
    /// remembered for five minutes. Dropping the future cancels the fetch.
    pub fn fetch(&self, url: &str) -> impl Future<Output = Result<Arc<Avatar>, Error>> + use<> {
        let path = avatar_path(url);
        let cache = self.cache.clone();
        let job = self.runtime.spawn(async move {
            let path = path.ok_or(Error::Rejected)?;
            {
                let held = cache.lock().unwrap_or_else(|p| p.into_inner());
                match held.entries.get(&path) {
                    Some(Entry::Ready(a)) => return Ok(a.clone()),
                    Some(Entry::Failed(at)) if at.elapsed() < RETRY => {
                        return Err(Error::Invalid);
                    }
                    _ => {}
                }
            }
            let result = match Site::avatar_bytes(&path, MAX_BYTES).await {
                Ok(Some(bytes)) => tokio::task::spawn_blocking(move || decode(&bytes))
                    .await
                    .map_err(|_| Error::Cancelled)?,
                Ok(None) => Err(Error::Invalid),
                Err(crate::account::Error::Invalid) => Err(Error::Invalid),
                Err(_) => Err(Error::Network),
            };
            let mut held = cache.lock().unwrap_or_else(|p| p.into_inner());
            match result {
                Ok(avatar) => {
                    let avatar = Arc::new(avatar);
                    held.put(path, Entry::Ready(avatar.clone()));
                    Ok(avatar)
                }
                Err(e) => {
                    // A network failure is tried again on the next request.
                    if e == Error::Invalid {
                        held.put(path, Entry::Failed(Instant::now()));
                    }
                    Err(e)
                }
            }
        });
        let abort = job.abort_handle();
        struct Cancel(tokio::task::AbortHandle);
        impl Drop for Cancel {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let cancel = Cancel(abort);
        async move {
            let _cancel = cancel;
            job.await.map_err(|_| Error::Cancelled)?
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_avatar_folder_paths_are_requested() {
        assert_eq!(
            avatar_path("https://invid.au/uploads/avatars/lockjaw.png").as_deref(),
            Some("/uploads/avatars/lockjaw.png")
        );
        assert_eq!(
            avatar_path("/uploads/avatars/a/b_c-1.webp").as_deref(),
            Some("/uploads/avatars/a/b_c-1.webp")
        );
        for bad in [
            "https://evil.example/uploads/avatars/x.png",
            "http://invid.au/uploads/avatars/x.png",
            "/uploads/avatars/",
            "/uploads/avatars/default.png",
            "/uploads/avatars/../mobile/x",
            "/uploads/avatars/%2e%2e/x",
            "/uploads/avatars/%2F/x",
            "/uploads/avatars//x",
            "/uploads/avatars/x.png?y=1",
            "/uploads/other/x.png",
            "/mobile/messages/media/x",
            "/uploads/avatars/x y.png",
            "/uploads/avatars/x\n.png",
        ] {
            assert_eq!(avatar_path(bad), None, "{bad}");
        }
        assert_eq!(
            avatar_path(&format!("/uploads/avatars/{}", "a".repeat(600))),
            None
        );
    }

    #[tokio::test]
    async fn only_two_fetched_pictures_are_decoded_at_once() {
        use futures_util::FutureExt;
        let first = decode_turn().await;
        let _second = decode_turn().await;
        assert!(decode_turn().now_or_never().is_none());
        drop(first);
        decode_turn().await;
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn pictures_decode_bounded_and_small() {
        let a = decode(&png(4, 2)).unwrap();
        assert_eq!((a.width, a.height), (4, 2));
        assert_eq!(&a.rgba()[..4], &[10, 20, 30, 255]);
        assert_eq!(&a.bgra()[..4], &[30, 20, 10, 255]);
        let big = decode(&png(1024, 512)).unwrap();
        assert_eq!((big.width, big.height), (256, 128));
        assert_eq!(big.rgba().len(), 256 * 128 * 4);
    }

    #[test]
    fn hostile_pictures_are_refused() {
        assert_eq!(decode(b"<svg/>"), Err(Error::Invalid));
        assert_eq!(decode(b"\x89PNG\r\n\x1a\ntruncated"), Err(Error::Invalid));
        assert_eq!(decode(&vec![0; MAX_BYTES + 1]), Err(Error::Invalid));
        // A PNG header claiming a huge picture is refused before allocating it.
        let mut huge = png(1, 1);
        huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&100_000u32.to_be_bytes());
        assert_eq!(decode(&huge), Err(Error::Invalid));
        assert_eq!(decode(&png(MAX_SIDE + 1, 1)), Err(Error::Invalid));
    }

    #[test]
    fn the_cache_is_bounded() {
        let mut cache = Cache::default();
        for i in 0..MAX_CACHED + 10 {
            cache.put(
                format!("/uploads/avatars/{i}"),
                Entry::Failed(Instant::now()),
            );
        }
        assert_eq!(cache.entries.len(), MAX_CACHED);
        assert!(!cache.entries.contains_key("/uploads/avatars/0"));
    }
}
