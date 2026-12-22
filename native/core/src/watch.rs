//! Watch together: a voice channel plays a YouTube or SoundCloud link in
//! step. The server keeps the queue, who is in control and where playback
//! is (docs/native/watch-together-protocol.md); each app plays the item in
//! the provider's own embedded player.

use serde::Deserialize;
use serde_json::{Value, json};

/// Where titles are read from (`account::oembed`).
pub(crate) const OEMBED_HOSTS: [&str; 2] = ["www.youtube.com", "soundcloud.com"];

/// A link Watch together can play, in the form the server keeps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub provider: Provider,
    /// YouTube's video id, or SoundCloud's `user/track` path.
    pub media_id: String,
    /// The canonical link.
    pub url: String,
}

/// A site Watch together plays from. Another platform is another variant,
/// with its parsing, its title source and its player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    YouTube,
    SoundCloud,
}

impl Provider {
    pub const ALL: [Provider; 2] = [Provider::YouTube, Provider::SoundCloud];

    /// The protocol's name for it.
    pub fn key(self) -> &'static str {
        match self {
            Provider::YouTube => "youtube",
            Provider::SoundCloud => "soundcloud",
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
        }
    }

    /// The link as this provider's, if it is one.
    fn parse(self, host: &str, path: &str, query: &str) -> Option<Media> {
        match self {
            Provider::YouTube => youtube(host, path, query),
            Provider::SoundCloud => soundcloud(host, path),
        }
    }

    /// Where its oEmbed answer, with the title, is: host and path.
    fn oembed(self, media: &Media) -> (&'static str, String) {
        let url = percent_encode(&media.url);
        match self {
            Provider::YouTube => (OEMBED_HOSTS[0], format!("/oembed?format=json&url={url}")),
            Provider::SoundCloud => (OEMBED_HOSTS[1], format!("/oembed?format=json&url={url}")),
        }
    }
}

/// The playable link in `text`, if it is one: the same forms the server
/// accepts, so a refusal can be told before asking.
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
    let (host, path) = media.provider.oembed(media);
    let answer = crate::account::oembed(host, &path).await.ok()?;
    clean_title(answer["title"].as_str()?)
}

/// The provider's whole oEmbed answer for `media` (a link preview's title,
/// author and picture), or `None` if it couldn't be read.
#[cfg_attr(test, allow(dead_code))]
pub(crate) async fn oembed(media: &Media) -> Option<Value> {
    let (host, path) = media.provider.oembed(media);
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
    pub fn provider(&self) -> Option<Provider> {
        Provider::from_key(&self.provider)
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
    /// Where playback is at `server_ms` on the server's clock.
    pub fn position_at(&self, server_ms: i64) -> u64 {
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
    /// The server's clock minus this device's, in ms.
    pub offset_ms: i64,
    /// The latest chat notices, oldest first.
    pub notices: Vec<Notice>,
    pub refusal: Option<Refusal>,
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
    /// at `local_ms`. Others' channels are ignored.
    pub(crate) fn state(&mut self, event: &Value, voice_channel: Option<&str>, local_ms: i64) {
        let channel = event["channelId"].as_str();
        if channel.is_none() || channel != voice_channel {
            return;
        }
        if let Some(now) = event["nowMs"].as_i64() {
            self.offset_ms = now - local_ms;
        }
        self.channel = channel.map(str::to_owned);
        self.session = serde_json::from_value(event["session"].clone()).ok();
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
    }

    pub(crate) fn refused(&mut self, words: String) {
        let serial = self.refusal.as_ref().map_or(1, |r| r.serial + 1);
        self.refusal = Some(Refusal { serial, words });
    }
}

/// How many chat notices are kept.
const NOTICES: usize = 20;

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

    /// Words for the server's refusal of this request; `name` gives a
    /// member's display name.
    pub fn refusal(&self, reply: &Value, name: impl Fn(u64) -> Option<String>) -> String {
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
                "That link can't be played. Use a YouTube or SoundCloud link, \
                 and at most 50 in the queue."
                    .into()
            }
            (Op::HandOver(_), "invalid") => "They aren't watching any more.".into(),
            (_, "rate_limited" | "slow_down") => "Too fast. Try again in a moment.".into(),
            (Op::Stop, "not_found") => "Nothing is playing in Watch together.".into(),
            (_, "not_found") => "Join a voice channel to watch together.".into(),
            _ => "The server refused that.".into(),
        }
    }
}

/// The server feature that lets the person in control end a session for
/// everyone ([`Op::Stop`]).
pub const STOP: &str = "watch.stop";

/// How far a player may drift from the shared position before it jumps.
pub const DRIFT_MS: u64 = 1_500;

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
        view.state(&state(true), Some("12"), 10_000);
        assert_eq!(view.offset_ms, 500);
        assert_eq!(view.position_now(10_000), Some(60_500));
        assert_eq!(view.position_now(12_000), Some(62_500));
        assert!(view.controller(42) && !view.controller(7));
        view.state(&state(false), Some("12"), 20_000);
        assert_eq!(view.position_now(30_000), Some(60_000));
        // Another channel's state is not this device's.
        view.state(
            &json!({"event":"watch.state","channelId":"13","session":null}),
            Some("12"),
            0,
        );
        assert!(view.session.is_some());
        view.state(
            &json!({"event":"watch.state","channelId":"12","session":null}),
            Some("12"),
            0,
        );
        assert_eq!(view.position_now(0), None);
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
                name
            ),
            "Sam is in control of Watch together."
        );
        assert_eq!(
            add.refusal(&json!({"ok":false,"error":"forbidden"}), name),
            "You can't start Watch together in this channel."
        );
        assert!(
            add.refusal(&json!({"error":"invalid"}), name)
                .starts_with("That link")
        );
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
