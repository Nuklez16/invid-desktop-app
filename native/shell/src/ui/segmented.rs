//! `.vsegmented` (voice CSS): a row of choices, one pressed, in a sunken box.
use crate::theme;
use crate::theme::sp;
use crate::ui::focus;
use gpui::{
    App, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div, prelude::*,
};
use std::rc::Rc;

type Change = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Segmented {
    id: ElementId,
    options: Vec<SharedString>,
    selected: usize,
    height: gpui::Rems,
    text_size: gpui::Rems,
    label: Option<SharedString>,
    on_change: Option<Change>,
}

impl Segmented {
    pub fn new(
        id: impl Into<ElementId>,
        options: impl IntoIterator<Item = impl Into<SharedString>>,
        selected: usize,
    ) -> Self {
        Self {
            id: id.into(),
            options: options.into_iter().map(Into::into).collect(),
            selected,
            height: sp(28.),
            text_size: theme::TEXT_CONTROL,
            label: None,
            on_change: None,
        }
    }

    /// What the choice is about, for a screen reader.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The share popover's smaller version: 24px buttons, 12px text.
    pub fn compact(mut self) -> Self {
        self.height = sp(24.);
        self.text_size = theme::TEXT_META;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id.clone();
        let buttons: Vec<_> = self
            .options
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                let key = SharedString::from(format!("{id:?}-{index}"));
                let handle = focus::handle(key.clone(), window, cx);
                let ring = focus::visible(&handle, window);
                let pressed = index == self.selected;
                let change = self.on_change.clone();
                div()
                    .id(key)
                    .track_focus(&handle)
                    .role(gpui::Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_toggled(if pressed {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .relative()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .h(self.height)
                    .rounded(theme::RADIUS_CONTROL)
                    .text_size(self.text_size)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if pressed { theme::TEXT } else { theme::TEXT_2 })
                    .when(pressed, |d| d.bg(theme::RAISED))
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme::TEXT))
                    .child(label)
                    .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
                    .when_some(change, |d, change| {
                        d.on_click(move |_, w, cx| change(index, w, cx))
                    })
            })
            .collect();
        div()
            .id(self.id)
            .role(gpui::Role::RadioGroup)
            .when_some(self.label, |d, label| d.aria_label(label))
            .flex()
            .gap(sp(2.))
            .p(sp(3.))
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .children(buttons)
    }
}
