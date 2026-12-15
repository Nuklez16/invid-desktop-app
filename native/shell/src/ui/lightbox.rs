//! The photo viewer's frame (`.lightbox`): a dark backdrop under the title
//! bar with the picture centred and a close button in the corner. Escape
//! (as the newest layer) and a click on the backdrop close it.
use crate::theme::sp;
use crate::theme::{self, Z};
use crate::ui::{icon_button::IconButton, layers::Layer};
use gpui::{
    AnyElement, App, ElementId, IntoElement, MouseButton, RenderOnce, Rgba, Window, anchored,
    deferred, div, point, prelude::*,
};
use std::rc::Rc;

/// `rgb(0 0 0 / 85%)`.
const BACKDROP: Rgba = Rgba {
    r: 0.,
    g: 0.,
    b: 0.,
    a: 0.85,
};

#[derive(IntoElement)]
pub struct Lightbox {
    id: ElementId,
    content: AnyElement,
    on_close: crate::ui::Handler,
}

impl Lightbox {
    /// `content` is the picture (an `img` sized to fit, with
    /// `theme::RADIUS_PANEL` corners and `theme::shadow_dialog()`).
    pub fn new(
        id: impl Into<ElementId>,
        content: impl IntoElement,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            content: content.into_any_element(),
            on_close: Rc::new(on_close),
        }
    }
}

impl RenderOnce for Lightbox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let layer = window.use_keyed_state(self.id.clone(), cx, |_, _| None::<Layer>);
        if layer.read(cx).is_none() {
            let close = self.on_close.clone();
            let opened = Layer::open(Z::Viewer, None, window, cx, move |w, cx| close(w, cx));
            layer.update(cx, |l, _| *l = Some(opened));
        }
        let viewport = window.viewport_size();
        let (backdrop, button) = (self.on_close.clone(), self.on_close.clone());
        deferred(
            anchored()
                .position(point(
                    gpui::px(0.),
                    theme::NAV_HEIGHT.to_pixels(window.rem_size()),
                ))
                .child(
                    div()
                        .id(self.id)
                        .occlude()
                        .relative()
                        .w(viewport.width)
                        .h(viewport.height - theme::NAV_HEIGHT.to_pixels(window.rem_size()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p(sp(48.))
                        .bg(BACKDROP)
                        .on_mouse_up(MouseButton::Left, move |_, window, cx| backdrop(window, cx))
                        .child(
                            div()
                                .max_w_full()
                                .max_h_full()
                                .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(self.content),
                        )
                        .child(
                            div().absolute().top(sp(16.)).right(sp(16.)).child(
                                IconButton::new("lightbox-close", "close", "Close")
                                    .background(theme::colour(theme::SURFACE))
                                    .on_click(move |_, window, cx| button(window, cx)),
                            ),
                        ),
                ),
        )
        .priority(Z::Viewer.priority())
    }
}
