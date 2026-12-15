//! `Avatar` from ui.tsx: the account's picture (the site's default until it
//! loads), square in lists and round for message authors and the account,
//! with an optional presence dot ringed in the surface it sits on.
use crate::ui::icon::Icon;
use crate::{assets, theme};
use gpui::{
    App, ImageSource, IntoElement, ObjectFit, Pixels, RenderOnce, Rgba, SharedString, Window, div,
    img, prelude::*, px,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Online,
    Idle,
    Offline,
}

#[derive(IntoElement)]
pub struct Avatar {
    name: SharedString,
    picture: Option<ImageSource>,
    size: Pixels,
    round: bool,
    presence: Option<Presence>,
    icon: Option<SharedString>,
    surface: Rgba,
}

impl Avatar {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            picture: None,
            size: px(36.),
            round: false,
            presence: None,
            icon: None,
            surface: theme::CANVAS,
        }
    }

    /// The loaded picture; without one the default avatar is shown.
    pub fn picture(mut self, picture: impl Into<ImageSource>) -> Self {
        self.picture = Some(picture.into());
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }

    pub fn round(mut self, round: bool) -> Self {
        self.round = round;
        self
    }

    pub fn presence(mut self, presence: Option<Presence>) -> Self {
        self.presence = presence;
        self
    }

    /// An icon in place of a picture, for a group (60% of the size).
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some(name.into());
        self
    }

    /// The colour behind the avatar, which rings the presence dot (`--surface`).
    pub fn surface(mut self, colour: Rgba) -> Self {
        self.surface = colour;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let radius = if self.round {
            theme::RADIUS_PILL
        } else {
            theme::RADIUS_CONTROL
        };
        let face = div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .overflow_hidden()
            .rounded(radius)
            .bg(theme::MUTED_FILL)
            .text_color(theme::TEXT_2)
            .map(|face| match self.icon {
                Some(icon) => face.child(
                    Icon::new(icon)
                        .size((self.size * 0.6).round())
                        .color(theme::TEXT_2),
                ),
                None => face.child(
                    img(self
                        .picture
                        .unwrap_or_else(|| ImageSource::from(assets::DEFAULT_AVATAR)))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
                ),
            });
        let dot = self.presence.map(|presence| {
            let side = (self.size * 0.3).clamp(px(8.), px(14.));
            div()
                .absolute()
                .right(px(-4.))
                .bottom(px(-4.))
                .size(side)
                .rounded(theme::RADIUS_PILL)
                .bg(match presence {
                    Presence::Online => theme::ONLINE,
                    Presence::Idle => theme::WARN,
                    Presence::Offline => theme::DISABLED,
                })
                .shadow(vec![gpui::BoxShadow {
                    color: theme::colour(self.surface),
                    offset: gpui::point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(3.),
                    inset: false,
                }])
        });
        div()
            .id(SharedString::from(format!("avatar-{}", self.name)))
            .role(gpui::Role::Image)
            .aria_label(self.name)
            .relative()
            .flex_none()
            .size(self.size)
            .child(face)
            .children(dot)
    }
}
