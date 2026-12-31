//! Attachments in a voice channel's chat: pictures (animated GIF and WebP
//! play, unless motion is reduced), sound with an inline player, and video
//! as a card with Save. The core fetches and decrypts each in memory; the
//! decoding here runs off the interface thread, within bounds.
use gpui::RenderImage;
use image::{
    AnimationDecoder, Frame, ImageDecoder, ImageFormat, ImageReader, Limits, RgbaImage,
    codecs::{gif::GifDecoder, webp::WebPDecoder},
};
use std::{io::Cursor, sync::Arc};

const MAX_SIDE: u32 = 8192;
const MAX_FRAME_PIXELS: u64 = 20_000_000;
const MAX_DECODED_PIXELS: u64 = 40_000_000;
const MAX_FRAMES: usize = 256;
/// Pictures in the chat are drawn at most this size a side; the lightbox
/// gets the same, so one decode serves both.
pub const VIEW_SIDE: u32 = 1280;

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

/// Scales down to `side` and swaps to BGRA, as GPUI's atlas takes.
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
            // Too long to hold: the first frame alone.
            frames.truncate(1);
            break;
        }
        let frame = frame.ok()?;
        // Browsers play delays under 20 ms at 100 ms; GPUI at 20 ms.
        let delay = frame.delay();
        let (numer, denom) = delay.numer_denom_ms();
        let delay = if u64::from(numer) < u64::from(denom) * 20 {
            image::Delay::from_numer_denom_ms(100, 1)
        } else {
            delay
        };
        frames.push(Frame::from_parts(
            bgra(frame.into_buffer(), side),
            0,
            0,
            delay,
        ));
        if still {
            break;
        }
    }
    (!frames.is_empty()).then(|| Arc::new(RenderImage::new(frames)))
}

/// A picture attachment for the chat. GIF and animated WebP keep their
/// frames unless `still` (reduced motion). None for anything unreadable.
pub fn decode(bytes: &[u8], mime: &str, still: bool) -> Option<Arc<RenderImage>> {
    decode_within(bytes, mime, VIEW_SIDE, still)
}

/// One that is only drawn as small as a profile picture, and as still: each
/// message of a webhook brings its own.
pub fn decode_icon(bytes: &[u8], mime: &str) -> Option<Arc<RenderImage>> {
    decode_within(bytes, mime, invid_core::avatars::SIZE, true)
}

fn decode_within(bytes: &[u8], mime: &str, side: u32, still: bool) -> Option<Arc<RenderImage>> {
    let cursor = Cursor::new(bytes);
    let format = match mime {
        "image/gif" => return animated(GifDecoder::new(cursor).ok()?, side, still),
        "image/webp" => {
            let decoder = WebPDecoder::new(cursor.clone()).ok()?;
            if decoder.has_animation() {
                return animated(decoder, side, still);
            }
            ImageFormat::WebP
        }
        "image/jpeg" => ImageFormat::Jpeg,
        "image/png" => ImageFormat::Png,
        _ => image::guess_format(bytes).ok()?,
    };
    let mut reader = ImageReader::with_format(cursor, format);
    reader.limits(limits());
    let decoder = reader.into_decoder().ok()?;
    pixels(decoder.dimensions())?;
    let image = image::DynamicImage::from_decoder(decoder)
        .ok()?
        .into_rgba8();
    Some(Arc::new(RenderImage::new([Frame::new(bgra(image, side))])))
}

/// The size a picture is drawn in the chat (`.vmedia img`: at most 400
/// wide and 300 tall, never larger than itself).
pub fn fit(width: f32, height: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    if width <= 0. || height <= 0. {
        return (max_w, max_h);
    }
    let scale = (max_w / width).min(max_h / height).min(1.);
    ((width * scale).round(), (height * scale).round())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Delay, Rgba, codecs::gif::GifEncoder};

    fn gif(frames: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = GifEncoder::new(&mut out);
            for i in 0..frames {
                let image = RgbaImage::from_pixel(4, 3, Rgba([i as u8 * 40, 0, 0, 255]));
                encoder
                    .encode_frame(Frame::from_parts(
                        image,
                        0,
                        0,
                        Delay::from_numer_denom_ms(50, 1),
                    ))
                    .unwrap();
            }
        }
        out
    }

    #[test]
    fn gifs_animate_unless_motion_is_reduced() {
        let bytes = gif(3);
        let moving = decode(&bytes, "image/gif", false).unwrap();
        assert_eq!(moving.frame_count(), 3);
        let still = decode(&bytes, "image/gif", true).unwrap();
        assert_eq!(still.frame_count(), 1);
        assert!(decode(b"not a picture", "image/png", false).is_none());
        assert_eq!(decode_icon(&bytes, "image/gif").unwrap().frame_count(), 1);
        let mut large = Cursor::new(Vec::new());
        RgbaImage::new(1000, 500)
            .write_to(&mut large, ImageFormat::Png)
            .unwrap();
        let icon = decode_icon(large.get_ref(), "image/png").unwrap();
        assert_eq!((icon.size(0).width.0, icon.size(0).height.0), (256, 128));
    }

    #[test]
    fn pictures_fit_their_box() {
        assert_eq!(fit(800., 600., 400., 300.), (400., 300.));
        assert_eq!(fit(100., 50., 400., 300.), (100., 50.));
        assert_eq!(fit(300., 1200., 400., 300.), (75., 300.));
    }
}
