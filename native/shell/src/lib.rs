//! The desktop app's interface: theme, bundled assets, components, the
//! window frame and the screens, shared by the app and the `preview` example.
#![forbid(unsafe_code)]
pub mod assets;
pub mod debug;
pub mod diagnostics;
pub mod lock_keys;
pub mod prompt;
pub mod root;
pub mod screens;
pub mod state;
pub mod theme;
pub mod titlebar;
pub mod ui;
pub mod window_state;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::sync::Arc;

/// A video frame for the GPUI surface: accepts a tightly packed BGRA frame.
/// GPUI's atlas uses BGRA bytes.
/// Transfer buffer ownership instead of cloning the frame into the UI.
pub fn video_frame(width: u32, height: u32, bytes: Vec<u8>) -> Option<Arc<RenderImage>> {
    if width == 0
        || height == 0
        || width > 2560
        || height > 1440
        || bytes.len() != width as usize * height as usize * 4
    {
        return None;
    }
    let image = RgbaImage::from_raw(width, height, bytes)?;
    Some(Arc::new(RenderImage::new([Frame::new(image)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_owns_original_allocation() {
        let pixels = vec![1, 2, 3, 255];
        let original = pixels.as_ptr();
        let frame = video_frame(1, 1, pixels).unwrap();
        assert_eq!(frame.as_bytes(0).unwrap().as_ptr(), original);
    }
    #[test]
    fn dimensions_and_stride_checked() {
        for (w, h, len) in [
            (0, 1, 0),
            (1, 1, 5),
            (2, 2, 15),
            (u32::MAX, u32::MAX, 0),
            (2561, 1, 10244),
            (1, 1441, 5764),
        ] {
            assert!(video_frame(w, h, vec![0; len]).is_none());
        }
    }
}
