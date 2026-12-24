//! `.alert` from base.css: a tinted box with an icon, a bold title and text.
use crate::theme;
use crate::theme::sp;
use crate::ui::icon::Icon;
use gpui::{App, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlertKind {
    /// Accent tint, the default.
    #[default]
    Accent,
    /// `--danger`: the icon in danger text.
    Danger,
    /// `--info`: blue tint.
    Info,
}

#[derive(IntoElement)]
pub struct Alert {
    kind: AlertKind,
    icon: SharedString,
    title: Option<SharedString>,
    text: SharedString,
}

impl Alert {
    pub fn new(icon: impl Into<SharedString>, text: impl Into<SharedString>) -> Self {
        Self {
            kind: AlertKind::Accent,
            icon: icon.into(),
            title: None,
            text: text.into(),
        }
    }

    pub fn kind(mut self, kind: AlertKind) -> Self {
        self.kind = kind;
        self
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }
}

impl RenderOnce for Alert {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let (border, background, icon) = match self.kind {
            AlertKind::Accent => (theme::ACCENT_LINE, theme::ACCENT_TINT, theme::TEXT_2),
            AlertKind::Danger => (theme::ACCENT_LINE, theme::ACCENT_TINT, theme::DANGER_TEXT),
            AlertKind::Info => (theme::INFO_LINE, theme::INFO_TINT, theme::INFO),
        };
        div()
            .flex()
            .items_start()
            .gap(sp(12.))
            .p(sp(16.))
            .border_1()
            .border_color(border)
            .rounded(theme::RADIUS_PANEL)
            .bg(background)
            .text_color(theme::TEXT_2)
            .text_size(theme::TEXT_CONTROL)
            .child(Icon::new(self.icon).color(icon))
            .child(
                div()
                    .flex()
                    .flex_col()
                    // Long text wraps rather than running out of the box.
                    .flex_1()
                    .min_w_0()
                    .gap(sp(2.))
                    .when_some(self.title, |d, title| {
                        d.child(
                            div()
                                .text_color(theme::TEXT)
                                .text_size(theme::TEXT_BODY)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                    })
                    .child(self.text),
            )
    }
}
