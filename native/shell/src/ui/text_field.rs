//! A text field: `.input` (and `.input--lg`) from base.css, or a bare text
//! area inside an owner's own box such as the message composer.
//!
//! Editing, masking and zeroizing follow `prompt::Buffer`. The field draws
//! its own caret and selection, takes mouse and keyboard selection, word
//! movement, the clipboard, undo and redo, and gives an input method the
//! real bounds of the text it is composing.
//!
//! Owners create it with `cx.new(|cx| TextField::new(cx).placeholder(..))`,
//! read `value()`, subscribe to [`FieldEvent`], and may intercept Enter, the
//! arrows and Escape with [`TextField::on_key`] before the field acts on them.
use crate::prompt::{Buffer, Rules, Token};
use crate::theme;
use crate::theme::sp;
use crate::ui::{context_menu, icon::Icon};
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, FontStyle, FontWeight,
    GlobalElementId, Hsla, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollHandle, SharedString, StrikethroughStyle, Style, Task,
    TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, prelude::*,
    relative, size,
};
use std::{ops::Range, rc::Rc, time::Duration};

actions!(
    text_field,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        DocumentStart,
        DocumentEnd,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Enter,
        ShiftEnter,
        Escape,
    ]
);

pub(crate) const CONTEXT: &str = "TextField";

pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, context),
        KeyBinding::new("shift-backspace", Backspace, context),
        KeyBinding::new("delete", Delete, context),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, context),
        KeyBinding::new("ctrl-delete", DeleteWordRight, context),
        KeyBinding::new("left", Left, context),
        KeyBinding::new("right", Right, context),
        KeyBinding::new("up", Up, context),
        KeyBinding::new("down", Down, context),
        KeyBinding::new("ctrl-left", WordLeft, context),
        KeyBinding::new("ctrl-right", WordRight, context),
        KeyBinding::new("shift-left", SelectLeft, context),
        KeyBinding::new("shift-right", SelectRight, context),
        KeyBinding::new("shift-up", SelectUp, context),
        KeyBinding::new("shift-down", SelectDown, context),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, context),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, context),
        KeyBinding::new("ctrl-a", SelectAll, context),
        KeyBinding::new("home", Home, context),
        KeyBinding::new("end", End, context),
        KeyBinding::new("shift-home", SelectHome, context),
        KeyBinding::new("shift-end", SelectEnd, context),
        KeyBinding::new("ctrl-home", DocumentStart, context),
        KeyBinding::new("ctrl-end", DocumentEnd, context),
        KeyBinding::new("ctrl-c", Copy, context),
        KeyBinding::new("ctrl-insert", Copy, context),
        KeyBinding::new("ctrl-x", Cut, context),
        KeyBinding::new("shift-delete", Cut, context),
        KeyBinding::new("ctrl-v", Paste, context),
        KeyBinding::new("shift-insert", Paste, context),
        KeyBinding::new("ctrl-z", Undo, context),
        KeyBinding::new("ctrl-shift-z", Redo, context),
        KeyBinding::new("ctrl-y", Redo, context),
        KeyBinding::new("enter", Enter, context),
        KeyBinding::new("shift-enter", ShiftEnter, context),
        KeyBinding::new("escape", Escape, context),
    ]);
}

/// A key the owner may handle before the field does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKey {
    Enter,
    ShiftEnter,
    Up,
    Down,
    Escape,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    /// The value changed (typing, paste, undo, an input method's commit).
    Changed,
    /// Enter on a field that submits (every single-line field, and a
    /// multi-line one unless Shift is held).
    Submit,
    Focused,
    Blurred,
    /// The caret or the selection moved and the value stayed the same.
    Moved,
}

/// Which box the field draws around its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldChrome {
    /// `.input`: 36px, 13px text.
    Default,
    /// `.input--lg`: 44px, 14px text, for log-in and recipient fields.
    Large,
    /// No box: the owner draws one, as the composer and the chat search do.
    Bare,
}

type KeyHook = Box<dyn Fn(FieldKey, &mut Window, &mut Context<TextField>) -> bool>;
/// Takes a paste before the field does (pictures pasted into the composer).
type PasteHook = Box<dyn Fn(&ClipboardItem, &mut Window, &mut Context<TextField>) -> bool>;
/// Extra right-click items for a byte offset into the value, such as spelling
/// suggestions for the word under the pointer.
type MenuHook =
    Box<dyn Fn(&TextField, usize, &mut Window, &mut Context<TextField>) -> Vec<context_menu::Item>>;

/// Whether Enter adds a line, given the text before the caret.
type NewlineRule = Box<dyn Fn(&str) -> bool>;

/// How a stretch of a field's text is drawn, where it differs from the rest.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldStyle {
    pub font: Option<Font>,
    pub weight: Option<FontWeight>,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub colour: Option<gpui::Rgba>,
    /// Behind the text, the height of its lines.
    pub background: Option<gpui::Rgba>,
}

impl FieldStyle {
    fn run(&self, plain: &TextRun) -> TextRun {
        let mut font = self.font.clone().unwrap_or_else(|| plain.font.clone());
        if let Some(weight) = self.weight {
            font.weight = weight;
        }
        if self.italic {
            font.style = FontStyle::Italic;
        }
        let color = self.colour.map_or(plain.color, theme::colour);
        TextRun {
            len: 0,
            font,
            color,
            background_color: self.background.map(theme::colour),
            underline: self.underline.then_some(UnderlineStyle {
                color: Some(color),
                thickness: gpui::px(1.),
                wavy: false,
            }),
            strikethrough: self.strikethrough.then_some(StrikethroughStyle {
                color: Some(color),
                thickness: gpui::px(1.),
            }),
        }
    }
}

pub struct TextField {
    focus: FocusHandle,
    buffer: Buffer,
    placeholder: SharedString,
    chrome: FieldChrome,
    leading_icon: Option<&'static str>,
    /// The leading icon's left edge and size, and where the text starts.
    leading_room: (f32, f32, f32),
    /// Room kept on the right for a button the owner lays over the field.
    trailing_space: bool,
    /// Top and bottom padding of a bare field, inside it (clicks there
    /// reach the field, as in a padded textarea).
    bare_padding: gpui::Rems,
    disabled: bool,
    /// Selectable and copyable, never changed by typing.
    read_only: bool,
    /// Drawn with the accent's line, as `aria-invalid` fields are.
    invalid: bool,
    text_colour: gpui::Rgba,
    /// Multi-line fields grow with their text up to this many pixels.
    max_height: Option<gpui::Rems>,
    text_size: Option<gpui::Rems>,
    underlines: Vec<Range<usize>>,
    styles: Vec<(Range<usize>, FieldStyle)>,
    /// The value `styles` is for (`Buffer::revision`).
    styled: Rc<()>,
    /// The last thing that happened here was a change to the text, not the
    /// caret moving or a whole value being set.
    typing: bool,
    label: SharedString,
    on_key: Option<KeyHook>,
    on_menu: Option<MenuHook>,
    on_paste: Option<PasteHook>,
    newline: Option<NewlineRule>,
    background: gpui::Rgba,
    layout: Option<Layout>,
    selecting: bool,
    caret_visible: bool,
    blink: Option<Task<()>>,
    scroll: ScrollHandle,
    scroll_x: Pixels,
    was_focused: bool,
}

/// What the last paint drew, for hit testing and the input method.
struct Layout {
    lines: Vec<WrappedLine>,
    /// Byte offset of each hard line in the drawn text.
    starts: Vec<usize>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    scroll_x: Pixels,
    shown: String,
}

impl Layout {
    fn row_top(&self, line: usize) -> Pixels {
        self.lines[..line]
            .iter()
            .map(|l| gpui::px(l.wrap_boundaries().len() as f32 + 1.) * self.line_height.as_f32())
            .fold(gpui::px(0.), |a, b| a + b)
    }

    /// Position, relative to the text's origin, of a byte index into the drawn text.
    fn position(&self, index: usize) -> Point<Pixels> {
        let line = self.starts.partition_point(|start| *start <= index).max(1) - 1;
        let local = index - self.starts[line];
        let point = self.lines[line]
            .position_for_index(local, self.line_height)
            .unwrap_or_default();
        gpui::point(point.x - self.scroll_x, point.y + self.row_top(line))
    }

    /// The byte index into the drawn text nearest a window position.
    fn index(&self, position: Point<Pixels>) -> usize {
        let local = position - self.bounds.origin;
        let mut top = gpui::px(0.);
        for (line, wrapped) in self.lines.iter().enumerate() {
            let height =
                gpui::px(wrapped.wrap_boundaries().len() as f32 + 1.) * self.line_height.as_f32();
            if local.y < top + height || line + 1 == self.lines.len() {
                let within =
                    gpui::point(local.x + self.scroll_x, (local.y - top).max(gpui::px(0.)));
                let index = match wrapped.closest_index_for_position(within, self.line_height) {
                    Ok(i) | Err(i) => i,
                };
                return self.starts[line] + index.min(wrapped.len());
            }
            top += height;
        }
        0
    }

    fn height(&self) -> Pixels {
        self.row_top(self.lines.len())
    }
}

impl EventEmitter<FieldEvent> for TextField {}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl TextField {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            buffer: Buffer::new(Rules::default()),
            placeholder: SharedString::default(),
            chrome: FieldChrome::Default,
            leading_icon: None,
            leading_room: (12., 20., 40.),
            trailing_space: false,
            bare_padding: sp(0.),
            disabled: false,
            read_only: false,
            invalid: false,
            text_colour: theme::TEXT,
            max_height: None,
            text_size: None,
            underlines: Vec::new(),
            styles: Vec::new(),
            styled: Rc::new(()),
            typing: false,
            label: SharedString::default(),
            on_key: None,
            on_menu: None,
            on_paste: None,
            newline: None,
            background: theme::SUNKEN,
            layout: None,
            selecting: false,
            caret_visible: true,
            blink: None,
            scroll: ScrollHandle::new(),
            scroll_x: gpui::px(0.),
            was_focused: false,
        }
    }

    pub fn placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.placeholder = text.into();
        self
    }

    /// The accessible name, when no visible label names the field.
    pub fn label(mut self, text: impl Into<SharedString>) -> Self {
        self.label = text.into();
        self
    }

    /// Selectable but not editable (`readonly`). Its focus shows only when
    /// the keyboard put it there, as `:focus-visible`.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// The value's colour, when not `--ui-text`.
    pub fn text_colour(mut self, colour: gpui::Rgba) -> Self {
        self.text_colour = colour;
        self
    }

    /// Shown as dots; never copied, undone or given to the compositor.
    pub fn secret(mut self) -> Self {
        self.buffer.rules.secret = true;
        self
    }

    /// Accepts line breaks and grows with its text up to `max_height`.
    pub fn multiline(mut self, max_height: gpui::Rems) -> Self {
        self.buffer.rules.multiline = true;
        self.max_height = Some(max_height);
        self
    }

    /// The height a multi-line field grows to, for the room there is now.
    pub fn set_max_height(&mut self, max_height: gpui::Rems, cx: &mut Context<Self>) {
        if self.max_height != Some(max_height) {
            self.max_height = Some(max_height);
            cx.notify();
        }
    }

    /// Top and bottom padding for a `FieldChrome::Bare` field, part of the
    /// field so that pointer presses there place the caret or open its menu.
    pub fn bare_padding(mut self, padding: gpui::Rems) -> Self {
        self.bare_padding = padding;
        self
    }

    pub fn chrome(mut self, chrome: FieldChrome) -> Self {
        self.chrome = chrome;
        self
    }

    pub fn text_size(mut self, size: gpui::Rems) -> Self {
        self.text_size = Some(size);
        self
    }

    /// An icon inside the left edge, as in `.search`.
    pub fn leading_icon(mut self, name: &'static str) -> Self {
        self.leading_icon = Some(name);
        self
    }

    /// Places the leading icon `left` px in at `size` px, the text `text`
    /// px in (the defaults are 12, 20 and 40).
    pub fn leading_room(mut self, left: f32, size: f32, text: f32) -> Self {
        self.leading_room = (left, size, text);
        self
    }

    /// Keeps 40px free on the right for a button laid over the field
    /// (`.field__control .input`), such as Show password.
    pub fn trailing_space(mut self) -> Self {
        self.trailing_space = true;
        self
    }

    /// Handles Enter, Up, Down or Escape before the field does. Returning
    /// true stops the field acting on the key.
    pub fn on_key(
        mut self,
        hook: impl Fn(FieldKey, &mut Window, &mut Context<TextField>) -> bool + 'static,
    ) -> Self {
        self.on_key = Some(Box::new(hook));
        self
    }

    /// Adds items above Cut, Copy and Paste in the right-click menu.
    pub fn on_context_menu(
        mut self,
        hook: impl Fn(
            &TextField,
            usize,
            &mut Window,
            &mut Context<TextField>,
        ) -> Vec<context_menu::Item>
        + 'static,
    ) -> Self {
        self.on_menu = Some(Box::new(hook));
        self
    }

    /// Looks at a paste first; returning true keeps it out of the field.
    pub fn on_paste(
        mut self,
        hook: impl Fn(&ClipboardItem, &mut Window, &mut Context<TextField>) -> bool + 'static,
    ) -> Self {
        self.on_paste = Some(Box::new(hook));
        self
    }

    /// `on_key` for a field already made.
    pub fn set_key_hook(
        &mut self,
        hook: impl Fn(FieldKey, &mut Window, &mut Context<TextField>) -> bool + 'static,
    ) {
        self.on_key = Some(Box::new(hook));
    }

    /// `on_paste` for a field already made.
    pub fn set_paste_hook(
        &mut self,
        hook: impl Fn(&ClipboardItem, &mut Window, &mut Context<TextField>) -> bool + 'static,
    ) {
        self.on_paste = Some(Box::new(hook));
    }

    /// Enter adds a line in a multi-line field, rather than submitting,
    /// where `rule` holds for the text before the caret. [`Self::on_key`]
    /// comes first.
    pub fn set_newline_rule(&mut self, rule: impl Fn(&str) -> bool + 'static) {
        self.newline = Some(Box::new(rule));
    }

    /// `on_context_menu` for a field already made.
    pub fn set_menu_hook(
        &mut self,
        hook: impl Fn(
            &TextField,
            usize,
            &mut Window,
            &mut Context<TextField>,
        ) -> Vec<context_menu::Item>
        + 'static,
    ) {
        self.on_menu = Some(Box::new(hook));
    }

    /// The ranges given to `set_underlines`.
    pub fn underlines(&self) -> &[Range<usize>] {
        &self.underlines
    }

    /// The box's fill, when it sits on a surface other than the page (the
    /// sidebar's search is on the canvas colour).
    pub fn background(mut self, colour: gpui::Rgba) -> Self {
        self.background = colour;
        self
    }

    pub fn value(&self) -> &str {
        self.buffer.value.as_str()
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Edits the buffer directly (mention completion, spelling replacement).
    pub fn update_buffer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Buffer),
    ) {
        let before = self.buffer.revision.clone();
        edit(&mut self.buffer);
        self.changed(&before, window, cx);
    }

    pub fn set_value(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.set(text);
        self.buffer.move_to(self.buffer.len(), false);
        self.typing = false;
        cx.emit(FieldEvent::Changed);
        cx.notify();
    }

    /// Shows the start of a value too long for the field, rather than its end.
    pub fn show_start(&mut self, cx: &mut Context<Self>) {
        self.buffer.move_to(0, false);
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.set_value("", cx);
    }

    /// Shows a secret field's text or hides it again (Show password).
    pub fn set_revealed(&mut self, revealed: bool, cx: &mut Context<Self>) {
        self.buffer.set_secret(!revealed);
        cx.notify();
    }

    /// Marks the value as refused (`aria-invalid`): an accent border.
    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        self.invalid = invalid;
        cx.notify();
    }

    pub fn set_disabled(&mut self, disabled: bool, cx: &mut Context<Self>) {
        self.disabled = disabled;
        cx.notify();
    }

    #[cfg(test)]
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    pub fn set_placeholder(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = text.into();
        cx.notify();
    }

    /// Byte ranges of the value drawn with a wavy red underline (spelling).
    pub fn set_underlines(&mut self, ranges: Vec<Range<usize>>, cx: &mut Context<Self>) {
        if self.underlines != ranges {
            self.underlines = ranges;
            cx.notify();
        }
    }

    /// Draws byte ranges of the value, in order, in styles of their own.
    /// Only the drawing changes: the value, the caret and the selection stay
    /// as they are. The styles are for the value as it is now, and stop
    /// being drawn when it changes: set them on every
    /// [`FieldEvent::Changed`], which comes before the next frame.
    pub fn set_styles(&mut self, styles: Vec<(Range<usize>, FieldStyle)>, cx: &mut Context<Self>) {
        self.styled = self.buffer.revision.clone();
        if self.styles != styles {
            self.styles = styles;
            cx.notify();
        }
    }

    /// Draws stretches of the value as other text, such as mentions as
    /// names, each one unit to the caret and to deleting (see [`Token`]).
    /// The value stays as it is, and is what Copy gives. As the styles, they
    /// are for the value as it is now: set them on every
    /// [`FieldEvent::Changed`]. Styles and underlines are still given by
    /// where they are in the value.
    pub fn set_tokens(&mut self, tokens: Vec<Token>, cx: &mut Context<Self>) {
        if self.buffer.set_tokens(tokens) {
            cx.notify();
        }
    }

    /// The styles drawn: those given to `set_styles`, unless the value has
    /// changed since. Never a secret's.
    pub fn styles(&self) -> &[(Range<usize>, FieldStyle)] {
        if self.buffer.plain() && Rc::ptr_eq(&self.styled, &self.buffer.revision) {
            &self.styles
        } else {
            &[]
        }
    }

    /// Where a word may still be being typed: the caret, until it moves
    /// away or the whole value is set. A byte offset into the value.
    pub fn typing_at(&self) -> Option<usize> {
        (self.typing)
            .then(|| crate::prompt::byte(&self.buffer.value, self.buffer.caret()))
            .flatten()
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn changed(&mut self, before: &Rc<()>, window: &mut Window, cx: &mut Context<Self>) {
        self.typing = !Rc::ptr_eq(before, &self.buffer.revision);
        if self.typing {
            cx.emit(FieldEvent::Changed);
            window.notify_text_input_changed(&self.focus);
        } else {
            cx.emit(FieldEvent::Moved);
            window.notify_text_selection_changed(&self.focus);
        }
        self.restart_blink(cx);
        cx.notify();
    }

    fn edit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Buffer),
    ) {
        if self.disabled || self.read_only {
            return;
        }
        self.update_buffer(window, cx, edit);
    }

    fn hook(&mut self, key: FieldKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.buffer.composing() {
            return true;
        }
        match self.on_key.take() {
            Some(hook) => {
                let handled = hook(key, window, cx);
                if self.on_key.is_none() {
                    self.on_key = Some(hook);
                }
                handled
            }
            None => false,
        }
    }

    fn enter_adds_line(&self) -> bool {
        let b = &self.buffer;
        let caret = crate::prompt::byte(&b.value, b.selected.start).unwrap_or(0);
        b.rules.multiline && (self.newline.as_ref()).is_some_and(|rule| rule(&b.value[..caret]))
    }

    fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_visible = true;
        if cx.reduce_motion() {
            self.blink = None;
            return;
        }
        self.blink = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let alive = this.update(cx, |field, cx| {
                    field.caret_visible = !field.caret_visible;
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
        }));
    }

    fn move_by(&mut self, to: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_to(to, extend);
        self.changed(&self.buffer.revision.clone(), window, cx);
    }

    fn horizontal(
        &mut self,
        forward: bool,
        word: bool,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let b = &self.buffer;
        let to = if !extend && !word && !b.selected.is_empty() {
            if forward {
                b.selected.end
            } else {
                b.selected.start
            }
        } else {
            b.step(forward, word)
        };
        self.move_by(to, extend, window, cx);
    }

    /// The UTF-16 offset one row up or down from the caret, if there is a row.
    fn vertical(&self, down: bool) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let caret = self
            .buffer
            .shown_range(&(self.buffer.caret()..self.buffer.caret()))
            .start;
        let at = layout.position(caret);
        let y = if down {
            at.y + layout.line_height * 1.5
        } else {
            at.y - layout.line_height * 0.5
        };
        if y < gpui::px(0.) || y >= layout.height() {
            return None;
        }
        let target = layout.bounds.origin + gpui::point(at.x, y);
        Some(self.buffer.from_shown(layout.index(target)))
    }

    fn vertical_key(
        &mut self,
        down: bool,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !extend && self.hook(if down { FieldKey::Down } else { FieldKey::Up }, window, cx) {
            return;
        }
        if !self.buffer.rules.multiline {
            cx.propagate();
            return;
        }
        let to = self
            .vertical(down)
            .unwrap_or(if down { self.buffer.len() } else { 0 });
        self.move_by(to, extend, window, cx);
    }

    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        match self.buffer.selected_text() {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                true
            }
            None => false,
        }
    }

    pub fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    pub fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.copy_selection(cx) {
            self.edit(window, cx, |b| b.edit(None, "", false, None));
        }
    }

    pub fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(hook) = self.on_paste.take() {
            let taken = hook(&item, window, cx);
            self.on_paste = Some(hook);
            if taken {
                return;
            }
        }
        let Some(text) = item.text() else {
            return;
        };
        let multiline = self.buffer.rules.multiline;
        let text = text.replace("\r\n", "\n");
        let text = if multiline {
            text
        } else {
            text.replace('\n', " ")
        };
        let text: String = text
            .chars()
            .filter(|c| !c.is_control() || (multiline && *c == '\n'))
            .collect();
        self.edit(window, cx, |b| b.edit(None, &text, false, None));
    }

    pub fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_all();
        self.changed(&self.buffer.revision.clone(), window, cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus, cx);
        let Some(index) = self.index_at(event.position) else {
            return;
        };
        let token = (self.layout.as_ref())
            .and_then(|l| self.buffer.token_at_shown(l.index(event.position)));
        match (event.click_count, token) {
            (2, Some(token)) => {
                self.buffer.move_to(token.start, false);
                self.buffer.move_to(token.end, true);
            }
            (2, None) if self.buffer.plain() => {
                self.buffer.move_to(index, false);
                let start = self.buffer.step(false, true);
                self.buffer.move_to(index, false);
                let end = self.buffer.step(true, true);
                self.buffer.move_to(start.min(index), false);
                self.buffer.move_to(end.max(index), true);
            }
            (n, _) if n >= 3 => self.buffer.select_all(),
            _ => {
                self.selecting = true;
                self.buffer.move_to(index, event.modifiers.shift);
            }
        }
        self.changed(&self.buffer.revision.clone(), window, cx);
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selecting
            && let Some(index) = self.index_at(event.position)
        {
            self.buffer.move_to(index, true);
            self.changed(&self.buffer.revision.clone(), window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    fn index_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        if self.buffer.is_empty() {
            return Some(0);
        }
        Some(self.buffer.from_shown(layout.index(position)))
    }

    fn open_menu(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.disabled {
            return;
        }
        window.focus(&self.focus, cx);
        let mut items = Vec::new();
        if let (Some(hook), Some(index)) = (self.on_menu.take(), self.index_at(event.position)) {
            let at = crate::prompt::byte(&self.buffer.value, index).unwrap_or(0);
            // The hook gets the field itself: it is being updated, so the
            // hook cannot read it through its entity.
            items = hook(self, at, window, cx);
            self.on_menu = Some(hook);
            if !items.is_empty() {
                items.push(context_menu::Item::Separator);
            }
        }
        let field = cx.entity();
        let selected = !self.buffer.selected.is_empty() && self.buffer.plain();
        let action =
            |field: &Entity<TextField>,
             run: fn(&mut TextField, &mut Window, &mut Context<TextField>)| {
                let field = field.clone();
                move |window: &mut Window, cx: &mut App| {
                    field.update(cx, |f, cx| run(f, window, cx));
                }
            };
        // The same entries as 1.0.0's editEntries in contextMenu.tsx.
        items.extend([
            context_menu::Item::action("Cut", action(&field, |f, w, cx| f.cut(&Cut, w, cx)))
                .icon("content_cut")
                .hint("Ctrl+X")
                .disabled(!selected),
            context_menu::Item::action("Copy", action(&field, |f, w, cx| f.copy(&Copy, w, cx)))
                .icon("content_copy")
                .hint("Ctrl+C")
                .disabled(!selected),
            context_menu::Item::action("Paste", action(&field, |f, w, cx| f.paste(&Paste, w, cx)))
                .icon("assignment")
                .hint("Ctrl+V"),
            context_menu::Item::Separator,
            context_menu::Item::action(
                "Select all",
                action(&field, |f, w, cx| f.select_all(&SelectAll, w, cx)),
            )
            .icon("done_all")
            .hint("Ctrl+A")
            .disabled(self.buffer.is_empty()),
        ]);
        context_menu::open(event.position, items, window, cx);
        // The menu has the keyboard now: without this the press would give
        // it back to the field, and Enter would send instead of choosing.
        window.prevent_default();
    }

    fn font_size(&self, window: &Window) -> Pixels {
        self.text_size
            .unwrap_or(match self.chrome {
                FieldChrome::Default => theme::TEXT_CONTROL,
                FieldChrome::Large | FieldChrome::Bare => theme::TEXT_BODY,
            })
            .to_pixels(window.rem_size())
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.buffer.text_for_range(&range)?;
        *actual = Some(range);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.selected.clone(),
            reversed: self.buffer.reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.buffer.marked.clone()
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.marked = None;
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(window, cx, |b| b.edit(range, text, false, None));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit(window, cx, |b| b.edit(range, text, true, selected));
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.buffer.valid(&range) {
            self.buffer.select(range);
            window.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.buffer.len())
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let shown = self.buffer.shown_range(&range);
        let start = layout.position(shown.start);
        let end = layout.position(shown.end);
        let end_x = if end.y > start.y {
            start.x + gpui::px(1.)
        } else {
            end.x
        };
        Some(Bounds::from_corners(
            layout.bounds.origin + start,
            layout.bounds.origin
                + gpui::point(
                    end_x.max(start.x + gpui::px(1.)),
                    start.y + layout.line_height,
                ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.index_at(point)
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let ringed = focused && (!self.read_only || window.last_input_was_keyboard());
        if focused != self.was_focused {
            self.was_focused = focused;
            cx.emit(if focused {
                FieldEvent::Focused
            } else {
                FieldEvent::Blurred
            });
            if focused {
                self.restart_blink(cx);
            } else {
                self.blink = None;
                self.selecting = false;
            }
        }
        let size = self.font_size(window);
        let (min_height, padding_y) = match self.chrome {
            FieldChrome::Default => (theme::CONTROL, sp(4.)),
            FieldChrome::Large => (theme::CONTROL_LG, sp(8.)),
            FieldChrome::Bare => (sp(0.), sp(0.)),
        };
        let boxed = self.chrome != FieldChrome::Bare;
        let text = TextElement {
            field: cx.entity(),
            size,
        };
        let body = match self.max_height {
            Some(max) => div()
                .id("text")
                .flex_1()
                .min_w_0()
                .max_h(max)
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(text)
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(text)
                .into_any_element(),
        };
        let role = if self.buffer.rules.secret {
            gpui::Role::PasswordInput
        } else if self.buffer.rules.multiline {
            gpui::Role::MultilineTextInput
        } else {
            gpui::Role::TextInput
        };
        div()
            .id("text-field")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .role(role)
            .when(!self.label.is_empty(), |d| d.aria_label(self.label.clone()))
            .when(!self.placeholder.is_empty(), |d| {
                d.aria_placeholder(self.placeholder.clone())
            })
            .when(self.buffer.plain(), |d| {
                d.aria_value(SharedString::from(self.buffer.display()))
            })
            .cursor(CursorStyle::IBeam)
            .relative()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .text_size(size)
            .line_height(relative(1.4))
            .font_weight(FontWeight::NORMAL)
            .text_color(theme::TEXT)
            .when(boxed, |d| {
                d.min_h(min_height)
                    .py(padding_y)
                    .pl(if self.leading_icon.is_some() {
                        sp(self.leading_room.2)
                    } else {
                        sp(12.)
                    })
                    .pr(if self.trailing_space {
                        sp(40.)
                    } else {
                        sp(12.)
                    })
                    .border_1()
                    .border_color(if ringed {
                        theme::ACCENT
                    } else if self.invalid {
                        theme::ACCENT_LINE
                    } else {
                        theme::CONTROL_BORDER
                    })
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(self.background)
                    .when(ringed, |d| d.shadow(theme::focus_ring()))
            })
            .when(!boxed, |d| d.py(self.bare_padding))
            .when(self.disabled, |d| d.opacity(0.5).cursor(CursorStyle::Arrow))
            .when_some(self.leading_icon, |d, name| {
                d.child(
                    div()
                        .absolute()
                        .left(sp(self.leading_room.0))
                        .top_0()
                        .bottom_0()
                        .flex()
                        .items_center()
                        .child(
                            Icon::new(name)
                                .size(sp(self.leading_room.1))
                                .color(theme::TEXT_3),
                        ),
                )
            })
            .child(body)
            .on_action(
                cx.listener(|f, _: &Backspace, w, cx| f.edit(w, cx, |b| b.delete(false, false))),
            )
            .on_action(cx.listener(|f, _: &Delete, w, cx| f.edit(w, cx, |b| b.delete(true, false))))
            .on_action(
                cx.listener(|f, _: &DeleteWordLeft, w, cx| {
                    f.edit(w, cx, |b| b.delete(false, true))
                }),
            )
            .on_action(
                cx.listener(|f, _: &DeleteWordRight, w, cx| {
                    f.edit(w, cx, |b| b.delete(true, true))
                }),
            )
            .on_action(cx.listener(|f, _: &Left, w, cx| f.horizontal(false, false, false, w, cx)))
            .on_action(cx.listener(|f, _: &Right, w, cx| f.horizontal(true, false, false, w, cx)))
            .on_action(
                cx.listener(|f, _: &WordLeft, w, cx| f.horizontal(false, true, false, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &WordRight, w, cx| f.horizontal(true, true, false, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &SelectLeft, w, cx| f.horizontal(false, false, true, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &SelectRight, w, cx| f.horizontal(true, false, true, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &SelectWordLeft, w, cx| f.horizontal(false, true, true, w, cx)),
            )
            .on_action(
                cx.listener(|f, _: &SelectWordRight, w, cx| f.horizontal(true, true, true, w, cx)),
            )
            .on_action(cx.listener(|f, _: &Up, w, cx| f.vertical_key(false, false, w, cx)))
            .on_action(cx.listener(|f, _: &Down, w, cx| f.vertical_key(true, false, w, cx)))
            .on_action(cx.listener(|f, _: &SelectUp, w, cx| f.vertical_key(false, true, w, cx)))
            .on_action(cx.listener(|f, _: &SelectDown, w, cx| f.vertical_key(true, true, w, cx)))
            .on_action(cx.listener(|f, _: &Home, w, cx| {
                let to = f.buffer.line_edge(false);
                f.move_by(to, false, w, cx)
            }))
            .on_action(cx.listener(|f, _: &End, w, cx| {
                let to = f.buffer.line_edge(true);
                f.move_by(to, false, w, cx)
            }))
            .on_action(cx.listener(|f, _: &SelectHome, w, cx| {
                let to = f.buffer.line_edge(false);
                f.move_by(to, true, w, cx)
            }))
            .on_action(cx.listener(|f, _: &SelectEnd, w, cx| {
                let to = f.buffer.line_edge(true);
                f.move_by(to, true, w, cx)
            }))
            .on_action(cx.listener(|f, _: &DocumentStart, w, cx| f.move_by(0, false, w, cx)))
            .on_action(cx.listener(|f, _: &DocumentEnd, w, cx| {
                let to = f.buffer.len();
                f.move_by(to, false, w, cx)
            }))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(|f, _: &Undo, w, cx| {
                f.edit(w, cx, |b| {
                    b.undo();
                })
            }))
            .on_action(cx.listener(|f, _: &Redo, w, cx| {
                f.edit(w, cx, |b| {
                    b.redo();
                })
            }))
            .on_action(cx.listener(|f, _: &Enter, w, cx| {
                if f.hook(FieldKey::Enter, w, cx) {
                    return;
                }
                if f.enter_adds_line() {
                    f.edit(w, cx, |b| b.edit(None, "\n", false, None));
                } else {
                    cx.emit(FieldEvent::Submit);
                }
            }))
            .on_action(cx.listener(|f, _: &ShiftEnter, w, cx| {
                if f.hook(FieldKey::ShiftEnter, w, cx) {
                    return;
                }
                if f.buffer.rules.multiline {
                    f.edit(w, cx, |b| b.edit(None, "\n", false, None));
                } else {
                    cx.emit(FieldEvent::Submit);
                }
            }))
            .on_action(cx.listener(|f, _: &Escape, w, cx| {
                if !f.hook(FieldKey::Escape, w, cx) {
                    cx.propagate();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::open_menu))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
    }
}

/// Draws the field's text, placeholder, selection, caret and underlines.
struct TextElement {
    field: Entity<TextField>,
    size: Pixels,
}

struct Prepared {
    layout: Layout,
    placeholder: bool,
    selections: Vec<Bounds<Pixels>>,
    caret: Option<Bounds<Pixels>>,
    underlines: Vec<(Point<Pixels>, Pixels)>,
}

/// The runs that draw `text`: `plain` where nothing else is said, `styles`
/// over it, and what an input method is composing underlined. Styles that
/// don't fit the text (out of order, past its end, inside a character) are
/// left out.
fn runs(
    text: &str,
    plain: TextRun,
    styles: &[(Range<usize>, FieldStyle)],
    marked: Option<Range<usize>>,
) -> Vec<TextRun> {
    let mut parts: Vec<(Range<usize>, TextRun)> = Vec::with_capacity(styles.len() * 2 + 1);
    let mut at = 0;
    for (range, style) in styles {
        if range.start < at || text.get(range.clone()).is_none_or(str::is_empty) {
            continue;
        }
        parts.push((at..range.start, plain.clone()));
        parts.push((range.clone(), style.run(&plain)));
        at = range.end;
    }
    parts.push((at..text.len(), plain.clone()));
    let marked = marked.filter(|m| m.end <= text.len()).unwrap_or(0..0);
    let mut out = Vec::with_capacity(parts.len() + 2);
    for (range, run) in parts {
        let composing =
            marked.start.clamp(range.start, range.end)..marked.end.clamp(range.start, range.end);
        for (len, underline) in [
            (composing.start - range.start, run.underline),
            (
                composing.len(),
                Some(UnderlineStyle {
                    color: Some(run.color),
                    thickness: gpui::px(1.),
                    wavy: false,
                }),
            ),
            (range.end - composing.end, run.underline),
        ] {
            if len > 0 {
                out.push(TextRun {
                    len,
                    underline,
                    ..run.clone()
                });
            }
        }
    }
    if out.is_empty() {
        out.push(TextRun { len: 0, ..plain });
    }
    out
}

impl TextElement {
    fn shape(
        &self,
        text: &str,
        colour: Hsla,
        styles: &[(Range<usize>, FieldStyle)],
        marked: Option<Range<usize>>,
        wrap: Option<Pixels>,
        window: &mut Window,
    ) -> (Vec<WrappedLine>, Vec<usize>) {
        let plain = TextRun {
            len: 0,
            font: window.text_style().font(),
            color: colour,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = runs(text, plain, styles, marked);
        let lines: Vec<WrappedLine> = window
            .text_system()
            .shape_text(
                SharedString::from(text.to_owned()),
                self.size,
                &runs,
                wrap,
                None,
            )
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default();
        let mut starts = Vec::new();
        let mut at = 0;
        for line in &lines {
            starts.push(at);
            at += line.len() + 1;
        }
        if starts.is_empty() {
            starts.push(0);
        }
        (lines, starts)
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Prepared>;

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
    ) -> (LayoutId, ()) {
        let field = self.field.read(cx);
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let rows = if field.buffer.rules.multiline {
            // Height follows the last paint's wrapping; one row until then.
            field
                .layout
                .as_ref()
                .map_or(line_height, |layout| layout.height().max(line_height))
        } else {
            line_height
        };
        style.size.height = rows.into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Prepared> {
        let field = self.field.read(cx);
        let buffer = &field.buffer;
        let line_height = window.line_height();
        let multiline = buffer.rules.multiline;
        let wrap = multiline.then_some(bounds.size.width);
        let placeholder = buffer.is_empty() && !buffer.composing();
        let shown = if placeholder {
            field.placeholder.to_string()
        } else {
            buffer.shown().to_string()
        };
        let colour = theme::colour(if placeholder {
            theme::TEXT_3
        } else {
            field.text_colour
        });
        let marked = buffer.marked.as_ref().map(|m| buffer.shown_range(m));
        let styles: Vec<_> = if placeholder {
            Vec::new()
        } else {
            (field.styles().iter())
                .map(|(range, style)| (buffer.drawn(range), style.clone()))
                .collect()
        };
        let (lines, starts) = self.shape(&shown, colour, &styles, marked, wrap, window);
        let focused = field.focus.is_focused(window);
        let mut layout = Layout {
            lines,
            starts,
            bounds,
            line_height,
            scroll_x: gpui::px(0.),
            shown: shown.clone(),
        };
        let caret_index = if placeholder {
            0
        } else {
            buffer.shown_range(&(buffer.caret()..buffer.caret())).start
        };
        if !multiline {
            // Keep the caret in view by scrolling the single line sideways.
            let caret_x = layout.position(caret_index).x;
            let mut scroll = field.scroll_x;
            let width = bounds.size.width;
            if caret_x - scroll > width - gpui::px(2.) {
                scroll = caret_x - width + gpui::px(2.);
            } else if caret_x < scroll {
                scroll = caret_x;
            }
            let content = layout.lines.first().map_or(gpui::px(0.), |l| l.width());
            scroll = scroll
                .min((content - width + gpui::px(2.)).max(gpui::px(0.)))
                .max(gpui::px(0.));
            layout.scroll_x = scroll;
        }
        let mut selections = Vec::new();
        if !placeholder && !buffer.selected.is_empty() {
            let range = buffer.shown_range(&buffer.selected);
            let start = layout.position(range.start);
            let end = layout.position(range.end);
            let left = gpui::px(0.) - layout.scroll_x;
            let right = bounds.size.width;
            let mut y = start.y;
            while y <= end.y {
                let x0 = if y == start.y { start.x } else { left };
                let x1 = if y == end.y { end.x } else { right };
                if x1 > x0 {
                    selections.push(Bounds::from_corners(
                        bounds.origin + gpui::point(x0, y),
                        bounds.origin + gpui::point(x1, y + line_height),
                    ));
                }
                y += line_height;
            }
        }
        let caret = (focused && field.caret_visible && buffer.selected.is_empty()).then(|| {
            let at = layout.position(caret_index);
            Bounds::new(
                bounds.origin + gpui::point(at.x, at.y + (line_height - self.size * 1.2) / 2.),
                size(gpui::px(1.), self.size * 1.2),
            )
        });
        let mut underlines = Vec::new();
        if !placeholder && buffer.plain() {
            for range in &field.underlines {
                if range.end > buffer.value.len() {
                    continue;
                }
                let range = buffer.drawn(range);
                // Nothing in a face of its own (code) is prose.
                let next = styles.partition_point(|(r, _)| r.end <= range.start);
                if (styles.get(next)).is_some_and(|(r, s)| s.font.is_some() && r.start < range.end)
                {
                    continue;
                }
                let start = layout.position(range.start);
                let end = layout.position(range.end);
                if end.y == start.y && end.x > start.x {
                    underlines.push((
                        bounds.origin + gpui::point(start.x, start.y + line_height - gpui::px(3.)),
                        end.x - start.x,
                    ));
                }
            }
        }
        if multiline && let Some(caret) = caret {
            // Scroll the growing box so the caret stays visible.
            let scroll = &field.scroll;
            let view = scroll.bounds();
            let offset = scroll.offset();
            if caret.bottom() > view.bottom() {
                scroll.set_offset(gpui::point(
                    offset.x,
                    offset.y - (caret.bottom() - view.bottom()),
                ));
            } else if caret.top() < view.top() {
                scroll.set_offset(gpui::point(offset.x, offset.y + (view.top() - caret.top())));
            }
        }
        Some(Prepared {
            layout,
            placeholder,
            selections,
            caret,
            underlines,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepared: &mut Option<Prepared>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(prepared) = prepared.take() else {
            return;
        };
        let focus = self.field.read(cx).focus.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.field.clone()),
            cx,
        );
        window.with_content_mask(
            Some(gpui::ContentMask {
                bounds: bounds.extend(gpui::Edges {
                    left: gpui::px(2.),
                    right: gpui::px(2.),
                    top: gpui::px(0.),
                    bottom: gpui::px(0.),
                }),
            }),
            |window| {
                let layout = &prepared.layout;
                let mut top = gpui::px(0.);
                let mut placed = Vec::with_capacity(layout.lines.len());
                for line in &layout.lines {
                    placed.push((line, bounds.origin + gpui::point(-layout.scroll_x, top)));
                    top += gpui::px(line.wrap_boundaries().len() as f32 + 1.)
                        * layout.line_height.as_f32();
                }
                let (height, left) = (layout.line_height, gpui::TextAlign::Left);
                // The selection shows over the styles' backgrounds.
                for (line, origin) in &placed {
                    let _ = line.paint_background(*origin, height, left, None, window, cx);
                }
                for selection in &prepared.selections {
                    window.paint_quad(fill(*selection, theme::colour(theme::SELECTION)));
                }
                for (line, origin) in &placed {
                    let _ = line.paint(*origin, height, left, None, window, cx);
                }
                for (origin, width) in &prepared.underlines {
                    window.paint_underline(
                        *origin,
                        *width,
                        &UnderlineStyle {
                            color: Some(theme::colour(theme::DANGER_TEXT)),
                            thickness: gpui::px(1.),
                            wavy: true,
                        },
                    );
                }
                if let Some(caret) = prepared.caret {
                    window.paint_quad(fill(caret, theme::colour(theme::TEXT)));
                }
            },
        );
        let placeholder = prepared.placeholder;
        let mut layout = prepared.layout;
        if placeholder {
            layout.shown.clear();
        }
        let grew = self.field.read(cx).layout.as_ref().map(Layout::height) != Some(layout.height());
        self.field.update(cx, |field, cx| {
            field.scroll_x = layout.scroll_x;
            field.layout = Some(layout);
            if grew && field.buffer.rules.multiline {
                // After this frame: told during it, GPUI draws no other, and
                // the box would keep its old height until the caret blinks.
                let field = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = field.update(cx, |_, cx| cx.notify());
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    fn plain() -> TextRun {
        TextRun {
            len: 0,
            font: theme::ui_font(FontWeight::NORMAL),
            color: theme::colour(theme::TEXT),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }

    fn bold() -> FieldStyle {
        FieldStyle {
            weight: Some(FontWeight::BOLD),
            ..FieldStyle::default()
        }
    }

    /// Each run's length, and whether it is bold and underlined.
    fn drawn(
        text: &str,
        styles: &[(Range<usize>, FieldStyle)],
        marked: Option<Range<usize>>,
    ) -> Vec<(usize, bool, bool)> {
        let runs = runs(text, plain(), styles, marked);
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
        (runs.iter())
            .map(|r| {
                (
                    r.len,
                    r.font.weight == FontWeight::BOLD,
                    r.underline.is_some(),
                )
            })
            .collect()
    }

    #[test]
    fn runs_cover_the_text_whatever_the_styles() {
        assert_eq!(drawn("abc", &[], None), [(3, false, false)]);
        assert_eq!(drawn("", &[(0..2, bold())], None), [(0, false, false)]);
        assert_eq!(
            drawn("ab cd", &[(1..2, bold()), (3..5, bold())], None),
            [
                (1, false, false),
                (1, true, false),
                (1, false, false),
                (2, true, false)
            ]
        );
        // Past the end, inside a character, out of order: left out.
        for stale in [2..9, 9..12, 1..2] {
            assert_eq!(drawn("aé", &[(stale, bold())], None), [(3, false, false)]);
        }
        assert_eq!(
            drawn("abcd", &[(2..3, bold()), (0..1, bold())], None),
            [(2, false, false), (1, true, false), (1, false, false)]
        );
    }

    #[test]
    fn what_is_being_composed_is_underlined_in_its_style() {
        assert_eq!(
            drawn("abcdef", &[(2..4, bold())], Some(1..3)),
            [
                (1, false, false),
                (1, false, true),
                (1, true, true),
                (1, true, false),
                (2, false, false)
            ]
        );
        assert_eq!(drawn("ab", &[], Some(1..9)), [(2, false, false)]);
    }

    /// A multi-line field with the keyboard.
    fn open(cx: &mut TestAppContext) -> (Entity<TextField>, &mut VisualTestContext) {
        cx.update(crate::ui::init);
        let (field, cx) =
            cx.add_window_view(|_, cx| TextField::new(cx).multiline(crate::theme::sp(200.)));
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.run_until_parked();
        (field, cx)
    }

    #[gpui::test]
    fn styles_are_dropped_with_the_value_they_were_for(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        cx.simulate_input("some text");
        field.update(cx, |f, cx| f.set_styles(vec![(5..9, bold())], cx));
        cx.run_until_parked();
        field.read_with(cx, |f, _| assert_eq!(f.styles().len(), 1));
        // Nobody sets them again: the next frame has none.
        cx.simulate_keystrokes("backspace");
        field.read_with(cx, |f, _| {
            assert_eq!(f.value(), "some tex");
            assert!(f.styles().is_empty());
        });
        // The caret moving changes no value.
        field.update(cx, |f, cx| f.set_styles(vec![(5..8, bold())], cx));
        cx.simulate_keystrokes("left");
        field.read_with(cx, |f, _| assert_eq!(f.styles().len(), 1));
    }

    #[gpui::test]
    fn the_box_grows_with_its_text_at_once(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        // No blinking caret to draw it again.
        cx.update(|_, cx| cx.set_reduce_motion(true));
        cx.simulate_input("one");
        cx.run_until_parked();
        cx.simulate_keystrokes("shift-enter shift-enter");
        cx.run_until_parked();
        field.read_with(cx, |f, _| {
            let layout = f.layout.as_ref().unwrap();
            assert_eq!(layout.lines.len(), 3);
            assert_eq!(layout.bounds.size.height, layout.height());
        });
    }

    #[gpui::test]
    fn styled_text_is_hit_where_it_is_drawn(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        let mono = FieldStyle {
            font: Some(theme::mono_font()),
            background: Some(theme::RAISED),
            ..FieldStyle::default()
        };
        let text = format!("é *bold* and `mono` {}\n\nlast", "word ".repeat(200));
        field.update(cx, |f, cx| {
            f.set_value(&text, cx);
            f.set_styles(vec![(4..8, bold()), (14..18, mono)], cx);
        });
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        field.read_with(cx, |f, _| {
            let layout = f.layout.as_ref().unwrap();
            assert!(layout.lines[0].wrap_boundaries().len() > 1);
            for (at, _) in text.char_indices().filter(|(at, _)| *at < 40) {
                let drawn = layout.bounds.origin + layout.position(at);
                let inside = drawn + gpui::point(gpui::px(0.5), layout.line_height / 2.);
                assert_eq!(layout.index(inside), at);
            }
        });
    }
}
