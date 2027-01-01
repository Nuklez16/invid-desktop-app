//! The state behind Voice mode (1.0.0's `useVoiceUi` and the parts of
//! `VoiceClient` the screens read): saved servers, the server on screen, the
//! live Connections and their views from the core, why one ended, the
//! connect dialog's steps, drafts, pictures, sounds and notifications.
//! One per window, so it survives switching to Messages and back. Views
//! observe it; nothing here blocks the UI thread.
pub mod checks;
pub mod connections;
mod icons;
pub mod links;

pub use connections::{EndedAt, Live, ServerSignal, ServerState};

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
    discovery::{BookmarkInfo, Discovery, Failure, Open, Status},
    migration::NativeProfile,
    server_password::SavedPassword,
    session::{Error, Feed, Needs, Remote, Update, View},
    sidebar::Row,
    voice::Command,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// What the tags of voice message notifications start with: the server's
/// address follows, so a newer one replaces that server's last.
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
    /// The address of the saved server being connected to, once known. The
    /// dialog stays with it, whatever server is on screen.
    pub server: Option<String>,
    /// What the address field starts with.
    pub address: String,
    pub step: Step,
    pub needs_password: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub keys_failed: bool,
    /// The voice channel to join there, through every step.
    pub channel: Option<String>,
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
    /// The bookmarks this account saved a password for on this computer.
    pub passwords: Vec<SavedPassword>,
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

    /// Whether a password is saved for the bookmark at `address`, and
    /// whether the server refused it. What it is, nothing here knows.
    pub fn password(&self, address: &str) -> Option<&SavedPassword> {
        self.passwords.iter().find(|p| p.address == address)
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
        /// The server's address.
        server: String,
        channel: String,
        error: Option<String>,
    },
    /// An invite link was opened: its dialog is in Voice mode.
    LinkOpened,
    /// A Connection the person asked for is being opened: its server is the
    /// one on screen.
    Opening,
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
    /// The number of the last numbered webhook request, on any server.
    webhook_requests: u64,
    /// The same for bots.
    bot_requests: u64,
    pub saved: Vec<Saved>,
    pub bookmarks: Bookmarks,
    /// The channels last recorded for the default-channel picker, by server.
    seen: HashMap<String, Vec<LayoutChannel>>,
    /// The server on screen, by its address; None falls back (`viewed()`).
    viewed: Option<String>,
    /// The server voice last went to, while it is there (`in_voice()`).
    voice: Option<String>,
    /// Every Connection, by its server's address.
    connections: HashMap<String, Live>,
    /// Why the others ended, by address, until they are opened again.
    ended: HashMap<String, EndedAt>,
    /// The servers the person disconnected from: not opened again by
    /// themselves in this run.
    closed: HashSet<String>,
    /// Bookmarks were synced since signing in, so the ones that stay
    /// connected may be opened.
    synced: bool,
    /// The server whose whisper lists the hotkeys are bound for: the one
    /// voice acts on.
    hotkeys_on: Option<String>,
    /// The channel whose text is shown on each server, by address.
    selected: HashMap<String, String>,
    /// The voice channel chosen on a server that isn't connected, to join
    /// once it is: the server's address and the channel.
    wanted: Option<(String, String)>,
    /// What the servers that aren't connected said of themselves.
    checks: checks::Checks,
    pub flow: Option<Flow>,
    /// "Save password on this computer", as last clicked in the form that
    /// asks for a password; None as it opened (`saves_typed`).
    save_typed: Option<bool>,
    /// The invite link opened, and one waiting.
    links: links::Links,
    /// Unsent text per channel, by the server's address and the channel:
    /// two servers may use the same channel ids.
    pub drafts: HashMap<(String, String), String>,
    pub pictures: gpui::Entity<Pictures>,
    /// The servers' own icons.
    icons: icons::Icons,
    pub(super) sounds: Option<Sounds>,
    pub hotkeys: super::hotkeys::Hotkeys,
    generation: u64,
    /// Tells servers with an AFK channel the person is active.
    activity: Option<Task<()>>,
    /// The window has the focus, and the channel shown on screen.
    pub focused: bool,
    pub visible: Option<String>,
    /// Notifications and sounds are muted from the tray.
    pub quiet: bool,
    /// The overlay's settings, as saved.
    pub overlay: invid_core::voice_settings::Overlay,
    /// A fixed "now" for previews, so captures don't change.
    pub frozen: Option<Instant>,
    /// A fixture's next reconnect attempt, after `frozen`.
    pub fixture_retry: Option<Duration>,
    /// The place last saved for the next launch, so an unchanged one is
    /// not written again.
    remembered: Option<(String, Option<String>)>,
    /// The passwords saved (the server, and what), for tests.
    #[cfg(test)]
    pub kept_passwords: std::cell::RefCell<Vec<(String, String)>>,
    /// The Connections opened, for tests: the server, and for whom.
    #[cfg(test)]
    pub opened: std::cell::RefCell<Vec<(String, &'static str)>>,
    /// The servers being checked, to be answered by the test.
    #[cfg(test)]
    pub asks: std::cell::RefCell<Vec<Ask>>,
    /// The sounds for changes on each server, for tests.
    #[cfg(test)]
    pub heard: std::cell::RefCell<Vec<(String, &'static str)>>,
    /// The message notifications shown (tag, title), for tests.
    #[cfg(test)]
    pub notified: std::cell::RefCell<Vec<(String, String)>>,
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
    /// Channels opened, and messages gone to, for tests.
    #[cfg(test)]
    pub texts: std::cell::RefCell<Vec<String>>,
    #[cfg(test)]
    pub shows: std::cell::RefCell<Vec<invid_core::text::Show>>,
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

/// A check a test answers: the server asked, and where its answer goes.
#[cfg(test)]
pub type Ask = (
    String,
    futures_channel::oneshot::Sender<Result<Status, Failure>>,
);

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
            if this.connections.is_empty() {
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
        this.load_icons(cx);
        this
    }

    fn blank(pictures: gpui::Entity<Pictures>, _cx: &mut Context<Self>) -> Self {
        Self {
            backend: None,
            saved: Vec::new(),
            bookmarks: Bookmarks::default(),
            seen: HashMap::new(),
            viewed: None,
            voice: None,
            connections: HashMap::new(),
            ended: HashMap::new(),
            closed: HashSet::new(),
            synced: false,
            hotkeys_on: None,
            selected: HashMap::new(),
            wanted: None,
            checks: Default::default(),
            flow: None,
            save_typed: None,
            #[cfg(test)]
            kept_passwords: Default::default(),
            links: Default::default(),
            webhook_requests: 0,
            bot_requests: 0,
            drafts: HashMap::new(),
            pictures,
            icons: Default::default(),
            sounds: None,
            generation: 0,
            activity: None,
            focused: true,
            visible: None,
            quiet: false,
            overlay: Default::default(),
            frozen: None,
            fixture_retry: None,
            remembered: None,
            #[cfg(test)]
            opened: Default::default(),
            #[cfg(test)]
            asks: Default::default(),
            #[cfg(test)]
            heard: Default::default(),
            #[cfg(test)]
            notified: Default::default(),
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
            texts: Default::default(),
            #[cfg(test)]
            shows: Default::default(),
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
        if let Some(live) = live {
            this.fixture_live(live);
        }
        if let Some(ended) = ended {
            this.fixture_ended(ended);
        }
        this.frozen = Some(Instant::now());
        this
    }

    /// Has a Connection of a fixture session be over.
    pub fn fixture_ended(&mut self, ended: EndedAt) {
        self.ended.insert(ended.address.clone(), ended);
    }

    /// Adds a Connection to a fixture session: to its first saved server
    /// when `live` names none.
    pub fn fixture_live(&mut self, mut live: Live) {
        if live.address.is_empty()
            && let Some(first) = self.saved.first()
        {
            live.address = first.address.clone();
        }
        // The channel on screen is the one whose text the view holds.
        if let Some(channel) = live.view.as_ref().and_then(|v| v.text.channel.clone()) {
            self.selected.insert(live.address.clone(), channel);
        }
        self.connections.insert(live.address.clone(), live);
    }

    /// Takes a Connection out of a fixture session.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_live_gone(&mut self, address: &str) {
        self.connections.remove(address);
    }

    /// The view of a fixture's Connection to `address`, to change.
    #[cfg(any(test, feature = "preview"))]
    pub fn fixture_view(&mut self, address: &str) -> Option<&mut View> {
        self.connections.get_mut(address)?.view.as_mut()
    }

    /// The Connection voice acts on, to change.
    #[cfg(any(test, feature = "preview"))]
    pub fn live_mut(&mut self) -> Option<&mut Live> {
        let address = self.voice_address()?;
        self.connections.get_mut(&address)
    }

    /// Has a fixture's Connection be to another saved server, now on screen.
    #[cfg(test)]
    pub fn move_live_for_test(&mut self, index: usize) {
        let address = self.voice_address().expect("a connection");
        let mut live = self.connections.remove(&address).expect("a connection");
        live.address = self.saved[index].address.clone();
        self.viewed = Some(live.address.clone());
        self.connections.insert(live.address.clone(), live);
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

    /// Takes a changed list of saved servers. One with a Connection stays in
    /// it until that is closed, as does one being joined.
    fn adopt_saved(&mut self, mut saved: Vec<Saved>) {
        // What is on screen stays there, wherever its row went.
        if self.here() {
            self.viewed = Some(self.viewed_address());
        }
        for row in &self.saved {
            if self.connections.contains_key(&row.address)
                && !saved.iter().any(|s| s.address == row.address)
            {
                saved.push(row.clone());
            }
        }
        let known = |address: &String| saved.iter().any(|s| s.address == *address);
        self.viewed = self.viewed.take().filter(known);
        self.ended.retain(|address, _| known(address));
        self.closed.retain(known);
        self.checks.retain(known);
        self.icons.retain(known);
        self.bookmarks.passwords.retain(|p| known(&p.address));
        self.remembered = self.remembered.take().filter(|(a, _)| known(a));
        self.saved = saved;
    }

    pub fn saved_servers_changed(&mut self, cx: &mut Context<Self>) {
        self.refresh_saved();
        self.refresh_passwords(cx);
        cx.notify();
    }

    // ---- Saved passwords ----------------------------------------------------

    /// Asks the core again which bookmarks have a password saved.
    fn refresh_passwords(&mut self, cx: &mut Context<Self>) {
        let Some(b) = &self.backend else { return };
        let job = b.discovery.saved_passwords();
        cx.spawn(async move |this, cx| {
            let passwords = job.await;
            let _ = this.update(cx, |session, cx| {
                if session.bookmarks.passwords != passwords && session.bookmarks.signed_in {
                    session.bookmarks.passwords = passwords;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Whether the password typed for the server at `address` is to be
    /// saved: as clicked, else as it was for this server.
    pub fn saves_typed(&self, address: &str) -> bool {
        (self.save_typed).unwrap_or_else(|| self.bookmarks.password(address).is_some())
    }

    /// "Save password on this computer" was clicked.
    pub fn set_save_typed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.save_typed = Some(on);
        cx.notify();
    }

    /// Saves a bookmark's password on this computer, in place of the last
    /// one. A server that was waiting for it is connected again if it stays
    /// connected.
    pub fn save_password(
        &mut self,
        address: &str,
        password: Zeroizing<String>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        (self.kept_passwords.borrow_mut()).push((address.to_owned(), password.to_string()));
        let server = (self.connection(address).and_then(Live::now))
            .map(|v| v.community.server.id.clone())
            .filter(|id| !id.is_empty());
        let address = address.to_owned();
        let Some(b) = &self.backend else {
            self.password_saved(&address, cx);
            return;
        };
        let job = (b.discovery).save_password(address.clone(), server, password);
        cx.spawn(async move |this, cx| {
            let saved = job.await;
            let _ = this.update(cx, |session, cx| match saved {
                Ok(()) => session.password_saved(&address, cx),
                Err(failure) => session.password_not_changed("save_password", failure, cx),
            });
        })
        .detach();
    }

    fn password_saved(&mut self, address: &str, cx: &mut Context<Self>) {
        self.bookmarks.passwords.retain(|p| p.address != address);
        self.bookmarks.passwords.push(SavedPassword {
            address: address.to_owned(),
            refused: false,
        });
        if (self.ended_at(address)).is_some_and(|e| matches!(e.why, Ended::Password(_))) {
            self.ended.remove(address);
            self.closed.remove(address);
            self.keep_up(cx);
        }
        cx.notify();
    }

    /// Deletes a bookmark's saved password. A Connection made with it stays.
    pub fn forget_password(&mut self, address: &str, cx: &mut Context<Self>) {
        let address = address.to_owned();
        let forgotten = move |session: &mut Self, address: &str, cx: &mut Context<Self>| {
            (session.bookmarks.passwords).retain(|p| p.address != address);
            cx.notify();
        };
        let Some(b) = &self.backend else {
            forgotten(self, &address, cx);
            return;
        };
        let job = b.discovery.forget_password(address.clone());
        cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |session, cx| match done {
                Ok(()) => forgotten(session, &address, cx),
                Err(failure) => session.password_not_changed("forget_password", failure, cx),
            });
        })
        .detach();
    }

    fn password_not_changed(&self, operation: &str, failure: Failure, cx: &mut Context<Self>) {
        let words = "Cannot save to the protected profile.";
        let words = discovery_error(cx, words, operation, failure);
        toast::show(
            Toast::danger("Couldn't change the saved password", words),
            cx,
        );
    }

    /// The server took the password it was opened with: saved now if the
    /// person chose that, and one saved before is deleted if they chose not
    /// to any more.
    fn settle_typed(&mut self, address: &str, cx: &mut Context<Self>) {
        let typed = (self.connections.get_mut(address)).and_then(|l| l.typed.take());
        let Some((password, save)) = typed else {
            return;
        };
        self.save_typed = None;
        if save {
            self.save_password(address, password, cx);
        } else if self.bookmarks.password(address).is_some() {
            self.forget_password(address, cx);
        }
    }

    // ---- What is on screen ------------------------------------------------

    /// The channel whose text is shown: the chosen one, else the voice
    /// channel this person is in, else the default, else the first.
    pub fn shown(&self) -> Option<String> {
        let view = self.connected_view()?;
        let ids = || view.channels.iter().filter_map(model::channel);
        let has = |id: &str| ids().any(|c| c.id == id);
        self.selected
            .get(&self.viewed_address())
            .cloned()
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
        // Its thread is open: back to the channel itself.
        if (self.connected_view()).is_some_and(|v| v.text.parent.as_ref() == Some(&channel)) {
            self.send(Command::OpenText(channel.clone()));
        }
        self.selected.insert(self.viewed_address(), channel);
        cx.notify();
    }

    /// Chooses a voice channel of a server from the last visit there, to
    /// join once the server is connected. It connects nothing itself.
    pub fn want_channel(&mut self, address: &str, channel: String, cx: &mut Context<Self>) {
        self.view_server(address, cx);
        self.selected.insert(address.to_owned(), channel.clone());
        if self.connection(address).is_none() {
            self.wanted = Some((address.to_owned(), channel));
        }
        cx.notify();
    }

    /// The channel chosen on the server on screen while it isn't connected.
    pub fn wanted_here(&self) -> Option<&LayoutChannel> {
        let (address, channel) = self.wanted.as_ref()?;
        if *address != self.viewed_address() || self.here() {
            return None;
        }
        self.last_channels(address)
            .iter()
            .find(|c| c.id == *channel)
    }

    /// A server's voice channels, as they were at the last visit.
    pub fn last_channels(&self, address: &str) -> &[LayoutChannel] {
        (self.bookmarks.layout.seen.get(address)).map_or(&[], Vec::as_slice)
    }

    /// Puts a saved server on screen, with the channel that was open there.
    /// It connects, leaves and joins nothing. One that is still connecting
    /// is tried now, ahead of the others; one that isn't is asked how many
    /// people are on it. Chosen while on screen already, it goes to the
    /// channel the person is in.
    pub fn view_server(&mut self, address: &str, cx: &mut Context<Self>) {
        let already = self.viewed_address() == address;
        if !already && self.flow.is_none() {
            // Another server's form.
            self.save_typed = None;
        }
        self.viewed = Some(address.to_owned());
        self.wanted = self.wanted.take().filter(|(a, _)| a == address);
        if let Some(live) = self.connections.get(address) {
            if already && let Some(channel) = live.channel() {
                self.selected.insert(address.to_owned(), channel.to_owned());
            }
            if !live.connected() {
                self.retry_now();
            }
        } else if !already && self.ended_at(address).is_none() {
            self.check_one(address, false, cx);
        }
        self.settle_voice(cx);
        cx.notify();
    }

    // ---- Talking to the core ------------------------------------------------

    /// Tells every server with an AFK channel (`channel.afk`) that the person
    /// is active, by `crate::idle::activity_due`'s rules; nothing on others.
    fn tell_activity(&mut self, cx: &App) {
        let (idle, _) = crate::idle::since_input(cx);
        let now = Instant::now();
        for live in self.connections.values_mut() {
            let Some(view) = live.view.as_ref().filter(|_| live.phase.is_none()) else {
                continue;
            };
            if !view.community.server.has("channel.afk") {
                continue;
            }
            let voice = &view.voice;
            let talking =
                voice.talking && !voice.muted && !voice.deafened && voice.channel.is_some();
            let sharing = matches!(voice.share.local, invid_core::share::Local::Sharing { .. });
            let connection = voice.connection;
            let reports = match live.reports.take() {
                Some(r) if r.connection == connection => r,
                _ => Reports {
                    connection,
                    opened: now,
                    last: None,
                },
            };
            let due = crate::idle::activity_due(
                reports.last.map(|at| now - at),
                now - reports.opened,
                idle,
                talking,
                sharing,
            );
            live.reports = Some(Reports {
                last: if due { Some(now) } else { reports.last },
                ..reports
            });
            if due {
                live.send(Command::Activity);
            }
        }
    }

    /// Notes a command sent, for tests.
    #[cfg(test)]
    fn record(&self, command: &Command) {
        if let Command::ActText(channel, id, invid_core::text::Action::Pin(false)) = command {
            self.unpins.borrow_mut().push((channel.clone(), *id));
        }
        if let Command::ActText(channel, id, invid_core::text::Action::Delete) = command {
            self.deletes.borrow_mut().push((channel.clone(), *id));
        }
        if let Command::Threads(channel, invid_core::text::Threads::List(archived)) = command {
            self.thread_lists
                .borrow_mut()
                .push((channel.clone(), *archived));
        }
        if let Command::Together(op) = command {
            self.together.borrow_mut().push(op.clone());
        }
        match command {
            Command::OpenText(channel) => self.texts.borrow_mut().push(channel.clone()),
            Command::ShowText(show) => self.shows.borrow_mut().push(show.clone()),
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
        if let Command::Preview(on) = command {
            self.previews.borrow_mut().push(*on);
        }
        if let Command::MarkChannelRead(channel) = command {
            self.marked.borrow_mut().push(channel.clone());
        }
        if let Command::Join(channel, _) = command {
            self.joins.borrow_mut().push(channel.clone());
        }
        if let Command::WriteText(_, body, mode) = command {
            self.asked.borrow_mut().push((body.clone(), *mode));
        }
        if let Command::RemovePreview { body, id, .. } = command {
            self.asked
                .borrow_mut()
                .push((body.clone(), invid_core::text::Write::Edit(*id)));
            self.previews_removed.borrow_mut().push(*id);
        }
        if let Command::Post(post) = command {
            let mode = post
                .reply
                .map_or(invid_core::text::Write::New, invid_core::text::Write::Reply);
            self.asked.borrow_mut().push((post.body.clone(), mode));
            self.posts.borrow_mut().push(post.clone());
        }
    }

    /// Joins a voice channel of the server on screen, asking for its password
    /// first when it has one and the person can't skip it. Every way of
    /// joining goes here. Voice on another server is left once this worked.
    pub fn join(&mut self, channel: String, cx: &mut Context<Self>) {
        self.join_on(&self.viewed_address(), channel, cx);
    }

    /// As `join`, on one server whatever is on screen.
    pub fn join_on(&mut self, address: &str, channel: String, cx: &mut Context<Self>) {
        if self
            .connection(address)
            .and_then(Live::now)
            .is_some_and(|view| model::needs_password(view, &channel))
        {
            cx.emit(SessionEvent::Password {
                server: address.to_owned(),
                channel,
                error: None,
            });
        } else {
            self.send_to(address, Command::Join(channel, None));
        }
    }

    /// Connects to a saved server because the person asked; a password and a
    /// voice channel to join there are optional. The others stay connected.
    pub fn connect(
        &mut self,
        address: &str,
        password: Option<Zeroizing<String>>,
        channel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.saved.iter().any(|s| s.address == address) {
            // The core's own channel is one it goes back to: not while in
            // voice elsewhere, and without asking for its password. This one
            // is joined as any other, once connected.
            let save = self.saves_typed(address);
            let typed = password.clone().map(|password| (password, save));
            let how = Open::Person {
                password,
                channel: None,
            };
            self.open(address.to_owned(), how, cx);
            if let Some(live) = self.connections.get_mut(address) {
                live.typed = typed;
                live.go_to = channel;
            }
        }
    }

    /// Opens a Connection to a saved server, in place of its last one.
    fn open(&mut self, address: String, how: Open, cx: &mut Context<Self>) {
        let live = Live {
            address: address.clone(),
            land: matches!(&how, Open::Person { channel: None, .. }),
            launch: matches!(how, Open::Launch { .. }),
            background: matches!(how, Open::Background),
            ..Default::default()
        };
        #[cfg(test)]
        self.opened.borrow_mut().push((
            address.clone(),
            match &how {
                Open::Person { .. } => "person",
                Open::Launch { .. } => "launch",
                Open::Background => "background",
            },
        ));
        let feed = (self.backend.as_ref()).map(|b| b.discovery.open(address, how));
        self.follow(live, feed, cx);
    }

    /// Follows a Connection the core is opening, and shows its server unless
    /// it is one in the background. Previews and tests have no feed.
    fn follow(&mut self, mut live: Live, feed: Option<Feed>, cx: &mut Context<Self>) {
        let address = live.address.clone();
        self.link_replaced(&address);
        self.ended.remove(&address);
        self.checks.stop(&address);
        if !live.background {
            self.closed.remove(&address);
            self.viewed = Some(address.clone());
            cx.emit(SessionEvent::Opening);
            // The Connected sound is moments away: decode it and open the
            // output.
            if let Some(s) = &self.sounds {
                s.warm();
            }
        }
        self.generation += 1;
        let generation = self.generation;
        live.generation = generation;
        live.phase = Some(Phase::Connecting);
        live.remote = feed.as_ref().map(Feed::remote);
        live.task = feed.map(|mut feed| {
            let address = address.clone();
            cx.spawn(async move |this, cx| {
                loop {
                    let update = feed.next().await;
                    let more = this
                        .update(cx, |session, cx| {
                            // Another took its place, or it was closed.
                            session
                                .connection(&address)
                                .is_some_and(|l| l.generation == generation)
                                && session.apply(&address, update, cx)
                        })
                        .unwrap_or(false);
                    if !more {
                        break;
                    }
                }
            })
        });
        self.connections.insert(address, live);
        if self.activity.is_none() {
            let timer = cx.background_executor().clone();
            self.activity = Some(cx.spawn(async move |this, cx| {
                loop {
                    timer.timer(ACTIVITY_TICK).await;
                    if this
                        .update(cx, |session, cx| session.tell_activity(cx))
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        self.settle_voice(cx);
        cx.notify();
    }

    /// One update from the core about the server at `address`. Returns
    /// whether to keep following.
    pub(crate) fn apply(
        &mut self,
        address: &str,
        update: Option<Update>,
        cx: &mut Context<Self>,
    ) -> bool {
        let shown_before = self.server_signal(address);
        let had_voice = self.in_voice().is_some_and(|l| l.address == address);
        let loud = self.loud(address);
        let Some(live) = self.connections.get_mut(address) else {
            return false;
        };
        match update {
            Some(Update::Ready(view)) => {
                let first = !live.opened;
                let reconnected = live.phase.take().is_some();
                live.opened = true;
                let went =
                    view.voice.channel.is_some() && live.channel() != view.voice.channel.as_deref();
                let old = live.view.replace(view);
                live.forget_unwanted_secrets();
                live.list_bots();
                if went {
                    self.voice_on(address);
                }
                if first {
                    self.opened_first(address, cx);
                }
                self.after_view(address, old.as_ref(), had_voice, cx);
                self.invite_answered(address, cx);
                self.settle_voice(cx);
                // Redrawn for a server that is neither on screen nor has
                // voice only when what shows of it elsewhere changed: how
                // it is, and who is where.
                let same = (self.connection(address).and_then(|l| l.view.as_ref()))
                    .zip(old.as_ref())
                    .is_some_and(|(now, old)| {
                        Arc::ptr_eq(&now.members, &old.members)
                            && Arc::ptr_eq(&now.channels, &old.channels)
                            // The chat follows the messages it left going.
                            && (Arc::ptr_eq(&now.text.sends, &old.text.sends)
                                || now.text.sends == old.text.sends)
                    });
                if first
                    || reconnected
                    || !same
                    || self.viewed_address() == address
                    || self.voice_address().as_deref() == Some(address)
                    || self.server_signal(address) != shown_before
                {
                    cx.notify();
                }
                true
            }
            Some(Update::Synchronising) => true,
            Some(Update::Reconnecting(attempt)) => {
                self.links.unasked(address);
                // The view stays on screen, without a webhook's address or
                // a bot's token.
                (live.awaits_address, live.awaits_token) = (None, None);
                live.listed_bots = false;
                if let Some(view) = &mut live.view {
                    (view.community.made_webhook, view.community.made_bot) = (None, None);
                }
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
                    && let Some(s) = &self.sounds
                {
                    s.end(&mut live.sequence, "connection_lost", !loud);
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
                self.ended(address, error, cx);
                self.settle_voice(cx);
                false
            }
            // Ended from above: the account changed, or the app quits.
            None => {
                self.connections.remove(address);
                self.settle_voice(cx);
                cx.notify();
                false
            }
        }
    }

    /// What a Connection does once, the first time it is there.
    fn opened_first(&mut self, address: &str, cx: &mut Context<Self>) {
        // The dialog closes once the connection is open.
        if (self.flow.as_ref()).is_some_and(|f| f.server.as_deref() == Some(address)) {
            self.flow = None;
        }
        self.refresh_saved();
        self.settle_typed(address, cx);
        self.link_joined(address, cx);
        let (land, go_to) = (self.connections.get_mut(address))
            .map(|l| (std::mem::take(&mut l.land), l.go_to.take()))
            .unwrap_or_default();
        self.wanted = self.wanted.take().filter(|(a, _)| a != address);
        // The channel the person chose, if it is still there.
        let go_to = go_to.filter(|id| self.may_join(address, id));
        if let Some(channel) = go_to {
            self.selected.insert(address.to_owned(), channel.clone());
            let asks = (self.connection(address).and_then(Live::now))
                .is_some_and(|v| model::needs_password(v, &channel));
            self.join_on(address, channel, cx);
            if let Some(live) = self.connections.get_mut(address).filter(|_| !asks) {
                live.sequence.expect_join();
            }
        } else if land
            && self
                .land_on_invite(address, cx)
                .unwrap_or_else(|| self.land(address))
            && let Some(live) = self.connections.get_mut(address)
        {
            // Part of connecting: the Connected sound covers it.
            live.sequence.expect_join();
        }
        let old = (self.connections.get_mut(address)).and_then(|l| l.pending_removal.take());
        if let Some(old) = old {
            self.send_to(address, Command::Community(Request::RemoveDevice(old)));
        }
        // Away on purpose is away everywhere.
        use invid_core::away::Status;
        if (self.connections()).any(|l| {
            l.address != address && l.now().is_some_and(|v| v.voice.away == Status::Manual)
        }) {
            self.send_to(address, Command::Away(Status::Manual, false));
        }
        self.bind_hotkeys(cx);
        // A new connection's microphone starts open.
        if self.hotkeys.push_muted() {
            self.push_mute(true);
        }
    }

    /// Whether a voice channel is there and open to this person.
    fn may_join(&self, address: &str, channel: &str) -> bool {
        (self.connection(address).and_then(Live::now)).is_some_and(|v| {
            v.community.service == Service::Running
                && (v.channels.iter().filter_map(model::channel))
                    .any(|c| c.voice && c.allowed && c.id == channel)
        })
    }

    /// Lands in the default channel after a fresh connect, unless this
    /// account is already in voice on another device (joining would take
    /// voice from it), this device is in voice on another server, or voice
    /// is offline.
    fn land(&self, address: &str) -> bool {
        let Some(view) = self.connection(address).and_then(Live::now) else {
            return false;
        };
        let me = view.board.standing.me;
        let elsewhere = view
            .members
            .iter()
            .any(|m| m.id == me && m.channel_id.is_some())
            || self.in_voice().is_some_and(|l| l.address != address);
        if elsewhere || view.community.service != Service::Running {
            return false;
        }
        // The bookmark's own default channel first, if it is still there
        // and can be joined without a password.
        let chosen = self.bookmarks.layout.channels.get(address);
        if let Some(chosen) = chosen
            && view.channels.iter().filter_map(model::channel).any(|c| {
                c.voice && c.allowed && c.id == chosen.id && !model::needs_password(view, c.id)
            })
        {
            self.send_to(address, Command::Join(chosen.id.clone(), None));
            return true;
        }
        if let Some(c) = view
            .channels
            .iter()
            .filter_map(model::channel)
            .find(|c| c.voice && c.details.is_default && c.allowed)
        {
            // The default channel never has a password.
            self.send_to(address, Command::Join(c.id.to_owned(), None));
            return true;
        }
        false
    }

    /// What follows a new view: sounds, results, pokes, notifications and
    /// the place to go back to on the next launch. `had_voice` is whether
    /// voice was on this server until now.
    fn after_view(
        &mut self,
        address: &str,
        old: Option<&View>,
        had_voice: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.connection(address).and_then(|l| l.view.clone()) else {
            return;
        };
        self.record_channels(address, &view);
        self.follow_icon(address, cx);
        let connection = view.voice.connection;
        self.sound_for(address, &view, old, had_voice);
        // The channel followed: into the one joined.
        if old.and_then(|o| o.voice.channel.as_ref()) != view.voice.channel.as_ref()
            && let Some(channel) = &view.voice.channel
        {
            self.selected.insert(address.to_owned(), channel.clone());
        }
        self.remember(address, &view, old.is_none());
        self.whisper_told(address, &view, old, cx);
        // A name to put before what another server than the one on screen
        // says.
        let from = (self.viewed_address() != address).then(|| self.name_of_server(address));
        let title = |words: &str| match &from {
            Some(server) => format!("{words} on {server}"),
            None => words.to_owned(),
        };
        let Some(live) = self.connections.get_mut(address) else {
            return;
        };
        if let Some((seq, words)) = &view.voice.back.failed
            && *seq > live.not_back
        {
            live.not_back = *seq;
            toast::show(Toast::info(title("Not back in voice"), words.clone()), cx);
        }
        // A join refused for its password: ask (again).
        if let Some(ask) = &view.voice.password
            && ask.seq > live.password_asks
        {
            live.password_asks = ask.seq;
            cx.emit(SessionEvent::Password {
                server: address.to_owned(),
                channel: ask.channel.clone(),
                error: ask.error.clone(),
            });
        }
        // Results of requests: failures as toasts (1.0.0's `act`).
        if let Some((seq, outcome)) = &view.community.result
            && live.results.0.take(connection, *seq)
            && !outcome.ok
            && (!outcome.message.is_empty() || crate::debug::enabled(cx))
        {
            toast::show(
                Toast::danger(
                    title("Couldn't do that"),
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
            && live.results.1.take(connection, *seq)
            && let invid_core::moderation::Outcome::Refused(why) = outcome
        {
            toast::show(
                Toast::danger(
                    title("Couldn't do that"),
                    crate::debug::error(cx, why.clone(), format_args!("Moderation::Refused")),
                ),
                cx,
            );
        }
        // Pokes already there when the first view came are not told. The
        // number counted is this connection's: one from an earlier
        // connection must not make this view look later.
        live.pokes.follow(connection);
        let first = live.pokes.last() == 0 && old.is_none();
        if let Some(poke) = view.board.pokes.last()
            && live.pokes.take(connection, poke.id)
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
        live.last_alert.follow(connection);
        let fresh = live.last_alert.last() != 0 || old.is_some();
        if let Some(alert) = &view.text.alert
            && live.last_alert.take(connection, alert.seq)
        {
            let on_screen = self.focused
                && self.viewed_address() == address
                && self.visible.as_deref() == Some(alert.channel.as_str());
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
                    let tag = format!("{NOTIFICATION_TAG}:{address}");
                    #[cfg(test)]
                    self.notified
                        .borrow_mut()
                        .push((tag.clone(), title.clone()));
                    cx.show_system_notification(SystemNotification {
                        tag: tag.into(),
                        title: title.into(),
                        body: body.into(),
                        actions: Vec::new(),
                    });
                }
            }
        }
    }

    /// The sound for what changed on a server, if it is to be heard: all of
    /// them where voice is, or just was; elsewhere only what is about the
    /// person (`heard_without_voice`), and a connection they asked for.
    fn sound_for(&mut self, address: &str, view: &View, old: Option<&View>, had_voice: bool) {
        let voice = had_voice || self.voice_address().as_deref() == Some(address);
        let Some(live) = self.connections.get_mut(address) else {
            return;
        };
        let background = live.background;
        if let Some(s) = &mut self.sounds
            && voice
        {
            s.follow_output(view);
        }
        let Some(event) = live.sequence.step(view, old, Instant::now()) else {
            return;
        };
        let heard = match event {
            "connected" => !background,
            event => voice || super::sounds::heard_without_voice(event),
        };
        if !heard || self.quiet {
            return;
        }
        #[cfg(test)]
        self.heard.borrow_mut().push((address.to_owned(), event));
        if let Some(s) = &self.sounds {
            s.play(event);
        }
    }

    /// A sound for something apart from the view (a file transfer, a refused
    /// whisper): not while the connection settles, when only Connected
    /// plays.
    pub(super) fn cue(&self, live: Option<&Live>, id: &str) {
        if let Some(s) = &self.sounds
            && live.is_none_or(|l| !l.sequence.settling(Instant::now()))
        {
            s.play(id);
        }
    }

    /// Saves the server, and voice channel if any, for the next launch to
    /// go back to (1.0.0's `remember`): the one with voice, or in voice
    /// nowhere, the one last left or opened by the person. Not while going
    /// back to a channel or switching: the place stays the last one settled.
    fn remember(&mut self, address: &str, view: &View, first: bool) {
        let Some(live) = self.connection(address).filter(|l| l.connected()) else {
            return;
        };
        if view.voice.joining || view.voice.back.pending {
            return;
        }
        let ours = match self.in_voice() {
            Some(l) => l.address == address,
            None => match &self.remembered {
                Some((last, _)) if last == address => true,
                Some(_) => first && !live.background,
                None => !live.background,
            },
        };
        if !ours {
            return;
        }
        let channel = view.voice.channel.clone();
        let name = (channel.as_deref())
            .and_then(|id| model::find_channel(&view.channels, id))
            .map(|c| c.name.to_owned());
        self.save_place((address.to_owned(), channel), name);
    }

    fn save_place(&mut self, place: (String, Option<String>), name: Option<String>) {
        if self.remembered.as_ref() == Some(&place) {
            return;
        }
        // Without a profile (previews and tests) it is only noted.
        let saved = self.backend.as_ref().is_none_or(|b| {
            b.profile
                .save_resume_at(&place.0, place.1.as_deref(), name.as_deref())
                .is_ok()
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

    pub(super) fn ended(&mut self, address: &str, error: Error, cx: &mut Context<Self>) {
        let had_voice = self.in_voice().is_some_and(|l| l.address == address);
        let loud = self.loud(address);
        self.links.unasked(address);
        let Some(mut live) = self.connections.remove(address) else {
            return;
        };
        // Kicked, banned, replaced, left or refused while it was open: the
        // next launch doesn't go back. Giving up after the network or the
        // server went away keeps the place, as does a failure before the
        // connection ever opened, such as a launch without a network.
        if forgets(&error, live.opened)
            && self.remembered.as_ref().is_none_or(|(a, _)| a == address)
        {
            self.forget();
        }
        let name = live
            .view
            .as_ref()
            .map(|v| v.community.server.name.clone())
            .filter(|n| !n.is_empty())
            .or_else(|| {
                (self.saved.iter())
                    .find(|s| s.address == address)
                    .map(|s| s.name.clone())
            })
            .unwrap_or_default();
        let opened = live.opened;
        // Marked as refused with the bookmark, too.
        let refused = (self.bookmarks.password(address)).is_some_and(|p| p.refused);
        if matches!(error, Error::SavedPasswordOver) {
            for p in &mut self.bookmarks.passwords {
                p.refused |= p.address == address;
            }
            self.refresh_passwords(cx);
        }
        if let Some(s) = &self.sounds {
            s.end(
                &mut live.sequence,
                match error {
                    Error::Kicked(_) => "kicked",
                    Error::Banned(_) => "banned",
                    _ => "disconnected",
                },
                !loud,
            );
        }
        if matches!(error, Error::Left) {
            // The core deleted it along with the keys.
            self.bookmarks.passwords.retain(|p| p.address != address);
            self.closed.insert(address.to_owned());
            cx.notify();
            return;
        }
        if !opened && self.link_failed(address, &error, cx) {
            cx.notify();
            return;
        }
        // Going back on launch didn't work: say so wherever the person is.
        // A server that needs a password is left for them to open.
        if live.launch && !opened && !matches!(error.needs(), Some(Needs::Password)) {
            let server = if name.is_empty() { address } else { &name };
            let why = match &error {
                Error::Discovery(Failure::Changed(_)) => {
                    "Its certificate changed. Open Voice to check it.".to_owned()
                }
                Error::Discovery(Failure::Untrusted(_)) => {
                    "It isn't trusted yet. Open Voice to check it.".to_owned()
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
            .filter(|f| f.server.as_deref() == Some(address) && !opened)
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
                Error::InviteOver | Error::SavedPasswordOver => {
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
            Error::Discovery(Failure::Changed(f)) => Ended::Certificate(f),
            Error::Discovery(Failure::Untrusted(f)) => Ended::Untrusted(f),
            Error::Discovery(Failure::Identity(_)) | Error::Identity => Ended::Identity,
            // Only one that was let in before knows an older password.
            Error::PasswordRequired if opened => Ended::Password(model::Asked::Changed),
            Error::SavedPasswordOver => Ended::Password(model::Asked::Saved),
            Error::PasswordRequired if refused => Ended::Password(model::Asked::Saved),
            Error::PasswordRequired => Ended::Password(model::Asked::Needed),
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
        self.ended.insert(
            address.to_owned(),
            EndedAt {
                name,
                address: address.to_owned(),
                why,
                quiet: live.background && !had_voice,
                voice: had_voice,
            },
        );
        cx.notify();
    }

    /// Closes the page about why a server's Connection ended. The server
    /// isn't connected again by itself: the person was told, and chose.
    pub fn dismiss_ended(&mut self, address: &str, cx: &mut Context<Self>) {
        if self.ended.remove(address).is_some() {
            self.closed.insert(address.to_owned());
        }
        cx.notify();
    }

    /// Tries the server on screen now, ahead of the others.
    pub fn retry_now(&self) {
        if let Some(live) = self.viewed_live() {
            self.retry(&live.address);
        }
    }

    pub fn retry(&self, address: &str) {
        if let Some(remote) = self.connection(address).and_then(|l| l.remote.as_ref()) {
            remote.retry_now();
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
        // The other servers follow once bookmarks were synced (`synced`).
        if let Some(server) = self.saved.get(target.index) {
            let channel = target.channel_id;
            self.open(server.address.clone(), Open::Launch { channel }, cx);
        }
    }

    // ---- Bookmarks --------------------------------------------------------------

    /// Who is signed in to Invid.au, if anyone.
    pub fn set_account(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let signed_in = name.is_some();
        if self.bookmarks.account != name || self.bookmarks.signed_in != signed_in {
            self.bookmarks.account = name;
            self.bookmarks.signed_in = signed_in;
            // They are whoever's saved them: another account has its own.
            if self.backend.is_some() || !signed_in {
                self.bookmarks.passwords.clear();
            }
            self.save_typed = None;
            self.refresh_passwords(cx);
            if signed_in {
                self.next_link(cx);
                self.closed.clear();
                self.ended.retain(|_, e| !e.quiet);
                self.keep_up(cx);
            } else {
                self.links_signed_out();
                // Synced again as whoever signs in next.
                self.synced = false;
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

    /// The voice channels of a connected server, remembered for its
    /// default-channel picker.
    fn record_channels(&mut self, address: &str, view: &View) {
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
        if channels.is_empty() || self.seen.get(address) == Some(&channels) {
            return;
        }
        self.seen.insert(address.to_owned(), channels.clone());
        self.bookmarks.layout.saw(address, channels.clone());
        if let Some(b) = &self.backend {
            drop(b.discovery.saw_channels(address.to_owned(), channels));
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
        let server = self.voice_address();
        cx.spawn(async move |this, cx| {
            let title = watch_title(asked.await, card, &media);
            let _ = this.update(cx, |s, _| {
                // Voice may have moved to another server meanwhile.
                if s.voice_address() == server {
                    s.send(Command::Together(invid_core::watch::Op::Add {
                        url: media.url,
                        title,
                    }))
                }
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
                session.keep_up(cx);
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
            if moved != address {
                self.drop_connection(&address, cx);
            }
            if let Some(s) = self.saved.iter_mut().find(|s| s.address == address) {
                s.name = name.trim().to_owned();
                s.address = moved.clone();
            }
            self.bookmarks.layout.readdress(&address, &moved);
            self.readdressed(&address, &moved);
            self.keep_up(cx);
            cx.notify();
            return Task::ready(Ok(moved));
        };
        let job = b.discovery.edit(&address, &name, &new_address);
        cx.spawn(async move |this, cx| {
            let result = job.await.map_err(add_words);
            let _ = this.update(cx, |session, cx| {
                if let Ok(moved) = &result
                    && *moved != address
                {
                    // Its Connection is to the old address: another opens to
                    // the new one, as before.
                    let person = (session.connection(&address)).is_some_and(|l| !l.background);
                    session.drop_connection(&address, cx);
                    session.readdressed(&address, moved);
                    session.refresh_saved();
                    if person && !session.stays(moved) {
                        session.connect(moved, None, None, cx);
                    }
                } else {
                    session.refresh_saved();
                }
                session.keep_up(cx);
                cx.notify();
            });
            result
        })
    }

    /// What was kept for a server goes with it to its new address.
    fn readdressed(&mut self, old: &str, new: &str) {
        if self.viewed.as_deref() == Some(old) {
            self.viewed = Some(new.to_owned());
        }
        self.ended.remove(old);
        self.closed.remove(old);
        // It was for the server there.
        self.bookmarks.passwords.retain(|p| p.address != old);
        self.seen.remove(old);
        self.checks.retain(|a| a != old);
        if let Some(channel) = self.selected.remove(old) {
            self.selected.insert(new.to_owned(), channel);
        }
        let drafts = std::mem::take(&mut self.drafts);
        self.drafts = drafts
            .into_iter()
            .map(|((server, channel), text)| {
                let server = if server == old { new.into() } else { server };
                ((server, channel), text)
            })
            .collect();
    }

    /// Forgets a bookmark's certificate and identity.
    pub fn forget_identity(&mut self, address: &str, cx: &mut Context<Self>) {
        let address = address.to_owned();
        let Some(b) = &self.backend else {
            self.bookmarks.info.retain(|i| i.address != address);
            self.bookmarks.passwords.retain(|p| p.address != address);
            self.icons.forget(&address);
            self.identity_forgotten(&address, cx);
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
                } else {
                    session.icons.forget(&address);
                    session.identity_forgotten(&address, cx);
                }
                session.saved_servers_changed(cx);
            });
        })
        .detach();
    }

    /// A server that isn't the one saved may be asked about as a new one.
    fn identity_forgotten(&mut self, address: &str, cx: &mut Context<Self>) {
        if (self.ended_at(address))
            .is_some_and(|e| matches!(e.why, Ended::Certificate(_) | Ended::Identity))
        {
            self.ended.remove(address);
            self.keep_up(cx);
        }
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
    pub fn open_connect(&mut self, server: Option<&str>, cx: &mut Context<Self>) {
        self.open_connect_to(server, None, cx);
    }

    /// As `open_connect`, to join a voice channel there once connected.
    pub fn open_connect_to(
        &mut self,
        server: Option<&str>,
        channel: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.save_typed = None;
        self.flow = Some(Flow {
            server: server.map(Into::into),
            address: server.unwrap_or_default().to_owned(),
            step: Step::Address,
            needs_password: false,
            busy: server.is_some(),
            error: None,
            keys_failed: false,
            channel: channel.clone(),
        });
        if let Some(address) = server {
            self.connect(address, None, channel, cx);
        }
        cx.notify();
    }

    pub fn close_connect(&mut self, cx: &mut Context<Self>) {
        // Closing while it connects for the first time cancels it.
        if let Some(Flow {
            busy: true,
            server: Some(address),
            ..
        }) = self.flow.take()
            && self.connection(&address).is_some_and(|l| !l.opened)
        {
            self.drop_connection(&address, cx);
        }
        // One that stays connected goes on in the background, which says
        // quietly what it needs.
        self.keep_up(cx);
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
        let known = (self.saved.iter())
            .find(|s| s.address.eq_ignore_ascii_case(&address))
            .map(|s| s.address.clone());
        if let Some(address) = &known
            && self.connections.get(address).is_some_and(Live::connected)
        {
            self.flow = None;
            self.view_server(address, cx);
            return;
        }
        flow.busy = true;
        flow.error = None;
        flow.keys_failed = false;
        if let Some(address) = known {
            // The channel was of the server the dialog was opened for.
            if flow.server.as_ref() != Some(&address) {
                flow.channel = None;
            }
            flow.server = Some(address.clone());
            flow.address = address.clone();
            let channel = flow.channel.clone();
            self.connect(&address, password, channel, cx);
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
                        let Some(server) = session.saved.get(index) else {
                            return;
                        };
                        let address = server.address.clone();
                        if let Some(flow) = session.flow.as_mut() {
                            flow.server = Some(address.clone());
                            flow.address = address.clone();
                            flow.channel = None;
                        }
                        // Known by another way of writing its address.
                        if session.connection(&address).is_some_and(Live::connected) {
                            session.flow = None;
                            session.view_server(&address, cx);
                            return;
                        }
                        session.connect(&address, password, None, cx);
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
        address: &str,
        fingerprint: [u8; 32],
        password: Option<Zeroizing<String>>,
        cx: &mut Context<Self>,
    ) {
        let address = address.to_owned();
        let Some(b) = &self.backend else {
            // A fixture has nothing to save it to.
            self.trusted(&address, password, cx);
            return;
        };
        let job = b.discovery.trust(&address, fingerprint);
        if let Some(flow) = self.flow.as_mut() {
            flow.busy = true;
            flow.error = None;
        }
        // A connection still open to it gives up its place first.
        self.connections.remove(&address);
        self.ended.remove(&address);
        self.settle_voice(cx);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |session, cx| {
                match result {
                    Ok(_) => {
                        session.saved_servers_changed(cx);
                        session.trusted(&address, password, cx);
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

    /// Its certificate is trusted now: connects, to the channel the person
    /// was joining if there was one.
    fn trusted(
        &mut self,
        address: &str,
        password: Option<Zeroizing<String>>,
        cx: &mut Context<Self>,
    ) {
        let channel = match &self.flow {
            Some(flow) => flow.channel.clone(),
            None => self.wanted_at(address),
        };
        self.connect(address, password, channel, cx);
    }

    /// The channel chosen on a server that isn't connected.
    pub fn wanted_at(&self, address: &str) -> Option<String> {
        (self.wanted.as_ref())
            .filter(|(a, _)| a == address)
            .map(|(_, channel)| channel.clone())
    }

    /// Gives this computer a new device on a server: disconnect, forget the
    /// old keys, connect, then remove the old device.
    ///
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
        self.disconnect(&address, cx);
        match profile.reset_keys_at(&address, user) {
            Ok(old) => {
                self.refresh_saved();
                self.connect(&address, None, None, cx);
                if let Some(live) = self.connections.get_mut(&address) {
                    // Removed once connected again, by the server's own check.
                    live.pending_removal = old;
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

    /// Removes a saved server, disconnecting from it first. The others are
    /// not disturbed.
    pub fn remove(&mut self, address: &str, cx: &mut Context<Self>) {
        if !self.saved.iter().any(|s| s.address == address) {
            return;
        }
        let address = address.to_owned();
        self.disconnect(&address, cx);
        let Some(b) = &self.backend else {
            self.saved.retain(|s| s.address != address);
            self.bookmarks.passwords.retain(|p| p.address != address);
            self.closed.remove(&address);
            self.checks.retain(|a| *a != address);
            self.viewed = self.viewed.take().filter(|a| *a != address);
            cx.notify();
            return;
        };
        let discovery = b.discovery.clone();
        cx.spawn(async move |this, cx| {
            // Waits for its own session, if one is being left.
            let result = discovery.remove(&address).await;
            let removed = result.is_ok();
            let _ = this.update(cx, |session, cx| {
                match result {
                    Ok(()) => {
                        session.refresh_saved();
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

    // ---- Settings kept with the profile ----------------------------------------

    /// The view of the server on screen, reconnecting or not.
    fn kept_view(&self) -> Option<&View> {
        self.viewed_live()?.view.as_ref()
    }

    pub fn collapsed(&self) -> Vec<String> {
        match (self.profile(), self.kept_view()) {
            (Some(p), Some(v)) => p.collapsed(&v.community.server.id),
            _ => Vec::new(),
        }
    }

    pub fn save_collapsed(&self, ids: &[String]) {
        if let (Some(p), Some(v)) = (self.profile(), self.kept_view()) {
            let _ = p.save_collapsed(&v.community.server.id, ids);
        }
    }

    /// Channels and categories of the server on screen, for its menus and
    /// dialogs.
    pub fn rows(&self) -> Arc<Vec<Row>> {
        self.kept_view()
            .map(|v| v.channels.clone())
            .unwrap_or_default()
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
        Error::SavedPasswordOver => model::SAVED_OVER,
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
        // Only a bot has one, and the app never signs in as a bot.
        Error::BadToken | Error::BotDeleted | Error::BotTokenOver => {
            "The bot's token no longer works."
        }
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

/// The voice tool's signal for the title bar: how the server voice acts on
/// is, and everyone's mentions of this person on every connected server. The
/// other servers coming and going is not told here.
pub fn signal(session: &VoiceSession) -> crate::state::VoiceSignal {
    use crate::state::VoiceSignal;
    if session.voice_lost().is_some() {
        return VoiceSignal::Lost;
    }
    let Some(live) = session.voice_live() else {
        return VoiceSignal::Idle;
    };
    match live.phase_now() {
        Some(Phase::Reconnecting(r)) if r.offline => VoiceSignal::Offline,
        Some(_) => VoiceSignal::Waiting,
        None => {
            let mentions: usize = (session.connections())
                .map(|l| session.server_signal(&l.address).mentions)
                .sum();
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
    let Some(view) = session.voice_view() else {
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

    /// The address the fixtures' server is at.
    const FNS: &str = "voice.fns.gg";

    impl VoiceSession {
        /// An update about the server voice acts on.
        fn told(&mut self, update: Option<Update>, cx: &mut Context<Self>) -> bool {
            let address = self.voice_address().expect("a connection");
            self.apply(&address, update, cx)
        }

        fn seen(&self) -> Option<&View> {
            self.voice_live()?.view.as_ref()
        }
    }

    /// The fixture's live view, with this device in `channel`.
    fn ready(s: &VoiceSession, channel: Option<&str>, joining: bool) -> Option<Update> {
        let mut view = s.seen().cloned().unwrap();
        view.voice.channel = channel.map(Into::into);
        view.voice.joining = joining;
        Some(Update::Ready(view))
    }

    #[gpui::test]
    fn the_channel_chosen_is_joined_through_a_password_and_a_new_certificate(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::super::fixtures::{self, COMMS, HOME};
        for stop in [
            None,
            Some(Error::PasswordRequired),
            Some(Error::Discovery(Failure::Untrusted([3; 32]))),
        ] {
            let session = cx.update(|cx| fixtures::session("voice-look-channel", cx));
            session.update(cx, |s, cx| {
                let channel = s.wanted_here().map(|c| c.id.clone());
                assert_eq!(channel.as_deref(), Some("lounge"));
                s.open_connect_to(Some(HOME), channel, cx);
                let password = matches!(stop, Some(Error::PasswordRequired));
                if let Some(error) = &stop {
                    s.apply(HOME, Some(Update::Ended(error.clone())), cx);
                    assert!(s.joins.borrow().is_empty());
                    if password {
                        let typed = Some(Zeroizing::new("open sesame".to_owned()));
                        s.submit_connect(HOME.into(), typed, cx);
                    } else {
                        s.trust(HOME, [3; 32], None, cx);
                    }
                }
                // Voice stays where it is until the server is open.
                assert!(s.server_signal(COMMS).voice);
                let mut view = s.connection(COMMS).unwrap().view.clone().unwrap();
                view.channels = Arc::new(vec![
                    fixtures::voice_row("hall", "Hall", true),
                    fixtures::voice_row("lounge", "Lounge", false),
                ]);
                view.voice.channel = None;
                s.apply(HOME, Some(Update::Ready(view)), cx);
                assert_eq!(*s.joins.borrow(), ["lounge"], "{stop:?}");
                assert!(s.flow.is_none());
            });
        }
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
                let mut view = s.seen().cloned().unwrap();
                view.voice.channel = None;
                let mut members = (*view.members).clone();
                for m in &mut members {
                    m.channel_id = None;
                }
                view.members = Arc::new(members);
                let live = s.live_mut().unwrap();
                live.opened = false;
                live.land = true;
                s.told(Some(Update::Ready(view)), cx);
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
            s.connections.clear();
            let address = s.saved[0].address.clone();
            s.open_connect(None, cx);
            s.submit_connect(address.to_uppercase(), None, cx);
            let mut list = s.saved.clone();
            list.insert(0, saved("Another", "another.example:9987"));
            s.adopt_saved(list);
            let live = s.live_mut().unwrap();
            live.opened = false;
            assert_eq!(live.address, address);
            assert_eq!(s.viewed(), Some(1));
            assert_eq!(s.flow.as_ref().unwrap().server, Some(address.clone()));
            // The dialog asks for the password, not the page behind it.
            s.ended(&address, Error::PasswordRequired, cx);
            let flow = s.flow.as_ref().unwrap();
            assert!(flow.needs_password && !flow.busy);
            assert!(s.ended.is_empty());
        });
    }

    #[gpui::test]
    fn the_place_to_go_back_to_is_saved_once_connected_and_forgotten_by_refusals(
        cx: &mut gpui::TestAppContext,
    ) {
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, cx| {
            // Connected without a voice channel: the server is saved.
            s.told(ready(s, None, false), cx);
            assert_eq!(s.remembered, Some((FNS.into(), None)));
            // Switching: the last settled place stays until it lands.
            let channel = s.seen().unwrap().channels.iter().find_map(model::channel);
            let channel = channel.unwrap().id.to_owned();
            s.told(ready(s, None, true), cx);
            assert_eq!(s.remembered, Some((FNS.into(), None)));
            s.told(ready(s, Some(&channel), false), cx);
            assert_eq!(s.remembered, Some((FNS.into(), Some(channel.clone()))));
            // Kicked: the next launch doesn't go back.
            s.told(Some(Update::Ended(Error::Kicked("spam".into()))), cx);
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
                s.told(ready(s, None, false), cx);
                s.told(Some(Update::Ended(error.clone())), cx);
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
                let live = s.live_mut().unwrap();
                (live.launch, live.opened) = (true, false);
                s.told(Some(Update::Ended(error.clone())), cx);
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
            let mut view = s.seen().cloned().unwrap();
            view.voice.back.failed =
                Some((1, "Lobby is full, so you weren't put back in voice.".into()));
            s.told(Some(Update::Ready(view.clone())), cx);
        });
        let shown = cx.update(|cx| crate::ui::toast::showing(cx)).unwrap();
        assert_eq!(shown.title.as_ref(), "Not back in voice");
        cx.update(crate::ui::toast::dismiss);
        session.update(cx, |s, cx| s.told(ready(s, None, false), cx));
        assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_none());
    }

    #[gpui::test]
    fn a_reconnect_numbers_results_again(cx: &mut gpui::TestAppContext) {
        use invid_core::moderation::Outcome;
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        let refused = |s: &VoiceSession, connection, seq| {
            let mut view = s.seen().cloned().unwrap();
            view.voice.connection = connection;
            view.board.result = Some((seq, Outcome::Refused("Not allowed.".into())));
            Some(Update::Ready(view))
        };
        session.update(cx, |s, cx| s.told(refused(s, 1, 3), cx));
        assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_some());
        cx.update(crate::ui::toast::dismiss);
        // The same result again on the same connection: told once.
        session.update(cx, |s, cx| s.told(refused(s, 1, 3), cx));
        assert!(cx.update(|cx| crate::ui::toast::showing(cx)).is_none());
        // After a reconnect the core numbers from 1 again.
        session.update(cx, |s, cx| s.told(refused(s, 2, 1), cx));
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
            let mut view = s.seen().cloned().unwrap();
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
        session.update(cx, |s, cx| s.told(poked(s, 1, 3, "ana"), cx));
        session.update(cx, |s, cx| s.told(poked(s, 1, 3, "ana"), cx));
        // After a reconnect the core numbers from 1 again.
        session.update(cx, |s, cx| s.told(poked(s, 2, 1, "bo"), cx));
        assert_eq!(*told.borrow(), ["ana", "bo"]);
        // A connection opened afresh: a poke in its first view was there
        // before it, however far the last connection had counted.
        session.update(cx, |s, cx| {
            let update = poked(s, 3, 1, "cy");
            s.live_mut().unwrap().view = None;
            s.told(update, cx)
        });
        assert_eq!(*told.borrow(), ["ana", "bo"]);
        // The next one on it is told.
        session.update(cx, |s, cx| s.told(poked(s, 3, 2, "di"), cx));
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
            let mut live = s.connections.remove(FNS).unwrap();
            live.address = "c:3".into();
            s.fixture_live(live);
            s.viewed = Some("c:3".into());
            s.remove("a:1", cx);
            // Still connected, to the same server.
            assert!(s.connection("c:3").is_some());
            assert_eq!(s.viewed(), Some(1));
            assert_eq!(s.saved[1].address, "c:3");
            // Nothing there: nothing happens.
            s.remove("d:4", cx);
            assert_eq!(s.saved.len(), 2);
            // The connected one, then the last: the list may be empty.
            s.remove("c:3", cx);
            assert!(s.connections.is_empty());
            s.remove("b:2", cx);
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
                &mut s.live_mut().unwrap().view.as_mut().unwrap().voice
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
            s.viewed = Some(s.saved[1].address.clone());
            assert_eq!(tray_voice(s), TrayVoice::Speaking);
            // Not secured yet, out of the channel, reconnecting, or ended:
            // the app's own picture.
            voice(s).secured = false;
            assert_eq!(tray_voice(s), TrayVoice::Off);
            voice(s).secured = true;
            voice(s).channel = None;
            assert_eq!(tray_voice(s), TrayVoice::Off);
            voice(s).channel = Some("lobby".into());
            s.live_mut().unwrap().phase = Some(Phase::Reconnecting(Reconnect::default()));
            assert_eq!(tray_voice(s), TrayVoice::Off);
            s.live_mut().unwrap().phase = None;
            assert_eq!(tray_voice(s), TrayVoice::Speaking);
            s.connections.clear();
            assert_eq!(tray_voice(s), TrayVoice::Off);
        });
    }

    #[gpui::test]
    fn a_channel_that_wont_let_this_person_speak_shows_muted(cx: &mut gpui::TestAppContext) {
        use crate::state::TrayVoice;
        let session = cx.update(|cx| super::super::fixtures::session("voice-server", cx));
        session.update(cx, |s, _| {
            let view = s.live_mut().unwrap().view.as_mut().unwrap();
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
            s.told(Some(Update::Reconnecting(1)), cx);
            assert!(s.voice_view().is_none());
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
