//! Direct Protocol 2 discovery. No website credentials, cookies, proxy,
//! redirects or loopback tunnel are involved.
use crate::{
    IdentityError, Servers,
    voice_tls::{Seen, Target},
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, StatusCode, body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use std::{net::Ipv6Addr, sync::Arc, time::Duration};
use tokio::{task::AbortHandle, time::timeout};

const MAX_RESPONSE: usize = 64 * 1024;

/// A bookmark as the manager shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkInfo {
    pub name: String,
    pub address: String,
    pub startup: bool,
    /// The trusted certificate's fingerprint, as colon-separated hex.
    pub pin: Option<String>,
    pub server_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    InvalidBookmark,
    Untrusted([u8; 32]),
    /// The certificate is not the saved one. Carries the one presented.
    Changed([u8; 32]),
    Identity(IdentityError),
    /// A session or another change is in progress.
    Busy,
    Storage,
    Transport,
    Timeout,
    InvalidResponse,
    Protocol,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Info {
    protocol: u32,
    server_id: String,
    password_required: bool,
    online: u32,
    max_users: u32,
    version: String,
    name: String,
    #[serde(default)]
    features: Vec<String>,
}

impl Info {
    /// Whether a member spends no use of an invite they send, so that one can
    /// be sent only to learn its channel.
    fn member_invites(&self) -> bool {
        self.features.iter().any(|f| f == "invite.member")
    }
}

/// Only show values from a verified endpoint. A successful check does not
/// imply that a voice session was established.
#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    pub password_required: bool,
    pub online: u32,
    pub max_users: u32,
}

struct Cancel(AbortHandle);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The only way to construct a verified destination is a fresh discovery.
pub struct Verified<'a> {
    pub(crate) bookmark: &'a crate::Bookmark,
    pub(crate) fingerprint: [u8; 32],
    pub(crate) id: String,
    pub(crate) name: String,
    /// See `Info::member_invites`.
    pub(crate) member_invites: bool,
    pub status: Status,
}

impl Verified<'_> {
    pub fn server_id(&self) -> &str {
        &self.id
    }
}

impl Servers {
    /// Check a saved server under a single deadline covering DNS through body.
    pub async fn discover(&self, index: usize) -> Result<Status, Failure> {
        Ok(self.verify(index).await?.status)
    }

    pub async fn verify(&self, index: usize) -> Result<Verified<'_>, Failure> {
        self.verify_trusting(index, None).await
    }

    /// As `verify`, for a certificate a person has just confirmed by its
    /// fingerprint: only that certificate is accepted.
    pub async fn verify_trusting(
        &self,
        index: usize,
        trusted: Option<[u8; 32]>,
    ) -> Result<Verified<'_>, Failure> {
        timeout(Duration::from_secs(10), self.fetch_info(index, trusted))
            .await
            .map_err(|_| Failure::Timeout)?
    }

    async fn fetch_info(
        &self,
        index: usize,
        trusted: Option<[u8; 32]>,
    ) -> Result<Verified<'_>, Failure> {
        let bookmark = self.saved.get(index).ok_or(Failure::InvalidBookmark)?;
        let (status, body, seen, _) = exchange(bookmark, trusted.or(bookmark.pin), None).await?;
        let fingerprint = seen.fingerprint;
        let info = read_info(status, &body)?;
        self.verify_identity(bookmark, &fingerprint, &info.server_id, trusted.as_ref())
            .map_err(Failure::Identity)?;
        Ok(Verified {
            bookmark,
            fingerprint,
            member_invites: info.member_invites(),
            id: info.server_id,
            name: info.name.trim().chars().take(100).collect(),
            status: Status {
                password_required: info.password_required,
                online: info.online,
                max_users: info.max_users,
            },
        })
    }
}

fn read_info(status: StatusCode, body: &[u8]) -> Result<Info, Failure> {
    if status != StatusCode::OK {
        return Err(Failure::InvalidResponse);
    }
    let info: Info = serde_json::from_slice(body).map_err(|_| Failure::InvalidResponse)?;
    if info.protocol != 2 {
        return Err(Failure::Protocol);
    }
    if info.max_users == 0
        || info.name.trim().is_empty()
        || info.version.is_empty()
        || info.features.len() > 256
    {
        return Err(Failure::InvalidResponse);
    }
    Ok(info)
}

/// Asks the server a link leads to who it is. It has to show the link's
/// certificate or, since a public one is replaced every few weeks while links
/// live on, one accepted for the link's host as for a server added by its
/// address. The invite is not sent.
async fn ask(
    link: &crate::invite::Link,
) -> Result<(Info, crate::invite::Certificate), crate::invite::JoinError> {
    use crate::invite::Certificate;
    let ask = |pin| {
        http(
            &link.host,
            link.port,
            pin,
            Request::get("/api/info").header("Accept", "application/json"),
            Bytes::new(),
            MAX_RESPONSE,
        )
    };
    let answer = async {
        match ask(Some(link.fingerprint)).await {
            Err(Failure::Changed(_)) => Ok((ask(None).await?, true)),
            answer => Ok::<_, Failure>((answer?, false)),
        }
    };
    let ((status, body, seen, _), renewed) = timeout(Duration::from_secs(10), answer)
        .await
        .map_err(|_| Failure::Timeout)??;
    let certificate = match (renewed, seen.trusted) {
        (true, _) => Certificate::Renewed,
        (false, true) => Certificate::Public,
        (false, false) => Certificate::Private,
    };
    Ok((read_info(status, &body)?, certificate))
}

impl crate::migration::NativeProfile {
    /// Asks the server a link leads to for its name (see `ask`), and checks
    /// that it fits the saved servers. Nothing is saved and the invite is
    /// not sent.
    pub async fn preview(
        &self,
        link: crate::invite::Link,
    ) -> Result<crate::invite::Preview, crate::invite::JoinError> {
        let (info, certificate) = ask(&link).await?;
        let name = crate::inbox::display_text(info.name.trim(), 100);
        let name = match name.trim() {
            "" => link.host.clone(),
            name => name.to_owned(),
        };
        let servers = self.servers();
        let invited = servers.invited(&link, &info.server_id, &name, certificate)?;
        Ok(crate::invite::Preview {
            name,
            online: info.online,
            member_invites: info.member_invites(),
            saved: (servers.bookmarks().get(invited.index))
                .map(|b| format!("{}:{}", b.host, b.port)),
            id: info.server_id,
            certificate,
            link,
        })
    }
}

/// The link a first connection is made for.
enum Opening {
    /// To a server that isn't saved yet, or not known by its identity.
    Join(crate::invite::Preview),
    /// To one that is.
    Saved(crate::invite::Link),
}

/// Who a Connection is opened for, and so what it does by itself.
pub enum Open {
    /// A person who waits for it. Its sign-in goes ahead of the others, and
    /// a first connection that fails says so at once.
    Person {
        password: Option<zeroize::Zeroizing<String>>,
        /// The voice channel to join once connected, if still allowed.
        channel: Option<String>,
    },
    /// Going back on launch to where voice was. As for a person, but a first
    /// connection that can't reach the server (the network is often not up
    /// yet at sign-in) is tried again.
    Launch { channel: Option<String> },
    /// Keeping a bookmark connected. It joins no channel, opens no sound
    /// device and asks for nothing: what only the person can give ends it
    /// with an error that says so (`session::Error::needs`). Anything that
    /// may pass is tried again for as long as the feed is wanted.
    Background,
}

/// A feed's first connection, and how the later ones are made.
struct Opened {
    address: Option<String>,
    password: Option<zeroize::Zeroizing<String>>,
    channel: Option<String>,
    retry: crate::session::Retry,
    urgent: bool,
    link: Option<Opening>,
}

impl Opened {
    fn new(address: Option<String>, retry: crate::session::Retry) -> Self {
        Self {
            address,
            password: None,
            channel: None,
            retry,
            urgent: true,
            link: None,
        }
    }
}

/// How long a change to one server waits for its session to close.
const CLOSING: Duration = Duration::from_secs(3);

/// A bot signed in (`Discovery::open_bot_session`).
pub struct BotSession {
    pub feed: crate::session::Feed,
    /// Each new message in a channel it can see, once.
    pub messages: tokio::sync::mpsc::Receiver<crate::text::Incoming>,
    /// Each message that was edited, deleted, pinned or reacted to there.
    pub changes: tokio::sync::mpsc::Receiver<crate::text::Changed>,
    /// Counts those it wasn't told of, over every reconnection.
    pub missed: crate::text::Missed,
}

/// A single background runtime for user-initiated checks. Dropping the caller's
/// future cancels both the request and its connection driver.
pub struct Discovery {
    runtime: tokio::runtime::Runtime,
    profile: Arc<crate::migration::NativeProfile>,
    /// The sessions of this run, one per server at a time.
    connections: crate::connections::Connections,
    /// Held while the saved list is changed (`NativeProfile::edits`).
    edits: Arc<tokio::sync::Mutex<()>>,
    avatars: crate::avatars::Avatars,
    previews: crate::profile_preview::Cache,
}

impl Discovery {
    pub(crate) fn new(profile: Arc<crate::migration::NativeProfile>) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            // Two, so that a sign-in or a busy server on one of many
            // Connections doesn't hold up the one with voice.
            .worker_threads(2)
            .enable_all()
            .build()?;
        let avatars = crate::avatars::Avatars::new(runtime.handle().clone());
        Ok(Self {
            runtime,
            connections: crate::connections::Connections::new(profile.logins.clone()),
            edits: profile.edits.clone(),
            profile,
            avatars,
            previews: Default::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn block_on<T>(&self, job: impl Future<Output = T>) -> T {
        self.runtime.block_on(job)
    }

    /// What an open session to `address` holds.
    #[cfg(test)]
    pub(crate) fn hold(&self, address: &str) -> impl Sized + use<> {
        let (_, turn, _, listed) = self.connections.place(Some(address)).split();
        let held = self.runtime.handle().spawn(turn.take());
        while !held.is_finished() {
            std::thread::yield_now();
        }
        (listed, held)
    }

    /// Called by the desktop outside the runtime after its window loop ends.
    pub fn offline(&self) {
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(2), self.profile.offline()).await;
        });
    }

    /// After `shutdown`, for the restart after an update: lets the new
    /// process open the profile before this one has exited.
    pub fn release_profile(&self) -> std::io::Result<()> {
        self.profile.release()
    }

    /// Call after the application event loop exits, outside the runtime.
    pub fn shutdown(&self) {
        self.runtime.block_on(self.connections.shutdown(CLOSING));
    }

    /// Opens a Connection to the bookmark at `address`, as `address()` gives
    /// it, beside those to other servers. Each is a feed of its own, and
    /// dropping it disconnects; another to the same server first waits for
    /// that. Voice is on one of them: joining a channel on one server leaves
    /// the channel on any other.
    ///
    /// While the bookmark's "Stay connected" is on, one that is lost is won
    /// back however long that takes, rather than given up after 15 attempts.
    pub fn open(&self, address: String, how: Open) -> crate::session::Feed {
        use crate::session::Retry;
        let stays = self.stay_connected(&address);
        let mut opened = Opened::new(Some(address), Retry::LOST.endless(stays));
        match how {
            Open::Person { password, channel } => {
                (opened.password, opened.channel) = (password, channel);
            }
            Open::Launch { channel } => {
                opened.channel = channel;
                opened.retry = if stays {
                    Retry::BACKGROUND
                } else {
                    Retry::UNREACHABLE
                };
            }
            Open::Background => {
                opened.urgent = false;
                opened.retry = Retry::BACKGROUND;
            }
        }
        self.open_feed(opened)
    }

    /// Signs a bot in on the saved server at `address` with its token, on a
    /// profile of its own (`NativeProfile::open_with`); nobody is signed in to
    /// the website. The certificate has to be trusted first
    /// ([`Self::trust`]). The bot's device is made with its first sign-in and
    /// kept in the profile; the token isn't kept.
    ///
    /// The feed is an ordinary one, without voice, and goes on for as long as
    /// it is wanted. It ends when a person is needed: with
    /// [`crate::session::Error::BadToken`], `BotDeleted` or `BotTokenOver` the
    /// token works no more. Beside it come the new messages of every channel
    /// the bot can see.
    pub fn open_bot(
        &self,
        address: String,
        token: crate::bot::Token,
    ) -> (
        crate::session::Feed,
        tokio::sync::mpsc::Receiver<crate::text::Incoming>,
    ) {
        let BotSession { feed, messages, .. } = self.open_bot_session(address, token);
        (feed, messages)
    }

    /// The same, with a count of the messages the bot wasn't told of.
    pub fn open_bot_session(&self, address: String, token: crate::bot::Token) -> BotSession {
        use crate::session::{Error, Retry, Run};
        let (listener, messages, changes) = crate::text::Listener::with_changes();
        let missed = listener.missed();
        let run = Run {
            place: self.connections.place(Some(&address)),
            retry: Retry::BACKGROUND,
            rejoin: None,
            urgent: Default::default(),
        };
        let shared = Arc::new((self.profile.clone(), address, token, listener));
        let known = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let feed = crate::session::Feed::start(self.runtime.handle(), run, move || {
            let (shared, known) = (shared.clone(), known.clone());
            async move {
                let (profile, address, token, listener) = &*shared;
                let index = profile.servers().at(address).ok_or(Error::Invalid)?;
                let mut peer = profile.connect_bot(index, token, &known).await?;
                peer.listener = Some(listener.clone());
                Ok(peer.with_profile(profile.clone()))
            }
        });
        BotSession {
            feed,
            messages,
            changes,
            missed,
        }
    }

    /// The servers with a feed now: connected, connecting or reconnecting.
    pub fn connected(&self) -> Vec<String> {
        self.connections.addresses()
    }

    /// Sign in explicitly and run the session on the core runtime. A
    /// session that is lost is reopened with a fresh sign-in, and returns
    /// to the voice channel it was in if that is still allowed.
    pub fn connect(
        &self,
        index: usize,
        password: Option<zeroize::Zeroizing<String>>,
    ) -> crate::session::Feed {
        self.connect_to(index, password, None)
    }

    /// As `connect`, then join `channel` once connected, if still allowed:
    /// for going back where the app closed (`NativeProfile::startup_target`).
    pub fn connect_to(
        &self,
        index: usize,
        password: Option<zeroize::Zeroizing<String>>,
        channel: Option<String>,
    ) -> crate::session::Feed {
        self.open_feed(Opened {
            password,
            channel,
            ..Opened::new(self.address(index), crate::session::Retry::LOST)
        })
    }

    pub fn connect_address(
        &self,
        address: String,
        password: Option<zeroize::Zeroizing<String>>,
        channel: Option<String>,
    ) -> crate::session::Feed {
        self.open_feed(Opened {
            password,
            channel,
            ..Opened::new(Some(address), crate::session::Retry::LOST)
        })
    }

    /// As `connect_to`, for going back on launch: a first connection that
    /// can't reach the server (the network is often not up yet at sign-in)
    /// keeps trying on the reconnect schedule. Refusals still end it.
    pub fn connect_on_launch(&self, index: usize, channel: Option<String>) -> crate::session::Feed {
        self.open_feed(Opened {
            channel,
            ..Opened::new(self.address(index), crate::session::Retry::UNREACHABLE)
        })
    }

    /// Asks the server an invite link leads to who it is. See
    /// `NativeProfile::preview`.
    pub fn preview(
        &self,
        link: crate::invite::Link,
    ) -> impl Future<Output = Result<crate::invite::Preview, crate::invite::JoinError>> + use<>
    {
        let profile = self.profile.clone();
        let job = self
            .runtime
            .spawn(async move { profile.preview(link).await });
        let cancel = Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await.map_err(|_| Failure::Transport)?
        }
    }

    /// The link a short one stands for, asked of the website.
    pub fn resolve_link(
        &self,
        short: crate::invite_link::Short,
    ) -> impl Future<Output = Result<crate::invite::Link, crate::invite_link::LinkError>> + use<>
    {
        let job = (self.runtime).spawn(async move { crate::invite_link::resolve(&short).await });
        let cancel = Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await
                .unwrap_or(Err(crate::invite_link::LinkError::Unavailable))
        }
    }

    /// The short link for one of a server's invites, made by the website.
    /// `ends` is when the invite does (ms).
    pub fn short_link(
        &self,
        link: crate::invite::Link,
        ends: Option<u64>,
    ) -> impl Future<Output = Result<String, crate::invite_link::LinkError>> + use<> {
        let profile = self.profile.clone();
        // Not cancelled with the dialog: the secret that comes back is kept.
        let job = (self.runtime).spawn(async move { profile.short_link(&link, ends).await });
        async move {
            job.await
                .unwrap_or(Err(crate::invite_link::LinkError::Unavailable))
        }
    }

    /// Takes down the short links made here for these invites (by token).
    pub fn drop_short_links(&self, tokens: Vec<String>) {
        let profile = self.profile.clone();
        (self.runtime).spawn(async move { profile.drop_short_links(&tokens).await });
    }

    /// Joins the server a link leads to, once the person agreed. The invite
    /// is sent once; a session lost later is reopened as any other is.
    pub fn join(&self, preview: crate::invite::Preview) -> crate::session::Feed {
        let address = preview.address();
        let stays = self.stay_connected(&address);
        self.open_feed(Opened {
            link: Some(Opening::Join(preview)),
            ..Opened::new(Some(address), crate::session::Retry::LOST.endless(stays))
        })
    }

    /// Connects to the saved server at `address` for a link that leads to
    /// it. See `NativeProfile::connect_opened`.
    pub fn open_saved(&self, address: String, link: crate::invite::Link) -> crate::session::Feed {
        let stays = self.stay_connected(&address);
        self.open_feed(Opened {
            link: Some(Opening::Saved(link)),
            ..Opened::new(Some(address), crate::session::Retry::LOST.endless(stays))
        })
    }

    fn open_feed(&self, opened: Opened) -> crate::session::Feed {
        use crate::session::Error;
        let Opened {
            address,
            password,
            channel,
            retry,
            urgent,
            mut link,
        } = opened;
        let profile = self.profile.clone();
        let place = self.connections.place(address.as_deref());
        // A session outlives changes to the list: find its server by address
        // each time it reconnects, never by its old place.
        let address = address.map(Arc::new);
        let urgent = Arc::new(crate::logins::Urgent::new(urgent));
        let run = crate::session::Run {
            place,
            retry,
            rejoin: channel,
            urgent: urgent.clone(),
        };
        let logins = self.connections.logins().clone();
        crate::session::Feed::start(self.runtime.handle(), run, move || {
            let (profile, password) = (profile.clone(), password.clone());
            let (address, logins, urgent) = (address.clone(), logins.clone(), urgent.clone());
            // Only for the first connection: a failure of that one ends
            // the feed.
            let link = link.take();
            async move {
                let user = profile
                    .remembered()
                    .await
                    .map_err(Error::Account)?
                    .ok_or(Error::Account(crate::account::Error::Expired))?;
                let address = address.as_deref().map(String::as_str);
                let find = || {
                    let servers = profile.servers();
                    let index = address.and_then(|a| servers.at(a)).ok_or(Error::Invalid)?;
                    let b = &servers.bookmarks()[index];
                    Ok::<_, Error>((index, b.pin, b.server_id.clone()))
                };
                let waited_for = *urgent.borrow();
                if link.is_none() && !waited_for {
                    // A server that doesn't answer, or needs the person, takes
                    // no turn from those that would connect.
                    profile
                        .worth_connecting(find()?.0, user.id, password.is_some())
                        .await?;
                }
                let _turn = logins.turn(&urgent).await;
                if let Some(Opening::Join(preview)) = &link {
                    return profile.connect_account_link(preview, user.id).await;
                }
                loop {
                    let used = find()?;
                    let peer = match &link {
                        Some(Opening::Saved(link)) => {
                            (profile.connect_account_opened(used.0, user.id, link)).await?
                        }
                        _ => {
                            let password = password.as_ref().map(|p| p.as_str());
                            profile.connect_account(used.0, user.id, password).await?
                        }
                    };
                    // Nothing keeps the list as it is meanwhile. Where the
                    // bookmark went, or its trust was forgotten, this isn't
                    // a connection to what is saved now.
                    match find() {
                        Ok(now) if (now.1, &now.2) == (used.1, &used.2) => return Ok(peer),
                        gone => {
                            peer.transport.shutdown().await;
                            gone?;
                        }
                    }
                }
            }
        })
    }

    pub fn check(&self, index: usize) -> impl Future<Output = Result<Status, Failure>> + use<> {
        let servers = self.profile.servers();
        let job = self
            .runtime
            .spawn(async move { servers.discover(index).await });
        let cancel = Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await.map_err(|_| Failure::Transport)?
        }
    }

    /// Save the certificate a person confirmed by its fingerprint, after
    /// checking that the server still presents it and that no other saved
    /// server holds its identity. A rebuilt server is saved as it is now.
    pub fn trust(
        &self,
        address: &str,
        fingerprint: [u8; 32],
    ) -> impl Future<Output = Result<Status, Failure>> + use<> {
        let profile = self.profile.clone();
        let (connections, edits) = (self.connections.clone(), self.edits.clone());
        let address = address.to_owned();
        let job = self.runtime.spawn(async move {
            // Its own session may still be closing.
            let _guard = (connections.alone(&address, CLOSING).await).ok_or(Failure::Busy)?;
            let asked = profile.servers();
            let index = asked.at(&address).ok_or(Failure::InvalidBookmark)?;
            let seen = asked.verify_trusting(index, Some(fingerprint)).await?;
            // The server had as long as it liked to answer: only now is the
            // list held, and looked at again.
            let _edit = edits.lock_owned().await;
            let servers = profile.servers();
            let index = servers.at(&address).ok_or(Failure::InvalidBookmark)?;
            servers
                .verify_identity(
                    &servers.bookmarks()[index],
                    &seen.fingerprint,
                    &seen.id,
                    Some(&fingerprint),
                )
                .map_err(Failure::Identity)?;
            let next = servers
                .trusted(index, seen.fingerprint, &seen.id, &seen.name)
                .map_err(|_| Failure::InvalidBookmark)?;
            profile
                .replace_servers(next)
                .map_err(|_| Failure::Storage)?;
            // Now it has an identity the account can hold: upload it. Failing
            // or being signed out changes nothing here; the next round retries.
            let _ = (profile)
                .sync_servers(&crate::account::Site, || connections.addresses())
                .await;
            let servers = profile.servers();
            if servers
                .at(&address)
                .and_then(|index| servers.bookmarks().get(index))
                .and_then(|b| b.server_id.as_deref())
                != Some(seen.id.as_str())
            {
                return Err(Failure::InvalidBookmark);
            }
            Ok(seen.status)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// Save a server a person typed in, then report its position. Connecting
    /// to it asks them to confirm its certificate before anything is trusted.
    /// It goes last, so an open session (which finds its server by address)
    /// is not disturbed.
    pub fn add(
        &self,
        address: &str,
        name: &str,
    ) -> impl Future<Output = Result<usize, crate::AddError>> + use<> {
        use crate::AddError;
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let (address, name) = (address.to_owned(), name.to_owned());
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            profile.add_server(&address, &name)
        });
        async move { job.await.map_err(|_| AddError::Busy)? }
    }

    /// Remove the saved server at `address`, as `address()` gives it. Its own
    /// session must end first (`Busy` otherwise); those to other servers are
    /// not disturbed. This computer's keys are kept; its password isn't.
    pub fn remove(&self, address: &str) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let (connections, edits) = (self.connections.clone(), self.edits.clone());
        let address = address.to_owned();
        let job = self.runtime.spawn(async move {
            let _guard = (connections.alone(&address, CLOSING).await).ok_or(Failure::Busy)?;
            let _edit = edits.lock_owned().await;
            let servers = profile.servers();
            let index = servers.at(&address).ok_or(Failure::InvalidBookmark)?;
            let next = servers
                .without(index)
                .map_err(|_| Failure::InvalidBookmark)?;
            profile
                .replace_servers(next)
                .map_err(|_| Failure::Storage)?;
            if let Some(id) = &servers.bookmarks()[index].server_id {
                let _ = profile.forget_invites(id);
                profile.forget_server_log(id);
            }
            Ok(())
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// Sync saved servers, whatever is connected. A bookmark another device
    /// removed stays here while it has a session: `removed_elsewhere`.
    pub fn sync(
        &self,
    ) -> impl Future<Output = Result<bool, crate::bookmarks_sync::SyncError>> + use<> {
        use crate::bookmarks_sync::SyncError;
        let profile = self.profile.clone();
        let (connections, edits) = (self.connections.clone(), self.edits.clone());
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            profile
                .sync_servers(&crate::account::Site, || connections.addresses())
                .await
        });
        async move { job.await.map_err(|_| SyncError::Network)? }
    }

    /// The bookmarks (by address) that another device removed and the last
    /// sync kept, because they were connected. One goes with the first sync
    /// after its feed is dropped.
    pub fn removed_elsewhere(&self) -> Vec<String> {
        (self
            .profile
            .kept_open
            .lock()
            .unwrap_or_else(|p| p.into_inner()))
        .clone()
    }

    /// Whether the bookmark at `address` stays connected, as every one does
    /// until the person turns "Stay connected" off for it.
    pub fn stay_connected(&self, address: &str) -> bool {
        self.profile.bookmark_layout().stays(address)
    }

    /// Turns "Stay connected" on or off for a bookmark, on this computer
    /// only. Opening or dropping its feed is the caller's. One that keeps a
    /// `Layout` of its own sets it there too (`Layout::set_stays`), or its
    /// next `save_layout` puts the old choice back.
    pub fn set_stay_connected(
        &self,
        address: String,
        on: bool,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let (profile, edits) = (self.profile.clone(), self.edits.clone());
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            if profile.servers().at(&address).is_none() {
                return Err(Failure::InvalidBookmark);
            }
            let mut layout = profile.bookmark_layout();
            layout.set_stays(&address, on);
            profile
                .save_bookmark_layout(&layout)
                .map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// The bookmarks (by address) to keep connected, in the order shown:
    /// what a launch opens in the background.
    pub fn staying(&self) -> Vec<String> {
        let layout = self.profile.bookmark_layout();
        let all: Vec<String> = (self.profile.servers().bookmarks().iter())
            .map(|b| format!("{}:{}", b.host, b.port))
            .collect();
        (layout.tree(&all).order().into_iter())
            .map(|i| all[i].clone())
            .filter(|a| layout.stays(a))
            .collect()
    }

    /// How bookmarks are arranged on this computer.
    pub fn layout(&self) -> crate::bookmark_layout::Layout {
        self.profile.bookmark_layout()
    }

    /// Saves how bookmarks are arranged, keeping only those saved now.
    pub fn save_layout(
        &self,
        layout: crate::bookmark_layout::Layout,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            profile
                .save_bookmark_layout(&layout)
                .map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// The icon each bookmark's server had last, from this computer: no
    /// server is asked.
    pub fn server_icons(&self) -> impl Future<Output = Vec<crate::server_icon::Kept>> + use<> {
        let profile = self.profile.clone();
        let job = (self.runtime).spawn_blocking(move || profile.kept_server_icons());
        async move { job.await.unwrap_or_default() }
    }

    /// Deletes the icon kept for the bookmark at `address`: its server has
    /// none any more.
    pub fn forget_server_icon(&self, address: &str) {
        let (profile, address) = (self.profile.clone(), address.to_owned());
        (self.runtime).spawn_blocking(move || profile.forget_server_icon(&address));
    }

    /// The channel to join on connecting to the bookmark at `address`.
    pub fn default_channel(&self, address: &str) -> Option<String> {
        self.profile
            .bookmark_layout()
            .channels
            .get(address)
            .map(|c| c.id.clone())
    }

    /// Remembers the channels the server at `address` has, for its
    /// default-channel picker. Writes only when they changed.
    pub fn saw_channels(
        &self,
        address: String,
        channels: Vec<crate::bookmark_layout::Channel>,
    ) -> impl Future<Output = ()> + use<> {
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            let mut layout = profile.bookmark_layout();
            if layout.seen.get(&address) != Some(&channels) {
                layout.saw(&address, channels);
                let _ = profile.save_bookmark_layout(&layout);
            }
        });
        async move {
            let _ = job.await;
        }
    }

    /// Changes the name and address of the bookmark at `address`. Its trust
    /// stays, and so does everything arranged for it here. Returns its new
    /// address.
    pub fn edit(
        &self,
        address: &str,
        name: &str,
        new_address: &str,
    ) -> impl Future<Output = Result<String, crate::AddError>> + use<> {
        use crate::{AddError, ImportError};
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let (address, name, new_address) =
            (address.to_owned(), name.to_owned(), new_address.to_owned());
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            let (host, port) = crate::parse_address(&new_address).ok_or(AddError::Invalid)?;
            let servers = profile.servers();
            let index = servers.at(&address).ok_or(AddError::Invalid)?;
            let next = servers
                .edited(index, &name, &host, port)
                .map_err(|e| match e {
                    ImportError::Ambiguous => AddError::Duplicate,
                    _ => AddError::Invalid,
                })?;
            let b = &next.bookmarks()[index];
            let moved = format!("{}:{}", b.host, b.port);
            profile
                .replace_servers(next)
                .map_err(|_| AddError::Storage)?;
            if moved != address {
                let mut layout = profile.bookmark_layout();
                layout.readdress(&address, &moved);
                profile
                    .save_bookmark_layout(&layout)
                    .map_err(|_| AddError::Storage)?;
            }
            Ok(moved)
        });
        async move { job.await.map_err(|_| AddError::Busy)? }
    }

    /// Forgets the certificate and identity of the bookmark at `address`,
    /// and its saved password: its next connection asks about it as a new
    /// server.
    pub fn forget(&self, address: &str) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let address = address.to_owned();
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            let servers = profile.servers();
            let next = servers
                .at(&address)
                .ok_or(Failure::InvalidBookmark)
                .and_then(|i| servers.forgotten(i).map_err(|_| Failure::InvalidBookmark))?;
            // Its password was for the server that was there. The next one to
            // answer may be another.
            (profile.forget_password(&address, None)).map_err(|_| Failure::Storage)?;
            profile.forget_server_icon(&address);
            profile.replace_servers(next).map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// Saves the password of the bookmark at `address`, on this computer and
    /// for the signed-in account only: "Save password". `server` is the
    /// identity of the server that took it, where one did. Connections made
    /// from then on use it whenever they were given none.
    pub fn save_password(
        &self,
        address: String,
        server: Option<String>,
        password: zeroize::Zeroizing<String>,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let (profile, edits) = (self.profile.clone(), self.edits.clone());
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            let user = profile.remembered().await.ok().flatten();
            let user = user.ok_or(Failure::Storage)?.id;
            let servers = profile.servers();
            let index = servers.at(&address).ok_or(Failure::InvalidBookmark)?;
            let server = (servers.bookmarks()[index].server_id.clone()).or(server);
            profile
                .keep_password(&address, user, server.as_deref(), &password)
                .map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// Deletes the password the signed-in account saved for a bookmark.
    pub fn forget_password(
        &self,
        address: String,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let job = self.runtime.spawn(async move {
            let user = profile.remembered().await.ok().flatten();
            let user = user.ok_or(Failure::Storage)?.id;
            (profile.forget_password(&address, Some(user))).map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// The bookmarks the signed-in account saved a password for. Not what
    /// they are: nothing shows a saved password.
    pub fn saved_passwords(
        &self,
    ) -> impl Future<Output = Vec<crate::server_password::SavedPassword>> + use<> {
        let profile = self.profile.clone();
        let job = self.runtime.spawn(async move {
            match profile.remembered().await {
                Ok(Some(user)) => profile.saved_passwords(user.id),
                _ => Vec::new(),
            }
        });
        async move { job.await.unwrap_or_default() }
    }

    /// Bookmarks changed here and on another device, and how many from
    /// another device did not fit.
    pub fn sync_pending(&self) -> crate::bookmarks_sync::Pending {
        self.profile.sync_pending()
    }

    /// Settles a sync conflict on the next round.
    pub fn choose(
        &self,
        server_id: &str,
        keep_here: bool,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let server_id = server_id.to_owned();
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            profile
                .choose(&server_id, keep_here)
                .map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// Every bookmark with what the manager shows about it, in the list's order.
    pub fn bookmarks(&self) -> Vec<BookmarkInfo> {
        self.profile
            .servers()
            .bookmarks()
            .iter()
            .map(|b| BookmarkInfo {
                name: b.name.clone(),
                address: format!("{}:{}", b.host, b.port),
                startup: b.startup,
                pin: b.pin.map(|pin| {
                    pin.iter()
                        .map(|x| format!("{x:02X}"))
                        .collect::<Vec<_>>()
                        .join(":")
                }),
                server_id: b.server_id.clone(),
            })
            .collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.profile.server_names()
    }

    pub fn saved_servers(&self) -> Vec<(String, String, bool)> {
        self.profile
            .servers()
            .bookmarks()
            .iter()
            .map(|server| {
                (
                    server.name.clone(),
                    format!("{}:{}", server.host, server.port),
                    server.startup,
                )
            })
            .collect()
    }

    pub fn set_startup(
        &self,
        address: Option<String>,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let edits = self.edits.clone();
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            let servers = profile.servers();
            let index = address
                .as_deref()
                .map(|address| servers.at(address).ok_or(Failure::InvalidBookmark))
                .transpose()?;
            let next = servers
                .with_startup(index)
                .map_err(|_| Failure::InvalidBookmark)?;
            profile.replace_servers(next).map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
    }

    /// Direct messages and friends for the signed-in account, on this runtime.
    pub fn inbox(&self) -> crate::inbox::Inbox {
        crate::inbox::Inbox::new(self.runtime.handle().clone(), self.profile.clone())
    }

    /// The run's profile picture cache, shared by messages and voice members.
    pub fn avatars(&self) -> crate::avatars::Avatars {
        self.avatars.clone()
    }

    /// A profile card's details, from what this run already read where it
    /// can (see [`crate::profile_preview`]).
    pub fn profile_preview(
        &self,
        id: u64,
        name: String,
    ) -> impl Future<Output = Option<crate::profile_preview::Preview>> + use<> {
        let cache = self.previews.clone();
        let handle = self.runtime.handle().clone();
        let inbox = self.inbox();
        let job = self
            .runtime
            .spawn(async move { cache.get(&handle, inbox, id, name).await });
        async move { job.await.ok().flatten().map(|card| (*card).clone()) }
    }

    /// A Watch together link's title from its provider, if it can be read.
    pub fn watch_title(
        &self,
        media: crate::watch::Media,
    ) -> impl Future<Output = Option<String>> + use<> {
        let job = self
            .runtime
            .spawn(async move { crate::watch::title(&media).await });
        async move { job.await.ok().flatten() }
    }

    /// A link preview's card for `url` (see [`crate::link_preview`]), if
    /// the link can be read.
    pub fn link_preview(
        &self,
        url: String,
    ) -> impl Future<Output = Option<crate::link_preview::Card>> + use<> {
        let job = self
            .runtime
            .spawn(async move { crate::link_preview::fetch(&url).await });
        async move { job.await.ok().flatten() }
    }

    /// Start reading a card the pointer rests on, so it opens at once.
    pub fn preload_profile(&self, id: u64, name: String) {
        let cache = self.previews.clone();
        let handle = self.runtime.handle().clone();
        let inbox = self.inbox();
        self.runtime.spawn(async move {
            cache.get(&handle, inbox, id, name).await;
        });
    }
}

pub(crate) async fn exchange(
    bookmark: &crate::Bookmark,
    pin: Option<[u8; 32]>,
    payload: Option<Bytes>,
) -> Result<(StatusCode, Bytes, Seen, std::net::SocketAddr), Failure> {
    let (builder, data) = match payload {
        Some(data) => (
            Request::post("/api/session").header("Content-Type", "application/json"),
            data,
        ),
        None => (Request::get("/api/info"), Bytes::new()),
    };
    http(
        &bookmark.host,
        bookmark.port.get(),
        pin,
        builder.header("Accept", "application/json"),
        data,
        MAX_RESPONSE,
    )
    .await
}

pub(crate) async fn http(
    host: &str,
    port: u16,
    pin: Option<[u8; 32]>,
    builder: hyper::http::request::Builder,
    data: Bytes,
    limit: usize,
) -> Result<(StatusCode, Bytes, Seen, std::net::SocketAddr), Failure> {
    http_body(host, port, pin, builder, Full::new(data), limit).await
}

/// A request body sent in pieces, saying after each how much has gone:
/// `(sent, total)` bytes.
pub(crate) struct Counted {
    data: Bytes,
    sent: usize,
    progress: tokio::sync::watch::Sender<(u64, u64)>,
}

impl Counted {
    const PIECE: usize = 16 * 1024;

    pub(crate) fn new(data: Bytes, progress: tokio::sync::watch::Sender<(u64, u64)>) -> Self {
        progress.send_replace((0, data.len() as u64));
        Self {
            data,
            sent: 0,
            progress,
        }
    }
}

impl hyper::body::Body for Counted {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        let total = self.data.len();
        // A piece is asked for once the one before it has been written.
        self.progress.send_replace((self.sent as u64, total as u64));
        if self.sent >= total {
            return std::task::Poll::Ready(None);
        }
        let end = (self.sent + Self::PIECE).min(total);
        let piece = self.data.slice(self.sent..end);
        self.sent = end;
        std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(piece))))
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact((self.data.len() - self.sent) as u64)
    }
}

pub(crate) async fn http_body<B>(
    host: &str,
    port: u16,
    pin: Option<[u8; 32]>,
    builder: hyper::http::request::Builder,
    body: B,
    limit: usize,
) -> Result<(StatusCode, Bytes, Seen, std::net::SocketAddr), Failure>
where
    B: hyper::body::Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let target = Target::new(host, port, pin).map_err(|_| Failure::InvalidBookmark)?;
    let connected = target.connect().await;
    let seen = target
        .checker
        .seen
        .lock()
        .map_err(|_| Failure::Transport)?
        .ok_or(Failure::Transport)?;
    if let Some(pin) = pin {
        if pin != seen.fingerprint {
            return Err(Failure::Changed(seen.fingerprint));
        }
    } else if !seen.trusted {
        return Err(Failure::Untrusted(seen.fingerprint));
    }
    let tls = connected.map_err(|_| Failure::Transport)?;
    let authority = if let Ok(address) = host.parse::<Ipv6Addr>() {
        format!("[{address}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let addr = tls
        .get_ref()
        .0
        .peer_addr()
        .map_err(|_| Failure::Transport)?;
    let request = builder
        .header("Host", authority)
        .header("Connection", "close")
        .body(body)
        .map_err(|_| Failure::InvalidBookmark)?;
    let (mut send, connection) = http1::Builder::new()
        .max_headers(64)
        .max_buf_size(16384)
        .handshake(TokioIo::new(tls))
        .await
        .map_err(|_| Failure::Transport)?;
    let _cancel = Cancel(tokio::spawn(connection).abort_handle());
    let response = send
        .send_request(request)
        .await
        .map_err(|_| Failure::Transport)?;
    let status = response.status();
    let body = Limited::new(response.into_body(), limit)
        .collect()
        .await
        .map_err(|_| Failure::InvalidResponse)?
        .to_bytes();
    Ok((status, body, seen, addr))
}

/// Only the fixed website client accepts these account operations.
pub enum AccountRequest {
    Login(String, zeroize::Zeroizing<String>, bool),
    Verify(crate::account::Challenge, zeroize::Zeroizing<String>, bool),
    Logout,
}

impl Discovery {
    pub fn address(&self, index: usize) -> Option<String> {
        let servers = self.profile.servers();
        let b = servers.bookmarks().get(index)?;
        Some(format!("{}:{}", b.host, b.port))
    }

    /// The signed-in account's user id, from the protected profile and
    /// without contacting the website: who this computer's devices on voice
    /// servers belong to. None when nobody is signed in.
    pub fn signed_in(
        &self,
    ) -> impl Future<Output = Result<Option<u64>, crate::account::Error>> + use<> {
        let profile = self.profile.clone();
        let job = self
            .runtime
            .spawn(async move { Ok(profile.remembered().await?.map(|user| user.id)) });
        async move { job.await.map_err(|_| crate::account::Error::Cancelled)? }
    }

    /// Signs in or out. The account isn't replaced or cleared underneath a
    /// voice session, so all of them are ended first; their feeds end
    /// without a last update.
    /// The computers and phones signed in to the account, after doing what
    /// `request` asks. A change that starts is finished even if the answer
    /// is no longer wanted.
    pub fn account_devices(
        &self,
        request: crate::account_devices::DeviceRequest,
    ) -> impl Future<
        Output = Result<Vec<crate::account_devices::AccountDevice>, crate::account::Error>,
    > + use<> {
        let profile = self.profile.clone();
        let job = self.runtime.spawn(async move {
            profile
                .account_devices(&crate::account::Site, request)
                .await
        });
        async move { job.await.map_err(|_| crate::account::Error::Cancelled)? }
    }

    pub fn account(
        &self,
        request: AccountRequest,
    ) -> impl Future<Output = Result<Option<crate::account::Login>, crate::account::Error>> + use<>
    {
        use crate::account::{Error, Login};
        let profile = self.profile.clone();
        let connections = self.connections.clone();
        let job = self.runtime.spawn(async move {
            // Nothing ends for a sign-in that can't be.
            if matches!(&request, AccountRequest::Login(..))
                && profile.remembered().await?.is_some()
            {
                return Err(Error::AlreadySignedIn);
            }
            let _guard = connections
                .end_all(Duration::from_secs(5))
                .await
                .ok_or(Error::Cancelled)?;
            let result = match request {
                AccountRequest::Login(username, password, remember) => {
                    if profile.remembered().await?.is_some() {
                        return Err(Error::AlreadySignedIn);
                    }
                    Some(profile.login(username, password, remember).await?)
                }
                AccountRequest::Verify(challenge, code, remember) => Some(Login::SignedIn(
                    profile.verify_code(challenge, code, remember).await?,
                )),
                AccountRequest::Logout => {
                    profile.logout().await?;
                    None
                }
            };
            Ok(result)
        });
        async move { job.await.map_err(|_| Error::Cancelled)? }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invite::{Certificate, JoinError, Link, tests::*};

    #[tokio::test]
    async fn a_link_outlives_a_public_certificate_and_no_other() {
        let (public, shown) = server(LOCALHOST).await;
        let (private, own) = server(PRIVATE).await;
        for (host, port, fingerprint, result) in [
            // The link's certificate, vouched for or not.
            ("localhost", public, shown, Ok(Certificate::Public)),
            ("127.0.0.1", public, shown, Ok(Certificate::Private)),
            ("localhost", private, own, Ok(Certificate::Private)),
            // Another one: public for the link's host, public for another
            // host only, and not public.
            ("localhost", public, FP, Ok(Certificate::Renewed)),
            ("127.0.0.1", public, FP, Err(JoinError::Changed)),
            ("localhost", private, FP, Err(JoinError::Changed)),
        ] {
            let link = Link::new(host, port, fingerprint, TOKEN).unwrap();
            let found = ask(&link).await.map(|(info, certificate)| {
                assert_eq!(info.server_id, "srv");
                certificate
            });
            assert_eq!(found, result, "{host}:{port}");
        }
    }

    /// The servers here answer `/api/info` and panic at anything else, so
    /// none of these gets as far as a voice pass or a sign-in.
    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn background_connections_stop_quietly_at_what_the_person_must_give() {
        use crate::{
            account::Error as Account,
            session::{Needs, Update},
        };
        use invid_engine::handoff;
        use serde_json::json;
        let hex = |pin: [u8; 32]| pin.map(|b| format!("{b:02X}")).join(":");
        let dir = tempfile::tempdir().unwrap();
        // The bookmarks come after the servers, whose ports they need.
        let setup = tokio::runtime::Runtime::new().unwrap();
        let servers: Vec<_> = (0..4).map(|_| setup.block_on(server(PRIVATE))).collect();
        let own = servers[0].1;
        let mark = |port: u16, pin: Option<[u8; 32]>, id: Option<&str>| {
            let mut mark = json!({"host":"127.0.0.1","port":port,"name":format!("{port}")});
            if let Some(pin) = pin {
                mark["pin"] = json!(hex(pin));
            }
            if let Some(id) = id {
                mark["serverId"] = json!(id);
            }
            mark
        };
        let saved = json!([
            mark(servers[0].0, None, None),
            mark(servers[1].0, Some(FP), None),
            mark(servers[2].0, Some(own), Some("another")),
            mark(servers[3].0, Some(own), None),
            // Nobody there.
            mark(1, Some(own), None),
        ]);
        let mut raw = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{
            "invid.session":json!({"user":{"id":7,"username":"Sam"},"refreshToken":"x"}).to_string(),
            "invid.voice.servers":saved.to_string()},"records":[],"packs":[]}))
        .unwrap();
        std::fs::write(
            dir.path().join(handoff::FILE),
            handoff::seal(&mut raw).unwrap(),
        )
        .unwrap();
        let profile = Arc::new(crate::migration::NativeProfile::open(dir.path()).unwrap());
        let discovery = profile.discovery().unwrap();
        // Nobody chose for any of them: all stay connected.
        let all = discovery.staying();
        assert_eq!(all.len(), 5);
        let mut feeds: Vec<_> = (all.iter())
            .map(|address| discovery.open(address.clone(), Open::Background))
            .collect();
        for (feed, needs) in feeds.iter_mut().zip([
            Needs::Trust(own),
            Needs::Changed(own),
            Needs::Identity,
            Needs::Password,
        ]) {
            let Some(Update::Ended(error)) = discovery.block_on(feed.next()) else {
                panic!("it went on without {needs:?}");
            };
            assert_eq!(error.needs(), Some(needs));
        }
        assert!(matches!(
            discovery.block_on(feeds[4].next()),
            Some(Update::Reconnecting(1))
        ));
        assert_eq!(discovery.connected(), [all[4].clone()]);
        // One that still has a session is busy.
        assert_eq!(
            discovery.block_on(discovery.remove(&all[4])),
            Err(Failure::Busy)
        );
        // A sign-in that can't be ends nothing.
        let again = AccountRequest::Login("Sam".into(), "x".to_owned().into(), true);
        assert!(matches!(
            discovery.block_on(discovery.account(again)),
            Err(Account::AlreadySignedIn)
        ));
        assert_eq!(discovery.connected().len(), 1);
        // Quitting does.
        discovery.shutdown();
        while discovery.block_on(feeds[4].next()).is_some() {}
        assert!(discovery.connected().is_empty());
    }

    #[tokio::test]
    async fn a_counted_body_sends_everything_and_says_how_much() {
        let data = Bytes::from(vec![7u8; Counted::PIECE * 2 + 5]);
        let (sender, mut seen) = tokio::sync::watch::channel((9, 9));
        let body = Counted::new(data.clone(), sender);
        assert_eq!(*seen.borrow_and_update(), (0, data.len() as u64));
        assert_eq!(
            hyper::body::Body::size_hint(&body).exact(),
            Some(data.len() as u64)
        );
        let sent = body.collect().await.unwrap().to_bytes();
        assert_eq!(sent, data);
        assert_eq!(*seen.borrow(), (data.len() as u64, data.len() as u64));
    }
}
