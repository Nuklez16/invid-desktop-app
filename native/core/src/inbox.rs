//! Direct messages and friends on Invid.au, through the fixed website origin
//! the account signs in to. Shapes follow the 1.0 app's API client.
//!
//! Ids, counts, times and message text are validated before displaying a
//! reply. Attachment metadata and avatars can fall back to placeholders.
//! Message text is plain text.
mod live;
mod photos;
mod voice_notes;
mod wire;
pub use crate::account::Limit;
pub use live::{Live, LiveHandle, Update as LiveUpdate};
pub use photos::{MAX_PHOTOS, Photo, PhotoKind};
pub use voice_notes::{MAX_BYTES as MAX_VOICE_NOTE_BYTES, VoiceNote};

use crate::{
    account::{Api, Error as AccountError, Site, User},
    migration::NativeProfile,
};
use hyper::Method;
use serde_json::{Map, Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};

/// Rows asked for in one page, as the 1.0 app does.
pub const PAGE_SIZE: usize = 50;
/// The most rows accepted in one page.
const MAX_PAGE: usize = 100;
/// The most conversation pages one list poll fetches.
pub const MAX_PAGES: u32 = 20;
/// The longest message that can be sent (the 1.0 composer's limit).
pub const MAX_SEND: usize = 4000;
/// The longest message text accepted from the website, in characters.
const MAX_TEXT: usize = 10_000;
const MAX_NAME: usize = 200;
const MAX_PEOPLE: usize = 256;
const MAX_FRIENDS: usize = 5000;
const MAX_REQUESTS: usize = 500;
const MAX_REACTIONS: usize = 32;
const MAX_REACTORS: usize = 1000;
const MAX_MEDIA: usize = 10;
const MAX_ID: u64 = 9_007_199_254_740_991;
const SITE: &str = "https://invid.au";

/// How often each view is refreshed, matching the 1.0 app.
pub const LIST_EVERY: Duration = Duration::from_secs(15);
pub const THREAD_EVERY: Duration = Duration::from_secs(5);
/// How often the list, the open conversation and the unread counts are
/// asked for while the live connection is up. It says when any of them
/// changes, so this only catches what it might have missed.
pub const LIVE_EVERY: Duration = Duration::from_secs(60);

/// The gap between a view's refreshes: its own while the live connection is
/// down, and `LIVE_EVERY` (if that is longer) while it is up.
pub fn refresh_every(own: Duration, live: bool) -> Duration {
    if live { own.max(LIVE_EVERY) } else { own }
}
pub const PEOPLE_EVERY: Duration = Duration::from_secs(60);
/// The longest wait between attempts after repeated failures.
pub const MAX_BACKOFF: Duration = Duration::from_secs(300);
/// Reactions offered when the website does not list its own.
pub const DEFAULT_REACTIONS: [&str; 3] = ["👍", "🔥", "💀"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Gone,
    /// Nobody is signed in, the sign-in expired, or the account signed out.
    SignedOut,
    Network,
    /// The website's answer was malformed or out of bounds.
    Invalid,
    /// Refused here before anything was sent: empty, too long or malformed.
    Rejected,
    Storage,
    Cancelled,
    /// The website's rate limit: nothing is sent for this many seconds.
    TooMany(u64),
    /// The website's limit for one kind of request, such as uploads: only
    /// that kind waits this many seconds.
    Limited(Limit, u64),
}

impl Error {
    /// How long the website said to wait, when this is one of its limits.
    pub fn wait(self) -> Option<Duration> {
        match self {
            Self::TooMany(seconds) | Self::Limited(_, seconds) => {
                Some(Duration::from_secs(seconds))
            }
            _ => None,
        }
    }
}

impl From<AccountError> for Error {
    fn from(error: AccountError) -> Self {
        match error {
            AccountError::TooMany(seconds) => Self::TooMany(seconds),
            AccountError::Limited(limit, seconds) => Self::Limited(limit, seconds),
            AccountError::Expired | AccountError::Refused => Self::SignedOut,
            AccountError::Invalid => Self::Invalid,
            AccountError::Storage => Self::Storage,
            AccountError::Cancelled => Self::Cancelled,
            _ => Self::Network,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Unread,
    Groups,
    Archived,
}
impl Filter {
    fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Unread => "unread",
            Self::Groups => "groups",
            Self::Archived => "archived",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Online,
    Idle,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Direct,
    Group,
    /// The website sends null for a conversation it has not classified.
    Unknown,
}

/// Changes to a conversation's place in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Pin(bool),
    Mute(bool),
    Archive(bool),
}
impl Change {
    fn action(self) -> &'static str {
        match self {
            Self::Pin(true) => "pin",
            Self::Pin(false) => "unpin",
            Self::Mute(true) => "mute",
            Self::Mute(false) => "unmute",
            Self::Archive(true) => "archive",
            Self::Archive(false) => "unarchive",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub id: u64,
    pub username: String,
    /// A path under the website's avatar folder; None for the default picture.
    pub avatar: Option<String>,
    pub presence: Option<Presence>,
    /// The website's own wording, such as "2 hours ago".
    pub last_seen: Option<String>,
    pub is_me: bool,
    pub owner: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conversation {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub last_message: Option<String>,
    /// Seconds since the Unix epoch.
    pub last_message_at: Option<i64>,
    pub last_message_id: Option<u64>,
    pub last_system: bool,
    pub last_sender_id: Option<u64>,
    pub last_sender: Option<String>,
    pub unread: u32,
    pub presence: Option<Presence>,
    pub pinned: bool,
    pub muted: bool,
    pub archived: bool,
    pub mention: bool,
    pub participants: Vec<Person>,
    pub primary: Option<Person>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    File,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Media {
    /// Validated website path for an inline photo.
    pub path: Option<String>,
    pub attachment_id: Option<u64>,
    pub kind: MediaKind,
    /// A voice note's signed link (a website path or its file storage);
    /// absent until the website has checked the file.
    pub url: Option<String>,
    /// A voice note's length as the sender's app measured it.
    pub duration_ms: Option<u32>,
    /// A voice note's loudness in up to 64 bars of 0 to 100.
    pub waveform: Vec<u8>,
}

// The path can carry a signed query string.
impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media")
            .field("attachment_id", &self.attachment_id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub count: u32,
    pub users: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub id: u64,
    pub sender: Option<String>,
    pub preview: String,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: u64,
    /// Plain text. Never interpreted as markup.
    pub text: String,
    pub deleted: bool,
    pub edited_at: Option<i64>,
    pub media: Vec<Media>,
    pub sender_id: Option<u64>,
    pub sender: Option<String>,
    /// The sender's picture as a path under `/uploads/avatars/`; None for the default.
    pub sender_avatar: Option<String>,
    pub created_at: i64,
    pub system: bool,
    pub client_msg_id: Option<String>,
    pub reactions: Vec<Reaction>,
    pub reply_to: Option<Reply>,
    /// Attachments the website is still processing ("Attachment processing").
    pub pending_attachments: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub participants: Vec<Person>,
    /// Oldest first.
    pub messages: Vec<Message>,
    pub has_more: bool,
    /// Each participant's last read message.
    pub read_cursors: Vec<(u64, Option<u64>)>,
    pub archived: bool,
    pub pinned: bool,
    pub muted: bool,
    pub owner: bool,
    pub blocked_either: bool,
    pub blocked_by_me: bool,
    pub account_deleted: bool,
    pub previous_read: Option<u64>,
    pub reactions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub person: Person,
    /// The website's own wording, such as "2 days ago".
    pub sent: String,
    pub notification_id: Option<u64>,
}

/// Unread counts from the website for the title bar and taskbar badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub messages: u32,
    pub notifications: u32,
}

/// One row of the website's notifications panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub id: u64,
    pub unread: bool,
    /// Seconds since the Unix epoch; None when the website's time is unreadable.
    pub created_at: Option<i64>,
    /// A Material Symbols name; None shows "notifications".
    pub icon: Option<String>,
    /// Plain text; None shows "You have a new notification."
    pub text: Option<String>,
    /// A path on https://invid.au to open when the row is chosen.
    pub link: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct People {
    pub friends: Vec<Person>,
    pub requests: Vec<Request>,
}

// ---- Reading the website's answers ------------------------------------------------

fn bidi(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Text within `max` characters. A line has no control characters at all;
/// a message may also hold line breaks and tabs.
fn clean(text: &str, max: usize, multiline: bool) -> bool {
    text.chars().count() <= max
        && text
            .chars()
            .all(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\r' | '\t')))
}

fn username(text: &str) -> bool {
    (1..=32).contains(&text.len())
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
}

fn conversation_id(text: &str) -> bool {
    (1..=128).contains(&text.len())
        && text
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-:".contains(&c))
}

fn emoji(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .chars()
            .all(|c| !c.is_control() && !c.is_whitespace() && !c.is_ascii() && !bidi(c))
}

/// Seconds since the Unix epoch for `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`.
pub fn timestamp(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    if !(20..=35).contains(&b.len()) {
        return None;
    }
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let s = text.get(r)?;
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())?
    };
    if b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') || b[13] != b':' {
        return None;
    }
    if b[16] != b':' {
        return None;
    }
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    let mut rest = &text[19..];
    if let Some(frac) = rest.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) {
            return None;
        }
        rest = &frac[digits..];
    }
    let offset = match rest.as_bytes() {
        [b'Z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            if !rest[1..3]
                .bytes()
                .chain(rest[4..6].bytes())
                .all(|c| c.is_ascii_digit())
            {
                return None;
            }
            let h: i64 = rest[1..3].parse().ok()?;
            let m: i64 = rest[4..6].parse().ok()?;
            if h > 23 || m > 59 {
                return None;
            }
            let o = h * 3600 + m * 60;
            if *sign == b'+' { o } else { -o }
        }
        _ => return None,
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1970..=9999).contains(&y)
        || !(1..=12).contains(&mo)
        || d < 1
        || d > days_in[mo as usize - 1]
        || h > 23
        || mi > 59
        || s > 60
    {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let (yy, m) = if mo <= 2 {
        (y - 1, mo + 9)
    } else {
        (y, mo - 3)
    };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * m + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + s - offset)
}

struct Obj<'a>(&'a Map<String, Value>);

fn obj(value: &Value) -> Result<Obj<'_>, Error> {
    value.as_object().map(Obj).ok_or(Error::Invalid)
}

impl<'a> Obj<'a> {
    /// A field that is absent or null.
    fn none(&self, key: &str) -> bool {
        self.0.get(key).is_none_or(Value::is_null)
    }
    fn get(&self, key: &str) -> Result<&'a Value, Error> {
        self.0.get(key).ok_or(Error::Invalid)
    }
    fn id(&self, key: &str) -> Result<u64, Error> {
        self.get(key)?
            .as_u64()
            .filter(|n| (1..=MAX_ID).contains(n))
            .ok_or(Error::Invalid)
    }
    fn opt_id(&self, key: &str) -> Result<Option<u64>, Error> {
        if self.none(key) {
            return Ok(None);
        }
        self.id(key).map(Some)
    }
    fn count(&self, key: &str, max: u64) -> Result<u32, Error> {
        self.get(key)?
            .as_u64()
            .filter(|n| *n <= max)
            .map(|n| n as u32)
            .ok_or(Error::Invalid)
    }
    fn flag(&self, key: &str) -> Result<bool, Error> {
        self.get(key)?.as_bool().ok_or(Error::Invalid)
    }
    fn opt_flag(&self, key: &str) -> Result<bool, Error> {
        if self.none(key) {
            return Ok(false);
        }
        self.flag(key)
    }
    fn text(&self, key: &str, max: usize, multiline: bool) -> Result<String, Error> {
        self.get(key)?
            .as_str()
            .filter(|s| clean(s, max, multiline))
            .map(str::to_owned)
            .ok_or(Error::Invalid)
    }
    fn opt_text(&self, key: &str, max: usize, multiline: bool) -> Result<Option<String>, Error> {
        if self.none(key) {
            return Ok(None);
        }
        self.text(key, max, multiline).map(Some)
    }
    fn name(&self, key: &str) -> Result<String, Error> {
        let name = self.text(key, MAX_NAME, false)?;
        if name.chars().any(bidi) {
            return Err(Error::Invalid);
        }
        Ok(name)
    }
    fn username(&self, key: &str) -> Result<String, Error> {
        let name = self.get(key)?.as_str().ok_or(Error::Invalid)?;
        username(name)
            .then(|| name.to_owned())
            .ok_or(Error::Invalid)
    }
    fn opt_username(&self, key: &str) -> Result<Option<String>, Error> {
        if self.none(key) {
            return Ok(None);
        }
        self.username(key).map(Some)
    }
    fn time(&self, key: &str) -> Result<i64, Error> {
        self.get(key)?
            .as_str()
            .and_then(timestamp)
            .ok_or(Error::Invalid)
    }
    fn opt_time(&self, key: &str) -> Result<Option<i64>, Error> {
        if self.none(key) {
            return Ok(None);
        }
        self.time(key).map(Some)
    }
    fn list(&self, key: &str, max: usize) -> Result<&'a Vec<Value>, Error> {
        self.get(key)?
            .as_array()
            .filter(|a| a.len() <= max)
            .ok_or(Error::Invalid)
    }
    fn opt_list(&self, key: &str, max: usize) -> Result<&'a [Value], Error> {
        if self.none(key) {
            return Ok(&[]);
        }
        self.list(key, max).map(Vec::as_slice)
    }
    fn presence(&self, key: &str) -> Result<Option<Presence>, Error> {
        if self.none(key) {
            return Ok(None);
        }
        match self.get(key)?.as_str() {
            Some("online") => Ok(Some(Presence::Online)),
            Some("idle") => Ok(Some(Presence::Idle)),
            Some("offline") => Ok(Some(Presence::Offline)),
            _ => Err(Error::Invalid),
        }
    }
    fn kind(&self, key: &str) -> Result<Kind, Error> {
        match self.get(key)? {
            Value::Null => Ok(Kind::Unknown),
            Value::String(s) if s == "direct" => Ok(Kind::Direct),
            Value::String(s) if s == "group" => Ok(Kind::Group),
            _ => Err(Error::Invalid),
        }
    }
    /// "user" or "system"; absent means a person's message.
    fn system(&self, key: &str) -> Result<bool, Error> {
        if self.none(key) {
            return Ok(false);
        }
        match self.get(key)?.as_str() {
            Some("user") => Ok(false),
            Some("system") => Ok(true),
            _ => Err(Error::Invalid),
        }
    }
    fn conversation_id(&self, key: &str) -> Result<String, Error> {
        let id = self.get(key)?.as_str().ok_or(Error::Invalid)?;
        conversation_id(id)
            .then(|| id.to_owned())
            .ok_or(Error::Invalid)
    }
}

/// A profile picture on the website, as a path. Anything elsewhere, the
/// default picture and any odd value show the default picture: presentation
/// only, so it never refuses the row.
fn avatar(o: &Obj, key: &str) -> Result<Option<String>, Error> {
    Ok(o.0
        .get(key)
        .and_then(Value::as_str)
        .and_then(crate::avatars::avatar_path))
}

fn person(value: &Value, avatar_key: &str) -> Result<Person, Error> {
    let o = obj(value)?;
    Ok(Person {
        id: o.id("id")?,
        username: o.username("username")?,
        avatar: avatar(&o, avatar_key)?,
        presence: o.presence("presence")?,
        last_seen: o.opt_text("lastSeen", 64, false)?,
        is_me: o.opt_flag("isCurrentUser")?,
        owner: o.opt_flag("isOwner")?,
    })
}

fn people(list: &[Value], avatar_key: &str) -> Result<Vec<Person>, Error> {
    list.iter().map(|p| person(p, avatar_key)).collect()
}

pub(crate) fn conversation(value: &Value) -> Result<Conversation, Error> {
    let o = obj(value)?;
    Ok(Conversation {
        id: o.conversation_id("conversationId")?,
        name: o.name("conversationName")?,
        kind: o.kind("conversationType")?,
        last_message: o.opt_text("lastMessage", MAX_TEXT, true)?,
        last_message_at: o.opt_time("lastMessageAt")?,
        last_message_id: o.opt_id("lastMessageId")?,
        last_system: o.system("lastMessageType")?,
        last_sender_id: o.opt_id("lastSenderId")?,
        last_sender: o.opt_username("lastSenderUsername")?,
        unread: o.count("unreadCount", 1_000_000)?,
        presence: o.presence("presence")?,
        pinned: o.flag("isPinned")?,
        muted: o.flag("isMuted")?,
        archived: o.flag("isArchived")?,
        mention: o.flag("hasMention")?,
        participants: people(o.list("participants", MAX_PEOPLE)?, "avatar")?,
        primary: if o.none("primaryParticipant") {
            None
        } else {
            Some(person(o.get("primaryParticipant")?, "avatar")?)
        },
    })
}

fn media(value: &Value) -> Media {
    let kind = match value.get("type").and_then(Value::as_str) {
        Some("image") => MediaKind::Image,
        Some("video") => MediaKind::Video,
        Some("audio") => MediaKind::Audio,
        _ => MediaKind::File,
    };
    // Videos and other files open on the website. Their URL does not need
    // to be a route the desktop can use to fetch photos.
    let path = if kind == MediaKind::Image {
        value
            .get("url")
            .and_then(Value::as_str)
            .and_then(photos::media_path)
            .map(str::to_owned)
    } else {
        None
    };
    Media {
        path,
        attachment_id: value
            .get("attachmentId")
            .and_then(Value::as_u64)
            .filter(|id| (1..=MAX_ID).contains(id)),
        kind,
        url: (kind == MediaKind::Audio)
            .then(|| value.get("url").and_then(Value::as_str))
            .flatten()
            .filter(|url| voice_notes::fetchable(url))
            .map(str::to_owned),
        duration_ms: (kind == MediaKind::Audio)
            .then(|| value.get("durationSeconds").and_then(Value::as_f64))
            .flatten()
            .filter(|s| s.is_finite() && *s > 0.)
            .map(|s| (s.min(3600.) * 1000.) as u32),
        waveform: (kind == MediaKind::Audio)
            .then(|| value.get("waveform").and_then(Value::as_array))
            .flatten()
            // `isWaveform`: 1 to 64 whole numbers of 0 to 100, else none.
            .filter(|bars| (1..=64).contains(&bars.len()))
            .and_then(|bars| {
                bars.iter()
                    .map(|v| v.as_u64().filter(|v| *v <= 100).map(|v| v as u8))
                    .collect::<Option<Vec<u8>>>()
            })
            .unwrap_or_default(),
    }
}

pub(crate) fn reactions(value: &Value) -> Result<Vec<Reaction>, Error> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let map = value
        .as_object()
        .filter(|m| m.len() <= MAX_REACTIONS)
        .ok_or(Error::Invalid)?;
    let mut out = Vec::with_capacity(map.len());
    for (key, entry) in map {
        if !emoji(key) {
            return Err(Error::Invalid);
        }
        let o = obj(entry)?;
        let users = o
            .list("userIds", MAX_REACTORS)?
            .iter()
            .map(|u| u.as_u64().filter(|n| (1..=MAX_ID).contains(n)))
            .collect::<Option<Vec<_>>>()
            .ok_or(Error::Invalid)?;
        let count = o.count("count", 1_000_000)?;
        if count == 0 || (count as usize) < users.len() {
            return Err(Error::Invalid);
        }
        out.push(Reaction {
            emoji: key.clone(),
            count,
            users,
        });
    }
    Ok(out)
}

pub(crate) fn message(value: &Value) -> Result<Message, Error> {
    let o = obj(value)?;
    let deleted = o.opt_flag("deleted")?;
    let reply_to = if o.none("replyTo") {
        None
    } else {
        let r = obj(o.get("replyTo")?)?;
        Some(Reply {
            id: r.id("id")?,
            sender: r.opt_username("senderUsername")?,
            preview: r.text("preview", 500, true)?,
            deleted: r.opt_flag("deleted")?,
        })
    };
    let client_msg_id = o.opt_text("clientMsgId", 128, false)?;
    if client_msg_id
        .as_ref()
        .is_some_and(|c| !c.bytes().all(|b| b.is_ascii_graphic()))
    {
        return Err(Error::Invalid);
    }
    let system = o.system("type")?;
    let sender_id = o.opt_id("senderId")?;
    if !system && !deleted && sender_id.is_none() {
        return Err(Error::Invalid);
    }
    Ok(Message {
        id: o.id("id")?,
        text: o.text("message", MAX_TEXT, true)?,
        deleted,
        edited_at: o.opt_time("editedAt")?,
        media: o.opt_list("media", MAX_MEDIA)?.iter().map(media).collect(),
        sender_id,
        sender: o.opt_username("senderUsername")?,
        // Presentation only: an odd picture shows the default.
        sender_avatar: o
            .0
            .get("senderAvatar")
            .and_then(Value::as_str)
            .and_then(crate::avatars::avatar_path),
        created_at: o.time("createdAt")?,
        system,
        client_msg_id,
        reactions: reactions(o.0.get("reactions").unwrap_or(&Value::Null))?,
        reply_to,
        pending_attachments: o
            .0
            .get("pendingAttachments")
            .and_then(Value::as_array)
            .map_or(0, |list| list.len().min(MAX_MEDIA) as u32),
    })
}

pub(crate) fn thread(value: &Value) -> Result<Thread, Error> {
    let o = obj(value)?;
    let messages: Vec<Message> = o
        .list("messages", MAX_PAGE)?
        .iter()
        .map(message)
        .collect::<Result<_, _>>()?;
    if messages.windows(2).any(|w| w[0].id >= w[1].id) {
        return Err(Error::Invalid);
    }
    let cursors = o
        .get("readCursors")?
        .as_object()
        .filter(|m| m.len() <= MAX_PEOPLE)
        .ok_or(Error::Invalid)?;
    let mut read_cursors = Vec::with_capacity(cursors.len());
    for (user, at) in cursors {
        let user = user
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=MAX_ID).contains(n))
            .ok_or(Error::Invalid)?;
        let at = match at {
            Value::Null => None,
            v => Some(v.as_u64().filter(|n| *n <= MAX_ID).ok_or(Error::Invalid)?),
        };
        read_cursors.push((user, at));
    }
    let reactions = match o.0.get("capabilities") {
        None | Some(Value::Null) => None,
        Some(c) => {
            let c = obj(c)?;
            if c.none("reactionSet") {
                None
            } else {
                Some(
                    c.list("reactionSet", MAX_REACTIONS)?
                        .iter()
                        .map(|e| e.as_str().filter(|e| emoji(e)).map(str::to_owned))
                        .collect::<Option<Vec<_>>>()
                        .ok_or(Error::Invalid)?,
                )
            }
        }
    }
    .unwrap_or_else(|| DEFAULT_REACTIONS.map(str::to_owned).to_vec());
    Ok(Thread {
        id: o.conversation_id("conversationId")?,
        name: o.name("conversationName")?,
        kind: o.kind("conversationType")?,
        participants: people(o.list("participants", MAX_PEOPLE)?, "avatar")?,
        messages,
        has_more: o.flag("hasMore")?,
        read_cursors,
        archived: o.flag("isArchived")?,
        pinned: o.flag("isPinned")?,
        muted: o.flag("isMuted")?,
        owner: o.flag("isOwner")?,
        blocked_either: o.flag("blockedEither")?,
        blocked_by_me: o.flag("blockedByMe")?,
        account_deleted: o.flag("accountDeleted")?,
        previous_read: o.opt_id("previousReadMessageId")?,
        reactions,
    })
}

// ---- Requests --------------------------------------------------------------------

/// An authenticated request to the website's `/mobile` API.
pub(crate) trait Client: Sync {
    fn request(
        &self,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> impl Future<Output = Result<Value, AccountError>> + Send;
}

/// The signed-in account. A request the website refuses with 401 is sent
/// once more after the access token is refreshed (see `authorised`).
#[derive(Clone)]
pub(crate) struct Signed<A> {
    profile: Arc<NativeProfile>,
    user: u64,
    api: A,
}

impl<A: Api + Send> Client for Signed<A> {
    async fn request(
        &self,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> Result<Value, AccountError> {
        self.profile
            .authorised(&self.api, self.user, method, path, body)
            .await
    }
}

async fn heartbeat(client: &impl Client, active: bool) -> Result<(), Error> {
    client
        .request(
            Method::POST,
            "/presence/heartbeat".into(),
            Some(json!({"active": active})),
        )
        .await?;
    Ok(())
}

/// Percent-encoding for a query value.
pub(crate) fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn thread_path(id: &str) -> Result<String, Error> {
    if !conversation_id(id) {
        return Err(Error::Rejected);
    }
    Ok(format!("/messages/conversations/{id}"))
}

fn message_id(id: u64) -> Result<u64, Error> {
    (1..=MAX_ID)
        .contains(&id)
        .then_some(id)
        .ok_or(Error::Rejected)
}

/// Text a person typed, trimmed of surrounding blank lines and spaces.
fn outgoing(text: &str) -> Result<&str, Error> {
    let text = text.trim();
    if text.is_empty() || !clean(text, MAX_SEND, true) {
        return Err(Error::Rejected);
    }
    Ok(text)
}

/// Ties a message drawn before the website has it to the saved copy.
pub fn client_msg_id() -> String {
    use aws_lc_rs::rand::{SecureRandom, SystemRandom};
    let mut random = [0u8; 8];
    let _ = SystemRandom::new().fill(&mut random);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let hex: String = random.iter().map(|b| format!("{b:02x}")).collect();
    format!("desktop-{millis}-{hex}")
}

async fn ack(
    c: &impl Client,
    method: Method,
    path: String,
    body: Option<Value>,
) -> Result<(), Error> {
    let reply = c.request(method, path, body).await?;
    if reply.is_null() || reply.is_object() {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}

pub(crate) async fn conversations(
    c: &impl Client,
    filter: Filter,
    query: &str,
    page: u32,
) -> Result<Page<Conversation>, Error> {
    if page == 0 || page > MAX_PAGES || query.chars().count() > 100 {
        return Err(Error::Rejected);
    }
    let mut path = format!(
        "/messages/conversations?filter={}&page={page}&pageSize={PAGE_SIZE}",
        filter.name()
    );
    let query = query.trim();
    if !query.is_empty() {
        path.push_str(&format!("&q={}", encode(query)));
    }
    let reply = c.request(Method::GET, path, None).await?;
    let o = obj(&reply)?;
    let items: Vec<Conversation> = o
        .list("conversations", MAX_PAGE)?
        .iter()
        .map(conversation)
        .collect::<Result<_, _>>()?;
    let mut seen = std::collections::HashSet::new();
    if !items.iter().all(|c| seen.insert(c.id.as_str())) {
        return Err(Error::Invalid);
    }
    Ok(Page {
        items,
        has_more: o.flag("hasMore")?,
    })
}

/// How often a list of more than one page is read whole again.
pub const FULL_LIST_EVERY: Duration = Duration::from_secs(300);

/// The list as last read whole, and when.
pub struct KnownList {
    pages: u32,
    read_at: std::time::Instant,
    page: Page<Conversation>,
}

/// The first page read again, ahead of the rest of what was known: rows on
/// it replace their old copies, which keep their place otherwise.
pub(crate) fn merge_first_page(
    first: Page<Conversation>,
    known: &Page<Conversation>,
) -> Page<Conversation> {
    let mut items = first.items;
    for row in &known.items {
        if !items.iter().any(|x| x.id == row.id) {
            items.push(row.clone());
        }
    }
    Page {
        items,
        has_more: known.has_more,
    }
}

/// What the list poll shows: every page shown when nothing is known yet or
/// it was read whole over `FULL_LIST_EVERY` ago, else the first page again
/// merged into what is known. One page is always read whole.
async fn refreshed_pages(
    c: &impl Client,
    filter: Filter,
    query: &str,
    pages: u32,
    known: &std::sync::Mutex<Option<KnownList>>,
) -> Result<Page<Conversation>, Error> {
    let fresh = {
        let known = known.lock().unwrap_or_else(|p| p.into_inner());
        known.as_ref().and_then(|k| {
            (pages > 1 && k.pages == pages && k.read_at.elapsed() < FULL_LIST_EVERY)
                .then(|| k.page.clone())
        })
    };
    match fresh {
        Some(old) => {
            let first = conversations(c, filter, query, 1).await?;
            let merged = merge_first_page(first, &old);
            if let Some(k) = known.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
                k.page = merged.clone();
            }
            Ok(merged)
        }
        None => {
            let page = conversation_pages(c, filter, query, pages).await?;
            *known.lock().unwrap_or_else(|p| p.into_inner()) = Some(KnownList {
                pages,
                read_at: std::time::Instant::now(),
                page: page.clone(),
            });
            Ok(page)
        }
    }
}

/// The first `pages` pages, as one list: what the list poll shows.
pub(crate) async fn conversation_pages(
    c: &impl Client,
    filter: Filter,
    query: &str,
    pages: u32,
) -> Result<Page<Conversation>, Error> {
    let mut all = Page {
        items: Vec::new(),
        has_more: false,
    };
    for page in 1..=pages.clamp(1, MAX_PAGES) {
        let next = conversations(c, filter, query, page).await?;
        // A row that moved between pages while they were read shows once.
        for item in next.items {
            if !all.items.iter().any(|x: &Conversation| x.id == item.id) {
                all.items.push(item);
            }
        }
        all.has_more = next.has_more;
        if !next.has_more {
            break;
        }
    }
    Ok(all)
}

/// The newest messages, or those before `before`. Opening the newest page
/// marks the conversation read when `mark_read` is set; an older page never does.
pub(crate) async fn open_thread(
    c: &impl Client,
    id: &str,
    before: Option<u64>,
    mark_read: bool,
) -> Result<Thread, Error> {
    let mut path = format!("{}?pageSize={PAGE_SIZE}", thread_path(id)?);
    if let Some(before) = before {
        path.push_str(&format!("&beforeMessageId={}", message_id(before)?));
    }
    if before.is_some() || !mark_read {
        path.push_str("&markRead=false");
    }
    let reply = c
        .request(Method::GET, path, None)
        .await
        .map_err(|e| match e {
            AccountError::Inaccessible => Error::Gone,
            other => Error::from(other),
        })?;
    let thread = thread(&reply)?;
    if thread.id != id || before.is_some_and(|b| thread.messages.last().is_some_and(|m| m.id >= b))
    {
        return Err(Error::Invalid);
    }
    Ok(thread)
}

/// Read up to `up_to`, the newest message shown, so one that arrived since
/// stays unread. Without it the whole conversation is marked read.
pub(crate) async fn mark_read(c: &impl Client, id: &str, up_to: Option<u64>) -> Result<(), Error> {
    let body = up_to
        .map(message_id)
        .transpose()?
        .map(|n| json!({ "up_to_message_id": n }));
    ack(
        c,
        Method::POST,
        format!("{}/mark-read", thread_path(id)?),
        body,
    )
    .await
}

pub(crate) async fn send(
    c: &impl Client,
    id: &str,
    text: &str,
    reply_to: Option<u64>,
    client_id: &str,
) -> Result<Message, Error> {
    send_with_media(c, id, text, reply_to, client_id, &[]).await
}

async fn send_with_media(
    c: &impl Client,
    id: &str,
    text: &str,
    reply_to: Option<u64>,
    client_id: &str,
    media_urls: &[String],
) -> Result<Message, Error> {
    let text = if text.trim().is_empty() && !media_urls.is_empty() {
        ""
    } else {
        outgoing(text)?
    };
    thread_path(id)?;
    let mut body = json!({"conversationId": id, "message": text, "mediaUrls": media_urls, "clientMsgId": client_id});
    if let Some(reply) = reply_to {
        body["replyToMessageId"] = json!(message_id(reply)?);
    }
    let reply = c
        .request(Method::POST, "/messages/send".into(), Some(body))
        .await?;
    let saved = message(&reply)?;
    if saved
        .client_msg_id
        .as_deref()
        .is_some_and(|echo| echo != client_id)
    {
        return Err(Error::Invalid);
    }
    Ok(saved)
}

/// Returns the saved text and when it was edited.
pub(crate) async fn edit(
    c: &impl Client,
    id: &str,
    message: u64,
    text: &str,
) -> Result<(String, i64), Error> {
    let text = outgoing(text)?;
    let path = format!("{}/messages/{}", thread_path(id)?, message_id(message)?);
    let reply = c
        .request(Method::PATCH, path, Some(json!({ "message": text })))
        .await?;
    let o = obj(&reply)?;
    Ok((o.text("message", MAX_TEXT, true)?, o.time("editedAt")?))
}

pub(crate) async fn delete(c: &impl Client, id: &str, message: u64) -> Result<(), Error> {
    let path = format!("{}/messages/{}", thread_path(id)?, message_id(message)?);
    ack(c, Method::DELETE, path, None).await
}

/// Adds the reaction, or takes it back when it is already there. Returns
/// the message's reactions afterwards.
pub(crate) async fn react(
    c: &impl Client,
    id: &str,
    message: u64,
    choice: &str,
) -> Result<Vec<Reaction>, Error> {
    if !emoji(choice) {
        return Err(Error::Rejected);
    }
    let path = format!(
        "{}/messages/{}/reactions",
        thread_path(id)?,
        message_id(message)?
    );
    let reply = c
        .request(Method::POST, path, Some(json!({ "emoji": choice })))
        .await?;
    reactions(obj(&reply)?.get("reactions")?)
}

pub(crate) async fn change(c: &impl Client, id: &str, change: Change) -> Result<(), Error> {
    let path = format!("{}/{}", thread_path(id)?, change.action());
    ack(c, Method::POST, path, None).await
}

/// Start a conversation, or reuse the existing one with the same people.
/// Returns its id and whether it already existed.
pub(crate) async fn compose(
    c: &impl Client,
    recipients: &[String],
    text: &str,
    client_id: &str,
) -> Result<(String, bool), Error> {
    let text = outgoing(text)?;
    if recipients.is_empty() || recipients.len() > 20 || !recipients.iter().all(|r| username(r)) {
        return Err(Error::Rejected);
    }
    let body = json!({"clientMsgId": client_id, "recipients": recipients, "message": text});
    let reply = c
        .request(Method::POST, "/messages/compose".into(), Some(body))
        .await?;
    let o = obj(&reply)?;
    Ok((o.conversation_id("conversationId")?, o.flag("reused")?))
}

/// People who can be messaged, by part of their name.
pub(crate) async fn search_people(c: &impl Client, query: &str) -> Result<Vec<Person>, Error> {
    let query = query.trim();
    if query.is_empty() || query.chars().count() > 64 {
        return Err(Error::Rejected);
    }
    let path = format!("/messages/compose/search-users?q={}", encode(query));
    let reply = c.request(Method::GET, path, None).await?;
    let o = obj(&reply)?;
    people(o.opt_list("users", 50)?, "avatar")
}

pub(crate) async fn friends(c: &impl Client, me: &User) -> Result<Vec<Person>, Error> {
    if !username(&me.username) {
        return Err(Error::Rejected);
    }
    let reply = c
        .request(Method::GET, format!("/user/{}/friends", me.username), None)
        .await?;
    people(obj(&reply)?.opt_list("friends", MAX_FRIENDS)?, "avatarUrl")
}

/// Friend requests waiting for this account's answer.
pub(crate) async fn requests(c: &impl Client) -> Result<Vec<Request>, Error> {
    let reply = c
        .request(Method::GET, "/friends/pending".into(), None)
        .await?;
    obj(&reply)?
        .opt_list("pendingRequests", MAX_REQUESTS)?
        .iter()
        .map(|row| {
            let o = obj(row)?;
            Ok(Request {
                person: person(row, "avatarUrl")?,
                sent: o.text("requestSent", 64, false)?,
                notification_id: o.opt_id("notificationId")?,
            })
        })
        .collect()
}

pub(crate) async fn people_now(c: &impl Client, me: &User) -> Result<People, Error> {
    Ok(People {
        friends: friends(c, me).await?,
        requests: requests(c).await?,
    })
}

pub(crate) async fn answer(c: &impl Client, request: &Request, accept: bool) -> Result<(), Error> {
    if !username(&request.person.username) {
        return Err(Error::Rejected);
    }
    let mut body = json!({ "friendUsername": request.person.username });
    if let Some(n) = request.notification_id {
        body["notificationId"] = json!(n);
    }
    let path = if accept {
        "/friends/accept"
    } else {
        "/friends/reject"
    };
    ack(c, Method::POST, path.into(), Some(body)).await
}

pub(crate) async fn block(c: &impl Client, user: u64, blocked: bool) -> Result<(), Error> {
    let action = if blocked { "block" } else { "unblock" };
    let path = format!("/users/{}/{action}", message_id(user)?);
    ack(c, Method::POST, path, None).await
}

// ---- Account summary, notifications and group membership --------------------------

/// How often the unread summary is refreshed, as the 1.0 app did.
pub const SUMMARY_EVERY: Duration = Duration::from_secs(20);
/// Notifications the panel asks for.
const NOTIFICATIONS: usize = 25;

/// A website link reduced to a path on the fixed origin, or None for a link
/// elsewhere or one that could be read two ways.
pub fn site_path(link: &str) -> Option<String> {
    let path = link.strip_prefix(SITE).unwrap_or(link);
    let ok = path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= 2048
        && path
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\\\"<>`".contains(&b));
    ok.then(|| path.to_owned())
}

/// The signed-in person's own picture, as 1.0.0 found it: from their entry
/// among the participants of the conversations loaded.
pub fn my_avatar(conversations: &[Conversation], me: u64) -> Option<String> {
    conversations
        .iter()
        .flat_map(|c| &c.participants)
        .find(|p| p.id == me)
        .and_then(|p| p.avatar.clone())
}

pub(crate) async fn summary(c: &impl Client) -> Result<Summary, Error> {
    let reply = c
        .request(Method::GET, "/unread-summary".into(), None)
        .await?;
    let o = obj(&reply)?;
    Ok(Summary {
        messages: o.count("messagesUnread", 1_000_000)?,
        notifications: o.count("notificationsUnread", 1_000_000)?,
    })
}

/// Text shown as it came where possible: control and direction-override
/// characters dropped (line breaks become spaces) and cut to `max` characters.
pub(crate) fn display_text(text: &str, max: usize) -> String {
    text.chars()
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\t') {
                ' '
            } else {
                c
            }
        })
        .filter(|c| {
            !c.is_control() && !bidi(*c) && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}')
        })
        .take(max)
        .collect()
}

/// One notification row, or None when its id or read state is unusable.
/// Presentation fields that are odd are shown plainly or left out, so one
/// unusual row never empties the panel.
fn notification(value: &Value) -> Option<Notification> {
    let o = value.as_object()?;
    let id = o.get("id")?.as_u64().filter(|n| (1..=MAX_ID).contains(n))?;
    let unread = match o.get("is_read")? {
        Value::Bool(read) => !read,
        Value::Number(n) => match n.as_u64() {
            Some(0) => true,
            Some(1) => false,
            _ => return None,
        },
        _ => return None,
    };
    let icon = o
        .get("category")
        .and_then(|c| c.get("icon"))
        .and_then(Value::as_str)
        .filter(|i| {
            (1..=64).contains(&i.len())
                && i.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .map(str::to_owned);
    let ui = o.get("ui");
    let text = ui
        .and_then(|u| u.get("text"))
        .and_then(Value::as_str)
        .map(|t| display_text(t, 1000))
        .filter(|t| !t.trim().is_empty());
    // A link that leaves the website is dropped, never followed.
    let link = ui
        .and_then(|u| u.get("link"))
        .and_then(Value::as_str)
        .and_then(site_path);
    Some(Notification {
        id,
        unread,
        created_at: o
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(timestamp),
        icon,
        text,
        link,
    })
}

pub(crate) async fn notifications(c: &impl Client) -> Result<Vec<Notification>, Error> {
    let reply = c
        .request(
            Method::GET,
            format!("/notifications?limit={NOTIFICATIONS}"),
            None,
        )
        .await?;
    obj(&reply)?
        .opt_list("items", MAX_PAGE)?
        .iter()
        .map(|row| Ok(notification(row)))
        .filter_map(Result::transpose)
        .collect()
}

pub(crate) async fn open_notification(c: &impl Client, id: u64) -> Result<(), Error> {
    let path = format!("/notifications/{}/open", message_id(id)?);
    ack(c, Method::POST, path, None).await
}

pub(crate) async fn read_all_notifications(c: &impl Client) -> Result<(), Error> {
    ack(c, Method::POST, "/notifications/read-all".into(), None).await
}

/// Add people to a group conversation. Returns those the website added.
pub(crate) async fn add_participants(
    c: &impl Client,
    id: &str,
    usernames: &[String],
) -> Result<Vec<String>, Error> {
    if usernames.is_empty() || usernames.len() > 20 || !usernames.iter().all(|u| username(u)) {
        return Err(Error::Rejected);
    }
    let path = format!("{}/participants", thread_path(id)?);
    let reply = c
        .request(Method::POST, path, Some(json!({ "usernames": usernames })))
        .await?;
    obj(&reply)?
        .opt_list("addedUsernames", MAX_PEOPLE)?
        .iter()
        .map(|u| {
            u.as_str()
                .filter(|u| username(u))
                .map(str::to_owned)
                .ok_or(Error::Invalid)
        })
        .collect()
}

pub(crate) async fn leave(c: &impl Client, id: &str) -> Result<(), Error> {
    ack(c, Method::POST, format!("{}/leave", thread_path(id)?), None).await
}

/// A desktop notification for a new direct message, built as 1.0.0's
/// `announceNewMessage` did. `key` changes only for a new message, so the
/// same one is never announced twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announcement {
    pub conversation: String,
    pub key: String,
    /// "sender" or, in a group, "sender (group)".
    pub title: String,
    /// The message, cut to 180 characters, or "Sent an attachment".
    pub body: String,
}

/// The conversation `announce` chooses, if any.
pub fn announcement(rows: &[Conversation], me: u64) -> Option<Announcement> {
    let latest = rows
        .iter()
        .filter(|r| r.unread > 0 && r.last_sender_id != Some(me))
        .max_by_key(|r| r.last_message_at.unwrap_or(i64::MIN))?;
    if latest.muted {
        return None;
    }
    let sender = latest.last_sender.as_deref().unwrap_or(&latest.name);
    let title = if latest.kind == Kind::Group {
        format!("{sender} ({})", latest.name)
    } else {
        sender.to_owned()
    };
    let text = latest
        .last_message
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("Sent an attachment");
    let body = if text.chars().count() > 180 {
        format!("{}…", text.chars().take(179).collect::<String>())
    } else {
        text.to_owned()
    };
    Some(Announcement {
        conversation: latest.id.clone(),
        key: format!("{}:{}", latest.id, latest.last_message_at.unwrap_or(0)),
        title,
        body,
    })
}

// ---- Merging pages ---------------------------------------------------------------

/// Fold the newest page from a poll into what is shown: older pages already
/// loaded stay, and anything in the newest page's range is replaced by it.
pub fn merge(shown: &mut Vec<Message>, newest: Vec<Message>) {
    let Some(first) = newest.first().map(|m| m.id) else {
        return;
    };
    shown.retain(|m| m.id < first);
    shown.extend(newest);
}

/// Put an older page in front of what is shown.
pub fn prepend(shown: &mut Vec<Message>, older: Vec<Message>) {
    let first = shown.first().map_or(u64::MAX, |m| m.id);
    let mut older: Vec<Message> = older.into_iter().filter(|m| m.id < first).collect();
    older.append(shown);
    *shown = older;
}

// ---- Polling ---------------------------------------------------------------------

/// The wait before the next attempt: the view's interval, doubled for each
/// failure in a row up to `MAX_BACKOFF`.
pub fn backoff(every: Duration, failures: u32) -> Duration {
    every
        .saturating_mul(1 << failures.min(16))
        .min(MAX_BACKOFF.max(every))
}

/// Answers from a view's refreshes. The first arrives at once. Dropping it
/// stops the refreshes and cancels one in flight. After a sign-out it
/// delivers `Error::SignedOut` and ends.
pub struct Poll<T> {
    rx: mpsc::Receiver<Result<T, Error>>,
    nudge: Nudge,
    _task: Cancel,
}
impl<T> Poll<T> {
    pub async fn next(&mut self) -> Option<Result<T, Error>> {
        self.rx.recv().await
    }

    /// Asks this poll to refresh ahead of its time.
    pub fn nudge(&self) -> Nudge {
        self.nudge.clone()
    }
}

/// Asks a poll to refresh now instead of at its next turn. A refresh in
/// flight is left to finish and one more follows it, however many times
/// this was asked meanwhile. The website's rate limit is still waited out.
#[derive(Clone, Default)]
pub struct Nudge(Arc<tokio::sync::Notify>);
impl Nudge {
    pub fn now(&self) {
        self.0.notify_one();
    }
}

struct Cancel(tokio::task::AbortHandle);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) async fn poll_loop<T, E, F, Fut>(
    every: E,
    mut ended: watch::Receiver<u64>,
    mut fetch: F,
    tx: mpsc::Sender<Result<T, Error>>,
    nudge: Nudge,
) where
    E: Fn() -> Duration,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, Error>>,
{
    let mut failures = 0;
    loop {
        let mut result = tokio::select! {
            biased;
            _ = ended.changed() => Err(Error::SignedOut),
            result = fetch() => result,
        };
        // An answer that raced a sign-out is not shown.
        if ended.has_changed().unwrap_or(true) {
            result = Err(Error::SignedOut);
        }
        // Nothing to retry without an account or its protected store.
        let stop = matches!(
            result,
            Err(Error::SignedOut | Error::Storage | Error::Cancelled | Error::Gone)
        );
        failures = if result.is_ok() { 0 } else { failures + 1 };
        let last = result.as_ref().err().copied();
        if tx.send(result).await.is_err() || stop {
            return;
        }
        tokio::select! {
            biased;
            _ = ended.changed() => {
                let _ = tx.send(Err(Error::SignedOut)).await;
                return;
            }
            _ = tokio::time::sleep({
                let wait = backoff(every(), failures);
                // Not before the website's rate limit has passed.
                last.and_then(Error::wait).map_or(wait, |limit| wait.max(limit))
            }) => {}
            _ = async {
                if let Some(limit) = last.and_then(Error::wait) {
                    tokio::time::sleep(limit).await;
                }
                nudge.0.notified().await;
            } => {}
        }
    }
}

// ---- The account's inbox, on the core runtime ------------------------------------

/// Messaging for whoever is signed in. Each call runs on the core runtime
/// and is cancelled when its future is dropped.
#[derive(Clone)]
pub struct Inbox {
    runtime: tokio::runtime::Handle,
    profile: Arc<NativeProfile>,
}

impl Inbox {
    pub(crate) fn new(runtime: tokio::runtime::Handle, profile: Arc<NativeProfile>) -> Self {
        Self { runtime, profile }
    }

    fn run<T, F, Fut>(&self, work: F) -> impl Future<Output = Result<T, Error>> + use<T, F, Fut>
    where
        T: Send + 'static,
        F: FnOnce(Signed<Site>, User) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, Error>> + Send + 'static,
    {
        let profile = self.profile.clone();
        let job = self.runtime.spawn(async move {
            let user = profile.remembered().await?.ok_or(Error::SignedOut)?;
            let signed = Signed {
                profile,
                user: user.id,
                api: Site,
            };
            work(signed, user).await
        });
        let cancel = Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await.map_err(|_| Error::Cancelled)?
        }
    }

    fn poll<T, F, Fut>(&self, every: Duration, fetch: F) -> Poll<T>
    where
        T: Send + 'static,
        F: Fn(Signed<Site>, User) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.poll_every(move || every, fetch)
    }

    /// A poll of something the live connection reports changes to: asked
    /// for every `every` while that connection is down, and every
    /// `LIVE_EVERY` while it is up.
    fn poll_live<T, F, Fut>(&self, every: Duration, fetch: F) -> Poll<T>
    where
        T: Send + 'static,
        F: Fn(Signed<Site>, User) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, Error>> + Send + 'static,
    {
        self.poll_every(move || refresh_every(every, live::up()), fetch)
    }

    fn poll_every<T, E, F, Fut>(&self, every: E, fetch: F) -> Poll<T>
    where
        T: Send + 'static,
        E: Fn() -> Duration + Send + 'static,
        F: Fn(Signed<Site>, User) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, Error>> + Send + 'static,
    {
        let (tx, rx) = mpsc::channel(4);
        let profile = self.profile.clone();
        let nudge = Nudge::default();
        let nudged = nudge.clone();
        let job = self.runtime.spawn(async move {
            let ended = profile.sign_outs().await;
            let user = match profile.remembered().await {
                Ok(Some(user)) => user,
                Ok(None) => return drop(tx.send(Err(Error::SignedOut)).await),
                Err(e) => return drop(tx.send(Err(e.into())).await),
            };
            let signed = Signed {
                profile,
                user: user.id,
                api: Site,
            };
            poll_loop(
                every,
                ended,
                move || fetch(signed.clone(), user.clone()),
                tx,
                nudged,
            )
            .await
        });
        Poll {
            rx,
            nudge,
            _task: Cancel(job.abort_handle()),
        }
    }

    /// Only report a boolean, never input events or the duration of inactivity.
    pub fn heartbeat(
        &self,
        user: u64,
        active: bool,
    ) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |signed, me| async move {
            if me.id != user {
                return Err(Error::SignedOut);
            }
            // Finish any token rotation even if the UI closes during the request.
            tokio::spawn(async move { heartbeat(&signed, active).await })
                .await
                .map_err(|_| Error::Cancelled)?
        })
    }

    /// Who is signed in, without contacting the website.
    pub fn me(&self) -> impl Future<Output = Result<Option<User>, Error>> + use<> {
        let profile = self.profile.clone();
        let job = self
            .runtime
            .spawn(async move { profile.remembered().await.map_err(Error::from) });
        let cancel = Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await.map_err(|_| Error::Cancelled)?
        }
    }

    /// The first `pages` pages of conversations, refreshed every 15 seconds
    /// (every minute while the live connection is up).
    /// Raise `pages` (up to `MAX_PAGES`) to show more on the next refresh.
    ///
    /// `known` keeps the list between refreshes, also across restarts: when
    /// more than one page shows, a refresh reads only the first again and
    /// keeps the rest, with every page read again each `FULL_LIST_EVERY`.
    /// Clear it when the pages, filter or search change.
    pub fn watch_list(
        &self,
        filter: Filter,
        query: String,
        pages: Arc<AtomicU32>,
        known: Arc<std::sync::Mutex<Option<KnownList>>>,
    ) -> Poll<Page<Conversation>> {
        self.poll_live(LIST_EVERY, move |c, _| {
            let (query, pages) = (query.clone(), pages.load(Ordering::Relaxed));
            let known = known.clone();
            async move { refreshed_pages(&c, filter, &query, pages, &known).await }
        })
    }

    /// The newest messages of a conversation, refreshed every 5 seconds
    /// (every minute while the live connection is up).
    pub fn watch_thread(
        &self,
        id: String,
        mark_read: Arc<std::sync::atomic::AtomicBool>,
    ) -> Poll<Thread> {
        self.poll_live(THREAD_EVERY, move |c, _| {
            let (id, mark) = (id.clone(), mark_read.load(Ordering::Relaxed));
            async move { open_thread(&c, &id, None, mark).await }
        })
    }

    /// Friends and incoming friend requests, refreshed every minute.
    /// The website's live connection: inbox changes, open conversations'
    /// changes and who is typing, as they happen (inbox/live.rs).
    pub fn live(&self) -> (Live, LiveHandle) {
        live::start(&self.runtime, self.profile.clone())
    }

    pub fn watch_people(&self) -> Poll<People> {
        self.poll(
            PEOPLE_EVERY,
            |c, me| async move { people_now(&c, &me).await },
        )
    }

    pub fn older(
        &self,
        id: String,
        before: u64,
    ) -> impl Future<Output = Result<Thread, Error>> + use<> {
        self.run(move |c, _| async move { open_thread(&c, &id, Some(before), false).await })
    }

    pub fn mark_read(
        &self,
        id: String,
        up_to: Option<u64>,
    ) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { mark_read(&c, &id, up_to).await })
    }

    pub fn send(
        &self,
        id: String,
        text: String,
        reply_to: Option<u64>,
    ) -> impl Future<Output = Result<Message, Error>> + use<> {
        let client_id = client_msg_id();
        self.run(move |c, _| async move { send(&c, &id, &text, reply_to, &client_id).await })
    }

    /// `send` under a client id chosen beforehand (from `client_msg_id`),
    /// so a message shown while sending can be matched when it lands.
    pub fn send_as(
        &self,
        id: String,
        text: String,
        reply_to: Option<u64>,
        client_id: String,
    ) -> impl Future<Output = Result<Message, Error>> + use<> {
        self.run(move |c, _| async move { send(&c, &id, &text, reply_to, &client_id).await })
    }

    pub fn edit(
        &self,
        id: String,
        message: u64,
        text: String,
    ) -> impl Future<Output = Result<(String, i64), Error>> + use<> {
        self.run(move |c, _| async move { edit(&c, &id, message, &text).await })
    }

    pub fn delete(
        &self,
        id: String,
        message: u64,
    ) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { delete(&c, &id, message).await })
    }

    pub fn react(
        &self,
        id: String,
        message: u64,
        emoji: String,
    ) -> impl Future<Output = Result<Vec<Reaction>, Error>> + use<> {
        self.run(move |c, _| async move { react(&c, &id, message, &emoji).await })
    }

    pub fn change(
        &self,
        id: String,
        what: Change,
    ) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { change(&c, &id, what).await })
    }

    pub fn compose(
        &self,
        to: Vec<String>,
        text: String,
    ) -> impl Future<Output = Result<(String, bool), Error>> + use<> {
        let client_id = client_msg_id();
        self.run(move |c, _| async move { compose(&c, &to, &text, &client_id).await })
    }

    /// The website's profile card for an account (profile_preview.rs).
    pub(crate) fn profile_card(
        &self,
        id: u64,
    ) -> impl Future<Output = Result<Value, Error>> + use<> {
        self.run(move |c, _| async move {
            let id = message_id(id)?;
            Ok(c.request(Method::GET, format!("/user/{id}/card"), None)
                .await?)
        })
    }

    pub fn search_people(
        &self,
        query: String,
    ) -> impl Future<Output = Result<Vec<Person>, Error>> + use<> {
        self.run(move |c, _| async move { search_people(&c, &query).await })
    }

    pub fn answer(
        &self,
        request: Request,
        accept: bool,
    ) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { answer(&c, &request, accept).await })
    }

    pub fn block(
        &self,
        user: u64,
        blocked: bool,
    ) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { block(&c, user, blocked).await })
    }

    /// Unread message and notification counts, refreshed every 20 seconds
    /// (every minute while the live connection is up).
    /// When `messages` rises, call `announce` to find what to notify about.
    pub fn watch_summary(&self) -> Poll<Summary> {
        self.poll_live(SUMMARY_EVERY, |c, _| async move { summary(&c).await })
    }

    /// The newest 25 website notifications, for the bell's panel.
    pub fn notifications(&self) -> impl Future<Output = Result<Vec<Notification>, Error>> + use<> {
        self.run(|c, _| async move { notifications(&c).await })
    }

    /// Mark a notification read and dealt with, as opening it on the site does.
    pub fn open_notification(&self, id: u64) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { open_notification(&c, id).await })
    }

    /// Mark every website notification read.
    pub fn read_all_notifications(&self) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(|c, _| async move { read_all_notifications(&c).await })
    }

    /// Add people (by username, up to 20) to a group; returns those added.
    pub fn add_participants(
        &self,
        id: String,
        usernames: Vec<String>,
    ) -> impl Future<Output = Result<Vec<String>, Error>> + use<> {
        self.run(move |c, _| async move { add_participants(&c, &id, &usernames).await })
    }

    /// Leave a group conversation.
    pub fn leave(&self, id: String) -> impl Future<Output = Result<(), Error>> + use<> {
        self.run(move |c, _| async move { leave(&c, &id).await })
    }

    /// What to show for a rise in unread messages, as 1.0.0's notify.ts did:
    /// the newest unread conversation whose last message is someone else's,
    /// unless it is muted. The caller applies `MessagePrefs` and focus rules.
    pub fn announce(&self) -> impl Future<Output = Result<Option<Announcement>, Error>> + use<> {
        self.run(|c, me| async move {
            let page = conversations(&c, Filter::Unread, "", 1).await?;
            Ok(announcement(&page.items, me.id))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, atomic::AtomicUsize};

    type Reply =
        Box<dyn Fn(&Method, &str, Option<&Value>) -> Result<Value, AccountError> + Send + Sync>;

    /// A local stand-in for the website: records each request and answers
    /// from `reply`. Shapes follow the 1.0 app's browser-test mock.
    struct Fixture {
        log: Mutex<Vec<(Method, String, Option<Value>)>>,
        reply: Reply,
    }
    impl Fixture {
        fn new(
            reply: impl Fn(&Method, &str, Option<&Value>) -> Result<Value, AccountError>
            + Send
            + Sync
            + 'static,
        ) -> Self {
            Self {
                log: Default::default(),
                reply: Box::new(reply),
            }
        }
        fn answering(value: Value) -> Self {
            Self::new(move |_, _, _| Ok(value.clone()))
        }
        fn calls(&self) -> Vec<(Method, String, Option<Value>)> {
            self.log.lock().unwrap().clone()
        }
        fn only(&self) -> (Method, String, Option<Value>) {
            let calls = self.calls();
            assert_eq!(calls.len(), 1, "{calls:?}");
            calls[0].clone()
        }
    }
    impl Client for Fixture {
        async fn request(
            &self,
            method: Method,
            path: String,
            body: Option<Value>,
        ) -> Result<Value, AccountError> {
            self.log
                .lock()
                .unwrap()
                .push((method.clone(), path.clone(), body.clone()));
            (self.reply)(&method, &path, body.as_ref())
        }
    }

    #[tokio::test]
    async fn presence_only_reports_activity() {
        for active in [true, false] {
            let fixture = Fixture::answering(json!({}));
            heartbeat(&fixture, active).await.unwrap();
            assert_eq!(
                fixture.only(),
                (
                    Method::POST,
                    "/presence/heartbeat".into(),
                    Some(json!({"active":active}))
                )
            );
        }
    }

    /// JSON with sorted keys, whatever order serde_json keeps maps in.
    fn canon(value: &Value) -> String {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<_> = map.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                let inner: Vec<String> = entries
                    .into_iter()
                    .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), canon(v)))
                    .collect();
                format!("{{{}}}", inner.join(","))
            }
            Value::Array(list) => {
                format!("[{}]", list.iter().map(canon).collect::<Vec<_>>().join(","))
            }
            other => other.to_string(),
        }
    }

    fn me() -> Value {
        json!({"id":1,"username":"NuKleZ","avatar":null,"presence":"online"})
    }
    fn lockjaw() -> Value {
        json!({"id":2,"username":"lockjaw","avatar":"https://invid.au/uploads/avatars/lockjaw.png","presence":"online","lastSeen":"Online now"})
    }
    fn conv(id: &str) -> Value {
        json!({
            "conversationId": id, "conversationName": "ANZ Open — Div 1", "conversationType": "group",
            "lastMessage": "Server is live, join when ready.", "lastMessageAt": "2026-12-07T10:00:00.000Z",
            "lastMessageId": 14, "lastMessageType": "user", "lastSenderId": 2, "lastSenderUsername": "lockjaw",
            "unreadCount": 3, "presence": null, "isPinned": false, "isMuted": false, "isArchived": false,
            "hasMention": true, "participants": [me(), lockjaw()], "primaryParticipant": lockjaw()
        })
    }
    fn list(rows: Vec<Value>, more: bool) -> Value {
        json!({"conversations": rows, "hasMore": more})
    }
    fn messages() -> Value {
        json!([
            {"id":10,"message":"lockjaw created the group","senderId":null,"senderUsername":null,"createdAt":"2026-12-07T09:00:00Z","type":"system"},
            {"id":11,"message":"Bracket is up, we're on Nuke first.","senderId":2,"senderUsername":"lockjaw","createdAt":"2026-12-07T09:20:00Z","type":"user","reactions":{}},
            {"id":12,"message":"<img src=x onerror=alert(1)>","senderId":1,"senderUsername":"NuKleZ","createdAt":"2026-12-07T09:22:00Z","type":"user","reactions":{"🔥":{"count":1,"userIds":[2]}}},
            {"id":14,"message":"Server is live,\njoin when ready.","senderId":2,"senderUsername":"lockjaw","createdAt":"2026-12-07T09:55:00+10:00","type":"user","reactions":{},
             "replyTo":{"id":13,"senderUsername":"sn0wman","preview":"@NuKleZ who's free for the semi?"},
             "media":[{"url":"https://invid.au/mobile/messages/media/2026/12/07/up-0.png?sig=1","attachmentId":500,"type":"image"}],
             "editedAt":"2026-12-07T10:01:00Z","clientMsgId":"desktop-1-ab"}
        ])
    }
    fn thread_json(id: &str) -> Value {
        json!({
            "conversationId": id, "conversationName": "ANZ Open — Div 1", "conversationType": "group",
            "participants": [{"id":1,"username":"NuKleZ","avatar":null,"presence":"online","isCurrentUser":true},
                             {"id":2,"username":"lockjaw","avatar":null,"presence":"online","isOwner":true}],
            "messages": messages(), "hasMore": true, "readCursors": {"1": 12, "2": 14, "3": null},
            "isArchived": false, "isPinned": true, "isMuted": false, "isOwner": false,
            "blockedEither": false, "blockedByMe": false, "accountDeleted": false,
            "previousReadMessageId": 12, "capabilities": {"reactionSet": ["👍","🔥","💀"]}
        })
    }
    /// A copy of `value` with `edit` applied at the JSON pointer.
    fn with(value: &Value, pointer: &str, edit: Option<Value>) -> Value {
        let mut value = value.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let target = value.pointer_mut(parent).unwrap();
        match (target, edit) {
            (Value::Object(map), Some(v)) => drop(map.insert(key.into(), v)),
            (Value::Object(map), None) => drop(map.remove(key)),
            (Value::Array(list), Some(v)) => list[key.parse::<usize>().unwrap()] = v,
            _ => panic!("bad pointer"),
        }
        value
    }

    #[tokio::test]
    async fn conversation_page_query_and_fields() {
        let site = Fixture::answering(list(vec![conv("group-1")], true));
        let page = conversations(&site, Filter::Unread, " ANZ Open/&? ", 2)
            .await
            .unwrap();
        let (method, path, body) = site.only();
        assert_eq!(method, Method::GET);
        assert_eq!(
            path,
            "/messages/conversations?filter=unread&page=2&pageSize=50&q=ANZ%20Open%2F%26%3F"
        );
        assert!(body.is_none());
        assert!(page.has_more);
        let c = &page.items[0];
        assert_eq!(c.id, "group-1");
        assert_eq!(c.kind, Kind::Group);
        assert_eq!(c.unread, 3);
        assert!(c.mention && !c.pinned);
        assert_eq!(c.last_message_at, Some(1_796_637_600));
        assert_eq!(c.last_sender.as_deref(), Some("lockjaw"));
        assert_eq!(c.participants.len(), 2);
        let primary = c.primary.as_ref().unwrap();
        assert_eq!(
            primary.avatar.as_deref(),
            Some("/uploads/avatars/lockjaw.png")
        );
        assert_eq!(primary.presence, Some(Presence::Online));
        // Nothing is asked for beyond the pages there are.
        for page in [0, MAX_PAGES + 1] {
            assert_eq!(
                conversations(&site, Filter::All, "", page).await,
                Err(Error::Rejected)
            );
        }
        assert_eq!(site.calls().len(), 1);
    }

    #[tokio::test]
    async fn list_poll_reads_every_shown_page_once() {
        let site = Fixture::new(|_, path, _| {
            let page: u32 = path
                .split("page=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            Ok(match page {
                1 => list(vec![conv("a"), conv("b")], true),
                // "b" moved down while the pages were read.
                2 => list(vec![conv("b"), conv("c")], true),
                _ => list(vec![conv("d")], false),
            })
        });
        let two = conversation_pages(&site, Filter::All, "", 2).await.unwrap();
        let ids: Vec<_> = two.items.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert!(two.has_more);
        assert_eq!(site.calls().len(), 2);
        let all = conversation_pages(&site, Filter::All, "", 9).await.unwrap();
        assert_eq!(all.items.len(), 4);
        assert!(!all.has_more);
        // Stopped at the last page instead of asking for nine.
        assert_eq!(site.calls().len(), 5);
    }

    #[tokio::test]
    async fn a_refresh_of_many_pages_reads_only_the_first_again() {
        let site = Fixture::new(|_, path, _| {
            let page: u32 = path
                .split("page=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            Ok(match page {
                1 => list(vec![conv("a"), conv("b")], true),
                2 => list(vec![conv("c"), conv("d")], true),
                _ => list(vec![conv("e")], false),
            })
        });
        let known = std::sync::Mutex::new(None);
        let all = refreshed_pages(&site, Filter::All, "", 3, &known)
            .await
            .unwrap();
        assert_eq!(all.items.len(), 5);
        assert_eq!(site.calls().len(), 3);
        // Again: one request, and the rows from the other pages stay.
        let again = refreshed_pages(&site, Filter::All, "", 3, &known)
            .await
            .unwrap();
        assert_eq!(site.calls().len(), 4);
        let ids: Vec<_> = again.items.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c", "d", "e"]);
        // A row that moved to the top shows once, at the top.
        let moved = merge_first_page(
            Page {
                items: vec![again.items[3].clone(), again.items[0].clone()],
                has_more: true,
            },
            &again,
        );
        let ids: Vec<_> = moved.items.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["d", "a", "b", "c", "e"]);
        // One page is always read whole.
        let one = std::sync::Mutex::new(None);
        refreshed_pages(&site, Filter::All, "", 1, &one)
            .await
            .unwrap();
        refreshed_pages(&site, Filter::All, "", 1, &one)
            .await
            .unwrap();
        assert_eq!(site.calls().len(), 6);
    }

    #[tokio::test]
    async fn malformed_conversations_are_refused_whole() {
        let row = conv("group-1");
        let long = "x".repeat(201);
        let cases = [
            with(&row, "/presence", Some(json!("away"))),
            with(&row, "/unreadCount", Some(json!(-1))),
            with(&row, "/unreadCount", Some(json!("3"))),
            with(&row, "/conversationName", Some(json!(long))),
            with(
                &row,
                "/conversationName",
                Some(json!("evil\u{202E}gnp.exe")),
            ),
            with(&row, "/conversationName", Some(json!("two\nlines"))),
            with(&row, "/conversationId", Some(json!("../../auth"))),
            with(&row, "/conversationId", Some(json!(""))),
            with(&row, "/conversationType", Some(json!("channel"))),
            with(&row, "/lastSenderUsername", Some(json!("<b>x</b>"))),
            with(&row, "/lastMessageAt", Some(json!("yesterday"))),
            with(&row, "/lastMessageType", Some(json!("html"))),
            with(&row, "/lastSenderId", Some(json!(0))),
            with(&row, "/isPinned", None),
            with(&row, "/hasMention", Some(json!(1))),
            with(&row, "/participants", Some(json!(vec![me(); 257]))),
            with(&row, "/participants/0/id", Some(json!(-4))),
            with(&row, "/participants/0/username", Some(json!("has space"))),
            with(&row, "/primaryParticipant", Some(json!("lockjaw"))),
        ];
        for (n, bad) in cases.into_iter().enumerate() {
            let site = Fixture::answering(list(vec![conv("ok"), bad], false));
            assert_eq!(
                conversations(&site, Filter::All, "", 1).await,
                Err(Error::Invalid),
                "case {n}"
            );
        }
        for reply in [
            json!({"conversations": vec![conv("x"); 1], "hasMore": "no"}),
            json!({"conversations": [conv("x"), conv("x")], "hasMore": false}),
            json!({"conversations": (0..101).map(|n| conv(&format!("c{n}"))).collect::<Vec<_>>(), "hasMore": false}),
            json!({"hasMore": false}),
            json!(null),
            json!([conv("x")]),
        ] {
            let site = Fixture::answering(reply);
            assert_eq!(
                conversations(&site, Filter::All, "", 1).await,
                Err(Error::Invalid)
            );
        }
        // A picture held anywhere but the website's avatar folder is not shown.
        for url in [
            "https://evil.example/uploads/avatars/x.png",
            "/uploads/avatars/default.png",
            "/uploads/avatars/../../secret",
            "javascript:alert(1)",
        ] {
            let row = with(&row, "/primaryParticipant/avatar", Some(json!(url)));
            let site = Fixture::answering(list(vec![row], false));
            let page = conversations(&site, Filter::All, "", 1).await.unwrap();
            assert_eq!(
                page.items[0].primary.as_ref().unwrap().avatar,
                None,
                "{url}"
            );
        }
    }

    #[tokio::test]
    async fn missing_thread_stops_polling_without_signing_out() {
        let site = Fixture::new(|_, _, _| Err(AccountError::Inaccessible));
        assert_eq!(
            open_thread(&site, "group-1", None, true).await,
            Err(Error::Gone)
        );
        assert_eq!(Error::from(AccountError::Inaccessible), Error::Network);
        let (_signal, ended) = watch::channel(0u64);
        let (mut rx, task) = scripted(vec![Err(Error::Gone), Ok(2)], ended);
        assert_eq!(rx.recv().await, Some(Err(Error::Gone)));
        assert_eq!(rx.recv().await, None);
        task.await.unwrap();
    }

    #[tokio::test]
    async fn thread_opens_newest_marks_read_and_pages_back() {
        let site = Fixture::answering(thread_json("group-1"));
        let t = open_thread(&site, "group-1", None, true).await.unwrap();
        assert_eq!(site.only().1, "/messages/conversations/group-1?pageSize=50");
        assert_eq!(t.messages.len(), 4);
        assert!(t.has_more && t.pinned && !t.owner);
        assert_eq!(t.previous_read, Some(12));
        assert_eq!(t.read_cursors.len(), 3);
        assert!(t.read_cursors.contains(&(3, None)));
        assert_eq!(t.reactions, ["👍", "🔥", "💀"]);
        assert!(t.participants[0].is_me && t.participants[1].owner);
        let system = &t.messages[0];
        assert!(system.system && system.sender_id.is_none());
        // Markup arrives and stays as the literal text the person typed.
        assert_eq!(t.messages[2].text, "<img src=x onerror=alert(1)>");
        assert_eq!(
            t.messages[2].reactions,
            [Reaction {
                emoji: "🔥".into(),
                count: 1,
                users: vec![2]
            }]
        );
        let last = &t.messages[3];
        assert_eq!(last.text, "Server is live,\njoin when ready.");
        assert_eq!(last.created_at, 1_796_601_300);
        assert_eq!(last.edited_at, Some(1_796_637_660));
        assert_eq!(last.reply_to.as_ref().unwrap().id, 13);
        assert_eq!(
            last.media,
            [Media {
                path: Some("/mobile/messages/media/2026/12/07/up-0.png?sig=1".into()),
                attachment_id: Some(500),
                kind: MediaKind::Image,
                url: None,
                duration_ms: None,
                waveform: vec![],
            }]
        );

        let site = Fixture::answering(thread_json("group-1"));
        open_thread(&site, "group-1", None, false).await.unwrap();
        assert_eq!(
            site.only().1,
            "/messages/conversations/group-1?pageSize=50&markRead=false"
        );
        // An older page never marks anything read.
        let site = Fixture::answering(thread_json("group-1"));
        open_thread(&site, "group-1", Some(15), true).await.unwrap();
        assert_eq!(
            site.only().1,
            "/messages/conversations/group-1?pageSize=50&beforeMessageId=15&markRead=false"
        );
        // A page that is not older than asked for, or another conversation, is refused.
        assert_eq!(
            open_thread(&site, "group-1", Some(14), false).await,
            Err(Error::Invalid)
        );
        assert_eq!(
            open_thread(&site, "group-2", None, false).await,
            Err(Error::Invalid)
        );
        assert_eq!(
            open_thread(&site, "a/b", None, false).await,
            Err(Error::Rejected)
        );
        // Without a reaction set the 1.0 defaults apply.
        let site = Fixture::answering(with(&thread_json("g"), "/capabilities", None));
        let t = open_thread(&site, "g", None, true).await.unwrap();
        assert_eq!(t.reactions, DEFAULT_REACTIONS);
    }

    #[tokio::test]
    async fn malformed_threads_are_refused_whole() {
        let t = thread_json("g");
        let cases = [
            with(&t, "/messages/1/id", Some(json!(9))),
            with(&t, "/messages/1/id", Some(json!(12))),
            with(
                &t,
                "/messages/3/media",
                Some(json!(vec![
                    json!({"url":"/mobile/messages/media/a","type":"image"});
                    11
                ])),
            ),
            with(&t, "/messages/2/reactions/🔥/count", Some(json!(0))),
            with(&t, "/messages/2/reactions/🔥/userIds", Some(json!([2, 3]))),
            with(
                &t,
                "/messages/2/reactions",
                Some(json!({"abc": {"count":1,"userIds":[]}})),
            ),
            with(
                &t,
                "/messages/2/reactions",
                Some(Value::Object(
                    (0..33)
                        .map(|n| {
                            (
                                char::from_u32(0x1F600 + n).unwrap().to_string(),
                                json!({"count":1,"userIds":[]}),
                            )
                        })
                        .collect(),
                )),
            ),
            with(
                &t,
                "/messages/2/createdAt",
                Some(json!("2026-02-30T00:00:00Z")),
            ),
            with(
                &t,
                "/messages/2/createdAt",
                Some(json!("2026-12-07T09:22:00")),
            ),
            with(&t, "/messages/2/message", Some(json!("x".repeat(10_001)))),
            with(&t, "/messages/2/message", Some(json!("bell\u{7}"))),
            with(&t, "/messages/2/message", Some(json!(42))),
            with(&t, "/messages/2/senderId", None),
            with(&t, "/messages/2/type", Some(json!("html"))),
            with(
                &t,
                "/messages/3/replyTo/preview",
                Some(json!("x".repeat(501))),
            ),
            with(&t, "/messages/3/clientMsgId", Some(json!("has space"))),
            with(&t, "/readCursors", Some(json!({"me": 1}))),
            with(&t, "/readCursors", Some(json!({"1": -1}))),
            with(&t, "/capabilities/reactionSet", Some(json!(["ok"]))),
            with(&t, "/blockedEither", None),
            with(&t, "/hasMore", Some(json!(null))),
            with(&t, "/messages", Some(json!(vec![json!({}); 101]))),
        ];
        for (n, bad) in cases.into_iter().enumerate() {
            let site = Fixture::answering(bad);
            assert_eq!(
                open_thread(&site, "g", None, true).await,
                Err(Error::Invalid),
                "case {n}"
            );
        }
    }

    #[tokio::test]
    async fn thread_opens_with_voice_notes_and_unavailable_attachments() {
        let direct = with(
            &thread_json("dm"),
            "/conversationType",
            Some(json!("direct")),
        );
        let reply = with(
            &direct,
            "/messages/3/media",
            Some(json!([
                {"type": "audio", "url": "/messages/media/voice.ogg", "attachmentId": 18},
                {"type": "audio", "attachmentId": "legacy"},
                {"type": "image", "url": "https://example.invalid/mobile/messages/media/p.png"},
                {"type": "image", "url": "/mobile/messages/media/../../auth"},
                {"type": "document", "url": "/messages/media/document"},
                {"type": "image", "url": "/mobile/messages/media/photo.png?sig=test"}
            ])),
        );
        let thread = open_thread(&Fixture::answering(reply), "dm", None, true)
            .await
            .unwrap();
        assert_eq!(thread.kind, Kind::Direct);
        assert_eq!(thread.messages.len(), 4);
        assert_eq!(thread.messages[3].text, "Server is live,\njoin when ready.");
        let attachments = &thread.messages[3].media;
        assert_eq!(
            attachments.iter().map(|m| m.kind).collect::<Vec<_>>(),
            [
                MediaKind::Audio,
                MediaKind::Audio,
                MediaKind::Image,
                MediaKind::Image,
                MediaKind::File,
                MediaKind::Image
            ]
        );
        assert_eq!(attachments[0].attachment_id, Some(18));
        assert_eq!(attachments[1].attachment_id, None);
        assert!(attachments[..5].iter().all(|m| m.path.is_none()));
        assert_eq!(
            attachments[5].path.as_deref(),
            Some("/mobile/messages/media/photo.png?sig=test")
        );
    }

    #[tokio::test]
    async fn send_accepts_a_photo_without_text_and_keeps_the_reply() {
        let url = "https://invid.au/mobile/messages/media/2026/12/15/a.gif?sig=ok";
        let site = Fixture::answering(json!({
            "id": 15, "message": "", "senderId": 1, "senderUsername": "NuKleZ",
            "createdAt": "2026-12-15T10:05:00Z", "clientMsgId": "desktop-1-aa",
            "type":"user", "media": [{"url": url, "type": "image", "attachmentId": 20}]
        }));
        let saved = send_with_media(
            &site,
            "group-1",
            "  \n",
            Some(13),
            "desktop-1-aa",
            &[url.to_owned()],
        )
        .await
        .unwrap();
        assert_eq!(saved.media[0].attachment_id, Some(20));
        let (method, path, body) = site.only();
        assert_eq!((method, path.as_str()), (Method::POST, "/messages/send"));
        assert_eq!(
            body.unwrap(),
            json!({
                "conversationId": "group-1", "message": "", "mediaUrls": [url],
                "clientMsgId": "desktop-1-aa", "replyToMessageId": 13
            })
        );
    }

    #[tokio::test]
    async fn send_checks_text_and_the_saved_copy() {
        let saved = |echo: &'static str| {
            Fixture::new(move |_, _, body| {
                let body = body.unwrap();
                Ok(
                    json!({"id":15,"message":body["message"],"senderId":1,"senderUsername":"NuKleZ",
                    "createdAt":"2026-12-07T10:05:00Z","clientMsgId":echo,"type":"user","reactions":{},"media":[]}),
                )
            })
        };
        let site = saved("desktop-1-aa");
        let m = send(
            &site,
            "group-1",
            "  hello <b>there</b>\n",
            Some(13),
            "desktop-1-aa",
        )
        .await
        .unwrap();
        assert_eq!(m.id, 15);
        assert_eq!(m.text, "hello <b>there</b>");
        let (method, path, body) = site.only();
        assert_eq!((method, path.as_str()), (Method::POST, "/messages/send"));
        assert_eq!(
            body.unwrap(),
            json!({"conversationId":"group-1","message":"hello <b>there</b>","mediaUrls":[],
                "clientMsgId":"desktop-1-aa","replyToMessageId":13})
        );
        // Another message's copy is not taken for this one.
        let site = saved("desktop-2-bb");
        assert_eq!(
            send(&site, "group-1", "hi", None, "desktop-1-aa").await,
            Err(Error::Invalid)
        );
        assert!(site.only().2.unwrap().get("replyToMessageId").is_none());
        // Empty, too long or unprintable text is never sent.
        let site = saved("x");
        for text in [
            "".to_owned(),
            " \n\t".to_owned(),
            "x".repeat(MAX_SEND + 1),
            "nul\0".to_owned(),
        ] {
            assert_eq!(
                send(&site, "group-1", &text, None, "x").await,
                Err(Error::Rejected)
            );
        }
        assert_eq!(
            send(&site, "group-1", &"é".repeat(MAX_SEND), Some(0), "x").await,
            Err(Error::Rejected)
        );
        assert!(site.calls().is_empty());
        assert!(client_msg_id().starts_with("desktop-"));
        assert_ne!(client_msg_id(), client_msg_id());
    }

    #[tokio::test]
    async fn edit_delete_react_and_conversation_changes() {
        let site = Fixture::new(|method, path, _| {
            Ok(match (method.as_str(), path) {
                ("PATCH", _) => json!({"message":"fixed","editedAt":"2026-12-07T10:06:00Z"}),
                ("POST", p) if p.ends_with("/reactions") => {
                    json!({"success":true,"reactions":{"👍":{"count":1,"userIds":[1]}}})
                }
                ("DELETE", _) => Value::Null,
                _ => json!({"success":true}),
            })
        });
        assert_eq!(
            edit(&site, "group-1", 12, " fixed ").await,
            Ok(("fixed".into(), 1_796_637_960))
        );
        delete(&site, "group-1", 12).await.unwrap();
        let r = react(&site, "group-1", 11, "👍").await.unwrap();
        assert_eq!(r[0].users, [1]);
        for c in [
            Change::Pin(true),
            Change::Pin(false),
            Change::Mute(true),
            Change::Mute(false),
            Change::Archive(true),
            Change::Archive(false),
        ] {
            change(&site, "group-1", c).await.unwrap();
        }
        mark_read(&site, "group-1", Some(14)).await.unwrap();
        mark_read(&site, "group-1", None).await.unwrap();
        let calls: Vec<_> = site
            .calls()
            .into_iter()
            .map(|(m, p, b)| format!("{m} {p} {}", b.map_or("-".into(), |b| canon(&b))))
            .collect();
        assert_eq!(
            calls,
            [
                r#"PATCH /messages/conversations/group-1/messages/12 {"message":"fixed"}"#,
                "DELETE /messages/conversations/group-1/messages/12 -",
                r#"POST /messages/conversations/group-1/messages/11/reactions {"emoji":"👍"}"#,
                "POST /messages/conversations/group-1/pin -",
                "POST /messages/conversations/group-1/unpin -",
                "POST /messages/conversations/group-1/mute -",
                "POST /messages/conversations/group-1/unmute -",
                "POST /messages/conversations/group-1/archive -",
                "POST /messages/conversations/group-1/unarchive -",
                r#"POST /messages/conversations/group-1/mark-read {"up_to_message_id":14}"#,
                "POST /messages/conversations/group-1/mark-read -",
            ]
        );
        // Refused before sending: not an emoji, bad ids.
        let before = site.calls().len();
        assert_eq!(
            react(&site, "group-1", 11, "lol").await,
            Err(Error::Rejected)
        );
        assert_eq!(react(&site, "group-1", 11, "").await, Err(Error::Rejected));
        assert_eq!(delete(&site, "group-1", 0).await, Err(Error::Rejected));
        assert_eq!(delete(&site, "../x", 1).await, Err(Error::Rejected));
        assert_eq!(site.calls().len(), before);
        // An edit or reaction answer without its fields is refused.
        let site = Fixture::answering(json!({"success":true}));
        assert_eq!(edit(&site, "g", 1, "x").await, Err(Error::Invalid));
        assert_eq!(react(&site, "g", 1, "👍").await, Err(Error::Invalid));
        let site = Fixture::answering(json!("ok"));
        assert_eq!(delete(&site, "g", 1).await, Err(Error::Invalid));
    }

    #[tokio::test]
    async fn friends_requests_block_and_compose() {
        let site = Fixture::new(|_, path, body| {
            Ok(match path {
                "/user/NuKleZ/friends" => json!({"success":true,"friends":[
                    {"id":2,"username":"lockjaw","avatarUrl":"/uploads/avatars/l.png","presence":"online","lastSeen":"Online now"},
                    {"id":4,"username":"mira","avatarUrl":null,"presence":"offline","lastSeen":"2 hours ago"}]}),
                "/friends/pending" => json!({"success":true,"pendingRequests":[
                    {"id":9,"username":"dez","avatarUrl":null,"presence":"offline","lastSeen":"Offline","requestSent":"2 days ago","notificationId":77}]}),
                "/messages/compose" => {
                    assert_eq!(body.unwrap()["recipients"], json!(["praxis"]));
                    json!({"success":true,"conversationId":"direct-praxis","reused":false})
                }
                p if p.starts_with("/messages/compose/search-users") => {
                    json!({"users":[{"id":5,"username":"praxis","avatar":null,"presence":"idle"}]})
                }
                _ => json!({"success":true}),
            })
        });
        let me = User {
            id: 1,
            username: "NuKleZ".into(),
        };
        let people = people_now(&site, &me).await.unwrap();
        assert_eq!(people.friends.len(), 2);
        assert_eq!(
            people.friends[0].avatar.as_deref(),
            Some("/uploads/avatars/l.png")
        );
        assert_eq!(people.friends[1].last_seen.as_deref(), Some("2 hours ago"));
        let request = people.requests[0].clone();
        assert_eq!(request.person.username, "dez");
        assert_eq!(
            (request.sent.as_str(), request.notification_id),
            ("2 days ago", Some(77))
        );
        answer(&site, &request, true).await.unwrap();
        let mut unnumbered = request.clone();
        unnumbered.notification_id = None;
        answer(&site, &unnumbered, false).await.unwrap();
        block(&site, 9, true).await.unwrap();
        block(&site, 9, false).await.unwrap();
        let found = search_people(&site, "pra x").await.unwrap();
        assert_eq!(found[0].username, "praxis");
        assert_eq!(
            compose(
                &site,
                &["praxis".into()],
                "Scrim Wednesday?",
                "desktop-9-cc"
            )
            .await,
            Ok(("direct-praxis".into(), false))
        );
        let calls: Vec<_> = site
            .calls()
            .into_iter()
            .map(|(m, p, b)| format!("{m} {p} {}", b.map_or("-".into(), |b| canon(&b))))
            .collect();
        assert_eq!(
            calls,
            [
                "GET /user/NuKleZ/friends -",
                "GET /friends/pending -",
                r#"POST /friends/accept {"friendUsername":"dez","notificationId":77}"#,
                r#"POST /friends/reject {"friendUsername":"dez"}"#,
                "POST /users/9/block -",
                "POST /users/9/unblock -",
                "GET /messages/compose/search-users?q=pra%20x -",
                r#"POST /messages/compose {"clientMsgId":"desktop-9-cc","message":"Scrim Wednesday?","recipients":["praxis"]}"#,
            ]
        );
        // Refused before sending.
        let before = site.calls().len();
        for to in [
            vec![],
            vec!["two words".to_owned()],
            vec!["x".to_owned(); 21],
        ] {
            assert_eq!(compose(&site, &to, "hi", "c").await, Err(Error::Rejected));
        }
        assert_eq!(
            compose(&site, &["praxis".into()], " ", "c").await,
            Err(Error::Rejected)
        );
        assert_eq!(search_people(&site, "  ").await, Err(Error::Rejected));
        assert_eq!(block(&site, 0, true).await, Err(Error::Rejected));
        assert_eq!(site.calls().len(), before);
        // Malformed people are refused.
        for reply in [
            json!({"friends":[{"id":2,"username":"lockjaw","presence":"busy"}]}),
            json!({"friends":[{"id":"2","username":"lockjaw"}]}),
            json!({"friends":vec![json!({"id":2,"username":"a"}); MAX_FRIENDS + 1]}),
            json!({"friends":[{"id":2,"username":"a","lastSeen":"x".repeat(65)}]}),
        ] {
            let site = Fixture::answering(reply);
            assert_eq!(friends(&site, &me).await, Err(Error::Invalid));
        }
        let site = Fixture::answering(json!({"pendingRequests":[{"id":9,"username":"dez"}]}));
        assert_eq!(requests(&site).await, Err(Error::Invalid));
        let site = Fixture::answering(json!({"conversationId":"../x","reused":false}));
        assert_eq!(
            compose(&site, &["praxis".into()], "hi", "c").await,
            Err(Error::Invalid)
        );
    }

    #[tokio::test]
    async fn account_failures_map_to_inbox_errors() {
        for (from, to) in [
            (AccountError::Refused, Error::SignedOut),
            (AccountError::Expired, Error::SignedOut),
            (AccountError::Network, Error::Network),
            (AccountError::Conflict, Error::Network),
            (AccountError::Invalid, Error::Invalid),
            (AccountError::Storage, Error::Storage),
        ] {
            let site = Fixture::new(move |_, _, _| Err(from));
            assert_eq!(conversations(&site, Filter::All, "", 1).await, Err(to));
        }
    }

    #[test]
    fn timestamps() {
        assert_eq!(timestamp("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(timestamp("2000-03-01T00:00:00.5Z"), Some(951_868_800));
        assert_eq!(timestamp("2024-02-29T12:00:00+10:30"), Some(1_709_170_200));
        assert_eq!(timestamp("2024-02-29T12:00:00-01:00"), Some(1_709_211_600));
        for bad in [
            "2023-02-29T12:00:00Z",
            "2024-13-01T00:00:00Z",
            "2024-01-01T24:00:00Z",
            "2024-01-01T00:00:00",
            "2024-01-01T00:00:00.Z",
            "2024-01-01T00:00:00+1:00",
            "2024-01-01T00:00:00+24:00",
            "1969-12-31T23:59:59Z",
            "２０２４-01-01T00:00:00Z",
            "+2024-01-01T00:00:00Z",
            "",
        ] {
            assert_eq!(timestamp(bad), None, "{bad}");
        }
    }

    fn msg(id: u64, text: &str) -> Message {
        Message {
            id,
            text: text.into(),
            deleted: false,
            edited_at: None,
            media: vec![],
            sender_id: Some(1),
            sender: None,
            sender_avatar: None,
            created_at: 0,
            system: false,
            client_msg_id: None,
            reactions: vec![],
            reply_to: None,
            pending_attachments: 0,
        }
    }

    #[test]
    fn polls_and_older_pages_merge() {
        let mut shown = vec![msg(1, "a"), msg(2, "b"), msg(3, "c")];
        merge(&mut shown, vec![msg(2, "b edited"), msg(4, "d")]);
        let ids: Vec<_> = shown.iter().map(|m| (m.id, m.text.as_str())).collect();
        assert_eq!(ids, [(1, "a"), (2, "b edited"), (4, "d")]);
        merge(&mut shown, vec![]);
        assert_eq!(shown.len(), 3);
        prepend(&mut shown, vec![msg(0, "z"), msg(1, "dup")]);
        let ids: Vec<_> = shown.iter().map(|m| (m.id, m.text.as_str())).collect();
        assert_eq!(ids, [(0, "z"), (1, "a"), (2, "b edited"), (4, "d")]);
    }

    #[test]
    fn backoff_doubles_to_a_ceiling() {
        let s = Duration::from_secs;
        assert_eq!(backoff(s(5), 0), s(5));
        assert_eq!(backoff(s(5), 1), s(10));
        assert_eq!(backoff(s(5), 3), s(40));
        assert_eq!(backoff(s(5), 10), MAX_BACKOFF);
        assert_eq!(backoff(s(15), u32::MAX), MAX_BACKOFF);
    }

    /// A poll whose fetches answer from `script` in turn, then never again.
    fn scripted(
        script: Vec<Result<u32, Error>>,
        ended: watch::Receiver<u64>,
    ) -> (
        mpsc::Receiver<Result<u32, Error>>,
        tokio::task::JoinHandle<()>,
    ) {
        let (tx, rx) = mpsc::channel(4);
        let script = Arc::new(Mutex::new(script.into_iter()));
        let task = tokio::spawn(poll_loop(
            || THREAD_EVERY,
            ended,
            move || {
                let next = script.lock().unwrap().next();
                async move {
                    match next {
                        Some(result) => result,
                        None => std::future::pending().await,
                    }
                }
            },
            tx,
            Nudge::default(),
        ));
        (rx, task)
    }

    #[tokio::test(start_paused = true)]
    async fn polls_on_the_interval_and_back_off_after_failures() {
        let (_signal, ended) = watch::channel(0u64);
        let start = tokio::time::Instant::now();
        let (mut rx, _task) = scripted(
            vec![
                Ok(1),
                Err(Error::Network),
                Err(Error::Invalid),
                Ok(2),
                Ok(3),
            ],
            ended,
        );
        let mut seen = Vec::new();
        for _ in 0..5 {
            let value = rx.recv().await.unwrap();
            seen.push((value, start.elapsed().as_secs()));
        }
        assert_eq!(
            seen,
            [
                (Ok(1), 0),
                (Err(Error::Network), 5),
                (Err(Error::Invalid), 15),
                (Ok(2), 35),
                (Ok(3), 40),
            ]
        );
    }

    /// The live connection can report a change while its own fetch is in
    /// flight (the website says "seen" before it answers): that fetch must
    /// finish, or a conversation the website keeps reporting never loads.
    #[tokio::test(start_paused = true)]
    async fn a_nudge_lets_the_fetch_in_flight_finish_and_asks_once_more() {
        let (_signal, ended) = watch::channel(0u64);
        let (tx, mut rx) = mpsc::channel(4);
        let nudge = Nudge::default();
        let script = Arc::new(Mutex::new(
            vec![Ok(1), Ok(2), Err(Error::TooMany(60)), Ok(3)].into_iter(),
        ));
        let _task = Cancel(
            tokio::spawn(poll_loop(
                || THREAD_EVERY,
                ended,
                move || {
                    let next = script.lock().unwrap().next();
                    async move {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        match next {
                            Some(result) => result,
                            None => std::future::pending().await,
                        }
                    }
                },
                tx,
                nudge.clone(),
            ))
            .abort_handle(),
        );
        let start = tokio::time::Instant::now();
        tokio::task::yield_now().await;
        // Asked three times during the first fetch: one more follows it.
        (0..3).for_each(|_| nudge.now());
        assert_eq!(rx.recv().await, Some(Ok(1)));
        assert_eq!(start.elapsed().as_secs(), 1);
        assert_eq!(rx.recv().await, Some(Ok(2)));
        assert_eq!(start.elapsed().as_secs(), 2);
        // Nothing asked: the next comes on the interval.
        assert_eq!(rx.recv().await, Some(Err(Error::TooMany(60))));
        assert_eq!(start.elapsed().as_secs(), 8);
        // Asked during the website's limit: not before it has passed.
        nudge.now();
        assert_eq!(rx.recv().await, Some(Ok(3)));
        assert_eq!(start.elapsed().as_secs(), 69);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refresh_waits_out_the_websites_limit() {
        let (_signal, ended) = watch::channel(0u64);
        let start = tokio::time::Instant::now();
        let (mut rx, _task) = scripted(
            vec![
                Ok(1),
                Err(Error::TooMany(60)),
                Ok(2),
                Err(Error::Limited(Limit::Voice, 240)),
                Ok(3),
            ],
            ended,
        );
        let mut seen = Vec::new();
        for _ in 0..5 {
            let value = rx.recv().await.unwrap();
            seen.push((value, start.elapsed().as_secs()));
        }
        assert_eq!(
            seen,
            [
                (Ok(1), 0),
                (Err(Error::TooMany(60)), 5),
                (Ok(2), 65),
                (Err(Error::Limited(Limit::Voice, 240)), 70),
                (Ok(3), 310),
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn refreshes_are_rare_while_the_live_connection_is_up() {
        assert_eq!(refresh_every(THREAD_EVERY, false), THREAD_EVERY);
        assert_eq!(refresh_every(THREAD_EVERY, true), LIVE_EVERY);
        assert_eq!(refresh_every(LIST_EVERY, true), LIVE_EVERY);
        assert_eq!(refresh_every(SUMMARY_EVERY, true), LIVE_EVERY);
        // Never more often than a view asks on its own.
        assert_eq!(refresh_every(FULL_LIST_EVERY, true), FULL_LIST_EVERY);

        // The gap is read before each wait, so a connection that comes up
        // or drops changes the pace after the wait already running. (The
        // views start their refreshes again when it drops, so they do not
        // sit that wait out.)
        let live = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (_signal, ended) = watch::channel(0u64);
        let (tx, mut rx) = mpsc::channel(4);
        let up = live.clone();
        let count = Arc::new(AtomicUsize::new(0));
        let n = count.clone();
        let _task = Cancel(
            tokio::spawn(poll_loop(
                move || refresh_every(THREAD_EVERY, up.load(Ordering::Relaxed)),
                ended,
                move || {
                    let n = n.fetch_add(1, Ordering::SeqCst);
                    async move { Ok(n) }
                },
                tx,
                Nudge::default(),
            ))
            .abort_handle(),
        );
        let start = tokio::time::Instant::now();
        let mut at = Vec::new();
        for round in 0..5 {
            rx.recv().await.unwrap().unwrap();
            at.push(start.elapsed().as_secs());
            if round == 2 {
                live.store(false, Ordering::Relaxed);
            }
        }
        assert_eq!(at, [0, 60, 120, 180, 185]);
    }

    #[tokio::test(start_paused = true)]
    async fn sign_out_stops_polling_even_mid_request() {
        // Signed out while waiting for the next round.
        let (signal, ended) = watch::channel(0u64);
        let (mut rx, task) = scripted(vec![Ok(1), Ok(2)], ended);
        assert_eq!(rx.recv().await, Some(Ok(1)));
        signal.send_modify(|n| *n += 1);
        assert_eq!(rx.recv().await, Some(Err(Error::SignedOut)));
        assert_eq!(rx.recv().await, None);
        task.await.unwrap();
        // Signed out while a request is in flight: its answer never shows.
        let (signal, ended) = watch::channel(0u64);
        let (mut rx, task) = scripted(vec![Ok(1)], ended);
        assert_eq!(rx.recv().await, Some(Ok(1)));
        tokio::time::sleep(THREAD_EVERY * 2).await;
        signal.send_modify(|n| *n += 1);
        assert_eq!(rx.recv().await, Some(Err(Error::SignedOut)));
        assert_eq!(rx.recv().await, None);
        task.await.unwrap();
        // The account itself reports the sign-in is gone.
        let (_signal, ended) = watch::channel(0u64);
        let (mut rx, task) = scripted(vec![Err(Error::SignedOut), Ok(2)], ended);
        assert_eq!(rx.recv().await, Some(Err(Error::SignedOut)));
        assert_eq!(rx.recv().await, None);
        task.await.unwrap();
        // The profile closing counts as signing out.
        let (signal, ended) = watch::channel(0u64);
        let (mut rx, task) = scripted(vec![Ok(1), Ok(2)], ended);
        assert_eq!(rx.recv().await, Some(Ok(1)));
        drop(signal);
        assert_eq!(rx.recv().await, Some(Err(Error::SignedOut)));
        task.await.unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_a_poll_cancels_its_request() {
        struct Flag(Arc<AtomicUsize>);
        impl Drop for Flag {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(AtomicUsize::new(0));
        let (_signal, ended) = watch::channel(0u64);
        let (tx, rx) = mpsc::channel(4);
        let (d, s) = (dropped.clone(), started.clone());
        let task = tokio::spawn(poll_loop(
            || LIST_EVERY,
            ended,
            move || {
                let flag = Flag(d.clone());
                s.fetch_add(1, Ordering::SeqCst);
                async move {
                    let _flag = flag;
                    std::future::pending::<Result<u32, Error>>().await
                }
            },
            tx,
            Nudge::default(),
        ));
        let poll = Poll {
            rx,
            nudge: Nudge::default(),
            _task: Cancel(task.abort_handle()),
        };
        tokio::task::yield_now().await;
        assert_eq!(started.load(Ordering::SeqCst), 1);
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
        drop(poll);
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
        // A reader that went away also ends the loop.
        let (_signal, ended) = watch::channel(0u64);
        let (rx, task) = scripted(vec![Ok(1), Ok(2)], ended);
        drop(rx);
        task.await.unwrap();
    }

    /// The website through the account: refreshes on 401 and signs out
    /// when the refresh is refused.
    #[derive(Clone, Default)]
    struct Website {
        refreshes: Arc<AtomicUsize>,
        refuse_refresh: Arc<std::sync::atomic::AtomicBool>,
        revoked: Arc<std::sync::atomic::AtomicBool>,
    }
    impl Api for Website {
        async fn post(
            &self,
            path: &'static str,
            _: Value,
            _: Option<&str>,
        ) -> Result<Value, AccountError> {
            assert_eq!(path, "/auth/refresh");
            if self.refuse_refresh.load(Ordering::SeqCst) {
                return Err(AccountError::Refused);
            }
            let n = self.refreshes.fetch_add(1, Ordering::SeqCst);
            Ok(json!({"accessToken":format!("access-{n}"),"refreshToken":format!("refresh-{n}")}))
        }
        async fn call(
            &self,
            method: Method,
            path: String,
            _: Option<Value>,
            access: &str,
        ) -> Result<Value, AccountError> {
            assert_eq!(method, Method::GET);
            assert!(path.starts_with("/messages/conversations?"));
            // The first token has been revoked by the website.
            if access == "access-0" || self.revoked.load(Ordering::SeqCst) {
                return Err(AccountError::Refused);
            }
            Ok(list(vec![conv("group-1")], false))
        }
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn expired_access_refreshes_once_and_refused_refresh_signs_out() {
        use invid_engine::handoff;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut source = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{
            "invid.session":json!({"user":{"id":1,"username":"NuKleZ"},"refreshToken":"first"}).to_string()},
            "records":[],"packs":[]}))
        .unwrap();
        std::fs::write(
            root.join(handoff::FILE),
            handoff::seal(&mut source).unwrap().as_slice(),
        )
        .unwrap();
        let profile = Arc::new(NativeProfile::open(root).unwrap());
        let signed = Signed {
            profile: profile.clone(),
            user: 1,
            api: Website::default(),
        };
        let page = conversations(&signed, Filter::All, "", 1).await.unwrap();
        assert_eq!(page.items[0].id, "group-1");
        // One refresh to get a token, one more after the 401.
        assert_eq!(signed.api.refreshes.load(Ordering::SeqCst), 2);
        conversations(&signed, Filter::All, "", 1).await.unwrap();
        assert_eq!(signed.api.refreshes.load(Ordering::SeqCst), 2);
        // Another account's request is never sent with this sign-in.
        let other = Signed {
            user: 2,
            ..signed.clone()
        };
        assert_eq!(
            conversations(&other, Filter::All, "", 1).await,
            Err(Error::SignedOut)
        );
        // A poll running when the sign-in is refused ends with SignedOut.
        let ended = profile.sign_outs().await;
        let (tx, mut rx) = mpsc::channel(4);
        let poller = signed.clone();
        let task = tokio::spawn(poll_loop(
            || Duration::from_millis(10),
            ended,
            move || {
                let c = poller.clone();
                async move { conversations(&c, Filter::All, "", 1).await }
            },
            tx,
            Nudge::default(),
        ));
        assert!(rx.recv().await.unwrap().is_ok());
        // The website revokes the sign-in: the next round's 401 asks for a
        // refresh, which is refused, so the account signs out.
        signed.api.refuse_refresh.store(true, Ordering::SeqCst);
        signed.api.revoked.store(true, Ordering::SeqCst);
        assert_eq!(rx.recv().await, Some(Err(Error::SignedOut)));
        assert_eq!(rx.recv().await, None);
        task.await.unwrap();
        assert!(profile.remembered().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn sender_avatar_and_pending_attachments() {
        let raw = with(
            &messages()[1],
            "/senderAvatar",
            Some(json!("https://invid.au/uploads/avatars/lockjaw.png")),
        );
        let raw = with(&raw, "/pendingAttachments", Some(json!([{}, {}])));
        let m = message(&raw).unwrap();
        assert_eq!(
            m.sender_avatar.as_deref(),
            Some("/uploads/avatars/lockjaw.png")
        );
        assert_eq!(m.pending_attachments, 2);
        // Off-site and default pictures show the default; the message stays.
        for other in [
            json!("https://evil.example/x.png"),
            json!("/uploads/avatars/default.png"),
            Value::Null,
        ] {
            let m = message(&with(&messages()[1], "/senderAvatar", Some(other))).unwrap();
            assert_eq!(m.sender_avatar, None);
        }
        // An odd value never drops the message.
        for bad in [
            json!(5),
            json!("x".repeat(3000)),
            json!("/uploads/avatars/a\nb"),
        ] {
            let m = message(&with(&messages()[1], "/senderAvatar", Some(bad))).unwrap();
            assert_eq!(m.sender_avatar, None);
        }
        let many = with(
            &messages()[1],
            "/pendingAttachments",
            Some(json!(vec![json!({}); 11])),
        );
        assert_eq!(
            message(&many).unwrap().pending_attachments,
            MAX_MEDIA as u32
        );
        let odd = with(&messages()[1], "/pendingAttachments", Some(json!("x")));
        assert_eq!(message(&odd).unwrap().pending_attachments, 0);
    }

    #[tokio::test]
    async fn unread_summary_matches_the_website() {
        let site =
            Fixture::answering(json!({"notificationsUnread": 2, "messagesUnread": 3, "total": 5}));
        assert_eq!(
            summary(&site).await.unwrap(),
            Summary {
                messages: 3,
                notifications: 2
            }
        );
        assert_eq!(site.only(), (Method::GET, "/unread-summary".into(), None));
        for bad in [
            json!({"messagesUnread": 3}),
            json!({"messagesUnread": -1, "notificationsUnread": 0}),
            json!({"messagesUnread": "3", "notificationsUnread": 0}),
            json!([]),
            json!({"messagesUnread": 2_000_000, "notificationsUnread": 0}),
        ] {
            assert_eq!(summary(&Fixture::answering(bad)).await, Err(Error::Invalid));
        }
    }

    fn notes() -> Value {
        json!({"items": [
            {"id": 1, "is_read": 0, "created_at": "2026-12-16T10:00:00Z", "category": {"icon": "emoji_events"},
             "ui": {"text": "Quarterfinal scheduled for Saturday 8:00 PM", "link": "/matches/1"}},
            {"id": 2, "is_read": 1, "created_at": "2026-12-16T08:00:00Z", "category": {"icon": "forum"},
             "ui": {"text": "New reply in Map pool feedback", "link": null}},
            {"id": 3, "is_read": true, "created_at": "yesterday", "category": null, "ui": null},
            {"id": 4, "is_read": false, "created_at": "2026-12-16T08:00:00Z",
             "ui": {"text": "Off site", "link": "https://evil.example/x"}},
        ]})
    }

    #[tokio::test]
    async fn notifications_list_open_and_read_all() {
        let site = Fixture::answering(notes());
        let rows = notifications(&site).await.unwrap();
        assert_eq!(
            site.only(),
            (Method::GET, "/notifications?limit=25".into(), None)
        );
        assert_eq!(rows.len(), 4);
        assert!(rows[0].unread && !rows[1].unread && !rows[2].unread && rows[3].unread);
        assert_eq!(rows[0].icon.as_deref(), Some("emoji_events"));
        assert_eq!(rows[0].link.as_deref(), Some("/matches/1"));
        assert_eq!(rows[0].created_at, timestamp("2026-12-16T10:00:00Z"));
        assert_eq!(
            (
                rows[2].icon.as_ref(),
                rows[2].text.as_ref(),
                rows[2].created_at
            ),
            (None, None, None)
        );
        assert_eq!(rows[3].link, None);
        assert_eq!(rows[3].text.as_deref(), Some("Off site"));

        let first = notes()["items"][0].clone();
        // An unusable id or read state skips the row; the others stay.
        for (pointer, bad) in [
            ("/is_read", json!(2)),
            ("/is_read", json!("0")),
            ("/id", json!(0)),
            ("/id", json!(-1)),
            ("/id", Value::Null),
        ] {
            let site = Fixture::answering(
                json!({"items": [with(&first, pointer, Some(bad)), notes()["items"][1]]}),
            );
            let rows = notifications(&site).await.unwrap();
            assert_eq!(
                rows.iter().map(|r| r.id).collect::<Vec<_>>(),
                vec![2],
                "{pointer}"
            );
        }
        // Odd presentation fields degrade within the row.
        async fn odd_row(first: &Value, pointer: &str, bad: Value) -> Notification {
            let site = Fixture::answering(json!({"items": [with(first, pointer, Some(bad))]}));
            notifications(&site).await.unwrap().remove(0)
        }
        let odd = |pointer: &'static str, bad: Value| {
            let first = first.clone();
            async move { odd_row(&first, pointer, bad).await }
        };
        assert_eq!(odd("/category/icon", json!("<b>")).await.icon, None);
        assert_eq!(
            odd("/category/icon", json!("a".repeat(65))).await.icon,
            None
        );
        assert_eq!(
            odd("/ui/text", json!("a\u{202E}b\u{7}\nc"))
                .await
                .text
                .as_deref(),
            Some("ab c")
        );
        assert_eq!(
            odd("/ui/text", json!("x".repeat(1500)))
                .await
                .text
                .unwrap()
                .chars()
                .count(),
            1000
        );
        assert_eq!(odd("/ui/text", json!(5)).await.text, None);
        let row = odd("/ui", json!("text")).await;
        assert_eq!((row.text, row.link), (None, None));
        assert_eq!(odd("/ui/link", json!("//evil.example")).await.link, None);
        assert!(
            notifications(&Fixture::answering(json!({"items": "x"})))
                .await
                .is_err()
        );
        assert!(notifications(&Fixture::answering(json!([]))).await.is_err());
        let many = json!({"items": vec![first.clone(); MAX_PAGE + 1]});
        assert_eq!(
            notifications(&Fixture::answering(many)).await,
            Err(Error::Invalid)
        );
        assert_eq!(
            notifications(&Fixture::answering(json!({}))).await,
            Ok(vec![])
        );

        let site = Fixture::answering(json!({"success": true}));
        open_notification(&site, 7).await.unwrap();
        read_all_notifications(&site).await.unwrap();
        assert_eq!(
            site.calls(),
            vec![
                (Method::POST, "/notifications/7/open".into(), None),
                (Method::POST, "/notifications/read-all".into(), None),
            ]
        );
        assert_eq!(open_notification(&site, 0).await, Err(Error::Rejected));
        assert_eq!(
            read_all_notifications(&Fixture::answering(json!([1]))).await,
            Err(Error::Invalid)
        );
    }

    #[test]
    fn site_links_stay_on_the_website() {
        assert_eq!(
            site_path("/matches/1?x=2#y").as_deref(),
            Some("/matches/1?x=2#y")
        );
        assert_eq!(
            site_path("https://invid.au/profile/id/3").as_deref(),
            Some("/profile/id/3")
        );
        for bad in [
            "https://evil.example/",
            "//evil.example/x",
            "matches/1",
            "/a b",
            "/a\\b",
            "javascript:alert(1)",
            "https://invid.au.evil/x",
            "",
        ] {
            assert_eq!(site_path(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn add_people_and_leave() {
        let site = Fixture::answering(json!({"success": true, "addedUsernames": ["mira"]}));
        let added = add_participants(&site, "group-1", &["mira".into(), "praxis".into()])
            .await
            .unwrap();
        assert_eq!(added, vec!["mira".to_owned()]);
        assert_eq!(
            site.only(),
            (
                Method::POST,
                "/messages/conversations/group-1/participants".into(),
                Some(json!({"usernames": ["mira", "praxis"]}))
            )
        );
        for bad in [
            vec![],
            vec!["bad name".to_owned()],
            vec!["a".to_owned(); 21],
        ] {
            assert_eq!(
                add_participants(&site, "group-1", &bad).await,
                Err(Error::Rejected)
            );
        }
        assert_eq!(
            add_participants(&site, "../x", &["mira".into()]).await,
            Err(Error::Rejected)
        );
        let hostile = Fixture::answering(json!({"addedUsernames": ["<script>"]}));
        assert_eq!(
            add_participants(&hostile, "g", &["mira".into()]).await,
            Err(Error::Invalid)
        );

        let site = Fixture::answering(json!({"success": true}));
        leave(&site, "group-1").await.unwrap();
        assert_eq!(
            site.only(),
            (
                Method::POST,
                "/messages/conversations/group-1/leave".into(),
                None
            )
        );
        assert_eq!(leave(&site, "a/b").await, Err(Error::Rejected));
        assert_eq!(
            leave(&Fixture::answering(json!({"success": false})), "g").await,
            Ok(())
        );
    }

    #[test]
    fn announcements_follow_1_0_0() {
        let rows: Vec<Conversation> = [
            conv("group-1"),
            with(
                &with(
                    &conv("direct-2"),
                    "/conversationType",
                    Some(json!("direct")),
                ),
                "/lastMessageAt",
                Some(json!("2026-12-07T11:00:00Z")),
            ),
            with(
                &with(&conv("mine"), "/lastSenderId", Some(json!(1))),
                "/lastMessageAt",
                Some(json!("2026-12-08T11:00:00Z")),
            ),
        ]
        .iter()
        .map(|v| conversation(v).unwrap())
        .collect();
        let a = announcement(&rows, 1).unwrap();
        assert_eq!(
            (a.conversation.as_str(), a.title.as_str()),
            ("direct-2", "lockjaw")
        );
        assert_eq!(a.body, "Server is live, join when ready.");
        let group = announcement(&rows[..1], 1).unwrap();
        assert_eq!(group.title, "lockjaw (ANZ Open — Div 1)");
        let mut muted = rows.clone();
        muted[1].muted = true;
        assert_eq!(announcement(&muted, 1), None);
        let mut long = rows[..1].to_vec();
        long[0].last_message = Some("é".repeat(300));
        assert_eq!(announcement(&long, 1).unwrap().body.chars().count(), 180);
        long[0].last_message = Some("  ".into());
        assert_eq!(announcement(&long, 1).unwrap().body, "Sent an attachment");
        assert_eq!(announcement(&rows[2..], 1), None);
        assert_eq!(
            my_avatar(&rows, 2).as_deref(),
            Some("/uploads/avatars/lockjaw.png")
        );
        assert_eq!(my_avatar(&rows, 1), None);
    }
}
