//! The parts of 1.0.0's setup card (`.setup__*` in setup.css), shared by
//! the install and uninstall views.
use crate::{PRODUCT, VERSION};
use gpui::{
    AnyElement, Div, FontWeight, IntoElement, ParentElement, Rgba, SharedString, Stateful, Styled,
    div, img, prelude::*, relative,
};
use invid_shell::{
    theme::{self, sp},
    ui::{Icon, Spaced, Spinner, display_title, overline},
};

const MB: f64 = 1_048_576.;

/// "Invid Desktop for Windows · v1.2.1", and the download's size if known.
pub fn meta(download: Option<u64>) -> String {
    let mut meta = format!("{PRODUCT} for Windows · v{VERSION}");
    if let Some(bytes) = download {
        meta += &format!(" · {:.1} MB", bytes as f64 / MB);
    }
    meta
}

/// Whole megabytes, rounded up.
pub fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(MB as u64)
}

/// `.setup`: the card centred in the window, scrolling when taller.
pub fn page(card: impl IntoElement) -> Stateful<Div> {
    // `margin: auto` keeps an overflowing card at the top; GPUI's would
    // centre it past the top, so space on both sides does it instead.
    let space = || div().flex_1();
    div()
        .id("setup")
        .flex()
        .flex_col()
        .items_center()
        .flex_1()
        .size_full()
        .min_h_0()
        .p(sp(32.))
        .overflow_y_scroll()
        .child(space())
        .child(card)
        .child(space())
}

/// `.setup__card`, with its 3px accent top edge.
pub fn card(label: impl Into<SharedString>) -> Stateful<Div> {
    // GPUI draws one border colour, and over the children: the top edge is
    // the accent laid in the space a 3px border takes.
    let edge = div()
        .absolute()
        .top_0()
        .left(sp(-1.))
        .right(sp(-1.))
        .h(sp(3.))
        .rounded_t(theme::RADIUS_PANEL)
        .bg(theme::ACCENT);
    div()
        .id("setup-card")
        .role(gpui::Role::Group)
        .aria_label(label.into())
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .w(sp(560.))
        .max_w_full()
        .pt(sp(3.))
        .border_1()
        .border_t_0()
        .border_color(theme::CONTROL_BORDER)
        .rounded(theme::RADIUS_PANEL)
        .bg(theme::SURFACE)
        .shadow(theme::shadow_dialog())
        .child(edge)
}

/// `.setup__head`: the logo, the title and the line under it.
pub fn head(title: impl Into<SharedString>, meta: Option<String>) -> impl IntoElement {
    let title = title.into();
    div()
        .flex()
        .items_center()
        .gap(sp(16.))
        .pt(sp(24.))
        .px(sp(28.))
        .pb(sp(20.))
        .border_b_1()
        .border_color(theme::BORDER)
        .child(
            img(invid_shell::ui::images::logo(44.))
                .h(sp(44.))
                .w(sp(44. * 900. / 903.)),
        )
        .child(
            div()
                .flex()
                .flex_1()
                .flex_col()
                .gap(sp(2.))
                .min_w_0()
                // 1.0.0's height: GPUI rounds the two line heights down.
                .when(meta.is_some(), |d| d.min_h(sp(24. * 1.1 + 2. + 13. * 1.25)))
                .child(
                    div()
                        .id("setup-title")
                        .role(gpui::Role::Heading)
                        .aria_level(1)
                        .aria_label(title.clone())
                        .child(
                            Spaced::new(title)
                                .uppercase()
                                .font(theme::display_font())
                                .size(sp(24.))
                                .line_height(sp(24. * 1.1))
                                .tracking(theme::DISPLAY_TRACKING),
                        ),
                )
                .children(meta.map(|meta| {
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .line_height(relative(1.25))
                        .text_color(theme::TEXT_3)
                        .child(meta)
                })),
        )
}

/// `.setup__steps`: a bar and a label for each step. `at` is the current
/// step, None once setup closed or failed; `all` lights every bar.
pub fn steps(
    label: &'static str,
    names: [&'static str; 3],
    at: Option<usize>,
    all: bool,
) -> impl IntoElement {
    div()
        .id("setup-steps")
        .role(gpui::Role::List)
        .aria_label(label)
        .flex()
        .gap(sp(8.))
        .pt(sp(16.))
        .px(sp(28.))
        .children(names.into_iter().enumerate().map(move |(index, name)| {
            let current = at == Some(index);
            let done = at.is_some_and(|at| index < at);
            let lit = current || done || all;
            div()
                .id(name)
                .role(gpui::Role::ListItem)
                .aria_label(if current {
                    SharedString::from(format!("{name}, current step"))
                } else {
                    name.into()
                })
                .flex()
                .flex_1()
                .flex_col()
                .gap(sp(6.))
                .child(div().h(sp(3.)).rounded(sp(2.)).bg(if lit {
                    theme::ACCENT
                } else {
                    theme::OVERLAY
                }))
                .child(
                    overline(name)
                        .line_height(sp(11. * theme::LINE_HEIGHT))
                        .color(if current {
                            theme::TEXT
                        } else if done {
                            theme::TEXT_2
                        } else {
                            theme::DISABLED
                        }),
                )
        }))
}

/// `.setup__body`: the options, or a question.
pub fn body() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(20.))
        .pt(sp(20.))
        .px(sp(28.))
        .pb(sp(24.))
}

/// `.setup__intro`.
pub fn intro(text: &'static str) -> impl IntoElement {
    div()
        .text_color(theme::TEXT_2)
        .line_height(relative(1.55))
        .child(text)
}

/// `.setup__note`: an information line in a blue box.
pub fn note(text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    div()
        .id("setup-note")
        .role(gpui::Role::Note)
        .aria_label(text.clone())
        .flex()
        .items_start()
        .gap(sp(10.))
        .p(sp(12.))
        .border_1()
        .border_color(theme::INFO_LINE)
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::INFO_TINT)
        .text_color(theme::TEXT_2)
        .text_size(theme::TEXT_CONTROL)
        .line_height(relative(1.45))
        .child(Icon::new("info").size(sp(18.)).color(theme::INFO))
        .child(div().flex_1().min_w_0().child(text))
}

/// `.setup__foot`: the buttons, after `lead` (the terms) or at the end.
pub fn foot(lead: Option<AnyElement>, buttons: Vec<AnyElement>) -> impl IntoElement {
    let end = lead.is_none();
    div()
        .flex()
        .items_center()
        .when(end, |d| d.justify_end())
        .gap(sp(10.))
        .pt(sp(16.))
        .px(sp(28.))
        .pb(sp(24.))
        .border_t_1()
        .border_color(theme::BORDER)
        .children(lead)
        .children(buttons)
}

/// `.setup__progress`: what is happening, how far, and the file.
pub fn progress(title: &'static str, percent: u8, file: Option<&str>) -> impl IntoElement {
    let percent = percent.min(100);
    div()
        .flex()
        .flex_col()
        .gap(sp(12.))
        .pt(sp(28.))
        .px(sp(28.))
        .pb(sp(32.))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(sp(12.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .child(
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .font_features(theme::tabular_nums())
                        .child(format!("{percent}%")),
                ),
        )
        .child(
            div()
                .id("setup-progress")
                .role(gpui::Role::ProgressIndicator)
                .aria_label(title)
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(100.)
                .aria_numeric_value(percent.into())
                .w_full()
                .h(sp(8.))
                .rounded(theme::RADIUS_PILL)
                .bg(theme::OVERLAY)
                .overflow_hidden()
                .child(
                    div()
                        .h_full()
                        .w(relative(f32::from(percent) / 100.))
                        .rounded(theme::RADIUS_PILL)
                        .bg(theme::ACCENT),
                ),
        )
        .child(
            div()
                .font(theme::mono_font())
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .truncate()
                .child(file.unwrap_or("Preparing…").to_owned()),
        )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Success,
    Quiet,
    Danger,
}

/// `.setup__outcome`: done, closed or failed.
pub fn outcome(
    tone: Tone,
    icon: &'static str,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    warning: Option<String>,
) -> impl IntoElement {
    let title = title.into();
    let text = text.into();
    let icon = match tone {
        Tone::Success => div()
            .flex()
            .items_center()
            .justify_center()
            .size(sp(48.))
            .mb(sp(8.))
            .rounded(theme::RADIUS_PILL)
            .bg(theme::ONLINE_TINT)
            .child(Icon::new(icon).size(sp(28.)).color(theme::ONLINE)),
        Tone::Quiet => div()
            .opacity(0.6)
            .child(Icon::new(icon).size(sp(40.)).color(theme::TEXT_3)),
        Tone::Danger => div().child(Icon::new(icon).size(sp(40.)).color(theme::DANGER_TEXT)),
    };
    let line = |text: SharedString, colour: Rgba| {
        div()
            .max_w(sp(360.))
            .text_color(colour)
            .line_height(relative(1.55))
            .child(text)
    };
    div()
        .id("setup-outcome")
        .role(if tone == Tone::Danger {
            gpui::Role::Alert
        } else {
            gpui::Role::Status
        })
        .aria_label(SharedString::from(format!("{title}. {text}")))
        .flex()
        .flex_col()
        .items_center()
        .gap(sp(8.))
        .py(sp(32.))
        .px(sp(28.))
        .text_center()
        .child(icon)
        .child(
            div()
                .id("setup-outcome-title")
                .role(gpui::Role::Heading)
                .aria_level(2)
                .aria_label(title.clone())
                .child(display_title(title)),
        )
        .child(line(text, theme::TEXT_3))
        .children(
            warning.map(|warning| line(warning.into(), theme::WARN).text_size(theme::TEXT_CONTROL)),
        )
}

/// `.setup__loading`: the spinner while setup looks at the computer.
pub fn loading(label: &'static str) -> impl IntoElement {
    div()
        .id("setup-loading")
        .role(gpui::Role::Status)
        .aria_label(label)
        .flex()
        .flex_col()
        .items_center()
        .gap(sp(14.))
        .py(sp(48.))
        .px(sp(28.))
        .child(Spinner::new())
        .child(overline(label))
}
