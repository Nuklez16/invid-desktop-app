//! `Avatar` from ui.tsx: the account's picture (the site's default until it
//! loads), square in lists and round for message authors and the account,
//! with an optional presence dot ringed in the surface it sits on.
use crate::theme;
use crate::theme::sp;
use crate::ui::icon::Icon;
use gpui::{
    AbsoluteLength, App, ImageSource, IntoElement, ObjectFit, RenderOnce, Rgba, SharedString,
    Window, div, img, prelude::*,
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
    size: AbsoluteLength,
    round: bool,
    presence: Option<Presence>,
    icon: Option<SharedString>,
    surface: Rgba,
    hover_surface: Option<(SharedString, Rgba)>,
}

impl Avatar {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            picture: None,
            size: sp(36.).into(),
            round: false,
            presence: None,
            icon: None,
            surface: theme::CANVAS,
            hover_surface: None,
        }
    }

    /// The loaded picture; without one the default avatar is shown.
    pub fn picture(mut self, picture: impl Into<ImageSource>) -> Self {
        self.picture = Some(picture.into());
        self
    }

    pub fn size(mut self, size: impl Into<AbsoluteLength>) -> Self {
        self.size = size.into();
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

    pub fn hover_surface(mut self, group: impl Into<SharedString>, colour: Rgba) -> Self {
        self.hover_surface = Some((group.into(), colour));
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = self.size.to_pixels(window.rem_size());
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
                        .size((size * 0.6).round())
                        .color(theme::TEXT_2),
                ),
                None => face.child(
                    img(super::images::avatar(self.picture, size, window, cx))
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(radius)
                        .object_fit(ObjectFit::Cover),
                ),
            });
        let dot = self.presence.map(|presence| {
            let side = (size * 0.3).clamp(theme::scaled(8., window), theme::scaled(14., window));
            let spread = theme::scaled(3., window);
            let ring = move |colour| {
                vec![gpui::BoxShadow {
                    color: theme::colour(colour),
                    offset: gpui::point(gpui::px(0.), gpui::px(0.)),
                    blur_radius: gpui::px(0.),
                    spread_radius: spread,
                    inset: false,
                }]
            };
            div()
                .id("presence-dot")
                .absolute()
                .right(sp(-4.))
                .bottom(sp(-4.))
                .size(side)
                .rounded(theme::RADIUS_PILL)
                .bg(match presence {
                    Presence::Online => theme::ONLINE,
                    Presence::Idle => theme::WARN,
                    Presence::Offline => theme::DISABLED,
                })
                .shadow(ring(self.surface))
                .when_some(self.hover_surface, |d, (group, colour)| {
                    d.group_hover(group, move |s| s.shadow(ring(colour)))
                })
        });
        div()
            .id(SharedString::from(format!("avatar-{}", self.name)))
            .role(gpui::Role::Image)
            .aria_label(self.name)
            .relative()
            .flex_none()
            .size(size)
            .child(face)
            .children(dot)
    }
}
