//! The signed-in account and its inbox, kept apart from the views: the
//! sign-in itself (`Login.tsx`, `App.tsx`), the presence heartbeat
//! (`presence.ts`), the unread summary and its announcements (`notify.ts`),
//! and what `Messages.tsx` holds (the list, friends, drafts, the open
//! conversation). Views observe these entities; typing in a field changes
//! only the field.
use super::logic;
use crate::state::{AppState, Mode};
use gpui::{
    App, AppContext, Context, Entity, EventEmitter, Global, RenderImage, SystemNotification, Task,
    WeakEntity, Window,
};
use invid_core::{
    account::{Challenge, Error as AccountError, Login, User},
    avatars::Avatars,
    discovery::{AccountRequest, Discovery},
    inbox::{
        Change, Conversation, Error, Filter, Inbox, LiveHandle, LiveUpdate, People, Person,
        Request, Summary,
    },
    migration::NativeProfile,
    settings::MessagePrefs,
};
use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

/// The website the app belongs to; every link it opens is on it.
pub const SITE: &str = "https://invid.au";
/// The desktop notification's tag for a direct message.
pub const INBOX_TAG: &str = "invid-inbox";

/// A website page in the browser (`openSite`): only paths on the site.
pub fn open_site(path: &str, cx: &App) {
    if path.starts_with('/') && !path.starts_with("//") {
        cx.open_url(&format!("{SITE}{path}"));
    }
}

pub fn profile_path(id: u64) -> String {
    format!("/profile/id/{id}")
}

// ---- Input, for the presence heartbeat ------------------------------------------

/// When the person last moved the pointer or pressed a key, for presence.
#[derive(Clone)]
pub struct LastInput(pub Rc<Cell<Instant>>);
impl Global for LastInput {}

/// Note input; the root view calls this for every key and pointer event.
pub fn input(cx: &mut App) {
    match cx.try_global::<LastInput>() {
        Some(last) => last.0.set(Instant::now()),
        None => cx.set_global(LastInput(Rc::new(Cell::new(Instant::now())))),
    }
}

/// How long since input in the app's window, or None before any.
pub fn since_window_input(cx: &App) -> Option<Duration> {
    cx.try_global::<LastInput>().map(|l| l.0.get().elapsed())
}

/// How long since input anywhere on the computer where the system says
/// (`crate::idle`), else in the window; none seen yet counts as active.
fn idle(cx: &App) -> Duration {
    crate::idle::since_input(cx).0.unwrap_or(Duration::ZERO)
}

/// Whether a heartbeat is due, and whether it says active (the 1.0 rules:
/// at most once a minute, sooner when activity returns after ten seconds).
pub fn heartbeat_due(idle: Duration, last: Option<(Duration, bool)>) -> Option<bool> {
    if let Some((age, active)) = last
        && age < Duration::from_secs(60)
        && (active || idle >= Duration::from_secs(10))
    {
        return None;
    }
    Some(idle < Duration::from_secs(65))
}

// ---- The account -----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountEvent {
    SignedIn,
    SignedOut,
}

/// The sign-in's answer for the log-in card.
pub enum Attempt {
    SignedIn,
    TwoFactor(Challenge),
    Failed(String),
}

pub(crate) fn login_error(error: AccountError) -> String {
    match error {
        AccountError::Refused => "Invalid credentials".into(),
        AccountError::Expired => "Your session expired. Log in again.".into(),
        AccountError::Storage => {
            "The protected account could not be opened. Unlock your keyring and try again.".into()
        }
        AccountError::AlreadySignedIn => "Already signed in. Sign out to switch accounts.".into(),
        AccountError::Invalid => "Invid returned an unexpected response.".into(),
        AccountError::Cancelled => "Something went wrong. Try again.".into(),
        AccountError::TooMany(seconds) => logic::too_many_text(seconds),
        AccountError::Limited(limit, seconds) => logic::limited_text(limit, seconds),
        _ => "Could not reach Invid. Check your connection and try again.".into(),
    }
}

fn account_error(cx: &App, error: AccountError) -> String {
    crate::debug::error(cx, login_error(error), format_args!("Account::{error:?}"))
}

pub struct Account {
    pub discovery: Arc<Discovery>,
    pub profile: Arc<NativeProfile>,
    pub user: Option<User>,
    /// Still finding out whether someone is remembered.
    pub restoring: bool,
    /// Said on the log-in card, as "Your session expired. Log in again."
    pub notice: Option<String>,
    /// The signed-in person's inbox, polling the website with or without a
    /// window (a launch into the tray still notifies).
    pub messenger: Option<Entity<Messenger>>,
    /// Where the messenger shows unread counts.
    state: Entity<AppState>,
    heartbeat: Option<Task<()>>,
}

impl EventEmitter<AccountEvent> for Account {}

impl Account {
    pub fn new(
        discovery: Arc<Discovery>,
        profile: Arc<NativeProfile>,
        state: Entity<AppState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = discovery.inbox().me();
        cx.spawn(async move |this, cx| {
            let user = me.await.ok().flatten();
            let _ = this.update(cx, |account, cx| {
                account.restoring = false;
                if let Some(user) = user {
                    account.signed_in(user, cx);
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            discovery,
            profile,
            user: None,
            restoring: true,
            notice: None,
            messenger: None,
            state,
            heartbeat: None,
        }
    }

    fn signed_in(&mut self, user: User, cx: &mut Context<Self>) {
        let id = user.id;
        let backend = Backend::new(self.discovery.inbox(), self.profile.clone());
        let (avatars, me, state) = (self.discovery.avatars(), user.clone(), self.state.clone());
        let messenger = cx.new(|cx| Messenger::new(backend, avatars, me, state, None, cx));
        // The inbox found the sign-in gone: as the heartbeat does, say so
        // at once instead of leaving the inbox frozen.
        cx.subscribe(&messenger, |account, _, event, cx| {
            if *event == MessengerEvent::SignedOut {
                account.expired(cx);
            }
        })
        .detach();
        cx.set_global(Current(messenger.downgrade()));
        self.messenger = Some(messenger);
        self.user = Some(user);
        self.notice = None;
        let api = self.discovery.inbox();
        let timer = cx.background_executor().clone();
        self.heartbeat = Some(cx.spawn(async move |this, cx| {
            let mut last: Option<(Instant, bool)> = None;
            loop {
                let idle = cx.update(|cx| idle(cx));
                if let Some(active) = heartbeat_due(idle, last.map(|(at, a)| (at.elapsed(), a))) {
                    last = Some((Instant::now(), active));
                    if api.heartbeat(id, active).await == Err(Error::SignedOut) {
                        let _ = this.update(cx, |account, cx| account.expired(cx));
                        return;
                    }
                }
                timer.timer(Duration::from_secs(5)).await;
            }
        }));
        cx.emit(AccountEvent::SignedIn);
        cx.notify();
    }

    /// The website ended the sign-in: back to the log-in card, saying why.
    pub fn expired(&mut self, cx: &mut Context<Self>) {
        if self.user.take().is_some() {
            self.heartbeat = None;
            self.messenger = None;
            self.notice = Some("Your session expired. Log in again.".into());
            cx.emit(AccountEvent::SignedOut);
            cx.notify();
        }
    }

    pub fn sign_in(
        &mut self,
        name: String,
        password: Zeroizing<String>,
        remember: bool,
        cx: &mut Context<Self>,
    ) -> Task<Attempt> {
        let job = self
            .discovery
            .account(AccountRequest::Login(name, password, remember));
        self.attempt(job, cx)
    }

    pub fn verify(
        &mut self,
        challenge: Challenge,
        code: Zeroizing<String>,
        remember: bool,
        cx: &mut Context<Self>,
    ) -> Task<Attempt> {
        let job = self
            .discovery
            .account(AccountRequest::Verify(challenge, code, remember));
        self.attempt(job, cx)
    }

    fn attempt(
        &mut self,
        job: impl Future<Output = Result<Option<Login>, AccountError>> + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Attempt> {
        cx.spawn(async move |this, cx| {
            let result = job.await;
            this.update(cx, |account, cx| match result {
                Ok(Some(Login::SignedIn(user))) => {
                    account.signed_in(user, cx);
                    Attempt::SignedIn
                }
                Ok(Some(Login::TwoFactor(challenge))) => Attempt::TwoFactor(challenge),
                Ok(None) => Attempt::Failed(account_error(cx, AccountError::Invalid)),
                Err(error) => Attempt::Failed(account_error(cx, error)),
            })
            .unwrap_or(Attempt::Failed(login_error(AccountError::Cancelled)))
        })
    }

    /// Sign out on the website, then forget the account locally.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let job = self.discovery.account(AccountRequest::Logout);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |account, cx| match result {
                Ok(_) => {
                    account.user = None;
                    account.heartbeat = None;
                    account.messenger = None;
                    account.notice = None;
                    cx.emit(AccountEvent::SignedOut);
                    cx.notify();
                }
                Err(error) => crate::ui::toast::show(
                    crate::ui::Toast::danger(
                        "Couldn't sign out",
                        crate::debug::error(
                            cx,
                            "Something went wrong. Try again.",
                            format_args!("Account::Logout: {error:?}"),
                        ),
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }
}

// ---- Pictures ----------------------------------------------------------------------

enum Picture {
    Loading(#[allow(dead_code)] Task<()>),
    Ready(Arc<RenderImage>),
    Failed,
}

/// Website avatars as images for the window, fetched once each.
pub struct Pictures {
    avatars: Option<Avatars>,
    all: HashMap<String, Picture>,
}

impl Pictures {
    pub fn new(avatars: Option<Avatars>) -> Self {
        Self {
            avatars,
            all: HashMap::new(),
        }
    }

    /// A picture as if fetched (the preview's fixtures).
    pub fn insert(&mut self, url: &str, image: Arc<RenderImage>) {
        self.all.insert(url.to_owned(), Picture::Ready(image));
    }

    /// The picture for an avatar path, starting its fetch the first time;
    /// None draws the default picture meanwhile.
    pub fn get(&mut self, url: Option<&str>, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let url = url?;
        if let Some(picture) = self.all.get(url) {
            return match picture {
                Picture::Ready(image) => Some(image.clone()),
                _ => None,
            };
        }
        let avatars = self.avatars.as_ref()?;
        if let Some(cached) = avatars.cached(url) {
            let image = crate::video_frame(cached.width, cached.height, cached.bgra());
            self.all.insert(
                url.to_owned(),
                image.clone().map_or(Picture::Failed, Picture::Ready),
            );
            return image;
        }
        let job = avatars.fetch(url);
        let key = url.to_owned();
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |pictures, cx| {
                let image = result
                    .ok()
                    .and_then(|a| crate::video_frame(a.width, a.height, a.bgra()));
                pictures
                    .all
                    .insert(key, image.map_or(Picture::Failed, Picture::Ready));
                cx.notify();
            });
        });
        self.all.insert(url.to_owned(), Picture::Loading(task));
        None
    }
}

/// An avatar's picture for `Avatar::picture`, from the shared cache.
pub fn picture(
    pictures: &Entity<Pictures>,
    url: Option<&str>,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    pictures.update(cx, |p, cx| p.get(url, cx))
}

// ---- The inbox ---------------------------------------------------------------------

/// What fills the space beside the conversation list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    Messages,
    Friends,
    /// New message to these people, or adding people to a group.
    Compose {
        to: Vec<Person>,
        add_to: Option<AddTo>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddTo {
    pub id: String,
    pub name: String,
    pub members: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessengerEvent {
    /// A conversation was opened (from the list, a notification or Compose).
    Opened(String),
    /// The list's search and filter were reset (the brand or Messages tool).
    Home,
    /// The website said something changed in this conversation: fetch it.
    Changed(String),
    /// The website said how far people have read this conversation: the
    /// newest message each has seen, by user id.
    Seen(String, Vec<(u64, u64)>),
    /// The website ended the sign-in (`Account::expired` follows).
    SignedOut,
}

/// The website and the profile behind the inbox; absent in the preview.
pub struct Backend {
    pub inbox: Inbox,
    pub profile: Arc<NativeProfile>,
    player: invid_core::sounds::Player,
}

impl Backend {
    pub fn new(inbox: Inbox, profile: Arc<NativeProfile>) -> Self {
        let player = invid_core::sounds::Player::start(&profile);
        Self {
            inbox,
            profile,
            player,
        }
    }
}

pub struct Messenger {
    pub backend: Option<Backend>,
    pub pictures: Entity<Pictures>,
    pub state: Entity<AppState>,
    pub me: User,
    pub rows: Option<Vec<Conversation>>,
    pub has_more: bool,
    pub list_error: Option<Error>,
    /// Unread conversations in the unfiltered list, for the filter menu.
    pub unread_threads: usize,
    pub filter: Filter,
    /// The search applied to the list (the field's text after 250 ms).
    pub query: String,
    pages: u32,
    list: Option<Task<()>>,
    pub friends: Vec<Person>,
    pub requests: Vec<Request>,
    /// Friends and requests have loaded once; until then Friends shows
    /// "Loading friends", or `people_error` when the last try failed.
    pub people_loaded: bool,
    pub people_error: Option<Error>,
    people: Option<Task<()>>,
    pub summary: Summary,
    summary_poll: Option<Task<()>>,
    seen_unread: Option<u32>,
    announced: String,
    /// The conversation the last desktop notification was about.
    pub notified: Option<String>,
    pub view: View,
    pub active: Option<String>,
    /// Unread messages when the open conversation was opened.
    pub unread_at_open: u32,
    /// Unsent text per conversation; changing it redraws nothing.
    pub drafts: HashMap<String, String>,
    pub details_open: bool,
    pub prefs: MessagePrefs,
    /// The list has loaded once (1.0.0 shows "Loading messages" until then).
    pub ready: bool,
    /// The window is in front showing messages (not voice): open
    /// conversations are marked read.
    pub reading: Arc<AtomicBool>,
    /// The window is in front, whichever screen it shows.
    in_front: bool,
    window: Option<gpui::AnyWindowHandle>,
    /// The website's live connection, while signed in (core inbox/live.rs).
    live: Option<LiveHandle>,
    live_task: Option<Task<()>>,
    /// The conversation followed on it, and whether it was viewed.
    followed: Option<(String, bool)>,
    /// A refresh asked for by the website, waiting a moment for more.
    refresh_soon: Option<Task<()>>,
    /// When the list and summary were last asked for again after a change:
    /// changes closer together than `REFRESH_GAP` share one refresh.
    refreshed_at: Option<Instant>,
    /// The list as last read whole: refreshes read its first page again.
    known_list: Arc<std::sync::Mutex<Option<invid_core::inbox::KnownList>>>,
    /// The newest message said to be seen, per conversation.
    seen_sent: HashMap<String, u64>,
    /// Who is typing in each conversation, by name, and when that was said.
    pub typing: HashMap<String, (Vec<String>, Instant)>,
    /// Messages on their way, per conversation (`outbox`).
    pub outbox: HashMap<String, super::outbox::DmOutbox>,
    /// Sends messages some other way than through the website: tests.
    pub send_hook: Option<super::outbox::SendHook>,
    /// Conversations opened lately, as they were left (`kept`).
    pub kept: super::kept::KeptThreads,
}

/// A typing list the website did not renew is dropped after this long
/// (it renews or clears it every 4 seconds while someone types).
const TYPING_KEPT: Duration = Duration::from_secs(8);
/// Changes the website reports together are fetched once.
const REFRESH_AFTER: Duration = Duration::from_millis(250);
/// The least time between two refreshes of the list for changes: a burst of
/// messages, reads and live updates asks the website once, not each time.
const REFRESH_GAP: Duration = Duration::from_secs(2);

impl EventEmitter<MessengerEvent> for Messenger {}

impl Messenger {
    /// The inbox of `me`, polling the website from now on.
    pub fn new(
        backend: Backend,
        avatars: Avatars,
        me: User,
        state: Entity<AppState>,
        window: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) -> Self {
        let prefs = backend.profile.message_prefs();
        let details_open = backend.profile.details_open();
        let mut this = Self::empty(Some(backend), Some(avatars), me, state, window, cx);
        // Nothing is read until a window is in front, showing messages.
        this.in_front = window.is_some();
        this.update_reading(cx);
        // The voice screen hides the open conversation without closing it.
        cx.observe(&this.state, |m, _, cx| m.update_reading(cx))
            .detach();
        this.prefs = prefs;
        crate::spelling::set_enabled(prefs.spellcheck, cx);
        this.details_open = details_open;
        this.watch_list(cx);
        this.watch_people(cx);
        this.watch_summary(cx);
        this.watch_live(cx);
        this
    }

    /// Fixture data for the preview: no website, no polling.
    pub fn fixture(
        me: User,
        state: Entity<AppState>,
        rows: Vec<Conversation>,
        people: People,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(None, None, me, state, None, cx);
        this.unread_threads = logic::unread_threads(&rows);
        this.rows = Some(rows);
        this.friends = people.friends;
        this.requests = people.requests;
        this.people_loaded = true;
        this.ready = true;
        this
    }

    fn empty(
        backend: Option<Backend>,
        avatars: Option<Avatars>,
        me: User,
        state: Entity<AppState>,
        window: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            pictures: cx.new(|_| Pictures::new(avatars)),
            state,
            me,
            rows: None,
            has_more: false,
            list_error: None,
            unread_threads: 0,
            filter: Filter::All,
            query: String::new(),
            pages: 1,
            list: None,
            friends: Vec::new(),
            requests: Vec::new(),
            people_loaded: false,
            people_error: None,
            people: None,
            summary: Summary::default(),
            summary_poll: None,
            seen_unread: None,
            announced: String::new(),
            notified: None,
            view: View::Messages,
            active: None,
            unread_at_open: 0,
            drafts: HashMap::new(),
            details_open: true,
            prefs: MessagePrefs::default(),
            ready: false,
            reading: Arc::new(AtomicBool::new(true)),
            in_front: true,
            window,
            live: None,
            live_task: None,
            followed: None,
            refresh_soon: None,
            refreshed_at: None,
            known_list: Arc::default(),
            seen_sent: HashMap::new(),
            typing: HashMap::new(),
            outbox: HashMap::new(),
            send_hook: None,
            kept: Default::default(),
        }
    }

    pub fn inbox(&self) -> Option<&Inbox> {
        self.backend.as_ref().map(|b| &b.inbox)
    }

    /// Read every page shown again, not only the first: the pages, filter
    /// or search changed, or a row may have gone from further down.
    fn watch_list_afresh(&mut self, cx: &mut Context<Self>) {
        *self.known_list.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.watch_list(cx);
    }

    /// Show the newest pages of conversations for the filter and search,
    /// asking at once and every 15 seconds.
    fn watch_list(&mut self, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let pages = Arc::new(AtomicU32::new(self.pages));
        let (filter, query) = (self.filter, self.query.clone());
        let mut poll = inbox.watch_list(filter, query.clone(), pages, self.known_list.clone());
        self.list = Some(cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let alive = this.update(cx, |m, cx| {
                    if m.filter != filter || m.query != query {
                        return;
                    }
                    match result {
                        Ok(page) => {
                            if filter == Filter::All && query.is_empty() {
                                m.unread_threads = logic::unread_threads(&page.items);
                            }
                            let mut rows = page.items;
                            // The open conversation reads as read at once, if
                            // it is showing.
                            if let Some(active) = &m.active
                                && m.view == View::Messages
                                && m.reading.load(Ordering::Relaxed)
                                && let Some(row) = rows.iter_mut().find(|r| &r.id == active)
                            {
                                row.unread = 0;
                                row.mention = false;
                            }
                            m.rows = Some(rows);
                            m.has_more = page.has_more;
                            m.list_error = None;
                        }
                        Err(Error::SignedOut) => m.signed_out(cx),
                        Err(error) => m.list_error = Some(error),
                    }
                    if !m.ready {
                        m.ready = true;
                        let unread = m.summary.messages as usize;
                        let notes = m.summary.notifications as usize;
                        m.state.update(cx, |s, cx| {
                            s.signed_in = true;
                            s.messages_unread = unread;
                            s.notifications_unread = notes;
                            cx.notify();
                        });
                    }
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn watch_people(&mut self, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let mut poll = inbox.watch_people();
        self.people = Some(cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let alive = this.update(cx, |m, cx| m.people_arrived(result, cx));
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn people_arrived(&mut self, result: Result<People, Error>, cx: &mut Context<Self>) {
        match result {
            Ok(people) => {
                self.friends = people.friends;
                self.requests = people.requests;
                self.people_loaded = true;
                self.people_error = None;
            }
            Err(Error::SignedOut) => self.signed_out(cx),
            Err(error) => self.people_error = Some(error),
        }
        cx.notify();
    }

    fn watch_summary(&mut self, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let mut poll = inbox.watch_summary();
        self.summary_poll = Some(cx.spawn(async move |this, cx| {
            while let Some(result) = poll.next().await {
                let alive = this.update(cx, |m, cx| match result {
                    Ok(summary) => m.summary_arrived(summary, cx),
                    Err(Error::SignedOut) => m.signed_out(cx),
                    Err(_) => {}
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Listen to the website's live connection: the list and the open
    /// conversation are fetched as soon as they change, and who is typing is
    /// shown. While it is up the polls only run every minute, to catch
    /// anything it missed; when it drops they go back to their own pace.
    fn watch_live(&mut self, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let (mut live, handle) = inbox.live();
        self.live = Some(handle);
        self.followed = None;
        self.sync_live();
        self.live_task = Some(cx.spawn(async move |this, cx| {
            while let Some(update) = live.next().await {
                if this.update(cx, |m, cx| m.live_update(update, cx)).is_err() {
                    break;
                }
            }
        }));
    }

    fn live_update(&mut self, update: LiveUpdate, cx: &mut Context<Self>) {
        match update {
            // Anything missed while it was down.
            LiveUpdate::Connected => {
                self.refresh_soon(cx);
                if let Some((id, _)) = &self.followed {
                    cx.emit(MessengerEvent::Changed(id.clone()));
                }
            }
            LiveUpdate::Lost => {
                if !self.typing.is_empty() {
                    self.typing.clear();
                    cx.notify();
                }
                // The views asked rarely while it was up: ask now, and as
                // often as they do without it from here on.
                self.changed(cx);
                if let Some((id, _)) = &self.followed {
                    cx.emit(MessengerEvent::Changed(id.clone()));
                }
            }
            LiveUpdate::Inbox => self.refresh_soon(cx),
            LiveUpdate::Conversation(id) => cx.emit(MessengerEvent::Changed(id)),
            LiveUpdate::Seen {
                conversation,
                cursors,
            } => cx.emit(MessengerEvent::Seen(conversation, cursors)),
            LiveUpdate::Attachment => {
                if let Some((id, _)) = &self.followed {
                    cx.emit(MessengerEvent::Changed(id.clone()));
                }
            }
            LiveUpdate::Typing {
                conversation,
                names,
            } => {
                if names.is_empty() {
                    self.typing.remove(&conversation);
                } else {
                    let at = Instant::now();
                    self.typing.insert(conversation.clone(), (names, at));
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(TYPING_KEPT).await;
                        let _ = this.update(cx, |m, cx| {
                            if m.typing.get(&conversation).is_some_and(|(_, t)| *t == at) {
                                m.typing.remove(&conversation);
                                cx.notify();
                            }
                        });
                    })
                    .detach();
                }
                cx.notify();
            }
        }
    }

    /// Fetch the list and the summary shortly, once for a burst of changes.
    fn refresh_soon(&mut self, cx: &mut Context<Self>) {
        if self.refresh_soon.is_some() {
            return;
        }
        self.refresh_soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFRESH_AFTER).await;
            let _ = this.update(cx, |m, cx| {
                m.refresh_soon = None;
                m.changed(cx);
            });
        }));
    }

    /// Follow the conversation on screen on the live connection, viewed
    /// while the window is in front.
    fn sync_live(&mut self) {
        let Some(live) = &self.live else { return };
        let want = self
            .active
            .clone()
            .filter(|_| self.view == View::Messages)
            .map(|id| (id, self.reading.load(Ordering::Relaxed)));
        if want == self.followed {
            return;
        }
        if let Some((old, _)) = &self.followed
            && want.as_ref().is_none_or(|(id, _)| id != old)
        {
            live.close(old.clone());
        }
        if let Some((id, viewing)) = &want {
            live.open(id.clone(), *viewing);
        }
        self.followed = want;
    }

    /// A keystroke in the open conversation's message box.
    pub fn typing(&self, id: &str) {
        if let Some(live) = &self.live
            && self.followed.as_ref().is_some_and(|(f, _)| f == id)
        {
            live.typing(id.to_owned());
        }
    }

    /// The newest message from someone else in the open conversation, read
    /// while it is showing: tell the website live, once per message.
    pub fn seen(&mut self, id: &str, message: u64) {
        let Some(live) = &self.live else { return };
        if !self.reading.load(Ordering::Relaxed)
            || self.followed.as_ref().is_none_or(|(f, _)| f != id)
            || self.seen_sent.get(id).is_some_and(|sent| *sent >= message)
        {
            return;
        }
        self.seen_sent.insert(id.to_owned(), message);
        live.seen(id.to_owned(), message);
    }

    /// The message went, or the box emptied.
    pub fn stop_typing(&self) {
        if let Some(live) = &self.live {
            live.stop_typing();
        }
    }

    /// Who is typing in a conversation, as a line to show.
    pub fn typing_line(&self, id: &str) -> Option<String> {
        let (names, _) = self.typing.get(id)?;
        logic::typing_text(names)
    }

    /// Ask for the summary again now (after something read or answered).
    pub fn refresh_summary(&mut self, cx: &mut Context<Self>) {
        self.watch_summary(cx);
    }

    fn summary_arrived(&mut self, summary: Summary, cx: &mut Context<Self>) {
        if self.seen_unread.is_some_and(|seen| summary.messages > seen) {
            self.announce(cx);
        }
        self.seen_unread = Some(summary.messages);
        self.summary = summary;
        if self.ready {
            self.state.update(cx, |s, cx| {
                s.messages_unread = summary.messages as usize;
                s.notifications_unread = summary.notifications as usize;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// The unread count went up: find the conversation and, unless it is
    /// muted, play the sound and (behind other windows) notify and flash.
    fn announce(&mut self, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let job = inbox.announce();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |m, cx| {
                let prefs = m.prefs;
                let focused = m.in_front;
                let latest = match result {
                    Ok(latest) => latest,
                    Err(_) => {
                        // The count went up but the list did not load: still worth a sound.
                        if prefs.plays_sound(focused) {
                            m.play_sound();
                        }
                        return;
                    }
                };
                let Some(latest) = latest.filter(|_| !prefs.muted) else {
                    return;
                };
                if latest.key == m.announced {
                    return;
                }
                m.announced = latest.key.clone();
                if prefs.plays_sound(focused) {
                    m.play_sound();
                }
                if focused {
                    return;
                }
                if prefs.desktop {
                    m.notified = Some(latest.conversation.clone());
                    cx.show_system_notification(SystemNotification {
                        tag: INBOX_TAG.into(),
                        title: latest.title.into(),
                        body: latest.body.into(),
                        actions: Vec::new(),
                    });
                }
                if prefs.flash
                    && let Some(window) = m.window
                {
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, w, _| w.request_attention());
                    });
                }
            });
        })
        .detach();
    }

    fn play_sound(&self) {
        if let (Some(clip), Some(b)) = (
            crate::assets::get(crate::assets::NOTIFICATION_SOUND),
            &self.backend,
        ) {
            // The sound pack's own direct message sound, if it has one.
            b.player.play_direct(
                &b.profile.sounds(),
                clip,
                0.6,
                &b.profile.audio_prefs().output_id,
            );
        }
    }

    fn signed_out(&mut self, cx: &mut Context<Self>) {
        self.list = None;
        self.people = None;
        self.summary_poll = None;
        self.live = None;
        self.live_task = None;
        self.followed = None;
        self.typing.clear();
        cx.emit(MessengerEvent::Home);
        cx.emit(MessengerEvent::SignedOut);
    }

    pub fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            self.pages = 1;
            self.rows = None;
            self.watch_list_afresh(cx);
        }
        cx.notify();
    }

    pub fn set_query(&mut self, query: String, cx: &mut Context<Self>) {
        if self.query != query {
            self.query = query;
            self.pages = 1;
            self.rows = None;
            self.watch_list_afresh(cx);
            cx.notify();
        }
    }

    /// Ask again now (Try again, and after a change the list shows).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.watch_list_afresh(cx);
    }

    pub fn show_more(&mut self, cx: &mut Context<Self>) {
        self.pages = (self.pages + 1).min(invid_core::inbox::MAX_PAGES);
        self.watch_list_afresh(cx);
    }

    /// Something the list shows changed: ask for it and the summary again,
    /// at once if they were last asked for over `REFRESH_GAP` ago, else once
    /// that much time has passed, for every change meanwhile.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        let wait = refresh_wait(self.refreshed_at.map(|at| at.elapsed()));
        if wait.is_zero() {
            self.refresh_soon = None;
            self.refresh_now(cx);
            return;
        }
        if self.refresh_soon.is_some() {
            return;
        }
        self.refresh_soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |m, cx| {
                m.refresh_soon = None;
                m.refresh_now(cx);
            });
        }));
    }

    fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.refreshed_at = Some(Instant::now());
        self.watch_list(cx);
        self.watch_summary(cx);
    }

    pub fn reload_people(&mut self, cx: &mut Context<Self>) {
        self.people_error = None;
        self.watch_people(cx);
        self.watch_summary(cx);
        cx.notify();
    }

    pub fn go_home(&mut self, cx: &mut Context<Self>) {
        self.view = View::Messages;
        self.sync_live();
        let reset = self.filter != Filter::All || !self.query.is_empty();
        self.filter = Filter::All;
        self.query.clear();
        if reset {
            self.pages = 1;
            self.rows = None;
            self.watch_list_afresh(cx);
        }
        cx.emit(MessengerEvent::Home);
        cx.notify();
    }

    pub fn show(&mut self, view: View, cx: &mut Context<Self>) {
        self.view = view;
        self.sync_live();
        cx.notify();
    }

    pub fn open(&mut self, id: String, cx: &mut Context<Self>) {
        self.unread_at_open = self
            .rows
            .iter()
            .flatten()
            .find(|r| r.id == id)
            .map_or(0, |r| r.unread);
        if let Some(row) = self.rows.iter_mut().flatten().find(|r| r.id == id) {
            row.unread = 0;
            row.mention = false;
        }
        self.active = Some(id.clone());
        self.view = View::Messages;
        self.sync_live();
        cx.emit(MessengerEvent::Opened(id));
        cx.notify();
    }

    /// Compose finished: the list goes back to everything and opens it.
    pub fn started(&mut self, id: String, cx: &mut Context<Self>) {
        if self.filter != Filter::All || !self.query.is_empty() {
            self.filter = Filter::All;
            self.query.clear();
            cx.emit(MessengerEvent::Home);
        }
        self.pages = 1;
        self.open(id, cx);
        self.changed(cx);
    }

    /// A friend's direct conversation, or a new message to the people.
    pub fn message(&mut self, people: Vec<Person>, cx: &mut Context<Self>) {
        let direct = (people.len() == 1)
            .then(|| {
                self.rows.iter().flatten().find(|r| {
                    !logic::is_group(r) && r.primary.as_ref().is_some_and(|p| p.id == people[0].id)
                })
            })
            .flatten()
            .map(|r| r.id.clone());
        match direct {
            Some(id) => self.open(id, cx),
            None => self.show(
                View::Compose {
                    to: people,
                    add_to: None,
                },
                cx,
            ),
        }
    }

    /// Whether there is a direct conversation with this person already.
    pub fn has_direct(&self, person: u64) -> bool {
        self.rows
            .iter()
            .flatten()
            .any(|r| !logic::is_group(r) && r.primary.as_ref().is_some_and(|p| p.id == person))
    }

    pub fn row(&self, id: &str) -> Option<&Conversation> {
        self.rows.iter().flatten().find(|r| r.id == id)
    }

    pub fn patch_row(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut Conversation),
        cx: &mut Context<Self>,
    ) {
        if let Some(row) = self.rows.iter_mut().flatten().find(|r| r.id == id) {
            change(row);
            cx.notify();
        }
    }

    /// Pin, mute or archive from the list, then refresh; a toast says so.
    pub fn change_row(&mut self, id: String, what: Change, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let job = inbox.change(id.clone(), what);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |m, cx| match result {
                Ok(()) => {
                    m.patch_row(
                        &id,
                        |r| match what {
                            Change::Pin(on) => r.pinned = on,
                            Change::Mute(on) => r.muted = on,
                            Change::Archive(on) => r.archived = on,
                        },
                        cx,
                    );
                    m.changed(cx);
                    match what {
                        Change::Archive(true) => crate::ui::toast::show(
                            crate::ui::Toast::info(
                                "Conversation archived",
                                "It comes back when someone replies.",
                            ),
                            cx,
                        ),
                        Change::Archive(false) => {
                            crate::ui::toast::show(crate::ui::Toast::info("Moved to inbox", ""), cx)
                        }
                        _ => {}
                    }
                }
                Err(e) => fail("Couldn't update the conversation", e, cx),
            });
        })
        .detach();
    }

    pub fn mark_read(&mut self, id: String, up_to: Option<u64>, cx: &mut Context<Self>) {
        let Some(inbox) = self.inbox() else { return };
        let job = inbox.mark_read(id.clone(), up_to);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |m, cx| match result {
                Ok(()) => {
                    m.patch_row(
                        &id,
                        |r| {
                            r.unread = 0;
                            r.mention = false;
                        },
                        cx,
                    );
                    m.changed(cx);
                }
                Err(e) => fail("Couldn't mark it as read", e, cx),
            });
        })
        .detach();
    }

    /// Leave a group; the open conversation closes if it was this one.
    pub fn leave(&mut self, id: String, cx: &mut Context<Self>) -> Task<Result<(), Error>> {
        let Some(inbox) = self.inbox() else {
            return Task::ready(Err(Error::Cancelled));
        };
        let job = inbox.leave(id.clone());
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |m, cx| {
                if result.is_ok() {
                    if m.active.as_deref() == Some(id.as_str()) {
                        m.active = None;
                        m.sync_live();
                    }
                    // Its row may be on any page: read them all again.
                    *m.known_list.lock().unwrap_or_else(|p| p.into_inner()) = None;
                    m.changed(cx);
                    cx.notify();
                }
            });
            result
        })
    }

    /// The conversation is gone for this person (left, removed, deleted).
    pub fn gone(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active.take() {
            self.kept.remove(&id);
        }
        *self.known_list.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.changed(cx);
        cx.notify();
    }

    pub fn set_details(&mut self, open: bool, cx: &mut Context<Self>) {
        self.details_open = open;
        if let Some(b) = &self.backend {
            let _ = b.profile.save_details_open(open);
        }
        cx.notify();
    }

    pub fn set_prefs(&mut self, prefs: MessagePrefs, cx: &mut Context<Self>) {
        if let Some(b) = &self.backend
            && let Err(error) = b.profile.save_message_prefs(prefs)
        {
            crate::ui::toast::show(
                crate::ui::Toast::danger(
                    "Couldn't save the setting",
                    crate::debug::io_error(
                        cx,
                        "Unlock your keyring and try again.",
                        "NativeProfile::save_message_prefs",
                        &error,
                    ),
                ),
                cx,
            );
            return;
        }
        self.prefs = prefs;
        crate::spelling::set_enabled(prefs.spellcheck, cx);
        if let Some(hook) = cx.try_global::<PrefsHook>().map(|h| h.0.clone()) {
            hook(prefs, cx);
        }
        cx.notify();
    }

    /// The window showing this inbox, once there is one: a notification
    /// flashes it.
    pub fn set_window(&mut self, window: gpui::AnyWindowHandle) {
        self.window = Some(window);
    }

    /// Mark the window in front or behind: open conversations are read only
    /// in front.
    pub fn set_reading(&mut self, in_front: bool, cx: &mut Context<Self>) {
        self.in_front = in_front;
        self.update_reading(cx);
    }

    /// Conversations are read only with the window in front showing them:
    /// on the voice screen the open one stays unread, counted on the
    /// Messages button, and the website still notifies about it.
    fn update_reading(&mut self, cx: &mut Context<Self>) {
        let reading = self.in_front && self.state.read(cx).mode == Mode::Messages;
        let was = self.reading.swap(reading, Ordering::Relaxed);
        self.sync_live();
        // Back to it: read what came meanwhile now, not at the next poll.
        if reading
            && !was
            && let Some(id) = self.active.clone().filter(|_| self.view == View::Messages)
        {
            cx.emit(MessengerEvent::Changed(id));
        }
    }
}

pub type PrefsFn = dyn Fn(MessagePrefs, &mut App);

/// Told when message settings change here, so the tray menu can follow.
#[derive(Clone)]
pub struct PrefsHook(pub Rc<PrefsFn>);
impl Global for PrefsHook {}

pub(super) fn inbox_error(cx: &App, error: Error) -> String {
    let text = match error {
        Error::TooMany(seconds) => logic::too_many_text(seconds),
        Error::Limited(limit, seconds) => logic::limited_text(limit, seconds),
        _ => logic::error_text(error).to_owned(),
    };
    crate::debug::error(cx, text, format_args!("Inbox::{error:?}"))
}

/// How long a change waits before the list is asked for again, given how
/// long ago it last was: nothing the first time, else the rest of the gap.
fn refresh_wait(since_last: Option<Duration>) -> Duration {
    since_last.map_or(Duration::ZERO, |ago| REFRESH_GAP.saturating_sub(ago))
}

/// A request failed.
pub fn fail(title: &str, error: Error, cx: &mut App) {
    crate::ui::toast::show(
        crate::ui::Toast::danger(title.to_owned(), inbox_error(cx, error)),
        cx,
    );
}

/// The open Messenger in this app, for the notification response.
#[derive(Clone)]
pub struct Current(pub WeakEntity<Messenger>);
impl Global for Current {}

/// A desktop notification was chosen: bring the window forward and open
/// the conversation it was about.
pub fn notification_chosen(window: &mut Window, cx: &mut App) {
    window.activate_window();
    let Some(messenger) = cx.try_global::<Current>().and_then(|c| c.0.upgrade()) else {
        return;
    };
    messenger.update(cx, |m, cx| {
        m.state
            .update(cx, |s, cx| s.set_mode(crate::state::Mode::Messages, cx));
        if let Some(id) = m.notified.take() {
            m.open(id, cx);
        }
    });
    cx.dismiss_system_notification(INBOX_TAG).detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_inbox_signed_out_tells_the_account(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::default());
        let me = User {
            id: 7,
            username: "sam".into(),
        };
        let messenger =
            cx.new(|cx| Messenger::fixture(me, state, Vec::new(), Default::default(), cx));
        let heard = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = heard.clone();
        cx.update(|cx| {
            cx.subscribe(&messenger, move |_, event: &MessengerEvent, _| {
                log.borrow_mut().push(event.clone())
            })
            .detach()
        });
        messenger.update(cx, |m, cx| m.signed_out(cx));
        cx.run_until_parked();
        assert!(heard.borrow().contains(&MessengerEvent::SignedOut));
    }

    #[gpui::test]
    fn friends_say_they_are_loading_or_why_they_could_not(cx: &mut gpui::TestAppContext) {
        let state = cx.new(|_| AppState::default());
        let me = User {
            id: 7,
            username: "sam".into(),
        };
        let messenger =
            cx.new(|cx| Messenger::fixture(me, state, Vec::new(), Default::default(), cx));
        messenger.update(cx, |m, cx| {
            m.people_loaded = false;
            m.people_arrived(Err(Error::Network), cx);
            assert!(!m.people_loaded);
            assert_eq!(m.people_error, Some(Error::Network));
            // Try again clears the failure while it asks.
            m.reload_people(cx);
            assert_eq!(m.people_error, None);
            m.people_arrived(Ok(People::default()), cx);
            assert!(m.people_loaded && m.people_error.is_none());
        });
    }

    #[test]
    fn heartbeats_are_paced_and_say_when_active() {
        let s = Duration::from_secs;
        assert_eq!(heartbeat_due(s(0), None), Some(true));
        assert_eq!(heartbeat_due(s(70), None), Some(false));
        assert_eq!(heartbeat_due(s(0), Some((s(30), true))), None);
        assert_eq!(heartbeat_due(s(20), Some((s(30), false))), None);
        assert_eq!(heartbeat_due(s(5), Some((s(30), false))), Some(true));
        assert_eq!(heartbeat_due(s(0), Some((s(61), true))), Some(true));
    }

    #[test]
    fn changes_close_together_share_one_list_refresh() {
        let ms = Duration::from_millis;
        assert_eq!(refresh_wait(None), Duration::ZERO);
        assert_eq!(refresh_wait(Some(ms(200))), ms(1800));
        assert_eq!(refresh_wait(Some(ms(2500))), Duration::ZERO);
        // Five changes a second ask for the list at most once in two.
        let mut last: Option<u64> = None;
        let mut asks = 0;
        for at in (0..50u64).map(|n| n * 200) {
            if refresh_wait(last.map(|l| ms(at - l))).is_zero() {
                last = Some(at);
                asks += 1;
            }
        }
        assert!(asks <= 5, "{asks} list requests in ten seconds");
    }

    #[test]
    fn site_paths_stay_on_the_site() {
        assert_eq!(profile_path(42), "/profile/id/42");
        assert_eq!(login_error(AccountError::Refused), "Invalid credentials");
    }
}
