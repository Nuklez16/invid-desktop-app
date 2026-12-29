//! One conversation (`ThreadView` in Thread.tsx, `.thread` in messages.css):
//! the head with its search and menu, the messages, the composer, and the
//! details panel beside them. Polls every five seconds while open.
use super::{
    details,
    kept::Kept,
    logic::{self, Entry, Line, MessageAction, MessageMenuContext, ThreadAction, ThreadFacts},
    menu_items, menu_key,
    model::{Messenger, MessengerEvent, View, fail, open_site, profile_path},
    outbox::{DmDraft, PendingPhoto},
    photo, presence,
};
use crate::theme::sp;
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{
        Avatar, Button, ConfirmDialog, FieldChrome, FieldEvent, FieldKey, FieldStyle, Icon,
        IconButton, IconButtonSize, Lightbox, MenuRow, Popover, Scrollbar, Selection, Spaced,
        TextField, confirm::Confirm, context_menu, popover::Placement, popover_surface, selectable,
        toast, tooltip::tooltip,
    },
};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, ClickEvent, ClipboardEntry, ClipboardItem, Context,
    Entity, ExternalPaths, FocusHandle, Focusable, FontStyle, FontWeight, HighlightStyle,
    ImageSource, InteractiveText, IntoElement, KeyDownEvent, ListAlignment, ListOffset, ListState,
    MouseButton, Pixels, Point, Render, RenderImage, SharedString, StyledText, Task,
    UnderlineStyle, Window, div, img, list, point, prelude::*, relative,
};
use invid_core::{
    inbox::{
        Change, Error, MAX_PHOTOS, Media, MediaKind, Message, Person, Photo, Reply, Thread,
        client_msg_id,
    },
    local_time,
};
use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
};

#[cfg(test)]
mod tests;
mod voice;

/// The quick emoji under the composer (`EMOJIS`).
const PICKER: [&str; 16] = logic::EMOJIS;

/// 1.0.0's per-photo upload limit (`MAX_IMAGE_BYTES`).
const UPLOAD_BYTES: usize = 10 * 1024 * 1024;

/// Why a file was not attached; each has its own toast, as in 1.0.0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    NotPhoto,
    TooLarge,
}

impl Refused {
    /// A file that could not be read as a photo: too large when it has a
    /// photo's extension and is over the limit (1.0.0 went by file type).
    fn of_path(path: &std::path::Path) -> Self {
        let photo = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            ["jpg", "jpeg", "png", "webp", "gif"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        });
        let large = std::fs::metadata(path).is_ok_and(|m| m.len() > UPLOAD_BYTES as u64);
        if photo && large {
            Self::TooLarge
        } else {
            Self::NotPhoto
        }
    }
}

#[derive(Clone)]
enum Picture {
    Loading,
    Ready(Arc<RenderImage>, Photo),
    Failed,
}

/// A photo chosen for the next message.
struct Pending {
    key: String,
    name: String,
    photo: Photo,
    image: Option<Arc<RenderImage>>,
}

#[derive(Clone)]
struct Banner {
    edit: bool,
    message: Message,
}

#[derive(Clone)]
enum Ask {
    Delete(u64),
    Block(u64, String),
    Leave,
}

struct Mention {
    range: std::ops::Range<usize>,
    people: Vec<Person>,
    active: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum LineKey {
    Older,
    Intro,
    NoMatches,
    Day(String),
    New(String),
    Message(String),
    Seen,
}

pub struct ThreadView {
    pub id: String,
    messenger: Entity<Messenger>,
    thread: Option<Thread>,
    entries: Vec<Entry>,
    has_more: bool,
    error: Option<Error>,
    older: Option<Task<()>>,
    /// Earlier messages just loaded, fading in.
    fresh: crate::ui::history::Fresh,
    shift: crate::ui::history::Shift,
    banner: Option<Banner>,
    kept_draft: Option<String>,
    find: Entity<TextField>,
    needle: String,
    menu_open: bool,
    picker_open: bool,
    /// Escape closes the open emoji picker (1.0.0's `useDismiss`).
    picker_layer: Option<crate::ui::layers::Layer>,
    /// Message text selected with the pointer, and the focus it takes so
    /// Ctrl+C copies it.
    selection: Selection,
    text_focus: FocusHandle,
    unread_from: Option<u64>,
    unread_at_open: u32,
    pending: Vec<Pending>,
    dragging: bool,
    viewer: Option<(String, Arc<RenderImage>, Option<Photo>)>,
    list: ListState,
    lines: Vec<Line>,
    keys: Vec<(LineKey, u64)>,
    composer: Entity<TextField>,
    poll: Option<Task<()>>,
    /// Asks the poll to fetch now, without dropping a fetch in flight.
    nudge: Option<invid_core::inbox::Nudge>,
    /// Whether to keep what is shown for the next visit: not once gone.
    keep: bool,
    pictures: HashMap<String, Picture>,
    /// Waiting out the website's rate limit before asking for photos again.
    pictures_retry: Option<Task<()>>,
    /// The conversation's pending messages as last shown: their keys and
    /// stages, hashed.
    outbox_seen: u64,
    mention: Option<Mention>,
    ask: Option<(Ask, bool)>,
    newest: u64,
    hovered: context_menu::MessageHover<String>,
    focus: HashMap<String, FocusHandle>,
    first_load: bool,
    /// The emoji picker's inner width, measured as it is drawn.
    picker_width: Rc<std::cell::Cell<f32>>,
    /// Voice notes playing, recording and not sent.
    notes: voice::Notes,
}

fn key_of(entry: &Entry) -> String {
    match (&entry.message.client_msg_id, entry.sending) {
        (Some(client), true) => format!("c{client}"),
        _ => format!("m{}", entry.message.id),
    }
}

fn version(entry: &Entry) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let m = &entry.message;
    (
        &m.text,
        m.deleted,
        m.edited_at,
        m.media.len(),
        m.pending_attachments,
        entry.sending,
    )
        .hash(&mut h);
    for r in &m.reactions {
        (&r.emoji, r.count, &r.users).hash(&mut h);
    }
    h.finish()
}

fn media_key(media: &Media) -> Option<String> {
    let path = media.path.as_ref()?;
    Some(
        media
            .attachment_id
            .map_or_else(|| path.clone(), |id| format!("a{id}")),
    )
}

impl ThreadView {
    pub fn new(
        id: String,
        messenger: Entity<Messenger>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        context_menu::observe_messages(cx);
        let m = messenger.read(cx);
        let row = m.row(&id).cloned();
        let unread_at_open = m.unread_at_open;
        let draft = m.drafts.get(&id).cloned().unwrap_or_default();
        let group = row.as_ref().is_some_and(logic::is_group);
        let title = row
            .as_ref()
            .map_or("Conversation".to_owned(), |r| r.name.clone());
        let placeholder = if group {
            "Message the group".to_owned()
        } else {
            format!("Message {title}")
        };
        let composer = cx.new(|cx| {
            let mut field = TextField::new(cx)
                .chrome(FieldChrome::Bare)
                .bare_padding(sp(8.))
                .multiline(sp(160.))
                .placeholder(placeholder)
                .label("Message");
            field.set_value(&draft, cx);
            field
        });
        let find = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Bare)
                .placeholder("Search this chat")
                .label("Search in conversation")
        });
        let this = cx.weak_entity();
        composer.update(cx, |field, _| {
            let hook = this.clone();
            field.set_key_hook(move |key, window, cx| {
                hook.update(cx, |t, cx| t.composer_key(key, window, cx))
                    .unwrap_or(false)
            });
            let paste = this.clone();
            field.set_paste_hook(move |item, _, cx| {
                paste.update(cx, |t, cx| t.paste(item, cx)).unwrap_or(false)
            });
        });
        crate::spelling::attach(&composer, cx);
        cx.subscribe_in(
            &composer,
            window,
            |this, _, event: &FieldEvent, window, cx| match event {
                FieldEvent::Changed => this.composer_changed(cx),
                FieldEvent::Submit => this.send(window, cx),
                FieldEvent::Focused | FieldEvent::Blurred => cx.notify(),
                FieldEvent::Moved => {}
            },
        )
        .detach();
        cx.subscribe(&find, |this, field, event: &FieldEvent, cx| match event {
            FieldEvent::Changed => {
                this.needle = field.read(cx).value().to_owned();
                this.relayout(cx);
            }
            _ => cx.notify(),
        })
        .detach();
        cx.observe(&messenger, |this, _, cx| {
            this.sync_outbox(false, cx);
            cx.notify();
        })
        .detach();
        cx.subscribe(
            &messenger,
            |this, _, event: &MessengerEvent, cx| match event {
                // The website said this conversation changed: fetch it now. A
                // fetch in flight finishes first; starting over for each change
                // would never show a conversation that keeps changing.
                MessengerEvent::Changed(id) if *id == this.id && this.poll.is_some() => {
                    if let Some(nudge) = &this.nudge {
                        nudge.now();
                    }
                }
                MessengerEvent::Seen(id, cursors) if *id == this.id => this.seen_moved(cursors, cx),
                _ => {}
            },
        )
        .detach();
        // Left as it is, to be shown at once the next time it is opened.
        cx.on_release(|this, cx| {
            if let Some(kept) = this.keep() {
                let id = this.id.clone();
                this.messenger.update(cx, |m, _| {
                    m.kept.put(id, kept, |message| {
                        message.media.iter().filter_map(media_key).collect()
                    })
                });
            }
        })
        .detach();
        let mut view = Self {
            id,
            messenger,
            thread: None,
            entries: Vec::new(),
            has_more: false,
            error: None,
            older: None,
            fresh: Default::default(),
            shift: Default::default(),
            banner: None,
            kept_draft: None,
            find,
            needle: String::new(),
            menu_open: false,
            picker_open: false,
            picker_layer: None,
            selection: Selection::new(),
            text_focus: cx.focus_handle(),
            unread_from: None,
            unread_at_open,
            pending: Vec::new(),
            dragging: false,
            viewer: None,
            list: ListState::new(0, ListAlignment::Top, gpui::px(800.)),
            lines: Vec::new(),
            keys: Vec::new(),
            composer,
            poll: None,
            nudge: None,
            keep: true,
            pictures: HashMap::new(),
            pictures_retry: None,
            outbox_seen: 0,
            mention: None,
            ask: None,
            newest: 0,
            hovered: Default::default(),
            focus: HashMap::new(),
            first_load: true,
            picker_width: Rc::default(),
            notes: Default::default(),
        };
        view.list.set_follow_mode(gpui::FollowMode::Tail);
        let kept = view.messenger.update(cx, |m, _| m.kept.take(&view.id));
        if let Some(kept) = kept {
            view.has_more = kept.has_more;
            view.entries = (kept.messages.into_iter())
                .map(|message| Entry {
                    message,
                    sending: false,
                })
                .collect();
            view.pictures = (kept.photos.into_iter())
                .map(|(key, (image, photo))| (key, Picture::Ready(image, photo)))
                .collect();
            view.thread = Some(kept.thread);
        }
        view.sync_outbox(true, cx);
        if view.thread.is_some() {
            view.relayout(cx);
        }
        view.watch(cx);
        view
    }

    /// What the conversation shows, for the next time it is opened; nothing
    /// when it never loaded or is gone.
    fn keep(&self) -> Option<Kept> {
        let thread = self.thread.clone().filter(|_| self.keep)?;
        Some(Kept {
            thread,
            messages: (self.entries.iter())
                .filter(|e| !e.sending)
                .map(|e| e.message.clone())
                .collect(),
            has_more: self.has_more,
            photos: (self.pictures.iter())
                .filter_map(|(key, picture)| match picture {
                    Picture::Ready(image, photo) => {
                        Some((key.clone(), (image.clone(), photo.clone())))
                    }
                    _ => None,
                })
                .collect(),
        })
    }

    /// The website said how far people have read: "Seen" moves without
    /// fetching the conversation. A cursor never moves back.
    fn seen_moved(&mut self, cursors: &[(u64, u64)], cx: &mut Context<Self>) {
        let Some(thread) = &mut self.thread else {
            return;
        };
        let mut moved = false;
        for &(user, at) in cursors {
            match thread.read_cursors.iter_mut().find(|(who, _)| *who == user) {
                Some((_, known)) if known.is_some_and(|k| k >= at) => {}
                Some((_, known)) => {
                    *known = Some(at);
                    moved = true;
                }
                None => {
                    thread.read_cursors.push((user, Some(at)));
                    moved = true;
                }
            }
        }
        if moved {
            self.relayout(cx);
        }
    }

    /// Fixture data for the preview: the thread as if it had just loaded.
    pub fn show_fixture(
        &mut self,
        thread: Thread,
        unread_from: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        self.unread_from = unread_from;
        self.loaded(thread, cx);
    }

    /// A photo for the preview, as if fetched.
    pub fn fixture_picture(&mut self, media: &Media, image: Arc<RenderImage>, photo: Photo) {
        if let Some(key) = media_key(media) {
            self.pictures.insert(key, Picture::Ready(image, photo));
        }
    }

    /// Scrolls the list back from its newest message (the preview's dm-jump).
    pub fn fixture_scroll_back(&mut self, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: 5,
            offset_in_item: gpui::px(0.),
        });
        cx.notify();
    }

    /// The right-click menu of a message, at `at` (the preview's 11-menu-message).
    pub fn show_message_menu(
        &mut self,
        message: u64,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(i) = self.entries.iter().position(|e| e.message.id == message) {
            self.message_menu(i, at, None, false, window, cx);
        }
    }

    /// Photos waiting to be sent and the composer's text, for the preview's
    /// 13-attach (decoded here, as a preview has no frame to wait for).
    pub fn fixture_attach(
        &mut self,
        photos: Vec<(String, Photo)>,
        text: &str,
        cx: &mut Context<Self>,
    ) {
        for (name, photo) in photos {
            let image = photo::decode(&photo, photo::INLINE_SIDE, false);
            self.pending.push(Pending {
                key: client_msg_id(),
                name,
                photo,
                image,
            });
        }
        self.composer.update(cx, |f, cx| f.set_value(text, cx));
        cx.notify();
    }

    /// Sends what the box holds and shows it at `stage`, sending nothing
    /// (the preview's dm-photo-sending and dm-photo-failed).
    pub fn fixture_send(&mut self, stage: crate::outbox::Stage, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.messenger.update(cx, |m, _| {
            m.active = Some(id);
            m.send_hook = Some(Rc::new(|_, _, _| Box::pin(futures_util::future::pending())));
        });
        let text = self.composer_text(cx).trim().to_owned();
        self.send_new(text, None, cx);
        let id = self.id.clone();
        self.messenger.update(cx, |m, cx| {
            if let Some(client) = m.pending(&id).last().map(|p| p.key.clone()) {
                m.fixture_stage(&id, &client, stage);
            }
            cx.notify();
        });
        self.sync_outbox(true, cx);
    }

    /// Files are being dragged over the conversation (the preview's 14-drop).
    pub fn fixture_dragging(&mut self, cx: &mut Context<Self>) {
        self.dragging = true;
        cx.notify();
    }

    /// Replying to `message` with `text` typed (the preview's 12-menu-text
    /// and polish-dm-composer-reply).
    pub fn fixture_reply(
        &mut self,
        message: u64,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(m) = self.entries.iter().find(|e| e.message.id == message) {
            let m = m.message.clone();
            self.start_reply(m, window, cx);
        }
        self.composer.update(cx, |f, cx| f.set_value(text, cx));
        cx.notify();
    }

    /// Asks before deleting a message (the preview's extra-confirm-dialog).
    pub fn show_delete(&mut self, message: u64, cx: &mut Context<Self>) {
        self.ask = Some((Ask::Delete(message), false));
        cx.notify();
    }

    /// Opens the emoji picker (the preview's extra-emoji-picker).
    pub fn show_picker(&mut self, cx: &mut Context<Self>) {
        self.picker_open = true;
        cx.notify();
    }

    /// Opens or closes the emoji picker, as a layer Escape closes.
    fn set_picker(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        if open == self.picker_open {
            return;
        }
        self.picker_open = open;
        if open {
            let view = cx.weak_entity();
            self.picker_layer = Some(crate::ui::layers::Layer::open(
                theme::Z::Popover,
                None,
                window,
                cx,
                move |window, cx| {
                    let _ = view.update(cx, |t, cx| t.set_picker(false, window, cx));
                },
            ));
        } else if let Some(layer) = self.picker_layer.take() {
            layer.close(window, cx);
        }
        cx.notify();
    }

    pub fn composer_focus(&self, cx: &App) -> FocusHandle {
        self.composer.read(cx).focus_handle(cx)
    }

    fn me(&self, cx: &App) -> u64 {
        self.messenger.read(cx).me.id
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let m = self.messenger.read(cx);
        let Some(inbox) = m.inbox() else {
            return;
        };
        let mut poll = inbox.watch_thread(self.id.clone(), m.reading.clone());
        self.nudge = Some(poll.nudge());
        self.poll = Some(cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let alive = this.update(cx, |t, cx| match result {
                    Ok(thread) => t.loaded(thread, cx),
                    Err(error) => t.failed(error, cx),
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn failed(&mut self, error: Error, cx: &mut Context<Self>) {
        // A conversation shown from when it was last open counts as loaded.
        match error {
            Error::Gone if self.thread.is_some() => {
                self.poll = None;
                self.keep = false;
                self.messenger.update(cx, |m, cx| m.gone(cx));
            }
            Error::SignedOut => self.poll = None,
            _ if self.thread.is_none() => {
                self.error = Some(error);
                self.poll = None;
                cx.notify();
            }
            _ => {}
        }
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        self.error = None;
        self.first_load = true;
        self.watch(cx);
        cx.notify();
    }

    fn loaded(&mut self, thread: Thread, cx: &mut Context<Self>) {
        let me = self.me(cx);
        let latest = thread.messages.last().map_or(0, |m| m.id);
        if self.thread.is_none() {
            self.has_more = thread.has_more;
        } else if logic::gap(&self.entries, &thread.messages, thread.has_more) {
            // More arrived than one page holds since this was last read
            // (kept from an earlier visit, or the computer slept): what is
            // shown no longer joins up with the newest page, so it goes and
            // loads again as earlier messages.
            self.entries.retain(|e| e.sending);
            self.has_more = true;
        }
        if self.first_load && self.unread_at_open > 0 && self.unread_from.is_none() {
            self.unread_from = logic::first_unread(&thread.messages, thread.previous_read, me);
        }
        logic::merge(&mut self.entries, thread.messages.clone());
        self.sync_outbox(true, cx);
        let first = std::mem::replace(&mut self.first_load, false);
        if first && self.messenger.read(cx).row(&self.id).is_none() {
            // Opened from outside the list (a notification): name the box now.
            let placeholder = if thread.kind == invid_core::inbox::Kind::Group {
                "Message the group".to_owned()
            } else {
                format!("Message {}", thread.name)
            };
            self.composer
                .update(cx, |f, cx| f.set_placeholder(placeholder, cx));
        }
        if first || latest != self.newest {
            self.messenger.update(cx, |m, cx| m.changed(cx));
        }
        self.newest = latest;
        // Read with the window in front: say so live, as the website does,
        // so the other person's "Seen" moves at once.
        if let Some(theirs) = thread
            .messages
            .iter()
            .rev()
            .find(|m| !m.system && m.sender_id.is_some_and(|s| s != me))
            .map(|m| m.id)
        {
            let id = self.id.clone();
            self.messenger.update(cx, |m, _| m.seen(&id, theirs));
        }
        self.thread = Some(thread);
        self.fetch_pictures(cx);
        self.style_mentions(cx);
        self.relayout(cx);
    }

    /// Fetch the photos of the messages shown that have not been asked for.
    fn fetch_pictures(&mut self, cx: &mut Context<Self>) {
        let me = self.me(cx);
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let wanted: Vec<_> = self
            .entries
            .iter()
            .filter(|e| !e.message.deleted && !e.sending)
            .flat_map(|e| e.message.media.iter())
            .filter_map(|m| {
                let key = media_key(m)?;
                (!self.pictures.contains_key(&key)).then(|| (key, m.clone()))
            })
            .collect();
        for (key, media) in wanted {
            self.pictures.insert(key.clone(), Picture::Loading);
            let job = inbox.fetch_photo(me, media);
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let result_wait = result.as_ref().err().and_then(|e| e.wait());
                let decoded = match result {
                    Ok(photo) => {
                        let for_decode = photo.clone();
                        cx.background_executor()
                            .spawn(async move {
                                photo::decode(&for_decode, photo::INLINE_SIDE, false)
                            })
                            .await
                            .map(|image| (image, photo))
                    }
                    Err(_) => None,
                };
                // The website's rate limit refused it: not a broken photo.
                // It is asked for again once the wait is over.
                let wait = result_wait.filter(|_| decoded.is_none());
                let _ = this.update(cx, |t, cx| {
                    match wait {
                        Some(wait) => {
                            t.pictures.remove(&key);
                            t.fetch_pictures_after(wait, cx);
                        }
                        None => {
                            t.pictures.insert(
                                key,
                                decoded.map_or(Picture::Failed, |(i, p)| Picture::Ready(i, p)),
                            );
                        }
                    }
                    t.list.remeasure();
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Ask again for the photos the website's rate limit refused, once its
    /// wait is over: one timer for all of them, however many were refused.
    fn fetch_pictures_after(&mut self, wait: std::time::Duration, cx: &mut Context<Self>) {
        if self.pictures_retry.is_some() {
            return;
        }
        self.pictures_retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(wait + std::time::Duration::from_secs(1))
                .await;
            let _ = this.update(cx, |t, cx| {
                t.pictures_retry = None;
                t.fetch_pictures(cx);
            });
        }));
    }

    fn searching(&self) -> bool {
        !self.needle.trim().is_empty()
    }

    fn others(&self, cx: &App) -> Vec<(u64, String)> {
        let me = self.me(cx);
        self.thread
            .iter()
            .flat_map(|t| t.participants.iter())
            .filter(|p| p.id != me && !p.is_me)
            .map(|p| (p.id, p.username.clone()))
            .collect()
    }

    fn group(&self, cx: &App) -> bool {
        match &self.thread {
            Some(t) => t.kind == invid_core::inbox::Kind::Group,
            None => self
                .messenger
                .read(cx)
                .row(&self.id)
                .is_some_and(logic::is_group),
        }
    }

    fn seen(&self, cx: &App) -> Option<(bool, String)> {
        let t = self.thread.as_ref()?;
        logic::seen_text(
            &self.entries,
            self.me(cx),
            &self.others(cx),
            &t.read_cursors,
            self.group(cx),
            self.searching(),
        )
    }

    /// Work out the lines again and tell the list which ones changed, so
    /// the reader keeps their place.
    fn relayout(&mut self, cx: &mut Context<Self>) {
        if self.thread.is_none() {
            cx.notify();
            return;
        }
        let shown = logic::shown(&self.entries, &self.needle);
        let seen = self.seen(cx).is_some();
        let lines = logic::lines(
            &self.entries,
            &shown,
            self.searching(),
            self.has_more,
            self.unread_from,
            seen,
            local_time::same_day,
        );
        let keys: Vec<(LineKey, u64)> = lines
            .iter()
            .map(|line| match line {
                Line::Older => (LineKey::Older, 0),
                Line::Intro => (LineKey::Intro, 0),
                Line::NoMatches => (LineKey::NoMatches, self.needle.len() as u64),
                Line::Day(i) => (LineKey::Day(key_of(&self.entries[*i])), 0),
                Line::New(i) => (LineKey::New(key_of(&self.entries[*i])), 0),
                Line::System(i) => (
                    LineKey::Message(key_of(&self.entries[*i])),
                    version(&self.entries[*i]),
                ),
                Line::Message(i, head) => (
                    LineKey::Message(key_of(&self.entries[*i])),
                    version(&self.entries[*i]) ^ u64::from(*head),
                ),
                Line::Seen => (LineKey::Seen, 0),
            })
            .collect();
        let old = &self.keys;
        if old.is_empty() {
            self.list.reset(keys.len());
            self.list.set_follow_mode(gpui::FollowMode::Tail);
        } else {
            let prefix = old
                .iter()
                .zip(&keys)
                .take_while(|(a, b)| a.0 == b.0)
                .count();
            let max_suffix = old.len().min(keys.len()) - prefix;
            let suffix = old
                .iter()
                .rev()
                .zip(keys.iter().rev())
                .take(max_suffix)
                .take_while(|(a, b)| a.0 == b.0)
                .count();
            let old_mid = prefix..old.len() - suffix;
            let new_mid = keys.len() - suffix - prefix;
            if !old_mid.is_empty() || new_mid > 0 {
                self.list.splice(old_mid, new_mid);
            }
            // Same lines whose content changed (an edit, a reaction).
            for (i, (a, b)) in old.iter().zip(&keys).enumerate().take(prefix) {
                if a.1 != b.1 {
                    self.list.remeasure_items(i..i + 1);
                }
            }
            for k in 0..suffix {
                let (oi, ni) = (old.len() - 1 - k, keys.len() - 1 - k);
                if old[oi].1 != keys[ni].1 {
                    self.list.remeasure_items(ni..ni + 1);
                }
            }
        }
        self.keys = keys;
        self.lines = lines;
        cx.notify();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let Some(first) = self
            .entries
            .iter()
            .find(|e| !e.sending)
            .map(|e| e.message.id)
        else {
            return;
        };
        if self.older.is_some() {
            return;
        }
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let job = inbox.older(self.id.clone(), first);
        self.older = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |t, cx| {
                t.older = None;
                match result {
                    Ok(page) => {
                        use crate::ui::history;
                        // The message being read stays where it is on
                        // screen; the earlier ones appear above it.
                        let held = history::hold(&t.list, |ix| {
                            matches!(t.keys.get(ix), Some((LineKey::Message(_), _)))
                        });
                        let kept = held.and_then(|h| t.keys.get(h.item)).map(|k| k.0.clone());
                        t.fresh
                            .set(page.messages.iter().map(|m| format!("m{}", m.id)));
                        t.has_more = page.has_more && !page.messages.is_empty();
                        logic::prepend(&mut t.entries, page.messages);
                        t.fetch_pictures(cx);
                        t.relayout(cx);
                        if let (Some(held), Some(kept)) = (held, kept)
                            && let Some(ix) = t.keys.iter().position(|k| k.0 == kept)
                        {
                            history::restore(&t.list, ix, held, &mut t.shift);
                        }
                    }
                    Err(e) => {
                        fail("Couldn't load earlier messages", e, cx);
                        cx.notify();
                    }
                }
            });
        }));
        self.relayout(cx);
    }

    // ---- The composer ---------------------------------------------------------------

    fn composer_text(&self, cx: &App) -> String {
        self.composer.read(cx).value().to_owned()
    }

    fn fill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |f, cx| f.set_value(text, cx));
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    fn composer_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.composer_text(cx);
        if self.kept_draft.is_none() {
            let id = self.id.clone();
            // Saved quietly: the list shows drafts only for other conversations.
            self.messenger.update(cx, |m, _| {
                m.drafts.insert(id, text.clone());
            });
        }
        let m = self.messenger.read(cx);
        if text.trim().is_empty() {
            m.stop_typing();
        } else {
            m.typing(&self.id);
        }
        self.style_mentions(cx);
        self.update_mention(cx);
    }

    fn replace(
        &mut self,
        range: std::ops::Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composer.update(cx, |f, cx| {
            crate::spelling::replace(f, range, text, window, cx)
        });
    }

    fn update_mention(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self
            .thread
            .as_ref()
            .filter(|t| t.kind == invid_core::inbox::Kind::Group)
        else {
            self.mention = None;
            return;
        };
        let field = self.composer.read(cx);
        let buffer = field.buffer();
        let Some(caret) = crate::prompt::byte(&buffer.value, buffer.caret()) else {
            self.mention = None;
            return;
        };
        let me = self.me(cx);
        let found = logic::mention_query(field.value(), caret).map(|(range, typed)| {
            (
                range,
                logic::mention_candidates(typed, &thread.participants, me)
                    .into_iter()
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        });
        self.mention = found
            .filter(|(_, people)| !people.is_empty())
            .map(|(range, people)| Mention {
                range,
                people,
                active: 0,
            });
        cx.notify();
    }

    /// The conversation's members, by id and name.
    fn members(&self) -> Vec<(u64, String)> {
        (self.thread.iter())
            .flat_map(|t| t.participants.iter().map(|p| (p.id, p.username.clone())))
            .collect()
    }

    /// Draws members' @names in the box as the message will show them. They
    /// are the text itself, picked or typed, so nothing else about them
    /// differs from the rest.
    fn style_mentions(&mut self, cx: &mut Context<Self>) {
        let group = self.group(cx);
        let members = self.members();
        self.composer.update(cx, |field, cx| {
            let look = FieldStyle {
                weight: Some(FontWeight::SEMIBOLD),
                colour: Some(theme::WARN),
                background: Some(theme::WARN_TINT),
                ..FieldStyle::default()
            };
            let styles = (logic::spans(field.value(), group, &members).into_iter())
                .filter_map(|span| match span {
                    logic::Span::Mention(range, _) => Some((range, look.clone())),
                    _ => None,
                })
                .collect();
            field.set_styles(styles, cx);
        });
    }

    /// The profile card of a member mentioned.
    fn mentioned(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<crate::ui::profile_card::Person> {
        let person = (self.thread.as_ref()?.participants.iter())
            .find(|p| p.id == id)?
            .clone();
        let pictures = self.messenger.read(cx).pictures.clone();
        Some(crate::ui::profile_card::Person {
            id,
            status: Some(logic::presence_label(&person)),
            avatar: super::model::picture(&pictures, person.avatar.as_deref(), cx),
            name: person.username,
            ..Default::default()
        })
    }

    fn choose_mention(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.mention.take() else {
            return;
        };
        let Some(person) = m.people.get(i) else {
            return;
        };
        let text = format!("@{} ", person.username);
        self.replace(m.range, &text, window, cx);
        cx.notify();
    }

    /// Keys in the message box: the mention picker's, then Escape for the
    /// banner, and Up in an empty box to edit the last message.
    fn composer_key(&mut self, key: FieldKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(m) = &mut self.mention {
            let n = m.people.len();
            match key {
                FieldKey::Up => {
                    m.active = (m.active + n - 1) % n;
                    cx.notify();
                    return true;
                }
                FieldKey::Down => {
                    m.active = (m.active + 1) % n;
                    cx.notify();
                    return true;
                }
                FieldKey::Enter => {
                    // The message box is busy with this key: edit it after.
                    let (i, view) = (m.active, cx.weak_entity());
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |t, cx| t.choose_mention(i, window, cx));
                    });
                    return true;
                }
                FieldKey::Escape => {
                    self.mention = None;
                    cx.notify();
                    return true;
                }
                FieldKey::ShiftEnter => {}
            }
        }
        if key == FieldKey::Escape && self.banner.is_some() {
            let view = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |t, cx| t.cancel_banner(window, cx));
            });
            return true;
        }
        if key == FieldKey::Up {
            // The box is busy with the key: edit it after.
            let view = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |t, cx| t.edit_last(window, cx));
            });
        }
        false
    }

    /// Up in an empty box, replying to or editing nothing: edits the last
    /// message of one's own, as voice chat does.
    fn edit_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.banner.is_some() || self.blocked() || !self.composer_text(cx).is_empty() {
            return;
        }
        let me = self.me(cx);
        if let Some(m) = logic::last_editable(&self.entries, me).cloned() {
            self.start_edit(m, window, cx);
        }
    }

    fn cancel_banner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.banner.as_ref().is_some_and(|b| b.edit) {
            self.end_edit(window, cx);
        }
        self.banner = None;
        cx.notify();
    }

    fn end_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = self.kept_draft.take() {
            self.fill(&draft, window, cx);
        }
    }

    fn start_reply(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        if self.banner.as_ref().is_some_and(|b| b.edit) {
            self.end_edit(window, cx);
        }
        self.banner = Some(Banner {
            edit: false,
            message,
        });
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    fn start_edit(&mut self, message: Message, window: &mut Window, cx: &mut Context<Self>) {
        if message.text.is_empty() {
            return;
        }
        if self.kept_draft.is_none() {
            self.kept_draft = Some(self.composer_text(cx));
        }
        let text = message.text.clone();
        self.banner = Some(Banner {
            edit: true,
            message,
        });
        self.fill(&text, window, cx);
        cx.notify();
    }

    fn patch(&mut self, id: u64, change: impl FnOnce(&mut Message), cx: &mut Context<Self>) {
        if let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| !e.sending && e.message.id == id)
        {
            change(&mut e.message);
        }
        self.relayout(cx);
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mention.is_some() {
            return;
        }
        let text = self.composer_text(cx).trim().to_owned();
        self.messenger.read(cx).stop_typing();
        let current = self.banner.clone();
        if let Some(banner) = current.clone().filter(|b| b.edit) {
            let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
                return;
            };
            self.banner = None;
            self.end_edit(window, cx);
            if text.is_empty() {
                // Edited down to nothing: deleting the message is offered
                // instead, as in a channel's chat.
                if banner.message.media.is_empty() {
                    self.delete(banner.message.id, false, cx);
                }
                return;
            }
            if text == banner.message.text {
                return;
            }
            let job = inbox.edit(self.id.clone(), banner.message.id, text.clone());
            cx.spawn_in(window, async move |this, cx| {
                let result = job.await;
                let _ = this.update_in(cx, |t, window, cx| match result {
                    Ok((saved, at)) => {
                        t.patch(
                            banner.message.id,
                            |m| {
                                m.text = saved;
                                m.edited_at = Some(at);
                            },
                            cx,
                        );
                        t.messenger.update(cx, |m, cx| m.changed(cx));
                    }
                    Err(e) => {
                        fail("Couldn't edit the message", e, cx);
                        t.kept_draft = Some(t.composer_text(cx));
                        t.banner = Some(banner.clone());
                        t.fill(&text, window, cx);
                    }
                });
            })
            .detach();
            cx.notify();
            return;
        }
        self.send_new(text, current.map(|b| b.message), cx);
    }

    /// A new message or reply from what the box holds.
    fn send_new(&mut self, text: String, reply: Option<Message>, cx: &mut Context<Self>) {
        if text.is_empty() && self.pending.is_empty() {
            return;
        }
        if text.chars().count() > logic::MAX_LENGTH {
            toast::show(
                crate::ui::Toast::danger(
                    "Message not sent",
                    "Messages can be up to 4000 characters.",
                ),
                cx,
            );
            return;
        }
        // The box empties at once: what was in it is now a pending message
        // at the end of the conversation, and can't be sent twice.
        let photos = std::mem::take(&mut self.pending);
        self.banner = None;
        self.composer.update(cx, |f, cx| f.clear(cx));
        let mut draft = DmDraft::new(text, reply, chrono_now());
        draft.photos = photos
            .into_iter()
            .map(|p| PendingPhoto {
                key: p.key,
                photo: p.photo,
                image: p.image,
            })
            .collect();
        self.queue(draft, cx);
    }

    /// Shows a message as pending at the end of the conversation and sends
    /// it once those before it have gone.
    pub(super) fn queue(&mut self, draft: DmDraft, cx: &mut Context<Self>) {
        self.unread_from = None;
        self.list.set_follow_mode(gpui::FollowMode::Tail);
        let id = self.id.clone();
        self.messenger
            .update(cx, |m, cx| m.queue_send(id, client_msg_id(), draft, cx));
        self.sync_outbox(true, cx);
    }

    /// Brings the conversation's pending messages in from the Messenger:
    /// each shows as a pending row at the end, until the website's message
    /// takes its place (the photos already decoded kept for it).
    fn sync_outbox(&mut self, force: bool, cx: &mut Context<Self>) {
        let messenger = self.messenger.clone();
        let m = messenger.read(cx);
        let pending = m.pending(&self.id);
        let seen = {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for p in pending {
                (&p.key, &p.stage, p.draft.sent.is_some()).hash(&mut h);
                p.draft
                    .photos
                    .iter()
                    .for_each(|ph| ph.image.is_some().hash(&mut h));
            }
            h.finish()
        };
        if !force && seen == self.outbox_seen {
            return;
        }
        self.outbox_seen = seen;
        let me = m.me.clone();
        let landed: std::collections::HashSet<String> = self
            .entries
            .iter()
            .filter(|e| !e.sending)
            .filter_map(|e| e.message.client_msg_id.clone())
            .collect();
        self.entries.retain(|e| !e.sending);
        let mut shown = Vec::new();
        for p in pending {
            if let Some(saved) = &p.draft.sent {
                shown.push(p.key.clone());
                if landed.contains(&p.key) {
                    continue;
                }
                // The photos as decoded here stand for the sent ones, so the
                // picture doesn't load again.
                let images = saved.media.iter().filter(|m| m.kind == MediaKind::Image);
                for (media, sent) in images.zip(&p.draft.photos) {
                    if let (Some(key), Some(image)) = (media_key(media), sent.image.clone()) {
                        self.pictures
                            .entry(key)
                            .or_insert(Picture::Ready(image, sent.photo.clone()));
                    }
                }
                self.newest = self.newest.max(saved.id);
                self.entries.push(Entry {
                    message: saved.clone(),
                    sending: false,
                });
            } else if !landed.contains(&p.key) {
                self.entries.push(Entry {
                    message: pending_message(&me, &p.key, &p.draft),
                    sending: true,
                });
            } else if !p.stage.going() {
                // Given up on (or queued again by Retry), yet the website
                // lists it by its client id: it was sent. Dropped, so it
                // can't come back with Retry once the listing moves on.
                shown.push(p.key.clone());
            }
        }
        let _ = m;
        if !shown.is_empty() {
            let id = self.id.clone();
            messenger.update(cx, |m, cx| {
                for key in &shown {
                    m.remove_send(&id, key, cx);
                }
            });
            self.fetch_pictures(cx);
        }
        self.relayout(cx);
        // A stage that failed or came back changes the row's height.
        for (ix, (key, _)) in self.keys.iter().enumerate() {
            if matches!(key, LineKey::Message(k) if k.starts_with('c')) {
                self.list.remeasure_items(ix..ix + 1);
            }
        }
    }

    /// Retry on a pending message that couldn't be sent.
    fn retry_send(&mut self, client: &str, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.messenger
            .update(cx, |m, cx| m.retry_send(&id, client, cx));
    }

    /// Remove on a pending message that couldn't be sent.
    fn remove_send(&mut self, client: &str, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.messenger
            .update(cx, |m, cx| m.remove_send(&id, client, cx));
    }

    fn insert_emoji(&mut self, emoji: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |f, cx| {
            f.update_buffer(window, cx, |b| b.edit(None, emoji, false, None))
        });
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    // ---- Photos -----------------------------------------------------------------------

    fn blocked(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| t.blocked_either)
    }

    /// Add photos to the next message within the website's limits, saying
    /// why any were left out, as `addPhotos` did.
    fn add_photos(&mut self, found: Vec<(String, Result<Photo, Refused>)>, cx: &mut Context<Self>) {
        if found.is_empty() || self.blocked() {
            return;
        }
        let not_photo = found
            .iter()
            .any(|(_, r)| matches!(r, Err(Refused::NotPhoto)));
        let too_large = found
            .iter()
            .any(|(_, r)| matches!(r, Err(Refused::TooLarge)));
        let good: Vec<(String, Photo)> = found
            .into_iter()
            .filter_map(|(n, r)| r.ok().map(|p| (n, p)))
            .collect();
        let room = MAX_PHOTOS.saturating_sub(self.pending.len());
        // The same three toasts, in the same order, as 1.0.0's addFiles.
        if not_photo {
            toast::show(
                crate::ui::Toast::danger(
                    "Only photos can be attached",
                    "Use JPG, PNG, WebP or GIF.",
                ),
                cx,
            );
        } else if too_large {
            toast::show(
                crate::ui::Toast::danger(
                    "That photo is too large",
                    "Photos can be up to 10 MB each.",
                ),
                cx,
            );
        } else if good.len() > room {
            toast::show(
                crate::ui::Toast::danger(
                    format!("You can send up to {MAX_PHOTOS} photos at once"),
                    "",
                ),
                cx,
            );
        }
        for (name, photo) in good.into_iter().take(room) {
            let key = client_msg_id();
            let decode = photo.clone();
            let task = cx
                .background_executor()
                .spawn(async move { photo::decode(&decode, photo::INLINE_SIDE, false) });
            let k = key.clone();
            cx.spawn(async move |this, cx| {
                let image = task.await;
                let _ = this.update(cx, |t, cx| {
                    if let Some(p) = t.pending.iter_mut().find(|p| p.key == k) {
                        p.image = image;
                    } else {
                        // Sent before it was decoded: the pending message
                        // shows it now.
                        let id = t.id.clone();
                        t.messenger.update(cx, |m, cx| {
                            m.photo_decoded(&id, &k, image);
                            cx.notify();
                        });
                    }
                    cx.notify();
                });
            })
            .detach();
            self.pending.push(Pending {
                key,
                name,
                photo,
                image: None,
            });
        }
        cx.notify();
    }

    fn add_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let task = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .map(|p| {
                    let name = p
                        .file_name()
                        .map_or_else(|| "photo".into(), |n| n.to_string_lossy().into_owned());
                    let photo = Photo::read(&p).map_err(|_| Refused::of_path(&p));
                    (name, photo)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |t, cx| t.add_photos(found, cx));
        })
        .detach();
    }

    fn pick_photos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach photos".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = this.update(cx, |t, cx| t.add_paths(paths, cx));
            }
        })
        .detach();
    }

    /// A pasted picture is attached rather than pasted as text.
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut found = Vec::new();
        let mut paths = Vec::new();
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => found.push((
                    "Pasted photo".to_owned(),
                    Photo::from_bytes(image.bytes.clone()).map_err(|_| {
                        if image.bytes.len() > UPLOAD_BYTES {
                            Refused::TooLarge
                        } else {
                            Refused::NotPhoto
                        }
                    }),
                )),
                ClipboardEntry::ExternalPaths(p) => paths.extend(p.paths().iter().cloned()),
                ClipboardEntry::String(_) => {}
            }
        }
        if found.is_empty() && paths.is_empty() {
            return false;
        }
        self.add_photos(found, cx);
        if !paths.is_empty() {
            self.add_paths(paths, cx);
        }
        true
    }

    fn open_viewer(
        &mut self,
        key: String,
        image: Arc<RenderImage>,
        photo: Option<Photo>,
        cx: &mut Context<Self>,
    ) {
        // The viewer shows the photo larger than the message does.
        self.viewer = Some((key.clone(), image, photo.clone()));
        if let Some(photo) = photo {
            let task = cx
                .background_executor()
                .spawn(async move { photo::decode(&photo, photo::VIEW_SIDE, false) });
            cx.spawn(async move |this, cx| {
                if let Some(big) = task.await {
                    let _ = this.update(cx, |t, cx| {
                        if let Some(v) = t.viewer.as_mut().filter(|v| v.0 == key) {
                            v.1 = big;
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    fn photo_items(
        &self,
        key: String,
        image: Arc<RenderImage>,
        photo: Photo,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Vec<context_menu::Item> {
        let mut items = Vec::new();
        if open {
            let me = cx.weak_entity();
            let (k, i, p) = (key.clone(), image, photo.clone());
            items.push(
                context_menu::Item::action("Open photo", move |_, cx| {
                    let _ = me.update(cx, |t, cx| {
                        t.open_viewer(k.clone(), i.clone(), Some(p.clone()), cx)
                    });
                })
                .icon("open_in_full"),
            );
        }
        let copy = photo.clone();
        items.push(
            context_menu::Item::action("Copy photo", move |_, cx| {
                cx.write_to_clipboard(ClipboardItem::new_image(&photo::clipboard_image(&copy)));
                toast::show(crate::ui::Toast::done("Photo copied", ""), cx);
            })
            .icon("content_copy"),
        );
        items.push(
            context_menu::Item::action("Save photo", move |_, cx| {
                save_photo(&key, photo.clone(), cx)
            })
            .icon("download"),
        );
        items
    }

    // ---- Actions ----------------------------------------------------------------------

    fn react(&mut self, message: u64, emoji: String, cx: &mut Context<Self>) {
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let job = inbox.react(self.id.clone(), message, emoji);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |t, cx| match result {
                Ok(reactions) => t.patch(message, |m| m.reactions = reactions, cx),
                Err(e) => fail("Couldn't add the reaction", e, cx),
            });
        })
        .detach();
    }

    fn delete(&mut self, message: u64, skip: bool, cx: &mut Context<Self>) {
        if !skip {
            self.ask = Some((Ask::Delete(message), false));
            cx.notify();
            return;
        }
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let job = inbox.delete(self.id.clone(), message);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |t, cx| {
                match result {
                    Ok(()) => {
                        t.patch(
                            message,
                            |m| {
                                m.deleted = true;
                                m.text = logic::DELETED_TEXT.into();
                                m.media.clear();
                                m.reactions.clear();
                            },
                            cx,
                        );
                        t.messenger.update(cx, |m, cx| m.changed(cx));
                    }
                    Err(e) => fail("Couldn't delete the message", e, cx),
                }
                if matches!(t.ask, Some((Ask::Delete(id), _)) if id == message) {
                    t.ask = None;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn facts(&self, cx: &App) -> ThreadFacts {
        let t = self.thread.as_ref();
        let me = self.me(cx);
        let other = t.and_then(|t| {
            (t.kind != invid_core::inbox::Kind::Group)
                .then(|| t.participants.iter().find(|p| p.id != me && !p.is_me))
                .flatten()
        });
        ThreadFacts {
            group: self.group(cx),
            pinned: t.is_some_and(|t| t.pinned),
            muted: t.is_some_and(|t| t.muted),
            archived: t.is_some_and(|t| t.archived),
            owner: t.is_some_and(|t| t.owner),
            account_deleted: t.is_some_and(|t| t.account_deleted),
            blocked_by_me: t.is_some_and(|t| t.blocked_by_me),
            other: other.map(|p| p.username.clone()),
        }
    }

    fn other(&self, cx: &App) -> Option<Person> {
        let me = self.me(cx);
        let t = self.thread.as_ref()?;
        (t.kind != invid_core::inbox::Kind::Group)
            .then(|| {
                t.participants
                    .iter()
                    .find(|p| p.id != me && !p.is_me)
                    .cloned()
            })
            .flatten()
    }

    fn thread_action(&mut self, action: ThreadAction, cx: &mut Context<Self>) {
        self.menu_open = false;
        let Some(t) = self.thread.clone() else {
            return;
        };
        let change = match action {
            ThreadAction::Pin => Some(Change::Pin(!t.pinned)),
            ThreadAction::Mute => Some(Change::Mute(!t.muted)),
            ThreadAction::Archive => Some(Change::Archive(!t.archived)),
            ThreadAction::AddPeople => {
                let add_to = super::model::AddTo {
                    id: t.id.clone(),
                    name: t.name.clone(),
                    members: t.participants.iter().map(|p| p.id).collect(),
                };
                self.messenger.update(cx, |m, cx| {
                    m.show(
                        View::Compose {
                            to: Vec::new(),
                            add_to: Some(add_to),
                        },
                        cx,
                    )
                });
                None
            }
            ThreadAction::Details => {
                self.messenger.update(cx, |m, cx| {
                    let open = !m.details_open;
                    m.set_details(open, cx)
                });
                None
            }
            ThreadAction::Exit => {
                if t.kind == invid_core::inbox::Kind::Group {
                    self.ask = Some((Ask::Leave, false));
                } else if let Some(other) = self.other(cx) {
                    if t.blocked_by_me {
                        self.block(other.id, false, cx);
                    } else {
                        self.ask = Some((Ask::Block(other.id, other.username), false));
                    }
                }
                None
            }
        };
        if let Some(change) = change {
            let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
                return;
            };
            let job = inbox.change(self.id.clone(), change);
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |t, cx| match result {
                    Ok(()) => {
                        if let Some(thread) = &mut t.thread {
                            match change {
                                Change::Pin(on) => thread.pinned = on,
                                Change::Mute(on) => thread.muted = on,
                                Change::Archive(on) => thread.archived = on,
                            }
                        }
                        t.messenger.update(cx, |m, cx| m.changed(cx));
                        match change {
                            Change::Archive(true) => toast::show(
                                crate::ui::Toast::info(
                                    "Conversation archived",
                                    "It comes back when someone replies.",
                                ),
                                cx,
                            ),
                            Change::Archive(false) => {
                                toast::show(crate::ui::Toast::info("Moved to inbox", ""), cx)
                            }
                            _ => {}
                        }
                        cx.notify();
                    }
                    Err(e) => fail("Couldn't update the conversation", e, cx),
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn block(&mut self, user: u64, on: bool, cx: &mut Context<Self>) {
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let job = inbox.block(user, on);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |t, cx| {
                t.ask = None;
                match result {
                    Ok(()) => {
                        if let Some(thread) = &mut t.thread {
                            thread.blocked_by_me = on;
                            thread.blocked_either = on || thread.account_deleted;
                        }
                        t.watch(cx);
                    }
                    Err(e) => fail(if on { "Block failed" } else { "Unblock failed" }, e, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn confirmed(&mut self, cx: &mut Context<Self>) {
        let Some((ask, _)) = self.ask.clone() else {
            return;
        };
        self.ask = Some((ask.clone(), true));
        match ask {
            Ask::Delete(id) => self.delete(id, true, cx),
            Ask::Block(user, _) => self.block(user, true, cx),
            Ask::Leave => {
                let task = self
                    .messenger
                    .update(cx, |m, cx| m.leave(self.id.clone(), cx));
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _ = this.update(cx, |t, cx| {
                        t.ask = None;
                        if let Err(e) = result {
                            fail("Couldn't leave the conversation", e, cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn message_menu(
        &mut self,
        index: usize,
        at: Point<Pixels>,
        photo: Option<(String, Arc<RenderImage>, Photo)>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.entries.get(index).cloned() else {
            return;
        };
        let me = self.me(cx);
        let entries = logic::message_menu(
            &entry,
            MessageMenuContext {
                me,
                blocked: self.blocked(),
                photo: photo.is_some(),
                selection: !self.selection.is_empty(),
            },
        );
        if entries.is_empty() {
            return;
        }
        let view = cx.weak_entity();
        let message = entry.message.clone();
        let photo_for_run = photo.clone();
        let run: super::Run<MessageAction> = Rc::new(move |action, window, cx| {
            let message = message.clone();
            let photo = photo_for_run.clone();
            let _ = view.update(cx, |t, cx| match action {
                MessageAction::OpenPhoto => {
                    if let Some((k, i, p)) = photo {
                        t.open_viewer(k, i, Some(p), cx);
                    }
                }
                MessageAction::CopyPhoto => {
                    if let Some((_, _, p)) = photo {
                        cx.write_to_clipboard(ClipboardItem::new_image(&photo::clipboard_image(
                            &p,
                        )));
                        toast::show(crate::ui::Toast::done("Photo copied", ""), cx);
                    }
                }
                MessageAction::SavePhoto => {
                    if let Some((k, _, p)) = photo {
                        save_photo(&k, p, cx);
                    }
                }
                MessageAction::Reply => t.start_reply(message, window, cx),
                MessageAction::Edit => t.start_edit(message, window, cx),
                MessageAction::Copy => {
                    t.selection.copy(cx);
                }
                MessageAction::CopyText => {
                    cx.write_to_clipboard(ClipboardItem::new_string(message.text.clone()))
                }
                MessageAction::Profile => {
                    if let Some(id) = message.sender_id {
                        open_site(&profile_path(id), cx);
                    }
                }
                MessageAction::Delete => {
                    let shift = window.modifiers().shift;
                    t.delete(message.id, shift, cx)
                }
            });
        });
        let reactions = self
            .thread
            .as_ref()
            .map(|t| t.reactions.clone())
            .unwrap_or_default();
        let view = cx.weak_entity();
        let id = entry.message.id;
        let react: super::React = (
            reactions,
            Rc::new(move |emoji, _, cx| {
                let _ = view.update(cx, |t, cx| t.react(id, emoji, cx));
            }),
        );
        let items = menu_items(entries, run, Some(react));
        context_menu::open_message(at, items, keyboard, cx.entity_id(), id, window, cx);
    }

    fn jump_to(&mut self, message: u64) {
        let key = LineKey::Message(format!("m{message}"));
        if let Some(i) = self.keys.iter().position(|(k, _)| *k == key) {
            self.list.scroll_to(ListOffset {
                item_ix: i,
                offset_in_item: gpui::px(0.),
            });
        }
    }

    // ---- Drawing ------------------------------------------------------------------------

    fn render_line(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(line) = self.lines.get(ix).cloned() else {
            return div().into_any_element();
        };
        match line {
            Line::Older => {
                let loading = self.older.is_some();
                // The ring takes the button's place, at the same height.
                div()
                    .flex()
                    .justify_center()
                    .items_center()
                    .min_h(sp(52.))
                    .pt(sp(4.))
                    .px(sp(20.))
                    .pb(sp(12.))
                    .child(if loading {
                        crate::ui::history::loading_row("Loading earlier messages…")
                            .into_any_element()
                    } else {
                        Button::new("older", "Load earlier messages")
                            .on_click(cx.listener(|t, _, _, cx| t.load_older(cx)))
                            .into_any_element()
                    })
                    .into_any_element()
            }
            Line::Intro => self.intro(cx),
            Line::NoMatches => div()
                .flex()
                .flex_col()
                .items_center()
                .py(sp(64.))
                .px(sp(24.))
                .text_color(theme::TEXT_3)
                .text_center()
                .child(format!("No messages match \"{}\".", self.needle.trim()))
                .into_any_element(),
            Line::Day(i) => divider(
                local_time::day_label(self.entries[i].message.created_at),
                false,
            ),
            Line::New(_) => divider("New messages".into(), true),
            Line::System(i) => {
                let text = self.entries[i].message.text.clone();
                // 1.0.0's 4px margins collapse into a divider's 12px or the
                // previous system line's 4px above it.
                let collapsed = ix > 0
                    && matches!(
                        self.lines.get(ix - 1),
                        Some(Line::Day(_) | Line::New(_) | Line::System(_))
                    );
                div()
                    .id(("system", ix))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(sp(6.))
                    .mt(sp(if collapsed { 0. } else { 4. }))
                    .mb(sp(
                        if matches!(self.lines.get(ix + 1), Some(Line::Day(_) | Line::New(_))) {
                            0.
                        } else {
                            4.
                        },
                    ))
                    .px(sp(20.))
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(Icon::new("info").size(sp(15.)).color(theme::TEXT_3))
                    .child(text)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |t, e: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            t.message_menu(i, e.position, None, false, window, cx)
                        }),
                    )
                    .into_any_element()
            }
            Line::Message(i, head) => self.message(i, head, window, cx),
            Line::Seen => {
                let (seen, text) = self.seen(cx).unwrap_or_default();
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(sp(4.))
                    .pt(sp(2.))
                    .pr(sp(20.))
                    .pl(sp(68.))
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(
                        Icon::new(if seen { "done_all" } else { "done" })
                            .size(sp(14.))
                            .color(if seen { theme::ONLINE } else { theme::TEXT_3 }),
                    )
                    .child(text)
                    .into_any_element()
            }
        }
    }

    fn title(&self, cx: &App) -> String {
        self.thread
            .as_ref()
            .map(|t| t.name.clone())
            .or_else(|| {
                self.messenger
                    .read(cx)
                    .row(&self.id)
                    .map(|r| r.name.clone())
            })
            .unwrap_or_else(|| "Conversation".into())
    }

    fn intro(&self, cx: &App) -> AnyElement {
        let title = self.title(cx);
        let group = self.group(cx);
        div()
            .flex()
            .flex_col()
            .gap(sp(6.))
            .pt(sp(8.))
            .px(sp(20.))
            .pb(sp(16.))
            .child(
                Avatar::new(title.clone())
                    .icon(if group { "group" } else { "person" })
                    .size(sp(48.)),
            )
            .child(
                div()
                    .text_size(sp(18.))
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.5))
                    .child(title.clone()),
            )
            .child(
                div()
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT_3)
                    .child(if group {
                        "This is the start of the group conversation.".to_owned()
                    } else {
                        format!("This is the start of your conversation with {title}.")
                    }),
            )
            .into_any_element()
    }

    fn message_focus(&mut self, key: &str, cx: &mut App) -> FocusHandle {
        self.focus
            .entry(key.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn message(
        &mut self,
        i: usize,
        head: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = self.entries[i].clone();
        let m = &entry.message;
        let me = self.me(cx);
        let mine = m.sender_id == Some(me);
        let group = self.group(cx);
        let my_name = self.messenger.read(cx).me.username.clone();
        let mention = group && !mine && !m.deleted && logic::mentions_me(&m.text, &my_name);
        let key = key_of(&entry);
        let handle = self.message_focus(&key, cx);
        let focused = handle.contains_focused(window, cx);
        let selected = context_menu::message_selected(cx.entity_id(), m.id, cx);
        let hovered = self.hovered.contains(&key) || focused || selected;
        let author = m
            .sender
            .clone()
            .unwrap_or_else(|| logic::DELETED_USER.into());
        let pictures = self.messenger.read(cx).pictures.clone();
        let avatar_picture = super::model::picture(&pictures, m.sender_avatar.as_deref(), cx);
        let members = self.members();
        let usable = !m.deleted && !entry.sending;
        let blocked = self.blocked();
        let lead: AnyElement = if head {
            let mut a = Avatar::new(author.clone()).size(theme::CONTROL).round(true);
            if let Some(p) = avatar_picture.clone() {
                a = a.picture(p);
            }
            a.into_any_element()
        } else {
            div()
                .flex()
                .flex_none()
                .justify_end()
                .w(sp(36.))
                .min_w_0()
                .pt(sp(4.))
                .text_size(sp(10.))
                .text_color(theme::TEXT_3)
                .whitespace_nowrap()
                .when(!hovered, |d| d.opacity(0.))
                .child(local_time::clock_time(m.created_at))
                .into_any_element()
        };
        let reply = m.reply_to.clone().map(|r| {
            let target = r.id;
            div()
                .id(("reply", i))
                .keyboard()
                .flex()
                .items_center()
                .gap(sp(4.))
                .max_w_full()
                .py(sp(8.))
                .px(sp(12.))
                .border_l_2()
                .border_color(theme::CONTROL_HOVER)
                .rounded_r(theme::RADIUS_CONTROL)
                .bg(theme::SURFACE)
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .cursor_pointer()
                .child(Icon::new("reply").size(sp(15.)).color(theme::TEXT_3))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme::TEXT_2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(
                            r.sender
                                .clone()
                                .unwrap_or_else(|| logic::DELETED_USER.into()),
                        ),
                )
                .child(div().min_w_0().truncate().child(if r.deleted {
                    logic::DELETED_REPLY_TEXT.to_owned()
                } else if r.preview.is_empty() {
                    "Attachment".to_owned()
                } else {
                    logic::one_line(&r.preview)
                }))
                .on_click(cx.listener(move |t, _, _, cx| {
                    t.jump_to(target);
                    cx.notify();
                }))
        });
        let meta = head.then(|| {
            let profile_name = author.clone();
            let message_id = m.id;
            let status = self
                .thread
                .as_ref()
                .and_then(|t| t.participants.iter().find(|p| Some(p.id) == m.sender_id))
                .map(logic::presence_label);
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x(sp(8.))
                .gap_y(sp(4.))
                .child(
                    div()
                        .id(("dm-author", i))
                        .font_weight(FontWeight::BOLD)
                        // As on the website: red for you, white for them.
                        .text_color(if mine {
                            theme::ACCENT_TEXT
                        } else {
                            theme::TEXT
                        })
                        .when_some(m.sender_id.filter(|id| *id != 0), |d, id| {
                            d.keyboard()
                                .role(gpui::Role::Button)
                                .aria_label(format!("Show profile for {profile_name}"))
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .on_hover({
                                    let name = profile_name.clone();
                                    move |hovered, _, cx| {
                                        crate::ui::profile_card::hover(id, &name, *hovered, cx)
                                    }
                                })
                                .on_click(move |event, window, cx| {
                                    crate::ui::profile_card::show(
                                        format!("dm-author-{message_id}"),
                                        crate::ui::profile_card::Person {
                                            id,
                                            name: profile_name.clone(),
                                            status: status.clone(),
                                            avatar: avatar_picture.clone(),
                                            ..Default::default()
                                        },
                                        event,
                                        window,
                                        cx,
                                    );
                                })
                        })
                        .child(author.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(local_time::message_time(m.created_at)),
                )
        });
        let text = (!m.text.is_empty() || m.deleted).then(|| {
            if m.deleted {
                div()
                    .text_color(theme::TEXT_3)
                    .italic()
                    .line_height(relative(1.55))
                    .child(logic::DELETED_TEXT)
                    .into_any_element()
            } else {
                body(
                    ("text", i),
                    &m.text,
                    group,
                    &members,
                    m.edited_at.is_some(),
                    entry.sending,
                    i as u64,
                    &self.selection,
                    m.id,
                    cx.weak_entity(),
                )
            }
        });
        let media = (!m.deleted)
            .then(|| self.attachments(i, &entry, cx))
            .flatten();
        let reactions = (!m.reactions.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(sp(4.))
                .children(m.reactions.iter().enumerate().map(|(r, reaction)| {
                    let reacted = reaction.users.contains(&me);
                    let emoji = reaction.emoji.clone();
                    let id = m.id;
                    div()
                        .id(("reaction", i * 64 + r))
                        .keyboard()
                        .role(gpui::Role::Button)
                        .aria_label(SharedString::from(format!(
                            "{}, {} {}",
                            reaction.emoji,
                            reaction.count,
                            if reaction.count == 1 {
                                "reaction"
                            } else {
                                "reactions"
                            }
                        )))
                        .aria_toggled(if reacted {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .flex()
                        .items_center()
                        .gap(sp(4.))
                        .h(sp(24.))
                        .px(sp(6.))
                        .border_1()
                        .border_color(if reacted {
                            theme::ACCENT_LINE
                        } else {
                            theme::CONTROL_BORDER
                        })
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(if reacted {
                            theme::ACCENT_TINT
                        } else {
                            theme::SUNKEN
                        })
                        .text_size(theme::TEXT_CONTROL)
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .hover(|s| s.border_color(theme::CONTROL_HOVER))
                        .child(reaction.emoji.clone())
                        .child(reaction.count.to_string())
                        .on_click(cx.listener(move |t, _, _, cx| t.react(id, emoji.clone(), cx)))
                }))
        });
        let toolbar = (hovered && usable && !blocked).then(|| {
            let bar = self.toolbar(i, &entry, window, cx);
            context_menu::raised(bar, context_menu::TOOLBAR_RAISE, 0.)
        });
        let hover_key = key.clone();
        div()
            .id(SharedString::from(format!("message-{key}")))
            .track_focus(&handle)
            .role(gpui::Role::ListItem)
            .aria_label(SharedString::from(format!("{author}: {}", m.text)))
            .relative()
            .w_full()
            .when(usable && !blocked, |d| d.min_h(sp(34.)))
            .flex()
            .items_start()
            .gap(sp(12.))
            .pt(sp(if head { 6. } else { 2. }))
            .pb(sp(2.))
            .px(sp(20.))
            .when(mention, |d| {
                d.bg(theme::WARN_TINT)
                    .shadow(theme::inset_left(theme::WARN))
            })
            .when(!mention && hovered, |d| d.bg(theme::SUNKEN))
            .when(selected, |d| {
                d.bg(theme::ACCENT_TINT)
                    .shadow(theme::inset_left(theme::ACCENT))
            })
            .on_hover(cx.listener(move |t, on: &bool, _, cx| {
                context_menu::MessageHover::changed(
                    t,
                    |t| &mut t.hovered,
                    hover_key.clone(),
                    context_menu::Over::Row,
                    *on,
                    cx,
                );
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |t, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    t.message_menu(i, e.position, None, false, window, cx)
                }),
            )
            .on_key_down(cx.listener(move |t, e: &KeyDownEvent, window, cx| {
                if menu_key(&e.keystroke) {
                    cx.stop_propagation();
                    let at = t.list.bounds_for_item(ix_of(&t.keys, &key)).map_or(
                        window.mouse_position(),
                        |b| {
                            b.origin + point(theme::scaled(68., window), theme::scaled(20., window))
                        },
                    );
                    t.message_menu(i, at, None, true, window, cx);
                }
            }))
            .child(lead)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .items_start()
                    .gap(sp(6.))
                    .min_w_0()
                    .children(reply)
                    .children(meta)
                    .children(text)
                    .children(media)
                    .children(reactions),
            )
            .children(toolbar)
            .when(
                focused && window.last_input_was_keyboard() && handle.is_focused(window),
                |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .border_2()
                            .border_color(theme::ACCENT_LINE),
                    )
                },
            )
            .into_any_element()
    }

    fn toolbar(
        &self,
        i: usize,
        entry: &Entry,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = &entry.message;
        let mine = m.sender_id == Some(self.me(cx));
        let reactions = self
            .thread
            .as_ref()
            .map(|t| t.reactions.clone())
            .unwrap_or_default();
        let id = m.id;
        let (reply, edit) = (m.clone(), m.clone());
        let row = key_of(entry);
        crate::ui::context_menu::message_toolbar()
            .on_hover(cx.listener(move |t, on: &bool, _, cx| {
                context_menu::MessageHover::changed(
                    t,
                    |t| &mut t.hovered,
                    row.clone(),
                    context_menu::Over::Toolbar,
                    *on,
                    cx,
                );
            }))
            .children(reactions.into_iter().enumerate().map(|(r, emoji)| {
                let pick = emoji.clone();
                // Tab stops, as 1.0.0's buttons were (17-message-keyboard).
                let handle = crate::ui::focus::handle(
                    SharedString::from(format!("toolbar-emoji-{id}-{r}")),
                    window,
                    cx,
                );
                let ring = crate::ui::focus::visible(&handle, window);
                let label = SharedString::from(format!("React {emoji}"));
                div()
                    .id(("toolbar-emoji", r))
                    .track_focus(&handle)
                    .relative()
                    .when(ring, |d| {
                        d.child(crate::ui::focus::ring(theme::RADIUS_CONTROL))
                    })
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .tooltip(tooltip(label))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(sp(28.))
                    .rounded(theme::RADIUS_CONTROL)
                    .text_size(sp(16.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::OVERLAY))
                    .child(emoji)
                    .on_click(cx.listener(move |t, _, _, cx| t.react(id, pick.clone(), cx)))
            }))
            .child(
                div()
                    .w(sp(1.))
                    .h(sp(18.))
                    .mx(sp(2.))
                    .bg(theme::CONTROL_BORDER),
            )
            .child(
                IconButton::new(("tb-reply", i), "reply", "Reply")
                    .size(IconButtonSize::Small)
                    .icon_size(sp(18.))
                    .on_click(cx.listener(move |t, _, window, cx| {
                        t.start_reply(reply.clone(), window, cx)
                    })),
            )
            .when(mine && !m.text.is_empty(), |d| {
                d.child(
                    IconButton::new(("tb-edit", i), "edit", "Edit")
                        .size(IconButtonSize::Small)
                        .icon_size(sp(18.))
                        .on_click(cx.listener(move |t, _, window, cx| {
                            t.start_edit(edit.clone(), window, cx)
                        })),
                )
            })
            .when(mine, |d| {
                d.child(
                    div()
                        .id(("tb-delete", i))
                        .keyboard()
                        .role(gpui::Role::Button)
                        .aria_label("Delete")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(theme::CONTROL_SM)
                        .rounded(theme::RADIUS_CONTROL)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::OVERLAY))
                        .tooltip(tooltip("Delete (hold Shift to skip the question)"))
                        .child(Icon::new("delete").size(sp(18.)).color(theme::TEXT_2))
                        .on_click(cx.listener(move |t, e: &ClickEvent, _, cx| {
                            t.delete(id, e.modifiers().shift, cx)
                        })),
                )
            })
            .child(
                IconButton::new(("tb-more", i), "more_horiz", "More message actions")
                    .size(IconButtonSize::Small)
                    .icon_size(sp(18.))
                    .expanded(crate::ui::context_menu::opened(&format!("tb-more-{i}"), cx))
                    .on_click(cx.listener(move |t, e: &ClickEvent, window, cx| {
                        use crate::ui::context_menu as menu;
                        let key = SharedString::from(format!("tb-more-{i}"));
                        if menu::toggle(key.clone(), e, window, cx) {
                            let at = e.position();
                            t.message_menu(i, at, None, e.mouse_position().is_none(), window, cx);
                            menu::opened_by(key, cx);
                        }
                    })),
            )
            .into_any_element()
    }

    fn attachments(
        &mut self,
        i: usize,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let m = &entry.message;
        if entry.sending {
            return self.pending_attachments(i, entry, cx);
        }
        if m.media.is_empty() && m.pending_attachments == 0 {
            return None;
        }
        let mut children: Vec<AnyElement> = Vec::new();
        for (n, media) in m.media.iter().enumerate() {
            let id = i * 16 + n;
            if media.kind == MediaKind::Image {
                let Some(key) = media_key(media) else {
                    children
                        .push(attachment("image", "Photo unavailable", None).into_any_element());
                    continue;
                };
                match self.pictures.get(&key).cloned() {
                    Some(Picture::Ready(image, photo)) => {
                        let (w, h) = photo::fitted(&image, 320., 280.);
                        let (k1, i1, p1) = (key.clone(), image.clone(), photo.clone());
                        let (k2, i2, p2) = (key, image.clone(), photo);
                        children.push(
                            img(ImageSource::Render(image))
                                .id(("photo", id))
                                .w(sp(w))
                                .h(sp(h))
                                .border_1()
                                .border_color(theme::BORDER)
                                .rounded(theme::RADIUS_CONTROL)
                                .cursor(gpui::CursorStyle::PointingHand)
                                .on_click(cx.listener(move |t, _, _, cx| {
                                    t.open_viewer(k1.clone(), i1.clone(), Some(p1.clone()), cx)
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |t, e: &gpui::MouseDownEvent, window, cx| {
                                        cx.stop_propagation();
                                        t.message_menu(
                                            i,
                                            e.position,
                                            Some((k2.clone(), i2.clone(), p2.clone())),
                                            false,
                                            window,
                                            cx,
                                        )
                                    }),
                                )
                                .into_any_element(),
                        );
                    }
                    Some(Picture::Failed) => children
                        .push(attachment("image", "Photo unavailable", None).into_any_element()),
                    _ => children.push(
                        div()
                            .id(("photo-loading", id))
                            .role(gpui::Role::Image)
                            .aria_label("Loading photo")
                            .w(sp(200.))
                            .h(sp(140.))
                            .border_1()
                            .border_color(theme::BORDER)
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(theme::SURFACE)
                            .into_any_element(),
                    ),
                }
            } else if media.kind == MediaKind::Audio {
                let element = self.voice_note((m.id, n), media, cx);
                children.push(element);
            } else {
                let (icon, label) = match media.kind {
                    MediaKind::Video => ("perm_media", "Video · open on invid.au"),
                    _ => ("perm_media", "Attachment · open on invid.au"),
                };
                children.push(attachment(icon, label, Some(("file", id))).into_any_element());
            }
        }
        if m.pending_attachments > 0 {
            children
                .push(attachment("perm_media", "Attachment processing", None).into_any_element());
        }
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap(sp(6.))
                .children(children)
                .into_any_element(),
        )
    }

    /// A pending message's photos or voice message, from this computer,
    /// with how far they have got (`ui::pending_media`), and the line
    /// saying where the message is.
    fn pending_attachments(
        &mut self,
        i: usize,
        entry: &Entry,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use crate::ui::pending_media::{PendingStatus, PendingTile, Tile};
        let client = entry.message.client_msg_id.clone()?;
        let m = self.messenger.read(cx);
        let p = m.pending(&self.id).iter().find(|p| p.key == client)?;
        let stage = p.stage.clone();
        let mut tiles: Vec<AnyElement> = Vec::new();
        for (n, sent) in p.draft.photos.iter().enumerate() {
            // The size the sent photo will have, so nothing moves.
            let size = sent
                .image
                .as_ref()
                .map_or((200., 140.), |image| photo::fitted(image, 320., 280.));
            tiles.push(
                PendingTile::new(
                    ("pending-photo", i * 16 + n),
                    Tile::Picture(sent.image.clone()),
                    &stage,
                    size,
                )
                .into_any_element(),
            );
        }
        if let Some(note) = &p.draft.note {
            tiles.push(
                PendingTile::new(
                    ("pending-note", i),
                    Tile::File {
                        icon: "mic".into(),
                        name: "Voice message".into(),
                        detail: crate::ui::voice_note::clock(note.seconds).into(),
                    },
                    &stage,
                    (0., 0.),
                )
                .into_any_element(),
            );
        }
        let (retry, remove) = (client.clone(), client);
        let status = PendingStatus::new(("pending-status", i), &stage)
            .on_retry({
                let this = cx.entity().downgrade();
                move |_, cx| {
                    let _ = this.update(cx, |t, cx| t.retry_send(&retry, cx));
                }
            })
            .on_remove({
                let this = cx.entity().downgrade();
                move |_, cx| {
                    let _ = this.update(cx, |t, cx| t.remove_send(&remove, cx));
                }
            });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(sp(6.))
                .when(!tiles.is_empty(), |d| {
                    d.child(div().flex().flex_wrap().gap(sp(6.)).children(tiles))
                })
                .child(status)
                .into_any_element(),
        )
    }

    fn head(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.title(cx);
        let group = self.group(cx);
        let other = self.other(cx);
        let m = self.messenger.read(cx);
        let row = m.row(&self.id).cloned();
        let details_open = m.details_open;
        let pictures = m.pictures.clone();
        // Who is typing shows above the message box, not here: the header
        // keeps saying who this is and whether they are online.
        let sub = match &self.thread {
            None => String::new(),
            Some(t) if group => format!("{} members", t.participants.len()),
            Some(_) => other
                .as_ref()
                .map_or("Offline".into(), logic::presence_label),
        };
        let avatar_url = other.as_ref().and_then(|o| o.avatar.clone()).or_else(|| {
            (!group)
                .then(|| {
                    row.as_ref()
                        .and_then(|r| r.primary.as_ref()?.avatar.clone())
                })
                .flatten()
        });
        let mut avatar =
            Avatar::new(other.as_ref().map_or(title.clone(), |o| o.username.clone())).size(sp(32.));
        if group {
            avatar = avatar.icon("group");
        } else {
            avatar = avatar.presence(Some(presence(
                other
                    .as_ref()
                    .and_then(|o| o.presence)
                    .or(row.as_ref().and_then(|r| r.presence)),
            )));
            if let Some(p) = super::model::picture(&pictures, avatar_url.as_deref(), cx) {
                avatar = avatar.picture(p);
            }
        }
        let narrow = window.viewport_size().width < theme::scaled(1100., window);
        let find_focused = self.find.read(cx).is_focused(window);
        let count = if self.searching() {
            let n = logic::shown(&self.entries, &self.needle).len();
            Some(format!("{n} {}", if n == 1 { "match" } else { "matches" }))
        } else {
            None
        };
        let find = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(sp(6.))
            .w(sp(if narrow { 160. } else { 220. }))
            .h(theme::CONTROL_SM)
            .mr(sp(4.))
            .px(sp(8.))
            .border_1()
            .border_color(if find_focused {
                theme::ACCENT
            } else {
                theme::CONTROL_BORDER
            })
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .text_color(theme::TEXT_3)
            .text_size(theme::TEXT_META)
            .child(Icon::new("search").size(sp(17.)).color(theme::TEXT_3))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::TEXT_CONTROL)
                    .child(self.find.clone()),
            )
            .children(count.map(|c| div().flex_none().child(c)));
        let facts = self.facts(cx);
        let menu_open = self.menu_open && self.thread.is_some();
        let entries = logic::thread_menu(&facts, details_open);
        let me = cx.weak_entity();
        let menu = popover_surface()
            .id("thread-menu")
            .role(gpui::Role::Menu)
            .w(sp(220.))
            .p(sp(6.))
            .flex()
            .flex_col()
            .gap(sp(2.))
            .children(entries.into_iter().enumerate().map(|(n, e)| {
                match e {
                    logic::MenuEntry::Item {
                        action,
                        icon,
                        label,
                        danger,
                        ..
                    } => MenuRow::new(("thread-menu", n), label)
                        .icon(icon)
                        .danger(danger)
                        .on_click(cx.listener(move |t, _, _, cx| t.thread_action(action, cx)))
                        .into_any_element(),
                    _ => crate::ui::menu_rule().into_any_element(),
                }
            }));
        let more = Popover::new(
            "thread-more",
            menu_open,
            IconButton::new(
                "thread-more-button",
                "more_horiz",
                "More conversation actions",
            )
            .outlined()
            .expanded(menu_open)
            .on_click(cx.listener(|t, _, _, cx| {
                if t.thread.is_some() {
                    t.menu_open = !t.menu_open;
                    cx.notify();
                }
            })),
            move |_, cx| {
                let _ = me.update(cx, |t, cx| {
                    t.menu_open = false;
                    cx.notify();
                });
            },
        )
        .placement(Placement::BelowEnd)
        .gap(sp(6.))
        .content(menu);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(sp(12.))
            .h(theme::PANE_HEAD)
            .pl(sp(16.))
            .pr(sp(8.))
            .border_b_1()
            .border_color(theme::BORDER)
            .child(avatar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.3))
                            .truncate()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .truncate()
                            .child(sub),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(sp(2.))
                    .child(find)
                    .child(
                        IconButton::new("details", "info", "Conversation details")
                            .active(details_open)
                            .on_click(cx.listener(|t, _, _, cx| {
                                t.messenger.update(cx, |m, cx| {
                                    let open = !m.details_open;
                                    m.set_details(open, cx)
                                })
                            })),
                    )
                    .child(more),
            )
    }

    fn composer_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(thread) = &self.thread else {
            return div().into_any_element();
        };
        if thread.blocked_either {
            return div()
                .flex_none()
                .px(sp(16.))
                .pb(sp(16.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.))
                        .py(sp(12.))
                        .px(sp(14.))
                        .border_1()
                        .border_color(theme::CONTROL_BORDER)
                        .rounded(theme::RADIUS_PANEL)
                        .bg(theme::SUNKEN)
                        .text_color(theme::TEXT_3)
                        .text_size(theme::TEXT_CONTROL)
                        .child(Icon::new("block").size(sp(18.)).color(theme::TEXT_3))
                        .child(logic::blocked_notice(
                            thread.account_deleted,
                            thread.blocked_by_me,
                        )),
                )
                .into_any_element();
        }
        let focused = self.composer.read(cx).is_focused(window);
        let editing = self.banner.as_ref().is_some_and(|b| b.edit);
        let banner = self.banner.clone().map(|b| {
            div()
                .flex()
                .items_center()
                .gap(sp(8.))
                .py(sp(8.))
                .px(sp(12.))
                .border_b_1()
                .border_color(theme::BORDER)
                .bg(theme::RAISED)
                .text_color(theme::TEXT_3)
                .text_size(theme::TEXT_META)
                .child(
                    Icon::new(if b.edit { "edit" } else { "reply" })
                        .size(sp(16.))
                        .color(theme::TEXT_3),
                )
                .child(if b.edit {
                    div().flex_none().child("Editing message")
                } else {
                    div().flex().flex_none().child("Replying to\u{a0}").child(
                        div()
                            .text_color(theme::TEXT)
                            .font_weight(FontWeight::BOLD)
                            .child(
                                b.message
                                    .sender
                                    .clone()
                                    .unwrap_or_else(|| logic::DELETED_USER.into()),
                            ),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(logic::one_line(&b.message.text)),
                )
                .child(
                    IconButton::new("banner-cancel", "close", "Cancel")
                        .size(IconButtonSize::Small)
                        .icon_size(sp(16.))
                        .on_click(cx.listener(|t, _, window, cx| t.cancel_banner(window, cx))),
                )
        });
        // Discord's attachment cards: a fixed card per photo, cropped to its
        // own box, with its name under it and its action inside the corner.
        const CARD: f32 = 176.;
        const THUMB: f32 = 136.;
        let files = (!self.pending.is_empty() && !editing).then(|| {
            div()
                .id("composer-files")
                .role(gpui::Role::List)
                .aria_label("Photos to send")
                .flex()
                .gap(sp(12.))
                .p(sp(12.))
                .overflow_x_scroll()
                .border_b_1()
                .border_color(theme::BORDER)
                .children(self.pending.iter().enumerate().map(|(n, p)| {
                    let key = p.key.clone();
                    let thumb = div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(sp(THUMB))
                        .overflow_hidden()
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::SURFACE)
                        .children(p.image.clone().map(|image| {
                            img(ImageSource::Render(image))
                                .size_full()
                                .object_fit(gpui::ObjectFit::Cover)
                        }));
                    div()
                        .id(("pending", n))
                        .role(gpui::Role::ListItem)
                        .aria_label(SharedString::from(p.name.clone()))
                        .relative()
                        .flex()
                        .flex_none()
                        .flex_col()
                        .gap(sp(6.))
                        .w(sp(CARD))
                        .p(sp(8.))
                        .rounded(theme::RADIUS_PANEL)
                        .bg(theme::RAISED)
                        .child(thumb)
                        .child(
                            div()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_2)
                                .truncate()
                                .child(p.name.clone()),
                        )
                        .child(
                            div()
                                .id(("pending-remove", n))
                                .keyboard()
                                .role(gpui::Role::Button)
                                .aria_label(SharedString::from(format!("Remove {}", p.name)))
                                .absolute()
                                .top(sp(12.))
                                .right(sp(12.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(sp(28.))
                                .border_1()
                                .border_color(theme::CONTROL_BORDER)
                                .rounded(theme::RADIUS_CONTROL)
                                .bg(theme::OVERLAY)
                                .cursor_pointer()
                                .tooltip(tooltip("Remove"))
                                .hover(|s| s.bg(theme::ACCENT).border_color(theme::ACCENT))
                                .child(Icon::new("delete").size(sp(16.)).color(theme::TEXT))
                                .on_click(cx.listener(move |t, _, window, cx| {
                                    t.pending.retain(|p| p.key != key);
                                    window.focus(&t.composer.focus_handle(cx), cx);
                                    cx.notify();
                                })),
                        )
                }))
                .when(self.pending.len() < MAX_PHOTOS, |d| {
                    d.child(
                        div()
                            .id("pending-add")
                            .keyboard()
                            .role(gpui::Role::Button)
                            .aria_label("Add another photo")
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .w(sp(CARD))
                            .min_h(sp(THUMB + 46.))
                            .border_1()
                            .border_dashed()
                            .border_color(theme::CONTROL_BORDER)
                            .rounded(theme::RADIUS_PANEL)
                            .cursor_pointer()
                            .tooltip(tooltip("Add another photo"))
                            .hover(|s| s.bg(theme::RAISED).border_color(theme::CONTROL_HOVER))
                            .child(Icon::new("add").size(sp(24.)).color(theme::TEXT_3))
                            .on_click(cx.listener(|t, _, window, cx| t.pick_photos(window, cx))),
                    )
                })
        });
        // `.composer__emojis`: a grid of columns at least 34px wide that
        // share the row, 2px apart.
        let inner = self.picker_width.get();
        let cols = ((inner + 2.) / 36.).floor().max(1.);
        let cell = if inner > 0. {
            (inner - (cols - 1.) * 2.) / cols
        } else {
            36.
        };
        let measured = self.picker_width.clone();
        let picker = self.picker_open.then(|| {
            div()
                .id("emoji-picker")
                .relative()
                .flex()
                .flex_wrap()
                .gap(sp(2.))
                .pt(sp(8.))
                .px(sp(12.))
                .pb(sp(4.))
                .border_t_1()
                .border_color(theme::BORDER)
                .children(PICKER.iter().enumerate().map(|(n, emoji)| {
                    let emoji = *emoji;
                    div()
                        .id(("emoji", n))
                        .role(gpui::Role::Button)
                        .aria_label(emoji)
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(sp(cell))
                        .h(sp(34.))
                        .rounded(theme::RADIUS_CONTROL)
                        .text_size(sp(18.))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::RAISED))
                        .child(emoji)
                        .on_click(
                            cx.listener(move |t, _, window, cx| t.insert_emoji(emoji, window, cx)),
                        )
                }))
                .child(
                    gpui::canvas(
                        move |bounds, window, _| {
                            // The width inside the 12px padding, for the next frame.
                            let inner = f32::from(bounds.size.width) - 24.;
                            if (measured.get() - inner).abs() > 0.5 {
                                measured.set(inner);
                                window.refresh();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
        });
        let mentions = self.mention.as_ref().map(|m| {
            let pictures = self.messenger.read(cx).pictures.clone();
            let rows: Vec<AnyElement> = m
                .people
                .iter()
                .enumerate()
                .map(|(n, p)| {
                    let mut a = Avatar::new(p.username.clone()).size(sp(24.)).round(true);
                    if let Some(pic) = super::model::picture(&pictures, p.avatar.as_deref(), cx) {
                        a = a.picture(pic);
                    }
                    let active = n == m.active;
                    div()
                        .id(("mention-option", n))
                        .role(gpui::Role::ListBoxOption)
                        .aria_label(SharedString::from(p.username.clone()))
                        .aria_selected(active)
                        .flex()
                        .items_center()
                        .gap(sp(10.))
                        .min_h(sp(36.))
                        .py(sp(4.))
                        .px(sp(8.))
                        .rounded(theme::RADIUS_CONTROL)
                        .text_color(if active { theme::TEXT } else { theme::TEXT_2 })
                        .when(active, |d| d.bg(theme::RAISED))
                        .cursor_pointer()
                        .child(a)
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(p.username.clone()),
                        )
                        .child(
                            div()
                                .ml_auto()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .truncate()
                                .child(logic::presence_label(p)),
                        )
                        .on_click(
                            cx.listener(move |t, _, window, cx| t.choose_mention(n, window, cx)),
                        )
                        .into_any_element()
                })
                .collect();
            div()
                .absolute()
                .bottom(relative(1.))
                .left(sp(16.))
                .right(sp(16.))
                .mb(sp(6.))
                .child(
                    div()
                        .id("mention-picker")
                        .role(gpui::Role::ListBox)
                        .aria_label("Mention someone")
                        .max_h(sp(320.))
                        .p(sp(6.))
                        .overflow_y_scroll()
                        .border_1()
                        .border_color(theme::BORDER)
                        .rounded(theme::RADIUS_PANEL)
                        .bg(theme::OVERLAY)
                        .shadow(theme::shadow_pop())
                        .children(rows),
                )
        });
        let recording = self.recording_bar(cx);
        let is_recording = recording.is_some();
        // Who is typing, as on the website: a slot above the box that is
        // always there, so nothing moves when it fills.
        let typing = self.messenger.read(cx).typing_line(&self.id);
        let still = cx.reduce_motion();
        let typing = div()
            .id("dm-typing")
            .role(gpui::Role::Status)
            .h(sp(24.))
            // Lined up with message text (20 + 36 + 12 = 68 from the edge).
            .pl(sp(52.))
            .pr(sp(4.))
            .flex()
            .items_center()
            .gap(sp(8.))
            .text_size(theme::TEXT_META)
            .text_color(theme::TEXT_3)
            .when_some(typing, |d, line| {
                d.child(typing_dots(still))
                    .child(div().min_w_0().truncate().child(line))
            });
        div()
            .relative()
            .flex_none()
            .px(sp(16.))
            .pb(sp(16.))
            .child(typing)
            .children(mentions)
            .child(
                div()
                    .overflow_hidden()
                    .border_1()
                    .border_color(if focused {
                        theme::ACCENT
                    } else {
                        theme::CONTROL_BORDER
                    })
                    .when(focused, |d| d.shadow(theme::focus_ring()))
                    .rounded(theme::RADIUS_PANEL)
                    .bg(theme::SUNKEN)
                    // A click elsewhere closes the emoji picker.
                    .when(self.picker_open, |d| {
                        d.on_mouse_down_out(cx.listener(|t, _, window, cx| {
                            t.set_picker(false, window, cx);
                        }))
                    })
                    .children(banner)
                    .children(files)
                    .children(recording)
                    .when(!is_recording, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_end()
                                .gap(sp(4.))
                                .p(sp(4.))
                                .pl(sp(12.))
                                .when(!editing, |d| {
                                    d.child(
                                        IconButton::new(
                                            "attach",
                                            "add_photo_alternate",
                                            "Attach photos",
                                        )
                                        .size(IconButtonSize::Medium)
                                        .on_click(
                                            cx.listener(|t, _, window, cx| {
                                                t.pick_photos(window, cx)
                                            }),
                                        ),
                                    )
                                })
                                .child(div().flex_1().min_w_0().child(self.composer.clone()))
                                .when(!editing, |d| {
                                    d.child(
                                        IconButton::new("record", "mic", "Record voice note")
                                            .size(IconButtonSize::Medium)
                                            .on_click(cx.listener(|t, _, window, cx| {
                                                t.start_recording(window, cx)
                                            })),
                                    )
                                })
                                .child(
                                    IconButton::new("emoji", "mood", "Emoji")
                                        .size(IconButtonSize::Medium)
                                        .active(self.picker_open)
                                        .on_click(cx.listener(|t, _, window, cx| {
                                            t.set_picker(!t.picker_open, window, cx);
                                        })),
                                )
                                .child(
                                    IconButton::new("send", "send", "Send")
                                        .size(IconButtonSize::Medium)
                                        .on_click(
                                            cx.listener(|t, _, window, cx| t.send(window, cx)),
                                        ),
                                ),
                        )
                    })
                    .children(picker),
            )
            .into_any_element()
    }
}

/// `.attachment`: a file the app does not show, or a photo that failed.
fn attachment(
    icon: &'static str,
    label: &'static str,
    open: Option<(&'static str, usize)>,
) -> AnyElement {
    let base = div()
        .flex()
        .items_center()
        .gap(sp(8.))
        .min_h(theme::CONTROL)
        .px(sp(12.))
        .border_1()
        .border_color(theme::CONTROL_BORDER)
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::SURFACE)
        .text_color(theme::TEXT_2)
        .text_size(theme::TEXT_CONTROL)
        .child(Icon::new(icon).size(sp(18.)).color(theme::TEXT_2))
        .child(label);
    match open {
        Some(id) => base
            .id(id)
            .keyboard()
            .role(gpui::Role::Link)
            .aria_label(label)
            .cursor_pointer()
            .hover(|s| s.border_color(theme::CONTROL_HOVER).text_color(theme::TEXT))
            .child(Icon::new("open_in_new").size(sp(14.)).color(theme::TEXT_2))
            .on_click(|_, _, cx| open_site("/inbox", cx))
            .into_any_element(),
        None => base.into_any_element(),
    }
}

fn ix_of(keys: &[(LineKey, u64)], key: &str) -> usize {
    let wanted = LineKey::Message(key.to_owned());
    keys.iter().position(|(k, _)| *k == wanted).unwrap_or(0)
}

/// A pending message as the conversation shows it until the website's
/// takes its place.
fn pending_message(me: &invid_core::account::User, client: &str, draft: &DmDraft) -> Message {
    Message {
        id: u64::MAX,
        text: draft.text.clone(),
        deleted: false,
        edited_at: None,
        media: Vec::new(),
        sender_id: Some(me.id),
        sender: Some(me.username.clone()),
        sender_avatar: None,
        created_at: draft.created_at,
        system: false,
        client_msg_id: Some(client.to_owned()),
        reactions: Vec::new(),
        reply_to: draft.reply.as_ref().map(|r| Reply {
            id: r.id,
            sender: r.sender.clone(),
            preview: r.text.clone(),
            deleted: r.deleted,
        }),
        pending_attachments: 0,
    }
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn save_photo(key: &str, photo: Photo, cx: &mut App) {
    let name = photo::file_name(key, &photo);
    let dir = dirs_download();
    let chosen = cx.prompt_for_new_path(&dir, Some(&name));
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(path))) = chosen.await {
            let saved = cx
                .background_executor()
                .spawn(async move { photo.save(path) })
                .await;
            if let Err(e) = saved {
                cx.update(|cx| fail("Couldn't save the photo", e, cx));
            }
        }
    })
    .detach();
}

fn dirs_download() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .map(|home| {
            let downloads = home.join("Downloads");
            if downloads.is_dir() { downloads } else { home }
        })
        .unwrap_or_default()
}

/// `.divider` and `.divider--new`.
fn divider(label: String, new: bool) -> AnyElement {
    let line = if new {
        theme::ACCENT_LINE
    } else {
        theme::BORDER
    };
    let rule = || div().flex_1().h(sp(1.)).bg(line);
    div()
        .flex()
        .items_center()
        .gap(sp(12.))
        .py(sp(if new { 8. } else { 12. }))
        .px(sp(20.))
        .child(rule())
        .child(
            Spaced::new(label)
                .uppercase()
                .weight(if new {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                })
                .size(theme::TEXT_OVERLINE)
                .line_height(theme::TEXT_OVERLINE * theme::OVERLINE_LINE_HEIGHT)
                .tracking(theme::OVERLINE_TRACKING)
                .color(if new {
                    theme::ACCENT_TEXT
                } else {
                    theme::TEXT_3
                }),
        )
        .child(rule())
        .into_any_element()
}

/// Message text: plain, with members' @names highlighted in groups and web
/// addresses that open in the browser, then "(edited)". A click on a name
/// opens the member's profile card. The text can be selected with the pointer (`selection`, under `key`).
#[allow(clippy::too_many_arguments)]
fn body(
    id: (&'static str, usize),
    text: &str,
    group: bool,
    members: &[(u64, String)],
    edited: bool,
    sending: bool,
    key: u64,
    selection: &Selection,
    message: u64,
    this: gpui::WeakEntity<ThreadView>,
) -> AnyElement {
    let spans = logic::spans(text, group, members);
    // `.mention` has 3px of padding each side; a thin space (about 3px at
    // 14px) inside the highlight stands in for it and is left out of copies.
    const PAD: &str = "\u{2009}";
    let mut shown = String::with_capacity(text.len() + 8);
    let mut hidden: Vec<std::ops::Range<usize>> = Vec::new();
    let mut highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut tints: Vec<(std::ops::Range<usize>, gpui::Hsla)> = Vec::new();
    let mut people: Vec<(std::ops::Range<usize>, u64, String)> = Vec::new();
    let over = selection.over(key);
    for span in spans {
        match span {
            logic::Span::Text(r) => shown.push_str(&text[r]),
            logic::Span::Mention(r, member) => {
                let start = shown.len();
                shown.push_str(PAD);
                hidden.push(start..shown.len());
                shown.push_str(&text[r]);
                let pad = shown.len();
                shown.push_str(PAD);
                hidden.push(pad..shown.len());
                tints.push((start..shown.len(), theme::WARN_TINT.into()));
                let (id, name) = &members[member];
                let pointed = *id != 0 && over == Some(people.len());
                if *id != 0 {
                    people.push((start + PAD.len()..pad, *id, name.clone()));
                }
                highlights.push((
                    start..shown.len(),
                    HighlightStyle {
                        color: Some(theme::WARN.into()),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        underline: pointed.then_some(UnderlineStyle {
                            thickness: gpui::px(1.),
                            color: Some(theme::WARN.into()),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
            }
            logic::Span::Link(r, url) => {
                let start = shown.len();
                shown.push_str(&text[r]);
                let r = start..shown.len();
                highlights.push((
                    r.clone(),
                    HighlightStyle {
                        color: Some(theme::ACCENT_TEXT.into()),
                        underline: Some(UnderlineStyle {
                            thickness: gpui::px(1.),
                            color: Some(theme::ACCENT_TEXT.into()),
                            wavy: false,
                        }),
                        ..Default::default()
                    },
                ));
                links.push((r, url));
            }
        }
    }
    if edited {
        let start = shown.len();
        shown.push_str(" (edited)");
        highlights.push((
            start..shown.len(),
            HighlightStyle {
                color: Some(theme::TEXT_3.into()),
                font_style: Some(FontStyle::Normal),
                ..Default::default()
            },
        ));
    }
    // Right-to-left text wraps at hard breaks (`ui::selectable::Breaks`).
    let remap = selection.breaks_for(key, &shown);
    if !remap.is_empty() {
        shown = remap.text(&shown);
        for (r, _) in &mut highlights {
            *r = remap.range(r.clone());
        }
        for (r, _) in &mut tints {
            *r = remap.range(r.clone());
        }
        for (r, _) in &mut links {
            *r = remap.range(r.clone());
        }
        for (r, ..) in &mut people {
            *r = remap.range(r.clone());
        }
        for r in &mut hidden {
            *r = remap.range(r.clone());
        }
        hidden.extend(remap.inserted());
    }
    let styled = StyledText::new(shown.clone()).with_highlights(highlights);
    let layout = styled.layout().clone();
    let ranges: Vec<_> = links.iter().map(|(r, _)| r.clone()).collect();
    let urls: Vec<String> = links.into_iter().map(|(_, u)| u).collect();
    let content = if ranges.is_empty() && people.is_empty() {
        styled.into_any_element()
    } else {
        InteractiveText::new(SharedString::from(format!("{}-{}", id.0, id.1)), styled)
            .on_click(ranges, move |n, _, cx| cx.open_url(&urls[n]))
            .into_any_element()
    };
    let (ranges, people): (Vec<_>, Vec<_>) = (people.into_iter())
        .map(|(range, id, name)| (range, (id, name)))
        .unzip();
    let people = Rc::new(people);
    let names = crate::ui::Names {
        ranges,
        on_click: Rc::new({
            let people = people.clone();
            move |n, click, window, cx| {
                let card = this.update(cx, |t, cx| t.mentioned(people[n].0, cx));
                if let Ok(Some(person)) = card {
                    let opener = format!("dm-mention-{message}-{n}");
                    crate::ui::profile_card::show(opener, person, click, window, cx);
                }
            }
        }),
        on_hover: Rc::new(move |n, over, cx| {
            let (id, name) = &people[n];
            crate::ui::profile_card::hover(*id, name, over, cx);
        }),
    };
    let content = selectable(key, layout, content, shown, hidden, selection)
        .tints(tints)
        .names(names);
    div()
        .max_w(sp(72. * 7.8))
        .text_color(if sending {
            theme::TEXT_3
        } else {
            theme::TEXT_2
        })
        .line_height(relative(1.55))
        .whitespace_normal()
        .child(content)
        .into_any_element()
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.shift.apply(&self.list, window);
        let m = self.messenger.read(cx);
        let details_open = m.details_open && self.thread.is_some();
        let narrow = window.viewport_size().width < theme::scaled(1100., window);
        let head = self.head(window, cx);
        let scroll: AnyElement = if let Some(error) = self.error {
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(sp(12.))
                .py(sp(64.))
                .px(sp(24.))
                .text_color(theme::TEXT_3)
                .text_center()
                .child(super::model::inbox_error(cx, error))
                .child(
                    Button::new("thread-retry", "Try again")
                        .on_click(cx.listener(|t, _, _, cx| t.retry(cx))),
                )
                .into_any_element()
        } else if self.thread.is_none() {
            div()
                .flex()
                .flex_col()
                .items_center()
                .py(sp(64.))
                .px(sp(24.))
                .child(crate::ui::Busy::new("Loading conversation"))
                .into_any_element()
        } else {
            div()
                .id("thread-messages")
                .relative()
                .size_full()
                .track_focus(&self.text_focus)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|t, _, window, cx| match t.selection.press_elsewhere() {
                        None => window.focus(&t.text_focus, cx),
                        Some(true) => cx.notify(),
                        Some(false) => {}
                    }),
                )
                .on_key_down(cx.listener(|t, e: &gpui::KeyDownEvent, window, cx| {
                    let k = &e.keystroke;
                    if k.key == "c"
                        && (k.modifiers.control || k.modifiers.platform)
                        && t.text_focus.is_focused(window)
                        && t.selection.copy(cx)
                    {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    list(
                        self.list.clone(),
                        // A list item is as wide as its content unless told.
                        cx.processor(|t, ix, window, cx| {
                            let line = t.render_line(ix, window, cx);
                            let line = match t.keys.get(ix) {
                                Some((LineKey::Message(key), _)) => t.fresh.wrap(key, line, cx),
                                _ => line,
                            };
                            div().w_full().child(line).into_any_element()
                        }),
                    )
                    .size_full(),
                )
                .child(Scrollbar::list("thread-scrollbar", &self.list))
                .into_any_element()
        };
        let composer = self.composer_view(window, cx);
        let jump = (self.thread.is_some()
            && self.error.is_none()
            && !self.keys.is_empty()
            && crate::ui::jump_pill::wanted(&self.list, 0))
        .then(|| {
            crate::ui::JumpPill::new("thread-jump", 0).on_click(cx.listener(|t, _, _, cx| {
                t.list.set_follow_mode(gpui::FollowMode::Tail);
                t.list.scroll_to_end();
                cx.notify();
            }))
        });
        let dragging = self.dragging;
        let column = div()
            .id("thread-column")
            .relative()
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .pt(sp(16.))
                    .pb(sp(12.))
                    .child(scroll)
                    .children(jump),
            )
            .child(composer)
            .on_drag_move(
                cx.listener(|t, e: &gpui::DragMoveEvent<ExternalPaths>, window, cx| {
                    let inside = e.bounds.contains(&window.mouse_position());
                    let can = t.thread.is_some() && !t.blocked();
                    if t.dragging != (inside && can) {
                        t.dragging = inside && can;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(|t, paths: &ExternalPaths, _, cx| {
                t.dragging = false;
                t.add_paths(paths.paths().to_vec(), cx);
            }))
            .when(dragging, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset(sp(12.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(sp(6.))
                        .border_2()
                        .border_dashed()
                        .border_color(theme::ACCENT_LINE)
                        .rounded(theme::RADIUS_PANEL)
                        .bg(theme::DROP_COVER)
                        .child(
                            Icon::new("add_photo_alternate")
                                .size(sp(40.))
                                .color(theme::ACCENT_TEXT),
                        )
                        .child(
                            Spaced::new("Drop photos to send")
                                .uppercase()
                                .font(theme::display_font())
                                .size(sp(20.))
                                .tracking(0.02),
                        )
                        .child(
                            div()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .child(format!(
                                    "Up to {MAX_PHOTOS} JPG, PNG, WebP or GIF, 10 MB each"
                                )),
                        ),
                )
            });
        let details_panel = details_open.then(|| {
            let thread = self.thread.clone().unwrap_or_else(|| unreachable!());
            let photos: Vec<String> = self
                .entries
                .iter()
                .filter(|e| !e.message.deleted)
                .flat_map(|e| e.message.media.iter())
                .filter_map(media_key)
                .collect();
            let facts = self.facts(cx);
            details::panel(self, &thread, photos, &facts, narrow, window, cx)
        });
        let ask = self.ask.clone().map(|(ask, busy)| {
            let confirm = match &ask {
                Ask::Delete(_) => Confirm::delete_message(),
                Ask::Block(_, name) => Confirm {
                    title: format!("Block {name}?").into(),
                    body: "They won't be able to message you.".into(),
                    label: "Block".into(),
                },
                Ask::Leave => Confirm {
                    title: "Leave this conversation?".into(),
                    body: "You will stop receiving messages from this group.".into(),
                    label: "Leave".into(),
                },
            };
            let (close, run) = (cx.weak_entity(), cx.weak_entity());
            ConfirmDialog::new(
                "thread-confirm",
                confirm,
                move |_, cx| {
                    let _ = close.update(cx, |t, cx| {
                        t.ask = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = run.update(cx, |t, cx| t.confirmed(cx));
                },
            )
            .busy(busy)
        });
        let viewer = self.viewer.clone().map(|(key, image, photo)| {
            // The message's other pictures, to step through.
            let order: Vec<String> = self
                .entries
                .iter()
                .map(|e| &e.message)
                .find(|m| m.media.iter().filter_map(media_key).any(|k| k == key))
                .map(|m| {
                    m.media
                        .iter()
                        .filter(|x| x.kind == MediaKind::Image)
                        .filter_map(media_key)
                        .filter(|k| matches!(self.pictures.get(k), Some(Picture::Ready(..))))
                        .collect()
                })
                .unwrap_or_default();
            let place = order.iter().position(|k| *k == key).unwrap_or(0);
            let me = cx.weak_entity();
            let pager = cx.weak_entity();
            let mut viewer = Lightbox::new("photo-viewer", image.clone(), move |_, cx| {
                let _ = me.update(cx, |t, cx| {
                    t.viewer = None;
                    cx.notify();
                });
            })
            .label("Photo")
            .paging(place, order.len(), move |n, _, cx| {
                let _ = pager.update(cx, |t, cx| {
                    if let Some(k) = order.get(n)
                        && let Some(Picture::Ready(image, photo)) = t.pictures.get(k).cloned()
                    {
                        t.open_viewer(k.clone(), image, Some(photo), cx);
                    }
                });
            });
            if let Some(photo) = photo {
                let (copy, save, menu) = (photo.clone(), photo.clone(), photo);
                let (save_key, menu_key) = (key.clone(), key.clone());
                let menu_me = cx.weak_entity();
                viewer = viewer
                    .on_copy(move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_image(&photo::clipboard_image(
                            &copy,
                        )));
                        toast::show(crate::ui::Toast::done("Photo copied", ""), cx);
                    })
                    .on_save(move |_, cx| save_photo(&save_key, save.clone(), cx))
                    .on_menu(move |at, window, cx| {
                        let items = menu_me
                            .update(cx, |t, cx| {
                                t.photo_items(
                                    menu_key.clone(),
                                    image.clone(),
                                    menu.clone(),
                                    false,
                                    cx,
                                )
                            })
                            .unwrap_or_default();
                        context_menu::open(at, items, window, cx);
                    });
            }
            viewer
        });
        div()
            .id("thread")
            .role(gpui::Role::Region)
            .aria_label("Conversation")
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .bg(theme::CANVAS)
            .child(head)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(column)
                    .children(details_panel),
            )
            .children(ask)
            .children(viewer)
    }
}

impl ThreadView {
    /// The details panel's photo menu and viewer, for `details`.
    pub(super) fn details_photo(
        &mut self,
        key: String,
        at: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Picture::Ready(image, photo)) = self.pictures.get(&key).cloned() else {
            return;
        };
        match at {
            None => self.open_viewer(key, image, Some(photo), cx),
            Some(at) => {
                let items = self.photo_items(key, image, photo, true, cx);
                context_menu::open(at, items, window, cx);
            }
        }
    }

    pub(super) fn details_action(&mut self, action: ThreadAction, cx: &mut Context<Self>) {
        if action == ThreadAction::Details {
            self.messenger.update(cx, |m, cx| m.set_details(false, cx));
        } else {
            self.thread_action(action, cx);
        }
    }

    pub(super) fn pictures_entity(&self, cx: &App) -> Entity<super::model::Pictures> {
        self.messenger.read(cx).pictures.clone()
    }

    pub(super) fn me_id(&self, cx: &App) -> u64 {
        self.me(cx)
    }

    pub(super) fn image_for(&self, key: &str) -> Option<Option<Arc<RenderImage>>> {
        match self.pictures.get(key)? {
            Picture::Ready(image, _) => Some(Some(image.clone())),
            Picture::Loading => Some(None),
            Picture::Failed => None,
        }
    }
}

/// Three dots pulsing one after another, as the website's typing indicator
/// (6 px, a second a cycle, each 0.2 s behind the last).
fn typing_dots(still: bool) -> impl IntoElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(sp(3.))
        .children((0..3usize).map(move |n| {
            let dot = div().size(sp(6.)).rounded_full().bg(theme::TEXT_3);
            if still {
                return dot.opacity(0.7).into_any_element();
            }
            dot.with_animation(
                ("typing-dot", n),
                gpui::Animation::new(std::time::Duration::from_secs(1))
                    .repeat()
                    .with_max_fps(30.),
                move |dot, progress| {
                    let phase = (progress - n as f32 * 0.2).rem_euclid(1.);
                    // 0.35 at the ends, 1 halfway, eased.
                    let rise = 1. - (2. * phase - 1.).abs();
                    let eased = rise * rise * (3. - 2. * rise);
                    dot.opacity(0.35 + 0.65 * eased)
                },
            )
            .into_any_element()
        }))
}
