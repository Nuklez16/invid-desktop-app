//! Photos for the window: decoded off the UI thread within fixed limits,
//! scaled to what is shown (`.photo` is at most 320x280; the viewer is
//! larger), with GIF and WebP animation kept for the viewer and messages.
use gpui::RenderImage;
use image::{
    AnimationDecoder, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use invid_core::inbox::{Photo, PhotoKind};
use std::{io::Cursor, sync::Arc};

const MAX_SIDE: u32 = 8192;
const MAX_FRAME_PIXELS: u64 = 20_000_000;
const MAX_DECODED_PIXELS: u64 = 40_000_000;
const MAX_FRAMES: usize = 256;
/// Pictures in messages and the composer's tray.
pub const INLINE_SIDE: u32 = 640;
/// The viewer.
pub const VIEW_SIDE: u32 = 1600;
fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits
}

fn pixels((width, height): (u32, u32)) -> Option<u64> {
    let pixels = u64::from(width) * u64::from(height);
    (width <= MAX_SIDE && height <= MAX_SIDE && (1..=MAX_FRAME_PIXELS).contains(&pixels))
        .then_some(pixels)
}

fn bgra(mut image: RgbaImage, side: u32) -> RgbaImage {
    let size = image.width().max(image.height());
    if size > side {
        let width = (image.width() * side / size).max(1);
        let height = (image.height() * side / size).max(1);
        image =
            image::imageops::resize(&image, width, height, image::imageops::FilterType::Triangle);
    }
    for pixel in image.as_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image
}

fn animated<'a>(
    mut decoder: impl AnimationDecoder<'a> + ImageDecoder + 'a,
    side: u32,
    still: bool,
) -> Option<Arc<RenderImage>> {
    let pixels = pixels(decoder.dimensions())?;
    decoder.set_limits(limits()).ok()?;
    let mut frames = Vec::new();
    for (index, frame) in decoder.into_frames().enumerate() {
        if index == MAX_FRAMES || (index as u64 + 1) * pixels > MAX_DECODED_PIXELS {
            return None;
        }
        let frame = frame.ok()?;
        if frames.is_empty() || !still {
            let delay = frame.delay();
            let delay =
                if u64::from(delay.numer_denom_ms().0) < u64::from(delay.numer_denom_ms().1) * 20 {
                    image::Delay::from_numer_denom_ms(20, 1)
                } else {
                    delay
                };
            frames.push(Frame::from_parts(
                bgra(frame.into_buffer(), side),
                0,
                0,
                delay,
            ));
        }
    }
    (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)))
}

/// Decode at most `side` pixels on the longer edge; `still` keeps one frame.
pub fn decode(photo: &Photo, side: u32, still: bool) -> Option<Arc<RenderImage>> {
    let bytes = Cursor::new(photo.as_bytes());
    let format = match photo.kind() {
        PhotoKind::Gif => return animated(GifDecoder::new(bytes).ok()?, side, still),
        PhotoKind::Webp => {
            let decoder = WebPDecoder::new(bytes.clone()).ok()?;
            if decoder.has_animation() {
                return animated(decoder, side, still);
            }
            ImageFormat::WebP
        }
        PhotoKind::Jpeg => ImageFormat::Jpeg,
        PhotoKind::Png => ImageFormat::Png,
    };
    let mut reader = ImageReader::with_format(bytes, format);
    reader.limits(limits());
    let mut decoder = reader.into_decoder().ok()?;
    pixels(decoder.dimensions())?;
    // Turn camera photos upright from their EXIF orientation, as browsers do.
    let orientation = decoder.orientation().ok();
    let mut image = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        image.apply_orientation(orientation);
    }
    let image = image.into_rgba8();
    Some(Arc::new(RenderImage::new([Frame::new(bgra(image, side))])))
}

/// The size a photo is drawn at in a message: its own, scaled down to fit
/// 320x280 (`.photo`'s max-width and max-height).
pub fn fitted(image: &RenderImage, max_w: f32, max_h: f32) -> (f32, f32) {
    let size = image.size(0);
    let (w, h) = (size.width.0 as f32, size.height.0 as f32);
    if w <= 0. || h <= 0. {
        return (max_w, max_h);
    }
    let scale = (max_w / w).min(max_h / h).min(1.);
    (w * scale, h * scale)
}

/// The clipboard's form of a photo.
pub fn clipboard_image(photo: &Photo) -> gpui::Image {
    let format = match photo.kind() {
        PhotoKind::Jpeg => gpui::ImageFormat::Jpeg,
        PhotoKind::Png => gpui::ImageFormat::Png,
        PhotoKind::Webp => gpui::ImageFormat::Webp,
        PhotoKind::Gif => gpui::ImageFormat::Gif,
    };
    gpui::Image::from_bytes(format, photo.as_bytes().to_vec())
}

/// A file name for Save photo (`invid-photo-xxxxxxxx.jpg`).
pub fn file_name(key: &str, photo: &Photo) -> String {
    let tail: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .take(8)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let ext = match photo.kind() {
        PhotoKind::Jpeg => "jpg",
        PhotoKind::Png => "png",
        PhotoKind::Webp => "webp",
        PhotoKind::Gif => "gif",
    };
    format!("invid-photo-{tail}.{ext}")
}
