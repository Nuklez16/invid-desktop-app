//! A person's custom status in one line: its emoji, then its text, cut to
//! the room there is.
use crate::theme::sp;
use gpui::{Div, ObjectFit, RenderImage, div, img, prelude::*};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct StatusLine {
    /// A standard emoji.
    pub glyph: Option<String>,
    /// A server's own emoji, once its picture has come.
    pub picture: Option<Arc<RenderImage>>,
    pub text: String,
    /// The whole status in plain words, for tooltips and screen readers.
    pub words: String,
}

impl StatusLine {
    /// The emoji in a box of its own, or None without one to draw. The box
    /// keeps an odd emoji from a server from spreading over what is beside it.
    pub fn emoji(&self) -> Option<Div> {
        let frame = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(sp(18.))
                .h(sp(16.))
                .overflow_hidden()
        };
        if let Some(picture) = &self.picture {
            return Some(
                frame().child(
                    img(picture.clone())
                        .size(sp(15.))
                        .object_fit(ObjectFit::Contain),
                ),
            );
        }
        let glyph = self.glyph.clone()?;
        Some(frame().text_size(sp(13.)).line_height(sp(16.)).child(glyph))
    }

    /// The emoji and the whole text, on as many lines as it takes.
    pub fn wrapped(&self) -> Div {
        div()
            .flex()
            .min_w_0()
            .items_start()
            .gap(sp(4.))
            .children(self.emoji().map(|e| e.mt(sp(2.))))
            .when(!self.text.is_empty(), |d| {
                d.child(div().min_w_0().child(self.text.clone()))
            })
    }

    /// The emoji and the text; size and colour are the caller's.
    pub fn element(&self) -> Div {
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(sp(4.))
            .children(self.emoji())
            .when(!self.text.is_empty(), |d| {
                d.child(div().min_w_0().truncate().child(self.text.clone()))
            })
    }
}
