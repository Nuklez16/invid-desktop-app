//! The inline video player's states, on a test picture drawn here: the
//! poster, playing with its controls showing, paused part way, and the Save
//! card for a file it does not play. `video-live` plays a real file when
//! INVID_PREVIEW_VIDEO names one (and, on Linux, INVID_PREVIEW_CODEC_HOME a
//! folder holding openh264/ with Cisco's library, so nothing is fetched).
use gpui::{
    AnyView, App, AppContext, Context, Entity, IntoElement, Render, Window, div, prelude::*,
};
use invid_core::video::{Frame, Info, Options, Sound};
use invid_shell::{
    theme::{self, sp},
    ui::{InlineVideo, VideoPlayer, video_player::Opening},
};
use std::sync::Arc;

/// A 640 × 360 test picture: a sky, colour bars and a sun.
fn test_picture() -> Frame {
    let (w, h) = (640u32, 360u32);
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    let bars: [(u8, u8, u8); 6] = [
        (242, 32, 67),
        (251, 191, 36),
        (74, 222, 128),
        (127, 176, 240),
        (160, 90, 220),
        (240, 240, 240),
    ];
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = if y > h * 2 / 3 {
                bars[(x * 6 / w) as usize]
            } else {
                let dx = x as f32 - 470.;
                let dy = y as f32 - 110.;
                if dx * dx + dy * dy < 45. * 45. {
                    (255, 214, 120)
                } else {
                    let t = y as f32 / (h as f32 * 2. / 3.);
                    (
                        (30. + 60. * t) as u8,
                        (60. + 80. * t) as u8,
                        (120. + 90. * t) as u8,
                    )
                }
            };
            bgra.extend([b, g, r, 255]);
        }
    }
    Frame {
        width: w,
        height: h,
        bgra,
        time: 0.,
    }
}

fn info() -> Info {
    Info {
        width: 640,
        height: 360,
        aspect: 16. / 9.,
        duration: 74.,
        sound: Sound::Plays,
    }
}

struct Page {
    player: Option<Entity<VideoPlayer>>,
    live: bool,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let body = if self.live {
            let path = std::env::var_os("INVID_PREVIEW_VIDEO").map(std::path::PathBuf::from);
            let name = path
                .as_ref()
                .and_then(|p| p.file_name())
                .map_or("clip.mp4".into(), |n| n.to_string_lossy().into_owned());
            let size = path
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map_or(0, |m| m.len());
            InlineVideo::new(
                "preview-live",
                name,
                size,
                move |_| {
                    let bytes = path.as_ref().and_then(|p| std::fs::read(p).ok());
                    Opening {
                        bytes: Box::pin(async move {
                            bytes
                                .map(|b| Arc::new(b) as invid_core::video::Bytes)
                                .ok_or_else(|| "no file".to_string())
                        }),
                        options: Options {
                            output: String::new(),
                            codec_home: std::env::var_os("INVID_PREVIEW_CODEC_HOME")
                                .map(Into::into),
                            volume: 1.,
                            muted: false,
                        },
                    }
                },
                |_| {},
            )
            .into_any_element()
        } else {
            self.player
                .clone()
                .map(|p| p.into_any_element())
                .unwrap_or_else(|| div().into_any_element())
        };
        div()
            .size_full()
            .bg(theme::CANVAS)
            .text_color(theme::TEXT)
            .font(theme::ui_font(gpui::FontWeight::NORMAL))
            .p(sp(32.))
            .child(body)
    }
}

pub fn poster(_: &mut Window, cx: &mut App) -> AnyView {
    still(false, 0., cx)
}

pub fn playing(_: &mut Window, cx: &mut App) -> AnyView {
    still(true, 23.4, cx)
}

pub fn paused(_: &mut Window, cx: &mut App) -> AnyView {
    still(false, 41.2, cx)
}

pub fn card(_: &mut Window, cx: &mut App) -> AnyView {
    let player = cx.new(|cx| VideoPlayer::refused("screen-recording.webm", 18_874_368, |_| {}, cx));
    cx.new(|_| Page {
        player: Some(player),
        live: false,
    })
    .into()
}

pub fn live(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|_| Page {
        player: None,
        live: true,
    })
    .into()
}

fn still(playing: bool, position: f64, cx: &mut App) -> AnyView {
    let player = cx.new(|cx| {
        VideoPlayer::still(
            "holiday-clip.mp4",
            7_654_321,
            test_picture(),
            info(),
            playing,
            position,
            cx,
        )
    });
    cx.new(|_| Page {
        player: Some(player),
        live: false,
    })
    .into()
}
