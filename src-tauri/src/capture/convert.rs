//! Sizing and colour conversion of captured frames.

use fast_image_resize::images::{Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use yuv::{BufferStoreMut, YuvConversionMode, YuvPlanarImageMut, YuvRange, YuvStandardMatrix};

use super::feed::{VIDEO_HEADER, video_header};

/// The largest even size with the source's shape that fits inside the box,
/// never larger than the source itself.
pub fn fit(source: (u32, u32), bounds: (u32, u32)) -> (u32, u32) {
    let (width, height) = (source.0.max(1) as f64, source.1.max(1) as f64);
    let scale = (bounds.0 as f64 / width).min(bounds.1 as f64 / height).min(1.0);
    let even = |value: f64| ((value.round() as u32) & !1).max(2);
    (even(width * scale), even(height * scale))
}

/// The size of a source's picture in the picker: about 320 pixels wide.
/// Windows only: Linux's picker is the desktop's own.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn thumbnail_size(source: (u32, u32)) -> (u32, u32) {
    let (width, height) = (source.0.max(1) as f64, source.1.max(1) as f64);
    let scale = (320.0 / width).min(320.0 / height).min(1.0);
    (((width * scale).round() as u32).max(1), ((height * scale).round() as u32).max(1))
}

/// Turns captured frames into video messages, keeping its buffers between
/// frames.
#[derive(Default)]
pub struct Converter {
    resizer: Resizer,
    scaled: Vec<u8>,
}

impl Converter {
    /// A video message from a BGRA frame without row padding, scaled to
    /// `size` (even) and converted to I420 with BT.709 limited range, which
    /// is what browsers assume for video of this size.
    pub fn video_message(
        &mut self,
        bgra: &[u8],
        source: (u32, u32),
        size: (u32, u32),
    ) -> Result<Vec<u8>, String> {
        let (width, height) = size;
        let pixels = if source == size {
            bgra
        } else {
            let from = ImageRef::new(source.0, source.1, bgra, PixelType::U8x4).map_err(|error| error.to_string())?;
            self.scaled.resize(width as usize * height as usize * 4, 0);
            let mut to = Image::from_slice_u8(width, height, &mut self.scaled, PixelType::U8x4)
                .map_err(|error| error.to_string())?;
            // Alpha is ignored: Windows fills it but it means nothing here.
            let options =
                ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear)).use_alpha(false);
            self.resizer.resize(&from, &mut to, &options).map_err(|error| error.to_string())?;
            &self.scaled[..]
        };

        let luma = width as usize * height as usize;
        let chroma = luma / 4;
        let mut message = vec![0u8; VIDEO_HEADER + luma + 2 * chroma];
        message[..VIDEO_HEADER].copy_from_slice(&video_header(width, height));
        let (y, rest) = message[VIDEO_HEADER..].split_at_mut(luma);
        let (u, v) = rest.split_at_mut(chroma);
        let mut planes = YuvPlanarImageMut {
            y_plane: BufferStoreMut::Borrowed(y),
            y_stride: width,
            u_plane: BufferStoreMut::Borrowed(u),
            u_stride: width / 2,
            v_plane: BufferStoreMut::Borrowed(v),
            v_stride: width / 2,
            width,
            height,
        };
        yuv::bgra_to_yuv420(
            &mut planes,
            pixels,
            width * 4,
            YuvRange::Limited,
            YuvStandardMatrix::Bt709,
            YuvConversionMode::Balanced,
        )
        .map_err(|error| error.to_string())?;
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_inside_the_box_with_even_sides() {
        assert_eq!(fit((2560, 1440), (1920, 1080)), (1920, 1080));
        assert_eq!(fit((3440, 1440), (1920, 1080)), (1920, 804));
        assert_eq!(fit((1080, 1920), (1920, 1080)), (608, 1080));
        // Never scaled up, and odd window sizes come out even.
        assert_eq!(fit((1280, 720), (1920, 1080)), (1280, 720));
        assert_eq!(fit((801, 603), (1920, 1080)), (800, 602));
        assert_eq!(fit((1, 1), (1280, 720)), (2, 2));
        assert_eq!(fit((0, 0), (1280, 720)), (2, 2));
    }

    #[test]
    fn sizes_thumbnails() {
        assert_eq!(thumbnail_size((2560, 1440)), (320, 180));
        assert_eq!(thumbnail_size((1080, 1920)), (180, 320));
        assert_eq!(thumbnail_size((200, 100)), (200, 100));
        assert_eq!(thumbnail_size((5000, 1)), (320, 1));
    }

    fn convert(pixel: [u8; 4], source: (u32, u32), size: (u32, u32)) -> Vec<u8> {
        let bgra: Vec<u8> = pixel.iter().copied().cycle().take(source.0 as usize * source.1 as usize * 4).collect();
        Converter::default().video_message(&bgra, source, size).unwrap()
    }

    #[test]
    fn converts_bgra_to_bt709_limited_i420() {
        let near = |actual: u8, expected: u8| actual.abs_diff(expected) <= 2;

        let white = convert([255, 255, 255, 255], (2, 2), (2, 2));
        assert_eq!(white.len(), VIDEO_HEADER + 4 + 2);
        assert_eq!(&white[..VIDEO_HEADER], &video_header(2, 2));
        assert!(white[VIDEO_HEADER..VIDEO_HEADER + 4].iter().all(|&y| near(y, 235)));
        assert!(near(white[VIDEO_HEADER + 4], 128) && near(white[VIDEO_HEADER + 5], 128));

        let black = convert([0, 0, 0, 255], (2, 2), (2, 2));
        assert!(near(black[VIDEO_HEADER], 16));

        // Pure red in BT.709: Y 63, U (Cb) 102, V (Cr) 240.
        let red = convert([0, 0, 255, 255], (4, 2), (4, 2));
        let (y, u, v) = (red[VIDEO_HEADER], red[VIDEO_HEADER + 8], red[VIDEO_HEADER + 10]);
        assert!(near(y, 63) && near(u, 102) && near(v, 240), "{y} {u} {v}");
    }

    #[test]
    fn scales_before_converting() {
        let scaled = convert([0, 0, 255, 255], (8, 4), (4, 2));
        assert_eq!(&scaled[1..9], &[4, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(scaled.len(), VIDEO_HEADER + 8 + 4);
        assert!(scaled[VIDEO_HEADER].abs_diff(63) <= 2);
    }
}
