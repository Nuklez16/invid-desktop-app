//! A dropdown (`select.input` in base.css): the closed box looks like a text
//! field with a chevron; it opens a list in which the chosen option wears
//! the accent. Enter, Space or the arrows open it; the arrows move through it.
use crate::theme;
use crate::theme::sp;
use crate::ui::{
    focus,
    icon::Icon,
    popover::{MenuRow, Popover, menu_list, popover_surface},
};
use gpui::{
    App, ElementId, IntoElement, KeyDownEvent, RenderOnce, SharedString, Window, div, prelude::*,
    relative,
};
use std::rc::Rc;

type Change = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    options: Vec<SharedString>,
    selected: Option<usize>,
    unset: SharedString,
    label: SharedString,
    disabled: bool,
    large: bool,
    on_change: Option<Change>,
}

impl Select {
    pub fn new(
        id: impl Into<ElementId>,
        options: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            options: options.into_iter().map(Into::into).collect(),
            selected: Some(selected),
            unset: SharedString::default(),
            label: SharedString::default(),
            disabled: false,
            large: false,
            on_change: None,
        }
    }

    /// Nothing is selected, and `words` are in its place.
    pub fn unset(mut self, words: impl Into<SharedString>) -> Self {
        self.selected = None;
        self.unset = words.into();
        self
    }

    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }

    /// `.input--lg`: 44px, 14px text.
    pub fn large(mut self) -> Self {
        self.large = true;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

#[derive(Default)]
struct State {
    open: bool,
    active: usize,
}

impl RenderOnce for Select {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = focus::handle(self.id.clone(), window, cx);
        let focused = handle.is_focused(window);
        let state = window.use_keyed_state(
            SharedString::from(format!("{:?}-list", self.id)),
            cx,
            |_, _| State::default(),
        );
        let open = state.read(cx).open && !self.disabled;
        let active = state.read(cx).active;
        let count = self.options.len();
        let unset = self.selected.is_none();
        let current = match self.selected {
            Some(at) => self.options.get(at).cloned().unwrap_or_default(),
            None => self.unset.clone(),
        };
        let chosen = self.selected;
        let selected = chosen.unwrap_or(0);
        let change = self.on_change.clone();
        let (toggle, keys, dismiss) = (state.clone(), state.clone(), state.clone());
        let key_change = change.clone();
        let disabled = self.disabled;
        let field = div()
            .id(self.id.clone())
            .track_focus(&handle)
            .role(gpui::Role::ComboBox)
            .aria_label(self.label.clone())
            .aria_expanded(open)
            .aria_value(current.clone())
            .relative()
            .flex()
            .items_center()
            .w_full()
            .min_h(if self.large {
                theme::CONTROL_LG
            } else {
                theme::CONTROL
            })
            .py(sp(if self.large { 8. } else { 4. }))
            .pl(sp(12.))
            .pr(sp(34.))
            .border_1()
            .border_color(if focused || open {
                theme::ACCENT
            } else {
                theme::CONTROL_BORDER
            })
            .when(focused || open, |d| d.shadow(theme::focus_ring()))
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .text_size(if self.large {
                theme::TEXT_BODY
            } else {
                theme::TEXT_CONTROL
            })
            .line_height(relative(1.4))
            .text_color(theme::TEXT)
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(unset, |d| d.text_color(theme::TEXT_3))
                    .child(current),
            )
            .child(
                div()
                    .absolute()
                    .right(sp(12.))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .child(
                        Icon::new("select_chevron")
                            .size(sp(12.))
                            .color(theme::TEXT_3),
                    ),
            )
            .when(!disabled, |d| {
                d.on_click(move |_, _, cx| {
                    toggle.update(cx, |s, _| {
                        s.open = !s.open;
                        s.active = selected;
                    })
                })
                .on_key_down(move |event: &KeyDownEvent, window, cx| {
                    let s = keys.read(cx);
                    let (is_open, at) = (s.open, s.active);
                    let key = event.keystroke.key.as_str();
                    let next = match key {
                        "down" => Some((at + 1).min(count.saturating_sub(1))),
                        "up" => Some(at.saturating_sub(1)),
                        "home" => Some(0),
                        "end" => Some(count.saturating_sub(1)),
                        _ => None,
                    };
                    match (key, is_open) {
                        ("enter" | "space", false) | ("down" | "up", false) => {
                            keys.update(cx, |s, _| {
                                s.open = true;
                                s.active = selected;
                            });
                        }
                        ("enter" | "space", true) => {
                            keys.update(cx, |s, _| s.open = false);
                            if let Some(change) = &key_change {
                                change(at, window, cx);
                            }
                        }
                        ("escape" | "tab", true) => keys.update(cx, |s, _| s.open = false),
                        (_, true) if next.is_some() => {
                            keys.update(cx, |s, _| s.active = next.unwrap())
                        }
                        _ => return,
                    }
                    if key != "tab" {
                        cx.stop_propagation();
                    }
                })
            })
            .when(focus::visible(&handle, window), |d| {
                d.child(focus::ring(theme::RADIUS_CONTROL))
            });
        let rows: Vec<_> = self
            .options
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                let change = change.clone();
                let close = state.clone();
                MenuRow::new(
                    SharedString::from(format!("{:?}-option-{index}", self.id)),
                    label,
                )
                .small()
                .checked(Some(index) == chosen)
                .active(index == active)
                .on_click(move |_, window, cx| {
                    close.update(cx, |s, _| s.open = false);
                    if let Some(change) = &change {
                        change(index, window, cx);
                    }
                })
            })
            .collect();
        div().w_full().child(
            Popover::new(
                SharedString::from(format!("{:?}-popover", self.id)),
                open,
                field,
                move |_, cx| dismiss.update(cx, |s, _| s.open = false),
            )
            .gap(sp(4.))
            .block()
            .content(
                popover_surface()
                    .min_w(sp(160.))
                    .child(menu_list().children(rows)),
            ),
        )
    }
}
