//! Direct Protocol 2 session establishment. No proxy, webview or local listener.
use crate::{
    discovery::{Failure, Verified, exchange},
    voice_tls::Target,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hyper::{StatusCode, body::Bytes};
use invid_engine::transport::Transport;
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, time::Duration};
use tokio::time::timeout;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Account(crate::account::Error),
    Discovery(Failure),
    Invalid,
    Timeout,
    PasswordRequired,
    WrongPassword,
    BadPass,
    Full,
    SlowDown,
    Unavailable,
    Identity,
    Credential,
    Registration,
    Transport,
    /// Removed by a moderator, with the reason given.
    Kicked(String),
    /// The same device connected again elsewhere.
    Replaced,
    /// The server is shutting down or restarting, with its message (may be empty).
    Closing(String),
    /// Banned, with the reason given (empty when refused at sign-in).
    Banned(String),
    /// This person left the server (`member.leave`); never reconnected.
    Left,
    /// A sixth device: the server's message.
    TooManyDevices(String),
    /// The invite was revoked, expired, used up or never made: the server's
    /// message.
    InviteInvalid(String),
    /// The server wants its password now: the invite that stood in for it
    /// no longer works.
    InviteOver,
    /// As `InviteOver`, for the password saved on this computer: the server
    /// has another one now.
    SavedPasswordOver,
    /// No bot has this token: it got another one, or was deleted.
    BadToken,
    /// The bot was deleted while it was connected. Like the next, this ends
    /// the feed: its token never works again.
    BotDeleted,
    /// The token stopped working while the bot was connected: it got another
    /// one, or a change to roles took this one away.
    BotTokenOver,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Login<'a> {
    protocol: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pass: Option<&'a str>,
    /// A bot's token, in place of the pass, the password and the invite.
    #[serde(skip_serializing_if = "Option::is_none")]
    bot: Option<&'a str>,
    /// For a person always there, if only as null.
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<Option<&'a str>>,
    /// An invite's token, in place of the password. Left out for servers
    /// that don't know it.
    #[serde(skip_serializing_if = "Option::is_none")]
    invite: Option<&'a str>,
    device_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    ok: bool,
    protocol: u8,
    token: String,
    ticket: String,
    port: u16,
    sender: u64,
    expires_at: u64,
    /// The channel the invite leads to; anything odd is none.
    #[serde(default)]
    invite_channel: serde_json::Value,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
    /// The server's sentence; 1.0.0 showed a ban's as its reason.
    #[serde(default)]
    message: serde_json::Value,
}

/// A single-use grant. Dropping this before open discards the ticket.
pub struct Pending {
    host: String,
    address: SocketAddr,
    fingerprint: [u8; 32],
    ticket: Zeroizing<String>,
    token: Zeroizing<String>,
    id: String,
    /// Who signed in; a bot learns its number from the server's hello.
    account: Option<u64>,
    invite_channel: Option<String>,
}

/// Both streams are open. Device proof is still required before joining a channel.
pub struct Connected {
    pub transport: Transport,
    pub hello: serde_json::Value,
    pub initial_events: Vec<serde_json::Value>,
    pub token: Zeroizing<String>,
    pub(crate) media: crate::text::files::Endpoint,
    /// This computer's registered identity. Voice needs it to join a group.
    pub(crate) device: Option<crate::device::Device>,
    pub(crate) pins: Option<crate::pins::Pins>,
    /// Where newly pinned devices and voice preferences are kept.
    pub(crate) profile: Option<std::sync::Arc<crate::migration::NativeProfile>>,
    /// In: the voice channel to return to. Out: the one this session was in
    /// when it ended.
    pub(crate) rejoin: Option<String>,
    /// The password `rejoin`'s channel was joined with, if it asked for one.
    /// Memory only, never saved.
    pub(crate) rejoin_password: Option<Zeroizing<String>>,
    /// This is the first session of its feed, as on launch: any refusal to
    /// go back to voice is told, not only a full channel.
    pub(crate) first: bool,
    /// In: mute and deafen to keep after a lost connection. Out: as they
    /// were when this session ended. Nobody comes back talking after a drop.
    pub(crate) kept: Option<(bool, bool)>,
    /// Who is told each new message (`text::Incoming`).
    pub(crate) listener: Option<crate::text::Listener>,
    /// What text has kept on this computer for the account.
    pub(crate) epochs: crate::text::Kept,
    /// In: the Server log of the last session of this feed, to carry on.
    /// Out: this session's, when it ended.
    pub(crate) log: Option<crate::moderation::Carried>,
    /// The channel the invite just used leads to, for the first view.
    pub(crate) invite_channel: Option<String>,
}

impl Connected {
    /// Read and keep this session's settings (mute, the custom status, what
    /// was learned of other devices) in `profile`.
    pub fn with_profile(
        mut self,
        profile: std::sync::Arc<crate::migration::NativeProfile>,
    ) -> Self {
        self.profile = Some(profile);
        self
    }
}

impl Verified<'_> {
    /// Request a website pass for server_id() only after discovery. Consume this
    /// destination once and pin both subsequent handshakes to the same leaf.
    pub async fn login(
        self,
        account: u64,
        device: [u8; 16],
        pass: &str,
        password: Option<&str>,
        invite: Option<&str>,
    ) -> Result<Pending, Error> {
        if !(1..=9_007_199_254_740_991).contains(&account)
            || pass.is_empty()
            || pass.len() > 4096
            || password.is_some_and(|s| s.len() > 65536)
        {
            return Err(Error::Invalid);
        }
        let login = Login {
            protocol: 2,
            pass: Some(pass),
            bot: None,
            password: Some(password),
            invite,
            device_id: B64.encode(device),
        };
        self.ask(login, Some(account)).await
    }

    /// The same for a bot, which needs nothing but its token.
    pub(crate) async fn login_bot(
        self,
        token: &crate::bot::Token,
        device: [u8; 16],
    ) -> Result<Pending, Error> {
        let login = Login {
            protocol: 2,
            pass: None,
            bot: Some(token.secret()),
            password: None,
            invite: None,
            device_id: B64.encode(device),
        };
        self.ask(login, None).await
    }

    async fn ask(self, login: Login<'_>, account: Option<u64>) -> Result<Pending, Error> {
        let body = Zeroizing::new(serde_json::to_vec(&login).map_err(|_| Error::Invalid)?);
        if body.len() > 65536 {
            return Err(Error::Invalid);
        }
        let (status, body, _, address) = timeout(
            Duration::from_secs(10),
            exchange(
                self.bookmark,
                Some(self.fingerprint),
                Some(Bytes::from_owner(body)),
            ),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(Error::Discovery)?;
        if status != StatusCode::OK {
            let refusal: Refusal = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
            return Err(match refusal.error.as_str() {
                "password_required" => Error::PasswordRequired,
                "wrong_password" => Error::WrongPassword,
                "bad_pass" => Error::BadPass,
                "bad_token" => Error::BadToken,
                "banned" => Error::Banned(crate::community::display(&refusal.message, 200)),
                "full" => Error::Full,
                "slow_down" => Error::SlowDown,
                "unavailable" => Error::Unavailable,
                "invite_invalid" => {
                    Error::InviteInvalid(crate::community::display(&refusal.message, 200))
                }
                _ => Error::Invalid,
            });
        }
        let grant: Grant = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
        let ticket = Zeroizing::new(grant.ticket);
        let token = Zeroizing::new(grant.token);
        if !grant.ok
            || grant.protocol != 2
            || grant.port != self.bookmark.port.get()
            || !(1..(1 << 48)).contains(&grant.sender)
            || grant.expires_at == 0
            || ticket.len() != 64
            || !ticket.bytes().all(|c| c.is_ascii_hexdigit())
            || !B64.decode(token.as_bytes()).is_ok_and(|v| v.len() == 32)
        {
            return Err(Error::Invalid);
        }
        Ok(Pending {
            host: self.bookmark.host.clone(),
            address,
            fingerprint: self.fingerprint,
            ticket,
            token,
            id: self.id,
            account,
            invite_channel: crate::community::plain_id(&grant.invite_channel, 128),
        })
    }
}

impl Pending {
    pub async fn open(self) -> Result<Connected, Error> {
        timeout(Duration::from_secs(12), async move {
            let target = Target::new(&self.host, self.address.port(), Some(self.fingerprint))
                .map_err(|_| Error::Invalid)?;
            let mut transport =
                Transport::open(self.address, &self.host, target.checker, self.ticket)
                    .await
                    .map_err(|_| Error::Transport)?;
            let bytes = Transport::read(&mut transport.recv)
                .await
                .map_err(|_| Error::Transport)?;
            let hello: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
            if hello["event"] != "hello"
                || hello["protocol"] != 2
                || hello["server"]["id"] != self.id
                || !match self.account {
                    Some(account) => hello["me"]["id"] == account,
                    None => {
                        hello["me"]["kind"] == "bot"
                            && hello["me"]["id"].as_u64().is_some_and(crate::bot::is_id)
                    }
                }
                || !hello["challenge"]
                    .as_str()
                    .is_some_and(|s| B64.decode(s).is_ok_and(|v| v.len() == 32))
            {
                transport.shutdown().await;
                return Err(Error::Identity);
            }
            Ok(Connected {
                transport,
                hello,
                initial_events: Vec::new(),
                media: crate::text::files::Endpoint::new(
                    self.host,
                    self.address.port(),
                    self.fingerprint,
                    self.token.clone(),
                ),
                token: self.token,
                device: None,
                pins: None,
                profile: None,
                rejoin: None,
                rejoin_password: None,
                first: true,
                kept: None,
                listener: None,
                epochs: Default::default(),
                log: None,
                invite_channel: self.invite_channel,
            })
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}

fn lenient_avatar<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_str().and_then(crate::avatars::avatar_path))
}

fn lenient_nickname<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(crate::community::read_nickname(&v))
}

fn lenient_status<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::status::CustomStatus>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(crate::status::CustomStatus::read(&v))
}

fn lenient_away<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(crate::community::display(&v, crate::community::AWAY_MAX))
}

/// Capability names: up to 16 short printable names; anything else is dropped.
fn lenient_caps<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c.as_str())
        .filter(|c| (1..=32).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_graphic()))
        .take(16)
        .map(str::to_owned)
        .collect())
}

/// A yes or no; anything else is no.
fn lenient_flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(serde_json::Value::deserialize(d)? == true)
}

fn lenient_kind<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<crate::text::AuthorKind, D::Error> {
    let kind = serde_json::Value::deserialize(d)?;
    Ok(crate::text::AuthorKind::of(
        &serde_json::json!({"kind": kind}),
    ))
}

fn lenient_time<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    let v = serde_json::Value::deserialize(d)?;
    Ok(v.as_u64())
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub id: u64,
    /// The account name, everywhere the same. To show someone, use
    /// [`Member::shown`] or [`View::name_of`].
    pub username: String,
    /// What they are called on this server (`member.nickname`), or None.
    #[serde(default, deserialize_with = "lenient_nickname")]
    pub nickname: Option<String>,
    pub devices: u32,
    pub muted: bool,
    pub deafened: bool,
    pub server_muted: bool,
    pub away: bool,
    pub admin: bool,
    /// The voice channel this person is in, if any.
    #[serde(default)]
    pub channel_id: Option<String>,
    /// Role ids, not counting everyone.
    #[serde(default)]
    pub roles: Vec<String>,
    /// Their picture as a path under Invid.au's `/uploads/avatars/`; None
    /// for the default (also for anything odd).
    #[serde(default, deserialize_with = "lenient_avatar")]
    pub avatar: Option<String>,
    /// Shown while away; cleaned and cut to 80 characters.
    #[serde(default, deserialize_with = "lenient_away")]
    pub away_message: String,
    /// Their custom status (`member.status`); see [`Member::status_at`].
    #[serde(default, deserialize_with = "lenient_status")]
    pub status: Option<crate::status::CustomStatus>,
    /// When their time-out ends (ms since the epoch), or None.
    #[serde(default, deserialize_with = "lenient_time")]
    pub timeout_until: Option<u64>,
    /// What their app declared it can do (`client.caps`), such as
    /// `voice.red`. Servers without the feature send none.
    #[serde(default, deserialize_with = "lenient_caps")]
    pub caps: Vec<String>,
    /// They record the voice channel they are in (`voice.record`).
    #[serde(default, deserialize_with = "lenient_flag")]
    pub recording: bool,
    /// They are a priority speaker now (`voice.priority`): others give way
    /// while they are heard.
    #[serde(default, deserialize_with = "lenient_flag")]
    pub priority: bool,
    /// A person or a bot.
    #[serde(default, deserialize_with = "lenient_kind")]
    pub kind: crate::text::AuthorKind,
}

/// The name shown for a person on a server: their nickname there, else
/// their account name.
pub(crate) fn shown_name<'a>(nickname: Option<&'a str>, account: &'a str) -> &'a str {
    nickname.unwrap_or(account)
}

impl Member {
    /// The name to show for them.
    pub fn shown(&self) -> &str {
        shown_name(self.nickname.as_deref(), &self.username)
    }

    /// Their custom status, unless its time has passed: the server takes up
    /// to 15 seconds to say so.
    pub fn status_at(&self, now_ms: u64) -> Option<&crate::status::CustomStatus> {
        self.status.as_ref().filter(|s| !s.over(now_ms))
    }
}

impl View {
    /// The name to show for someone: as the people connected have it, else
    /// as the full member list does. None for someone neither knows.
    pub fn name_of(&self, user: u64) -> Option<&str> {
        let known = || self.community.known.iter().flatten();
        (self
            .members
            .iter()
            .find(|m| m.id == user)
            .map(Member::shown))
        .or_else(|| {
            known()
                .find(|k| k.user_id == user)
                .map(crate::community::KnownMember::shown)
        })
    }

    /// Whether someone is connected. A bot's commands are taken while it isn't
    /// (`voice::Command::Invoke`), but nothing answers them.
    pub fn online(&self, user: u64) -> bool {
        self.members.iter().any(|m| m.id == user)
    }

    /// Whether a member is a person or a bot. A person when nobody knows.
    pub fn kind_of(&self, user: u64) -> crate::text::AuthorKind {
        let known = || self.community.known.iter().flatten();
        let online = self.members.iter().find(|m| m.id == user).map(|m| m.kind);
        online
            .or_else(|| known().find(|k| k.user_id == user).map(|k| k.kind))
            .unwrap_or_default()
    }

    /// The name to show for the author of something kept, such as a message:
    /// `stored`, the account name it carries, for people who left.
    pub fn author_name<'a>(&'a self, user: u64, stored: &'a str) -> &'a str {
        self.name_of(user).unwrap_or(stored)
    }

    /// [`Self::author_name`] for any kind of author. A webhook's number is
    /// never looked up among people: it goes by the name it came with.
    pub fn shown_author<'a>(
        &'a self,
        kind: crate::text::AuthorKind,
        id: u64,
        stored: &'a str,
    ) -> &'a str {
        match kind {
            crate::text::AuthorKind::Webhook => stored,
            _ => self.author_name(id, stored),
        }
    }

    /// The colour of an author's name, from their roles: a webhook has none.
    pub fn author_colour(&self, kind: crate::text::AuthorKind, id: u64) -> Option<String> {
        match kind {
            crate::text::AuthorKind::Webhook => None,
            _ => self.community.author_colour(id, &self.members),
        }
    }

    /// The name to show for a message's author: what a webhook called itself,
    /// else as [`Self::shown_author`].
    pub fn message_author<'a>(&'a self, message: &'a crate::text::Message) -> &'a str {
        (message.shown_name.as_deref())
            .unwrap_or_else(|| self.shown_author(message.kind, message.author_id, &message.author))
    }

    /// The name to show for someone the server names by account name alone,
    /// such as who kicked a person. Account names are unique.
    pub fn name_for_account<'a>(&'a self, account: &'a str) -> &'a str {
        let known = || self.community.known.iter().flatten();
        (self
            .members
            .iter()
            .find(|m| m.username == account)
            .map(Member::shown))
        .or_else(|| {
            known()
                .find(|k| k.name == account)
                .map(crate::community::KnownMember::shown)
        })
        .unwrap_or(account)
    }

    /// Someone's account name, when a nickname is shown in its place.
    pub fn account_behind(&self, user: u64) -> Option<&str> {
        let behind = |nickname: &Option<String>| nickname.is_some();
        if let Some(m) = self.members.iter().find(|m| m.id == user) {
            return behind(&m.nickname).then_some(m.username.as_str());
        }
        (self.community.known.iter().flatten())
            .find(|k| k.user_id == user)
            .filter(|k| behind(&k.nickname))
            .map(|k| k.name.as_str())
    }

    /// The name to show for everyone the server knows, by id.
    pub(crate) fn names(&self) -> std::collections::HashMap<u64, String> {
        let known = self.community.known.iter().flatten();
        let mut names: std::collections::HashMap<u64, String> =
            known.map(|k| (k.user_id, k.shown().to_owned())).collect();
        names.extend(self.members.iter().map(|m| (m.id, m.shown().to_owned())));
        names
    }

    /// The account names of the people who have a nickname, by id.
    pub(crate) fn accounts_behind(&self) -> std::collections::HashMap<u64, String> {
        let known = (self.community.known.iter().flatten())
            .filter(|k| k.nickname.is_some())
            .map(|k| (k.user_id, k.name.clone()));
        let online = (self.members.iter())
            .filter(|m| m.nickname.is_some())
            .map(|m| (m.id, m.username.clone()));
        known.chain(online).collect()
    }
}

#[derive(Clone)]
pub struct View {
    pub channels: std::sync::Arc<Vec<crate::sidebar::Row>>,
    pub members: std::sync::Arc<Vec<Member>>,
    pub voice: crate::voice::Voice,
    /// The text channel open on this device.
    pub text: Box<crate::text::TextView>,
    /// Moderation: what this member may do to others, results and pokes.
    pub board: Box<crate::moderation::Board>,
    /// Server name and features, roles, everyone known, bans, quality,
    /// emoji, typing and administration results.
    pub community: Box<crate::community::Community>,
}

pub(crate) fn members(value: &serde_json::Value) -> Result<std::sync::Arc<Vec<Member>>, Error> {
    let mut list = Vec::<Member>::deserialize(value).map_err(|_| Error::Invalid)?;
    let mut ids = std::collections::HashSet::new();
    for member in &mut list {
        if crate::bot::is_id(member.id) {
            member.kind = crate::text::AuthorKind::Bot;
        }
        if !(1..=9_007_199_254_740_991).contains(&member.id)
            || !ids.insert(member.id)
            || member.devices == 0
            || member.username.trim().is_empty()
            || member.username.chars().any(char::is_control)
        {
            return Err(Error::Invalid);
        }
    }
    Ok(list.into())
}

/// One latest view per connection. A slow window never holds the network
/// reader up or builds a queue of obsolete permission snapshots.
#[derive(Clone)]
pub enum Update {
    Ready(View),
    Synchronising,
    /// The session was lost and attempt `n` to reopen it is due: of 15, or
    /// of any number for a Connection that is kept (`discovery::Open`).
    Reconnecting(u8),
    Ended(Error),
}

/// When a feed tries again after a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Retry {
    first: First,
    /// A session that was open and is then lost is reopened.
    lost: bool,
    /// Tries for as long as the feed is wanted, ever less often, rather
    /// than giving up after the last of the 15 attempts.
    endless: bool,
}

/// Which failures of a first connection are tried again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum First {
    None,
    /// The server couldn't be reached, as on launch at sign-in, when the
    /// network is often not up yet.
    Unreachable,
    /// Whatever may pass by itself: also a server that is full or closing.
    Passing,
}

impl Retry {
    /// Never: the first failure ends it.
    pub(crate) const NEVER: Self = Self {
        first: First::None,
        lost: false,
        endless: false,
    };
    /// Only a session that was open and is then lost.
    pub(crate) const LOST: Self = Self {
        lost: true,
        ..Self::NEVER
    };
    /// Also a first connection that couldn't reach the server.
    pub(crate) const UNREACHABLE: Self = Self {
        first: First::Unreachable,
        ..Self::LOST
    };
    /// A Connection nobody waits for, kept for as long as the app runs.
    pub(crate) const BACKGROUND: Self = Self {
        first: First::Passing,
        lost: true,
        endless: true,
    };

    pub(crate) fn endless(self, endless: bool) -> Self {
        Self { endless, ..self }
    }

    fn again(self, opened: bool, error: &Error) -> bool {
        match self.first {
            _ if opened => self.lost && error.retryable(),
            First::None => false,
            First::Unreachable => error.unreachable(),
            First::Passing => error.retryable(),
        }
    }
}

/// How a feed is run: see `Feed::start`.
pub(crate) struct Run {
    pub(crate) place: crate::connections::Place,
    pub(crate) retry: Retry,
    /// The voice channel to go to once connected.
    pub(crate) rejoin: Option<String>,
    /// Whether a person waits for the next sign-in. The feed keeps it up to
    /// date; `login` hands it to the sign-in queue.
    pub(crate) urgent: std::sync::Arc<crate::logins::Urgent>,
}

impl Run {
    /// One that shares nothing with other sessions.
    fn alone(retry: Retry, rejoin: Option<String>) -> Self {
        Self {
            place: crate::connections::Connections::default().place(None),
            retry,
            rejoin,
            urgent: Default::default(),
        }
    }
}

/// What a Connection waits for from the person, when that is why it ended.
/// One in the background says so quietly with this instead of asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Needs {
    /// The server's password, where none that works is saved: "Needs
    /// password".
    Password,
    /// To confirm the certificate with this fingerprint: "Not trusted yet".
    Trust([u8; 32]),
    /// The certificate is not the one trusted. The one presented:
    /// "Certificate changed".
    Changed([u8; 32]),
    /// The server says it is another one than was trusted, or is one saved
    /// at another address: "Identity changed".
    Identity,
    /// To sign in to Invid.au.
    SignIn,
}

/// When the next attempt to reopen a lost session is due, and a way to
/// make it now ("Try now").
#[derive(Default)]
pub(crate) struct Waits {
    next: std::sync::Mutex<Option<std::time::Instant>>,
    now: tokio::sync::Notify,
    /// The server's message when the session was lost to a restart.
    restarting: std::sync::Mutex<Option<String>>,
    /// While reconnecting: the system says there is no network.
    offline: std::sync::atomic::AtomicBool,
    /// See `Run::urgent`.
    urgent: std::sync::Arc<crate::logins::Urgent>,
}

impl Waits {
    /// Forgets a "Try now" that came while an attempt was under way: it was
    /// for that one.
    async fn settle(&self) {
        tokio::select! {
            biased;
            _ = self.now.notified() => {}
            _ = std::future::ready(()) => {}
        }
    }
}

/// The lists whose whisper keys are held: see `Remote::whisper`.
pub(crate) type WhisperKeys = Vec<String>;

/// The keys held now, as the shell says. Only the latest state counts, so a
/// release can't be lost the way a command to a full queue is.
#[derive(Clone, Default)]
pub(crate) struct Keys {
    talk: tokio::sync::watch::Sender<Option<bool>>,
    whisper: tokio::sync::watch::Sender<WhisperKeys>,
    priority: tokio::sync::watch::Sender<bool>,
    push_mute: tokio::sync::watch::Sender<bool>,
}

impl Keys {
    fn held(&self) -> Held {
        Held {
            talk: self.talk.subscribe(),
            whisper: self.whisper.subscribe(),
            priority: self.priority.subscribe(),
            push_mute: self.push_mute.subscribe(),
        }
    }
}

/// `Keys`, as a session follows them.
pub(crate) struct Held {
    pub(crate) talk: tokio::sync::watch::Receiver<Option<bool>>,
    pub(crate) whisper: tokio::sync::watch::Receiver<WhisperKeys>,
    pub(crate) priority: tokio::sync::watch::Receiver<bool>,
    pub(crate) push_mute: tokio::sync::watch::Receiver<bool>,
}

#[derive(Clone)]
pub struct Remote(
    tokio::sync::mpsc::Sender<crate::voice::Command>,
    Keys,
    std::sync::Arc<Waits>,
);
impl Remote {
    /// When the next attempt to reconnect is due, while reconnecting.
    pub fn next_retry(&self) -> Option<std::time::Instant> {
        *self.2.next.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// While reconnecting: the server's message (may be empty) when the
    /// session was lost because the server is restarting, else None.
    pub fn restarting(&self) -> Option<String> {
        self.2
            .restarting
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// While reconnecting: the system says this computer has no network, so
    /// attempts wait for it and are not counted (`crate::network`).
    pub fn offline(&self) -> bool {
        self.2.offline.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Try to connect now instead of waiting for the next attempt, ahead of
    /// sign-ins to other servers that nobody waits for: "Try now", and what
    /// a person does by opening a server that is still connecting.
    pub fn retry_now(&self) {
        self.2.urgent.send_replace(true);
        self.2.now.notify_one();
    }

    /// None revokes the shortcut immediately, bypassing the release tail.
    pub fn push_to_talk(&self, held: Option<bool>) {
        self.1.talk.send_replace(held);
    }

    /// The whisper keys held now, as the ids of their lists, the last
    /// pressed last. A release is never lost, as with push to talk: until it
    /// the microphone is kept from the channel.
    pub fn whisper(&self, down: Vec<String>) {
        self.1.whisper.send_if_modified(|now| {
            let changed = *now != down;
            *now = down;
            changed
        });
    }

    /// The priority speaker key is held. It opens the microphone as push to
    /// talk does, and turns the others in the channel down for everyone
    /// where this person may do that.
    pub fn priority(&self, held: bool) {
        self.1.priority.send_replace(held);
    }

    /// The push-to-mute key is held: the microphone stays closed meanwhile,
    /// without changing the mute others see (1.0.0's `setMuteKey`).
    pub fn push_mute(&self, held: bool) {
        self.1.push_mute.send_replace(held);
    }

    pub fn voice(&self, command: crate::voice::Command) {
        let _ = self.try_voice(command);
    }
    /// Whether the session will see `command`: not when its queue is full.
    pub fn try_voice(&self, command: crate::voice::Command) -> bool {
        self.0.try_send(command).is_ok()
    }
}

pub struct Feed(
    tokio::sync::watch::Receiver<Option<Update>>,
    tokio::task::JoinHandle<()>,
    tokio::sync::mpsc::Sender<crate::voice::Command>,
    Keys,
    std::sync::Arc<Waits>,
);
impl Feed {
    /// Dropping the feed cancels login or closes the existing connection.
    pub async fn next(&mut self) -> Option<Update> {
        self.0.changed().await.ok()?;
        self.0.borrow_and_update().clone()
    }

    /// Ask the session to join or leave voice, or change mute and deafen.
    /// A request made while the queue is full is dropped; the view shows
    /// what took effect.
    pub fn voice(&self, command: crate::voice::Command) {
        let _ = self.2.try_send(command);
    }

    /// A handle for the same requests, for a window that gave the feed to
    /// its reader. It does nothing once the session has ended.
    pub fn remote(&self) -> Remote {
        Remote(self.2.clone(), self.3.clone(), self.4.clone())
    }

    /// Wait for the endpoint to drain before shutting the runtime down.
    pub async fn disconnect(self) -> Result<(), Error> {
        drop(self.0);
        self.1.await.map_err(|_| Error::Transport)
    }

    /// Run a session on the current runtime as the application does, with
    /// reconnection, signing in through `login` each time.
    pub fn open<L, F>(login: L) -> Self
    where
        L: FnMut() -> F + Send + 'static,
        F: Future<Output = Result<Connected, Error>> + Send + 'static,
    {
        Self::start(
            &tokio::runtime::Handle::current(),
            Run::alone(Retry::LOST, None),
            login,
        )
    }

    /// As `open`, the way a launch goes back where the app closed
    /// (`Discovery::connect_on_launch`): back to voice `channel`, and a
    /// server that can't be reached is tried again.
    pub fn open_on_launch<L, F>(channel: Option<String>, login: L) -> Self
    where
        L: FnMut() -> F + Send + 'static,
        F: Future<Output = Result<Connected, Error>> + Send + 'static,
    {
        Self::start(
            &tokio::runtime::Handle::current(),
            Run::alone(Retry::UNREACHABLE, channel),
            login,
        )
    }

    /// As `open`, one of several `connections` of this run, as
    /// `Discovery::open` makes them: a server has one at a time, sign-ins
    /// take turns, and voice is on one of them. A `background` one tries for
    /// as long as it is wanted.
    pub fn open_in<L, F>(
        connections: &crate::connections::Connections,
        address: &str,
        background: bool,
        mut login: L,
    ) -> Self
    where
        L: FnMut() -> F + Send + 'static,
        F: Future<Output = Result<Connected, Error>> + Send + 'static,
    {
        let urgent = std::sync::Arc::new(crate::logins::Urgent::new(!background));
        let run = Run {
            place: connections.place(Some(address)),
            retry: if background {
                Retry::BACKGROUND
            } else {
                Retry::LOST
            },
            rejoin: None,
            urgent: urgent.clone(),
        };
        let logins = connections.logins().clone();
        Self::start(&tokio::runtime::Handle::current(), run, move || {
            let (logins, urgent, login) = (logins.clone(), urgent.clone(), login());
            async move {
                let _turn = logins.turn(&urgent).await;
                login.await
            }
        })
    }

    /// `login` is called for the first connection and again for each
    /// reconnection, so every attempt signs in afresh with a new pass.
    /// What fails is tried again on the retry schedule as `retry` says; any
    /// refusal ends the feed. A feed that is told to stop (the app quits,
    /// the account signs out) ends without a last update.
    pub(crate) fn start<L, F>(runtime: &tokio::runtime::Handle, run: Run, mut login: L) -> Self
    where
        L: FnMut() -> F + Send + 'static,
        F: Future<Output = Result<Connected, Error>> + Send + 'static,
    {
        use crate::reconnect::{Outcome, Retries};
        use std::time::Instant;
        let (tx, rx) = tokio::sync::watch::channel(None);
        let keys = Keys::default();
        let mut held = keys.held();
        let (commands, mut requests) = tokio::sync::mpsc::channel(16);
        let Run {
            place,
            retry,
            mut rejoin,
            urgent,
        } = run;
        let retries = std::sync::Arc::new(Waits {
            urgent,
            ..Default::default()
        });
        let waits = retries.clone();
        let (stop, turn, mut voice, listed) = place.split();
        if rejoin.is_some() {
            voice.choose();
        }
        let mut rejoin_password = None;
        // Mute and deafen as the last session left them, for the next.
        let mut kept = None;
        // The Server log goes on from one session to the next.
        let mut carried = None;
        let job = runtime.spawn(async move {
            // Owned here, so that however this ends it goes before `tx` does:
            // whoever finds the feed over finds the server off the list.
            let listed = listed;
            let stop = stop.wait();
            tokio::pin!(stop);
            // Never overlap two live sessions on one server.
            let _guard = tokio::select! {
                biased;
                _ = &mut stop=>return,
                _ = tx.closed()=>return,
                guard=turn.take()=>guard,
            };
            let mut opened = false;
            let mut cycle: Option<Retries> = None;
            let mut attempt = None;
            // The voice channel to return to: on startup, or after a reconnection.
            let mut away = crate::away::Away::default();
            let error = loop {
                let result = tokio::select! {
                    biased;
                    _ = &mut stop=>return,
                    _ = tx.closed()=>return,
                    result = login()=>result,
                };
                let error = match result {
                    Err(error) => error,
                    Ok(mut peer) => {
                        if let Some(token) = attempt.take() {
                            Retries::finish(&mut cycle, &token, Instant::now(), Outcome::Connected);
                        }
                        peer.first = !opened;
                        opened = true;
                        waits.urgent.send_replace(false);
                        waits.offline.store(false, std::sync::atomic::Ordering::Relaxed);
                        *waits.restarting.lock().unwrap_or_else(|p| p.into_inner()) = None;
                        peer.rejoin = rejoin.take();
                        peer.rejoin_password = rejoin_password.take();
                        peer.kept = kept.take();
                        peer.log = carried.take();
                        let result = tokio::select! {
                            biased;
                            _ = &mut stop=>Ok(()),
                            _ = tx.closed()=>Ok(()),
                            result = peer.follow(&tx, &mut requests, &mut held, &mut away, &mut voice)=>result,
                        };
                        peer.transport.shutdown().await;
                        rejoin = peer.rejoin.take();
                        rejoin_password = peer.rejoin_password.take();
                        kept = peer.kept.take();
                        carried = peer.log.take();
                        match result {
                            Ok(()) => return,
                            Err(error) => error,
                        }
                    }
                };
                let again = retry.again(opened, &error);
                // Going back to voice is worth going first for.
                waits.urgent.send_replace(rejoin.is_some());
                waits.settle().await;
                match attempt.take() {
                    Some(token) => {
                        let outcome = if again {
                            Outcome::Retryable
                        } else {
                            Outcome::Terminal
                        };
                        Retries::finish(&mut cycle, &token, Instant::now(), outcome);
                    }
                    None if again => {
                        let offline = !network_online().await;
                        waits.offline.store(offline, std::sync::atomic::Ordering::Relaxed);
                        let begun = Retries::new(Instant::now(), offline);
                        cycle = Some(if retry.endless { begun.endless() } else { begun });
                    }
                    None => {}
                }
                // None once refused, or after the last allowed attempt.
                let Some(waiting) = cycle.as_mut() else {
                    break error;
                };
                if let Some(seconds) = error.held_back() {
                    waiting.not_before(Instant::now() + Duration::from_secs(seconds));
                }
                // Kept through later failed attempts, as 1.0.0 kept saying so.
                if let Error::Closing(message) = &error {
                    *waits.restarting.lock().unwrap_or_else(|p| p.into_inner()) =
                        Some(message.clone());
                }
                if let Some(carried) = carried.as_mut() {
                    carried.log.reconnecting(waiting.number());
                }
                if tx
                    .send(Some(Update::Reconnecting(waiting.number())))
                    .is_err()
                {
                    return;
                }
                // Waits for the next attempt, looking at the system's network
                // now and then: coming back online tries at once, going
                // offline waits longer and stops counting attempts.
                loop {
                    let due = waiting.deadline().unwrap_or_else(Instant::now);
                    *waits.next.lock().unwrap_or_else(|p| p.into_inner()) = Some(due);
                    tokio::select! {
                        biased;
                        _ = &mut stop=>return,
                        _ = tx.closed()=>return,
                        _ = waits.now.notified()=>break,
                        _ = tokio::time::sleep_until(due.into())=>break,
                        _ = tokio::time::sleep(NETWORK_CHECK)=>{
                            let offline = !network_online().await;
                            let was = waits.offline.swap(offline, std::sync::atomic::Ordering::Relaxed);
                            if was != offline {
                                waiting.set_offline(Instant::now(), offline);
                                if tx.send(Some(Update::Reconnecting(waiting.number()))).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
                *waits.next.lock().unwrap_or_else(|p| p.into_inner()) = None;
                attempt = waiting.begin(Instant::now(), true);
            };
            if let Some((log, saver)) = (carried.as_ref())
                .and_then(|c: &crate::moderation::Carried| Some((&c.log, c.saver.as_ref()?)))
            {
                saver.end(log);
            }
            // And before the last word.
            drop(listed);
            let _ = tx.send(Some(Update::Ended(error)));
        });
        Self(rx, job, commands, keys, retries)
    }
}

/// How often a reconnecting session looks at the system's network.
const NETWORK_CHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// `crate::network::online` off the async threads. An answer serves every
/// session that asks within a second: many wait at once without a network.
async fn network_online() -> bool {
    use std::time::Instant;
    static LAST: std::sync::Mutex<Option<(Instant, bool)>> = std::sync::Mutex::new(None);
    let last = *LAST.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, online)) = last.filter(|(at, _)| at.elapsed() < Duration::from_secs(1)) {
        return online;
    }
    let online = tokio::task::spawn_blocking(crate::network::online)
        .await
        .unwrap_or(true);
    *LAST.lock().unwrap_or_else(|p| p.into_inner()) = Some((Instant::now(), online));
    online
}

impl Error {
    /// The network or the server couldn't be reached at all. Unlike the
    /// other retryable failures, the server never answered.
    pub fn unreachable(&self) -> bool {
        use crate::account::Error as Account;
        matches!(
            self,
            Self::Transport
                | Self::Timeout
                | Self::Account(Account::Network)
                | Self::Discovery(Failure::Transport | Failure::Timeout)
        )
    }

    /// How long the website said to wait before asking it again, in seconds.
    fn held_back(&self) -> Option<u64> {
        use crate::account::Error as Account;
        match self {
            Self::Account(Account::TooMany(s) | Account::Limited(_, s)) => Some(*s),
            _ => None,
        }
    }

    /// What the person has to do before this server can be connected, when
    /// that is what stopped it.
    pub fn needs(&self) -> Option<Needs> {
        match self {
            Self::PasswordRequired
            | Self::WrongPassword
            | Self::InviteOver
            | Self::SavedPasswordOver => Some(Needs::Password),
            Self::Discovery(Failure::Untrusted(shown)) => Some(Needs::Trust(*shown)),
            Self::Discovery(Failure::Changed(shown)) => Some(Needs::Changed(*shown)),
            Self::Discovery(Failure::Identity(_)) | Self::Identity => Some(Needs::Identity),
            Self::Account(crate::account::Error::Expired) => Some(Needs::SignIn),
            _ => None,
        }
    }

    /// Whether a lost session may be reopened without asking the person:
    /// the network or the server went away. A refusal, a changed identity
    /// or removal by a moderator never is.
    pub fn retryable(&self) -> bool {
        use crate::account::Error as Account;
        matches!(
            self,
            Self::Transport
                | Self::Timeout
                | Self::Closing(_)
                | Self::Unavailable
                | Self::SlowDown
                | Self::Full
                // The website's limit on passes, which many servers coming
                // back together can meet.
                | Self::Account(Account::Network | Account::TooMany(_) | Account::Limited(..))
                | Self::Discovery(Failure::Transport | Failure::Timeout)
        )
    }
}

impl Connected {
    /// Transfer a registered connection to the read-only control loop.
    pub fn follow_channels(self) -> Feed {
        Feed::start(
            &tokio::runtime::Handle::current(),
            Run::alone(Retry::NEVER, None),
            {
                let mut peer = Some(self);
                move || std::future::ready(peer.take().ok_or(Error::Transport))
            },
        )
    }
}

/// Why a `closing` event ends the session.
pub(crate) fn closing(event: &serde_json::Value) -> Error {
    match event["kind"].as_str() {
        Some("bot_deleted") => Error::BotDeleted,
        Some("bot_token") => Error::BotTokenOver,
        _ => Error::Closing(crate::community::display(&event["reason"], 300)),
    }
}

pub(crate) fn apply_event(
    hello: &mut serde_json::Value,
    mut event: serde_json::Value,
) -> Result<bool, Error> {
    let (src, dst) = match event["event"].as_str() {
        Some("presence") => ("members", "members"),
        Some("channels") => ("channels", "channels"),
        Some("categories") => ("categories", "categories"),
        // The native server lists its own emoji after the device registers.
        Some("emojis") => ("emojis", "emojis"),
        Some("permissions") => ("permissions", "channelPermissions"),
        Some("overrides") => {
            let id = event["channelId"].as_str().ok_or(Error::Invalid)?;
            let entries = event["overrides"].as_array().ok_or(Error::Invalid)?;
            let mut merged = hello["overrides"]
                .as_array_mut()
                .map(std::mem::take)
                .unwrap_or_default();
            merged.retain(|item| item["channelId"] != id);
            merged.extend(entries.iter().cloned().map(|mut item| {
                if item.is_object() {
                    item["channelId"] = id.into();
                }
                item
            }));
            hello["overrides"] = merged.into();
            return Ok(true);
        }
        Some("webhooks") => {
            // One that doesn't say the port leaves it as it was; the device
            // and channels it carries are always taken.
            if event.get("integrationsPort").is_none()
                && let Some(port) = hello["webhooks"].get("integrationsPort").cloned()
            {
                event["integrationsPort"] = port;
            }
            hello["webhooks"] = event;
            return Ok(false);
        }
        // Sent before the reply to `device.register`, the whole list each time.
        Some("commands") => {
            hello["commands"] = event;
            return Ok(false);
        }
        Some("hello" | "kick" | "disconnect") => return Err(Error::Identity),
        Some(name) if !name.is_empty() && !name.starts_with("native.") => return Ok(false),
        _ => return Err(Error::Invalid),
    };
    hello[dst] = event.get_mut(src).ok_or(Error::Invalid)?.take();
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::Connections;
    use serde_json::{Value, json};

    #[test]
    fn the_emoji_list_sent_after_registration_joins_hello() {
        let mut hello = json!({"emojis": []});
        let event = json!({"event":"emojis","emojis":[{"id":"e1","name":"topkek"}]});
        assert_eq!(apply_event(&mut hello, event), Ok(true));
        assert_eq!(hello["emojis"], json!([{"id":"e1","name":"topkek"}]));
    }

    #[test]
    fn the_webhook_device_sent_before_registration_joins_hello() {
        let mut hello = json!({});
        let event = json!({"event":"webhooks","device":null,"channels":["c"]});
        assert_eq!(apply_event(&mut hello, event), Ok(false));
        assert_eq!(hello["webhooks"]["channels"], json!(["c"]));
    }

    #[test]
    fn a_webhooks_event_replaces_all_but_a_port_it_leaves_out() {
        let mut hello =
            json!({"webhooks":{"device":null,"channels":["a"],"integrationsPort":9989}});
        let mut tell = |event| {
            assert_eq!(apply_event(&mut hello, event), Ok(false));
            let now = &hello["webhooks"];
            (
                now["device"].clone(),
                now["channels"].clone(),
                now["integrationsPort"].clone(),
            )
        };
        let (device, other) = (json!({"deviceId":"one"}), json!({"deviceId":"two"}));
        assert_eq!(
            tell(json!({"event":"webhooks","device":device,"channels":["b"]})),
            (device, json!(["b"]), json!(9989))
        );
        // Off, and still off with the next event that doesn't say.
        for port in [json!(0), Value::Null] {
            tell(json!({"event":"webhooks","device":other,"channels":[],"integrationsPort":9989}));
            tell(json!({"event":"webhooks","device":other,"channels":[],"integrationsPort":port}));
            assert_eq!(
                tell(json!({"event":"webhooks","device":other,"channels":["c"]})),
                (other.clone(), json!(["c"]), port)
            );
        }
    }

    #[test]
    fn a_webhook_without_a_name_isnt_the_member_with_its_number() {
        let view = View {
            channels: Default::default(),
            members: std::sync::Arc::new(vec![Member {
                id: 7,
                username: "ana".into(),
                ..Default::default()
            }]),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Default::default(),
        };
        let mut message = crate::text::Message {
            author: "Builds".into(),
            author_id: 7,
            ..Default::default()
        };
        assert_eq!(view.message_author(&message), "ana");
        message.kind = crate::text::AuthorKind::Webhook;
        assert_eq!(view.message_author(&message), "Builds");
        assert_eq!(view.author_colour(message.kind, 7), None);
    }

    #[test]
    fn a_bot_is_a_member_with_its_kind() {
        let member = |id: u64, more: Value| {
            let mut m = json!({"id":id,"username":"Dice","devices":1,"muted":false,
                "deafened":false,"serverMuted":false,"away":false,"admin":false});
            if !more.is_null() {
                m["kind"] = more;
            }
            members(&json!([m])).unwrap()[0].kind
        };
        use crate::text::AuthorKind::{Bot, Person};
        assert_eq!(member(7, json!("bot")), Bot);
        // No person has such a number, whatever the server says.
        assert_eq!(member(1 << 52, Value::Null), Bot);
        for other in [Value::Null, json!("robot"), json!(5)] {
            assert_eq!(member(7, other), Person);
        }
        let mut hello = json!({});
        let event = json!({"event":"commands","bots":[]});
        assert_eq!(apply_event(&mut hello, event), Ok(false));
        assert_eq!(hello["commands"]["bots"], json!([]));
    }

    #[test]
    fn a_bot_signs_in_with_nothing_but_its_token() {
        let login = |pass, bot, password| {
            json!(Login {
                protocol: 2,
                pass,
                bot,
                password,
                invite: None,
                device_id: "d".into(),
            })
        };
        assert_eq!(
            login(None, Some("t"), None),
            json!({"protocol":2,"bot":"t","deviceId":"d"})
        );
        // A person's is as it always was.
        assert_eq!(
            login(Some("p"), None, Some(None)),
            json!({"protocol":2,"pass":"p","password":null,"deviceId":"d"})
        );
    }

    fn run(connections: &Connections, address: &str, retry: Retry) -> Run {
        Run {
            place: connections.place(Some(address)),
            retry,
            rejoin: None,
            urgent: Default::default(),
        }
    }

    fn start<L, F>(run: Run, login: L) -> Feed
    where
        L: FnMut() -> F + Send + 'static,
        F: Future<Output = Result<Connected, Error>> + Send + 'static,
    {
        Feed::start(&tokio::runtime::Handle::current(), run, login)
    }

    /// Whether a feed to `address` gets as far as signing in.
    async fn signs_in(connections: &Connections, address: &str) -> (Feed, bool) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut tx = Some(tx);
        let feed = start(run(connections, address, Retry::LOST), move || {
            let _ = tx.take().map(|tx| tx.send(()));
            std::future::pending()
        });
        let began = matches!(timeout(Duration::from_millis(50), rx).await, Ok(Ok(())));
        (feed, began)
    }

    #[tokio::test]
    async fn sessions_overlap_on_different_servers_and_never_on_one() {
        let all = Connections::default();
        let (home, began) = signs_in(&all, "home:9987").await;
        assert!(began);
        let (work, began) = signs_in(&all, "work:9987").await;
        assert!(began);
        // Another to the first waits for it, and given up never signs in.
        let (waiting, began) = signs_in(&all, "HOME:9987").await;
        assert!(!began);
        timeout(Duration::from_secs(1), waiting.disconnect())
            .await
            .unwrap()
            .unwrap();
        // Dropping the first gives its place to the next.
        drop(home);
        let (home, began) = signs_in(&all, "home:9987").await;
        assert!(began);
        drop((home, work));
    }

    #[tokio::test]
    async fn quitting_and_signing_out_end_every_session() {
        for quits in [true, false] {
            let all = Connections::default();
            let mut feeds = Vec::new();
            for address in ["home:1", "work:1", "home:1"] {
                feeds.push(start(run(&all, address, Retry::LOST), std::future::pending));
            }
            // One that waits to try again.
            feeds.push(start(run(&all, "off:1", Retry::BACKGROUND), || {
                std::future::ready(Err(Error::Transport))
            }));
            assert!(matches!(
                feeds[3].next().await,
                Some(Update::Reconnecting(1))
            ));
            if quits {
                all.shutdown(Duration::from_secs(1)).await;
            } else {
                assert!(all.end_all(Duration::from_secs(1)).await.is_some());
            }
            for feed in &mut feeds {
                let last = timeout(Duration::from_secs(1), feed.next()).await.unwrap();
                assert!(last.is_none());
            }
            // Its server is free again.
            assert!(all.alone("home:1", Duration::ZERO).await.is_some());
            assert_eq!(signs_in(&all, "home:1").await.1, !quits);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_background_connection_waits_out_what_passes_and_tells_what_it_needs() {
        use crate::account::{Error as Account, Limit};
        // Whatever may pass is tried again, long after 15 attempts.
        let mut left = 40;
        let mut feed = start(
            run(&Connections::default(), "home:1", Retry::BACKGROUND),
            move || {
                left -= 1;
                std::future::ready(Err(match left {
                    0 => Error::Discovery(Failure::Untrusted([7; 32])),
                    n if n % 3 == 0 => Error::Full,
                    n if n % 3 == 1 => Error::Closing(String::new()),
                    _ => Error::Discovery(Failure::Timeout),
                }))
            },
        );
        let error = loop {
            match feed.next().await {
                Some(Update::Reconnecting(_)) => {}
                Some(Update::Ended(error)) => break error,
                _ => panic!("an unexpected update"),
            }
        };
        assert_eq!(error.needs(), Some(Needs::Trust([7; 32])));
        for (error, needs) in [
            (Error::PasswordRequired, Some(Needs::Password)),
            (Error::WrongPassword, Some(Needs::Password)),
            (Error::InviteOver, Some(Needs::Password)),
            (Error::SavedPasswordOver, Some(Needs::Password)),
            (
                Error::Discovery(Failure::Changed([1; 32])),
                Some(Needs::Changed([1; 32])),
            ),
            (Error::Identity, Some(Needs::Identity)),
            (
                Error::Discovery(Failure::Identity(crate::IdentityError::ClaimedElsewhere)),
                Some(Needs::Identity),
            ),
            (Error::Account(Account::Expired), Some(Needs::SignIn)),
            (Error::Banned(String::new()), None),
            (Error::Kicked(String::new()), None),
            (Error::Replaced, None),
        ] {
            assert_eq!(error.needs(), needs, "{error:?}");
            // None of these is tried again: it ends at once, without asking.
            let again = error.clone();
            let mut feed = start(
                run(&Connections::default(), "home:1", Retry::BACKGROUND),
                move || std::future::ready(Err(again.clone())),
            );
            assert!(matches!(feed.next().await, Some(Update::Ended(e)) if e == error));
        }
        // The website's own wait is kept to.
        let limited = Error::Account(Account::Limited(Limit::Voice, 45));
        assert!(limited.retryable() && limited.held_back() == Some(45));
    }

    #[test]
    fn invalid_presence_and_repeated_hello_are_rejected() {
        let member = json!({"id":5,"username":"Sam","devices":1,"muted":false,"deafened":false,"serverMuted":false,"away":false,"admin":false});
        assert!(members(&json!([member, member])).is_err());
        assert!(members(&json!([{"username":"Sam"}])).is_err());
        let mut hello = json!({});
        assert!(apply_event(&mut hello, json!({"event":"hello"})).is_err());
        assert!(apply_event(&mut hello, json!({"event":"native.fake"})).is_err());
        assert!(apply_event(&mut hello, json!({"event":"presence","members":[member]})).unwrap());
        assert_eq!(members(&hello["members"]).unwrap()[0].id, 5);
    }

    #[tokio::test]
    async fn only_a_lost_session_is_reopened() {
        for (error, again) in [
            (Error::Transport, true),
            (Error::Closing(String::new()), true),
            (Error::Left, false),
            (Error::TooManyDevices(String::new()), false),
            (Error::Timeout, true),
            (Error::Kicked("spam".into()), false),
            (Error::Banned("spam".into()), false),
            (Error::Replaced, false),
            (Error::Identity, false),
            (Error::WrongPassword, false),
            (Error::SlowDown, true),
            (Error::BadToken, false),
            (Error::BotDeleted, false),
            (Error::BotTokenOver, false),
            (Error::Discovery(Failure::Changed([0; 32])), false),
        ] {
            assert_eq!(error.retryable(), again, "{error:?}");
        }
        // A first connection that fails is reported at once, never retried.
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let seen = calls.clone();
        let mut feed = Feed::start(
            &tokio::runtime::Handle::current(),
            Run::alone(Retry::LOST, None),
            move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                std::future::ready(Err(Error::Transport))
            },
        );
        assert!(matches!(
            feed.next().await,
            Some(Update::Ended(Error::Transport))
        ));
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn a_launch_keeps_trying_an_unreachable_server_but_not_a_refusal() {
        for (first, retried) in [
            (Error::Transport, true),
            (Error::Account(crate::account::Error::Network), true),
            (Error::Discovery(Failure::Timeout), true),
            (Error::WrongPassword, false),
            (Error::Banned(String::new()), false),
            (Error::Full, false),
            (Error::Discovery(Failure::Changed([0; 32])), false),
        ] {
            let calls = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
            let seen = calls.clone();
            let error = first.clone();
            let mut feed = Feed::start(
                &tokio::runtime::Handle::current(),
                Run::alone(Retry::UNREACHABLE, None),
                move || {
                    // Then the server answers, with a refusal.
                    let n = seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    std::future::ready(Err(if n == 0 {
                        error.clone()
                    } else {
                        Error::Banned("spam".into())
                    }))
                },
            );
            if retried {
                assert!(
                    matches!(feed.next().await, Some(Update::Reconnecting(1))),
                    "{first:?}"
                );
                feed.remote().retry_now();
                assert!(matches!(
                    feed.next().await,
                    Some(Update::Ended(Error::Banned(_)))
                ));
                assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
            } else {
                assert!(
                    matches!(feed.next().await, Some(Update::Ended(e)) if e == first),
                    "{first:?}"
                );
                assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
            }
        }
    }
}

#[test]
fn release_survives_a_full_command_queue() {
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let keys = Keys::default();
    let mut held = keys.held();
    let remote = Remote(tx, keys, Default::default());
    assert!(remote.try_voice(crate::voice::Command::Leave));
    assert!(!remote.try_voice(crate::voice::Command::Leave));
    assert_eq!(remote.0.capacity(), 0);
    remote.push_to_talk(Some(true));
    assert_eq!(*held.talk.borrow_and_update(), Some(true));
    remote.push_to_talk(Some(false));
    assert_eq!(*held.talk.borrow_and_update(), Some(false));
    remote.push_to_talk(Some(true));
    remote.push_to_talk(None);
    assert_eq!(*held.talk.borrow_and_update(), None);
    remote.whisper(vec!["a".into()]);
    remote.whisper(Vec::new());
    assert!(held.whisper.borrow_and_update().is_empty());
    for (set, seen) in [
        (Remote::priority as fn(&Remote, bool), &mut held.priority),
        (Remote::push_mute, &mut held.push_mute),
    ] {
        for down in [true, false] {
            set(&remote, down);
            assert!(seen.has_changed().unwrap());
            assert_eq!(*seen.borrow_and_update(), down);
        }
    }
}
