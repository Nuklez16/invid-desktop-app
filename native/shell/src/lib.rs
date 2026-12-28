//! The desktop app's interface: theme, bundled assets, components, the
//! window frame and the screens, shared by the app and the `preview` example.
#![forbid(unsafe_code)]
pub mod assets;
pub mod debug;
pub mod diagnostics;
pub mod formatting;
pub mod idle;
pub mod link_previews;
pub mod lock_keys;
pub mod os;
pub mod outbox;
pub mod prompt;
pub mod rail;
pub mod root;
pub mod screens;
pub mod spelling;
pub mod state;
pub mod theme;
pub mod titlebar;
pub mod ui;
pub mod window_state;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use std::sync::Arc;

/// The widest frame drawn: a 1440p screen share.
const MAX_FRAME_WIDTH: u32 = 2560;
/// The tallest: a share's 1440, or a video as the core decodes it, which
/// may stand upright (1080 × 1920).
const MAX_FRAME_HEIGHT: u32 = {
    use invid_core::video::limits::{MAX_HEIGHT, MAX_WIDTH};
    let video = if MAX_HEIGHT > MAX_WIDTH {
        MAX_HEIGHT
    } else {
        MAX_WIDTH
    };
    if video > 1440 { video } else { 1440 }
};

/// A video frame for the GPUI surface: accepts a tightly packed BGRA frame.
/// GPUI's atlas uses BGRA bytes.
/// Transfer buffer ownership instead of cloning the frame into the UI.
pub fn video_frame(width: u32, height: u32, bytes: Vec<u8>) -> Option<Arc<RenderImage>> {
    if width == 0
        || height == 0
        || width > MAX_FRAME_WIDTH
        || height > MAX_FRAME_HEIGHT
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
            (1, 1921, 7684),
        ] {
            assert!(video_frame(w, h, vec![0; len]).is_none());
        }
    }
    #[test]
    fn an_upright_video_frame_is_drawn() {
        use invid_core::video::limits::{MAX_HEIGHT, MAX_WIDTH};
        // What the core decodes, upright or not, the surface takes.
        for (w, h) in [(1080, MAX_HEIGHT), (MAX_WIDTH, 1080), (2560, 1440)] {
            let len = w as usize * h as usize * 4;
            assert!(video_frame(w, h, vec![0; len]).is_some(), "{w}x{h}");
        }
    }
}
