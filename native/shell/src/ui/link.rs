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
    size: Option<gpui::Rems>,
    colour: Option<gpui::Rgba>,
    underline: Option<gpui::Rgba>,
    on_click: Option<Click>,
}

impl Link {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            quiet: false,
            size: None,
            colour: None,
            underline: None,
            on_click: None,
        }
    }

    pub fn quiet(mut self) -> Self {
        self.quiet = true;
        self
    }

    /// A size of its own, as `.vlogpanel__filtered .link` (12px).
    pub fn text_size(mut self, size: gpui::Rems) -> Self {
        self.size = Some(size);
        self
    }

    /// A colour of its own at rest, as `.vlogpanel__filtered .link` (the
    /// accent's text colour).
    pub fn colour(mut self, colour: gpui::Rgba) -> Self {
        self.colour = Some(colour);
        self
    }

    /// The underline's colour at rest when not `--ui-control-hover`, as
    /// `.setup__terms-link` (its text colour).
    pub fn underline(mut self, colour: gpui::Rgba) -> Self {
        self.underline = Some(colour);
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
        let size = self.size.unwrap_or(size);
        let colour = self.colour.unwrap_or(colour);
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
            .text_decoration_color(self.underline.unwrap_or(theme::CONTROL_HOVER))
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
