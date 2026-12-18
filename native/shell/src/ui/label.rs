//! Letter-spaced text, which GPUI's text styles cannot express: overlines
//! (`.overline`), display titles (`.display-title`), the wordmark and the
//! Beta tag. The line is shaped once, so kerning is kept, and each glyph is
//! moved right by the tracking times the characters before it, with the same
//! space after the last character as a browser leaves.
use crate::theme;
use gpui::{
    App, Bounds, Element, ElementId, Font, FontWeight, GlobalElementId, Hsla, LayoutId, Pixels,
    Rems, ShapedLine, SharedString, Style, TextRun, Window, point,
};

pub struct Spaced {
    text: SharedString,
    font: Font,
    size: Rems,
    line_height: Rems,
    colour: Hsla,
    /// Extra space after each character, in em.
    tracking: f32,
    /// Match the website's Windows wordmark rasterization on opaque windows.
    brand_subpixel: bool,
}

impl Spaced {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            font: theme::ui_font(FontWeight::NORMAL),
            size: theme::TEXT_BODY,
            line_height: Rems(theme::TEXT_BODY.0 * theme::LINE_HEIGHT),
            colour: theme::colour(theme::TEXT),
            tracking: 0.,
            brand_subpixel: false,
        }
    }

    /// Upper-cases the text, as `text-transform: uppercase` does.
    pub fn uppercase(mut self) -> Self {
        self.text = self.text.to_uppercase().into();
        self
    }

    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn weight(mut self, weight: FontWeight) -> Self {
        self.font.weight = weight;
        self
    }

    /// Font size; the line height keeps its ratio to it.
    pub fn size(mut self, size: Rems) -> Self {
        self.line_height = Rems(self.line_height.0 / self.size.0 * size.0);
        self.size = size;
        self
    }

    pub fn line_height(mut self, height: Rems) -> Self {
        self.line_height = height;
        self
    }

    pub fn color(mut self, colour: impl Into<Hsla>) -> Self {
        self.colour = colour.into();
        self
    }

    pub fn tracking(mut self, em: f32) -> Self {
        self.tracking = em;
        self
    }

    pub fn brand_subpixel(mut self) -> Self {
        self.brand_subpixel = true;
        self
    }

    fn spacing(&self, rem: Pixels) -> Pixels {
        self.size.to_pixels(rem) * self.tracking
    }

    /// Each glyph's x offset, and the width of the whole line.
    fn layout(&self, line: &ShapedLine, rem: Pixels) -> (Vec<Pixels>, Pixels) {
        let glyphs: Vec<_> = line.runs.iter().flat_map(|run| run.glyphs.iter()).collect();
        let whole = theme::whole_pixel_advances(&self.font);
        let spacing = self.spacing(rem);
        let mut offsets = Vec::with_capacity(glyphs.len());
        let mut pen = gpui::px(0.);
        for (i, glyph) in glyphs.iter().enumerate() {
            let before = self.text[..glyph.index.min(self.text.len())]
                .chars()
                .count() as f32;
            offsets.push(if whole {
                pen + spacing * before
            } else {
                glyph.position.x + spacing * before
            });
            let next = glyphs.get(i + 1).map_or(line.width, |g| g.position.x);
            pen += (next - glyph.position.x).round();
        }
        let count = self.text.chars().count() as f32;
        let width = if whole { pen } else { line.width };
        (offsets, width + spacing * count)
    }
}

/// `.overline`: 11px, 600, upper case, 0.1em tracking, `--ui-text-3`.
pub fn overline(text: impl Into<SharedString>) -> Spaced {
    Spaced::new(text)
        .uppercase()
        .weight(FontWeight::SEMIBOLD)
        .size(theme::TEXT_OVERLINE)
        .line_height(Rems(theme::TEXT_OVERLINE.0 * theme::OVERLINE_LINE_HEIGHT))
        .tracking(theme::OVERLINE_TRACKING)
        .color(theme::TEXT_3)
}

/// `.display-title`: Saira Condensed 700, 20px, upper case, 0.02em tracking.
pub fn display_title(text: impl Into<SharedString>) -> Spaced {
    Spaced::new(text)
        .uppercase()
        .font(theme::display_font())
        .size(theme::TEXT_TITLE)
        .line_height(Rems(theme::TEXT_TITLE.0 * theme::DISPLAY_LINE_HEIGHT))
        .tracking(theme::DISPLAY_TRACKING)
}

impl Element for Spaced {
    type RequestLayoutState = ShapedLine;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ShapedLine) {
        let run = TextRun {
            len: self.text.len(),
            font: self.font.clone(),
            color: self.colour,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(
            self.text.clone(),
            self.size.to_pixels(window.rem_size()),
            &[run],
            None,
        );
        let mut style = Style::default();
        style.size.width = self.layout(&line, window.rem_size()).1.into();
        style.size.height = self.line_height.into();
        style.flex_shrink = 0.;
        (window.request_layout(style, [], cx), line)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut ShapedLine,
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        line: &mut ShapedLine,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let rem = window.rem_size();
        let size = self.size.to_pixels(rem);
        let padding = (self.line_height.to_pixels(rem) - line.ascent - line.descent) / 2.;
        let baseline = bounds.origin.y + padding + line.ascent;
        let previous_mode = cx.text_rendering_mode();
        if cfg!(windows) && self.brand_subpixel {
            cx.set_text_rendering_mode(gpui::TextRenderingMode::Subpixel);
        }
        let mut offsets = self.layout(line, rem).0.into_iter();
        for run in &line.runs {
            for glyph in run.glyphs.iter() {
                let x = offsets.next().unwrap_or_default();
                let origin = point(bounds.origin.x + x, baseline + glyph.position.y);
                let _ = if glyph.is_emoji {
                    window.paint_emoji(origin, run.font_id, glyph.id, size)
                } else {
                    window.paint_glyph(origin, run.font_id, glyph.id, size, self.colour)
                };
            }
        }
        if cfg!(windows) && self.brand_subpixel {
            cx.set_text_rendering_mode(previous_mode);
        }
    }
}
