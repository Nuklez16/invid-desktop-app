//! `Dialog` from ui.tsx (`.scrim`, `.dialog`): a modal box over a dark
//! backdrop that starts under the title bar, so the window can still be
//! moved, minimised or closed. Its head and buttons stay put and the body
//! scrolls. On opening it focuses `autofocus`, else the first control after
//! its close button; Tab stays inside; focus goes back to what opened it.
//! Escape closes only the topmost layer, and the backdrop closes it only
//! when a press and its release both land on the backdrop.
//!
//! Render it from the owner's view while it is open; `on_close` should stop
//! rendering it.
use crate::theme::sp;
use crate::theme::{self, Z};
use crate::ui::{
    focus, icon_button::IconButton, label::display_title, layers::Layer, scrollbar::Scrollbar,
};
use gpui::{
    AnyElement, App, ElementId, FocusHandle, IntoElement, KeyDownEvent, MouseButton, Rems,
    RenderOnce, SharedString, Window, anchored, deferred, div, point, prelude::*, relative,
};
use std::rc::Rc;

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

struct State {
    region: FocusHandle,
    scroll: gpui::ScrollHandle,
    layer: Option<Layer>,
    pressed: bool,
}

#[derive(IntoElement)]
pub struct Dialog {
    id: ElementId,
    title: SharedString,
    framed: Option<Rems>,
    ruled: bool,
    on_close: Close,
    width: Rems,
    body: Vec<AnyElement>,
    footer: Vec<AnyElement>,
    autofocus: Option<FocusHandle>,
}

impl Dialog {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        on_close: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            on_close: Rc::new(on_close),
            width: theme::DIALOG_WIDTH,
            framed: None,
            ruled: false,
            body: Vec::new(),
            footer: Vec::new(),
            autofocus: None,
        }
    }

    /// The widest the dialog gets (520px by default); it shrinks to fit the window.
    pub fn width(mut self, width: Rems) -> Self {
        self.width = width;
        self
    }

    /// The Settings layout (`.dialog:has(.vsettings)`): `height` tall at
    /// most, rules under the head and over the buttons, and a body without
    /// padding or scrolling that the content lays out itself.
    pub fn framed(mut self, height: Rems) -> Self {
        self.framed = Some(height);
        self
    }

    /// A rule over the buttons, 16px under the body, as the channel form
    /// has (`.dialog:has(.vchannel-form) .dialog__foot`).
    pub fn ruled(mut self) -> Self {
        self.ruled = true;
        self
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.body.push(child.into_any_element());
        self
    }

    /// Buttons, right-aligned at the foot.
    pub fn footer(mut self, child: impl IntoElement) -> Self {
        self.footer.push(child.into_any_element());
        self
    }

    /// What takes focus on opening (`data-autofocus`).
    pub fn autofocus(mut self, handle: &FocusHandle) -> Self {
        self.autofocus = Some(handle.clone());
        self
    }
}

/// Moves focus to the next (or previous) tab stop inside `region`, skipping
/// `skip` unless nothing else is there.
pub fn cycle(
    region: &FocusHandle,
    skip: Option<&FocusHandle>,
    back: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let mut fallback = None;
    for _ in 0..256 {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        let Some(current) = window.focused(cx) else {
            break;
        };
        if current != *region && region.contains_focused(window, cx) {
            if Some(&current) == skip {
                if fallback.as_ref() == Some(&current) {
                    break;
                }
                fallback = Some(current);
                continue;
            }
            return;
        }
    }
    match fallback {
        Some(handle) => window.focus(&handle, cx),
        None => window.focus(region, cx),
    }
}

impl RenderOnce for Dialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, cx| State {
            region: cx.focus_handle(),
            scroll: gpui::ScrollHandle::new(),
            layer: None,
            pressed: false,
        });
        let region = state.read(cx).region.clone();
        let scroll = state.read(cx).scroll.clone();
        let bar_id = SharedString::from(format!("{:?}-scrollbar", self.id));
        let close_id = SharedString::from(format!("{:?}-close", self.id));
        let close_focus = focus::handle(close_id.clone(), window, cx);
        if state.read(cx).layer.is_none() {
            let on_close = self.on_close.clone();
            let layer = Layer::open(Z::Dialog, Some(&region), window, cx, move |w, cx| {
                on_close(w, cx)
            });
            state.update(cx, |s, _| s.layer = Some(layer));
            let autofocus = self.autofocus.clone();
            let (region, skip) = (region.clone(), close_focus.clone());
            window.on_next_frame(move |window, cx| match autofocus {
                Some(handle) => window.focus(&handle, cx),
                None => {
                    window.focus(&region, cx);
                    cycle(&region, Some(&skip), false, window, cx);
                }
            });
        }
        let viewport = window.viewport_size();
        let framed = self.framed.is_some();
        let on_close = self.on_close.clone();
        let (press, release) = (state.clone(), state.clone());
        let trap_region = region.clone();
        let scrim = div()
            .id(self.id.clone())
            .occlude()
            .w(viewport.width)
            .h(viewport.height - theme::NAV_HEIGHT.to_pixels(window.rem_size()))
            .flex()
            .items_center()
            .justify_center()
            .p(sp(24.))
            .bg(theme::SCRIM)
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                press.update(cx, |s, _| s.pressed = true);
            })
            .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                let pressed = release.update(cx, |s, _| std::mem::take(&mut s.pressed));
                if pressed {
                    on_close(window, cx);
                }
            })
            .child(
                div()
                    .id("dialog")
                    .track_focus(&region)
                    .role(gpui::Role::Dialog)
                    .aria_label(self.title.clone())
                    .occlude()
                    .capture_key_down(move |event: &KeyDownEvent, window, cx| {
                        let key = &event.keystroke;
                        if key.key == "tab" && !key.modifiers.control && !key.modifiers.alt {
                            window.prevent_default();
                            cx.stop_propagation();
                            cycle(&trap_region, None, key.modifiers.shift, window, cx);
                        }
                    })
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .w(self.width)
                    .max_w(relative(1.))
                    .max_h(relative(1.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme::CONTROL_BORDER)
                    .rounded(theme::RADIUS_PANEL)
                    .bg(theme::SURFACE)
                    .shadow(theme::shadow_dialog())
                    .when_some(self.framed, |d, height| d.h(height))
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_start()
                            .gap(sp(12.))
                            .pt(sp(20.))
                            .px(sp(24.))
                            .pb(sp(16.))
                            .when(framed, |d| {
                                d.items_center()
                                    .pt(sp(16.))
                                    .pr(sp(16.))
                                    .pb(sp(12.))
                                    .pl(sp(20.))
                                    .border_b_1()
                                    .border_color(theme::BORDER)
                            })
                            .child(div().flex_1().min_w_0().child(display_title(self.title)))
                            .child({
                                let on_close = self.on_close.clone();
                                IconButton::new(close_id, "close", "Close")
                                    .track_focus(&close_focus)
                                    .on_click(move |_, window, cx| on_close(window, cx))
                            }),
                    )
                    .child(if framed {
                        div()
                            .id("dialog-body")
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .flex_shrink(1.)
                            .flex_1()
                            .overflow_hidden()
                            .children(self.body)
                            .into_any_element()
                    } else {
                        // `.dialog__body` is a block that scrolls: its content
                        // keeps its height and the thin scrollbar shows.
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .min_h_0()
                            .flex_shrink(1.)
                            .child(
                                div()
                                    .id("dialog-body")
                                    .track_scroll(&scroll)
                                    .min_h_0()
                                    .flex_shrink(1.)
                                    .overflow_y_scroll()
                                    .pt(sp(4.))
                                    .px(sp(24.))
                                    .pb(sp(20.))
                                    .child(div().flex().flex_col().flex_none().children(self.body)),
                            )
                            .child(Scrollbar::new(bar_id, &scroll))
                            .into_any_element()
                    })
                    .when(!self.footer.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .justify_end()
                                .gap(sp(10.))
                                .pt(sp(8.))
                                .px(sp(24.))
                                .pb(sp(20.))
                                .when(self.ruled && !framed, |d| {
                                    d.pt(sp(16.)).border_t_1().border_color(theme::BORDER)
                                })
                                .when(framed, |d| {
                                    d.items_center()
                                        .py(sp(12.))
                                        .px(sp(20.))
                                        .border_t_1()
                                        .border_color(theme::BORDER)
                                })
                                .children(self.footer),
                        )
                    }),
            );
        deferred(
            anchored()
                .position(point(
                    gpui::px(0.),
                    theme::NAV_HEIGHT.to_pixels(window.rem_size()),
                ))
                .child(scrim),
        )
        .priority(Z::Dialog.priority())
    }
}

/// `.dialog__text`: a paragraph in a dialog's body.
pub fn dialog_text(text: impl Into<SharedString>) -> gpui::Div {
    div().text_color(theme::TEXT_2).child(text.into())
}
