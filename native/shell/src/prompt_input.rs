//! The legacy panel's single text entry: which prompt or draft has the
//! keyboard, and the GPUI input handler that edits it under `prompt`'s rules.
use super::ServerList;
use crate::prompt::{Prompt, Step};
use gpui::{Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window};
use invid_core::AddError;
use std::ops::Range;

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
        let address = match &p.step {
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
            Step::Name(address) => address.clone(),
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
        let text = self.editor()?.text_for_range(&r)?;
        *actual = Some(r);
        Some(text)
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
