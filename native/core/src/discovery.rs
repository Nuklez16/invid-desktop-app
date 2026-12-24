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

/// A single background runtime for user-initiated checks. Dropping the caller's
/// future cancels both the request and its connection driver.
pub struct Discovery {
    runtime: tokio::runtime::Runtime,
    profile: Arc<crate::migration::NativeProfile>,
    /// Held by a session for as long as it is open.
    slot: Arc<tokio::sync::Mutex<()>>,
    /// Held while the saved list is changed.
    edits: Arc<tokio::sync::Mutex<()>>,
    active: Arc<std::sync::Mutex<std::sync::Weak<String>>>,
    stopping: tokio::sync::watch::Sender<bool>,
    avatars: crate::avatars::Avatars,
    previews: crate::profile_preview::Cache,
}

impl Discovery {
    pub(crate) fn new(profile: Arc<crate::migration::NativeProfile>) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()?;
        let avatars = crate::avatars::Avatars::new(runtime.handle().clone());
        Ok(Self {
            runtime,
            profile,
            slot: Default::default(),
            edits: Default::default(),
            active: Default::default(),
            stopping: tokio::sync::watch::channel(false).0,
            avatars,
            previews: Default::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn block_on<T>(&self, job: impl Future<Output = T>) -> T {
        self.runtime.block_on(job)
    }

    /// The place an open session holds.
    #[cfg(test)]
    pub(crate) fn hold(&self) -> tokio::sync::OwnedMutexGuard<()> {
        self.slot.clone().try_lock_owned().unwrap()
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
        self.stopping.send_replace(true);
        self.runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(3), self.slot.lock()).await;
        });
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
        self.open_feed(
            self.address(index),
            password,
            channel,
            crate::session::Retry::Lost,
        )
    }

    pub fn connect_address(
        &self,
        address: String,
        password: Option<zeroize::Zeroizing<String>>,
        channel: Option<String>,
    ) -> crate::session::Feed {
        self.open_feed(
            Some(address),
            password,
            channel,
            crate::session::Retry::Lost,
        )
    }

    /// As `connect_to`, for going back on launch: a first connection that
    /// can't reach the server (the network is often not up yet at sign-in)
    /// keeps trying on the reconnect schedule. Refusals still end it.
    pub fn connect_on_launch(&self, index: usize, channel: Option<String>) -> crate::session::Feed {
        self.open_feed(
            self.address(index),
            None,
            channel,
            crate::session::Retry::Unreachable,
        )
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
        self.open_feed_with(
            Some(preview.address()),
            None,
            None,
            crate::session::Retry::Lost,
            Some(Opening::Join(preview)),
        )
    }

    /// Connects to the saved server at `address` for a link that leads to
    /// it. See `NativeProfile::connect_opened`.
    pub fn open_saved(&self, address: String, link: crate::invite::Link) -> crate::session::Feed {
        self.open_feed_with(
            Some(address),
            None,
            None,
            crate::session::Retry::Lost,
            Some(Opening::Saved(link)),
        )
    }

    fn open_feed(
        &self,
        address: Option<String>,
        password: Option<zeroize::Zeroizing<String>>,
        channel: Option<String>,
        retry: crate::session::Retry,
    ) -> crate::session::Feed {
        self.open_feed_with(address, password, channel, retry, None)
    }

    fn open_feed_with(
        &self,
        address: Option<String>,
        password: Option<zeroize::Zeroizing<String>>,
        channel: Option<String>,
        retry: crate::session::Retry,
        mut link: Option<Opening>,
    ) -> crate::session::Feed {
        use crate::session::Error;
        let profile = self.profile.clone();
        // A session outlives changes to the list: find its server by address
        // each time it reconnects, never by its old place.
        let address = address.map(Arc::new);
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = address
            .as_ref()
            .map_or_else(Default::default, Arc::downgrade);
        let edits = self.edits.clone();
        crate::session::Feed::start(
            self.runtime.handle(),
            self.slot.clone(),
            Some(self.stopping.subscribe()),
            retry,
            channel,
            move || {
                let (profile, password) = (profile.clone(), password.clone());
                let address = address.clone();
                let edits = edits.clone();
                // Only for the first connection: a failure of that one ends
                // the feed.
                let link = link.take();
                async move {
                    let user = profile
                        .remembered()
                        .await
                        .map_err(Error::Account)?
                        .ok_or(Error::Account(crate::account::Error::Expired))?;
                    // Keep the bookmark stable through the connection attempt.
                    let _edit = edits.lock_owned().await;
                    if let Some(Opening::Join(preview)) = &link {
                        return profile.connect_account_link(preview, user.id).await;
                    }
                    let index = address
                        .as_deref()
                        .and_then(|a| profile.servers().at(a))
                        .ok_or(Error::Invalid)?;
                    if let Some(Opening::Saved(link)) = &link {
                        return profile.connect_account_opened(index, user.id, link).await;
                    }
                    profile
                        .connect_account(index, user.id, password.as_ref().map(|p| p.as_str()))
                        .await
                }
            },
        )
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
        let (slot, edits) = (self.slot.clone(), self.edits.clone());
        let address = address.to_owned();
        let job = self.runtime.spawn(async move {
            let _guard = slot.try_lock_owned().map_err(|_| Failure::Busy)?;
            let _edit = edits.lock_owned().await;
            let servers = profile.servers();
            let index = servers.at(&address).ok_or(Failure::InvalidBookmark)?;
            let seen = servers.verify_trusting(index, Some(fingerprint)).await?;
            let next = servers
                .trusted(index, seen.fingerprint, &seen.id, &seen.name)
                .map_err(|_| Failure::InvalidBookmark)?;
            profile
                .replace_servers(next)
                .map_err(|_| Failure::Storage)?;
            // Now it has an identity the account can hold: upload it. Failing
            // or being signed out changes nothing here; the next round retries.
            let _ = profile.sync_servers(&crate::account::Site, || None).await;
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
    /// session must end first; `elsewhere` says the open one is another
    /// server's, which is not disturbed. This computer's keys are kept.
    pub fn remove(
        &self,
        address: &str,
        elsewhere: bool,
    ) -> impl Future<Output = Result<(), Failure>> + use<> {
        let profile = self.profile.clone();
        let (slot, edits) = (self.slot.clone(), self.edits.clone());
        let address = address.to_owned();
        let job = self.runtime.spawn(async move {
            let _guard = match slot.try_lock_owned() {
                Ok(guard) => Some(guard),
                Err(_) if elsewhere => None,
                Err(_) => return Err(Failure::Busy),
            };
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

    /// Sync saved servers independently of the voice connection.
    pub fn sync(
        &self,
    ) -> impl Future<Output = Result<bool, crate::bookmarks_sync::SyncError>> + use<> {
        use crate::bookmarks_sync::SyncError;
        let profile = self.profile.clone();
        let (active, edits) = (self.active.clone(), self.edits.clone());
        let job = self.runtime.spawn(async move {
            let _edit = edits.lock_owned().await;
            profile
                .sync_servers(&crate::account::Site, || {
                    active.lock().unwrap_or_else(|e| e.into_inner()).upgrade()
                })
                .await
        });
        async move { job.await.map_err(|_| SyncError::Network)? }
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

    /// Forgets the certificate and identity of the bookmark at `address`:
    /// its next connection asks about it as a new server.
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
            profile.replace_servers(next).map_err(|_| Failure::Storage)
        });
        async move { job.await.map_err(|_| Failure::Transport)? }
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

    pub fn account(
        &self,
        request: AccountRequest,
    ) -> impl Future<Output = Result<Option<crate::account::Login>, crate::account::Error>> + use<>
    {
        use crate::account::{Error, Login};
        let profile = self.profile.clone();
        let slot = self.slot.clone();
        let job = self.runtime.spawn(async move {
            let _guard = if matches!(&request, AccountRequest::Logout) {
                // The voice task releases this asynchronously after Disconnect.
                tokio::time::timeout(Duration::from_secs(5), slot.lock_owned())
                    .await
                    .map_err(|_| Error::Cancelled)?
            } else {
                slot.try_lock_owned().map_err(|_| Error::Cancelled)?
            };
            // Do not replace or clear an account underneath a voice session.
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
