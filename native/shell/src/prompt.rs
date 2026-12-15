//! GPUI text entry. Secret bytes never become GPUI text or
//! surrounding text supplied to the compositor.
use super::ServerList;
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};
use invid_core::{AddError, account::Challenge};
use std::ops::Range;
use std::rc::Rc;
use unicode_segmentation::UnicodeSegmentation;
use zeroize::Zeroizing;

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

pub struct Prompt {
    pub step: Step,
    pub value: Zeroizing<String>,
    /// Why the last entry was refused, shown beside the field.
    pub error: Option<&'static str>,
    selected: Range<usize>,
    marked: Option<Range<usize>>,
    /// Identifies the displayed draft across paints and changes after an edit.
    pub(super) revision: Rc<()>,
}
fn byte(text: &str, offset: usize) -> Option<usize> {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n == offset {
            return Some(i);
        }
        n += c.len_utf16();
    }
    (offset == n).then_some(text.len())
}

impl Prompt {
    pub fn new(step: Step) -> Self {
        Self {
            step,
            value: Default::default(),
            error: None,
            selected: 0..0,
            marked: None,
            revision: Rc::new(()),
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
            Step::Remove(_) => "Remove this saved server?".into(),
            Step::Message | Step::Inbox => "Message".into(),
            Step::Address => "Server address · example.com, example.com:9000 or [::1]:9987".into(),
            Step::Name(_) => "Display name · optional, Enter to skip".into(),
            Step::Ask(label) => (*label).into(),
        }
    }
    /// A question answered with Enter or Escape: nothing is typed.
    pub fn confirms(&self) -> bool {
        matches!(
            self.step,
            Step::Logout | Step::Trust { .. } | Step::Remove(_)
        )
    }
    /// Typed text that is no secret, shown and given to the compositor as is.
    fn plain(&self) -> bool {
        matches!(
            self.step,
            Step::Username
                | Step::Inbox
                | Step::Message
                | Step::Address
                | Step::Name(_)
                | Step::Ask(_)
        )
    }
    pub fn display(&self) -> String {
        if self.plain() {
            self.value.to_string()
        } else {
            "•".repeat(self.value.chars().count())
        }
    }
    fn len(&self) -> usize {
        self.value.encode_utf16().count()
    }
    fn valid(&self, range: &Range<usize>) -> bool {
        range.start <= range.end
            && byte(&self.value, range.start).is_some()
            && byte(&self.value, range.end).is_some()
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
        if self.confirms()
            || text.len() > 65536
            || text
                .chars()
                .any(|c| c.is_control() && !(matches!(self.step, Step::Inbox) && c == '\n'))
            || !self.valid(&r)
        {
            return;
        }
        let start = byte(&self.value, r.start).unwrap();
        let end = byte(&self.value, r.end).unwrap();
        let size = self.value.len() - (end - start) + text.len();
        if size > 65536 {
            return;
        }
        let mut value = Zeroizing::new(String::with_capacity(size));
        value.push_str(&self.value[..start]);
        value.push_str(text);
        value.push_str(&self.value[end..]);
        if self.value.as_str() != value.as_str() {
            self.revision = Rc::new(());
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
    pub(super) fn allows_spelling(&self) -> bool {
        matches!(self.step, Step::Message | Step::Inbox)
    }
    pub(super) fn spelling_caret(&self) -> Option<usize> {
        if self.selected.is_empty() {
            byte(&self.value, self.selected.end)
        } else {
            None
        }
    }
    pub(super) fn replace_spelling(&mut self, range: Range<usize>, replacement: &str) {
        let Some(prefix) = self.value.get(..range.start) else {
            return;
        };
        let Some(word) = self.value.get(range) else {
            return;
        };
        let start = prefix.encode_utf16().count();
        let end = start + word.encode_utf16().count();
        self.edit(Some(start..end), replacement, false, None);
    }
    pub fn select_all(&mut self) {
        self.selected = 0..self.len();
    }
    pub fn backspace(&mut self) {
        let mut r = self.selected.clone();
        if r.is_empty() && r.start > 0 {
            let Some(end) = byte(&self.value, r.start) else {
                return;
            };
            if let Some(previous) = self.value[..end].graphemes(true).next_back() {
                r.start -= previous.encode_utf16().count();
            }
        }
        self.edit(Some(r), "", false, None);
    }
}

impl ServerList {
    /// The prompt when one is open, else the inbox's box while it is open,
    /// else the open text channel's message box.
    pub(super) fn editor(&self) -> Option<&Prompt> {
        if self.prompt.is_none() && self.inbox.open {
            return self.inbox.editor();
        }
        if self.prompt.is_none() && self.people.channel_form.is_some() {
            return self.people.editor();
        }
        self.prompt
            .as_ref()
            .or(self.people.editor())
            .or(self.text.as_ref().map(|t| &t.draft))
    }
    pub(super) fn editor_mut(&mut self) -> Option<&mut Prompt> {
        match &mut self.prompt {
            Some(p) => Some(p),
            None if self.inbox.open => self.inbox.editor_mut(),
            None if self.people.channel_form.is_some() || self.people.ask.is_some() => {
                self.people.editor_mut()
            }
            None => self.text.as_mut().map(|t| &mut t.draft),
        }
    }
}

/// What a person is told when an address cannot be saved.
fn refusal(error: AddError) -> &'static str {
    match error {
        AddError::Invalid => "Not a valid address or name · try example.com:9987",
        AddError::Duplicate => "That server is already saved",
        AddError::Full => "The list is full · remove a server first",
        AddError::Busy => "Disconnect before adding a server",
        AddError::Storage => "Cannot save to the protected profile",
    }
}

impl ServerList {
    /// Enter on the address or name field. The address is checked before the
    /// name is asked for, so a typo is corrected where it was made.
    pub fn add_step(&mut self, p: Prompt, cx: &mut Context<Self>) {
        let address = match p.step {
            Step::Address => {
                let text = p.value.trim().to_owned();
                if invid_core::parse_address(&text).is_none() {
                    let mut again = Prompt::new(Step::Address);
                    again.edit(None, &text, false, None);
                    again.error = Some(refusal(AddError::Invalid));
                    self.prompt = Some(again);
                } else {
                    self.prompt = Some(Prompt::new(Step::Name(text)));
                }
                cx.notify();
                return;
            }
            Step::Name(address) => address,
            _ => return,
        };
        let name = p.value.trim().to_owned();
        let job = self.discovery.add(&address, &name);
        self.status = "Saving…".into();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(index) => {
                        view.names = view.discovery.names();
                        view.generation += 1;
                        view.channels = Default::default();
                        view.members = Default::default();
                        view.selected = Some(index);
                        view.scroll
                            .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
                        view.status =
                            "Added · press Enter to connect and check its identity".into();
                    }
                    Err(error) => {
                        // Back to the field, with what was typed.
                        let mut again = Prompt::new(Step::Address);
                        again.edit(None, &address, false, None);
                        again.error = Some(refusal(error));
                        view.prompt = Some(again);
                        view.status.clear();
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl EntityInputHandler for ServerList {
    fn text_for_range(
        &mut self,
        r: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let p = self.editor()?;
        if !p.valid(&r) {
            return None;
        }
        *actual = Some(r.clone());
        if p.plain() {
            Some(p.value[byte(&p.value, r.start)?..byte(&p.value, r.end)?].to_owned())
        } else {
            Some("•".repeat(r.len()))
        }
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.editor()?.selected.clone(),
            reversed: false,
        })
    }
    fn set_selected_text_range(&mut self, r: Range<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus.clone();
        if let Some(p) = self.editor_mut()
            && p.valid(&r)
        {
            p.selected = r;
            w.notify_text_selection_changed(&focus);
            cx.notify();
        }
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.editor()?.len())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.editor()?.marked.clone()
    }
    fn unmark_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus.clone();
        if let Some(p) = self.editor_mut() {
            p.marked = None;
            w.notify_text_input_changed(&focus);
            cx.notify();
        }
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = self.focus.clone();
        if let Some(p) = self.editor_mut() {
            p.edit(r, text, false, None);
            w.notify_text_input_changed(&focus);
            cx.notify();
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus = self.focus.clone();
        if let Some(p) = self.editor_mut() {
            p.edit(r, text, true, selection);
            w.notify_text_input_changed(&focus);
            cx.notify();
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.editor()?.len())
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
}
