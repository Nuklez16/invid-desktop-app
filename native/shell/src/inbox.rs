//! Direct messages and friends from Invid.au, in place of the server list
//! while open (Ctrl+I, or the Inbox button). Conversations: Up/Down, Enter
//! opens, Tab for people, Alt+F filter, Alt+P/M/A pin, mute, archive. In a
//! thread: type and Enter sends; Up/Down choose a message, Alt+E edits your
//! own, Delete removes it, Alt+1 to Alt+9 react, Page Up loads older; Escape
//! goes back. People: Enter messages a friend or accepts a request, Delete
//! declines it, Alt+B blocks.
//!
//! The core validates everything shown here. Text is drawn as plain text.
mod compose;
mod photos;
use super::ServerList;
use crate::focus::KeyboardButton as _;
use crate::prompt::{Prompt, Step};
use compose::Compose;
use gpui::{
    Context, IntoElement, ParentElement, Styled, Task, Window, div, prelude::*, rgb, uniform_list,
};
use invid_core::inbox::{
    Change, Conversation, Error, Filter, Inbox, Kind, MAX_PAGES, Message, People, Person, Presence,
    Thread,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pane {
    #[default]
    Conversations,
    People,
}

/// A question answered with Enter or Escape.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Confirm {
    Delete(u64),
    Block(u64, String),
}

pub struct Open {
    pub id: String,
    pub name: String,
    /// What the website last said about the conversation.
    pub thread: Option<Thread>,
    /// Oldest first: the polled newest page and any older pages loaded.
    pub messages: Vec<Message>,
    pub has_more: bool,
    pub draft: Prompt,
    /// The chosen message, by position.
    pub chosen: Option<usize>,
    /// The message being edited in the box.
    pub editing: Option<u64>,
    reply: Option<u64>,
    photos: photos::Attachments,
    scroll: gpui::UniformListScrollHandle,
    shown: usize,
    loading_older: bool,
    _poll: Task<()>,
}

pub struct State {
    pub open: bool,
    gone: bool,
    emoji: bool,
    sending: Option<Arc<()>>,
    send_job: Option<Task<()>>,
    core: Option<Inbox>,
    me: Option<u64>,
    pub pane: Pane,
    pub filter: Filter,
    pub rows: Vec<Conversation>,
    pub has_more: bool,
    pages: Arc<AtomicU32>,
    pub row: Option<usize>,
    pub people: People,
    pub person: Option<usize>,
    pub thread: Option<Open>,
    compose: Option<Compose>,
    pub confirm: Option<Confirm>,
    pub status: String,
    list_scroll: gpui::UniformListScrollHandle,
    people_scroll: gpui::UniformListScrollHandle,
    list_poll: Option<Task<()>>,
    people_poll: Option<Task<()>>,
    /// Whether the open thread is marked read as it refreshes.
    reading: Arc<AtomicBool>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: false,
            gone: false,
            emoji: false,
            sending: None,
            send_job: None,
            core: None,
            me: None,
            pane: Pane::default(),
            filter: Filter::All,
            rows: Vec::new(),
            has_more: false,
            pages: Arc::new(AtomicU32::new(1)),
            row: None,
            people: People::default(),
            person: None,
            thread: None,
            compose: None,
            confirm: None,
            status: String::new(),
            list_scroll: Default::default(),
            people_scroll: Default::default(),
            list_poll: None,
            people_poll: None,
            reading: Arc::new(AtomicBool::new(true)),
        }
    }
}

impl State {
    /// The box typed into while the inbox is open.
    pub fn editor(&self) -> Option<&Prompt> {
        if !self.open || self.sending.is_some() {
            return None;
        }
        match &self.compose {
            Some(c) => Some(c.editor()),
            None => self
                .thread
                .as_ref()
                .filter(|t| t.photos.gallery.is_none())
                .map(|t| &t.draft),
        }
    }
    pub fn editor_mut(&mut self) -> Option<&mut Prompt> {
        if !self.open || self.sending.is_some() {
            return None;
        }
        match &mut self.compose {
            Some(c) => Some(c.editor_mut()),
            None => self
                .thread
                .as_mut()
                .filter(|t| t.photos.gallery.is_none())
                .map(|t| &mut t.draft),
        }
    }
    pub fn reading(&self, active: bool) {
        self.reading.store(active, Ordering::Relaxed);
    }

    /// Unread messages across the conversations shown.
    pub fn unread(&self) -> u64 {
        self.rows.iter().map(|c| u64::from(c.unread)).sum()
    }
    /// Close the inbox. The conversation list keeps refreshing so the
    /// header's unread count stays current; everything else stops.
    fn close(&mut self) {
        self.open = false;
        self.gone = false;
        self.emoji = false;
        self.sending = None;
        self.send_job = None;
        self.people_poll = None;
        self.thread = None;
        self.compose = None;
        self.confirm = None;
    }
    /// Stop every refresh and forget what was shown.
    fn stop(&mut self) {
        self.close();
        self.list_poll = None;
        self.rows.clear();
        self.people = People::default();
        self.row = None;
        self.person = None;
        self.me = None;
    }
}

/// What a person is told when something fails.
pub fn say(error: Error) -> &'static str {
    match error {
        Error::SignedOut => "Sign in to Invid.au to see your messages · Ctrl+L",
        Error::Gone => "This conversation no longer exists or you no longer have access.",
        Error::Network => "Cannot reach Invid.au · retrying",
        Error::Invalid => "Invid.au sent something this app cannot show",
        Error::Rejected => "That cannot be sent",
        Error::Storage => "Cannot open the protected account",
        Error::Cancelled => "Cancelled",
    }
}

/// Moving a choice through `len` rows with Up, Down, Home and End.
pub fn step(current: Option<usize>, len: usize, key: &str) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match key {
        "up" => current.map_or(last, |i| i.saturating_sub(1)),
        "down" => current.map_or(0, |i| (i + 1).min(last)),
        "home" => 0,
        "end" => last,
        _ => return current,
    })
}

/// How long ago, briefly.
pub fn ago(at: i64, now: i64) -> String {
    let s = (now - at).max(0);
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn presence(p: Option<Presence>) -> &'static str {
    match p {
        Some(Presence::Online) => "● ",
        Some(Presence::Idle) => "◐ ",
        _ => "",
    }
}

/// A conversation as one line.
pub fn row_label(c: &Conversation, now: i64) -> String {
    let mut parts = vec![format!(
        "{}{}",
        presence(c.presence),
        if c.name.trim().is_empty() {
            "Conversation"
        } else {
            c.name.trim()
        }
    )];
    if c.unread > 0 {
        parts.push(format!("{} unread", c.unread));
    }
    if c.mention {
        parts.push("@ mention".into());
    }
    if c.pinned {
        parts.push("pinned".into());
    }
    if c.muted {
        parts.push("muted".into());
    }
    if c.archived {
        parts.push("archived".into());
    }
    if let Some(text) = &c.last_message {
        let who = match (&c.last_sender, c.last_system, c.kind) {
            (_, true, _) | (None, _, _) => String::new(),
            (Some(name), _, Kind::Group) => format!("{name}: "),
            _ => String::new(),
        };
        parts.push(format!("{who}{}", one_line(text)));
    }
    if let Some(at) = c.last_message_at {
        parts.push(ago(at, now));
    }
    parts.join(" · ")
}

/// A message as one line.
pub fn message_line(m: &Message, me: Option<u64>) -> String {
    if m.deleted {
        return "Message deleted".into();
    }
    if m.system {
        return one_line(&m.text);
    }
    let who = match (m.sender_id, &m.sender) {
        (Some(id), _) if Some(id) == me => "You",
        (_, Some(name)) => name.as_str(),
        _ => "Someone",
    };
    let mut line = format!("{who}: ");
    if let Some(r) = &m.reply_to {
        line.push_str(&format!(
            "↩ {}: {} · ",
            r.sender.as_deref().unwrap_or("someone"),
            if r.deleted {
                "deleted message".into()
            } else {
                one_line(&r.preview).chars().take(40).collect::<String>()
            }
        ));
    }
    line.push_str(&one_line(&m.text));
    if !m.media.is_empty() {
        line.push_str(&format!(" · {} attachment(s)", m.media.len()));
    }
    if m.edited_at.is_some() {
        line.push_str(" · edited");
    }
    for r in &m.reactions {
        let mine = me.is_some_and(|me| r.users.contains(&me));
        line.push_str(&format!(
            " · {}{}{}",
            r.emoji,
            r.count,
            if mine { "*" } else { "" }
        ));
    }
    line
}

fn can_reply(m: &Message) -> bool {
    !m.deleted && !m.system && m.sender_id.is_some()
}

fn person_label(p: &Person) -> String {
    let mut line = format!("{}{}", presence(p.presence), p.username);
    if let Some(seen) = &p.last_seen {
        line.push_str(&format!(" · {seen}"));
    }
    line
}

impl ServerList {
    pub fn start_inbox(&mut self, id: u64, cx: &mut Context<Self>) {
        self.inbox.me = Some(id);
        self.inbox
            .core
            .get_or_insert_with(|| self.discovery.inbox());
        if self.inbox.list_poll.is_none() {
            self.watch_list(cx);
        }
    }

    /// Open or close the inbox. Closing stops every refresh but the list's.
    pub(super) fn toggle_inbox(&mut self, cx: &mut Context<Self>) {
        if self.inbox.open {
            if self.inbox.sending.is_some() {
                return;
            }
            self.inbox.close();
            if self.inbox.filter != Filter::All {
                self.inbox.filter = Filter::All;
                self.inbox.rows.clear();
                self.watch_list(cx);
            }
            cx.notify();
            return;
        }
        if self.prompt.is_some() || self.settings.is_some() || self.account_busy {
            return;
        }
        self.inbox.open = true;
        if self.inbox.rows.is_empty() {
            self.inbox.status = "Loading conversations…".into();
        }
        let core = self
            .inbox
            .core
            .get_or_insert_with(|| self.discovery.inbox())
            .clone();
        let me = core.me();
        cx.spawn(async move |this, cx| {
            let me = me.await;
            let _ = this.update(cx, |view, cx| {
                view.inbox.me = me.ok().flatten().map(|u| u.id);
                cx.notify();
            });
        })
        .detach();
        if self.inbox.list_poll.is_none() {
            self.watch_list(cx);
        }
        self.watch_people(cx);
        cx.notify();
    }

    fn watch_list(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.inbox.core else { return };
        let mut poll = core.watch_list(self.inbox.filter, String::new(), self.inbox.pages.clone());
        self.inbox.list_poll = Some(cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let open = this.update(cx, |view, cx| {
                    match result {
                        Ok(page) => {
                            let chosen = view
                                .inbox
                                .row
                                .and_then(|i| view.inbox.rows.get(i))
                                .map(|c| c.id.clone());
                            view.inbox.rows = page.items;
                            crate::tray::set_unread(cx, view.inbox.unread());
                            if view.inbox.filter == Filter::All {
                                view.check_inbox_alerts(cx);
                            }
                            view.inbox.has_more = page.has_more;
                            // The choice follows its conversation as rows move.
                            view.inbox.row = chosen
                                .and_then(|id| view.inbox.rows.iter().position(|c| c.id == id))
                                .or_else(|| (!view.inbox.rows.is_empty()).then_some(0));
                            view.inbox.status = if view.inbox.rows.is_empty() {
                                "No conversations".into()
                            } else {
                                String::new()
                            };
                        }
                        Err(e) => view.inbox_failed(e, cx),
                    }
                    cx.notify();
                });
                if open.is_err() {
                    break;
                }
            }
        }));
    }

    fn watch_people(&mut self, cx: &mut Context<Self>) {
        let Some(core) = &self.inbox.core else { return };
        let mut poll = core.watch_people();
        self.inbox.people_poll = Some(cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let open = this.update(cx, |view, cx| {
                    match result {
                        Ok(people) => {
                            let len = people.friends.len() + people.requests.len();
                            view.inbox.people = people;
                            view.inbox.person = view.inbox.person.filter(|i| *i < len);
                        }
                        Err(e) => view.inbox_failed(e, cx),
                    }
                    cx.notify();
                });
                if open.is_err() {
                    break;
                }
            }
        }));
    }

    fn inbox_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        if error == Error::Gone {
            self.inbox.thread = None;
            self.inbox.confirm = None;
            self.inbox.sending = None;
            self.inbox.send_job = None;
            self.inbox.gone = true;
            self.inbox.status.clear();
            return;
        }
        self.inbox.status = say(error).into();
        if error == Error::SignedOut {
            // Nothing of the account stays on screen after it signs out.
            let open = self.inbox.open;
            self.identity.clear();
            self.alerts.clear_inbox(cx);
            self.inbox.stop();
            self.inbox.open = open;
        }
    }

    pub(super) fn open_conversation(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let Some(core) = &self.inbox.core else { return };
        self.inbox.sending = None;
        self.inbox.send_job = None;
        self.inbox.gone = false;
        self.inbox.reading(self.alerts.focused);
        let mut poll = core.watch_thread(id.clone(), self.inbox.reading.clone());
        let task = cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let open = this.update(cx, |view, cx| {
                    match result {
                        Ok(thread) => view.thread_arrived(thread),
                        Err(e) => view.inbox_failed(e, cx),
                    }
                    cx.notify();
                });
                if open.is_err() {
                    break;
                }
            }
        });
        self.inbox.thread = Some(Open {
            id,
            name,
            thread: None,
            messages: Vec::new(),
            has_more: false,
            draft: Prompt::new(Step::Inbox),
            chosen: None,
            editing: None,
            reply: None,
            photos: Default::default(),
            scroll: Default::default(),
            shown: 0,
            loading_older: false,
            _poll: task,
        });
        self.inbox.confirm = None;
        cx.notify();
    }

    fn thread_arrived(&mut self, mut thread: Thread) {
        let Some(open) = &mut self.inbox.thread else {
            return;
        };
        if thread.id != open.id {
            return;
        }
        let first = open.messages.is_empty();
        let newest = std::mem::take(&mut thread.messages);
        let chosen = open.chosen.and_then(|i| open.messages.get(i)).map(|m| m.id);
        invid_core::inbox::merge(&mut open.messages, newest);
        open.chosen = chosen.and_then(|id| open.messages.iter().position(|m| m.id == id));
        if first {
            open.has_more = thread.has_more;
        }
        if !thread.name.trim().is_empty() {
            open.name = thread.name.trim().to_owned();
        }
        if open
            .reply
            .is_some_and(|id| !open.messages.iter().any(|m| m.id == id && can_reply(m)))
        {
            open.reply = None;
        }
        open.thread = Some(thread);
        open.prune_gallery();
        // Read now: the list shows it without waiting for its refresh.
        if let Some(row) = self.inbox.rows.iter_mut().find(|c| c.id == open.id) {
            row.unread = 0;
            row.mention = false;
        }
        self.inbox.status.clear();
    }

    fn older(&mut self, cx: &mut Context<Self>) {
        let (Some(core), Some(open)) = (&self.inbox.core, &mut self.inbox.thread) else {
            return;
        };
        let Some(first) = open.messages.first().map(|m| m.id) else {
            return;
        };
        if !open.has_more || open.loading_older {
            return;
        }
        open.loading_older = true;
        let job = core.older(open.id.clone(), first);
        let id = open.id.clone();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                let Some(open) = view.inbox.thread.as_mut().filter(|t| t.id == id) else {
                    return;
                };
                open.loading_older = false;
                match result {
                    Ok(page) => {
                        let added = open.messages.len();
                        invid_core::inbox::prepend(&mut open.messages, page.messages);
                        let added = open.messages.len() - added;
                        open.chosen = open.chosen.map(|i| i + added);
                        open.has_more = page.has_more;
                        open.shown = open.messages.len();
                        open.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                    }
                    Err(e) => view.inbox_failed(e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Run a request and report how it went.
    fn inbox_do<T: 'static>(
        &mut self,
        job: impl Future<Output = Result<T, Error>> + 'static,
        done: impl FnOnce(&mut ServerList, T, &mut Context<ServerList>) + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(value) => done(view, value, cx),
                    Err(e) => view.inbox.status = say(e).into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_draft<T: 'static>(
        &mut self,
        job: impl Future<Output = Result<T, Error>> + 'static,
        done: impl FnOnce(&mut ServerList, T, &mut Context<ServerList>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let token = Arc::new(());
        self.inbox.sending = Some(token.clone());
        self.inbox.status = "Sending…".into();
        self.inbox.send_job = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                if !view
                    .inbox
                    .sending
                    .as_ref()
                    .is_some_and(|t| Arc::ptr_eq(t, &token))
                {
                    return;
                }
                view.inbox.sending = None;
                match result {
                    Err(error) => {
                        if let Some(open) = &mut view.inbox.thread
                            && open.photos.has_files()
                        {
                            open.photos.notice = match error {
                                Error::Network => {
                                    "Could not confirm the send. Press Enter to retry."
                                }
                                _ => say(error),
                            };
                        }
                        view.inbox_failed(error, cx);
                    }
                    Ok(saved) => {
                        view.inbox.status.clear();
                        view.inbox.compose = None;
                        if let Some(open) = &mut view.inbox.thread {
                            open.draft = Prompt::new(Step::Inbox);
                            open.editing = None;
                            open.reply = None;
                            open.photos.sent();
                        }
                        done(view, saved, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn reply_chosen(&mut self) {
        if self.inbox.sending.is_none()
            && let Some(open) = &mut self.inbox.thread
            && open.editing.is_none()
            && let Some(m) = open
                .chosen
                .and_then(|i| open.messages.get(i))
                .filter(|m| can_reply(m))
        {
            open.reply = Some(m.id);
        }
    }

    fn send_inbox(&mut self, cx: &mut Context<Self>) {
        if self.inbox.sending.is_some() {
            return;
        }
        let Some(core) = self.inbox.core.clone() else {
            return;
        };
        if let Some(c) = &self.inbox.compose {
            let p = &c.draft;
            if c.picking || c.recipients.is_empty() {
                return;
            }
            if p.composing() || p.value.trim().is_empty() {
                return;
            }
            let (to, text) = (c.recipients.join(", "), p.value.to_string());

            self.inbox.status = format!("Sending to {to}…");
            let job = core.compose(c.recipients.clone(), text);
            return self.submit_draft(
                job,
                move |view, (id, _), cx| {
                    view.inbox.status.clear();
                    view.inbox.pane = Pane::Conversations;
                    view.open_conversation(id, to, cx);
                },
                cx,
            );
        }
        let Some(open) = &mut self.inbox.thread else {
            return;
        };
        if open
            .thread
            .as_ref()
            .is_none_or(|t| t.blocked_either || t.account_deleted)
            || open.draft.composing()
            || open.photos.preparing()
            || (open.draft.value.trim().is_empty() && !open.photos.has_files())
        {
            return;
        }
        let text = open.draft.value.to_string();
        let id = open.id.clone();

        if let Some(message) = open.editing {
            let job = core.edit(id.clone(), message, text);
            return self.submit_draft(
                job,
                move |view, (text, at), _cx| {
                    if let Some(m) = view
                        .inbox
                        .thread
                        .as_mut()
                        .filter(|t| t.id == id)
                        .and_then(|t| t.messages.iter_mut().find(|m| m.id == message))
                    {
                        m.text = text;
                        m.edited_at = Some(at);
                    }
                },
                cx,
            );
        }
        self.inbox.status = "Sending…".into();
        let reply = open.reply;
        let job = if open.photos.has_files() {
            let Some(user) = self.inbox.me else { return };
            open.photos.notice = "Sending photos…";
            let (client_id, photos) = open.photos.outgoing(&text, reply);
            futures_util::future::Either::Left(core.send_photos(
                user,
                id.clone(),
                text,
                reply,
                client_id,
                photos,
            ))
        } else {
            futures_util::future::Either::Right(core.send(id.clone(), text, reply))
        };
        self.submit_draft(
            job,
            move |view, saved, _cx| {
                view.inbox.status.clear();
                let Some(open) = view.inbox.thread.as_mut().filter(|t| t.id == id) else {
                    return;
                };
                if !open.messages.iter().any(|m| m.id == saved.id) {
                    let at = open.messages.partition_point(|m| m.id < saved.id);
                    open.messages.insert(at, saved);
                }
            },
            cx,
        );
    }

    fn chosen_message(&self) -> Option<(String, &Message)> {
        let open = self.inbox.thread.as_ref()?;
        let m = open.messages.get(open.chosen?)?;
        Some((open.id.clone(), m))
    }

    fn react_chosen(&mut self, n: usize, cx: &mut Context<Self>) {
        let Some(core) = self.inbox.core.clone() else {
            return;
        };
        let Some(open) = &self.inbox.thread else {
            return;
        };
        let Some(emoji) = open
            .thread
            .as_ref()
            .and_then(|t| t.reactions.get(n))
            .cloned()
        else {
            return;
        };
        let target = open
            .chosen
            .and_then(|i| open.messages.get(i))
            .or_else(|| open.messages.iter().rev().find(|m| !m.system && !m.deleted));
        let Some(m) = target.filter(|m| !m.system && !m.deleted) else {
            return;
        };
        let (id, message) = (open.id.clone(), m.id);
        let job = core.react(id.clone(), message, emoji);
        self.inbox_do(
            job,
            move |view, reactions, _cx| {
                if let Some(m) = view
                    .inbox
                    .thread
                    .as_mut()
                    .filter(|t| t.id == id)
                    .and_then(|t| t.messages.iter_mut().find(|m| m.id == message))
                {
                    m.reactions = reactions;
                }
            },
            cx,
        );
    }

    /// Pin, mute or archive: the open conversation, else the chosen one.
    fn change_conversation(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(core) = self.inbox.core.clone() else {
            return;
        };
        let (id, pinned, muted, archived) = match &self.inbox.thread {
            Some(open) => match &open.thread {
                Some(t) => (open.id.clone(), t.pinned, t.muted, t.archived),
                None => return,
            },
            None => match self.inbox.row.and_then(|i| self.inbox.rows.get(i)) {
                Some(c) => (c.id.clone(), c.pinned, c.muted, c.archived),
                None => return,
            },
        };
        let change = match key {
            "p" => Change::Pin(!pinned),
            "m" => Change::Mute(!muted),
            "a" => Change::Archive(!archived),
            _ => return,
        };
        let job = core.change(id.clone(), change);
        self.inbox_do(
            job,
            move |view, (), _cx| {
                view.inbox.status = match change {
                    Change::Pin(true) => "Pinned",
                    Change::Pin(false) => "Unpinned",
                    Change::Mute(true) => "Muted",
                    Change::Mute(false) => "Unmuted",
                    Change::Archive(true) => "Archived",
                    Change::Archive(false) => "Moved back to the inbox",
                }
                .into();
                if let Some(t) = view
                    .inbox
                    .thread
                    .as_mut()
                    .filter(|t| t.id == id)
                    .and_then(|t| t.thread.as_mut())
                {
                    match change {
                        Change::Pin(v) => t.pinned = v,
                        Change::Mute(v) => t.muted = v,
                        Change::Archive(v) => t.archived = v,
                    }
                }
                if let Some(c) = view.inbox.rows.iter_mut().find(|c| c.id == id) {
                    match change {
                        Change::Pin(v) => c.pinned = v,
                        Change::Mute(v) => c.muted = v,
                        Change::Archive(v) => c.archived = v,
                    }
                }
            },
            cx,
        );
    }

    fn run_confirm(&mut self, cx: &mut Context<Self>) {
        let Some(core) = self.inbox.core.clone() else {
            return;
        };
        match self.inbox.confirm.take() {
            Some(Confirm::Delete(message)) => {
                let Some(id) = self.inbox.thread.as_ref().map(|t| t.id.clone()) else {
                    return;
                };
                let job = core.delete(id.clone(), message);
                self.inbox_do(
                    job,
                    move |view, (), _cx| {
                        if let Some(m) = view
                            .inbox
                            .thread
                            .as_mut()
                            .filter(|t| t.id == id)
                            .and_then(|t| t.messages.iter_mut().find(|m| m.id == message))
                        {
                            m.deleted = true;
                            m.text.clear();
                            m.reactions.clear();
                        }
                    },
                    cx,
                );
            }
            Some(Confirm::Block(user, name)) => {
                let job = core.block(user, true);
                self.inbox_do(
                    job,
                    move |view, (), _cx| view.inbox.status = format!("Blocked {name}"),
                    cx,
                );
            }
            None => {}
        }
    }

    fn answer_request(&mut self, index: usize, accept: bool, cx: &mut Context<Self>) {
        let Some(core) = self.inbox.core.clone() else {
            return;
        };
        let Some(request) = self.inbox.people.requests.get(index).cloned() else {
            return;
        };
        let name = request.person.username.clone();
        let job = core.answer(request, accept);
        self.inbox_do(
            job,
            move |view, (), _cx| {
                view.inbox
                    .people
                    .requests
                    .retain(|r| r.person.username != name);
                view.inbox.status = if accept {
                    format!("You and {name} are now friends")
                } else {
                    format!("Declined {name}")
                };
            },
            cx,
        );
    }

    /// Enter on a row of the People pane.
    fn choose_person(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.inbox.person else { return };
        let friends = self.inbox.people.friends.len();
        if let Some(friend) = self.inbox.people.friends.get(i) {
            self.inbox.compose = Some(Compose::new(Some(friend.username.clone())));
        } else if i - friends < self.inbox.people.requests.len() {
            self.answer_request(i - friends, true, cx);
        }
    }

    fn chosen_person(&self) -> Option<&Person> {
        let i = self.inbox.person?;
        let friends = &self.inbox.people.friends;
        friends.get(i).or_else(|| {
            self.inbox
                .people
                .requests
                .get(i.checked_sub(friends.len())?)
                .map(|r| &r.person)
        })
    }

    /// Keys while the inbox is open, and Ctrl+I to open it. Returns whether
    /// the key was taken.
    pub(super) fn inbox_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let key = &event.keystroke;
        let k = key.key.as_str();
        let (ctrl, alt) = (key.modifiers.control, key.modifiers.alt);
        if ctrl && !alt && k == "i" && !event.is_held {
            self.toggle_inbox(cx);
            return true;
        }
        if !self.inbox.open {
            return false;
        }
        if self.inbox.editor().is_some_and(Prompt::composing) {
            return true;
        }
        if self.inbox_key_inner(event, k, ctrl, alt, cx) {
            cx.notify();
            return true;
        }
        // Only the window's own shortcuts pass through: voice, sign-in and
        // saved servers. Nothing reaches the hidden server list or channel.
        !(ctrl && matches!(k, "m" | "d" | "h" | "l" | "o" | "y" | "n"))
    }

    fn inbox_key_inner(
        &mut self,
        event: &gpui::KeyDownEvent,
        k: &str,
        ctrl: bool,
        alt: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let fresh = !event.is_held;
        if self.inbox.sending.is_some() {
            return !ctrl;
        }
        if self.inbox.gone {
            if k == "escape" {
                self.inbox.gone = false;
            }
            return !ctrl;
        }
        if self
            .inbox
            .thread
            .as_ref()
            .is_some_and(|open| open.photos.gallery.is_some())
        {
            match k {
                "escape" => self.close_inbox_gallery(cx),
                "left" => self.move_inbox_gallery(false, cx),
                "right" => self.move_inbox_gallery(true, cx),
                _ => return !ctrl,
            }
            return true;
        }
        if self.inbox.confirm.is_some() {
            match k {
                "enter" if fresh => self.run_confirm(cx),
                "escape" => self.inbox.confirm = None,
                _ => {}
            }
            return true;
        }
        // Typing into the message box, the thread's or a new conversation's.
        if let Some(p) = self.inbox.editor_mut() {
            match k {
                "enter" if event.keystroke.modifiers.shift => {
                    p.edit(None, "\n", false, None);
                    return true;
                }
                "backspace" => {
                    p.backspace();
                    return true;
                }
                "a" if ctrl => {
                    p.select_all();
                    return true;
                }
                "v" if ctrl => {
                    if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        p.edit(
                            None,
                            &value.replace("\r\n", "\n").replace('\r', "\n"),
                            false,
                            None,
                        );
                    }
                    return true;
                }
                _ => {}
            }
        }
        if self.inbox.compose.is_some() {
            return self.compose_key(k, fresh, cx) || !ctrl;
        }
        if alt && !ctrl && matches!(k, "p" | "m" | "a") && fresh {
            if self.inbox.pane == Pane::Conversations {
                self.change_conversation(k, cx);
            }
            return true;
        }
        if self.inbox.thread.is_some() {
            return self.thread_key(k, ctrl, alt, fresh, cx);
        }
        if ctrl {
            // Sign in, sign out and voice shortcuts still apply.
            return false;
        }
        match (self.inbox.pane, k) {
            (_, "n") if alt && fresh => self.inbox.compose = Some(Compose::new(None)),
            (_, "escape") => self.toggle_inbox(cx),
            (_, "tab") => {
                self.inbox.pane = match self.inbox.pane {
                    Pane::Conversations => Pane::People,
                    Pane::People => Pane::Conversations,
                }
            }
            (Pane::Conversations, "f") if alt && fresh => {
                self.inbox.filter = match self.inbox.filter {
                    Filter::All => Filter::Unread,
                    Filter::Unread => Filter::Groups,
                    Filter::Groups => Filter::Archived,
                    Filter::Archived => Filter::All,
                };
                self.inbox.rows.clear();
                self.inbox.row = None;
                self.inbox.pages.store(1, Ordering::Relaxed);
                self.watch_list(cx);
            }
            (Pane::Conversations, "up" | "down" | "home" | "end") => {
                self.inbox.row = step(self.inbox.row, self.inbox.rows.len(), k);
                if let Some(i) = self.inbox.row {
                    self.inbox
                        .list_scroll
                        .scroll_to_item(i, gpui::ScrollStrategy::Nearest);
                    // At the bottom: ask for the next page.
                    let pages = self.inbox.pages.load(Ordering::Relaxed);
                    if i + 1 == self.inbox.rows.len() && self.inbox.has_more && pages < MAX_PAGES {
                        self.inbox.pages.store(pages + 1, Ordering::Relaxed);
                        self.watch_list(cx);
                    }
                }
            }
            (Pane::Conversations, "enter") if fresh => {
                if let Some(c) = self.inbox.row.and_then(|i| self.inbox.rows.get(i)) {
                    let (id, name) = (c.id.clone(), c.name.clone());
                    self.open_conversation(id, name, cx);
                }
            }
            (Pane::People, "up" | "down" | "home" | "end") => {
                let len = self.inbox.people.friends.len() + self.inbox.people.requests.len();
                self.inbox.person = step(self.inbox.person, len, k);
                if let Some(i) = self.inbox.person {
                    self.inbox
                        .people_scroll
                        .scroll_to_item(i, gpui::ScrollStrategy::Nearest);
                }
            }
            (Pane::People, "enter") if fresh => self.choose_person(cx),
            (Pane::People, "delete") if fresh => {
                let friends = self.inbox.people.friends.len();
                if let Some(i) = self.inbox.person.and_then(|i| i.checked_sub(friends)) {
                    self.answer_request(i, false, cx);
                }
            }
            (Pane::People, "b") if alt && fresh => {
                if let Some(p) = self.chosen_person() {
                    self.inbox.confirm = Some(Confirm::Block(p.id, p.username.clone()));
                }
            }
            _ => return !alt,
        }
        true
    }

    fn thread_key(
        &mut self,
        k: &str,
        ctrl: bool,
        alt: bool,
        fresh: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let me = self.inbox.me;
        let Some(open) = &mut self.inbox.thread else {
            return false;
        };
        match k {
            "enter" if fresh && !ctrl => self.send_inbox(cx),
            "escape" => {
                if open.editing.take().is_some() {
                    open.draft = Prompt::new(Step::Inbox);
                } else if open.reply.take().is_none() && open.chosen.take().is_none() {
                    self.inbox.thread = None;
                }
            }
            "up" | "down" | "home" | "end" if !ctrl && !alt => {
                open.chosen = step(open.chosen, open.messages.len(), k);
                if let Some(i) = open.chosen {
                    open.scroll.scroll_to_item(i, gpui::ScrollStrategy::Nearest);
                }
            }
            "pageup" => self.older(cx),
            "r" if alt && fresh => self.reply_chosen(),
            "g" if alt && fresh => self.open_inbox_gallery(cx),
            "e" if alt
                && fresh
                && open.draft.value.is_empty()
                && open.reply.is_none()
                && !open.photos.has_files()
                && !open.photos.preparing() =>
            {
                if let Some(m) = open
                    .chosen
                    .and_then(|i| open.messages.get(i))
                    .filter(|m| m.sender_id.is_some() && m.sender_id == me && !m.deleted)
                {
                    let mut draft = Prompt::new(Step::Inbox);
                    draft.edit(
                        None,
                        &m.text
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                            .replace('\t', " "),
                        false,
                        None,
                    );
                    open.editing = Some(m.id);
                    open.draft = draft;
                }
            }
            "delete" if fresh && open.draft.value.is_empty() => {
                if let Some((_, m)) = self.chosen_message()
                    && m.sender_id.is_some()
                    && m.sender_id == me
                    && !m.deleted
                {
                    self.inbox.confirm = Some(Confirm::Delete(m.id));
                }
            }
            d if alt && fresh && d.len() == 1 && ("1"..="9").contains(&d) => {
                let n = d.as_bytes()[0] - b'1';
                self.react_chosen(n as usize, cx);
            }
            // Other shortcuts (mute, deafen) still apply; typing arrives as input.
            _ => return !ctrl,
        }
        true
    }

    /// The Inbox button for the header.
    pub(super) fn inbox_button(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let unread = self.inbox.unread();
        div()
            .id("inbox")
            .text_sm()
            .cursor_pointer()
            .keyboard_button()
            .aria_label(if self.inbox.open {
                "Servers".to_owned()
            } else if unread > 0 {
                format!("Inbox, {unread} unread")
            } else {
                "Inbox".to_owned()
            })
            .on_click(cx.listener(|v, _, _, cx| v.toggle_inbox(cx)))
            .child(match (self.inbox.open, unread) {
                (true, _) => "Servers · Ctrl+I".to_owned(),
                (false, 0) => "Inbox · Ctrl+I".to_owned(),
                (false, n) => format!("Inbox ({n}) · Ctrl+I"),
            })
    }

    fn input_box(&self, text: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let handle = cx.entity();
        let focus = self.focus.clone();
        let input = div()
            .id("inbox-message-input")
            .aria_label(
                if self
                    .inbox
                    .compose
                    .as_ref()
                    .is_some_and(|compose| compose.picking)
                {
                    "Search by username"
                } else {
                    "Inbox message"
                },
            )
            .relative()
            .max_h(gpui::px(120.))
            .overflow_y_scroll()
            .border_2()
            .border_color(rgb(0x9bbafa))
            .p_2()
            .child(match self.inbox.editor() {
                Some(draft) => self.spelling.field(draft, true, cx).into_any_element(),
                None => div().child(format!("{text}│")).into_any_element(),
            })
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, w: &mut Window, cx| {
                        w.handle_input(&focus, gpui::ElementInputHandler::new(bounds, handle), cx);
                    },
                )
                .absolute()
                .inset_0(),
            );
        div()
            .flex()
            .flex_col()
            .child(input)
            .when_some(self.inbox.editor(), |p, d| {
                p.child(self.spelling.controls(d, true, cx))
            })
    }

    /// The inbox, in place of the server list.
    pub(super) fn inbox_panel(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.inbox.gone {
            return div()
                .p_3()
                .child(format!("{} Esc goes back", say(Error::Gone)))
                .into_any_element();
        }
        let status = self.inbox.status.clone();
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .when(!status.is_empty(), |p| {
                p.child(
                    div()
                        .text_sm()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(status),
                )
            });
        if let Some(confirm) = &self.inbox.confirm {
            panel = panel.child(div().p_2().bg(rgb(0x24242a)).child(match confirm {
                Confirm::Delete(_) => {
                    "Delete this message for everyone? Enter deletes · Esc keeps it".to_owned()
                }
                Confirm::Block(_, name) => format!(
                    "Block {name}? They can no longer message you. Enter blocks · Esc cancels"
                ),
            }));
        }
        if self.inbox.compose.is_some() {
            return panel.child(self.compose_panel(cx)).into_any_element();
        }
        if let Some(open) = &self.inbox.thread {
            return if open.photos.gallery.is_some() {
                panel.child(self.inbox_gallery(cx)).into_any_element()
            } else {
                panel.child(self.thread_panel(cx)).into_any_element()
            };
        }
        let filter = match self.inbox.filter {
            Filter::All => "All",
            Filter::Unread => "Unread",
            Filter::Groups => "Groups",
            Filter::Archived => "Archived",
        };
        let tabs = div()
            .flex()
            .gap_3()
            .text_sm()
            .child(
                div()
                    .id("inbox-conversations")
                    .cursor_pointer()
                    .when(self.inbox.pane == Pane::Conversations, |d| d.underline())
                    .keyboard_button()
                    .aria_label(format!("Conversations, {filter}"))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.inbox.pane = Pane::Conversations;
                        cx.notify();
                    }))
                    .child(format!("Conversations · {filter} · Alt+F")),
            )
            .child(
                div()
                    .id("inbox-people")
                    .cursor_pointer()
                    .when(self.inbox.pane == Pane::People, |d| d.underline())
                    .keyboard_button()
                    .aria_label(format!(
                        "People, {} requests",
                        self.inbox.people.requests.len()
                    ))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.inbox.pane = Pane::People;
                        cx.notify();
                    }))
                    .child(format!(
                        "People · {} request(s) · Tab",
                        self.inbox.people.requests.len()
                    )),
            );
        panel = panel.child(
            tabs.child(
                div()
                    .id("compose")
                    .cursor_pointer()
                    .child("New message · Alt+N")
                    .keyboard_button()
                    .aria_label("New message")
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.inbox.compose = Some(Compose::new(None));
                        cx.notify();
                    })),
            ),
        );
        match self.inbox.pane {
            Pane::Conversations => panel
                .child(
                    uniform_list(
                        "conversations",
                        self.inbox.rows.len(),
                        cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                            let now = now();
                            range
                                .filter_map(|i| Some((i, view.inbox.rows.get(i)?)))
                                .map(|(i, c)| {
                                    let (id, name) = (c.id.clone(), c.name.clone());
                                    div()
                                        .id((gpui::ElementId::from("conversation"), id.clone()))
                                        .h_10()
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .cursor_pointer()
                                        .bg(rgb(0x1a1a1e))
                                        .border_2()
                                        .border_color(rgb(if view.inbox.row == Some(i) {
                                            0xf4f4f5
                                        } else {
                                            0x1a1a1e
                                        }))
                                        .text_color(rgb(if c.unread > 0 {
                                            0xf4f4f5
                                        } else {
                                            0xc3c3cb
                                        }))
                                        .keyboard_button()
                                        .aria_label(if name.trim().is_empty() {
                                            "Open conversation".to_owned()
                                        } else {
                                            format!("Open conversation with {name}")
                                        })
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.inbox.row = Some(i);
                                            v.open_conversation(id.clone(), name.clone(), cx)
                                        }))
                                        .child(row_label(c, now))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(&self.inbox.list_scroll)
                    .flex_1(),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(0xc3c3cb))
                        .child("Enter opens · Alt+P pin · Alt+M mute · Alt+A archive · Esc closes"),
                )
                .into_any_element(),
            Pane::People => {
                let friends = self.inbox.people.friends.len();
                let len = friends + self.inbox.people.requests.len();
                panel
                    .child(
                        uniform_list(
                            "people",
                            len,
                            cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .filter_map(|i| {
                                        let people = &view.inbox.people;
                                        let label = match people.friends.get(i) {
                                            Some(f) => person_label(f),
                                            None => {
                                                let r = people.requests.get(i.checked_sub(friends)?)?;
                                                format!(
                                                    "Request · {} · {}",
                                                    person_label(&r.person),
                                                    r.sent
                                                )
                                            }
                                        };
                                        Some((i, label))
                                    })
                                    .map(|(i, label)| {
                                        div()
                                            .id(("person", i))
                                            .h_8()
                                            .px_3()
                                            .flex()
                                            .items_center()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .cursor_pointer()
                                            .border_2()
                                            .border_color(rgb(if view.inbox.person == Some(i) {
                                                0xf4f4f5
                                            } else {
                                                0x0b0b0c
                                            }))
                                            .keyboard_button()
                                            .aria_label(label.clone())
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                v.inbox.person = Some(i);
                                                cx.notify();
                                            }))
                                            .child(label)
                                    })
                                    .collect()
                            }),
                        )
                        .track_scroll(&self.inbox.people_scroll)
                        .flex_1(),
                    )
                    .child(div().text_sm().text_color(rgb(0xc3c3cb)).child(
                        "Enter messages a friend or accepts a request · Del declines · Alt+B blocks",
                    ))
                    .into_any_element()
            }
        }
    }

    fn thread_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let me = self.inbox.me;
        let open = self.inbox.thread.as_mut().expect("an open thread");
        let count = open.messages.len();
        if count != open.shown && count > 0 && open.chosen.is_none() {
            open.scroll
                .scroll_to_item(count - 1, gpui::ScrollStrategy::Bottom);
        }
        open.shown = count;
        let mut about = vec![open.name.clone()];
        if let Some(t) = &open.thread {
            if t.pinned {
                about.push("pinned".into());
            }
            if t.muted {
                about.push("muted".into());
            }
            if t.archived {
                about.push("archived".into());
            }
            if t.blocked_either {
                about.push("messaging is blocked".into());
            }
            if t.account_deleted {
                about.push("account deleted".into());
            }
        } else {
            about.push("loading…".into());
        }
        if open.has_more {
            about.push("Page Up for older".into());
        }
        about.push("Esc goes back".into());
        let reactions = open
            .thread
            .as_ref()
            .map(|t| {
                t.reactions
                    .iter()
                    .enumerate()
                    .take(9)
                    .map(|(n, e)| format!("Alt+{} {e}", n + 1))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let blocked = open
            .thread
            .as_ref()
            .is_none_or(|t| t.blocked_either || t.account_deleted);
        let participants = open
            .thread
            .as_ref()
            .filter(|t| t.kind == Kind::Group)
            .map(|t| {
                t.participants
                    .iter()
                    .map(|p| format!("{}{}", p.username, if p.owner { " (owner)" } else { "" }))
                    .collect::<Vec<_>>()
                    .join(", ")
            });
        let unblock = open
            .thread
            .as_ref()
            .filter(|t| t.kind == Kind::Direct && t.blocked_by_me)
            .and_then(|t| t.participants.iter().find(|p| !p.is_me && Some(p.id) != me))
            .map(|p| (p.id, p.username.clone()));
        let replying = open
            .reply
            .and_then(|id| open.messages.iter().find(|m| m.id == id));
        let can_choose = open.editing.is_none()
            && open
                .chosen
                .and_then(|i| open.messages.get(i))
                .is_some_and(can_reply);
        let label = if open.editing.is_some() {
            "Editing · Enter saves · Esc cancels".into()
        } else if let Some(m) = replying {
            format!(
                "Reply to {} · Esc cancels",
                message_line(m, me).chars().take(50).collect::<String>()
            )
        } else {
            "Message · Enter sends · Shift+Enter new line".to_owned()
        };
        let draft = open.draft.display();
        let scroll = open.scroll.clone();
        let editing = open.editing.is_some();
        div()
            .id("inbox-thread-panel")
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(0xc3c3cb))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(about.join(" · ")),
            )
            .when_some(participants,|p,names|p.child(div().id("participants").max_h(gpui::px(72.)).overflow_y_scroll().text_sm().child(format!("Participants · {names}"))))
            .when_some(unblock,|p,(id,name)|p.child(div().id("unblock").cursor_pointer().child(format!("Unblock {name}")).keyboard_button().aria_label(format!("Unblock {name}")).on_click(cx.listener(move|v,_,_,cx|{
                if let Some(core)=v.inbox.core.clone(){v.inbox_do(core.block(id,false),|v,_,_|v.inbox.status="Unblocked".into(),cx);}
            }))))
            .child(
                uniform_list(
                    "thread-messages",
                    count,
                    cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                        let Some(open) = &view.inbox.thread else {
                            return Vec::new();
                        };
                        range
                            .filter_map(|i| Some((i, open.messages.get(i)?)))
                            .map(|(i, m)| {
                                div()
                                    .id(("message", m.id))
                                    .h_8()
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .border_2()
                                    .border_color(rgb(if open.chosen == Some(i) {
                                        0xf4f4f5
                                    } else {
                                        0x0b0b0c
                                    }))
                                    .text_color(rgb(if m.system || m.deleted {
                                        0xc3c3cb
                                    } else {
                                        0xf4f4f5
                                    }))
                                    .keyboard_button()
                                    .aria_label(format!("Select message {}", i + 1))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        if let Some(open) = &mut v.inbox.thread {
                                            open.chosen = Some(i);
                                        }
                                        cx.notify();
                                    }))
                                    .child(message_line(m, me))
                            })
                            .collect()
                    }),
                )
                .track_scroll(&scroll)
                .flex_1(),
            )
            .child(self.inbox_gallery_button(cx))
            .when(!blocked, |p| {
                p.when(!editing, |p| {
                    p.aria_label("Drop inbox photos here").on_drop(cx.listener(|v, paths: &gpui::ExternalPaths, _, cx| {
                        v.attach_inbox_photos(paths.paths(), cx);
                    }))
                    .child(self.inbox_photo_draft(cx))
                })
                .when(can_choose,|p|p.child(div().id("inbox-reply").cursor_pointer().child("Reply · Alt+R").keyboard_button().aria_label("Reply to selected message").on_click(cx.listener(|v,_,_,cx|{v.reply_chosen();cx.notify();}))))
                .child(div().text_sm().child(label))
                    .child(self.input_box(draft, cx)).child(self.picker(cx))
            })
            .child(div().text_sm().text_color(rgb(0xc3c3cb)).child(format!(
                "Up/Down choose · Alt+E edit · Del delete · {reactions} · Alt+P pin · Alt+M mute · Alt+A archive"
            )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use invid_core::inbox::{Reaction, Reply};

    fn conversation() -> Conversation {
        Conversation {
            id: "group-1".into(),
            name: "ANZ Open".into(),
            kind: Kind::Group,
            last_message: Some("Server is\nlive".into()),
            last_message_at: Some(1000),
            last_message_id: Some(14),
            last_system: false,
            last_sender_id: Some(2),
            last_sender: Some("lockjaw".into()),
            unread: 3,
            presence: None,
            pinned: true,
            muted: false,
            archived: false,
            mention: true,
            participants: vec![],
            primary: None,
        }
    }

    fn message() -> Message {
        Message {
            id: 12,
            text: "<img src=x onerror=alert(1)>\nhi".into(),
            deleted: false,
            edited_at: Some(5),
            media: vec![],
            sender_id: Some(1),
            sender: Some("NuKleZ".into()),
            sender_avatar: None,
            pending_attachments: 0,
            created_at: 0,
            system: false,
            client_msg_id: None,
            reactions: vec![Reaction {
                emoji: "🔥".into(),
                count: 2,
                users: vec![1, 2],
            }],
            reply_to: Some(Reply {
                id: 11,
                sender: Some("lockjaw".into()),
                preview: "Bracket is up".into(),
                deleted: false,
            }),
        }
    }

    #[test]
    fn rows_read_as_one_line() {
        let mut c = conversation();
        assert_eq!(
            row_label(&c, 1000 + 7200),
            "ANZ Open · 3 unread · @ mention · pinned · lockjaw: Server is live · 2h"
        );
        c.kind = Kind::Direct;
        c.unread = 0;
        c.mention = false;
        c.pinned = false;
        c.muted = true;
        c.presence = Some(Presence::Online);
        c.name = " ".into();
        assert_eq!(
            row_label(&c, 1030),
            "● Conversation · muted · Server is live · now"
        );
    }

    #[test]
    fn messages_are_plain_text_lines() {
        let m = message();
        assert_eq!(
            message_line(&m, Some(1)),
            "You: ↩ lockjaw: Bracket is up · <img src=x onerror=alert(1)> hi · edited · 🔥2*"
        );
        assert!(message_line(&m, Some(3)).starts_with("NuKleZ: "));
        let mut gone = m.clone();
        gone.deleted = true;
        assert_eq!(message_line(&gone, Some(1)), "Message deleted");
        let mut system = m;
        system.system = true;
        system.text = "lockjaw created\nthe group".into();
        assert_eq!(message_line(&system, None), "lockjaw created the group");
    }

    #[test]
    fn keyboard_steps_stay_in_the_list() {
        assert_eq!(step(None, 0, "down"), None);
        assert_eq!(step(None, 3, "down"), Some(0));
        assert_eq!(step(None, 3, "up"), Some(2));
        assert_eq!(step(Some(2), 3, "down"), Some(2));
        assert_eq!(step(Some(0), 3, "up"), Some(0));
        assert_eq!(step(Some(1), 3, "end"), Some(2));
        assert_eq!(step(Some(1), 3, "home"), Some(0));
        assert_eq!(step(Some(1), 3, "x"), Some(1));
    }

    #[test]
    fn times_are_brief() {
        assert_eq!(ago(100, 100), "now");
        assert_eq!(ago(100, 50), "now");
        assert_eq!(ago(0, 59 * 60), "59m");
        assert_eq!(ago(0, 86_400 * 3), "3d");
    }

    #[test]
    fn inbox_drafts_accept_line_breaks_and_only_people_can_be_quoted() {
        let mut p = Prompt::new(Step::Inbox);
        p.edit(None, "one\n🙂", false, None);
        assert_eq!(p.display(), "one\n🙂");
        p.edit(None, "\0", false, None);
        assert_eq!(p.display(), "one\n🙂");
        let mut other = Prompt::new(Step::Message);
        other.edit(None, "one\ntwo", false, None);
        assert!(other.value.is_empty());
        let mut m = message();
        assert!(can_reply(&m));
        m.deleted = true;
        assert!(!can_reply(&m));
        m.deleted = false;
        m.system = true;
        assert!(!can_reply(&m));
    }

    #[test]
    fn the_inbox_editor_exists_only_while_open() {
        let mut state = State {
            compose: Some(Compose::new(Some("mira".into()))),
            ..Default::default()
        };
        assert!(state.editor().is_none());
        state.open = true;
        assert!(state.editor().is_some());
        state.close();
        assert!(state.editor().is_none());
        state.open = true;
        state.thread = None;
        assert!(state.editor().is_none());
        assert_eq!(
            say(Error::SignedOut),
            "Sign in to Invid.au to see your messages · Ctrl+L"
        );
    }
}
