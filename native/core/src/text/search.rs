//! Searching a server's text, as 1.0.0's `search.ts` did. The server cannot
//! read sealed messages, so this pages backwards through every channel and
//! thread the person can view, opens each message here and matches it
//! locally, newest first as results come. Opened text stays in memory only.
use super::{Content, Fail, Result, Shared, Threads, page};
use crate::{command::ArgumentValue, mentions::Mentions};
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};

/// What `has:` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Has {
    Image,
    Video,
    Sound,
    File,
    Link,
}

/// A search box's text read into words and filters.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    /// Words the text must all contain, lower-cased.
    pub words: Vec<String>,
    /// Author names, lower-cased, without `@`.
    pub from: Vec<String>,
    /// Channel or thread names, lower-cased, without `#`.
    pub within: Vec<String>,
    pub has: Vec<Has>,
    /// Names mentioned, lower-cased (also `everyone` and `here`).
    pub mentions: Vec<String>,
    /// Only messages before the start of that local day (ms).
    pub before: Option<u64>,
    /// Only messages from the start of the next local day (ms).
    pub after: Option<u64>,
    pub pinned: bool,
    /// What could not be understood, in words for people.
    pub errors: Vec<String>,
}

const FILTERS: [&str; 7] = ["from", "in", "has", "mentions", "before", "after", "pinned"];
/// The most results listed; the search stops once it has more.
pub const MAX_RESULTS: usize = 250;
/// The longest search text read.
const MAX_INPUT: usize = 500;
/// Messages asked for per page (the most a history page may hold here).
const PAGE: u64 = 50;
/// The most channels and threads looked in.
const MAX_SOURCES: usize = 500;

/// A day in ms, as 1.0.0 counts it (`DAY_MS`): `yesterday` and the end of
/// an `after:` day are 24 hours from a midnight, even across a clock change.
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// The start of a day given as `2026-12-01`, `today` or `yesterday`, in
/// the local time zone, in ms; None when it is not one. `yesterday` is 24
/// hours before today's start (`parseDay`).
pub fn parse_day(value: &str, now: &jiff::Zoned) -> Option<u64> {
    let today = now.date();
    let start = |day: jiff::civil::Date| {
        let zoned = day.to_zoned(now.time_zone().clone()).ok()?;
        u64::try_from(zoned.timestamp().as_millisecond()).ok()
    };
    let day = match value.to_ascii_lowercase().as_str() {
        "today" => today,
        "yesterday" => return start(today)?.checked_sub(DAY_MS),
        _ => {
            let mut parts = value.split('-');
            let (y, m, d) = (parts.next()?, parts.next()?, parts.next()?);
            if parts.next().is_some()
                || y.len() != 4
                || !(1..=2).contains(&m.len())
                || !(1..=2).contains(&d.len())
                || ![y, m, d]
                    .iter()
                    .all(|p| p.bytes().all(|b| b.is_ascii_digit()))
            {
                return None;
            }
            jiff::civil::Date::new(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?).ok()?
        }
    };
    start(day)
}

fn has_kind(value: &str) -> Option<Has> {
    Some(match value {
        "image" | "images" => Has::Image,
        "video" | "videos" => Has::Video,
        "sound" | "audio" => Has::Sound,
        "file" | "files" => Has::File,
        "link" | "links" => Has::Link,
        _ => return None,
    })
}

/// The pieces of a search text: `key:value`, `key:"two words"`, `"a
/// phrase"` or a word, read as 1.0.0's pattern did.
fn tokens(input: &str) -> Vec<(Option<String>, String, String)> {
    let chars: Vec<char> = input.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let quoted = |from: usize| {
        let mut j = from;
        while j < chars.len() && chars[j] != '"' {
            j += 1;
        }
        let inside: String = chars[from..j].iter().collect();
        (inside, if j < chars.len() { j + 1 } else { j })
    };
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        let start = i;
        let mut k = i;
        while k < chars.len() && chars[k].is_ascii_alphabetic() {
            k += 1;
        }
        if k > i && chars.get(k) == Some(&':') {
            let key: String = chars[i..k].iter().collect();
            let (value, end) = if chars.get(k + 1) == Some(&'"') {
                quoted(k + 2)
            } else {
                let mut j = k + 1;
                while j < chars.len() && !chars[j].is_whitespace() {
                    j += 1;
                }
                (chars[k + 1..j].iter().collect(), j)
            };
            let raw = chars[start..end].iter().collect();
            out.push((Some(key), value, raw));
            i = end;
        } else if chars[i] == '"' {
            let (inside, end) = quoted(i + 1);
            out.push((None, inside, String::new()));
            i = end;
        } else {
            let mut j = i;
            while j < chars.len() && !chars[j].is_whitespace() {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            out.push((None, word, String::new()));
            i = j;
        }
    }
    out
}

/// Read a search box's text. Unknown `key:value` pairs are searched as words.
pub fn parse(input: &str, now: &jiff::Zoned) -> Query {
    let mut query = Query::default();
    let input: String = input.chars().take(MAX_INPUT).collect();
    for (key, value, raw) in tokens(&input) {
        let key = key.map(|k| k.to_ascii_lowercase());
        if let Some(key) = key.as_deref().filter(|k| FILTERS.contains(k)) {
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            let bare = value
                .strip_prefix(['@', '#'])
                .unwrap_or(value)
                .to_lowercase();
            match key {
                "from" => query.from.push(bare),
                "in" => query.within.push(bare),
                "mentions" => query.mentions.push(bare),
                "has" => match has_kind(&bare) {
                    Some(kind) => query.has.push(kind),
                    None => query.errors.push(format!(
                        "has: takes image, video, sound, file or link, not \"{value}\"."
                    )),
                },
                "before" | "after" => match parse_day(value, now) {
                    None => query.errors.push(format!(
                        "{key}: takes a date like 2026-12-01, not \"{value}\"."
                    )),
                    Some(day) if key == "before" => query.before = Some(day),
                    // From 24 hours after that day's start (`day + DAY_MS`).
                    Some(day) => query.after = day.checked_add(DAY_MS),
                },
                _ => match bare.as_str() {
                    "true" | "yes" => query.pinned = true,
                    "false" | "no" => {}
                    _ => query
                        .errors
                        .push(format!("pinned: takes true or false, not \"{value}\".")),
                },
            }
            continue;
        }
        let text = if key.is_some() { raw } else { value };
        let text = text.trim().to_lowercase();
        if !text.is_empty() {
            query.words.push(text);
        }
    }
    query
}

impl Query {
    /// Whether it asks for anything at all.
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.from.is_empty()
            && self.within.is_empty()
            && self.has.is_empty()
            && self.mentions.is_empty()
            && self.before.is_none()
            && self.after.is_none()
            && !self.pinned
    }
}

/// A message as search sees it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Item {
    /// The opened text, mentions as names; empty when unreadable.
    pub body: String,
    pub readable: bool,
    /// What the author is called here, and their account name.
    pub author: Vec<String>,
    pub channel: String,
    pub thread: Option<String>,
    /// `image`, `audio` or `video` for each attachment.
    pub kinds: Vec<&'static str>,
    pub created_at: u64,
    pub pinned: bool,
    pub mentioned: Vec<String>,
}

fn has_link(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    ["http://", "https://"].iter().any(|scheme| {
        lower.match_indices(scheme).any(|(at, _)| {
            let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
            let before_ok = lower[..at].chars().next_back().is_none_or(|c| !word(c));
            let after = &lower[at + scheme.len()..];
            before_ok && after.chars().next().is_some_and(|c| !c.is_whitespace())
        })
    })
}

/// Whether a message matches every part of the query.
pub(crate) fn matches(query: &Query, item: &Item) -> bool {
    if query.is_empty() {
        return false;
    }
    let body = item.body.to_lowercase();
    if !query.words.is_empty()
        && (!item.readable || !query.words.iter().all(|w| body.contains(w.as_str())))
    {
        return false;
    }
    let from = |name: &String| query.from.contains(&name.to_lowercase());
    if !query.from.is_empty() && !item.author.iter().any(from) {
        return false;
    }
    if !query.within.is_empty() {
        let channel = item.channel.to_lowercase();
        let thread = item.thread.as_ref().map(|t| t.to_lowercase());
        if !query
            .within
            .iter()
            .any(|name| *name == channel || thread.as_ref() == Some(name))
        {
            return false;
        }
    }
    for kind in &query.has {
        let ok = match kind {
            Has::Link => item.readable && has_link(&item.body),
            Has::File => !item.kinds.is_empty(),
            Has::Image => item.kinds.contains(&"image"),
            Has::Video => item.kinds.contains(&"video"),
            Has::Sound => item.kinds.contains(&"audio"),
        };
        if !ok {
            return false;
        }
    }
    if !query.mentions.iter().all(|n| item.mentioned.contains(n)) {
        return false;
    }
    if query.before.is_some_and(|b| item.created_at >= b)
        || query.after.is_some_and(|a| item.created_at < a)
        || (query.pinned && !item.pinned)
    {
        return false;
    }
    true
}

/// A piece of a long text around its first match, and where the words are
/// in it as byte ranges, sorted and merged.
pub fn snippet(text: &str, words: &[String], width: usize) -> (String, Vec<(usize, usize)>) {
    let flat: Vec<char> = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .collect();
    let lower: Vec<char> = flat
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for word in words {
        let w: Vec<char> = word
            .chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect();
        if w.is_empty() || w.len() > lower.len() {
            continue;
        }
        let mut at = 0;
        while at + w.len() <= lower.len() {
            if lower[at..at + w.len()] == w[..] {
                ranges.push((at, at + w.len()));
                at += w.len();
            } else {
                at += 1;
            }
        }
    }
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (from, to) in ranges {
        match merged.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    let (piece, shown): (Vec<char>, Vec<(usize, usize)>) = if flat.len() <= width {
        (flat, merged)
    } else {
        let first = merged.first().map_or(0, |r| r.0);
        let start = first.saturating_sub(width / 3);
        let end = flat.len().min(start + width);
        let start = end.saturating_sub(width);
        let lead = usize::from(start > 0);
        let mut piece = Vec::with_capacity(width + 2);
        if lead == 1 {
            piece.push('…');
        }
        piece.extend_from_slice(&flat[start..end]);
        if end < flat.len() {
            piece.push('…');
        }
        let shown = merged
            .into_iter()
            .filter(|(from, to)| *to > start && *from < end)
            .map(|(from, to)| (from.max(start) - start + lead, to.min(end) - start + lead))
            .collect();
        (piece, shown)
    };
    // Character positions to byte offsets in the piece.
    let mut offsets = Vec::with_capacity(piece.len() + 1);
    let mut at = 0;
    for c in &piece {
        offsets.push(at);
        at += c.len_utf8();
    }
    offsets.push(at);
    let text: String = piece.into_iter().collect();
    let ranges = shown
        .into_iter()
        .map(|(from, to)| (offsets[from], offsets[to]))
        .collect();
    (text, ranges)
}

/// Mentions read as names, as the chat shows them.
pub(crate) fn names(
    body: &str,
    users: &HashMap<u64, String>,
    roles: &HashMap<String, String>,
) -> String {
    named(body, users, roles)
}

fn named(body: &str, users: &HashMap<u64, String>, roles: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(at) = rest.find("<@") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let token = after.split_once('>').map(|(t, _)| t);
        let name = token.and_then(|t| match t.strip_prefix('&') {
            Some(role) if (1..=64).contains(&role.len()) => {
                Some(roles.get(role).map_or("unknown", String::as_str))
            }
            None => crate::mentions::user_id(t)
                .map(|id| users.get(&id).map_or("unknown", String::as_str)),
            _ => None,
        });
        match (name, token) {
            (Some(name), Some(token)) => {
                out.push('@');
                out.push_str(name);
                rest = &after[token.len() + 1..];
            }
            _ => {
                out.push_str("<@");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

fn mentioned(
    body: &str,
    users: &HashMap<u64, String>,
    roles: &HashMap<String, String>,
) -> Vec<String> {
    let Some(said) = Mentions::extract(body) else {
        return Vec::new();
    };
    let mut names: Vec<String> = said
        .users
        .iter()
        .filter_map(|id| users.get(id).map(|n| n.to_lowercase()))
        .chain(
            said.roles
                .iter()
                .filter_map(|id| roles.get(id).map(|n| n.to_lowercase())),
        )
        .collect();
    if said.everyone {
        names.push("everyone".into());
    }
    if said.here {
        names.push("here".into());
    }
    names
}

/// One message that matched.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub id: u64,
    /// The channel or thread it is in.
    pub channel_id: String,
    /// The channel's name; for a thread, its channel's.
    pub channel_name: String,
    /// For a message in a thread: the thread's id, name and channel.
    pub thread: Option<(String, String, String)>,
    /// The account name, or what a webhook called itself.
    pub author: String,
    pub author_id: u64,
    pub kind: super::AuthorKind,
    pub author_avatar: Option<String>,
    pub created_at: u64,
    pub pinned: bool,
    /// The text around the match, and where the words are in it (bytes).
    pub snippet: String,
    pub ranges: Vec<(usize, usize)>,
    pub readable: bool,
    pub attachments: usize,
}

/// A search's progress and results, in `TextView::search`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// What was searched for, as typed.
    pub query: String,
    pub running: bool,
    /// Newest first, at most `MAX_RESULTS`.
    pub results: Vec<Hit>,
    /// Messages looked at, and channels (and threads) looked in.
    pub searched: usize,
    pub channels: usize,
    /// Every channel was searched to its start.
    pub done: bool,
    /// Stopped by the person before the end.
    pub stopped: bool,
    /// Why the query cannot run, or what failed.
    pub error: Option<String>,
    /// More matched than are listed.
    pub capped: bool,
}

/// What a search looks in, from the session's view.
pub struct Scope {
    /// The text and voice channels this person can view, with names.
    pub channels: Vec<(String, String)>,
    /// Names for `<@id>` and `<@&role>`.
    pub users: HashMap<u64, String>,
    /// Account names of the people who go by a nickname, so `from:` and
    /// `mentions:` find them by either.
    pub accounts: HashMap<u64, String>,
    pub roles: HashMap<String, String>,
}

struct Source {
    id: String,
    channel_name: String,
    thread: Option<(String, String, String)>,
    before: Option<u64>,
    oldest: u64,
    done: bool,
}

/// What a message says, to look for mentions in (None when it can't be read),
/// and as it is searched and shown. A command says what its record says.
pub(super) fn said(line: &super::Message, scope: &Scope) -> (Option<String>, String) {
    let raw = match (&line.content, &line.command) {
        // Only text can mention someone in a command.
        (Content::Text { .. }, Some(command)) => {
            let texts = command.args.iter().filter_map(|a| match &a.value {
                ArgumentValue::String(text) => Some(text.as_str()),
                _ => None,
            });
            Some(texts.collect::<Vec<_>>().join("\n"))
        }
        (Content::Text { body, .. } | Content::Unencrypted(body), _) => Some(body.clone()),
        _ => None,
    };
    let channel = |id: &str| {
        let found = scope.channels.iter().find(|(i, _)| i == id);
        found.map(|(_, name)| name.clone())
    };
    // Of a message with embeds alone, the first one's headline is all that is
    // searched for now.
    let plain = line.plain_naming(channel).unwrap_or_default();
    (raw, named(&plain, &scope.users, &scope.roles))
}

impl Shared {
    fn search_live(&self, run: u64) -> bool {
        self.lock().search_run == run
    }

    fn search_set(self: &Arc<Self>, run: u64, change: impl FnOnce(&mut Status)) {
        let mut state = self.lock();
        if state.search_run != run {
            return;
        }
        let mut status = (*state.search).clone();
        change(&mut status);
        state.search = Arc::new(status);
        drop(state);
        self.publish();
    }

    /// Stop a running search; what it found stays listed.
    pub(super) fn search_stop(self: &Arc<Self>) {
        let mut state = self.lock();
        if !state.search.running {
            return;
        }
        state.search_run += 1;
        let mut status = (*state.search).clone();
        status.running = false;
        status.stopped = true;
        state.search = Arc::new(status);
        drop(state);
        self.publish();
    }

    /// Forget every result.
    pub(super) fn search_clear(self: &Arc<Self>) {
        let mut state = self.lock();
        state.search_run += 1;
        state.search = Default::default();
        drop(state);
        self.publish();
    }

    /// Search for `input`, replacing any search running.
    pub(super) async fn search(self: Arc<Self>, input: String, scope: Scope, run: u64) {
        let now = jiff::Zoned::now().with_time_zone(crate::local_time::system_zone());
        let query = parse(&input, &now);
        let error = query.errors.first().cloned().or_else(|| {
            query
                .is_empty()
                .then(|| "Type something to search for, or a filter such as from:name.".to_owned())
        });
        self.search_set(run, |s| {
            *s = Status {
                query: input.clone(),
                running: error.is_none(),
                error: error.clone(),
                ..Default::default()
            }
        });
        if error.is_some() {
            return;
        }
        if let Err(Fail(e)) = self.search_run_inner(&query, &scope, run).await {
            self.search_set(run, |s| {
                s.running = false;
                s.error = Some(e.message);
            });
        }
    }

    async fn search_run_inner(
        self: &Arc<Self>,
        query: &Query,
        scope: &Scope,
        run: u64,
    ) -> Result<()> {
        let wanted = |names: &[&str]| {
            query.within.is_empty()
                || names
                    .iter()
                    .any(|n| query.within.contains(&n.to_lowercase()))
        };
        let mut sources = Vec::new();
        for (id, name) in &scope.channels {
            if sources.len() >= MAX_SOURCES {
                break;
            }
            if wanted(&[name]) {
                sources.push(Source {
                    id: id.clone(),
                    channel_name: name.clone(),
                    thread: None,
                    before: None,
                    oldest: u64::MAX,
                    done: false,
                });
            }
            for archived in [false, true] {
                let list = self
                    .threads(id, Threads::List(archived), archived)
                    .await
                    .unwrap_or_default();
                if !self.search_live(run) {
                    return Ok(());
                }
                for thread in list {
                    if wanted(&[name, &thread.name]) && sources.len() < MAX_SOURCES {
                        sources.push(Source {
                            id: thread.id.clone(),
                            channel_name: name.clone(),
                            thread: Some((thread.id, thread.name, id.clone())),
                            before: None,
                            oldest: u64::MAX,
                            done: false,
                        });
                    }
                }
            }
        }
        let mut results: Vec<Hit> = Vec::new();
        let mut searched = 0;
        let mut visited = std::collections::HashSet::new();
        while let Some(next) = sources
            .iter_mut()
            .filter(|s| !s.done)
            .max_by_key(|s| s.oldest)
        {
            if visited.insert(next.id.clone()) {
                let _ = self.sync(&next.id, false).await;
                if !self.search_live(run) {
                    return Ok(());
                }
            }
            let mut ask = json!({"op":"text.history","channelId":next.id,"limit":PAGE});
            if let Some(before) = next.before {
                ask["before"] = json!(before);
            }
            let reply = self.ask_history(ask).await?;
            if !self.search_live(run) {
                return Ok(());
            }
            if reply["ok"] != true {
                // A channel this person may no longer read is skipped.
                next.done = true;
                continue;
            }
            let (items, cursor) = page(&reply, &next.id, next.before)?;
            for (_, message) in &items {
                if message["deleted"] == true {
                    continue;
                }
                let (line, _) = self.render(&next.id, message, false);
                let (raw, body) = said(&line, scope);
                let readable = raw.is_some();
                let item = Item {
                    // What the chat shows: no markers, spoilers hidden,
                    // mentions as names.
                    body,
                    readable,
                    author: [
                        Some(&line.author),
                        line.shown_name.as_ref(),
                        scope.users.get(&line.author_id),
                    ]
                    .into_iter()
                    .flatten()
                    .cloned()
                    .collect(),
                    channel: next.channel_name.clone(),
                    thread: next.thread.as_ref().map(|t| t.1.clone()),
                    kinds: line
                        .attachments
                        .iter()
                        .map(|a| match a.kind {
                            super::MediaKind::Image => "image",
                            super::MediaKind::Audio => "audio",
                            super::MediaKind::Video => "video",
                        })
                        .collect(),
                    created_at: line.created_at,
                    pinned: line.pinned,
                    // A webhook mentions nobody, whatever its text says.
                    mentioned: if let Some(raw) =
                        raw.filter(|_| line.kind != super::AuthorKind::Webhook)
                    {
                        let mut names = mentioned(&raw, &scope.users, &scope.roles);
                        names.extend(mentioned(&raw, &scope.accounts, &HashMap::new()));
                        names
                    } else {
                        Vec::new()
                    },
                };
                if matches(query, &item) {
                    let (snippet, ranges) = snippet(&item.body, &query.words, 160);
                    results.push(Hit {
                        id: line.id,
                        channel_id: next.id.clone(),
                        channel_name: next.channel_name.clone(),
                        thread: next.thread.clone(),
                        author: match line.shown_name {
                            Some(name) => name,
                            None => crate::community::display(&Value::String(line.author), 64),
                        },
                        author_id: line.author_id,
                        kind: line.kind,
                        author_avatar: line.author_avatar,
                        created_at: line.created_at,
                        pinned: line.pinned,
                        snippet,
                        ranges,
                        readable,
                        attachments: item.kinds.len(),
                    });
                }
            }
            searched += items.len();
            let first = items
                .first()
                .map(|(id, m)| (*id, m["createdAt"].as_u64().unwrap_or(0)));
            next.before = first.map(|f| f.0).or(next.before);
            next.oldest = first.map_or(0, |f| f.1);
            next.done = cursor.is_none()
                || items.is_empty()
                || query.after.is_some_and(|after| next.oldest < after);
            results.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
            let capped = results.len() > MAX_RESULTS;
            let listed = results.iter().take(MAX_RESULTS).cloned().collect();
            let channels = visited.len();
            self.search_set(run, |s| {
                s.results = listed;
                s.searched = searched;
                s.channels = channels;
                s.capped = capped;
            });
            if capped {
                break;
            }
        }
        self.search_set(run, |s| {
            s.running = false;
            s.done = !s.capped;
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_24_hours_across_a_clock_change() {
        // Sydney's clocks went forward at 2am on 2026-10-04: that day was
        // 23 hours long, and 1.0.0 still counts 24 from a midnight.
        let now: jiff::Zoned = "2026-10-05T12:00:00+11:00[Australia/Sydney]"
            .parse()
            .unwrap();
        let ms = |s: &str| {
            u64::try_from(
                s.parse::<jiff::Zoned>()
                    .unwrap()
                    .timestamp()
                    .as_millisecond(),
            )
            .unwrap()
        };
        let today = ms("2026-10-05T00:00:00+11:00[Australia/Sydney]");
        assert_eq!(parse_day("today", &now), Some(today));
        assert_eq!(parse_day("yesterday", &now), Some(today - DAY_MS));
        assert_eq!(
            ms("2026-10-04T00:00:00+10:00[Australia/Sydney]"),
            today - 23 * 60 * 60 * 1000
        );
        let q = parse("after:2026-10-04", &now);
        assert_eq!(
            q.after,
            Some(ms("2026-10-04T00:00:00+10:00[Australia/Sydney]") + DAY_MS)
        );
    }

    fn now() -> jiff::Zoned {
        "2026-12-16T15:00:00+10:00[Australia/Brisbane]"
            .parse()
            .unwrap()
    }

    #[test]
    fn queries_read_filters_words_and_mistakes() {
        let q = parse(
            r#"hello From:@Sam in:#general has:images mentions:@Alex "two words" pinned:yes before:2026-12-01 after:yesterday odd:thing"#,
            &now(),
        );
        assert_eq!(q.words, ["hello", "two words", "odd:thing"]);
        assert_eq!(q.from, ["sam"]);
        assert_eq!(q.within, ["general"]);
        assert_eq!(q.has, [Has::Image]);
        assert_eq!(q.mentions, ["alex"]);
        assert!(q.pinned);
        let day = |s: &str| {
            u64::try_from(
                s.parse::<jiff::Zoned>()
                    .unwrap()
                    .timestamp()
                    .as_millisecond(),
            )
            .unwrap()
        };
        assert_eq!(
            q.before,
            Some(day("2026-12-01T00:00:00+10:00[Australia/Brisbane]"))
        );
        // after:yesterday is from the start of today.
        assert_eq!(
            q.after,
            Some(day("2026-12-16T00:00:00+10:00[Australia/Brisbane]"))
        );
        assert!(q.errors.is_empty());
        let bad = parse("has:pdf before:2026-02-30 pinned:maybe from:", &now());
        assert_eq!(bad.errors.len(), 3);
        assert!(bad.errors[0].starts_with("has: takes"));
        assert!(bad.from.is_empty());
        assert!(parse("   ", &now()).is_empty());
        assert!(parse("from:", &now()).is_empty());
        assert_eq!(parse(r#"in:"two words""#, &now()).within, ["two words"]);
        assert_eq!(
            parse(r#""unterminated phrase"#, &now()).words,
            ["unterminated phrase"]
        );
        // Overlong input is cut, never rejected.
        assert_eq!(parse(&"a ".repeat(5000), &now()).words.len(), 250);
    }

    #[test]
    fn messages_match_every_part() {
        let item = Item {
            body: "See https://invid.au for the PLAN @Alex".into(),
            readable: true,
            author: vec!["Sam".into(), "Captain".into()],
            channel: "general".into(),
            thread: Some("Ideas".into()),
            kinds: vec!["image"],
            created_at: 1_000,
            pinned: true,
            mentioned: vec!["alex".into()],
        };
        let q = |s: &str| parse(s, &now());
        assert!(matches(&q("plan"), &item));
        assert!(matches(
            &q("from:sam in:ideas has:link has:image has:file mentions:alex pinned:true"),
            &item
        ));
        assert!(!matches(&q("plan has:video"), &item));
        // By nickname as well as by account name.
        assert!(matches(&q("from:captain"), &item));
        assert!(!matches(&q("from:alex"), &item));
        assert!(!matches(&q("in:random"), &item));
        assert!(!matches(&q("mentions:sam"), &item));
        assert!(!matches(&q(""), &item));
        let mut before = q("plan");
        before.before = Some(1_000);
        assert!(!matches(&before, &item));
        before.before = Some(1_001);
        assert!(matches(&before, &item));
        let unreadable = Item {
            readable: false,
            body: String::new(),
            ..item.clone()
        };
        assert!(!matches(&q("plan"), &unreadable));
        assert!(matches(&q("from:sam"), &unreadable));
        assert!(!has_link("nohttps://x"));
        assert!(has_link("(https://x)"));
        assert!(!has_link("https:// x"));
    }

    #[test]
    fn formatted_messages_match_their_visible_words() {
        let users = HashMap::from([(12, "ana".to_owned())]);
        let body = named(
            &super::super::markup::plain("**the PLAN** for <@12>: ||meet at dawn|| `make`"),
            &users,
            &HashMap::new(),
        );
        assert_eq!(body, "the PLAN for @ana: [spoiler] make");
        let item = Item {
            body,
            readable: true,
            author: vec!["Sam".into(), "Captain".into()],
            channel: "general".into(),
            thread: None,
            kinds: Vec::new(),
            created_at: 1_000,
            pinned: false,
            mentioned: Vec::new(),
        };
        let q = |s: &str| parse(s, &now());
        // Words split by markers match; a spoiler's words never show.
        assert!(matches(&q("\"the plan\""), &item));
        assert!(matches(&q("make"), &item));
        assert!(!matches(&q("dawn"), &item));
        let (snippet, _) = snippet(&item.body, &["plan".into()], 160);
        assert!(!snippet.contains("**") && !snippet.contains("dawn"));
    }

    #[test]
    fn snippets_cut_around_the_first_match_in_bytes() {
        let (text, ranges) = snippet("Café  plan\nand PLAN", &["plan".into()], 160);
        assert_eq!(text, "Café plan and PLAN");
        assert_eq!(ranges, [(6, 10), (15, 19)]);
        assert_eq!(&text[ranges[0].0..ranges[0].1], "plan");
        let long = format!("{}needle{}", "é".repeat(300), "x".repeat(300));
        let (text, ranges) = snippet(&long, &["needle".into()], 160);
        assert!(text.starts_with('…') && text.ends_with('…'));
        assert_eq!(text.chars().count(), 162);
        assert_eq!(&text[ranges[0].0..ranges[0].1], "needle");
        let (_, merged) = snippet("abcd", &["abc".into(), "bcd".into()], 160);
        assert_eq!(merged, [(0, 4)]);
    }

    #[test]
    fn mentions_read_as_names() {
        let users = HashMap::from([(5, "Sam".to_owned())]);
        let roles = HashMap::from([("mods".to_owned(), "Mods".to_owned())]);
        assert_eq!(
            named("hi <@5> and <@&mods>, <@9>, <@x> <@", &users, &roles),
            "hi @Sam and @Mods, @unknown, <@x> <@"
        );
        assert_eq!(
            mentioned("<@5> <@&mods> @everyone", &users, &roles),
            ["sam", "mods", "everyone"]
        );
    }
}
