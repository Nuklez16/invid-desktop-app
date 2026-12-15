//! Popovers and menus from base.css (`.popover`, `.menu`, `.menu__item`,
//! `.menu__rule`) and `useDismiss` from ui.tsx: a box anchored to the
//! control that opened it, closed by Escape when it is the newest layer or by
//! a press anywhere outside it and that control.
use crate::theme::{self, Z};
use crate::ui::{focus, icon::Icon, layers::Layer};
use gpui::{
    Anchor, AnyElement, App, Bounds, ClickEvent, Div, ElementId, FontWeight, IntoElement,
    MouseDownEvent, Pixels, RenderOnce, Rgba, SharedString, Window, anchored, canvas, deferred,
    div, point, prelude::*, px, relative,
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
    div().flex().flex_col().gap(px(2.)).p(px(6.))
}

/// `.menu__rule`: a divider between groups of rows.
pub fn menu_rule() -> Div {
    div().h(px(1.)).my(px(4.)).bg(theme::BORDER)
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
}

#[derive(IntoElement)]
pub struct Popover {
    id: ElementId,
    open: bool,
    trigger: AnyElement,
    content: Option<AnyElement>,
    placement: Placement,
    gap: Pixels,
    shift: Pixels,
    z: Z,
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
            placement: Placement::BelowStart,
            gap: px(6.),
            shift: px(0.),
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
    pub fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }

    /// Moves the box sideways, outwards from its aligned edge (`right: -8px`
    /// is a shift of 8).
    pub fn shift(mut self, shift: Pixels) -> Self {
        self.shift = shift;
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
        });
        let has_layer = state.read(cx).layer.is_some();
        if self.open && !has_layer {
            let dismiss = self.on_dismiss.clone();
            let layer = Layer::open(self.z, None, window, cx, move |w, cx| dismiss(w, cx));
            state.update(cx, |s, _| s.layer = Some(layer));
        } else if !self.open
            && has_layer
            && let Some(layer) = state.update(cx, |s, _| s.layer.take())
        {
            layer.close(window, cx);
        }
        let recorder = state.clone();
        let outside = state.clone();
        let dismiss = self.on_dismiss.clone();
        let (anchor, corner, offset) = match self.placement {
            Placement::BelowStart => (
                Anchor::TopLeft,
                (false, false),
                point(-self.shift, self.gap),
            ),
            Placement::BelowEnd => (Anchor::TopRight, (false, true), point(self.shift, self.gap)),
            Placement::AboveStart => (
                Anchor::BottomLeft,
                (true, false),
                point(-self.shift, -self.gap),
            ),
            Placement::AboveEnd => (
                Anchor::BottomRight,
                (true, true),
                point(self.shift, -self.gap),
            ),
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
                                    .snap_to_window_with_margin(px(8.))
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
                                            .child(content),
                                    ),
                            )
                            .priority(self.z.priority()),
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
            checked: false,
            on_click: None,
        }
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
        let rest: Rgba = if self.checked {
            theme::WHITE
        } else if self.danger {
            theme::DANGER_TEXT
        } else if lit {
            theme::TEXT
        } else {
            theme::TEXT_2
        };
        let hover: Rgba = if self.danger || self.checked {
            rest
        } else {
            theme::TEXT
        };
        let group = SharedString::from(format!("menu-row-{:?}", self.id));
        let on_click = self.on_click;
        div()
            .id(self.id)
            .group(group.clone())
            .track_focus(&handle)
            .role(gpui::Role::MenuItem)
            .aria_label(self.label.clone())
            .flex()
            .items_center()
            .gap(px(10.))
            .w_full()
            .min_h(if self.small { px(32.) } else { theme::CONTROL })
            .px(px(10.))
            .rounded(theme::RADIUS_CONTROL)
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::MEDIUM)
            .text_color(rest)
            .cursor_pointer()
            .when(self.checked, |d| d.bg(theme::ACCENT))
            .when(lit && !self.checked, |d| d.bg(theme::RAISED))
            .when(!self.checked, |d| {
                d.hover(move |s| s.bg(theme::RAISED).text_color(hover))
            })
            .when_some(self.icon, |d, (name, fill)| {
                d.child(
                    Icon::new(name)
                        .fill(fill)
                        .color(rest)
                        .hover_color(group, hover),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .children(self.trailing)
            .when_some(on_click, |d, handler| {
                d.on_click(move |e, w, cx| handler(e, w, cx))
            })
    }
}
