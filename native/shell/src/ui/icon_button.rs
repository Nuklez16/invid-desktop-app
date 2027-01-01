//! `IconButton` from ui.tsx (`.icon-button`, `--md`, `--outlined`,
//! `.is-active`): a square button holding one icon, named for screen
//! readers and its tooltip by `label`. With `off` the icon is 1.0.0's
//! `OffIcon` instead, crossed out, as the voice bar's mute and deafen are.
use crate::theme;
use crate::ui::{
    focus,
    icon::{self, Icon},
    tooltip::tooltip,
};
use gpui::{
    AnyElement, App, ClickEvent, CursorStyle, ElementId, FocusHandle, Hsla, IntoElement,
    RenderOnce, Rgba, SharedString, Window, div, prelude::*,
};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconButtonSize {
    /// 28px.
    #[default]
    Small,
    /// 36px.
    Medium,
}

type Handler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: SharedString,
    label: SharedString,
    size: IconButtonSize,
    icon_size: Option<gpui::AbsoluteLength>,
    fill: bool,
    active: bool,
    outlined: bool,
    expanded: Option<bool>,
    colour: Option<Hsla>,
    hover_colour: Option<Hsla>,
    background: Option<Hsla>,
    surface: Rgba,
    off: bool,
    disabled: bool,
    pressed: Option<bool>,
    title: Option<SharedString>,
    why: Option<SharedString>,
    focus: Option<FocusHandle>,
    on_click: Option<Handler>,
    children: Vec<AnyElement>,
    badge: Option<AnyElement>,
    tooltip: bool,
}

impl IconButton {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl Into<SharedString>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into(),
            label: label.into(),
            size: IconButtonSize::Small,
            icon_size: None,
            fill: false,
            active: false,
            outlined: false,
            expanded: None,
            colour: None,
            hover_colour: None,
            background: None,
            surface: theme::CANVAS,
            off: false,
            disabled: false,
            pressed: None,
            title: None,
            why: None,
            focus: None,
            on_click: None,
            children: Vec::new(),
            badge: None,
            tooltip: true,
        }
    }

    pub fn size(mut self, size: IconButtonSize) -> Self {
        self.size = size;
        self
    }

    pub fn medium(self) -> Self {
        self.size(IconButtonSize::Medium)
    }

    pub fn icon_size(mut self, size: impl Into<gpui::AbsoluteLength>) -> Self {
        self.icon_size = Some(size.into());
        self
    }

    pub fn fill(mut self, fill: bool) -> Self {
        self.fill = fill;
        self
    }

    /// `.is-active`: drawn as if hovered, for a panel that is open.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn outlined(mut self) -> Self {
        self.outlined = true;
        self
    }

    /// `aria-expanded`, for a button that opens a popover.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    /// Overrides the resting icon colour (`--ui-text-2`).
    pub fn color(mut self, colour: impl Into<Hsla>) -> Self {
        self.colour = Some(colour.into());
        self
    }

    /// Overrides the icon colour while hovered or active (`--ui-text`), as
    /// `.voicebar .icon-button.is-off` keeps its red.
    pub fn hover_color(mut self, colour: impl Into<Hsla>) -> Self {
        self.hover_colour = Some(colour.into());
        self
    }

    /// The icon crossed out (`OffIcon`) in place of the plain one.
    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    /// The colour the button sits on (`--surface`, else the canvas), which
    /// parts an `off` icon's slash from the icon while nothing is behind it.
    pub fn surface(mut self, colour: Rgba) -> Self {
        self.surface = colour;
        self
    }

    /// A `disabled` button: `--ui-disabled`, not clickable, and the
    /// not-allowed pointer (`.voicebar .icon-button:disabled`).
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// `aria-pressed`, for a button that turns something on and off.
    pub fn pressed(mut self, pressed: bool) -> Self {
        self.pressed = Some(pressed);
        self
    }

    /// A tooltip (`title`) that says more than the button's name.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Why it is disabled, in its tooltip and to a screen reader beside its
    /// name, as [`crate::ui::Button::why`].
    pub fn why(mut self, why: impl Into<SharedString>) -> Self {
        self.why = Some(why.into());
        self
    }

    /// Overrides the resting background (transparent), as the lightbox's close does.
    pub fn background(mut self, colour: impl Into<Hsla>) -> Self {
        self.background = Some(colour.into());
        self
    }

    pub fn track_focus(mut self, handle: &FocusHandle) -> Self {
        self.focus = Some(handle.clone());
        self
    }

    /// No tooltip, where the label is shown beside the button anyway.
    pub fn no_tooltip(mut self) -> Self {
        self.tooltip = false;
        self
    }

    /// A badge or dot laid over the button's corner.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    /// A count that overhangs the button's corner (`.vbadge` in a
    /// `.vbadged` wrapper). It is drawn after the button, in a relative
    /// wrapper of the button's size, so an outlined button's border, which
    /// GPUI paints after an element's children, cannot cross it. Position
    /// it absolutely against that wrapper.
    pub fn badge(mut self, badge: impl IntoElement) -> Self {
        self.badge = Some(badge.into_any_element());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = self
            .focus
            .clone()
            .unwrap_or_else(|| focus::handle(self.id.clone(), window, cx));
        let ring = focus::visible(&handle, window);
        let side = match self.size {
            IconButtonSize::Small => theme::CONTROL_SM,
            IconButtonSize::Medium => theme::CONTROL,
        };
        let group = SharedString::from(format!("icon-button-{:?}", self.id));
        let disabled = self.disabled;
        let (rest, lit) = if disabled {
            let grey = theme::colour(theme::DISABLED);
            (grey, grey)
        } else {
            (
                self.colour.unwrap_or(theme::colour(theme::TEXT_2)),
                self.hover_colour.unwrap_or(theme::colour(theme::TEXT)),
            )
        };
        let on_click = self.on_click.clone().filter(|_| !disabled);
        let label = self.label.clone();
        let tip = (self.why.clone().or(self.title.clone())).unwrap_or_else(|| label.clone());
        // What shows behind the icon: the button's own background, else
        // what it sits on; hovered or active, `--ui-raised`.
        let raised = theme::colour(theme::RAISED);
        let behind = self.background.unwrap_or(theme::colour(self.surface));
        let icon = Icon::new(self.icon)
            .fill(self.fill)
            .size(self.icon_size.unwrap_or(theme::ICON.into()));
        let icon = match (self.off, self.active) {
            (true, true) => icon::off_in_button(icon, group.clone(), (lit, raised), (lit, raised)),
            (true, false) => {
                icon::off_in_button(icon, group.clone(), (rest, behind), (lit, raised))
            }
            (false, active) => icon
                .color(if active { lit } else { rest })
                .hover_color(group.clone(), lit)
                .into_any_element(),
        };
        let badge = self.badge;
        let button = div()
            .id(self.id)
            .group(group.clone())
            .track_focus(&handle)
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .when_some(self.why, |d, why| d.aria_description(why))
            .when_some(self.expanded, |d, e| d.aria_expanded(e))
            .when_some(self.pressed, |d, p| d.aria_toggled(gpui::Toggled::from(p)))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(side)
            .rounded(theme::RADIUS_CONTROL)
            .map(|d| {
                if disabled {
                    d.cursor(CursorStyle::OperationNotAllowed)
                } else {
                    d.cursor_pointer()
                }
            })
            .when_some(self.background, |d, bg| d.bg(bg))
            .when(self.outlined, |d| {
                d.border_1().border_color(theme::CONTROL_BORDER)
            })
            .when(self.active, |d| d.bg(theme::RAISED))
            .hover({
                let outlined = self.outlined;
                move |s| {
                    let s = s.bg(theme::RAISED);
                    if outlined {
                        s.border_color(theme::CONTROL_HOVER)
                    } else {
                        s
                    }
                }
            })
            .child(icon)
            .children(self.children)
            // A browser hides a `title` once the button is pressed; at least
            // keep it off the menu or popover the button opened.
            .when(self.tooltip && self.expanded != Some(true), |d| {
                d.tooltip(tooltip(tip))
            })
            .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
            .when_some(on_click, |d, handler| {
                d.on_click(move |event, window, cx| handler(event, window, cx))
            });
        match badge {
            None => button.into_any_element(),
            Some(badge) => div()
                .relative()
                .flex()
                .flex_none()
                .size(side)
                .child(button)
                .child(badge)
                .into_any_element(),
        }
    }
}
