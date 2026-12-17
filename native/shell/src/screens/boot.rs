//! The start-up card (`Boot.tsx`, `.boot` in shell.css): the logo, a
//! spinner, progress bar or warning, the step in an overline with a line
//! under it, any buttons, and the version. The update window and the
//! profile window both draw it; their logic stays in the app.
use crate::theme::sp;
use crate::{
    theme,
    ui::{Icon, Spinner, overline},
};
use gpui::{
    AnyElement, App, IntoElement, ParentElement, SharedString, Styled, div, img, prelude::*,
};

pub enum Indicator {
    Spinner,
    /// Progress from 0 to 1.
    Progress(f32),
    /// Something failed (`wifi_off` in 1.0.0).
    Failed(&'static str),
    None,
}

/// The start-up card's window: the app's frame at its default size, centred.
pub fn window_options(app_id: Option<String>, cx: &App) -> gpui::WindowOptions {
    let (w, h) = theme::WINDOW_DEFAULT;
    let bounds = gpui::Bounds::centered(None, gpui::size(gpui::px(w), gpui::px(h)), cx);
    crate::root::window_options(gpui::WindowBounds::Windowed(bounds), app_id)
}

/// The card, centred in the space it is given.
pub fn card(
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    indicator: Indicator,
    actions: Vec<AnyElement>,
) -> impl IntoElement {
    card_for(
        concat!("v", env!("CARGO_PKG_VERSION")),
        title,
        sub,
        indicator,
        actions,
    )
}

/// The card with another program's version under it (setup's).
pub fn card_for(
    version: impl Into<SharedString>,
    title: impl Into<SharedString>,
    sub: impl Into<SharedString>,
    indicator: Indicator,
    actions: Vec<AnyElement>,
) -> impl IntoElement {
    let title = title.into();
    let indicator: AnyElement = match indicator {
        Indicator::Spinner => Spinner::new().into_any_element(),
        Indicator::Progress(done) => div()
            .id("boot-progress")
            .role(gpui::Role::ProgressIndicator)
            .aria_label(title.clone())
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(100.)
            .aria_numeric_value((done.clamp(0., 1.) * 100.).round() as f64)
            .w_full()
            .h(sp(8.))
            .rounded(theme::RADIUS_PILL)
            .bg(theme::OVERLAY)
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(gpui::relative(done.clamp(0., 1.)))
                    .rounded(theme::RADIUS_PILL)
                    .bg(theme::ACCENT),
            )
            .into_any_element(),
        Indicator::Failed(icon) => Icon::new(icon)
            .size(sp(36.))
            .color(theme::DANGER_TEXT)
            .into_any_element(),
        Indicator::None => div().into_any_element(),
    };
    div()
        .id("boot")
        .flex()
        .flex_1()
        .size_full()
        .min_h_0()
        .p(sp(32.))
        .overflow_y_scroll()
        .child(
            div()
                .id("boot-card")
                .role(gpui::Role::Group)
                .aria_label(title.clone())
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .gap(sp(20.))
                .w(sp(320.))
                .m_auto()
                .pt(sp(36.))
                .px(sp(28.))
                .pb(sp(24.))
                .border_1()
                .border_color(theme::CONTROL_BORDER)
                .rounded(theme::RADIUS_PANEL)
                .bg(theme::SURFACE)
                .shadow(theme::shadow_dialog())
                .child(
                    img(crate::ui::images::logo(64.))
                        .h(sp(64.))
                        .w(sp(64. * 900. / 903.)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .min_h(sp(40.))
                        .child(indicator),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(sp(4.))
                        .w_full()
                        .text_center()
                        .child(overline(title).color(theme::TEXT))
                        .child(
                            div()
                                .w_full()
                                .min_h(sp(18.))
                                .text_size(sp(12.))
                                .line_height(sp(18.))
                                .text_color(theme::TEXT_3)
                                .child(sub.into()),
                        ),
                )
                .when(!actions.is_empty(), |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(sp(8.))
                            .w_full()
                            .children(actions),
                    )
                })
                .child(
                    div()
                        .text_size(sp(11.))
                        .font(theme::mono_font())
                        .text_color(theme::DISABLED)
                        .child(version.into()),
                ),
        )
}
