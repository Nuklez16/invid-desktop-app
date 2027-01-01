//! Popovers and menus from base.css (`.popover`, `.menu`, `.menu__item`,
//! `.menu__rule`) and `useDismiss` from ui.tsx: a box anchored to the
//! control that opened it, closed by Escape when it is the newest layer or by
//! a press anywhere outside it and that control.
use crate::theme::sp;
use crate::theme::{self, Z};
use crate::ui::{cover::cover, focus, icon::Icon, layers::Layer};
use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Div, ElementId, FontWeight, IntoElement,
    MouseDownEvent, Pixels, Rems, RenderOnce, Rgba, SharedString, Window, anchored, canvas,
    deferred, div, point, prelude::*, relative,
};
use std::rc::Rc;

/// `.popover`: the bordered, shadowed surface. Size and contents are the caller's.
pub fn popover_surface() -> Div {
    div()
        .border_1()
        .border_color(theme::CONTROL_BORDER)
        .rounded(theme::RADIUS_PANEL)
        .bg(theme::SURFACE)
        .shadow(theme::shadow_pop())
}

/// `.menu`: a column of rows inside a popover.
pub fn menu_list() -> Div {
    div().flex().flex_col().gap(sp(2.)).p(sp(6.))
}

/// `.menu__rule`: a divider between groups of rows.
pub fn menu_rule() -> Div {
    div().h(sp(1.)).my(sp(4.)).bg(theme::BORDER)
}

/// Where the popover opens relative to its control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Under the control, left edges aligned.
    BelowStart,
    /// Under the control, right edges aligned.
    BelowEnd,
    /// Over the control, left edges aligned (the voice bar's menus).
    AboveStart,
    AboveEnd,
}

type Dismiss = Rc<dyn Fn(&mut Window, &mut App)>;

struct State {
    trigger: Bounds<Pixels>,
    layer: Option<Layer>,
    /// Paint priority, worked out when it opened: its own kind's, or just
    /// above the highest layer already open (a dialog it sits in).
    priority: usize,
}

#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    open: bool,
    trigger: AnyElement,
    content: Option<AnyElement>,
    placement: Placement,
    gap: Rems,
    shift: Rems,
    z: Z,
    beside_players: bool,
    block: bool,
    on_dismiss: Dismiss,
}

impl Popover {
    /// `trigger` is the control; `on_dismiss` should set the owner's open
    /// flag to false.
    pub fn new(
        id: impl Into<ElementId>,
        open: bool,
        trigger: impl IntoElement,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            open,
            trigger: trigger.into_any_element(),
            content: None,
            beside_players: false,
            placement: Placement::BelowStart,
            gap: sp(6.),
            shift: sp(0.),
            z: Z::Popover,
            block: false,
            on_dismiss: Rc::new(on_dismiss),
        }
    }

    /// Lets the control fill its container's width (a select's box).
    pub fn block(mut self) -> Self {
        self.block = true;
        self
    }

    /// The box, usually `popover_surface()` with its rows.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    /// Space between the control and the box (`top: calc(100% + gap)`).
    pub fn gap(mut self, gap: Rems) -> Self {
        self.gap = gap;
        self
    }

    /// Moves the box sideways, outwards from its aligned edge (`right: -8px`
    /// is a shift of 8).
    pub fn shift(mut self, shift: Rems) -> Self {
        self.shift = shift;
        self
    }

    /// A list that comes and goes while typing: a link's player stays, cut
    /// out where the list is ([`crate::ui::cover`]), as for the `@` picker.
    /// The content is a `popover_surface`.
    pub fn beside_players(mut self) -> Self {
        self.beside_players = true;
        self
    }

    /// `Z::Floating` for a picker that may reach over the title bar.
    pub fn z(mut self, z: Z) -> Self {
        self.z = z;
        self
    }
}

impl RenderOnce for Popover {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State {
            trigger: Bounds::default(),
            layer: None,
            priority: 0,
        });
        let has_layer = state.read(cx).layer.is_some();
        if self.open && !has_layer {
            let dismiss = self.on_dismiss.clone();
            let under = crate::ui::layers::highest(window, cx);
            let priority = under.map_or(0, |z| z.priority() + 1).max(self.z.priority());
            let layer = Layer::open(self.z, None, window, cx, move |w, cx| dismiss(w, cx));
            if self.beside_players {
                layer.beside_players(cx);
            }
            state.update(cx, |s, _| {
                s.layer = Some(layer);
                s.priority = priority;
            });
        } else if !self.open
            && has_layer
            && let Some(layer) = state.update(cx, |s, _| s.layer.take())
        {
            layer.close(window, cx);
        }
        let priority = state.read(cx).priority.max(self.z.priority());
        let recorder = state.clone();
        let outside = state.clone();
        let dismiss = self.on_dismiss.clone();
        let rem = window.rem_size();
        let (gap, shift) = (self.gap.to_pixels(rem), self.shift.to_pixels(rem));
        let (anchor, corner, offset) = match self.placement {
            Placement::BelowStart => (Anchor::TopLeft, (false, false), point(-shift, gap)),
            Placement::BelowEnd => (Anchor::TopRight, (false, true), point(shift, gap)),
            Placement::AboveStart => (Anchor::BottomLeft, (true, false), point(-shift, -gap)),
            Placement::AboveEnd => (Anchor::BottomRight, (true, true), point(shift, -gap)),
        };
        div()
            .id(self.id)
            .relative()
            .flex_none()
            .when(self.block, |d| d.w_full())
            .child(self.trigger)
            .child(
                canvas(
                    move |bounds, _, cx| recorder.update(cx, |s, _| s.trigger = bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .when_some(self.content.filter(|_| self.open), |d, content| {
                let (above, end) = corner;
                d.child(
                    div()
                        .absolute()
                        .when(above, |d| d.top_0())
                        .when(!above, |d| d.top(relative(1.)))
                        .when(end, |d| d.right_0())
                        .when(!end, |d| d.left_0())
                        .child(
                            deferred(
                                anchored()
                                    .anchor(anchor)
                                    .offset(offset)
                                    .snap_to_window_with_margin(theme::scaled(8., window))
                                    .child(
                                        div()
                                            .occlude()
                                            .on_mouse_down_out(
                                                move |event: &MouseDownEvent, window, cx| {
                                                    if !outside
                                                        .read(cx)
                                                        .trigger
                                                        .contains(&event.position)
                                                    {
                                                        dismiss(window, cx);
                                                    }
                                                },
                                            )
                                            .relative()
                                            .child(content)
                                            .when(self.beside_players, |d| {
                                                // The surface's border is
                                                // what a cover is placed in.
                                                d.child(
                                                    div()
                                                        .absolute()
                                                        .inset(gpui::px(1.))
                                                        .child(cover(theme::RADIUS_PANEL)),
                                                )
                                            }),
                                    ),
                            )
                            .priority(priority),
                        ),
                )
            })
    }
}

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// `.menu__item`: one row of a popover menu (the account menu, a header's
/// More menu, a select's options).
#[derive(IntoElement)]
pub struct MenuRow {
    id: ElementId,
    label: SharedString,
    icon: Option<(SharedString, bool)>,
    trailing: Option<AnyElement>,
    danger: bool,
    active: bool,
    small: bool,
    checked: bool,
    text_size: Option<Rems>,
    gap: Option<Rems>,
    text_colour: Option<Rgba>,
    icon_colour: Option<Rgba>,
    icon_size: Option<Rems>,
    disabled: bool,
    on_click: Option<Click>,
}

impl MenuRow {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            trailing: None,
            danger: false,
            active: false,
            small: false,
            text_size: None,
            gap: None,
            text_colour: None,
            icon_colour: None,
            icon_size: None,
            checked: false,
            disabled: false,
            on_click: None,
        }
    }

    /// Drawn dimmed, and clicking does nothing.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn icon(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some((name.into(), false));
        self
    }

    pub fn icon_filled(mut self, name: impl Into<SharedString>) -> Self {
        self.icon = Some((name.into(), true));
        self
    }

    pub fn trailing(mut self, element: impl IntoElement) -> Self {
        self.trailing = Some(element.into_any_element());
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    /// `.is-active`: highlighted, as for keyboard movement or the current choice.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// `--sm`: 32px.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// A menu's own row size, as `.voicebar__menu .menu__item` (14px).
    pub fn text_size(mut self, size: Rems) -> Self {
        self.text_size = Some(size);
        self
    }

    /// Space between the icon and the label (10px by default).
    pub fn gap(mut self, gap: Rems) -> Self {
        self.gap = Some(gap);
        self
    }

    /// The label's colour at rest, for menus that set their own.
    pub fn text_colour(mut self, colour: Rgba) -> Self {
        self.text_colour = Some(colour);
        self
    }

    /// The icon's colour, when it differs from the label's.
    pub fn icon_colour(mut self, colour: Rgba) -> Self {
        self.icon_colour = Some(colour);
        self
    }

    /// The icon's size (20px by default; most of 1.0.0's menus give 18).
    pub fn icon_size(mut self, size: Rems) -> Self {
        self.icon_size = Some(size);
        self
    }

    /// The chosen option of a select (accent background, white text).
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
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

impl RenderOnce for MenuRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = focus::handle(self.id.clone(), window, cx);
        let ring = focus::visible(&handle, window);
        let lit = self.active || ring;
        let rest: Rgba = if self.disabled {
            theme::DISABLED
        } else if self.checked {
            theme::WHITE
        } else if self.danger {
            theme::DANGER_TEXT
        } else if lit {
            theme::TEXT
        } else {
            self.text_colour.unwrap_or(theme::TEXT_2)
        };
        let hover: Rgba = if self.danger || self.checked {
            rest
        } else {
            theme::TEXT
        };
        let group = SharedString::from(format!("menu-row-{:?}", self.id));
        let on_click = self.on_click.filter(|_| !self.disabled);
        let disabled = self.disabled;
        div()
            .id(self.id)
            .group(group.clone())
            .track_focus(&handle)
            .role(gpui::Role::MenuItem)
            .aria_label(self.label.clone())
            .flex()
            .items_center()
            .gap(self.gap.unwrap_or(sp(10.)))
            .w_full()
            .min_h(if self.small { sp(32.) } else { theme::CONTROL })
            .px(sp(10.))
            .rounded(theme::RADIUS_CONTROL)
            .text_size(self.text_size.unwrap_or(theme::TEXT_CONTROL))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rest)
            .when(!disabled, |d| d.cursor_pointer())
            .when(self.checked, |d| d.bg(theme::ACCENT))
            .when(lit && !self.checked && !disabled, |d| d.bg(theme::RAISED))
            .when(!self.checked && !disabled, |d| {
                d.hover(move |s| s.bg(theme::RAISED).text_color(hover))
            })
            .when_some(self.icon, |d, (name, fill)| {
                d.child(
                    Icon::new(name)
                        .fill(fill)
                        .when_some(self.icon_size, |i, size| i.size(size))
                        .color(self.icon_colour.unwrap_or(rest))
                        .when(self.icon_colour.is_none() && !disabled, |i| {
                            i.hover_color(group, hover)
                        }),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .children(self.trailing)
            .when_some(on_click, |d, handler| {
                d.on_click(move |e, w, cx| handler(e, w, cx))
            })
    }
}
