//! Text the pointer can select, as a browser selects page text: press and
//! drag over one or several [`selectable`] texts that share a [`Selection`],
//! then copy with Ctrl+C or the right-click menu. The selection is drawn in
//! 1.0.0's `--ui-selection` colour behind the glyphs.
//!
//! A screen keeps one `Selection` for a region (a conversation, a channel's
//! chat) and gives each text in it a key that sorts in reading order. Keys
//! only need to be unique and ordered within that `Selection`.
//!
//! The region should call [`Selection::press_elsewhere`] from its own
//! left-button mouse-down handler (a click outside the texts clears the
//! selection), and handle Ctrl+C with [`Selection::copy`].
use crate::theme;
use gpui::{
    App, Bounds, ClipboardItem, Hitbox, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, TextLayout, Window, canvas, div,
    fill, point, prelude::*, size,
};
use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc};

/// A point in the shared text: which text and the byte offset in it.
pub type Mark = (u64, usize);

#[derive(Default)]
struct State {
    anchor: Option<Mark>,
    head: Option<Mark>,
    dragging: bool,
    /// Set by a text's mouse-down so the region's own handler, which runs
    /// after it, keeps the new selection.
    pressed_text: bool,
    /// The copy text of every text drawn so far, by key.
    texts: BTreeMap<u64, Copyable>,
}

#[derive(Clone)]
struct Copyable {
    shown: String,
    /// Byte ranges of `shown` that are only decoration (left out of copies).
    hidden: Vec<Range<usize>>,
    /// Byte ranges that copy as other text: a picture's room copies as its
    /// `:name:`. Sorted, apart from `hidden`'s.
    replaced: Vec<(Range<usize>, String)>,
}

impl Copyable {
    fn slice(&self, range: Range<usize>) -> String {
        let mut out = String::new();
        let mut at = range.start;
        let mut cuts: Vec<(&Range<usize>, &str)> = self
            .hidden
            .iter()
            .map(|r| (r, ""))
            .chain(self.replaced.iter().map(|(r, s)| (r, s.as_str())))
            .collect();
        cuts.sort_by_key(|(r, _)| r.start);
        for (hidden, instead) in cuts {
            if hidden.end <= at || hidden.start >= range.end {
                continue;
            }
            if hidden.start > at {
                out.push_str(&self.shown[at..hidden.start]);
            }
            out.push_str(instead);
            at = at.max(hidden.end);
        }
        if at < range.end {
            out.push_str(&self.shown[at..range.end]);
        }
        out
    }
}

/// The selection shared by the texts of one region.
#[derive(Clone, Default)]
pub struct Selection(Rc<RefCell<State>>);

impl Selection {
    pub fn new() -> Self {
        Self::default()
    }

    /// The ordered start and end, when something is selected.
    fn range(&self) -> Option<(Mark, Mark)> {
        let s = self.0.borrow();
        let (a, h) = (s.anchor?, s.head?);
        if a == h {
            return None;
        }
        Some(if a <= h { (a, h) } else { (h, a) })
    }

    pub fn is_empty(&self) -> bool {
        self.range().is_none()
    }

    /// The selected text, texts joined by line breaks.
    pub fn text(&self) -> Option<String> {
        let (start, end) = self.range()?;
        let s = self.0.borrow();
        let mut parts = Vec::new();
        for (key, text) in s.texts.range(start.0..=end.0) {
            let from = if *key == start.0 { start.1 } else { 0 };
            let to = if *key == end.0 {
                end.1
            } else {
                text.shown.len()
            };
            if from < to {
                parts.push(text.slice(from..to.min(text.shown.len())));
            }
        }
        let joined = parts.join("\n");
        (!joined.trim().is_empty()).then_some(joined)
    }

    /// Puts the selected text on the clipboard. False when nothing is selected.
    pub fn copy(&self, cx: &mut App) -> bool {
        match self.text() {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    pub fn clear(&self) {
        let mut s = self.0.borrow_mut();
        s.anchor = None;
        s.head = None;
        s.dragging = false;
    }

    /// For the region's left-button mouse-down: `None` when the press landed
    /// on one of its texts (a new selection starts), otherwise clears the
    /// selection and says whether there was one.
    pub fn press_elsewhere(&self) -> Option<bool> {
        let pressed = std::mem::take(&mut self.0.borrow_mut().pressed_text);
        if pressed {
            return None;
        }
        let had = !self.is_empty();
        self.clear();
        Some(had)
    }

    /// Whether `key` holds part of the selection.
    pub fn touches(&self, key: u64) -> bool {
        self.range()
            .is_some_and(|(start, end)| start.0 <= key && key <= end.0)
    }

    /// Selects all of `key`'s text (tests and keyboard use).
    pub fn select_all_of(&self, key: u64) {
        let mut s = self.0.borrow_mut();
        let len = s.texts.get(&key).map_or(0, |t| t.shown.len());
        s.anchor = Some((key, 0));
        s.head = Some((key, len));
    }
}

/// The byte offset nearest `position` in a laid-out text.
fn offset(layout: &TextLayout, position: Point<Pixels>) -> usize {
    match layout.index_for_position(position) {
        Ok(i) | Err(i) => i.min(layout.len()),
    }
}

/// The rectangles covering `range` of a laid-out text, one per visual row.
fn rows(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    let bounds = layout.bounds();
    let height = layout.line_height();
    let (Some(a), Some(b)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return Vec::new();
    };
    if a.y == b.y {
        return vec![Bounds::new(a, size(b.x - a.x, height))];
    }
    let mut out = vec![Bounds::new(a, size(bounds.right() - a.x, height))];
    let mut y = a.y + height;
    while y < b.y {
        out.push(Bounds::new(
            point(bounds.left(), y),
            size(bounds.size.width, height),
        ));
        y += height;
    }
    out.push(Bounds::new(
        point(bounds.left(), b.y),
        size(b.x - bounds.left(), height),
    ));
    out
}

/// `content` (drawing a `StyledText` whose layout is `layout`, from
/// `StyledText::layout`) as a selectable text with `key` in `selection`.
/// `shown` is the text as laid out and `hidden` the byte ranges of it that
/// copies leave out (padding added around mentions, for example).
pub fn selectable(
    key: u64,
    layout: TextLayout,
    content: impl IntoElement,
    shown: String,
    hidden: Vec<Range<usize>>,
    selection: &Selection,
) -> Selectable {
    selection
        .0
        .borrow_mut()
        .texts
        .insert(
            key,
            Copyable {
                shown,
                hidden,
                replaced: Vec::new(),
            },
        );
    Selectable {
        key,
        layout,
        content: content.into_any_element(),
        selection: selection.clone(),
        tints: Vec::new(),
        pictures: Vec::new(),
    }
}

/// A selectable text; see [`selectable`].
pub struct Selectable {
    key: u64,
    layout: TextLayout,
    content: gpui::AnyElement,
    selection: Selection,
    tints: Vec<(Range<usize>, gpui::Hsla)>,
    pictures: Vec<InlinePicture>,
}

/// A picture in a line of text (1.0.0's `img.emoji`): drawn over the room
/// kept for it at `range`, 1.375em square and 0.3em below the baseline.
/// Copies give `copy` for that range.
pub struct InlinePicture {
    pub range: Range<usize>,
    pub image: Option<std::sync::Arc<gpui::RenderImage>>,
    pub copy: String,
}

/// The room a line keeps for an [`InlinePicture`]: three en spaces,
/// 1.5em, the picture's 1.375em and its 1px margins.
pub const PICTURE_ROOM: &str = "\u{2002}\u{2002}\u{2002}";

impl Selectable {
    /// Backgrounds behind byte ranges of the text, drawn like a CSS inline
    /// element's: the glyphs' height (not the whole line) with 3px rounded
    /// corners, as 1.0.0's `.mention`. GPUI's highlight background fills the
    /// line box square, which is taller.
    pub fn tints(mut self, tints: Vec<(Range<usize>, gpui::Hsla)>) -> Self {
        self.tints = tints;
        self
    }

    /// Pictures drawn in the text, which copies give as their names.
    pub fn pictures(mut self, pictures: Vec<InlinePicture>) -> Self {
        if let Some(text) = self.selection.0.borrow_mut().texts.get_mut(&self.key) {
            text.replaced = pictures
                .iter()
                .map(|p| (p.range.clone(), p.copy.clone()))
                .collect();
        }
        self.pictures = pictures;
        self
    }
}

impl IntoElement for Selectable {
    type Element = gpui::AnyElement;

    fn into_element(self) -> Self::Element {
        let Self {
            key,
            layout,
            content,
            selection,
            tints,
            pictures,
        } = self;
        let layout2 = layout.clone();
        div()
            .relative()
            .cursor(gpui::CursorStyle::IBeam)
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox: Hitbox, window, _| {
                        paint_tints(&layout, &tints, window);
                        paint(key, &layout, &hitbox, &selection, window);
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(content)
            .when(!pictures.is_empty(), |d| {
                d.child(pictures_over(layout2, pictures))
            })
            .into_any_element()
    }
}

/// Draws `pictures` over the text laid out as `layout`, after the text.
pub fn pictures_over(layout: TextLayout, pictures: Vec<InlinePicture>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let line = layout.line_height();
            let font = window.text_style().font_size.to_pixels(window.rem_size());
            let side = font * 1.375;
            // Inter's baseline in the line box, then 0.3em below it.
            let baseline = (line - font * 1.21) / 2. + font * 0.96875;
            let top = baseline + font * 0.3 - side;
            for p in &pictures {
                let (Some(image), Some(at)) = (&p.image, layout.position_for_index(p.range.start))
                else {
                    continue;
                };
                let bounds = Bounds::new(
                    point(at.x + gpui::px(1.), at.y + top),
                    size(side, side),
                );
                // `object-fit: contain`.
                let frame = image.size(0);
                let (w, h) = (frame.width.0.max(1) as f32, frame.height.0.max(1) as f32);
                let scale = (side / gpui::px(w)).min(side / gpui::px(h));
                let fitted = size(gpui::px(w) * scale, gpui::px(h) * scale);
                let inner = Bounds::new(
                    point(
                        bounds.origin.x + (side - fitted.width) / 2.,
                        bounds.origin.y + (side - fitted.height) / 2.,
                    ),
                    fitted,
                );
                let _ = window.paint_image(
                    bounds,
                    inner,
                    gpui::Corners::default(),
                    image.clone(),
                    0,
                    false,
                );
            }
        },
    )
    .absolute()
    .size_full()
}

/// The tints, each row its glyph height (1.21em, Inter's ascent plus
/// descent) centred in the line.
fn paint_tints(layout: &TextLayout, tints: &[(Range<usize>, gpui::Hsla)], window: &mut Window) {
    if tints.is_empty() {
        return;
    }
    let line = layout.line_height();
    let font = window.text_style().font_size.to_pixels(window.rem_size());
    let height = (font * 1.21).round();
    let inset = ((line - height) / 2.).round();
    let radius = theme::scaled(3., window);
    for (range, colour) in tints {
        for row in rows(layout, range.clone()) {
            let bounds = Bounds::new(
                point(row.origin.x, row.origin.y + inset),
                size(row.size.width, height),
            );
            window.paint_quad(fill(bounds, *colour).corner_radii(radius));
        }
    }
}

fn paint(
    key: u64,
    layout: &TextLayout,
    hitbox: &Hitbox,
    selection: &Selection,
    window: &mut Window,
) {
    if let Some((start, end)) = selection.range()
        && start.0 <= key
        && key <= end.0
    {
        let from = if start.0 == key { start.1 } else { 0 };
        let to = if end.0 == key { end.1 } else { layout.len() };
        if from < to {
            for row in rows(layout, from..to) {
                window.paint_quad(fill(row, theme::SELECTION));
            }
        }
    }
    let (state, text, hit) = (selection.clone(), layout.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &MouseDownEvent, phase, window, _| {
        if phase != gpui::DispatchPhase::Bubble || !hit.is_hovered(window) {
            return;
        }
        let mut s = state.0.borrow_mut();
        if e.button == MouseButton::Left {
            let at = (key, offset(&text, e.position));
            s.anchor = Some(at);
            s.head = Some(at);
            s.dragging = true;
            s.pressed_text = true;
            window.refresh();
        }
    });
    let (state, text, hit) = (selection.clone(), layout.clone(), hitbox.clone());
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
        if phase != gpui::DispatchPhase::Bubble || !hit.is_hovered(window) {
            return;
        }
        let mut s = state.0.borrow_mut();
        if s.dragging && e.pressed_button == Some(MouseButton::Left) {
            let at = (key, offset(&text, e.position));
            if s.head != Some(at) {
                s.head = Some(at);
                window.refresh();
            }
        }
    });
    let state = selection.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
        if phase == gpui::DispatchPhase::Bubble {
            state.0.borrow_mut().dragging = false;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_leave_out_decoration_and_join_texts() {
        let selection = Selection::new();
        {
            let mut s = selection.0.borrow_mut();
            s.texts.insert(
                1,
                Copyable {
                    shown: "hi \u{2009}@mira\u{2009} there".into(),
                    hidden: vec![3..6, 11..14],
                    replaced: Vec::new(),
                },
            );
            s.texts.insert(
                2,
                Copyable {
                    shown: "second".into(),
                    hidden: vec![],
                    replaced: Vec::new(),
                },
            );
            s.anchor = Some((2, 3));
            s.head = Some((1, 0));
        }
        assert_eq!(selection.text().as_deref(), Some("hi @mira there\nsec"));
        assert!(selection.touches(1) && selection.touches(2) && !selection.touches(3));
        selection.select_all_of(2);
        assert_eq!(selection.text().as_deref(), Some("second"));
        assert_eq!(selection.press_elsewhere(), Some(true));
        assert!(selection.is_empty());
    }

    #[test]
    fn a_picture_in_text_copies_as_its_name() {
        let selection = Selection::new();
        let room = PICTURE_ROOM.len();
        {
            let mut s = selection.0.borrow_mut();
            s.texts.insert(
                1,
                Copyable {
                    shown: format!("gg {PICTURE_ROOM} all"),
                    hidden: vec![],
                    replaced: vec![(3..3 + room, ":party:".into())],
                },
            );
        }
        selection.select_all_of(1);
        assert_eq!(selection.text().as_deref(), Some("gg :party: all"));
        // Part of its room still copies the whole name.
        selection.0.borrow_mut().anchor = Some((1, 6));
        assert_eq!(selection.text().as_deref(), Some(":party: all"));
    }
}
