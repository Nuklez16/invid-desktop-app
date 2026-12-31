//! A name tag: the small pill beside a name that says it isn't a person's,
//! such as WEBHOOK or BOT. Quiet, so a channel full of them doesn't shout,
//! and unlike the accent's LIVE.
use crate::{
    theme::{self, sp},
    ui::Spaced,
};
use gpui::{App, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*};
use invid_core::text::AuthorKind;

#[derive(IntoElement)]
pub struct Tag {
    text: SharedString,
}

impl Tag {
    /// `text` shows in capitals. It isn't read out: put it in the name's own
    /// label (see [`spoken`]).
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self { text: text.into() }
    }

    /// The tag beside a message's author; none for a person.
    pub fn for_author(kind: AuthorKind) -> Option<Self> {
        kind.word().map(Self::new)
    }
}

/// An author's name with what their tag says, for assistive technology:
/// "Deploys, webhook".
pub fn spoken(name: &str, kind: AuthorKind) -> String {
    match kind.word() {
        Some(word) => format!("{name}, {word}"),
        None => name.to_owned(),
    }
}

impl RenderOnce for Tag {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(sp(16.))
            .px(sp(5.))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::CONTROL_BORDER)
            .child(
                Spaced::new(self.text)
                    .uppercase()
                    .size(sp(10.))
                    .line_height(sp(16.))
                    .weight(FontWeight::BOLD)
                    .tracking(0.06)
                    .color(theme::TEXT_2),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_that_are_not_peoples_are_tagged() {
        assert!(Tag::for_author(AuthorKind::Person).is_none());
        assert_eq!(Tag::for_author(AuthorKind::Bot).unwrap().text, "bot");
        assert_eq!(spoken("ana", AuthorKind::Person), "ana");
        assert_eq!(spoken("Deploys", AuthorKind::Webhook), "Deploys, webhook");
    }
}
