//! Prepare small images at physical display resolution. The GPU atlas uses
//! bilinear sampling without mipmaps, which aliases large logos and avatars.
use crate::{assets, theme};
use gpui::{App, Global, ImageId, ImageSource, Pixels, RenderImage, Window};
use image::{DynamicImage, Frame, Rgba, Rgba32FImage, RgbaImage, imageops::FilterType};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Logo(u32),
    Avatar(ImageId, u32),
}

#[derive(Default)]
struct Images {
    default_avatar: Option<Arc<RenderImage>>,
    entries: VecDeque<(Key, Arc<RenderImage>)>,
    bytes: usize,
}

#[derive(Default)]
struct ImageCache(RefCell<Images>);
impl Global for ImageCache {}

impl Images {
    fn cached(&mut self, key: Key) -> Option<Arc<RenderImage>> {
        let index = self.entries.iter().position(|(k, _)| *k == key)?;
        let entry = self.entries.remove(index)?;
        let image = entry.1.clone();
        self.entries.push_back(entry);
        Some(image)
    }

    fn insert(&mut self, key: Key, image: Arc<RenderImage>) -> Arc<RenderImage> {
        let bytes = image.as_bytes(0).map_or(0, <[u8]>::len);
        self.bytes += bytes;
        self.entries.push_back((key, image.clone()));
        while self.bytes > 8 * 1024 * 1024 || self.entries.len() > 128 {
            if let Some((_, old)) = self.entries.pop_front() {
                self.bytes -= old.as_bytes(0).map_or(0, <[u8]>::len);
            }
        }
        image
    }
}

fn physical_side(size: Pixels, scale: f32) -> u32 {
    (f32::from(size) * scale).ceil().clamp(1., 512.) as u32
}

/// The brand vector rasterized for the requested logical height and display scale.
pub fn logo(height: f32) -> ImageSource {
    ImageSource::Custom(Arc::new(move |window, cx| {
        let side = physical_side(theme::scaled(height, window), window.scale_factor());
        let renderer = cx.svg_renderer();
        let mut cache = cx.default_global::<ImageCache>().0.borrow_mut();
        if let Some(image) = cache.cached(Key::Logo(side)) {
            return Some(Ok(image));
        }
        // The bundled vector is 900 x 903. Rasterize it at the actual pixel
        // size, rather than shrinking a 900px raster with bilinear filtering.
        let image = renderer
            .render_single_frame(assets::get(assets::LOGO)?, side as f32 / 903.)
            .ok()?;
        Some(Ok(cache.insert(Key::Logo(side), image)))
    }))
}

pub(crate) fn avatar(
    source: Option<ImageSource>,
    size: Pixels,
    window: &Window,
    cx: &mut App,
) -> ImageSource {
    let side = physical_side(size, window.scale_factor());
    let mut cache = cx.default_global::<ImageCache>().0.borrow_mut();
    let source = match source {
        Some(ImageSource::Render(image)) => image,
        Some(other) => return other,
        None => {
            if cache.default_avatar.is_none() {
                let mut image = image::load_from_memory(
                    assets::get(assets::DEFAULT_AVATAR).expect("bundled default avatar"),
                )
                .expect("valid bundled default avatar")
                .into_rgba8();
                for pixel in image.pixels_mut() {
                    pixel.0.swap(0, 2);
                }
                cache.default_avatar = Some(Arc::new(RenderImage::new([Frame::new(image)])));
            }
            cache.default_avatar.as_ref().unwrap().clone()
        }
    };
    let key = Key::Avatar(source.id, side);
    if let Some(image) = cache.cached(key) {
        return ImageSource::Render(image);
    }
    ImageSource::Render(cache.insert(key, resize_avatar(&source, side)))
}

fn resize_avatar(source: &Arc<RenderImage>, side: u32) -> Arc<RenderImage> {
    let size = source.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    // Do not invent detail in small images. ObjectFit::Cover still handles them.
    if width.min(height) <= side {
        return source.clone();
    }
    let Some(bytes) = source.as_bytes(0) else {
        return source.clone();
    };
    // Filter premultiplied colour to prevent transparent pixels bleeding into
    // edges. Channel order remains BGRA throughout, as GPUI requires.
    let premultiplied = Rgba32FImage::from_fn(width, height, |x, y| {
        let i = ((y * width + x) * 4) as usize;
        let alpha = bytes[i + 3] as f32 / 255.;
        Rgba([
            bytes[i] as f32 / 255. * alpha,
            bytes[i + 1] as f32 / 255. * alpha,
            bytes[i + 2] as f32 / 255. * alpha,
            alpha,
        ])
    });
    let resized = DynamicImage::ImageRgba32F(premultiplied)
        .resize_to_fill(side, side, FilterType::Lanczos3)
        .into_rgba32f();
    let image = RgbaImage::from_fn(side, side, |x, y| {
        let pixel = resized.get_pixel(x, y).0;
        let alpha = pixel[3].clamp(0., 1.);
        if alpha <= 0. {
            return Rgba([0; 4]);
        }
        Rgba([
            (pixel[0] / alpha * 255.).round().clamp(0., 255.) as u8,
            (pixel[1] / alpha * 255.).round().clamp(0., 255.) as u8,
            (pixel[2] / alpha * 255.).round().clamp(0., 255.) as u8,
            (alpha * 255.).round() as u8,
        ])
    });
    Arc::new(RenderImage::new([Frame::new(image)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_scaling_uses_physical_pixels() {
        for (scale, expected) in [(1., 36), (1.25, 45), (1.5, 54), (2., 72)] {
            assert_eq!(physical_side(gpui::px(36.), scale), expected);
        }
    }

    #[test]
    fn small_images_keep_their_original_pixels() {
        let source = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(1, 1))]));
        assert!(Arc::ptr_eq(&source, &resize_avatar(&source, 36)));
    }

    #[test]
    fn transparent_colour_does_not_bleed_and_bgra_is_preserved() {
        let source = Arc::new(RenderImage::new([Frame::new(RgbaImage::from_fn(
            64,
            64,
            |x, _| {
                if x % 2 == 0 {
                    Rgba([0, 0, 255, 255])
                } else {
                    Rgba([255, 0, 0, 0])
                }
            },
        ))]));
        let output = resize_avatar(&source, 8);
        assert_eq!(output.size(0), gpui::size(8.into(), 8.into()));
        for pixel in output.as_bytes(0).unwrap().as_chunks::<4>().0 {
            assert_eq!(&pixel[..3], &[0, 0, 255]);
            assert!((110..=145).contains(&pixel[3]));
        }
    }

    #[test]
    fn cover_crops_the_centre_without_squashing() {
        let source = Arc::new(RenderImage::new([Frame::new(RgbaImage::from_fn(
            128,
            64,
            |x, _| {
                if (32..96).contains(&x) {
                    Rgba([5, 10, 20, 255])
                } else {
                    Rgba([200, 200, 200, 255])
                }
            },
        ))]));
        let output = resize_avatar(&source, 16);
        assert_eq!(
            &output.as_bytes(0).unwrap()[(8 * 16 + 8) * 4..][..4],
            &[5, 10, 20, 255]
        );
    }

    #[test]
    fn cache_reuses_sizes_and_evicts_old_entries() {
        let mut cache = Images::default();
        let image = Arc::new(RenderImage::new([Frame::new(RgbaImage::new(36, 36))]));
        cache.insert(Key::Logo(36), image.clone());
        assert!(Arc::ptr_eq(&image, &cache.cached(Key::Logo(36)).unwrap()));
        assert!(cache.cached(Key::Logo(72)).is_none());
        for side in 100..228 {
            cache.insert(Key::Logo(side), image.clone());
        }
        assert!(cache.cached(Key::Logo(36)).is_none());
        assert_eq!(cache.entries.len(), 128);
    }
}
