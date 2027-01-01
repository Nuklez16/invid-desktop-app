//! A channel's pane (`ChannelPane.tsx`, `ChannelHeader.tsx`,
//! `ChannelMessages.tsx`, `ChannelComposer.tsx`): the header, the screen
//! shares, the chat with replies, mentions, emoji, reactions, pictures,
//! sound and video, who is typing, the composer, and the side panels.
use super::{
    lines::{self, Piece},
    media,
    model::{self, Mark},
    panes::Panes,
    personal::Personal,
    screen::Panel,
    session::VoiceSession,
    style,
};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{
        Avatar, Button, FieldChrome, FieldEvent, FieldKey, Icon, IconButton, Lightbox, MenuRow,
        Popover, Scrollbar, Selection, Tag, TextField, Toast,
        context_menu::Item,
        menu_rule,
        popover::Placement,
        popover_surface,
        profile_card::{self, Person},
        tag, toast,
    },
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, Focusable, FontWeight, InteractiveText,
    IntoElement, ListAlignment, ListState, MouseButton, Render, RenderImage, SharedString,
    StyledText, Subscription, Task, TextRun, UnderlineStyle, WeakEntity, Window, div, img, list,
    prelude::*,
};
use invid_core::{
    session::View,
    sounds::Playback,
    text::{
        Action, AuthorKind, Content, MediaKind, Message, Write,
        embed::{picture_at, picture_index},
        markup,
    },
    voice::Command,
};
use std::{
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// How far a message's toolbar stands above a row that begins with a code
/// block: its 34px less the 4px over the block, so it covers neither the
/// code nor its copy button.
const CODE_RAISE: f32 = 30.;
/// How far to the left it goes when there is no room for that: past the
/// copy button.
const CODE_ASIDE: f32 = 28.;

/// Where pasted pictures wait to be sent: a folder per run of the app,
/// in the system's temporary folder.
fn pasted_folder() -> PathBuf {
    std::env::temp_dir()
        .join("invid-pasted")
        .join(std::process::id().to_string())
}

/// Pasted pictures from earlier runs: sent or abandoned by now.
fn forget_old_pastes() {
    let Ok(runs) = std::fs::read_dir(std::env::temp_dir().join("invid-pasted")) else {
        return;
    };
    let current = std::process::id().to_string();
    for run in runs.flatten() {
        if run.file_name() != current.as_str() {
            let _ = std::fs::remove_dir_all(run.path());
        }
    }
}

/// Whether this person may add a link to Watch together: in a voice channel
/// they may start it in, unless someone else is in control of it there.
fn can_watch(view: &View) -> bool {
    let watch = &view.voice.watch;
    let me = view.board.standing.me;
    view.voice.channel.is_some()
        && watch.can_start
        && (watch.session.as_ref()).is_none_or(|s| s.controller_id == me)
}

/// What the chat keeps of a server while another is on screen.
#[derive(Default)]
struct Aside {
    connection: super::seen::Seen,
    live: model::LiveMemory,
    lines_seen: HashMap<model::LineKey, Instant>,
    log_source: u64,
    log_seen: usize,
    log_cleared: u64,
    log_hidden: bool,
}

/// Saves a pasted picture as `image.png` (or its own format's extension),
/// each in a folder of its own, so it attaches like a chosen file under
/// the name pasted pictures usually get.
fn save_pasted(image: &gpui::Image) -> std::io::Result<PathBuf> {
    use gpui::ImageFormat::*;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let extension = match image.format {
        Png => "png",
        Jpeg => "jpg",
        Webp => "webp",
        Gif => "gif",
        Svg => "svg",
        Bmp => "bmp",
        Tiff => "tiff",
        Ico => "ico",
        Pnm => "pnm",
    };
    let folder = pasted_folder().join(
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .to_string(),
    );
    std::fs::create_dir_all(&folder)?;
    let path = folder.join(format!("image.{extension}"));
    std::fs::write(&path, &image.bytes)?;
    Ok(path)
}

/// The most attachments a message takes (`MAX_ATTACHMENTS`).
pub const MAX_ATTACHMENTS: usize = 4;
/// How often "is typing" is sent while typing.
const TYPING_EVERY: Duration = Duration::from_secs(4);

/// A picture attachment, by message and index.
type Key = (u64, usize);

enum Picture {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    /// Fetched but not a picture this app can show, or not fetched.
    Failed,
}

/// The sound attachment playing, if any.
struct Audio {
    key: Key,
    playback: Option<Playback>,
    loading: bool,
    /// A voice message: plays at the chosen speed and returns to rest at
    /// its end, as in direct messages.
    voice: bool,
    /// Where to start once fetched, 0 to 1.
    start_at: Option<f32>,
    seeking: bool,
    _tick: Task<()>,
}

/// A voice message being recorded in place of the box.
struct Taking {
    recorder: invid_core::voice_note::Recorder,
    /// Stop and send was pressed, or the limit was reached.
    ending: bool,
    _tick: Task<()>,
}

/// A match in the `@` or `:` picker: what it shows, what it types, and the
/// picture before it.
#[derive(Clone, Debug)]
pub(super) struct Pick {
    pub(super) label: String,
    pub(super) insert: String,
    pub(super) icon: PickIcon,
    /// Whether it is a bot.
    pub(super) kind: AuthorKind,
}

#[derive(Clone, Debug)]
pub(super) enum PickIcon {
    None,
    /// A standard emoji.
    Glyph(&'static str),
    /// The server's own emoji, by ID.
    Emoji(String),
}

impl Pick {
    fn plain(label: String, insert: String) -> Self {
        Self {
            label,
            insert,
            icon: PickIcon::None,
            kind: AuthorKind::Person,
        }
    }
}

mod code;
pub(super) mod command;
mod embed;
mod jump;
pub(super) mod kept_log;
mod pending;
mod poll;
pub mod preview;

/// The unread line: where reading had got to when the channel's text was
/// opened, kept while the read marker moves on as messages are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UnreadLine {
    Off,
    /// Opened: decided once the channel's history has loaded.
    Waiting,
    /// Above the first message after this one (`lines::unread_line_at`).
    After(u64),
}

pub struct Chat {
    pub(super) session: Entity<VoiceSession>,
    /// Text selected with the pointer across messages (`ui::selectable`).
    selection: Selection,
    /// Focused by a press that starts a selection, so Ctrl+C reaches it.
    text_focus: gpui::FocusHandle,
    composer: Entity<TextField>,
    /// Where the message box was last drawn: the `+` menu opens above it.
    box_bounds: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    search: Entity<TextField>,
    /// The menu under the search box may show: until Escape, a press outside
    /// or a search closes it; typing, or coming back to the box, opens it.
    search_menu: bool,
    /// That menu's rows as last drawn, and the one the arrow keys are on.
    search_rows: Vec<model::SearchRow>,
    search_chosen: Option<usize>,
    /// Where the search box was last drawn: a member found opens there.
    search_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// The sound players' volume, and what Unmute goes back to.
    audio_volume: f32,
    /// The sound player whose volume slider shows (pointer over its button).
    volume_open: Option<Key>,
    audio_unmuted: f32,
    list: ListState,
    /// The Members panel's list, drawing only the rows in sight, and what
    /// each of its lines was when last measured.
    pub(super) members_list: ListState,
    pub send_lit: bool,
    pub(super) members_shape: std::cell::RefCell<Vec<u64>>,
    /// The channel and messages the list was last told about.
    shown: Option<String>,
    /// The address of the server whose channel is shown.
    server: Option<String>,
    /// The newest message this channel was marked read up to from here.
    marked: Option<(String, u64)>,
    /// Earlier messages just loaded, fading in.
    fresh: crate::ui::history::Fresh,
    /// Keeps the line being read in place below earlier messages loaded
    /// above it.
    shift: crate::ui::history::Shift,
    messages: Arc<Vec<Message>>,
    write: Write,
    /// What was in the box when Edit began, put back when the edit ends.
    kept_draft: Option<String>,
    /// A draft just put back in the box: not typing, so not told.
    restored: Option<String>,
    files: Vec<PathBuf>,
    /// An edit being saved: the box as it was, and the core's count of
    /// finished sends then. The box keeps its text until the server has it.
    outgoing: Option<(String, u64)>,
    /// New messages on their way, per server and channel.
    outbox: pending::Outboxes,
    /// The link preview for the link being written.
    composing: preview::Composing,
    /// × took the edited message's link preview away.
    edit_preview_removed: bool,
    /// Link previews were shown when the list was last measured.
    previews_on: bool,
    /// How many pending rows the list holds after the messages, and their
    /// shape when last measured (`pending_shape`).
    pending_rows: usize,
    pending_seen: u64,
    hovered: crate::ui::context_menu::MessageHover<u64>,
    pub panel: Option<Panel>,
    menu: bool,
    pictures: HashMap<Key, Picture>,
    lightbox: Option<(Vec<Key>, usize)>,
    audio: Option<Audio>,
    /// A voice message being recorded, shown in place of the box.
    taking: Option<Taking>,
    /// The Create poll dialog, while open.
    poll_form: Option<poll::PollForm>,
    /// The address of a link that hides it, while asking to open it.
    leaving: Option<String>,
    /// Answers picked in polls not yet voted in, by message.
    poll_picks: HashMap<u64, Vec<usize>>,
    /// Spoilers clicked open, by message and their number in it. Forgotten
    /// when another channel opens.
    revealed: std::collections::HashSet<(u64, usize)>,
    /// The unread line above the first unread message.
    unread_line: UnreadLine,
    /// The server and channel the unread line was last decided for: a
    /// reconnect reopening the same channel doesn't decide it again.
    unread_line_for: Option<(String, String)>,
    /// Where the unread line is in `messages`, worked out each frame.
    unread_line_ix: Option<usize>,
    /// Frames until the list, scrolled to the unread line, has been laid
    /// out: then whether it shows the newest message is known.
    settle: u8,
    /// The message being gone to, the one lit up on arrival, and what puts
    /// it out again.
    going: Option<jump::Going>,
    lit: Option<u64>,
    lit_until: Option<gpui::Task<()>>,
    /// What the mentions in the message box read as.
    names: crate::formatting::Names,
    /// The `@` or `:` picker's matches and which is chosen.
    picker: Option<(Vec<Pick>, usize)>,
    /// The commands to choose from after a `/`, and whether they were closed
    /// for what is in the box now.
    slash: Option<command::Slash>,
    slash_closed: bool,
    /// The box holds a draft just put back.
    slash_draft: bool,
    /// The commands being filled in, one a channel.
    forms: command::Forms,
    /// The picker's heading: "Emoji matching :top".
    picker_heading: Option<String>,
    typing_sent: Option<Instant>,
    /// New messages below while scrolled up.
    unseen: usize,
    /// The screen shares and Watch together open here, above the messages.
    pub panes: Entity<Panes>,
    /// The link playing in one of the messages, for this person alone.
    pub personal: Entity<Personal>,
    /// The message it was last drawn in, whose row it makes higher.
    played_in: Option<u64>,
    /// Shares and Watch together as the chat follows them, for its cards
    /// and lines.
    live: model::LiveMemory,
    /// When each plain line above the message box was first shown: they go
    /// after [`model::LINE_FOR`].
    lines_seen: HashMap<model::LineKey, Instant>,
    /// The cards and lines above the message box: where they don't all fit
    /// they scroll, from the newest, at the bottom. How many there were.
    live_scroll: gpui::ScrollHandle,
    live_shown: usize,
    live_count: usize,
    /// The chat is hidden, in a small window, and what arrived since.
    chat_hidden: bool,
    arrivals: model::Arrivals,
    log_seen: usize,
    /// The address of the server all this is about, and what is kept of the
    /// others.
    on_server: String,
    asides: HashMap<String, Aside>,
    /// The connection the notices and the log's marks are from: a new one
    /// numbers them from 1 again.
    connection: super::seen::Seen,
    /// The Server log's filters and mute (`logHidden`, `logMuted`), saved.
    pub(super) log_prefs: invid_core::moderation::LogPreferences,
    /// The Server log's options menu is open.
    pub(super) log_menu: bool,
    /// Entries up to this one were cleared from the panel.
    pub(super) log_cleared: u64,
    /// Its lines saved on this computer, and its rows.
    pub(super) kept_log: kept_log::KeptLog,
    /// The Server log `log_seen` and `log_cleared` are about. A reconnect
    /// that carries the log on keeps them.
    log_source: u64,
    _subscriptions: Vec<Subscription>,
}

/// Whether there is text to copy: a webhook's message may be embeds alone.
fn has_text(m: &Message) -> bool {
    matches!(&m.content, Content::Text { body, .. }
        if m.embeds.is_empty() || !body.trim().is_empty())
}

/// What the header of a channel with a webhook says of it. Integrations
/// says the same of such channels (`webhooks::READS`).
const WEBHOOK_NOTICE: &str =
    "Webhooks can post here, so this server can read this channel's messages.";
/// What it says once it has none, while the server still holds its key.
const WEBHOOK_STILL_NOTICE: &str = "This server was given this channel's key for a webhook, so it can read this channel's messages until the key changes.";
/// What it says when the server's webhook device isn't the one first seen.
const WEBHOOK_KEY_NOTICE: &str = "This server's webhook key changed. Webhook messages it signs with the new key can't be verified here.";

impl Chat {
    /// Ctrl+F: the keyboard to the channel's search box, its text selected.
    /// False when no channel is on screen.
    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let session = self.session.read(cx);
        if session.connected_view().is_none() || session.shown().is_none() {
            return false;
        }
        window.focus(&self.search.focus_handle(cx), cx);
        self.search
            .update(cx, |f, cx| f.select_all(&Default::default(), window, cx));
        true
    }

    /// The keyboard in the search box with this typed, for the previews.
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn search_for_test(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_search(window, cx);
        self.search.update(cx, |f, cx| f.set_value(text, cx));
    }

    /// The header's ⋯ menu open, for the previews.
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn menu_for_test(&mut self, cx: &mut Context<Self>) {
        self.menu = true;
        cx.notify();
    }

    /// Searches messages for what is in the search box.
    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        if !query.is_empty() {
            self.session.read(cx).send(Command::Search(query));
            self.panel = Some(Panel::Search);
            self.search_menu = false;
            self.search_chosen = None;
            cx.notify();
        }
    }

    /// Keys in the search box, before it acts on them: its menu's. Enter
    /// searches unless the arrow keys chose a row. The box is busy with the
    /// key, so what changes it comes after.
    fn search_key(&mut self, key: FieldKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let n = self.search_rows.len();
        if !self.search_menu || n == 0 {
            return false;
        }
        match (key, self.search_chosen) {
            (FieldKey::Down, at) => self.search_chosen = Some(at.map_or(0, |i| (i + 1) % n)),
            (FieldKey::Up, at) => {
                self.search_chosen = Some(at.map_or(n - 1, |i| (i + n - 1) % n));
            }
            (FieldKey::Enter, Some(at)) => {
                let this = cx.weak_entity();
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |chat, cx| chat.search_pick(at, cx));
                });
            }
            (FieldKey::Escape, _) => self.search_menu = false,
            _ => return false,
        }
        cx.notify();
        true
    }

    /// A row of the search box's menu was chosen.
    fn search_pick(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(row) = self.search_rows.get(at).cloned() else {
            return;
        };
        self.search_chosen = None;
        match row.act {
            model::SearchAct::Write(text) => {
                self.search.update(cx, |f, cx| f.set_value(&text, cx));
            }
            model::SearchAct::Submit => self.run_search(cx),
            model::SearchAct::Member { id, offline } => {
                self.search_menu = false;
                let at = self.search_bounds.get().bottom_left();
                cx.emit(ChatEvent::MemberMenu {
                    id,
                    offline,
                    at,
                    opener: None,
                });
            }
        }
        cx.notify();
    }

    /// The menu under the search box: filters, their values, and members.
    fn search_menu_surface(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut rows = div().flex().flex_col().p(theme::sp(6.));
        for (i, row) in self.search_rows.iter().enumerate() {
            rows = rows
                .when_some(row.heading, |d, heading| {
                    d.child(
                        div()
                            .px(theme::sp(10.))
                            .pt(theme::sp(8.))
                            .pb(theme::sp(4.))
                            .text_size(theme::sp(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT_3)
                            .child(heading),
                    )
                })
                .child(
                    MenuRow::new(("vsearch-row", i), row.label.clone())
                        .small()
                        .icon(row.icon)
                        .icon_size(theme::sp(18.))
                        .icon_colour(theme::TEXT_3)
                        .active(self.search_chosen == Some(i))
                        .trailing(
                            div()
                                .flex_none()
                                .max_w(theme::sp(130.))
                                .truncate()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .child(row.hint.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.search_pick(i, cx))),
                );
        }
        popover_surface()
            .id("vsearch-menu")
            .debug_selector(|| "vsearch-menu".into())
            .role(gpui::Role::Menu)
            .aria_label("Search options")
            .w(theme::sp(320.))
            .max_h(theme::sp(420.))
            .overflow_y_scroll()
            // The box keeps the keyboard: without it the menu would close
            // before the click lands.
            .capture_any_mouse_down(|_, window, _| window.prevent_default())
            .child(rows)
    }

    pub fn new(session: Entity<VoiceSession>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::ui::context_menu::observe_messages(cx);
        let composer = cx.new(|cx| {
            TextField::new(cx)
                .multiline(theme::sp(200.))
                .chrome(FieldChrome::Bare)
        });
        let keys = cx.weak_entity();
        let pastes = keys.clone();
        composer.update(cx, |field, _| {
            field.set_key_hook(move |key, window, cx| {
                keys.update(cx, |chat, cx| chat.composer_key(key, window, cx))
                    .unwrap_or(false)
            });
            field.set_paste_hook(move |item, _, cx| {
                pastes
                    .update(cx, |chat, cx| chat.paste(item, cx))
                    .unwrap_or(false)
            });
        });
        let names: crate::formatting::Names = Rc::new({
            let session = session.clone();
            move |mention, cx| model::mention_text(session.read(cx).connected_view()?, mention)
        });
        crate::formatting::attach(&composer, names.clone(), cx);
        crate::spelling::attach(&composer, cx);
        forget_old_pastes();
        let search = cx.new(|cx| {
            TextField::new(cx)
                .placeholder("Search")
                .chrome(FieldChrome::Bare)
                .text_size(theme::sp(13.))
                .label("Search messages")
        });
        let keys = cx.weak_entity();
        search.update(cx, |field, _| {
            field.set_key_hook(move |key, window, cx| {
                keys.update(cx, |chat, cx| chat.search_key(key, window, cx))
                    .unwrap_or(false)
            });
        });
        let list = ListState::new(1, ListAlignment::Top, gpui::px(600.));
        list.set_follow_mode(gpui::FollowMode::Tail);
        let weak = cx.entity().downgrade();
        // GPUI holds the list's state while this runs: nothing reached from
        // here may call a `ListState` method, or it panics.
        list.set_scroll_handler(move |event, _, cx| {
            let top = event.visible_range.start == 0;
            let bottom = event.is_following_tail;
            let _ = weak.update(cx, |chat, cx| chat.scrolled(top, bottom, cx));
        });
        let panes = cx.new(|cx| Panes::new(session.clone(), cx));
        let personal = cx.new(|cx| Personal::new(session.clone(), cx));
        let together = panes.read(cx).together.clone();
        let subscriptions = vec![
            cx.observe(&session, |this: &mut Self, _, cx| this.sync(cx)),
            cx.observe(&personal, |this: &mut Self, _, cx| this.player_changed(cx)),
            cx.subscribe_in(
                &together,
                window,
                |this, _, _: &super::together::AddLink, window, cx| this.ask_for_link(window, cx),
            ),
            cx.subscribe_in(&composer, window, Self::composer_event),
            cx.subscribe_in(
                &search,
                window,
                |this, _, event: &FieldEvent, _, cx| match event {
                    FieldEvent::Submit => this.run_search(cx),
                    FieldEvent::Changed => {
                        this.search_menu = true;
                        this.search_chosen = None;
                        cx.notify();
                    }
                    _ => {}
                },
            ),
        ];
        let mut this = Self {
            selection: Selection::new(),
            text_focus: cx.focus_handle(),
            session,
            composer,
            search,
            search_menu: true,
            search_rows: Vec::new(),
            search_chosen: None,
            search_bounds: Default::default(),
            audio_volume: 1.,
            volume_open: None,
            audio_unmuted: 1.,
            list,
            members_list: ListState::new(0, ListAlignment::Top, gpui::px(600.)),
            send_lit: false,
            members_shape: Default::default(),
            shown: None,
            server: None,
            marked: None,
            fresh: Default::default(),
            shift: Default::default(),
            messages: Arc::new(Vec::new()),
            write: Write::New,
            files: Vec::new(),
            outgoing: None,
            outbox: Default::default(),
            composing: Default::default(),
            edit_preview_removed: false,
            previews_on: crate::link_previews::enabled(cx),
            pending_rows: 0,
            pending_seen: 0,
            hovered: Default::default(),
            panel: None,
            menu: false,
            pictures: HashMap::new(),
            lightbox: None,
            audio: None,
            taking: None,
            poll_form: None,
            leaving: None,
            poll_picks: HashMap::new(),
            revealed: Default::default(),
            unread_line: UnreadLine::Off,
            unread_line_for: None,
            unread_line_ix: None,
            settle: 0,
            going: None,
            lit: None,
            lit_until: None,
            box_bounds: Default::default(),
            picker: None,
            slash: None,
            slash_closed: false,
            slash_draft: false,
            forms: HashMap::new(),
            picker_heading: None,
            names,
            typing_sent: None,
            kept_draft: None,
            restored: None,
            unseen: 0,
            panes,
            personal,
            played_in: None,
            live: Default::default(),
            lines_seen: Default::default(),
            live_scroll: Default::default(),
            live_shown: 0,
            live_count: 0,
            chat_hidden: false,
            arrivals: Default::default(),
            log_seen: 0,
            on_server: String::new(),
            asides: Default::default(),
            connection: Default::default(),
            log_prefs: Default::default(),
            log_menu: false,
            log_cleared: 0,
            kept_log: Default::default(),
            log_source: 0,
            _subscriptions: subscriptions,
        };
        if let Some(prefs) = this.session.read(cx).profile().map(|p| p.log_preferences()) {
            this.log_prefs = prefs;
        }
        // The open panel saved last time (`voicePrefs`).
        if let Some(saved) = this.session.read(cx).profile().map(|p| p.voice_settings()) {
            if saved.show_users {
                this.panel = Some(Panel::Users);
            } else if saved.show_log {
                this.panel = Some(Panel::Log);
            }
        }
        this.sync(cx);
        this
    }

    /// Another server is on screen: what is about the one left closes, and
    /// what is kept of each is put away and taken out again. (The channel,
    /// its draft and its messages follow in `sync`, as for any channel.)
    fn change_server(&mut self, server: String, cx: &mut Context<Self>) {
        let left = std::mem::replace(&mut self.on_server, server);
        let back = self.asides.remove(&self.on_server).unwrap_or_default();
        let aside = Aside {
            connection: std::mem::replace(&mut self.connection, back.connection),
            live: std::mem::replace(&mut self.live, back.live),
            lines_seen: std::mem::replace(&mut self.lines_seen, back.lines_seen),
            log_source: std::mem::replace(&mut self.log_source, back.log_source),
            log_seen: std::mem::replace(&mut self.log_seen, back.log_seen),
            log_cleared: std::mem::replace(&mut self.log_cleared, back.log_cleared),
            log_hidden: std::mem::replace(&mut self.kept_log.hidden, back.log_hidden),
        };
        if left.is_empty() {
            return;
        }
        let session = self.session.read(cx);
        if self.panel == Some(Panel::Search) {
            session.send_to(&left, Command::ClearSearch);
        }
        self.asides
            .retain(|address, _| session.connection(address).is_some());
        // What was filled in for a server that is gone goes with it.
        (self.forms).retain(|(address, _), _| session.connection(address).is_some());
        if session.connection(&left).is_some() {
            self.asides.insert(left, aside);
        }
        // Members and the Server log stay open, now the other server's.
        self.panel = self
            .panel
            .filter(|p| matches!(p, Panel::Users | Panel::Log));
        self.arrivals = Default::default();
        self.search.update(cx, |f, cx| f.clear(cx));
        self.selection.clear();
        self.hovered = Default::default();
        self.marked = None;
        self.menu = false;
        self.log_menu = false;
        self.kept_log.asking = false;
        self.lightbox = None;
        self.poll_form = None;
        self.leaving = None;
        self.poll_picks.clear();
        self.picker = None;
        self.slash = None;
        self.volume_open = None;
        // A voice message half recorded was for a channel there.
        self.taking = None;
    }

    /// Keeps the list in step with the core's messages, keeping the place
    /// when older ones arrive above.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let on_screen = session.viewed_address();
        if on_screen != self.on_server {
            self.change_server(on_screen, cx);
        }
        let shown = self.session.read(cx).shown();
        let going = self.still_going(shown.as_deref(), &self.on_server.clone());
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            // What is going on the other servers is followed all the same.
            let session = self.session.clone();
            self.track_sends(session.read(cx), &[]);
            cx.notify();
            return;
        };
        if self.connection.follow(view.voice.connection) {
            self.lines_seen.clear();
            self.arrivals = Default::default();
            // A new connection never brings back an unread line.
            self.unread_line = UnreadLine::Off;
        }
        // Followed while the chat isn't drawn too, so what ends meanwhile
        // is told.
        self.follow_live(view);
        // A new log numbers from 1 again. A reconnect that carried the log
        // on keeps what was seen and cleared of it.
        if self.log_source != view.board.log.source {
            self.log_source = view.board.log.source;
            self.log_seen = 0;
            self.log_cleared = 0;
            self.kept_log.hidden = false;
        }
        // The log open counts nothing: what it lists is seen.
        if self.panel == Some(Panel::Log) {
            self.log_seen = view.board.log.entries.back().map_or(0, |e| e.seq as usize);
            self.read_kept_log(cx);
        }
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        let server = Some(session.viewed_address());
        let text = &view.text;
        let open = text.channel.clone();
        let here = jump::in_place(text, shown.as_deref());
        // Opening the channel on screen, once. A thread of it stays open.
        if shown.is_some()
            && !here
            && !going
            && let Some(id) = shown.clone()
        {
            session.send(Command::OpenText(id));
        }
        let messages = if here {
            text.messages.clone()
        } else {
            Arc::new(Vec::new())
        };
        let switched = open != self.shown || server != self.server;
        if !switched {
            self.track_sends(session, &messages);
        }
        if switched {
            // Another text channel was chosen to read: its chat shows.
            if self.chat_hidden && self.server == server && self.shown.is_some() && open.is_some() {
                self.panes.update(cx, |p, cx| p.choose_chat(true, cx));
            }
            let key = |server: &Option<String>, channel: Option<String>| {
                Some((server.clone()?, channel?))
            };
            let left = key(
                &self.server,
                std::mem::replace(&mut self.shown, open.clone()),
            );
            let opened = key(&server, open.clone());
            // The unread line is decided afresh for a channel opened, but
            // not for the same one opened again by a reconnect.
            match &opened {
                Some(key) if self.unread_line_for.as_ref() != Some(key) => {
                    self.unread_line = UnreadLine::Waiting;
                    self.unread_line_for = Some(key.clone());
                }
                Some(_) => {}
                None => self.unread_line = UnreadLine::Off,
            }
            self.revealed.clear();
            self.server = server;
            self.switch_draft(left, opened, cx);
            self.write = Write::New;
            self.files.clear();
            self.outgoing = None;
            self.pictures.clear();
            self.audio = None;
            self.unseen = 0;
            self.list.reset(messages.len() + 1);
            self.pending_rows = 0;
            self.list.set_follow_mode(gpui::FollowMode::Tail);
        } else if !Arc::ptr_eq(&messages, &self.messages) {
            let old = &self.messages;
            let first_old = old.first().map(|m| m.id);
            let added_above = first_old
                .and_then(|id| messages.iter().position(|m| m.id == id))
                .unwrap_or(0);
            if added_above > 0 && old.len() + added_above <= messages.len() {
                use crate::ui::history;
                // The message being read stays where it is on screen; the
                // earlier ones appear above it (item 0 is the start row).
                let held = history::hold(&self.list, |ix| ix >= 1);
                self.fresh
                    .set(messages[..added_above].iter().map(|m| m.id.to_string()));
                self.list.splice(1..1, added_above);
                if let Some(held) = held {
                    history::restore(&self.list, held.item + added_above, held, &mut self.shift);
                }
                let below = messages.len() - old.len() - added_above;
                if below > 0 {
                    // After the messages, before any pending rows.
                    let end = 1 + added_above + old.len();
                    self.list.splice(end..end, below);
                }
            } else if messages.len() >= old.len()
                && old.iter().zip(messages.iter()).all(|(a, b)| a.id == b.id)
            {
                let below = messages.len() - old.len();
                let n = old.len();
                // Measured again, with the view kept where it is.
                self.list.remeasure_items(1..n + 1);
                if below > 0 {
                    self.list.splice(n + 1..n + 1, below);
                    // One's own messages, sent from here, are not news.
                    let theirs = messages[n..].iter().filter(|m| !m.mine).count();
                    if !self.list.is_following_tail() {
                        self.unseen += theirs;
                    }
                }
            } else {
                self.list.reset(messages.len() + 1);
                self.pending_rows = 0;
            }
        }
        self.messages = messages;
        self.keep_player(cx);
        if switched {
            let session = self.session.clone();
            let messages = self.messages.clone();
            self.track_sends(session.read(cx), &messages);
        }
        // Pending rows sit after the messages: measured again whenever one
        // comes, goes or changes stage.
        let (rows, shape) = (self.pending_count(), self.pending_shape());
        if rows != self.pending_rows || shape != self.pending_seen {
            let at = 1 + self.messages.len();
            self.list.splice(at..at + self.pending_rows, rows);
            self.pending_rows = rows;
            self.pending_seen = shape;
        }
        self.place_unread_line(cx);
        self.arrive(cx);
        self.sent(cx);
        self.mark_seen(cx);
        crate::formatting::rename(&self.composer, &self.names, cx);
        // Bots and their commands come and go.
        self.update_slash(cx);
        cx.notify();
    }

    /// Once an opened channel's history is in: where reading had got to
    /// becomes the unread line, and the list opens there instead of at the
    /// newest message when that line is among the messages loaded.
    fn place_unread_line(&mut self, cx: &App) {
        if self.unread_line != UnreadLine::Waiting {
            return;
        }
        let (read, more_before, counted) = {
            let session = self.session.read(cx);
            let Some(view) = session.connected_view() else {
                return;
            };
            let text = &view.text;
            let Some(channel) = text.channel.as_ref() else {
                return;
            };
            if text.loading || !jump::in_place(text, session.shown().as_deref()) {
                return;
            }
            // A marker of 0 is only believed for a channel counted unread:
            // a server without read markers would otherwise mark all new.
            let counted = text.last_read > 0 || text.badges.contains_key(channel);
            (text.last_read, text.has_before, counted)
        };
        let first = self.messages.iter().find(|m| m.id > read);
        self.unread_line = match first {
            Some(m) if counted && !m.mine => UnreadLine::After(read),
            _ => UnreadLine::Off,
        };
        if let UnreadLine::After(read) = self.unread_line
            && let Some(at) = lines::unread_line_at(&self.messages, read, more_before)
        {
            // Item 0 is the start row.
            self.list.scroll_to(gpui::ListOffset {
                item_ix: at + 1,
                offset_in_item: gpui::px(0.),
            });
            self.unseen = self.messages.len() - at;
            self.settle = 2;
        }
    }

    /// The unread line goes: Escape, a message sent, Mark as read.
    pub(super) fn forget_unread_line(&mut self, cx: &mut Context<Self>) {
        if self.unread_line == UnreadLine::Off {
            return;
        }
        self.unread_line = UnreadLine::Off;
        if let Some(at) = self.unread_line_ix.take() {
            self.list.remeasure_items(at + 1..at + 2);
        }
        cx.notify();
    }

    /// Mark as read on `channel`: its unread line goes if it is open.
    pub(super) fn marked_read(&mut self, channel: &str, cx: &mut Context<Self>) {
        if self.shown.as_deref() == Some(channel) {
            self.forget_unread_line(cx);
        }
    }

    /// The window is in front again: unread messages that came in while it
    /// was not get an unread line above them, if none shows already.
    pub(super) fn refocused(&mut self, cx: &mut Context<Self>) {
        if self.unread_line != UnreadLine::Off {
            return;
        }
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        let text = &view.text;
        let (Some(channel), Some(shown)) = (text.channel.as_ref(), self.shown.as_ref()) else {
            return;
        };
        if channel != shown || text.loading || !text.badges.contains_key(channel) {
            return;
        }
        if lines::unread_line_at(&self.messages, text.last_read, text.has_before).is_some() {
            self.unread_line = UnreadLine::After(text.last_read);
            cx.notify();
        }
    }

    /// The open channel's newest message is on screen in the window in
    /// front: tell the server it was read, so the count doesn't come back
    /// once another channel is open.
    pub(super) fn mark_seen(&mut self, cx: &mut Context<Self>) {
        let following = self.list.is_following_tail();
        self.mark_seen_when(following, cx);
    }

    /// `mark_seen`, told whether the list follows its newest message. The
    /// scroll handler calls this: it must not touch the list.
    fn mark_seen_when(&mut self, following: bool, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        let (Some(channel), Some(newest)) = (self.shown.as_ref(), self.messages.last()) else {
            return;
        };
        if !session.focused
            || !following
            || self.chat_hidden
            || view.text.channel.as_ref() != Some(channel)
            || !view.text.badges.contains_key(channel)
            || self
                .marked
                .as_ref()
                .is_some_and(|(c, id)| c == channel && *id >= newest.id)
        {
            return;
        }
        self.marked = Some((channel.clone(), newest.id));
        session.send(Command::MarkRead(channel.clone(), newest.id));
    }

    /// Empties the box once its message was sent; a refused one stays there
    /// to send again, with the reason above it.
    fn sent(&mut self, cx: &mut Context<Self>) {
        let Some((text, before)) = &self.outgoing else {
            return;
        };
        let Some(view) = self.session.read(cx).connected_view() else {
            return;
        };
        if view.text.sending || view.text.completed == *before {
            return;
        }
        if view.text.write_ok {
            // Anything typed since stays.
            let rest = (self.composer.read(cx).value())
                .strip_prefix(text.as_str())
                .map(str::to_owned);
            // An edit done: the draft from before it comes back.
            let kept = matches!(self.write, Write::Edit(_))
                .then(|| self.kept_draft.take())
                .flatten();
            self.write = Write::New;
            self.edit_preview_removed = false;
            self.files.clear();
            self.typing_sent = None;
            // The box no longer starting with the text sent means it was
            // replaced while the send was on its way: it is left as it is.
            // After an edit, the draft from before it comes back only into
            // a box left empty; one holding something new keeps that and
            // the older draft is let go (it was never sent, and nothing
            // holds it to come back later).
            let text = match (kept, rest) {
                (Some(kept), Some(rest)) => Some(kept + &rest),
                (Some(kept), None) if self.composer.read(cx).value().is_empty() => Some(kept),
                (None, Some(rest)) => Some(rest),
                (_, None) => None,
            };
            if let Some(text) = text {
                self.composer.update(cx, |f, cx| f.set_value(&text, cx));
            }
        }
        self.outgoing = None;
    }

    /// Keys in the message box, before it acts on them: the picker's, then
    /// Escape for a reply or edit, and Up in an empty box to edit the last
    /// message. The box is busy with the key, so changes to it come after.
    fn composer_key(&mut self, key: FieldKey, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.slash_key(key, window, cx) {
            return true;
        }
        if let Some((found, chosen)) = &mut self.picker {
            let n = found.len();
            match key {
                FieldKey::Up => *chosen = (*chosen + n - 1) % n,
                FieldKey::Down => *chosen = (*chosen + 1) % n,
                FieldKey::Enter => {
                    let (index, this) = (*chosen, cx.weak_entity());
                    window.defer(cx, move |_, cx| {
                        let _ = this.update(cx, |chat, cx| chat.pick(index, cx));
                    });
                }
                FieldKey::Escape => self.picker = None,
                FieldKey::ShiftEnter => return false,
            }
            cx.notify();
            return true;
        }
        let this = cx.weak_entity();
        match key {
            FieldKey::Escape if self.write != Write::New => {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |chat, cx| chat.cancel_write(cx));
                });
                true
            }
            // Nothing else for Escape to close: the unread line goes.
            FieldKey::Escape
                if self.unread_line != UnreadLine::Off
                    && !crate::ui::layers::any_open(window, cx) =>
            {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |chat, cx| chat.forget_unread_line(cx));
                });
                true
            }
            FieldKey::Up => {
                window.defer(cx, move |window, cx| {
                    let _ = this.update(cx, |chat, cx| chat.edit_last(window, cx));
                });
                false
            }
            _ => false,
        }
    }

    /// Stops replying or editing. An edit puts back what was in the box
    /// before it began.
    fn cancel_write(&mut self, cx: &mut Context<Self>) {
        self.edit_preview_removed = false;
        if matches!(self.write, Write::Edit(_)) {
            let draft = self.kept_draft.take().unwrap_or_default();
            self.composer.update(cx, |f, cx| f.set_value(&draft, cx));
        }
        self.write = Write::New;
        cx.notify();
    }

    /// Another channel's text is open, on this server or another: what was
    /// typed is kept as the draft of the channel left, and the draft of the
    /// one opened goes in the box. An edit in progress ends first; the
    /// draft from before it is what is kept.
    fn switch_draft(
        &mut self,
        left: Option<(String, String)>,
        opened: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        let typed = match self.kept_draft.take() {
            Some(kept) if matches!(self.write, Write::Edit(_)) => kept,
            _ => {
                let typed = self.composer.read(cx).value();
                // A send still on its way keeps its text in the box until it
                // went: that text is not a draft, or coming back would offer
                // to send it again. Only what was typed after it is kept.
                match &self.outgoing {
                    Some((sending, _)) => typed.strip_prefix(sending.as_str()).unwrap_or(typed),
                    None => typed,
                }
                .to_owned()
            }
        };
        let draft = self.session.update(cx, |s, _| {
            if let Some(left) = left {
                if typed.trim().is_empty() {
                    s.drafts.remove(&left);
                } else {
                    s.drafts.insert(left, typed);
                }
            }
            opened
                .and_then(|c| s.drafts.get(&c).cloned())
                .unwrap_or_default()
        });
        if draft != self.composer.read(cx).value() {
            self.restored = Some(draft.clone());
            self.composer.update(cx, |f, cx| f.set_value(&draft, cx));
        }
    }

    fn edit_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.write != Write::New || !self.composer.read(cx).value().is_empty() {
            return;
        }
        let last = self.messages.iter().rev().find(|m| {
            command::editable(m)
                && matches!(&m.content, Content::Text { body, .. } if !body.is_empty())
        });
        if let Some(m) = last.cloned() {
            self.edit(&m, window, cx);
        }
    }

    fn scrolled(&mut self, top: bool, bottom: bool, cx: &mut Context<Self>) {
        if bottom {
            self.unseen = 0;
            self.mark_seen_when(bottom, cx);
        }
        if top {
            let session = self.session.read(cx);
            if let Some(view) = session.connected_view()
                && view.text.has_before
                && !view.text.loading
                && let Some(channel) = view.text.channel.clone()
            {
                session.send(Command::OlderText(channel));
            }
        }
    }

    fn composer_event(
        &mut self,
        _: &Entity<TextField>,
        event: &FieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FieldEvent::Changed => {
                self.update_picker(cx);
                self.preview_typed(cx);
                let now = Instant::now();
                let value = self.composer.read(cx).value();
                let restored = self.restored.take().is_some_and(|r| r == value);
                // A draft put back opens nothing until it is typed in.
                self.slash_draft = restored;
                self.update_slash(cx);
                let value = self.composer.read(cx).value();
                let typed = !value.is_empty() && !restored;
                if typed && self.typing_sent.is_none_or(|at| now - at >= TYPING_EVERY) {
                    self.typing_sent = Some(now);
                    if let Some(channel) = self.shown.clone() {
                        self.session.update(cx, |s, _| {
                            s.request(invid_core::community::Request::Typing(channel))
                        });
                    }
                }
                cx.notify();
            }
            FieldEvent::Submit => self.send(window, cx),
            _ => {}
        }
    }

    /// The `@name` or `:emoji` picker for the word before the caret.
    fn update_picker(&mut self, cx: &mut Context<Self>) {
        let field = self.composer.read(cx);
        let text = field.value().to_owned();
        // The field counts in UTF-16, the text here in bytes.
        let caret = crate::prompt::byte(&text, field.buffer().caret()).unwrap_or(text.len());
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        self.picker = None;
        self.picker_heading = None;
        if let Some((_, word)) = lines::token_before(&text, caret, '@') {
            let word = word.to_lowercase();
            // By either name; what is typed is the same `<@id>`.
            let mut found: Vec<Pick> = view
                .members
                .iter()
                .filter(|m| model::mention_matches(m, &word))
                .map(|m| Pick {
                    kind: m.kind,
                    ..Pick::plain(model::mention_label(m), format!("<@{}> ", m.id))
                })
                .take(8)
                .collect();
            for r in &view.community.roles {
                if r.mentionable && r.name.to_lowercase().starts_with(&word) && found.len() < 8 {
                    found.push(Pick::plain(r.name.clone(), format!("<@&{}> ", r.id)));
                }
            }
            for name in ["everyone", "here"] {
                if name.starts_with(&word) && found.len() < 8 {
                    found.push(Pick::plain(name.into(), format!("@{name} ")));
                }
            }
            if !found.is_empty() {
                self.picker = Some((found, 0));
            }
        } else if let Some((_, word)) = lines::token_before(&text, caret, ':')
            && word.len() >= 2
        {
            let custom: Vec<String> = view
                .community
                .emojis
                .iter()
                .map(|e| e.name.clone())
                .collect();
            let found: Vec<Pick> = lines::emoji_matches(word, &custom)
                .into_iter()
                .map(|(name, glyph)| {
                    let icon = match glyph {
                        Some(g) => PickIcon::Glyph(g),
                        None => view
                            .community
                            .emojis
                            .iter()
                            .find(|e| e.name == name)
                            .map_or(PickIcon::None, |e| PickIcon::Emoji(e.id.clone())),
                    };
                    Pick {
                        label: format!(":{name}:"),
                        insert: format!(":{name}: "),
                        icon,
                        kind: AuthorKind::Person,
                    }
                })
                .collect();
            if !found.is_empty() {
                self.picker = Some((found, 0));
                self.picker_heading = Some(format!("Emoji matching :{word}"));
            }
        }
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some((found, _)) = self.picker.take() else {
            return;
        };
        let Some(Pick { insert, .. }) = found.get(index).cloned() else {
            return;
        };
        let field = self.composer.read(cx);
        let text = field.value().to_owned();
        // The field counts in UTF-16, the text here in bytes.
        let caret = crate::prompt::byte(&text, field.buffer().caret()).unwrap_or(text.len());
        let start = lines::token_before(&text, caret, '@')
            .or_else(|| lines::token_before(&text, caret, ':'))
            .map(|(s, _)| s)
            .unwrap_or(caret);
        let next = format!("{}{}{}", &text[..start], insert, &text[caret..]);
        self.composer.update(cx, |f, cx| f.set_value(&next, cx));
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The box keeps the focus after sending, as 1.0.0's did.
        window.focus(&self.composer.focus_handle(cx), cx);
        if let Some((_, chosen)) = self.picker {
            self.pick(chosen, cx);
            return;
        }
        if let Some(chosen) = self.slash.as_ref().map(|s| s.chosen()) {
            self.choose_command(chosen, window, cx);
            return;
        }
        let Some(channel) = self.shown.clone() else {
            return;
        };
        let typed = self.composer.read(cx).value().to_owned();
        let body = typed.trim().to_owned();
        let mut caption_removed = false;
        if body.is_empty()
            && let Write::Edit(id) = self.write
        {
            let files =
                self.messages.iter().find(|m| m.id == id).map(
                    |m| matches!(m.content, Content::Text { attachments, .. } if attachments > 0),
                );
            match files {
                // Edited down to nothing: the edit ends and deleting the
                // message is offered instead, as Discord does.
                Some(false) => {
                    self.cancel_write(cx);
                    cx.emit(ChatEvent::DeleteMessage { channel, id });
                    return;
                }
                // Its files stay: the edit takes the caption away.
                Some(true) => caption_removed = true,
                // No longer listed: nothing to send it against.
                None => return,
            }
        }
        if body.is_empty() && self.files.is_empty() && !caption_removed {
            return;
        }
        if let Some(link) = watch_command(&body) {
            if self.watch(link, cx) {
                self.composer.update(cx, |f, cx| f.clear(cx));
            }
            return;
        }
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        if !self.files.is_empty() && !view.text.can_attach {
            toast::show(
                Toast::danger("Couldn't send", "You can't attach files in this channel."),
                cx,
            );
            return;
        }
        let reply = match self.write {
            // An edit keeps the box until the server has it.
            Write::Edit(_) => {
                if view.text.sending {
                    return;
                }
                let id = match self.write {
                    Write::Edit(id) => id,
                    _ => 0,
                };
                let had_preview = self
                    .messages
                    .iter()
                    .any(|m| m.id == id && m.preview.is_some());
                let command = if self.edit_preview_removed && had_preview {
                    Command::RemovePreview { channel, id, body }
                } else if self.files.is_empty() {
                    Command::WriteText(channel, body, self.write)
                } else {
                    Command::Attach(channel, body, self.write, self.files.clone())
                };
                self.outgoing = Some((typed, view.text.completed));
                session.send(command);
                cx.notify();
                return;
            }
            Write::Reply(id) => Some(id),
            Write::New => None,
        };
        if self.server.is_none() {
            return;
        }
        // A new message or reply: the box empties at once and the message
        // shows as pending at the end of the chat, so it can't go twice.
        let files = std::mem::take(&mut self.files);
        let preview = self.take_preview(&body, cx);
        self.write = Write::New;
        self.typing_sent = None;
        self.composer.update(cx, |f, cx| f.clear(cx));
        self.forget_unread_line(cx);
        self.post(channel, body, reply, files, None, preview, None, cx);
        cx.notify();
    }

    /// `+`: Discord's menu beside the box: upload a file, record a voice
    /// message, or create a poll, as this channel allows.
    fn plus_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (attach, poll, watch) = self.plus_choices(cx);
        let this = cx.entity();
        let mut items = Vec::new();
        if attach {
            let (a, b) = (this.clone(), this.clone());
            items.push(
                Item::action("Upload a file", move |_, cx| {
                    a.update(cx, |c, cx| c.choose_files(cx))
                })
                .icon("upload_file"),
            );
            items.push(
                Item::action("Voice message", move |window, cx| {
                    b.update(cx, |c, cx| c.start_recording(window, cx))
                })
                .icon("mic"),
            );
        }
        if poll {
            let this = this.clone();
            items.push(
                Item::action("Create poll", move |window, cx| {
                    this.update(cx, |c, cx| c.open_poll(window, cx))
                })
                .icon("poll"),
            );
        }
        if watch {
            items.push(
                Item::action("Watch together", move |window, cx| {
                    this.update(cx, |c, cx| c.ask_for_link(window, cx))
                })
                .icon("smart_display"),
            );
        }
        if items.is_empty() {
            return;
        }
        match self.box_bounds.get() {
            Some(over) => crate::ui::context_menu::open_above(over, items, keyboard, window, cx),
            None if keyboard => crate::ui::context_menu::open_from_keyboard(at, items, window, cx),
            None => crate::ui::context_menu::open(at, items, window, cx),
        }
    }

    /// `/watch ` in the message box, ready for a link: + › Watch together,
    /// and Add a link where its video would be. A hidden chat shows first.
    fn ask_for_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat_hidden {
            self.panes.update(cx, |p, cx| p.choose_chat(true, cx));
        }
        self.composer.update(cx, |f, cx| f.set_value("/watch ", cx));
        window.focus(&self.composer.focus_handle(cx), cx);
    }

    /// What the `+` menu offers here: files and voice messages, polls, and
    /// Watch together.
    fn plus_choices(&self, cx: &App) -> (bool, bool, bool) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return (false, false, false);
        };
        let allowed = jump::place(view).is_some_and(|(_, allowed)| allowed);
        (
            allowed && view.text.can_attach,
            allowed && view.text.can_poll,
            can_watch(view),
        )
    }

    /// `/watch <link>`: adds the link to Watch together in this device's
    /// voice channel. `/watch stop`: the person in control ends it for
    /// everyone. Whether it was taken (the box empties).
    fn watch(&mut self, link: &str, cx: &mut Context<Self>) -> bool {
        self.watch_link(link, None, cx)
    }

    /// The same, for a link whose `title` the chat may know from its card:
    /// not every provider tells one.
    fn watch_link(&mut self, link: &str, title: Option<String>, cx: &mut Context<Self>) -> bool {
        let refuse = |words: String, cx: &mut Context<Self>| {
            toast::show(Toast::danger("Watch together", words), cx);
            false
        };
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return false;
        };
        let watch = &view.voice.watch;
        let me = view.board.standing.me;
        if view.voice.channel.is_none() {
            return refuse("Join a voice channel to watch together.".into(), cx);
        }
        if !view.community.server.has("watch") {
            return refuse("This server doesn't have Watch together yet.".into(), cx);
        }
        if link.eq_ignore_ascii_case("stop") {
            let Some(s) = watch.session.as_ref() else {
                return refuse("Nothing is playing in Watch together.".into(), cx);
            };
            if s.controller_id != me {
                let name = super::stage::name_of(view, s.controller_id);
                return refuse(format!("{name} is in control of Watch together."), cx);
            }
            for op in s.stop(view.community.server.has(invid_core::watch::STOP)) {
                session.send(Command::Together(op));
            }
            return true;
        }
        if !watch.can_start {
            return refuse("You can't start Watch together in this channel.".into(), cx);
        }
        if let Some(s) = watch.session.as_ref().filter(|s| s.controller_id != me) {
            let name = super::stage::name_of(view, s.controller_id);
            return refuse(format!("{name} is in control of Watch together."), cx);
        }
        let server = &view.community.server;
        let takes = if server.has(invid_core::watch::TWITCH) {
            "YouTube, SoundCloud or Twitch"
        } else {
            "YouTube or SoundCloud"
        };
        if link.is_empty() {
            return refuse(format!("Add a {takes} link: /watch <link>"), cx);
        }
        let Some(media) = invid_core::watch::parse(link) else {
            return refuse(
                format!("That link can't be played. Use a {takes} link."),
                cx,
            );
        };
        if !media.together() {
            // It plays, but only for one person: Play on it in the chat.
            return refuse(
                format!(
                    "{} can't be watched together. Post the link and press Play \
                     on it to watch it yourself.",
                    media.kind()
                ),
                cx,
            );
        }
        if !media.together_on(server) {
            return refuse(
                format!(
                    "This server needs updating to watch {} together.",
                    media.kind()
                ),
                cx,
            );
        }
        self.session
            .update(cx, |s, cx| s.watch_add(media, title, cx));
        true
    }

    /// Voice message: records from the chosen microphone in place of the
    /// box, as direct messages do.
    pub(super) fn start_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use invid_core::voice_note::{RecordError, Recorder};
        if self.taking.is_some() || self.shown.is_none() {
            return;
        }
        let input = self
            .session
            .read(cx)
            .connected_view()
            .map(|v| v.voice.audio.input_id.clone())
            .unwrap_or_default();
        let recorder = match Recorder::start(input) {
            Ok(r) => r,
            Err(e) => {
                toast::show(
                    Toast::danger(
                        "Recording unavailable",
                        match e {
                            RecordError::NoDevice => {
                                "No microphone was found. Connect one, or choose it in Settings."
                            }
                            RecordError::Failed => "The microphone couldn't be opened.",
                        },
                    ),
                    cx,
                );
                return;
            }
        };
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let alive = this.update_in(cx, |c, window, cx| {
                    let Some(taking) = c.taking.as_ref() else {
                        return false;
                    };
                    if taking.recorder.failed() {
                        c.taking = None;
                        toast::show(
                            Toast::danger(
                                "Recording failed",
                                "Your microphone stopped before the recording finished.",
                            ),
                            cx,
                        );
                        cx.notify();
                        return false;
                    }
                    // Stops and sends at two minutes, as direct messages do.
                    if taking.recorder.at_limit() && !taking.ending {
                        c.finish_recording(window, cx);
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.taking = Some(Taking {
            recorder,
            ending: false,
            _tick: tick,
        });
        cx.notify();
    }

    fn cancel_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.taking = None;
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    /// Stop and send: encoded away from the window, then sent as a message
    /// of its own, replying to what the box was replying to.
    fn finish_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use invid_core::voice_note::{MAX_SECONDS, MIN_SECONDS};
        let Some(taking) = self.taking.take().filter(|t| !t.ending) else {
            return;
        };
        let Some(channel) = self.shown.clone() else {
            return;
        };
        let mode = match self.write {
            Write::Reply(id) => Write::Reply(id),
            _ => Write::New,
        };
        let recorder = taking.recorder;
        let server = self.server.clone();
        let encoding = cx
            .background_executor()
            .spawn(async move { recorder.finish() });
        cx.spawn_in(window, async move |this, cx| {
            let recording = encoding.await;
            let _ = this.update_in(cx, |c, _, cx| match recording {
                // Another server is on screen by now: it isn't for that one.
                Some(_) if c.server != server => toast::show(
                    Toast::info("Voice message not sent", "You went to another server."),
                    cx,
                ),
                Some(r) if r.seconds >= MIN_SECONDS => {
                    let voice = invid_core::text::VoiceUpload {
                        info: invid_core::text::VoiceInfo {
                            duration_ms: (r.seconds.min(MAX_SECONDS) * 1000.) as u32,
                            waveform: r.waveform,
                        },
                        ogg: r.ogg,
                    };
                    if matches!(c.write, Write::Reply(_)) {
                        c.write = Write::New;
                    }
                    let reply = match mode {
                        Write::Reply(id) => Some(id),
                        _ => None,
                    };
                    c.post(
                        channel,
                        String::new(),
                        reply,
                        Vec::new(),
                        Some(voice),
                        Default::default(),
                        None,
                        cx,
                    );
                    cx.notify();
                }
                Some(_) => toast::show(
                    Toast::info("Recording too short", "Record for at least a second."),
                    cx,
                ),
                None => toast::show(
                    Toast::danger(
                        "Recording failed",
                        "Your microphone stopped before the recording finished.",
                    ),
                    cx,
                ),
            });
        })
        .detach();
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    fn choose_files(&mut self, cx: &mut Context<Self>) {
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            let _ = this.update(cx, |chat, cx| {
                for p in paths {
                    if chat.files.len() < MAX_ATTACHMENTS {
                        chat.files.push(p);
                    }
                }
                chat.update_slash(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// A pasted picture or copied files are attached, as chosen files
    /// are; text pastes into the box as usual.
    fn paste(&mut self, item: &gpui::ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut found = Vec::new();
        let mut failed = false;
        for entry in item.entries() {
            match entry {
                gpui::ClipboardEntry::Image(image) => match save_pasted(image) {
                    Ok(path) => found.push(path),
                    Err(_) => failed = true,
                },
                gpui::ClipboardEntry::ExternalPaths(paths) => {
                    found.extend(paths.paths().iter().filter(|p| p.is_file()).cloned())
                }
                gpui::ClipboardEntry::String(_) => {}
            }
        }
        if found.is_empty() && !failed {
            return false;
        }
        let room = MAX_ATTACHMENTS.saturating_sub(self.files.len());
        if found.len() > room {
            toast::show(
                Toast::danger(
                    "Couldn't attach",
                    format!("A message takes up to {MAX_ATTACHMENTS} files."),
                ),
                cx,
            );
        } else if failed {
            toast::show(
                Toast::danger("Couldn't attach", "The pasted picture couldn't be saved."),
                cx,
            );
        }
        self.files.extend(found.into_iter().take(room));
        // A command takes no files. The box is busy with the paste.
        if !self.files.is_empty() {
            self.slash = None;
        }
        cx.notify();
        true
    }

    fn act(&self, id: u64, action: Action, cx: &mut Context<Self>) {
        if let Some(channel) = self.shown.clone() {
            self.session
                .read(cx)
                .send(Command::ActText(channel, id, action));
        }
    }

    /// Deletes a message once the person confirms, as the DM thread does:
    /// holding Shift skips the question.
    fn delete(&mut self, id: u64, skip: bool, cx: &mut Context<Self>) {
        let Some(channel) = self.shown.clone() else {
            return;
        };
        if skip {
            self.act(id, Action::Delete, cx);
        } else {
            cx.emit(ChatEvent::DeleteMessage { channel, id });
        }
    }

    fn react(&self, m: &Message, emoji: &str, cx: &mut Context<Self>) {
        let mine = m.reactions.iter().any(|(e, _, me)| e == emoji && *me);
        self.act(
            m.id,
            Action::Reaction {
                emoji: emoji.to_owned(),
                add: !mine,
            },
            cx,
        );
    }

    fn edit(&mut self, m: &Message, window: &mut Window, cx: &mut Context<Self>) {
        if let Content::Text {
            body,
            verified: true,
            ..
        } = &m.content
        {
            if !matches!(self.write, Write::Edit(_)) {
                self.kept_draft = Some(self.composer.read(cx).value().to_owned());
            }
            self.write = Write::Edit(m.id);
            self.edit_preview_removed = false;
            self.composer.update(cx, |f, cx| f.set_value(body, cx));
            window.focus(&self.composer.focus_handle(cx), cx);
            cx.notify();
        }
    }

    fn reply(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        // From an edit: its text goes, the draft from before comes back.
        self.cancel_write(cx);
        self.write = Write::Reply(id);
        self.focus_composer(window, cx);
        cx.notify();
    }

    fn more_menu(
        &mut self,
        m: &Message,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        let manage = view.text.can_manage;
        let this = cx.entity();
        let id = m.id;
        let mut items = Vec::new();
        if view.text.can_react {
            let react = this.clone();
            let message = m.clone();
            items.push(Item::reactions(
                lines::QUICK_REACTIONS
                    .iter()
                    .map(|e| SharedString::from(*e))
                    .collect(),
                move |emoji, _, cx| {
                    react.update(cx, |c, cx| c.react(&message, &emoji, cx));
                },
            ));
        }
        let reply = this.clone();
        items.push(
            Item::action("Reply", move |w, cx| {
                reply.update(cx, |c, cx| c.reply(id, w, cx))
            })
            .icon("reply"),
        );
        if command::editable(m) {
            let edit = this.clone();
            let message = m.clone();
            items.push(
                Item::action("Edit", move |w, cx| {
                    edit.update(cx, |c, cx| c.edit(&message, w, cx))
                })
                .icon("edit"),
            );
        }
        if m.mine
            && m.preview.is_some()
            && crate::link_previews::enabled(cx)
            && matches!(m.content, Content::Text { verified: true, .. })
        {
            let remove = this.clone();
            let message = m.clone();
            items.push(
                Item::action("Remove preview", move |_, cx| {
                    remove.update(cx, |c, cx| c.remove_preview(&message, cx))
                })
                .icon("link_off"),
            );
        }
        if !self.selection.is_empty() {
            let selection = self.selection.clone();
            items.push(
                Item::action("Copy", move |_, cx| {
                    selection.copy(cx);
                })
                .icon("content_copy")
                .hint("Ctrl+C"),
            );
        } else if let Content::Text { body, .. } = &m.content
            && has_text(m)
        {
            let body = match &m.command {
                Some(command) => command::words(view, command),
                None => body.clone(),
            };
            items.push(
                Item::action("Copy text", move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(body.clone()))
                })
                .icon("content_copy"),
            );
        }
        if manage {
            let pin = this.clone();
            let pinned = m.pinned;
            items.push(
                Item::action(if pinned { "Unpin" } else { "Pin" }, move |_, cx| {
                    pin.update(cx, |c, cx| c.act(id, Action::Pin(!pinned), cx))
                })
                .icon("push_pin"),
            );
        }
        if view.text.can_create {
            let thread = this.clone();
            // Named from the words as shown: no markers, no spoiler.
            let body = match &m.content {
                Content::Text { .. } => command::plain(view, m),
                _ => String::new(),
            };
            items.push(
                Item::action("Start thread", move |_, cx| {
                    thread.update(cx, |c, cx| {
                        if let Some(channel) = c.shown.clone() {
                            cx.emit(ChatEvent::CreateThread {
                                channel,
                                message: Some(id),
                                name: lines::thread_name_from(&body, "New thread"),
                            });
                        }
                    })
                })
                .icon("forum"),
            );
        }
        if m.mine || manage {
            let delete = this.clone();
            items.push(Item::Separator);
            items.push(
                Item::action("Delete message", move |window, cx| {
                    let shift = window.modifiers().shift;
                    delete.update(cx, |c, cx| c.delete(id, shift, cx))
                })
                .icon("delete")
                .danger(true),
            );
        }
        crate::ui::context_menu::open_message(at, items, false, cx.entity_id(), id, window, cx);
    }

    // ---- Attachments -------------------------------------------------------

    fn picture(
        &mut self,
        key: Key,
        mime: &str,
        cx: &mut Context<Self>,
    ) -> Option<Arc<RenderImage>> {
        let still = cx.reduce_motion();
        self.picture_as(key, mime, cx, move |bytes, mime| {
            media::decode(bytes, mime, still)
        })
    }

    /// The same, decoded by `decode` the first time it is asked for.
    fn picture_as(
        &mut self,
        key: Key,
        mime: &str,
        cx: &mut Context<Self>,
        decode: impl FnOnce(&[u8], &str) -> Option<Arc<RenderImage>> + Send + 'static,
    ) -> Option<Arc<RenderImage>> {
        match self.pictures.get(&key) {
            Some(Picture::Ready(image)) => return Some(image.clone()),
            Some(_) => return None,
            None => {}
        }
        let channel = self.shown.clone()?;
        let (command, reply) = Command::media(channel, key.0, key.1);
        self.session.read(cx).send(command);
        let mime = mime.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let media = reply.await.ok().and_then(Result::ok);
            let image = match media {
                Some(m) => {
                    // Those a webhook's post brought wait for one another.
                    let turn = match picture_at(key.1) {
                        Some(_) => Some(invid_core::avatars::decode_turn().await),
                        None => None,
                    };
                    let decodes = async move {
                        let _turn = turn;
                        decode(&m.bytes, &mime)
                    };
                    cx.background_executor().spawn(decodes).await
                }
                None => None,
            };
            let _ = this.update(cx, |chat, cx| {
                chat.pictures.insert(
                    key,
                    match image {
                        Some(i) => Picture::Ready(i),
                        None => Picture::Failed,
                    },
                );
                cx.notify();
            });
        });
        self.pictures.insert(key, Picture::Loading(task));
        None
    }

    /// Copies a picture attachment to the clipboard as it was sent (a GIF
    /// stays a GIF).
    fn copy_picture(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(channel) = self.shown.clone() else {
            return;
        };
        let (command, reply) = Command::media(channel, key.0, key.1);
        self.session.read(cx).send(command);
        cx.spawn(async move |_, cx| {
            let media = reply.await.ok().and_then(Result::ok);
            cx.update(|cx| {
                let format = media.as_ref().and_then(|m| match m.mime.as_str() {
                    "image/png" => Some(gpui::ImageFormat::Png),
                    "image/jpeg" => Some(gpui::ImageFormat::Jpeg),
                    "image/gif" => Some(gpui::ImageFormat::Gif),
                    "image/webp" => Some(gpui::ImageFormat::Webp),
                    _ => None,
                });
                match (media, format) {
                    (Some(m), Some(format)) => {
                        let image = gpui::Image::from_bytes(format, m.bytes.to_vec());
                        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                        toast::show(Toast::done("Picture copied", ""), cx);
                    }
                    _ => toast::show(
                        Toast::danger("Couldn't copy", "The picture couldn't be fetched."),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn save(&mut self, key: Key, name: &str, cx: &mut Context<Self>) {
        let Some(channel) = self.shown.clone() else {
            return;
        };
        let source = super::video::BytesSource::Attachment {
            session: self.session.clone(),
            server: self.on_server.clone(),
            channel,
            message: key.0,
            index: key.1,
        };
        super::video::save_as(name, source, cx);
    }

    fn play(&mut self, key: Key, cx: &mut Context<Self>) {
        self.play_at(key, false, None, cx);
    }

    /// Play or pause a sound; a voice message can start from `at`, 0 to 1.
    fn play_at(&mut self, key: Key, voice: bool, at: Option<f32>, cx: &mut Context<Self>) {
        if let Some(audio) = self.audio.as_mut()
            && audio.key == key
        {
            match (&audio.playback, at) {
                (Some(p), Some(at)) => {
                    let (_, total) = p.times();
                    p.seek(total * at as f64);
                }
                (Some(p), None) => p.set_playing(!p.playing()),
                // Still fetching: pressing again stops it.
                (None, None) => self.audio = None,
                (None, Some(at)) => audio.start_at = Some(at),
            }
            cx.notify();
            return;
        }
        let Some(channel) = self.shown.clone() else {
            return;
        };
        let session = self.session.read(cx);
        let output = session
            .connected_view()
            .map(|v| v.voice.audio.output_id.clone())
            .unwrap_or_default();
        let (command, reply) = Command::media(channel, key.0, key.1);
        session.send(command);
        let volume = self.audio_volume;
        let tick = cx.spawn(async move |this, cx| {
            let media = reply.await.ok().and_then(Result::ok);
            let ok = this.update(cx, |chat, cx| {
                let Some(audio) = chat.audio.as_mut().filter(|a| a.key == key) else {
                    return false;
                };
                audio.loading = false;
                match media {
                    Some(m) => {
                        let playback = Playback::start(m.bytes.to_vec(), output, volume);
                        if audio.voice {
                            playback.set_rate(crate::ui::voice_note::speed());
                        }
                        audio.playback = Some(playback);
                    }
                    None => toast::show(
                        Toast::danger("Couldn't play", "The sound couldn't be fetched."),
                        cx,
                    ),
                }
                cx.notify();
                true
            });
            if !matches!(ok, Ok(true)) {
                return;
            }
            // Redraws the time while it plays.
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let alive = this.update(cx, |chat, cx| {
                    let Some(audio) = chat.audio.as_mut().filter(|a| a.key == key) else {
                        return false;
                    };
                    if let Some(p) = audio.playback.as_ref()
                        && audio.voice
                    {
                        let (at, total) = p.times();
                        if let Some(start) = audio.start_at.take().filter(|_| total > 0.) {
                            p.seek(total * start as f64);
                        }
                        if !p.playing() && total > 0. && at >= total && !audio.seeking {
                            chat.audio = None;
                            cx.notify();
                            return false;
                        }
                    }
                    if audio.playback.as_ref().is_some_and(|p| p.failed()) {
                        chat.audio = None;
                        toast::show(
                            Toast::danger(
                                "Couldn't play",
                                "This sound can't be played here. Save it to listen.",
                            ),
                            cx,
                        );
                        cx.notify();
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        });
        self.audio = Some(Audio {
            key,
            playback: None,
            loading: true,
            voice,
            start_at: at,
            seeking: false,
            _tick: tick,
        });
        cx.notify();
    }

    // ---- Drawing -----------------------------------------------------------

    fn header(
        &mut self,
        view: &View,
        channel: &model::Channel,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let search_focused = self.search.read(cx).is_focused(window);
        if search_focused {
            let known = view.community.known.as_deref();
            let people = model::group_users(known, &view.members, &view.community.roles);
            let channels: Vec<String> = (view.channels.iter())
                .filter_map(model::channel)
                .map(|c| c.name.to_owned())
                .collect();
            self.search_rows = model::search_rows(
                self.search.read(cx).value(),
                &people,
                &channels,
                &view.community.roles,
            );
        } else {
            self.search_menu = true;
            self.search_chosen = None;
            self.search_rows.clear();
        }
        let search_open = self.search_menu && !self.search_rows.is_empty();
        let search_box = {
            let bounds = self.search_bounds.clone();
            let trigger = div()
                .relative()
                .flex()
                .items_center()
                .gap(theme::sp(6.))
                .debug_selector(|| "vch-search-box".into())
                .w_full()
                .h(theme::sp(32.))
                .px(theme::sp(8.))
                .rounded(theme::RADIUS_CONTROL)
                .border_1()
                .border_color(if search_focused {
                    theme::ACCENT
                } else {
                    theme::CONTROL_BORDER
                })
                .when(search_focused, |d| d.shadow(theme::focus_ring()))
                .bg(theme::SUNKEN)
                .child(
                    gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
                .child(
                    Icon::new("search")
                        .size(theme::sp(16.))
                        .color(theme::TEXT_3),
                )
                .child(div().flex_1().min_w_0().child(self.search.clone()))
                // Pressed again after Escape, its menu is back.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.search_menu = true;
                        cx.notify();
                    }),
                );
            let this = cx.weak_entity();
            let popover = Popover::new("vsearch-popover", search_open, trigger, move |_, cx| {
                let _ = this.update(cx, |chat, cx| {
                    chat.search_menu = false;
                    cx.notify();
                });
            })
            .block()
            .placement(Placement::BelowEnd);
            match search_open {
                true => popover.content(self.search_menu_surface(cx)),
                false => popover,
            }
        };
        // What the server rail and the channel list leave of the window.
        let width = window.viewport_size().width / theme::scaled(1., window)
            - theme::design(theme::RAIL_WIDTH)
            - theme::design(theme::SIDEBAR_WIDTH);
        let mine = view.voice.channel.as_deref() == Some(channel.id);
        let offline = view.community.service != invid_core::community::Service::Running;
        let slow = channel.details.slowmode;
        let history = view.text.operator_reads;
        let here = view.text.channel.as_deref() == Some(channel.id);
        let hooked = match &view.text {
            _ if !here => None,
            text if text.webhook_reads => Some(WEBHOOK_NOTICE),
            text if text.webhook_still_reads => Some(WEBHOOK_STILL_NOTICE),
            _ => None,
        };
        let hook_changed = here && view.text.webhook_key_changed;
        let id = channel.id.to_owned();
        let members_list = view.community.server.has("members.list");
        // A double-click in the channel list joins too; this is the way
        // without a mouse. Leaving is in the voice bar.
        let join = channel.voice && channel.allowed && !mine;
        let fit = model::HeaderFit::of(width);
        // Opened from its button, the search box has the tools' place until
        // the keyboard goes elsewhere.
        let searching = search_focused && fit.search.is_none();
        // A muted feed counts nothing, whenever it was muted, and the log
        // open counts nothing either.
        let new_in_log = if self.log_prefs.muted || self.panel == Some(Panel::Log) {
            0
        } else {
            view.board
                .log
                .entries
                .iter()
                .filter(|e| e.seq as usize > self.log_seen && self.log_shows(e))
                .count()
        };
        let new_count = if new_in_log > 99 {
            "99+".to_string()
        } else {
            new_in_log.to_string()
        };
        let panel = self.panel;
        let menu = self.menu.then(|| {
            // `.popover.menu.voice__channel-menu`: rows 2px apart, the
            // icons 18px and muted (the danger row's too).
            popover_surface()
                .w(theme::sp(220.))
                .flex()
                .flex_col()
                .gap(theme::sp(2.))
                .p(theme::sp(6.))
                .id("vrole-7-639")
                .role(gpui::Role::Menu)
                .aria_label("Channel actions")
                .when(join, |d| {
                    d.child(
                        div().debug_selector(|| "vch-menu-join".into()).child(
                            MenuRow::new("vch-menu-join", "Join voice")
                                .icon("volume_up")
                                .icon_size(theme::sp(18.))
                                .icon_colour(theme::TEXT_3)
                                .disabled(offline)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.menu = false;
                                    this.session.update(cx, |s, cx| s.join(id.clone(), cx));
                                    cx.notify();
                                })),
                        ),
                    )
                    .child(menu_rule())
                })
                .map(|d| {
                    // Chosen again, an open panel closes.
                    let row = |id: &'static str, label, icon, p| {
                        div().debug_selector(move || id.into()).child(
                            MenuRow::new(id, label)
                                .icon(icon)
                                .icon_size(theme::sp(18.))
                                .icon_colour(theme::TEXT_3)
                                .active(panel == Some(p))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.menu = false;
                                    if this.panel == Some(p) {
                                        this.panel = None;
                                        this.save_panels(cx);
                                        cx.notify();
                                    } else {
                                        this.open_panel(p, cx);
                                    }
                                })),
                        )
                    };
                    d.when(members_list, |d| {
                        d.child(row("vch-menu-users", "Members", "group", Panel::Users))
                    })
                    .child(row(
                        "vch-menu-info",
                        "Channel info",
                        "info",
                        Panel::Info,
                    ))
                })
                .child(
                    MenuRow::new("vch-threads", "Threads")
                        .icon("forum")
                        .icon_size(theme::sp(18.))
                        .icon_colour(theme::TEXT_3)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = false;
                            this.open_panel(Panel::Threads, cx);
                        })),
                )
                .child(
                    MenuRow::new("vch-pins", "Pinned messages")
                        .icon("push_pin")
                        .icon_size(theme::sp(18.))
                        .icon_colour(theme::TEXT_3)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = false;
                            this.open_panel(Panel::Pins, cx);
                        })),
                )
                .child(
                    MenuRow::new("vch-log", "Server log")
                        .icon("history")
                        .icon_size(theme::sp(18.))
                        .icon_colour(theme::TEXT_3)
                        .when(new_in_log > 0, |r| {
                            r.trailing(style::count(new_count.clone(), false))
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = false;
                            this.open_panel(Panel::Log, cx);
                        })),
                )
        });
        let more = IconButton::new(
            "vch-more",
            "more_horiz",
            if new_in_log > 0 {
                format!("More channel actions, {new_in_log} new in the server log")
            } else {
                "More channel actions".into()
            },
        )
        .outlined()
        .expanded(self.menu)
        .when(new_in_log > 0, |b| {
            b.badge(
                // `.vbadge`: 16px, centred on the button's corner, parted
                // from the button by a 2px ring in the pane's colour, drawn
                // over the button's border. Grey, as in the menu: red is for
                // what is meant for this person.
                div()
                    .absolute()
                    .top(theme::sp(-8.))
                    .right(theme::sp(-8.))
                    .flex()
                    .p(theme::sp(2.))
                    .rounded(theme::RADIUS_PILL)
                    .bg(theme::CANVAS)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .min_w(theme::sp(16.))
                            .h(theme::sp(16.))
                            .px(theme::sp(4.))
                            .rounded(theme::RADIUS_PILL)
                            .bg(theme::CONTROL_HOVER)
                            .text_color(theme::WHITE)
                            .text_size(theme::sp(10.))
                            .font_weight(FontWeight::BOLD)
                            .line_height(theme::sp(16.))
                            .whitespace_nowrap()
                            .font_features(theme::tabular_nums())
                            .child(new_count.clone()),
                    ),
            )
        })
        .on_click(cx.listener(|this, _, _, cx| {
            this.menu = !this.menu;
            cx.notify();
        }));
        let mut more = Popover::new(
            "vch-menu",
            self.menu,
            more,
            cx.listener(|this, _: &(), _, cx| {
                this.menu = false;
                cx.notify();
            })
            .into_dismiss(),
        )
        .placement(Placement::BelowEnd)
        // `.voice__channel-menu`: 8px under the button.
        .gap(theme::sp(8.));
        if let Some(menu) = menu {
            more = more.content(menu);
        }
        let slow_label = model::slowmode_label(slow);
        let bypass = slow > 0
            && channel.details.overrides.is_empty()
            && model::has(&view.board.standing, "text.bypassSlowmode");
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(12.))
            .h(theme::PANE_HEAD)
            .pl(theme::sp(20.))
            .pr(theme::sp(16.))
            .border_b_1()
            .border_color(theme::BORDER)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(6.))
                            .min_w_0()
                            .h(theme::sp(18.2))
                            .text_size(theme::sp(14.))
                            .line_height(theme::sp(18.2))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Icon::new(if channel.voice { "volume_up" } else { "tag" }).size(theme::sp(18.)).color(theme::TEXT_3))
                            .child(div().debug_selector(|| "vch-name".into()).flex_1().min_w_0().truncate().child(channel.name.to_owned())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(6.))
                            .min_w_0()
                            .mt(theme::sp(2.))
                            // As tall as what it holds: 13px for the lock
                            // alone, the text's 18px line with a topic.
                            .line_height(theme::sp(18.))
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(
                                // `.vseal`: 2px in.
                                div()
                                    .id("vseal")
                                    .ml(theme::sp(2.))
                                    .flex()
                                    .role(gpui::Role::Image)
                                    .aria_label("End-to-end encrypted")
                                    .tooltip(crate::ui::tooltip("End-to-end encrypted"))
                                    .child(Icon::new("lock").size(theme::sp(13.)).color(theme::TEXT_3)),
                            )
                            .when(history, |d| {
                                d.child(
                                    div()
                                        .id("vseal-history")
                                        .role(gpui::Role::Image)
                                        .aria_label("History on this server can be read by its operator")
                                        .tooltip(crate::ui::tooltip("History on this server can be read by its operator. Its operator lets newcomers read text history straight away, so the server holds a key to it."))
                                        .child(Icon::new("visibility").size(theme::sp(13.)).color(theme::WARN)),
                                )
                            })
                            .when_some(hooked, |d, notice| {
                                d.child(
                                    div()
                                        .id("vseal-webhooks")
                                        .debug_selector(|| "vseal-webhooks".into())
                                        .role(gpui::Role::Image)
                                        .aria_label(notice)
                                        .tooltip(crate::ui::tooltip(notice))
                                        .child(Icon::new("webhook").size(theme::sp(13.)).color(theme::WARN)),
                                )
                            })
                            .when(hook_changed, |d| {
                                d.child(
                                    div()
                                        .id("vseal-webhook-key")
                                        .debug_selector(|| "vseal-webhook-key".into())
                                        .role(gpui::Role::Image)
                                        .aria_label(WEBHOOK_KEY_NOTICE)
                                        .tooltip(crate::ui::tooltip(WEBHOOK_KEY_NOTICE))
                                        .child(Icon::new("gpp_maybe").size(theme::sp(13.)).color(theme::WARN)),
                                )
                            })
                            .when(slow > 0, |d| {
                                d.child(
                                    div()
                                        .id("vslowmode")
                                        .flex()
                                        .items_center()
                                        .gap(theme::sp(2.))
                                        .aria_label(SharedString::from(format!("Slow mode: {slow_label}")))
                                        .tooltip(crate::ui::tooltip(format!(
                                            "Slow mode: {slow_label}. Each person can send one message every {slow_label}.{}",
                                            if bypass { " You aren't limited by it." } else { "" }
                                        )))
                                        .child(Icon::new("timer").size(theme::sp(13.)).color(theme::TEXT_3))
                                        .child(slow_label.clone()),
                                )
                            })
                            .when(fit.topic && !channel.details.topic.is_empty(), |d| {
                                d.child("·")
                                    .child(div().truncate().child(channel.details.topic.clone()))
                            }),
                    ),
            )
            .child(
                // `.voice__channel-tools`: 2px apart. Centred in the head's
                // 71px, Chrome put this 32px row at 19.5px and drew it at
                // 20; GPUI rounds the half toward zero. The 1px margin makes
                // the centring land on 20.
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .mt(theme::sp(1.))
                    .gap(theme::sp(2.))
                    .when(fit.search.is_none() && !searching, |d| {
                        d.child(
                            div().debug_selector(|| "vch-search".into()).mr(theme::sp(4.)).child(
                                IconButton::new("vch-search", "search", "Search messages")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.focus_search(window, cx);
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .when(fit.search.is_some() || searching, |d| d.child(
                        // Wider, with the soft ring, while it has the focus.
                        div()
                            .w(theme::sp(match fit.search {
                                Some(usual) if !search_focused => usual,
                                _ => fit.searching,
                            }))
                            .mr(theme::sp(4.))
                            .child(search_box),
                    ))
                    // `.vbadged`: 2px further along.
                    .when(!searching, |d| {
                        d.child(
                            div()
                                .debug_selector(|| "vch-more".into())
                                .ml(theme::sp(2.))
                                .child(more),
                        )
                    }),
            )
            .into_any_element()
    }

    /// Puts the caret in the message box (after sending, as 1.0.0 did).
    /// For a command being filled in, its first option.
    pub fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        match self.form() {
            Some(form) => form.update(cx, |f, cx| f.focus_first(window, cx)),
            None => window.focus(&self.composer.focus_handle(cx), cx),
        }
    }

    /// Saves the Members grouping and whether Members or the log is open.
    /// Whether the Server log shows an entry: not cleared and not of a
    /// hidden kind. A muted feed still lists everything; it only stops
    /// counting new entries.
    pub(super) fn log_shows(&self, e: &invid_core::moderation::LogEntry) -> bool {
        e.seq > self.log_cleared && self.log_prefs.shows(e.kind)
    }

    fn last_log(&self, cx: &App) -> u64 {
        self.session
            .read(cx)
            .connected_view()
            .and_then(|v| v.board.log.entries.back())
            .map_or(0, |e| e.seq)
    }

    /// Mutes or unmutes the Server log's feed and saves it.
    pub(super) fn set_log_muted(&mut self, muted: bool, cx: &mut Context<Self>) {
        // What came while it was muted is listed but never counted.
        if !muted {
            self.log_seen = self.last_log(cx) as usize;
        }
        self.log_prefs.muted = muted;
        self.log_menu = false;
        self.save_log_prefs(cx);
        cx.notify();
    }

    /// Clears the Server log as shown here.
    pub(super) fn clear_log(&mut self, cx: &mut Context<Self>) {
        self.log_cleared = self.last_log(cx);
        self.kept_log.hidden = true;
        self.log_menu = false;
        cx.notify();
    }

    pub(super) fn save_log_prefs(&self, cx: &App) {
        if let Some(profile) = self.session.read(cx).profile() {
            // Not saving a view preference is not worth interrupting for.
            let _ = profile.save_log_preferences(&self.log_prefs);
        }
    }

    pub(super) fn save_panels(&self, cx: &App) {
        if let Some(profile) = self.session.read(cx).profile() {
            // Not saving a view preference is not worth interrupting for.
            let _ = profile.change_voice_settings(|s| {
                s.show_users = self.panel == Some(Panel::Users);
                s.show_log = self.panel == Some(Panel::Log);
            });
        }
    }

    /// Puts a decoded attachment picture in, for preview states, whose
    /// fixture session answers no media requests.
    pub fn fixture_picture(&mut self, message: u64, index: usize, image: Arc<RenderImage>) {
        self.pictures
            .insert((message, index), Picture::Ready(image));
    }

    pub fn open_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        if let Some(channel) = self.shown.clone() {
            match panel {
                Panel::Pins => session.send(Command::TextPins(channel, true)),
                Panel::Threads => session.send(Command::Threads(
                    channel,
                    invid_core::text::Threads::List(false),
                )),
                _ => {}
            }
        }
        if panel == Panel::Log {
            self.log_seen = session
                .connected_view()
                .and_then(|v| v.board.log.entries.back())
                .map_or(0, |e| e.seq as usize);
            // Opened at the newest line.
            let list = &self.kept_log.list;
            list.set_follow_mode(gpui::FollowMode::Tail);
            list.scroll_to_end();
            self.read_kept_log(cx);
        }
        self.panel = Some(panel);
        self.save_panels(cx);
        cx.notify();
    }

    fn line(&mut self, item: usize, cx: &mut Context<Self>) -> AnyElement {
        if item == 0 {
            return self.start(cx);
        }
        if item > self.messages.len() {
            return self.pending_line(item - 1 - self.messages.len(), cx);
        }
        let line = self.message_line(item, cx);
        match self.messages.get(item - 1) {
            Some(m) => self.fresh.wrap(&m.id.to_string(), line, cx),
            None => line,
        }
    }

    fn message_line(&mut self, item: usize, cx: &mut Context<Self>) -> AnyElement {
        let messages = self.messages.clone();
        let ix = item - 1;
        let Some(m) = messages.get(ix) else {
            return div().into_any_element();
        };
        let session = self.session.read(cx);
        let Some(view) = session.connected_view().cloned() else {
            return div().into_any_element();
        };
        let prev = ix.checked_sub(1).and_then(|i| messages.get(i));
        let grouped = prev.is_some_and(|p| {
            same_author(p, m)
                && m.reply_to.is_none()
                && m.created_at.saturating_sub(p.created_at) < 7 * 60 * 1000
                && !matches!(p.content, Content::Deleted)
        });
        let me = view.board.standing.me;
        let colour = view
            .author_colour(m.kind, m.author_id)
            .as_deref()
            .and_then(style::hex_colour);
        let custom: Vec<String> = view
            .community
            .emojis
            .iter()
            .map(|e| e.name.clone())
            .collect();
        let is_custom = |n: &str| custom.iter().any(|c| c == n);
        let (body, sealed) = match &m.content {
            Content::Text { body, .. } => (body.clone(), false),
            Content::Unencrypted(body) => (body.clone(), false),
            Content::Waiting => (lines::WAITING_TEXT.into(), true),
            Content::Unreadable => (lines::FAILED_TEXT.into(), true),
            Content::Deleted => ("This message was deleted.".into(), true),
        };
        let parts = if sealed {
            vec![lines::Part::Inline {
                quote: false,
                runs: vec![(Default::default(), vec![Piece::Text(body.clone())])],
            }]
        } else if let Some(asked) = &m.command {
            command::parts(&view, asked, &is_custom)
        } else {
            lines::formatted_with(&body, m.kind.markup(), &is_custom)
        };
        let pieces: Vec<Piece> = lines::read_pieces(&parts).cloned().collect();
        // A webhook mentions nobody, whatever its text says.
        let mentioned = !m.mine
            && m.kind != AuthorKind::Webhook
            && pieces.iter().any(|p| match p {
                Piece::User(id) => *id == me,
                Piece::Everyone | Piece::Here => true,
                Piece::Role(r) => view
                    .members
                    .iter()
                    .find(|x| x.id == me)
                    .is_some_and(|x| x.roles.contains(r)),
                _ => false,
            });
        // A reply to you stands out, as a mention does (`is-for-me`).
        let for_me = !m.mine
            && !mentioned
            && m.reply_to.is_some_and(|r| {
                messages
                    .iter()
                    .find(|x| x.id == r)
                    .is_some_and(|x| x.author_id == me && !matches!(x.content, Content::Deleted))
            });
        let emoji_pictures = self.emoji_pictures(&pieces, &view, cx);
        let text = self.rich(
            m,
            &parts,
            sealed,
            &view,
            emoji_pictures,
            cx.entity().downgrade(),
        );
        let selected = crate::ui::context_menu::message_selected(cx.entity_id(), m.id, cx);
        let hovered = self.hovered.contains(&m.id) || selected;
        let id = m.id;
        let picture = if grouped {
            None
        } else {
            self.author_picture(m, cx)
        };
        let shown_author = view.message_author(m).to_owned();
        let kind = m.kind;
        // A webhook is nobody: it has no profile.
        let profile = m.author_id != 0 && kind != AuthorKind::Webhook;
        let mut avatar = Avatar::new(shown_author.clone())
            .size(theme::sp(32.))
            .round(true);
        if let Some(p) = picture.clone() {
            avatar = avatar.picture(p);
        }
        let author_id = m.author_id;
        let author_name = m.author.clone();
        let mut person = Person {
            avatar: picture.clone(),
            ..super::status::person(&self.session, &view, author_id, &m.author, cx)
        };
        if m.kind == AuthorKind::Bot && person.bot.is_none() {
            person.bot = Some(Default::default());
            person.status = Some("Not in this server any more".into());
        }
        let time = invid_core::local_time::clock_time((m.created_at / 1000) as i64);
        let day = invid_core::local_time::day_label((m.created_at / 1000) as i64);
        let new_day = prev.is_none_or(|p| {
            !invid_core::local_time::same_day(
                (p.created_at / 1000) as i64,
                (m.created_at / 1000) as i64,
            )
        });
        let unread_line = self.unread_line_ix == Some(ix);
        let grouped = grouped && !new_day && !unread_line;
        let clock = invid_core::local_time::clock_time((m.created_at / 1000) as i64);
        // The reply line (`ReplyLine`): a curve from the avatar, the
        // original's author with their small avatar, its first picture (or a
        // glyph for a video or file), and its text.
        let reply = m.reply_to.map(|rid| {
            let original = messages.iter().find(|x| x.id == rid).cloned();
            let deleted = original
                .as_ref()
                .is_some_and(|o| matches!(o.content, Content::Deleted));
            let count = original.as_ref().map_or(0, |o| match &o.content {
                Content::Text { attachments, .. } => {
                    (*attachments).max(o.attachments.len() + o.filenames.len())
                }
                _ => 0,
            });
            let sealed = original
                .as_ref()
                .is_some_and(|o| matches!(o.content, Content::Waiting | Content::Unreadable));
            let body: String = match original.as_ref().map(|o| &o.content) {
                // Shown plainly: no markers, spoilers hidden.
                Some(Content::Text { .. } | Content::Unencrypted(_)) => {
                    let said = original.as_ref().map(|o| command::plain(&view, o));
                    said.unwrap_or_default().chars().take(160).collect()
                }
                Some(Content::Deleted) => lines::DELETED_REPLY_TEXT.into(),
                Some(Content::Waiting) => lines::WAITING_TEXT.into(),
                Some(Content::Unreadable) => lines::FAILED_TEXT.into(),
                None => (m.quote.as_ref()).map_or_else(String::new, |q| q.words.clone()),
            };
            let words = if !deleted && body.trim().is_empty() && count > 0 {
                if count == 1 {
                    "An attachment".to_owned()
                } else {
                    format!("{count} attachments")
                }
            } else {
                body
            };
            let thumb = original
                .as_ref()
                .filter(|_| !deleted && count > 0)
                .map(|o| match o.attachments.first() {
                    Some(a) if a.kind == invid_core::text::MediaKind::Image => {
                        let picture = self.picture((o.id, 0), &a.mime.clone(), cx);
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(theme::sp(20.))
                            .overflow_hidden()
                            .rounded(theme::RADIUS_CONTROL)
                            .bg(theme::RAISED)
                            .when_some(picture, |d, p| {
                                d.child(gpui::img(p).size_full().object_fit(gpui::ObjectFit::Cover))
                            })
                    }
                    first => div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(theme::sp(20.))
                        .rounded(theme::RADIUS_CONTROL)
                        .bg(theme::RAISED)
                        .child(
                            Icon::new(
                                if first
                                    .is_some_and(|a| a.kind == invid_core::text::MediaKind::Video)
                                {
                                    "movie"
                                } else {
                                    "attach_file"
                                },
                            )
                            .size(theme::sp(14.))
                            .color(theme::TEXT_3),
                        ),
                });
            let coloured =
                |kind, id| (view.author_colour(kind, id).as_deref()).and_then(style::hex_colour);
            let who = original.as_ref().filter(|_| !deleted).map(|o| {
                let colour = coloured(o.kind, o.author_id);
                let picture = self.author_picture(o, cx);
                let name = view.message_author(o).to_owned();
                let mut small = Avatar::new(name.clone()).size(theme::sp(16.)).round(true);
                if let Some(p) = picture {
                    small = small.picture(p);
                }
                (name, colour, Some(small), o.kind)
            });
            // One that isn't loaded, from what came with the reply.
            let quote = (m.quote.as_ref())
                .filter(|q| original.is_none() && !q.author.is_empty())
                .map(|q| {
                    let name = view.shown_author(q.kind, q.author_id, &q.author);
                    let colour = coloured(q.kind, q.author_id);
                    (name.to_owned(), colour, None, q.kind)
                });
            let who = who.or(quote);
            let label = match &who {
                Some((name, .., kind)) => {
                    format!("Replying to {}: {words}", tag::spoken(name, *kind))
                }
                None if deleted => "Replying to a deleted message".to_owned(),
                None => format!("Replying to: {words}"),
            };
            div()
                .id(("vreply", id))
                .keyboard()
                .group("vreply")
                .relative()
                .flex()
                .items_center()
                .gap(theme::sp(6.))
                // 1.0.0's button is the row's width moved 16px right, so
                // its text runs past the row's end.
                .ml(theme::sp(16.))
                .mr(theme::sp(-16.))
                .mb(theme::sp(2.))
                .pl(theme::sp(28.))
                .h(theme::sp(20.))
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(label))
                .when(!deleted, |d| d.cursor_pointer())
                .debug_selector(move || format!("vreply-{id}"))
                .when(!deleted, |d| {
                    d.on_click(cx.listener(move |this, _, _, cx| {
                        let session = this.session.read(cx);
                        let parent = (session.connected_view()).and_then(|v| v.text.parent.clone());
                        if let Some(channel) = this.shown.clone() {
                            this.go_to(channel, parent, rid, cx);
                        }
                    }))
                })
                .child(
                    div()
                        .absolute()
                        .top(theme::sp(8.))
                        .left_0()
                        .w(theme::sp(26.))
                        .h(theme::sp(10.))
                        .border_t_2()
                        .border_l_2()
                        .border_color(theme::BORDER)
                        .rounded_tl(theme::sp(6.)),
                )
                .when_some(who, |d, (name, colour, small, kind)| {
                    d.children(small.map(|small| div().flex_none().child(small)))
                        .child(
                            div()
                                .debug_selector(move || format!("vreply-name-{id}"))
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(kind != AuthorKind::Person, |d| {
                                    d.max_w(theme::sp(240.)).truncate()
                                })
                                .when_some(colour, |d, c| d.text_color(c))
                                .child(kind.short_name(&name)),
                        )
                        .children(Tag::for_author(kind).map(|tag| {
                            div()
                                .debug_selector(move || format!("vreply-tag-{id}"))
                                .flex_none()
                                .child(tag)
                        }))
                })
                .children(thumb)
                .child(
                    div()
                        .debug_selector(move || format!("vreply-words-{id}"))
                        .min_w_0()
                        .truncate()
                        .pr(theme::sp(3.))
                        .line_height(gpui::relative(1.4))
                        .when(deleted || sealed, |d| d.italic())
                        .group_hover("vreply", |s| s.text_color(theme::TEXT))
                        .child(words),
                )
        });
        let link_card = self.message_card(m, &view, cx);
        let embeds = self.embed_cards(m, &view, cx);
        let attachments = self.attachments(m, cx);
        let poll = m.poll.as_ref().map(|p| self.poll_card(m, p, &view, cx));
        let reactions = self.reactions(m, &view, cx);
        let actionable = !matches!(m.content, Content::Deleted);
        // The toolbar stays clear of a code block's own button.
        let coded = parts.iter().any(|p| matches!(p, lines::Part::Code { .. }));
        let first = matches!(parts.first(), Some(lines::Part::Code { .. }));
        let raise = if first && grouped && m.poll.is_none() {
            CODE_RAISE
        } else {
            crate::ui::context_menu::TOOLBAR_RAISE
        };
        let aside = if coded { CODE_ASIDE } else { 0. };
        let tools = (hovered && actionable).then(|| {
            let bar = self.tools(m, &view, cx);
            crate::ui::context_menu::raised(bar, raise, aside)
        });
        let message = m.clone();
        let line = div()
            .id(("vline", id))
            .relative()
            .w_full()
            .when(actionable, |d| d.min_h(theme::sp(34.)))
            .flex()
            .flex_col()
            .pl(theme::sp(8.))
            .pr(theme::sp(8.))
            .pt(theme::sp(2.))
            .pb(theme::sp(2.))
            .rounded(theme::RADIUS_CONTROL)
            .border_l_2()
            .border_color(gpui::transparent_black())
            .when(mentioned, |d| {
                d.bg(style::with_alpha(theme::WARN, 0.08))
                    .border_l_2()
                    .border_color(theme::WARN)
            })
            .when(for_me, |d| {
                d.bg(theme::ACCENT_TINT)
                    .border_l_2()
                    .border_color(theme::ACCENT)
            })
            .when(hovered && !mentioned && !for_me, |d| d.bg(theme::SUNKEN))
            .when(selected || self.lit == Some(id), |d| {
                d.bg(theme::ACCENT_TINT).border_color(theme::ACCENT)
            })
            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                crate::ui::context_menu::MessageHover::changed(
                    this,
                    |this| &mut this.hovered,
                    id,
                    crate::ui::context_menu::Over::Row,
                    *on,
                    cx,
                );
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.more_menu(&message, e.position, window, cx)
                }),
            )
            .children(reply)
            .child(
                div()
                    .flex()
                    .gap(theme::sp(12.))
                    .child(
                        // `.line__gutter`: the time on one line, right
                        // aligned, running out to the left if wider.
                        div()
                            .flex()
                            .flex_none()
                            .justify_end()
                            .w(theme::sp(32.))
                            .when(!grouped, |d| d.child(avatar))
                            .when(grouped && hovered, |d| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .pt(theme::sp(3.))
                                        .text_size(theme::sp(10.))
                                        .text_color(theme::TEXT_3)
                                        .whitespace_nowrap()
                                        .child(clock.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .when(!grouped, |d| {
                                d.child(
                                    div()
                                        .flex()
                                        .items_baseline()
                                        .gap(theme::sp(8.))
                                        .h(theme::sp(21.))
                                        .text_size(theme::sp(14.))
                                        .line_height(theme::sp(21.))
                                        .child(
                                            div()
                                                .id(("channel-author", id))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colour.unwrap_or(theme::TEXT))
                                                // Its own name may be long.
                                                .when(kind != AuthorKind::Person, |d| {
                                                    d.min_w_0().truncate()
                                                })
                                                .when(!profile, |d| {
                                                    d.role(gpui::Role::Group).aria_label(
                                                        tag::spoken(&shown_author, kind),
                                                    )
                                                })
                                                .when(profile, |d| {
                                                    d.keyboard()
                                                        .debug_selector(move || {
                                                            format!("channel-author-{id}")
                                                        })
                                                        .role(gpui::Role::Button)
                                                        .aria_label(format!(
                                                            "Show profile for {}",
                                                            tag::spoken(&shown_author, kind)
                                                        ))
                                                        .cursor_pointer()
                                                        .hover(|s| s.underline())
                                                        .on_hover({
                                                            let name = author_name.clone();
                                                            move |hovered, _, cx| {
                                                                profile_card::hover(
                                                                    author_id, &name, *hovered, cx,
                                                                )
                                                            }
                                                        })
                                                        .on_click(move |event, window, cx| {
                                                            profile_card::show(
                                                                format!("channel-author-{id}"),
                                                                person.clone(),
                                                                event,
                                                                window,
                                                                cx,
                                                            );
                                                        })
                                                })
                                                .child(kind.short_name(&shown_author)),
                                        )
                                        // Not on the baseline, as text is.
                                        .children(
                                            Tag::for_author(kind).map(|tag| {
                                                div().flex_none().self_center().child(tag)
                                            }),
                                        )
                                        .child(
                                            div()
                                                .flex_none()
                                                .whitespace_nowrap()
                                                .text_size(theme::TEXT_META)
                                                .text_color(theme::TEXT_3)
                                                .child(time.clone()),
                                        )
                                        .when(m.pinned, |d| {
                                            d.child(
                                                Icon::new("push_pin")
                                                    .size(theme::sp(14.))
                                                    .color(theme::TEXT_3),
                                            )
                                        }),
                                )
                            })
                            // A poll's card says its question.
                            .when(poll.is_none(), |d| d.child(text))
                            .children(m.command.as_ref().map(|c| command::used(&view, c)))
                            .children(poll)
                            .children(link_card)
                            .children(embeds)
                            .children(attachments)
                            .children(reactions),
                    ),
            )
            .children(tools);
        div()
            .w_full()
            .flex()
            .flex_col()
            .px(theme::sp(20.))
            .pt(theme::sp(if grouped { 0. } else { 12. }))
            .when(new_day, |d| {
                d.child(
                    div()
                        .flex()
                        .w_full()
                        .justify_center()
                        .pt(theme::sp(8.))
                        .child(div().flex_none().child(
                            crate::ui::overline(day.to_uppercase()).line_height(theme::sp(15.4)),
                        )),
                )
                .child(div().h(theme::sp(12.)))
            })
            .when(unread_line, |d| d.child(unread_line_divider()))
            .child(line)
            .into_any_element()
    }

    /// "This is the start of Lobby.", earlier messages loading, or a
    /// button to load them (`ChannelMessages`).
    fn start(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return div().into_any_element();
        };
        let name = match &view.text.thread {
            Some(thread) => thread.name.clone(),
            None => (view.text.channel.as_deref())
                .and_then(|id| model::find_channel(&view.channels, id))
                .map(|c| c.name.to_owned())
                .unwrap_or_default(),
        };
        let row = div()
            .w_full()
            .flex()
            .justify_center()
            .pt(theme::sp(20.))
            .px(theme::sp(20.))
            .min_h(theme::sp(38.))
            .text_size(theme::TEXT_META)
            .line_height(theme::sp(18.))
            .text_color(theme::TEXT_3);
        if self.messages.is_empty() {
            return div().into_any_element();
        }
        if !view.text.has_before {
            return row
                .child(format!("This is the start of {name}."))
                .into_any_element();
        }
        if view.text.loading {
            return row
                .id("vpaging")
                .role(gpui::Role::Status)
                .child(crate::ui::history::loading_row("Loading earlier messages…"))
                .into_any_element();
        }
        row.child(
            Button::new("vearlier", "Load earlier messages")
                .ghost()
                .small()
                .on_click(cx.listener(|this, _, _, cx| this.scrolled(true, false, cx))),
        )
        .into_any_element()
    }

    /// The body with mentions, emoji and links, as plain text only.
    /// The pictures of the custom emoji among `pieces`, by name: None while
    /// one is on its way. A name whose picture failed is left out, and
    /// shows as text.
    fn emoji_pictures(
        &mut self,
        pieces: &[Piece],
        view: &View,
        cx: &mut Context<Self>,
    ) -> HashMap<String, Option<Arc<RenderImage>>> {
        let mut out = HashMap::new();
        for p in pieces {
            if let Piece::Emoji { name, glyph: None } = p
                && !out.contains_key(name)
            {
                let image =
                    super::pictures::custom_emoji(&self.session, &view.community.emojis, name, cx);
                let failed = view
                    .community
                    .emojis
                    .iter()
                    .find(|e| &e.name == name)
                    .is_none_or(|e| {
                        let session = self.session.read(cx);
                        let key = super::pictures::emoji_key(&e.id);
                        let key = super::pictures::on_server(&session.viewed_address(), &key);
                        session.pictures.read(cx).failed(&key)
                    });
                if !failed {
                    out.insert(name.clone(), image);
                }
            }
        }
        out
    }

    /// The body: its paragraphs, quotes and code blocks, with formatting,
    /// mentions, emoji, links and spoilers (`lines::formatted`).
    fn rich(
        &self,
        m: &Message,
        parts: &[lines::Part],
        sealed: bool,
        view: &View,
        emoji_pictures: HashMap<String, Option<Arc<RenderImage>>>,
        this: WeakEntity<Self>,
    ) -> AnyElement {
        let big = !sealed
            && matches!(parts, [lines::Part::Inline { quote: false, runs }]
                if runs.iter().all(|(s, _)| !s.code && s.spoiler.is_none()))
            && lines::only_emoji(&lines::read_pieces(parts).cloned().collect::<Vec<_>>());
        let blocks = self.rich_blocks(m, 0, parts, sealed, view, &emoji_pictures, &this);
        let edited = (m.edited && !sealed).then(|| {
            div()
                .flex_none()
                .text_size(theme::sp(11.))
                .line_height(theme::sp(21.))
                .text_color(theme::TEXT_3)
                .child("(edited)")
        });
        let one_line = blocks.len() == 1
            && matches!(
                parts.first(),
                Some(lines::Part::Inline { quote: false, .. })
            );
        div()
            // `.rich--big`: 32px, 1.2 lines.
            .text_size(if big { theme::sp(32.) } else { theme::sp(14.) })
            .line_height(if big { theme::sp(38.4) } else { theme::sp(21.) })
            .text_color(if sealed { theme::TEXT_3 } else { theme::TEXT_2 })
            .when(sealed, |d| d.italic())
            .whitespace_normal()
            .map(|d| match edited {
                Some(edited) if one_line => d
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap(theme::sp(4.))
                    .children(blocks)
                    .child(edited),
                edited => d
                    .flex()
                    .flex_col()
                    .gap(theme::sp(4.))
                    .children(blocks)
                    .children(edited),
            })
            .into_any_element()
    }

    /// Paragraphs, quotes and code blocks of `m`, the first of them its
    /// `first`th text ([`text_key`]).
    #[allow(clippy::too_many_arguments)]
    fn rich_blocks(
        &self,
        m: &Message,
        first: usize,
        parts: &[lines::Part],
        sealed: bool,
        view: &View,
        emoji_pictures: &HashMap<String, Option<Arc<RenderImage>>>,
        this: &WeakEntity<Self>,
    ) -> Vec<AnyElement> {
        parts
            .iter()
            .enumerate()
            .map(|(i, part)| {
                // Each part is a text of its own in the selection, in order.
                let key = text_key(m.id, first + i);
                match part {
                    lines::Part::Inline { quote, runs } => {
                        let text =
                            self.inline_text(key, m, runs, sealed, view, emoji_pictures, this);
                        if *quote {
                            div()
                                .relative()
                                .pl(theme::sp(12.))
                                .child(
                                    div()
                                        .absolute()
                                        .left_0()
                                        .top_0()
                                        .bottom_0()
                                        .w(theme::sp(4.))
                                        .rounded(theme::sp(2.))
                                        .bg(theme::CONTROL_HOVER),
                                )
                                .child(text)
                                .into_any_element()
                        } else {
                            text
                        }
                    }
                    lines::Part::Code { lang, text } => code::CodeBlock {
                        key,
                        lang: lang.clone(),
                        text: text.clone(),
                        selection: self.selection.clone(),
                    }
                    .into_any_element(),
                }
            })
            .collect()
    }

    /// The profile card of someone mentioned, on the server on screen.
    pub(super) fn mentioned(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Person> {
        let view = self.session.read(cx).connected_view()?.clone();
        let account = model::account_name(&view, id)?.to_owned();
        let member = view.members.iter().find(|m| m.id == id);
        let avatar = self.avatar(member.and_then(|m| m.avatar.as_deref()), cx);
        Some(Person {
            avatar,
            ..super::status::person(&self.session, &view, id, &account, cx)
        })
    }

    /// One paragraph or quote as a selectable text: each styled stretch
    /// drawn in its own run, mentions tinted, custom emoji as pictures,
    /// links that open, and spoilers that hide until clicked.
    #[allow(clippy::too_many_arguments)]
    fn inline_text(
        &self,
        key: u64,
        m: &Message,
        runs: &[(markup::Style, Vec<Piece>)],
        sealed: bool,
        view: &View,
        emoji_pictures: &HashMap<String, Option<Arc<RenderImage>>>,
        this: &WeakEntity<Self>,
    ) -> AnyElement {
        use std::ops::Range;
        let base_colour = theme::colour(if sealed { theme::TEXT_3 } else { theme::TEXT_2 });
        // How a stretch of text is drawn.
        #[derive(Clone, Copy, Default)]
        struct Look {
            weight: Option<FontWeight>,
            italic: bool,
            underline: bool,
            strike: bool,
            mono: bool,
            colour: Option<gpui::Hsla>,
        }
        let run = |look: Look, len: usize| {
            let mut font = if look.mono {
                style::mono_font()
            } else {
                theme::ui_font(FontWeight::NORMAL)
            };
            if let Some(w) = look.weight {
                font.weight = w;
            }
            if look.italic || sealed {
                font.style = gpui::FontStyle::Italic;
            }
            let colour = look.colour.unwrap_or(base_colour);
            TextRun {
                len,
                font,
                color: colour,
                background_color: None,
                underline: look.underline.then_some(UnderlineStyle {
                    thickness: gpui::px(1.),
                    color: Some(colour),
                    wavy: false,
                }),
                strikethrough: look.strike.then_some(gpui::StrikethroughStyle {
                    thickness: gpui::px(1.),
                    color: Some(colour),
                }),
            }
        };
        let of = |s: &markup::Style| Look {
            weight: s.bold.then_some(FontWeight::BOLD),
            italic: s.italic,
            underline: s.underline,
            strike: s.strike,
            mono: s.code,
            colour: None,
        };
        let heavier = |look: Look, w: FontWeight| Look {
            weight: Some(look.weight.map_or(w, |b| if b.0 > w.0 { b } else { w })),
            ..look
        };
        let linked = |look: Look| Look {
            colour: Some(theme::colour(theme::ACCENT_TEXT)),
            underline: true,
            ..look
        };
        let mut pictures: Vec<crate::ui::InlinePicture> = Vec::new();
        let mut text = String::new();
        let mut looks: Vec<(Range<usize>, Look)> = Vec::new();
        // `.mention` has 3px of padding each side: a thin space inside the
        // tint stands in for it, and copies leave it out. Inline code too.
        const PAD: &str = "\u{2009}";
        let mut hidden: Vec<Range<usize>> = Vec::new();
        let mut tints: Vec<(Range<usize>, gpui::Hsla)> = Vec::new();
        // Links: where, their address, and whether their text hides it.
        let mut links: Vec<(Range<usize>, String, bool)> = Vec::new();
        // Spoilers still hidden, by where they are and their number.
        let mut spoilers: Vec<(Range<usize>, usize)> = Vec::new();
        let mention_tint: gpui::Hsla = style::mention_tint().into();
        // People mentioned whose card a click opens: where, their id and
        // their account name.
        let mut people: Vec<(Range<usize>, u64, String)> = Vec::new();
        let over = self.selection.over(key);
        for (s, pieces) in runs {
            let look = of(s);
            let from = text.len();
            if let Some(n) = s.spoiler
                && !self.revealed.contains(&(m.id, n))
            {
                // A solid block, never the words: each character of what is
                // hidden is drawn as an `x` the block's own colour, and
                // copies leave it out.
                for p in pieces {
                    let words = match p {
                        Piece::Text(t) | Piece::Link { text: t, .. } => t.as_str(),
                        _ => "xxxx",
                    };
                    text.extend(
                        words
                            .chars()
                            .map(|c| if c.is_whitespace() { c } else { 'x' }),
                    );
                }
                let range = from..text.len();
                looks.push((
                    range.clone(),
                    Look {
                        colour: Some(theme::colour(theme::TEXT_3)),
                        ..Look::default()
                    },
                ));
                tints.push((range.clone(), theme::colour(theme::TEXT_3)));
                hidden.push(range.clone());
                spoilers.push((range, n));
                continue;
            }
            if s.code {
                for p in pieces {
                    let (t, url) = match p {
                        Piece::Text(t) => (t, None),
                        Piece::Link { text, url } => (text, Some(url)),
                        _ => continue,
                    };
                    {
                        text.push_str(PAD);
                        hidden.push(from..text.len());
                        let start = text.len();
                        text.push_str(t);
                        let look = match url {
                            Some(_) => linked(look),
                            None => look,
                        };
                        looks.push((start..text.len(), look));
                        links.extend(url.map(|u| (start..text.len(), u.clone(), true)));
                        let pad = text.len();
                        text.push_str(PAD);
                        hidden.push(pad..text.len());
                    }
                }
                tints.push((from..text.len(), theme::colour(theme::RAISED)));
                continue;
            }
            for p in pieces {
                let mut start = text.len();
                if p.mentions() {
                    text.push_str(PAD);
                    hidden.push(start..text.len());
                }
                match p {
                    Piece::Text(t) => {
                        let mut at = 0;
                        for (r, url) in lines::links(t) {
                            if r.start > at {
                                looks.push((start + at..start + r.start, look));
                            }
                            looks.push((start + r.start..start + r.end, linked(look)));
                            let ask = invid_core::text::markup::hides_something(&url, m.kind);
                            links.push((start + r.start..start + r.end, url, ask));
                            at = r.end;
                        }
                        if at < t.len() {
                            looks.push((start + at..start + t.len(), look));
                        }
                        text.push_str(t);
                        continue;
                    }
                    Piece::Link { text: t, url } => {
                        text.push_str(t);
                        looks.push((start..text.len(), linked(look)));
                        links.push((start..text.len(), url.clone(), true));
                        continue;
                    }
                    Piece::User(_) | Piece::Role(_) | Piece::Everyone | Piece::Here => {
                        text.push_str(&model::mention_text(view, p).unwrap_or_default());
                    }
                    Piece::Emoji { name, glyph } => {
                        start = text.len();
                        // A custom emoji is its picture, kept room for in the
                        // line (`img.emoji`); copies give its `:name:`.
                        if glyph.is_none()
                            && let Some(image) = emoji_pictures.get(name)
                        {
                            text.push_str(crate::ui::PICTURE_ROOM);
                            pictures.push(crate::ui::InlinePicture {
                                range: start..text.len(),
                                image: image.clone(),
                                copy: format!(":{name}:"),
                            });
                            continue;
                        }
                        match glyph {
                            Some(g) => {
                                text.push_str(g);
                                looks.push((start..text.len(), look));
                            }
                            None => {
                                text.push(':');
                                text.push_str(name);
                                text.push(':');
                                looks.push((
                                    start..text.len(),
                                    Look {
                                        colour: Some(theme::colour(theme::TEXT_2)),
                                        ..heavier(look, FontWeight::SEMIBOLD)
                                    },
                                ));
                            }
                        }
                        continue;
                    }
                }
                let named = start + PAD.len()..text.len();
                let pad = text.len();
                text.push_str(PAD);
                hidden.push(pad..text.len());
                tints.push((start..text.len(), mention_tint));
                // Nobody by that id is known here: there is no card to open.
                let account = match p {
                    Piece::User(id) if *id != 0 => {
                        model::account_name(view, *id).map(|name| (*id, name.to_owned()))
                    }
                    _ => None,
                };
                let pointed = account.is_some() && over == Some(people.len());
                people.extend(account.map(|(id, name)| (named.clone(), id, name)));
                looks.push((
                    named,
                    Look {
                        colour: Some(theme::colour(theme::ACCENT_TEXT)),
                        underline: look.underline || pointed,
                        ..heavier(look, FontWeight::SEMIBOLD)
                    },
                ));
            }
            if s.spoiler.is_some() && from < text.len() {
                // Shown: a faint ground says it was a spoiler.
                tints.insert(
                    0,
                    (
                        from..text.len(),
                        style::with_alpha(theme::TEXT_3, 0.15).into(),
                    ),
                );
            }
        }
        // Right-to-left text wraps at hard breaks (`ui::selectable::Breaks`).
        let remap = self.selection.breaks_for(key, &text);
        if !remap.is_empty() {
            text = remap.text(&text);
            for (r, _) in &mut looks {
                *r = remap.range(r.clone());
            }
            for (r, _) in &mut tints {
                *r = remap.range(r.clone());
            }
            for (r, ..) in &mut links {
                *r = remap.range(r.clone());
            }
            for (r, _) in &mut spoilers {
                *r = remap.range(r.clone());
            }
            for (r, ..) in &mut people {
                *r = remap.range(r.clone());
            }
            for r in &mut hidden {
                *r = remap.range(r.clone());
            }
            for p in &mut pictures {
                p.range = remap.range(p.range.clone());
            }
            hidden.extend(remap.inserted());
        }
        // One run per stretch, in order; the gaps (padding, pictures,
        // breaks) in the plain look.
        looks.sort_by_key(|(r, _)| r.start);
        let mut text_runs = Vec::with_capacity(looks.len() * 2 + 1);
        let mut at = 0;
        for (r, look) in looks {
            if r.start < at || r.is_empty() {
                continue;
            }
            if r.start > at {
                text_runs.push(run(Look::default(), r.start - at));
            }
            text_runs.push(run(look, r.len()));
            at = r.end;
        }
        if at < text.len() {
            text_runs.push(run(Look::default(), text.len() - at));
        }
        let styled = StyledText::new(text.clone()).with_runs(text_runs);
        let layout = styled.layout().clone();
        // Hidden spoilers first: a click on one only shows it.
        let mut ranges: Vec<Range<usize>> = spoilers.iter().map(|(r, _)| r.clone()).collect();
        let shows: Vec<usize> = spoilers.iter().map(|(_, n)| *n).collect();
        ranges.extend(links.iter().map(|(r, ..)| r.clone()));
        let urls: Vec<(String, bool)> = links.into_iter().map(|(_, u, m)| (u, m)).collect();
        let id = m.id;
        let content = if ranges.is_empty() && people.is_empty() {
            styled.into_any_element()
        } else {
            let this = this.clone();
            // Also names the text to assistive technology.
            InteractiveText::new(("vtext", key), styled)
                .on_click(ranges, move |n, _, cx| match shows.get(n) {
                    Some(spoiler) => {
                        let _ = this.update(cx, |chat, cx| {
                            chat.revealed.insert((id, *spoiler));
                            cx.notify();
                        });
                    }
                    None => match urls.get(n - shows.len()) {
                        Some((url, true)) => {
                            let _ = this.update(cx, |chat, cx| chat.ask_link(url, cx));
                        }
                        Some((url, false)) => cx.open_url(url),
                        None => {}
                    },
                })
                .into_any_element()
        };
        let (ranges, people): (Vec<_>, Vec<_>) = (people.into_iter())
            .map(|(range, id, account)| (range, (id, account)))
            .unzip();
        let people = Rc::new(people);
        let names = crate::ui::Names {
            ranges,
            on_click: Rc::new({
                let (this, people) = (this.clone(), people.clone());
                move |n, click, window, cx| {
                    let card = this.update(cx, |chat, cx| chat.mentioned(people[n].0, cx));
                    if let Ok(Some(person)) = card {
                        let opener = format!("channel-mention-{key}-{n}");
                        profile_card::show(opener, person, click, window, cx);
                    }
                }
            }),
            on_hover: Rc::new(move |n, over, cx| {
                let (id, account) = &people[n];
                profile_card::hover(*id, account, over, cx);
            }),
        };
        crate::ui::selectable(key, layout, content, text, hidden, &self.selection)
            .tints(tints)
            .pictures(pictures)
            .names(names)
            .into_any_element()
    }

    fn avatar(&mut self, url: Option<&str>, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let pictures = self.session.read(cx).pictures.clone();
        pictures.update(cx, |p, cx| p.avatar(url, cx))
    }

    fn attachments(&mut self, m: &Message, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let images: Vec<Key> = m
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == MediaKind::Image)
            .map(|(i, _)| (m.id, i))
            .collect();
        let mut gallery = div()
            .flex()
            .flex_wrap()
            .gap(theme::sp(4.))
            .max_w(theme::sp(520.));
        let mut any_image = false;
        for (i, a) in m.attachments.iter().enumerate() {
            let key = (m.id, i);
            match a.kind {
                MediaKind::Image => {
                    any_image = true;
                    let picture = self.picture(key, &a.mime, cx);
                    let failed = matches!(self.pictures.get(&key), Some(Picture::Failed));
                    let many = images.len() > 1;
                    let (w, h) = match &picture {
                        Some(p) => {
                            let size = p.size(0);
                            let (mw, mh) = if many { (240., 180.) } else { (400., 300.) };
                            media::fit(size.width.0 as f32, size.height.0 as f32, mw, mh)
                        }
                        None => {
                            if many {
                                (240., 180.)
                            } else {
                                (320., 180.)
                            }
                        }
                    };
                    let all = images.clone();
                    let at = images.iter().position(|k| *k == key).unwrap_or(0);
                    let name = a.name.clone();
                    gallery = gallery.child(
                        div()
                            .id(("vimg", (m.id as usize).wrapping_mul(8) + i))
                            .keyboard()
                            .w(theme::sp(w))
                            .h(theme::sp(h))
                            .rounded(theme::RADIUS_PANEL)
                            .overflow_hidden()
                            .bg(theme::SURFACE)
                            .cursor_pointer()
                            .role(gpui::Role::Button)
                            .aria_label(SharedString::from(format!("Open {name}")))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.lightbox = Some((all.clone(), at));
                                cx.notify();
                            }))
                            .child(match picture {
                                Some(p) => img(p)
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Cover)
                                    .into_any_element(),
                                None => div()
                                    .size_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(if failed {
                                        "This picture can't be shown"
                                    } else {
                                        ""
                                    })
                                    .into_any_element(),
                            }),
                    );
                }
                MediaKind::Audio if a.voice.is_some() => {
                    let info = a.voice.clone().unwrap_or_default();
                    out.push(self.voice_note(key, &info, cx));
                }
                MediaKind::Audio => out.push(self.audio_player(m.id, i, &a.name, a.size, cx)),
                MediaKind::Video => {
                    if let Some(channel) = self.shown.clone() {
                        out.push(super::video::inline_video(
                            format!("vvideo-{}-{channel}-{}-{}", self.on_server, key.0, key.1),
                            &super::video::FileDetails {
                                name: a.name.clone(),
                                size: a.size as u64,
                            },
                            super::video::BytesSource::Attachment {
                                session: self.session.clone(),
                                server: self.on_server.clone(),
                                channel,
                                message: key.0,
                                index: key.1,
                            },
                            cx,
                        ))
                    }
                }
            }
        }
        // `.line__attachments`: under the text with a 6px gap, 8px apart;
        // the gallery (`.vgallery`) has its own 6px margin.
        let mut shown = Vec::new();
        if any_image {
            shown.push(gallery.mt(theme::sp(6.)).into_any_element());
        }
        if !out.is_empty() {
            shown.push(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::sp(8.))
                    .mt(theme::sp(6.))
                    .children(out)
                    .into_any_element(),
            );
        }
        shown
    }

    /// A voice message, drawn as direct messages draw one.
    fn voice_note(
        &mut self,
        key: Key,
        info: &invid_core::text::VoiceInfo,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use crate::ui::voice_note::{self as shared, BARS, Seek};
        let active = self.audio.as_ref().filter(|a| a.key == key);
        let playback = active.and_then(|a| a.playback.as_ref());
        let (at, total) = playback.map_or((0., 0.), |p| p.times());
        let note = shared::Note {
            element: key.0.wrapping_mul(16).wrapping_add(key.1 as u64) as usize,
            bars: shared::bar_heights(&info.waveform, key.0 ^ key.1 as u64, BARS),
            active: active.is_some(),
            playing: playback.is_some_and(|p| p.playing()),
            loading: active.is_some() && playback.is_none(),
            at,
            total,
            duration: Some(info.duration_ms as f64 / 1000.).filter(|d| *d > 0.),
        };
        let this = cx.entity().downgrade();
        shared::note(
            note,
            shared::Handlers {
                toggle: Some(Box::new(
                    cx.listener(move |c, _, _, cx| c.play_at(key, true, None, cx)),
                )),
                seek: Some(std::rc::Rc::new(move |how, at, _, cx| {
                    let _ = this.update(cx, |c, cx| match how {
                        Seek::Down => {
                            c.play_at(key, true, Some(at), cx);
                            if let Some(a) = c.audio.as_mut().filter(|a| a.key == key) {
                                a.seeking = true;
                            }
                        }
                        Seek::Move => {
                            if c.audio.as_ref().is_some_and(|a| a.key == key && a.seeking) {
                                c.play_at(key, true, Some(at), cx);
                            }
                        }
                        Seek::Up => {
                            if let Some(a) = c.audio.as_mut().filter(|a| a.key == key) {
                                a.seeking = false;
                            }
                        }
                    });
                })),
                speed: Some(Box::new(cx.listener(|c, _, _, cx| {
                    let next = shared::next_speed();
                    if let Some(p) = c.audio.as_ref().and_then(|a| a.playback.as_ref()) {
                        p.set_rate(next);
                    }
                    cx.notify();
                }))),
            },
        )
    }

    /// The inline sound player (`.vaudio`): play, time, seek, volume, menu.
    fn set_audio_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        let volume = volume.clamp(0., 1.);
        if volume > 0. {
            self.audio_unmuted = volume;
        }
        self.audio_volume = volume;
        if let Some(p) = self.audio.as_ref().and_then(|a| a.playback.as_ref()) {
            p.set_volume(volume);
        }
        cx.notify();
    }

    fn audio_player(
        &mut self,
        id: u64,
        index: usize,
        name: &str,
        size: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = (id, index);
        let state = self.audio.as_ref().filter(|a| a.key == key);
        let playing = state
            .and_then(|a| a.playback.as_ref())
            .is_some_and(|p| p.playing());
        let loading = state.is_some_and(|a| a.loading);
        let (at, length) = state
            .and_then(|a| a.playback.as_ref())
            .map_or((0., 0.), |p| p.times());
        let volume = self.audio_volume;
        let fraction = if length > 0. {
            (at / length) as f32
        } else {
            0.
        };
        let name_owned = name.to_owned();
        let save_name = name.to_owned();
        let n = key.0 as usize * 8 + index;
        // `<audio controls>` as Chromium drew it in 1.0.0: a pill with play,
        // the times, the track, sound and more; the file's name under it.
        div()
            .flex()
            .flex_col()
            .w(theme::sp(400.))
            .max_w_full()
            .p(theme::sp(8.))
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(4.))
                    .h(theme::sp(54.))
                    .px(theme::sp(12.))
                    .rounded(theme::sp(27.))
                    .bg(gpui::rgb(0x2e2e31))
                    .child(
                        IconButton::new(
                            ("vaudio-play", n),
                            if playing { "pause" } else { "play_arrow" },
                            if playing { "Pause" } else { "Play" },
                        )
                        .fill(true)
                        .disabled_if(loading)
                        .on_click(cx.listener(move |this, _, _, cx| this.play(key, cx))),
                    )
                    .child(
                        // In the narrowest chat the times go before a button.
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(theme::TEXT)
                            .child(format!("{} / {}", model::clock(at), model::clock(length))),
                    )
                    .child(
                        div().flex_1().min_w_0().px(theme::sp(8.)).child(
                            crate::ui::Slider::new(("vaudio-seek", n), fraction, 0., 1.)
                                .step(0.001)
                                .track(gpui::rgb(0x5f5f66))
                                .label("Seek")
                                .disabled(length <= 0.)
                                .on_change(style::owned(cx.listener(
                                    move |this, f: &f32, _, cx| {
                                        if let Some(a) =
                                            this.audio.as_ref().filter(|a| a.key == key)
                                            && let Some(p) = &a.playback
                                        {
                                            let (_, len) = p.times();
                                            p.seek(f64::from(*f) * len);
                                        }
                                        cx.notify();
                                    },
                                ))),
                        ),
                    )
                    // Chromium shows the volume slider only while the
                    // pointer is over the sound button.
                    .child(
                        div()
                            .id(("vaudio-sound", n))
                            .flex()
                            .flex_none()
                            .items_center()
                            .on_hover(cx.listener(move |this, on: &bool, _, cx| {
                                this.volume_open = on.then_some(key);
                                cx.notify();
                            }))
                            .child(
                                IconButton::new(
                                    ("vaudio-volume", n),
                                    if volume > 0. {
                                        "volume_up"
                                    } else {
                                        "volume_off"
                                    },
                                    if volume > 0. { "Mute" } else { "Unmute" },
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        let to = if this.audio_volume > 0. {
                                            0.
                                        } else {
                                            this.audio_unmuted.max(0.05)
                                        };
                                        this.set_audio_volume(to, cx);
                                    },
                                )),
                            )
                            .when(self.volume_open == Some(key), |d| {
                                d.child(
                                    div().flex_none().w(theme::sp(64.)).child(
                                        crate::ui::Slider::new(("vaudio-level", n), volume, 0., 1.)
                                            .step(0.01)
                                            .track(gpui::rgb(0x5f5f66))
                                            .label("Volume")
                                            .on_change(style::owned(cx.listener(
                                                move |this, v: &f32, _, cx| {
                                                    this.set_audio_volume(*v, cx)
                                                },
                                            ))),
                                    ),
                                )
                            }),
                    )
                    .child(
                        IconButton::new(("vaudio-more", n), "more_vert", "More").on_click(
                            cx.listener(move |_, e: &ClickEvent, window, cx| {
                                let save = cx.entity();
                                let name = save_name.clone();
                                use crate::ui::context_menu as menu;
                                let opener = SharedString::from(format!("vaudio-more-{n}"));
                                if !menu::toggle(opener.clone(), e, window, cx) {
                                    return;
                                }
                                menu::open(
                                    e.position(),
                                    vec![
                                        Item::action("Download", move |_, cx| {
                                            save.update(cx, |c, cx| c.save(key, &name, cx))
                                        })
                                        .icon("download"),
                                    ],
                                    window,
                                    cx,
                                );
                                menu::opened_by(opener, cx);
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(6.))
                    .h(theme::sp(30.))
                    .px(theme::sp(10.))
                    .text_size(theme::TEXT_META)
                    .child(
                        Icon::new("volume_up")
                            .size(theme::sp(14.))
                            .color(theme::TEXT_2),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(theme::TEXT_2)
                            .child(name_owned),
                    )
                    .child(
                        div()
                            .text_color(theme::TEXT_3)
                            .child(model::format_bytes(size as u64)),
                    ),
            )
            .into_any_element()
    }

    /// A video: its name, size and Save. Playing it in the app is not built
    /// yet; the card keeps its place.
    fn reactions(
        &mut self,
        m: &Message,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if m.reactions.is_empty() {
            return None;
        }
        let me = view.board.standing.me;
        let can = view.text.can_react;
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap(theme::sp(4.))
            .mt(theme::sp(4.))
            .id("vrole-6-1380")
            .role(gpui::Role::Group)
            .aria_label("Reactions");
        for (i, (emoji, count, mine)) in m.reactions.iter().enumerate() {
            let who: Vec<String> = m
                .reactors
                .get(i)
                .map(|ids| {
                    ids.iter()
                        .map(|id| {
                            if *id == me {
                                "You".to_string()
                            } else {
                                view.name_of(*id).unwrap_or("Someone").to_owned()
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let label = lines::emoji_label(emoji);
            let title = format!("{} reacted with {label}", lines::reactor_names(&who));
            let message = m.clone();
            let e = emoji.clone();
            let shown = emoji.clone();
            row = row.child(
                div()
                    .id(("vreact", (m.id as usize).wrapping_mul(64) + i))
                    .keyboard()
                    .flex()
                    .items_center()
                    .gap(theme::sp(4.))
                    .h(theme::sp(24.))
                    .px(theme::sp(6.))
                    .rounded(theme::RADIUS_CONTROL)
                    .border_1()
                    .border_color(if *mine {
                        theme::ACCENT_LINE
                    } else {
                        theme::BORDER
                    })
                    .bg(if *mine {
                        theme::ACCENT_TINT
                    } else {
                        theme::SURFACE
                    })
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_toggled(gpui::Toggled::from(*mine))
                    .aria_label(SharedString::from(format!(
                        "{label}, {count} {}",
                        if *count == 1 { "reaction" } else { "reactions" }
                    )))
                    .tooltip(crate::ui::tooltip(title))
                    .when(can, |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| this.react(&message, &e, cx)))
                    })
                    .child(reaction_glyph(&shown, &self.session, view, cx))
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if *mine {
                                theme::ACCENT_TEXT
                            } else {
                                theme::TEXT_2
                            })
                            .child(count.to_string()),
                    ),
            );
        }
        Some(row.into_any_element())
    }

    /// The tools on a hovered message (`MessageTools`).
    fn tools(&mut self, m: &Message, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let mut bar = crate::ui::context_menu::message_toolbar();
        bar = bar.child(crate::ui::cover::cover(theme::RADIUS_CONTROL));
        let row = m.id;
        bar = bar.on_hover(cx.listener(move |this, on: &bool, _, cx| {
            crate::ui::context_menu::MessageHover::changed(
                this,
                |this| &mut this.hovered,
                row,
                crate::ui::context_menu::Over::Toolbar,
                *on,
                cx,
            );
        }));
        let id = m.id as usize;
        if view.text.can_react {
            for (i, emoji) in lines::QUICK_REACTIONS.iter().enumerate() {
                let message = m.clone();
                let label = SharedString::from(format!("React with {}", lines::emoji_label(emoji)));
                bar = bar.child(
                    div()
                        .id(("vtool-emoji", id * 4 + i))
                        .keyboard()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(theme::sp(28.))
                        .rounded(theme::RADIUS_CONTROL)
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::OVERLAY))
                        .aria_label(label.clone())
                        .tooltip(crate::ui::tooltip(label))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.react(&message, emoji, cx)),
                        )
                        .child(*emoji),
                );
            }
        }
        let reply_id = m.id;
        bar = bar.child(
            IconButton::new(("vtool-reply", id), "reply", "Reply")
                .size(crate::ui::IconButtonSize::Small)
                .icon_size(theme::sp(18.))
                .on_click(cx.listener(move |this, _, w, cx| this.reply(reply_id, w, cx))),
        );
        if command::editable(m) {
            let message = m.clone();
            bar = bar.child(
                IconButton::new(("vtool-edit", id), "edit", "Edit")
                    .size(crate::ui::IconButtonSize::Small)
                    .icon_size(theme::sp(18.))
                    .on_click(cx.listener(move |this, _, w, cx| this.edit(&message, w, cx))),
            );
        }
        let message = m.clone();
        let menu_open = crate::ui::context_menu::opened(&format!("vtool-more-{id}"), cx);
        bar.child(
            IconButton::new(("vtool-more", id), "more_horiz", "More message actions")
                .size(crate::ui::IconButtonSize::Small)
                .icon_size(theme::sp(18.))
                .expanded(menu_open)
                .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                    use crate::ui::context_menu as menu;
                    let key = SharedString::from(format!("vtool-more-{id}"));
                    if menu::toggle(key.clone(), e, w, cx) {
                        this.more_menu(&message, e.position(), w, cx);
                        menu::opened_by(key, cx);
                    }
                })),
        )
        .into_any_element()
    }

    /// Shows a message's `n`th spoiler, as a click on it does.
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn reveal_for_test(&mut self, message: u64, n: usize, cx: &mut Context<Self>) {
        self.revealed.insert((message, n));
        cx.notify();
    }

    /// Opens what a preview state shows from the chat.
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn arrange_for_test(
        &mut self,
        state: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match state {
            "voice-plus-menu" => self.plus_menu(
                gpui::point(gpui::px(332.), gpui::px(836.)),
                false,
                window,
                cx,
            ),
            "voice-poll-create" => {
                self.open_poll(window, cx);
                if let Some((question, answers)) = self.poll_form_for_test() {
                    question.update(cx, |f, cx| f.set_value("Which map tonight?", cx));
                    for (field, text) in answers.iter().zip(["Harbour", "Foundry"]) {
                        field.update(cx, |f, cx| f.set_value(text, cx));
                    }
                }
            }
            "voice-poll-voters" => {
                let voters = [super::fixtures::ANA, super::fixtures::BEN];
                self.poll_voters_for_test("Voted for “Harbour”", &voters, window, cx);
            }
            "viewer-paging" => {
                self.lightbox = Some((vec![(53, 0), (53, 1)], 1));
            }
            _ => {}
        }
        cx.notify();
    }

    /// Puts the list's item `item` at its top, less `offset` (previews).
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn scroll_to_for_test(&mut self, item: usize, offset: f32, cx: &mut Context<Self>) {
        self.list.scroll_to(gpui::ListOffset {
            item_ix: item,
            offset_in_item: gpui::px(offset),
        });
        cx.notify();
    }

    /// Asks to open a masked link, as a click on one (previews).
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn ask_link_for_test(&mut self, url: &str, cx: &mut Context<Self>) {
        self.ask_link(url, cx);
    }

    /// Opens a picture of message `id` in the viewer (previews).
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn view_picture_for_test(&mut self, id: u64, index: usize) {
        self.lightbox = Some((vec![(id, index)], 0));
    }

    /// Plays the link in message `id`, as Play on its card (previews).
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn play_for_test(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(m) = self.messages.iter().find(|m| m.id == id) else {
            return;
        };
        let title = m.preview.as_ref().map(|p| p.title.clone());
        if let Some(media) = preview::playable(m) {
            self.personal
                .update(cx, |p, cx| p.play(media, title, id, cx));
        }
    }

    /// Puts `text` in the message box as if typed, opening any picker
    /// (previews).
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn type_for_test(&mut self, text: &str, cx: &mut Context<Self>) {
        self.composer.update(cx, |f, cx| f.set_value(text, cx));
        self.update_picker(cx);
        cx.notify();
    }

    /// Scrolls the Members panel by `delta` and the messages, which start
    /// at the newest, the other way (previews that measure scrolling).
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn scroll_for_test(&mut self, delta: gpui::Pixels, cx: &mut Context<Self>) {
        self.list.scroll_by(delta);
        self.members_list.scroll_by(-delta);
        cx.notify();
    }

    /// The emoji picker for the message box.
    pub(super) fn emoji_menu(
        &mut self,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity();
        let pick = move |emoji: String, cx: &mut App| {
            this.update(cx, |c, cx| {
                // A name needs a space after it to be read as an emoji.
                let space = if emoji.starts_with(':') { " " } else { "" };
                let value = format!("{}{emoji}{space}", c.composer.read(cx).value());
                c.composer.update(cx, |f, cx| f.set_value(&value, cx));
            });
        };
        let items = emoji_items(&self.session, std::rc::Rc::new(pick), cx);
        crate::ui::context_menu::open(at, items, window, cx);
    }

    /// The message box and what goes above it. `room` is the height it has
    /// with the messages, in 100% pixels, under an open share or Watch
    /// together: what doesn't fit scrolls, so the box is always in the
    /// window.
    fn composer_box(
        &mut self,
        view: &View,
        room: Option<f32>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focused = self.composer.read(cx).is_focused(window);
        // 1.0.0's label: "#general" for text, the plain name for voice.
        let (channel_name, can_send) = jump::place(view).unwrap_or_default();
        let placeholder = if can_send {
            format!("Message {channel_name}")
        } else {
            "You can't send messages in this channel".into()
        };
        self.composer.update(cx, |f, cx| {
            f.set_placeholder(placeholder, cx);
            f.set_disabled(!can_send, cx);
        });
        let mode = match self.write {
            Write::New => None,
            Write::Reply(id) => Some((
                "reply",
                format!(
                    "Replying to {}",
                    self.messages.iter().find(|m| m.id == id).map_or_else(
                        || "a message".to_owned(),
                        |m| tag::spoken(&m.kind.short_name(view.message_author(m)), m.kind),
                    )
                ),
            )),
            Write::Edit(_) => Some(("edit", "Editing message".to_string())),
        };
        let typing: Vec<String> = view
            .community
            .typing_in(self.shown.as_deref().unwrap_or(""))
            .into_iter()
            .filter(|id| *id != view.board.standing.me)
            .map(|id| view.name_of(id).unwrap_or("Someone").to_owned())
            .collect();
        let typing = lines::typing_text(&typing);
        let live = self.live_above_box(view, cx);
        let count = self.live_shown;
        if std::mem::replace(&mut self.live_count, count) != count {
            self.live_scroll.scroll_to_bottom();
        }
        // As Discord's: the width of the message box, a heading for emoji,
        // and each match after its picture.
        let session = self.session.clone();
        let heading = self.picker_heading.clone();
        let picker = self.picker.clone().map(|(found, chosen)| {
            // Just above the message box, over the typing line.
            let mut list = popover_surface()
                .child(crate::ui::cover::cover(theme::RADIUS_PANEL))
                .absolute()
                .bottom(gpui::relative(1.))
                .mb(theme::sp(8.))
                .left_0()
                .right_0()
                .p(theme::sp(4.))
                .id("vrole-4-1525")
                .role(gpui::Role::ListBox)
                .when_some(heading, |d, h| {
                    d.child(
                        div()
                            .px(theme::sp(8.))
                            .pt(theme::sp(6.))
                            .pb(theme::sp(4.))
                            .text_size(theme::TEXT_META)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT_3)
                            .child(h),
                    )
                });
            for (i, pick) in found.iter().enumerate() {
                let icon = match &pick.icon {
                    PickIcon::None => None,
                    PickIcon::Glyph(g) => Some(
                        div()
                            .text_size(theme::sp(18.))
                            .line_height(theme::sp(20.))
                            .child(*g)
                            .into_any_element(),
                    ),
                    PickIcon::Emoji(id) => Some(
                        super::pictures::server_picture(
                            &session,
                            invid_core::text::ServerPicture::Emoji(id.clone()),
                            &super::pictures::emoji_key(id),
                            cx,
                        )
                        .map_or_else(
                            || div().into_any_element(),
                            |p| {
                                img(p)
                                    .size(theme::sp(20.))
                                    .object_fit(gpui::ObjectFit::Contain)
                                    .into_any_element()
                            },
                        ),
                    ),
                };
                let active = i == chosen;
                list = list.child(
                    div()
                        .id(("vpick", i))
                        .role(gpui::Role::ListBoxOption)
                        .aria_label(crate::ui::tag::spoken(&pick.label, pick.kind))
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .h(theme::sp(32.))
                        .px(theme::sp(8.))
                        .rounded(theme::RADIUS_CONTROL)
                        .cursor_pointer()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(if active { theme::TEXT } else { theme::TEXT_2 })
                        .when(active, |d| d.bg(theme::CONTROL_HOVER))
                        .children(icon.map(|i| {
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .justify_center()
                                .size(theme::sp(20.))
                                .child(i)
                        }))
                        .child(div().min_w_0().truncate().child(pick.label.clone()))
                        .children(crate::ui::tag::Tag::for_author(pick.kind))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && let Some((_, chosen)) = &mut this.picker {
                                *chosen = i;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.pick(i, cx))),
                );
            }
            list
        });
        let slash = self.slash_list(window, cx);
        let form = self.form();
        let recording = self.taking.as_ref().map(|t| {
            crate::ui::voice_note::recording_bar(
                t.recorder.elapsed(),
                t.recorder.level(),
                t.ending,
                cx.reduce_motion(),
                cx.listener(|this, _, window, cx| this.cancel_recording(window, cx)),
                cx.listener(|this, _, window, cx| this.finish_recording(window, cx)),
            )
        });
        let link_card = self.composer_card(cx);
        let tray = (!self.files.is_empty()).then(|| {
            let mut tray = div()
                .flex()
                .flex_wrap()
                .gap(theme::sp(6.))
                .px(theme::sp(12.))
                .pt(theme::sp(8.));
            for (i, path) in self.files.iter().enumerate() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                tray = tray.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(6.))
                        .h(theme::sp(32.))
                        .pl(theme::sp(8.))
                        .pr(theme::sp(2.))
                        .rounded(theme::RADIUS_CONTROL)
                        .border_1()
                        .border_color(theme::BORDER)
                        .bg(theme::SURFACE)
                        .text_size(theme::TEXT_META)
                        .child(
                            Icon::new("attach_file")
                                .size(theme::sp(14.))
                                .color(theme::TEXT_3),
                        )
                        .child(div().max_w(theme::sp(180.)).truncate().child(name.clone()))
                        .child(
                            div()
                                .text_color(theme::TEXT_3)
                                .child(model::format_bytes(size)),
                        )
                        .child(
                            IconButton::new(("vtray-remove", i), "close", format!("Remove {name}"))
                                .icon_size(theme::sp(14.))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if i < this.files.len() {
                                        this.files.remove(i);
                                    }
                                    this.update_slash(cx);
                                    cx.notify();
                                })),
                        ),
                );
            }
            tray
        });
        let (text, above) = match room {
            Some(room) => {
                let waiting = link_card.is_some() || tray.is_some();
                let (text, above) = model::message_box_room(room, mode.is_some(), waiting);
                (text, Some(above))
            }
            None => (200., None),
        };
        self.composer
            .update(cx, |f, cx| f.set_max_height(theme::sp(text), cx));
        if let Some(form) = &form {
            // The box is out of sight under it, as when an edit ended: the
            // keyboard goes to the form.
            if self.composer.focus_handle(cx).is_focused(window) {
                let form = form.downgrade();
                window.defer(cx, move |window, cx| {
                    let _ = form.update(cx, |f, cx| f.focus_first(window, cx));
                });
            }
            // Its options have more room than text would: the chat gives way
            // while it is filled in, down to a few lines.
            let strip = if mode.is_some() { 30. } else { 0. };
            // The window less its title bar, the channel's header, the form's
            // own lines and a message or two.
            let window = window.viewport_size().height / theme::scaled(1., window) - 400.;
            let free = room.map_or(window, |r| window.min(r - 230.)) - strip;
            let options = free.clamp(60., 320.);
            form.update(cx, |f, _| f.set_room(theme::sp(options)));
        }
        // The message box itself keeps its height; the rest gives way.
        let live = match above {
            Some(_) => vec![
                div()
                    .id("vlive")
                    .flex()
                    .flex_col()
                    .flex_initial()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.live_scroll)
                    .children(live)
                    .into_any_element(),
            ],
            None => live,
        };
        let waiting = div()
            .id("vwaiting")
            .flex()
            .flex_col()
            .flex_none()
            .when_some(above, |d, above| {
                d.max_h(theme::sp(above)).overflow_y_scroll()
            })
            .children(link_card)
            .children(tray);
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_initial()
            .min_h_0()
            .px(theme::sp(16.))
            .pb(theme::sp(16.))
            .when_some(mode, |d, (_, words)| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(theme::sp(30.))
                        .px(theme::sp(12.))
                        .rounded_t(theme::RADIUS_PANEL)
                        .bg(theme::RAISED)
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_2)
                        .child(words)
                        .child(
                            IconButton::new("vwrite-cancel", "close", "Cancel")
                                .icon_size(theme::sp(16.))
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_write(cx))),
                        ),
                )
            })
            .child(
                div()
                    .h(theme::sp(24.))
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(theme::sp(6.))
                    .px(theme::sp(4.))
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_2)
                    .id("vtyping")
                    .role(gpui::Role::Status)
                    .when_some(typing, |d, t| d.child(t))
                    .when_some(view.text.notice.clone(), |d, n| {
                        d.child(div().text_color(theme::WARN).child(n))
                    }),
            )
            .children(live)
            .child({
                let this = cx.entity().downgrade();
                let message_box = div()
                    .debug_selector(|| "vbox".into())
                    .capture_key_down(cx.listener(Self::slash_tab))
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .rounded(theme::RADIUS_PANEL)
                    .bg(theme::SUNKEN)
                    .border_1()
                    .border_color(if focused {
                        theme::ACCENT
                    } else {
                        theme::CONTROL_BORDER
                    })
                    // `.chat__box:focus-within`: the soft ring outside.
                    .when(focused, |d| d.shadow(theme::focus_ring()))
                    .child({
                        let measured = self.box_bounds.clone();
                        gpui::canvas(
                            move |bounds, _, _| measured.set(Some(bounds)),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0()
                    })
                    .children(picker)
                    .child(waiting)
                    .children(recording)
                    .children(form.clone())
                    .child(
                        div()
                            .flex()
                            // The recording bar or a command stands in for
                            // the box.
                            .when(self.taking.is_some() || form.is_some(), |d| d.hidden())
                            .items_center()
                            .gap(theme::sp(4.))
                            .min_h(theme::sp(44.))
                            .pl(theme::sp(12.))
                            .pr(theme::sp(4.))
                            .py(theme::sp(4.))
                            .when(
                                can_send
                                    && (view.text.can_attach
                                        || view.text.can_poll
                                        || (view.voice.channel.is_some()
                                            && view.voice.watch.can_start)),
                                |d| {
                                    d.child(
                                        IconButton::new("vplus", "add_circle", "More options")
                                            .medium()
                                            .icon_size(theme::sp(20.))
                                            .on_click(cx.listener(
                                                |this, e: &ClickEvent, window, cx| {
                                                    use crate::ui::context_menu as menu;
                                                    if menu::toggle("vplus", e, window, cx) {
                                                        this.plus_menu(
                                                            e.position(),
                                                            matches!(e, ClickEvent::Keyboard(_)),
                                                            window,
                                                            cx,
                                                        );
                                                        menu::opened_by("vplus", cx);
                                                    }
                                                },
                                            )),
                                    )
                                },
                            )
                            .child(div().flex_1().min_w_0().child(self.composer.clone()))
                            .child(
                                IconButton::new("vemoji", "mood", "Emoji")
                                    .medium()
                                    .icon_size(theme::sp(20.))
                                    .on_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                                        use crate::ui::context_menu as menu;
                                        if menu::toggle("vemoji", e, window, cx) {
                                            this.emoji_menu(e.position(), window, cx);
                                            menu::opened_by("vemoji", cx);
                                        }
                                    })),
                            )
                            .child({
                                let send = IconButton::new("vsend", "send", "Send message")
                                    .medium()
                                    .icon_size(theme::sp(20.))
                                    .on_click(cx.listener(|this, _, w, cx| this.send(w, cx)));
                                // Previews: the pointer had just clicked it
                                // (21), lit as hovered, without the tooltip
                                // a resting pointer would bring.
                                if self.send_lit {
                                    send.background(theme::RAISED)
                                } else {
                                    send
                                }
                            }),
                    );
                let open = slash.is_some();
                let popover = Popover::new("vslash-list", open, message_box, move |_, cx| {
                    let _ = this.update(cx, |chat, cx| chat.close_slash(cx));
                })
                .block()
                .beside_players()
                .placement(Placement::AboveStart);
                match slash {
                    Some(list) => popover.content(list),
                    None => popover,
                }
            })
            .into_any_element()
    }
}

pub enum ChatEvent {
    /// Asks to delete a message in a channel (`ConfirmRun::DeleteMessage`).
    DeleteMessage { channel: String, id: u64 },
    /// `CreateThreadDialog`, from a message or not.
    CreateThread {
        channel: String,
        message: Option<u64>,
        name: String,
    },
    /// A person's menu from the Members panel.
    MemberMenu {
        id: u64,
        offline: bool,
        at: gpui::Point<gpui::Pixels>,
        /// The row's key when a click opened it, so the next click on the
        /// row closes it (`context_menu::opened_by`).
        opener: Option<SharedString>,
    },
}

impl gpui::EventEmitter<ChatEvent> for Chat {}

pub(super) trait IntoGo {
    fn into_go(self) -> impl Fn(usize, &mut Window, &mut App) + 'static;
}

impl<F: Fn(&usize, &mut Window, &mut App) + 'static> IntoGo for F {
    fn into_go(self) -> impl Fn(usize, &mut Window, &mut App) + 'static {
        move |n, w, cx| self(&n, w, cx)
    }
}

pub(super) trait IntoDismiss {
    fn into_dismiss(self) -> impl Fn(&mut Window, &mut App) + 'static;
}

impl<F: Fn(&(), &mut Window, &mut App) + 'static> IntoDismiss for F {
    fn into_dismiss(self) -> impl Fn(&mut Window, &mut App) + 'static {
        move |w, cx| self(&(), w, cx)
    }
}

trait DisabledIf {
    fn disabled_if(self, on: bool) -> Self;
}

impl DisabledIf for IconButton {
    fn disabled_if(self, on: bool) -> Self {
        if on {
            self.color(theme::DISABLED)
        } else {
            self
        }
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.personal.update(cx, |p, cx| p.prepare(window, cx));
        self.shift.apply(&self.list, window);
        // Link previews turned on or off: every message is measured again.
        let previews = crate::link_previews::enabled(cx);
        if previews != self.previews_on {
            self.previews_on = previews;
            let n = self.messages.len();
            self.list.remeasure_items(1..n + 1);
            self.composing = Default::default();
        }
        // Shares and Watch together are of the server with voice; on
        // another's page they carry on unseen, as in Messages.
        let voice_here = self.session.read(cx).voice_here();
        let room = (self.panes).update(cx, |p, cx| {
            if voice_here {
                p.arrange(window, cx)
            } else {
                p.set_aside(window, cx);
                None
            }
        });
        let hidden = room.is_some_and(|r| r.chat == model::ChatPart::Hidden);
        self.follow_hidden(hidden, cx);
        let session = self.session.read(cx);
        let Some(view) = session.connected_view().cloned() else {
            return div().into_any_element();
        };
        let Some(shown) = session.shown() else {
            return div().into_any_element();
        };
        let Some(channel) = model::find_channel(&view.channels, &shown) else {
            return div().into_any_element();
        };
        let unread_line_ix = match self.unread_line {
            UnreadLine::After(read) => {
                lines::unread_line_at(&self.messages, read, view.text.has_before)
            }
            _ => None,
        };
        if unread_line_ix != self.unread_line_ix {
            // The row that gains or loses the line is measured again.
            for at in [self.unread_line_ix, unread_line_ix].into_iter().flatten() {
                self.list.remeasure_items(at + 1..at + 2);
            }
            self.unread_line_ix = unread_line_ix;
        }
        // Opened at the unread line: once laid out, the list may show the
        // newest message after all (a short channel), which is then read.
        if self.settle > 0 {
            self.settle -= 1;
            if self.settle == 0 {
                self.mark_seen(cx);
            } else {
                window.request_animation_frame();
            }
        }
        let channel_owned = (channel.id.to_owned(), channel.voice);
        let channel_name =
            (view.text.thread.as_ref()).map_or_else(|| channel.name.to_owned(), |t| t.name.clone());
        let news = self.chat_news(&view);
        self.panes.update(cx, |p, _| p.set_chat_news(news));
        let column = self.panes.read(cx).column_measure();
        // A player fills the window, or the pane the column.
        let full_player = (self.personal).update(cx, |p, cx| p.full_view(window, cx));
        let covered =
            hidden || full_player.is_some() || (voice_here && self.panes.read(cx).covered(cx));
        let empty = self.messages.is_empty()
            && !view.text.loading
            && jump::in_place(&view.text, Some(&shown));
        let header = self.header(&view, &channel, window, cx);
        let thread_bar = self.thread_bar(&view, cx);
        let weak: WeakEntity<Self> = cx.entity().downgrade();
        let messages = list(self.list.clone(), move |ix, _, cx| {
            weak.update(cx, |chat, cx| chat.line(ix, cx))
                .unwrap_or_else(|_| div().into_any_element())
        })
        .size_full();
        let unseen = self.unseen;
        let jump = (!self.messages.is_empty() && crate::ui::jump_pill::wanted(&self.list, unseen))
            .then(|| {
                crate::ui::JumpPill::new("vjump", unseen).on_click(cx.listener(|this, _, _, cx| {
                    this.list.set_follow_mode(gpui::FollowMode::Tail);
                    this.list.scroll_to_end();
                    this.unseen = 0;
                    cx.notify();
                }))
            });
        let player_bar = (!covered).then(|| self.player_bar(cx)).flatten();
        // With the chat hidden, under what is in its place.
        let bar_alone =
            (hidden && !(voice_here && self.panes.read(cx).covered(cx)) && full_player.is_none())
                .then(|| self.player_bar(cx))
                .flatten();
        let composer =
            (!covered).then(|| self.composer_box(&view, room.map(|r| r.chat_height), window, cx));
        let panel = self
            .panel
            .map(|p| super::panels::render(self, p, &view, window, cx));
        let poll_dialog = self.poll_dialog(cx);
        let link_dialog = self.link_dialog(window, cx);
        let lightbox = self.lightbox.clone().and_then(|(keys, at)| {
            let images: Vec<Arc<RenderImage>> = keys
                .iter()
                .filter_map(|k| match self.pictures.get(k) {
                    Some(Picture::Ready(i)) => Some(i.clone()),
                    _ => None,
                })
                .collect();
            // Only pictures that have arrived can be shown and stepped to.
            let ready: Vec<(Key, Arc<RenderImage>)> = keys
                .iter()
                .filter_map(|k| match self.pictures.get(k) {
                    Some(Picture::Ready(i)) => Some((*k, i.clone())),
                    _ => None,
                })
                .collect();
            let _ = images;
            (!ready.is_empty()).then(|| {
                let wanted = keys.get(at).copied();
                let place = ready
                    .iter()
                    .position(|(k, _)| Some(*k) == wanted)
                    .unwrap_or(0);
                let (key, shown) = ready[place].clone();
                let name = self
                    .messages
                    .iter()
                    .find(|m| m.id == key.0)
                    .and_then(|m| match m.attachments.get(key.1) {
                        Some(a) => Some(a.name.clone()),
                        None => (m.pictures.iter().enumerate())
                            .find(|(n, _)| picture_index(*n) == key.1)
                            .map(|(_, p)| p.file_name()),
                    })
                    .unwrap_or_else(|| "picture".to_owned());
                let order: Vec<Key> = ready.iter().map(|(k, _)| *k).collect();
                let all = keys.clone();
                let menu_name = name.clone();
                let (copy_me, save_me, menu_me) = (
                    cx.entity().downgrade(),
                    cx.entity().downgrade(),
                    cx.entity().downgrade(),
                );
                Lightbox::new(
                    "vlightbox",
                    shown,
                    cx.listener(|this, _: &(), _, cx| {
                        this.lightbox = None;
                        cx.notify();
                    })
                    .into_dismiss(),
                )
                .label(name.clone())
                .on_copy(move |_, cx| {
                    let _ = copy_me.update(cx, |c, cx| c.copy_picture(key, cx));
                })
                .on_save(move |_, cx| {
                    let _ = save_me.update(cx, |c, cx| c.save(key, &name, cx));
                })
                .on_menu(move |at, window, cx| {
                    let (copy, save, name) = (menu_me.clone(), menu_me.clone(), menu_name.clone());
                    let items = vec![
                        Item::action("Copy picture", move |_, cx| {
                            let _ = copy.update(cx, |c, cx| c.copy_picture(key, cx));
                        })
                        .icon("content_copy"),
                        Item::action("Save picture", move |_, cx| {
                            let _ = save.update(cx, |c, cx| c.save(key, &name, cx));
                        })
                        .icon("download"),
                    ];
                    crate::ui::context_menu::open(at, items, window, cx);
                })
                .paging(
                    place,
                    order.len(),
                    cx.listener(move |this, next: &usize, _, cx| {
                        if let Some(k) = order.get(*next)
                            && let Some(i) = all.iter().position(|x| x == k)
                        {
                            this.lightbox = Some((all.clone(), i));
                            cx.notify();
                        }
                    })
                    .into_go(),
                )
                .into_any_element()
            })
        });
        let _ = channel_owned;
        let _ = Mark::None;
        let voice_off = view.community.service != invid_core::community::Service::Running;
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::CANVAS)
            .child(header)
            .children(thread_bar)
            .children(super::recording::banner(&view, &channel))
            // `.vvoice-off`: the server's voice service is stopped.
            .when(voice_off, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(theme::sp(8.))
                        .mt(theme::sp(12.))
                        .mx(theme::sp(20.))
                        .py(theme::sp(8.))
                        .px(theme::sp(12.))
                        .border_1()
                        .border_color(style::with_alpha(theme::WARN, 0.35))
                        .rounded(theme::RADIUS_PANEL)
                        .bg(theme::WARN_TINT)
                        .text_size(theme::TEXT_CONTROL)
                        .line_height(theme::sp(19.5))
                        .text_color(theme::TEXT_2)
                        .child(style::off_icon(
                            "mic",
                            18.,
                            theme::colour(theme::WARN),
                            theme::CANVAS,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .whitespace_normal()
                                .child(
                                    gpui::StyledText::new(
                                        "Voice is offline on this server. Text channels still work. You can join voice again once the server's voice service is back.",
                                    )
                                    .with_highlights([(
                                        0..32,
                                        gpui::HighlightStyle {
                                            color: Some(theme::colour(theme::TEXT)),
                                            font_weight: Some(FontWeight::SEMIBOLD),
                                            ..Default::default()
                                        },
                                    )]),
                                ),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(
                        gpui::canvas(
                            move |bounds, window, cx| column(bounds.size.height, window, cx),
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .when(voice_here, |d| d.child(self.panes.clone()))
                    .when(!covered, |d| d.child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .track_focus(&self.text_focus)
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    match this.selection.press_elsewhere() {
                                        None => window.focus(&this.text_focus, cx),
                                        Some(true) => cx.notify(),
                                        Some(false) => {}
                                    }
                                }),
                            )
                            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                                let k = &e.keystroke;
                                // Escape in the messages, nothing open: the
                                // unread line goes.
                                if k.key == "escape"
                                    && !k.modifiers.modified()
                                    && this.unread_line != UnreadLine::Off
                                    && !crate::ui::layers::any_open(window, cx)
                                {
                                    this.forget_unread_line(cx);
                                    cx.stop_propagation();
                                    return;
                                }
                                if k.key == "c"
                                    && (k.modifiers.control || k.modifiers.platform)
                                    && this.text_focus.is_focused(window)
                                    && this.selection.copy(cx)
                                {
                                    cx.stop_propagation();
                                }
                            }))
                            .child(messages)
                            .when(empty, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(crate::ui::EmptyState::new(
                                            "chat_bubble",
                                            "No messages yet",
                                            format!("Text in {} stays here for everyone on the server.", channel_name),
                                        )),
                                )
                            })
                            .child(Scrollbar::list("vmessages-scroll", &self.list))
                            .children(jump),
                    ))
                    .children(player_bar)
                    .children(composer),
                    )
                    // Outside of the column the pane is measured in.
                    .children(bar_alone.map(|bar| div().flex_none().pb(theme::sp(8.)).child(bar))),
                    )
                    .children(panel),
            )
            .children(full_player)
            .children(lightbox)
            .children(poll_dialog)
            .children(link_dialog)
            .children(self.kept_log_dialog(cx))
            .into_any_element()
    }
}

/// A run of a chat line's text, and how it is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Run {
    /// Secondary text.
    Plain,
    /// A person's name, or "You're in control.".
    Strong,
    /// A title, and the rest of a "You're in control" line.
    Title,
}

/// A line's text from its runs, with the highlights that draw them.
fn runs_text(
    runs: &[(Run, String)],
) -> (String, Vec<(std::ops::Range<usize>, gpui::HighlightStyle)>) {
    let mut text = String::new();
    let mut highlights = Vec::new();
    for (run, words) in runs {
        let at = text.len();
        text.push_str(words);
        let style = match run {
            Run::Plain => continue,
            Run::Strong => gpui::HighlightStyle {
                color: Some(theme::colour(theme::TEXT)),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            },
            Run::Title => gpui::HighlightStyle {
                color: Some(theme::colour(theme::TEXT_2)),
                ..Default::default()
            },
        };
        highlights.push((at..text.len(), style));
    }
    (text, highlights)
}

/// What the person in a "control" line other than yours is.
fn control_person(control: &invid_core::watch::Control) -> Option<u64> {
    use invid_core::watch::Control;
    match *control {
        Control::HandedTo { to } | Control::Moved { to } => Some(to),
        Control::TakenBy { who } => Some(who),
        _ => None,
    }
}

/// The runs of a line about who is in control: "You're in control." in
/// semibold, or the other person's name.
fn control_runs(control: &invid_core::watch::Control, view: &View) -> Vec<(Run, String)> {
    const YOURS: &str = "You're in control.";
    let text = control.text(|id| super::stage::name_of(view, id));
    if let Some(rest) = text.strip_prefix(YOURS) {
        return vec![(Run::Strong, YOURS.into()), (Run::Title, rest.into())];
    }
    let name = control_person(control).map(|id| super::stage::name_of(view, id));
    match name.as_deref().and_then(|n| text.find(n).map(|at| (n, at))) {
        Some((name, at)) => vec![
            (Run::Plain, text[..at].into()),
            (Run::Strong, name.into()),
            (Run::Plain, text[at + name.len()..].into()),
        ],
        None => vec![(Run::Plain, text)],
    }
}

impl Chat {
    /// Shares and Watch together, as the chat follows them: what appeared,
    /// ended and was told since the last look.
    fn follow_live(&mut self, view: &View) -> model::LiveCards {
        let watched = super::stage::watched(view);
        let now = live_now(view, &watched);
        self.live.follow(&now);
        self.live.cards(&now)
    }

    /// Opens what a card or the channel list's button stands for.
    pub fn open_live(&mut self, live: model::Live, cx: &mut Context<Self>) {
        // Only what is in the voice channel this person is in opens.
        if !self.session.read(cx).voice_here() {
            return;
        }
        self.panes.update(cx, |p, cx| p.open(live, cx));
    }

    /// Whether something arrived in the chat while it is hidden: a message
    /// from someone else, a card, or a line about what someone else did.
    fn chat_news(&mut self, view: &View) -> bool {
        use invid_core::watch::Control;
        use model::{LineKey, LiveLine, News};
        let cards = self.follow_live(view);
        let watched = super::stage::watched(view);
        let now = live_now(view, &watched);
        let me = view.board.standing.me;
        let mut there: Vec<News> = cards.cards.iter().map(|c| News::Card(c.live)).collect();
        for (key, line) in self.live.lines(&now) {
            if !matches!(line, LiveLine::Added { who, .. } if who == me) {
                there.push(News::Line(key));
            }
        }
        for m in &view.voice.watch.control {
            let own = matches!(
                m.control,
                Control::Started | Control::Took { .. } | Control::HandedTo { .. }
            );
            if !own && view.voice.channel.as_deref() == Some(m.channel.as_str()) {
                there.push(News::Line(LineKey::Control(m.serial)));
            }
        }
        let mut open: Vec<model::Live> = watched.iter().map(|u| model::Live::Share(*u)).collect();
        if super::together::watching(view) {
            open.push(model::Live::Together);
        }
        let loaded = !view.text.loading && view.text.channel == self.shown;
        let newest = loaded.then(|| {
            let theirs = self.messages.iter().rev().find(|m| !m.mine);
            (
                self.messages.last().map_or(0, |m| m.id),
                theirs.map_or(0, |m| m.id),
            )
        });
        let channel = self.shown.as_deref();
        (self.arrivals).look(self.chat_hidden, channel, newest, &there, &open)
    }

    /// Follows whether the chat is hidden. Back on screen, what arrived
    /// meanwhile gets the unread line, and is read.
    fn follow_hidden(&mut self, hidden: bool, cx: &mut Context<Self>) {
        let returned = self.chat_hidden && !hidden;
        self.chat_hidden = hidden;
        if returned {
            self.refocused(cx);
            self.mark_seen(cx);
        }
    }

    /// What goes above the message box: the newest plain lines, then the
    /// cards for what is live and not open here, the newest nearest the
    /// box. Nothing while nothing is live or told.
    fn live_above_box(&mut self, view: &View, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let cards = self.follow_live(view);
        let watched = super::stage::watched(view);
        let now = live_now(view, &watched);
        let watch = &view.voice.watch;
        // Every line there is, then the newest that are still fresh.
        let mut lines: HashMap<model::LineKey, AnyElement> = HashMap::new();
        for (key, line) in self.live.lines(&now) {
            lines.insert(key, self.live_line(key, &line, view, cx));
        }
        for message in watch
            .control
            .iter()
            .filter(|m| view.voice.channel.as_deref() == Some(m.channel.as_str()))
        {
            let key = model::LineKey::Control(message.serial);
            let yours = message.control.yours();
            let icon = match message.control {
                invid_core::watch::Control::Started => "smart_display",
                _ => "swap_horiz",
            };
            lines.insert(
                key,
                line_row(key, icon, control_runs(&message.control, view), yours, None),
            );
        }
        let keys: Vec<model::LineKey> = lines.keys().copied().collect();
        let fresh = model::fresh_lines(&keys, &mut self.lines_seen, Instant::now());
        self.live_shown = fresh.len() + cards.cards.len();
        let mut out: Vec<AnyElement> = Vec::new();
        if !fresh.is_empty() {
            out.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(4.))
                    .pb(theme::sp(8.))
                    .children(fresh.into_iter().filter_map(|k| lines.remove(&k)))
                    .into_any_element(),
            );
        }
        if cards.cards.is_empty() {
            return out;
        }
        let mut column = div()
            .flex()
            .flex_col()
            .gap(theme::sp(12.))
            .pb(theme::sp(12.));
        if cards.more > 0 {
            column = column.child(
                div()
                    .id("vlive-more")
                    .debug_selector(|| "vlive-more".into())
                    .role(gpui::Role::Status)
                    .px(theme::sp(4.))
                    .text_size(theme::TEXT_META)
                    .line_height(gpui::relative(1.5))
                    .text_color(theme::TEXT_3)
                    .child(if cards.more == 1 {
                        "1 more is live".to_string()
                    } else {
                        format!("{} more are live", cards.more)
                    }),
            );
        }
        for card in &cards.cards {
            column = column.child(self.live_card(card, view, cx));
        }
        out.push(column.into_any_element());
        out
    }

    /// A plain line about a share or Watch together.
    fn live_line(
        &self,
        key: model::LineKey,
        line: &model::LiveLine,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use model::LiveLine;
        let name = |id: u64| super::stage::name_of(view, id);
        let (icon, runs) = match line {
            LiveLine::WatchStarted { who, title } => (
                "smart_display",
                vec![
                    (Run::Strong, name(*who)),
                    (Run::Plain, " started Watch together: ".into()),
                    (Run::Title, title.clone()),
                ],
            ),
            LiveLine::Added { who, title } => (
                "playlist_play",
                vec![
                    (Run::Strong, name(*who)),
                    (Run::Plain, " added ".into()),
                    (Run::Title, title.clone()),
                ],
            ),
            LiveLine::ShareEnded { who } => (
                "cast",
                vec![
                    (Run::Strong, name(*who)),
                    (Run::Plain, " stopped sharing".into()),
                ],
            ),
            LiveLine::WatchEnded { title } => (
                "smart_display",
                match title {
                    Some(title) => vec![
                        (Run::Plain, "Watch together ended: ".into()),
                        (Run::Title, title.clone()),
                    ],
                    None => vec![(Run::Plain, "Watch together ended.".into())],
                },
            ),
        };
        // For someone watching, while something waits in the queue.
        let me = view.board.standing.me;
        let queued = matches!(line, LiveLine::Added { .. })
            && (view.voice.watch.session.as_ref())
                .is_some_and(|s| s.watching(me) && !s.queue.is_empty());
        let action = queued.then(|| {
            let id = format!("{key:?}-queue");
            div()
                .id(SharedString::from(id))
                .debug_selector(|| "vline-show-queue".into())
                .role(gpui::Role::Button)
                .aria_label("Show queue")
                .keyboard()
                .flex_none()
                .ml(theme::sp(4.))
                .rounded(theme::RADIUS_CONTROL)
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::ACCENT_TEXT)
                .hover(|s| s.text_color(theme::DANGER_TEXT))
                .child("Show queue")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.panes.update(cx, |p, cx| p.show_queue(window, cx));
                }))
                .into_any_element()
        });
        line_row(key, icon, runs, false, action)
    }

    /// A card for a share or Watch together: one button, its icon, three
    /// lines and Open.
    fn live_card(&self, card: &model::LiveCard, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let who = super::stage::name_of(view, card.who);
        let (id, icon, label, first, second, third) = match card.live {
            model::Live::Share(user) => {
                let watching = super::viewers::watching(view, user);
                (
                    format!("vlive-share-{user}"),
                    "cast",
                    format!("Open {who}'s screen"),
                    if card.lead == model::Lead::Sharing {
                        " is sharing"
                    } else {
                        " started sharing"
                    },
                    format!("{who}'s screen"),
                    match watching {
                        Some(names) => format!("Live · {}", super::viewers::label(names.len())),
                        None => "Live".to_string(),
                    },
                )
            }
            model::Live::Together => {
                let session = view.voice.watch.session.as_ref();
                let current = session.and_then(|s| s.current.as_ref());
                let provider = current
                    .and_then(|i| i.provider())
                    .map(invid_core::watch::Provider::label);
                let count = session.map_or(0, |s| s.viewers.len());
                let third = match (provider, count) {
                    (Some(p), 0) => p.to_string(),
                    (Some(p), n) => format!("{p} · {}", super::viewers::label(n)),
                    (None, 0) => "Watch together".to_string(),
                    (None, n) => super::viewers::label(n),
                };
                (
                    "vlive-watch".to_string(),
                    "smart_display",
                    "Open Watch together".to_string(),
                    if card.lead == model::Lead::Started {
                        " started Watch together"
                    } else {
                        " is in control of Watch together"
                    },
                    current.map_or("Nothing playing".into(), |i| i.title.clone()),
                    third,
                )
            }
        };
        let (lead, highlights) =
            runs_text(&[(Run::Strong, who.clone()), (Run::Plain, first.into())]);
        let full = card.full;
        let live = card.live;
        let group = SharedString::from(format!("{id}-group"));
        let debug = id.clone();
        let open_label = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(4.))
            .h(theme::CONTROL)
            .px(theme::sp(16.))
            .rounded(theme::RADIUS_CONTROL)
            .text_size(theme::TEXT_BODY)
            .font_weight(FontWeight::SEMIBOLD)
            .map(|d| {
                if full {
                    d.bg(theme::MUTED_FILL).text_color(theme::DISABLED)
                } else {
                    d.bg(theme::ACCENT)
                        .text_color(theme::WHITE)
                        .group_hover(group.clone(), |s| s.bg(theme::ACCENT_HOVER))
                }
            })
            .child(Icon::new("play_arrow").size(theme::sp(20.)).color(if full {
                theme::DISABLED
            } else {
                theme::WHITE
            }))
            .child("Open");
        div()
            .id(SharedString::from(id))
            .debug_selector(move || debug)
            .group(group)
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(label))
            .aria_description(SharedString::from(if full {
                format!("{lead}. {second}. {third}. {FULL}")
            } else {
                format!("{lead}. {second}. {third}")
            }))
            .flex()
            .items_center()
            .gap(theme::sp(12.))
            .p(theme::sp(12.))
            .rounded(theme::RADIUS_PANEL)
            .border_1()
            .border_color(theme::BORDER)
            .bg(theme::SURFACE)
            .map(|d| {
                if full {
                    d.cursor(gpui::CursorStyle::OperationNotAllowed)
                        .tooltip(crate::ui::tooltip(FULL))
                } else {
                    d.cursor_pointer()
                        .hover(|s| s.border_color(theme::CONTROL_BORDER))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_live(live, cx)))
                }
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(theme::CONTROL_LG)
                    .rounded(theme::RADIUS_CONTROL)
                    .bg(theme::ACCENT_TINT)
                    .child(
                        Icon::new(icon)
                            .size(theme::sp(24.))
                            .color(theme::ACCENT_TEXT),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_META)
                            .line_height(gpui::relative(1.5))
                            .text_color(theme::TEXT_3)
                            .child(StyledText::new(lead).with_highlights(highlights)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_BODY)
                            .line_height(gpui::relative(1.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT)
                            .child(second),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_META)
                            .line_height(gpui::relative(1.5))
                            .text_color(theme::TEXT_3)
                            .child(third),
                    ),
            )
            .child(open_label)
            .into_any_element()
    }
}

/// Why a share's card can't open it.
const FULL: &str = "Up to 8 screen shares can be shown at once.";

/// What is live in `view`'s voice channel, for [`model::LiveMemory`].
fn live_now<'a>(view: &'a View, watched: &'a [u64]) -> model::LiveNow<'a> {
    let share = &view.voice.share;
    let watch = &view.voice.watch;
    model::LiveNow {
        me: view.board.standing.me,
        connection: view.voice.connection,
        channel: view.voice.channel.as_deref(),
        sharers: &share.sharers,
        already: &share.already,
        watched,
        watch_channel: watch.channel.as_deref(),
        session: watch.session.as_ref(),
        notices: &watch.notices,
    }
}

/// One plain line above the message box: an icon and its text, with an
/// action after it. A "You're in control" line (`tinted`) has the accent's
/// tint behind it. Screen readers hear each as a status.
fn line_row(
    key: model::LineKey,
    icon: &'static str,
    runs: Vec<(Run, String)>,
    tinted: bool,
    action: Option<AnyElement>,
) -> AnyElement {
    let (text, highlights) = runs_text(&runs);
    let id = match key {
        model::LineKey::Notice(n) => format!("vline-notice-{n}"),
        model::LineKey::Ended(n) => format!("vline-ended-{n}"),
        model::LineKey::Control(n) => format!("vline-control-{n}"),
    };
    let debug = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || debug)
        .role(gpui::Role::Status)
        .aria_label(SharedString::from(text.clone()))
        .flex()
        .items_center()
        .gap(theme::sp(8.))
        .min_h(theme::sp(32.))
        .px(theme::sp(if tinted { 12. } else { 4. }))
        .rounded(theme::RADIUS_PANEL)
        .when(tinted, |d| d.bg(theme::ACCENT_TINT))
        .text_size(theme::TEXT_CONTROL)
        .line_height(gpui::relative(1.5))
        .text_color(theme::TEXT_3)
        .child(Icon::new(icon).size(theme::sp(16.)).color(if tinted {
            theme::ACCENT_TEXT
        } else {
            theme::TEXT_3
        }))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(StyledText::new(text).with_highlights(highlights)),
        )
        .children(action)
        .into_any_element()
}

/// The link in a `/watch` command, or `None` if `body` isn't one.
/// The unread line above the first unread message: a thin accent rule
/// with a small "New" label at its end, as Discord draws it.
fn unread_line_divider() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .w_full()
        .pb(theme::sp(8.))
        .child(div().flex_1().h(theme::sp(1.)).bg(theme::ACCENT))
        .child(
            div()
                .flex_none()
                .px(theme::sp(4.))
                .rounded(theme::sp(3.))
                .bg(theme::ACCENT)
                .text_size(theme::sp(10.))
                .line_height(theme::sp(14.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::WHITE)
                .child("New"),
        )
}

/// Whether `m` shows under the same name as the message before it: one
/// webhook posts under several.
fn same_author(before: &Message, m: &Message) -> bool {
    (before.author_id, before.kind, &before.shown_name) == (m.author_id, m.kind, &m.shown_name)
}

/// The most texts of one message. Its body has at most `MAX_BLOCKS` parts
/// (the formatter puts the rest in its last), and its embeds, of 6000
/// characters in all, fewer than 3100: a part takes a line break and more.
const MESSAGE_PARTS: usize = 4096;

/// The selection key of a message's `part`th paragraph, quote or code
/// block, those of its embeds after its body's: in reading order across
/// messages, as message IDs are.
fn text_key(message: u64, part: usize) -> u64 {
    debug_assert!(part < MESSAGE_PARTS);
    (message.wrapping_mul(MESSAGE_PARTS as u64)).wrapping_add(part.min(MESSAGE_PARTS - 1) as u64)
}

fn watch_command(body: &str) -> Option<&str> {
    let rest = body.strip_prefix("/watch")?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim())
}

/// What an emoji picker does with the emoji chosen.
pub(super) type PickEmoji = std::rc::Rc<dyn Fn(String, &mut App)>;

/// The emoji picker's contents: the server's own first, then the standard
/// ones. `pick` gets the emoji, or `:name:` for one of the server's.
pub(super) fn emoji_items(session: &Entity<VoiceSession>, pick: PickEmoji, cx: &App) -> Vec<Item> {
    let emojis: Vec<invid_core::community::Emoji> = session
        .read(cx)
        .connected_view()
        .map(|v| v.community.emojis.clone())
        .unwrap_or_default();
    let mut items: Vec<Item> = Vec::new();
    // `.vemoji`: "This server" with its pictures, then "Emoji".
    if !emojis.is_empty() {
        items.push(Item::custom(|_, _| {
            div()
                .px(theme::sp(6.))
                .py(theme::sp(4.))
                .child(crate::ui::overline("This server"))
                .into_any_element()
        }));
        let session = session.clone();
        for (row, chunk) in emojis.chunks(8).enumerate() {
            let (pick, session, chunk) = (pick.clone(), session.clone(), chunk.to_vec());
            items.push(Item::custom(move |_, cx| {
                let mut grid = div().flex().gap(theme::sp(2.));
                for (i, emoji) in chunk.iter().enumerate() {
                    let picture = super::pictures::server_picture(
                        &session,
                        invid_core::text::ServerPicture::Emoji(emoji.id.clone()),
                        &super::pictures::emoji_key(&emoji.id),
                        cx,
                    );
                    let name = format!(":{}:", emoji.name);
                    let (pick, text) = (pick.clone(), name.clone());
                    grid = grid.child(
                        div()
                            .id(("vemoji-server", row * 8 + i))
                            .role(gpui::Role::Button)
                            .aria_label(SharedString::from(name.clone()))
                            .tooltip(crate::ui::tooltip(name))
                            .flex()
                            .flex_1()
                            .items_center()
                            .justify_center()
                            .h(theme::sp(36.))
                            .rounded(theme::RADIUS_CONTROL)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme::RAISED))
                            .on_click(move |_, window, cx| {
                                crate::ui::context_menu::close(window, cx);
                                pick(text.clone(), cx);
                            })
                            .children(picture.map(|p| {
                                img(p)
                                    .size(theme::sp(26.))
                                    .object_fit(gpui::ObjectFit::Contain)
                            })),
                    );
                }
                // A short last row keeps the grid's columns.
                for _ in chunk.len()..8 {
                    grid = grid.child(div().flex_1());
                }
                grid.into_any_element()
            }));
        }
        items.push(Item::custom(|_, _| {
            div()
                .px(theme::sp(6.))
                .py(theme::sp(4.))
                .child(crate::ui::overline("Emoji"))
                .into_any_element()
        }));
    }
    let glyphs: Vec<SharedString> = lines::STANDARD_EMOJI
        .iter()
        .map(|(_, g)| SharedString::from(*g))
        .collect();
    for chunk in glyphs.chunks(8) {
        let pick = pick.clone();
        items.push(Item::reactions(chunk.to_vec(), move |g, _, cx| {
            pick(g.to_string(), cx)
        }));
    }
    items
}

/// A reaction's emoji (1.0.0's `EmojiGlyph`): a custom one's picture
/// (`.vreact .emoji`, 18px), a missing one's `:name:` in 12px, else the
/// glyph.
fn reaction_glyph(
    emoji: &str,
    session: &Entity<VoiceSession>,
    view: &View,
    cx: &mut App,
) -> AnyElement {
    let Some(name) = emoji.strip_prefix(':').and_then(|e| e.strip_suffix(':')) else {
        return div()
            .text_size(theme::sp(14.))
            .child(emoji.to_owned())
            .into_any_element();
    };
    let known = view.community.emojis.iter().any(|e| e.name == name);
    match known.then(|| super::pictures::custom_emoji(session, &view.community.emojis, name, cx)) {
        Some(Some(picture)) => img(picture)
            .size(theme::sp(18.))
            .object_fit(gpui::ObjectFit::Contain)
            .into_any_element(),
        // Still on its way: its room.
        Some(None) => div().size(theme::sp(18.)).into_any_element(),
        None => div()
            .text_size(theme::sp(12.))
            .child(emoji.to_owned())
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};

    #[test]
    fn watch_commands_take_a_link() {
        assert_eq!(
            watch_command("/watch https://youtu.be/x"),
            Some("https://youtu.be/x")
        );
        assert_eq!(watch_command("/watch   a  "), Some("a"));
        assert_eq!(watch_command("/watch"), Some(""));
        assert_eq!(watch_command("/watching"), None);
        assert_eq!(watch_command("hi /watch x"), None);
    }

    #[gpui::test]
    fn watch_is_refused_where_the_server_lacks_it(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("/watch https://youtu.be/M7lc1UVf-VE");
        cx.simulate_keystrokes("enter");
        // Nothing went out as chat, and the link stays to try again.
        assert!(sent(&chat, cx).is_empty());
        assert_eq!(text(&chat, cx), "/watch https://youtu.be/M7lc1UVf-VE");
    }

    #[gpui::test]
    fn watch_stop_from_the_person_in_control_ends_it_for_everyone(cx: &mut TestAppContext) {
        use invid_core::watch::Op;
        let (chat, cx) = open_in("voice-watch-queue", cx);
        has_watch(&chat, cx);
        cx.simulate_input("/watch STOP");
        cx.simulate_keystrokes("enter");
        let asked = chat.read_with(cx, |c, cx| c.session.read(cx).together.borrow().clone());
        assert_eq!(
            asked,
            [
                Op::Remove("w4".into()),
                Op::Remove("w3".into()),
                Op::Remove("w2".into()),
                Op::Skip,
                Op::Leave
            ]
        );
        assert!(sent(&chat, cx).is_empty());
        assert_eq!(text(&chat, cx), "");
    }

    #[gpui::test]
    fn watch_stop_asks_a_server_that_can_to_end_it(cx: &mut TestAppContext) {
        use invid_core::watch::Op;
        let (chat, cx) = open_in("voice-watch-queue", cx);
        has_watch(&chat, cx);
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, _| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                view.community.server.features.push("watch.stop".into());
            })
        });
        cx.simulate_input("/watch stop");
        cx.simulate_keystrokes("enter");
        let asked = chat.read_with(cx, |c, cx| c.session.read(cx).together.borrow().clone());
        assert_eq!(asked, [Op::Stop]);
        assert_eq!(text(&chat, cx), "");
    }

    #[gpui::test]
    fn watch_stop_is_refused_to_someone_not_in_control(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-watch-viewer", cx);
        has_watch(&chat, cx);
        cx.simulate_input("/watch stop");
        cx.simulate_keystrokes("enter");
        let asked = chat.read_with(cx, |c, cx| c.session.read(cx).together.borrow().clone());
        assert!(asked.is_empty());
        assert_eq!(text(&chat, cx), "/watch stop");
    }

    /// Changes the fixture's view, as the core would, and redraws.
    fn change(chat: &Entity<Chat>, cx: &mut VisualTestContext, f: impl FnOnce(&mut View)) {
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                f(s.live_mut().unwrap().view.as_mut().unwrap());
                cx.notify();
            })
        });
        frame(cx);
    }

    fn shown_asked(
        chat: &Entity<Chat>,
        cx: &mut VisualTestContext,
    ) -> Vec<(Option<u64>, bool, bool)> {
        chat.read_with(cx, |c, cx| c.session.read(cx).shown_asked.borrow().clone())
    }

    #[gpui::test]
    fn a_share_card_opens_the_share_and_comes_back_after_leaving_it(cx: &mut TestAppContext) {
        use super::super::fixtures::BEN;
        let (chat, cx) = open_in("share-card", cx);
        frame(cx);
        let card = cx.debug_bounds("vlive-share-2").expect("ben's card");
        cx.simulate_click(card.center(), gpui::Modifiers::none());
        // Nothing was watched: ben's share is the first.
        assert_eq!(shown_asked(&chat, cx), [(Some(BEN), false, true)]);
        // Open: the card goes. Left: it comes back.
        change(&chat, cx, |v| v.voice.share.watching = Some(BEN));
        assert!(cx.debug_bounds("vlive-share-2").is_none());
        change(&chat, cx, |v| v.voice.share.watching = None);
        assert!(cx.debug_bounds("vlive-share-2").is_some());
    }

    #[gpui::test]
    fn cards_show_while_another_text_channel_is_read(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("share-and-watch-cards", cx);
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| s.select("gaming".into(), cx))
        });
        frame(cx);
        assert_eq!(
            chat.read_with(cx, |c, cx| c.session.read(cx).shown()),
            Some("gaming".into())
        );
        assert!(cx.debug_bounds("vlive-share-3").is_some());
        assert!(cx.debug_bounds("vlive-watch").is_some());
    }

    #[gpui::test]
    fn a_second_share_opens_beside_the_first_and_none_past_eight(cx: &mut TestAppContext) {
        use super::super::fixtures::BEN;
        use super::super::scenes::CARA;
        let (chat, cx) = open_in("share-card-two", cx);
        change(&chat, cx, |v| v.voice.share.watching = Some(BEN));
        let card = cx.debug_bounds("vlive-share-3").expect("cara's card");
        cx.simulate_click(card.center(), gpui::Modifiers::none());
        assert_eq!(shown_asked(&chat, cx), [(Some(CARA), true, true)]);
        // Eight shown: Open is off.
        change(&chat, cx, |v| {
            v.voice.share.sharers.extend(10..17);
            v.voice.share.tiles = (10..17).collect();
        });
        let card = cx.debug_bounds("vlive-share-3").expect("cara's card");
        cx.simulate_click(card.center(), gpui::Modifiers::none());
        assert_eq!(shown_asked(&chat, cx).len(), 1);
    }

    #[gpui::test]
    fn the_watch_together_card_joins_it(cx: &mut TestAppContext) {
        use invid_core::watch::Op;
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (chat, cx) = open_in("voice-watch-join", cx);
        frame(cx);
        let card = cx.debug_bounds("vlive-watch").expect("the card");
        cx.simulate_click(card.center(), gpui::Modifiers::none());
        let asked = chat.read_with(cx, |c, cx| c.session.read(cx).together.borrow().clone());
        assert_eq!(asked, [Op::Join]);
    }

    #[gpui::test]
    fn show_queue_after_an_added_line_opens_the_queue(cx: &mut TestAppContext) {
        use super::super::fixtures::ANA;
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (chat, cx) = open_in("voice-watch-queue", cx);
        change(&chat, cx, |v| {
            v.voice.watch.notices = vec![invid_core::watch::Notice {
                serial: 1,
                channel: "lobby".into(),
                started: false,
                user: ANA,
                title: "Flickermood by Forss".into(),
                item: "w3".into(),
            }]
        });
        let together = chat.read_with(cx, |c, cx| c.panes.read(cx).together.clone());
        together.update(cx, |t, cx| t.choose_queue_for_preview(false, cx));
        frame(cx);
        assert!(cx.debug_bounds("watch-queue").is_none());
        let show = cx.debug_bounds("vline-show-queue").expect("Show queue");
        cx.simulate_click(show.center(), gpui::Modifiers::none());
        frame(cx);
        assert!(cx.debug_bounds("watch-queue").is_some());
        // Already open: it stays open.
        let show = cx.debug_bounds("vline-show-queue").expect("Show queue");
        cx.simulate_click(show.center(), gpui::Modifiers::none());
        frame(cx);
        assert!(cx.debug_bounds("watch-queue").is_some());
        // Not watching: the line stays, without it.
        change(&chat, cx, |v| {
            let session = v.voice.watch.session.as_mut().unwrap();
            session.viewers.retain(|u| *u != ANA);
        });
        assert!(cx.debug_bounds("vline-notice-1").is_some());
        assert!(cx.debug_bounds("vline-show-queue").is_none());
    }

    #[gpui::test]
    fn more_than_two_live_collapse_into_a_line(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("share-and-watch-cards", cx);
        change(&chat, cx, |v| v.voice.share.sharers.push(2));
        // Cara's share, the oldest, has no card now.
        assert!(cx.debug_bounds("vlive-share-3").is_none());
        assert!(cx.debug_bounds("vlive-watch").is_some());
        assert!(cx.debug_bounds("vlive-share-2").is_some());
        assert!(cx.debug_bounds("vlive-more").is_some());
    }

    #[gpui::test]
    fn an_ended_share_and_a_control_change_are_lines(cx: &mut TestAppContext) {
        use invid_core::watch::{Control, ControlMessage};
        let (chat, cx) = open_in("share-card", cx);
        frame(cx);
        change(&chat, cx, |v| {
            v.voice.share.sharers.clear();
            v.voice.watch.control.push(ControlMessage {
                serial: 1,
                channel: "lobby".into(),
                control: Control::Moved { to: 3 },
            });
        });
        assert!(cx.debug_bounds("vlive-share-2").is_none());
        assert!(cx.debug_bounds("vline-ended-1").is_some());
        assert!(cx.debug_bounds("vline-control-1").is_some());
    }

    /// The fixture's server offers Watch together.
    fn has_watch(chat: &Entity<Chat>, cx: &mut VisualTestContext) {
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, _| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                view.community.server.features.push("watch".into());
                assert!(view.voice.channel.is_some());
            })
        });
    }

    /// It takes Twitch links too.
    fn has_twitch(chat: &Entity<Chat>, cx: &mut VisualTestContext) {
        change(chat, cx, |v| {
            let features = &mut v.community.server.features;
            features.push(invid_core::watch::TWITCH.into());
        });
    }

    /// The chat under a title bar, at an interface scale, as the window's
    /// root shows it.
    struct Scaled(Entity<Chat>, f32);

    impl Render for Scaled {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            window.set_rem_size(gpui::px(theme::REM * self.1));
            crate::ui::cover::new_frame(window, cx);
            let toasts = crate::ui::toast::render_host(window, cx);
            div()
                .relative()
                .size_full()
                .pl(theme::RAIL_WIDTH + theme::SIDEBAR_WIDTH)
                .pt(theme::NAV_HEIGHT)
                .child(div().size_full().min_w_0().child(self.0.clone()))
                .child(toasts)
        }
    }

    /// A scene as on Windows, in a window of a size and at a scale.
    fn open_sized<'a>(
        state: &str,
        (width, height): (f32, f32),
        scale: f32,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        use super::super::together::{NoPlayer, tests::EMBEDDED};
        EMBEDDED.set(true);
        cx.update(crate::ui::init);
        cx.update(|cx| cx.set_global(NoPlayer));
        let mut chat = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session(state, cx);
            let made = cx.new(|cx| Chat::new(session, window, cx));
            chat = Some(made.clone());
            Scaled(made, scale)
        });
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
        frame(cx);
        (chat.unwrap(), cx)
    }

    #[track_caller]
    fn press(at: &'static str, cx: &mut VisualTestContext) {
        let bounds = (cx.debug_bounds(at)).unwrap_or_else(|| panic!("{at} on screen"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        frame(cx);
    }

    /// The height laid out for the player's web view, if any.
    fn player(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Option<f32> {
        let together = chat.read_with(cx, |c, cx| c.panes.read(cx).together.clone());
        super::super::together::tests::area(&together, cx).map(|a| a.size.height.as_f32())
    }

    fn hidden(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> bool {
        chat.read_with(cx, |c, _| c.chat_hidden)
    }

    #[gpui::test]
    fn the_header_fits_the_smallest_window_at_every_scale(cx: &mut TestAppContext) {
        for state in ["voice-server", "voice-two-servers"] {
            for percent in (80..=150).step_by(5) {
                let scale = percent as f32 / 100.;
                let (chat, cx) = open_sized(state, (940., 600.), scale, cx);
                let at = format!("{state} at {percent}%");
                let name = cx.debug_bounds("vch-name").unwrap();
                let more = cx.debug_bounds("vch-more").unwrap();
                assert!(name.size.width.as_f32() >= 32. * scale, "{at}: {name:?}");
                assert!(name.right() <= more.left(), "{at}: {name:?} {more:?}");
                // The ⋯ button is the last thing, against the padding.
                let end = more.right().as_f32();
                assert!((end - (940. - 16. * scale)).abs() <= 1.5, "{at}: {more:?}");
                let boxed = cx.debug_bounds("vch-search-box");
                assert!(percent != 100 || boxed.is_some(), "{at}");
                assert!(percent != 150 || boxed.is_none(), "{at}");
                // With the keyboard, the box still leaves the name its room.
                chat.update_in(cx, |c, window, cx| {
                    c.focus_search(window, cx);
                    cx.notify();
                });
                frame(cx);
                let open = cx.debug_bounds("vch-search-box").unwrap();
                let name = cx.debug_bounds("vch-name").unwrap();
                assert!(name.size.width.as_f32() >= 32. * scale, "{at}: {name:?}");
                assert!(name.right() <= open.left(), "{at}: {open:?}");
                assert!(open.right().as_f32() <= 940., "{at}: {open:?}");
            }
        }
    }

    #[gpui::test]
    fn the_header_menu_opens_and_closes_members_and_offers_to_join(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-two-servers", (1440., 900.), 1., cx);
        change(&chat, cx, |v| {
            v.community.server.features.push("members.list".into());
        });
        chat.update(cx, |c, _| c.panel = None);
        // Members is a row of the menu; chosen again, it closes.
        for open in [true, false] {
            press("vch-more", cx);
            assert!(chat.read_with(cx, |c, _| c.menu));
            press("vch-menu-users", cx);
            chat.read_with(cx, |c, _| {
                assert_eq!(c.panel == Some(Panel::Users), open);
                assert!(!c.menu);
            });
        }
        // Not in this channel's voice: the menu joins it.
        press("vch-more", cx);
        assert!(cx.debug_bounds("vch-menu-join").is_some());
        // The button closes the menu it opened.
        press("vch-more", cx);
        assert!(!chat.read_with(cx, |c, _| c.menu));
        // In voice here there is nothing to join.
        let (_, cx) = open_sized("voice-server", (1440., 900.), 1., cx);
        press("vch-more", cx);
        assert!(cx.debug_bounds("vch-menu-info").is_some());
        assert!(cx.debug_bounds("vch-menu-join").is_none());
    }

    #[gpui::test]
    fn a_toast_is_over_the_message_box_and_at_the_top_with_a_dialog(cx: &mut TestAppContext) {
        use crate::ui::{layers::Layer, toast};
        for (size, scale) in [((1440., 900.), 1.), ((940., 600.), 1.), ((940., 600.), 1.5)] {
            let (_, cx) = open_sized("voice-server", size, scale, cx);
            cx.update(|_, cx| toast::show(toast::Toast::info("You were moved", "To Lobby."), cx));
            frame(cx);
            let shown = cx.debug_bounds("toast").unwrap();
            // In a pane this narrow the message box is two lines tall.
            if scale == 1. {
                let message_box = cx.debug_bounds("vbox").unwrap();
                assert!(
                    shown.bottom() <= message_box.top(),
                    "{shown:?} {message_box:?}"
                );
            }
            let header = cx.debug_bounds("vch-more").unwrap();
            assert!(shown.top() > header.bottom(), "{shown:?}");
            assert!(shown.right().as_f32() <= size.0, "{shown:?}");
            // A dialog's buttons are at the bottom.
            let dialog =
                cx.update(|window, cx| Layer::open(theme::Z::Dialog, None, window, cx, |_, _| {}));
            cx.update(|window, _| window.refresh());
            frame(cx);
            let shown = cx.debug_bounds("toast").unwrap();
            assert!(shown.bottom().as_f32() < size.1 / 2., "{shown:?}");
            cx.update(|window, cx| dialog.close(window, cx));
        }
    }

    #[gpui::test]
    fn a_folded_search_box_opens_from_its_button(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (940., 600.), 1.5, cx);
        assert!(cx.debug_bounds("vch-search-box").is_none());
        press("vch-search", cx);
        let open = cx.debug_bounds("vch-search-box").unwrap();
        assert!(open.right().as_f32() <= 940. && open.size.width.as_f32() > 100.);
        assert!(cx.debug_bounds("vch-name").unwrap().size.width.as_f32() > 30.);
        cx.simulate_input("raid");
        chat.read_with(cx, |c, cx| assert_eq!(c.search.read(cx).value(), "raid"));
        // The keyboard elsewhere, the tools are back.
        chat.update_in(cx, |c, window, cx| c.focus_composer(window, cx));
        frame(cx);
        assert!(cx.debug_bounds("vch-search-box").is_none());
        assert!(cx.debug_bounds("vch-more").is_some());
    }

    #[gpui::test]
    fn the_search_box_offers_filters_and_enter_still_searches(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1440., 900.), 1., cx);
        assert!(cx.debug_bounds("vsearch-menu").is_none());
        let text = |c: &Chat, cx: &gpui::App| c.search.read(cx).value().to_owned();
        press("vch-search-box", cx);
        frame(cx);
        assert!(cx.debug_bounds("vsearch-menu").is_some());
        // The first filter, by the arrow keys; the box keeps the keyboard.
        cx.simulate_keystrokes("down enter");
        frame(cx);
        chat.read_with(cx, |c, cx| assert_eq!(text(c, cx), "from:"));
        cx.simulate_keystrokes("down enter");
        frame(cx);
        chat.read_with(cx, |c, cx| {
            let typed = text(c, cx);
            assert!(typed.len() > 6 && typed.ends_with(' '), "{typed}");
            assert_ne!(c.panel, Some(Panel::Search));
        });
        // Escape closes the menu, a press in the box brings it back.
        cx.simulate_keystrokes("escape");
        frame(cx);
        assert!(cx.debug_bounds("vsearch-menu").is_none());
        press("vch-search-box", cx);
        frame(cx);
        let menu = cx.debug_bounds("vsearch-menu").unwrap();
        assert!(menu.right().as_f32() <= 1440. && menu.bottom().as_f32() <= 900.);
        // A row clicked: the menu is still there for the next one.
        cx.simulate_click(
            menu.origin + gpui::point(gpui::px(60.), gpui::px(90.)),
            Default::default(),
        );
        frame(cx);
        chat.read_with(cx, |c, cx| assert!(text(c, cx).ends_with(':')));
        assert!(cx.debug_bounds("vsearch-menu").is_some());
        // Enter with no row chosen searches.
        cx.simulate_input("ana");
        cx.simulate_keystrokes("enter");
        frame(cx);
        chat.read_with(cx, |c, _| assert_eq!(c.panel, Some(Panel::Search)));
        assert!(cx.debug_bounds("vsearch-menu").is_none());
    }

    #[gpui::test]
    fn the_message_box_and_the_controls_stay_in_the_window_at_every_scale(cx: &mut TestAppContext) {
        for (width, height) in [(940., 600.), (1280., 800.)] {
            for percent in (80..=150).step_by(5) {
                let scale = percent as f32 / 100.;
                let (chat, cx) = open_sized("both-watch-large", (width, height), scale, cx);
                let at = format!("{width} x {height} at {percent}%");
                let inside = |what: &'static str, cx: &mut VisualTestContext| {
                    let b = (cx.debug_bounds(what)).unwrap_or_else(|| panic!("{what}, {at}"));
                    assert!(b.bottom().as_f32() <= height + 0.5, "{what} {b:?}, {at}");
                    assert!(b.right().as_f32() <= width + 0.5, "{what} {b:?}, {at}");
                };
                inside("watch-full", cx);
                inside("watch-leave", cx);
                let small = height / scale < 700.;
                assert_eq!(cx.debug_bounds("pane-chat").is_some(), small, "{at}");
                if hidden(&chat, cx) {
                    assert!(cx.debug_bounds("vbox").is_none());
                    assert!(player(&chat, cx).unwrap() >= 200., "{at}");
                    press("pane-chat", cx);
                    inside("watch-full", cx);
                }
                assert!(!hidden(&chat, cx));
                inside("vbox", cx);
                if let Some(video) = player(&chat, cx) {
                    assert!(video >= 200. * scale - 0.5, "{at}");
                }
                // A reply, a file, a tall draft and cards for two shares.
                change(&chat, cx, |v| {
                    v.voice.share.sharers.extend([30, 31]);
                });
                chat.update(cx, |c, cx| {
                    c.write = Write::Reply(1);
                    c.files = vec!["a file.txt".into()];
                    c.composer
                        .update(cx, |f, cx| f.set_value(&"line\n".repeat(30), cx));
                    cx.notify();
                });
                frame(cx);
                inside("vbox", cx);
            }
        }
    }

    #[gpui::test]
    fn twitch_has_its_300_pixels_wherever_the_window_has_them(cx: &mut TestAppContext) {
        use super::super::together::tests::twitch;
        for (width, height) in [(940., 600.), (1280., 700.)] {
            for percent in (80..=150).step_by(10) {
                let scale = percent as f32 / 100.;
                let at = format!("{width} x {height} at {percent}%");
                // The player's height with an item, and where the chat has
                // its place, with the chat put away.
                let shown = |chat: &Entity<Chat>, cx: &mut VisualTestContext| {
                    if player(chat, cx).is_none() && cx.debug_bounds("pane-chat").is_some() {
                        press("pane-chat", cx);
                    }
                    player(chat, cx)
                };
                let (chat, cx) = open_sized("voice-watch", (width, height), scale, cx);
                let youtube = shown(&chat, cx).unwrap();
                let session = chat.read_with(cx, |c, _| c.session.clone());
                twitch("channel/some_body", &session, cx);
                frame(cx);
                match shown(&chat, cx) {
                    Some(video) => assert!(video >= 300. && video >= youtube, "{at}: {video}"),
                    // What is left of the window under and over it.
                    None => {
                        let rest = height - scale * (64. + 72. + super::super::model::PANE_ROWS);
                        assert!(rest < 300. + 2., "{at}: {rest}");
                    }
                }
                if cx.debug_bounds("vbox").is_some() {
                    let bottom = cx.debug_bounds("vbox").unwrap().bottom();
                    assert!(bottom.as_f32() <= height + 0.5, "{at}");
                }
            }
        }
    }

    #[gpui::test]
    fn the_next_item_never_takes_the_chat_away(cx: &mut TestAppContext) {
        use super::super::together::tests::twitch;
        let (chat, cx) = open_sized("voice-watch-small", (940., 600.), 1., cx);
        let session = chat.read_with(cx, |c, _| c.session.clone());
        let field = chat.read_with(cx, |c, _| c.composer.clone());
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.simulate_input("half a mess");
        // The queue goes on to a channel on Twitch, which asks for more
        // than there is beside the chat: it says so, and the chat stays.
        twitch("channel/some_body", &session, cx);
        frame(cx);
        assert!(!hidden(&chat, cx));
        assert!(cx.debug_bounds("pane-notice").is_some() && player(&chat, cx).is_none());
        cx.simulate_input("age");
        assert_eq!(text(&chat, cx), "half a message");
        // The person gives it the room, and has the chat back with what
        // was written.
        press("pane-chat", cx);
        assert!(hidden(&chat, cx));
        assert!(player(&chat, cx).unwrap() >= 300.);
        press("pane-chat", cx);
        assert!(!hidden(&chat, cx));
        assert_eq!(text(&chat, cx), "half a message");
        press("vbox", cx);
        cx.simulate_input("!");
        assert_eq!(text(&chat, cx), "half a message!");
    }

    #[gpui::test]
    fn the_chat_hides_and_comes_back_in_a_small_window(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-watch-small", (940., 600.), 1., cx);
        // F3's numbers.
        assert!(!hidden(&chat, cx));
        assert!((player(&chat, cx).unwrap() - 203.5).abs() < 1.);
        press("pane-chat", cx);
        assert!(hidden(&chat, cx));
        assert!(cx.debug_bounds("vbox").is_none());
        // F4's: the video fills the column.
        assert!((player(&chat, cx).unwrap() - 354.).abs() < 1.);
        // Its button keeps the keyboard, which shows the chat again.
        super::super::together::tests::press_enter(cx);
        assert!(!hidden(&chat, cx));
        super::super::together::tests::press_enter(cx);
        assert!(hidden(&chat, cx));
        // A larger window has room for both, and no button; the choice is
        // forgotten.
        cx.simulate_resize(gpui::size(gpui::px(940.), gpui::px(700.)));
        frame(cx);
        assert!(!hidden(&chat, cx));
        assert!(cx.debug_bounds("vbox").is_some());
        assert!(cx.debug_bounds("pane-chat").is_none());
        cx.simulate_resize(gpui::size(gpui::px(940.), gpui::px(600.)));
        frame(cx);
        assert!(!hidden(&chat, cx));
    }

    #[gpui::test]
    fn hiding_the_chat_never_touches_the_player(cx: &mut TestAppContext) {
        use super::super::together::tests::{page_up, told};
        let (chat, cx) = open_sized("voice-watch-small", (940., 600.), 1., cx);
        let together = chat.read_with(cx, |c, cx| c.panes.read(cx).together.clone());
        page_up(&together, cx);
        frame(cx);
        let before = told(&together, cx);
        assert!(!before.is_empty());
        for _ in 0..4 {
            press("pane-chat", cx);
        }
        assert_eq!(told(&together, cx), before);
    }

    #[gpui::test]
    fn what_arrives_in_the_hidden_chat_puts_a_dot_on_its_button(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-watch-small", (940., 600.), 1., cx);
        let dot = |cx: &mut VisualTestContext| cx.debug_bounds("pane-chat-dot").is_some();
        press("pane-chat", cx);
        assert!(!dot(cx));
        // Your own (the fixtures' messages are ben's) is no news.
        arrives(&chat, 900, "in a minute", cx);
        frame(cx);
        assert!(!dot(cx));
        change(&chat, cx, |v| {
            let theirs = super::super::fixtures::message(901, (3, "cara"), "anyone?", 0, false);
            Arc::make_mut(&mut v.text.messages).push(theirs);
        });
        frame(cx);
        assert!(dot(cx));
        // Seen, then hidden again.
        press("pane-chat", cx);
        assert!(!dot(cx));
        press("pane-chat", cx);
        assert!(!dot(cx));
        // A card.
        change(&chat, cx, |v| v.voice.share.sharers.push(30));
        frame(cx);
        assert!(dot(cx));
    }

    #[gpui::test]
    fn a_window_too_small_for_both_gives_the_chat_the_videos_place(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-watch-small", (940., 600.), 1.5, cx);
        // Hidden from the start, nothing new in it.
        assert!(hidden(&chat, cx));
        assert!(cx.debug_bounds("pane-chat-dot").is_none());
        assert!((player(&chat, cx).unwrap() - 154.5 * 1.5).abs() < 2.);
        press("pane-chat", cx);
        assert!(!hidden(&chat, cx));
        assert!(player(&chat, cx).is_none());
        assert!(cx.debug_bounds("watch-queue-button").is_none());
        press("pane-chat", cx);
        assert!(hidden(&chat, cx));
        assert!(player(&chat, cx).is_some());
        // Choosing another text channel to read shows the chat.
        switch_to(&chat, "general", cx);
        frame(cx);
        assert!(!hidden(&chat, cx));
    }

    #[gpui::test]
    fn messages_in_a_hidden_chat_stay_unread(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-watch-small", (940., 600.), 1., cx);
        press("pane-chat", cx);
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, _| s.focused = true);
            c.marked = None;
        });
        change(&chat, cx, |v| {
            Arc::make_mut(&mut v.text.badges).insert("lobby".into(), Default::default());
        });
        arrives(&chat, 900, "anyone there?", cx);
        frame(cx);
        let marked = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, _| c.marked.clone().map(|(_, id)| id))
        };
        assert_eq!(marked(cx), None);
        press("pane-chat", cx);
        assert_eq!(marked(cx), Some(900));
    }

    #[gpui::test]
    fn add_a_link_readies_the_message_box(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-watch-empty", (940., 600.), 1., cx);
        press("watch-add-link", cx);
        assert_eq!(text(&chat, cx), "/watch ");
        cx.simulate_input("youtu.be");
        assert_eq!(text(&chat, cx), "/watch youtu.be");
        // Hidden, the chat shows first.
        press("pane-chat", cx);
        assert!(hidden(&chat, cx));
        press("watch-add-link", cx);
        assert!(!hidden(&chat, cx));
        assert!(cx.debug_bounds("vbox").is_some());
        cx.simulate_input("x");
        assert_eq!(text(&chat, cx), "/watch x");
        // Full screen has no message box: it is left.
        press("watch-full", cx);
        assert!(cx.debug_bounds("vbox").is_none());
        press("watch-add-link", cx);
        assert!(cx.debug_bounds("vbox").is_some());
        cx.simulate_input("y");
        assert_eq!(text(&chat, cx), "/watch y");
    }

    /// The channel on screen, with the keyboard in its message box.
    pub(super) fn open(cx: &mut TestAppContext) -> (Entity<Chat>, &mut VisualTestContext) {
        open_in("voice-server", cx)
    }

    fn open_in<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        let (chat, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session(state, cx);
            Chat::new(session, window, cx)
        });
        cx.update(|window, cx| {
            let focus = chat.read(cx).composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        (chat, cx)
    }

    fn text(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> String {
        chat.read_with(cx, |c, cx| c.composer.read(cx).value().to_owned())
    }

    /// The messages asked to be sent so far.
    fn sent(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<(String, Write)> {
        chat.read_with(cx, |c, cx| c.session.read(cx).asked.borrow().clone())
    }

    /// The core finished a send.
    fn finish(chat: &Entity<Chat>, ok: bool, cx: &mut VisualTestContext) {
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                text.completed += 1;
                text.write_ok = ok;
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    /// The chat with the window's menus, as the app's root shows them.
    struct Host(Entity<Chat>);

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(self.0.clone())
                .children(crate::ui::context_menu::render_host(window, cx))
        }
    }

    /// Draws the window and runs what the frame scheduled.
    fn frame(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
    }

    /// Gives the chat these messages, as the core does.
    fn give(
        chat: &Entity<Chat>,
        ids: std::ops::Range<u64>,
        reached: u64,
        cx: &mut VisualTestContext,
    ) {
        use super::super::fixtures::{ANA, message};
        change(chat, cx, |v| {
            v.text.messages = Arc::new(
                ids.map(|id| message(id, (ANA, "ana"), &format!("line {id}"), 0, false))
                    .collect(),
            );
            v.text.loading = false;
            v.text.reached = reached;
        });
    }

    fn a_thread(parent: &str) -> invid_core::text::Thread {
        serde_json::from_value(serde_json::json!({
            "id":"raid-night","name":"Raid night","parentId":parent,"originId":null,
            "creatorId":null,"count":3,"locked":false,"archived":false,"kind":"thread"
        }))
        .unwrap()
    }

    #[gpui::test]
    fn a_search_result_goes_to_its_message(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-search-matches", cx);
        give(&chat, 500..560, 0, cx);
        chat.update(cx, |c, cx| c.open_panel(Panel::Search, cx));
        frame(cx);
        let hit = cx.debug_bounds("vhit-0").expect("the first result");
        cx.simulate_click(hit.center(), gpui::Modifiers::none());
        frame(cx);
        let show = chat.read_with(cx, |c, cx| {
            c.session
                .read(cx)
                .shows
                .borrow()
                .last()
                .cloned()
                .expect("asked")
        });
        assert_eq!((show.channel.as_str(), show.message), ("lobby", 1));
        // Not loaded back to it yet: nothing moves.
        give(&chat, 500..560, 0, cx);
        assert_eq!(chat.read_with(cx, |c, _| c.lit), None);
        give(&chat, 1..560, show.number, cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(c.list.logical_scroll_top().item_ix, 1);
            assert_eq!(c.lit, Some(1));
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        frame(cx);
        assert_eq!(chat.read_with(cx, |c, _| c.lit), None);
        // Later news doesn't take the view back there.
        chat.update(cx, |c, cx| c.scroll_to_for_test(300, 0., cx));
        give(&chat, 1..561, show.number, cx);
        assert_eq!(
            chat.read_with(cx, |c, _| c.list.logical_scroll_top().item_ix),
            300
        );
    }

    #[gpui::test]
    fn a_result_in_a_thread_opens_it_and_back_returns(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let opened = |chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| c.session.read(cx).texts.borrow().clone())
        };
        chat.update(cx, |c, cx| {
            c.go_to("raid-night".into(), Some("gaming".into()), 20, cx)
        });
        frame(cx);
        let number = chat.read_with(cx, |c, cx| c.session.read(cx).shows.borrow()[0].number);
        assert_eq!(
            chat.read_with(cx, |c, cx| c.session.read(cx).shown()),
            Some("gaming".into())
        );
        // The channel isn't opened over the thread on its way.
        assert!(opened(&chat, cx).is_empty());
        change(&chat, cx, |v| {
            v.text.channel = Some("raid-night".into());
            v.text.parent = Some("gaming".into());
            v.text.thread = Some(a_thread("gaming"));
        });
        give(&chat, 1..60, number, cx);
        assert!(opened(&chat, cx).is_empty(), "the thread stays open");
        chat.read_with(cx, |c, _| {
            assert_eq!(c.messages.len(), 59);
            assert_eq!(c.list.logical_scroll_top().item_ix, 20);
        });
        assert!(cx.debug_bounds("vthread-name").is_some());
        let back = cx.debug_bounds("vthread-back").expect("the way back");
        cx.simulate_click(back.center(), gpui::Modifiers::none());
        frame(cx);
        assert_eq!(
            opened(&chat, cx).first().map(String::as_str),
            Some("gaming")
        );
    }

    #[gpui::test]
    fn a_message_that_cant_be_reached_leaves_the_view_alone(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        give(&chat, 1..60, 0, cx);
        chat.update(cx, |c, cx| {
            c.scroll_to_for_test(30, 0., cx);
            let channel = c.shown.clone().unwrap();
            c.go_to(channel, None, 999, cx)
        });
        frame(cx);
        let number = chat.read_with(cx, |c, cx| c.session.read(cx).shows.borrow()[0].number);
        give(&chat, 1..60, number, cx);
        chat.read_with(cx, |c, _| {
            assert!(c.going.is_none() && c.lit.is_none());
            assert_eq!(c.list.logical_scroll_top().item_ix, 30);
        });
    }

    #[gpui::test]
    fn earlier_messages_load_above_the_one_being_read(cx: &mut TestAppContext) {
        use super::super::fixtures::{ANA, message};
        let (chat, cx) = open(cx);
        let show = |ids: std::ops::Range<u64>, chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.session.update(cx, |s, cx| {
                    let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                    text.messages = Arc::new(
                        ids.map(|id| message(id, (ANA, "ana"), &format!("line {id}"), 0, false))
                            .collect(),
                    );
                    text.has_before = true;
                    cx.notify();
                })
            });
            frame(cx);
        };
        show(100..140, &chat, cx);
        // Reading from the top: the load row, then message 100 under it.
        chat.update(cx, |c, _| {
            c.list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: gpui::px(0.),
            })
        });
        frame(cx);
        let top = |item: usize, chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, _| c.list.bounds_for_item(item).map(|b| b.top()))
        };
        let before = top(1, &chat, cx).expect("message 100 on screen");
        assert!(before > gpui::px(10.), "below the load row: {before:?}");
        // Twenty earlier messages arrive above it: it stays where it was.
        show(80..140, &chat, cx);
        let after = top(21, &chat, cx).expect("message 100 still on screen");
        assert!(
            (after - before).abs() < gpui::px(1.),
            "message 100 moved from {before:?} to {after:?}"
        );
        // Message 99 is just above it.
        let above = top(20, &chat, cx).expect("message 99 on screen");
        assert!(above < after);
    }

    #[gpui::test]
    fn emoji_picker_puts_any_row_of_emoji_in_the_box(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        let (host, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session("voice-server", cx);
            Host(cx.new(|cx| Chat::new(session, window, cx)))
        });
        let chat = host.read_with(cx, |h, _| h.0.clone());
        cx.run_until_parked();
        let glyphs: Vec<&str> = lines::STANDARD_EMOJI.iter().map(|(_, g)| *g).collect();
        // The first row, and one further down that shares its layout.
        for glyph in [glyphs[0], glyphs[19]] {
            chat.update(cx, |c, cx| c.composer.update(cx, |f, cx| f.clear(cx)));
            cx.update(|window, cx| {
                chat.update(cx, |c, cx| {
                    c.emoji_menu(gpui::point(gpui::px(300.), gpui::px(40.)), window, cx)
                })
            });
            cx.run_until_parked();
            let button = cx
                .debug_bounds(Box::leak(format!("reaction-{glyph}").into_boxed_str()))
                .expect("emoji button");
            cx.simulate_click(button.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            assert_eq!(text(&chat, cx), glyph);
        }
    }

    #[gpui::test]
    fn a_muted_server_log_still_lists_who_left(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let left = invid_core::moderation::LogEntry {
            seq: 9,
            at: 0,
            kind: invid_core::moderation::LogKind::People,
            icon: "person_remove",
            who: None,
            text: "cara disconnected".into(),
        };
        chat.update(cx, |c, cx| c.set_log_muted(true, cx));
        assert!(chat.read_with(cx, |c, _| c.log_shows(&left)));
        // Unmuted, it stays listed and is not counted as new.
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                std::sync::Arc::make_mut(&mut view.board.log.entries).push_back(left.clone());
                cx.notify();
            });
            c.set_log_muted(false, cx);
        });
        assert!(chat.read_with(cx, |c, _| c.log_shows(&left) && c.log_seen >= 9));
    }

    #[gpui::test]
    fn a_reconnect_that_carries_the_log_keeps_what_was_seen_and_cleared(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let entry = |seq| invid_core::moderation::LogEntry {
            seq,
            at: 0,
            kind: invid_core::moderation::LogKind::Server,
            icon: "link",
            who: None,
            text: "Reconnected to Test".into(),
        };
        let reconnect = |chat: &Entity<Chat>, cx: &mut VisualTestContext, source: Option<u64>| {
            chat.update(cx, |c, cx| {
                c.session.update(cx, |s, cx| {
                    let view = s.live_mut().unwrap().view.as_mut().unwrap();
                    view.voice.connection += 1;
                    let log = &mut view.board.log;
                    let entries = std::sync::Arc::make_mut(&mut log.entries);
                    match source {
                        // Carried on: the same numbers go on.
                        None => {
                            let next = entries.back().map_or(1, |e| e.seq + 1);
                            entries.push_back(entry(next));
                        }
                        // A new log starts from 1.
                        Some(source) => {
                            log.source = source;
                            entries.clear();
                            entries.push_back(entry(1));
                        }
                    }
                    cx.notify();
                })
            });
            cx.run_until_parked();
        };
        let last = chat.read_with(cx, |c, cx| c.last_log(cx));
        assert!(last > 0);
        chat.update(cx, |c, cx| {
            c.log_seen = last as usize;
            c.clear_log(cx);
        });
        reconnect(&chat, cx, None);
        let counted = |c: &Chat, cx: &App| {
            let view = c.session.read(cx).connected_view().unwrap();
            (view.board.log.entries.iter())
                .filter(|e| e.seq as usize > c.log_seen && c.log_shows(e))
                .count()
        };
        chat.read_with(cx, |c, cx| {
            assert_eq!((c.log_seen, c.log_cleared), (last as usize, last));
            // Only the reconnect's own line is new and listed.
            assert_eq!(counted(c, cx), 1);
        });
        reconnect(&chat, cx, Some(999));
        chat.read_with(cx, |c, cx| {
            assert_eq!((c.log_seen, c.log_cleared), (0, 0));
            assert_eq!(counted(c, cx), 1);
        });
    }

    #[gpui::test]
    fn pin_panel_only_offers_unpin_to_managers_and_keeps_draft(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("unfinished message");
        chat.update(cx, |c, cx| {
            c.open_panel(Panel::Pins, cx);
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                text.pins = Some(std::sync::Arc::new(vec![super::super::fixtures::message(
                    42,
                    (1, "ana"),
                    "pinned",
                    1,
                    false,
                )]));
                text.can_manage = false;
                cx.notify();
            });
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("vpin-unpin-42").is_none());
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                s.live_mut().unwrap().view.as_mut().unwrap().text.can_manage = true;
                cx.notify();
            })
        });
        cx.run_until_parked();
        let button = cx.debug_bounds("vpin-unpin-42").expect("Unpin button");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let channel = chat.read_with(cx, |c, _| c.shown.clone().unwrap());
        assert_eq!(
            chat.read_with(cx, |c, cx| c.session.read(cx).unpins.borrow().clone()),
            vec![(channel, 42)]
        );
        assert_eq!(text(&chat, cx), "unfinished message");
    }

    #[gpui::test]
    fn thread_filters_request_the_selected_list_and_keep_the_draft(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("unfinished message");
        chat.update(cx, |c, cx| c.open_panel(Panel::Threads, cx));
        cx.run_until_parked();
        let archived = cx
            .debug_bounds("vthreads-archived")
            .expect("Archived button");
        cx.simulate_click(archived.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let requests = chat.read_with(cx, |c, cx| c.session.read(cx).thread_lists.borrow().clone());
        let channel = chat.read_with(cx, |c, _| c.shown.clone().unwrap());
        assert_eq!(
            requests,
            [(channel.clone(), false), (channel.clone(), true)]
        );
        // The filter only changes when the core supplies a successful response.
        assert!(!chat.read_with(cx, |c, cx| {
            c.session.read(cx).connected_view().unwrap().text.archived
        }));
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                s.live_mut().unwrap().view.as_mut().unwrap().text.archived = true;
                cx.notify();
            });
        });
        cx.run_until_parked();
        let open = cx.debug_bounds("vthreads-open").expect("Open button");
        cx.simulate_click(open.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(
            chat.read_with(cx, |c, cx| c
                .session
                .read(cx)
                .thread_lists
                .borrow()
                .last()
                .cloned()),
            Some((channel, false))
        );
        // This harness mounts Chat alone. Use the same focus traversal that
        // Root's Tab handler supplies in the app, then activate with Enter.
        cx.update(|window, cx| window.focus_next(cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        // GPUI's button click fires on key release; simulate_keystrokes sends
        // only key-down events (unlike the text field's Enter handler).
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        assert!(chat.read_with(cx, |c, cx| {
            c.session.read(cx).thread_lists.borrow().last().unwrap().1
        }));
        assert_eq!(text(&chat, cx), "unfinished message");
    }

    #[gpui::test]
    fn ctrl_v_attaches_a_pasted_picture_and_text_still_pastes(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let files = |chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, _| c.files.clone())
        };
        let picture = |cx: &mut VisualTestContext| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_image(&gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                b"\x89PNG picture".to_vec(),
            )));
        };
        picture(cx);
        cx.simulate_keystrokes("ctrl-v");
        let attached = files(&chat, cx);
        assert_eq!(attached.len(), 1);
        assert_eq!(attached[0].file_name().unwrap(), "image.png");
        assert_eq!(std::fs::read(&attached[0]).unwrap(), b"\x89PNG picture");
        assert_eq!(text(&chat, cx), "", "the picture is not pasted as text");

        // Text pastes into the box as before, leaving the attachment.
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("hello".into()));
        cx.simulate_keystrokes("ctrl-v");
        assert_eq!(text(&chat, cx), "hello");
        assert_eq!(files(&chat, cx).len(), 1);

        // Four at most; the fifth is refused.
        for _ in 0..4 {
            picture(cx);
            cx.simulate_keystrokes("ctrl-v");
        }
        let attached = files(&chat, cx);
        assert_eq!(attached.len(), MAX_ATTACHMENTS);
        let folders: std::collections::BTreeSet<_> = attached
            .iter()
            .map(|p| p.parent().unwrap().to_owned())
            .collect();
        assert_eq!(
            folders.len(),
            MAX_ATTACHMENTS,
            "each picture in its own folder"
        );
        for path in attached {
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    /// The new messages asked to be sent so far, as the core got them.
    fn posts(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<invid_core::text::Post> {
        chat.read_with(cx, |c, cx| c.session.read(cx).posts.borrow().clone())
    }

    /// Where the channel's pending messages are, oldest first.
    fn stages(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<crate::outbox::Stage> {
        chat.read_with(cx, |c, _| {
            c.pending_here()
                .map(|out| out.items().iter().map(|p| p.stage.clone()).collect())
                .unwrap_or_default()
        })
    }

    /// The core says what became of the message sent as `nonce`.
    fn heard(
        chat: &Entity<Chat>,
        nonce: u64,
        now: invid_core::text::Sending,
        cx: &mut VisualTestContext,
    ) {
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                Arc::make_mut(&mut text.sends).insert(nonce, now);
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    /// One's own message `id` arrives in the channel.
    fn arrives(chat: &Entity<Chat>, id: u64, body: &str, cx: &mut VisualTestContext) {
        use super::super::fixtures::{BEN, message};
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                Arc::make_mut(&mut text.messages).push(message(id, (BEN, "ben"), body, 0, false));
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    /// The list's rows: the start row, the messages, then pending rows.
    fn rows_match(chat: &Entity<Chat>, cx: &mut VisualTestContext) {
        chat.read_with(cx, |c, _| {
            assert_eq!(
                c.list.item_count(),
                1 + c.messages.len() + c.pending_count(),
                "one row for each message and each pending one"
            );
        });
    }

    /// A small picture on disk to attach.
    fn picture_file() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        image::RgbaImage::from_pixel(40, 30, image::Rgba([200, 30, 60, 255]))
            .save(&path)
            .unwrap();
        (dir, path)
    }

    #[gpui::test]
    fn enter_empties_the_box_and_shows_the_message_pending(cx: &mut TestAppContext) {
        use crate::outbox::Stage;
        use invid_core::text::Sending;
        let (chat, cx) = open(cx);
        let (_dir, path) = picture_file();
        chat.update(cx, |c, cx| {
            c.files.push(path.clone());
            cx.notify();
        });
        cx.simulate_input("look at this");
        cx.simulate_keystrokes("enter");
        // The box is empty at once: the text and the file's chip.
        assert_eq!(text(&chat, cx), "");
        assert!(chat.read_with(cx, |c, _| c.files.is_empty()));
        let sent = posts(&chat, cx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].body, "look at this");
        assert_eq!(sent[0].paths, [path]);
        // Enter again has nothing to send.
        cx.simulate_keystrokes("enter");
        assert_eq!(posts(&chat, cx).len(), 1);
        // The pending row, with the picture read from the file.
        frame(cx);
        assert_eq!(stages(&chat, cx), [Stage::Uploading(0)]);
        rows_match(&chat, cx);
        let decoded = chat.read_with(cx, |c, _| {
            c.pending_here().unwrap().items()[0].draft.files[0]
                .image
                .clone()
        });
        let decoded = decoded.expect("the picture decoded for the pending row");
        assert!(cx.debug_bounds("pending-picture").is_some());
        // How far it has got.
        let nonce = sent[0].nonce;
        heard(&chat, nonce, Sending::Uploading(42), cx);
        assert_eq!(stages(&chat, cx), [Stage::Uploading(42)]);
        heard(&chat, nonce, Sending::Confirming, cx);
        assert_eq!(stages(&chat, cx), [Stage::Confirming]);
        // Taken, but not listed yet: still pending, so nothing blinks.
        heard(&chat, nonce, Sending::Sent(900), cx);
        assert_eq!(stages(&chat, cx), [Stage::Sent]);
        rows_match(&chat, cx);
        // The message arrives in its place: one row, and its picture is the
        // one already decoded.
        let before = chat.read_with(cx, |c, _| c.messages.len());
        arrives(&chat, 900, "look at this", cx);
        frame(cx);
        assert!(stages(&chat, cx).is_empty());
        chat.read_with(cx, |c, _| {
            assert_eq!(c.messages.len(), before + 1);
            assert_eq!(c.messages.iter().filter(|m| m.id == 900).count(), 1);
            assert!(matches!(
                c.pictures.get(&(900, 0)),
                Some(Picture::Ready(i)) if Arc::ptr_eq(i, &decoded)
            ));
        });
        rows_match(&chat, cx);
        assert!(cx.debug_bounds("pending-picture").is_none());
    }

    #[gpui::test]
    fn a_message_that_could_not_be_sent_offers_retry_and_remove(cx: &mut TestAppContext) {
        use crate::outbox::Stage;
        use invid_core::text::Sending;
        let (chat, cx) = open(cx);
        cx.simulate_input("first");
        cx.simulate_keystrokes("enter");
        let why = "Too many requests, try again in 5 s.";
        heard(
            &chat,
            posts(&chat, cx)[0].nonce,
            Sending::Failed(why.into()),
            cx,
        );
        assert_eq!(stages(&chat, cx), [Stage::Failed(Some(why.into()))]);
        // Nothing goes back in the box.
        assert_eq!(text(&chat, cx), "");
        frame(cx);
        let retry = cx.debug_bounds("pending-retry").expect("Retry");
        assert!(cx.debug_bounds("pending-remove").is_some());
        cx.simulate_click(retry.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        // Sent again without the box, as another attempt.
        let sent = posts(&chat, cx);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].body, "first");
        assert_ne!(sent[1].nonce, sent[0].nonce);
        assert_eq!(stages(&chat, cx), [Stage::Confirming]);
        heard(&chat, sent[1].nonce, Sending::Sent(901), cx);
        arrives(&chat, 901, "first", cx);
        assert!(stages(&chat, cx).is_empty());
        rows_match(&chat, cx);
        // Remove takes a failed one away.
        cx.update(|window, cx| {
            let focus = chat.read(cx).composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_input("second");
        cx.simulate_keystrokes("enter");
        heard(
            &chat,
            posts(&chat, cx)[2].nonce,
            Sending::Failed(why.into()),
            cx,
        );
        frame(cx);
        let remove = cx.debug_bounds("pending-remove").expect("Remove");
        cx.simulate_click(remove.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert!(stages(&chat, cx).is_empty());
        assert_eq!(posts(&chat, cx).len(), 3);
        assert_eq!(text(&chat, cx), "");
        rows_match(&chat, cx);
    }

    #[gpui::test]
    fn messages_sent_quickly_go_one_at_a_time_in_order(cx: &mut TestAppContext) {
        use crate::outbox::Stage;
        use invid_core::text::Sending;
        let (chat, cx) = open(cx);
        cx.simulate_input("one");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("two");
        cx.simulate_keystrokes("enter");
        assert_eq!(text(&chat, cx), "");
        // The second waits for the first.
        assert_eq!(posts(&chat, cx).len(), 1);
        assert_eq!(stages(&chat, cx), [Stage::Confirming, Stage::Queued]);
        rows_match(&chat, cx);
        heard(&chat, posts(&chat, cx)[0].nonce, Sending::Sent(901), cx);
        let sent = posts(&chat, cx);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].body, "two");
        arrives(&chat, 901, "one", cx);
        assert_eq!(stages(&chat, cx), [Stage::Confirming]);
        rows_match(&chat, cx);
        // A connection that drops takes the message with it: it can be
        // tried again, never sent twice unasked.
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                s.live_mut()
                    .unwrap()
                    .view
                    .as_mut()
                    .unwrap()
                    .voice
                    .connection += 1;
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert!(matches!(&stages(&chat, cx)[..], [Stage::Failed(Some(_))]));
        assert_eq!(posts(&chat, cx).len(), 2);
    }

    #[gpui::test]
    fn the_picker_takes_arrows_enter_and_escape(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("\u{1f600} é :sm");
        let found = chat.read_with(cx, |c, _| c.picker.clone().unwrap().0);
        assert!(found.len() > 1);
        cx.simulate_keystrokes("down enter");
        assert_eq!(text(&chat, cx), format!("\u{1f600} é {}", found[1].insert));
        assert!(sent(&chat, cx).is_empty());
        cx.simulate_input(":sm");
        cx.simulate_keystrokes("escape enter");
        assert_eq!(sent(&chat, cx).len(), 1);
    }

    #[gpui::test]
    fn the_box_checks_spelling_in_new_and_edited_messages(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let marked = |chat: &Entity<Chat>, cx: &mut VisualTestContext| -> Vec<String> {
            chat.read_with(cx, |c, cx| {
                let field = c.composer.read(cx);
                let words = field.underlines().iter();
                words.map(|r| field.value()[r.clone()].to_owned()).collect()
            })
        };
        cx.simulate_input("teh <@2> :partyparrott: `wrld` **plann** ");
        cx.run_until_parked();
        assert_eq!(marked(&chat, cx), ["teh", "plann"]);
        chat.update(cx, |c, cx| c.composer.update(cx, |f, cx| f.clear(cx)));
        chat.update(cx, |c, cx| {
            let messages = Arc::make_mut(&mut c.messages);
            let mine = messages.iter_mut().rev().find(|m| m.mine).unwrap();
            mine.content = Content::Text {
                body: "in fiev".into(),
                verified: true,
                attachments: 0,
            };
            cx.notify();
        });
        cx.simulate_keystrokes("up");
        assert_eq!(text(&chat, cx), "in fiev");
        assert_eq!(marked(&chat, cx), ["fiev"]);
    }

    #[gpui::test]
    fn the_box_shows_formatting_in_new_and_edited_messages(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let styled = |chat: &Entity<Chat>, cx: &mut VisualTestContext| -> Vec<String> {
            chat.read_with(cx, |c, cx| {
                let field = c.composer.read(cx);
                let styles = field.styles().iter();
                styles
                    .map(|(r, _)| field.value()[r.clone()].to_owned())
                    .collect()
            })
        };
        cx.simulate_input("a **b**");
        assert_eq!(styled(&chat, cx), ["**", "b", "**"]);
        cx.simulate_keystrokes("enter");
        assert_eq!(posts(&chat, cx)[0].body, "a **b**");
        assert!(styled(&chat, cx).is_empty());
        chat.update(cx, |c, cx| {
            let messages = Arc::make_mut(&mut c.messages);
            let mine = messages.iter_mut().rev().find(|m| m.mine).unwrap();
            mine.content = Content::Text {
                body: "an `edit`".into(),
                verified: true,
                attachments: 0,
            };
            cx.notify();
        });
        cx.simulate_keystrokes("up");
        assert_eq!(styled(&chat, cx), ["`", "edit", "`"]);
    }

    #[gpui::test]
    fn enter_adds_a_line_only_in_a_code_block_left_open(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        // The rule holds with the formatting not shown too.
        cx.update(|_, cx| crate::formatting::set(false, cx));
        cx.simulate_input("```rust");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("let x;");
        cx.simulate_keystrokes("enter shift-enter");
        assert_eq!(text(&chat, cx), "```rust\nlet x;\n\n");
        assert!(sent(&chat, cx).is_empty());
        // A picker open there still takes Enter.
        cx.simulate_input(":sm");
        cx.simulate_keystrokes("enter");
        let picked = text(&chat, cx);
        assert!(picked.ends_with(": "), "{picked}");
        // Closed: Enter sends.
        cx.simulate_input("```");
        cx.simulate_keystrokes("enter");
        assert_eq!(text(&chat, cx), "");
        assert_eq!(sent(&chat, cx).len(), 1);
    }

    #[gpui::test]
    fn the_send_button_sends_from_a_code_block_left_open(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("```x");
        cx.update(|window, cx| chat.update(cx, |c, cx| c.send(window, cx)));
        assert_eq!(sent(&chat, cx).len(), 1);
    }

    #[gpui::test]
    fn escape_stops_a_reply_and_up_edits_the_last_message(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let mine = chat.read_with(cx, |c, _| {
            let last = c.messages.iter().rev();
            last.filter(|m| m.mine)
                .find_map(|m| match &m.content {
                    Content::Text {
                        body,
                        verified: true,
                        ..
                    } if !body.is_empty() => Some((m.id, body.clone())),
                    _ => None,
                })
                .expect("a message of one's own")
        });
        cx.simulate_keystrokes("up");
        assert_eq!(text(&chat, cx), mine.1);
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::Edit(mine.0));
        cx.simulate_keystrokes("escape");
        assert_eq!(text(&chat, cx), "");
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::New);
        chat.update(cx, |c, _| c.write = Write::Reply(mine.0));
        cx.simulate_keystrokes("escape");
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::New);
    }

    /// voice-chat-formatting: read up to message 61, ben's own.
    fn open_unread(cx: &mut TestAppContext) -> (Entity<Chat>, &mut VisualTestContext) {
        open_in("voice-chat-formatting", cx)
    }

    #[gpui::test]
    fn the_unread_line_opens_above_the_first_unread_message(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        frame(cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(c.unread_line, UnreadLine::After(61));
            // Message 62, after the start row.
            assert_eq!(c.unread_line_ix, Some(2));
            // The window holds every message: laid out, the newest shows,
            // so the channel is read, and the line stays.
            assert!(c.list.is_following_tail());
            assert_eq!(c.marked, Some(("lobby".into(), 67)));
        });
        // In a window too short for them all, the list opens at the line
        // (message 62 is item 3, after the start row), not at the newest.
        cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(160.)));
        switch_to(&chat, "gaming", cx);
        switch_to(&chat, "lobby", cx);
        frame(cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(c.unread_line, UnreadLine::After(61));
            assert_eq!(c.list.logical_scroll_top().item_ix, 3);
            assert!(!c.list.is_following_tail());
            assert_eq!(c.unseen, c.messages.len() - 2);
        });
        // The marker moving on as messages are read doesn't move the line.
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                text.last_read = 67;
                cx.notify();
            })
        });
        cx.run_until_parked();
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::After(61)));
    }

    /// A mouse wheel turned over the message list, `dy` pixels (up when
    /// positive), delivered through GPUI as the platform would.
    fn wheel(chat: &Entity<Chat>, dy: f32, cx: &mut VisualTestContext) {
        let position = chat.read_with(cx, |c, _| c.list.viewport_bounds().center());
        cx.simulate_event(gpui::ScrollEvent {
            position,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))),
            ..Default::default()
        });
        frame(cx);
    }

    #[gpui::test]
    fn the_wheel_over_a_list_at_its_newest_message_does_not_panic(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        frame(cx);
        chat.read_with(cx, |c, cx| {
            assert!(c.session.read(cx).focused);
            assert!(c.list.is_following_tail());
        });
        // GPUI runs the scroll handler while it holds the list's state.
        wheel(&chat, -40., cx);
        chat.read_with(cx, |c, _| {
            assert!(c.list.is_following_tail());
            assert_eq!(c.marked, Some(("lobby".into(), 67)));
        });
    }

    #[gpui::test]
    fn scrolling_back_to_the_newest_message_reads_it(cx: &mut TestAppContext) {
        use super::super::fixtures::{ANA, message};
        let (chat, cx) = open_unread(cx);
        cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(160.)));
        switch_to(&chat, "gaming", cx);
        switch_to(&chat, "lobby", cx);
        frame(cx);
        let to_the_end = |chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            for _ in 0..40 {
                wheel(chat, -200., cx);
                if chat.read_with(cx, |c, _| c.unseen == 0 && c.list.is_following_tail()) {
                    return;
                }
            }
            panic!("the wheel never got back to the newest message");
        };
        to_the_end(&chat, cx);
        chat.read_with(cx, |c, _| assert_eq!(c.marked, Some(("lobby".into(), 67))));
        // Away from the end, new messages are counted, not read.
        wheel(&chat, 200., cx);
        chat.read_with(cx, |c, _| assert!(!c.list.is_following_tail()));
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                let mut messages = (*text.messages).clone();
                messages.push(message(68, (ANA, "ana"), "one", 0, false));
                messages.push(message(69, (ANA, "ana"), "two", 0, false));
                text.messages = Arc::new(messages);
                cx.notify();
            })
        });
        frame(cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(c.unseen, 2);
            assert_eq!(c.marked, Some(("lobby".into(), 67)));
        });
        // Back at the end, they are read.
        to_the_end(&chat, cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(c.unseen, 0);
            assert_eq!(c.marked, Some(("lobby".into(), 69)));
        });
    }

    #[gpui::test]
    fn the_jump_pill_shows_only_when_far_from_the_newest_message(cx: &mut TestAppContext) {
        use crate::ui::jump_pill::{distance_from_end, wanted};
        let (chat, cx) = open_unread(cx);
        cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(160.)));
        switch_to(&chat, "gaming", cx);
        switch_to(&chat, "lobby", cx);
        frame(cx);
        for _ in 0..40 {
            wheel(&chat, -200., cx);
        }
        chat.read_with(cx, |c, _| {
            assert!(c.list.is_following_tail());
            assert!(distance_from_end(&c.list) < 1.);
            assert!(!wanted(&c.list, 0));
        });
        // Two notches back: still close, no pill.
        wheel(&chat, 200., cx);
        chat.read_with(cx, |c, _| {
            let away = distance_from_end(&c.list);
            assert!((150. ..=250.).contains(&away), "{away}");
            assert!(!wanted(&c.list, 0));
            // Messages that arrived meanwhile show it at any distance.
            assert!(wanted(&c.list, 1));
        });
        // Past 400px it shows.
        wheel(&chat, 250., cx);
        chat.read_with(cx, |c, _| {
            assert!(distance_from_end(&c.list) > 400.);
            assert!(wanted(&c.list, 0));
        });
    }

    #[gpui::test]
    fn escape_drops_the_unread_line_only_when_nothing_else_takes_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        // A reply in progress takes the first Escape.
        chat.update(cx, |c, _| c.write = Write::Reply(62));
        cx.simulate_keystrokes("escape");
        chat.read_with(cx, |c, _| {
            assert_eq!(c.write, Write::New);
            assert_eq!(c.unread_line, UnreadLine::After(61));
        });
        cx.simulate_keystrokes("escape");
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::Off));
        // With nothing to drop, Escape goes on to whatever else wants it.
        cx.simulate_keystrokes("escape");
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::Off));
    }

    #[gpui::test]
    fn sending_a_message_drops_the_unread_line(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        chat.update(cx, |c, cx| {
            c.composer.update(cx, |f, cx| f.set_value("hi", cx))
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(&chat, cx).len(), 1);
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::Off));
    }

    #[gpui::test]
    fn mark_as_read_on_the_open_channel_drops_the_unread_line(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        // Another channel's Mark as read leaves it; this one's drops it.
        chat.update(cx, |c, cx| c.marked_read("gaming", cx));
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::After(61)));
        chat.update(cx, |c, cx| c.marked_read("lobby", cx));
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::Off));
    }

    #[gpui::test]
    fn a_reconnect_brings_back_no_unread_line(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        cx.simulate_keystrokes("escape");
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::Off));
        // The connection is lost and won back, reopening Lobby with the
        // marker it had (the core starts reading again from the server).
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                view.voice.connection += 1;
                view.text.channel = None;
                cx.notify();
            })
        });
        cx.run_until_parked();
        switch_to(&chat, "lobby", cx);
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::Off));
        // Leaving and coming back decides it again.
        switch_to(&chat, "gaming", cx);
        switch_to(&chat, "lobby", cx);
        chat.read_with(cx, |c, _| assert_eq!(c.unread_line, UnreadLine::After(61)));
    }

    #[gpui::test]
    fn leaving_the_channel_forgets_the_unread_line_and_shown_spoilers(cx: &mut TestAppContext) {
        let (chat, cx) = open_unread(cx);
        chat.update(cx, |c, cx| c.reveal_for_test(65, 0, cx));
        // Gaming, read to its newest message.
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, _| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                text.last_read = 67;
            })
        });
        switch_to(&chat, "gaming", cx);
        chat.read_with(cx, |c, _| {
            assert!(c.revealed.is_empty());
            assert_eq!(c.unread_line, UnreadLine::Off);
        });
    }

    #[gpui::test]
    fn everything_read_opens_at_the_newest_message_with_no_line(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        frame(cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(c.unread_line, UnreadLine::Off);
            assert!(c.list.is_following_tail());
        });
    }

    /// The core opened another channel's text.
    fn switch_to(chat: &Entity<Chat>, channel: &str, cx: &mut VisualTestContext) {
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                text.channel = Some(channel.into());
                s.select(channel.into(), cx);
            })
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn each_channel_keeps_its_draft_and_an_edit_gives_it_back(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let mine = chat.read_with(cx, |c, _| {
            c.messages
                .iter()
                .rev()
                .find(|m| m.mine && matches!(&m.content, Content::Text { verified: true, body, .. } if !body.is_empty()))
                .cloned()
                .expect("a message of one's own")
        });
        cx.simulate_input("for the lobby");
        // Edit, then Escape: the draft comes back.
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        assert_ne!(text(&chat, cx), "for the lobby");
        cx.simulate_keystrokes("escape");
        assert_eq!(text(&chat, cx), "for the lobby");
        // To another channel: its own (empty) box, the lobby's kept.
        switch_to(&chat, "gaming", cx);
        assert_eq!(text(&chat, cx), "");
        cx.simulate_input("for raids");
        assert_eq!(text(&chat, cx), "for raids");
        // Editing in the lobby when the channel changes: the edit ends and
        // the draft from before it is kept, never sent as a new message.
        switch_to(&chat, "lobby", cx);
        assert_eq!(text(&chat, cx), "for the lobby");
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        switch_to(&chat, "gaming", cx);
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::New);
        assert_eq!(text(&chat, cx), "for raids");
        switch_to(&chat, "lobby", cx);
        assert_eq!(text(&chat, cx), "for the lobby");
        // A finished edit gives the draft back too.
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        cx.simulate_keystrokes("enter");
        finish(&chat, true, cx);
        assert_eq!(text(&chat, cx), "for the lobby");
        assert!(
            sent(&chat, cx)
                .iter()
                .all(|(_, w)| *w == Write::Edit(mine.id))
        );
        // Another server with the same channel ids keeps drafts of its own.
        let server = |index: usize, chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.session.update(cx, |s, cx| {
                    s.move_live_for_test(index);
                    cx.notify();
                })
            });
            cx.run_until_parked();
        };
        server(1, &chat, cx);
        assert_eq!(text(&chat, cx), "");
        cx.simulate_input("for the other lobby");
        server(0, &chat, cx);
        assert_eq!(text(&chat, cx), "for the lobby");
        server(1, &chat, cx);
        assert_eq!(text(&chat, cx), "for the other lobby");
    }

    /// `voice-two-servers`: Study Hall on screen while in voice on Friday
    /// Night Squad, whose channels have the same ids.
    const FNS: &str = "127.0.0.1:44531";
    const STUDY: &str = "203.0.113.10:4443";

    fn view_server(chat: &Entity<Chat>, address: &str, cx: &mut VisualTestContext) {
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| s.view_server(address, cx));
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn two_connected_servers_keep_their_chats_apart(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-two-servers", cx);
        let first = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, _| c.messages.first().map(|m| m.author.clone()))
        };
        assert_eq!(first(cx).as_deref(), Some("wren"));
        cx.simulate_input("half a thought");
        chat.update(cx, |c, cx| {
            c.open_panel(Panel::Pins, cx);
            c.search.update(cx, |f, cx| f.set_value("notes", cx));
            c.lightbox = Some((vec![(10, 0)], 0));
            c.marked = Some(("lobby".into(), 11));
            c.log_cleared = 4;
        });
        view_server(&chat, FNS, cx);
        assert_eq!(first(cx).as_deref(), Some("ana"));
        assert_eq!(text(&chat, cx), "");
        chat.read_with(cx, |c, cx| {
            assert_eq!(c.panel, None);
            assert_eq!(c.search.read(cx).value(), "");
            assert!(c.lightbox.is_none() && c.marked.is_none());
            assert_eq!(c.log_cleared, 0);
        });
        // Members and the log stay open, now the other server's.
        chat.update(cx, |c, cx| c.open_panel(Panel::Log, cx));
        chat.read_with(cx, |c, _| assert_eq!(c.log_seen, 2));
        view_server(&chat, STUDY, cx);
        assert_eq!(text(&chat, cx), "half a thought");
        chat.read_with(cx, |c, _| {
            assert_eq!(c.panel, Some(Panel::Log));
            assert_eq!((c.log_cleared, c.log_seen), (4, 0));
        });
        view_server(&chat, FNS, cx);
        chat.read_with(cx, |c, _| assert_eq!((c.log_cleared, c.log_seen), (0, 2)));
    }

    #[gpui::test]
    fn a_message_goes_to_its_server_whichever_is_viewed(cx: &mut TestAppContext) {
        use invid_core::text::Sending;
        let (chat, cx) = open_in("voice-two-servers", cx);
        let sends = |c: &Chat, address: &str, cx: &App| {
            let live = c.session.read(cx).connection(address).unwrap();
            let sent = live.sent.borrow();
            sent.iter().filter(|k| **k == "post").count()
        };
        cx.simulate_input("one");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("two");
        cx.simulate_keystrokes("enter");
        chat.read_with(cx, |c, cx| {
            // The second waits for the first.
            assert_eq!((sends(c, STUDY, cx), sends(c, FNS, cx)), (1, 0));
        });
        view_server(&chat, FNS, cx);
        assert_eq!(chat.read_with(cx, |c, _| c.pending_count()), 0);
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let nonce = s.posts.borrow()[0].nonce;
                let text = &mut s.fixture_view(STUDY).unwrap().text;
                Arc::make_mut(&mut text.sends).insert(nonce, Sending::Sent(12));
                cx.notify();
            })
        });
        cx.run_until_parked();
        chat.read_with(cx, |c, cx| {
            assert_eq!((sends(c, STUDY, cx), sends(c, FNS, cx)), (2, 0));
        });
    }

    #[gpui::test]
    fn watch_together_is_only_on_the_page_of_the_server_with_voice(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-two-servers", cx);
        // Study Hall has it too, but this person is in no channel there.
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, _| {
                for address in [FNS, STUDY] {
                    let view = s.fixture_view(address).unwrap();
                    view.community.server.features.push("watch".into());
                    view.voice.watch.can_start = true;
                }
            });
            assert!(!c.watch("https://youtu.be/M7lc1UVf-VE", cx));
        });
        view_server(&chat, FNS, cx);
        chat.update(cx, |c, cx| {
            assert!(c.watch("https://youtu.be/M7lc1UVf-VE", cx))
        });
    }

    /// The Delete message asks made so far.
    fn delete_asks(
        chat: &Entity<Chat>,
        cx: &mut VisualTestContext,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<(String, u64)>>> {
        let asks = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = asks.clone();
        cx.update(|_, cx| {
            cx.subscribe(chat, move |_, event: &ChatEvent, _| {
                if let ChatEvent::DeleteMessage { channel, id } = event {
                    log.borrow_mut().push((channel.clone(), *id));
                }
            })
            .detach()
        });
        asks
    }

    fn deleted(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<(String, u64)> {
        chat.read_with(cx, |c, cx| c.session.read(cx).deletes.borrow().clone())
    }

    #[gpui::test]
    fn delete_asks_first_unless_shift_is_held(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let asks = delete_asks(&chat, cx);
        let (channel, id) = chat.read_with(cx, |c, _| {
            let m = c
                .messages
                .iter()
                .rev()
                .find(|m| !m.mine)
                .expect("someone else's");
            (c.shown.clone().unwrap(), m.id)
        });
        chat.update(cx, |c, cx| c.delete(id, false, cx));
        assert_eq!(*asks.borrow(), [(channel.clone(), id)]);
        assert!(deleted(&chat, cx).is_empty());
        chat.update(cx, |c, cx| c.delete(id, true, cx));
        assert_eq!(asks.borrow().len(), 1);
        assert_eq!(deleted(&chat, cx), [(channel, id)]);
    }

    #[gpui::test]
    fn an_edit_emptied_offers_to_delete_the_message(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let asks = delete_asks(&chat, cx);
        cx.simulate_input("half typed");
        let mine = chat.read_with(cx, |c, _| {
            c.messages
                .iter()
                .rev()
                .find(|m| m.mine && matches!(&m.content, Content::Text { verified: true, body, .. } if !body.is_empty()))
                .cloned()
                .expect("a message of one's own")
        });
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        chat.update(cx, |c, cx| {
            c.composer.update(cx, |f, cx| f.set_value("  ", cx))
        });
        cx.simulate_keystrokes("enter");
        let channel = chat.read_with(cx, |c, _| c.shown.clone().unwrap());
        assert_eq!(*asks.borrow(), [(channel, mine.id)]);
        // Nothing is sent or deleted yet; the edit ends with the draft back.
        assert!(sent(&chat, cx).is_empty());
        assert!(deleted(&chat, cx).is_empty());
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::New);
        assert_eq!(text(&chat, cx), "half typed");
    }

    #[gpui::test]
    fn an_edit_emptied_of_a_caption_keeps_the_files(cx: &mut TestAppContext) {
        use super::super::fixtures::{BEN, message};
        let (chat, cx) = open(cx);
        let asks = delete_asks(&chat, cx);
        // A picture of one's own, with a caption.
        let mut picture = message(900, (BEN, "ben"), "look", 0, false);
        picture.content = Content::Text {
            body: "look".into(),
            verified: true,
            attachments: 1,
        };
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                let mut messages = (*text.messages).clone();
                messages.push(picture.clone());
                text.messages = Arc::new(messages);
                cx.notify();
            })
        });
        cx.run_until_parked();
        cx.simulate_input("half typed");
        chat.update_in(cx, |c, window, cx| c.edit(&picture, window, cx));
        chat.update(cx, |c, cx| c.composer.update(cx, |f, cx| f.clear(cx)));
        cx.simulate_keystrokes("enter");
        // The caption goes; deleting the picture is not offered.
        assert!(asks.borrow().is_empty());
        assert_eq!(sent(&chat, cx), [(String::new(), Write::Edit(900))]);
        finish(&chat, true, cx);
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::New);
        assert_eq!(text(&chat, cx), "half typed");
    }

    #[gpui::test]
    fn a_send_on_its_way_is_not_kept_as_the_draft(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("hello there");
        cx.simulate_keystrokes("enter");
        cx.simulate_input(" and more");
        // Off to another channel before the server took it: only what was
        // typed after it is the lobby's draft.
        switch_to(&chat, "gaming", cx);
        switch_to(&chat, "lobby", cx);
        assert_eq!(text(&chat, cx), " and more");
        // Nothing typed after it: no draft at all.
        chat.update(cx, |c, cx| {
            c.composer.update(cx, |f, cx| f.set_value("second", cx))
        });
        cx.simulate_keystrokes("enter");
        switch_to(&chat, "gaming", cx);
        switch_to(&chat, "lobby", cx);
        assert_eq!(text(&chat, cx), "");
    }

    #[gpui::test]
    fn a_box_replaced_while_an_edit_saved_is_left_alone(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let mine = chat.read_with(cx, |c, _| {
            c.messages
                .iter()
                .rev()
                .find(|m| m.mine && matches!(&m.content, Content::Text { verified: true, body, .. } if !body.is_empty()))
                .cloned()
                .expect("a message of one's own")
        });
        cx.simulate_input("draft");
        let set = |value: &str, chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.composer.update(cx, |f, cx| f.set_value(value, cx))
            })
        };
        // Replaced with something new while the edit saved: that stays.
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        set("fixed", &chat, cx);
        cx.simulate_keystrokes("enter");
        set("something new", &chat, cx);
        finish(&chat, true, cx);
        assert_eq!(text(&chat, cx), "something new");
        assert_eq!(chat.read_with(cx, |c, _| c.write), Write::New);
        // The draft from before it is let go, not brought back later.
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        cx.simulate_keystrokes("escape");
        assert_eq!(text(&chat, cx), "something new");
        // Emptied while it saved: the draft from before comes back.
        set("draft", &chat, cx);
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        set("fixed", &chat, cx);
        cx.simulate_keystrokes("enter");
        set("", &chat, cx);
        finish(&chat, true, cx);
        assert_eq!(text(&chat, cx), "draft");
        // Typed on after it: added to the draft, as before.
        chat.update_in(cx, |c, window, cx| c.edit(&mine, window, cx));
        set("fixed", &chat, cx);
        cx.simulate_keystrokes("enter");
        set("fixed!", &chat, cx);
        finish(&chat, true, cx);
        assert_eq!(text(&chat, cx), "draft!");
    }

    #[test]
    fn one_webhooks_names_are_grouped_apart() {
        use serde_json::json;
        let post = |name: &str| {
            let mut m = super::super::fixtures::message(1, (1 << 52, "Builds"), "x", 0, false);
            m.set_webhook(&json!({"name": name}), &json!([]), Vec::new());
            m
        };
        assert!(same_author(&post("Deploys"), &post("Deploys")));
        assert!(!same_author(&post("Deploys"), &post("Uptime")));
        assert!(!same_author(&post("Deploys"), &post("")));
        let person = |id| super::super::fixtures::message(1, (id, "ana"), "x", 0, false);
        assert!(same_author(&person(1), &person(1)));
        assert!(!same_author(&person(1), &person(2)));
    }

    /// Clicks the start of the element `selector`.
    fn click(selector: &'static str, cx: &mut VisualTestContext) {
        let bounds = (cx.debug_bounds(selector)).unwrap_or_else(|| panic!("no {selector}"));
        let at = gpui::point(bounds.left() + gpui::px(6.), bounds.center().y);
        cx.simulate_click(at, gpui::Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_embeds_title_shows_its_address_before_it_opens(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook-embed", cx);
        frame(cx);
        let title: &'static str = Box::leak(format!("vembed-title-{}", 81 * 16).into_boxed_str());
        click(title, cx);
        let address = "https://github.com/example/overlay/compare/41c0b2a...9f3d1e7";
        chat.read_with(cx, |c, _| assert_eq!(c.leaving.as_deref(), Some(address)));
        assert_eq!(cx.opened_url(), None);
        frame(cx);
        assert!(cx.debug_bounds("vlink-address").is_some());
        click("vlink-open", cx);
        assert_eq!(cx.opened_url().as_deref(), Some(address));
        chat.read_with(cx, |c, _| assert_eq!(c.leaving, None));
    }

    /// Clicks along message `id` until a link in it is taken up.
    fn click_a_link(chat: &Entity<Chat>, id: u64, cx: &mut VisualTestContext) {
        let row = chat.read_with(cx, |c, _| {
            let ix = c.messages.iter().position(|m| m.id == id).unwrap();
            c.list.bounds_for_item(ix + 1).expect("the row is drawn")
        });
        let mut x = row.left() + gpui::px(80.);
        while x < row.right() {
            // The text is the row's last line.
            let at = gpui::point(x, row.bottom() - gpui::px(12.));
            cx.simulate_click(at, gpui::Modifiers::default());
            cx.run_until_parked();
            if cx.opened_url().is_some() || chat.read_with(cx, |c, _| c.leaving.is_some()) {
                return;
            }
            x += gpui::px(8.);
        }
        panic!("no link in message {id}");
    }

    #[gpui::test]
    fn a_masked_link_asks_and_an_address_in_the_text_does_not(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook", cx);
        frame(cx);
        click_a_link(&chat, 81, cx);
        assert_eq!(cx.opened_url(), None);
        chat.update(cx, |c, cx| {
            let asked = c.leaving.take();
            assert_eq!(
                asked.as_deref(),
                Some("https://ci.example.com/runs/412?from=chat")
            );
            cx.notify();
        });
        frame(cx);
        // The same marks in a person's message: the address is in sight.
        click_a_link(&chat, 84, cx);
        chat.read_with(cx, |c, _| assert_eq!(c.leaving, None));
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://ci.example.com/runs/412")
        );
    }

    /// A webhook's message with these embeds and one picture of `size`.
    fn hooked(
        body: &str,
        embeds: serde_json::Value,
        size: (u32, u32),
    ) -> invid_core::text::Message {
        let mut m = super::super::fixtures::message(81, (1 << 52, "Builds"), body, 0, false);
        let picture = invid_core::text::PictureSlot {
            name: "p0".into(),
            id: Some("att_picture".into()),
            mime: "image/png".into(),
            size: Some(size),
        };
        m.set_webhook(
            &serde_json::json!({"name": "Builds"}),
            &embeds,
            vec![picture],
        );
        m
    }

    #[gpui::test]
    fn the_header_says_who_reads_a_channel_with_a_webhook(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook", cx);
        frame(cx);
        assert!(cx.debug_bounds("vseal-webhooks").is_some());
        assert!(cx.debug_bounds("vseal-webhook-key").is_none());
        change(&chat, cx, |v| v.text.webhook_key_changed = true);
        frame(cx);
        assert!(cx.debug_bounds("vseal-webhook-key").is_some());
        change(&chat, cx, |v| {
            v.text.webhook_reads = false;
            v.text.webhook_still_reads = true;
            v.text.webhook_key_changed = false;
        });
        frame(cx);
        assert!(cx.debug_bounds("vseal-webhooks").is_some());
        change(&chat, cx, |v| v.text.webhook_still_reads = false);
        frame(cx);
        assert!(cx.debug_bounds("vseal-webhooks").is_none());
        assert!(cx.debug_bounds("vseal-webhook-key").is_none());
    }

    #[test]
    fn a_message_of_embeds_alone_has_no_text_to_copy() {
        let card = serde_json::json!([{"title": "Done"}]);
        assert!(!has_text(&hooked("", card.clone(), (1, 1))));
        assert!(has_text(&hooked("hi", card, (1, 1))));
        assert!(has_text(&hooked("hi", serde_json::json!([]), (1, 1))));
    }

    #[gpui::test]
    fn an_address_that_hides_something_asks_first(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook", cx);
        let body = "https://evil.example/\u{200b}moc.knab//:sptth";
        change(&chat, cx, |v| {
            v.text.messages = Arc::new(vec![hooked(body, serde_json::json!([]), (1, 1))]);
        });
        frame(cx);
        click_a_link(&chat, 81, cx);
        assert_eq!(cx.opened_url(), None);
        chat.read_with(cx, |c, _| {
            assert_eq!(
                c.leaving.as_deref(),
                Some("https://evil.example/%E2%80%8Bmoc.knab//:sptth")
            );
        });
    }

    #[gpui::test]
    fn a_picture_that_cant_be_shown_is_a_link_or_nothing(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook", cx);
        let embeds = serde_json::json!([{"image": {"url": "https://a.example/p.png", "picture": "p0"},
            "footer": {"text": "CI", "icon_url": "https://a.example/i.png", "icon_picture": "p0"}}]);
        change(&chat, cx, |v| {
            let mut m = hooked("", embeds, (1, 1));
            m.shown_picture = Some(0);
            v.text.messages = Arc::new(vec![m]);
        });
        chat.update(cx, |c, cx| {
            c.pictures.insert((81, picture_index(0)), Picture::Failed);
            cx.notify();
        });
        frame(cx);
        let at = |what: &str| -> &'static str {
            Box::leak(format!("vembed-image{what}-{}", 81 * 16).into_boxed_str())
        };
        assert!(cx.debug_bounds(at("")).is_none());
        assert!(cx.debug_bounds(at("-link")).is_some());
        chat.update(cx, |c, cx| {
            let m = c.messages[0].clone();
            assert!(c.author_picture(&m, cx).is_none());
        });
    }

    #[gpui::test]
    fn the_thinnest_picture_still_has_a_box_to_click(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook", cx);
        let dot = gpui::RenderImage::new([image::Frame::new(image::RgbaImage::new(1, 1))]);
        chat.update(cx, |c, _| {
            let slot = invid_core::text::embed::picture_index(0);
            c.fixture_picture(81, slot, Arc::new(dot));
        });
        let at: &'static str = Box::leak(format!("vembed-image-{}", 81 * 16).into_boxed_str());
        for size in [
            (100_000, 1),
            (1, 100_000),
            (1, 1),
            (0, 7),
            (u32::MAX, u32::MAX),
        ] {
            change(&chat, cx, |v| {
                let embeds = serde_json::json!([{"image": {"url": "https://a.example/p.png", "picture": "p0"}}]);
                v.text.messages = Arc::new(vec![hooked("", embeds, size)]);
            });
            frame(cx);
            let drawn = cx.debug_bounds(at).expect("the picture's box").size;
            let least = gpui::px(16.);
            assert!(
                drawn.width >= least && drawn.height >= least,
                "{size:?}: {drawn:?}"
            );
        }
    }

    #[gpui::test]
    fn a_long_webhook_name_never_hides_its_tag_or_the_words(cx: &mut TestAppContext) {
        use super::super::fixtures::{BEN, message};
        let (chat, cx) = open_in("voice-webhook", cx);
        let name = format!("ana \u{b7} yes, go ahead and send it {}", "w".repeat(45));
        for loaded in [false, true] {
            change(&chat, cx, |v| {
                let mut original = hooked("all green", serde_json::json!([]), (1, 1));
                original.shown_name = Some(name.clone());
                let mut reply = message(90, (BEN, "ben"), "ok", 0, false);
                reply.reply_to = Some(81);
                reply.quote = Some(invid_core::text::Quote {
                    author_id: original.author_id,
                    kind: original.kind,
                    author: name.clone(),
                    words: "all green".into(),
                });
                let first = loaded.then_some(original);
                v.text.messages = Arc::new(first.into_iter().chain([reply]).collect());
            });
            frame(cx);
            let of = |at, cx: &mut VisualTestContext| {
                cx.debug_bounds(at)
                    .unwrap_or_else(|| panic!("no {at}, loaded: {loaded}"))
            };
            let row = of("vreply-90", cx);
            let (name, tag, words) = (
                of("vreply-name-90", cx),
                of("vreply-tag-90", cx),
                of("vreply-words-90", cx),
            );
            assert!(name.right() <= tag.left() && tag.right() <= words.left());
            assert!(words.right() <= row.right() && words.size.width > gpui::px(30.));
        }
    }

    #[gpui::test]
    fn the_link_question_answers_the_keyboard(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook", cx);
        let ask = |cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| c.ask_link("https://a.example/x", cx));
            frame(cx);
        };
        ask(cx);
        assert!(cx.update(crate::ui::layers::escape));
        frame(cx);
        chat.read_with(cx, |c, _| assert_eq!(c.leaving, None));
        assert_eq!(cx.opened_url(), None);
        ask(cx);
        // It takes the keyboard on the next frame, which this window has
        // none of: Shift+Tab gets to its last button.
        cx.update(|window, cx| {
            window.blur(cx);
            window.focus_prev(cx);
        });
        super::super::together::tests::press_enter(cx);
        assert_eq!(cx.opened_url().as_deref(), Some("https://a.example/x"));
        chat.read_with(cx, |c, _| assert_eq!(c.leaving, None));
    }

    #[gpui::test]
    fn a_picture_that_wasnt_delivered_is_a_link_to_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_in("voice-webhook-fields", cx);
        cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(1400.)));
        frame(cx);
        let link: &'static str =
            Box::leak(format!("vembed-image-link-{}", 81 * 16 + 1).into_boxed_str());
        click(link, cx);
        chat.read_with(cx, |c, _| {
            assert_eq!(
                c.leaving.as_deref(),
                Some("https://grafana.example.com/render/6.png")
            );
        });
    }

    #[gpui::test]
    fn a_webhook_has_no_profile_card(cx: &mut TestAppContext) {
        let (_chat, cx) = open_in("voice-webhook", cx);
        frame(cx);
        assert!(cx.debug_bounds("channel-author-80").is_some());
        assert!(cx.debug_bounds("channel-author-81").is_none());
    }

    #[test]
    fn each_part_of_a_long_message_has_a_key_of_its_own() {
        use invid_core::text::markup::MAX_BLOCKS;
        let body: Vec<String> = (0..70)
            .map(|i| {
                if i % 2 == 0 {
                    format!("> q{i}")
                } else {
                    format!("t{i}")
                }
            })
            .collect();
        let parts = lines::formatted(&body.join("\n"), &|_| false);
        assert_eq!(parts.len(), MAX_BLOCKS);
        let mut keys: Vec<u64> = (0..parts.len()).map(|i| text_key(7, i)).collect();
        keys.extend((0..parts.len()).map(|i| text_key(8, i)));
        let unique: std::collections::BTreeSet<_> = keys.iter().collect();
        assert_eq!(unique.len(), keys.len());
        // In reading order across messages.
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        // The parts past the most are the last one, as typed.
        let rest = body[MAX_BLOCKS - 1..].join("\n");
        assert!(
            matches!(&parts[MAX_BLOCKS - 1], lines::Part::Inline { quote: false, runs }
            if runs.len() == 1 && runs[0].1 == [lines::Piece::Text(rest.clone())])
        );
    }

    #[gpui::test]
    fn the_server_log_open_counts_nothing_new(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        chat.update(cx, |c, cx| c.open_panel(Panel::Log, cx));
        let entry = invid_core::moderation::LogEntry {
            seq: 1_000,
            at: 0,
            kind: invid_core::moderation::LogKind::People,
            icon: "person_add",
            who: None,
            text: "cara connected".into(),
        };
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                std::sync::Arc::make_mut(&mut view.board.log.entries).push_back(entry);
                cx.notify();
            })
        });
        cx.run_until_parked();
        // Seen while open, so closing the log leaves nothing counted.
        assert_eq!(chat.read_with(cx, |c, _| c.log_seen), 1_000);
    }

    // ---- Link previews -------------------------------------------------------

    fn card(url: &str) -> invid_core::link_preview::Card {
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(64, 36, image::Rgb([20, 120, 200]))
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        invid_core::link_preview::Card {
            url: url.into(),
            title: "Example page".into(),
            description: Some("What it is about.".into()),
            site: Some("Example".into()),
            image: Some(invid_core::link_preview::Thumbnail {
                jpeg: Arc::new(jpeg.into_inner()),
                width: 64,
                height: 36,
            }),
        }
    }

    /// A server with link previews, and links that make cards after
    /// `delay`. Returns the links asked for.
    fn with_previews(
        chat: &Entity<Chat>,
        delay: Duration,
        cx: &mut VisualTestContext,
    ) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let cards =
            ["https://example.com/a", "https://example.com/b"].map(|u| (u.to_owned(), card(u)));
        cx.update(|_, cx| {
            cx.set_global(preview::CardsForTest {
                cards: cards.into_iter().collect(),
                delay,
                asked: asked.clone(),
            })
        });
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, _| {
                let view = s.live_mut().unwrap().view.as_mut().unwrap();
                view.community.server.features.push("link.preview".into());
                view.text.can_attach = true;
            })
        });
        asked
    }

    fn pause(ms: u64, cx: &mut VisualTestContext) {
        cx.executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_link_gets_a_card_once_typing_pauses_and_it_goes_with_the_message(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let asked = with_previews(&chat, Duration::ZERO, cx);
        cx.simulate_input("look https://example.com/a");
        pause(300, cx);
        // Still typing: nothing fetched yet.
        cx.simulate_input(" now");
        pause(300, cx);
        assert!(asked.borrow().is_empty());
        pause(400, cx);
        assert_eq!(*asked.borrow(), ["https://example.com/a"]);
        frame(cx);
        assert!(cx.debug_bounds("vcompose-card").is_some());
        // A second link doesn't take the first one's place.
        cx.simulate_input(" and https://example.com/b");
        pause(700, cx);
        assert_eq!(asked.borrow().len(), 1);
        cx.simulate_keystrokes("enter");
        let sent = posts(&chat, cx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].preview, Some(card("https://example.com/a")));
        // The pending row shows it; the box has none now.
        frame(cx);
        assert!(cx.debug_bounds("vpending-card").is_some());
        assert!(cx.debug_bounds("vcompose-card").is_none());
    }

    #[gpui::test]
    fn the_cross_sends_a_link_without_its_card_until_the_box_is_emptied(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let asked = with_previews(&chat, Duration::ZERO, cx);
        cx.simulate_input("https://example.com/a");
        pause(700, cx);
        frame(cx);
        let cross = cx.debug_bounds("vcompose-preview-remove").expect("the ×");
        cx.simulate_click(cross.center(), gpui::Modifiers::none());
        frame(cx);
        assert!(cx.debug_bounds("vcompose-card").is_none());
        // Typing on: the link stays without one.
        cx.update(|window, cx| {
            let focus = chat.read(cx).composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_input(" ok");
        pause(700, cx);
        frame(cx);
        assert!(cx.debug_bounds("vcompose-card").is_none());
        assert_eq!(asked.borrow().len(), 1);
        cx.simulate_keystrokes("enter");
        assert_eq!(posts(&chat, cx)[0].preview, None);
        // The box emptied: the same link gets its card again.
        cx.simulate_input("https://example.com/a again");
        pause(700, cx);
        frame(cx);
        assert!(cx.debug_bounds("vcompose-card").is_some());
    }

    #[gpui::test]
    fn a_message_sent_before_its_card_waits_two_seconds_at_most(cx: &mut TestAppContext) {
        use crate::outbox::Stage;
        let (chat, cx) = open(cx);
        with_previews(&chat, Duration::from_millis(1500), cx);
        // Sent straight away: the card is asked for and waited for.
        cx.simulate_input("https://example.com/a");
        cx.simulate_keystrokes("enter");
        assert_eq!(text(&chat, cx), "");
        assert!(posts(&chat, cx).is_empty());
        assert_eq!(stages(&chat, cx), [Stage::Queued]);
        rows_match(&chat, cx);
        pause(1500, cx);
        let sent = posts(&chat, cx);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].preview, Some(card("https://example.com/a")));
        heard(
            &chat,
            sent[0].nonce,
            invid_core::text::Sending::Sent(900),
            cx,
        );
        arrives(&chat, 900, "https://example.com/a", cx);
        // A card slower than two seconds: the message goes without it.
        with_previews(&chat, Duration::from_secs(5), cx);
        cx.simulate_input("https://example.com/b");
        cx.simulate_keystrokes("enter");
        pause(1900, cx);
        assert_eq!(posts(&chat, cx).len(), 1);
        pause(200, cx);
        let sent = posts(&chat, cx);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].preview, None);
    }

    fn with_card(chat: &Entity<Chat>, id: u64, mine: bool, cx: &mut VisualTestContext) {
        use super::super::fixtures::{ANA, BEN, message};
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                let text = &mut s.live_mut().unwrap().view.as_mut().unwrap().text;
                let author = if mine { (BEN, "ben") } else { (ANA, "ana") };
                let mut m = message(id, author, "see https://example.com/a", 0, false);
                m.preview = Some(invid_core::text::LinkPreview {
                    url: "https://example.com/a".into(),
                    title: "Example page".into(),
                    description: Some("What it is about.".into()),
                    site: Some("Example".into()),
                    image: Some((1200, 630)),
                });
                Arc::make_mut(&mut text.messages).push(m);
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_received_card_shows_and_the_setting_off_hides_everything(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let asked = with_previews(&chat, Duration::ZERO, cx);
        with_card(&chat, 950, false, cx);
        frame(cx);
        assert!(cx.debug_bounds("vcard").is_some());
        cx.update(|_, cx| crate::link_previews::set(false, cx));
        frame(cx);
        assert!(cx.debug_bounds("vcard").is_none());
        cx.update(|window, cx| {
            let focus = chat.read(cx).composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_input("https://example.com/a");
        pause(700, cx);
        frame(cx);
        assert!(asked.borrow().is_empty());
        assert!(cx.debug_bounds("vcompose-card").is_none());
        cx.simulate_keystrokes("enter");
        assert_eq!(posts(&chat, cx)[0].preview, None);
        cx.update(|_, cx| crate::link_previews::set(true, cx));
        frame(cx);
        assert!(cx.debug_bounds("vcard").is_some());
    }

    #[gpui::test]
    fn an_edit_shows_the_card_and_its_cross_or_the_menu_removes_it(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        with_previews(&chat, Duration::ZERO, cx);
        with_card(&chat, 951, true, cx);
        let m = chat.read_with(cx, |c, _| c.messages.last().cloned().unwrap());
        cx.update(|window, cx| chat.update(cx, |c, cx| c.edit(&m, window, cx)));
        frame(cx);
        assert!(cx.debug_bounds("vcompose-card").is_some());
        let cross = cx.debug_bounds("vcompose-preview-remove").expect("the ×");
        cx.simulate_click(cross.center(), gpui::Modifiers::none());
        frame(cx);
        assert!(cx.debug_bounds("vcompose-card").is_none());
        cx.update(|window, cx| {
            let focus = chat.read(cx).composer.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.simulate_keystrokes("enter");
        let removed = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| {
                c.session.read(cx).previews_removed.borrow().clone()
            })
        };
        assert_eq!(removed(cx), [951]);
        assert_eq!(
            sent(&chat, cx).last().cloned(),
            Some(("see https://example.com/a".into(), Write::Edit(951)))
        );
        // An edit left alone keeps it: a plain edit.
        finish(&chat, true, cx);
        cx.update(|window, cx| chat.update(cx, |c, cx| c.edit(&m, window, cx)));
        cx.simulate_keystrokes("enter");
        assert_eq!(removed(cx), [951]);
        finish(&chat, true, cx);
        // Right-click's Remove preview.
        chat.update(cx, |c, cx| c.remove_preview(&m, cx));
        assert_eq!(removed(cx), [951, 951]);
    }

    // ---- Play on links -------------------------------------------------------

    /// A message from ana with `body`, and a card for `carded` if given.
    fn says(
        chat: &Entity<Chat>,
        id: u64,
        body: &str,
        carded: Option<&str>,
        cx: &mut VisualTestContext,
    ) {
        use super::super::fixtures::{ANA, message};
        change(chat, cx, |v| {
            let mut m = message(id, (ANA, "ana"), body, 0, false);
            m.preview = carded.map(|url| invid_core::text::LinkPreview {
                url: url.into(),
                title: "Somebody plays something".into(),
                description: None,
                site: None,
                image: None,
            });
            v.text.messages = Arc::new(vec![m]);
        });
        frame(cx);
    }

    fn personal(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> bool {
        chat.read_with(cx, |c, cx| c.personal.read(cx).plays().is_some())
    }

    const TWITCH: &str = "https://www.twitch.tv/some_body";
    const VIDEO: &str = "https://youtu.be/M7lc1UVf-VE";

    #[gpui::test]
    fn a_card_for_a_link_that_plays_has_play_and_a_link_without_one_a_row(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (chat, cx) = open(cx);
        let shows = |cx: &mut VisualTestContext| {
            ["vcard", "vplay-row", "vplay"].map(|at| cx.debug_bounds(at).is_some())
        };
        // On the card, inside it.
        says(&chat, 950, TWITCH, Some(TWITCH), cx);
        assert_eq!(shows(cx), [true, false, true]);
        let (card, play) = (
            cx.debug_bounds("vcard").unwrap(),
            cx.debug_bounds("vplay").unwrap(),
        );
        assert!(card.contains(&play.origin) && card.contains(&play.bottom_right()));
        // Without a card: the slim row.
        says(&chat, 951, &format!("live now {TWITCH}"), None, cx);
        assert_eq!(shows(cx), [false, true, true]);
        // A card for a page that doesn't play: the row under it is for the
        // link that does.
        let page = "https://example.com/a";
        says(&chat, 952, &format!("{page} {TWITCH}"), Some(page), cx);
        assert_eq!(shows(cx), [true, true, true]);
        // Nothing that plays, or not where a card's link is looked for.
        says(&chat, 953, page, Some(page), cx);
        assert_eq!(shows(cx), [true, false, false]);
        for body in [
            page.to_owned(),
            format!("`{TWITCH}`"),
            format!("||{TWITCH}||"),
            "no link here.".into(),
        ] {
            says(&chat, 954, &body, None, cx);
            assert_eq!(shows(cx), [false; 3], "{body}");
        }
    }

    #[gpui::test]
    fn neither_play_nor_its_row_shows_with_link_previews_off(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.update(|_, cx| crate::link_previews::set(false, cx));
        for card in [Some(TWITCH), None] {
            says(&chat, 950, TWITCH, card, cx);
            for at in ["vcard", "vplay-row", "vplay"] {
                assert!(cx.debug_bounds(at).is_none(), "{at}");
            }
        }
        cx.update(|_, cx| crate::link_previews::set(true, cx));
        frame(cx);
        assert!(cx.debug_bounds("vplay-row").is_some());
    }

    #[gpui::test]
    fn play_is_for_the_first_link_that_plays(_: &mut TestAppContext) {
        let plays = |body: &str, card: Option<&str>| {
            let mut m = super::super::fixtures::message(1, (1, "ana"), body, 0, false);
            m.preview = card.map(|url| invid_core::text::LinkPreview {
                url: url.into(),
                title: "T".into(),
                description: None,
                site: None,
                image: None,
            });
            preview::playable(&m).map(|media| media.url)
        };
        let both = format!("https://example.com {TWITCH} {VIDEO}");
        assert_eq!(plays(&both, None).as_deref(), Some(TWITCH));
        // The first sent without its card: the card there is keeps Play.
        let full = "https://www.youtube.com/watch?v=M7lc1UVf-VE";
        assert_eq!(plays(&both, Some(VIDEO)).as_deref(), Some(full));
    }

    /// The box of the player in its message, and the web view's place in it.
    #[track_caller]
    fn inline(
        chat: &Entity<Chat>,
        cx: &mut VisualTestContext,
    ) -> (
        gpui::Bounds<gpui::Pixels>,
        Option<gpui::Bounds<gpui::Pixels>>,
    ) {
        let area = chat.read_with(cx, |c, cx| c.personal.read(cx).area_for_test(cx));
        (cx.debug_bounds("vplayer").expect("the player"), area)
    }

    /// Many messages, the player's `link` with a card in the first of
    /// `after` before the newest.
    fn says_among(chat: &Entity<Chat>, link: &str, after: u64, cx: &mut VisualTestContext) {
        use super::super::fixtures::{ANA, message};
        change(chat, cx, |v| {
            let one = |id: u64| {
                let mut m = message(id, (ANA, "ana"), &format!("line {id}"), 0, false);
                if id == PLAYS_IN {
                    m.content = message(id, (ANA, "ana"), link, 0, false).content;
                }
                m
            };
            v.text.messages = Arc::new((PLAYS_IN - 40..=PLAYS_IN + after).map(one).collect());
        });
        frame(cx);
    }

    const PLAYS_IN: u64 = 2000;

    #[gpui::test]
    fn play_plays_in_the_message_and_stop_gives_its_picture_back(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1280., 800.), 1., cx);
        // In no voice channel, on a server without Watch together.
        change(&chat, cx, |v| {
            v.voice.channel = None;
            v.community.server.features.retain(|f| f != "watch");
        });
        says(&chat, 950, VIDEO, Some(VIDEO), cx);
        change(&chat, cx, |v| {
            let m = &mut Arc::make_mut(&mut v.text.messages)[0];
            m.preview.as_mut().unwrap().image = Some((480, 270));
        });
        chat.update(cx, |c, cx| {
            let picture = super::super::scenes::gradient(480, 270).unwrap();
            c.fixture_picture(950, invid_core::text::PREVIEW, picture);
            cx.notify();
        });
        frame(cx);
        // Its picture plays too.
        let picture = cx.debug_bounds("vcard-picture").expect("the picture");
        press("vcard-picture", cx);
        assert!(personal(&chat, cx) && cx.opened_url().is_none());
        let (player, area) = inline(&chat, cx);
        assert!(cx.debug_bounds("vcard-picture").is_none());
        assert_eq!(player, picture);
        assert_eq!(area, Some(player));
        assert!(cx.debug_bounds("vplay").is_none());
        press("vplay-stop", cx);
        assert!(!personal(&chat, cx));
        assert_eq!(cx.debug_bounds("vcard-picture"), Some(picture));
        press("vplay", cx);
        assert!(personal(&chat, cx));
        // Played in another message, it moves there.
        says_among(&chat, TWITCH, 0, cx);
        assert!(!personal(&chat, cx)); // the message has gone
        press("vplay", cx);
        assert!(chat.read_with(cx, |c, cx| c.personal.read(cx).plays_in(PLAYS_IN)));
        // Nothing went to the server.
        assert!(sent(&chat, cx).is_empty());
        assert!(chat.read_with(cx, |c, cx| c.session.read(cx).together.borrow().is_empty()));
    }

    #[gpui::test]
    fn each_service_has_its_players_size(cx: &mut TestAppContext) {
        const ID: &str = "4uLU6hMCjMI75M1A2tKUQC";
        for scale in [0.8, 1., 1.5] {
            let (chat, cx) = open_sized("voice-server", (1800., 900.), scale, cx);
            for (link, width, height) in [
                (VIDEO, 400. * scale, 225. * scale),
                ("https://kick.com/some-body", 400. * scale, 225. * scale),
                // Never under the 400 x 300 Twitch asks for.
                (TWITCH, 534. * scale, (300. * scale).max(300.)),
                // Made for one height.
                ("https://soundcloud.com/a/b", 400. * scale, 166.),
                (
                    &format!("https://open.spotify.com/track/{ID}"),
                    400. * scale,
                    152.,
                ),
                (
                    &format!("https://open.spotify.com/album/{ID}"),
                    400. * scale,
                    352.,
                ),
            ] {
                for card in [Some(link), None] {
                    says(&chat, 950, link, card, cx);
                    press("vplay", cx);
                    let size = inline(&chat, cx).0.size;
                    // The card's edge keeps its width at every scale.
                    let near = |a: gpui::Pixels, b: f32| (a.as_f32() - b).abs() < 2.5;
                    assert!(
                        near(size.width, width) && near(size.height, height),
                        "{link} at {scale}: {size:?}"
                    );
                    press("vplay-stop", cx);
                }
            }
        }
    }

    #[gpui::test]
    fn a_narrow_chat_scales_a_video_down_and_twitch_waits_for_room(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (772., 800.), 1., cx);
        says(&chat, 950, VIDEO, None, cx);
        press("vplay", cx);
        let size = inline(&chat, cx).0.size;
        assert!(size.width < gpui::px(400.));
        assert!((size.width.as_f32() / size.height.as_f32() - 16. / 9.).abs() < 0.02);
        press("vplay-stop", cx);
        says(&chat, 950, TWITCH, None, cx);
        press("vplay", cx);
        frame(cx);
        // Why, in its place, and no web view over the words.
        assert!(cx.debug_bounds("pane-notice").is_some());
        assert_eq!(inline(&chat, cx).1, None);
        cx.simulate_resize(gpui::size(gpui::px(1072.), gpui::px(800.)));
        frame(cx);
        assert!(cx.debug_bounds("pane-notice").is_none());
        let area = inline(&chat, cx).1.expect("room again");
        assert_eq!(area.size, gpui::size(gpui::px(534.), gpui::px(300.)));
        // Low, but as wide: its own size, partly out of sight.
        cx.simulate_resize(gpui::size(gpui::px(1072.), gpui::px(300.)));
        frame(cx);
        assert!(cx.debug_bounds("pane-notice").is_none());
        assert_eq!(inline(&chat, cx).0.size.height, gpui::px(300.));
    }

    #[gpui::test]
    fn twitch_comes_back_as_soon_as_there_is_room_at_a_large_scale(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1100., 1000.), 1.5, cx);
        says(&chat, 950, TWITCH, None, cx);
        press("vplay", cx);
        let plays = |width: f32, cx: &mut VisualTestContext| {
            cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(1000.)));
            frame(cx);
            let (player, area) = inline(&chat, cx);
            assert_eq!(area.is_some(), cx.debug_bounds("pane-notice").is_none());
            // As high as it asks for, also while it waits.
            assert!(player.size.height >= gpui::px(300.), "{player:?}");
            area.is_some()
        };
        // Narrower and wider again: the same widths have room either way.
        let widths = || (0..14).map(|n| 900. + 20. * n as f32);
        let wider: Vec<bool> = widths().map(|w| plays(w, cx)).collect();
        let mut narrower: Vec<bool> = widths().rev().map(|w| plays(w, cx)).collect();
        narrower.reverse();
        assert_eq!(wider, narrower);
        assert!(!wider[0] && wider[13]);
        assert!(wider.is_sorted());
    }

    /// Messages from ana with these bodies, their ids from 1 up.
    fn says_all(chat: &Entity<Chat>, bodies: &[&str], cx: &mut VisualTestContext) {
        use super::super::fixtures::{ANA, message};
        change(chat, cx, |v| {
            let all = (1..).zip(bodies);
            let all = all.map(|(id, body)| message(id, (ANA, "ana"), body, 0, false));
            v.text.messages = Arc::new(all.collect());
        });
        frame(cx);
    }

    fn point_at(at: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
        frame(cx);
    }

    #[gpui::test]
    fn a_code_block_copies_its_code_alone_and_keeps_the_selection(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        let code = "let x = 1; // é";
        says_all(&chat, &[&format!("```rust\n{code}\n```")], cx);
        let copied = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| cx.read_from_clipboard().and_then(|c| c.text()))
        };
        chat.update(cx, |c, _| c.selection.select_all_of(text_key(1, 0)));
        press("vcode-copy", cx);
        assert_eq!(copied(cx).as_deref(), Some(code));
        chat.read_with(cx, |c, _| {
            assert_eq!(c.selection.text().as_deref(), Some(code));
        });
        // A check for a moment, then the button as it was.
        assert!(cx.debug_bounds("copy-done").is_some());
        cx.executor().advance_clock(Duration::from_millis(1400));
        frame(cx);
        assert!(cx.debug_bounds("copy-done").is_some());
        cx.executor().advance_clock(Duration::from_millis(200));
        frame(cx);
        assert!(cx.debug_bounds("copy-done").is_none());
        // Tab reaches it with nothing pointed at, and Enter copies.
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
        cx.simulate_keystrokes("shift");
        let reached = (0..60).any(|_| {
            cx.update(|window, cx| window.focus_next(cx));
            frame(cx);
            cx.debug_bounds("vcode-copy-focused").is_some()
        });
        assert!(reached);
        cx.simulate_keystrokes("enter");
        cx.simulate_event(gpui::KeyUpEvent {
            keystroke: gpui::Keystroke::parse("enter").unwrap(),
        });
        assert_eq!(copied(cx).as_deref(), Some(code));
    }

    /// A scene with the window's menus over the chat.
    fn open_with_menus<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Chat>, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        let mut chat = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session(state, cx);
            let made = cx.new(|cx| Chat::new(session, window, cx));
            chat = Some(made.clone());
            Host(made)
        });
        cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(700.)));
        frame(cx);
        (chat.unwrap(), cx)
    }

    /// What the message box shows.
    fn box_shows(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> String {
        chat.read_with(cx, |c, cx| c.composer.read(cx).buffer().display())
    }

    /// Ana is Captain here, and Raiders can be mentioned.
    fn with_names(chat: &Entity<Chat>, cx: &mut VisualTestContext) {
        change(chat, cx, |v| {
            for m in Arc::make_mut(&mut v.members) {
                if m.username == "ana" {
                    m.nickname = Some("Captain Ana".into());
                }
            }
            v.community.roles.push(invid_core::community::Role {
                id: "raid".into(),
                name: "Raiders".into(),
                colour: None,
                position: 1,
                permissions: Vec::new(),
                mentionable: true,
                hoist: false,
            });
        });
    }

    #[gpui::test]
    fn a_picked_mention_shows_as_the_name_and_goes_as_the_id(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        with_names(&chat, cx);
        cx.simulate_input("hi @capt");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("and @raid");
        cx.simulate_keystrokes("enter");
        cx.simulate_input("and @her");
        cx.simulate_keystrokes("enter");
        assert_eq!(
            box_shows(&chat, cx),
            "hi @Captain Ana and @Raiders and @here "
        );
        let body = "hi <@1> and <@&raid> and @here";
        assert_eq!(text(&chat, cx), format!("{body} "));
        chat.read_with(cx, |c, cx| {
            let field = c.composer.read(cx);
            let tinted = (field.styles().iter())
                .filter(|(_, s)| s.background == Some(style::mention_tint()))
                .map(|(r, _)| &field.value()[r.clone()]);
            assert_eq!(tinted.collect::<Vec<_>>(), ["<@1>", "<@&raid>", "@here"]);
        });
        cx.simulate_keystrokes("enter");
        assert_eq!(posts(&chat, cx)[0].body, body);
        // Backspace after the picker's space takes the mention whole.
        cx.simulate_input("@capt");
        cx.simulate_keystrokes("enter backspace");
        assert_eq!(box_shows(&chat, cx), "@Captain Ana");
        cx.simulate_keystrokes("backspace");
        assert_eq!(text(&chat, cx), "");
    }

    #[gpui::test]
    fn a_name_typed_and_not_picked_is_the_text_it_looks_like(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("@ana");
        cx.simulate_keystrokes("escape");
        chat.read_with(cx, |c, cx| {
            assert!(c.composer.read(cx).styles().is_empty());
        });
        cx.simulate_keystrokes("backspace");
        assert_eq!(text(&chat, cx), "@an");
        cx.simulate_input("a");
        cx.simulate_keystrokes("escape enter");
        assert_eq!(posts(&chat, cx)[0].body, "@ana");
    }

    #[gpui::test]
    fn an_edited_message_shows_its_mentions_as_names(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        with_names(&chat, cx);
        chat.update(cx, |c, cx| {
            let messages = Arc::make_mut(&mut c.messages);
            let mine = messages.iter_mut().rev().find(|m| m.mine).unwrap();
            mine.content = Content::Text {
                body: "ask <@1> or <@987>".into(),
                verified: true,
                attachments: 0,
            };
            cx.notify();
        });
        cx.simulate_keystrokes("up");
        // Someone the server doesn't know, as the message shows them.
        assert_eq!(box_shows(&chat, cx), "ask @Captain Ana or @unknown");
        // A new nickname shows at once.
        change(&chat, cx, |v| {
            Arc::make_mut(&mut v.members)[0].nickname = Some("Wren".into());
        });
        assert_eq!(box_shows(&chat, cx), "ask @Wren or @unknown");
        cx.simulate_input("!");
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(&chat, cx)[0].0, "ask <@1> or <@987>!");
    }

    /// Points at the person's mention numbered `n` in message `id`'s first
    /// part, and gives where that is.
    fn mention_at(
        chat: &Entity<Chat>,
        id: u64,
        n: usize,
        cx: &mut VisualTestContext,
    ) -> Option<gpui::Point<gpui::Pixels>> {
        let row = chat.read_with(cx, |c, _| {
            let ix = c.messages.iter().position(|m| m.id == id).unwrap();
            c.list.bounds_for_item(ix + 1).expect("the row is drawn")
        });
        let step = gpui::px(5.);
        let mut y = row.top() + step;
        while y < row.bottom() {
            let mut x = row.left();
            while x < row.right() {
                let at = gpui::point(x, y);
                cx.simulate_mouse_move(at, None, gpui::Modifiers::none());
                if chat.read_with(cx, |c, _| c.selection.over(text_key(id, 0))) == Some(n) {
                    // Well inside it.
                    let at = at + gpui::point(step, step);
                    point_at(at, cx);
                    return Some(at);
                }
                x += step;
            }
            y += step;
        }
        None
    }

    fn card_open(id: u64, n: usize, cx: &mut VisualTestContext) -> bool {
        let opener = format!("profile-card-channel-mention-{}-{n}", text_key(id, 0));
        cx.update(|_, cx| crate::ui::context_menu::opened(&opener, cx))
    }

    #[gpui::test]
    fn a_mention_in_a_message_opens_that_persons_card(cx: &mut TestAppContext) {
        let (chat, cx) = open_with_menus("voice-server", cx);
        with_names(&chat, cx);
        // Ben is this device's own person.
        says_all(
            &chat,
            &["yo <@1> and <@2>", "<@&raid> @everyone <@987> `<@1>`"],
            cx,
        );
        let click = |at, cx: &mut VisualTestContext| {
            cx.simulate_click(at, gpui::Modifiers::none());
            frame(cx);
        };
        let ana = mention_at(&chat, 1, 0, cx).unwrap();
        click(ana, cx);
        assert!(card_open(1, 0, cx));
        chat.update(cx, |c, cx| {
            assert!(c.selection.is_empty());
            let card = c.mentioned(1, cx).unwrap();
            assert_eq!((card.id, card.name.as_str()), (1, "ana"));
            assert_eq!(card.nickname.as_deref(), Some("Captain Ana"));
            assert!(card.status.is_some());
        });
        // Again closes it, as on an author's name. The card covers what is
        // right of and under the pointer.
        let beside = gpui::point(gpui::px(3.), gpui::px(3.));
        click(ana - beside, cx);
        assert!(!card_open(1, 0, cx));
        let me = mention_at(&chat, 1, 1, cx).unwrap();
        click(me, cx);
        assert!(card_open(1, 1, cx) && !card_open(1, 0, cx));
        click(me - beside, cx);
        assert!(!card_open(1, 1, cx));
        // A role, everyone, someone unknown and code: nothing to open.
        assert_eq!(mention_at(&chat, 2, 0, cx), None);
        chat.update(cx, |c, cx| assert!(c.mentioned(987, cx).is_none()));
    }

    #[gpui::test]
    fn a_mentions_card_is_of_the_person_on_the_server_on_screen(cx: &mut TestAppContext) {
        let (chat, cx) = open_with_menus("voice-two-servers", cx);
        let nick = |address: &str, name: &str, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.session.update(cx, |s, cx| {
                    let view = s.fixture_view(address).unwrap();
                    let members = Arc::make_mut(&mut view.members);
                    members.iter_mut().find(|m| m.id == 1).unwrap().nickname = Some(name.into());
                    cx.notify();
                })
            });
        };
        nick(STUDY, "Scholar", cx);
        nick(FNS, "Captain", cx);
        for (address, name) in [(STUDY, "Scholar"), (FNS, "Captain")] {
            view_server(&chat, address, cx);
            let card = chat.update(cx, |c, cx| c.mentioned(1, cx)).unwrap();
            assert_eq!(card.nickname.as_deref(), Some(name));
            cx.update(|window, cx| window.focus(&chat.read(cx).composer.focus_handle(cx), cx));
            cx.simulate_input("<@1>");
            assert_eq!(box_shows(&chat, cx), format!("@{name}"));
        }
        // The box of the server gone back to, with its own names.
        view_server(&chat, STUDY, cx);
        assert_eq!(box_shows(&chat, cx), "@Scholar");
    }

    #[gpui::test]
    fn text_is_selected_across_a_mention_and_from_inside_one(cx: &mut TestAppContext) {
        let (chat, cx) = open_with_menus("voice-server", cx);
        says_all(&chat, &["one one <@1> two"], cx);
        let ana = mention_at(&chat, 1, 0, cx).unwrap();
        let none = gpui::Modifiers::none();
        let drag = |from: f32, to: f32, cx: &mut VisualTestContext| {
            let at = |dx: f32| ana + gpui::point(gpui::px(dx), gpui::px(0.));
            cx.simulate_mouse_down(at(from), MouseButton::Left, none);
            frame(cx);
            cx.simulate_mouse_move(at(to), MouseButton::Left, none);
            frame(cx);
            cx.simulate_mouse_up(at(to), MouseButton::Left, none);
            frame(cx);
            chat.read_with(cx, |c, _| c.selection.text())
        };
        // From inside "one one" to past the end: what is before the
        // mention, it and what is after it.
        let across = drag(-25., 200., cx).unwrap();
        let (before, after) = across.split_once("@ana").unwrap();
        assert!("one one ".ends_with(before) && before.len() > 1, "{across}");
        assert_eq!(after, " two");
        // From one end of the name to the other is a drag, not a click.
        assert!(drag(0., 15., cx).is_some());
        assert!(!card_open(1, 0, cx));
        assert!(drag(0., 200., cx).unwrap().ends_with(" two"));
        // And a click after all that is one.
        cx.simulate_click(ana, none);
        frame(cx);
        assert!(card_open(1, 0, cx));
    }

    #[gpui::test]
    fn the_message_buttons_stand_clear_of_a_code_block(cx: &mut TestAppContext) {
        for scale in [0.8, 1., 1.5] {
            let (chat, cx) = open_sized("voice-server", (1300., 900.), scale, cx);
            let mut bodies = vec!["a line"; 40];
            bodies[9] = "```\ncode\n```";
            says_all(&chat, &bodies, cx);
            let hovered = |id: u64, cx: &mut VisualTestContext| {
                chat.read_with(cx, |c, _| c.hovered.contains(&id))
            };
            let later = |cx: &mut VisualTestContext| {
                cx.executor().advance_clock(Duration::from_millis(400));
                frame(cx);
            };
            let show = |item: usize, cx: &mut VisualTestContext| {
                chat.update(cx, |c, cx| c.scroll_to_for_test(item, 0., cx));
                frame(cx);
            };
            // Message 10, item 10, with rows above it.
            show(5, cx);
            let copy = cx.debug_bounds("vcode-copy").expect("the block's button");
            point_at(copy.center(), cx);
            assert!(hovered(10, cx));
            let bar = cx.debug_bounds("message-actions").expect("the toolbar");
            assert!(bar.bottom() <= copy.top(), "{bar:?} {copy:?} at {scale}");
            // Over the row above, the toolbar keeps the pointer.
            let on_bar = gpui::point(bar.left() + gpui::px(2.), bar.top() + gpui::px(2.));
            point_at(on_bar, cx);
            later(cx);
            assert!(hovered(10, cx));
            assert_eq!(cx.debug_bounds("message-actions"), Some(bar));
            // The wheel still scrolls the messages under it.
            let before = chat.read_with(cx, |c, _| c.list.logical_scroll_top());
            cx.simulate_event(gpui::ScrollEvent {
                position: on_bar,
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-5.))),
                ..Default::default()
            });
            let after = chat.read_with(cx, |c, _| c.list.logical_scroll_top());
            assert_ne!(
                (before.item_ix, before.offset_in_item),
                (after.item_ix, after.offset_in_item)
            );
            show(5, cx);
            // Back on the row, then off it beside the toolbar.
            point_at(copy.center(), cx);
            later(cx);
            assert!(hovered(10, cx));
            point_at(gpui::point(bar.left() - gpui::px(60.), bar.top()), cx);
            assert!(hovered(9, cx));
            // An ordinary row's toolbar is half over the row above.
            let bar = cx.debug_bounds("message-actions").expect("the toolbar");
            assert!((bar.size.height.as_f32() - 34. * scale).abs() < 2.);
            // The list's first row: whole, and beside the button.
            show(10, cx);
            let copy = cx.debug_bounds("vcode-copy").expect("the block's button");
            point_at(copy.center(), cx);
            assert!(hovered(10, cx));
            let bar = cx.debug_bounds("message-actions").expect("the toolbar");
            let list = cx.update(|_, cx| chat.read(cx).list.viewport_bounds());
            assert!(bar.top() >= list.top(), "{bar:?} {list:?} at {scale}");
            assert!(bar.right() <= copy.left(), "{bar:?} {copy:?} at {scale}");
        }
    }

    #[gpui::test]
    fn message_buttons_scrolled_out_cover_nothing(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says_among(&chat, VIDEO, 60, cx);
        let scroll = |offset: f32, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.list.scroll_to(gpui::ListOffset {
                    item_ix: 41,
                    offset_in_item: gpui::px(offset),
                });
                cx.notify();
            });
            frame(cx);
        };
        scroll(0., cx);
        press("vplay", cx);
        let list = cx.update(|_, cx| chat.read(cx).list.viewport_bounds());
        // The buttons of its message, which end where the list does.
        let buttons = |cx: &mut VisualTestContext| {
            cx.simulate_mouse_move(
                gpui::point(list.center().x, list.top() + gpui::px(3.)),
                None,
                gpui::Modifiers::none(),
            );
            frame(cx);
            assert!(chat.read_with(cx, |c, _| {
                c.messages.iter().any(|m| c.hovered.contains(&m.id))
            }));
            cx.update(|window, cx| {
                let covers = crate::ui::cover::covers(window.window_handle().window_id(), cx);
                assert!(
                    covers.iter().all(|c| c.seen.top() >= list.top()),
                    "{covers:?}"
                );
                let few = covers.iter().filter(|c| c.bounds.top() < list.center().y);
                few.copied().collect::<Vec<_>>()
            })
        };
        let whole = buttons(cx);
        assert_eq!(whole.len(), 1);
        // Partly out of sight above, then all of it.
        let top = whole[0].bounds.top() - list.top();
        scroll(f32::from(top) + 10., cx);
        let part = buttons(cx);
        assert_eq!(part.len(), 1);
        assert_eq!(part[0].bounds.size, whole[0].bounds.size);
        assert_eq!(part[0].seen.top(), list.top());
        assert_eq!(part[0].seen.bottom(), part[0].bounds.bottom());
        scroll(100., cx);
        assert_eq!(buttons(cx), []);
    }

    #[gpui::test]
    fn scrolled_away_it_plays_on_with_a_bar_to_go_back(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says_among(&chat, VIDEO, 60, cx);
        let bar = |cx: &mut VisualTestContext| cx.debug_bounds("vplayer-bar").is_some();
        let scroll = |to: gpui::ListOffset, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.list.scroll_to(to);
                cx.notify();
            });
            frame(cx);
        };
        let at = |item: usize, offset: f32| gpui::ListOffset {
            item_ix: item,
            offset_in_item: gpui::px(offset),
        };
        // Its message is item 41.
        scroll(at(38, 0.), cx);
        press("vplay", cx);
        let (player, area) = inline(&chat, cx);
        assert_eq!(area, Some(player));
        assert_eq!(seen(&chat, cx), player);
        assert!(!bar(cx));
        // Half of it scrolled out above: only the rest shows.
        scroll(at(41, 150.), cx);
        let list = cx.update(|_, cx| chat.read(cx).list.viewport_bounds());
        let (player, area) = inline(&chat, cx);
        assert_eq!(area, Some(player));
        assert!(player.top() < list.top() && player.bottom() > list.top());
        let part = seen(&chat, cx);
        assert_eq!((part.top(), part.bottom()), (list.top(), player.bottom()));
        assert!(!bar(cx));
        // Far away its message isn't even laid out.
        let given = told_personal(&chat, cx);
        for to in [at(90, 0.), at(1, 0.)] {
            scroll(to, cx);
            assert!(bar(cx) && personal(&chat, cx));
            assert!(cx.debug_bounds("vplayer").is_none());
            assert!(chat.read_with(cx, |c, cx| c.personal.read(cx).area_for_test(cx).is_none()));
            press("vplayer-bar-jump", cx);
            assert!(!bar(cx));
            assert!(inline(&chat, cx).1.is_some());
        }
        // The player was told nothing of all this.
        assert_eq!(told_personal(&chat, cx), given);
        scroll(at(90, 0.), cx);
        let row = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| chat.read(cx).list.max_offset_for_scrollbar().y)
        };
        let before = row(cx);
        press("vplayer-bar-stop", cx);
        assert!(!personal(&chat, cx) && !bar(cx));
        // Its row, though out of sight, is as low as it was.
        assert!(row(cx) < before, "{before:?}");
        scroll(at(38, 0.), cx);
        assert!(cx.debug_bounds("vplay").is_some());
    }

    /// The part of the player in sight.
    fn seen(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
        chat.read_with(cx, |c, cx| c.personal.read(cx).seen_for_test())
    }

    fn told_personal(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<invid_watch::Command> {
        chat.read_with(cx, |c, cx| c.personal.read(cx).told_for_test())
    }

    #[gpui::test]
    fn what_the_chat_draws_over_the_player_stays_free_of_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says_among(&chat, VIDEO, 60, cx);
        chat.update(cx, |c, cx| {
            c.list.scroll_to(gpui::ListOffset {
                item_ix: 38,
                offset_in_item: gpui::px(0.),
            });
            cx.notify();
        });
        frame(cx);
        press("vplay", cx);
        // "Jump to present" is there; then the `@` picker too, a toast, and
        // the tooltip of Stop, under the player.
        let covers = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let covers = crate::ui::cover::covers(window.window_handle().window_id(), cx);
                covers.iter().map(|c| c.bounds).collect::<Vec<_>>()
            })
        };
        // The message's tools may show too.
        let before = covers(cx).len();
        assert!(before > 0);
        // As round as it is drawn: the pill's ends are half circles.
        cx.update(|window, cx| {
            let covers = crate::ui::cover::covers(window.window_handle().window_id(), cx);
            let round = |c: &crate::ui::cover::Cover| c.radius == c.bounds.size.height / 2.;
            assert_eq!(covers.iter().filter(|c| round(c)).count(), 1, "{covers:?}");
        });
        chat.update(cx, |c, cx| {
            c.picker = Some((vec![Pick::plain("ana".into(), "@ana".into())], 0));
            cx.notify();
        });
        frame(cx);
        assert_eq!(covers(cx).len(), before + 1);
        cx.update(|_, cx| toast::show(Toast::info("Something", "to say"), cx));
        frame(cx);
        let three = covers(cx);
        assert_eq!(three.len(), before + 2);
        // As large as what is drawn, at the top right.
        let toast = three.last().unwrap();
        assert!(toast.right() > gpui::px(950.) && toast.size.height > gpui::px(30.));
        let stop = cx.debug_bounds("vplay-stop").unwrap();
        cx.simulate_mouse_move(stop.center(), None, gpui::Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        frame(cx);
        // The tools of its message are there under the mouse; the tooltip
        // is the last to be drawn.
        let tip = *covers(cx).last().unwrap();
        assert!(tip != three[before + 1] && tip.size.height < gpui::px(40.));
        assert!(tip.top() >= stop.top(), "{tip:?} {stop:?}");
        // Another window's are its own.
        let window = cx.update(|window, _| window.window_handle().window_id());
        let count = covers(cx).len();
        let other = cx.add_window(|_, _| gpui::Empty);
        let _ = other.update(cx, |_, window, cx| crate::ui::cover::new_frame(window, cx));
        cx.update(|_, cx| assert_eq!(crate::ui::cover::covers(window, cx).len(), count));
    }

    #[gpui::test]
    fn the_player_shows_only_where_the_last_frame_painted_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says(&chat, 950, VIDEO, None, cx);
        press("vplay", cx);
        let area = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| c.personal.read(cx).area_for_test(cx))
        };
        assert!(area(cx).is_some());
        // The window draws a frame that has the chat no more, as with the
        // messages or "No channels yet" in its place.
        cx.update(|window, cx| super::super::player::new_frame(window, cx));
        assert_eq!(area(cx), None);
        frame(cx);
        assert!(area(cx).is_some());
        // Another window's frames are no matter, such as the update card's.
        let other = cx.add_window(|_, _| gpui::Empty);
        let _ = other.update(cx, |_, window, cx| {
            super::super::player::new_frame(window, cx)
        });
        assert!(area(cx).is_some());
        // The server can't be reached: the chat draws nothing.
        chat.update(cx, |c, cx| {
            c.session.update(cx, |s, cx| {
                s.live_mut().unwrap().phase = Some(model::Phase::Reconnecting(Default::default()));
                cx.notify();
            })
        });
        frame(cx);
        assert!(personal(&chat, cx));
        assert_eq!(area(cx), None);
    }

    #[gpui::test]
    fn the_player_goes_with_its_message_or_its_link(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        let start = |cx: &mut VisualTestContext| {
            says(&chat, 950, VIDEO, Some(VIDEO), cx);
            press("vplay", cx);
            assert!(personal(&chat, cx));
        };
        // Its card taken off: it plays on, in the slim row.
        start(cx);
        says(&chat, 950, VIDEO, None, cx);
        assert!(personal(&chat, cx) && cx.debug_bounds("vplayer").is_some());
        press("vplay-stop", cx);
        // Edited to another link, deleted, or out of what is loaded with
        // nothing before it.
        for body in [Some(TWITCH), None] {
            start(cx);
            match body {
                Some(body) => says(&chat, 950, body, None, cx),
                None => change(&chat, cx, |v| {
                    Arc::make_mut(&mut v.text.messages)[0].content = Content::Deleted;
                    Arc::make_mut(&mut v.text.messages)[0].preview = None;
                }),
            }
            assert!(!personal(&chat, cx));
        }
        start(cx);
        says(&chat, 951, "newer", None, cx);
        assert!(!personal(&chat, cx));
        // Further back than what is loaded: it plays on, and there is
        // nowhere to jump to.
        start(cx);
        change(&chat, cx, |v| v.text.has_before = true);
        says(&chat, 951, "newer", None, cx);
        assert!(personal(&chat, cx));
        assert!(cx.debug_bounds("vplayer-bar").is_some());
        assert!(cx.debug_bounds("vplayer-bar-jump").is_none());
        // At once, whatever is on screen.
        cx.update(|_, cx| crate::link_previews::set(false, cx));
        cx.run_until_parked();
        assert!(!personal(&chat, cx));
        frame(cx);
        cx.update(|_, cx| crate::link_previews::set(true, cx));
    }

    #[gpui::test]
    fn the_player_fills_the_window_and_leaves_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says(&chat, 950, TWITCH, None, cx);
        press("vplay", cx);
        let full =
            |cx: &mut VisualTestContext| chat.read_with(cx, |c, cx| c.personal.read(cx).full());
        let area = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| c.personal.read(cx).area_for_test(cx).unwrap())
        };
        let (before, given) = (area(cx), told_personal(&chat, cx));
        press("personal-full", cx);
        assert!(full(cx) && cx.debug_bounds("vbox").is_none());
        // Its message isn't drawn meanwhile, so nothing else measures it.
        assert!(cx.debug_bounds("vplayer").is_none());
        assert!(area(cx).size.height > before.size.height);
        assert!(area(cx).size.width > gpui::px(900.));
        // Its own layer doesn't hide the player.
        cx.update(|window, cx| {
            let personal = chat.read(cx).personal.read(cx);
            assert!(!crate::ui::layers::others_open(
                window,
                cx,
                personal.layer_for_test()
            ));
        });
        cx.update(|window, cx| assert!(crate::ui::layers::escape(window, cx)));
        frame(cx);
        assert!(!full(cx) && cx.debug_bounds("vbox").is_some());
        assert_eq!(area(cx), before);
        press("personal-full", cx);
        press("personal-full", cx);
        assert!(!full(cx));
        assert_eq!(told_personal(&chat, cx), given);
        // Closed while full, as to the tray, it takes full screen with it.
        press("personal-full", cx);
        cx.update(|_, cx| cx.set_global(crate::state::ClosedToTray));
        frame(cx);
        assert!(!full(cx) && !personal(&chat, cx));
        cx.update(|window, cx| {
            assert!(!window.is_fullscreen());
            assert!(!crate::ui::layers::any_open(window, cx));
        });
    }

    #[gpui::test]
    fn a_spotify_preview_opens_whole_in_spotify(cx: &mut TestAppContext) {
        let link = "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC";
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says(&chat, 950, link, Some(link), cx);
        assert!(cx.debug_bounds("personal-open").is_none());
        press("vplay", cx);
        press("personal-open", cx);
        assert_eq!(cx.opened_url().as_deref(), Some(link));
        assert!(personal(&chat, cx));
    }

    #[gpui::test]
    fn a_youtube_video_out_of_sight_is_paused_and_stays_so(cx: &mut TestAppContext) {
        for (link, stops) in [(VIDEO, true), (TWITCH, false)] {
            let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
            says_among(&chat, link, 60, cx);
            let scroll = |item: usize, cx: &mut VisualTestContext| {
                chat.update(cx, |c, cx| c.scroll_to_for_test(item, 0., cx));
                frame(cx);
            };
            let later = |ms: u64, cx: &mut VisualTestContext| {
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(ms));
                frame(cx);
            };
            let hear = |event: invid_watch::Event, cx: &mut VisualTestContext| {
                chat.update(cx, |c, cx| {
                    c.personal
                        .update(cx, |p, cx| super::super::player::Owner::heard(p, event, cx))
                })
            };
            let bar = |cx: &mut VisualTestContext| {
                chat.read_with(cx, |c, cx| {
                    c.personal.read(cx).out_of_sight().map(|(s, _)| s)
                })
            };
            let paused = |cx: &mut VisualTestContext| {
                let told = told_personal(&chat, cx);
                told.iter()
                    .filter(|c| matches!(c, invid_watch::Command::Pause(_)))
                    .count()
            };
            scroll(38, cx);
            press("vplay", cx);
            hear(invid_watch::Event::Loaded, cx);
            hear(invid_watch::Event::Ready, cx);
            // In sight, and under a menu, it plays.
            later(5_000, cx);
            assert_eq!(paused(cx), 0);
            // Past and back at once: no pause.
            scroll(90, cx);
            later(500, cx);
            assert_eq!(bar(cx), Some("Playing"));
            scroll(38, cx);
            later(5_000, cx);
            assert_eq!(paused(cx), 0);
            scroll(90, cx);
            later(1_500, cx);
            assert_eq!(paused(cx), stops as usize, "{link}");
            assert_eq!(bar(cx), Some(if stops { "Paused" } else { "Playing" }));
            assert!(cx.debug_bounds("vplayer-bar-jump").is_some());
            // A last report from before is no matter; one that it does
            // play there after all is.
            let report = |playing| invid_watch::Event::Time {
                ms: 5_000,
                playing,
                buffering: false,
                duration: 60_000,
            };
            if stops {
                hear(report(true), cx);
                assert_eq!(bar(cx), Some("Paused"));
                chat.update(cx, |c, cx| {
                    c.personal.update(cx, |p, _| p.settle_for_test())
                });
                hear(report(true), cx);
                later(1_500, cx);
                assert_eq!((paused(cx), bar(cx)), (2, Some("Paused")));
                chat.update(cx, |c, cx| {
                    c.personal.update(cx, |p, _| p.settle_for_test())
                });
                hear(report(false), cx);
                later(1_500, cx);
                assert_eq!(paused(cx), 2);
            }
            let given = paused(cx);
            // Back in sight, it is the person's to play.
            press("vplayer-bar-jump", cx);
            later(5_000, cx);
            let told = told_personal(&chat, cx);
            assert!(
                !told
                    .iter()
                    .any(|c| matches!(c, invid_watch::Command::Play(_)))
            );
            hear(invid_watch::Event::UserPlay(0), cx);
            later(5_000, cx);
            assert_eq!(paused(cx), given);
            // Another screen in the chat's place, which draws no message.
            cx.update(|window, cx| super::super::player::new_frame(window, cx));
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(1_500));
            cx.run_until_parked();
            assert_eq!(paused(cx), given + stops as usize);
        }
    }

    #[gpui::test]
    fn an_error_out_of_the_players_place_is_no_pause(cx: &mut TestAppContext) {
        use invid_watch::{Command, Event};
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        says(&chat, 950, VIDEO, None, cx);
        press("vplay", cx);
        let hear = |event: Event, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.personal
                    .update(cx, |p, cx| super::super::player::Owner::heard(p, event, cx))
            });
            frame(cx);
        };
        hear(Event::Loaded, cx);
        hear(Event::Ready, cx);
        hear(Event::Error("unreachable".into()), cx);
        // The notice is there instead, frame after frame.
        for _ in 0..5 {
            cx.update(|window, cx| super::super::player::new_frame(window, cx));
            frame(cx);
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        }
        press("personal-retry", cx);
        let told = told_personal(&chat, cx);
        assert!(!told.iter().any(|c| matches!(c, Command::Pause(_))));
        assert!(matches!(told.last(), Some(Command::Load(load)) if load.playing));
    }

    #[gpui::test]
    fn with_the_chat_hidden_the_player_can_still_be_stopped(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-share", (940., 600.), 1., cx);
        says(&chat, 950, TWITCH, None, cx);
        chat.update(cx, |c, cx| {
            let media = invid_core::watch::parse(TWITCH).unwrap();
            c.personal.update(cx, |p, cx| p.play(media, None, 950, cx));
            c.panes.update(cx, |p, cx| p.choose_chat(false, cx));
        });
        frame(cx);
        assert!(personal(&chat, cx));
        assert!(hidden(&chat, cx));
        let bar = cx.debug_bounds("vplayer-bar").expect("its bar");
        assert!(bar.bottom() <= gpui::px(600.));
        // Under what is shown instead, which stay where they can be used.
        let full = cx.debug_bounds("pane-chat").expect("the controls");
        assert!(full.bottom() <= bar.top(), "{full:?} {bar:?}");
        // Its message is in the chat, which comes back for it.
        press("vplayer-bar-jump", cx);
        assert!(!hidden(&chat, cx));
        chat.update(cx, |c, cx| {
            c.panes.update(cx, |p, cx| p.choose_chat(false, cx))
        });
        frame(cx);
        press("vplayer-bar-stop", cx);
        assert!(!personal(&chat, cx));
    }

    /// Play is pressed inside the window's own update, where the window
    /// can't be had again: the player starts after it.
    #[cfg(target_os = "linux")]
    #[gpui::test]
    fn a_press_starts_the_player_after_the_click(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        super::super::together::tests::EMBEDDED.set(false);
        cx.update(|_, cx| cx.remove_global::<super::super::together::NoPlayer>());
        says(&chat, 950, VIDEO, None, cx);
        press("vplay", cx);
        // Its program isn't beside the tests: that far it got.
        let why = chat.read_with(cx, |c, cx| c.personal.read(cx).cant_play().unwrap().words);
        assert!(why.contains("isn't installed"), "{why}");
        // Try again, too.
        press("personal-retry", cx);
        let why = chat.read_with(cx, |c, cx| c.personal.read(cx).cant_play().unwrap().words);
        assert!(why.contains("isn't installed"), "{why}");
    }

    /// On Linux the player has its own window, and the message says so.
    #[cfg(not(windows))]
    #[gpui::test]
    fn with_a_window_of_its_own_the_message_offers_to_show_it(cx: &mut TestAppContext) {
        let (chat, cx) = open_sized("voice-server", (1000., 700.), 1., cx);
        super::super::together::tests::EMBEDDED.set(false);
        says(&chat, 950, TWITCH, None, cx);
        press("vplay", cx);
        let (player, area) = inline(&chat, cx);
        assert_eq!(player.size.height.as_f32(), model::NOTE_HEIGHT);
        assert_eq!(area, None);
        assert!(cx.debug_bounds("personal-full").is_none());
        let running = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| c.personal.read(cx).running_for_test())
        };
        // Its window closed by the person.
        let close = |why: Option<String>, cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.personal.update(cx, |p, cx| {
                    super::super::player::Owner::heard(p, invid_watch::Event::Closed(why), cx)
                })
            });
            frame(cx);
        };
        close(None, cx);
        assert!(personal(&chat, cx) && !running(cx));
        press("personal-show", cx);
        assert!(running(cx));
        // One that couldn't start says why.
        close(Some("no display".into()), cx);
        assert!(cx.debug_bounds("pane-notice").is_some());
        press("personal-retry", cx);
        assert!(running(cx) && cx.debug_bounds("pane-notice").is_none());
    }

    #[gpui::test]
    fn play_answers_the_keyboard(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (chat, cx) = open(cx);
        says(&chat, 950, TWITCH, None, cx);
        // Shift+Tab, as the root does it, back from the message box.
        for _ in 0..40 {
            cx.update(|window, cx| window.focus_prev(cx));
            super::super::together::tests::press_enter(cx);
            let menu = cx.update(crate::ui::layers::escape);
            frame(cx);
            if personal(&chat, cx) {
                assert!(chat.read_with(cx, |c, cx| c.personal.read(cx).plays_in(950)));
                // Play alone, not what opens the link or Watch together.
                assert!(!menu && cx.opened_url().is_none());
                assert!(chat.read_with(cx, |c, cx| {
                    c.session.read(cx).watch_links.borrow().is_empty()
                }));
                // The same button is Stop now, and has the keyboard still.
                super::super::together::tests::press_enter(cx);
                assert!(!personal(&chat, cx));
                return;
            }
        }
        panic!("Play can't be reached");
    }

    #[gpui::test]
    fn watch_together_is_offered_only_where_slash_watch_works(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (chat, cx) = open(cx);
        let offered = |cx: &mut VisualTestContext| cx.debug_bounds("vplay-together").is_some();
        says(&chat, 950, VIDEO, None, cx);
        assert!(!offered(cx)); // the server doesn't have it
        has_watch(&chat, cx);
        change(&chat, cx, |v| v.voice.watch.can_start = true);
        assert!(offered(cx));
        press("vplay-together", cx);
        let links = chat.read_with(cx, |c, cx| c.session.read(cx).watch_links.borrow().clone());
        assert_eq!(links, [invid_core::watch::parse(VIDEO).unwrap()]);
        assert!(!personal(&chat, cx));
        // Someone else is in control: it could only be refused.
        change(&chat, cx, |v| {
            let other = v.board.standing.me + 1;
            v.voice.watch.session = Some(invid_core::watch::Session {
                controller_id: other,
                viewers: vec![other],
                ..Default::default()
            });
        });
        assert!(cx.debug_bounds("vplay").is_some() && !offered(cx));
        change(&chat, cx, |v| {
            let me = v.board.standing.me;
            v.voice.watch.session.as_mut().unwrap().controller_id = me;
        });
        assert!(offered(cx));
        change(&chat, cx, |v| v.voice.watch.session = None);
        // Not a link it takes: not on this server, then not at all.
        says(&chat, 951, TWITCH, None, cx);
        assert!(cx.debug_bounds("vplay").is_some() && !offered(cx));
        has_twitch(&chat, cx);
        assert!(offered(cx));
        says(&chat, 953, "https://kick.com/some-body", None, cx);
        assert!(cx.debug_bounds("vplay").is_some() && !offered(cx));
        // Not allowed, or in no voice channel.
        says(&chat, 952, VIDEO, Some(VIDEO), cx);
        assert!(offered(cx));
        change(&chat, cx, |v| v.voice.watch.can_start = false);
        assert!(!offered(cx));
        change(&chat, cx, |v| {
            v.voice.watch.can_start = true;
            v.voice.channel = None;
        });
        assert!(!offered(cx));
    }

    #[gpui::test]
    fn slash_watch_refuses_links_only_one_person_can_play(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        has_watch(&chat, cx);
        change(&chat, cx, |v| v.voice.watch.can_start = true);
        for (link, kind) in [
            ("https://clips.twitch.tv/BoldOtter", "Twitch clips"),
            ("https://kick.com/some-body", "Kick links"),
            (
                "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
                "Spotify links",
            ),
        ] {
            let taken = chat.update(cx, |c, cx| c.watch(link, cx));
            assert!(!taken, "{link}");
            let toast = cx.update(|_, cx| toast::showing(cx)).expect("a refusal");
            assert_eq!(
                toast.message.as_ref(),
                format!(
                    "{kind} can't be watched together. Post the link and press Play \
                     on it to watch it yourself."
                )
            );
        }
        // Twitch needs a server that takes it.
        assert!(!chat.update(cx, |c, cx| c.watch(TWITCH, cx)));
        let said =
            |cx: &mut VisualTestContext| cx.update(|_, cx| toast::showing(cx)).unwrap().message;
        assert_eq!(
            said(cx).as_ref(),
            "This server needs updating to watch Twitch links together."
        );
        chat.update(cx, |c, cx| c.watch("", cx));
        assert_eq!(
            said(cx).as_ref(),
            "Add a YouTube or SoundCloud link: /watch <link>"
        );
        has_twitch(&chat, cx);
        chat.update(cx, |c, cx| c.watch("https://example.com/", cx));
        assert_eq!(
            said(cx).as_ref(),
            "That link can't be played. Use a YouTube, SoundCloud or Twitch link."
        );
        let links = |cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| c.session.read(cx).watch_links.borrow().len())
        };
        assert_eq!(links(cx), 0);
        assert!(chat.update(cx, |c, cx| c.watch(VIDEO, cx)));
        assert!(chat.update(cx, |c, cx| c.watch(TWITCH, cx)));
        assert_eq!(links(cx), 2);
    }

    #[gpui::test]
    fn play_waits_for_watch_together_to_be_left(cx: &mut TestAppContext) {
        use super::super::fixtures::ANA;
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (chat, cx) = open_in("voice-watch", cx);
        says(&chat, 950, TWITCH, None, cx);
        press("vplay", cx);
        assert!(!personal(&chat, cx));
        let toast = cx.update(|_, cx| toast::showing(cx)).expect("why not");
        assert!(toast.message.contains("Leave Watch together"));
        // Left: Play works. Joined again: the personal player goes.
        change(&chat, cx, |v| {
            let session = v.voice.watch.session.as_mut().unwrap();
            session.viewers.retain(|u| *u != ANA);
        });
        press("vplay", cx);
        assert!(personal(&chat, cx));
        change(&chat, cx, |v| {
            v.voice.watch.session.as_mut().unwrap().viewers.push(ANA);
        });
        assert!(!personal(&chat, cx));
        assert!(cx.debug_bounds("watch-leave").is_some());
    }
}
