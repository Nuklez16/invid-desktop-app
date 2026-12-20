//! How many people watch a screen share (`share.viewers`), as Discord shows
//! it: an eye and a number on the share, the names on hover. Shown only on
//! servers with the feature.
use crate::{theme, ui::Icon};
use gpui::{
    Div, ElementId, FontWeight, InteractiveElement, ParentElement, Rgba, SharedString, Stateful,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use invid_core::session::View;

/// The most names a hover lists before "and N more".
const NAMES_SHOWN: usize = 10;

/// Who watches `sharer`'s share, by name, when the server counts viewers.
pub fn watching(view: &View, sharer: u64) -> Option<Vec<String>> {
    if !view.community.server.has("share.viewers") {
        return None;
    }
    let known = view.community.known.iter().flatten();
    Some(
        (view.voice.share.viewers_of(sharer).iter())
            .map(|id| {
                (view.members.iter())
                    .find(|m| m.id == *id)
                    .map(|m| m.username.clone())
                    .or_else(|| {
                        known
                            .clone()
                            .find(|k| k.user_id == *id)
                            .map(|k| k.name.clone())
                    })
                    .unwrap_or_else(|| "Someone".into())
            })
            .collect(),
    )
}

/// "3 watching", for a share's own controls.
pub fn label(count: usize) -> String {
    format!("{count} watching")
}

/// The names for a hover: who, or that nobody does yet.
pub fn names_line(names: &[String]) -> String {
    match names.len() {
        0 => "Nobody is watching yet".into(),
        n if n <= NAMES_SHOWN => format!("Watching: {}", names.join(", ")),
        n => format!(
            "Watching: {} and {} more",
            names[..NAMES_SHOWN].join(", "),
            n - NAMES_SHOWN
        ),
    }
}

/// An eye and the count, with the names on hover. Its accessible name says
/// both, so a screen reader hears who without hovering.
pub fn badge(id: impl Into<ElementId>, names: &[String], colour: Rgba) -> Stateful<Div> {
    let count = names.len();
    let line = names_line(names);
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(theme::sp(3.))
        .text_size(theme::TEXT_META)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(colour)
        .role(gpui::Role::Status)
        .aria_label(SharedString::from(format!("{}. {line}", label(count))))
        .tooltip(crate::ui::tooltip(line))
        .child(Icon::new("visibility").size(theme::sp(14.)).color(colour))
        .child(count.to_string())
}

/// The badge on a dark caption over video, or nothing on servers without
/// viewer counts.
pub fn on_video(id: impl Into<ElementId>, names: Option<&[String]>) -> Option<Stateful<Div>> {
    names.map(|n| badge(id, n, theme::TEXT).when(n.is_empty(), |d| d.opacity(0.8)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_listed_then_cut_short() {
        assert_eq!(names_line(&[]), "Nobody is watching yet");
        let two = ["Ana".to_string(), "Ben".to_string()];
        assert_eq!(names_line(&two), "Watching: Ana, Ben");
        let many: Vec<String> = (1..=12).map(|n| format!("P{n}")).collect();
        assert_eq!(
            names_line(&many),
            "Watching: P1, P2, P3, P4, P5, P6, P7, P8, P9, P10 and 2 more"
        );
        assert_eq!(label(1), "1 watching");
    }
}
