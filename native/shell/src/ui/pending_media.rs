//! A message on its way, as direct messages and channel chat both draw it
//! (`crate::outbox`): each picture from the file on this computer, dimmed,
//! at the size the sent message will give it, with how far it has got over
//! it; other files as a card with their name; and a line under the message
//! saying where it is, with Retry and Remove once it couldn't be sent.
use crate::outbox::Stage;
use crate::theme::{self, sp};
use crate::ui::{Icon, Link, Spinner};
use gpui::{
    App, ElementId, FontWeight, IntoElement, Rems, RenderImage, RenderOnce, SharedString, Window,
    div, img, prelude::*, relative,
};
use std::{rc::Rc, sync::Arc};

/// The width of a file's card.
pub const FILE_WIDTH: f32 = 260.;
/// How dim a picture still on its way is drawn.
const DIM: f32 = 0.45;

/// What a pending tile shows.
#[derive(Clone)]
pub enum Tile {
    /// A picture, once decoded from the file; blank meanwhile.
    Picture(Option<Arc<RenderImage>>),
    /// Any other file: an icon, its name and a detail ("Voice message",
    /// "2.4 MB").
    File {
        icon: SharedString,
        name: SharedString,
        detail: SharedString,
    },
}

/// One attachment of a pending message.
#[derive(IntoElement)]
pub struct PendingTile {
    id: ElementId,
    tile: Tile,
    stage: Stage,
    size: (f32, f32),
    radius: Rems,
}

impl PendingTile {
    /// `size` is what the sent message will draw it at (a picture's), so
    /// nothing moves when it arrives.
    pub fn new(id: impl Into<ElementId>, tile: Tile, stage: &Stage, size: (f32, f32)) -> Self {
        Self {
            id: id.into(),
            tile,
            stage: stage.clone(),
            size,
            radius: theme::RADIUS_CONTROL,
        }
    }

    pub fn radius(mut self, radius: Rems) -> Self {
        self.radius = radius;
        self
    }
}

/// What a stage puts over a tile: a percentage, a spinner, or a mark.
fn badge(stage: &Stage) -> impl IntoElement {
    let ring = div()
        .flex()
        .items_center()
        .justify_center()
        .size(sp(44.))
        .rounded_full()
        .bg(theme::SCRIM);
    match stage {
        Stage::Uploading(percent) => ring
            .text_size(theme::TEXT_META)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::WHITE)
            .child(format!("{percent}%")),
        Stage::Failed(_) => ring.child(Icon::new("error").size(sp(22.)).color(theme::DANGER_TEXT)),
        Stage::Queued => ring.child(Icon::new("schedule").size(sp(20.)).color(theme::TEXT_2)),
        Stage::Confirming | Stage::Sent => ring.child(Spinner::new().size(sp(24.))),
    }
}

/// The bar along a tile's foot while its files go up.
fn bar(stage: &Stage) -> Option<impl IntoElement> {
    let Stage::Uploading(percent) = stage else {
        return None;
    };
    Some(
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .h(sp(3.))
            .bg(theme::SCRIM)
            .child(
                div()
                    .h_full()
                    .w(relative(f32::from(*percent) / 100.))
                    .bg(theme::ACCENT),
            ),
    )
}

/// What a screen reader hears for a stage.
pub fn spoken(stage: &Stage) -> String {
    match stage {
        Stage::Queued => "Waiting to send".into(),
        Stage::Uploading(percent) => format!("Uploading, {percent}%"),
        Stage::Confirming | Stage::Sent => "Sending".into(),
        Stage::Failed(_) => "Couldn't send".into(),
    }
}

impl RenderOnce for PendingTile {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (w, h) = self.size;
        let label = spoken(&self.stage);
        let shell = div()
            .id(self.id)
            .role(gpui::Role::Image)
            .relative()
            .flex_none()
            .overflow_hidden()
            .rounded(self.radius)
            .border_1()
            .border_color(theme::BORDER)
            .bg(theme::SURFACE);
        match self.tile {
            Tile::Picture(image) => shell
                .debug_selector(|| "pending-picture".into())
                .aria_label(SharedString::from(format!("Picture. {label}")))
                .w(sp(w))
                .h(sp(h))
                .when_some(image, |d, image| {
                    d.child(
                        img(image)
                            .size_full()
                            .object_fit(gpui::ObjectFit::Cover)
                            .opacity(DIM),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(badge(&self.stage)),
                )
                .children(bar(&self.stage)),
            Tile::File { icon, name, detail } => shell
                .debug_selector(|| "pending-file".into())
                .aria_label(SharedString::from(format!("{name}. {label}")))
                .w(sp(FILE_WIDTH))
                .h(sp(56.))
                .flex()
                .items_center()
                .gap(sp(10.))
                .px(sp(10.))
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(sp(36.))
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::RAISED)
                        .child(Icon::new(icon).size(sp(20.)).color(theme::TEXT_3)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .opacity(if matches!(self.stage, Stage::Failed(_)) {
                            1.
                        } else {
                            0.7
                        })
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::TEXT_CONTROL)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::TEXT)
                                .child(name),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .child(detail),
                        ),
                )
                .child(div().flex_none().child(badge(&self.stage)))
                .children(bar(&self.stage)),
        }
    }
}

type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// The line under a pending message: where it has got to, or "Couldn't
/// send" with the reason, Retry and Remove.
#[derive(IntoElement)]
pub struct PendingStatus {
    id: ElementId,
    stage: Stage,
    retry: Option<Action>,
    remove: Option<Action>,
    twice: Option<&'static str>,
}

impl PendingStatus {
    pub fn new(id: impl Into<ElementId>, stage: &Stage) -> Self {
        Self {
            id: id.into(),
            stage: stage.clone(),
            retry: None,
            remove: None,
            twice: None,
        }
    }

    pub fn on_retry(mut self, retry: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.retry = Some(Rc::new(retry));
        self
    }

    /// It may have arrived all the same, and sending it again does
    /// something twice: the words say so, beside Send again.
    pub fn twice(mut self, words: &'static str) -> Self {
        self.twice = Some(words);
        self
    }

    pub fn on_remove(mut self, remove: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.remove = Some(Rc::new(remove));
        self
    }
}

impl RenderOnce for PendingStatus {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let id = self.id;
        let line = div()
            .id(id.clone())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x(sp(8.))
            .mt(sp(2.))
            .text_size(theme::TEXT_META)
            .line_height(relative(1.5))
            .text_color(theme::TEXT_3);
        let Stage::Failed(reason) = self.stage else {
            return line
                .role(gpui::Role::Status)
                .child(match self.stage {
                    Stage::Queued => "Waiting to send…".to_owned(),
                    Stage::Uploading(percent) => format!("Uploading… {percent}%"),
                    _ => "Sending…".to_owned(),
                })
                .into_any_element();
        };
        let said = match reason {
            Some(reason) if self.twice.is_some() => reason,
            Some(reason) => format!("Couldn't send. {reason}"),
            None => "Couldn't send.".to_owned(),
        };
        line.role(gpui::Role::Alert)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(4.))
                    .text_color(theme::DANGER_TEXT)
                    .child(Icon::new("error").size(sp(14.)).color(theme::DANGER_TEXT))
                    .child(said),
            )
            .children(self.twice)
            .when_some(self.retry, |d, retry| {
                d.child(
                    div().debug_selector(|| "pending-retry".into()).child(
                        Link::new(
                            ElementId::NamedChild(Arc::new(id.clone()), "retry".into()),
                            if self.twice.is_some() {
                                "Send again"
                            } else {
                                "Retry"
                            },
                        )
                        .text_size(theme::TEXT_META)
                        .on_click(move |_, window, cx| retry(window, cx)),
                    ),
                )
            })
            .when_some(self.remove, |d, remove| {
                d.child(
                    div().debug_selector(|| "pending-remove".into()).child(
                        Link::new(
                            ElementId::NamedChild(Arc::new(id.clone()), "remove".into()),
                            "Remove",
                        )
                        .quiet()
                        .on_click(move |_, window, cx| remove(window, cx)),
                    ),
                )
            })
            .into_any_element()
    }
}
