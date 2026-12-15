//! The open text channel: its decrypted messages and a box to send one.
//! Encryption happens in the core; this view only shows what it reports.
use super::ServerList;
use crate::focus::KeyboardButton as _;
use crate::prompt::{Prompt, Step};
use gpui::{
    Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, rgb, uniform_list,
};
use invid_core::{
    text::{Action, Content, Message, Threads, Write},
    voice::Command,
};

pub struct Panel {
    owner: std::sync::Arc<()>,
    files: Vec<std::path::PathBuf>,
    pub channel: String,
    pub name: String,
    pub draft: Prompt,
    selected: Option<u64>,
    naming: bool,
    origin: Option<u64>,
    mode: Write,
    confirm: Option<u64>,
    pending: Option<(u64, zeroize::Zeroizing<String>)>,
    /// While finding in loaded history the editor holds only the local query.
    saved: Option<Prompt>,
    found: Option<u64>,
    scroll: gpui::UniformListScrollHandle,
    /// How many messages were shown, to follow new ones to the bottom.
    shown: usize,
    first: Option<u64>,
}

/// One message as a line of text.
pub fn line(m: &Message) -> String {
    let body = match &m.content {
        Content::Text {
            body,
            verified,
            attachments,
        } => {
            let mut text = body.replace(['\n', '\r'], " ");
            if *attachments > 0 {
                if m.filenames.is_empty() {
                    text.push_str(&format!(" · {attachments} attachment(s) not shown"));
                } else {
                    text.push_str(&format!(" · {attachments} attachment(s) · select to save"));
                }
            }
            if !verified {
                text.push_str(" · sender's device not verified");
            }
            text
        }
        Content::Waiting => "Waiting for a member to share the keys".into(),
        Content::Unreadable => "This message couldn't be opened".into(),
        Content::Unencrypted(body) => {
            format!("{} · not encrypted", body.replace(['\n', '\r'], " "))
        }
        Content::Deleted => "Message deleted".into(),
    };
    let edited = if m.edited { " · edited" } else { "" };
    let mut text = format!("{}: {body}{edited}", m.author);
    if let Some(id) = m.reply_to {
        text = format!(
            "↪ {} · {text}",
            m.quote.clone().unwrap_or_else(|| format!("#{id}"))
        );
    }
    if m.pinned {
        text.insert_str(0, "Pinned · ");
    }
    for (emoji, count, _) in &m.reactions {
        text.push_str(&format!(" · {emoji} {count}"));
    }
    text
}

fn find_next(messages: &[Message], query: &str, after: Option<u64>) -> Option<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return None;
    }
    let start = after.map_or(0, |id| messages.partition_point(|m| m.id <= id));
    (start..messages.len()).chain(0..start).find(|&i| {
        let m = &messages[i];
        let body = match &m.content {
            Content::Text { body, .. } | Content::Unencrypted(body) => body,
            _ => return false,
        };
        body.to_lowercase().contains(&query) || m.author.to_lowercase().contains(&query)
    })
}

#[derive(Clone)]
enum Choice {
    Reply,
    Edit,
    Confirm,
    Act(Action),
}
fn actions(m: &Message, manage: bool, react: bool, confirm: bool) -> Vec<(String, Choice)> {
    if matches!(m.content, Content::Deleted) {
        return vec![];
    }
    if confirm && m.mine {
        return vec![("Confirm delete".into(), Choice::Act(Action::Delete))];
    }
    let mut actions = vec![("Reply".into(), Choice::Reply)];
    if m.mine {
        if matches!(m.content, Content::Text { verified: true, .. }) {
            actions.push(("Edit".into(), Choice::Edit));
        }
        actions.push(("Delete…".into(), Choice::Confirm));
    }
    if manage {
        actions.push((
            (if m.pinned { "Unpin" } else { "Pin" }).into(),
            Choice::Act(Action::Pin(!m.pinned)),
        ));
    }
    for emoji in ["👍", "❤️", "😂"] {
        let mine = m.reactions.iter().any(|(e, _, mine)| *mine && e == emoji);
        if mine || react {
            actions.push((
                format!("{}{emoji}", if mine { "−" } else { "+" }),
                Choice::Act(Action::Reaction {
                    emoji: emoji.into(),
                    add: !mine,
                }),
            ));
        }
    }
    actions
}

impl ServerList {
    fn message_action(&mut self, id: u64, choice: Choice, cx: &mut Context<Self>) {
        let Some(p) = &mut self.text else { return };
        if p.naming
            || p.selected != Some(id)
            || p.pending.is_some()
            || p.saved.is_some()
            || self.text_view.channel.as_ref() != Some(&p.channel)
        {
            return;
        }
        let Some(m) = self.text_view.messages.iter().find(|m| m.id == id) else {
            return;
        };
        let channel = p.channel.clone();
        match choice {
            Choice::Confirm => p.confirm = Some(id),
            Choice::Reply => {
                p.mode = Write::Reply(id);
                p.selected = None;
            }
            Choice::Edit => {
                if let Content::Text {
                    body,
                    verified: true,
                    ..
                } = &m.content
                    && m.mine
                    && p.draft.value.is_empty()
                    && !body.chars().any(char::is_control)
                {
                    p.mode = Write::Edit(id);
                    p.draft.edit(None, body, false, None);
                    p.selected = None;
                }
            }
            Choice::Act(action) => {
                p.selected = None;
                p.confirm = None;
                self.say(Command::ActText(channel, id, action), cx);
            }
        }
        cx.notify();
    }

    pub(super) fn open_text(&mut self, channel: String, name: String, cx: &mut Context<Self>) {
        if self.text.as_ref().is_some_and(|t| t.channel == channel) {
            return;
        }
        self.text = Some(Panel {
            owner: Default::default(),
            files: Vec::new(),
            channel: channel.clone(),
            name,
            draft: Prompt::new(Step::Message),
            selected: None,
            naming: false,
            origin: None,
            mode: Write::New,
            confirm: None,
            pending: None,
            scroll: gpui::UniformListScrollHandle::new(),
            saved: None,
            found: None,
            shown: 0,
            first: None,
        });
        self.say(Command::OpenText(channel), cx);
    }

    fn choose_files(&mut self, owner: std::sync::Arc<()>, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Choose up to four images, videos or sounds".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                if let Some(p) = &mut v.text
                    && std::sync::Arc::ptr_eq(&p.owner, &owner)
                    && p.pending.is_none()
                    && !p.naming
                    && p.saved.is_none()
                    && !matches!(p.mode, Write::Edit(_))
                {
                    p.files = paths;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn save_media(
        &mut self,
        owner: std::sync::Arc<()>,
        id: u64,
        index: usize,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = dirs::download_dir()
            .filter(|d| d.is_dir())
            .or_else(dirs::home_dir)
        else {
            return;
        };
        let dialog = cx.prompt_for_new_path(&dir, Some(name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = dialog.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                if let Some(p) = &v.text
                    && std::sync::Arc::ptr_eq(&p.owner, &owner)
                {
                    v.say(
                        Command::SaveAttachment(p.channel.clone(), id, index, path),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn send_text(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.text else { return };
        if panel.saved.is_some() {
            if !panel.draft.composing() && self.text_view.channel.as_ref() == Some(&panel.channel) {
                let messages = &self.text_view.messages;
                let at = find_next(messages, &panel.draft.value, panel.found);
                panel.found = at.map(|i| messages[i].id);
                if let Some(i) = at {
                    panel.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center);
                }
                cx.notify();
            }
            return;
        }
        if self
            .text_view
            .thread
            .as_ref()
            .is_some_and(|t| t.locked && !self.text_view.can_manage)
            || panel.files.len() > 4
            || (!panel.files.is_empty() && !self.text_view.can_attach)
            || panel.draft.composing()
            || (panel.draft.value.trim().is_empty() && panel.files.is_empty())
            || self.text_view.sending
        {
            return;
        }
        let body = panel.draft.value.to_string();
        let channel = panel.channel.clone();
        if panel.naming {
            if body.chars().count() <= 100
                && self.text_view.channel.as_ref() == Some(&channel)
                && self.text_view.can_create
                && self.remote.as_ref().is_some_and(|r| {
                    r.try_voice(Command::Threads(
                        channel,
                        Threads::Create(body, panel.origin),
                    ))
                })
            {
                panel.draft = Prompt::new(Step::Message);
                panel.naming = false;
                panel.origin = None;
                cx.notify();
            }
            return;
        }
        if panel.pending.is_none()
            && self.text_view.channel.as_ref() == Some(&channel)
            && self.remote.as_ref().is_some_and(|r| {
                r.try_voice(if panel.files.is_empty() {
                    Command::WriteText(channel, body, panel.mode)
                } else {
                    Command::Attach(channel, body, panel.mode, panel.files.clone())
                })
            })
        {
            panel.pending = Some((self.text_view.completed, panel.draft.value.clone()));
            cx.notify();
        }
    }

    /// Keys for the message box. Returns whether the key was taken.
    pub(super) fn text_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(panel) = &mut self.text else {
            return false;
        };
        if panel.draft.composing() {
            return true;
        }
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" if panel.naming => {
                panel.naming = false;
                panel.origin = None;
                panel.draft = Prompt::new(Step::Message);
            }
            "escape" if panel.selected.is_some() => {
                panel.selected = None;
                panel.confirm = None;
            }
            "escape"
                if panel.mode != Write::New && panel.saved.is_none() && panel.pending.is_none() =>
            {
                if matches!(panel.mode, Write::Edit(_)) {
                    panel.draft = Prompt::new(Step::Message);
                }
                panel.mode = Write::New;
            }
            "f" if !panel.naming
                && key.modifiers.control
                && !event.is_held
                && panel.pending.is_none() =>
            {
                if panel.saved.is_none() {
                    panel.saved = Some(std::mem::replace(
                        &mut panel.draft,
                        Prompt::new(Step::Message),
                    ));
                }
                panel.draft.select_all();
            }
            "escape" if panel.saved.is_some() => {
                if let Some(draft) = panel.saved.take() {
                    panel.draft = draft;
                }
                panel.found = None;
            }
            "pageup" if !event.is_held => {
                let channel = panel.channel.clone();
                self.say(Command::OlderText(channel), cx);
            }
            "enter" if !event.is_held && !key.modifiers.control => self.send_text(cx),
            "backspace" => panel.draft.backspace(),
            "escape" => self.text = None,
            "a" if key.modifiers.control => panel.draft.select_all(),
            "v" if key.modifiers.control => {
                if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    panel
                        .draft
                        .edit(None, &value.replace(['\n', '\r'], " "), false, None);
                }
            }
            // Other shortcuts (mute, deafen) still apply; typing arrives as input.
            _ => return !key.modifiers.control,
        }
        cx.notify();
        true
    }

    /// The panel, when a text channel is open.
    pub(super) fn text_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let panel = self.text.as_mut()?;
        let view = &self.text_view;
        let current = view.channel.as_deref() == Some(panel.channel.as_str());
        if let Some((serial, body)) = &panel.pending
            && (!current || *serial != view.completed)
        {
            if current && view.write_ok {
                panel.files.clear();
                if panel.draft.value == *body {
                    panel.draft = Prompt::new(Step::Message);
                }
                panel.mode = Write::New;
            }
            panel.pending = None;
        }
        let count = if current { view.messages.len() } else { 0 };
        let first = view.messages.first().filter(|_| current).map(|m| m.id);
        if count > 0 && count != panel.shown {
            if let Some(old) = panel.first
                && first != Some(old)
                && let Ok(added) = view.messages.binary_search_by_key(&old, |m| m.id)
            {
                let top = {
                    let state = panel.scroll.0.borrow();
                    state
                        .last_item_size
                        .filter(|s| s.item.height > gpui::px(0.))
                        .map_or(0, |s| {
                            (-state.base_handle.offset().y / s.item.height) as usize
                        })
                };
                panel
                    .scroll
                    .scroll_to_item_strict((top + added).min(count - 1), gpui::ScrollStrategy::Top);
            } else if panel.shown == 0 || panel.scroll.is_scrolled_to_end() != Some(false) {
                panel
                    .scroll
                    .scroll_to_item(count - 1, gpui::ScrollStrategy::Bottom);
            }
        }
        panel.first = first;
        let channel = panel.channel.clone();
        let read_channel = channel.clone();
        let pin_channel = channel.clone();
        let pins = view.pins.as_ref().filter(|_| current);
        let show = pins.is_none();
        let unread = view
            .messages
            .last()
            .filter(|m| current && m.id > view.last_read)
            .map(|m| m.id);
        panel.shown = count;
        let selected = panel.selected;
        let mut buttons = Vec::new();
        let owner = panel.owner.clone();
        let can_pick = current
            && view.can_attach
            && panel.pending.is_none()
            && panel.saved.is_none()
            && !matches!(panel.mode, Write::Edit(_))
            && !panel.naming;
        if current
            && (view.can_attach || !panel.files.is_empty())
            && panel.pending.is_none()
            && panel.saved.is_none()
            && !matches!(panel.mode, Write::Edit(_))
            && !panel.naming
        {
            if can_pick {
                let ticket = owner.clone();
                buttons.push(
                    div()
                        .id(("attach", 0usize))
                        .cursor_pointer()
                        .text_sm()
                        .child(if panel.files.is_empty() {
                            "Attach media"
                        } else {
                            "Replace files"
                        })
                        .keyboard_button()
                        .aria_label(if panel.files.is_empty() {
                            "Attach media"
                        } else {
                            "Replace files"
                        })
                        .on_click(
                            cx.listener(move |v, _, _, cx| v.choose_files(ticket.clone(), cx)),
                        ),
                );
            }
            if !panel.files.is_empty() {
                let labels = panel
                    .files
                    .iter()
                    .filter_map(|path| path.file_name()?.to_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                buttons.push(
                    div()
                        .id(("clear-files", 0usize))
                        .cursor_pointer()
                        .text_sm()
                        .child(format!("Remove · {labels}"))
                        .keyboard_button()
                        .aria_label("Remove attachments")
                        .on_click(cx.listener(|v, _, _, cx| {
                            if let Some(panel) = &mut v.text
                                && panel.pending.is_none()
                            {
                                panel.files.clear();
                                cx.notify();
                            }
                        })),
                );
            }
        }
        if let Some(m) = view.messages.iter().find(|m| Some(m.id) == selected)
            && current
            && panel.pending.is_none()
            && panel.saved.is_none()
        {
            let id = m.id;
            if !view.saving {
                for (index, name) in m.filenames.iter().cloned().enumerate() {
                    let ticket = owner.clone();
                    buttons.push(
                        div()
                            .id(("save-media", index))
                            .cursor_pointer()
                            .text_sm()
                            .child(format!("Save {} · {name}", index + 1))
                            .keyboard_button()
                            .aria_label(format!("Save attachment {}", index + 1))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.save_media(ticket.clone(), id, index, &name, cx)
                            })),
                    );
                }
            }
            for (i, (label, choice)) in actions(
                m,
                view.can_manage,
                view.can_react,
                panel.confirm == Some(id),
            )
            .into_iter()
            .enumerate()
            {
                if matches!(choice, Choice::Edit)
                    && (!panel.files.is_empty()
                        || !panel.draft.value.is_empty()
                        || matches!(&m.content,Content::Text{body,..} if body.chars().any(char::is_control)))
                {
                    continue;
                }
                buttons.push(
                    div()
                        .id(("text-action", i))
                        .cursor_pointer()
                        .text_sm()
                        .child(label.clone())
                        .keyboard_button()
                        .aria_label(label)
                        .on_click(
                            cx.listener(move |v, _, _, cx| {
                                v.message_action(id, choice.clone(), cx)
                            }),
                        ),
                );
            }
        }
        let mode = match panel.mode {
            Write::New => None,
            Write::Reply(id) => Some(format!("Reply to #{id} · Esc cancels")),
            Write::Edit(id) => Some(format!("Editing #{id} · Esc cancels")),
        };
        let found = panel.found;
        let searching = panel.saved.is_some();
        let mut choices = Vec::new();
        if !panel.naming
            && !searching
            && let Some((range, prefix)) = panel.draft.mention()
        {
            for member in self
                .members
                .iter()
                .filter(|m| m.username.to_lowercase().starts_with(&prefix))
                .take(5)
            {
                let target = member.id;
                let replace = range.clone();
                let here = channel.clone();
                choices.push(
                    div()
                        .id(("mention", target))
                        .text_sm()
                        .cursor_pointer()
                        .child(format!("@{}", member.username))
                        .keyboard_button()
                        .aria_label(format!("Mention {}", member.username))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(p) = v
                                .text
                                .as_mut()
                                .filter(|p| p.channel == here && p.saved.is_none())
                                && p.draft.mention().is_some_and(|(r, _)| r == replace)
                            {
                                p.draft.edit(
                                    Some(replace.clone()),
                                    &format!("<@{target}> "),
                                    false,
                                    None,
                                );
                                cx.notify();
                            }
                        })),
                );
            }
        }
        let naming = panel.naming;
        let mut state = if naming {
            vec!["Thread name visible to the server · 1–100 characters · Esc cancels"]
        } else {
            vec!["End-to-end encrypted"]
        };
        if !naming {
            state.push(if searching {
                "Find in loaded messages · Esc returns to draft"
            } else {
                "Ctrl+F to find"
            });
        }
        if current && view.loading {
            state.push("loading history…");
        }
        if panel.files.len() > 4 {
            state.push("Choose up to four files");
        }
        if current && !panel.files.is_empty() && !view.can_attach {
            state.push("Remove attachments to send here");
        }
        if current && view.saving {
            state.push("saving attachment…");
        }
        if current && view.sending {
            state.push("sending…");
        }
        if current && view.operator_reads {
            state.push("history on this server can be read by its operator");
        }
        let navigate = panel.files.is_empty()
            && panel.draft.value.is_empty()
            && panel.pending.is_none()
            && !naming
            && !searching
            && panel.mode == Write::New;
        let mut thread_bar = div().flex().flex_wrap().gap_3().text_sm();
        if current && view.parent.is_none() && !naming {
            let mut ops = vec![
                ("Threads", Threads::List(false)),
                ("Archived threads", Threads::List(true)),
            ];
            if view.threads.is_some() {
                ops.push(("Hide threads", Threads::Hide));
            }
            for (i, (label, action)) in ops.into_iter().enumerate() {
                let here = channel.clone();
                thread_bar = thread_bar.child(
                    div()
                        .id(("threads", i))
                        .cursor_pointer()
                        .child(label)
                        .keyboard_button()
                        .aria_label(label)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.say(Command::Threads(here.clone(), action.clone()), cx);
                        })),
                );
            }
            let origin = selected.filter(|id| {
                view.messages
                    .iter()
                    .any(|m| m.id == *id && !matches!(m.content, Content::Deleted))
            });
            if navigate && view.can_create {
                thread_bar = thread_bar.child(
                    div()
                        .id("new-thread")
                        .cursor_pointer()
                        .child(if origin.is_some() {
                            "Start thread on message"
                        } else {
                            "New thread"
                        })
                        .keyboard_button()
                        .aria_label(if origin.is_some() {
                            "Start thread on message"
                        } else {
                            "New thread"
                        })
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(p) = &mut v.text
                                && p.draft.value.is_empty()
                                && p.saved.is_none()
                                && p.pending.is_none()
                            {
                                p.naming = true;
                                p.origin = origin;
                                p.selected = None;
                                cx.notify();
                            }
                        })),
                );
            }
        }
        if let Some(thread) = view.thread.as_ref().filter(|_| current) {
            if thread.locked {
                state.push(if view.can_manage {
                    "Locked"
                } else {
                    "Locked · only moderators may post"
                });
            }
            if thread.archived {
                state.push("Archived · posting reopens this thread");
            }
            let mut changes = Vec::new();
            if view.can_manage || (view.started_thread && !thread.locked) {
                changes.push((
                    if thread.archived {
                        "Unarchive"
                    } else {
                        "Archive"
                    },
                    Threads::Archive(!thread.archived),
                ));
            }
            if view.can_manage {
                changes.push((
                    if thread.locked { "Unlock" } else { "Lock" },
                    Threads::Lock(!thread.locked),
                ));
            }
            for (i, (label, action)) in changes.into_iter().enumerate() {
                let id = channel.clone();
                thread_bar = thread_bar.child(
                    div()
                        .id(("thread-action", i))
                        .cursor_pointer()
                        .child(label)
                        .keyboard_button()
                        .aria_label(label)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.say(Command::Threads(id.clone(), action.clone()), cx);
                        })),
                );
            }
            if navigate
                && let Some((parent, title)) = self.channels.iter().find_map(|row| match row {
                    super::Row::Text { id, name, .. } | super::Row::Voice { id, name, .. }
                        if *id == thread.parent_id =>
                    {
                        Some((id.clone(), name.clone()))
                    }
                    _ => None,
                })
            {
                thread_bar = thread_bar.child(
                    div()
                        .id("back-channel")
                        .cursor_pointer()
                        .child(format!("Back to {title}"))
                        .keyboard_button()
                        .aria_label(format!("Back to {title}"))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if v.text.as_ref().is_some_and(|p| {
                                p.draft.value.is_empty() && p.saved.is_none() && p.pending.is_none()
                            }) {
                                v.open_text(parent.clone(), title.clone(), cx);
                            }
                        })),
                );
            }
        }
        let listed = view.threads.as_ref().filter(|_| current && !naming);
        let notice = view.notice.clone().filter(|_| current);
        let handle = cx.entity();
        let focus = self.focus.clone();
        Some(
            div()
                .id("channel-text-panel")
                .flex()
                .flex_col()
                .gap_2()
                .flex_1()
                .when(can_pick, |d| {
                    d.aria_label("Drop channel attachments here")
                        .on_drop(cx.listener(|v, drop: &gpui::ExternalPaths, _, cx| {
                            if let Some(p) = &mut v.text
                                && p.pending.is_none()
                                && p.saved.is_none()
                                && !p.naming
                                && !matches!(p.mode, Write::Edit(_))
                            {
                                p.files = drop.paths().to_vec();
                                cx.notify();
                            }
                        }))
                })
                .child(div().text_sm().text_color(rgb(0xc3c3cb)).child(format!(
                    "# {} · {} · Esc closes",
                    panel.name,
                    state.join(" · ")
                )))
                .child(thread_bar)
                .when_some(listed, |p, list| {
                    p.child(
                        div()
                            .id("thread-list")
                            .max_h(gpui::px(144.))
                            .overflow_y_scroll()
                            .text_sm()
                            .bg(rgb(0x24242a))
                            .child(if !navigate {
                                "Finish the draft before switching"
                            } else if view.archived {
                                "Archived threads"
                            } else {
                                "Open threads"
                            })
                            .when(list.is_empty(), |d| d.child(" · None"))
                            .children(list.iter().enumerate().map(|(i, t)| {
                                let id = t.id.clone();
                                let name = t.name.clone();
                                let label = format!(
                                    "{} · {} messages{}{}",
                                    name,
                                    t.count,
                                    if t.locked { " · locked" } else { "" },
                                    t.origin_id
                                        .map(|n| format!(" · from #{n}"))
                                        .unwrap_or_default()
                                );
                                div().id(("open-thread", i)).p_1().child(label).when(
                                    navigate,
                                    |d| {
                                        d.cursor_pointer()
                                            .keyboard_button()
                                            .aria_label(format!("Open thread {name}"))
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                if v.text.as_ref().is_some_and(|p| {
                                                    p.draft.value.is_empty()
                                                        && p.saved.is_none()
                                                        && p.pending.is_none()
                                                }) {
                                                    v.open_text(id.clone(), name.clone(), cx);
                                                }
                                            }))
                                    },
                                )
                            })),
                    )
                })
                .when(current, |p| {
                    p.child(
                        div()
                            .id("pins")
                            .text_sm()
                            .cursor_pointer()
                            .child(if show { "Show pins" } else { "Hide pins" })
                            .keyboard_button()
                            .aria_label(if show { "Show pins" } else { "Hide pins" })
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.say(Command::TextPins(pin_channel.clone(), show), cx)
                            })),
                    )
                })
                .when_some(pins, |p, pins| {
                    p.child(
                        div()
                            .id("pinned-list")
                            .max_h(gpui::px(128.))
                            .overflow_y_scroll()
                            .bg(rgb(0x24242a))
                            .text_sm()
                            .when(pins.is_empty(), |d| d.child("No pinned messages"))
                            .children(pins.iter().map(|m| div().p_1().child(line(m)))),
                    )
                })
                .when(current && view.has_before && !view.loading, |p| {
                    p.child(
                        div()
                            .id("older-text")
                            .cursor_pointer()
                            .text_sm()
                            .child("Load older messages · Page Up")
                            .keyboard_button()
                            .aria_label("Load older messages")
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.say(Command::OlderText(channel.clone()), cx)
                            })),
                    )
                })
                .when_some(unread, |p, id| {
                    p.child(
                        div()
                            .id("read-text")
                            .cursor_pointer()
                            .text_sm()
                            .child("Mark channel as read")
                            .keyboard_button()
                            .aria_label("Mark channel as read")
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.say(Command::MarkRead(read_channel.clone(), id), cx)
                            })),
                    )
                })
                .when_some(notice, |p, notice| p.child(div().text_sm().child(notice)))
                .child(
                    uniform_list(
                        "text-messages",
                        count,
                        cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                            let messages = view.text_view.messages.clone();
                            range
                                .filter_map(|i| messages.get(i))
                                .map(|m| {
                                    let id = m.id;
                                    div()
                                        .id(("channel-message", id))
                                        .cursor_pointer()
                                        .keyboard_button()
                                        .aria_label(format!("Select message from {}", m.author))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            if let Some(p) = &mut v.text
                                                && p.saved.is_none()
                                                && p.mode == Write::New
                                            {
                                                p.confirm = None;
                                                p.selected = (p.selected != Some(id)).then_some(id);
                                                cx.notify();
                                            }
                                        }))
                                        .h_8()
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(rgb(match m.content {
                                            Content::Text { .. } => 0xf4f4f5,
                                            _ => 0xc3c3cb,
                                        }))
                                        .when(found == Some(m.id) || selected == Some(m.id), |d| {
                                            d.bg(rgb(0x454563))
                                        })
                                        .child(line(m))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(&panel.scroll)
                    .flex_1(),
                )
                .when(!buttons.is_empty(), |d| {
                    d.child(div().flex().gap_2().flex_wrap().children(buttons))
                })
                .when_some(mode, |d, label| d.child(div().text_sm().child(label)))
                .when(!choices.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap_2().children(choices))
                })
                .child(
                    div()
                        .id("channel-text-input")
                        .aria_label(if naming {
                            "Thread name"
                        } else if searching {
                            "Search messages"
                        } else {
                            "Channel message"
                        })
                        .relative()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .border_2()
                        .border_color(rgb(0x9bbafa))
                        .p_2()
                        .child(self.spelling.field(&panel.draft, !searching && !naming, cx))
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |bounds, _, w: &mut Window, cx| {
                                    w.handle_input(
                                        &focus,
                                        gpui::ElementInputHandler::new(bounds, handle),
                                        cx,
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
                .child(
                    self.spelling
                        .controls(&panel.draft, !searching && !naming, cx),
                )
                .child(
                    div()
                        .id("send-text")
                        .cursor_pointer()
                        .text_sm()
                        .keyboard_button()
                        .aria_label(if naming {
                            "Create thread"
                        } else if searching {
                            "Find next"
                        } else {
                            "Send message"
                        })
                        .on_click(cx.listener(|v, _, _, cx| v.send_text(cx)))
                        .child(if naming {
                            "Create thread · Enter"
                        } else if searching {
                            "Find next · Enter"
                        } else {
                            "Send · Enter"
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mention_picker_replaces_only_the_token_after_unicode() {
        let mut draft = Prompt::new(Step::Message);
        draft.edit(None, "🎧 hi @Sa", false, None);
        let (range, query) = draft.mention().unwrap();
        assert_eq!(query, "sa");
        draft.edit(Some(range), "<@42> ", false, None);
        assert_eq!(&**draft.value, "🎧 hi <@42> ");
        draft.edit(None, "email@site", false, None);
        assert!(draft.mention().is_none());
    }
    #[test]
    fn local_find_wraps_and_skips_deleted_messages() {
        let rows: Vec<_> = (1..=3)
            .map(|id| Message {
                id,
                author_id: 4,
                author_avatar: None,
                author: "sam".into(),
                created_at: 1,
                edited: false,
                mine: false,
                reply_to: None,
                quote: None,
                filenames: vec![],
                pinned: false,
                reactions: vec![],
                reactors: vec![],
                attachments: vec![],
                content: if id == 2 {
                    Content::Deleted
                } else {
                    Content::Text {
                        body: "Café".into(),
                        verified: true,
                        attachments: 0,
                    }
                },
            })
            .collect();
        assert_eq!(find_next(&rows, "CAFÉ", None), Some(0));
        assert_eq!(find_next(&rows, "sam", Some(1)), Some(2));
        assert_eq!(find_next(&rows, "sam", Some(3)), Some(0));
        assert_eq!(find_next(&rows, "missing", None), None);
    }
    #[test]
    fn lines_say_what_could_not_be_read() {
        let mut m = Message {
            id: 1,
            author: "sam".into(),
            author_id: 2,
            author_avatar: None,
            created_at: 0,
            edited: false,
            mine: false,
            reply_to: None,
            quote: None,
            filenames: vec![],
            pinned: false,
            reactions: vec![],
            reactors: vec![],
            attachments: vec![],
            content: Content::Text {
                body: "hi\nthere".into(),
                verified: true,
                attachments: 0,
            },
        };
        assert_eq!(line(&m), "sam: hi there");
        m.content = Content::Text {
            body: "x".into(),
            verified: false,
            attachments: 1,
        };
        assert_eq!(
            line(&m),
            "sam: x · 1 attachment(s) not shown · sender's device not verified"
        );
        m.content = Content::Waiting;
        m.edited = true;
        assert_eq!(
            line(&m),
            "sam: Waiting for a member to share the keys · edited"
        );
    }
}
