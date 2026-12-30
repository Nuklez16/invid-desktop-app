//! The rules of 1.0.0's `Messages.tsx`, `Thread.tsx`, `Friends.tsx` and
//! `Compose.tsx` that do not draw anything: which rows show and in what
//! order, which messages start a group, where the dividers go, what each menu
//! offers. Kept apart from the views so they can be tested.
use invid_core::inbox::{Conversation, Filter, Kind, Message, Person, Presence, Request};
use std::{collections::HashMap, ops::Range};

/// Messages from one person within this many seconds share a heading.
pub const GROUP_WINDOW: i64 = 7 * 60;
/// The longest message the composer takes.
pub const MAX_LENGTH: usize = 4000;
/// Recipients one new message can go to.
pub const MAX_RECIPIENTS: usize = 10;
/// Characters typed before Compose searches every player.
pub const MIN_SEARCH: usize = 2;
/// The composer's emoji picker, in 1.0.0's order.
pub const EMOJIS: [&str; 16] = [
    "👍", "🔥", "💀", "😂", "🙌", "🎯", "🧠", "😤", "😅", "🥶", "👀", "🫡", "💪", "🏆", "⚡", "🎮",
];
pub const DELETED_TEXT: &str = "This message was deleted";
pub const DELETED_REPLY_TEXT: &str = "Original message was deleted";
pub const DELETED_USER: &str = "Deleted User";

pub const FILTERS: [(Filter, &str); 4] = [
    (Filter::All, "All"),
    (Filter::Unread, "Unread"),
    (Filter::Groups, "Groups"),
    (Filter::Archived, "Archived"),
];

pub fn filter_label(filter: Filter) -> &'static str {
    FILTERS
        .iter()
        .find(|(f, _)| *f == filter)
        .map_or("All", |(_, l)| l)
}

/// The empty list's icon, title and line, for a filter or a search.
pub fn empty_state(filter: Filter, searching: bool) -> (&'static str, &'static str, &'static str) {
    if searching {
        return (
            "search_off",
            "No matches",
            "Try a different name or message.",
        );
    }
    match filter {
        Filter::All => (
            "forum",
            "No conversations yet",
            "Start one with the New message button.",
        ),
        Filter::Unread => (
            "mark_chat_read",
            "You're all caught up",
            "No unread messages.",
        ),
        Filter::Groups => (
            "groups",
            "No group conversations",
            "Add more than one person when you start a message.",
        ),
        Filter::Archived => (
            "inventory_2",
            "Nothing archived",
            "Archived conversations come back when someone replies.",
        ),
    }
}

pub fn is_group(row: &Conversation) -> bool {
    row.kind == Kind::Group
}

/// Pinned rows first, otherwise in the website's order.
pub fn sorted(rows: &[Conversation]) -> Vec<&Conversation> {
    let mut out: Vec<&Conversation> = rows.iter().collect();
    out.sort_by_key(|row| !row.pinned);
    out
}

/// A line of the conversation list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListLine {
    /// "Pinned" over the first row, when any row is pinned.
    Pinned,
    /// "Conversations" over the first unpinned row, when any row is pinned.
    Rest,
    Row(usize),
}

/// The lines for `sorted` rows: headings only when something is pinned.
pub fn list_lines(sorted: &[&Conversation]) -> Vec<ListLine> {
    let any_pinned = sorted.iter().any(|row| row.pinned);
    let first_rest = sorted.iter().position(|row| !row.pinned);
    let mut lines = Vec::with_capacity(sorted.len() + 2);
    for index in 0..sorted.len() {
        if any_pinned && index == 0 {
            lines.push(ListLine::Pinned);
        }
        if any_pinned && Some(index) == first_rest {
            lines.push(ListLine::Rest);
        }
        lines.push(ListLine::Row(index));
    }
    lines
}

/// Conversations with something unread, for the filter menu's Unread count.
pub fn unread_threads(rows: &[Conversation]) -> usize {
    rows.iter().filter(|row| row.unread > 0).count()
}

/// The second line of a list row: a draft, or the last message with who
/// sent it. The bool is true for a draft ("Draft: " in the accent).
pub fn row_preview(row: &Conversation, me: u64, draft: Option<&str>) -> (bool, String) {
    if let Some(draft) = draft.map(str::trim).filter(|d| !d.is_empty()) {
        return (true, one_line(draft));
    }
    let who = match &row.last_message {
        _ if row.last_system => String::new(),
        None => String::new(),
        Some(_) if row.last_sender_id == Some(me) => "You: ".into(),
        Some(_) => match (&row.last_sender, is_group(row)) {
            (Some(name), true) => format!("{name}: "),
            _ => String::new(),
        },
    };
    let text = row.last_message.as_deref().unwrap_or("No messages yet");
    (false, one_line(&format!("{who}{text}")))
}

/// Line breaks shown as spaces, for one-line previews.
pub fn one_line(text: &str) -> String {
    text.split(['\n', '\r', '\t'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A row's unread count as shown: the open conversation shows none.
pub fn shown_unread(row: &Conversation, selected: bool) -> u32 {
    if selected { 0 } else { row.unread }
}

pub fn is_online(presence: Option<Presence>) -> bool {
    matches!(presence, Some(Presence::Online | Presence::Idle))
}

/// "Online", "Idle", or when they were last seen.
pub fn presence_label(person: &Person) -> String {
    match person.presence {
        Some(Presence::Online) => "Online".into(),
        Some(Presence::Idle) => "Idle".into(),
        _ => person
            .last_seen
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Offline".into()),
    }
}

/// Friends shown online, for the Friends link.
pub fn online_count(friends: &[Person]) -> usize {
    friends.iter().filter(|f| is_online(f.presence)).count()
}

// ---- Friends ------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FriendTab {
    Online,
    All,
    Pending,
}

impl FriendTab {
    pub const ALL: [Self; 3] = [Self::Online, Self::All, Self::Pending];
    pub fn label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::All => "All",
            Self::Pending => "Pending",
        }
    }
}

fn matches_name(name: &str, query: &str) -> bool {
    query.is_empty() || name.to_lowercase().contains(query)
}

/// What the Friends page lists for a tab and a search.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct FriendSections {
    pub online: Vec<usize>,
    pub offline: Vec<usize>,
    /// Indexes into the requests, for the Pending tab.
    pub pending: Vec<usize>,
}

pub fn friend_sections(
    tab: FriendTab,
    query: &str,
    friends: &[Person],
    requests: &[Request],
    answered: &[u64],
) -> FriendSections {
    let q = query.trim().to_lowercase();
    let mut out = FriendSections::default();
    for (index, friend) in friends.iter().enumerate() {
        if !matches_name(&friend.username, &q) {
            continue;
        }
        if is_online(friend.presence) {
            out.online.push(index);
        } else if tab == FriendTab::All {
            out.offline.push(index);
        }
    }
    for (index, request) in requests.iter().enumerate() {
        if !answered.contains(&request.person.id) && matches_name(&request.person.username, &q) {
            out.pending.push(index);
        }
    }
    out
}

/// Requests not yet answered here, for the Pending tab's count.
pub fn unanswered(requests: &[Request], answered: &[u64]) -> usize {
    requests
        .iter()
        .filter(|r| !answered.contains(&r.person.id))
        .count()
}

/// The empty Friends page's title and line.
pub fn friends_empty(
    tab: FriendTab,
    searching: bool,
    has_friends: bool,
) -> (&'static str, &'static str) {
    let title = if searching {
        "No friends match"
    } else {
        match tab {
            FriendTab::Pending => "No pending requests",
            FriendTab::Online => "No friends online",
            FriendTab::All => "No friends yet",
        }
    };
    let sub = if searching {
        "Try a different name."
    } else if tab == FriendTab::Online && has_friends {
        "Check the All tab for everyone on your list."
    } else {
        "Friend requests and friends from invid.au appear here."
    };
    (title, sub)
}

// ---- Compose ------------------------------------------------------------------

/// Suggestions under the To box: friends by name until the search is long
/// enough to ask the website, then its answer; never people already in the
/// group being added to; at most 12.
pub fn compose_matches<'a>(
    term: &str,
    friends: &'a [Person],
    found: Option<&'a [Person]>,
    members: &[u64],
) -> Vec<&'a Person> {
    let q = term.trim();
    let pool: Vec<&Person> = if q.chars().count() >= MIN_SEARCH {
        found.map(|f| f.iter().collect()).unwrap_or_default()
    } else {
        let lower = q.to_lowercase();
        friends
            .iter()
            .filter(|f| f.username.to_lowercase().contains(&lower))
            .collect()
    };
    pool.into_iter()
        .filter(|p| !members.contains(&p.id))
        .take(12)
        .collect()
}

/// The note shown when no suggestion matches.
pub fn compose_note(searching: bool, searched: bool, has_friends: bool) -> &'static str {
    if searching {
        if searched {
            "No players match that name."
        } else {
            "Searching…"
        }
    } else if has_friends {
        "No friends match that name. Keep typing to search all players."
    } else {
        "Type a name to search players."
    }
}

// ---- Thread -------------------------------------------------------------------

/// A message as the thread holds it: from the website, or still sending.
#[derive(Clone, Debug)]
pub struct Entry {
    pub message: Message,
    pub sending: bool,
}

/// Fold a poll's newest page into what is shown, keeping messages still
/// sending unless the page already holds them (1.0.0's `merge`).
pub fn merge(previous: &mut Vec<Entry>, page: Vec<Message>) {
    let sending: Vec<Entry> = previous.iter().filter(|e| e.sending).cloned().collect();
    let Some(first) = page.first().map(|m| m.id) else {
        *previous = sending;
        return;
    };
    let landed: Vec<&str> = page
        .iter()
        .filter_map(|m| m.client_msg_id.as_deref())
        .collect();
    let keep_sending: Vec<Entry> = sending
        .into_iter()
        .filter(|e| {
            !e.message
                .client_msg_id
                .as_deref()
                .is_some_and(|id| landed.contains(&id))
        })
        .collect();
    previous.retain(|e| !e.sending && e.message.id < first);
    previous.extend(page.into_iter().map(|message| Entry {
        message,
        sending: false,
    }));
    previous.extend(keep_sending);
}

/// Whether the newest page leaves a hole after what is shown: the website
/// has messages before the page, and nothing shown reaches into it.
pub fn gap(previous: &[Entry], page: &[Message], has_more: bool) -> bool {
    let mut shown = previous.iter().filter(|e| !e.sending).peekable();
    let Some(first) = page.first().filter(|_| has_more && shown.peek().is_some()) else {
        return false;
    };
    !shown.any(|e| e.message.id >= first.id)
}

/// Put an older page in front, skipping anything already shown.
pub fn prepend(previous: &mut Vec<Entry>, older: Vec<Message>) {
    let first = previous
        .iter()
        .find(|e| !e.sending)
        .map_or(u64::MAX, |e| e.message.id);
    let mut out: Vec<Entry> = older
        .into_iter()
        .filter(|m| m.id < first)
        .map(|message| Entry {
            message,
            sending: false,
        })
        .collect();
    out.append(previous);
    *previous = out;
}

/// The messages a search shows: everything without one, else the matching
/// text of live, non-system messages.
pub fn shown(entries: &[Entry], needle: &str) -> Vec<usize> {
    let needle = needle.trim().to_lowercase();
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            needle.is_empty()
                || (!e.message.system
                    && !e.message.deleted
                    && e.message.text.to_lowercase().contains(&needle))
        })
        .map(|(i, _)| i)
        .collect()
}

/// The first unread message when the conversation opened: the first after
/// what was read before, from someone else, not a system line.
pub fn first_unread(messages: &[Message], previous_read: Option<u64>, me: u64) -> Option<u64> {
    let read = previous_read.unwrap_or(0);
    messages
        .iter()
        .find(|m| m.id > read && m.sender_id != Some(me) && !m.system)
        .map(|m| m.id)
}

/// One line of the thread's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// "Load earlier messages" (or "Loading…").
    Older,
    /// The avatar, title and "This is the start of…".
    Intro,
    /// "No messages match …".
    NoMatches,
    /// A day divider over the message at this index into the entries.
    Day(usize),
    /// "New messages" over the message at this index.
    New(usize),
    System(usize),
    /// A message, and whether it starts a group (avatar, name and time).
    Message(usize, bool),
    /// "Seen" or "Seen by 2 of 3" under the last message.
    Seen,
}

/// What the thread shows, top to bottom (`Thread.tsx`'s render).
pub fn lines(
    entries: &[Entry],
    shown: &[usize],
    searching: bool,
    has_more: bool,
    unread_from: Option<u64>,
    seen: bool,
    same_day: impl Fn(i64, i64) -> bool,
) -> Vec<Line> {
    let mut out = Vec::with_capacity(shown.len() + 4);
    if has_more && !searching {
        out.push(Line::Older);
    } else if !searching {
        out.push(Line::Intro);
    }
    if searching && shown.is_empty() {
        out.push(Line::NoMatches);
    }
    for (position, &index) in shown.iter().enumerate() {
        let message = &entries[index].message;
        let previous = position.checked_sub(1).map(|p| &entries[shown[p]].message);
        let new_day = previous.is_none_or(|p| !same_day(p.created_at, message.created_at));
        let first_unread = !searching && unread_from == Some(message.id);
        if new_day {
            out.push(Line::Day(index));
        }
        if first_unread {
            out.push(Line::New(index));
        }
        if message.system {
            out.push(Line::System(index));
            continue;
        }
        let head = searching
            || new_day
            || first_unread
            || previous.is_none_or(|p| {
                p.system
                    || p.sender_id != message.sender_id
                    || message.reply_to.is_some()
                    || message.created_at - p.created_at > GROUP_WINDOW
            });
        out.push(Line::Message(index, head));
    }
    if seen {
        out.push(Line::Seen);
    }
    out
}

/// Who is typing in a conversation, worded as the website does.
pub fn typing_text(names: &[String]) -> Option<String> {
    match names {
        [] => None,
        [one] => Some(format!("{one} is typing…")),
        [one, two] => Some(format!("{one} and {two} are typing…")),
        [one, rest @ ..] => Some(format!("{one} and {} others are typing…", rest.len())),
    }
}

/// Under the last message when it is one's own, as on the website: "Sent",
/// then "Seen" once the other person has read it, or in a group "Seen by"
/// and who. Says whether it was seen. System lines are passed over.
pub fn seen_text(
    entries: &[Entry],
    me: u64,
    others: &[(u64, String)],
    read_cursors: &[(u64, Option<u64>)],
    group: bool,
    searching: bool,
) -> Option<(bool, String)> {
    let last = entries.iter().rev().find(|e| !e.message.system)?;
    if searching || last.sending || last.message.deleted || last.message.sender_id != Some(me) {
        return None;
    }
    let cursors: HashMap<u64, u64> = read_cursors
        .iter()
        .map(|(who, at)| (*who, at.unwrap_or(0)))
        .collect();
    let seen: Vec<&str> = others
        .iter()
        .filter(|(id, _)| cursors.get(id).copied().unwrap_or(0) >= last.message.id)
        .map(|(_, name)| name.as_str())
        .collect();
    Some(if seen.is_empty() {
        (false, "Sent".into())
    } else if group {
        (true, format!("Seen by {}", seen.join(", ")))
    } else {
        (true, "Seen".into())
    })
}

/// A run of message text and how it is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Span {
    Text(Range<usize>),
    /// An @name of a member, highlighted, and which of the members it is.
    Mention(Range<usize>, usize),
    /// A web address that opens in the browser.
    Link(Range<usize>, String),
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

/// The server's mention pattern (`dmMentionService.js`):
/// `(^|[^A-Za-z0-9_@-])@([A-Za-z0-9_-]{2,20})(?![A-Za-z0-9_-])`. Each match
/// is the byte range of "@name" and the name.
pub fn mentions(text: &str) -> Vec<(Range<usize>, &str)> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let before_ok = i == 0 || {
                let prev = text[..i].chars().next_back().unwrap_or(' ');
                !(prev.is_ascii_alphanumeric() || prev == '_' || prev == '@' || prev == '-')
            };
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && name_char(bytes[end] as char) {
                end += 1;
            }
            let len = end - start;
            if before_ok && (2..=20).contains(&len) {
                out.push((i..end, &text[start..end]));
                i = end;
                continue;
            }
            // A run longer than 20 is no mention at all; skip past it.
            i = end.max(i + 1);
            continue;
        }
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

/// Whether a group message mentions `me_name` (case-insensitively).
pub fn mentions_me(text: &str, me_name: &str) -> bool {
    mentions(text)
        .iter()
        .any(|(_, name)| name.eq_ignore_ascii_case(me_name))
}

const LINK_MAX: usize = 2048;

fn ends_address(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{200b}'
                ..='\u{200d}'
                    | '\u{2060}'
                    | '\u{feff}'
                    | '<'
                    | '>'
                    | '"'
                    | '`'
                    | '{'
                    | '}'
                    | '|'
                    | '\\'
                    | '^'
        )
}

fn trim_trailing(candidate: &str) -> &str {
    let mut counts: HashMap<char, i32> = HashMap::new();
    for c in candidate.chars() {
        if matches!(c, '(' | ')' | '[' | ']') {
            *counts.entry(c).or_default() += 1;
        }
    }
    let mut end = candidate.len();
    while let Some(last) = candidate[..end].chars().next_back() {
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '…') {
            end -= last.len_utf8();
            continue;
        }
        let opener = match last {
            ')' => Some('('),
            ']' => Some('['),
            _ => None,
        };
        if let Some(opener) = opener {
            let closers = counts.get(&last).copied().unwrap_or(0);
            if closers > counts.get(&opener).copied().unwrap_or(0) {
                *counts.entry(last).or_default() -= 1;
                end -= 1;
                continue;
            }
        }
        break;
    }
    &candidate[..end]
}

/// An http or https address that may be opened: a host, no user name or
/// password, within 2048 characters.
pub fn safe_url(candidate: &str) -> Option<String> {
    if candidate.len() > LINK_MAX {
        return None;
    }
    let lower = candidate.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &candidate[8..]
    } else if lower.starts_with("http://") {
        &candidate[7..]
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = authority
        .rsplit_once(':')
        .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
        .map_or(authority, |(h, _)| h);
    if host.is_empty() || host.starts_with('.') {
        return None;
    }
    Some(candidate.to_owned())
}

/// The web addresses in `text` as byte ranges with the address to open
/// (`links.ts`): http:// or https:// not after a letter or digit, up to
/// whitespace or a character that never belongs in one, minus trailing
/// punctuation.
pub fn links(text: &str) -> Vec<(Range<usize>, String)> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let Some(found) = lower[from..].find("http").map(|i| i + from) else {
            break;
        };
        let after_word = text[..found]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let scheme = if lower[found..].starts_with("https://") {
            8
        } else if lower[found..].starts_with("http://") {
            7
        } else {
            0
        };
        if scheme == 0 || after_word {
            from = found + 4;
            continue;
        }
        let end = text[found..]
            .char_indices()
            .find(|(_, c)| ends_address(*c))
            .map_or(text.len(), |(i, _)| found + i);
        let candidate = trim_trailing(&text[found..end]);
        if candidate.len() > scheme
            && let Some(url) = safe_url(candidate)
        {
            out.push((found..found + candidate.len(), url));
        }
        from = end.max(found + scheme);
    }
    out
}

/// Message text split into plain runs, member mentions (groups only) and links.
pub fn spans(text: &str, group: bool, members: &[(u64, String)]) -> Vec<Span> {
    let mut marks: Vec<Span> = Vec::new();
    if group && text.contains('@') {
        for (range, name) in mentions(text) {
            let named = |(_, m): &(u64, String)| m.eq_ignore_ascii_case(name);
            if let Some(member) = members.iter().position(named) {
                marks.push(Span::Mention(range, member));
            }
        }
    }
    for (range, url) in links(text) {
        let overlaps = marks.iter().any(|m| match m {
            Span::Mention(r, _) => r.start < range.end && range.start < r.end,
            _ => false,
        });
        if !overlaps {
            marks.push(Span::Link(range, url));
        }
    }
    marks.sort_by_key(|m| match m {
        Span::Mention(r, _) | Span::Link(r, _) | Span::Text(r) => r.start,
    });
    let mut out = Vec::new();
    let mut at = 0;
    for mark in marks {
        let start = match &mark {
            Span::Mention(r, _) | Span::Link(r, _) | Span::Text(r) => r.start,
        };
        if start > at {
            out.push(Span::Text(at..start));
        }
        at = match &mark {
            Span::Mention(r, _) | Span::Link(r, _) | Span::Text(r) => r.end,
        };
        out.push(mark);
    }
    if at < text.len() || out.is_empty() {
        out.push(Span::Text(at..text.len()));
    }
    out
}

/// The @name being typed before the caret in a group's composer, as the
/// byte range of the "@name" and what follows the @.
pub fn mention_query(text: &str, caret: usize) -> Option<(Range<usize>, &str)> {
    let before = text.get(..caret)?;
    let at = before.rfind('@')?;
    let typed = &before[at + 1..];
    if typed.len() > 20 || !typed.chars().all(name_char) {
        return None;
    }
    let prev = before[..at].chars().next_back();
    if prev.is_some_and(|p| p.is_ascii_alphanumeric() || p == '_' || p == '@' || p == '-') {
        return None;
    }
    Some((at..caret, typed))
}

/// Members whose names start with what was typed after @, others first by
/// name, at most 8.
pub fn mention_candidates<'a>(typed: &str, members: &'a [Person], me: u64) -> Vec<&'a Person> {
    let lower = typed.to_lowercase();
    let mut out: Vec<&Person> = members
        .iter()
        .filter(|p| p.id != me && p.username != DELETED_USER)
        .filter(|p| p.username.to_lowercase().starts_with(&lower))
        .collect();
    out.sort_by_key(|p| p.username.to_lowercase());
    out.truncate(8);
    out
}

// ---- Menus --------------------------------------------------------------------

/// One entry of a menu, as data; views turn these into `context_menu` items.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry<A> {
    Rule,
    Reactions,
    Item {
        action: A,
        icon: &'static str,
        label: String,
        danger: bool,
        hint: Option<&'static str>,
    },
}

impl<A> MenuEntry<A> {
    pub fn item(action: A, icon: &'static str, label: impl Into<String>) -> Self {
        Self::Item {
            action,
            icon,
            label: label.into(),
            danger: false,
            hint: None,
        }
    }

    fn danger(mut self) -> Self {
        if let Self::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }
}

/// Rules only between items: none leading, trailing or doubled.
pub fn tidy<A>(entries: Vec<MenuEntry<A>>) -> Vec<MenuEntry<A>> {
    let mut out: Vec<MenuEntry<A>> = Vec::with_capacity(entries.len());
    for entry in entries {
        if matches!(entry, MenuEntry::Rule)
            && (out.is_empty() || matches!(out.last(), Some(MenuEntry::Rule)))
        {
            continue;
        }
        out.push(entry);
    }
    while matches!(out.last(), Some(MenuEntry::Rule)) {
        out.pop();
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowAction {
    Open,
    MarkRead,
    Pin,
    Mute,
    Archive,
    Profile,
    Leave,
}

/// A conversation row's right-click menu (`rowMenu`).
pub fn row_menu(row: &Conversation, showing: bool) -> Vec<MenuEntry<RowAction>> {
    let group = is_group(row);
    let unread = row.unread > 0 && !showing;
    let mut out = vec![MenuEntry::item(
        RowAction::Open,
        "chat",
        "Open conversation",
    )];
    if unread {
        out.push(MenuEntry::item(
            RowAction::MarkRead,
            "mark_chat_read",
            "Mark as read",
        ));
    }
    out.push(MenuEntry::Rule);
    out.push(MenuEntry::item(
        RowAction::Pin,
        "push_pin",
        if row.pinned { "Unpin" } else { "Pin" },
    ));
    out.push(MenuEntry::item(
        RowAction::Mute,
        if row.muted {
            "notifications"
        } else {
            "notifications_off"
        },
        if row.muted { "Unmute" } else { "Mute" },
    ));
    out.push(MenuEntry::item(
        RowAction::Archive,
        "inventory_2",
        if row.archived {
            "Move to inbox"
        } else {
            "Archive"
        },
    ));
    out.push(MenuEntry::Rule);
    if !group
        && row
            .primary
            .as_ref()
            .is_some_and(|p| p.username != DELETED_USER)
    {
        out.push(MenuEntry::item(
            RowAction::Profile,
            "person",
            "View profile",
        ));
    }
    if group {
        out.push(MenuEntry::item(RowAction::Leave, "logout", "Leave conversation").danger());
    }
    tidy(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageAction {
    OpenPhoto,
    CopyPhoto,
    SavePhoto,
    Reply,
    Edit,
    Copy,
    CopyText,
    Profile,
    Delete,
}

/// What the message menu needs to know about where it opened.
#[derive(Clone, Copy, Debug, Default)]
pub struct MessageMenuContext {
    pub me: u64,
    /// The conversation is blocked either way.
    pub blocked: bool,
    /// Opened on a photo that has loaded.
    pub photo: bool,
    /// Text is selected in the message.
    pub selection: bool,
}

/// The message Up in an empty box edits: the newest of one's own that the
/// menu would offer to edit (sent, not deleted, with text).
pub fn last_editable(entries: &[Entry], me: u64) -> Option<&Message> {
    entries
        .iter()
        .rev()
        .filter(|e| !e.sending)
        .map(|e| &e.message)
        .find(|m| !m.system && !m.deleted && m.sender_id == Some(me) && !m.text.is_empty())
}

/// The message's right-click menu and the toolbar's More (`messageMenu`).
pub fn message_menu(entry: &Entry, at: MessageMenuContext) -> Vec<MenuEntry<MessageAction>> {
    let m = &entry.message;
    if entry.sending {
        return Vec::new();
    }
    let user = !m.system;
    let live = user && !m.deleted;
    let can_act = live && !at.blocked;
    let mine = m.sender_id == Some(at.me);
    let mut out = Vec::new();
    if can_act {
        out.push(MenuEntry::Reactions);
    }
    if at.photo {
        out.push(MenuEntry::item(
            MessageAction::OpenPhoto,
            "open_in_full",
            "Open photo",
        ));
        out.push(MenuEntry::item(
            MessageAction::CopyPhoto,
            "content_copy",
            "Copy photo",
        ));
        out.push(MenuEntry::item(
            MessageAction::SavePhoto,
            "download",
            "Save photo",
        ));
        out.push(MenuEntry::Rule);
    }
    if can_act {
        out.push(MenuEntry::item(MessageAction::Reply, "reply", "Reply"));
    }
    if can_act && mine && !m.text.is_empty() {
        out.push(MenuEntry::item(MessageAction::Edit, "edit", "Edit message"));
    }
    if at.selection {
        out.push(MenuEntry::Item {
            action: MessageAction::Copy,
            icon: "content_copy",
            label: "Copy".into(),
            danger: false,
            hint: Some("Ctrl+C"),
        });
    } else if !m.text.is_empty() && !m.deleted {
        out.push(MenuEntry::item(
            MessageAction::CopyText,
            "content_copy",
            "Copy text",
        ));
    }
    if live && !mine && m.sender_id.is_some() {
        out.push(MenuEntry::item(
            MessageAction::Profile,
            "person",
            "View profile",
        ));
    }
    out.push(MenuEntry::Rule);
    if can_act && mine {
        out.push(MenuEntry::item(MessageAction::Delete, "delete", "Delete message").danger());
    }
    tidy(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThreadAction {
    Pin,
    Mute,
    Archive,
    AddPeople,
    Details,
    /// Block, unblock or leave.
    Exit,
}

/// What the thread menus need to know about the conversation.
#[derive(Clone, Debug, Default)]
pub struct ThreadFacts {
    pub group: bool,
    pub pinned: bool,
    pub muted: bool,
    pub archived: bool,
    pub owner: bool,
    pub account_deleted: bool,
    pub blocked_by_me: bool,
    pub other: Option<String>,
}

/// The exit action's icon and label: Leave for a group, else Block or Unblock.
pub fn exit_action(f: &ThreadFacts) -> (&'static str, String) {
    if f.group {
        ("logout", "Leave conversation".into())
    } else {
        let name = f.other.clone().unwrap_or_default();
        (
            "block",
            if f.blocked_by_me {
                format!("Unblock {name}")
            } else {
                format!("Block {name}")
            },
        )
    }
}

/// The thread head's More menu.
pub fn thread_menu(f: &ThreadFacts) -> Vec<MenuEntry<ThreadAction>> {
    let mut out = vec![
        MenuEntry::item(
            ThreadAction::Pin,
            "push_pin",
            if f.pinned { "Unpin" } else { "Pin" },
        ),
        MenuEntry::item(
            ThreadAction::Mute,
            if f.muted {
                "notifications"
            } else {
                "notifications_off"
            },
            if f.muted { "Unmute" } else { "Mute" },
        ),
        MenuEntry::item(
            ThreadAction::Archive,
            "inventory_2",
            if f.archived {
                "Move to inbox"
            } else {
                "Archive"
            },
        ),
    ];
    if f.group && f.owner {
        out.push(MenuEntry::item(
            ThreadAction::AddPeople,
            "person_add",
            "Add people",
        ));
    }
    out.push(MenuEntry::item(
        ThreadAction::Details,
        "group",
        "Members and media",
    ));
    if !f.account_deleted {
        out.push(MenuEntry::Rule);
        let (icon, label) = exit_action(f);
        out.push(MenuEntry::item(ThreadAction::Exit, icon, label).danger());
    }
    out
}

/// The details panel's buttons: Mute, Pin and the exit.
pub fn details_actions(f: &ThreadFacts) -> Vec<MenuEntry<ThreadAction>> {
    let mut out = vec![
        MenuEntry::item(
            ThreadAction::Mute,
            if f.muted {
                "notifications"
            } else {
                "notifications_off"
            },
            if f.muted { "Unmute" } else { "Mute" },
        ),
        MenuEntry::item(
            ThreadAction::Pin,
            "push_pin",
            if f.pinned { "Unpin" } else { "Pin" },
        ),
    ];
    if !f.account_deleted {
        let (icon, label) = exit_action(f);
        out.push(MenuEntry::item(ThreadAction::Exit, icon, label).danger());
    }
    out
}

/// The sentence under a blocked or ended conversation.
pub fn blocked_notice(account_deleted: bool, blocked_by_me: bool) -> &'static str {
    if account_deleted {
        "This account was deleted. You can't send new messages here."
    } else if blocked_by_me {
        "You blocked this member. Unblock them to send a message."
    } else {
        "You can't send messages in this conversation."
    }
}

/// The website's rate limit was reached: how long until it lets requests
/// through again.
pub fn too_many_text(seconds: u64) -> String {
    format!("Too many requests. Try again in {}.", wait_text(seconds))
}

/// A wait as it is said after "Try again in".
fn wait_text(seconds: u64) -> String {
    match seconds {
        0..=1 => "a second".into(),
        2..=90 => format!("{seconds} seconds"),
        _ => format!("{} minutes", seconds.div_ceil(60)),
    }
}

/// The text for the website's limit on one kind of request: what ran out,
/// and when it can be tried again.
pub fn limited_text(limit: invid_core::inbox::Limit, seconds: u64) -> String {
    use invid_core::inbox::Limit;
    let what = match limit {
        Limit::Uploads => "Upload limit reached.",
        Limit::Messages => "You're sending messages too quickly.",
        Limit::SignIn => "Too many attempts.",
        _ => "Too many requests.",
    };
    format!("{what} Try again in {}.", wait_text(seconds))
}

/// The text for a failure, as 1.0.0's `errorMessage` worded the usual ones.
pub fn error_text(error: invid_core::inbox::Error) -> &'static str {
    use invid_core::inbox::Error;
    match error {
        Error::Network => "Check your connection and try again.",
        Error::SignedOut => "Your session expired. Log in again.",
        Error::Gone => "This conversation is no longer available.",
        Error::Invalid => "Invid.au sent an answer the app could not read.",
        Error::Rejected => "That could not be sent.",
        Error::Storage => "The protected account could not be opened.",
        Error::Cancelled => "The request was cancelled.",
        Error::TooMany(_) | Error::Limited(..) => "Too many requests. Try again in a minute.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_many_requests_say_how_long_to_wait() {
        assert_eq!(
            too_many_text(55),
            "Too many requests. Try again in 55 seconds."
        );
        assert_eq!(
            too_many_text(1),
            "Too many requests. Try again in a second."
        );
        assert_eq!(
            too_many_text(150),
            "Too many requests. Try again in 3 minutes."
        );
    }

    #[test]
    fn a_limit_on_one_kind_of_request_says_which_ran_out() {
        use invid_core::inbox::Limit;
        assert_eq!(
            limited_text(Limit::Uploads, 240),
            "Upload limit reached. Try again in 4 minutes."
        );
        assert_eq!(
            limited_text(Limit::Messages, 15),
            "You're sending messages too quickly. Try again in 15 seconds."
        );
        assert_eq!(
            limited_text(Limit::Changes, 600),
            "Too many requests. Try again in 10 minutes."
        );
    }

    fn person(id: u64, name: &str, presence: Option<Presence>) -> Person {
        Person {
            id,
            username: name.into(),
            avatar: None,
            presence,
            last_seen: None,
            is_me: false,
            owner: false,
        }
    }

    fn row(id: &str) -> Conversation {
        Conversation {
            id: id.into(),
            name: id.into(),
            kind: Kind::Direct,
            last_message: Some("hello".into()),
            last_message_at: Some(1000),
            last_message_id: Some(1),
            last_system: false,
            last_sender_id: Some(2),
            last_sender: Some("sam".into()),
            unread: 0,
            presence: None,
            pinned: false,
            muted: false,
            archived: false,
            mention: false,
            participants: Vec::new(),
            primary: Some(person(2, "sam", None)),
        }
    }

    fn message(id: u64, sender: u64, at: i64) -> Message {
        Message {
            id,
            text: format!("m{id}"),
            deleted: false,
            edited_at: None,
            media: Vec::new(),
            sender_id: Some(sender),
            sender: Some(format!("u{sender}")),
            sender_avatar: None,
            created_at: at,
            system: false,
            client_msg_id: None,
            reactions: Vec::new(),
            reply_to: None,
            pending_attachments: 0,
        }
    }

    fn entries(messages: Vec<Message>) -> Vec<Entry> {
        messages
            .into_iter()
            .map(|message| Entry {
                message,
                sending: false,
            })
            .collect()
    }

    const DAY: i64 = 86_400;
    fn same_day(a: i64, b: i64) -> bool {
        a.div_euclid(DAY) == b.div_euclid(DAY)
    }

    #[test]
    fn messages_group_within_seven_minutes_from_one_sender() {
        let e = entries(vec![
            message(1, 2, 100),
            message(2, 2, 100 + GROUP_WINDOW),
            message(3, 2, 100 + 2 * GROUP_WINDOW + 1),
            message(4, 3, 100 + 2 * GROUP_WINDOW + 2),
        ]);
        let shown = shown(&e, "");
        let lines = lines(&e, &shown, false, false, None, false, same_day);
        assert_eq!(
            lines,
            vec![
                Line::Intro,
                Line::Day(0),
                Line::Message(0, true),
                Line::Message(1, false),
                Line::Message(2, true),
                Line::Message(3, true),
            ]
        );
    }

    #[test]
    fn replies_system_lines_days_and_new_messages_start_groups() {
        let mut reply = message(3, 2, 130);
        reply.reply_to = Some(invid_core::inbox::Reply {
            id: 1,
            sender: None,
            preview: String::new(),
            deleted: false,
        });
        let mut system = message(4, 2, 140);
        system.system = true;
        let e = entries(vec![
            message(1, 2, 100),
            message(2, 2, 120),
            reply,
            system,
            message(5, 2, 150),
            message(6, 2, 160),
            message(7, 2, DAY + 10),
        ]);
        let shown = shown(&e, "");
        let lines = lines(&e, &shown, false, true, Some(6), true, same_day);
        assert_eq!(
            lines,
            vec![
                Line::Older,
                Line::Day(0),
                Line::Message(0, true),
                Line::Message(1, false),
                Line::Message(2, true),
                Line::System(3),
                Line::Message(4, true),
                Line::New(5),
                Line::Message(5, true),
                Line::Day(6),
                Line::Message(6, true),
                Line::Seen,
            ]
        );
    }

    #[test]
    fn search_shows_matching_live_text_with_every_heading() {
        let mut deleted = message(2, 2, 110);
        deleted.text = "match".into();
        deleted.deleted = true;
        let mut hit = message(3, 2, 120);
        hit.text = "a MATCH here".into();
        let mut hit2 = message(4, 2, 121);
        hit2.text = "match again".into();
        let e = entries(vec![message(1, 2, 100), deleted, hit, hit2]);
        let shown = shown(&e, " match ");
        assert_eq!(shown, vec![2, 3]);
        let lines = lines(&e, &shown, true, true, Some(3), false, same_day);
        assert_eq!(
            lines,
            vec![Line::Day(2), Line::Message(2, true), Line::Message(3, true)]
        );
        let none = super::shown(&e, "zzz");
        assert_eq!(
            super::lines(&e, &none, true, false, None, false, same_day),
            vec![Line::NoMatches]
        );
    }

    #[test]
    fn merging_keeps_older_pages_and_sending_messages_until_they_land() {
        let mut shown = entries(vec![message(1, 2, 1), message(5, 2, 5)]);
        let mut sending = message(u64::MAX, 9, 9);
        sending.client_msg_id = Some("c1".into());
        shown.push(Entry {
            message: sending,
            sending: true,
        });
        merge(&mut shown, vec![message(5, 2, 5), message(6, 2, 6)]);
        let ids: Vec<u64> = shown.iter().map(|e| e.message.id).collect();
        assert_eq!(ids, vec![1, 5, 6, u64::MAX]);
        let mut landed = message(7, 9, 7);
        landed.client_msg_id = Some("c1".into());
        merge(&mut shown, vec![message(6, 2, 6), landed]);
        let ids: Vec<u64> = shown.iter().map(|e| e.message.id).collect();
        assert_eq!(ids, vec![1, 5, 6, 7]);
        prepend(&mut shown, vec![message(0, 2, 0), message(1, 2, 1)]);
        let ids: Vec<u64> = shown.iter().map(|e| e.message.id).collect();
        assert_eq!(ids, vec![0, 1, 5, 6, 7]);
    }

    #[test]
    fn a_newest_page_that_does_not_reach_what_is_shown_leaves_a_gap() {
        let shown = entries(vec![message(1, 2, 1), message(5, 2, 5)]);
        // It overlaps, or follows on with nothing before it: no hole.
        assert!(!gap(&shown, &[message(5, 2, 5), message(6, 2, 6)], true));
        assert!(!gap(&shown, &[message(8, 2, 8), message(9, 2, 9)], false));
        assert!(gap(&shown, &[message(8, 2, 8), message(9, 2, 9)], true));
        // Nothing from the website is shown yet: nothing to join up with.
        assert!(!gap(&[], &[message(8, 2, 8)], true));
        let mut sending = entries(vec![message(u64::MAX, 9, 9)]);
        sending[0].sending = true;
        assert!(!gap(&sending, &[message(8, 2, 8)], true));
    }

    #[test]
    fn first_unread_skips_mine_and_system_lines() {
        let mut system = message(3, 2, 3);
        system.system = true;
        let all = vec![message(1, 2, 1), message(2, 9, 2), system, message(4, 2, 4)];
        assert_eq!(first_unread(&all, Some(1), 9), Some(4));
        assert_eq!(first_unread(&all, None, 9), Some(1));
        assert_eq!(first_unread(&all, Some(4), 9), None);
    }

    #[test]
    fn typing_is_worded_as_on_the_website() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(typing_text(&[]), None);
        assert_eq!(typing_text(&names(&["ana"])).unwrap(), "ana is typing…");
        assert_eq!(
            typing_text(&names(&["ana", "bo"])).unwrap(),
            "ana and bo are typing…"
        );
        assert_eq!(
            typing_text(&names(&["ana", "bo", "cy", "di"])).unwrap(),
            "ana and 3 others are typing…"
        );
    }

    #[test]
    fn seen_says_sent_then_who_read_my_last_message() {
        let e = entries(vec![message(1, 2, 1), message(5, 9, 5)]);
        let cursors = [(2, Some(5)), (3, Some(4)), (4, Some(6)), (9, Some(5))];
        let people = |ids: &[u64]| -> Vec<(u64, String)> {
            ids.iter().map(|id| (*id, format!("p{id}"))).collect()
        };
        let text = |ids: &[u64], group, searching| {
            seen_text(&e, 9, &people(ids), &cursors, group, searching)
        };
        assert_eq!(
            text(&[2, 3, 4], true, false),
            Some((true, "Seen by p2, p4".into()))
        );
        assert_eq!(text(&[2], false, false), Some((true, "Seen".into())));
        assert_eq!(text(&[3], false, false), Some((false, "Sent".into())));
        assert_eq!(text(&[2], false, true), None);
        assert_eq!(
            seen_text(&e, 2, &people(&[9]), &cursors, false, false),
            None
        );
        // A system line after it is passed over; a deleted message shows nothing.
        let mut system = message(6, 2, 6);
        system.system = true;
        let with_system = entries(vec![message(5, 9, 5), system]);
        assert_eq!(
            seen_text(&with_system, 9, &people(&[2]), &cursors, false, false),
            Some((true, "Seen".into()))
        );
        let mut gone = message(5, 9, 5);
        gone.deleted = true;
        assert_eq!(
            seen_text(
                &entries(vec![gone]),
                9,
                &people(&[2]),
                &cursors,
                false,
                false
            ),
            None
        );
    }

    #[test]
    fn mentions_follow_the_server_pattern() {
        let text = "hi @sam and email a@b.c, @x, @lockjaw! @@no @abcdefghijklmnopqrstu";
        let names: Vec<&str> = mentions(text).iter().map(|(_, n)| *n).collect();
        assert_eq!(names, vec!["sam", "lockjaw"]);
        assert!(mentions_me("yo @NuKleZ", "nuklez"));
        assert!(!mentions_me("yo nuklez", "nuklez"));
        let s = spans("@sam see https://a.au/x).", true, &[(3, "Sam".into())]);
        assert_eq!(
            s,
            vec![
                Span::Mention(0..4, 0),
                Span::Text(4..9),
                Span::Link(9..23, "https://a.au/x".into()),
                Span::Text(23..25),
            ]
        );
        // Direct messages never highlight names, and unknown names stay text.
        assert_eq!(
            spans("@sam", false, &[(3, "sam".into())]),
            vec![Span::Text(0..4)]
        );
        assert_eq!(
            spans("@bob", true, &[(3, "sam".into())]),
            vec![Span::Text(0..4)]
        );
    }

    #[test]
    fn links_are_only_safe_web_addresses() {
        let found = |t: &str| -> Vec<String> { links(t).into_iter().map(|(_, u)| u).collect() };
        assert_eq!(
            found("go to https://invid.au/x."),
            vec!["https://invid.au/x"]
        );
        assert_eq!(
            found("(see http://en.wikipedia.org/wiki/A_(b))"),
            vec!["http://en.wikipedia.org/wiki/A_(b)"]
        );
        assert!(found("javascript:alert(1) file:///etc ftp://x").is_empty());
        assert!(found("xhttps://a.au https://user:pw@a.au https:// http:///x").is_empty());
        assert!(found(&format!("https://a.au/{}", "a".repeat(3000))).is_empty());
        assert_eq!(found("HTTPS://A.AU"), vec!["HTTPS://A.AU"]);
    }

    #[test]
    fn mention_query_finds_the_name_being_typed() {
        assert_eq!(mention_query("hey @lo", 7), Some((4..7, "lo")));
        assert_eq!(mention_query("hey @", 5), Some((4..5, "")));
        assert_eq!(mention_query("a@lo", 4), None);
        assert_eq!(mention_query("hey @lo there", 13), None);
        let people = vec![
            person(1, "lockjaw", None),
            person(2, "Lou", None),
            person(9, "loser", None),
        ];
        let names: Vec<&str> = mention_candidates("lo", &people, 9)
            .iter()
            .map(|p| p.username.as_str())
            .collect();
        assert_eq!(names, vec!["lockjaw", "Lou"]);
    }

    #[test]
    fn pinned_rows_come_first_under_headings() {
        let mut a = row("a");
        let b = row("b");
        let mut c = row("c");
        c.pinned = true;
        a.unread = 2;
        let rows = vec![a, b, c];
        let sorted = sorted(&rows);
        let ids: Vec<&str> = sorted.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["c", "a", "b"]);
        assert_eq!(
            list_lines(&sorted),
            vec![
                ListLine::Pinned,
                ListLine::Row(0),
                ListLine::Rest,
                ListLine::Row(1),
                ListLine::Row(2)
            ]
        );
        let unpinned = vec![row("x")];
        assert_eq!(
            list_lines(&super::sorted(&unpinned)),
            vec![ListLine::Row(0)]
        );
        assert_eq!(unread_threads(&rows), 1);
    }

    #[test]
    fn previews_say_who_wrote_and_show_drafts() {
        let mut r = row("a");
        assert_eq!(row_preview(&r, 9, None), (false, "hello".into()));
        r.last_sender_id = Some(9);
        assert_eq!(row_preview(&r, 9, None), (false, "You: hello".into()));
        r.kind = Kind::Group;
        r.last_sender_id = Some(2);
        assert_eq!(row_preview(&r, 9, None), (false, "sam: hello".into()));
        r.last_system = true;
        assert_eq!(row_preview(&r, 9, None), (false, "hello".into()));
        r.last_message = None;
        assert_eq!(row_preview(&r, 9, None), (false, "No messages yet".into()));
        assert_eq!(
            row_preview(&r, 9, Some("  hi\nthere ")),
            (true, "hi there".into())
        );
        assert!(!row_preview(&r, 9, Some("   ")).0);
        assert_eq!(filter_label(Filter::Archived), "Archived");
        assert_eq!(empty_state(Filter::Unread, true).1, "No matches");
    }

    #[test]
    fn friends_split_by_presence_tab_and_search() {
        let friends = vec![
            person(1, "Alpha", Some(Presence::Online)),
            person(2, "beta", Some(Presence::Idle)),
            person(3, "gamma", Some(Presence::Offline)),
            person(4, "alfred", None),
        ];
        let requests = vec![
            Request {
                person: person(7, "req", None),
                sent: "now".into(),
                notification_id: None,
            },
            Request {
                person: person(8, "other", None),
                sent: "now".into(),
                notification_id: None,
            },
        ];
        let online = friend_sections(FriendTab::Online, "", &friends, &requests, &[]);
        assert_eq!(
            (online.online.clone(), online.offline.clone()),
            (vec![0, 1], vec![])
        );
        let all = friend_sections(FriendTab::All, "AL", &friends, &requests, &[8]);
        assert_eq!(
            (all.online, all.offline, all.pending),
            (vec![0], vec![3], vec![])
        );
        let pending = friend_sections(FriendTab::Pending, "", &friends, &requests, &[8]);
        assert_eq!(pending.pending, vec![0]);
        assert_eq!(unanswered(&requests, &[8]), 1);
        assert_eq!(online_count(&friends), 2);
        assert_eq!(
            friends_empty(FriendTab::Online, false, true).1,
            "Check the All tab for everyone on your list."
        );
        assert_eq!(presence_label(&friends[2]), "Offline");
    }

    #[test]
    fn compose_suggests_friends_then_search_results_outside_the_group() {
        let friends = vec![person(1, "lockjaw", None), person(2, "sn0wman", None)];
        let found = vec![person(3, "lou", None), person(1, "lockjaw", None)];
        let names = |v: Vec<&Person>| v.iter().map(|p| p.id).collect::<Vec<_>>();
        assert_eq!(names(compose_matches("", &friends, None, &[])), vec![1, 2]);
        assert_eq!(names(compose_matches("s", &friends, None, &[])), vec![2]);
        assert!(compose_matches("lo", &friends, None, &[]).is_empty());
        assert_eq!(
            names(compose_matches("lo", &friends, Some(&found), &[1])),
            vec![3]
        );
        assert_eq!(compose_note(true, false, true), "Searching…");
    }

    fn labels<A>(menu: &[MenuEntry<A>]) -> Vec<String> {
        menu.iter()
            .map(|e| match e {
                MenuEntry::Rule => "-".into(),
                MenuEntry::Reactions => "reactions".into(),
                MenuEntry::Item { label, danger, .. } => {
                    format!("{label}{}", if *danger { "!" } else { "" })
                }
            })
            .collect()
    }

    #[test]
    fn row_menu_matches_1_0_0() {
        let mut r = row("a");
        r.unread = 3;
        assert_eq!(
            labels(&row_menu(&r, false)),
            vec![
                "Open conversation",
                "Mark as read",
                "-",
                "Pin",
                "Mute",
                "Archive",
                "-",
                "View profile"
            ]
        );
        r.kind = Kind::Group;
        r.pinned = true;
        r.muted = true;
        r.archived = true;
        assert_eq!(
            labels(&row_menu(&r, true)),
            vec![
                "Open conversation",
                "-",
                "Unpin",
                "Unmute",
                "Move to inbox",
                "-",
                "Leave conversation!"
            ]
        );
    }

    #[test]
    fn message_menu_matches_1_0_0() {
        let mine = Entry {
            message: message(1, 9, 1),
            sending: false,
        };
        let at = MessageMenuContext {
            me: 9,
            ..Default::default()
        };
        assert_eq!(
            labels(&message_menu(&mine, at)),
            vec![
                "reactions",
                "Reply",
                "Edit message",
                "Copy text",
                "-",
                "Delete message!"
            ]
        );
        let theirs = Entry {
            message: message(2, 2, 1),
            sending: false,
        };
        assert_eq!(
            labels(&message_menu(
                &theirs,
                MessageMenuContext {
                    photo: true,
                    selection: true,
                    ..at
                }
            )),
            vec![
                "reactions",
                "Open photo",
                "Copy photo",
                "Save photo",
                "-",
                "Reply",
                "Copy",
                "View profile"
            ]
        );
        let blocked = MessageMenuContext {
            blocked: true,
            ..at
        };
        assert_eq!(labels(&message_menu(&mine, blocked)), vec!["Copy text"]);
        let sending = Entry {
            sending: true,
            ..mine
        };
        assert!(message_menu(&sending, at).is_empty());
    }

    #[test]
    fn up_edits_the_newest_of_ones_own_messages_with_text() {
        let mut e = entries(vec![message(1, 9, 1), message(2, 9, 2), message(3, 2, 3)]);
        assert_eq!(last_editable(&e, 9).map(|m| m.id), Some(2));
        // Not one still sending, deleted, or with only a photo.
        e[1].message.text.clear();
        assert_eq!(last_editable(&e, 9).map(|m| m.id), Some(1));
        e.push(Entry {
            message: message(4, 9, 4),
            sending: true,
        });
        e[0].message.deleted = true;
        assert_eq!(last_editable(&e, 9).map(|m| m.id), None);
        assert_eq!(last_editable(&e, 2).map(|m| m.id), Some(3));
    }

    #[test]
    fn thread_menu_offers_exit_and_add_people_as_1_0_0() {
        let mut f = ThreadFacts {
            other: Some("sam".into()),
            ..Default::default()
        };
        assert_eq!(
            labels(&thread_menu(&f)),
            vec![
                "Pin",
                "Mute",
                "Archive",
                "Members and media",
                "-",
                "Block sam!"
            ]
        );
        f.blocked_by_me = true;
        assert_eq!(
            labels(&details_actions(&f)),
            vec!["Mute", "Pin", "Unblock sam!"]
        );
        f.group = true;
        f.owner = true;
        assert_eq!(
            labels(&thread_menu(&f)),
            vec![
                "Pin",
                "Mute",
                "Archive",
                "Add people",
                "Members and media",
                "-",
                "Leave conversation!"
            ]
        );
        f.account_deleted = true;
        assert_eq!(labels(&details_actions(&f)), vec!["Mute", "Pin"]);
    }
}
