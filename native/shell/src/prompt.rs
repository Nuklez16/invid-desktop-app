//! Text editing rules shared by every text field. Secret bytes never become
//! GPUI text or surrounding text supplied to the compositor, and every copy
//! of a value is zeroized when dropped. Offsets are UTF-16, as GPUI's input
//! handler uses.
use invid_core::account::Challenge;
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

/// Longest value a field accepts, in bytes.
pub const MAX_LEN: usize = 65536;

pub enum Step {
    Username,
    Password(String),
    Code(Challenge),
    Server(usize),
    Logout,
    /// A certificate to accept by its fingerprint: new, or changed since it was saved.
    Trust {
        index: usize,
        fingerprint: [u8; 32],
        changed: bool,
    },
    Remove(usize),
    /// A message for the open text channel: shown as typed.
    Message,
    Inbox,
    /// A new saved server: its address, then an optional display name.
    Address,
    Name(String),
    /// A moderation question: a note, a reason or minutes, shown as typed.
    Ask(&'static str),
}

/// The byte index of a UTF-16 offset, if it falls on a character boundary.
pub fn byte(text: &str, offset: usize) -> Option<usize> {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n == offset {
            return Some(i);
        }
        n += c.len_utf16();
    }
    (offset == n).then_some(text.len())
}

/// The UTF-16 offset of a byte index (clamped to the text).
pub fn utf16(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

/// How a value is shown and what it may hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// Shown as dots and never handed to the compositor or the clipboard.
    pub secret: bool,
    /// Accepts line breaks.
    pub multiline: bool,
    /// Accepts no typing at all (a question answered with Enter or Escape).
    pub locked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Other,
}

struct Snapshot {
    value: Zeroizing<String>,
    selected: Range<usize>,
}

/// A stretch of a value (in bytes) drawn as other text: a mention's `<@12>`
/// as the person's name. It is one unit: the caret never stands inside it,
/// and deleting any of it deletes it all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub shown: String,
}

impl Token {
    /// Whether a byte offset is inside it, not at either edge.
    fn holds(&self, at: usize) -> bool {
        self.range.start < at && at < self.range.end
    }
}

/// A value being edited: its text, selection and composition.
pub struct Buffer {
    pub value: Zeroizing<String>,
    pub selected: Range<usize>,
    /// The caret is at the start of the selection (it was extended leftwards).
    pub reversed: bool,
    pub marked: Option<Range<usize>>,
    /// Identifies the displayed draft across paints and changes after an edit.
    pub revision: Rc<()>,
    pub rules: Rules,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    last_edit: Option<EditKind>,
    /// In order, for the value as it was at `tokens_for`.
    tokens: Vec<Token>,
    tokens_for: Rc<()>,
}

const UNDO_DEPTH: usize = 100;

impl Buffer {
    pub fn new(rules: Rules) -> Self {
        Self {
            value: Default::default(),
            selected: 0..0,
            reversed: false,
            marked: None,
            revision: Rc::new(()),
            rules,
            undo: Vec::new(),
            redo: Vec::new(),
            last_edit: None,
            tokens: Vec::new(),
            tokens_for: Rc::new(()),
        }
    }

    /// The tokens of the value as it is now: none once it has changed since
    /// they were set, and never a secret's.
    pub fn tokens(&self) -> &[Token] {
        if self.plain() && Rc::ptr_eq(&self.tokens_for, &self.revision) {
            &self.tokens
        } else {
            &[]
        }
    }

    /// Sets the tokens of the value as it is now, in order. A selection
    /// reaching into one takes in all of it. Whether they changed.
    pub fn set_tokens(&mut self, tokens: Vec<Token>) -> bool {
        let changed = self.tokens() != tokens;
        self.tokens = tokens;
        self.tokens_for = self.revision.clone();
        if !self.composing() {
            self.selected = self.whole_tokens(self.selected.clone());
        }
        changed
    }

    /// `range` with the tokens it reaches into taken in whole. An empty
    /// one inside a token moves to the token's end.
    fn whole_tokens(&self, range: Range<usize>) -> Range<usize> {
        if self.tokens().is_empty() {
            return range;
        }
        let end = self.off_token(range.end, Some(true));
        if range.is_empty() {
            return end..end;
        }
        self.off_token(range.start, Some(false))..end
    }

    /// `offset`, or when it is inside a token that token's end (`forward`),
    /// start, or with `None` the nearer of them.
    fn off_token(&self, offset: usize, forward: Option<bool>) -> usize {
        if self.tokens().is_empty() {
            return offset;
        }
        let Some(at) = byte(&self.value, offset) else {
            return offset;
        };
        let Some(token) = self.tokens().iter().find(|t| t.holds(at)) else {
            return offset;
        };
        let middle = (token.range.start + token.range.end) / 2;
        let end = forward.unwrap_or(at > middle);
        let edge = if end {
            token.range.end
        } else {
            token.range.start
        };
        utf16(&self.value, edge)
    }

    /// Show or hide a secret (Show password). Hiding it again forgets any
    /// history kept while it showed, so no copy of it outlives the field.
    pub fn set_secret(&mut self, secret: bool) {
        if secret {
            self.undo.clear();
            self.redo.clear();
            self.last_edit = None;
        }
        self.rules.secret = secret;
        self.revision = Rc::new(());
    }

    /// Typed text that is no secret, shown and given to the compositor as is.
    pub fn plain(&self) -> bool {
        !self.rules.secret
    }

    pub fn display(&self) -> String {
        if !self.plain() {
            return "•".repeat(self.value.chars().count());
        }
        let mut out = String::with_capacity(self.value.len());
        let mut at = 0;
        for token in self.tokens() {
            out.push_str(&self.value[at..token.range.start]);
            out.push_str(&token.shown);
            at = token.range.end;
        }
        out.push_str(&self.value[at..]);
        out
    }

    /// The text as drawn: the value with its tokens as they show, or one dot
    /// per character of a secret. Only those two make offsets into it
    /// differ from the value's.
    pub fn shown(&self) -> Zeroizing<String> {
        Zeroizing::new(self.display())
    }

    pub fn len(&self) -> usize {
        self.value.encode_utf16().count()
    }

    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }

    pub fn valid(&self, range: &Range<usize>) -> bool {
        range.start <= range.end
            && byte(&self.value, range.start).is_some()
            && byte(&self.value, range.end).is_some()
    }

    /// What the compositor may read of a range: the text, or dots for a secret.
    pub fn text_for_range(&self, range: &Range<usize>) -> Option<String> {
        if !self.valid(range) {
            return None;
        }
        if self.plain() {
            Some(
                self.value[byte(&self.value, range.start)?..byte(&self.value, range.end)?]
                    .to_owned(),
            )
        } else {
            Some("•".repeat(range.len()))
        }
    }

    pub fn edit(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        mark: bool,
        selected: Option<Range<usize>>,
    ) {
        let r = range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selected.clone());
        let r = self.whole_tokens(r);
        if self.rules.locked
            || text.len() > MAX_LEN
            || text
                .chars()
                .any(|c| c.is_control() && !(self.rules.multiline && c == '\n'))
            || !self.valid(&r)
        {
            return;
        }
        let start = byte(&self.value, r.start).unwrap();
        let end = byte(&self.value, r.end).unwrap();
        let size = self.value.len() - (end - start) + text.len();
        if size > MAX_LEN {
            return;
        }
        let mut value = Zeroizing::new(String::with_capacity(size));
        value.push_str(&self.value[..start]);
        value.push_str(text);
        value.push_str(&self.value[end..]);
        if self.value.as_str() != value.as_str() {
            self.revision = Rc::new(());
            if !mark && self.marked.is_none() {
                let kind =
                    if r.is_empty() && !text.is_empty() && !text.contains(char::is_whitespace) {
                        EditKind::Typing
                    } else {
                        EditKind::Other
                    };
                self.remember(kind);
            }
        }
        self.value = value;
        let finish = r.start + text.encode_utf16().count();
        // Some input methods signal cancellation with an empty preedit.
        // Leaving an empty mark would swallow Enter and Escape indefinitely.
        self.marked = (mark && !text.is_empty()).then_some(r.start..finish);
        self.selected = selected
            .filter(|s| s.start <= s.end && s.end <= finish - r.start)
            .map(|s| r.start + s.start..r.start + s.end)
            .filter(|s| self.valid(s))
            .unwrap_or(finish..finish);
        self.reversed = false;
    }

    /// Records the value before an edit for Undo, merging a run of typing.
    fn remember(&mut self, kind: EditKind) {
        if self.rules.secret {
            return;
        }
        self.redo.clear();
        if kind == EditKind::Typing && self.last_edit == Some(EditKind::Typing) {
            return;
        }
        self.last_edit = Some(kind);
        self.undo.push(Snapshot {
            value: self.value.clone(),
            selected: self.selected.clone(),
        });
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
    }

    fn restore(&mut self, from_undo: bool) -> bool {
        if self.composing() {
            return false;
        }
        let stack = if from_undo {
            &mut self.undo
        } else {
            &mut self.redo
        };
        let Some(snapshot) = stack.pop() else {
            return false;
        };
        let current = Snapshot {
            value: std::mem::replace(&mut self.value, snapshot.value),
            selected: std::mem::replace(&mut self.selected, snapshot.selected),
        };
        if from_undo {
            self.redo.push(current);
        } else {
            self.undo.push(current);
        }
        self.reversed = false;
        self.last_edit = None;
        self.revision = Rc::new(());
        true
    }

    pub fn undo(&mut self) -> bool {
        self.restore(true)
    }

    pub fn redo(&mut self) -> bool {
        self.restore(false)
    }

    /// Replaces the whole value, as when a draft is loaded. Not undoable.
    pub fn set(&mut self, text: &str) {
        let rules = self.rules;
        *self = Self::new(Rules {
            locked: false,
            ..rules
        });
        self.edit(None, text, false, None);
        self.undo.clear();
        self.last_edit = None;
        self.rules = rules;
    }

    pub fn clear(&mut self) {
        self.set("");
    }

    /// A partial @name immediately before the caret. GPUI offsets are UTF-16.
    pub fn mention(&self) -> Option<(Range<usize>, String)> {
        if self.composing() || !self.selected.is_empty() {
            return None;
        }
        let left = &self.value[..byte(&self.value, self.selected.start)?];
        let (prefix, query) = left.rsplit_once('@')?;
        if !prefix.chars().next_back().is_none_or(char::is_whitespace)
            || query.chars().any(char::is_whitespace)
        {
            return None;
        }
        Some((
            prefix.encode_utf16().count()..self.selected.start,
            query.to_lowercase(),
        ))
    }

    pub fn composing(&self) -> bool {
        self.marked.is_some()
    }

    /// Selects a valid range, and all of any token it reaches into.
    pub fn select(&mut self, range: Range<usize>) {
        self.selected = self.whole_tokens(range);
        self.reversed = false;
    }

    pub fn select_all(&mut self) {
        self.selected = 0..self.len();
        self.reversed = false;
    }

    /// The end of the selection that moves when it is extended.
    pub fn caret(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    /// Moves the caret, or with `extend` the moving end of the selection.
    /// Never into a token: to its nearer edge.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        let offset = self.off_token(offset.min(self.len()), None);
        if !extend {
            self.selected = offset..offset;
            self.reversed = false;
            return;
        }
        let anchor = if self.reversed {
            self.selected.end
        } else {
            self.selected.start
        };
        if offset < anchor {
            self.selected = offset..anchor;
            self.reversed = true;
        } else {
            self.selected = anchor..offset;
            self.reversed = false;
        }
    }

    /// Where Left or Right goes from the caret: one grapheme, or with `word`
    /// to the start of the previous word or the end of the next. Every
    /// character of a secret counts as one word, so its length stays hidden
    /// no more than the dots already show. A token is stepped over whole.
    pub fn step(&self, forward: bool, word: bool) -> usize {
        let caret = byte(&self.value, self.caret()).unwrap_or(self.value.len());
        let text = self.value.as_str();
        let target = if word && self.plain() {
            if forward {
                text[caret..]
                    .split_word_bound_indices()
                    .find(|(_, w)| !w.trim().is_empty())
                    .map_or(text.len(), |(i, w)| caret + i + w.len())
            } else {
                text[..caret]
                    .split_word_bound_indices()
                    .rev()
                    .find(|(_, w)| !w.trim().is_empty())
                    .map_or(0, |(i, _)| i)
            }
        } else if forward {
            text[caret..]
                .graphemes(true)
                .next()
                .map_or(caret, |g| caret + g.len())
        } else {
            text[..caret]
                .graphemes(true)
                .next_back()
                .map_or(caret, |g| caret - g.len())
        };
        self.off_token(utf16(text, target), Some(forward))
    }

    /// The start or end of the line holding the caret (of the whole value
    /// for a single line).
    pub fn line_edge(&self, end: bool) -> usize {
        let caret = byte(&self.value, self.caret()).unwrap_or(self.value.len());
        let text = self.value.as_str();
        let target = if end {
            text[caret..].find('\n').map_or(text.len(), |i| caret + i)
        } else {
            text[..caret].rfind('\n').map_or(0, |i| i + 1)
        };
        utf16(text, target)
    }

    /// Deletes the selection, or else from the caret to `step`'s target.
    pub fn delete(&mut self, forward: bool, word: bool) {
        let mut r = self.selected.clone();
        if r.is_empty() {
            let to = self.step(forward, word);
            r = to.min(r.start)..to.max(r.end);
        }
        self.edit(Some(r), "", false, None);
    }

    pub fn backspace(&mut self) {
        self.delete(false, false);
    }

    /// The selected text, for Copy and Cut. Never a secret's.
    pub fn selected_text(&self) -> Option<Zeroizing<String>> {
        if !self.plain() || self.selected.is_empty() {
            return None;
        }
        let start = byte(&self.value, self.selected.start)?;
        let end = byte(&self.value, self.selected.end)?;
        Some(Zeroizing::new(self.value[start..end].to_owned()))
    }

    /// Byte ranges into the drawn text for UTF-16 offsets into the value.
    pub fn shown_range(&self, range: &Range<usize>) -> Range<usize> {
        if self.plain() {
            let start = byte(&self.value, range.start).unwrap_or(self.value.len());
            let end = byte(&self.value, range.end).unwrap_or(self.value.len());
            return self.drawn(&(start..end));
        }
        let dot = '•'.len_utf8();
        let chars = |offset: usize| {
            let end = byte(&self.value, offset).unwrap_or(self.value.len());
            self.value[..end].chars().count()
        };
        chars(range.start) * dot..chars(range.end) * dot
    }

    /// Byte ranges into the drawn text for byte ranges of a plain value. A
    /// range reaching into a token takes in all of what it shows.
    pub fn drawn(&self, range: &Range<usize>) -> Range<usize> {
        let place = |at: usize, end: bool| {
            // How much longer or shorter the tokens before it are drawn.
            let (mut drawn, mut taken) = (0, 0);
            for t in self.tokens() {
                if t.range.end <= at {
                    drawn += t.shown.len();
                    taken += t.range.len();
                } else if t.holds(at) {
                    let edge = t.range.start + drawn - taken;
                    return if end { edge + t.shown.len() } else { edge };
                } else {
                    break;
                }
            }
            at + drawn - taken
        };
        if range.is_empty() {
            let at = place(range.start, true);
            return at..at;
        }
        place(range.start, false)..place(range.end, true)
    }

    /// The token drawn at a byte index into the drawn text, as UTF-16
    /// offsets into the value. At its edges too.
    pub fn token_at_shown(&self, index: usize) -> Option<Range<usize>> {
        (self.tokens().iter())
            .find(|t| {
                let drawn = self.drawn(&t.range);
                drawn.start <= index && index <= drawn.end
            })
            .map(|t| utf16(&self.value, t.range.start)..utf16(&self.value, t.range.end))
    }

    /// The UTF-16 offset into the value for a byte index into the drawn
    /// text: a token's nearer edge for one inside what it shows.
    pub fn from_shown(&self, index: usize) -> usize {
        if self.plain() {
            let (mut drawn, mut taken) = (0, 0);
            for t in self.tokens() {
                let start = t.range.start + drawn - taken;
                if index <= start {
                    break;
                }
                if index < start + t.shown.len() {
                    let end = index - start > t.shown.len() / 2;
                    let edge = if end { t.range.end } else { t.range.start };
                    return utf16(&self.value, edge);
                }
                drawn += t.shown.len();
                taken += t.range.len();
            }
            let mut at = (index + taken - drawn).min(self.value.len());
            // The drawn text may be from just before an edit.
            while !self.value.is_char_boundary(at) {
                at -= 1;
            }
            return utf16(&self.value, at);
        }
        let count = index / '•'.len_utf8();
        let end = self
            .value
            .char_indices()
            .nth(count)
            .map_or(self.value.len(), |(i, _)| i);
        utf16(&self.value, end)
    }
}

pub struct Prompt {
    pub step: Step,
    pub buffer: Buffer,
    /// Why the last entry was refused, shown beside the field.
    pub error: Option<&'static str>,
}

impl std::ops::Deref for Prompt {
    type Target = Buffer;
    fn deref(&self) -> &Buffer {
        &self.buffer
    }
}

impl std::ops::DerefMut for Prompt {
    fn deref_mut(&mut self) -> &mut Buffer {
        &mut self.buffer
    }
}

impl Prompt {
    pub fn mention(&self) -> Option<(Range<usize>, String)> {
        self.buffer.mention()
    }

    pub fn composing(&self) -> bool {
        self.buffer.composing()
    }

    pub fn new(step: Step) -> Self {
        let rules = Rules {
            secret: !Self::plain_step(&step),
            multiline: matches!(step, Step::Inbox),
            locked: matches!(step, Step::Logout | Step::Trust { .. } | Step::Remove(_)),
        };
        Self {
            step,
            buffer: Buffer::new(rules),
            error: None,
        }
    }
    pub fn label(&self) -> String {
        match &self.step {
            Step::Username => "Invid.au username".into(),
            Step::Password(_) => "Invid.au password".into(),
            Step::Code(c) => if c.method == "email" {
                "Email verification code"
            } else {
                "Authenticator code"
            }
            .into(),
            Step::Server(_) => "Voice server password".into(),
            Step::Logout => "Sign out of Invid.au on this device?".into(),
            Step::Trust { changed: true, .. } => "This server’s identity changed".into(),
            Step::Trust { .. } => "Check this server’s identity".into(),
            Step::Remove(_) => "Remove this bookmark?".into(),
            Step::Message | Step::Inbox => "Message".into(),
            Step::Address => "Server address · example.com, example.com:9000 or [::1]:9987".into(),
            Step::Name(_) => "Display name · optional, Enter to skip".into(),
            Step::Ask(label) => (*label).into(),
        }
    }
    /// A question answered with Enter or Escape: nothing is typed.
    pub fn confirms(&self) -> bool {
        self.rules.locked
    }
    fn plain_step(step: &Step) -> bool {
        matches!(
            step,
            Step::Username
                | Step::Inbox
                | Step::Message
                | Step::Address
                | Step::Name(_)
                | Step::Ask(_)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_and_name_are_shown_as_typed_and_accept_an_empty_name() {
        let mut input = Prompt::new(Step::Address);
        input.edit(None, "[::1]:9987", false, None);
        assert_eq!(input.display(), "[::1]:9987");
        assert!(!input.confirms());
        let name = Prompt::new(Step::Name("h".into()));
        assert_eq!(name.display(), "");
        assert!(name.error.is_none());
    }
    #[test]
    fn preedit_replacement_and_cancel_leave_utf16_caret_ready_for_typing() {
        let mut p = Prompt::new(Step::Inbox);
        p.edit(None, "🙂 café", false, None);
        p.edit(Some(3..7), "にほ", true, Some(2..2));
        assert_eq!(p.marked, Some(3..5));
        p.edit(None, "にほん", true, Some(0..3));
        assert_eq!(p.selected, 3..6);
        p.edit(None, "日本", false, None);
        assert_eq!(p.display(), "🙂 日本");
        assert_eq!(p.selected, 5..5);
        p.edit(None, "か", true, None);
        p.edit(None, "", true, None);
        assert!(!p.composing());
        p.edit(None, "語", false, None);
        assert_eq!(p.display(), "🙂 日本語");
    }

    #[test]
    fn backspace_removes_one_user_perceived_character() {
        for grapheme in ["e\u{301}", "🇦🇺", "👩🏾‍💻", "क्ष", "한"] {
            let mut p = Prompt::new(Step::Message);
            p.edit(None, &format!("🙂{grapheme}!"), false, None);
            let end = p.len() - 1;
            p.selected = end..end;
            p.backspace();
            assert_eq!(p.display(), "🙂!");
            assert_eq!(p.selected, 2..2);
        }
    }

    #[test]
    fn secrets_mask_composition_and_reject_split_surrogates() {
        let mut input = Prompt::new(Step::Server(1));
        input.edit(None, "🍒", true, None);
        input.edit(None, "🦀", false, None);
        assert_eq!(input.display(), "•");
        input.edit(Some(1..2), "x", false, None);
        assert_eq!(input.value.as_str(), "🦀");
        input.backspace();
        assert!(input.value.is_empty());
        input.edit(None, "one", false, None);
        input.select_all();
        input.edit(None, "two", false, None);
        assert_eq!(input.display(), "•••");
        input.edit(None, "\n", false, None);
        assert_eq!(input.value.as_str(), "two");
    }

    #[test]
    fn secrets_keep_no_history_and_never_reach_the_clipboard() {
        let mut secret = Buffer::new(Rules {
            secret: true,
            ..Rules::default()
        });
        secret.edit(None, "hunter2", false, None);
        secret.select_all();
        assert!(secret.selected_text().is_none());
        assert_eq!(secret.text_for_range(&(0..3)).as_deref(), Some("•••"));
        assert!(!secret.undo());
        let mut plain = Buffer::new(Rules::default());
        plain.edit(None, "hunter2", false, None);
        plain.select_all();
        assert_eq!(
            plain.selected_text().as_deref().map(String::as_str),
            Some("hunter2")
        );
    }

    #[test]
    fn caret_moves_by_grapheme_and_word_and_extends_both_ways() {
        let mut b = Buffer::new(Rules::default());
        b.edit(None, "say 👩🏾‍💻 hello, world", false, None);
        b.move_to(0, false);
        b.move_to(b.step(true, true), false);
        assert_eq!(b.caret(), 3);
        b.move_to(b.step(true, false), false);
        b.move_to(b.step(true, false), false);
        assert_eq!(b.caret(), 4 + "👩🏾‍💻".encode_utf16().count());
        b.move_to(b.len(), false);
        b.move_to(b.step(false, true), true);
        assert_eq!(
            b.selected_text().as_deref().map(String::as_str),
            Some("world")
        );
        b.move_to(b.step(false, true), true);
        b.move_to(b.step(false, true), true);
        assert!(b.reversed);
        assert_eq!(
            b.selected_text().as_deref().map(String::as_str),
            Some("hello, world")
        );
        b.move_to(b.len(), true);
        assert!(b.selected.is_empty());
        b.delete(false, true);
        assert!(b.value.ends_with("hello, "));
    }

    #[test]
    fn undo_merges_a_run_of_typing_and_redo_restores_it() {
        let mut b = Buffer::new(Rules::default());
        for c in ["h", "e", "y"] {
            b.edit(None, c, false, None);
        }
        b.edit(None, " ", false, None);
        b.edit(None, "you", false, None);
        assert!(b.undo());
        assert_eq!(b.value.as_str(), "hey ");
        assert!(b.undo());
        assert_eq!(b.value.as_str(), "hey");
        assert!(b.undo());
        assert_eq!(b.value.as_str(), "");
        assert!(!b.undo());
        assert!(b.redo());
        assert_eq!(b.value.as_str(), "hey");
        b.edit(None, "!", false, None);
        assert!(!b.redo());
    }

    #[test]
    fn lines_bound_home_and_end_and_only_multiline_accepts_breaks() {
        let mut b = Buffer::new(Rules {
            multiline: true,
            ..Rules::default()
        });
        b.edit(None, "one\ntwo\nthree", false, None);
        b.move_to(5, false);
        assert_eq!(b.line_edge(false), 4);
        assert_eq!(b.line_edge(true), 7);
        let mut single = Buffer::new(Rules::default());
        single.edit(None, "a\nb", false, None);
        assert!(single.is_empty());
    }

    /// "é <@12> and <@&mods>!" with both mentions drawn as names.
    fn mentioning() -> Buffer {
        let mut b = Buffer::new(Rules::default());
        b.edit(None, "é <@12> and <@&mods>!", false, None);
        let token = |range, shown: &str| Token {
            range,
            shown: shown.into(),
        };
        assert!(b.set_tokens(vec![token(3..8, "@Zoë Lee"), token(13..21, "@Mods")]));
        b
    }

    #[test]
    fn a_token_is_drawn_as_its_text_and_offsets_map_both_ways() {
        let b = mentioning();
        assert_eq!(b.value.as_str(), "é <@12> and <@&mods>!");
        let shown = b.shown();
        assert_eq!(shown.as_str(), "é @Zoë Lee and @Mods!");
        assert_eq!(&shown[b.shown_range(&(2..7))], "@Zoë Lee");
        assert_eq!(&shown[b.shown_range(&(7..20))], " and @Mods");
        assert_eq!(&shown[b.drawn(&(21..22))], "!");
        // Every place between the tokens and at their edges comes back.
        for at in (0..=2).chain(7..=12).chain(20..=21) {
            assert_eq!(b.from_shown(b.shown_range(&(at..at)).start), at, "{at}");
        }
        // Inside a name: its nearer edge.
        assert_eq!((b.from_shown(4), b.from_shown(11)), (2, 7));
        assert_eq!(b.token_at_shown(5), Some(2..7));
        assert_eq!(b.token_at_shown(1), None);
        // Past the end, from a longer text drawn before.
        assert_eq!(b.from_shown(99), b.len());
    }

    #[test]
    fn the_caret_steps_over_a_token_and_deleting_takes_it_whole() {
        let mut b = mentioning();
        b.move_to(2, false);
        for word in [false, true] {
            assert_eq!(b.step(true, word), 7);
        }
        b.move_to(7, false);
        for word in [false, true] {
            assert_eq!(b.step(false, word), 2);
        }
        // Never put inside one.
        b.move_to(3, false);
        assert_eq!(b.caret(), 2);
        b.move_to(6, true);
        assert_eq!(b.selected, 2..7);
        assert_eq!(b.selected_text().unwrap().as_str(), "<@12>");
        b.move_to(7, false);
        b.backspace();
        assert_eq!(b.value.as_str(), "é  and <@&mods>!");
        // The tokens were for the value before.
        assert!(b.tokens().is_empty());
        b.undo();
        assert_eq!(b.value.as_str(), "é <@12> and <@&mods>!");
        let mut b = mentioning();
        b.move_to(2, false);
        b.delete(true, false);
        assert_eq!(b.value.as_str(), "é  and <@&mods>!");
        // An input method's range that cuts into one.
        let mut b = mentioning();
        b.edit(Some(5..9), "x", false, None);
        assert_eq!(b.value.as_str(), "é xnd <@&mods>!");
    }

    #[test]
    fn a_caret_a_new_token_forms_around_moves_past_it() {
        let mut b = Buffer::new(Rules::default());
        b.edit(None, "<@12>", false, None);
        b.move_to(2, false);
        b.set_tokens(vec![Token {
            range: 0..5,
            shown: "@ana".into(),
        }]);
        assert_eq!(b.selected, 5..5);
    }

    #[test]
    fn drawn_offsets_map_back_for_secrets() {
        let mut b = Buffer::new(Rules {
            secret: true,
            ..Rules::default()
        });
        b.edit(None, "a🦀b", false, None);
        assert_eq!(b.shown_range(&(1..3)), 3..6);
        assert_eq!(b.from_shown(6), 3);
        b.set("new");
        assert_eq!(b.display(), "•••");
        assert!(b.rules.secret);
    }
}
