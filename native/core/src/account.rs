//! Existing website authentication contract. Voice bookmarks cannot provide
//! an API origin. Access tokens are never written to disk.
use crate::{
    migration::{NativeProfile, exists, read},
    session::Connected,
    vault::Vault,
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Request, body::Bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Write, sync::Arc, time::Duration};
use tokio::time::timeout;
use zeroize::{Zeroize, Zeroizing};

pub(crate) const HOST: &str = "invid.au";
const ACCOUNT: &str = "native-session-v1.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:account-session:v1";
/// The longest sign-out waits for the website to show the person offline.
const OFFLINE_WAIT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Inaccessible,
    Network,
    Invalid,
    Refused,
    Expired,
    Storage,
    Cancelled,
    AlreadySignedIn,
    /// The website holds a newer copy of what was being changed.
    Conflict,
    /// The website's limit for everything from this address (429): nothing
    /// is sent for this many seconds.
    TooMany(u64),
    /// The website's limit for one kind of request (429): only that kind
    /// waits this many seconds, and everything else carries on.
    Limited(Limit, u64),
}

/// What a 429 holds back. The website counts everything under `/mobile`
/// from one address together, and some kinds of request on their own
/// budgets as well; only a refusal of the first stops everything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// Every request to the website's API: its limit for one address.
    Everything,
    /// Photo, video and voice note uploads.
    Uploads,
    /// Sending, editing and deleting messages, and reactions.
    Messages,
    /// Other changes: friends, blocks, archiving, pinning, muting, groups.
    Changes,
    /// Signing in and renewing the sign-in.
    SignIn,
    /// Voice passes and saved voice servers.
    Voice,
    /// Game server status.
    Servers,
    /// Profile cards.
    Cards,
    /// Public pictures and profile pages, outside the API.
    Public,
}

const LIMITS: usize = 9;

impl Limit {
    /// The budget a request is counted on when it is refused. A read with
    /// no budget of its own can only have met the limit for the address.
    fn of(method: &hyper::Method, path: &str) -> Self {
        let Some(path) = path.strip_prefix("/mobile/") else {
            return Self::Public;
        };
        let read = matches!(*method, hyper::Method::GET | hyper::Method::HEAD);
        if path.starts_with("auth/") {
            Self::SignIn
        } else if path.starts_with("voice/") {
            Self::Voice
        } else if path == "servers" || path.starts_with("servers/") {
            Self::Servers
        } else if read && path.starts_with("user/") && path.ends_with("/card") {
            Self::Cards
        } else if read {
            Self::Everything
        } else if path.starts_with("messages/media") {
            Self::Uploads
        } else if path == "messages/send"
            || path == "messages/compose"
            || (path.starts_with("messages/conversations/") && path.contains("/messages/"))
        {
            Self::Messages
        } else {
            Self::Changes
        }
    }
}

/// Until when each kind of request waits after a 429: a refusal holds back
/// its own kind, instead of each request of that kind being refused in turn.
#[derive(Default)]
struct Pauses([Option<std::time::Instant>; LIMITS]);

impl Pauses {
    fn left(&self, limit: Limit, now: std::time::Instant) -> Option<u64> {
        let left = self.0[limit as usize]?.checked_duration_since(now)?;
        (!left.is_zero()).then(|| left.as_secs().max(1))
    }

    /// The refusal a request of this kind gets without being sent, if it
    /// has to wait. Everything under the API waits for the address's limit.
    fn refusal(&self, limit: Limit, now: std::time::Instant) -> Option<Error> {
        if limit != Limit::Public
            && let Some(left) = self.left(Limit::Everything, now)
        {
            return Some(Error::TooMany(left));
        }
        self.left(limit, now).map(|left| refused(limit, left))
    }

    fn pause(&mut self, limit: Limit, seconds: u64, now: std::time::Instant) {
        self.0[limit as usize] = Some(now + Duration::from_secs(seconds));
    }
}

fn refused(limit: Limit, seconds: u64) -> Error {
    match limit {
        Limit::Everything => Error::TooMany(seconds),
        limit => Error::Limited(limit, seconds),
    }
}

static PAUSES: std::sync::Mutex<Pauses> = std::sync::Mutex::new(Pauses([None; LIMITS]));

/// How long a 429 says to wait, in seconds: `Retry-After` when it is a
/// number, else a minute. The website's longest window is an hour.
fn retry_after(headers: &hyper::HeaderMap) -> u64 {
    headers
        .get(hyper::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(60)
        .clamp(1, 3600)
}

#[cfg(test)]
mod limit_tests {
    use super::*;
    use hyper::Method;
    use std::time::Instant;

    #[test]
    fn a_refusal_is_counted_on_the_budget_the_website_keeps_for_it() {
        let of = |m: Method, p: &str| Limit::of(&m, p);
        for (method, path, limit) in [
            (
                Method::GET,
                "/mobile/messages/conversations",
                Limit::Everything,
            ),
            (
                Method::GET,
                "/mobile/messages/conversations/7?pageSize=50",
                Limit::Everything,
            ),
            (
                Method::GET,
                "/mobile/messages/media/2026/12/21/a.png",
                Limit::Everything,
            ),
            (
                Method::GET,
                "/mobile/messages/unread-count",
                Limit::Everything,
            ),
            (
                Method::POST,
                "/mobile/messages/media/upload",
                Limit::Uploads,
            ),
            (
                Method::POST,
                "/mobile/messages/media/audio/upload-url",
                Limit::Uploads,
            ),
            (Method::POST, "/mobile/messages/send", Limit::Messages),
            (Method::POST, "/mobile/messages/compose", Limit::Messages),
            (
                Method::PATCH,
                "/mobile/messages/conversations/7/messages/9",
                Limit::Messages,
            ),
            (
                Method::POST,
                "/mobile/messages/conversations/7/messages/9/reactions",
                Limit::Messages,
            ),
            (
                Method::POST,
                "/mobile/messages/conversations/7/mark-read",
                Limit::Changes,
            ),
            (
                Method::POST,
                "/mobile/messages/conversations/7/pin",
                Limit::Changes,
            ),
            (Method::POST, "/mobile/friends/accept", Limit::Changes),
            (Method::POST, "/mobile/auth/refresh", Limit::SignIn),
            (Method::POST, "/mobile/voice/pass", Limit::Voice),
            (Method::GET, "/mobile/voice/bookmarks", Limit::Voice),
            (Method::GET, "/mobile/servers/4", Limit::Servers),
            (Method::GET, "/mobile/user/12/card", Limit::Cards),
            (Method::GET, "/uploads/avatars/a.png", Limit::Public),
            (Method::GET, "/profile/someone", Limit::Public),
        ] {
            assert_eq!(of(method.clone(), path), limit, "{method} {path}");
        }
    }

    #[test]
    fn a_refused_upload_holds_back_uploads_only() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        pauses.pause(Limit::Uploads, 240, now);
        assert_eq!(
            pauses.refusal(Limit::Uploads, now),
            Some(Error::Limited(Limit::Uploads, 240))
        );
        for free in [
            Limit::Everything,
            Limit::Messages,
            Limit::Changes,
            Limit::Public,
        ] {
            assert_eq!(pauses.refusal(free, now), None, "{free:?}");
        }
        let later = now + Duration::from_secs(241);
        assert_eq!(pauses.refusal(Limit::Uploads, later), None);
    }

    #[test]
    fn a_refused_read_holds_back_everything_under_the_api() {
        let now = Instant::now();
        let mut pauses = Pauses::default();
        pauses.pause(Limit::Everything, 60, now);
        for held in [
            Limit::Everything,
            Limit::Uploads,
            Limit::Messages,
            Limit::SignIn,
        ] {
            assert_eq!(
                pauses.refusal(held, now),
                Some(Error::TooMany(60)),
                "{held:?}"
            );
        }
        // Public pictures are counted elsewhere on the website.
        assert_eq!(pauses.refusal(Limit::Public, now), None);
        assert_eq!(
            pauses.refusal(Limit::Messages, now + Duration::from_millis(59_500)),
            Some(Error::TooMany(1))
        );
        assert_eq!(
            pauses.refusal(Limit::Messages, now + Duration::from_secs(60)),
            None
        );
    }

    #[test]
    fn retry_after_is_read_as_seconds_within_an_hour() {
        let with = |v: &'static str| {
            let mut h = hyper::HeaderMap::new();
            h.insert(hyper::header::RETRY_AFTER, v.parse().unwrap());
            retry_after(&h)
        };
        assert_eq!(with("288"), 288);
        assert_eq!(with("1800"), 1800);
        assert_eq!(with("99999"), 3600);
        assert_eq!(with("soon"), 60);
        assert_eq!(retry_after(&hyper::HeaderMap::new()), 60);
    }
}

/// Website requests over the last minute, by kind, for the diagnostics
/// report: only counts, never paths, names or ids.
pub mod requests {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    pub const KINDS: [&str; 7] = [
        "Conversation list",
        "Conversation",
        "Unread counts",
        "Friends",
        "Notifications",
        "Photos and media",
        "Other",
    ];
    const WINDOW: Duration = Duration::from_secs(60);
    static RECENT: Mutex<VecDeque<(Instant, usize)>> = Mutex::new(VecDeque::new());

    fn kind(path: &str) -> usize {
        if path == "/mobile/messages/conversations" {
            0
        } else if path.starts_with("/mobile/messages/conversations/") {
            1
        } else if path.contains("unread") || path.contains("summary") {
            2
        } else if path.contains("friends") {
            3
        } else if path.contains("notifications") {
            4
        } else if path.contains("/media") {
            5
        } else {
            6
        }
    }

    pub(super) fn note(path: &str) {
        let now = Instant::now();
        let mut recent = RECENT.lock().unwrap_or_else(|p| p.into_inner());
        while recent.front().is_some_and(|(at, _)| now - *at > WINDOW) {
            recent.pop_front();
        }
        if recent.len() < 10_000 {
            recent.push_back((now, kind(path)));
        }
    }

    /// Requests of each kind in the last minute, in `KINDS` order.
    pub fn last_minute() -> [usize; 7] {
        let now = Instant::now();
        let mut out = [0; 7];
        for (at, kind) in RECENT.lock().unwrap_or_else(|p| p.into_inner()).iter() {
            if now - *at <= WINDOW {
                out[*kind] += 1;
            }
        }
        out
    }

    #[cfg(test)]
    #[test]
    fn requests_are_counted_by_kind_only() {
        assert_eq!(kind("/mobile/messages/conversations"), 0);
        assert_eq!(kind("/mobile/messages/conversations/abc/messages"), 1);
        assert_eq!(kind("/mobile/messages/media/upload"), 5);
        assert_eq!(kind("/mobile/profile/card"), 6);
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct User {
    pub id: u64,
    pub username: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Remembered {
    user: User,
    refresh_token: String,
}
impl Drop for Remembered {
    fn drop(&mut self) {
        self.refresh_token.zeroize();
    }
}

#[derive(Default)]
pub(crate) struct State {
    active: Option<Active>,
    loaded: bool,
    /// Counts sign-outs, including a refresh the website refused, so
    /// background work for the account can stop at once.
    ended: tokio::sync::watch::Sender<u64>,
}
struct Active {
    stored: Remembered,
    access: Zeroizing<String>,
    remember: bool,
}

#[derive(Deserialize)]
pub struct Challenge {
    ticket: String,
    pub method: String,
}
impl Drop for Challenge {
    fn drop(&mut self) {
        self.ticket.zeroize();
    }
}
pub enum Login {
    SignedIn(User),
    TwoFactor(Challenge),
}

pub(crate) trait Api: Sync {
    fn post(
        &self,
        path: &'static str,
        body: Value,
        access: Option<&str>,
    ) -> impl Future<Output = Result<Value, Error>> + Send;

    /// An authenticated request to a resource under the website's API.
    fn call(
        &self,
        _method: hyper::Method,
        _path: String,
        _body: Option<Value>,
        _access: &str,
    ) -> impl Future<Output = Result<Value, Error>> + Send {
        async { Err(Error::Network) }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Site;
impl Api for Site {
    async fn post(
        &self,
        path: &'static str,
        body: Value,
        access: Option<&str>,
    ) -> Result<Value, Error> {
        Self::exchange(hyper::Method::POST, path, Some(body), access, 65536).await
    }

    async fn call(
        &self,
        method: hyper::Method,
        path: String,
        body: Option<Value>,
        access: &str,
    ) -> Result<Value, Error> {
        // Pages of conversations and messages are larger than account replies.
        Self::exchange(method, &path, body, Some(access), 1 << 20).await
    }
}

impl Site {
    async fn exchange(
        method: hyper::Method,
        path: &str,
        body: Option<Value>,
        access: Option<&str>,
        limit: usize,
    ) -> Result<Value, Error> {
        let data = Zeroizing::new(match body {
            Some(body) => serde_json::to_vec(&body).map_err(|_| Error::Invalid)?,
            None => Vec::new(),
        });
        let bytes = Self::exchange_bytes(
            SiteRequest {
                method,
                path: format!("/mobile{path}"),
                accept: "application/json",
                content_type: "application/json".into(),
                bytes: Bytes::from_owner(data),
                limit,
                deadline: Duration::from_secs(15),
                progress: None,
            },
            access,
        )
        .await?;
        match bytes {
            None => Ok(Value::Null),
            Some(bytes) => json_object(&bytes),
        }
    }

    async fn exchange_bytes(
        request: SiteRequest,
        access: Option<&str>,
    ) -> Result<Option<Bytes>, Error> {
        let SiteRequest {
            method,
            path,
            accept,
            content_type,
            bytes,
            limit,
            deadline,
            progress,
        } = request;
        let uri: hyper::Uri = path.parse().map_err(|_| Error::Invalid)?;
        if uri.scheme().is_some()
            || uri.authority().is_some()
            || !uri.path().starts_with("/mobile/")
        {
            return Err(Error::Invalid);
        }
        Self::send(
            uri,
            method,
            accept,
            content_type,
            SiteBody::new(bytes, progress),
            limit,
            deadline,
            access,
        )
        .await
    }

    /// A public profile picture under `/uploads/avatars/` on the fixed
    /// origin. Sends no credentials and no body; nothing else is reachable.
    pub(crate) async fn avatar_bytes(path: &str, limit: usize) -> Result<Option<Bytes>, Error> {
        let uri: hyper::Uri = path.parse().map_err(|_| Error::Invalid)?;
        if uri.scheme().is_some()
            || uri.authority().is_some()
            || uri.query().is_some()
            || !uri.path().starts_with("/uploads/avatars/")
            || uri.path().contains("..")
        {
            return Err(Error::Invalid);
        }
        Self::send(
            uri,
            hyper::Method::GET,
            "image/png,image/jpeg,image/webp,image/gif",
            "application/octet-stream".into(),
            SiteBody::new(Bytes::new(), None),
            limit,
            Duration::from_secs(15),
            None,
        )
        .await
    }

    pub(crate) async fn public_profile_bytes(
        path: &str,
        image: bool,
        limit: usize,
    ) -> Result<Option<Bytes>, Error> {
        let uri: hyper::Uri = path.parse().map_err(|_| Error::Invalid)?;
        if uri.scheme().is_some() || uri.authority().is_some() || uri.query().is_some() {
            return Err(Error::Invalid);
        }
        if image {
            if !uri.path().starts_with("/uploads/banners/")
                && !uri.path().starts_with("/uploads/team_banners/")
            {
                return Err(Error::Invalid);
            }
        } else if !uri.path().starts_with("/profile/") {
            return Err(Error::Invalid);
        }
        Self::send(
            uri,
            hyper::Method::GET,
            if image {
                "image/png,image/jpeg,image/webp,image/gif"
            } else {
                "text/html"
            },
            "application/octet-stream".into(),
            SiteBody::new(Bytes::new(), None),
            limit,
            Duration::from_secs(6),
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn send(
        uri: hyper::Uri,
        method: hyper::Method,
        accept: &'static str,
        content_type: String,
        body: SiteBody,
        limit: usize,
        deadline: Duration,
        access: Option<&str>,
    ) -> Result<Option<Bytes>, Error> {
        let budget = Limit::of(&method, uri.path());
        let waiting = PAUSES
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .refusal(budget, std::time::Instant::now());
        if let Some(refusal) = waiting {
            return Err(refusal);
        }
        requests::note(uri.path());
        timeout(deadline, async {
            let mut request = Request::builder()
                .method(method)
                .uri(uri)
                .header("Host", HOST)
                .header("Accept", accept)
                .header("Content-Type", content_type);
            if let Some(token) = access {
                let mut value = hyper::header::HeaderValue::from_str(&format!("Bearer {token}"))
                    .map_err(|_| Error::Invalid)?;
                value.set_sensitive(true);
                request = request.header("Authorization", value);
            }
            let mut request = request.body(body).map_err(|_| Error::Invalid)?;
            // An idle connection first; one the website closed meanwhile
            // gives the request back unsent, and it goes on a new one.
            let (mut conn, reply) = loop {
                let (mut conn, pooled) = match pool::take() {
                    Some(conn) => (conn, true),
                    None => (pool::open().await?, false),
                };
                if conn.tx.ready().await.is_err() {
                    if pooled {
                        continue;
                    }
                    return Err(Error::Network);
                }
                match conn.tx.try_send_request(request).await {
                    Ok(reply) => break (conn, reply),
                    Err(mut error) => match error.take_message() {
                        Some(unsent) if pooled => request = unsent,
                        _ => return Err(Error::Network),
                    },
                }
            };
            let status = reply.status();
            let result = if status.as_u16() == 429 {
                let wait = retry_after(reply.headers());
                PAUSES.lock().unwrap_or_else(|p| p.into_inner()).pause(
                    budget,
                    wait,
                    std::time::Instant::now(),
                );
                Err(refused(budget, wait))
            } else if status.as_u16() == 401 {
                Err(Error::Refused)
            } else if matches!(status.as_u16(), 403 | 404) {
                Err(Error::Inaccessible)
            } else if status.as_u16() == 409 {
                Err(Error::Conflict)
            } else if !status.is_success() {
                Err(Error::Network)
            } else {
                Ok(())
            };
            // The body is read whatever the status, so the connection can
            // carry the next request.
            let body = Limited::new(reply.into_body(), limit).collect().await;
            let bytes = match body {
                Ok(body) => {
                    conn.used();
                    pool::put(conn);
                    body.to_bytes()
                }
                // A refusal says why by its status, whatever its body.
                Err(_) => return result.and(Err(Error::Invalid)),
            };
            result?;
            // Nothing to read: callers that need a reply refuse a null.
            if status.as_u16() == 204 {
                return Ok(None);
            }
            Ok(Some(bytes))
        })
        .await
        .map_err(|_| Error::Network)?
    }
}
pub(crate) fn json_object(bytes: &[u8]) -> Result<Value, Error> {
    let value: Value = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
    if !value.is_object() || value["success"] == false {
        return Err(Error::Invalid);
    }
    Ok(value)
}

#[derive(Clone)]
pub(crate) struct SiteRequest {
    pub method: hyper::Method,
    pub path: String,
    pub accept: &'static str,
    pub content_type: String,
    pub bytes: Bytes,
    pub limit: usize,
    pub deadline: Duration,
    /// Told how much of `bytes` has gone, for an upload someone watches.
    pub progress: Option<UploadProgress>,
}

/// How much of an upload to the website has gone: `(sent, total)` bytes.
pub type UploadProgress = Arc<dyn Fn(u64, u64) + Send + Sync>;

/// A request body for the website: whole, or in pieces that say how much
/// has gone when someone follows the upload.
pub(crate) struct SiteBody {
    data: Bytes,
    sent: usize,
    progress: Option<UploadProgress>,
}

impl SiteBody {
    const PIECE: usize = 64 * 1024;

    fn new(data: Bytes, progress: Option<UploadProgress>) -> Self {
        Self {
            data,
            sent: 0,
            progress,
        }
    }
}

impl hyper::body::Body for SiteBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        let total = self.data.len();
        // A piece is asked for once the one before it has been written.
        if let Some(progress) = &self.progress {
            progress(self.sent as u64, total as u64);
        }
        if self.sent >= total {
            return std::task::Poll::Ready(None);
        }
        let end = if self.progress.is_some() {
            (self.sent + Self::PIECE).min(total)
        } else {
            total
        };
        let piece = self.data.slice(self.sent..end);
        self.sent = end;
        std::task::Poll::Ready(Some(Ok(hyper::body::Frame::data(piece))))
    }

    fn is_end_stream(&self) -> bool {
        self.sent >= self.data.len()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        hyper::body::SizeHint::with_exact((self.data.len() - self.sent) as u64)
    }
}

struct Driver(tokio::task::AbortHandle);
impl Drop for Driver {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn valid(saved: &Remembered) -> bool {
    (1..=9_007_199_254_740_991).contains(&saved.user.id)
        && !saved.user.username.trim().is_empty()
        && !saved.refresh_token.is_empty()
        && saved.refresh_token.len() <= 32768
}

fn load(root: &Vault, legacy: Option<&str>) -> Result<Option<Remembered>, Error> {
    let path = root.join(ACCOUNT);
    let data: Option<Remembered> = if exists(&path).map_err(|_| Error::Storage)? {
        let mut sealed = read(&path).map_err(|_| Error::Storage)?;
        let plain = root
            .unseal(&mut sealed, DOMAIN)
            .map_err(|_| Error::Storage)?;
        serde_json::from_slice(&plain).map_err(|_| Error::Storage)?
    } else if let Some(raw) = legacy {
        serde_json::from_str(raw).map_err(|_| Error::Invalid)?
    } else {
        None
    };
    if data.as_ref().is_some_and(|v| !valid(v)) {
        return Err(Error::Invalid);
    }
    Ok(data)
}

fn save(root: &Vault, saved: Option<&Remembered>) -> Result<(), Error> {
    let mut plain = Zeroizing::new(serde_json::to_vec(&saved).map_err(|_| Error::Invalid)?);
    let sealed = root.seal(&mut plain, DOMAIN).map_err(|_| Error::Storage)?;
    let mut temp = tempfile::NamedTempFile::new_in(root).map_err(|_| Error::Storage)?;
    temp.write_all(&sealed).map_err(|_| Error::Storage)?;
    temp.as_file().sync_all().map_err(|_| Error::Storage)?;
    temp.persist(root.join(ACCOUNT))
        .map_err(|_| Error::Storage)?;
    #[cfg(unix)]
    std::fs::File::open(root)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| Error::Storage)?;
    Ok(())
}

fn field(value: &Value, name: &str) -> Result<String, Error> {
    value[name]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 32768)
        .map(str::to_owned)
        .ok_or(Error::Invalid)
}

impl Active {
    fn from_reply(reply: &Value, user: User, remember: bool) -> Result<Self, Error> {
        let stored = Remembered {
            user,
            refresh_token: field(reply, "refreshToken")?,
        };
        if !valid(&stored) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            stored,
            access: Zeroizing::new(field(reply, "accessToken")?),
            remember,
        })
    }
}

impl NativeProfile {
    async fn persist(&self, current: &mut State, next: Option<Active>) -> Result<(), Error> {
        let root = self.root.clone();
        let result = tokio::task::spawn_blocking(move || {
            save(
                &root,
                next.as_ref().filter(|a| a.remember).map(|a| &a.stored),
            )?;
            Ok::<_, Error>(next)
        })
        .await
        .map_err(|_| Error::Storage)?;
        current.active = None;
        current.loaded = true;
        current.active = result?;
        if current.active.is_none() {
            current.ended.send_modify(|n| *n += 1);
        }
        Ok(())
    }

    /// Changes whenever the account signs out or its sign-in expires.
    pub(crate) async fn sign_outs(&self) -> tokio::sync::watch::Receiver<u64> {
        self.account.lock().await.ended.subscribe()
    }

    async fn restore(&self, current: &mut State) -> Result<(), Error> {
        if current.loaded {
            return Ok(());
        }
        let root = self.root.clone();
        let legacy = self
            .imported
            .as_ref()
            .and_then(|p| p.preferences.get("invid.session"))
            .map(|s| Zeroizing::new(s.clone()));
        let stored =
            tokio::task::spawn_blocking(move || load(&root, legacy.as_ref().map(|s| s.as_str())))
                .await
                .map_err(|_| Error::Storage)??;
        current.active = stored.map(|stored| Active {
            stored,
            access: Zeroizing::default(),
            remember: true,
        });
        current.loaded = true;
        Ok(())
    }

    /// Inspect the protected profile without contacting the website.
    pub async fn remembered(&self) -> Result<Option<User>, Error> {
        let mut state = self.account.lock().await;
        self.restore(&mut state).await?;
        Ok(state.active.as_ref().map(|a| a.stored.user.clone()))
    }

    async fn finish(&self, state: &mut State, reply: Value, remember: bool) -> Result<User, Error> {
        let user: User =
            serde_json::from_value(reply["user"].clone()).map_err(|_| Error::Invalid)?;
        let next = Active::from_reply(&reply, user.clone(), remember)?;
        self.persist(state, Some(next)).await?;
        Ok(user)
    }

    pub async fn login(
        self: &Arc<Self>,
        username: String,
        password: Zeroizing<String>,
        remember: bool,
    ) -> Result<Login, Error> {
        self.login_with(Site, username, password, remember).await
    }

    async fn login_with(
        self: &Arc<Self>,
        api: impl Api + Send + 'static,
        username: String,
        password: Zeroizing<String>,
        remember: bool,
    ) -> Result<Login, Error> {
        let profile = self.clone();
        tokio::spawn(async move {
            let mut state = profile.account.lock().await;
            let reply = api
                .post(
                    "/auth/login",
                    json!({"username":username,"password":password.as_str(),"device":profile.described().await}),
                    None,
                )
                .await?;
            if reply["status"] == "TWOFA_REQUIRED" {
                let challenge: Challenge =
                    serde_json::from_value(reply).map_err(|_| Error::Invalid)?;
                if challenge.ticket.is_empty()
                    || !matches!(challenge.method.as_str(), "email" | "google")
                {
                    return Err(Error::Invalid);
                }
                return Ok(Login::TwoFactor(challenge));
            }
            profile
                .finish(&mut state, reply, remember)
                .await
                .map(Login::SignedIn)
        })
        .await
        .map_err(|_| Error::Cancelled)?
    }

    pub async fn verify_code(
        self: &Arc<Self>,
        challenge: Challenge,
        code: Zeroizing<String>,
        remember: bool,
    ) -> Result<User, Error> {
        self.verify_code_with(Site, challenge, code, remember).await
    }

    async fn verify_code_with(
        self: &Arc<Self>,
        api: impl Api + Send + 'static,
        challenge: Challenge,
        code: Zeroizing<String>,
        remember: bool,
    ) -> Result<User, Error> {
        let profile = self.clone();
        tokio::spawn(async move {
            let mut state = profile.account.lock().await;
            let reply = api
                .post(
                    "/auth/verify-2fa",
                    json!({"ticket":challenge.ticket,"code":code.as_str(),"device":profile.described().await}),
                    None,
                )
                .await?;
            profile.finish(&mut state, reply, remember).await
        })
        .await
        .map_err(|_| Error::Cancelled)?
    }

    /// This computer, as the website lists it among the account's devices.
    async fn described(&self) -> Value {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || crate::account_devices::describe(&root))
            .await
            .unwrap_or_default()
    }

    async fn rotate(&self, state: &mut State, api: &impl Api) -> Result<(), Error> {
        let old = state.active.as_ref().ok_or(Error::Expired)?;
        let reply = api
            .post(
                "/auth/refresh",
                json!({"refreshToken":old.stored.refresh_token,"device":self.described().await}),
                None,
            )
            .await;
        match reply {
            Err(Error::Refused) => {
                self.persist(state, None).await?;
                Err(Error::Expired)
            }
            Err(error) => Err(error),
            Ok(value) => {
                let active = Active::from_reply(&value, old.stored.user.clone(), old.remember)?;
                self.persist(state, Some(active)).await
            }
        }
    }

    /// A pass for one voice server. Like any other request it holds the
    /// account's lock only while the sign-in is read or renewed, so a slow
    /// answer holds up neither messages nor another server's pass. The
    /// caller runs it as a task of its own: a rotation that starts has to
    /// reach the protected store even if the connection is given up.
    async fn voice_pass(
        &self,
        api: &impl Api,
        user: u64,
        server: &str,
    ) -> Result<Zeroizing<String>, Error> {
        let value = self
            .authorised(
                api,
                user,
                hyper::Method::POST,
                "/voice/pass".into(),
                Some(json!({"serverId":server})),
            )
            .await?;
        Ok(Zeroizing::new(field(&value, "pass")?))
    }

    /// An authenticated request for the signed-in account, refreshing the
    /// access token once when the website no longer accepts it.
    pub(crate) async fn authorised(
        &self,
        api: &impl Api,
        user: u64,
        method: hyper::Method,
        path: String,
        body: Option<Value>,
    ) -> Result<Value, Error> {
        // The lock is held only to read, or refresh, the token: requests run
        // side by side, so a slow one never holds up the others.
        let mut refused: Option<Zeroizing<String>> = None;
        for attempt in 0..2 {
            let (token, ended) = {
                let mut state = self.account.lock().await;
                self.restore(&mut state).await?;
                let active = state
                    .active
                    .as_ref()
                    .filter(|a| a.stored.user.id == user)
                    .ok_or(Error::Expired)?;
                // Refresh only if no other request already has since this
                // token was refused.
                if active.access.is_empty()
                    || refused
                        .as_ref()
                        .is_some_and(|r| r.as_str() == active.access.as_str())
                {
                    self.rotate(&mut state, api).await?;
                }
                let token = state.active.as_ref().ok_or(Error::Expired)?.access.clone();
                (token, state.ended.subscribe())
            };
            let result = api
                .call(method.clone(), path.clone(), body.clone(), &token)
                .await;
            // Signed out meanwhile: the answer belongs to nobody now.
            if ended.has_changed().unwrap_or(true) {
                return Err(Error::Expired);
            }
            match result {
                Err(Error::Refused) if attempt == 0 => refused = Some(token),
                other => return other,
            }
        }
        Err(Error::Refused)
    }

    /// The access token for the website's live connection (inbox/live.rs),
    /// rotated first when there is none or it is `failed`, the one the
    /// website just treated as signed out. The lock is released before the
    /// token is used, so the connection never holds up other requests; a
    /// rotation that starts finishes even if the connection goes away.
    pub(crate) async fn live_token(
        self: &Arc<Self>,
        user: u64,
        failed: Option<Zeroizing<String>>,
    ) -> Result<Zeroizing<String>, Error> {
        let profile = self.clone();
        tokio::spawn(async move {
            let mut state = profile.account.lock().await;
            profile.restore(&mut state).await?;
            let active = state
                .active
                .as_ref()
                .filter(|a| a.stored.user.id == user)
                .ok_or(Error::Expired)?;
            if active.access.is_empty()
                || failed
                    .as_ref()
                    .is_some_and(|f| f.as_str() == active.access.as_str())
            {
                profile.rotate(&mut state, &Site).await?;
            }
            Ok(state.active.as_ref().ok_or(Error::Expired)?.access.clone())
        })
        .await
        .map_err(|_| Error::Cancelled)?
    }

    /// Transfers use the same fixed origin and refresh policy as the inbox.
    /// Release the account lock during the bounded exchange so files cannot
    /// postpone sign-out, and stop the transfer as soon as sign-out completes.
    pub(crate) async fn transfer(
        self: &Arc<Self>,
        user: u64,
        mut ended: tokio::sync::watch::Receiver<u64>,
        request: SiteRequest,
    ) -> Result<Option<Bytes>, Error> {
        let mut previous = None;
        for attempt in 0..2 {
            let profile = self.clone();
            let generation = *ended.borrow();
            if ended.has_changed().unwrap_or(true) {
                return Err(Error::Expired);
            }
            // Once a refresh starts, persist its rotation even if the photo
            // view closes while the request is in flight.
            let token = tokio::spawn(async move {
                let mut state = profile.account.lock().await;
                profile.restore(&mut state).await?;
                if generation != *state.ended.borrow() {
                    return Err(Error::Expired);
                }
                let active = state
                    .active
                    .as_ref()
                    .filter(|a| a.stored.user.id == user)
                    .ok_or(Error::Expired)?;
                if active.access.is_empty() || previous.as_ref() == Some(&active.access) {
                    profile.rotate(&mut state, &Site).await?;
                }
                Ok(state.active.as_ref().ok_or(Error::Expired)?.access.clone())
            })
            .await
            .map_err(|_| Error::Cancelled)??;
            let result = tokio::select! {
                biased;
                _ = ended.changed() => Err(Error::Expired),
                result = Site::exchange_bytes(request.clone(), Some(token.as_str())) => result,
            };
            if ended.has_changed().unwrap_or(true) {
                return Err(Error::Expired);
            }
            match result {
                Err(Error::Refused) if attempt == 0 => previous = Some(token),
                other => return other,
            }
        }
        Err(Error::Refused)
    }

    /// The verified voice server receives a short-lived pass only. Refresh
    /// and access tokens are scoped to the fixed website origin.
    pub async fn connect_account(
        self: &Arc<Self>,
        index: usize,
        user: u64,
        password: Option<&str>,
    ) -> Result<Connected, crate::session::Error> {
        let peer = self
            .connect_saved(index, user, password, |server| {
                self.website_pass(user, server)
            })
            .await?;
        Ok(peer.with_profile(self.clone()))
    }

    /// As `connect_account`, for a link to a server saved here already.
    pub(crate) async fn connect_account_opened(
        self: &Arc<Self>,
        index: usize,
        user: u64,
        link: &crate::invite::Link,
    ) -> Result<Connected, crate::session::Error> {
        let peer = self
            .connect_opened(index, user, link, |server| self.website_pass(user, server))
            .await?;
        Ok(peer.with_profile(self.clone()))
    }

    /// As `connect_account`, joining the server an invite link leads to.
    pub(crate) async fn connect_account_link(
        self: &Arc<Self>,
        preview: &crate::invite::Preview,
        user: u64,
    ) -> Result<Connected, crate::session::Error> {
        let peer = self
            .connect_link(preview, user, |server| self.website_pass(user, server))
            .await?;
        Ok(peer.with_profile(self.clone()))
    }

    fn website_pass(
        self: &Arc<Self>,
        user: u64,
        server: String,
    ) -> impl Future<Output = Result<zeroize::Zeroizing<String>, crate::session::Error>> + use<>
    {
        let profile = self.clone();
        async move {
            profile.logins.pass();
            tokio::spawn(async move { profile.voice_pass(&Site, user, &server).await })
                .await
                .map_err(|_| crate::session::Error::Credential)?
                .map_err(crate::session::Error::Account)
        }
    }

    /// Best effort on app exit. Never restore a session or rotate credentials
    /// during shutdown. The caller bounds the wait.
    pub(crate) async fn offline(&self) {
        let state = self.account.lock().await;
        if let Some(active) = &state.active
            && !active.access.is_empty()
        {
            let _ = Site
                .call(
                    hyper::Method::POST,
                    "/presence/offline".into(),
                    None,
                    &active.access,
                )
                .await;
        }
    }

    pub async fn logout(self: &Arc<Self>) -> Result<(), Error> {
        self.logout_with(Site).await
    }

    async fn logout_with(self: &Arc<Self>, api: impl Api + Send + 'static) -> Result<(), Error> {
        let profile = self.clone();
        tokio::spawn(async move {
            let mut state = profile.account.lock().await;
            profile.restore(&mut state).await?;
            // Show the person offline first, as 1.0.0 did, without waiting
            // long on the website or refreshing a token to do it.
            if let Some(active) = &state.active
                && !active.access.is_empty()
            {
                let _ = timeout(
                    OFFLINE_WAIT,
                    api.call(
                        hyper::Method::POST,
                        "/presence/offline".into(),
                        None,
                        &active.access,
                    ),
                )
                .await;
            }
            let previous = state.active.take();
            profile.persist(&mut state, None).await?;
            if let Some(active) = previous {
                let token = (!active.access.is_empty()).then(|| active.access.as_str());
                let _ = api
                    .post(
                        "/auth/logout",
                        json!({"refreshToken":active.stored.refresh_token}),
                        token,
                    )
                    .await;
            }
            Ok(())
        })
        .await
        .map_err(|_| Error::Cancelled)?
    }
}

/// The TLS settings for the website (webpki roots, aws-lc-rs), made once:
/// sharing them also shares their session cache, so a new connection
/// resumes an earlier session rather than doing a full handshake.
fn site_config() -> Result<Arc<rustls::ClientConfig>, Error> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(config.clone());
    }
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| Error::Network)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

/// A TLS connection to the website, for its HTTPS and its live connection
/// (inbox/live.rs).
pub(crate) async fn site_tls()
-> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>, Error> {
    tls_to(HOST).await
}

async fn tls_to(
    host: &str,
) -> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>, Error> {
    let config = site_config()?;
    let name =
        rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| Error::Invalid)?;
    let tcp = tokio::net::TcpStream::connect((host, 443))
        .await
        .map_err(|_| Error::Network)?;
    let _ = tcp.set_nodelay(true);
    tokio_rustls::TlsConnector::from(config)
        .connect(name, tcp)
        .await
        .map_err(|_| Error::Network)
}

/// The oEmbed JSON (at most 64 KB) from a provider Watch together plays
/// (`crate::watch`): one GET to `host`, which must be one of theirs, with
/// no cookies or credentials.
pub(crate) async fn oembed(host: &str, path_and_query: &str) -> Result<Value, Error> {
    if !crate::watch::OEMBED_HOSTS.contains(&host) {
        return Err(Error::Invalid);
    }
    let fetch = async {
        let tls = tls_to(host).await?;
        let (mut tx, conn) = hyper::client::conn::http1::Builder::new()
            .handshake(hyper_util::rt::TokioIo::new(tls))
            .await
            .map_err(|_| Error::Network)?;
        let driver = tokio::spawn(conn);
        let request = Request::get(path_and_query)
            .header("Host", host)
            .header("Accept", "application/json")
            .header("User-Agent", "InvidDesktop")
            .body(Full::new(Bytes::new()))
            .map_err(|_| Error::Invalid)?;
        let response = tx.send_request(request).await.map_err(|_| Error::Network);
        let body = match response {
            Ok(r) if r.status().is_success() => Limited::new(r.into_body(), 64 * 1024)
                .collect()
                .await
                .map(|b| b.to_bytes())
                .map_err(|_| Error::Invalid),
            Ok(_) => Err(Error::Refused),
            Err(e) => Err(e),
        };
        driver.abort();
        serde_json::from_slice(&body?).map_err(|_| Error::Invalid)
    };
    timeout(Duration::from_secs(8), fetch)
        .await
        .map_err(|_| Error::Network)?
}

/// One request to the site at `host`, for its public voice invite links
/// (`crate::invite_link`): the status and the JSON answered, of at most
/// 16 KB. It carries no cookies and says nothing of who is signed in.
pub(crate) async fn site_api(
    host: &str,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<&Value>,
) -> Result<(u16, Value), Error> {
    let exchange = async {
        let tls = tls_to(host).await?;
        let (mut tx, conn) = hyper::client::conn::http1::Builder::new()
            .handshake(hyper_util::rt::TokioIo::new(tls))
            .await
            .map_err(|_| Error::Network)?;
        let driver = tokio::spawn(conn);
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("Host", host)
            .header("Accept", "application/json")
            .header("User-Agent", "InvidDesktop");
        if body.is_some() {
            request = request.header("Content-Type", "application/json");
        }
        if let Some(bearer) = bearer {
            request = request.header("Authorization", format!("Bearer {bearer}"));
        }
        let body = body.map(Value::to_string).unwrap_or_default();
        let request = request
            .body(Full::new(Bytes::from(body)))
            .map_err(|_| Error::Invalid)?;
        let answer = match tx.send_request(request).await {
            Ok(r) => {
                let status = r.status().as_u16();
                (Limited::new(r.into_body(), 16 * 1024).collect().await)
                    .map(|b| (status, b.to_bytes()))
                    .map_err(|_| Error::Invalid)
            }
            Err(_) => Err(Error::Network),
        };
        driver.abort();
        let (status, bytes) = answer?;
        Ok((
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        ))
    };
    timeout(Duration::from_secs(8), exchange)
        .await
        .map_err(|_| Error::Network)?
}

/// Where the website keeps direct-message files: its download domain and
/// its Cloudflare R2 storage. Signed links to them come from the website;
/// nothing else is reached this way.
const STORAGE_HOSTS: [&str; 2] = [
    "files.invid.au",
    "aadbfee5f680b8726d01ad973a4c3bc1.r2.cloudflarestorage.com",
];

/// One request to a signed link on the website's file storage
/// ([`STORAGE_HOSTS`], HTTPS only), carrying no credentials of the
/// person's: the link's signature is the permission. `headers` are the
/// ones the website said to send with it. A file already there (412, from
/// a single-use upload sent twice) counts as done.
pub(crate) async fn storage_exchange(
    url: &str,
    method: hyper::Method,
    headers: &[(String, String)],
    body: Bytes,
    limit: usize,
    deadline: Duration,
) -> Result<Option<Bytes>, Error> {
    let uri: hyper::Uri = url.parse().map_err(|_| Error::Invalid)?;
    let host = uri.host().ok_or(Error::Invalid)?.to_owned();
    if uri.scheme_str() != Some("https")
        || uri.port().is_some_and(|p| p.as_u16() != 443)
        || uri.authority().is_some_and(|a| a.as_str().contains('@'))
        || !STORAGE_HOSTS.contains(&host.as_str())
        || url.len() > 8192
    {
        return Err(Error::Invalid);
    }
    let target: hyper::Uri = uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .parse()
        .map_err(|_| Error::Invalid)?;
    timeout(deadline, async {
        let mut request = Request::builder()
            .method(method.clone())
            .uri(target)
            .header("Host", host.as_str())
            .header("Connection", "close");
        for (name, value) in headers {
            let name = hyper::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| Error::Invalid)?;
            // The signed link says what to send; these the client decides.
            if matches!(
                name.as_str(),
                "host"
                    | "authorization"
                    | "cookie"
                    | "connection"
                    | "content-length"
                    | "transfer-encoding"
            ) {
                return Err(Error::Invalid);
            }
            let value = hyper::header::HeaderValue::from_str(value).map_err(|_| Error::Invalid)?;
            request = request.header(name, value);
        }
        let request = request.body(Full::new(body)).map_err(|_| Error::Invalid)?;
        let tls = tls_to(&host).await?;
        let (mut tx, conn) = hyper::client::conn::http1::Builder::new()
            .max_headers(64)
            .max_buf_size(16384)
            .handshake(hyper_util::rt::TokioIo::new(tls))
            .await
            .map_err(|_| Error::Network)?;
        let _driver = Driver(tokio::spawn(conn).abort_handle());
        let reply = tx.send_request(request).await.map_err(|_| Error::Network)?;
        let status = reply.status().as_u16();
        if method == hyper::Method::PUT && status == 412 {
            return Ok(None);
        }
        // An expired or refused signature: the website can sign again.
        if matches!(status, 401 | 403 | 404) {
            return Err(Error::Inaccessible);
        }
        if !reply.status().is_success() {
            return Err(Error::Network);
        }
        let bytes = Limited::new(reply.into_body(), limit)
            .collect()
            .await
            .map_err(|_| Error::Invalid)?
            .to_bytes();
        Ok(Some(bytes))
    })
    .await
    .map_err(|_| Error::Network)?
}

/// Open HTTPS connections to the website, kept for the next request rather
/// than closed after each one.
mod pool {
    use super::{Driver, Error, SiteBody, site_tls};
    use hyper::client::conn::http1;
    use hyper_util::rt::TokioIo;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// Idle connections kept, and for how long: well inside the time the
    /// website's front (Cloudflare) keeps one open.
    const KEPT: usize = 6;
    const IDLE: Duration = Duration::from_secs(30);

    pub(super) struct Conn {
        pub tx: http1::SendRequest<SiteBody>,
        last: Instant,
        _driver: Driver,
    }

    impl Conn {
        pub fn used(&mut self) {
            self.last = Instant::now();
        }
    }

    static IDLE_CONNS: Mutex<Vec<Conn>> = Mutex::new(Vec::new());

    /// The most recently used idle connection still open, if any.
    pub(super) fn take() -> Option<Conn> {
        let mut idle = IDLE_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        idle.retain(|c| c.last.elapsed() < IDLE && !c.tx.is_closed());
        idle.pop()
    }

    pub(super) fn put(conn: Conn) {
        if conn.tx.is_closed() {
            return;
        }
        let mut idle = IDLE_CONNS.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < KEPT {
            idle.push(conn);
        }
    }

    pub(super) async fn open() -> Result<Conn, Error> {
        let tls = site_tls().await?;
        let (tx, conn) = http1::Builder::new()
            .max_headers(64)
            .max_buf_size(16384)
            .handshake(TokioIo::new(tls))
            .await
            .map_err(|_| Error::Network)?;
        Ok(Conn {
            tx,
            last: Instant::now(),
            _driver: Driver(tokio::spawn(conn).abort_handle()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use invid_engine::handoff;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn uploads_to_the_website_say_how_much_has_gone() {
        use hyper::body::Body;
        let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = heard.clone();
        let data = Bytes::from(vec![7u8; SiteBody::PIECE * 2 + 5]);
        let mut body = SiteBody::new(
            data.clone(),
            Some(Arc::new(move |sent, total| {
                log.lock().unwrap().push((sent, total))
            })),
        );
        assert_eq!(body.size_hint().exact(), Some(data.len() as u64));
        let waker = std::task::Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        let mut got = Vec::new();
        while let std::task::Poll::Ready(Some(Ok(frame))) =
            std::pin::Pin::new(&mut body).poll_frame(&mut cx)
        {
            got.extend_from_slice(frame.data_ref().unwrap());
        }
        assert_eq!(got, data);
        let total = data.len() as u64;
        let piece = SiteBody::PIECE as u64;
        assert_eq!(
            *heard.lock().unwrap(),
            [
                (0, total),
                (piece, total),
                (piece * 2, total),
                (total, total)
            ]
        );
        // Nobody listening: one piece.
        let mut whole = SiteBody::new(data.clone(), None);
        let std::task::Poll::Ready(Some(Ok(frame))) =
            std::pin::Pin::new(&mut whole).poll_frame(&mut cx)
        else {
            panic!("no frame");
        };
        assert_eq!(frame.data_ref().unwrap().len(), data.len());
        assert!(whole.is_end_stream());
    }

    #[test]
    fn reject_incomplete_sign_in() {
        let user = User {
            id: 7,
            username: "Sam".into(),
        };
        for reply in [
            json!({}),
            json!({"accessToken":"one"}),
            json!({"refreshToken":"two","accessToken":""}),
        ] {
            assert!(Active::from_reply(&reply, user.clone(), true).is_err());
        }
    }

    struct Fixture {
        count: AtomicUsize,
        refuse: Option<Error>,
    }
    impl Api for Fixture {
        async fn post(
            &self,
            path: &'static str,
            body: Value,
            access: Option<&str>,
        ) -> Result<Value, Error> {
            match path {
                "/auth/refresh" => {
                    assert!(access.is_none());
                    let n = self.count.fetch_add(1, Ordering::SeqCst);
                    if let Some(e) = self.refuse {
                        return Err(e);
                    }
                    assert_eq!(body["refreshToken"], format!("fixture-{n}"));
                    tokio::task::yield_now().await;
                    Ok(
                        json!({"accessToken":format!("access-{n}"),"refreshToken":format!("fixture-{}",n+1)}),
                    )
                }
                _ => panic!("unexpected endpoint"),
            }
        }

        async fn call(
            &self,
            method: hyper::Method,
            path: String,
            body: Option<Value>,
            access: &str,
        ) -> Result<Value, Error> {
            assert_eq!(
                (method, path.as_str()),
                (hyper::Method::POST, "/voice/pass")
            );
            assert_eq!(body, Some(json!({"serverId":"srv"})));
            tokio::task::yield_now().await;
            if access == "access-0" {
                return Err(Error::Refused);
            }
            assert_eq!(access, "access-1");
            Ok(json!({"pass":"fixture-pass"}))
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn protected_rotation_and_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let remembered = json!({"user":{"id":7,"username":"Sam"},"refreshToken":"fixture-0"});
        let mut profile = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{
            "invid.session":remembered.to_string()},"records":[],"packs":[]}))
        .unwrap();
        std::fs::write(
            path.join(handoff::FILE),
            handoff::seal(&mut profile).unwrap().as_slice(),
        )
        .unwrap();
        let native = NativeProfile::open(path).unwrap();
        let api = Fixture {
            count: AtomicUsize::new(0),
            refuse: None,
        };
        assert!(matches!(
            native.voice_pass(&api, 8, "srv").await,
            Err(Error::Expired)
        ));
        assert_eq!(api.count.load(Ordering::SeqCst), 0);
        let (a, b) = tokio::join!(
            native.voice_pass(&api, 7, "srv"),
            native.voice_pass(&api, 7, "srv")
        );
        assert_eq!(a.unwrap().as_str(), "fixture-pass");
        assert_eq!(b.unwrap().as_str(), "fixture-pass");
        assert_eq!(api.count.load(Ordering::SeqCst), 2);
        drop(native);
        let file = path.join(ACCOUNT);
        let sealed = std::fs::read(&file).unwrap();
        assert!(
            !sealed
                .windows(8)
                .any(|w| w == b"fixture-" || w == b"access-1")
        );
        assert_eq!(
            load(&Vault::system(path).unwrap(), None)
                .unwrap()
                .unwrap()
                .refresh_token,
            "fixture-2"
        );
        for (failure, expected) in [
            (Error::Network, Error::Network),
            (Error::Refused, Error::Expired),
        ] {
            let api = Fixture {
                count: AtomicUsize::new(0),
                refuse: Some(failure),
            };
            let profile = NativeProfile::open(path).unwrap();
            assert_eq!(
                profile.voice_pass(&api, 7, "srv").await.err(),
                Some(expected)
            );
            if failure == Error::Network {
                assert_eq!(std::fs::read(&file).unwrap(), sealed)
            }
        }
        let reopened = NativeProfile::open(path).unwrap();
        assert!(reopened.remembered().await.unwrap().is_none());
        drop(reopened);
        std::fs::write(&file, b"truncated").unwrap();
        let damaged = NativeProfile::open(path).unwrap();
        assert!(matches!(damaged.remembered().await, Err(Error::Storage)));
    }

    struct Auth;
    impl Api for Auth {
        async fn post(
            &self,
            path: &'static str,
            body: Value,
            access: Option<&str>,
        ) -> Result<Value, Error> {
            match path {
                "/auth/login" => {
                    assert!(access.is_none());
                    assert_eq!(body["username"], "Sam");
                    assert_eq!(body["password"], "fixture");
                    assert_eq!(body["device"]["app"], "desktop");
                    Ok(json!({"status":"TWOFA_REQUIRED","method":"email","ticket":"challenge"}))
                }
                "/auth/verify-2fa" => {
                    assert!(access.is_none());
                    assert_eq!(body["ticket"], "challenge");
                    assert_eq!(body["code"], "012345");
                    assert_eq!(body["device"]["installId"].as_str().map(str::len), Some(36));
                    Ok(
                        json!({"user":{"id":7,"username":"Sam"},"accessToken":"session","refreshToken":"rotating"}),
                    )
                }
                "/auth/logout" => {
                    assert_eq!(access, Some("session"));
                    assert_eq!(body, json!({"refreshToken":"rotating"}));
                    Err(Error::Network)
                }
                _ => panic!("unexpected account operation"),
            }
        }

        async fn call(
            &self,
            method: hyper::Method,
            path: String,
            body: Option<Value>,
            access: &str,
        ) -> Result<Value, Error> {
            assert_eq!(method, hyper::Method::POST);
            assert_eq!((path.as_str(), access), ("/presence/offline", "session"));
            assert!(body.is_none());
            OFFLINE.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"success":true}))
        }
    }
    static OFFLINE: AtomicUsize = AtomicUsize::new(0);

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn two_factor_and_offline_sign_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut raw =
            br#"{"schema":1,"source":"1.0.0","preferences":{},"records":[],"packs":[]}"#.to_vec();
        std::fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        for remember in [false, true] {
            let profile = Arc::new(NativeProfile::open(root).unwrap());
            let Login::TwoFactor(c) = profile
                .login_with(
                    Auth,
                    "Sam".into(),
                    Zeroizing::new("fixture".into()),
                    remember,
                )
                .await
                .unwrap()
            else {
                panic!("challenge required")
            };
            assert!(profile.remembered().await.unwrap().is_none());
            let user = profile
                .verify_code_with(Auth, c, Zeroizing::new("012345".into()), remember)
                .await
                .unwrap();
            assert_eq!(user.id, 7);
            assert_eq!(
                load(&Vault::system(root).unwrap(), None).unwrap().is_some(),
                remember
            );
            let before = OFFLINE.load(Ordering::SeqCst);
            profile.logout_with(Auth).await.unwrap();
            assert_eq!(OFFLINE.load(Ordering::SeqCst), before + 1);
            drop(profile);
            assert!(
                NativeProfile::open(root)
                    .unwrap()
                    .remembered()
                    .await
                    .unwrap()
                    .is_none()
            );
        }
    }

    /// Answers only once two requests are in flight together.
    struct Together(tokio::sync::Barrier);
    impl Api for Together {
        async fn post(&self, _: &'static str, _: Value, _: Option<&str>) -> Result<Value, Error> {
            panic!("no refresh expected")
        }

        async fn call(
            &self,
            _: hyper::Method,
            path: String,
            _: Option<Value>,
            access: &str,
        ) -> Result<Value, Error> {
            assert_eq!(access, "session");
            self.0.wait().await;
            Ok(json!({ "path": path }))
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn requests_do_not_wait_for_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut raw =
            br#"{"schema":1,"source":"1.0.0","preferences":{},"records":[],"packs":[]}"#.to_vec();
        std::fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        let profile = NativeProfile::open(root).unwrap();
        {
            let mut state = profile.account.lock().await;
            state.loaded = true;
            state.active = Some(Active {
                stored: Remembered {
                    user: User {
                        id: 7,
                        username: "Sam".into(),
                    },
                    refresh_token: "rotating".into(),
                },
                access: Zeroizing::new("session".into()),
                remember: false,
            });
        }
        let api = Together(tokio::sync::Barrier::new(2));
        let get = |path: &str| profile.authorised(&api, 7, hyper::Method::GET, path.into(), None);
        // Each holding the account for its whole request would wait forever.
        let (a, b) = timeout(Duration::from_secs(5), async {
            tokio::join!(get("/a"), get("/b"))
        })
        .await
        .expect("requests ran one at a time");
        assert_eq!(a.unwrap(), json!({"path":"/a"}));
        assert_eq!(b.unwrap(), json!({"path":"/b"}));
    }
}
