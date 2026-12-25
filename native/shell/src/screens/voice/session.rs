//! The state behind Voice mode (1.0.0's `useVoiceUi` and the parts of
//! `VoiceClient` the screens read): saved servers, the server on screen, the
//! live connection and its view from the core, why a connection ended, the
//! connect dialog's steps, drafts, pictures, sounds and notifications.
//! One per window, so it survives switching to Messages and back. Views
//! observe it; nothing here blocks the UI thread.
pub mod links;

use super::model::{self, Ended, Phase, Reconnect};
use super::pictures::Pictures;
use super::seen::Seen;
use super::sounds::Sounds;
use crate::ui::{Toast, toast};
use gpui::{App, AppContext, Context, EventEmitter, SystemNotification, Task};
use invid_core::{
    bookmark_layout::{Channel as LayoutChannel, Layout, Tree},
    bookmarks_sync::{Conflict, Pending},
    community::{Request, Service},
    discovery::{BookmarkInfo, Discovery, Failure},
    migration::NativeProfile,
    session::{Error, Feed, Remote, Update, View},
    sidebar::Row,
    voice::Command,
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// The tag of voice message notifications, so a newer one replaces the last.
pub const NOTIFICATION_TAG: &str = "invid-channel";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub name: String,
    pub address: String,
    pub startup: bool,
}

impl Saved {
    /// A saved server's name, or its address when it has none yet.
    pub fn label(&self) -> &str {
        if self.name.is_empty() {
            &self.address
        } else {
            &self.name
        }
    }
}

/// The connection the app has open or is opening.
pub struct Live {
    pub index: usize,
    /// None once connected.
    pub phase: Option<Phase>,
    /// The latest view; kept while reconnecting for the server's name.
    pub view: Option<View>,
    pub remote: Option<Remote>,
    /// It was connected at least once: a later failure ends on its page,
    /// an earlier one goes back to the connect dialog.
    pub opened: bool,
    /// Join the default channel once connected (a fresh connect).
    pub land: bool,
    /// Going back where the app closed, on launch: a failure is told as a
    /// toast, since the person may be anywhere in the app.
    pub launch: bool,
}

impl Live {
    pub fn connected(&self) -> bool {
        self.phase.is_none() && self.view.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndedAt {
    pub index: usize,
    pub name: String,
    pub address: String,
    pub why: Ended,
}

/// The connect dialog's step (`ConnectDialog`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Address,
    Trust {
        fingerprint: [u8; 32],
        changed: bool,
    },
    ConfirmReset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flow {
    /// The saved server being connected to, once known.
    pub index: Option<usize>,
    /// What the address field starts with.
    pub address: String,
    pub step: Step,
    pub needs_password: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub keys_failed: bool,
}

struct Backend {
    profile: Arc<NativeProfile>,
    discovery: Arc<Discovery>,
}

/// What the bookmark manager and the server menu show beyond `saved`: how
/// bookmarks are arranged here, their trust, and sync's open questions.
#[derive(Clone, Debug, Default)]
pub struct Bookmarks {
    pub layout: Layout,
    /// Trust for each bookmark, by address.
    pub info: Vec<BookmarkInfo>,
    pub pending: Pending,
    /// Signed in to Invid.au, so bookmarks with an identity sync.
    pub signed_in: bool,
    /// The account's name, as bookmarks sign in.
    pub account: Option<String>,
}

impl Bookmarks {
    pub fn info(&self, address: &str) -> Option<&BookmarkInfo> {
        self.info.iter().find(|i| i.address == address)
    }

    /// The open sync conflict for the bookmark at `address`.
    pub fn conflict(&self, address: &str) -> Option<&Conflict> {
        let id = self.info(address)?.server_id.as_deref()?;
        self.pending.conflicts.iter().find(|c| c.server_id == id)
    }

    pub fn synced(&self, address: &str) -> bool {
        self.signed_in && self.info(address).is_some_and(|i| i.server_id.is_some())
    }
}

/// Something the screen should do once (focus a field, show a dialog).
#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    /// The person was poked: who, and their note.
    Poked(String, String),
    /// A channel was created; select it if it is a text channel.
    Created(String),
    /// The toggle-share hotkey asks for the share popover.
    OpenShare,
    /// A voice channel needs its password before joining; `error` says why
    /// the last one didn't work.
    Password {
        channel: String,
        error: Option<String>,
    },
    /// An invite link was opened: its dialog is in Voice mode.
    LinkOpened,
}

/// How often the activity rules are checked.
const ACTIVITY_TICK: Duration = Duration::from_secs(5);

/// The activity reports on one connection (`Voice::connection`).
struct Reports {
    connection: u64,
    opened: Instant,
    last: Option<Instant>,
}

pub struct VoiceSession {
    backend: Option<Backend>,
    pub saved: Vec<Saved>,
    pub bookmarks: Bookmarks,
    /// The channels last recorded for the default-channel picker.
    seen: Option<(String, Vec<LayoutChannel>)>,
    /// The server on screen, by index; None falls back to the live one,
    /// else the ended one, else the first saved.
    viewed: Option<usize>,
    pub live: Option<Live>,
    pub ended: Option<EndedAt>,
    /// The channel whose text is shown.
    selected: Option<String>,
    pub flow: Option<Flow>,
    /// The invite link opened, and one waiting.
    links: links::Links,
    /// Unsent text per channel, by the server's address and the channel:
    /// two servers may use the same channel ids.
    pub drafts: HashMap<(String, String), String>,
    pub pictures: gpui::Entity<Pictures>,
    pub(super) sounds: Option<Sounds>,
    pub hotkeys: super::hotkeys::Hotkeys,
    generation: u64,
    task: Option<Task<()>>,
    /// Tells a server with an AFK channel the person is active.
    activity: Option<Task<()>>,
    reports: Option<Reports>,
    /// The window has the focus, and the channel shown on screen.
    pub focused: bool,
    pub visible: Option<String>,
    /// Notifications and sounds are muted from the tray.
    pub quiet: bool,
    /// The last alert, request results (server, moderation) and poke
    /// told, on the connection they came from.
    last_alert: Seen,
    results: (Seen, Seen),
    pokes: Seen,
    /// The person's own user id once known.
    pub me: Option<u64>,
    /// The overlay's settings, as saved.
    pub overlay: invid_core::voice_settings::Overlay,
    /// A fixed "now" for previews, so captures don't change.
    pub frozen: Option<Instant>,
    /// A fixture's next reconnect attempt, after `frozen`.
    pub fixture_retry: Option<Duration>,
    /// The old device to remove once a key reset has connected again.
    pending_removal: Option<String>,
    /// The place last saved for the next launch, so an unchanged one is
    /// not written again.
    remembered: Option<(usize, Option<String>)>,
    /// The last "Not back in voice" told.
    not_back: u64,
    /// The last "Can't whisper" told.
    pub(super) not_whispered: u64,
    /// The last password refusal that opened the prompt.
    password_asks: u64,
    /// Recordings asked for (true) and stopped, and the priority speaker and
    /// push-to-mute keys.
    #[cfg(test)]
    pub records: std::cell::RefCell<Vec<bool>>,
    #[cfg(test)]
    pub priorities: std::cell::RefCell<Vec<bool>>,
    #[cfg(test)]
    pub push_mutes: std::cell::RefCell<Vec<bool>>,
    /// The servers asked who they are for an invite link.
    #[cfg(test)]
    pub lookups: std::cell::RefCell<Vec<String>>,
    /// The saved servers opened for an invite link.
    #[cfg(test)]
    pub opens: std::cell::RefCell<Vec<String>>,
    /// The servers whose invites the website was asked for a short link for.
    #[cfg(test)]
    pub shortened: std::cell::RefCell<Vec<String>>,
    /// The whisper lists whose keys are held, each time that changed.
    #[cfg(test)]
    pub whispers: std::cell::RefCell<Vec<Vec<String>>>,
    /// The messages a fixture's screens asked the core to send.
    #[cfg(test)]
    pub asked: std::cell::RefCell<Vec<(String, invid_core::text::Write)>>,
    /// The new messages a fixture's chat asked the core to send.
    #[cfg(test)]
    pub posts: std::cell::RefCell<Vec<invid_core::text::Post>>,
    /// The messages whose link preview a fixture's chat took away.
    #[cfg(test)]
    pub previews_removed: std::cell::RefCell<Vec<u64>>,
    #[cfg(test)]
    pub thread_lists: std::cell::RefCell<Vec<(String, bool)>>,
    #[cfg(test)]
    pub unpins: std::cell::RefCell<Vec<(String, u64)>>,
    #[cfg(test)]
    pub deletes: std::cell::RefCell<Vec<(String, u64)>>,
    /// Watch together requests asked for, for tests.
    #[cfg(test)]
    pub together: std::cell::RefCell<Vec<invid_core::watch::Op>>,
    /// Links taken for Watch together (`watch_add`), for tests.
    #[cfg(test)]
    pub watch_links: std::cell::RefCell<Vec<invid_core::watch::Media>>,
    /// Shares asked to be shown or no longer, for tests: whose, whether
    /// as a tile (`Command::Tile`) rather than the first (`Command::Watch`),
    /// and whether shown.
    #[cfg(test)]
    pub shown_asked: std::cell::RefCell<Vec<(Option<u64>, bool, bool)>>,
    #[cfg(test)]
    pub joins: std::cell::RefCell<Vec<String>>,
    #[cfg(test)]
    pub marked: std::cell::RefCell<Vec<String>>,
    /// The share previews opened (true) and closed, for tests.
    #[cfg(test)]
    pub previews: std::cell::RefCell<Vec<bool>>,
}

impl EventEmitter<SessionEvent> for VoiceSession {}

/// What a link is called in Watch together's queue, for everyone: what its
/// provider said, else its card's title as the server would keep it, else
/// the link.
fn watch_title(
    provider: Option<String>,
    card: Option<String>,
    media: &invid_core::watch::Media,
) -> String {
    provider
        .or_else(|| invid_core::watch::clean_title(&card?))
        .unwrap_or_else(|| media.short_url().to_owned())
}

impl VoiceSession {
    pub fn new(
        profile: Arc<NativeProfile>,
        discovery: Arc<Discovery>,
        cx: &mut Context<Self>,
    ) -> Self {
        let pictures = cx.new(|_| Pictures::new(Some(discovery.avatars())));
        let sounds = Some(Sounds::new(&profile));
        let mut this = Self::blank(pictures, cx);
        // Hotkeys last as long as the connection, however it ends.
        cx.observe_self(|this, _| {
            if !this.connecting_or_connected() {
                this.unbind_hotkeys();
            }
        })
        .detach();
        this.sounds = sounds;
        this.overlay = profile.voice_settings().overlay;
        // No window yet (a launch into the tray): the screen says when it has the focus.
        this.focused = false;
        this.backend = Some(Backend { profile, discovery });
        this.refresh_saved();
        this
    }

    fn blank(pictures: gpui::Entity<Pictures>, _cx: &mut Context<Self>) -> Self {
        Self {
            backend: None,
            saved: Vec::new(),
            bookmarks: Bookmarks::default(),
            seen: None,
            viewed: None,
            live: None,
            ended: None,
            selected: None,
            flow: None,
            links: Default::default(),
            drafts: HashMap::new(),
            pictures,
            sounds: None,
            generation: 0,
            task: None,
            activity: None,
            reports: None,
            focused: true,
            visible: None,
            quiet: false,
            last_alert: Seen::default(),
            results: Default::default(),
            password_asks: 0,
            pokes: Seen::default(),
            me: None,
            overlay: Default::default(),
            frozen: None,
            fixture_retry: None,
            pending_removal: None,
            remembered: None,
            not_back: 0,
            not_whispered: 0,
            hotkeys: Default::default(),
            #[cfg(test)]
            records: Default::default(),
            #[cfg(test)]
            priorities: Default::default(),
            #[cfg(test)]
            push_mutes: Default::default(),
            #[cfg(test)]
            lookups: Default::default(),
            #[cfg(test)]
            opens: Default::default(),
            #[cfg(test)]
            shortened: Default::default(),
            #[cfg(test)]
            whispers: Default::default(),
            #[cfg(test)]
            asked: Default::default(),
            #[cfg(test)]
            posts: Default::default(),
            #[cfg(test)]
            previews_removed: Default::default(),
            #[cfg(test)]
            thread_lists: Default::default(),
            #[cfg(test)]
            unpins: Default::default(),
            #[cfg(test)]
            deletes: Default::default(),
            #[cfg(test)]
            together: Default::default(),
            #[cfg(test)]
            watch_links: Default::default(),
            #[cfg(test)]
            shown_asked: Default::default(),
            #[cfg(test)]
            joins: Default::default(),
            #[cfg(test)]
            marked: Default::default(),
            #[cfg(test)]
            previews: Default::default(),
        }
    }

    /// A session with no core behind it, for previews and tests.
    pub fn fixture(
        saved: Vec<Saved>,
        live: Option<Live>,
        ended: Option<EndedAt>,
        cx: &mut Context<Self>,
    ) -> Self {
        let pictures = cx.new(|_| Pictures::new(None));
        let mut this = Self::blank(pictures, cx);
        this.saved = saved;
        this.me = live
            .as_ref()
            .and_then(|l| l.view.as_ref())
            .map(|v| v.board.standing.me);
        // The channel on screen is the one whose text the view holds.
        this.selected = live
            .as_ref()
            .and_then(|l| l.view.as_ref())
            .and_then(|v| v.text.channel.clone());
        this.live = live;
        this.ended = ended;
        this.frozen = Some(Instant::now());
        this
    }

    /// A profile for a fixture session, which has none.
    #[cfg(test)]
    pub fn set_profile_for_test(&mut self, profile: Arc<NativeProfile>) {
        let discovery = Arc::new(profile.discovery().unwrap());
        self.backend = Some(Backend { profile, discovery });
    }

    pub fn profile(&self) -> Option<&Arc<NativeProfile>> {
        self.backend.as_ref().map(|b| &b.profile)
    }

    pub fn now(&self) -> Instant {
        self.frozen.unwrap_or_else(Instant::now)
    }

    fn refresh_saved(&mut self) {
        let Some(b) = &self.backend else { return };
        self.bookmarks.layout = b.discovery.layout();
        self.bookmarks.info = b.discovery.bookmarks();
        self.bookmarks.pending = b.discovery.sync_pending();
        let saved: Vec<_> = b
            .discovery
            .saved_servers()
            .into_iter()
            .map(|(name, address, startup)| Saved {
                name,
                address,
                startup,
            })
            .collect();
        self.adopt_saved(saved);
    }

    /// Takes a changed list of saved servers, and points what is on screen
    /// at the same servers in it.
    fn adopt_saved(&mut self, mut saved: Vec<Saved>) {
        let old = std::mem::take(&mut self.saved);
        if let Some(live) = &self.live
            && let Some(row) = old.get(live.index)
            && !saved.iter().any(|server| server.address == row.address)
        {
            saved.push(row.clone());
        }
        let by_address = |address: &str| saved.iter().position(|s| s.address == address);
        let moved = |i| old.get(i).and_then(|s: &Saved| by_address(&s.address));
        self.viewed = self.viewed.and_then(moved);
        if let Some(live) = &mut self.live
            && let Some(i) = moved(live.index)
        {
            live.index = i;
        }
        self.ended = self.ended.take().and_then(|mut ended| {
            ended.index = by_address(&ended.address)?;
            Some(ended)
        });
        if let Some(flow) = &mut self.flow {
            flow.index = by_address(&flow.address);
        }
        self.remembered = self
            .remembered
            .take()
            .and_then(|(i, channel)| Some((moved(i)?, channel)));
        self.saved = saved;
    }

    pub fn saved_servers_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_saved();
        cx.notify();
    }

    // ---- What is on screen ------------------------------------------------

    /// The server on screen, by index into `saved`.
    pub fn viewed(&self) -> Option<usize> {
        self.viewed
            .filter(|i| *i < self.saved.len())
            .or(self.live.as_ref().map(|l| l.index))
            .or(self.ended.as_ref().map(|e| e.index))
            .or((!self.saved.is_empty()).then_some(0))
    }

    /// Whether the server on screen is the live one.
    pub fn here(&self) -> bool {
        self.live
            .as_ref()
            .is_some_and(|l| Some(l.index) == self.viewed())
    }

    /// The ended connection, when it is the server on screen.
    pub fn ended_here(&self) -> Option<&EndedAt> {
        self.ended
            .as_ref()
            .filter(|e| !self.here() && Some(e.index) == self.viewed())
    }

    /// The live view while connected to the server on screen.
    pub fn connected_view(&self) -> Option<&View> {
        self.live
            .as_ref()
            .filter(|l| l.connected() && self.here())
            .and_then(|l| l.view.as_ref())
    }

    /// The live view, wherever it is (the voice bar shows on every screen).
    pub fn view(&self) -> Option<&View> {
        self.live.as_ref().and_then(|l| l.view.as_ref())
    }

    /// The live server's name as the person knows it: its own name once
    /// connected, else the saved one (`serverLabel`).
    pub fn live_name(&self) -> String {
        let Some(live) = &self.live else {
            return String::new();
        };
        if let Some(v) = &live.view
            && !v.community.server.name.is_empty()
        {
            return v.community.server.name.clone();
        }
        self.saved
            .get(live.index)
            .map(|s| s.label().to_owned())
            .unwrap_or_default()
    }

    /// The live server's address.
    pub fn live_address(&self) -> Option<String> {
        let live = self.live.as_ref()?;
        self.saved.get(live.index).map(|s| s.address.clone())
    }

    /// The name of the server on screen.
    pub fn viewed_name(&self) -> String {
        if self.here() {
            return self.live_name();
        }
        if let Some(e) = self.ended_here() {
            return if e.name.is_empty() {
                e.address.clone()
            } else {
                e.name.clone()
            };
        }
        self.viewed()
            .and_then(|i| self.saved.get(i))
            .map(|s| s.label().to_owned())
            .unwrap_or_default()
    }

    pub fn viewed_address(&self) -> String {
        self.viewed()
            .and_then(|i| self.saved.get(i))
            .map(|s| s.address.clone())
            .or_else(|| self.ended.as_ref().map(|e| e.address.clone()))
            .unwrap_or_default()
    }

    /// The phase of the connection on screen, with the reconnect details
    /// filled in from the core.
    pub fn phase(&self) -> Option<Phase> {
        let live = self.live.as_ref().filter(|_| self.here())?;
        match live.phase.clone()? {
            Phase::Reconnecting(mut r) => {
                if let Some(remote) = &live.remote {
                    r.trying = remote.next_retry().is_none();
                    r.restarting = remote.restarting();
                    r.offline = remote.offline();
                }
                Some(Phase::Reconnecting(r))
            }
            p => Some(p),
        }
    }

    /// The live connection's phase (for the voice bar on other screens).
    pub fn live_phase(&self) -> Option<Phase> {
        let live = self.live.as_ref()?;
        match live.phase.clone()? {
            Phase::Reconnecting(mut r) => {
                if let Some(remote) = &live.remote {
                    r.trying = remote.next_retry().is_none();
                    r.restarting = remote.restarting();
                    r.offline = remote.offline();
                }
                Some(Phase::Reconnecting(r))
            }
            p => Some(p),
        }
    }

    /// When the next reconnect attempt is due.
    pub fn next_retry(&self) -> Option<Instant> {
        if let (Some(at), Some(wait)) = (self.frozen, self.fixture_retry) {
            return Some(at + wait);
        }
        self.live.as_ref()?.remote.as_ref()?.next_retry()
    }

    /// The channel whose text is shown: the chosen one, else the voice
    /// channel this person is in, else the default, else the first.
    pub fn shown(&self) -> Option<String> {
        let view = self.connected_view()?;
        let ids = || view.channels.iter().filter_map(model::channel);
        let has = |id: &str| ids().any(|c| c.id == id);
        self.selected
            .clone()
            .filter(|id| has(id))
            .or_else(|| view.voice.channel.clone().filter(|id| has(id)))
            .or_else(|| {
                ids()
                    .find(|c| c.details.is_default)
                    .map(|c| c.id.to_owned())
            })
            .or_else(|| ids().next().map(|c| c.id.to_owned()))
    }

    pub fn select(&mut self, channel: String, cx: &mut Context<Self>) {
        self.selected = Some(channel);
        cx.notify();
    }

    /// Puts a saved server on screen.
    pub fn view_server(&mut self, index: usize, cx: &mut Context<Self>) {
        self.viewed = Some(index);
        if self.here()
            && let Some(channel) = self.view().and_then(|v| v.voice.channel.clone())
        {
            self.selected = Some(channel);
        }
        cx.notify();
    }

    /// Shows the connected server and the channel the person is in.
    pub fn show_connected(&mut self, cx: &mut Context<Self>) {
        if let Some(live) = &self.live {
            self.viewed = Some(live.index);
        }
        if let Some(channel) = self.view().and_then(|v| v.voice.channel.clone()) {
            self.selected = Some(channel);
        }
        cx.notify();
    }

    // ---- Talking to the core ------------------------------------------------

    /// Whether a server connection is open or being opened.
    pub fn connecting_or_connected(&self) -> bool {
        self.live.is_some()
    }

    /// Tells a server with an AFK channel (`channel.afk`) that the person
    /// is active, by `crate::idle::activity_due`'s rules; nothing on others.
    fn tell_activity(&mut self, cx: &App) {
        let Some(view) = self.connected_view() else {
            return;
        };
        if !view.community.server.has("channel.afk") {
            return;
        }
        let voice = &view.voice;
        let talking = voice.talking && !voice.muted && !voice.deafened && voice.channel.is_some();
        let sharing = matches!(voice.share.local, invid_core::share::Local::Sharing { .. });
        let connection = voice.connection;
        let now = Instant::now();
        let reports = match self.reports.take() {
            Some(r) if r.connection == connection => r,
            _ => Reports {
                connection,
                opened: now,
                last: None,
            },
        };
        let (idle, _) = crate::idle::since_input(cx);
        let due = crate::idle::activity_due(
            reports.last.map(|at| now - at),
            now - reports.opened,
            idle,
            talking,
            sharing,
        );
        self.reports = Some(Reports {
            last: if due { Some(now) } else { reports.last },
            ..reports
        });
        if due {
            self.send(Command::Activity);
        }
    }

    /// Sends a command over the live session; nothing happens without one.
    pub fn send(&self, command: Command) {
        #[cfg(test)]
        if let Command::ActText(channel, id, invid_core::text::Action::Pin(false)) = &command {
            self.unpins.borrow_mut().push((channel.clone(), *id));
        }
        #[cfg(test)]
        if let Command::ActText(channel, id, invid_core::text::Action::Delete) = &command {
            self.deletes.borrow_mut().push((channel.clone(), *id));
        }
        #[cfg(test)]
        if let Command::Threads(channel, invid_core::text::Threads::List(archived)) = &command {
            self.thread_lists
                .borrow_mut()
                .push((channel.clone(), *archived));
        }
        #[cfg(test)]
        if let Command::Together(op) = &command {
            self.together.borrow_mut().push(op.clone());
        }
        #[cfg(test)]
        match &command {
            Command::Record(start) => self.records.borrow_mut().push(start.is_some()),
            Command::Watch { user, .. } => {
                self.shown_asked
                    .borrow_mut()
                    .push((*user, false, user.is_some()));
            }
            Command::Tile { user, shown, .. } => {
                self.shown_asked
                    .borrow_mut()
                    .push((Some(*user), true, *shown));
            }
            _ => {}
        }
        #[cfg(test)]
        if let Command::Preview(on) = &command {
            self.previews.borrow_mut().push(*on);
        }
        #[cfg(test)]
        if let Command::MarkChannelRead(channel) = &command {
            self.marked.borrow_mut().push(channel.clone());
        }
        #[cfg(test)]
        if let Command::Join(channel, _) = &command {
            self.joins.borrow_mut().push(channel.clone());
        }
        #[cfg(test)]
        if let Command::WriteText(_, body, mode) = &command {
            self.asked.borrow_mut().push((body.clone(), *mode));
        }
        #[cfg(test)]
        if let Command::RemovePreview { body, id, .. } = &command {
            self.asked
                .borrow_mut()
                .push((body.clone(), invid_core::text::Write::Edit(*id)));
            self.previews_removed.borrow_mut().push(*id);
        }
        #[cfg(test)]
        if let Command::Post(post) = &command {
            let mode = post
                .reply
                .map_or(invid_core::text::Write::New, invid_core::text::Write::Reply);
            self.asked.borrow_mut().push((post.body.clone(), mode));
            self.posts.borrow_mut().push(post.clone());
        }
        if let Some(remote) = self.live.as_ref().and_then(|l| l.remote.as_ref()) {
            remote.voice(command);
        }
    }

    /// Joins a voice channel, asking for its password first when it has
    /// one and the person can't skip it. Every way of joining goes here.
    pub fn join(&mut self, channel: String, cx: &mut Context<Self>) {
        if self
            .connected_view()
            .is_some_and(|view| model::needs_password(view, &channel))
        {
            cx.emit(SessionEvent::Password {
                channel,
                error: None,
            });
        } else {
            self.send(Command::Join(channel, None));
        }
    }

    pub fn request(&self, request: Request) {
        self.send(Command::Community(request));
    }

    /// Connects to a saved server; a password and a channel to go back to
    /// are optional. Replaces any other connection.
    pub fn connect(
        &mut self,
        index: usize,
        password: Option<Zeroizing<String>>,
        channel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(backend) = &self.backend else { return };
        let land = channel.is_none();
        let Some(saved) = self.saved.get(index) else {
            return;
        };
        let feed = backend
            .discovery
            .connect_address(saved.address.clone(), password, channel);
        // Off to another server: the last one is no longer where to go
        // back to (1.0.0 disconnected first). This one is saved once open.
        if self.remembered.as_ref().is_none_or(|(at, _)| *at != index) {
            self.forget();
        }
        self.follow(index, feed, land, cx);
    }

    /// Shows and follows a connection the core is opening.
    fn follow(&mut self, index: usize, mut feed: Feed, land: bool, cx: &mut Context<Self>) {
        self.task = None;
        self.link_replaced();
        // The Connected sound is moments away: decode it and open the output.
        if let Some(s) = &self.sounds {
            s.warm();
        }
        self.generation += 1;
        let generation = self.generation;
        if self.ended.as_ref().is_some_and(|e| e.index == index) {
            self.ended = None;
        }
        if self.live.as_ref().is_some_and(|l| l.index != index)
            && let Some(sounds) = &mut self.sounds
        {
            sounds.end("disconnected", self.quiet);
        }
        self.live = Some(Live {
            index,
            phase: Some(Phase::Connecting),
            view: None,
            remote: Some(feed.remote()),
            opened: false,
            land,
            launch: false,
        });
        self.viewed = Some(index);
        let timer = cx.background_executor().clone();
        self.activity = Some(cx.spawn(async move |this, cx| {
            loop {
                timer.timer(ACTIVITY_TICK).await;
                let more = this
                    .update(cx, |session, cx| {
                        session.generation == generation && {
                            session.tell_activity(cx);
                            true
                        }
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
        self.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let update = feed.next().await;
                let more = this
                    .update(cx, |session, cx| {
                        if session.generation != generation {
                            return false;
                        }
                        session.apply(update, cx)
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        }));
        cx.notify();
    }

    /// One update from the core. Returns whether to keep following.
    fn apply(&mut self, update: Option<Update>, cx: &mut Context<Self>) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        match update {
            Some(Update::Ready(view)) => {
                let first = !live.opened;
                live.opened = true;
                live.phase = None;
                let old = live.view.replace(view);
                let land = std::mem::take(&mut live.land);
                let index = live.index;
                self.me = self.view().map(|v| v.board.standing.me);
                if first {
                    // The dialog closes once the connection is open.
                    if self.flow.as_ref().is_some_and(|f| f.index == Some(index)) {
                        self.flow = None;
                    }
                    self.refresh_saved();
                    self.link_joined(cx);
                    if land
                        && self.land_on_invite(cx).unwrap_or_else(|| self.land())
                        && let Some(s) = &mut self.sounds
                    {
                        // Part of connecting: the Connected sound covers it.
                        s.expect_join();
                    }
                    if let Some(old) = self.pending_removal.take() {
                        self.request(Request::RemoveDevice(old));
                    }
                    self.bind_hotkeys(cx);
                    // A new connection's microphone starts open.
                    if self.hotkeys.push_muted() {
                        self.push_mute(true);
                    }
                }
                self.after_view(old.as_ref(), cx);
                cx.notify();
                true
            }
            Some(Update::Synchronising) => true,
            Some(Update::Reconnecting(attempt)) => {
                let rejoin = live
                    .view
                    .as_ref()
                    .and_then(|v| {
                        let id = v.voice.channel.as_deref()?;
                        model::find_channel(&v.channels, id).map(|c| c.name.to_owned())
                    })
                    .or_else(|| match &live.phase {
                        Some(Phase::Reconnecting(r)) => r.rejoin.clone(),
                        _ => None,
                    });
                if live.phase.is_none()
                    && let Some(s) = &mut self.sounds
                {
                    s.end("connection_lost", self.quiet);
                }
                live.phase = Some(Phase::Reconnecting(Reconnect {
                    attempt,
                    rejoin,
                    ..Default::default()
                }));
                cx.notify();
                true
            }
            Some(Update::Ended(error)) => {
                self.ended(error, cx);
                false
            }
            None => {
                self.live = None;
                cx.notify();
                false
            }
        }
    }

    /// Lands in the default channel after a fresh connect, unless this
    /// account is already in voice on another device (joining would take
    /// voice from it) or voice is offline.
    fn land(&self) -> bool {
        let Some(view) = self.view() else {
            return false;
        };
        let me = view.board.standing.me;
        let elsewhere = view
            .members
            .iter()
            .any(|m| m.id == me && m.channel_id.is_some());
        if elsewhere || view.community.service != Service::Running {
            return false;
        }
        // The bookmark's own default channel first, if it is still there
        // and can be joined without a password.
        let chosen = self
            .live
            .as_ref()
            .and_then(|l| self.saved.get(l.index))
            .and_then(|s| self.bookmarks.layout.channels.get(&s.address));
        if let Some(chosen) = chosen
            && view.channels.iter().filter_map(model::channel).any(|c| {
                c.voice && c.allowed && c.id == chosen.id && !model::needs_password(view, c.id)
            })
        {
            self.send(Command::Join(chosen.id.clone(), None));
            return true;
        }
        if let Some(c) = view
            .channels
            .iter()
            .filter_map(model::channel)
            .find(|c| c.voice && c.details.is_default && c.allowed)
        {
            // The default channel never has a password.
            self.send(Command::Join(c.id.to_owned(), None));
            return true;
        }
        false
    }

    /// What follows a new view: sounds, results, pokes, notifications and
    /// the place to go back to on the next launch.
    fn after_view(&mut self, old: Option<&View>, cx: &mut Context<Self>) {
        let Some(view) = self.view().cloned() else {
            return;
        };
        self.record_channels(&view);
        let connection = view.voice.connection;
        if let Some(s) = &mut self.sounds {
            s.voice_feedback(&view, old, self.quiet);
        }
        // The channel followed: into the one joined.
        if old.and_then(|o| o.voice.channel.as_ref()) != view.voice.channel.as_ref()
            && let Some(channel) = &view.voice.channel
        {
            self.selected = Some(channel.clone());
        }
        self.remember(&view);
        if let Some((seq, words)) = &view.voice.back.failed
            && *seq > self.not_back
        {
            self.not_back = *seq;
            toast::show(Toast::info("Not back in voice", words.clone()), cx);
        }
        self.whisper_told(&view, old, cx);
        // A join refused for its password: ask (again).
        if let Some(ask) = &view.voice.password
            && ask.seq > self.password_asks
        {
            self.password_asks = ask.seq;
            cx.emit(SessionEvent::Password {
                channel: ask.channel.clone(),
                error: ask.error.clone(),
            });
        }
        // Results of requests: failures as toasts (1.0.0's `act`).
        if let Some((seq, outcome)) = &view.community.result
            && self.results.0.take(connection, *seq)
            && !outcome.ok
            && (!outcome.message.is_empty() || crate::debug::enabled(cx))
        {
            toast::show(
                Toast::danger(
                    "Couldn't do that",
                    crate::debug::error(
                        cx,
                        outcome.message.clone(),
                        format_args!("Community::{:?}: refused", outcome.kind),
                    ),
                ),
                cx,
            );
        }
        if let Some((seq, outcome)) = &view.board.result
            && self.results.1.take(connection, *seq)
            && let invid_core::moderation::Outcome::Refused(why) = outcome
        {
            toast::show(
                Toast::danger(
                    "Couldn't do that",
                    crate::debug::error(cx, why.clone(), format_args!("Moderation::Refused")),
                ),
                cx,
            );
        }
        // Pokes already there when the first view came are not told. The
        // number counted is this connection's: one from an earlier
        // connection (another server's) must not make this view look later.
        self.pokes.follow(connection);
        let first = self.pokes.last() == 0 && old.is_none();
        if let Some(poke) = view.board.pokes.last()
            && self.pokes.take(connection, poke.id)
            && !first
        {
            let note = if poke.unreadable {
                "A note came with it that couldn't be opened.".to_string()
            } else {
                poke.note.clone().unwrap_or_default()
            };
            cx.emit(SessionEvent::Poked(poke.name.clone(), note));
        }
        // A message notification with its sender and text; not for one
        // already there in the first view, as with pokes.
        self.last_alert.follow(connection);
        let fresh = self.last_alert.last() != 0 || old.is_some();
        if let Some(alert) = &view.text.alert
            && self.last_alert.take(connection, alert.seq)
        {
            let on_screen = self.focused && self.visible.as_deref() == Some(alert.channel.as_str());
            if fresh && !on_screen && !self.quiet {
                if let Some(s) = &self.sounds {
                    s.play(if alert.mentioned {
                        "mention"
                    } else {
                        "message"
                    });
                }
                let desktop = self.profile().is_none_or(|p| p.desktop_notifications());
                if desktop {
                    let (title, body) = view.notification(alert);
                    cx.show_system_notification(SystemNotification {
                        tag: NOTIFICATION_TAG.into(),
                        title: title.into(),
                        body: body.into(),
                        actions: Vec::new(),
                    });
                }
            }
        }
    }

    /// Saves the server, and voice channel if any, for the next launch to
    /// go back to (1.0.0's `remember`): from the moment it is connected,
    /// with no channel too. Not while going back to a channel or switching:
    /// the place stays the last one settled.
    fn remember(&mut self, view: &View) {
        let Some(live) = self.live.as_ref().filter(|l| l.connected()) else {
            return;
        };
        if view.voice.joining || view.voice.back.pending {
            return;
        }
        let place = (live.index, view.voice.channel.clone());
        if self.remembered.as_ref() == Some(&place) {
            return;
        }
        let name = (place.1.as_deref())
            .and_then(|id| model::find_channel(&view.channels, id))
            .map(|c| c.name.to_owned());
        // Without a profile (previews and tests) it is only noted.
        let saved = self.backend.as_ref().is_none_or(|b| {
            self.saved.get(place.0).is_some_and(|server| {
                b.profile
                    .save_resume_at(&server.address, place.1.as_deref(), name.as_deref())
                    .is_ok()
            })
        });
        if saved {
            self.remembered = Some(place);
        }
    }

    /// Forgets the place to go back to: the next launch doesn't.
    fn forget(&mut self) {
        self.remembered = None;
        if let Some(b) = &self.backend {
            let _ = b.profile.save_resume(None);
        }
    }

    fn ended(&mut self, error: Error, cx: &mut Context<Self>) {
        let Some(live) = self.live.take() else { return };
        // Kicked, banned, replaced, left or refused while it was open: the
        // next launch doesn't go back. Giving up after the network or the
        // server went away keeps the place, as does a failure before the
        // connection ever opened, such as a launch without a network.
        if forgets(&error, live.opened) {
            self.forget();
        }
        let index = live.index;
        let saved = self.saved.get(index).cloned();
        let name = live
            .view
            .as_ref()
            .map(|v| v.community.server.name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| saved.as_ref().map(|s| s.name.clone()))
            .unwrap_or_default();
        let address = saved.map(|s| s.address).unwrap_or_default();
        let opened = live.opened;
        if let Some(s) = &mut self.sounds {
            s.end(
                match error {
                    Error::Kicked(_) => "kicked",
                    Error::Banned(_) => "banned",
                    _ => "disconnected",
                },
                self.quiet,
            );
        }
        if matches!(error, Error::Left) {
            cx.notify();
            return;
        }
        if !opened && self.link_failed(&error, cx) {
            cx.notify();
            return;
        }
        // Going back on launch didn't work: say so wherever the person is.
        // A server that needs a password is left for them to open.
        if live.launch && !opened {
            if matches!(
                error,
                Error::PasswordRequired | Error::WrongPassword | Error::InviteOver
            ) {
                cx.notify();
                return;
            }
            let server = if name.is_empty() { &address } else { &name };
            let why = match &error {
                Error::Discovery(Failure::Changed(_) | Failure::Untrusted(_)) => {
                    "Its certificate changed. Open Voice to check it.".to_owned()
                }
                other => error_words(other),
            };
            toast::show(
                Toast::info(
                    format!("Couldn't reconnect to {server}"),
                    voice_error(cx, why, &error),
                ),
                cx,
            );
        }
        // Before the connection opened, the connect dialog says what went
        // wrong when it is open.
        if let Some(flow) = self
            .flow
            .as_mut()
            .filter(|f| f.index == Some(index) && !opened)
        {
            flow.busy = false;
            match error {
                Error::Discovery(Failure::Untrusted(f)) => {
                    flow.step = Step::Trust {
                        fingerprint: f,
                        changed: false,
                    };
                }
                Error::Discovery(Failure::Changed(f)) => {
                    flow.step = Step::Trust {
                        fingerprint: f,
                        changed: true,
                    };
                }
                Error::PasswordRequired => {
                    flow.step = Step::Address;
                    flow.needs_password = true;
                    flow.error = None;
                }
                Error::InviteOver => {
                    flow.step = Step::Address;
                    flow.needs_password = true;
                    flow.error = Some(voice_error(cx, error_words(&error), &error));
                }
                Error::WrongPassword => {
                    flow.step = Step::Address;
                    flow.needs_password = true;
                    flow.error = Some(voice_error(
                        cx,
                        "That password is wrong.",
                        &Error::WrongPassword,
                    ));
                }
                other => {
                    flow.step = Step::Address;
                    flow.keys_failed = matches!(other, Error::Credential);
                    flow.error = Some(voice_error(cx, error_words(&other), &other));
                }
            }
            cx.notify();
            return;
        }
        let why = match error {
            Error::Kicked(reason) => Ended::Kicked(reason),
            Error::Banned(reason) => Ended::Banned(reason),
            Error::Replaced => Ended::Replaced,
            Error::Discovery(Failure::Changed(f) | Failure::Untrusted(f)) => Ended::Certificate(f),
            Error::PasswordRequired => Ended::Password(model::Asked::Changed),
            Error::InviteOver => Ended::Password(model::Asked::InviteOver),
            Error::WrongPassword => Ended::Password(model::Asked::Wrong),
            Error::Credential => Ended::DeviceKeys(voice_error(
                cx,
                error_words(&Error::Credential),
                &Error::Credential,
            )),
            Error::Closing(_) | Error::Transport | Error::Timeout if opened => {
                Ended::GaveUp(voice_error(cx, "", &error))
            }
            other => Ended::GaveUp(voice_error(cx, error_words(&other), &other)),
        };
        self.ended = Some(EndedAt {
            index,
            name,
            address,
            why,
        });
        cx.notify();
    }

    /// Leaves the server's voice and text: a deliberate disconnect, which
    /// also forgets where to go back to on the next launch.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        self.task = None;
        self.activity = None;
        self.link_replaced();
        if self.live.take().is_some()
            && let Some(s) = &mut self.sounds
        {
            s.end("disconnected", self.quiet);
        }
        self.forget();
        // An ended page for the same server closes with it (the voice bar's
        // Disconnect after reconnecting gave up).
        if matches!(self.ended.as_ref().map(|e| &e.why), Some(Ended::GaveUp(_))) {
            self.ended = None;
        }
        cx.notify();
    }

    pub fn dismiss_ended(&mut self, cx: &mut Context<Self>) {
        self.ended = None;
        cx.notify();
    }

    pub fn retry_now(&self) {
        if let Some(remote) = self.live.as_ref().and_then(|l| l.remote.as_ref()) {
            remote.retry_now();
        }
    }

    /// Connects to the server where reconnecting gave up, again.
    pub fn try_again(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = self.ended.take() {
            self.connect(e.index, None, None, cx);
        }
    }

    /// Whether the priority speaker key is held.
    pub(super) fn priority(&self, held: bool) {
        #[cfg(test)]
        self.priorities.borrow_mut().push(held);
        if let Some(remote) = self.live.as_ref().and_then(|l| l.remote.as_ref()) {
            remote.priority(held);
        }
    }

    /// Whether the push-to-mute key is held.
    pub(super) fn push_mute(&self, held: bool) {
        #[cfg(test)]
        self.push_mutes.borrow_mut().push(held);
        if let Some(remote) = self.live.as_ref().and_then(|l| l.remote.as_ref()) {
            remote.push_mute(held);
        }
    }

    /// Whether this person's held push-to-talk key is down.
    pub fn push_to_talk(&self, held: Option<bool>) {
        if let Some(remote) = self.live.as_ref().and_then(|l| l.remote.as_ref()) {
            remote.push_to_talk(held);
        }
    }

    /// On launch: back to the server and channel the app closed in, else the
    /// server marked to connect on startup (1.0.0's `connectOnStartup`).
    /// Without a channel to go back to it stays out of voice, as 1.0.0 did.
    /// The network is often not up yet at sign-in, so a server that can't
    /// be reached is tried again on the reconnect schedule.
    pub fn connect_on_startup(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.backend else { return };
        let Some(target) = b.profile.startup_target() else {
            return;
        };
        if target.index < self.saved.len() {
            let feed = b
                .discovery
                .connect_on_launch(target.index, target.channel_id);
            self.follow(target.index, feed, false, cx);
            if let Some(live) = &mut self.live {
                live.launch = true;
            }
        }
    }

    pub fn set_startup(&mut self, index: usize, on: bool, cx: &mut Context<Self>) {
        let Some(b) = &self.backend else {
            if let Some(s) = self.saved.get_mut(index) {
                s.startup = on;
            }
            cx.notify();
            return;
        };
        let Some(server) = self.saved.get(index) else {
            return;
        };
        let job = b.discovery.set_startup(on.then(|| server.address.clone()));
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |session, cx| {
                if let Err(failure) = result {
                    toast::show(
                        Toast::danger(
                            "Couldn't save",
                            discovery_error(
                                cx,
                                "Cannot save to the protected profile.",
                                "set_startup",
                                failure,
                            ),
                        ),
                        cx,
                    );
                }
                session.saved_servers_changed(cx);
            });
        })
        .detach();
    }

    // ---- Bookmarks --------------------------------------------------------------

    /// Who is signed in to Invid.au, if anyone.
    pub fn set_account(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let signed_in = name.is_some();
        if self.bookmarks.account != name || self.bookmarks.signed_in != signed_in {
            self.bookmarks.account = name;
            self.bookmarks.signed_in = signed_in;
            if signed_in {
                self.next_link(cx);
            } else {
                self.links_signed_out();
            }
            cx.notify();
        }
    }

    /// Bookmarks arranged as the manager and the server menu show them.
    pub fn tree(&self) -> Tree {
        self.bookmarks.layout.tree(&self.addresses())
    }

    pub fn addresses(&self) -> Vec<String> {
        self.saved.iter().map(|s| s.address.clone()).collect()
    }

    /// The voice channels of the connected server, remembered for its
    /// default-channel picker.
    fn record_channels(&mut self, view: &View) {
        let Some(address) = self
            .live
            .as_ref()
            .and_then(|l| self.saved.get(l.index))
            .map(|s| s.address.clone())
        else {
            return;
        };
        let channels: Vec<LayoutChannel> = view
            .channels
            .iter()
            .filter_map(model::channel)
            .filter(|c| c.voice)
            .map(|c| LayoutChannel {
                id: c.id.to_owned(),
                name: c.name.to_owned(),
            })
            .collect();
        if channels.is_empty()
            || self
                .seen
                .as_ref()
                .is_some_and(|(a, c)| *a == address && *c == channels)
        {
            return;
        }
        self.seen = Some((address.clone(), channels.clone()));
        self.bookmarks.layout.saw(&address, channels.clone());
        if let Some(b) = &self.backend {
            drop(b.discovery.saw_channels(address, channels));
        }
    }

    /// Saves how bookmarks are arranged here.
    pub fn save_layout(&mut self, layout: Layout, cx: &mut Context<Self>) {
        self.bookmarks.layout = layout.arranged(&self.addresses());
        cx.notify();
        let Some(b) = &self.backend else { return };
        let job = b.discovery.save_layout(self.bookmarks.layout.clone());
        cx.spawn(async move |_, cx| {
            if let Err(failure) = job.await {
                cx.update(|cx| {
                    toast::show(
                        Toast::danger(
                            "Couldn't save",
                            discovery_error(
                                cx,
                                "Cannot save to the protected profile.",
                                "save_layout",
                                failure,
                            ),
                        ),
                        cx,
                    )
                });
            }
        })
        .detach();
    }

    /// A link preview's card for `url`, made by the core on its runtime
    /// (`invid_core::link_preview`). Nothing without a backend.
    pub fn link_preview(
        &self,
        url: String,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<invid_core::link_preview::Card>>>> {
        match self.backend.as_ref() {
            Some(backend) => Box::pin(backend.discovery.link_preview(url)),
            None => Box::pin(std::future::ready(None)),
        }
    }

    /// What a playable link is called, read from its provider; for some
    /// providers there is no answer. Nothing without a backend.
    pub fn media_title(
        &self,
        media: invid_core::watch::Media,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<String>>>> {
        match self.backend.as_ref() {
            Some(backend) => Box::pin(backend.discovery.watch_title(media)),
            None => Box::pin(std::future::ready(None)),
        }
    }

    /// Adds a Watch together link in this device's voice channel, under the
    /// title its provider gives. `card` is its card's, which whoever posted
    /// the link chose: only where the provider gives none.
    pub fn watch_add(
        &mut self,
        media: invid_core::watch::Media,
        card: Option<String>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        self.watch_links.borrow_mut().push(media.clone());
        if self.backend.is_none() {
            return;
        }
        let asked = self.media_title(media.clone());
        cx.spawn(async move |this, cx| {
            let title = watch_title(asked.await, card, &media);
            let _ = this.update(cx, |s, _| {
                s.send(Command::Together(invid_core::watch::Op::Add {
                    url: media.url,
                    title,
                }))
            });
        })
        .detach();
    }

    /// Adds a bookmark. Returns its address, or what to say under the field.
    pub fn add_bookmark(
        &mut self,
        name: String,
        address: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let Some(b) = &self.backend else {
            let Some((host, port)) = invid_core::parse_address(&address) else {
                return Task::ready(Err(add_words(invid_core::AddError::Invalid)));
            };
            let address = format!("{host}:{port}");
            if self.saved.iter().any(|s| s.address == address) {
                return Task::ready(Err(add_words(invid_core::AddError::Duplicate)));
            }
            self.saved.push(saved(&name, &address));
            cx.notify();
            return Task::ready(Ok(address));
        };
        let job = b.discovery.add(&address, &name);
        cx.spawn(async move |this, cx| {
            let index = job.await.map_err(add_words)?;
            this.update(cx, |session, cx| {
                session.refresh_saved();
                cx.notify();
                session.saved.get(index).map(|s| s.address.clone())
            })
            .ok()
            .flatten()
            .ok_or_else(|| add_words(invid_core::AddError::Storage))
        })
    }

    /// Changes a bookmark's name and address. Returns its address, or what
    /// to say under the field.
    pub fn edit_bookmark(
        &mut self,
        address: String,
        name: String,
        new_address: String,
        cx: &mut Context<Self>,
    ) -> Task<Result<String, String>> {
        let Some(b) = &self.backend else {
            let Some((host, port)) = invid_core::parse_address(&new_address) else {
                return Task::ready(Err(add_words(invid_core::AddError::Invalid)));
            };
            let moved = format!("{host}:{port}");
            if moved != address && self.saved.iter().any(|s| s.address == moved) {
                return Task::ready(Err(add_words(invid_core::AddError::Duplicate)));
            }
            if let Some(s) = self.saved.iter_mut().find(|s| s.address == address) {
                s.name = name.trim().to_owned();
                s.address = moved.clone();
            }
            self.bookmarks.layout.readdress(&address, &moved);
            cx.notify();
            return Task::ready(Ok(moved));
        };
        let job = b.discovery.edit(&address, &name, &new_address);
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(add_words);
            let _ = this.update(cx, |session, cx| {
                session.refresh_saved();
                cx.notify();
            });
            result
        })
    }

    /// Forgets a bookmark's certificate and identity.
    pub fn forget_identity(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(address) = self.saved.get(index).map(|s| s.address.clone()) else {
            return;
        };
        let Some(b) = &self.backend else {
            self.bookmarks.info.retain(|i| i.address != address);
            cx.notify();
            return;
        };
        let job = b.discovery.forget(&address);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |session, cx| {
                if let Err(failure) = result {
                    toast::show(
                        Toast::danger(
                            "Couldn't forget the identity",
                            discovery_error(
                                cx,
                                "Cannot save to the protected profile.",
                                "forget",
                                failure,
                            ),
                        ),
                        cx,
                    );
                }
                session.saved_servers_changed(cx);
            });
        })
        .detach();
    }

    /// Settles a sync conflict, then syncs.
    pub fn choose(&mut self, server_id: String, keep_here: bool, cx: &mut Context<Self>) {
        let Some(b) = &self.backend else {
            self.bookmarks
                .pending
                .conflicts
                .retain(|c| c.server_id != server_id);
            cx.notify();
            return;
        };
        let job = b.discovery.choose(&server_id, keep_here);
        let discovery = b.discovery.clone();
        cx.spawn(async move |this, cx| {
            let chosen = job.await;
            // Chosen: it applies now, or on the next round if this one fails.
            if chosen.is_ok() {
                let _ = discovery.sync().await;
            }
            let _ = this.update(cx, |session, cx| {
                if let Err(failure) = chosen {
                    toast::show(
                        Toast::danger(
                            "Couldn't save",
                            discovery_error(
                                cx,
                                "Cannot save to the protected profile.",
                                "choose",
                                failure,
                            ),
                        ),
                        cx,
                    );
                }
                session.saved_servers_changed(cx);
            });
        })
        .detach();
    }

    // ---- The connect dialog ---------------------------------------------------

    /// Opens the connect dialog: for a new address, or for a saved server,
    /// which connects at once.
    pub fn open_connect(&mut self, index: Option<usize>, cx: &mut Context<Self>) {
        let address = index
            .and_then(|i| self.saved.get(i))
            .map(|s| s.address.clone())
            .unwrap_or_default();
        self.flow = Some(Flow {
            index,
            address,
            step: Step::Address,
            needs_password: false,
            busy: index.is_some(),
            error: None,
            keys_failed: false,
        });
        if let Some(i) = index {
            self.connect(i, None, None, cx);
        }
        cx.notify();
    }

    pub fn close_connect(&mut self, cx: &mut Context<Self>) {
        // Closing while it connects for the first time cancels it.
        if let Some(flow) = self.flow.take()
            && flow.busy
            && let Some(live) = &self.live
            && Some(live.index) == flow.index
            && !live.opened
        {
            self.disconnect(cx);
        }
        cx.notify();
    }

    /// The dialog's Connect: saves the address if new, then connects.
    pub fn submit_connect(
        &mut self,
        address: String,
        password: Option<Zeroizing<String>>,
        cx: &mut Context<Self>,
    ) {
        if self.flow.is_none() {
            return;
        }
        if let Some(taken) = self.paste_link(&address, cx) {
            match (taken, self.flow.as_mut()) {
                (Err(words), Some(flow)) => flow.error = Some(words),
                _ => self.flow = None,
            }
            cx.notify();
            return;
        }
        let Some(flow) = self.flow.as_mut() else {
            return;
        };
        let address = address.trim().to_owned();
        if address.is_empty() || address.chars().any(char::is_whitespace) {
            flow.error = Some(
                "Enter the server's address, such as voice.example.com or 203.0.113.10.".into(),
            );
            cx.notify();
            return;
        }
        flow.busy = true;
        flow.error = None;
        flow.keys_failed = false;
        if let Some(i) = self
            .saved
            .iter()
            .position(|s| s.address.eq_ignore_ascii_case(&address))
        {
            flow.index = Some(i);
            // What keeps the dialog on this server when the list changes.
            flow.address = self.saved[i].address.clone();
            self.connect(i, password, None, cx);
            return;
        }
        let Some(b) = &self.backend else { return };
        let job = b.discovery.add(&address, "");
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |session, cx| {
                match result {
                    Ok(index) => {
                        session.refresh_saved();
                        if let Some(flow) = session.flow.as_mut() {
                            flow.index = Some(index);
                            if let Some(server) = session.saved.get(index) {
                                flow.address = server.address.clone();
                            }
                        }
                        session.connect(index, password, None, cx);
                    }
                    Err(e) => {
                        if let Some(flow) = session.flow.as_mut() {
                            flow.busy = false;
                            flow.error = Some(crate::debug::error(
                                cx,
                                add_words(e),
                                format_args!("Discovery::add: {e:?}"),
                            ));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Trust the certificate shown, save it, then connect.
    pub fn trust(
        &mut self,
        index: usize,
        fingerprint: [u8; 32],
        password: Option<Zeroizing<String>>,
        cx: &mut Context<Self>,
    ) {
        let Some(b) = &self.backend else { return };
        let Some(address) = self.saved.get(index).map(|s| s.address.clone()) else {
            return;
        };
        if let Some(flow) = self.flow.as_mut() {
            flow.busy = true;
            flow.error = None;
        }
        // A connection still open to it gives up its place first.
        if self.live.as_ref().is_some_and(|l| l.index == index) {
            self.generation += 1;
            self.task = None;
            self.live = None;
        }
        self.ended = None;
        let job = b.discovery.trust(&address, fingerprint);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |session, cx| {
                match result {
                    Ok(_) => {
                        session.refresh_saved();
                        if let Some(index) = session.saved.iter().position(|s| s.address == address)
                        {
                            session.connect(index, password, None, cx);
                        }
                    }
                    Err(failure) => {
                        let words = match failure {
                            Failure::Changed(_) | Failure::Untrusted(_) => {
                                "The server presented another certificate. Nothing was saved."
                            }
                            Failure::Identity(_) => {
                                "Another bookmark has this identity. Nothing was saved."
                            }
                            Failure::Busy => "Disconnect before changing a bookmark.",
                            Failure::Storage => "Cannot save to the protected profile.",
                            _ => "Unable to reach this server. Nothing was saved.",
                        };
                        let words = discovery_error(cx, words, "trust", failure);
                        match session.flow.as_mut() {
                            Some(flow) => {
                                flow.busy = false;
                                flow.error = Some(words);
                            }
                            None => toast::show(Toast::danger("Couldn't connect", words), cx),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Gives this computer a new device on a server: disconnect, forget the
    /// old keys, connect, then remove the old device.
    pub fn reset_keys(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(address) = self.saved.get(index).map(|saved| saved.address.clone()) {
            self.reset_keys_at(address, cx);
        }
    }

    /// The devices are the signed-in account's (as when connecting), so
    /// this works without a connection, which is when it is offered.
    pub fn reset_keys_at(&mut self, address: String, cx: &mut Context<Self>) {
        let Some(backend) = self.backend.as_ref() else {
            return;
        };
        let signed_in = backend.discovery.signed_in();
        cx.spawn(async move |this, cx| {
            let user = signed_in.await;
            let _ = this.update(cx, |session, cx| match user {
                Ok(Some(user)) => session.reset_keys_for(address, user, cx),
                Ok(None) => toast::show(
                    Toast::danger(
                        "Couldn't reset keys",
                        "Sign in to Invid.au before resetting keys.",
                    ),
                    cx,
                ),
                Err(error) => toast::show(
                    Toast::danger(
                        "Couldn't reset keys",
                        crate::debug::error(
                            cx,
                            "Cannot open the protected profile.".to_owned(),
                            format_args!("Discovery::signed_in: {error:?}"),
                        ),
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }

    fn reset_keys_for(&mut self, address: String, user: u64, cx: &mut Context<Self>) {
        let Some(profile) = self.backend.as_ref().map(|b| b.profile.clone()) else {
            return;
        };
        self.disconnect(cx);
        self.ended = None;
        match profile.reset_keys_at(&address, user) {
            Ok(old) => {
                self.refresh_saved();
                if let Some(index) = self.saved.iter().position(|s| s.address == address) {
                    self.connect(index, None, None, cx);
                }
                if let Some(old) = old {
                    // Removed once connected again, by the server's own check.
                    self.pending_removal = Some(old);
                }
            }
            Err(error) => toast::show(
                Toast::danger(
                    "Couldn't reset keys",
                    crate::debug::io_error(
                        cx,
                        "Cannot open the protected profile.",
                        "NativeProfile::reset_keys_at",
                        &error,
                    ),
                ),
                cx,
            ),
        }
    }

    /// Removes a saved server, disconnecting first when it is the live one.
    pub fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(address) = self.saved.get(index).map(|s| s.address.clone()) else {
            return;
        };
        if self.live.as_ref().is_some_and(|l| l.index == index) {
            self.disconnect(cx);
        }
        if self.ended.as_ref().is_some_and(|e| e.index == index) {
            self.ended = None;
        }
        let elsewhere = self.live.is_some();
        let Some(b) = &self.backend else {
            self.saved.remove(index);
            self.closed_up(index);
            cx.notify();
            return;
        };
        let discovery = b.discovery.clone();
        let timer = cx.background_executor().clone();
        cx.spawn(async move |this, cx| {
            // A session being left gives up its place within moments.
            let mut result = discovery.remove(&address, elsewhere).await;
            for _ in 0..30 {
                if result != Err(Failure::Busy) {
                    break;
                }
                timer.timer(Duration::from_millis(100)).await;
                result = discovery.remove(&address, elsewhere).await;
            }
            let removed = result.is_ok();
            let _ = this.update(cx, |session, cx| {
                match result {
                    Ok(()) => {
                        session.refresh_saved();
                        session.viewed = None;
                    }
                    Err(failure) => toast::show(
                        Toast::danger(
                            "Couldn't remove the server",
                            discovery_error(
                                cx,
                                match failure {
                                    Failure::Busy => {
                                        "It's still disconnecting. Try again in a moment."
                                    }
                                    Failure::Storage => "Cannot save to the protected profile.",
                                    _ => "Unable to remove this server.",
                                },
                                "remove",
                                failure,
                            ),
                        ),
                        cx,
                    ),
                }
                cx.notify();
            });
            // Tell the account's other devices, if its servers are synced.
            if removed && discovery.sync().await == Ok(true) {
                let _ = this.update(cx, |session, cx| {
                    session.saved_servers_changed(cx);
                });
            }
        })
        .detach();
    }

    /// The saved servers after `index` moved up by one when it was removed.
    fn closed_up(&mut self, index: usize) {
        self.viewed = None;
        let live = self.live.as_mut().map(|l| &mut l.index);
        let ended = self.ended.as_mut().map(|e| &mut e.index);
        for at in live.into_iter().chain(ended) {
            if *at > index {
                *at -= 1;
            }
        }
    }

    // ---- Settings kept with the profile ----------------------------------------

    pub fn collapsed(&self) -> Vec<String> {
        match (self.profile(), self.view()) {
            (Some(p), Some(v)) => p.collapsed(&v.community.server.id),
            _ => Vec::new(),
        }
    }

    pub fn save_collapsed(&self, ids: &[String]) {
        if let (Some(p), Some(v)) = (self.profile(), self.view()) {
            let _ = p.save_collapsed(&v.community.server.id, ids);
        }
    }

    /// Channels and categories in the live view, for menus and dialogs.
    pub fn rows(&self) -> Arc<Vec<Row>> {
        self.view().map(|v| v.channels.clone()).unwrap_or_default()
    }
}

/// Whether a connection ending with `error` forgets the place to go back
/// to on the next launch (1.0.0's `end`). Only once it had opened: a
/// launch that fails, for whatever reason, keeps it for the next.
pub fn forgets(error: &Error, opened: bool) -> bool {
    matches!(error, Error::Left) || (opened && !error.retryable())
}

fn discovery_error(
    cx: &App,
    friendly: impl Into<String>,
    operation: &str,
    failure: Failure,
) -> String {
    use crate::debug::error;
    match failure {
        Failure::Changed(_) => error(
            cx,
            friendly,
            format_args!("Discovery::{operation}: Changed"),
        ),
        Failure::Untrusted(_) => error(
            cx,
            friendly,
            format_args!("Discovery::{operation}: Untrusted"),
        ),
        other => error(
            cx,
            friendly,
            format_args!("Discovery::{operation}: {other:?}"),
        ),
    }
}

fn voice_error(cx: &App, friendly: impl Into<String>, failure: &Error) -> String {
    use crate::debug::error;
    match failure {
        Error::Discovery(failure) => discovery_error(cx, friendly, "connect", *failure),
        Error::Kicked(_) => error(cx, friendly, format_args!("Voice::Kicked")),
        Error::Banned(_) => error(cx, friendly, format_args!("Voice::Banned")),
        Error::Closing(_) => error(cx, friendly, format_args!("Voice::Closing")),
        Error::TooManyDevices(_) => error(cx, friendly, format_args!("Voice::TooManyDevices")),
        Error::InviteInvalid(_) => error(cx, friendly, format_args!("Voice::InviteInvalid")),
        other => error(cx, friendly, format_args!("Voice::{other:?}")),
    }
}

/// A refusal or failure, in words for the person.
pub fn error_words(error: &Error) -> String {
    use invid_core::account::Error as Account;
    match error {
        Error::Account(Account::Expired) => "Sign in to Invid to connect to voice servers.",
        Error::Account(Account::Storage) => "Cannot open the protected account.",
        Error::Account(_) => "Unable to get a voice pass from Invid. Try again.",
        Error::Credential => "This computer's encryption keys for this server can't be used. Reset the keys for this server to continue.",
        Error::PasswordRequired => "This server needs a password.",
        Error::WrongPassword => "That password is wrong.",
        Error::InviteOver => model::INVITE_OVER,
        Error::Discovery(Failure::Identity(_)) | Error::Identity => {
            "This server's identity doesn't match the one saved."
        }
        Error::Discovery(Failure::Protocol) => "This server runs a version Invid Desktop can't use.",
        Error::Discovery(Failure::Storage) => "Cannot save to the protected profile.",
        Error::Discovery(_) | Error::Transport => "Unable to reach this server.",
        Error::Full => "The server is full.",
        Error::Banned(_) => "You're banned from this server.",
        Error::SlowDown => "Too many attempts. Try again later.",
        Error::Timeout => "The connection timed out.",
        Error::Kicked(_) => "You were removed from the server.",
        Error::Replaced => "This device connected from another window.",
        Error::Closing(_) => "The server is restarting.",
        Error::TooManyDevices(message) if !message.is_empty() => return message.clone(),
        Error::TooManyDevices(_) => "This account has too many devices on this server.",
        Error::Unavailable => "The server is unavailable.",
        Error::Registration | Error::BadPass | Error::Invalid => {
            "The server refused this device. Try again."
        }
        Error::InviteInvalid(message) if !message.is_empty() => return message.clone(),
        Error::InviteInvalid(_) => "This invite is no longer valid.",
        Error::Left => "You left this server.",
    }
    .into()
}

fn add_words(error: invid_core::AddError) -> String {
    use invid_core::AddError;
    match error {
        AddError::Busy => "Another change is being saved. Try again in a moment.",
        AddError::Full => "You can keep up to 20 bookmarks. Remove one first.",
        AddError::Storage => "Cannot save to the protected profile.",
        AddError::Duplicate => "Another bookmark has this address.",
        _ => "Enter the server's address, such as voice.example.com or 203.0.113.10.",
    }
    .into()
}

/// The voice tool's signal for the title bar.
pub fn signal(session: &VoiceSession) -> crate::state::VoiceSignal {
    use crate::state::VoiceSignal;
    let Some(live) = &session.live else {
        return if matches!(
            session.ended.as_ref().map(|e| &e.why),
            Some(Ended::GaveUp(_))
        ) {
            VoiceSignal::Lost
        } else {
            VoiceSignal::Idle
        };
    };
    match &live.phase {
        Some(Phase::Reconnecting(r)) if r.offline => VoiceSignal::Offline,
        Some(_) => VoiceSignal::Waiting,
        None => {
            let mentions: usize = live
                .view
                .as_ref()
                .map(|v| v.text.badges.values().map(|b| b.mentions).sum())
                .unwrap_or(0);
            if mentions > 0 {
                VoiceSignal::Mentions(mentions)
            } else {
                VoiceSignal::Connected
            }
        }
    }
}

/// The tray icon's voice state, chosen as 1.0.0's App.tsx did: only in a
/// channel with voice working; deafened first, then muted (by oneself, an
/// admin, the push-to-mute key, or a channel that doesn't let this person
/// speak), then speaking or not. Anything else, reconnecting included, is
/// `Off`.
pub fn tray_voice(session: &VoiceSession) -> crate::state::TrayVoice {
    use crate::state::TrayVoice;
    let Some(view) = super::mute::live_view(session) else {
        return TrayVoice::Off;
    };
    let v = &view.voice;
    let Some(channel) = v.channel.as_deref().filter(|_| v.secured) else {
        return TrayVoice::Off;
    };
    // 1.0.0's `maySpeak`.
    let me = view.board.standing.me;
    let listed = view
        .members
        .iter()
        .find(|m| m.id == me)
        .filter(|m| m.channel_id.as_deref() == Some(channel));
    let may_speak = !v.server_muted
        && listed.is_some_and(|m| !m.server_muted)
        && view.channels.iter().any(
            |row| matches!(row, Row::Voice { id, can_speak, .. } if id == channel && *can_speak),
        );
    if v.deafened {
        TrayVoice::Deafened
    } else if v.muted || session.hotkeys.push_muted() || !may_speak {
        TrayVoice::Muted
    } else if v.talking {
        TrayVoice::Speaking
    } else {
        TrayVoice::Silent
    }
}

/// Saved servers as the preview and tests describe them.
pub fn saved(name: &str, address: &str) -> Saved {
    Saved {
        name: name.into(),
        address: address.into(),
        startup: false,
    }
}

/// Whether a member is timed out now, by the wall clock.
pub fn timed_out(until: Option<u64>) -> bool {
    until.is_some_and(|t| t > now_ms())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture's live view, with this device in `channel`.
    fn ready(s: &VoiceSession, channel: Option<&str>, joining: bool) -> Option<Update> {
        let mut view = s.view().cloned().unwrap();
        view.voice.channel = channel.map(Into::into);
        view.voice.joining = joining;
        Some(Update::Ready(view))
    }

    #[gpui::test]
    fn a_fresh_connect_joins_the_bookmarks_default_channel(cx: &mut gpui::TestAppContext) {
        use invid_core::bookmark_layout::Channel;
        // gaming, a channel gone since, or none: the last two land in Lobby.
        for (chosen, joined) in [
            (Some("gaming"), "gaming"),
            (Some("gone"), "lobby"),
            (None, "lobby"),
        ] {
            let session = cx.update(|cx| super::super::fixtures::session("voice-bookmarks", cx));
            session.update(cx, |s, cx| {
                if let Some(id) = chosen {
                    s.bookmarks.layout.channels.insert(
                        "voice.invid.au:9987".into(),
                        Channel {
                            id: id.into(),
                            name: id.into(),
                        },
                    );
                }
                let mut view = s.view().cloned().unwrap();
                view.voice.channel = None;
                let mut members = (*view.members).clone();
                for m in &mut members {
                    m.channel_id = None;
                }
                view.members = Arc::new(members);
                let live = s.live.as_mut().unwrap();
                live.opened = false;
                live.land = true;
                s.apply(Some(Update::Ready(view)), cx);
                assert_eq!(*s.joins.borrow(), [joined], "{chosen:?}");
            });
        }
    }

    #[gpui::test]
    fn a_new_servers_dialog_stays_with_it_when_the_list_changes(cx: &mut gpui::TestAppContext) {
        let session = cx.update(|cx| super::super::fixtures::session("voice-bookmarks", cx));
        session.update(cx, |s, cx| {
            // Typed as a new address, then trusted: the list is read again
            // in between, with another server in front of it.
            let address = s.saved[0].address.clone();
            s.open_connect(None, cx);
            s.submit_connect(address.to_uppercase(), None, cx);
            let mut list = s.saved.clone();
            list.insert(0, saved("Another", "another.example:9987"));
            s.adopt_saved(list);
            let live = s.live.as_mut().unwrap();
            live.opened = false;
            assert_eq!(live.index, 1);
            assert_eq!(s.flow.as_ref().unwrap().index, Some(1));
            // The dialog asks for the password, not the page behind it.
            s.ended(Error::PasswordRequired, cx);
            let flow = s.flow.as_ref().unwrap();
            assert!(flow.needs_password && !flow.busy);
            assert!(s.ended.is_none());
        });
    }

    #[gpui::test]
    fn the_place_to_go_back_to_is_saved_once_connected_and_forgotten_by_refusals(
        cx: &mut gpui::TestAppContext,
    ) {
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            // Connected without a voice channel: the server is saved.
            s.apply(ready(s, None, false), cx);
            assert_eq!(s.remembered, Some((0, None)));
            // Switching: the last settled place stays until it lands.
            let channel = s.view().unwrap().channels.iter().find_map(model::channel);
            let channel = channel.unwrap().id.to_owned();
            s.apply(ready(s, None, true), cx);
            assert_eq!(s.remembered, Some((0, None)));
            s.apply(ready(s, Some(&channel), false), cx);
            assert_eq!(s.remembered, Some((0, Some(channel.clone()))));
            // Kicked: the next launch doesn't go back.
            s.apply(Some(Update::Ended(Error::Kicked("spam".into()))), cx);
            assert_eq!(s.remembered, None);
        });
        for (error, kept) in [
            (Error::Transport, true),
            (Error::Closing(String::new()), true),
            (Error::Banned(String::new()), false),
            (Error::Replaced, false),
            (Error::Left, false),
            (Error::Discovery(Failure::Changed([0; 32])), false),
        ] {
            let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
            session.update(cx, |s, cx| {
                s.apply(ready(s, None, false), cx);
                s.apply(Some(Update::Ended(error.clone())), cx);
                assert_eq!(s.remembered.is_some(), kept, "{error:?}");
            });
        }
        // Before it ever opened (a launch without a network, or refused at
        // the door), the place is kept for the next launch.
        assert!(!forgets(&Error::Transport, false));
        assert!(!forgets(&Error::Banned(String::new()), false));
        assert!(forgets(&Error::Banned(String::new()), true));
    }

    #[gpui::test]
    fn a_launch_that_cant_go_back_says_so_except_for_a_password(cx: &mut gpui::TestAppContext) {
        for (error, told) in [
            (
                Error::Discovery(Failure::Changed([0; 32])),
                Some("Its certificate changed. Open Voice to check it."),
            ),
            (Error::Transport, Some("Unable to reach this server.")),
            (Error::PasswordRequired, None),
        ] {
            let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
            cx.update(crate::ui::toast::dismiss);
            session.update(cx, |s, cx| {
                let live = s.live.as_mut().unwrap();
                (live.launch, live.opened) = (true, false);
                s.apply(Some(Update::Ended(error.clone())), cx);
            });
            let shown = cx.update(|cx| crate::ui::toast::showing(cx));
            assert_eq!(
                shown.map(|t| (t.title.to_string(), t.message.to_string())),
                told.map(|m| ("Couldn't reconnect to Friday Night Squad".into(), m.into())),
                "{error:?}"
            );
        }
    }

    #[gpui::test]
    fn not_back_in_voice_is_told_once(cx: &mut gpui::TestAppContext) {
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            let mut view = s.view().cloned().unwrap();
            view.voice.back.failed =
                Some((1, "Lobby is full, so you weren't put back in voice.".into()));
            s.apply(Some(Update::Ready(view.clone())), cx);
        });
        let shown = cx.update(|cx| crate::ui::toast::showing(cx)).unwrap();
        assert_eq!(shown.title.as_ref(), "Not back in voice");
        cx.update(crate::ui::toast::dismiss);
        session.update(cx, |s, cx| s.apply(ready(s, None, false), cx));
        assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_none());
    }

    #[gpui::test]
    fn a_reconnect_numbers_results_again(cx: &mut gpui::TestAppContext) {
        use invid_core::moderation::Outcome;
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let refused = |s: &VoiceSession, connection, seq| {
            let mut view = s.view().cloned().unwrap();
            view.voice.connection = connection;
            view.board.result = Some((seq, Outcome::Refused("Not allowed.".into())));
            Some(Update::Ready(view))
        };
        session.update(cx, |s, cx| s.apply(refused(s, 1, 3), cx));
        assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_some());
        cx.update(crate::ui::toast::dismiss);
        // The same result again on the same connection: told once.
        session.update(cx, |s, cx| s.apply(refused(s, 1, 3), cx));
        assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_none());
        // After a reconnect the core numbers from 1 again.
        session.update(cx, |s, cx| s.apply(refused(s, 2, 1), cx));
        let shown = cx.update(|cx| crate::ui::toast::showing(cx)).unwrap();
        assert_eq!(shown.title.as_ref(), "Couldn't do that");
    }

    #[gpui::test]
    fn pokes_are_numbered_per_connection_and_a_first_view_tells_none(
        cx: &mut gpui::TestAppContext,
    ) {
        use invid_core::moderation::Poke;
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = told.clone();
        cx.update(|cx| {
            cx.subscribe(&session, move |_, event: &SessionEvent, _| {
                if let SessionEvent::Poked(name, _) = event {
                    log.borrow_mut().push(name.clone());
                }
            })
            .detach()
        });
        let poked = |s: &VoiceSession, connection, id, name: &str| {
            let mut view = s.view().cloned().unwrap();
            view.voice.connection = connection;
            view.board.pokes = vec![Poke {
                id,
                from: 2,
                name: name.into(),
                at: 0,
                note: None,
                unreadable: false,
            }];
            Some(Update::Ready(view))
        };
        session.update(cx, |s, cx| s.apply(poked(s, 1, 3, "ana"), cx));
        session.update(cx, |s, cx| s.apply(poked(s, 1, 3, "ana"), cx));
        // After a reconnect the core numbers from 1 again.
        session.update(cx, |s, cx| s.apply(poked(s, 2, 1, "bo"), cx));
        assert_eq!(*told.borrow(), ["ana", "bo"]);
        // A connection opened afresh: a poke in its first view was there
        // before it, however far the last connection had counted.
        session.update(cx, |s, cx| {
            let update = poked(s, 3, 1, "cy");
            s.live.as_mut().unwrap().view = None;
            s.apply(update, cx)
        });
        assert_eq!(*told.borrow(), ["ana", "bo"]);
        // The next one on it is told.
        session.update(cx, |s, cx| s.apply(poked(s, 3, 2, "di"), cx));
        assert_eq!(*told.borrow(), ["ana", "bo", "di"]);
    }

    #[gpui::test]
    fn removing_a_server_keeps_the_others_in_place(cx: &mut gpui::TestAppContext) {
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            s.saved = ["a:1", "b:2", "c:3"]
                .map(|address| Saved {
                    name: String::new(),
                    address: address.into(),
                    startup: false,
                })
                .into();
            s.live.as_mut().unwrap().index = 2;
            s.remove(0, cx);
            // Still connected, to the same server.
            assert_eq!(s.live.as_ref().unwrap().index, 1);
            assert_eq!(s.viewed(), Some(1));
            assert_eq!(s.saved[1].address, "c:3");
            // Nothing there: nothing happens.
            s.remove(7, cx);
            assert_eq!(s.saved.len(), 2);
            // The connected one, then the last: the list may be empty.
            s.remove(1, cx);
            assert!(s.live.is_none());
            s.remove(0, cx);
            assert!(s.saved.is_empty() && s.viewed().is_none());
        });
    }

    #[gpui::test]
    fn the_tray_follows_voice_as_1_0_0_chose(cx: &mut gpui::TestAppContext) {
        use crate::state::TrayVoice;
        use invid_core::voice_settings::HotkeyAction;
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, _| {
            fn voice(s: &mut VoiceSession) -> &mut invid_core::voice::Voice {
                &mut s.live.as_mut().unwrap().view.as_mut().unwrap().voice
            }
            assert_eq!(tray_voice(s), TrayVoice::Silent);
            voice(s).talking = true;
            assert_eq!(tray_voice(s), TrayVoice::Speaking);
            // Muted outranks speaking, deafened outranks both.
            voice(s).muted = true;
            assert_eq!(tray_voice(s), TrayVoice::Muted);
            voice(s).deafened = true;
            assert_eq!(tray_voice(s), TrayVoice::Deafened);
            (voice(s).muted, voice(s).deafened) = (false, false);
            // An admin's mute, and the push-to-mute key held.
            voice(s).server_muted = true;
            assert_eq!(tray_voice(s), TrayVoice::Muted);
            voice(s).server_muted = false;
            s.hotkeys.mark(HotkeyAction::PushToMute, true);
            assert_eq!(tray_voice(s), TrayVoice::Muted);
            s.hotkeys.mark(HotkeyAction::PushToMute, false);
            assert_eq!(tray_voice(s), TrayVoice::Speaking);
            // Another saved server on screen changes nothing.
            s.viewed = Some(1);
            assert_eq!(tray_voice(s), TrayVoice::Speaking);
            // Not secured yet, out of the channel, reconnecting, or ended:
            // the app's own picture.
            voice(s).secured = false;
            assert_eq!(tray_voice(s), TrayVoice::Off);
            voice(s).secured = true;
            voice(s).channel = None;
            assert_eq!(tray_voice(s), TrayVoice::Off);
            voice(s).channel = Some("lobby".into());
            s.live.as_mut().unwrap().phase = Some(Phase::Reconnecting(Reconnect::default()));
            assert_eq!(tray_voice(s), TrayVoice::Off);
            s.live.as_mut().unwrap().phase = None;
            assert_eq!(tray_voice(s), TrayVoice::Speaking);
            s.live = None;
            assert_eq!(tray_voice(s), TrayVoice::Off);
        });
    }

    #[gpui::test]
    fn a_channel_that_wont_let_this_person_speak_shows_muted(cx: &mut gpui::TestAppContext) {
        use crate::state::TrayVoice;
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, _| {
            let view = s.live.as_mut().unwrap().view.as_mut().unwrap();
            let mut lobby = super::super::fixtures::voice_row("lobby", "Lobby", true);
            if let Row::Voice { can_speak, .. } = &mut lobby {
                *can_speak = false;
            }
            view.channels = Arc::new(vec![lobby]);
            assert_eq!(tray_voice(s), TrayVoice::Muted);
        });
    }

    #[gpui::test]
    fn held_keys_are_let_go_while_reconnecting(cx: &mut gpui::TestAppContext) {
        use invid_core::voice_settings::HotkeyAction::{PrioritySpeaker, PushToMute};
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            s.hotkey(PrioritySpeaker, true, cx);
            s.hotkey(PushToMute, true, cx);
            s.apply(Some(Update::Reconnecting(1)), cx);
            assert!(super::super::mute::live_view(s).is_none());
            s.hotkey(PrioritySpeaker, false, cx);
            s.hotkey(PushToMute, false, cx);
            assert_eq!(*s.priorities.borrow(), [true, false]);
            assert_eq!(*s.push_mutes.borrow(), [true, false]);
        });
    }

    #[test]
    fn everyones_queue_gets_the_providers_title() {
        let media = invid_core::watch::parse("https://youtu.be/M7lc1UVf-VE").unwrap();
        let title = |provider: Option<&str>, card: Option<&str>| {
            watch_title(provider.map(Into::into), card.map(Into::into), &media)
        };
        // Whoever posts a link can put any words on its card.
        assert_eq!(title(Some("The video"), Some("Free gifts")), "The video");
        assert_eq!(title(None, Some(" A\n card\n ")), "A card");
        assert_eq!(title(None, Some(&"a".repeat(999))).chars().count(), 200);
        for card in [None, Some(" \n")] {
            assert_eq!(title(None, card), media.short_url());
        }
    }
}
