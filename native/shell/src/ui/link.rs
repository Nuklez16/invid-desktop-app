//! `.link` from base.css: an underlined text button, 13px semibold, turning
//! the accent's text colour on hover; `.link--quiet` is 12px, regular, grey.
use crate::theme;
use crate::theme::sp;
use crate::ui::focus;
use gpui::{
    App, ClickEvent, ElementId, FontWeight, IntoElement, RenderOnce, SharedString, Window, div,
    prelude::*,
};
use std::rc::Rc;

type Click = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Link {
    id: ElementId,
    label: SharedString,
    quiet: bool,
    on_click: Option<Click>,
}

impl Link {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            quiet: false,
            on_click: None,
        }
    }

    pub fn quiet(mut self) -> Self {
        self.quiet = true;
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

impl RenderOnce for Link {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = focus::handle(self.id.clone(), window, cx);
        let ring = focus::visible(&handle, window);
        let (size, weight, colour) = if self.quiet {
            (theme::TEXT_META, FontWeight::NORMAL, theme::TEXT_3)
        } else {
            (theme::TEXT_CONTROL, FontWeight::SEMIBOLD, theme::TEXT)
        };
        let click = self.on_click;
        div()
            .id(self.id)
            .track_focus(&handle)
            .role(gpui::Role::Link)
            .aria_label(self.label.clone())
            .relative()
            .flex_none()
            .cursor_pointer()
            .text_size(size)
            .font_weight(weight)
            .text_color(colour)
            .line_height(gpui::relative(1.5))
            .text_decoration_1()
            .text_decoration_color(theme::CONTROL_HOVER)
            .hover(|s| {
                s.text_color(theme::ACCENT_TEXT)
                    .text_decoration_color(theme::ACCENT_TEXT)
            })
            .child(self.label)
            .when(ring, |d| {
                d.child(focus::outline(theme::RADIUS_CONTROL, sp(2.)))
            })
            .when_some(click, |d, click| {
                d.on_click(move |event, window, cx| click(event, window, cx))
            })
    }
}
