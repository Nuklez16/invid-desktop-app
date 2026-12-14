//! Render sixty synthetic frames, then idle for visual and resize checks.
#![forbid(unsafe_code)]
use gpui::{
    App, Bounds, Context, RenderImage, Window, WindowBounds, WindowOptions, div, img, prelude::*,
    px, rgb, size,
};
use invid_shell::video_frame;
use std::sync::Arc;

struct Surface {
    current: Option<Arc<RenderImage>>,
    count: u32,
}
impl Render for Surface {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        if self.count < 60 {
            let mut bytes = vec![0; 640 * 360 * 4];
            for (i, pixel) in bytes.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = (i % 640) as u32;
                let colour = if x.abs_diff(self.count * 10) < 5 {
                    [255; 4]
                } else {
                    [[67, 32, 242, 255], [105, 194, 62, 255], [240, 120, 50, 255]]
                        [(x * 3 / 640) as usize]
                };
                pixel.copy_from_slice(&colour);
            }
            let next = video_frame(640, 360, bytes).expect("valid fixture");
            if let Some(old) = self.current.replace(next) {
                window.drop_image(old).expect("release previous frame");
            }
            self.count += 1;
            if self.count < 60 {
                window.request_animation_frame();
            }
        }
        div()
            .size_full()
            .bg(rgb(0x0b0b0c))
            .text_color(rgb(0xf4f4f5))
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .child(format!(
                "Invid   /   Video surface test   ·   {} of 60",
                self.count
            ))
            .child(
                div().flex_1().overflow_hidden().rounded_lg().child(
                    img(self.current.clone().unwrap())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                ),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(800.), px(520.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Surface {
                    current: None,
                    count: 0,
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
