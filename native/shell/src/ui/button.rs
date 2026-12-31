//! `.button` from base.css: secondary by default, `--primary`, `--ghost`,
//! `--sm`, `--lg`, `--block`, `--square` and `.is-danger`.
use crate::theme;
use crate::theme::sp;
use crate::ui::{focus, icon::Icon, tooltip::tooltip};
use gpui::{
    AnyElement, App, ClickEvent, CursorStyle, ElementId, FocusHandle, FontWeight, IntoElement,
    Rems, RenderOnce, Rgba, SharedString, Window, div, prelude::*, relative,
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonVariant {
    #[default]
    Secondary,
    Primary,
    Ghost,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonSize {
    /// `--sm`: 28px, 13px text.
    Small,
    /// 36px, 14px text.
    #[default]
    Medium,
    /// `--lg`: 44px.
    Large,
}

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<(SharedString, bool)>,
    icon_size: Option<gpui::Rems>,
    variant: ButtonVariant,
    size: ButtonSize,
    danger: bool,
    disabled: bool,
    block: bool,
    square: bool,
    justify_start: bool,
    title: Option<SharedString>,
    why: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_click: Option<Handler>,
    trailing: Option<AnyElement>,
    icon_colour: Option<Rgba>,
}

/// The colours of one state: border, background, text.
struct Look {
    border: Rgba,
    background: Rgba,
    text: Rgba,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            icon_size: None,
            variant: ButtonVariant::Secondary,
            size: ButtonSize::Medium,
            danger: false,
            disabled: false,
            block: false,
            square: false,
            justify_start: false,
            title: None,
            why: None,
            focus: None,
            on_click: None,
            trailing: None,
            icon_colour: None,
        }
    }

    /// The icon in its own colour, as `.voice__leave-icon` (1.0.0).
    pub fn icon_colour(mut self, colour: Rgba) -> Self {
        self.icon_colour = Some(colour);
        self
    }

    pub fn primary(mut self) -> Self {
        self.variant = ButtonVariant::Primary;
        self
    }

    pub fn ghost(mut self) -> Self {
        self.variant = ButtonVariant::Ghost;
        self
    }

    pub fn variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn size(mut self, size: ButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn small(self) -> Self {
        self.size(ButtonSize::Small)
    }

    pub fn large(self) -> Self {
        self.size(ButtonSize::Large)
    }

    /// `.is-danger`: the text in `--ui-danger-text`.
    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// `--block`: the full width of its container.
    pub fn block(mut self) -> Self {
        self.block = true;
        self
    }

    /// `--square`: 36px wide, for a single icon.
    pub fn square(mut self) -> Self {
        self.square = true;
        self
    }

    /// Content at the start rather than centred, as the details panel's
    /// actions are.
    pub fn justify_start(mut self) -> Self {
        self.justify_start = true;
        self
    }

    /// An icon before the label (20px).
    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some((name.into(), false));
        self
    }

    /// The icon's size when not the usual 20px (`<Icon size={16}>`).
    pub fn icon_size(mut self, size: gpui::Rems) -> Self {
        self.icon_size = Some(size);
        self
    }

    pub fn icon_filled(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some((name.into(), true));
        self
    }

    /// Something after the label, such as a count.
    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    /// The tooltip, and the accessible name of an icon-only button.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Why it can't be used: its tooltip in place of the title, and its
    /// accessible description. Its name stays what it does.
    pub fn why(mut self, why: impl Into<SharedString>) -> Self {
        self.why = Some(why.into());
        self
    }

    /// A focus handle owned by the caller, to focus the button or return to it.
    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    fn looks(&self) -> (Look, Look) {
        let text = |normal| {
            if self.danger {
                theme::DANGER_TEXT
            } else {
                normal
            }
        };
        let transparent = Rgba {
            a: 0.,
            ..theme::CANVAS
        };
        if self.disabled {
            let background = if self.variant == ButtonVariant::Ghost {
                transparent
            } else {
                theme::MUTED_FILL
            };
            let look = || Look {
                border: background,
                background,
                text: theme::DISABLED,
            };
            return (look(), look());
        }
        match self.variant {
            ButtonVariant::Secondary => (
                Look {
                    border: theme::CONTROL_BORDER,
                    background: theme::RAISED,
                    text: text(theme::TEXT),
                },
                Look {
                    border: theme::CONTROL_HOVER,
                    background: theme::OVERLAY,
                    text: text(theme::TEXT),
                },
            ),
            ButtonVariant::Primary => (
                Look {
                    border: theme::ACCENT,
                    background: theme::ACCENT,
                    text: theme::WHITE,
                },
                Look {
                    border: theme::ACCENT_HOVER,
                    background: theme::ACCENT_HOVER,
                    text: theme::WHITE,
                },
            ),
            ButtonVariant::Ghost => (
                Look {
                    border: transparent,
                    background: transparent,
                    text: text(theme::TEXT_2),
                },
                Look {
                    border: transparent,
                    background: theme::RAISED,
                    text: text(theme::TEXT),
                },
            ),
        }
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = self
            .focus
            .clone()
            .unwrap_or_else(|| focus::handle(self.id.clone(), window, cx));
        let ring = focus::visible(&handle, window);
        let (normal, hover) = self.looks();
        let (height, padding, text_size): (Rems, Rems, Rems) = match self.size {
            ButtonSize::Small => (theme::CONTROL_SM, sp(10.), theme::TEXT_CONTROL),
            ButtonSize::Medium => (theme::CONTROL, sp(16.), theme::TEXT_BODY),
            ButtonSize::Large => (theme::CONTROL_LG, sp(20.), theme::TEXT_BODY),
        };
        let group = SharedString::from(format!("button-{:?}", self.id));
        let disabled = self.disabled;
        let icon_colour = self.icon_colour;
        let label = self.label.clone();
        let accessible = self.title.clone().unwrap_or_else(|| label.clone());
        let on_click = self.on_click.clone();
        div()
            .id(self.id)
            .group(group.clone())
            .track_focus(&handle)
            .role(gpui::Role::Button)
            .aria_label(accessible)
            .when_some(self.why.clone(), |d, why| d.aria_description(why))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .when(!self.justify_start, |d| d.justify_center())
            .gap(sp(6.))
            .min_h(height)
            .when(self.square, |d| d.w(theme::CONTROL))
            .when(!self.square, |d| d.px(padding))
            .when(self.block, |d| d.w_full())
            .border_1()
            .border_color(normal.border)
            .rounded(theme::RADIUS_CONTROL)
            .bg(normal.background)
            .text_color(normal.text)
            .text_size(text_size)
            .line_height(relative(theme::LINE_HEIGHT))
            .font_weight(FontWeight::SEMIBOLD)
            .when(disabled, |d| d.cursor(CursorStyle::OperationNotAllowed))
            .when(!disabled, |d| {
                d.cursor_pointer().hover(move |s| {
                    s.border_color(hover.border)
                        .bg(hover.background)
                        .text_color(hover.text)
                })
            })
            .when_some(self.icon, |d, (name, fill)| {
                d.child(
                    Icon::new(name)
                        .fill(fill)
                        .when_some(self.icon_size, |i, size| i.size(size))
                        .color(icon_colour.unwrap_or(normal.text))
                        .when(!disabled && icon_colour.is_none(), |i| {
                            i.hover_color(group.clone(), hover.text)
                        }),
                )
            })
            .when(!self.square && !self.label.is_empty(), |d| d.child(label))
            .children(self.trailing)
            .when_some(self.why.or(self.title), |d, words| {
                d.tooltip(tooltip(words))
            })
            .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
            .when_some(on_click.filter(|_| !disabled), |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            })
    }
}
