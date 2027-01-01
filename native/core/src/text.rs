//! Encrypted text channels: the durable archive (text epochs wrapped for
//! each device, docs/e2ee.md) and the live MLS reader group the server asks
//! for on every new message (docs/native-communications.md). The engine
//! holds the MLS groups; this module holds epoch secrets, decides whom to
//! trust, and opens and seals messages. Nothing is ever sent in plain text.
mod activity;
mod channel_files;
pub mod embed;
pub(crate) mod files;
pub mod highlight;
mod listen;
pub mod markup;
pub mod search;
pub(crate) mod webhook;
use crate::asked::{Asked, Denied, Page, Why};
use crate::{
    command::Invocation,
    device::Bundle,
    e2ee::{self, Commit, DeviceKeys, Sealed, Secret},
    migration::NativeProfile,
    pins::{Trust, Verdict},
};
pub use activity::{Alert, Badge};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
pub use embed::{Embed, PictureSlot};
pub use listen::{Changed, Incoming, Listener, Missed, MissedCounts};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinSet,
};
use zeroize::Zeroizing;

/// The person or bot a `<@...>` token names, from what is between the marks.
pub fn mentioned_user(token: &str) -> Option<u64> {
    crate::mentions::user_id(token)
}

/// Request IDs from here up are text's; lower ones are the session's.
pub(crate) const IDS: u64 = 1 << 40;
/// A text epoch older than this is replaced by the next person to send.
const ROTATE_MS: u64 = 24 * 60 * 60 * 1000;
/// How long a sender waits for someone to share the newest key.
const SHARE_WAIT: Duration = Duration::from_secs(5);
/// How often a channel's keys are asked for again while a message waits.
const REFETCH: Duration = Duration::from_secs(10);
/// A key asked for this long was never shared with this device.
const UNSHARED: Duration = Duration::from_secs(120);
/// How long a roster may wait for the device list that names its members.
const PINS: Duration = Duration::from_secs(5);
/// The most messages the server puts in a page of history.
const PAGE_MAX: usize = 100;
/// How many messages of a channel are loaded to get back to one of them.
const REACH_MAX: usize = 5000;
const REPLY: Duration = Duration::from_secs(20);
/// The longest message, in characters of plain text, the server takes.
pub const MAX_BODY: usize = 4000;

/// What the selected text channel shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextView {
    pub badges: Arc<HashMap<String, Badge>>,
    pub channel: Option<String>,
    /// Oldest first.
    pub messages: Arc<Vec<Message>>,
    /// History is being fetched.
    pub loading: bool,
    pub has_before: bool,
    pub pins: Option<Arc<Vec<Message>>>,
    pub parent: Option<String>,
    pub thread: Option<Thread>,
    pub started_thread: bool,
    pub threads: Option<Arc<Vec<Thread>>>,
    pub archived: bool,
    pub can_create: bool,
    pub can_attach: bool,
    pub saving: bool,
    pub last_read: u64,
    /// An edit or a message without a number is on its way.
    pub sending: bool,
    /// What became of each `Request::Post`, by its number, whichever
    /// channel is open: the latest few finished ones are kept.
    pub sends: Arc<BTreeMap<u64, Sending>>,
    pub completed: u64,
    /// Success of the last completed write, independent of unrelated notices.
    pub write_ok: bool,
    /// New messages (not edits) the server accepted from this device in
    /// the open channel: the Message sent sound plays as it grows.
    pub sent: u64,
    pub can_manage: bool,
    pub can_react: bool,
    /// Polls may be posted here (`poll.create`, on a server that has polls).
    pub can_poll: bool,
    /// Bots may be asked for things here (`command.use`, on a server that has
    /// slash commands): see `voice::Command::Invoke`.
    pub can_command: bool,
    /// The last thing that went wrong, in words for the person.
    pub notice: Option<String>,
    /// The server keeps a history device: its operator can read text history.
    pub operator_reads: bool,
    /// The open channel has a webhook, so the server holds its newest keys
    /// and can read it. Never so of a thread.
    pub webhook_reads: bool,
    /// It has none, but the server was given the key it is written with now,
    /// so it can read it until the next key.
    pub webhook_still_reads: bool,
    /// The server's webhook device isn't the one pinned here: what it posts
    /// is refused and it is given no key.
    pub webhook_key_changed: bool,
    /// The latest message that may raise a desktop notification.
    pub alert: Option<Arc<Alert>>,
    /// The server-wide search (`voice::Command::Search`).
    pub search: Arc<search::Status>,
    /// The number of the last `Request::Show` that finished: its message is
    /// in `messages` now, or can't be shown.
    pub reached: u64,
}

/// What a reply answers, in a line, for when the original isn't loaded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quote {
    /// The original's author: 0 and no name when it can't be shown.
    pub author_id: u64,
    pub kind: AuthorKind,
    /// Their account name, or what a webhook called itself.
    pub author: String,
    /// Its first words, or why there are none.
    pub words: String,
}

impl Quote {
    fn plain(words: &str) -> Self {
        Self {
            words: words.into(),
            ..Default::default()
        }
    }

    /// "ana · in 5", with the name `view` shows for the author; for one that
    /// isn't a person, "Deploys (webhook) · all green".
    pub fn line(&self, view: &crate::session::View) -> String {
        if self.author.is_empty() {
            return self.words.clone();
        }
        let author = view.shown_author(self.kind, self.author_id, &self.author);
        format!("{} · {}", self.kind.named(author), self.words)
    }
}

/// What wrote a message.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AuthorKind {
    #[default]
    Person,
    /// An outside service posting to a webhook's address.
    Webhook,
    /// A program that is a member of the server.
    Bot,
}

impl AuthorKind {
    /// What the server says an author or a member is, by its `kind` or its
    /// number, which no person has. A webhook's is settled with its message,
    /// which only the server's own device can have sealed.
    pub(crate) fn of(who: &Value) -> Self {
        let id = who["id"].as_u64().or_else(|| who["userId"].as_u64());
        match who["kind"] == "bot" || id.is_some_and(crate::bot::is_id) {
            true => Self::Bot,
            false => Self::Person,
        }
    }

    /// What to call one that isn't a person, beside its name.
    pub fn word(self) -> Option<&'static str> {
        match self {
            Self::Person => None,
            Self::Webhook => Some("webhook"),
            Self::Bot => Some("bot"),
        }
    }

    /// Its name where there is one line for it and more: one that isn't a
    /// person may call itself anything, so it is cut to leave room.
    pub fn short_name(self, name: &str) -> String {
        const MAX: usize = 32;
        if self == Self::Person || name.chars().count() <= MAX {
            return name.to_owned();
        }
        let cut: String = name.chars().take(MAX - 1).collect();
        format!("{}…", cut.trim_end())
    }

    /// [`Self::short_name`] with what it is, where there is no tag to say
    /// it: "Deploys (webhook)".
    pub fn named(self, name: &str) -> String {
        let name = self.short_name(name);
        match self.word() {
            Some(word) => format!("{name} ({word})"),
            None => name,
        }
    }

    /// What is read in its messages besides everyone's formatting.
    pub fn markup(self) -> markup::Options {
        markup::Options {
            masked_links: self != Self::Person,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub id: u64,
    pub author: String,
    pub author_id: u64,
    pub kind: AuthorKind,
    /// The name a webhook gave itself for this message, to show in place of
    /// `author` (`View::message_author`). Several may post under one
    /// `author_id`.
    pub shown_name: Option<String>,
    /// The picture it gave itself, in `pictures`, in place of
    /// `author_avatar`.
    pub shown_picture: Option<usize>,
    /// The author's picture as the server knew it (an `/uploads/avatars/`
    /// path; fetch with `Discovery::avatars`). Their name colour comes
    /// from `Community::author_colour`.
    pub author_avatar: Option<String>,
    /// When the server took it, in ms since the epoch.
    pub created_at: u64,
    pub edited: bool,
    pub mine: bool,
    pub reply_to: Option<u64>,
    pub quote: Option<Quote>,
    pub filenames: Vec<String>,
    pub pinned: bool,
    pub reactions: Vec<(String, usize, bool)>,
    /// Who gave each reaction, in the order of `reactions`: at most
    /// `MAX_REACTORS` ids each.
    pub reactors: Vec<Vec<u64>>,
    /// The verified attachments, as their sender described them. Fetch one
    /// with `voice::Command::media`.
    pub attachments: Vec<Attachment>,
    pub content: Content,
    /// A poll posted in place of a message: not encrypted, and who voted
    /// for what is public, as Discord's.
    pub poll: Option<Poll>,
    /// Its link preview, checked against its signature and its body. The
    /// picture, if any, is fetched with `voice::Command::media` at index
    /// [`PREVIEW`].
    pub preview: Option<LinkPreview>,
    /// The cards a webhook's or bot's message carries. Never a person's.
    pub embeds: Vec<Embed>,
    /// The pictures that came with it, for `embeds` and `shown_picture`.
    pub pictures: Vec<PictureSlot>,
    /// What it asked a bot for, where the server's word and its sender's
    /// signature agree. A message that was edited has none: it is plain text.
    pub command: Option<Invocation>,
}

/// The `voice::Command::media` index of a message's link preview picture.
pub const PREVIEW: usize = usize::MAX;

/// A link preview as a message carries it (docs/native/link-previews.md).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkPreview {
    /// The link in the message's text that it describes.
    pub url: String,
    pub title: String,
    pub description: Option<String>,
    pub site: Option<String>,
    /// The picture's size in pixels, when it has one.
    pub image: Option<(u32, u32)>,
}

/// A poll as the server reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Poll {
    pub question: String,
    /// More than one answer may be chosen.
    pub multi: bool,
    /// When it closes, in ms since the epoch.
    pub ends_at: u64,
    /// Closed: past `ends_at`, or ended early.
    pub ended: bool,
    pub answers: Vec<PollAnswer>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PollAnswer {
    pub text: String,
    /// Who chose it, in the order they voted.
    pub voters: Vec<u64>,
}

impl Poll {
    /// The most answers a poll has, and the longest question and answer.
    pub const MAX_ANSWERS: usize = 10;
    pub const MAX_QUESTION: usize = 300;
    pub const MAX_ANSWER: usize = 55;
    /// The durations a poll may run for, in hours.
    pub const HOURS: [u32; 7] = [1, 4, 8, 24, 72, 168, 336];

    fn parse(value: &Value) -> Option<Self> {
        let answers = value["answers"]
            .as_array()?
            .iter()
            .map(|a| PollAnswer {
                text: a["text"].as_str().unwrap_or("").to_owned(),
                voters: (a["voters"].as_array().into_iter().flatten())
                    .filter_map(crate::community::user_id)
                    .collect(),
            })
            .collect();
        Some(Self {
            question: value["question"].as_str()?.to_owned(),
            multi: value["multi"] == true,
            ends_at: value["endsAt"].as_u64().unwrap_or(0),
            ended: value["ended"] == true,
            answers,
        })
    }

    /// The answers `user` chose.
    pub fn chosen(&self, user: u64) -> Vec<usize> {
        (self.answers.iter().enumerate())
            .filter(|(_, a)| a.voters.contains(&user))
            .map(|(i, _)| i)
            .collect()
    }

    /// How many people voted, each counted once however many answers.
    pub fn voters(&self) -> usize {
        let mut all: Vec<u64> = self
            .answers
            .iter()
            .flat_map(|a| a.voters.iter().copied())
            .collect();
        all.sort_unstable();
        all.dedup();
        all.len()
    }

    /// Closed by now, by `ended` or by the clock (`now` in ms).
    pub fn closed(&self, now: u64) -> bool {
        self.ended || (self.ends_at > 0 && now >= self.ends_at)
    }
}

/// A poll to post (`poll.create`).
#[derive(Clone, Debug, PartialEq)]
pub struct NewPoll {
    pub question: String,
    pub answers: Vec<String>,
    pub multi: bool,
    pub hours: u32,
}

impl NewPoll {
    fn record(&self, channel: &str) -> Value {
        json!({"op":"poll.create","channelId":channel,"question":self.question.trim(),
            "answers":self.answers.iter().map(|a| a.trim()).collect::<Vec<_>>(),
            "multi":self.multi,"hours":self.hours})
    }
}

/// The most people listed for one reaction.
pub const MAX_REACTORS: usize = 100;
/// The most decrypted attachment bytes kept in memory for a connection.
const MEDIA_CACHE: usize = 192 * 1024 * 1024;

/// What an attachment holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
}

/// One verified attachment of a message.
#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub kind: MediaKind,
    /// The type the sender gave, checked against the bytes when fetched.
    pub mime: String,
    /// Plain size in bytes, at most 64 MiB.
    pub size: usize,
    /// The sender's file name, cleaned for display; never a path.
    pub name: String,
    /// Set for a recorded voice message, shown as direct messages show one.
    pub voice: Option<VoiceInfo>,
}

/// A voice message's length and waveform (as direct messages carry them:
/// up to 64 peaks from 0 to 100).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct VoiceInfo {
    #[serde(rename = "durationMs")]
    pub duration_ms: u32,
    #[serde(default, deserialize_with = "peaks")]
    pub waveform: Vec<u8>,
}

/// At most 64 peaks of at most 100; anything else is dropped.
fn peaks<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<u8>, D::Error> {
    // Read whole first, so a malformed list never upsets the rest.
    let raw: Vec<u64> = serde_json::from_value(Value::deserialize(d)?).unwrap_or_default();
    Ok(if raw.len() <= 64 {
        raw.into_iter().map(|v| v.min(100) as u8).collect()
    } else {
        Vec::new()
    })
}

/// A voice message to send: Ogg Opus, its length and waveform.
#[derive(Clone)]
pub struct VoiceUpload {
    pub ogg: Vec<u8>,
    pub info: VoiceInfo,
}

impl std::fmt::Debug for VoiceUpload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VoiceUpload({} bytes, {:?})", self.ogg.len(), self.info)
    }
}

/// An attachment's decrypted bytes, held in memory only and wiped when the
/// last copy is dropped.
#[derive(Clone)]
pub struct Media {
    pub kind: MediaKind,
    pub mime: String,
    pub bytes: Arc<Zeroizing<Vec<u8>>>,
    /// An image attachment's first frame, decoded with bounds (at most 2048 a
    /// side). None for a picture the server fetched for a webhook's message,
    /// though that was found to decode.
    pub picture: Option<Arc<crate::avatars::Avatar>>,
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media")
            .field("kind", &self.kind)
            .field("mime", &self.mime)
            .field("size", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

fn kind_of(kind: &str) -> Option<MediaKind> {
    match kind {
        "image" => Some(MediaKind::Image),
        "audio" => Some(MediaKind::Audio),
        "video" => Some(MediaKind::Video),
        _ => None,
    }
}

/// A picture the server holds for everyone: a custom emoji, a category's or
/// its own icon.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ServerPicture {
    /// `community::Emoji::id`.
    Emoji(String),
    /// A path from `Community::category_images`.
    Category(String),
    /// `community::ServerInfo::icon`. Always square, and kept for the
    /// bookmark on this computer once fetched (`Discovery::server_icons`).
    Icon(String),
}

impl ServerPicture {
    fn path(&self) -> Option<String> {
        match self {
            Self::Emoji(id) => files::valid_id(id).then(|| format!("/api/emojis/{id}")),
            Self::Category(path) => crate::community::category_image(&json!(path)),
            Self::Icon(path) => crate::server_icon::path(&json!(path)),
        }
    }
}

/// The most server pictures kept decoded.
const MAX_PICTURES: usize = 512;

/// Recently fetched attachments, newest last, within `MEDIA_CACHE` bytes.
#[derive(Default)]
struct MediaCache {
    items: std::collections::VecDeque<((String, u64, usize), Media)>,
    bytes: usize,
}

impl MediaCache {
    fn get(&mut self, key: &(String, u64, usize)) -> Option<Media> {
        let at = self.items.iter().position(|(k, _)| k == key)?;
        let item = self.items.remove(at)?;
        let media = item.1.clone();
        self.items.push_back(item);
        Some(media)
    }
    fn put(&mut self, key: (String, u64, usize), media: Media) {
        if self.items.iter().any(|(k, _)| *k == key) {
            return;
        }
        self.bytes += media.bytes.len();
        self.items.push_back((key, media));
        while self.bytes > MEDIA_CACHE {
            let Some((_, old)) = self.items.pop_front() else {
                break;
            };
            self.bytes -= old.bytes.len();
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Content {
    /// Decrypted. `verified` is false when the sending device's key is not
    /// pinned here, so the author cannot be confirmed.
    Text {
        body: String,
        verified: bool,
        attachments: usize,
    },
    /// Sealed with a key not shared with this device yet.
    Waiting,
    /// Forged, damaged, replayed, or its key was never shared here.
    #[default]
    Unreadable,
    /// From before encryption; labelled as such.
    Unencrypted(String),
    Deleted,
}

/// A new message or reply, numbered by the app so that what becomes of it
/// can be followed in `TextView::sends` while other channels are open.
#[derive(Clone, Debug)]
pub struct Post {
    pub nonce: u64,
    pub channel: String,
    pub body: String,
    pub reply: Option<u64>,
    pub paths: Vec<PathBuf>,
    /// A recorded voice message, sent in place of `paths`.
    pub voice: Option<VoiceUpload>,
    /// A link preview for its first link, made by this app
    /// (`crate::link_preview`). Left out where the server can't carry one.
    pub preview: Option<crate::link_preview::Card>,
}

/// What became of a `Post`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sending {
    /// Its attachments going up: how much of them has gone, in percent.
    Uploading(u8),
    /// Uploaded, or nothing to upload: being sealed and sent.
    Confirming,
    /// The server took it as this message.
    Sent(u64),
    /// Why it wasn't sent, in words for the person; or, as `Why::Unknown`,
    /// that it may have been all the same.
    Failed(Denied),
}

impl Sending {
    fn finished(&self) -> bool {
        matches!(self, Self::Sent(_) | Self::Failed(_))
    }
}

/// Finished sends kept for the app to read, beyond those still going.
const SENDS_KEPT: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    New,
    Reply(u64),
    Edit(u64),
}

#[derive(Clone, Debug)]
pub enum Action {
    Delete,
    Pin(bool),
    Reaction {
        emoji: String,
        add: bool,
    },
    /// Vote in a poll with these answers; none removes the vote.
    Vote(Vec<usize>),
    /// Close a poll early.
    EndPoll,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub name: String,
    pub parent_id: String,
    pub origin_id: Option<u64>,
    pub creator_id: Option<u64>,
    pub count: u64,
    pub locked: bool,
    pub archived: bool,
    kind: String,
}
impl Thread {
    fn valid(&self, parent: &str, archived: bool) -> bool {
        self.kind == "thread"
            && self.parent_id == parent
            && self.id != parent
            && !self.id.is_empty()
            && self.id.len() <= 128
            && !self.id.chars().any(char::is_control)
            && self.archived == archived
            && !self.name.trim().is_empty()
            && self.name.chars().count() <= 100
            && !self.name.chars().any(char::is_control)
    }
}
#[derive(Debug, Clone)]
pub enum Threads {
    List(bool),
    Create(String, Option<u64>),
    Archive(bool),
    Lock(bool),
    Hide,
}

/// Open a channel or thread, with its history back to one message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Show {
    pub channel: String,
    /// The channel a thread belongs to.
    pub parent: Option<String>,
    pub message: u64,
    /// Comes back in `TextView::reached`.
    pub number: u64,
}

pub enum Request {
    Save(String, u64, usize, PathBuf),
    /// Search every channel this person can view, replacing a search running.
    Search(String, search::Scope),
    StopSearch,
    ClearSearch,
    /// A custom emoji or category picture, decoded (at most 256 a side).
    Picture(
        ServerPicture,
        oneshot::Sender<std::result::Result<Arc<crate::avatars::Avatar>, String>>,
    ),
    /// Set the server's icon, or remove it.
    ServerIcon(
        Option<crate::server_icon::Picked>,
        oneshot::Sender<std::result::Result<(), String>>,
    ),
    /// An attachment of a message in the open channel, decrypted in memory.
    Media(
        String,
        u64,
        usize,
        oneshot::Sender<std::result::Result<Media, String>>,
    ),
    Threads(String, Threads),
    Pins(String, bool),
    Act(String, u64, Action),
    /// What has an answer of its own, but for `Asked::{Moderate, Community}`.
    Asked(Asked),
    /// Post a poll in a channel.
    Poll(String, NewPoll),
    Open(String, Option<String>),
    Older(String),
    Show(Show),
    Mark(String, u64),
    /// Mark a channel read up to its newest message, open or not.
    MarkLatest(String),
    Send {
        channel: String,
        body: String,
        mode: Write,
        paths: Vec<PathBuf>,
        /// A recorded voice message, sent in place of `paths`.
        voice: Option<VoiceUpload>,
        /// An edit that takes the message's link preview away.
        drop_preview: bool,
    },
    /// A new message or reply followed by its number (`TextView::sends`).
    Post(Post),
    /// The same, asking a bot for something: `Post::body` is its words.
    Invoke(Post, Invocation),
}

/// What a send carries beyond the message itself.
struct Extra {
    /// The `Post` it is, by number.
    nonce: Option<u64>,
    /// A new message's link preview.
    preview: Option<crate::link_preview::Card>,
    /// An edit takes the preview away.
    drop_preview: bool,
    /// What a new message asks a bot for.
    command: Option<Invocation>,
    /// What an edit changes, where the open channel needn't hold it.
    original: Option<Value>,
}

#[derive(Debug)]
struct Fail(Denied);
impl From<e2ee::Invalid> for Fail {
    fn from(_: e2ee::Invalid) -> Self {
        Fail("The message could not be encrypted.".into())
    }
}
type Result<T> = std::result::Result<T, Fail>;
fn fail<T>(text: &str) -> Result<T> {
    Err(Fail(text.into()))
}

fn not_yet<T>(text: &str) -> Result<T> {
    Err(Fail(Denied::not_yet(text)))
}

/// How much of a message's attachments has gone, in percent: the one at
/// `index` of `count` has `sent` of its `total` bytes up.
fn uploaded(index: u64, count: u64, sent: u64, total: u64) -> u8 {
    let part = (sent * 100).checked_div(total).unwrap_or(0).min(100);
    ((index * 100 + part) / count.max(1)).min(100) as u8
}

/// A refused send in words for the person: a rate limit says how long to
/// wait.
fn refusal(reply: &Value) -> String {
    let said = reply["message"]
        .as_str()
        .unwrap_or("The message was refused.");
    let wait = reply["retryAfter"]
        .as_u64()
        .map(|ms| ms.div_ceil(1000).max(1));
    match (reply["error"].as_str(), wait) {
        (Some("slow_down"), Some(s)) => format!("Too many requests, try again in {s} s."),
        (Some("slow_mode" | "timed_out"), Some(s)) => format!("{said} Try again in {s} s."),
        (Some("too_large"), _) => "The message is too large for this server.".into(),
        _ => said.to_owned(),
    }
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Who may view a channel, as far as this computer can tell: the roles,
/// overrides and online members' roles the server sends.
#[derive(Default)]
struct Access {
    parents: HashMap<String, String>,
    roles: HashMap<String, Vec<String>>,
    overrides: HashMap<String, Vec<Override>>,
    members: HashMap<u64, Vec<String>>,
    names: Names,
}

/// What a command's words call those in it, as far as is known here.
#[derive(Default)]
struct Names {
    channels: HashMap<String, String>,
    /// Those seen online.
    people: HashMap<u64, String>,
    roles: HashMap<String, String>,
}

/// The names in a list of the server's, by id.
fn listed(list: &Value) -> impl Iterator<Item = (String, String)> + '_ {
    (list.as_array().into_iter().flatten()).filter_map(|one| {
        let id = one["id"].as_str()?.to_owned();
        Some((id, crate::community::display(&one["name"], 100)))
    })
}

#[derive(Deserialize)]
struct Role {
    id: String,
    permissions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Override {
    channel_id: String,
    target: String,
    allow: Vec<String>,
    deny: Vec<String>,
}

#[derive(Deserialize)]
struct Online {
    id: u64,
    #[serde(default)]
    roles: Vec<String>,
}

impl Access {
    fn roles(&mut self, list: &Value) {
        if let Ok(roles) = Vec::<Role>::deserialize(list) {
            self.roles = roles.into_iter().map(|r| (r.id, r.permissions)).collect();
            self.names.roles = listed(list).collect();
        }
    }
    fn channels(&mut self, list: &Value) {
        if list.is_array() {
            self.names.channels = listed(list).collect();
        }
    }
    fn members(&mut self, list: &Value) {
        for one in list.as_array().into_iter().flatten() {
            let nickname = one["nickname"].as_str().filter(|n| !n.is_empty());
            let account = one["username"].as_str().unwrap_or_default();
            let name = crate::session::shown_name(nickname, account);
            if let Some(id) = crate::community::user_id(&one["id"])
                && !name.is_empty()
            {
                let name = crate::community::display(&json!(name), 64);
                self.names.people.insert(id, name);
            }
        }
        if let Ok(online) = Vec::<Online>::deserialize(list) {
            self.members = online.into_iter().map(|m| (m.id, m.roles)).collect();
        }
    }
    fn overrides(&mut self, list: &Value, channel: Option<&str>) {
        let Ok(list) = Vec::<Override>::deserialize(list) else {
            return;
        };
        match channel {
            Some(channel) => {
                self.overrides.insert(channel.to_owned(), list);
            }
            None => {
                self.overrides.clear();
                for o in list {
                    self.overrides
                        .entry(o.channel_id.clone())
                        .or_default()
                        .push(o);
                }
            }
        }
    }

    /// The protocol's rule: server permissions, then the everyone override,
    /// then every held role's overrides together. `strict` refuses a guess
    /// for someone offline, whose roles are not known here.
    fn may_read(&self, channel: &str, user: u64, strict: bool) -> bool {
        self.may(channel, user, "channel.view", strict)
    }

    fn may(&self, channel: &str, user: u64, permission: &str, strict: bool) -> bool {
        let channel = self.parents.get(channel).map_or(channel, String::as_str);
        if self.roles.is_empty() {
            return !strict;
        }
        let held: &[String] = match self.members.get(&user) {
            Some(roles) => roles,
            None if strict => return false,
            None => &[],
        };
        let mut granted: HashSet<&str> = HashSet::new();
        for role in std::iter::once("everyone").chain(held.iter().map(String::as_str)) {
            granted.extend(
                self.roles
                    .get(role)
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            );
        }
        if granted.contains("*") {
            return true;
        }
        let overrides = self.overrides.get(channel).map_or(&[][..], Vec::as_slice);
        for o in overrides.iter().filter(|o| o.target == "everyone") {
            o.deny.iter().for_each(|k| {
                granted.remove(k.as_str());
            });
            granted.extend(o.allow.iter().map(String::as_str));
        }
        let mine: Vec<&Override> = (overrides.iter())
            .filter(|o| held.contains(&o.target))
            .collect();
        for o in &mine {
            o.deny.iter().for_each(|k| {
                granted.remove(k.as_str());
            });
        }
        for o in &mine {
            granted.extend(o.allow.iter().map(String::as_str));
        }
        granted.contains(permission)
    }
}

/// The open channel's messages as the server sent them, re-read whenever a
/// key arrives.
struct Open {
    saving: bool,
    thread: Option<Thread>,
    parent: Option<String>,
    threads: Option<Arc<Vec<Thread>>>,
    archived: bool,
    listing: Option<Arc<()>>,
    pins: Option<Vec<Value>>,
    pin_request: Option<Arc<()>>,
    owner: Arc<()>,
    before: Option<u64>,
    /// The message history is being loaded back to, and the number of the
    /// `Show` that asked.
    reach: Option<(u64, u64)>,
    channel: String,
    raw: BTreeMap<u64, Value>,
    /// SHA-384 of each live record's authenticated MLS plaintext.
    live: HashMap<u64, [u8; 48]>,
    /// Webhook messages that arrived live while the server listed no webhook
    /// here. The list comes on another stream, so they wait for the next.
    unlisted: HashSet<u64>,
    notice: Option<String>,
    loading: bool,
    sending: bool,
    completed: u64,
    write_ok: bool,
    sent: u64,
}

impl Open {
    fn new(channel: String, parent: Option<String>, thread: Option<Thread>) -> Self {
        Self {
            saving: false,
            thread,
            parent,
            threads: None,
            archived: false,
            listing: None,
            pins: None,
            pin_request: None,
            owner: Arc::new(()),
            before: None,
            reach: None,
            channel,
            raw: BTreeMap::new(),
            live: HashMap::new(),
            unlisted: HashSet::new(),
            notice: None,
            loading: true,
            sending: false,
            completed: 0,
            write_ok: false,
            sent: 0,
        }
    }

    /// The next page's cursor while the message to reach is further back.
    /// `raw` may hold an older message on its own (an update for it), so
    /// only the cursor says how far back history is whole.
    fn further(&self) -> Option<u64> {
        let (message, _) = self.reach?;
        self.before.filter(|before| *before > message)
    }
}

/// Only unpin may use the separately loaded pins list: other actions must
/// target a message in the current channel's loaded history.
fn action_record(open: &Open, id: u64, action: Action) -> Option<Value> {
    let message = open.raw.get(&id).or_else(|| {
        matches!(action, Action::Pin(false))
            .then(|| {
                open.pins
                    .as_ref()?
                    .iter()
                    .find(|m| m["id"].as_u64() == Some(id) && !m["pinnedAt"].is_null())
            })
            .flatten()
    })?;
    if message["deleted"] == true {
        return None;
    }
    if matches!(action, Action::Vote(_) | Action::EndPoll) && message["poll"].is_null() {
        return None;
    }
    Some(act(id, action))
}

/// The request for an action on a message.
fn act(id: u64, action: Action) -> Value {
    match action {
        // Someone else's needs `text.manage`, which the server checks.
        Action::Delete => json!({"op":"text.delete","messageId":id}),
        Action::Pin(on) => {
            json!({"op":if on {"message.pin"} else {"message.unpin"},"messageId":id})
        }
        Action::Reaction { emoji, add } => {
            json!({"op":if add {"reaction.add"} else {"reaction.remove"},"messageId":id,"emoji":emoji})
        }
        Action::Vote(answers) => json!({"op":"poll.vote","messageId":id,"answers":answers}),
        Action::EndPoll => json!({"op":"poll.end","messageId":id}),
    }
}

#[derive(Default)]
struct State {
    activity: activity::Activity,
    reads: HashMap<String, u64>,
    trust: Arc<Trust>,
    history: Option<Bundle>,
    webhooks: webhook::Webhooks,
    access: Access,
    secrets: HashMap<(String, u64), Secret>,
    born: HashMap<(String, u64), u64>,
    latest: HashMap<String, u64>,
    synced: HashSet<String>,
    fetched: HashMap<String, Instant>,
    wanted: HashMap<(String, u64), Instant>,
    creating: HashSet<String>,
    /// Live groups: the generation offered for each channel, the roster it
    /// was approved with, and whether it is confirmed.
    generations: HashMap<String, String>,
    rosters: HashMap<String, Value>,
    ready: HashMap<String, String>,
    failed: HashSet<(String, String)>,
    /// Own live records, which MLS does not decrypt for their sender.
    sent: HashMap<String, (String, String, u64, [u8; 48])>,
    /// The `Post` each of those live records came from, by its number.
    posted: HashMap<String, u64>,
    /// What became of each `Post` (`TextView::sends`).
    sends: Arc<BTreeMap<u64, Sending>>,
    uids: HashMap<String, u64>,
    open: Option<Open>,
    search: Arc<search::Status>,
    /// Bumped to stop the search running.
    search_run: u64,
    /// The last `Request::Show` that finished, and the last one asked for.
    reached: u64,
    showing: u64,
    /// The server carries link previews' pictures (feature `link.preview`).
    link_previews: bool,
    /// Channels whose keys are being fetched for what waits to be told.
    fetching: HashSet<String>,
}

/// Signed numbers of messages remembered for one session.
const UIDS_MAX: usize = 50_000;

impl State {
    /// The first message seen with this signed number, `id` if none was. A
    /// long session forgets those of its oldest messages.
    fn first(&mut self, uid: &str, id: u64) -> u64 {
        if self.uids.len() >= UIDS_MAX && !self.uids.contains_key(uid) {
            let mut ids: Vec<_> = self.uids.values().copied().collect();
            let (_, middle, _) = ids.select_nth_unstable(UIDS_MAX / 2);
            let middle = *middle;
            self.uids.retain(|_, id| *id > middle);
        }
        *self.uids.entry(uid.to_owned()).or_insert(id)
    }

    /// Makes `channel` the open one, empty, unless a thread is already
    /// known to belong to another channel.
    fn start(
        &mut self,
        channel: &str,
        parent: Option<String>,
        thread: Option<Thread>,
    ) -> Option<Arc<()>> {
        // Keep this binding for in-flight writes even after navigation.
        if let Some(id) = &parent {
            self.webhooks.thread(channel);
            let bound = (self.access.parents)
                .entry(channel.to_owned())
                .or_insert_with(|| id.clone());
            if bound != id {
                return None;
            }
        }
        let open = Open::new(channel.to_owned(), parent, thread);
        let owner = open.owner.clone();
        self.open = Some(open);
        Some(owner)
    }

    /// Says what became of a `Post`; a send already known to be taken
    /// stays so. Only the latest finished ones are kept.
    fn sending(&mut self, nonce: u64, now: Sending) {
        let sends = Arc::make_mut(&mut self.sends);
        if matches!(sends.get(&nonce), Some(Sending::Sent(_))) && !matches!(now, Sending::Sent(_)) {
            return;
        }
        sends.insert(nonce, now);
        self.trim_sends();
    }

    /// A `Post` to `channel` became message `id`, said by the reply or the
    /// live record, whichever came first. The first time, the open channel
    /// counts it for the Message sent sound: a `Post` is never an edit.
    fn taken(&mut self, nonce: u64, channel: &str, id: u64) {
        let known = matches!(self.sends.get(&nonce), Some(Sending::Sent(_)));
        self.sending(nonce, Sending::Sent(id));
        if !known && let Some(open) = self.open.as_mut().filter(|o| o.channel == channel) {
            open.sent += 1;
        }
    }

    fn trim_sends(&mut self) {
        let sends = Arc::make_mut(&mut self.sends);
        let finished = sends.values().filter(|s| s.finished()).count();
        if finished > SENDS_KEPT {
            let old: Vec<u64> = (sends.iter())
                .filter(|(_, s)| s.finished())
                .map(|(n, _)| *n)
                .take(finished - SENDS_KEPT)
                .collect();
            old.iter().for_each(|n| {
                sends.remove(n);
            });
        }
    }

    fn markers(&mut self, list: &Value) {
        for entry in list.as_array().into_iter().flatten() {
            if let (Some(id), Some(last)) =
                (entry["channelId"].as_str(), entry["lastReadId"].as_u64())
            {
                let marker = self.reads.entry(id.to_owned()).or_default();
                if last >= *marker {
                    *marker = last;
                    self.activity
                        .read(id, last, entry["mentions"].as_u64().unwrap_or(0) as usize);
                }
            }
        }
    }

    /// A device a commit may be signed by: a listed one, or the history
    /// device. Never the webhook device, which only receives keys.
    fn signer(&self, device: &str) -> Option<Bundle> {
        match &self.history {
            Some(history) if history.device_id == device => Some(history.clone()),
            _ => self.trust.devices.get(device).cloned(),
        }
        .filter(|b| !self.webhooks.is(b))
    }

    /// Whom `e2ee.need` asks a key of `channel` for, if they may have it.
    fn lacking(&self, channel: &str, device: &str, epoch: u64) -> Option<Bundle> {
        match self.webhooks.is_id(device) {
            true => self.webhook_need(channel, epoch),
            false => self.signer(device),
        }
    }

    /// Whom `e2ee.rekey` asks a new key of `channel` for, but anyone it may
    /// not go to.
    fn rekeyed(&self, channel: &str, devices: &Value) -> Vec<Bundle> {
        (devices.as_array().into_iter().flatten())
            .filter_map(|device| {
                let device = device.as_str()?;
                match self.webhooks.is_id(device) {
                    true => self.webhook_recipient(channel),
                    false => self.signer(device),
                }
            })
            .collect()
    }

    fn note(&mut self, channel: &str, epoch: u64, created_at: Option<u64>) {
        let latest = self.latest.entry(channel.to_owned()).or_default();
        *latest = (*latest).max(epoch);
        if let Some(at) = created_at {
            let born = self.born.entry((channel.to_owned(), epoch)).or_insert(at);
            *born = (*born).min(at);
        }
    }

    /// How a message is shown while its key is missing: as one that waits,
    /// until nobody shared the key for long enough.
    fn awaited(&mut self, slot: (String, u64)) -> Content {
        let since = *self.wanted.entry(slot).or_insert_with(Instant::now);
        match since.elapsed() < UNSHARED {
            true => Content::Waiting,
            false => Content::Unreadable,
        }
    }

    fn held(&self, channel: &str, epoch: u64) -> bool {
        self.secrets.contains_key(&(channel.to_owned(), epoch))
    }
}

struct Shared {
    policy: activity::Policy,
    media: files::Endpoint,
    publishing: Mutex<()>,
    /// One write at a time of what is kept about webhooks.
    keeping: tokio::sync::Mutex<()>,
    keys: Arc<dyn DeviceKeys>,
    credential: Zeroizing<String>,
    me: u64,
    server: String,
    /// `host:port\0user`, which 1.0.0 kept this account's keys under.
    slot: String,
    profile: Option<Arc<NativeProfile>>,
    control: mpsc::Sender<String>,
    text: mpsc::Sender<String>,
    /// Who is told each new message, whichever channel is open: a bot.
    listener: Option<Listener>,
    next: AtomicU64,
    replies: Mutex<HashMap<u64, oneshot::Sender<Value>>>,
    state: Mutex<State>,
    groups: Arc<Mutex<invid_engine::text::Groups>>,
    cache: Mutex<MediaCache>,
    pictures: Mutex<HashMap<ServerPicture, Arc<crate::avatars::Avatar>>>,
    /// Bumped on every change a waiting task may be waiting for.
    revision: watch::Sender<u64>,
    view: watch::Sender<TextView>,
}

/// Encrypted text for one connection. Dropping it stops every task.
pub(crate) struct Text {
    shared: Arc<Shared>,
    tasks: JoinSet<()>,
    queue: mpsc::UnboundedSender<Value>,
}

pub(crate) struct Setup {
    pub(crate) media: files::Endpoint,
    pub(crate) keys: Arc<dyn DeviceKeys>,
    pub(crate) credential: Zeroizing<String>,
    /// What the credential is sealed with.
    pub(crate) protection: invid_engine::identity::Protection,
    pub(crate) me: u64,
    pub(crate) server: String,
    pub(crate) address: String,
    pub(crate) profile: Option<Arc<NativeProfile>>,
    pub(crate) trust: Trust,
    pub(crate) kept: Kept,
    pub(crate) control: mpsc::Sender<String>,
    pub(crate) text: mpsc::Sender<String>,
    pub(crate) listener: Option<Listener>,
}

/// What this computer keeps for an account on a server.
#[derive(Default)]
pub(crate) struct Kept {
    pub(crate) secrets: HashMap<(String, u64), Secret>,
    pub(crate) webhooks: webhook::Kept,
}

/// What this computer keeps for an account, every epoch secret first of all,
/// read once per connection before any key can be used.
pub(crate) fn load(profile: &NativeProfile, address: &str, me: u64) -> std::io::Result<Kept> {
    let prefix = format!("{address}\0{me}\0text\0");
    let mut out = HashMap::new();
    for (slot, secret) in profile.epoch_slots(&prefix)? {
        let Some((channel, epoch)) = slot[prefix.len()..].rsplit_once('\0') else {
            continue;
        };
        let (Ok(epoch), Ok(bytes)) = (epoch.parse::<u64>(), e2ee::unb64(&secret, Some(32))) else {
            continue;
        };
        let bytes = Zeroizing::new(bytes);
        out.insert(
            (channel.to_owned(), epoch),
            Zeroizing::new(bytes[..].try_into().expect("32 bytes")),
        );
    }
    let prefix = format!("{address}\0{me}\0{}", webhook::KEPT);
    let webhooks = (profile.epoch_slots(&prefix)?.iter())
        .map(|(slot, value)| (&slot[prefix.len()..], value.as_str()))
        .collect();
    Ok(Kept {
        secrets: out,
        webhooks,
    })
}

impl Text {
    pub(crate) fn start(setup: Setup) -> (Self, watch::Receiver<TextView>) {
        let (view, view_rx) = watch::channel(TextView::default());
        let activity = activity::Activity::heard_by(setup.listener.as_ref());
        let shared = Arc::new(Shared {
            policy: activity::Policy::for_server(setup.profile.as_deref(), &setup.server),
            media: setup.media,
            publishing: Mutex::new(()),
            keeping: Default::default(),
            keys: setup.keys,
            credential: setup.credential,
            me: setup.me,
            server: setup.server,
            slot: format!("{}\0{}", setup.address, setup.me),
            profile: setup.profile,
            control: setup.control,
            text: setup.text,
            listener: setup.listener,
            next: AtomicU64::new(IDS),
            replies: Default::default(),
            state: Mutex::new(State {
                activity,
                trust: Arc::new(setup.trust),
                webhooks: webhook::Webhooks::new(setup.kept.webhooks, &setup.kept.secrets),
                secrets: setup.kept.secrets,
                ..Default::default()
            }),
            groups: Arc::new(Mutex::new(invid_engine::text::Groups::new(
                setup.protection,
            ))),
            cache: Default::default(),
            pictures: Default::default(),
            revision: watch::channel(0).0,
            view,
        });
        let (queue, mut events) = mpsc::unbounded_channel::<Value>();
        let mut tasks = JoinSet::new();
        let ordered = shared.clone();
        // Group negotiation and live messages stay in the order they came.
        tasks.spawn(async move {
            while let Some(event) = events.recv().await {
                ordered.ordered(event).await;
            }
        });
        (
            Self {
                shared,
                tasks,
                queue,
            },
            view_rx,
        )
    }

    fn spawn(&mut self, job: impl Future<Output = ()> + Send + 'static) {
        while self.tasks.try_join_next().is_some() {}
        self.tasks.spawn(job);
    }

    /// The server's hello: roles, overrides, who is online, the history device.
    pub(crate) fn hello(&mut self, hello: &Value) {
        let mut state = self.shared.lock();
        state.markers(&hello["reads"]);
        state.access.roles(&hello["roles"]);
        state.access.overrides(&hello["overrides"], None);
        state.access.members(&hello["members"]);
        state.access.channels(&hello["channels"]);
        state.link_previews =
            (hello["features"].as_array()).is_some_and(|f| f.iter().any(|f| f == "link.preview"));
        drop(state);
        self.history(&hello["history"]);
    }

    /// Whether a record is a reply to one of text's requests; if so it is taken.
    pub(crate) fn reply(&mut self, record: &Value) -> bool {
        let Some(id) = record["re"].as_u64().filter(|id| *id >= IDS) else {
            return false;
        };
        let waiting = (self.shared.replies.lock())
            .unwrap_or_else(|p| p.into_inner())
            .remove(&id);
        if let Some(waiting) = waiting {
            let _ = waiting.send(record.clone());
        }
        true
    }

    /// Notification settings changed for this server.
    pub(crate) fn notify(&mut self, settings: crate::voice_settings::ServerNotify) {
        self.shared.policy.set(settings);
    }

    pub(crate) fn trust(&mut self, trust: Trust) {
        {
            let mut state = self.shared.lock();
            state.trust = Arc::new(trust);
            state.part_devices();
        }
        self.shared.changed();
    }

    fn history(&mut self, bundle: &Value) {
        let history = Bundle::deserialize(bundle)
            .ok()
            .filter(|b| b.valid() && b.user_id == 0);
        {
            let mut state = self.shared.lock();
            state.history = history;
            state.part_devices();
        }
        self.shared.changed();
        self.shared.publish();
    }

    pub(crate) fn event(&mut self, event: Value) {
        let shared = self.shared.clone();
        match event["event"].as_str().unwrap_or("") {
            "message" | "message.updated" | "text.roster" | "text.packages" | "text.welcome"
            | "text.ready" | "text.failed" | "text.expired" => {
                let _ = self.queue.send(event);
            }
            "e2ee.commit" => self.spawn(async move {
                let _ = shared.accept(event["commit"].clone()).await;
            }),
            "e2ee.need" => self.spawn(async move { shared.need(&event).await }),
            "e2ee.rekey" => self.spawn(async move { shared.rekey(&event).await }),
            "reads" => shared.lock().markers(&event["reads"]),
            "read" => {
                if let (Some(id), Some(last)) =
                    (event["channelId"].as_str(), event["lastReadId"].as_u64())
                {
                    let mut state = shared.lock();
                    let value = state.reads.entry(id.to_owned()).or_default();
                    if last >= *value {
                        *value = last;
                        state.activity.read(
                            id,
                            last,
                            event["mentions"].as_u64().unwrap_or(0) as usize,
                        );
                        drop(state);
                        shared.publish();
                    }
                }
            }
            "thread" | "thread.deleted" => {
                let parent = event["thread"]["parentId"]
                    .as_str()
                    .or_else(|| event["parentId"].as_str());
                let Some(parent) = parent else {
                    return;
                };
                let mut state = shared.lock();
                if let Some(id) = event["thread"]["id"].as_str() {
                    state.webhooks.thread(id);
                    let shared = shared.clone();
                    self.spawn(async move {
                        shared.keep().await;
                    });
                }
                let Some(o) = state.open.as_mut() else {
                    return;
                };
                if o.channel == parent && o.threads.is_some() && o.listing.is_none() {
                    let archived = o.archived;
                    drop(state);
                    self.request(Request::Threads(parent.into(), Threads::List(archived)));
                } else if o.parent.as_deref() == Some(parent)
                    && event["event"] == "thread"
                    && let Ok(thread) = Thread::deserialize(&event["thread"])
                    && thread.id == o.channel
                    && thread.valid(parent, thread.archived)
                {
                    o.thread = Some(thread);
                    drop(state);
                    shared.publish();
                } else if o.parent.as_deref() == Some(parent)
                    && event["threadId"] == o.channel
                    && event["event"] == "thread.deleted"
                {
                    state.open = None;
                    drop(state);
                    shared.publish();
                }
            }
            "pins" => {
                if let Some(channel) = event["channelId"].as_str()
                    && shared.lock().open.as_ref().is_some_and(|o| {
                        o.channel == channel && (o.pins.is_some() || o.pin_request.is_some())
                    })
                {
                    self.request(Request::Pins(channel.into(), true));
                }
            }
            "history" => self.history(&event["history"]),
            "roles" => self.shared.lock().access.roles(&event["roles"]),
            "channels" => self.shared.lock().access.channels(&event["channels"]),
            "presence" => self.shared.lock().access.members(&event["members"]),
            "overrides" => {
                let channel = event["channelId"].as_str();
                (self.shared.lock().access).overrides(&event["overrides"], channel);
            }
            _ => {}
        }
    }

    /// Says that a `Post` isn't sent, and why.
    pub(crate) fn refuse(&mut self, nonce: u64, why: &str) {
        (self.shared.lock()).sending(nonce, Sending::Failed(why.into()));
        self.shared.publish();
    }

    pub(crate) fn request(&mut self, request: Request) {
        let shared = self.shared.clone();
        match request {
            Request::Threads(channel, action @ (Threads::Lock(_) | Threads::Archive(_))) => {
                let owner = {
                    let state = shared.lock();
                    let Some(open) = state
                        .open
                        .as_ref()
                        .filter(|o| o.channel == channel && o.thread.is_some())
                    else {
                        return;
                    };
                    open.owner.clone()
                };
                let mut request = json!({"op":"thread.update","threadId":channel});
                match action {
                    Threads::Lock(value) => request["locked"] = json!(value),
                    Threads::Archive(value) => request["archived"] = json!(value),
                    _ => unreachable!(),
                }
                self.spawn(async move {
                    let success = shared
                        .ask(request)
                        .await
                        .is_ok_and(|reply| reply["ok"] == true);
                    if let Some(open) = shared
                        .lock()
                        .open
                        .as_mut()
                        .filter(|o| Arc::ptr_eq(&o.owner, &owner))
                    {
                        open.notice = (!success).then(|| "Could not change this thread.".into());
                    }
                    shared.publish();
                });
            }
            Request::Threads(channel, action) => {
                let token = Arc::new(());
                let archived = matches!(action, Threads::List(true));
                {
                    let mut state = shared.lock();
                    let Some(open) = state
                        .open
                        .as_mut()
                        .filter(|o| o.channel == channel && o.parent.is_none())
                    else {
                        return;
                    };
                    if matches!(action, Threads::Hide) {
                        open.listing = None;
                        open.threads = None;
                        drop(state);
                        shared.publish();
                        return;
                    }
                    open.listing = Some(token.clone());
                }
                self.spawn(async move {
                    let result = shared.threads(&channel, action, archived).await;
                    let mut state = shared.lock();
                    let Some(open) = state
                        .open
                        .as_mut()
                        .filter(|o| o.listing.as_ref().is_some_and(|t| Arc::ptr_eq(t, &token)))
                    else {
                        return;
                    };
                    open.listing = None;
                    match result {
                        Ok(list) => {
                            open.threads = Some(Arc::new(list));
                            open.archived = archived;
                            open.notice = None;
                        }
                        Err(Fail(e)) => open.notice = Some(e.message),
                    }
                    drop(state);
                    shared.publish();
                });
            }
            Request::Pins(channel, show) => {
                let token = Arc::new(());
                {
                    let mut state = shared.lock();
                    let Some(o) = state.open.as_mut().filter(|o| o.channel == channel) else {
                        return;
                    };
                    o.pin_request = show.then(|| token.clone());
                    if !show {
                        o.pins = None;
                    }
                }
                if !show {
                    shared.publish();
                    return;
                }
                self.spawn(async move {
                    let response = shared
                        .ask(json!({"op":"pins.list","channelId":channel}))
                        .await;
                    let mut state = shared.lock();
                    let Some(o) = state.open.as_mut().filter(|o| {
                        o.pin_request
                            .as_ref()
                            .is_some_and(|pending| Arc::ptr_eq(pending, &token))
                    }) else {
                        return;
                    };
                    o.pin_request = None;
                    o.pins = response
                        .ok()
                        .filter(|r| r["ok"] == true)
                        .and_then(|mut r| r["messages"].take().as_array().cloned())
                        .filter(|rows| {
                            rows.len() <= 50
                                && rows.iter().all(|m| {
                                    m["channelId"] == channel
                                        && m["id"].as_u64().is_some()
                                        && !m["pinnedAt"].is_null()
                                })
                        });
                    if o.pins.is_none() {
                        o.notice = Some("Could not load pins.".into());
                    }
                    drop(state);
                    shared.publish();
                });
            }
            Request::Older(channel) => {
                let (before, owner) = {
                    let mut state = shared.lock();
                    let Some(open) = state
                        .open
                        .as_mut()
                        .filter(|o| o.channel == channel && !o.loading)
                    else {
                        return;
                    };
                    let Some(before) = open.before else { return };
                    open.loading = true;
                    open.notice = None;
                    (before, open.owner.clone())
                };
                shared.publish();
                self.spawn(async move { shared.load_history(channel, Some(before), owner).await });
            }
            Request::Show(show) => {
                shared.lock().showing = show.number;
                self.spawn(shared.show(show));
            }
            Request::MarkLatest(channel) => {
                let known = {
                    let state = shared.lock();
                    let open = state
                        .open
                        .as_ref()
                        .filter(|o| o.channel == channel)
                        .and_then(|o| o.raw.keys().next_back().copied());
                    let unseen = state.activity.newest(&channel);
                    open.max(unseen)
                };
                self.spawn(async move {
                    let id = match known {
                        Some(id) => Some(id),
                        // Only a mention count is known: ask for the newest.
                        None => shared
                            .ask(json!({"op":"text.history","channelId":channel,"limit":1}))
                            .await
                            .ok()
                            .and_then(|reply| {
                                reply["messages"]
                                    .as_array()?
                                    .iter()
                                    .filter_map(|m| m["id"].as_u64())
                                    .max()
                            }),
                    };
                    let Some(id) = id else { return };
                    let marked = shared
                        .ask(json!({"op":"read.mark","channelId":channel,"messageId":id}))
                        .await
                        .is_ok_and(|reply| reply["ok"] == true);
                    // The server's `read` event clears the count; without
                    // one, clear it here so the mark doesn't stay.
                    if marked {
                        let mut state = shared.lock();
                        let value = state.reads.entry(channel.clone()).or_default();
                        if id > *value {
                            *value = id;
                        }
                        state.activity.read(&channel, id, 0);
                        drop(state);
                        shared.publish();
                    }
                });
            }
            Request::Mark(channel, id) => {
                let state = shared.lock();
                if !state
                    .open
                    .as_ref()
                    .is_some_and(|o| o.channel == channel && o.raw.contains_key(&id))
                {
                    return;
                }
                drop(state);
                self.spawn(async move {
                    let result = shared
                        .ask(json!({"op":"read.mark","channelId":channel,"messageId":id}))
                        .await;
                    if !result.is_ok_and(|reply| reply["ok"] == true) {
                        if let Some(open) =
                            shared.lock().open.as_mut().filter(|o| o.channel == channel)
                        {
                            open.notice = Some("Could not mark this channel as read.".into());
                        }
                        shared.publish();
                    }
                });
            }
            Request::Open(channel, parent) => {
                let owner = {
                    let mut state = shared.lock();
                    if state.open.as_ref().is_some_and(|o| o.channel == channel) {
                        return;
                    }
                    let thread = if let Some(id) = &parent {
                        let Some(thread) = state
                            .open
                            .as_ref()
                            .filter(|o| o.channel == *id)
                            .and_then(|o| o.threads.as_ref())
                            .and_then(|list| list.iter().find(|t| t.id == channel))
                        else {
                            return;
                        };
                        Some(thread.clone())
                    } else {
                        None
                    };
                    let Some(owner) = state.start(&channel, parent, thread) else {
                        return;
                    };
                    owner
                };
                shared.publish();
                self.spawn(async move { shared.load_history(channel, None, owner).await });
            }
            Request::Act(channel, id, action) => {
                let record = {
                    let state = shared.lock();
                    let Some(open) = state.open.as_ref().filter(|o| o.channel == channel) else {
                        return;
                    };
                    let Some(record) = action_record(open, id, action) else {
                        return;
                    };
                    record
                };
                self.spawn(async move {
                    let error = match shared.ask(record).await {
                        Ok(r) if r["ok"] == true => None,
                        Ok(r) => Some(
                            r["message"]
                                .as_str()
                                .unwrap_or("Message action refused.")
                                .to_owned(),
                        ),
                        Err(Fail(e)) => Some(e.message),
                    };
                    if let Some(open) = shared.lock().open.as_mut().filter(|o| o.channel == channel)
                    {
                        open.notice = error;
                    }
                    shared.publish();
                });
            }
            Request::Asked(asked) => self.spawn(shared.asked(asked)),
            Request::Poll(channel, poll) => {
                let record = poll.record(&channel);
                self.spawn(async move {
                    let error = match shared.ask(record).await {
                        Ok(r) if r["ok"] == true => None,
                        Ok(r) => Some(
                            r["message"]
                                .as_str()
                                .unwrap_or("The poll wasn't posted.")
                                .to_owned(),
                        ),
                        Err(Fail(e)) => Some(e.message),
                    };
                    if let Some(open) = shared.lock().open.as_mut().filter(|o| o.channel == channel)
                    {
                        open.notice = error;
                    }
                    shared.publish();
                });
            }
            Request::Search(input, scope) => {
                let run = {
                    let mut state = shared.lock();
                    state.search_run += 1;
                    state.search_run
                };
                self.spawn(shared.search(input, scope, run));
            }
            Request::StopSearch => shared.search_stop(),
            Request::ClearSearch => shared.search_clear(),
            Request::Picture(picture, answer) => {
                let cached = (shared.pictures.lock().unwrap_or_else(|p| p.into_inner()))
                    .get(&picture)
                    .cloned();
                if let Some(found) = cached {
                    let _ = answer.send(Ok(found));
                    return;
                }
                let Some(path) = picture.path() else {
                    let _ = answer.send(Err("This picture is unavailable.".into()));
                    return;
                };
                let (wanted, kept_as) = (picture.clone(), path.clone());
                self.spawn(async move {
                    let result = async {
                        let request = hyper::Request::get(path);
                        let bytes = shared
                            .media
                            .request(request, Default::default(), crate::avatars::MAX_BYTES)
                            .await?;
                        let icon = matches!(wanted, ServerPicture::Icon(_));
                        let decoded = if icon {
                            let shared = shared.clone();
                            blocking(move || {
                                let picture = crate::avatars::icon(&bytes)?;
                                shared.keep_icon(&kept_as, &bytes);
                                Ok(picture)
                            })
                            .await?
                        } else {
                            blocking(move || crate::avatars::decode(&bytes)).await?
                        };
                        decoded
                            .map(Arc::new)
                            .map_err(|_| Fail("This picture cannot be shown.".into()))
                    }
                    .await;
                    if let Ok(found) = &result {
                        let mut pictures =
                            shared.pictures.lock().unwrap_or_else(|p| p.into_inner());
                        if pictures.len() >= MAX_PICTURES {
                            pictures.clear();
                        }
                        pictures.insert(picture, found.clone());
                    }
                    let _ = answer.send(result.map_err(|Fail(e)| e.message));
                });
            }
            Request::ServerIcon(picked, answer) => self.spawn(async move {
                let result = shared.media.server_icon(picked).await;
                let _ = answer.send(result.map_err(|Fail(e)| e.message));
            }),
            Request::Media(channel, id, index, answer) => {
                let key = (channel.clone(), id, index);
                let cached = (shared.cache.lock().unwrap_or_else(|p| p.into_inner())).get(&key);
                if let Some(media) = cached {
                    let _ = answer.send(Ok(media));
                    return;
                }
                let file = shared.attachment(&channel, id, index);
                self.spawn(async move {
                    let result = async {
                        let file = file?;
                        let kind = kind_of(file.kind())
                            .ok_or_else(|| Fail("Attachment unavailable.".into()))?;
                        let mime = file.mime().to_owned();
                        let bytes = shared.media.plain(file).await?;
                        let bytes = Arc::new(bytes);
                        let picture = if embed::picture_at(index).is_some() {
                            let data = bytes.clone();
                            let turn = crate::avatars::decode_turn().await;
                            let decodes = move || {
                                let _turn = turn;
                                crate::avatars::fetched(&data)
                            };
                            (blocking(decodes).await?)
                                .map_err(|_| Fail("This picture cannot be shown.".into()))?;
                            None
                        } else if kind == MediaKind::Image {
                            let data = bytes.clone();
                            let picture = blocking(move || crate::avatars::picture(&data)).await?;
                            Some(Arc::new(
                                picture
                                    .map_err(|_| Fail("This picture cannot be shown.".into()))?,
                            ))
                        } else {
                            None
                        };
                        Ok(Media {
                            kind,
                            mime,
                            bytes,
                            picture,
                        })
                    }
                    .await;
                    if let Ok(media) = &result {
                        (shared.cache.lock().unwrap_or_else(|p| p.into_inner()))
                            .put(key, media.clone());
                    }
                    let _ = answer.send(result.map_err(|Fail(e)| e.message));
                });
            }
            Request::Save(channel, id, index, path) => {
                let owner = {
                    let mut state = shared.lock();
                    let Some(open) = state
                        .open
                        .as_mut()
                        .filter(|o| o.channel == channel && !o.saving)
                    else {
                        return;
                    };
                    open.saving = true;
                    open.owner.clone()
                };
                shared.publish();
                self.spawn(async move {
                    let result = match shared.attachment(&channel, id, index) {
                        Ok(file) => shared.media.download(file, path).await,
                        Err(e) => Err(e),
                    };
                    if let Some(open) = shared
                        .lock()
                        .open
                        .as_mut()
                        .filter(|o| Arc::ptr_eq(&o.owner, &owner))
                    {
                        open.saving = false;
                        open.notice = Some(match result {
                            Ok(()) => "Attachment saved.".into(),
                            Err(Fail(e)) => e.message,
                        });
                    }
                    shared.publish();
                });
            }
            Request::Send {
                channel,
                body,
                mode,
                paths,
                voice,
                drop_preview,
            } => {
                let body = body.trim().to_owned();
                // An edit may take a caption away (its files stay); `send`
                // refuses one that would leave nothing.
                if body.is_empty()
                    && paths.is_empty()
                    && voice.is_none()
                    && !matches!(mode, Write::Edit(_))
                {
                    return;
                }
                let owner = {
                    let mut state = shared.lock();
                    let Some(open) = state.open.as_mut().filter(|o| o.channel == channel) else {
                        return;
                    };
                    if open.sending {
                        return;
                    }
                    open.sending = true;
                    open.notice = None;
                    open.owner.clone()
                };
                shared.publish();
                let new = !matches!(mode, Write::Edit(_));
                self.spawn(async move {
                    let result = if body.chars().count() > MAX_BODY {
                        fail("The message is too long.")
                    } else {
                        let extra = Extra {
                            nonce: None,
                            preview: None,
                            drop_preview,
                            command: None,
                            original: None,
                        };
                        shared
                            .send(&channel, &body, mode, paths, voice, extra)
                            .await
                    };
                    let mut state = shared.lock();
                    if let Some(open) = state
                        .open
                        .as_mut()
                        .filter(|o| Arc::ptr_eq(&o.owner, &owner))
                    {
                        open.write_ok = result.is_ok();
                        if result.is_ok() && new {
                            open.sent += 1;
                        }
                        open.sending = false;
                        open.completed = open.completed.wrapping_add(1);
                        open.notice = result.err().map(|Fail(text)| text.message);
                    }
                    drop(state);
                    shared.publish();
                });
            }
            Request::Post(_) | Request::Invoke(..) => {
                let (post, command) = match request {
                    Request::Invoke(post, command) => (post, Some(command)),
                    Request::Post(post) => (post, None),
                    _ => unreachable!(),
                };
                let Post {
                    nonce,
                    channel,
                    body,
                    reply,
                    paths,
                    voice,
                    preview,
                } = post;
                let body = body.trim().to_owned();
                let files = !paths.is_empty() || voice.is_some();
                let refused = if body.is_empty() && !files {
                    Some("There is nothing to send.")
                } else if body.chars().count() > MAX_BODY {
                    Some("The message is too long.")
                } else {
                    None
                };
                // A voice message says nothing of its upload: sending it is
                // one step.
                let first = match refused {
                    Some(why) => Sending::Failed(why.into()),
                    None if !paths.is_empty() => Sending::Uploading(0),
                    None => Sending::Confirming,
                };
                shared.lock().sending(nonce, first);
                shared.publish();
                if refused.is_some() {
                    return;
                }
                let mode = reply.map_or(Write::New, Write::Reply);
                self.spawn(async move {
                    let extra = Extra {
                        nonce: Some(nonce),
                        preview,
                        drop_preview: false,
                        command,
                        original: None,
                    };
                    let result = shared
                        .send(&channel, &body, mode, paths, voice, extra)
                        .await;
                    match result {
                        Ok(id) => shared.lock().taken(nonce, &channel, id),
                        Err(Fail(why)) => shared.lock().sending(nonce, Sending::Failed(why)),
                    }
                    shared.publish();
                });
            }
        }
    }
}

/// A wait for a channel's live group. The server starts another generation
/// when a device does not answer or someone comes or goes, so whichever one
/// settles next counts, not only the one first named.
struct Negotiation {
    channel: String,
    wanted: String,
    /// What was ready and had failed before, which says nothing about this one.
    stale: Option<String>,
    failed: HashSet<String>,
}

impl Negotiation {
    fn start(state: &State, channel: &str, wanted: &str) -> Self {
        let others = |g: &&String| g.as_str() != wanted;
        Self {
            channel: channel.to_owned(),
            wanted: wanted.to_owned(),
            stale: state.ready.get(channel).filter(others).cloned(),
            failed: (state.failed.iter())
                .filter(|(c, _)| c == channel)
                .map(|(_, g)| g)
                .filter(others)
                .cloned()
                .collect(),
        }
    }

    /// The confirmed generation, `Some(None)` once one failed, or None while
    /// nothing has settled.
    fn outcome(&self, state: &State) -> Option<Option<String>> {
        if let Some(ready) = state.ready.get(&self.channel)
            && (*ready == self.wanted || self.stale.as_ref() != Some(ready))
        {
            return Some(Some(ready.clone()));
        }
        (state.failed.iter())
            .any(|(c, g)| *c == self.channel && !self.failed.contains(g))
            .then_some(None)
    }
}

impl Shared {
    /// Keeps the server's icon for its bookmark, to show while it isn't
    /// connected.
    fn keep_icon(&self, path: &str, bytes: &[u8]) {
        let address = self.slot.split('\0').next().unwrap_or_default();
        if let Some(profile) = &self.profile
            && let Err(error) = profile.keep_server_icon(address, &self.server, path, bytes)
        {
            eprintln!("Invid Desktop couldn't keep a server's icon: {error}");
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn changed(&self) {
        self.revision.send_modify(|n| *n += 1);
    }

    /// Asks something that changes nothing by itself: whatever became of it,
    /// it can be asked again.
    async fn ask(&self, record: Value) -> Result<Value> {
        self.put(record).await.map_err(|Fail(e)| match e.why {
            Why::Unknown => Fail(Denied::not_yet(&e.message)),
            _ => Fail(e),
        })
    }

    /// Sends a request on its stream and waits for the answer. With none, what
    /// it asked for may have been done.
    async fn put(&self, mut record: Value) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        record["id"] = json!(id);
        let text = record["op"]
            .as_str()
            .is_some_and(|op| op.starts_with("text."));
        let (tx, rx) = oneshot::channel();
        (self.replies.lock().unwrap_or_else(|p| p.into_inner())).insert(id, tx);
        let stream = if text { &self.text } else { &self.control };
        if stream.try_send(record.to_string()).is_err() {
            (self.replies.lock().unwrap_or_else(|p| p.into_inner())).remove(&id);
            return Err(Fail(Denied::not_yet("The connection was lost.")));
        }
        let lost = || Fail(Denied::unknown());
        let reply = tokio::time::timeout(REPLY, rx).await;
        (self.replies.lock().unwrap_or_else(|p| p.into_inner())).remove(&id);
        reply.map_err(|_| lost())?.map_err(|_| lost())
    }

    /// A group step, whose reply nobody waits for: a refusal means the
    /// generation is over and the server sends another roster.
    fn tell(&self, mut record: Value) {
        record["id"] = json!(self.next.fetch_add(1, Ordering::Relaxed));
        let _ = self.text.try_send(record.to_string());
    }

    /// Wait until `ready` holds, a change at a time, for at most `limit`.
    async fn until(&self, limit: Duration, ready: impl Fn(&State) -> bool) -> bool {
        let mut revision = self.revision.subscribe();
        let deadline = tokio::time::Instant::now() + limit;
        loop {
            revision.borrow_and_update();
            if ready(&self.lock()) {
                return true;
            }
            match tokio::time::timeout_at(deadline, revision.changed()).await {
                Ok(Ok(())) => {}
                _ => return ready(&self.lock()),
            }
        }
    }

    async fn threads(&self, channel: &str, action: Threads, archived: bool) -> Result<Vec<Thread>> {
        if let Threads::Create(name, origin) = action {
            if name.trim().is_empty()
                || name.chars().count() > 100
                || name.chars().any(char::is_control)
            {
                return fail("Choose a thread name of 1 to 100 characters.");
            }
            let response=self.ask(json!({"op":"thread.create","channelId":channel,"name":name,"messageId":origin})).await?;
            if response["ok"] != true {
                return fail("Could not create the thread.");
            }
        }
        let response = self
            .ask(json!({"op":"threads.list","channelId":channel,"archived":archived}))
            .await?;
        if response["ok"] == true
            && let Ok(list) = Vec::<Thread>::deserialize(&response["threads"])
            && list.iter().all(|t| t.valid(channel, archived))
        {
            {
                let mut state = self.lock();
                list.iter().for_each(|t| state.webhooks.thread(&t.id));
            }
            self.keep().await;
            return Ok(list);
        }
        fail("Could not load threads.")
    }

    fn publish(self: &Arc<Self>) {
        // Do not let a slow history render replace a newer live snapshot.
        let _publishing = self.publishing.lock().unwrap_or_else(|e| e.into_inner());
        let state = self.lock();
        let Some(open) = &state.open else {
            let badges = state.activity.badges.clone();
            let search = state.search.clone();
            let alert = state.activity.alert.clone();
            let sends = state.sends.clone();
            let reached = state.reached;
            drop(state);
            self.view.send_replace(TextView {
                badges,
                search,
                alert,
                sends,
                reached,
                ..Default::default()
            });
            return;
        };
        let channel = open.channel.clone();
        let raw = open.raw.clone();
        let pins = open.pins.clone();
        let owner = open.owner.clone();
        drop(state);
        let mut refetch = false;
        let mut messages = Vec::with_capacity(raw.len());
        for message in raw.values() {
            let (mut line, waiting) = self.render(&channel, message, false);
            if let Some(id) = line.reply_to.filter(|_| message["deleted"] != true) {
                let original = raw.get(&id).unwrap_or(&message["replyTo"]);
                let (quoted, waiting) = self.render(&channel, original, true);
                refetch |= waiting;
                let words = self.quoted(&quoted);
                line.quote = Some(match quoted.content {
                    Content::Text { verified: true, .. } => Quote {
                        author_id: quoted.author_id,
                        kind: quoted.kind,
                        author: quoted.shown_name.unwrap_or(quoted.author),
                        words: words
                            .chars()
                            .take(44)
                            .collect::<String>()
                            .replace(['\n', '\r'], " "),
                    },
                    Content::Deleted => Quote::plain("Deleted message"),
                    _ => Quote::plain("Original unavailable"),
                });
            }
            refetch |= waiting;
            messages.push(line);
        }
        let pins = pins.map(|items| {
            Arc::new(
                items
                    .iter()
                    .map(|m| {
                        let (line, waiting) = self.render(&channel, m, false);
                        refetch |= waiting;
                        line
                    })
                    .collect(),
            )
        });
        let mut state = self.lock();
        let Some(open) = state
            .open
            .as_ref()
            .filter(|o| Arc::ptr_eq(&o.owner, &owner))
        else {
            return;
        };
        let view = TextView {
            badges: state.activity.badges.clone(),
            channel: Some(channel.clone()),
            messages: Arc::new(messages),
            pins,
            parent: open.parent.clone(),
            thread: open.thread.clone(),
            started_thread: open
                .thread
                .as_ref()
                .is_some_and(|t| t.creator_id == Some(self.me)),
            threads: open.threads.clone(),
            archived: open.archived,
            can_create: false,
            can_attach: false,
            saving: open.saving,
            loading: open.loading,
            has_before: open.before.is_some(),
            last_read: state.reads.get(&channel).copied().unwrap_or_default(),
            sending: open.sending,
            sends: state.sends.clone(),
            reached: state.reached,
            completed: open.completed,
            write_ok: open.write_ok,
            sent: open.sent,
            can_manage: false,
            can_react: false,
            can_poll: false,
            can_command: false,
            notice: open.notice.clone(),
            operator_reads: state.history.is_some(),
            webhook_reads: state.webhooks.posts_in(&channel),
            webhook_still_reads: state.lingers(&channel),
            webhook_key_changed: state.webhooks.changed(),
            search: state.search.clone(),
            alert: state.activity.alert.clone(),
        };
        let due = refetch && (state.fetched.get(&channel)).is_none_or(|at| at.elapsed() >= REFETCH);
        if due {
            state.fetched.insert(channel.clone(), Instant::now());
        }
        drop(state);
        self.view.send_replace(view);
        if due {
            // Someone online may share the key: ask the server to ask them.
            let shared = self.clone();
            tokio::spawn(async move {
                let _ = shared.sync(&channel, true).await;
            });
        }
    }

    /// The words of a message for a quote. A command's have its names: a
    /// quote is cut short, and nobody names those in it later.
    fn quoted(&self, line: &Message) -> String {
        let state = self.lock();
        let names = &state.access.names;
        let words = (line.plain_naming(|id| names.channels.get(id).cloned())).unwrap_or_default();
        match line.command {
            Some(_) => search::names(&words, &names.people, &names.roles),
            None => words,
        }
    }

    /// One message as the person sees it, and whether its key is missing.
    fn render(&self, channel: &str, message: &Value, quote: bool) -> (Message, bool) {
        self.render_live(channel, message, quote, None)
    }

    /// [`Self::render`] for one whose live record had this digest, where the
    /// open channel doesn't hold it.
    fn render_live(
        &self,
        channel: &str,
        message: &Value,
        quote: bool,
        digest: Option<[u8; 48]>,
    ) -> (Message, bool) {
        let id = message["id"].as_u64().unwrap_or(0);
        let author_id = message["author"]["id"].as_u64().unwrap_or(0);
        let mut line = Message {
            id,
            author: message["author"]["username"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
            author_id,
            kind: AuthorKind::of(&message["author"]),
            shown_name: None,
            shown_picture: None,
            author_avatar: message["author"]["avatar"]
                .as_str()
                .and_then(crate::avatars::avatar_path),
            created_at: message["createdAt"].as_u64().unwrap_or(0),
            edited: !message["editedAt"].is_null(),
            mine: author_id == self.me,
            reply_to: message["replyTo"]["id"].as_u64(),
            quote: None,
            filenames: Vec::new(),
            pinned: !message["pinnedAt"].is_null(),
            reactions: Vec::new(),
            reactors: Vec::new(),
            attachments: Vec::new(),
            content: Content::Unreadable,
            poll: None,
            preview: None,
            embeds: Vec::new(),
            pictures: Vec::new(),
            command: None,
        };
        for r in message["reactions"].as_array().into_iter().flatten() {
            let (Some(ids), Some(emoji)) = (r["userIds"].as_array(), r["emoji"].as_str()) else {
                continue;
            };
            line.reactions.push((
                emoji.to_owned(),
                ids.len(),
                ids.iter().any(|id| *id == self.me),
            ));
            line.reactors.push(
                ids.iter()
                    .filter_map(crate::community::user_id)
                    .take(MAX_REACTORS)
                    .collect(),
            );
        }
        self.lock().webhooks.learn(message);
        let claimed = webhook::claimed(message);
        if claimed {
            webhook::claim(&mut line);
        }
        if message["deleted"] == true {
            line.content = Content::Deleted;
            return (line, false);
        }
        if webhook::sealed(message) {
            return self.render_webhook(channel, message, line, quote);
        }
        // A webhook's are always sealed by the server's own device.
        if claimed {
            return (line, false);
        }
        if let Some(poll) = Poll::parse(&message["poll"]) {
            // Its body is the line older clients show in its place.
            line.content = Content::Unencrypted(poll.question.clone());
            line.poll = Some(poll);
            return (line, false);
        }
        if message["sealed"].is_null() {
            line.content = Content::Unencrypted(message["body"].as_str().unwrap_or("").to_owned());
            return (line, false);
        }
        let Ok(sealed) = Sealed::deserialize(&message["sealed"]) else {
            return (line, false);
        };
        let mut state = self.lock();
        if state.webhooks.is_id(&sealed.device) {
            return (line, false);
        }
        let slot = (channel.to_owned(), sealed.epoch);
        let Some(secret) = state.secrets.get(&slot) else {
            line.content = state.awaited(slot);
            return (line, true);
        };
        let key = e2ee::derive_key(secret, "text", channel, sealed.epoch);
        let live = digest.or_else(|| (state.open.as_ref()).and_then(|o| o.live.get(&id).copied()));
        let sender = (state.trust.pinned.get(&sealed.device)).filter(|b| b.user_id == author_id);
        let current = (state.trust.devices.get(&sealed.device))
            .is_some_and(|b| sender.is_some_and(|s| s.ed25519 == b.ed25519));
        let Ok(opened) = e2ee::open(&key, channel, author_id, &sealed, sender) else {
            return (line, false);
        };
        // A live record must match the archive, from a device trusted now.
        if live.is_some_and(|digest| digest != opened.digest)
            || (live.is_some() && !current)
            || (!opened.signed && (live.is_some() || sender.is_some()))
        {
            return (line, false);
        }
        if !quote
            && (opened
                .mentions
                .as_ref()
                .is_some_and(|m| !m.agrees(&message["mentions"]))
                || (opened.mentions.is_none() && !message["mentions"].is_null()))
        {
            return (line, false);
        }
        // The same text shown again under another message is a replay.
        let first = if quote {
            state.uids.get(&opened.uid).copied().unwrap_or(id)
        } else {
            state.first(&opened.uid, id)
        };
        if first != id {
            return (line, false);
        }
        if opened.signed
            && opened.attachments > 0
            && !quote
            && let Ok(files) = files::verified(&opened, message)
        {
            line.filenames = files.iter().map(files::suggestion).collect();
            line.attachments = files
                .iter()
                .filter_map(|f| {
                    Some(Attachment {
                        kind: kind_of(f.kind())?,
                        mime: f.mime().to_owned(),
                        size: f.size(),
                        name: f.display_name(),
                        voice: f.voice(),
                    })
                })
                .collect();
        }
        if !quote
            && let Some(card) = opened.preview.as_ref()
            && previewed(card, message)
        {
            line.preview = Some(LinkPreview {
                url: card.url.clone(),
                title: card.title.clone(),
                description: card.description.clone(),
                site: card.site.clone(),
                image: card.image.as_ref().map(|i| (i.w, i.h)),
            });
        }
        line.command = opened.command.filter(|c| c.flagged(message));
        line.content = Content::Text {
            body: opened.body,
            verified: opened.signed,
            attachments: opened.attachments,
        };
        (line, false)
    }

    /// The same for a message sealed as a webhook's. Whatever fails a check
    /// is unreadable; none of its text is shown.
    fn render_webhook(
        &self,
        channel: &str,
        message: &Value,
        mut line: Message,
        quote: bool,
    ) -> (Message, bool) {
        let mut state = self.lock();
        let unlisted = (state.open.as_ref()).is_some_and(|o| o.unlisted.contains(&line.id));
        if unlisted {
            return (line, false);
        }
        let opened = match webhook::read(&state, channel, message) {
            webhook::Read::Opened(opened) => opened,
            webhook::Read::NoKey(epoch) => {
                line.content = state.awaited((channel.to_owned(), epoch));
                return (line, true);
            }
            webhook::Read::Refused => return (line, false),
        };
        let first = if quote {
            state.uids.get(opened.uid()).copied().unwrap_or(line.id)
        } else {
            state.first(opened.uid(), line.id)
        };
        if first == line.id {
            opened.show(&mut line, message);
        }
        (line, false)
    }
}

/// The largest link preview picture the server keeps, as ciphertext.
const PREVIEW_BYTES: u64 = 512 * 1024;

/// Whether a sealed preview's picture is the one the message carries in
/// `previews` (a card without one needs nothing of the server).
fn previewed(card: &e2ee::SealedPreview, message: &Value) -> bool {
    let Some(image) = &card.image else {
        return true;
    };
    message["previews"].as_array().is_some_and(|rows| {
        rows.len() == 1
            && rows[0]["id"] == image.id.as_str()
            && rows[0]["kind"] == "image"
            && rows[0]["size"]
                .as_u64()
                .is_some_and(|n| (17..=PREVIEW_BYTES).contains(&n))
    })
}

/// Run a device-key operation off the async workers: the protected key
/// may wait on the OS credential store.
async fn blocking<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|_| Fail("The device key is unavailable.".into()))
}

impl Shared {
    /// Loads a page of the open channel's history, and the pages before it
    /// up to a message a `Show` wants. They are published together.
    async fn load_history(
        self: &Arc<Self>,
        channel: String,
        mut before: Option<u64>,
        owner: Arc<()>,
    ) {
        if before.is_none() {
            let _ = self.sync(&channel, false).await;
        }
        let mut limit = 50;
        loop {
            let mut query = json!({"op":"text.history","channelId":channel,"limit":limit});
            if let Some(cursor) = before {
                query["before"] = json!(cursor);
            }
            let reply = self.ask_history(query).await;
            let mut state = self.lock();
            let state = &mut *state;
            let Some(open) = (state.open.as_mut()).filter(|o| Arc::ptr_eq(&owner, &o.owner)) else {
                return;
            };
            let problem = match reply {
                Ok(reply) if reply["ok"] == true => match page(&reply, &channel, before) {
                    Ok((messages, cursor)) => {
                        open.before = cursor;
                        for (id, m) in messages {
                            open.raw.entry(id).or_insert_with(|| m.clone());
                        }
                        None
                    }
                    Err(Fail(e)) => Some(e.message),
                },
                Ok(reply) => Some(
                    reply["message"]
                        .as_str()
                        .unwrap_or("The channel's history could not be loaded.")
                        .to_owned(),
                ),
                Err(Fail(e)) => Some(e.message),
            };
            if problem.is_none()
                && open.raw.len() < REACH_MAX
                && let Some(cursor) = open.further()
            {
                before = Some(cursor);
                limit = PAGE_MAX;
                continue;
            }
            if problem.is_some() {
                open.notice = problem;
            }
            open.loading = false;
            if let Some((_, number)) = open.reach.take() {
                state.reached = number;
            }
            break;
        }
        self.publish();
        self.keep().await;
    }

    /// Asks for history, waiting when the server says this app asked too
    /// much at once: many pages in a row use up its request budget.
    async fn ask_history(&self, query: Value) -> Result<Value> {
        for _ in 0..10 {
            let reply = self.ask(query.clone()).await?;
            if reply["error"] != "busy" {
                return Ok(reply);
            }
            let wait = reply["retryAfter"].as_u64().unwrap_or(1).clamp(1, 5);
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
        self.ask(query).await
    }

    /// `Request::Asked`: does it, and says what became of it.
    async fn asked(self: Arc<Self>, asked: Asked) {
        fn plain<T>(result: Result<T>) -> std::result::Result<T, Denied> {
            result.map_err(|Fail(denied)| denied)
        }
        match asked {
            Asked::Act(id, action, answer) => {
                let result = match self.put(act(id, action)).await {
                    Ok(reply) if reply["ok"] == true => Ok(()),
                    Ok(reply) => Err(Denied::refused(&reply, refusal(&reply))),
                    Err(Fail(denied)) => Err(denied),
                };
                let _ = answer.send(result);
            }
            Asked::Post(post, answer) => {
                let _ = answer.send(plain(self.post(post).await));
            }
            Asked::Edit {
                channel,
                id,
                body,
                answer,
            } => {
                let _ = answer.send(plain(self.edit(&channel, id, &body).await));
            }
            Asked::History {
                channel,
                before,
                limit,
                answer,
            } => {
                let past = self.past(&channel, before, limit).await;
                let _ = answer.send(plain(past.map(|(page, _)| page)));
                self.keep().await;
            }
            // Never told here: the session asks for these itself.
            Asked::Moderate { .. } | Asked::Community(..) => {}
        }
    }

    /// `Asked::Post`, words alone.
    async fn post(self: &Arc<Self>, post: Post) -> Result<u64> {
        let body = post.body.trim();
        if body.is_empty() {
            return fail("There is nothing to send.");
        }
        if body.chars().count() > MAX_BODY {
            return fail("The message is too long.");
        }
        let extra = Extra {
            nonce: Some(post.nonce),
            preview: None,
            drop_preview: false,
            command: None,
            original: None,
        };
        let mode = post.reply.map_or(Write::New, Write::Reply);
        let sent = (self.send(&post.channel, body, mode, Vec::new(), None, extra)).await;
        // The live record may have come without the reply.
        let taken = match self.lock().sends.get(&post.nonce) {
            Some(Sending::Sent(id)) => Some(*id),
            _ => None,
        };
        let sent = match (sent, taken) {
            (Err(_), Some(id)) => Ok(id),
            (sent, _) => sent,
        };
        match &sent {
            Ok(id) => self.lock().taken(post.nonce, &post.channel, *id),
            Err(Fail(denied)) => {
                let failed = Sending::Failed(denied.clone());
                self.lock().sending(post.nonce, failed);
            }
        }
        self.publish();
        sent
    }

    /// `Asked::Edit`: reads the message first, which needn't be one that was
    /// seen before.
    async fn edit(self: &Arc<Self>, channel: &str, id: u64, body: &str) -> Result<()> {
        let body = body.trim();
        if body.chars().count() > MAX_BODY {
            return fail("The message is too long.");
        }
        let (_, raw) = (self.past(channel, Some(id.saturating_add(1)), 1)).await?;
        let original = (raw.into_iter().next_back())
            .filter(|m| m["id"] == id && m["deleted"] != true)
            .ok_or_else(|| {
                let why = "There is no such message in this channel.";
                Fail(Denied::as_server("not_found", why))
            })?;
        if original["author"]["id"] != self.me {
            let why = "You can only edit your own messages.";
            return Err(Fail(Denied::as_server("forbidden", why)));
        }
        let extra = Extra {
            nonce: None,
            preview: None,
            drop_preview: false,
            command: None,
            original: Some(original),
        };
        let mode = Write::Edit(id);
        (self.send(channel, body, mode, Vec::new(), None, extra)).await?;
        Ok(())
    }

    /// A page of a channel's history, which nothing here keeps, and the same
    /// as the server gave it.
    async fn past(
        self: &Arc<Self>,
        channel: &str,
        before: Option<u64>,
        limit: usize,
    ) -> Result<(Page, Vec<Value>)> {
        let _ = self.sync(channel, false).await;
        let mut query =
            json!({"op":"text.history","channelId":channel,"limit":limit.clamp(1, PAGE_MAX)});
        if let Some(before) = before {
            query["before"] = json!(before);
        }
        let reply = self.ask(query).await?;
        if reply["ok"] != true {
            return Err(Fail(Denied::refused(&reply, refusal(&reply))));
        }
        let (rows, cursor) = page(&reply, channel, before)?;
        let rows: Vec<Value> = rows.into_iter().map(|(_, m)| m.clone()).collect();
        let shown = || -> Vec<(Message, bool)> {
            (rows.iter())
                .map(|m| self.render(channel, m, false))
                .collect()
        };
        let mut lines = shown();
        // A key may be on its way, but one that never came isn't waited for.
        let lacking: Vec<u64> = (lines.iter().zip(&rows))
            .filter(|((line, waiting), _)| *waiting && line.content == Content::Waiting)
            .filter_map(|(_, m)| m["sealed"]["epoch"].as_u64())
            .collect();
        if !lacking.is_empty() {
            let _ = self.sync(channel, true).await;
            let all = |s: &State| lacking.iter().all(|e| s.held(channel, *e));
            self.until(SHARE_WAIT, all).await;
            lines = shown();
        }
        let page = Page {
            messages: lines.into_iter().map(|(line, _)| line).collect(),
            more: cursor.is_some(),
        };
        Ok((page, rows))
    }

    /// `Request::Show`: opens the place, then loads back to the message.
    async fn show(self: Arc<Self>, show: Show) {
        let Show {
            channel,
            parent,
            message,
            number,
        } = show;
        let open_here = |state: &State| state.open.as_ref().is_some_and(|o| o.channel == channel);
        let mut thread = None;
        if let Some(parent) = &parent
            && !open_here(&self.lock())
        {
            for archived in [false, true] {
                let list = self
                    .threads(parent, Threads::List(archived), archived)
                    .await;
                thread = (list.unwrap_or_default().into_iter()).find(|t| t.id == channel);
                if thread.is_some() {
                    break;
                }
            }
        }
        let start = {
            let mut state = self.lock();
            // Another message was asked for meanwhile.
            if state.showing != number {
                return;
            }
            let fresh = if open_here(&state) {
                None
            } else if parent.is_some() && thread.is_none() {
                state.reached = number;
                drop(state);
                self.publish();
                return;
            } else {
                match state.start(&channel, parent, thread) {
                    Some(owner) => Some((None, owner)),
                    None => {
                        state.reached = number;
                        drop(state);
                        self.publish();
                        return;
                    }
                }
            };
            let state = &mut *state;
            let Some(open) = state.open.as_mut() else {
                return;
            };
            open.reach = Some((message, number));
            if fresh.is_some() {
                fresh
            } else if open.loading {
                // The page on its way goes on to the message.
                return;
            } else if let Some(before) = open.further() {
                open.loading = true;
                open.notice = None;
                Some((Some(before), open.owner.clone()))
            } else {
                open.reach = None;
                state.reached = number;
                None
            }
        };
        self.publish();
        if let Some((before, owner)) = start {
            self.load_history(channel, before, owner).await;
        }
    }

    /// Ask the server for the channel's text epochs this device holds a
    /// wrap for. The server asks others to share the ones it lacks.
    async fn sync(self: &Arc<Self>, channel: &str, force: bool) -> Result<()> {
        {
            let mut state = self.lock();
            if !state.synced.insert(channel.to_owned()) && !force {
                return Ok(());
            }
            state.fetched.insert(channel.to_owned(), Instant::now());
        }
        let reply = self
            .ask(json!({"op":"e2ee.keys","channelId":channel}))
            .await;
        let reply = match reply {
            Ok(reply) if reply["ok"] == true => reply,
            _ => {
                self.lock().synced.remove(channel);
                return not_yet("The channel's keys could not be fetched.");
            }
        };
        self.lock()
            .note(channel, reply["latest"].as_u64().unwrap_or(0), None);
        for commit in reply["epochs"].as_array().into_iter().flatten() {
            let _ = self.accept(commit.clone()).await;
        }
        Ok(())
    }

    /// A text commit or share for this device: checked against the pinned
    /// sender (or the history device), opened and kept.
    async fn accept(self: &Arc<Self>, commit: Value) -> Result<()> {
        let commit = Commit::deserialize(&commit).map_err(|_| Fail("invalid commit".into()))?;
        let signer = self.lock().signer(&commit.sender);
        if !signer.is_some_and(|s| commit.verify(e2ee::TEXT, &s)) {
            return fail("A key from an unknown device was ignored.");
        }
        let channel = commit.channel_id.clone();
        let told = {
            let mut state = self.lock();
            state.note(&channel, commit.epoch, Some(commit.created_at));
            // Whoever made or shared the key may have given the server it.
            state.webhooks.named(&channel, commit.epoch, &commit.pairs)
        };
        self.keep().await;
        if self.lock().held(&channel, commit.epoch) {
            if told {
                self.publish();
            }
            return Ok(());
        }
        let keys = self.keys.clone();
        let epoch = commit.epoch;
        let secret = blocking(move || commit.open(&*keys)).await??;
        self.hold(&channel, epoch, secret).await;
        Ok(())
    }

    /// Keep a secret: in memory, then in the protected profile.
    async fn hold(self: &Arc<Self>, channel: &str, epoch: u64, secret: Secret) {
        let saved = Zeroizing::new(B64.encode(*secret));
        {
            let mut state = self.lock();
            state.secrets.insert((channel.to_owned(), epoch), secret);
            state.note(channel, epoch, None);
            state.wanted.remove(&(channel.to_owned(), epoch));
            self.retry_incoming(&mut state, channel, epoch);
        }
        self.changed();
        self.publish();
        if let Some(profile) = self.profile.clone() {
            let slot = format!("{}\0text\0{channel}\0{epoch:012}", self.slot);
            let _ = blocking(move || profile.save_epochs(vec![(slot, saved)])).await;
        }
    }

    /// Everyone's devices who may read the channel, the history device and,
    /// where a webhook posts, the webhook device.
    fn recipients(&self, channel: &str, strict: bool) -> Vec<Bundle> {
        let state = self.lock();
        let mut list: Vec<Bundle> = (state.trust.devices.values())
            .filter(|b| b.user_id == self.me || state.access.may_read(channel, b.user_id, strict))
            .cloned()
            .collect();
        list.extend(state.history.clone());
        list.retain(|b| !state.webhooks.is(b));
        list.extend(state.webhook_recipient(channel));
        list
    }

    /// Start epoch `epoch` for `recipients`. If another device made it
    /// first, its commit is waited for instead.
    async fn new_epoch(
        self: &Arc<Self>,
        channel: &str,
        epoch: u64,
        recipients: Vec<Bundle>,
        fallback: bool,
    ) -> Result<()> {
        if !self.lock().creating.insert(channel.to_owned()) {
            self.until(REPLY, |s| !s.creating.contains(channel)).await;
            return Ok(());
        }
        let result = self.create(channel, epoch, recipients, fallback).await;
        self.lock().creating.remove(channel);
        self.changed();
        result
    }

    async fn create(
        self: &Arc<Self>,
        channel: &str,
        epoch: u64,
        mut recipients: Vec<Bundle>,
        fallback: bool,
    ) -> Result<()> {
        let mut strict = !fallback;
        let (reply, at, secret, sent) = loop {
            // A new one for each try: the server has seen the wraps of the
            // last, and may have kept one for a device this leaves out.
            let secret: Secret = Zeroizing::new(e2ee::random::<32>()?);
            // Never given to the webhook device without a lasting note of it.
            let hooked = {
                let mut state = self.lock();
                let hooked = recipients.iter().any(|b| state.webhooks.is(b));
                if hooked {
                    state.webhooks.sending(channel, epoch);
                }
                hooked
            };
            if hooked && !self.keep().await {
                let mut state = self.lock();
                state.webhooks.sent(channel, epoch, false);
                recipients.retain(|b| !state.webhooks.is(b));
            }
            let sent: Vec<Bundle> = recipients.clone();
            let (keys, owned, at) = (self.keys.clone(), channel.to_owned(), now_ms());
            let copy = secret.clone();
            let commit = blocking(move || {
                let refs: Vec<&Bundle> = recipients.iter().collect();
                Commit::create(&*keys, e2ee::TEXT, &owned, epoch, &copy, &refs, at)
            })
            .await??;
            let reply = self
                .ask(json!({"op":"e2ee.commit","commit":commit}))
                .await?;
            // A guess about who may read was wrong: only those known.
            if reply["error"] == "invalid" && !strict {
                strict = true;
                recipients = self.recipients(channel, true);
                continue;
            }
            // The channel's last webhook may be gone before this device is
            // told: the key goes on without the server's.
            if reply["error"] == "invalid" && sent.iter().any(|b| b.user_id == webhook::USER) {
                recipients = sent.clone();
                recipients.retain(|b| b.user_id != webhook::USER);
                if !recipients.is_empty() {
                    continue;
                }
            }
            break (reply, at, secret, sent);
        };
        // Before the key in use is looked for, whose own list may name the
        // device.
        let used = {
            let mut state = self.lock();
            let hooked = sent.iter().any(|b| state.webhooks.is(b));
            let used = reply["ok"] == true && reply["created"] == true && hooked;
            state.webhooks.sent(channel, epoch, used);
            used
        };
        if !used {
            self.keep().await;
            self.publish();
        }
        if reply["ok"] != true {
            if reply["error"] == "stale" {
                return self.sync(channel, true).await;
            }
            return fail("The channel's new key was refused.");
        }
        if reply["created"] == true {
            self.lock().note(channel, epoch, Some(at));
            self.hold(channel, epoch, secret).await;
        } else {
            self.lock().note(channel, epoch, None);
            if !self
                .until(Duration::from_secs(3), |s| s.held(channel, epoch))
                .await
            {
                self.sync(channel, true).await?;
            }
        }
        Ok(())
    }

    /// The text epoch to seal with now, making the first or a newer one when needed.
    async fn sending_epoch(self: &Arc<Self>, channel: &str) -> Result<u64> {
        let _ = self.sync(channel, false).await;
        for attempt in 0..3 {
            let (latest, held, born) = {
                let state = self.lock();
                let latest = state.latest.get(channel).copied().unwrap_or(0);
                let born = state.born.get(&(channel.to_owned(), latest)).copied();
                (latest, state.held(channel, latest), born)
            };
            if latest == 0 {
                let recipients = self.recipients(channel, false);
                self.new_epoch(channel, 1, recipients, true).await?;
                continue;
            }
            // The server was given this key for a webhook that is gone: write
            // nothing more under it.
            if self.lock().lingers(channel) {
                let recipients = self.recipients(channel, false);
                self.new_epoch(channel, latest + 1, recipients, true)
                    .await?;
                continue;
            }
            if held {
                if born.is_some_and(|at| now_ms().saturating_sub(at) > ROTATE_MS) && attempt == 0 {
                    // A day-old epoch: the sender starts the next one.
                    let recipients = self.recipients(channel, false);
                    let _ = self.new_epoch(channel, latest + 1, recipients, true).await;
                    if self.lock().held(channel, latest + 1) {
                        return Ok(latest + 1);
                    }
                }
                return Ok(latest);
            }
            // Someone online may share the newest key; if nobody does, start one.
            let _ = self.sync(channel, true).await;
            if self.until(SHARE_WAIT, |s| s.held(channel, latest)).await {
                return Ok(latest);
            }
            let recipients = self.recipients(channel, false);
            self.new_epoch(channel, latest + 1, recipients, true)
                .await?;
        }
        not_yet("This channel's keys haven't reached you yet. Try again in a moment.")
    }

    /// `e2ee.need`: share the epochs held here with a device that lacks them.
    async fn need(self: &Arc<Self>, event: &Value) {
        let (Some(channel), Some(device)) = (event["channelId"].as_str(), event["device"].as_str())
        else {
            return;
        };
        for epoch in event["epochs"].as_array().into_iter().flatten() {
            let Some(epoch) = epoch.as_u64() else {
                continue;
            };
            let hooked = self.lock().webhooks.is_id(device);
            if hooked && !self.webhook_ready(channel, epoch).await {
                continue;
            }
            let recipient = {
                let mut state = self.lock();
                let recipient = state.lacking(channel, device, epoch);
                if hooked && recipient.is_some() {
                    state.webhooks.give(channel, epoch);
                }
                recipient
            };
            let Some(recipient) = recipient else {
                continue;
            };
            // Never given without a lasting note of it.
            if hooked && !self.keep().await {
                continue;
            }
            if hooked {
                self.publish();
            }
            let Some(secret) = self
                .lock()
                .secrets
                .get(&(channel.to_owned(), epoch))
                .cloned()
            else {
                continue;
            };
            let (keys, owned, bundle) = (self.keys.clone(), channel.to_owned(), recipient);
            let Ok(Ok(commit)) = blocking(move || {
                Commit::create(
                    &*keys,
                    e2ee::TEXT,
                    &owned,
                    epoch,
                    &secret,
                    &[&bundle],
                    now_ms(),
                )
            })
            .await
            else {
                continue;
            };
            let mut commit = json!(commit);
            commit["share"] = json!(true);
            let _ = self.ask(json!({"op":"e2ee.commit","commit":commit})).await;
        }
    }

    /// `e2ee.rekey`: the server asks this device to start a text epoch.
    async fn rekey(self: &Arc<Self>, event: &Value) {
        let (Some(channel), Some(epoch)) = (event["channelId"].as_str(), event["epoch"].as_u64())
        else {
            return;
        };
        if event["scope"] != "text" {
            return;
        }
        let recipients: Vec<Bundle> = {
            let state = self.lock();
            state.rekeyed(channel, &event["devices"])
        };
        if !recipients.is_empty() {
            let _ = self.new_epoch(channel, epoch, recipients, false).await;
        }
    }

    /// The channel's confirmed live group, asking the server for it.
    async fn live_group(self: &Arc<Self>, channel: &str) -> Result<String> {
        let reply = self
            .ask(json!({"op":"text.prepare","channelId":channel}))
            .await?;
        let Some(generation) = reply["generation"].as_str().filter(|_| reply["ok"] == true) else {
            let words = (reply["message"].as_str())
                .unwrap_or("Encrypted text is unavailable in this channel.");
            return Err(Fail(Denied::refused(&reply, words.into())));
        };
        let negotiation = Negotiation::start(&self.lock(), channel, generation);
        self.until(Duration::from_secs(55), |s| {
            negotiation.outcome(s).is_some()
        })
        .await;
        let state = self.lock();
        let generation = match negotiation.outcome(&state) {
            Some(Some(generation)) => generation,
            Some(None) => {
                return not_yet("Encryption could not be confirmed. Try again in a moment.");
            }
            None => return not_yet("The channel's devices haven't confirmed encryption yet."),
        };
        let roster = state.rosters.get(channel).cloned().unwrap_or_default();
        if state.trust.approves(&roster) != Verdict::Approved {
            return fail("Verify the changed device keys before sending.");
        }
        Ok(generation)
    }

    fn attachment(&self, channel: &str, id: u64, index: usize) -> Result<files::File> {
        let state = self.lock();
        let m = state
            .open
            .as_ref()
            .filter(|o| o.channel == channel)
            .and_then(|o| o.raw.get(&id))
            .ok_or_else(|| Fail("The message is unavailable.".into()))?;
        if let Some(n) = embed::picture_at(index) {
            return webhook::picture(&state, channel, (id, m), n)
                .ok_or_else(|| Fail("Attachment unavailable.".into()));
        }
        let opened = Self::verified(&state, channel, id, m)?;
        if index == PREVIEW {
            let image = (opened.preview.as_ref())
                .filter(|p| previewed(p, m))
                .and_then(|p| p.image.as_ref())
                .ok_or_else(|| Fail("Attachment unavailable.".into()))?;
            let size = m["previews"][0]["size"].as_u64().unwrap_or(0) as usize;
            return Ok(files::File::preview(image, size.saturating_sub(16)));
        }
        files::verified(&opened, m)?
            .into_iter()
            .nth(index)
            .ok_or_else(|| Fail("Attachment unavailable.".into()))
    }

    fn original(
        &self,
        channel: &str,
        mode: Write,
        given: Option<&Value>,
    ) -> Result<Option<e2ee::Opened>> {
        // A reply needs nothing of the original here: the server checks it
        // is in the channel, which need not be open any more.
        let id = match mode {
            Write::New | Write::Reply(_) => return Ok(None),
            Write::Edit(id) => id,
        };
        let state = self.lock();
        let held = || {
            (state.open.as_ref().filter(|o| o.channel == channel))?
                .raw
                .get(&id)
        };
        let m = (given.or_else(held))
            .filter(|m| m["deleted"] != true)
            .ok_or_else(|| Fail("The original message is unavailable.".into()))?;
        if m["author"]["id"] != self.me {
            return fail("You can only edit your own messages.");
        }
        Self::verified(&state, channel, id, m).map(Some)
    }

    fn verified(state: &State, channel: &str, id: u64, m: &Value) -> Result<e2ee::Opened> {
        let author = m["author"]["id"]
            .as_u64()
            .filter(|_| m["deleted"] != true)
            .ok_or_else(|| Fail("Cannot verify this message.".into()))?;
        let sealed = Sealed::deserialize(&m["sealed"])
            .map_err(|_| Fail("Cannot verify this message.".into()))?;
        let secret = state
            .secrets
            .get(&(channel.to_owned(), sealed.epoch))
            .ok_or_else(|| Fail("Missing the original encryption key.".into()))?;
        let key = e2ee::derive_key(secret, "text", channel, sealed.epoch);
        let original = e2ee::open(
            &key,
            channel,
            author,
            &sealed,
            state
                .trust
                .pinned
                .get(&sealed.device)
                .filter(|b| b.user_id == author),
        )?;
        if !original.signed
            || state.uids.get(&original.uid) != Some(&id)
            || state
                .open
                .as_ref()
                .and_then(|o| o.live.get(&id))
                .is_some_and(|d| *d != original.digest)
        {
            return fail("Cannot verify this message.");
        }
        Ok(original)
    }

    async fn send(
        self: &Arc<Self>,
        channel: &str,
        body: &str,
        mode: Write,
        paths: Vec<PathBuf>,
        voice: Option<VoiceUpload>,
        extra: Extra,
    ) -> Result<u64> {
        let Extra {
            nonce,
            preview,
            drop_preview,
            command,
            original: edited,
        } = extra;
        let original = self.original(channel, mode, edited.as_ref())?;
        if original.is_some() && (!paths.is_empty() || voice.is_some()) {
            return fail("Cannot add attachments to an edit.");
        }
        if body.is_empty()
            && matches!(mode, Write::Edit(_))
            && original.as_ref().is_some_and(|o| o.attachments == 0)
        {
            return fail("An edit can't leave the message empty. Delete it instead.");
        }
        let files = match voice {
            Some(v) => vec![self.media.upload_voice(channel, v.ogg, v.info).await?],
            None => {
                let count = paths.len() as u64;
                let progress = nonce.map(|nonce| {
                    let shared = self.clone();
                    let progress: files::Progress = Arc::new(move |index, sent, total| {
                        let percent = uploaded(index as u64, count, sent, total);
                        {
                            let mut state = shared.lock();
                            if state.sends.get(&nonce) == Some(&Sending::Uploading(percent)) {
                                return;
                            }
                            state.sending(nonce, Sending::Uploading(percent));
                        }
                        shared.publish();
                    });
                    progress
                });
                self.media.upload(channel, paths, progress).await?
            }
        };
        // A new card's picture goes up as the files did; an edit keeps the
        // card it had while its link is still there, or takes it away.
        let (supported, had_preview) = {
            let state = self.lock();
            let had = match mode {
                Write::Edit(id) => (edited.as_ref())
                    .or_else(|| state.open.as_ref()?.raw.get(&id))
                    .and_then(|m| m["previews"].as_array())
                    .is_some_and(|rows| !rows.is_empty()),
                _ => false,
            };
            (state.link_previews, had)
        };
        let links = crate::link_preview::body_links(body);
        let card = match (&original, preview) {
            (Some(old), _) => old
                .preview
                .clone()
                .filter(|p| !drop_preview && links.contains(&p.url)),
            (None, Some(card)) if supported && links.contains(&card.url) => {
                let image = match &card.image {
                    Some(t) => self
                        .media
                        .upload_preview(channel, t.jpeg.clone())
                        .await
                        .ok()
                        .map(|file| file.sealed_image(t.width, t.height)),
                    None => None,
                };
                Some(e2ee::SealedPreview {
                    url: card.url,
                    title: card.title,
                    description: card.description,
                    site: card.site,
                    image,
                })
            }
            (None, _) => None,
        };
        let removed = original.as_ref().is_some_and(|o| o.preview.is_some()) || had_preview;
        if let Some(nonce) = nonce {
            self.lock().sending(nonce, Sending::Confirming);
            self.publish();
        }
        let ids: Vec<_> = files.iter().map(|f| f.id.clone()).collect();
        let descriptors = Zeroizing::new(
            serde_json::to_string(&files).map_err(|_| Fail("Invalid attachments.".into()))?,
        );
        let epoch = self.sending_epoch(channel).await?;
        let generation = self.live_group(channel).await?;
        let key = {
            let state = self.lock();
            let secret = (state.secrets.get(&(channel.to_owned(), epoch)))
                .ok_or_else(|| Fail("The channel is missing its encryption keys.".into()))?;
            e2ee::derive_key(secret, "text", channel, epoch)
        };
        let (keys, owned, text, me) = (
            self.keys.clone(),
            channel.to_owned(),
            body.to_owned(),
            self.me,
        );
        let flag = command.as_ref().map(Invocation::flag);
        let draft = blocking(move || {
            let source = match &original {
                Some(old) => e2ee::Source::Edit(old),
                None => e2ee::Source::Fresh(&descriptors),
            };
            e2ee::write_draft(
                &*keys,
                &owned,
                epoch,
                me,
                &text,
                now_ms(),
                source,
                card.as_ref(),
                command.as_ref(),
            )
        })
        .await?
        .map_err(|e| match &flag {
            Some(_) => Fail("That is too much text for one command.".into()),
            None => e.into(),
        })?;
        let digest = e2ee::sha384(&draft.plaintext);
        let payload = Zeroizing::new(B64.encode(&*draft.plaintext));
        let sealed = (self.groups.lock().unwrap_or_else(|p| p.into_inner())).handle(json!({
            "op":"seal","channelId":channel,"generation":generation,"epoch":epoch,"body":*payload}));
        let Some(mls) = sealed
            .ok()
            .and_then(|v| v["mls"].as_str().map(String::from))
        else {
            return not_yet("The channel's encryption changed. Send again.");
        };
        {
            let mut state = self.lock();
            if state.ready.get(channel) != Some(&generation) {
                return not_yet("The channel's encryption changed. Send again.");
            }
            if state.sent.len() >= 64 {
                let oldest = state.sent.keys().next().cloned();
                oldest.map(|k| state.sent.remove(&k));
            }
            state.sent.insert(
                mls.clone(),
                (channel.to_owned(), generation.clone(), epoch, digest),
            );
            let State { sent, posted, .. } = &mut *state;
            posted.retain(|k, _| sent.contains_key(k));
            if let Some(nonce) = nonce {
                posted.insert(mls.clone(), nonce);
            }
        }
        let sealed = e2ee::seal(
            &key,
            channel,
            epoch,
            self.me,
            self.keys.device(),
            Some((generation, mls)),
            &draft.plaintext,
        )?;
        let mut request = json!({"op":"text.send","channelId":channel,"sealed":sealed});
        match mode {
            Write::New => {}
            Write::Reply(id) => request["replyTo"] = json!(id),
            Write::Edit(id) => {
                request["op"] = json!("text.edit");
                request["messageId"] = json!(id);
                request.as_object_mut().unwrap().remove("channelId");
            }
        }
        if !ids.is_empty() {
            request["attachmentIds"] = json!(ids);
        }
        match (mode, draft.preview.as_ref().and_then(|p| p.image.as_ref())) {
            (Write::Edit(_), _) if removed && draft.preview.is_none() && supported => {
                request["previewIds"] = json!([]);
            }
            (Write::Edit(_), _) => {}
            (_, Some(image)) => request["previewIds"] = json!([image.id]),
            (_, None) => {}
        }
        if let Some(tags) = draft.mentions {
            request["mentions"] = json!(tags);
        }
        if let Some(flag) = flag {
            request["command"] = flag;
        }
        let reply = self.put(request).await?;
        if reply["ok"] != true {
            return Err(Fail(Denied::refused(&reply, refusal(&reply))));
        }
        Ok(reply["message"]["id"].as_u64().unwrap_or(0))
    }

    /// Group negotiation and live messages, one at a time in arrival order.
    async fn ordered(self: &Arc<Self>, event: Value) {
        let name = event["event"].as_str().unwrap_or("");
        if matches!(name, "message" | "message.updated") {
            self.live(&event).await;
            return;
        }
        let (Some(channel), Some(generation)) =
            (event["channelId"].as_str(), event["generation"].as_str())
        else {
            return;
        };
        let context = json!({"channelId":channel,"generation":generation});
        let current =
            || self.lock().generations.get(channel).map(String::as_str) == Some(generation);
        match name {
            "text.roster" => {
                {
                    let mut state = self.lock();
                    state.ready.remove(channel);
                    state.rosters.remove(channel);
                    state
                        .generations
                        .insert(channel.to_owned(), generation.to_owned());
                }
                // A roster can overtake the device list: wait for missing pins,
                // never accept a changed key. Unanswered, the server retries.
                let roster = event["roster"].clone();
                let approved = self
                    .until(PINS, |s| s.trust.approves(&roster) != Verdict::Waiting)
                    .await
                    && self.lock().trust.approves(&roster) == Verdict::Approved;
                if !approved || !current() {
                    return;
                }
                self.lock()
                    .rosters
                    .insert(channel.to_owned(), roster.clone());
                let command = json!({"op":"roster","channelId":channel,"generation":generation,
                    "server":self.server,"roster":roster,"device":self.keys.device(),
                    "credential":*self.credential});
                let groups = self.groups.clone();
                let Ok(Ok(reply)) = blocking(move || {
                    (groups.lock().unwrap_or_else(|p| p.into_inner()))
                        .handle(command)
                        .map_err(|_| ())
                })
                .await
                else {
                    return;
                };
                let mut package = json!({"op":"text.package","package":reply["package"]});
                merge(&mut package, &context);
                self.tell(package);
                if !reply["confirmation"].is_null() {
                    let mut confirm =
                        json!({"op":"text.confirm","confirmation":reply["confirmation"]});
                    merge(&mut confirm, &context);
                    self.tell(confirm);
                }
            }
            "text.packages" | "text.welcome" => {
                if !current() {
                    return;
                }
                let mut command = json!({"op":&name[5..],"packages":event["packages"],
                    "welcome":event["welcome"]});
                merge(&mut command, &context);
                let groups = self.groups.clone();
                let Ok(Ok(reply)) = blocking(move || {
                    (groups.lock().unwrap_or_else(|p| p.into_inner()))
                        .handle(command)
                        .map_err(|_| ())
                })
                .await
                else {
                    return;
                };
                // As leader, a reader's key package failed: name that device.
                if let Some(device) = reply["rejected"].as_str() {
                    let mut reject = json!({"op":"text.reject","device":device});
                    merge(&mut reject, &context);
                    self.tell(reject);
                    return;
                }
                if !reply["welcome"].is_null() {
                    let mut welcome = json!({"op":"text.welcome","welcome":reply["welcome"]});
                    merge(&mut welcome, &context);
                    self.tell(welcome);
                }
                let mut confirm = json!({"op":"text.confirm","confirmation":reply["confirmation"]});
                merge(&mut confirm, &context);
                self.tell(confirm);
            }
            "text.ready" => {
                let mut state = self.lock();
                let trusted = (state.rosters.get(channel))
                    .is_some_and(|r| state.trust.approves(r) == Verdict::Approved);
                if state.generations.get(channel).map(String::as_str) == Some(generation) && trusted
                {
                    state
                        .ready
                        .insert(channel.to_owned(), generation.to_owned());
                }
                drop(state);
                self.changed();
            }
            "text.failed" | "text.expired" => {
                if !current() {
                    return;
                }
                {
                    let mut state = self.lock();
                    state.sent.retain(|_, sent| sent.0 != channel);
                    state.ready.remove(channel);
                    state.generations.remove(channel);
                    state.rosters.remove(channel);
                    if name == "text.failed" {
                        state
                            .failed
                            .insert((channel.to_owned(), generation.to_owned()));
                    }
                }
                let mut expire = json!({"op":"expire"});
                merge(&mut expire, &context);
                let _ = (self.groups.lock().unwrap_or_else(|p| p.into_inner())).handle(expire);
                self.changed();
            }
            _ => {}
        }
    }

    /// A new or changed message. Its live record is opened in the group
    /// and must match the archive it carries; anything else is unreadable.
    async fn live(self: &Arc<Self>, event: &Value) {
        let message = &event["message"];
        let (Some(channel), Some(id)) = (message["channelId"].as_str(), message["id"].as_u64())
        else {
            return;
        };
        let fresh = event["event"] == "message" || event["edited"] == true;
        let mut digest = None;
        let mut forged = false;
        if fresh
            && message["deleted"] != true
            && let Ok(sealed) = Sealed::deserialize(&message["sealed"])
            && let (Some(generation), Some(mls)) = (&sealed.generation, &sealed.mls)
        {
            let mut state = self.lock();
            if sealed.device == self.keys.device() {
                match state.sent.remove(mls) {
                    Some((c, g, e, d)) if c == channel && &g == generation && e == sealed.epoch => {
                        digest = Some(d);
                        // The message a `Post` became: shown with it.
                        if let Some(nonce) = state.posted.remove(mls) {
                            state.taken(nonce, channel, id);
                        }
                    }
                    _ => forged = true,
                }
            } else if state.ready.get(channel) == Some(generation) {
                drop(state);
                let opened =
                    (self.groups.lock().unwrap_or_else(|p| p.into_inner())).handle(json!({
                    "op":"open","channelId":channel,"generation":generation,
                    "device":sealed.device,"epoch":sealed.epoch,"mls":mls}));
                match opened
                    .ok()
                    .and_then(|v| e2ee::unb64(v["body"].as_str()?, None).ok())
                {
                    Some(plain) => digest = Some(e2ee::sha384(&Zeroizing::new(plain))),
                    None => forged = true,
                }
            }
            // Not in this generation's group (it formed before this device
            // joined it): the archive alone authenticates the message.
        }
        let mut record = message.clone();
        if forged {
            // Keep it shown, as unreadable: never as its archive's text.
            record["sealed"] = json!({"forged":true});
        }
        let changed;
        {
            let mut state = self.lock();
            state.webhooks.learn(&record);
            // A webhook's message is never edited: other text under its
            // number isn't what it posted.
            let hooked = webhook::sealed(&record) && record["deleted"] != true;
            if let Some(open) = state.open.as_ref().filter(|o| o.channel == channel)
                && let Some(old) = open.raw.get(&id)
                && (hooked || webhook::sealed(old))
                && record["deleted"] != true
                && old["sealed"] != record["sealed"]
            {
                forged = true;
                record["sealed"] = json!({"forged":true});
            }
            changed = (event["event"] == "message.updated" && self.listener.is_some())
                .then(|| record.clone());
            let unlisted =
                hooked && event["event"] == "message" && !state.webhooks.posts_in(channel);
            if record["deleted"] == true {
                state.activity.deleted(channel, id);
            } else if !forged && event["event"] == "message" {
                self.incoming(&mut state, channel, &record, digest, now_ms());
                self.fetch_for(&mut state, channel, &record);
            }
            let Some(open) = state.open.as_mut().filter(|o| o.channel == channel) else {
                drop(state);
                let _publishing = self.publishing.lock().unwrap_or_else(|e| e.into_inner());
                // The alert goes along: with no channel open, or on a server
                // nobody looks at, nothing else would tell of it.
                let (badges, alert) = {
                    let activity = &self.lock().activity;
                    (activity.badges.clone(), activity.alert.clone())
                };
                self.view.send_if_modified(|v| {
                    let told = |a: &Option<Arc<Alert>>| a.as_ref().map(|a| a.seq);
                    if v.badges == badges && told(&v.alert) == told(&alert) {
                        return false;
                    }
                    (v.badges, v.alert) = (badges, alert);
                    true
                });
                self.tell_changed(channel, changed, digest);
                return;
            };
            match digest {
                Some(d) => {
                    open.live.insert(id, d);
                }
                None if fresh => {
                    open.live.remove(&id);
                }
                None => {}
            }
            if let Some(pins) = &mut open.pins
                && let Some(pin) = pins.iter_mut().find(|p| p["id"] == id)
            {
                *pin = record.clone();
                pins.retain(|m| m["deleted"] != true && !m["pinnedAt"].is_null());
            }
            if unlisted {
                open.unlisted.insert(id);
            }
            open.raw.insert(id, record);
        }
        self.tell_changed(channel, changed, digest);
        self.publish();
        self.keep().await;
    }
}

/// Only a validated history page advances the cursor. An update for an
/// older, unloaded message must not skip the intervening history.
type Rows<'a> = (Vec<(u64, &'a Value)>, Option<u64>);
fn page<'a>(reply: &'a Value, channel: &str, before: Option<u64>) -> Result<Rows<'a>> {
    let invalid = || Fail("The server returned an invalid history page.".into());
    let messages = reply["messages"]
        .as_array()
        .filter(|a| a.len() <= PAGE_MAX)
        .ok_or_else(invalid)?;
    let mut last = 0;
    let mut items = Vec::new();
    for message in messages {
        let id = message["id"].as_u64().ok_or_else(invalid)?;
        if id <= last || before.is_some_and(|n| id >= n) || message["channelId"] != channel {
            return Err(invalid());
        }
        items.push((id, message));
        last = id;
    }
    let cursor = if reply["hasBefore"] == true {
        Some(items.first().ok_or_else(invalid)?.0)
    } else {
        None
    };
    Ok((items, cursor))
}

fn merge(into: &mut Value, from: &Value) {
    if let (Some(into), Some(from)) = (into.as_object_mut(), from.as_object()) {
        for (k, v) in from {
            into.insert(k.clone(), v.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn posts_say_how_far_they_got_and_keep_a_taken_one_taken() {
        // Two of four files: half way; the last whole: all of it.
        assert_eq!(uploaded(2, 4, 0, 10), 50);
        assert_eq!(uploaded(0, 1, 5, 10), 50);
        assert_eq!(uploaded(3, 4, 10, 10), 100);
        assert_eq!(uploaded(0, 1, 0, 0), 0);
        let mut state = State::default();
        state.sending(7, Sending::Uploading(40));
        state.sending(7, Sending::Confirming);
        // The live message said it was taken before the reply came.
        state.sending(7, Sending::Sent(90));
        state.sending(7, Sending::Failed("The connection was lost.".into()));
        assert_eq!(state.sends.get(&7), Some(&Sending::Sent(90)));
        // Only the latest finished ones are kept; one still going stays.
        state.sending(1, Sending::Confirming);
        for n in 100..100 + SENDS_KEPT as u64 + 5 {
            state.sending(n, Sending::Sent(n));
        }
        assert_eq!(state.sends.get(&1), Some(&Sending::Confirming));
        assert!(!state.sends.contains_key(&7));
        assert_eq!(
            state.sends.values().filter(|s| s.finished()).count(),
            SENDS_KEPT
        );
    }

    fn open_on(channel: &str) -> Open {
        Open {
            loading: false,
            ..Open::new(channel.into(), None, None)
        }
    }

    #[test]
    fn a_taken_post_counts_once_for_the_sent_sound_in_its_open_channel() {
        let mut state = State {
            open: Some(open_on("c1")),
            ..State::default()
        };
        let sent = |state: &State| state.open.as_ref().unwrap().sent;
        state.sending(1, Sending::Confirming);
        assert_eq!(sent(&state), 0);
        // The reply, then the live record: one message, one sound.
        state.taken(1, "c1", 50);
        state.taken(1, "c1", 50);
        assert_eq!(sent(&state), 1);
        // The live record after the reply wait gave up still counts.
        state.sending(2, Sending::Failed("No answer.".into()));
        state.taken(2, "c1", 51);
        assert_eq!(sent(&state), 2);
        assert_eq!(state.sends.get(&2), Some(&Sending::Sent(51)));
        // A post to another channel is not this one's.
        state.taken(3, "c2", 52);
        assert_eq!(sent(&state), 2);
        // Nothing is open: nothing to count.
        state.open = None;
        state.taken(4, "c1", 53);
        assert_eq!(state.sends.get(&4), Some(&Sending::Sent(53)));
    }

    #[test]
    fn a_preview_picture_must_be_the_one_the_message_carries() {
        let image = e2ee::SealedImage {
            id: "att_1".into(),
            key: B64.encode([7; 32]),
            iv: B64.encode([1; 12]),
            w: 10,
            h: 10,
        };
        let mut card = e2ee::SealedPreview {
            url: "https://example.com".into(),
            title: "t".into(),
            description: None,
            site: None,
            image: None,
        };
        // A card without a picture needs nothing of the server.
        assert!(previewed(&card, &json!({})));
        card.image = Some(image);
        let row = |id: &str, size: u64| json!({"previews":[{"id":id,"kind":"image","size":size}]});
        assert!(previewed(&card, &row("att_1", 1000)));
        assert!(!previewed(&card, &row("att_2", 1000)));
        assert!(!previewed(&card, &row("att_1", PREVIEW_BYTES + 1)));
        assert!(!previewed(&card, &json!({})));
        assert!(!previewed(
            &card,
            &json!({"previews":[{"id":"att_1","kind":"video","size":10}]})
        ));
    }

    #[test]
    fn refusals_say_how_long_to_wait() {
        let slow = json!({"ok":false,"error":"slow_down","message":"You're sending messages too quickly.","retryAfter":4200});
        assert_eq!(refusal(&slow), "Too many requests, try again in 5 s.");
        let mode = json!({"ok":false,"error":"slow_mode","message":"Slow mode is on: one message every 30 seconds.","retryAfter":12000});
        assert_eq!(
            refusal(&mode),
            "Slow mode is on: one message every 30 seconds. Try again in 12 s."
        );
        let other = json!({"ok":false,"error":"forbidden","message":"You can't post here."});
        assert_eq!(refusal(&other), "You can't post here.");
        assert_eq!(refusal(&json!({"ok":false})), "The message was refused.");
    }

    #[test]
    fn unpin_accepts_a_pinned_message_outside_loaded_history_only() {
        let pin = json!({"id": 42, "pinnedAt": "2026-12-01", "author": {"id": 7}});
        let mut open = Open {
            saving: false,
            thread: None,
            parent: None,
            threads: None,
            archived: false,
            listing: None,
            pins: Some(vec![pin]),
            pin_request: None,
            owner: Arc::new(()),
            before: None,
            reach: None,
            channel: "channel".into(),
            raw: BTreeMap::new(),
            live: HashMap::new(),
            unlisted: HashSet::new(),
            notice: None,
            loading: false,
            sending: false,
            completed: 0,
            write_ok: false,
            sent: 0,
        };
        assert_eq!(
            action_record(&open, 42, Action::Pin(false)),
            Some(json!({"op":"message.unpin", "messageId":42}))
        );
        assert!(action_record(&open, 42, Action::Pin(true)).is_none());
        assert!(action_record(&open, 42, Action::Delete).is_none());
        // Another's message: the server says who may.
        open.raw.insert(
            44,
            json!({"id":44,"author":{"id":1u64 << 52,"kind":"webhook"}}),
        );
        assert_eq!(
            action_record(&open, 44, Action::Delete),
            Some(json!({"op":"text.delete","messageId":44}))
        );
        assert!(action_record(&open, 43, Action::Pin(false)).is_none());
        open.pins.as_mut().unwrap()[0]["deleted"] = json!(true);
        assert!(action_record(&open, 42, Action::Pin(false)).is_none());
    }

    #[test]
    fn polls_read_their_votes_and_send_discord_like_ops() {
        let raw = json!({
            "question": "Lunch?",
            "multi": true,
            "endsAt": 5000,
            "ended": false,
            "answers": [
                {"text": "Pizza", "voters": [7, 9]},
                {"text": "Soup", "voters": [9]},
                {"text": "Salad", "voters": []}
            ]
        });
        let poll = Poll::parse(&raw).unwrap();
        assert_eq!(poll.question, "Lunch?");
        assert!(poll.multi);
        assert_eq!(poll.chosen(9), vec![0, 1]);
        assert_eq!(poll.chosen(8), Vec::<usize>::new());
        // Two people voted, however many answers each chose.
        assert_eq!(poll.voters(), 2);
        assert!(!poll.closed(4999));
        assert!(poll.closed(5000));
        assert!(Poll::parse(&json!(null)).is_none());

        let new = NewPoll {
            question: "Lunch?".into(),
            answers: vec!["Pizza".into(), "Soup".into()],
            multi: false,
            hours: 24,
        };
        assert_eq!(
            new.record("c1"),
            json!({"op":"poll.create","channelId":"c1","question":"Lunch?",
                   "answers":["Pizza","Soup"],"multi":false,"hours":24})
        );

        let mut open = Open {
            saving: false,
            thread: None,
            parent: None,
            threads: None,
            archived: false,
            listing: None,
            pins: None,
            pin_request: None,
            owner: Arc::new(()),
            before: None,
            reach: None,
            channel: "c1".into(),
            raw: BTreeMap::new(),
            live: HashMap::new(),
            unlisted: HashSet::new(),
            notice: None,
            loading: false,
            sending: false,
            completed: 0,
            write_ok: false,
            sent: 0,
        };
        open.raw
            .insert(5, json!({"id": 5, "author": {"id": 7}, "poll": raw}));
        open.raw.insert(6, json!({"id": 6, "author": {"id": 7}}));
        assert_eq!(
            action_record(&open, 5, Action::Vote(vec![1])),
            Some(json!({"op":"poll.vote","messageId":5,"answers":[1]}))
        );
        assert_eq!(
            action_record(&open, 5, Action::Vote(Vec::new())),
            Some(json!({"op":"poll.vote","messageId":5,"answers":[]}))
        );
        assert_eq!(
            action_record(&open, 5, Action::EndPoll),
            Some(json!({"op":"poll.end","messageId":5}))
        );
        // Not a poll: nothing to vote in.
        assert!(action_record(&open, 6, Action::Vote(vec![0])).is_none());
        assert!(action_record(&open, 6, Action::EndPoll).is_none());
    }

    #[test]
    fn voice_messages_carry_their_length_and_waveform() {
        let info: VoiceInfo =
            serde_json::from_value(json!({"durationMs": 4200, "waveform": [0, 50, 250]})).unwrap();
        assert_eq!(info.duration_ms, 4200);
        // Peaks are at most 100.
        assert_eq!(info.waveform, vec![0, 50, 100]);
        let long: VoiceInfo =
            serde_json::from_value(json!({"durationMs": 1, "waveform": vec![1; 65]})).unwrap();
        assert!(long.waveform.is_empty());
        let bad: VoiceInfo =
            serde_json::from_value(json!({"durationMs": 1, "waveform": "x"})).unwrap();
        assert!(bad.waveform.is_empty());
        let text: VoiceInfo =
            serde_json::from_str(r#"{"waveform": "x", "durationMs": 9}"#).unwrap();
        assert_eq!((text.duration_ms, text.waveform.len()), (9, 0));
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            json!({"durationMs": 4200, "waveform": [0, 50, 100]})
        );
    }

    #[test]
    fn a_send_follows_the_group_that_replaces_the_one_it_waited_for() {
        let ready = |s: &mut State, g: &str| s.ready.insert("x".into(), g.into());
        let failed = |s: &mut State, c: &str, g: &str| s.failed.insert((c.into(), g.into()));
        let mut state = State::default();
        // An earlier group and an earlier failure settle nothing.
        ready(&mut state, "old");
        failed(&mut state, "x", "older");
        let wait = Negotiation::start(&state, "x", "first");
        assert_eq!(wait.outcome(&state), None);
        // A device did not answer: the server starts again without naming
        // the first generation any more.
        state.ready.remove("x");
        failed(&mut state, "y", "elsewhere");
        assert_eq!(wait.outcome(&state), None);
        ready(&mut state, "second");
        assert_eq!(wait.outcome(&state), Some(Some("second".into())));
        // The second one failing ends the wait at once.
        state.ready.remove("x");
        failed(&mut state, "x", "second");
        assert_eq!(wait.outcome(&state), Some(None));
        // Already confirmed: nothing to wait for.
        ready(&mut state, "third");
        let wait = Negotiation::start(&state, "x", "third");
        assert_eq!(wait.outcome(&state), Some(Some("third".into())));
    }

    #[test]
    fn history_goes_on_until_it_is_whole_back_to_the_message() {
        let mut open = open_on("c1");
        open.before = Some(60);
        assert_eq!(open.further(), None);
        open.reach = Some((20, 1));
        assert_eq!(open.further(), Some(60));
        // An update for it brought it alone: what is between is missing.
        open.raw.insert(20, json!({"id":20}));
        assert_eq!(open.further(), Some(60));
        open.before = Some(20);
        assert_eq!(open.further(), None);
        // The start of the channel.
        open.before = None;
        assert_eq!(open.further(), None);
    }

    #[test]
    fn history_checks_order_scope_and_cursor() {
        let mut response = json!({"hasBefore":true,"messages":[{"id":8,"channelId":"x"},{"id":12,"channelId":"x"}]});
        assert_eq!(page(&response, "x", Some(13)).unwrap().1, Some(8));
        assert!(page(&response, "x", Some(12)).is_err());
        assert!(page(&response, "y", None).is_err());
        response["messages"][1]["id"] = json!(8);
        assert!(page(&response, "x", None).is_err());
    }

    #[test]
    fn who_may_read_follows_roles_and_overrides() {
        let mut access = Access::default();
        // Nothing known yet: a guess includes everyone, certainty nobody.
        assert!(access.may_read("ch", 5, false) && !access.may_read("ch", 5, true));
        access.roles(&json!([
            {"id":"everyone","permissions":["channel.view","text.send"]},
            {"id":"staff","permissions":[]},
            {"id":"admin","permissions":["*"]}]));
        access.members(
            &json!([{"id":1,"roles":["staff"]},{"id":2,"roles":[]},{"id":3,"roles":["admin"]}]),
        );
        access.overrides(
            &json!([
                {"channelId":"staff","target":"everyone","allow":[],"deny":["channel.view"]},
                {"channelId":"staff","target":"staff","allow":["channel.view"],"deny":[]}]),
            None,
        );
        assert!(access.may_read("open", 2, true));
        assert!(access.may_read("staff", 1, true));
        assert!(!access.may_read("staff", 2, true));
        access.parents.insert("child".into(), "staff".into());
        assert!(!access.may_read("child", 2, true));
        assert!(access.may_read("child", 3, true));
        assert!(access.may_read("staff", 3, true));
        // Someone offline: their roles are unknown.
        assert!(!access.may_read("staff", 9, false) && !access.may_read("open", 9, true));
        assert!(access.may_read("open", 9, false));
        access.overrides(&json!([]), Some("staff"));
        assert!(access.may_read("staff", 2, true));
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn epoch_secrets_are_kept_protected_beside_the_imported_ones() {
        let dir = tempfile::tempdir().unwrap();
        let imported = B64.encode([3u8; 32]);
        let slot = "127.0.0.1:9\u{0}5\u{0}text\u{0}ch_a\u{0}000000000001";
        let mut source = serde_json::to_vec(&json!({"schema":1,"source":"1.0.0","preferences":{},
            "records":[{"store":"epochs","slot":slot,"data":B64.encode(json!(imported).to_string())},
                {"store":"epochs","slot":"127.0.0.1:9\u{0}6\u{0}text\u{0}ch_a\u{0}000000000001",
                 "data":B64.encode(json!(B64.encode([4u8; 32])).to_string())}],"packs":[]}))
        .unwrap();
        let sealed = invid_engine::handoff::seal(&mut source).unwrap();
        std::fs::write(dir.path().join(invid_engine::handoff::FILE), &*sealed).unwrap();
        let profile = NativeProfile::open(dir.path()).unwrap();
        let fresh = B64.encode([7u8; 32]);
        let saved = "127.0.0.1:9\u{0}5\u{0}text\u{0}ch\u{0}b\u{0}000000000012";
        profile
            .save_epochs(vec![(saved.into(), Zeroizing::new(fresh.clone()))])
            .unwrap();
        // What is kept about webhooks lies beside them, for each account.
        let marks = [
            ("5", "given\0ch_a", "7"),
            ("5", "thread\0talk", ""),
            ("6", "given\0x", "1"),
        ];
        let marks = marks.map(|(me, slot, value)| {
            let slot = format!("127.0.0.1:9\0{me}\0{}{slot}", webhook::KEPT);
            (slot, Zeroizing::new(value.to_owned()))
        });
        profile.save_epochs(marks.into()).unwrap();
        let file = std::fs::read(dir.path().join("native-epochs-v1.sealed")).unwrap();
        assert!(!file.windows(fresh.len()).any(|w| w == fresh.as_bytes()));
        drop(profile);
        let profile = NativeProfile::open(dir.path()).unwrap();
        let kept = load(&profile, "127.0.0.1:9", 5).unwrap();
        assert_eq!(
            format!("{:?}", kept.webhooks),
            r#"Kept { given: {"ch_a": 7}, unread: {}, listed: {}, threads: {"talk"} }"#
        );
        let held = kept.secrets;
        assert_eq!(held.len(), 2);
        assert_eq!(*held[&("ch_a".to_owned(), 1)], [3; 32]);
        // A channel ID is everything before the last separator.
        assert_eq!(*held[&("ch\0b".to_owned(), 12)], [7; 32]);
    }
}
