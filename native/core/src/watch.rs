//! Links a provider's own player can play, and Watch together: a voice
//! channel plays a YouTube, SoundCloud or Twitch link in step. The server keeps the
//! queue, who is in control and where playback is
//! (docs/native/watch-together-protocol.md); each app plays the item in the
//! provider's own embedded player.
//!
//! [`parse`] knows more links than Watch together takes: the rest play only
//! for the person who presses Play on them in the chat
//! ([`Media::together`] tells them apart).

use serde::Deserialize;
use serde_json::{Value, json};

/// Where titles are read from (`account::oembed`).
pub(crate) const OEMBED_HOSTS: [&str; 3] =
    ["www.youtube.com", "soundcloud.com", "open.spotify.com"];

/// A link a provider's player can play, in the form the server keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub provider: Provider,
    /// YouTube's video id, SoundCloud's `user/track` path, Twitch's
    /// `channel/<name>`, `video/<id>` or `clip/<slug>`, Kick's channel, or
    /// Spotify's `track/<id>` and the like.
    pub media_id: String,
    /// The canonical link.
    pub url: String,
}

impl Media {
    /// Watch together can play it. The others are for one person at a time.
    pub fn together(&self) -> bool {
        // Twitch's clip player can't be steered, so clips never can.
        self.provider.together() && !self.clip()
    }

    /// Watch together on `server` can play it.
    pub fn together_on(&self, server: &crate::community::ServerInfo) -> bool {
        self.together()
            && server.has("watch")
            && self.provider.feature().is_none_or(|f| server.has(f))
    }

    /// The player plays only a part of it: Spotify's, to someone who isn't
    /// signed in to Spotify in it, and the app has no way to sign in there.
    pub fn preview_only(&self) -> bool {
        self.provider == Provider::Spotify
    }

    /// Its provider answers for its title through oEmbed.
    #[cfg_attr(test, allow(dead_code))]
    pub(crate) fn has_oembed(&self) -> bool {
        self.provider.oembed(self).is_some()
    }

    fn clip(&self) -> bool {
        self.provider == Provider::Twitch && self.media_id.starts_with(CLIP)
    }

    /// Links of its kind, for people: "Twitch clips".
    pub fn kind(&self) -> String {
        let what = if self.clip() { "clips" } else { "links" };
        format!("{} {what}", self.provider.label())
    }

    /// The link, short enough for a title while nothing better is known:
    /// "twitch.tv/somebody".
    pub fn short_url(&self) -> &str {
        let url = self.url.strip_prefix("https://").unwrap_or(&self.url);
        url.strip_prefix("www.").unwrap_or(url)
    }
}

/// How Twitch's media ids for a live channel and a clip begin.
const CHANNEL: &str = "channel/";
const CLIP: &str = "clip/";

/// A site with a player of its own. Another platform is another variant,
/// with its parsing, its title source, whether Watch together takes it, and
/// its player (`player.html` in invid-watch).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    YouTube,
    SoundCloud,
    Twitch,
    Kick,
    Spotify,
}

impl Provider {
    pub const ALL: [Provider; 5] = [
        Provider::YouTube,
        Provider::SoundCloud,
        Provider::Twitch,
        Provider::Kick,
        Provider::Spotify,
    ];

    /// Watch together plays its links. The one place that says so: a
    /// provider added here is offered, sent to the server and played in
    /// step.
    pub fn together(self) -> bool {
        matches!(
            self,
            Provider::YouTube | Provider::SoundCloud | Provider::Twitch
        )
    }

    /// The server feature Watch together needs for its links, beside
    /// `watch` itself. This app declares the capability of the same name.
    pub fn feature(self) -> Option<&'static str> {
        (self == Provider::Twitch).then_some(TWITCH)
    }

    /// The protocol's and the player page's name for it.
    pub fn key(self) -> &'static str {
        match self {
            Provider::YouTube => "youtube",
            Provider::SoundCloud => "soundcloud",
            Provider::Twitch => "twitch",
            Provider::Kick => "kick",
            Provider::Spotify => "spotify",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// For people: "YouTube".
    pub fn label(self) -> &'static str {
        match self {
            Provider::YouTube => "YouTube",
            Provider::SoundCloud => "SoundCloud",
            Provider::Twitch => "Twitch",
            Provider::Kick => "Kick",
            Provider::Spotify => "Spotify",
        }
    }

    /// The link as this provider's, if it is one.
    fn parse(self, host: &str, path: &str, query: &str) -> Option<Media> {
        match self {
            Provider::YouTube => youtube(host, path, query),
            Provider::SoundCloud => soundcloud(host, path),
            Provider::Twitch => twitch(host, path),
            Provider::Kick => kick(host, path),
            Provider::Spotify => spotify(host, path),
        }
    }

    /// Where its oEmbed answer, with the title, is: host and path. Twitch
    /// and Kick have none; a link preview reads their pages.
    fn oembed(self, media: &Media) -> Option<(&'static str, String)> {
        let url = percent_encode(&media.url);
        match self {
            Provider::YouTube => Some((OEMBED_HOSTS[0], format!("/oembed?format=json&url={url}"))),
            Provider::SoundCloud => {
                Some((OEMBED_HOSTS[1], format!("/oembed?format=json&url={url}")))
            }
            Provider::Spotify => Some((OEMBED_HOSTS[2], format!("/oembed?url={url}"))),
            Provider::Twitch | Provider::Kick => None,
        }
    }
}

/// The playable link in `text`, if it is one. For Watch together's
/// providers these are the forms the server accepts, so a refusal can be
/// told before asking; [`Media::together`] says whether it is one of them.
pub fn parse(text: &str) -> Option<Media> {
    let text = text.trim();
    let rest = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"))
        .or_else(|| {
            // A bare "youtu.be/…" or "soundcloud.com/…" is a link too.
            (!text.contains("://")).then_some(text)
        })?;
    let rest = rest.split('#').next().unwrap_or("");
    let (authority, path_query) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return None;
    }
    let host = authority
        .strip_suffix(":443")
        .or_else(|| authority.strip_suffix(":80"))
        .unwrap_or(authority)
        .to_ascii_lowercase();
    let (path, query) = path_query.split_once('?').unwrap_or((path_query, ""));
    Provider::ALL
        .into_iter()
        .find_map(|p| p.parse(&host, path, query))
}

fn youtube_id(id: &str) -> Option<&str> {
    (id.len() == 11
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
    .then_some(id)
}

fn youtube(host: &str, path: &str, query: &str) -> Option<Media> {
    let id = if host == "youtu.be" {
        youtube_id(path.strip_prefix('/')?.trim_end_matches('/'))?
    } else if matches!(
        host,
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
    ) {
        if path == "/watch" || path == "/watch/" {
            let v = query.split('&').find_map(|pair| pair.strip_prefix("v="))?;
            youtube_id(v)?
        } else {
            let id = ["/shorts/", "/live/", "/embed/"]
                .into_iter()
                .find_map(|prefix| path.strip_prefix(prefix))?;
            youtube_id(id.trim_end_matches('/'))?
        }
    } else {
        return None;
    };
    Some(Media {
        provider: Provider::YouTube,
        media_id: id.into(),
        url: format!("https://www.youtube.com/watch?v={id}"),
    })
}

fn soundcloud(host: &str, path: &str) -> Option<Media> {
    if !matches!(
        host,
        "soundcloud.com" | "www.soundcloud.com" | "m.soundcloud.com"
    ) {
        return None;
    }
    let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
    let fits = |s: &&str| {
        (1..=100).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    };
    let ok = matches!(segments.as_slice(), [_, _] | [_, "sets", _]) && segments.iter().all(fits);
    if !ok {
        return None;
    }
    let media_id = segments.join("/");
    Some(Media {
        provider: Provider::SoundCloud,
        url: format!("https://soundcloud.com/{media_id}"),
        media_id,
    })
}

/// First parts of a twitch.tv path that are pages, not channels: the same
/// ones the server refuses (`TWITCH_PAGES` in its `together.rs`).
const TWITCH_PAGES: [&str; 39] = [
    "about",
    "activate",
    "bits",
    "broadcast",
    "checkout",
    "clips",
    "collections",
    "communities",
    "dashboard",
    "directory",
    "downloads",
    "drops",
    "embed",
    "event",
    "events",
    "following",
    "friends",
    "inventory",
    "jobs",
    "login",
    "logout",
    "messages",
    "moderator",
    "payments",
    "popout",
    "prime",
    "products",
    "redeem",
    "search",
    "settings",
    "signup",
    "store",
    "subs",
    "subscriptions",
    "team",
    "turbo",
    "user",
    "videos",
    "wallet",
];

/// First parts of a kick.com path that are pages, not channels.
const KICK_PAGES: [&str; 18] = [
    "about",
    "auth",
    "browse",
    "categories",
    "category",
    "clips",
    "community-guidelines",
    "dashboard",
    "following",
    "login",
    "privacy-policy",
    "search",
    "settings",
    "signup",
    "subscriptions",
    "terms-of-service",
    "video",
    "videos",
];

/// A path's parts, with one slash at its end allowed.
fn segments(path: &str) -> Vec<&str> {
    let path = path.strip_prefix('/').unwrap_or(path);
    path.strip_suffix('/').unwrap_or(path).split('/').collect()
}

/// `text` is `length` long and made of ASCII letters, digits and `extra`.
fn made_of(text: &str, length: std::ops::RangeInclusive<usize>, extra: &[u8]) -> bool {
    length.contains(&text.len())
        && (text.bytes()).all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
}

/// A number as sites give their videos.
fn number(text: &str) -> bool {
    (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn twitch(host: &str, path: &str) -> Option<Media> {
    let segments = segments(path);
    let channel = |name: &str| {
        let name = name.to_ascii_lowercase();
        (made_of(&name, 3..=25, b"_") && !TWITCH_PAGES.contains(&name.as_str())).then_some(name)
    };
    let slug = |slug: &str| made_of(slug, 1..=100, b"_-");
    let (media_id, url) = match (host, segments.as_slice()) {
        ("clips.twitch.tv", [clip]) if slug(clip) && *clip != "embed" => (
            format!("clip/{clip}"),
            format!("https://clips.twitch.tv/{clip}"),
        ),
        ("twitch.tv" | "www.twitch.tv" | "m.twitch.tv", segments) => match segments {
            [name] => {
                let name = channel(name)?;
                (
                    format!("channel/{name}"),
                    format!("https://www.twitch.tv/{name}"),
                )
            }
            ["videos", id] if number(id) => (
                format!("video/{id}"),
                format!("https://www.twitch.tv/videos/{id}"),
            ),
            [name, "clip", clip] if slug(clip) => {
                channel(name)?;
                (
                    format!("clip/{clip}"),
                    format!("https://clips.twitch.tv/{clip}"),
                )
            }
            _ => return None,
        },
        _ => return None,
    };
    Some(Media {
        provider: Provider::Twitch,
        media_id,
        url,
    })
}

fn kick(host: &str, path: &str) -> Option<Media> {
    let segments = segments(path);
    let (true, [name]) = (
        matches!(host, "kick.com" | "www.kick.com"),
        segments.as_slice(),
    ) else {
        return None;
    };
    let name = name.to_ascii_lowercase();
    // Kick writes a name's underscores as hyphens in its links.
    (made_of(&name, 3..=30, b"_-") && !KICK_PAGES.contains(&name.as_str())).then(|| Media {
        provider: Provider::Kick,
        url: format!("https://kick.com/{name}"),
        media_id: name,
    })
}

/// Spotify's short links (`spotify.link`) say nothing of what they open
/// without being fetched, so they aren't taken.
fn spotify(host: &str, path: &str) -> Option<Media> {
    let segments = segments(path);
    // A link shared in another language has it first: /intl-de/track/…
    let segments = match segments.as_slice() {
        [first, rest @ ..] if intl(first) => rest,
        all => all,
    };
    let (true, [what, id]) = (host == "open.spotify.com", segments) else {
        return None;
    };
    let known = matches!(
        *what,
        "track" | "episode" | "album" | "playlist" | "show" | "artist"
    );
    (known && made_of(id, 22..=22, b"")).then(|| Media {
        provider: Provider::Spotify,
        media_id: format!("{what}/{id}"),
        url: format!("https://open.spotify.com/{what}/{id}"),
    })
}

/// "intl-de", "intl-pt-BR".
fn intl(segment: &str) -> bool {
    segment
        .strip_prefix("intl-")
        .is_some_and(|language| made_of(language, 2..=10, b"-"))
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The most of a title the server keeps.
pub const TITLE_MAX: usize = 200;

/// The item's title from its provider, or `None` if it couldn't be read.
pub async fn title(media: &Media) -> Option<String> {
    let (host, path) = media.provider.oembed(media)?;
    let answer = crate::account::oembed(host, &path).await.ok()?;
    clean_title(answer["title"].as_str()?)
}

/// The provider's whole oEmbed answer for `media` (a link preview's title,
/// author and picture), or `None` if it couldn't be read.
#[cfg_attr(test, allow(dead_code))]
pub(crate) async fn oembed(media: &Media) -> Option<Value> {
    let (host, path) = media.provider.oembed(media)?;
    crate::account::oembed(host, &path).await.ok()
}

/// A title as the server keeps it: no control characters, trimmed, at most
/// [`TITLE_MAX`] characters; `None` if nothing is left.
pub fn clean_title(title: &str) -> Option<String> {
    let clean: String = title
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(TITLE_MAX)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

/// One link in a session.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub provider: String,
    pub media_id: String,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub added_by: u64,
}

impl Item {
    /// Its provider, if this app plays it in Watch together. A server may
    /// name one it doesn't know, or doesn't play in step.
    pub fn provider(&self) -> Option<Provider> {
        self.media().map(|media| media.provider)
    }

    /// What to play for it, read from its link as this app reads any: what
    /// the server says of the link reaches no player. None if the app
    /// doesn't play the link in step, or reads another one in it.
    pub fn media(&self) -> Option<Media> {
        parse(&self.url).filter(|media| {
            media.together()
                && media.provider.key() == self.provider
                && media.media_id == self.media_id
        })
    }

    /// A live stream: it plays or is paused, but has no position to follow
    /// or seek in, and ends when it goes offline.
    pub fn live(&self) -> bool {
        self.provider == Provider::Twitch.key() && self.media_id.starts_with(CHANNEL)
    }
}

/// A voice channel's session, as the server last told it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub controller_id: u64,
    #[serde(default)]
    pub viewers: Vec<u64>,
    #[serde(default)]
    pub current: Option<Item>,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub position_ms: u64,
    /// The server clock when `position_ms` was true.
    #[serde(default)]
    pub at_ms: i64,
    #[serde(default)]
    pub queue: Vec<Item>,
}

impl Session {
    /// Where playback is at `server_ms` on the server's clock: always 0 in
    /// a live stream.
    pub fn position_at(&self, server_ms: i64) -> u64 {
        if self.current.as_ref().is_some_and(Item::live) {
            return 0;
        }
        if !self.playing {
            return self.position_ms;
        }
        let gone = server_ms.saturating_sub(self.at_ms).max(0) as u64;
        self.position_ms.saturating_add(gone)
    }

    pub fn watching(&self, user: u64) -> bool {
        self.viewers.contains(&user)
    }

    /// What the person in control asks to stop the session for everyone.
    /// A server with `watch.stop` (`ends`) ends it at once. An older one is
    /// asked for the nearest thing: the queue is emptied from its end, so
    /// nothing queued starts meanwhile, the current item is skipped, and
    /// they leave. The others stay on an empty session there.
    pub fn stop(&self, ends: bool) -> Vec<Op> {
        if ends {
            return vec![Op::Stop];
        }
        let mut ops: Vec<Op> = (self.queue.iter().rev())
            .map(|item| Op::Remove(item.id.clone()))
            .collect();
        ops.extend([Op::Skip, Op::Leave]);
        ops
    }
}

/// "Sam started watching …" in the channel's chat; not kept in history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// Numbers notices, so a view can tell new ones.
    pub serial: u64,
    pub channel: String,
    pub started: bool,
    pub user: u64,
    pub title: String,
    pub item: String,
}

/// A request the server refused, in words, numbered so a view can tell a
/// new one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub serial: u64,
    pub words: String,
}

/// What the shell sees of Watch together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The voice channel the session is in.
    pub channel: Option<String>,
    pub session: Option<Session>,
    /// May start a session here (`watch.start`, and the server has it).
    pub can_start: bool,
    /// May take control from someone else.
    pub can_take: bool,
    /// The server's clock minus this device's, in ms ([`Clock`]).
    pub offset_ms: i64,
    /// Readings of the server's clock, for `offset_ms`.
    pub clock: Clock,
    /// How many `watch.sync` events were followed (servers with
    /// [`SYNC`]), so a view can tell a new one.
    pub syncs: u64,
    /// The latest chat notices, oldest first.
    pub notices: Vec<Notice>,
    pub refusal: Option<Refusal>,
    /// The latest lines about who is in control, oldest first. A "You're
    /// in control" line goes when this device's user stops being in
    /// control.
    pub control: Vec<ControlMessage>,
    /// How many control lines there have been, to number them.
    pub controls: u64,
    /// A `watch.state` for `channel` has been followed since connecting
    /// or joining it. The first one says nothing about who is in control.
    pub heard: bool,
    /// This device's request that may change who is in control, still
    /// waiting to be seen in a `watch.state`.
    pub pending: Option<Pending>,
}

impl View {
    /// Where playback is now, by this device's clock in ms.
    pub fn position_now(&self, local_ms: i64) -> Option<u64> {
        let session = self.session.as_ref()?;
        session.current.as_ref()?;
        Some(session.position_at(local_ms + self.offset_ms))
    }

    pub fn controller(&self, me: u64) -> bool {
        self.session.as_ref().is_some_and(|s| s.controller_id == me)
    }

    /// Follows a `watch.state` for `voice_channel` (this device's), received
    /// at `local_ms` with a round trip of `rtt_ms`. Others' channels are
    /// ignored.
    /// `me` is this device's user: a change of who is in control adds a
    /// line to `control`.
    pub(crate) fn state(
        &mut self,
        event: &Value,
        voice_channel: Option<&str>,
        me: u64,
        local_ms: i64,
        rtt_ms: u32,
    ) {
        let channel = event["channelId"].as_str();
        if channel.is_none() || channel != voice_channel {
            return;
        }
        if let Some(now) = event["nowMs"].as_i64() {
            self.offset_ms = self.clock.read(now, local_ms, rtt_ms);
        }
        let first = !self.heard || self.channel.as_deref() != channel;
        self.channel = channel.map(str::to_owned);
        let next: Option<Session> = serde_json::from_value(event["session"].clone()).ok();
        let prev = std::mem::replace(&mut self.session, next);
        self.heard = true;
        // A request the server took without changing anything is not
        // waited on for ever.
        self.pending = self
            .pending
            .take()
            .filter(|p| local_ms.saturating_sub(p.at_ms) <= PENDING_MS);
        if !self.controller(me) {
            self.control.retain(|line| !line.control.yours());
        }
        // The first state has nothing before it to compare with: only a
        // session this device has just started is told.
        let prev = if first { None } else { prev };
        let Some(control) = control_message(
            prev.as_ref(),
            self.session.as_ref(),
            me,
            self.pending.as_ref(),
        ) else {
            return;
        };
        if self.pending.as_ref().is_some_and(|p| p.credited(&control)) {
            self.pending = None;
        }
        self.controls += 1;
        self.control.push(ControlMessage {
            serial: self.controls,
            channel: channel.unwrap_or_default().into(),
            control,
        });
        if self.control.len() > CONTROL_LINES {
            self.control.remove(0);
        }
    }

    /// This device sent `op` at `local_ms`. A hand-over, a take, or an add
    /// that starts a session (there is none yet) is kept, so the change
    /// it brings is told as this device's.
    pub(crate) fn asked(&mut self, op: &Op, local_ms: i64) {
        let asked = match op {
            Op::Add { .. } if self.session.is_none() => Asked::Start,
            Op::Take => Asked::Take,
            Op::HandOver(user) => Asked::HandOver(*user),
            _ => return,
        };
        self.pending = Some(Pending {
            asked,
            at_ms: local_ms,
        });
    }

    /// The server refused `op`: a pending request of its kind no longer
    /// waits, so a later change isn't credited to it.
    pub(crate) fn unasked(&mut self, op: &Op) {
        let matches = |asked: Asked| match (op, asked) {
            (Op::Add { .. }, Asked::Start) | (Op::Take, Asked::Take) => true,
            (Op::HandOver(a), Asked::HandOver(b)) => *a == b,
            _ => false,
        };
        if self.pending.is_some_and(|p| matches(p.asked)) {
            self.pending = None;
        }
    }

    /// Follows a `watch.sync` (servers with [`SYNC`]): a reading of the
    /// server's clock, and where the current item plays. The position is
    /// passed over for another channel or item, while paused here, while
    /// this device's own play, pause or seek is on its way (`changing`),
    /// and when the state already held is newer. Returns whether it was
    /// followed.
    pub(crate) fn sync(
        &mut self,
        event: &Value,
        voice_channel: Option<&str>,
        local_ms: i64,
        rtt_ms: u32,
        changing: bool,
    ) -> bool {
        let channel = event["channelId"].as_str();
        if channel.is_none() || channel != voice_channel || self.channel.as_deref() != channel {
            return false;
        }
        // The clock reading holds whatever the rest says.
        if let Some(now) = event["nowMs"].as_i64() {
            self.offset_ms = self.clock.read(now, local_ms, rtt_ms);
        }
        let (Some(item), Some(position), Some(at)) = (
            event["itemId"].as_str(),
            event["positionMs"].as_u64(),
            event["atMs"].as_i64(),
        ) else {
            return false;
        };
        let Some(session) = self.session.as_mut() else {
            return false;
        };
        let current = session.current.as_ref().map(|i| i.id.as_str());
        if changing
            || current != Some(item)
            || !session.playing
            || event["playing"] != true
            || at < session.at_ms
        {
            return false;
        }
        session.position_ms = position;
        session.at_ms = at;
        self.syncs += 1;
        true
    }

    /// A `watch.notice`, kept with the last [`NOTICES`].
    pub(crate) fn notice(&mut self, event: &Value) {
        let (Some(channel), Some(user)) = (event["channelId"].as_str(), event["userId"].as_u64())
        else {
            return;
        };
        let serial = self.notices.last().map_or(1, |n| n.serial + 1);
        self.notices.push(Notice {
            serial,
            channel: channel.into(),
            started: event["kind"] == "started",
            user,
            title: event["title"].as_str().unwrap_or_default().into(),
            item: event["itemId"].as_str().unwrap_or_default().into(),
        });
        if self.notices.len() > NOTICES {
            self.notices.remove(0);
        }
    }

    /// Left the voice channel: its session is no longer this device's.
    pub(crate) fn left(&mut self) {
        self.channel = None;
        self.session = None;
        self.clock = Clock::default();
        self.heard = false;
        self.pending = None;
        self.control.retain(|line| !line.control.yours());
    }

    pub(crate) fn refused(&mut self, words: String) {
        let serial = self.refusal.as_ref().map_or(1, |r| r.serial + 1);
        self.refusal = Some(Refusal { serial, words });
    }
}

/// How many chat notices are kept.
const NOTICES: usize = 20;

/// How many lines about who is in control are kept.
const CONTROL_LINES: usize = 4;

/// How long a request that may change who is in control is waited on.
const PENDING_MS: i64 = 10_000;

/// A request of this device's that may change who is in control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// An add with no session, which starts one.
    Start,
    Take,
    HandOver(u64),
}

/// An [`Asked`] request and when it was sent, in ms by this device's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub asked: Asked,
    pub at_ms: i64,
}

impl Pending {
    /// Whether `control` is the change this request asked for.
    fn credited(&self, control: &Control) -> bool {
        match (self.asked, control) {
            (Asked::Start, Control::Started) | (Asked::Take, Control::Took { .. }) => true,
            (Asked::HandOver(a), Control::HandedTo { to }) => a == *to,
            _ => false,
        }
    }
}

/// A change of who is in control of Watch together, as this device's user
/// sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    /// You started Watch together.
    Started,
    /// You took control from `from`.
    Took { from: u64 },
    /// `by` handed control to you.
    Handed { by: u64 },
    /// The person in control, `who`, left, and control passed to you.
    HostLeft { who: u64 },
    /// You handed control to `to`.
    HandedTo { to: u64 },
    /// `who` took control from you.
    TakenBy { who: u64 },
    /// Control moved between others, to `to`.
    Moved { to: u64 },
}

impl Control {
    /// A "You're in control" line.
    pub fn yours(&self) -> bool {
        matches!(
            self,
            Control::Started
                | Control::Took { .. }
                | Control::Handed { .. }
                | Control::HostLeft { .. }
        )
    }

    /// The line in plain words; `name` gives a member's display name.
    pub fn text(&self, name: impl Fn(u64) -> String) -> String {
        const CAN: &str = "so you can pause, skip and seek for everyone.";
        match *self {
            Control::Started => format!("You're in control. You started Watch together, {CAN}"),
            Control::Took { from } => {
                format!(
                    "You're in control. You took over from {}, {CAN}",
                    name(from)
                )
            }
            Control::Handed { by } => {
                format!("You're in control. {} handed over to you, {CAN}", name(by))
            }
            Control::HostLeft { who } => {
                format!("You're in control. {} left, {CAN}", name(who))
            }
            Control::HandedTo { to } => format!("You handed control to {}.", name(to)),
            Control::TakenBy { who } => format!("{} took control.", name(who)),
            Control::Moved { to } => format!("{} is in control now.", name(to)),
        }
    }
}

/// A line in the channel's chat about who is in control; not kept in
/// history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlMessage {
    /// Numbers the lines, so a view can tell new ones.
    pub serial: u64,
    pub channel: String,
    pub control: Control,
}

/// What changed in who is in control between `prev` and `next`, for `me`,
/// with `pending` the request of `me`'s still waiting. Nothing when the
/// controller is the same, when `me` isn't a viewer of `next`, or when
/// `me` has just joined (wasn't a viewer of `prev` and didn't take
/// control or start the session).
pub fn control_message(
    prev: Option<&Session>,
    next: Option<&Session>,
    me: u64,
    pending: Option<&Pending>,
) -> Option<Control> {
    let next = next?;
    if !next.watching(me) {
        return None;
    }
    let asked = pending.map(|p| p.asked);
    let Some(prev) = prev else {
        return (asked == Some(Asked::Start) && next.controller_id == me)
            .then_some(Control::Started);
    };
    let (old, new) = (prev.controller_id, next.controller_id);
    let took = asked == Some(Asked::Take) && new == me;
    if old == new || (!prev.watching(me) && !took) {
        return None;
    }
    Some(if new == me {
        if took {
            Control::Took { from: old }
        } else if next.watching(old) {
            Control::Handed { by: old }
        } else {
            Control::HostLeft { who: old }
        }
    } else if old == me {
        if asked == Some(Asked::HandOver(new)) {
            Control::HandedTo { to: new }
        } else {
            Control::TakenBy { who: new }
        }
    } else {
        Control::Moved { to: new }
    })
}

/// Something to ask of the voice channel's session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Add {
        url: String,
        title: String,
    },
    Join,
    Leave,
    Play(u64),
    Pause(u64),
    Seek(u64),
    Skip,
    Ended(String),
    Remove(String),
    Move(String, usize),
    HandOver(u64),
    Take,
    /// Ends the session for everyone (servers with `watch.stop`).
    Stop,
}

impl Op {
    /// The request, without its id.
    pub fn record(&self) -> Value {
        match self {
            Op::Add { url, title } => json!({"op":"watch.add","url":url,"title":title}),
            Op::Join => json!({"op":"watch.join"}),
            Op::Leave => json!({"op":"watch.leave"}),
            Op::Play(at) => json!({"op":"watch.play","positionMs":at}),
            Op::Pause(at) => json!({"op":"watch.pause","positionMs":at}),
            Op::Seek(at) => json!({"op":"watch.seek","positionMs":at}),
            Op::Skip => json!({"op":"watch.skip"}),
            Op::Ended(item) => json!({"op":"watch.ended","itemId":item}),
            Op::Remove(item) => json!({"op":"watch.remove","itemId":item}),
            Op::Move(item, index) => json!({"op":"watch.move","itemId":item,"index":index}),
            Op::HandOver(user) => json!({"op":"watch.handover","userId":user}),
            Op::Take => json!({"op":"watch.take"}),
            Op::Stop => json!({"op":"watch.stop"}),
        }
    }

    /// Words for the server's refusal of this request by `me`; `name` gives
    /// a member's display name.
    pub fn refusal(&self, reply: &Value, me: u64, name: impl Fn(u64) -> Option<String>) -> String {
        let code = reply["error"].as_str().unwrap_or("");
        match (self, code) {
            (_, "forbidden") => match reply["controllerId"].as_u64().and_then(&name) {
                Some(who) => format!("{who} is in control of Watch together."),
                None if matches!(self, Op::Add { .. }) => {
                    "You can't start Watch together in this channel.".into()
                }
                None => "Only the person in control can do that.".into(),
            },
            (Op::Add { .. }, "invalid") => {
                "That link can't be played. Use a YouTube, SoundCloud or Twitch link, \
                 and at most 50 in the queue."
                    .into()
            }
            (_, "unsupported") => old_apps(reply, me, name),
            (Op::HandOver(_), "invalid") => "They aren't watching any more.".into(),
            (_, "rate_limited" | "slow_down") => "Too fast. Try again in a moment.".into(),
            (Op::Stop, "not_found") => "Nothing is playing in Watch together.".into(),
            (_, "not_found") => "Join a voice channel to watch together.".into(),
            _ => "The server refused that.".into(),
        }
    }
}

/// Whose version of Invid can't play what is in the session, or what was to
/// go into it (`userIds`).
fn old_apps(reply: &Value, me: u64, name: impl Fn(u64) -> Option<String>) -> String {
    let ids: Vec<u64> = (reply["userIds"].as_array().into_iter().flatten())
        .filter_map(Value::as_u64)
        .collect();
    if ids.contains(&me) {
        return "Update Invid to watch this.".into();
    }
    let named: Vec<String> = ids.iter().filter_map(|id| name(*id)).collect();
    let who = match (named.as_slice(), ids.len() - named.len()) {
        ([], 0 | 1) => return "Someone watching needs to update Invid to watch this.".into(),
        ([], more) => format!("{more} people"),
        ([one], 0) => return format!("{one} needs to update Invid to watch this."),
        ([most @ .., last], 0) if most.len() < 4 => format!("{} and {last}", most.join(", ")),
        (all, more) => {
            let shown = &all[..all.len().min(3)];
            match all.len() - shown.len() + more {
                1 => format!("{} and 1 other", shown.join(", ")),
                rest => format!("{} and {rest} others", shown.join(", ")),
            }
        }
    };
    format!("{who} need to update Invid to watch this.")
}

/// The server feature for Twitch links in Watch together, and the
/// capability of an app that plays them. The server takes someone whose app
/// doesn't declare it out of a session that has one.
pub const TWITCH: &str = "watch.twitch";

/// The server feature that lets the person in control end a session for
/// everyone ([`Op::Stop`]).
pub const STOP: &str = "watch.stop";

/// The server feature that re-sends where playback is every 10 seconds
/// while something plays (`watch.sync`).
pub const SYNC: &str = "watch.sync";

/// How long readings of the server's clock are kept.
const CLOCK_WINDOW_MS: i64 = 30_000;
/// The most readings kept.
const CLOCK_READINGS: usize = 16;
/// A reading this much below the best kept means this device's clock was
/// set forward (or the route changed): the older readings no longer hold.
const CLOCK_STEP_MS: i64 = 1_000;

/// The server's clock against this device's, from the `nowMs` of watch
/// events. A reading arrives some time after the server took it, never
/// before, so each one is the true offset less its trip. The least delayed
/// reading of the last 30 seconds is the closest, and half the measured
/// round trip stands for its one-way trip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    /// This device's clock at each reading, and the server's less it.
    readings: std::collections::VecDeque<(i64, i64)>,
}

impl Clock {
    /// Takes a reading of the server's clock `server_ms`, received at
    /// `local_ms` with the round trip now `rtt_ms` (0 when not known), and
    /// returns the offset to use: the server's clock minus this device's.
    pub fn read(&mut self, server_ms: i64, local_ms: i64, rtt_ms: u32) -> i64 {
        let raw = server_ms - local_ms;
        // Older than the window, or "later" than now: this clock went back.
        self.readings
            .retain(|(at, _)| *at <= local_ms && local_ms - *at <= CLOCK_WINDOW_MS);
        if self.best().is_some_and(|best| raw < best - CLOCK_STEP_MS) {
            self.readings.clear();
        }
        self.readings.push_back((local_ms, raw));
        while self.readings.len() > CLOCK_READINGS {
            self.readings.pop_front();
        }
        self.best().unwrap_or(raw) + i64::from(rtt_ms / 2)
    }

    /// The least delayed reading kept.
    fn best(&self) -> Option<i64> {
        self.readings.iter().map(|(_, raw)| *raw).max()
    }
}

/// How far a viewer's player may drift from the shared position before it
/// is corrected.
pub const DRIFT_MS: u64 = 750;
/// The person in control's player is the session's reference: it is never
/// sped up or slowed down, and jumps only this far off, as before.
pub const CONTROLLER_DRIFT_MS: u64 = 1_500;
/// Up to this far off, a player that can change speed catches up by
/// playing faster or slower; further, it jumps.
pub const NUDGE_MAX_MS: u64 = 3_000;
/// The longest a change of speed may last; a slower catch-up jumps instead.
pub const NUDGE_LONGEST_MS: u64 = 20_000;
/// After the player is changed, how long before its drift counts.
pub const SETTLE_MS: i64 = 3_000;
/// A player still in the other state (playing or paused) this long after
/// it was told is told again.
const REAPPLY_MS: i64 = 6_000;
/// How long a player does the other of playing and paused before it is told
/// again: its page takes most of a second to say that the person did it.
const THEIRS_MS: i64 = 1_500;
/// The most a jump is aimed ahead to make up for the player's time to
/// resume after it.
const LEAD_MAX_MS: i64 = 2_000;

/// How a player off the shared position is brought back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Correction {
    None,
    /// Play at `rate` percent for `for_ms`, then at 100 again.
    Nudge {
        rate: u16,
        for_ms: u64,
    },
    Seek,
}

/// How to correct `drift_ms` (the player's position less the shared one):
/// nothing within the tolerance; a change of speed for a small drift while
/// playing, if the player offers a speed that catches up within
/// [`NUDGE_LONGEST_MS`] (the one nearest normal; `rates` in percent); a
/// jump otherwise. The person in control is never nudged.
pub fn correction(drift_ms: i64, rates: &[u16], controller: bool, playing: bool) -> Correction {
    let off = drift_ms.unsigned_abs();
    let tolerance = if controller {
        CONTROLLER_DRIFT_MS
    } else {
        DRIFT_MS
    };
    if off <= tolerance {
        return Correction::None;
    }
    if controller || !playing || off > NUDGE_MAX_MS {
        return Correction::Seek;
    }
    // Behind needs a faster speed, ahead a slower one, within half again.
    let fits = |r: u16| {
        if drift_ms < 0 {
            (101..=150).contains(&r)
        } else {
            (50..=99).contains(&r)
        }
    };
    let mut usable: Vec<u16> = rates.iter().copied().filter(|r| fits(*r)).collect();
    usable.sort_by_key(|r| r.abs_diff(100));
    usable
        .into_iter()
        .map(|rate| Correction::Nudge {
            rate,
            for_ms: off * 100 / u64::from(rate.abs_diff(100)),
        })
        .find(|c| matches!(c, Correction::Nudge { for_ms, .. } if *for_ms <= NUDGE_LONGEST_MS))
        .unwrap_or(Correction::Seek)
}

/// What the player said of itself (`invid_watch::Event::Time`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Report {
    pub ms: u64,
    /// Playing, or meaning to (buffering counts).
    pub playing: bool,
    /// Waiting for data: its position doesn't move.
    pub buffering: bool,
}

/// What to do to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    /// Play at this speed, in percent.
    Rate(u16),
    Seek(u64),
    /// Tell it the shared state (playing or paused) again.
    Reapply,
}

/// Keeps one player on the shared position: waits for it to settle after
/// each change, leaves it alone while it buffers, corrects drift by speed
/// or by a jump, and backs off when jumps don't hold so a player that
/// can't keep up isn't sent jumping over and over. Times are ms on a
/// clock that only goes forward.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Follow {
    /// The last change to the player: loaded, played, paused, jumped.
    changed_at: i64,
    /// Jumps in a row that didn't bring it within the tolerance.
    seeks: u32,
    /// How far ahead a jump aims, learned from where the last ones landed.
    lead_ms: i64,
    /// The last change was a corrective jump while playing.
    seeked: bool,
    /// A change of speed is running until then.
    nudge_until: Option<i64>,
    buffering: bool,
    /// The buffering began on its own, not after a change of ours.
    stalled: bool,
    /// Since when it does the other of playing and paused.
    differs_at: Option<i64>,
    /// Check at the next report without waiting to settle.
    now_please: bool,
}

impl Follow {
    pub fn new(now: i64) -> Self {
        Self {
            changed_at: now,
            ..Default::default()
        }
    }

    /// The player was just given the shared state (an item, play, pause or
    /// a position). Returns whether a change of speed was running, to be
    /// undone with `Rate(100)`.
    pub fn changed(&mut self, now: i64) -> bool {
        self.changed_at = now;
        self.seeked = false;
        self.buffering = false;
        self.stalled = false;
        self.differs_at = None;
        self.now_please = false;
        self.nudge_until.take().is_some()
    }

    /// Whether a change of speed is running.
    pub fn nudging(&self) -> bool {
        self.nudge_until.is_some()
    }

    /// The player reported `report` at `now`; the session is
    /// `shared_playing` at `expected` ms. `rates` are the speeds the
    /// player offers, in percent (empty: none).
    pub fn heard(
        &mut self,
        now: i64,
        report: Report,
        shared_playing: bool,
        expected: u64,
        rates: &[u16],
        controller: bool,
    ) -> Action {
        if let Some(until) = self.nudge_until {
            if now < until && report.playing && !report.buffering && shared_playing {
                return Action::None;
            }
            self.nudge_until = None;
            self.changed_at = now;
            return Action::Rate(100);
        }
        if report.buffering {
            if !self.buffering {
                self.buffering = true;
                self.stalled = now - self.changed_at >= SETTLE_MS;
            }
            return Action::None;
        }
        if self.buffering {
            self.buffering = false;
            if std::mem::take(&mut self.stalled) {
                // It stalled and lost time: catch up at once.
                self.now_please = true;
            } else {
                // Our own change: let it settle from when it plays.
                self.changed_at = now;
            }
        }
        let settle = SETTLE_MS << self.seeks.saturating_sub(1).min(3);
        if !std::mem::take(&mut self.now_please) && now - self.changed_at < settle {
            return Action::None;
        }
        if report.playing != shared_playing {
            // Still loading; say again if it holds. Long after a change, the
            // person may have pressed the player's own button: its page says
            // so within a second, and that is heard first.
            let since = *self.differs_at.get_or_insert(now);
            if now - self.changed_at > REAPPLY_MS && now - since >= THEIRS_MS {
                self.differs_at = None;
                self.changed_at = now;
                return Action::Reapply;
            }
            return Action::None;
        }
        self.differs_at = None;
        let drift = report.ms as i64 - expected as i64;
        if std::mem::take(&mut self.seeked) && drift.unsigned_abs() < NUDGE_MAX_MS {
            // Where the last jump landed says how long the player takes to
            // resume: aim that much further next time.
            self.lead_ms = (self.lead_ms - drift).clamp(0, LEAD_MAX_MS);
        }
        match correction(drift, rates, controller, shared_playing) {
            Correction::None => {
                self.seeks = 0;
                Action::None
            }
            Correction::Nudge { rate, for_ms } => {
                self.seeks = 0;
                self.nudge_until = Some(now + for_ms as i64);
                Action::Rate(rate)
            }
            Correction::Seek => {
                self.seeks += 1;
                self.changed_at = now;
                self.seeked = shared_playing;
                let lead = if shared_playing { self.lead_ms } else { 0 };
                Action::Seek(expected + lead as u64)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopping_empties_the_queue_then_ends_the_item_and_leaves() {
        let item = |id: &str| Item {
            id: id.into(),
            ..Default::default()
        };
        let session = Session {
            current: Some(item("w1")),
            queue: vec![item("w2"), item("w3")],
            ..Default::default()
        };
        assert_eq!(session.stop(true), [Op::Stop]);
        assert_eq!(Op::Stop.record(), json!({"op":"watch.stop"}));
        assert_eq!(
            session.stop(false),
            [
                Op::Remove("w3".into()),
                Op::Remove("w2".into()),
                Op::Skip,
                Op::Leave
            ]
        );
        assert_eq!(Session::default().stop(false), [Op::Skip, Op::Leave]);
    }

    fn yt(id: &str) -> Option<Media> {
        Some(Media {
            provider: Provider::YouTube,
            media_id: id.into(),
            url: format!("https://www.youtube.com/watch?v={id}"),
        })
    }

    #[test]
    fn youtube_links_in_every_form() {
        let id = "M7lc1UVf-VE";
        for link in [
            "https://www.youtube.com/watch?v=M7lc1UVf-VE",
            "https://youtube.com/watch?feature=share&v=M7lc1UVf-VE&t=42",
            "http://m.youtube.com/watch?v=M7lc1UVf-VE#x",
            "https://music.youtube.com/watch?v=M7lc1UVf-VE",
            "https://youtu.be/M7lc1UVf-VE",
            "youtu.be/M7lc1UVf-VE?si=abc",
            "https://www.youtube.com/shorts/M7lc1UVf-VE",
            "https://www.youtube.com/live/M7lc1UVf-VE",
            "https://www.youtube.com/embed/M7lc1UVf-VE/",
            "  https://WWW.YOUTUBE.COM:443/watch?v=M7lc1UVf-VE  ",
        ] {
            assert_eq!(parse(link), yt(id), "{link}");
        }
        for link in [
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=M7lc1UVf-VE1",
            "https://www.youtube.com/channel/M7lc1UVf-VE",
            "https://evil.com/watch?v=M7lc1UVf-VE",
            "https://youtube.com.evil.com/watch?v=M7lc1UVf-VE",
            "https://user@youtube.com/watch?v=M7lc1UVf-VE",
            "javascript:alert(1)//youtu.be/M7lc1UVf-VE",
            "ftp://youtu.be/M7lc1UVf-VE",
            "",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[test]
    fn soundcloud_tracks_and_sets() {
        assert_eq!(
            parse("https://soundcloud.com/forss/flickermood?in=x"),
            Some(Media {
                provider: Provider::SoundCloud,
                media_id: "forss/flickermood".into(),
                url: "https://soundcloud.com/forss/flickermood".into(),
            })
        );
        assert_eq!(
            parse("https://m.soundcloud.com/forss/sets/soulhack/").map(|m| m.url),
            Some("https://soundcloud.com/forss/sets/soulhack".into())
        );
        for link in [
            "https://on.soundcloud.com/abc123",
            "https://soundcloud.com/forss",
            "https://soundcloud.com/forss/flicker/mood",
            "https://soundcloud.com/forss/flicker%20mood",
            "https://soundcloud.com/forss/../x",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[track_caller]
    fn plays(link: &str, provider: Provider, media_id: &str, url: &str) {
        assert_eq!(
            parse(link),
            Some(Media {
                provider,
                media_id: media_id.into(),
                url: url.into(),
            }),
            "{link}"
        );
    }

    #[test]
    fn twitch_channels_videos_and_clips() {
        for link in [
            "https://www.twitch.tv/Some_Body",
            "https://twitch.tv/some_body/",
            "http://m.twitch.tv/some_body?referrer=raid#x",
            "twitch.tv/some_body",
        ] {
            let url = "https://www.twitch.tv/some_body";
            plays(link, Provider::Twitch, "channel/some_body", url);
        }
        for link in [
            "https://www.twitch.tv/videos/2345678901",
            "https://m.twitch.tv/videos/2345678901/?t=1h2m3s",
        ] {
            let url = "https://www.twitch.tv/videos/2345678901";
            plays(link, Provider::Twitch, "video/2345678901", url);
        }
        // The oldest channels have three characters; a video's id is text.
        let url = "https://www.twitch.tv/xqc";
        plays("twitch.tv/XQC", Provider::Twitch, "channel/xqc", url);
        let url = "https://www.twitch.tv/videos/00000000001234567890";
        let id = "video/00000000001234567890";
        plays(url, Provider::Twitch, id, url);
        for link in [
            "https://clips.twitch.tv/BoldCleverOtter-a_B1",
            "https://www.twitch.tv/some_body/clip/BoldCleverOtter-a_B1?filter=clips",
            "https://m.twitch.tv/some_body/clip/BoldCleverOtter-a_B1",
        ] {
            let url = "https://clips.twitch.tv/BoldCleverOtter-a_B1";
            plays(link, Provider::Twitch, "clip/BoldCleverOtter-a_B1", url);
        }
        for link in [
            "https://www.twitch.tv/",
            "https://www.twitch.tv/ab",
            "https://www.twitch.tv/abcdefghijklmnopqrstuvwxyz",
            "https://www.twitch.tv/some-body",
            "https://www.twitch.tv/directory",
            "https://www.twitch.tv/redeem",
            "https://www.twitch.tv/Messages",
            "https://www.twitch.tv/Videos/2345678901",
            "https://www.twitch.tv/Settings",
            "https://www.twitch.tv/videos",
            "https://www.twitch.tv/videos/12a",
            "https://www.twitch.tv/videos/",
            "https://www.twitch.tv/some_body/videos",
            "https://www.twitch.tv/some_body//",
            "https://www.twitch.tv/some_body/clip/",
            "https://www.twitch.tv/some_body/clip/a%20b",
            "https://www.twitch.tv/directory/clip/BoldCleverOtter",
            "https://clips.twitch.tv/",
            "https://clips.twitch.tv/embed?clip=BoldCleverOtter",
            "https://clips.twitch.tv/a/b",
            "https://player.twitch.tv/?channel=some_body",
            "https://twitch.tv.evil.com/some_body",
            "https://eviltwitch.tv/some_body",
            "https://me@twitch.tv/some_body",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[test]
    fn kick_channels() {
        for link in [
            "https://kick.com/Some-Body",
            "https://www.kick.com/some-body/?x=1",
            "kick.com/some-body",
        ] {
            let url = "https://kick.com/some-body";
            plays(link, Provider::Kick, "some-body", url);
        }
        for link in [
            "https://kick.com/",
            "https://kick.com/ab",
            "https://kick.com/browse",
            "https://kick.com/Categories",
            "https://kick.com/some-body/videos/0f3a",
            "https://kick.com/some-body/clips/clip_01",
            "https://kick.com/some.body",
            "https://player.kick.com/some-body",
            "https://kick.com.evil.com/some-body",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[test]
    fn spotify_links() {
        const ID: &str = "4uLU6hMCjMI75M1A2tKUQC";
        for what in ["track", "episode", "album", "playlist", "show", "artist"] {
            let url = format!("https://open.spotify.com/{what}/{ID}");
            for link in [
                url.clone(),
                format!("{url}?si=abc123"),
                format!("https://open.spotify.com/intl-de/{what}/{ID}/"),
                format!("open.spotify.com/intl-pt-BR/{what}/{ID}#x"),
            ] {
                plays(&link, Provider::Spotify, &format!("{what}/{ID}"), &url);
            }
        }
        for link in [
            "https://open.spotify.com/",
            "https://open.spotify.com/track",
            "https://open.spotify.com/track/",
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQ",
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC1",
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKU-C",
            "https://open.spotify.com/user/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/de/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/intl-/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com/embed/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://spotify.link/abcDEF",
            "https://www.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "https://open.spotify.com.evil.com/track/4uLU6hMCjMI75M1A2tKUQC",
            "spotify:track:4uLU6hMCjMI75M1A2tKUQC",
            // TikTok's links stay plain links.
            "https://www.tiktok.com/@some.body_1/video/7123456789012345678",
        ] {
            assert_eq!(parse(link), None, "{link}");
        }
    }

    #[test]
    fn some_links_go_to_watch_together() {
        for (link, together) in [
            ("https://youtu.be/M7lc1UVf-VE", true),
            ("https://soundcloud.com/forss/flickermood", true),
            ("https://www.twitch.tv/some_body", true),
            ("https://www.twitch.tv/videos/2345678901", true),
            ("https://clips.twitch.tv/BoldCleverOtter", false),
            ("https://kick.com/some-body", false),
            (
                "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC",
                false,
            ),
        ] {
            let media = parse(link).unwrap();
            assert_eq!(media.together(), together, "{link}");
            // The names go both ways, and one from a server that isn't
            // played in step here is none.
            let key = media.provider.key();
            assert_eq!(Provider::from_key(key), Some(media.provider));
            let item = Item {
                provider: key.into(),
                media_id: media.media_id.clone(),
                url: link.into(),
                ..Default::default()
            };
            assert_eq!(item.live(), link.ends_with("some_body"), "{link}");
            assert_eq!(item.provider(), together.then_some(media.provider));
        }
        let unknown = Item {
            provider: "spotify".into(),
            ..Default::default()
        };
        assert_eq!(unknown.provider(), None);
    }

    #[test]
    fn links_have_a_kind_and_a_short_form() {
        let media = |link| parse(link).unwrap();
        let clip = media("https://clips.twitch.tv/BoldCleverOtter");
        assert_eq!(clip.kind(), "Twitch clips");
        assert_eq!(clip.short_url(), "clips.twitch.tv/BoldCleverOtter");
        let live = media("https://www.twitch.tv/some_body");
        assert_eq!(live.kind(), "Twitch links");
        assert_eq!(live.short_url(), "twitch.tv/some_body");
    }

    #[test]
    fn titles_come_from_the_providers_that_give_them() {
        let from = |link| {
            let media = parse(link).unwrap();
            media.provider.oembed(&media)
        };
        assert_eq!(
            from("https://open.spotify.com/show/4uLU6hMCjMI75M1A2tKUQC"),
            Some((
                "open.spotify.com",
                "/oembed?url=https%3A%2F%2Fopen.spotify.com%2Fshow%2F4uLU6hMCjMI75M1A2tKUQC".into()
            ))
        );
        for (link, host) in [
            ("https://youtu.be/M7lc1UVf-VE", "www.youtube.com"),
            ("https://soundcloud.com/forss/flickermood", "soundcloud.com"),
        ] {
            assert_eq!(from(link).unwrap().0, host);
            assert!(OEMBED_HOSTS.contains(&host));
        }
        assert_eq!(from("https://www.twitch.tv/some_body"), None);
        assert_eq!(from("https://kick.com/some-body"), None);
    }

    #[test]
    fn an_item_plays_what_its_own_link_is() {
        let item = |provider: &str, media_id: &str, url: &str| Item {
            provider: provider.into(),
            media_id: media_id.into(),
            url: url.into(),
            ..Default::default()
        };
        let url = "https://www.twitch.tv/some_body";
        let good = item("twitch", "channel/some_body", url);
        assert_eq!(good.media(), parse(url));
        assert_eq!(good.provider(), Some(Provider::Twitch));
        // The link as this app writes it, not as the server did.
        let track = item(
            "soundcloud",
            "a/b",
            "https://soundcloud.com/a/b?x=&callback=//evil.example",
        );
        assert_eq!(track.media().unwrap().url, "https://soundcloud.com/a/b");
        for bad in [
            item("twitch", "channel/some_body", "https://evil.example/"),
            item("soundcloud", "a/b", url),
            item("twitch", "channel/else", url),
            item("youtube", "M7lc1UVf-VE&x=1", "https://youtu.be/M7lc1UVf-VE"),
            // It plays, but not in step.
            item("kick", "some-body", "https://kick.com/some-body"),
        ] {
            assert_eq!((bad.media(), bad.provider()), (None, None), "{bad:?}");
        }
    }

    #[test]
    fn a_press_in_the_player_is_heard_before_it_is_undone() {
        let report = |playing| Report {
            ms: 10_000,
            playing,
            buffering: false,
        };
        let mut follow = Follow::new(0);
        let mut heard = |now, playing| follow.heard(now, report(playing), true, 10_000, &[], true);
        assert_eq!(heard(20_000, true), Action::None);
        // Paused in the player: its page says that the person did it 800 ms
        // on, and it isn't told to play before.
        for now in [20_500, 21_000, 21_500] {
            assert_eq!(heard(now, false), Action::None);
        }
        assert_eq!(heard(22_000, false), Action::Reapply);
        // Told again no sooner than before.
        for now in [22_500, 25_000, 28_000] {
            assert_eq!(heard(now, false), Action::None);
        }
        assert_eq!(heard(28_500, false), Action::Reapply);
        // A moment of it isn't added to the last one.
        assert_eq!(heard(40_000, false), Action::None);
        assert_eq!(heard(40_500, true), Action::None);
        assert_eq!(heard(42_500, false), Action::None);
    }

    #[test]
    fn titles_are_cleaned_and_capped() {
        assert_eq!(clean_title("  A\u{7}B \n"), Some("AB".into()));
        assert_eq!(clean_title(" \n"), None);
        assert_eq!(
            clean_title(&"x".repeat(300)).map(|t| t.len()),
            Some(TITLE_MAX)
        );
        assert_eq!(
            percent_encode("https://youtu.be/a b"),
            "https%3A%2F%2Fyoutu.be%2Fa%20b"
        );
    }

    fn state(playing: bool) -> Value {
        json!({"event":"watch.state","channelId":"12","nowMs":10_500,"session":{
            "controllerId":42,"viewers":[42,7],
            "current":{"id":"w1","provider":"youtube","mediaId":"M7lc1UVf-VE",
                "url":"https://www.youtube.com/watch?v=M7lc1UVf-VE","title":"T","addedBy":42},
            "playing":playing,"positionMs":60_000,"atMs":10_000,"queue":[]}})
    }

    #[test]
    fn the_position_runs_on_the_servers_clock() {
        let mut view = View::default();
        // This clock is 500 ms behind the server's.
        view.state(&state(true), Some("12"), 7, 10_000, 0);
        assert_eq!(view.offset_ms, 500);
        assert_eq!(view.position_now(10_000), Some(60_500));
        assert_eq!(view.position_now(12_000), Some(62_500));
        assert!(view.controller(42) && !view.controller(7));
        view.state(&state(false), Some("12"), 7, 20_000, 0);
        assert_eq!(view.position_now(30_000), Some(60_000));
        // Another channel's state is not this device's.
        view.state(
            &json!({"event":"watch.state","channelId":"13","session":null}),
            Some("12"),
            7,
            0,
            0,
        );
        assert!(view.session.is_some());
        view.state(
            &json!({"event":"watch.state","channelId":"12","session":null}),
            Some("12"),
            7,
            0,
            0,
        );
        assert_eq!(view.position_now(0), None);
    }

    #[test]
    fn half_the_round_trip_is_added_to_the_clock() {
        let mut view = View::default();
        // Sent at 10_500 by the server, here 100 ms later by its clock.
        view.state(&state(true), Some("12"), 7, 10_100, 200);
        assert_eq!(view.offset_ms, 400 + 100);
        assert_eq!(view.position_now(10_100), Some(60_600));
    }

    #[test]
    fn the_least_delayed_reading_wins() {
        // The server's clock is 5 s ahead; each reading takes 20 ms plus
        // up to 400 ms of jitter on its way.
        let mut clock = Clock::default();
        let mut seed = 7u64;
        let mut worst = 0;
        for n in 0..30 {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let jitter = (seed >> 33) as i64 % 400;
            let sent = 1_000_000 + n * 1_000;
            let local = sent - 5_000 + 20 + if n == 3 { 0 } else { jitter };
            let offset = clock.read(sent, local, 40);
            if n > 3 {
                worst = worst.max((offset - 5_000).abs());
            }
        }
        // Each reading alone is off by up to 400 ms; the best of the
        // window is within a few ms.
        assert!(worst <= 40, "{worst}");
    }

    #[test]
    fn old_readings_are_dropped_and_a_clock_step_starts_again() {
        let mut clock = Clock::default();
        assert_eq!(clock.read(10_000, 9_000, 0), 1_000);
        // A slower reading keeps the faster one.
        assert_eq!(clock.read(20_000, 19_300, 0), 1_000);
        // 30 s later the first one is gone.
        assert_eq!(clock.read(41_000, 40_300, 0), 700);
        // This clock was set 5 s forward: start again at once.
        assert_eq!(clock.read(42_000, 46_300, 0), -4_300);
        // Set back: the higher reading is taken at once too.
        assert_eq!(clock.read(43_000, 42_000, 0), 1_000);
    }

    fn sync(item: &str, at: i64, position: u64) -> Value {
        json!({"event":"watch.sync","channelId":"12","itemId":item,"playing":true,
            "positionMs":position,"atMs":at,"nowMs":30_000})
    }

    #[test]
    fn a_sync_is_followed_only_for_the_playing_current_item() {
        let mut view = View::default();
        view.state(&state(true), Some("12"), 7, 10_000, 0);
        // Another channel, or not in one.
        assert!(!view.sync(&sync("w1", 20_000, 70_000), Some("13"), 30_000, 0, false));
        assert!(!view.sync(&sync("w1", 20_000, 70_000), None, 30_000, 0, false));
        // Another item.
        assert!(!view.sync(&sync("w2", 20_000, 70_000), Some("12"), 30_000, 0, false));
        // This device's own change is on its way.
        assert!(!view.sync(&sync("w1", 20_000, 70_000), Some("12"), 30_000, 0, true));
        // Older than the state held.
        assert!(!view.sync(&sync("w1", 9_000, 59_000), Some("12"), 30_000, 0, false));
        assert_eq!(view.syncs, 0);
        assert_eq!(view.session.as_ref().unwrap().position_ms, 60_000);
        // The clock readings were taken all the same.
        assert_eq!(view.offset_ms, 500);
        // A good one moves the position and counts.
        assert!(view.sync(&sync("w1", 20_000, 70_100), Some("12"), 29_500, 0, false));
        assert_eq!(view.syncs, 1);
        assert_eq!(view.offset_ms, 500);
        assert_eq!(view.position_now(29_500), Some(80_100));
        // Paused here: a sync can't start it again.
        view.state(&state(false), Some("12"), 7, 10_000, 0);
        assert!(!view.sync(&sync("w1", 20_000, 70_000), Some("12"), 30_000, 0, false));
        assert_eq!(view.position_now(40_000), Some(60_000));
        // With nothing current.
        view.state(
            &json!({"event":"watch.state","channelId":"12","nowMs":10_500,"session":{
                "controllerId":42,"viewers":[42],"current":null,"playing":false,
                "positionMs":0,"atMs":0,"queue":[]}}),
            Some("12"),
            7,
            10_000,
            0,
        );
        assert!(!view.sync(&sync("w1", 20_000, 70_000), Some("12"), 30_000, 0, false));
    }

    #[test]
    fn drift_is_left_nudged_or_jumped() {
        let youtube = [25, 50, 75, 100, 125, 150, 175, 200];
        assert_eq!(correction(700, &youtube, false, true), Correction::None);
        assert_eq!(correction(-750, &youtube, false, true), Correction::None);
        // Behind 2 s: a quarter faster for 8 s.
        assert_eq!(
            correction(-2_000, &youtube, false, true),
            Correction::Nudge {
                rate: 125,
                for_ms: 8_000
            }
        );
        // Ahead 1 s: a quarter slower for 4 s.
        assert_eq!(
            correction(1_000, &youtube, false, true),
            Correction::Nudge {
                rate: 75,
                for_ms: 4_000
            }
        );
        // 5 % at most would take 40 s: the next speed out does it.
        assert_eq!(
            correction(-2_000, &[95, 100, 105, 150], false, true),
            Correction::Nudge {
                rate: 150,
                for_ms: 4_000
            }
        );
        assert_eq!(
            correction(-2_000, &[100, 105], false, true),
            Correction::Seek
        );
        // Further than 3 s, no speeds (SoundCloud), or paused: a jump.
        assert_eq!(correction(-3_500, &youtube, false, true), Correction::Seek);
        assert_eq!(correction(-2_000, &[], false, true), Correction::Seek);
        assert_eq!(correction(-2_000, &youtube, false, false), Correction::Seek);
        // The person in control only jumps, and only past 1.5 s.
        assert_eq!(correction(-1_400, &youtube, true, true), Correction::None);
        assert_eq!(correction(-2_000, &youtube, true, true), Correction::Seek);
    }

    fn playing(ms: u64) -> Report {
        Report {
            ms,
            playing: true,
            buffering: false,
        }
    }

    #[test]
    fn a_nudge_runs_its_time_then_speed_comes_back() {
        let mut follow = Follow::new(0);
        let rates = [75, 100, 125];
        // Settling after the load.
        assert_eq!(
            follow.heard(1_000, playing(0), true, 2_000, &rates, false),
            Action::None
        );
        assert_eq!(
            follow.heard(3_000, playing(1_000), true, 3_000, &rates, false),
            Action::Rate(125)
        );
        assert!(follow.nudging());
        assert_eq!(
            follow.heard(6_000, playing(4_750), true, 6_000, &rates, false),
            Action::None
        );
        assert_eq!(
            follow.heard(11_000, playing(11_000), true, 11_000, &rates, false),
            Action::Rate(100)
        );
        assert!(!follow.nudging());
        // A new shared state ends a nudge at once.
        assert_eq!(
            follow.heard(20_000, playing(18_000), true, 20_000, &rates, false),
            Action::Rate(125)
        );
        assert!(follow.changed(21_000));
        assert!(!follow.changed(21_500));
    }

    #[test]
    fn buffering_doesnt_count_and_a_stall_catches_up_at_once() {
        let mut follow = Follow::new(0);
        let buffering = |ms| Report {
            ms,
            playing: true,
            buffering: true,
        };
        // Settled; then it stalls for 4 s, its position stuck.
        assert_eq!(
            follow.heard(5_000, playing(5_000), true, 5_000, &[], false),
            Action::None
        );
        for t in [5_500, 7_000, 9_000] {
            assert_eq!(
                follow.heard(t, buffering(5_400), true, t as u64, &[], false),
                Action::None
            );
        }
        // It plays again 4 s behind: a jump at once, not after 3 s.
        assert_eq!(
            follow.heard(9_500, playing(5_500), true, 9_500, &[], false),
            Action::Seek(9_500)
        );
        // Buffering after our own jump is not a stall: it settles first.
        assert_eq!(
            follow.heard(10_000, buffering(9_500), true, 10_000, &[], false),
            Action::None
        );
        assert_eq!(
            follow.heard(10_500, playing(9_600), true, 10_500, &[], false),
            Action::None
        );
        assert_eq!(
            follow.heard(12_000, playing(11_100), true, 12_000, &[], false),
            Action::None
        );
    }

    #[test]
    fn the_player_that_lags_after_each_jump_does_not_loop() {
        // No watch.sync and no speeds: a player that lands 1.2 s behind
        // every jump, and then keeps time. The tolerance is 0.75 s.
        let mut follow = Follow::new(0);
        let mut offset: i64 = -2_000; // player less shared
        let mut seeks = Vec::new();
        let mut t = 0;
        while t < 120_000 {
            t += 500;
            let shared = t as u64 + 100_000;
            let ms = (shared as i64 + offset) as u64;
            match follow.heard(t, playing(ms), true, shared, &[], false) {
                Action::Seek(to) => {
                    seeks.push(t);
                    offset = to as i64 - shared as i64 - 1_200;
                }
                Action::None => {}
                other => panic!("{other:?}"),
            }
        }
        // Two jumps: the second aims 1.2 s ahead and holds.
        assert_eq!(seeks.len(), 2, "{seeks:?}");
        assert!(offset.abs() <= DRIFT_MS as i64);
    }

    #[test]
    fn jumps_that_never_hold_back_off() {
        // A player that lands anywhere 1-2 s off: jumps get further apart.
        let mut follow = Follow::new(0);
        let mut seeks = Vec::new();
        let mut t = 0;
        let mut n = 0u64;
        while t < 120_000 {
            t += 500;
            n += 1;
            let shared = t as u64 + 100_000;
            let off = if n.is_multiple_of(2) { 1_800 } else { 1_100 };
            if let Action::Seek(_) =
                follow.heard(t, playing(shared + off), true, shared, &[], false)
            {
                seeks.push(t);
            }
        }
        assert!(seeks.len() <= 8, "{seeks:?}");
        let gaps: Vec<i64> = seeks.windows(2).map(|w| w[1] - w[0]).collect();
        assert!(gaps.last().is_some_and(|g| *g >= 24_000), "{gaps:?}");
    }

    #[test]
    fn a_player_in_the_wrong_state_is_told_again() {
        let mut follow = Follow::new(0);
        let paused = Report {
            ms: 0,
            playing: false,
            buffering: false,
        };
        assert_eq!(
            follow.heard(4_000, paused, true, 4_000, &[], false),
            Action::None
        );
        assert_eq!(
            follow.heard(6_500, paused, true, 6_500, &[], false),
            Action::Reapply
        );
        assert_eq!(
            follow.heard(7_000, paused, true, 7_000, &[], false),
            Action::None
        );
    }

    #[test]
    fn notices_are_numbered_and_few() {
        let mut view = View::default();
        for i in 0..25 {
            view.notice(&json!({"event":"watch.notice","channelId":"12","kind":
                if i == 0 { "started" } else { "added" },"userId":42,"title":"T","itemId":"w1"}));
        }
        assert_eq!(view.notices.len(), NOTICES);
        assert_eq!(view.notices.last().unwrap().serial, 25);
        assert!(!view.notices[0].started);
    }

    #[test]
    fn requests_and_refusals() {
        assert_eq!(
            Op::Seek(5).record(),
            json!({"op":"watch.seek","positionMs":5})
        );
        assert_eq!(
            Op::Move("w2".into(), 0).record(),
            json!({"op":"watch.move","itemId":"w2","index":0})
        );
        let name = |id| (id == 42).then(|| "Sam".to_string());
        let add = Op::Add {
            url: "u".into(),
            title: "t".into(),
        };
        assert_eq!(
            add.refusal(
                &json!({"ok":false,"error":"forbidden","controllerId":42}),
                ME,
                name
            ),
            "Sam is in control of Watch together."
        );
        assert_eq!(
            add.refusal(&json!({"ok":false,"error":"forbidden"}), ME, name),
            "You can't start Watch together in this channel."
        );
        assert!(
            add.refusal(&json!({"error":"invalid"}), ME, name)
                .starts_with("That link")
        );
    }

    #[test]
    fn refusals_name_who_needs_a_newer_app() {
        let name = |id| match id {
            42..=48 => Some(format!("m{id}")),
            _ => None,
        };
        let words = |op: &Op, ids: Value| {
            op.refusal(&json!({"error":"unsupported","userIds":ids}), ME, name)
        };
        let add = Op::Add {
            url: "u".into(),
            title: "t".into(),
        };
        for (ids, who) in [
            (json!([42]), "m42 needs"),
            (json!([42, 43]), "m42 and m43 need"),
            (json!([42, 43, 44]), "m42, m43 and m44 need"),
            (
                json!([42, 43, 44, 45, 46]),
                "m42, m43, m44 and 2 others need",
            ),
            (json!([42, 99]), "m42 and 1 other need"),
            (json!([99]), "Someone watching needs"),
            (json!([98, 99]), "2 people need"),
            (json!([]), "Someone watching needs"),
            (json!(null), "Someone watching needs"),
        ] {
            let said = words(&add, ids.clone());
            assert_eq!(
                said,
                format!("{who} to update Invid to watch this."),
                "{ids}"
            );
        }
        for op in [add, Op::Join, Op::Take] {
            assert_eq!(words(&op, json!([ME])), "Update Invid to watch this.");
        }
    }

    #[test]
    fn a_live_stream_has_no_position() {
        let mut view = View::default();
        let mut event = state(true);
        event["session"]["current"]["provider"] = "twitch".into();
        event["session"]["current"]["mediaId"] = "channel/some_body".into();
        event["session"]["positionMs"] = 0.into();
        view.state(&event, Some("12"), 7, 10_000, 0);
        assert_eq!(view.position_now(95_000), Some(0));
        // A recording runs on.
        event["session"]["current"]["mediaId"] = "video/2345678901".into();
        view.state(&event, Some("12"), 7, 10_000, 0);
        assert_eq!(view.position_now(12_000), Some(2_500));
    }

    /// This device's user, and two others.
    const ME: u64 = 7;
    const BEN: u64 = 42;
    const CARA: u64 = 9;

    fn name(id: u64) -> String {
        match id {
            BEN => "ben".into(),
            CARA => "cara".into(),
            _ => id.to_string(),
        }
    }

    fn controlled(controller: u64, viewers: &[u64]) -> Session {
        Session {
            controller_id: controller,
            viewers: viewers.to_vec(),
            ..Default::default()
        }
    }

    fn controlled_state(controller: u64, viewers: &[u64]) -> Value {
        json!({"event":"watch.state","channelId":"12","nowMs":10_500,"session":{
            "controllerId":controller,"viewers":viewers,"current":null,"playing":false,
            "positionMs":0,"atMs":0,"queue":[]}})
    }

    fn ended() -> Value {
        json!({"event":"watch.state","channelId":"12","session":null})
    }

    fn pending(asked: Asked) -> Pending {
        Pending { asked, at_ms: 0 }
    }

    /// The control line for a change from `prev` to `next`.
    fn change(prev: &Session, next: &Session, asked: Option<Asked>) -> Option<Control> {
        control_message(Some(prev), Some(next), ME, asked.map(pending).as_ref())
    }

    /// A view that has heard a session `controller` controls.
    fn hearing(controller: u64, viewers: &[u64]) -> View {
        let mut view = View::default();
        view.state(&controlled_state(controller, viewers), Some("12"), ME, 0, 0);
        assert!(view.control.is_empty());
        view
    }

    fn lines(view: &View) -> Vec<Control> {
        view.control.iter().map(|line| line.control).collect()
    }

    #[test]
    fn you_started_it() {
        let next = controlled(ME, &[ME]);
        let control = control_message(None, Some(&next), ME, Some(&pending(Asked::Start)));
        assert_eq!(control, Some(Control::Started));
        assert!(Control::Started.yours());
        assert_eq!(
            Control::Started.text(name),
            "You're in control. You started Watch together, so you can pause, skip and \
             seek for everyone."
        );
        // Through the view: no session, then this device's add starts one.
        let mut view = View::default();
        view.state(&ended(), Some("12"), ME, 0, 0);
        view.asked(
            &Op::Add {
                url: "u".into(),
                title: "t".into(),
            },
            1_000,
        );
        assert_eq!(view.pending.map(|p| p.asked), Some(Asked::Start));
        view.state(&controlled_state(ME, &[ME]), Some("12"), ME, 1_200, 0);
        assert_eq!(lines(&view), [Control::Started]);
        assert_eq!(view.control[0].channel, "12");
        assert_eq!(view.pending, None);
        // The same when that is the first state heard in the channel.
        let mut view = View::default();
        view.asked(
            &Op::Add {
                url: "u".into(),
                title: "t".into(),
            },
            1_000,
        );
        view.state(&controlled_state(ME, &[ME]), Some("12"), ME, 1_200, 0);
        assert_eq!(lines(&view), [Control::Started]);
        // Someone else's session starting is not yours.
        assert_eq!(
            control_message(None, Some(&controlled(BEN, &[BEN, ME])), ME, None),
            None
        );
    }

    #[test]
    fn an_add_into_a_session_only_queues() {
        let mut view = hearing(BEN, &[BEN, ME]);
        view.asked(
            &Op::Add {
                url: "u".into(),
                title: "t".into(),
            },
            0,
        );
        assert_eq!(view.pending, None);
        view.asked(&Op::Pause(5), 0);
        assert_eq!(view.pending, None);
    }

    #[test]
    fn you_took_control() {
        let next = controlled(ME, &[BEN, ME]);
        let took = Control::Took { from: BEN };
        assert_eq!(
            change(&controlled(BEN, &[BEN, ME]), &next, Some(Asked::Take)),
            Some(took)
        );
        // Taking control joins the viewers too.
        assert_eq!(
            change(&controlled(BEN, &[BEN]), &next, Some(Asked::Take)),
            Some(took)
        );
        assert!(took.yours());
        assert_eq!(
            took.text(name),
            "You're in control. You took over from ben, so you can pause, skip and seek \
             for everyone."
        );
        let mut view = hearing(BEN, &[BEN]);
        view.asked(&Op::Take, 0);
        view.state(&controlled_state(ME, &[BEN, ME]), Some("12"), ME, 500, 0);
        assert_eq!(lines(&view), [Control::Took { from: BEN }]);
        assert_eq!(view.pending, None);
    }

    #[test]
    fn it_was_handed_to_you() {
        let control = change(
            &controlled(BEN, &[BEN, ME]),
            &controlled(ME, &[BEN, ME]),
            None,
        );
        assert_eq!(control, Some(Control::Handed { by: BEN }));
        assert!(control.unwrap().yours());
        assert_eq!(
            control.unwrap().text(name),
            "You're in control. ben handed over to you, so you can pause, skip and seek \
             for everyone."
        );
    }

    #[test]
    fn the_host_left() {
        let control = change(&controlled(BEN, &[BEN, ME]), &controlled(ME, &[ME]), None);
        assert_eq!(control, Some(Control::HostLeft { who: BEN }));
        assert!(control.unwrap().yours());
        assert_eq!(
            control.unwrap().text(name),
            "You're in control. ben left, so you can pause, skip and seek for everyone."
        );
    }

    #[test]
    fn you_handed_it_over() {
        let control = change(
            &controlled(ME, &[ME, BEN]),
            &controlled(BEN, &[ME, BEN]),
            Some(Asked::HandOver(BEN)),
        );
        assert_eq!(control, Some(Control::HandedTo { to: BEN }));
        assert!(!control.unwrap().yours());
        assert_eq!(control.unwrap().text(name), "You handed control to ben.");
        let mut view = hearing(ME, &[ME, BEN]);
        view.asked(&Op::HandOver(BEN), 0);
        view.state(&controlled_state(BEN, &[ME, BEN]), Some("12"), ME, 500, 0);
        assert_eq!(lines(&view), [Control::HandedTo { to: BEN }]);
        assert_eq!(view.pending, None);
    }

    #[test]
    fn someone_took_it_from_you() {
        let control = change(
            &controlled(ME, &[ME, CARA]),
            &controlled(CARA, &[ME, CARA]),
            None,
        );
        assert_eq!(control, Some(Control::TakenBy { who: CARA }));
        assert!(!control.unwrap().yours());
        assert_eq!(control.unwrap().text(name), "cara took control.");
        // Handing over to one person while another takes control.
        assert_eq!(
            change(
                &controlled(ME, &[ME, BEN, CARA]),
                &controlled(CARA, &[ME, BEN, CARA]),
                Some(Asked::HandOver(BEN)),
            ),
            Some(Control::TakenBy { who: CARA })
        );
    }

    #[test]
    fn it_moved_between_others() {
        let control = change(
            &controlled(BEN, &[BEN, CARA, ME]),
            &controlled(CARA, &[CARA, ME]),
            None,
        );
        assert_eq!(control, Some(Control::Moved { to: CARA }));
        assert!(!control.unwrap().yours());
        assert_eq!(control.unwrap().text(name), "cara is in control now.");
    }

    #[test]
    fn nothing_is_said_when_you_join() {
        // Ben leaves as this device joins: cara is in control.
        assert_eq!(
            change(
                &controlled(BEN, &[BEN, CARA]),
                &controlled(CARA, &[CARA, ME]),
                None
            ),
            None
        );
        let mut view = hearing(BEN, &[BEN, CARA]);
        view.state(&controlled_state(CARA, &[CARA, ME]), Some("12"), ME, 0, 0);
        assert!(view.control.is_empty());
    }

    #[test]
    fn nothing_is_said_on_the_first_state_after_connecting() {
        // Connecting, or reconnecting (a new view), into a change.
        let mut view = View::default();
        view.asked(&Op::Take, 0);
        view.state(&controlled_state(ME, &[BEN, ME]), Some("12"), ME, 0, 0);
        assert!(view.control.is_empty());
        assert!(view.heard);
        // After leaving the voice channel.
        let mut view = hearing(BEN, &[BEN, ME]);
        view.left();
        assert!(!view.heard);
        view.state(&controlled_state(ME, &[BEN, ME]), Some("12"), ME, 0, 0);
        assert!(view.control.is_empty());
        // Another channel's session, heard before the join's answer.
        let mut view = hearing(BEN, &[BEN, ME]);
        view.state(
            &json!({"event":"watch.state","channelId":"13","session":{
                "controllerId":ME,"viewers":[BEN, ME]}}),
            Some("13"),
            ME,
            0,
            0,
        );
        assert!(view.control.is_empty());
    }

    #[test]
    fn a_refused_hand_over_is_not_credited_later() {
        let mut view = hearing(ME, &[ME, BEN]);
        let op = Op::HandOver(BEN);
        view.asked(&op, 0);
        // Another request's refusal leaves it waiting.
        view.unasked(&Op::Take);
        view.unasked(&Op::HandOver(CARA));
        assert!(view.pending.is_some());
        view.unasked(&op);
        assert_eq!(view.pending, None);
        // Ben then takes control himself.
        view.state(&controlled_state(BEN, &[ME, BEN]), Some("12"), ME, 1_000, 0);
        assert_eq!(lines(&view), [Control::TakenBy { who: BEN }]);
        assert_eq!(view.control[0].control.text(name), "ben took control.");
    }

    #[test]
    fn a_refused_take_or_start_is_not_credited_later() {
        let mut view = hearing(BEN, &[BEN, ME]);
        view.asked(&Op::Take, 0);
        view.unasked(&Op::Take);
        view.state(&controlled_state(ME, &[BEN, ME]), Some("12"), ME, 1_000, 0);
        assert_eq!(lines(&view), [Control::Handed { by: BEN }]);
        let mut view = View::default();
        view.state(&ended(), Some("12"), ME, 0, 0);
        let add = Op::Add {
            url: "u".into(),
            title: "t".into(),
        };
        view.asked(&add, 0);
        view.unasked(&add);
        assert_eq!(view.pending, None);
    }

    #[test]
    fn nothing_is_said_when_the_controller_stays() {
        assert_eq!(
            change(
                &controlled(BEN, &[BEN, ME]),
                &controlled(BEN, &[BEN, ME, CARA]),
                None
            ),
            None
        );
        let mut view = hearing(ME, &[ME, BEN]);
        view.asked(&Op::HandOver(BEN), 0);
        view.state(&controlled_state(ME, &[ME, BEN]), Some("12"), ME, 500, 0);
        assert!(view.control.is_empty());
        // Still waiting: the change may come in a later state.
        assert!(view.pending.is_some());
    }

    #[test]
    fn nothing_is_said_when_you_arent_watching() {
        // Not a viewer before or after.
        assert_eq!(
            change(
                &controlled(BEN, &[BEN, CARA]),
                &controlled(CARA, &[CARA]),
                None
            ),
            None
        );
        // Leaving: control passes on without you.
        assert_eq!(
            change(&controlled(ME, &[ME, BEN]), &controlled(BEN, &[BEN]), None),
            None
        );
        // The session ended.
        assert_eq!(
            control_message(Some(&controlled(BEN, &[BEN, ME])), None, ME, None),
            None
        );
    }

    #[test]
    fn a_stale_request_is_not_credited() {
        let mut view = hearing(ME, &[ME, BEN]);
        view.asked(&Op::HandOver(BEN), 0);
        // The server took it as a no-op; ben takes control 11 s later.
        view.state(
            &controlled_state(BEN, &[ME, BEN]),
            Some("12"),
            ME,
            11_000,
            0,
        );
        assert_eq!(lines(&view), [Control::TakenBy { who: BEN }]);
        assert_eq!(view.pending, None);
    }

    #[test]
    fn your_lines_go_when_you_stop_being_in_control() {
        let mut view = hearing(BEN, &[BEN, ME, CARA]);
        view.asked(&Op::Take, 0);
        view.state(
            &controlled_state(ME, &[BEN, ME, CARA]),
            Some("12"),
            ME,
            0,
            0,
        );
        view.state(
            &controlled_state(CARA, &[BEN, ME, CARA]),
            Some("12"),
            ME,
            0,
            0,
        );
        assert_eq!(lines(&view), [Control::TakenBy { who: CARA }]);
        // Given back, then the session ends.
        view.state(
            &controlled_state(ME, &[BEN, ME, CARA]),
            Some("12"),
            ME,
            0,
            0,
        );
        assert_eq!(
            lines(&view),
            [Control::TakenBy { who: CARA }, Control::Handed { by: CARA }]
        );
        view.state(&ended(), Some("12"), ME, 0, 0);
        assert_eq!(lines(&view), [Control::TakenBy { who: CARA }]);
        // And when you leave the voice channel.
        let mut view = hearing(BEN, &[BEN, ME]);
        view.state(&controlled_state(ME, &[ME]), Some("12"), ME, 0, 0);
        assert_eq!(lines(&view), [Control::HostLeft { who: BEN }]);
        view.left();
        assert!(view.control.is_empty());
    }

    #[test]
    fn control_lines_are_numbered_and_few() {
        let mut view = hearing(BEN, &[BEN, CARA, ME]);
        for n in 0..6 {
            let controller = if n % 2 == 0 { CARA } else { BEN };
            view.state(
                &controlled_state(controller, &[BEN, CARA, ME]),
                Some("12"),
                ME,
                0,
                0,
            );
        }
        assert_eq!(view.control.len(), CONTROL_LINES);
        assert_eq!(view.controls, 6);
        assert_eq!(view.control.last().unwrap().serial, 6);
        assert_eq!(view.control[0].serial, 3);
    }

    /// Reads real titles; run with `--ignored` where the network allows.
    #[tokio::test]
    #[ignore = "reaches YouTube and SoundCloud"]
    async fn titles_come_from_oembed() {
        let yt = parse("https://youtu.be/M7lc1UVf-VE").unwrap();
        let sc = parse("https://soundcloud.com/forss/flickermood").unwrap();
        let (yt, sc) = (title(&yt).await, title(&sc).await);
        println!("{yt:?} {sc:?}");
        assert!(yt.is_some() && sc.is_some());
    }
}
