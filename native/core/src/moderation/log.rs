//! A local history of events already delivered to this connection. Server
//! log entries are never requested as a separate feed. They stay in memory,
//! unless the person has them kept on this computer (`kept.rs`).
use super::Moderation;
use crate::{
    migration::NativeProfile,
    session::{Error, Member, View},
    sidebar::Row,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_ENTRIES: usize = 200;
const LOG_PREFS: &str = "native-server-log-v1.json";
const MAX_PREFS_BYTES: u64 = 4096;
static NEXT_SOURCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LogKind {
    People,
    Moves,
    Status,
    Files,
    /// The server and this connection: connecting, drops, reconnects, the
    /// server closing, and being removed from it.
    Server,
}

impl LogKind {
    pub const ALL: [Self; 5] = [
        Self::People,
        Self::Moves,
        Self::Status,
        Self::Files,
        Self::Server,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::People => "People",
            Self::Moves => "Moves",
            Self::Status => "Status",
            Self::Files => "Files",
            Self::Server => "Server",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogEntry {
    pub seq: u64,
    /// Time this client received the event, in milliseconds since the epoch.
    pub at: u64,
    pub kind: LogKind,
    /// The Material Symbol 1.0.0 showed for this event (`entry.icon`).
    pub icon: &'static str,
    /// Who it is about, shown in bold before `text` ("You" for oneself).
    pub who: Option<LogWho>,
    /// The rest of the line: "joined Lobby" after a name, or the whole line.
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LogWho {
    pub id: u64,
    pub name: String,
}

impl LogEntry {
    /// The line as one string, as 1.0.0 read it: "ben joined Lobby",
    /// "You are away" for oneself ("is" and "was" read "are" and "were").
    pub fn line(&self, me: u64) -> String {
        match &self.who {
            None => self.text.clone(),
            Some(who) => {
                let (name, text) = if who.id == me {
                    ("You", you_verb(&self.text))
                } else {
                    (who.name.as_str(), self.text.clone())
                };
                // "'s security keys changed" follows the name directly.
                let space = if text.starts_with('\'') { "" } else { " " };
                format!("{name}{space}{text}")
            }
        }
    }

    /// The name as shown ("You" for oneself) and the text after it.
    pub fn parts(&self, me: u64) -> (Option<String>, String) {
        match &self.who {
            None => (None, self.text.clone()),
            Some(who) if who.id == me => (Some("You".into()), you_verb(&self.text)),
            Some(who) => (Some(who.name.clone()), self.text.clone()),
        }
    }
}

/// What a People or Moves line says happened to the person it is about,
/// for the voice sounds (`LogEntry::happened`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Happened {
    Connected,
    /// Left the server, or went without the server saying how.
    Disconnected,
    LostConnection,
    Kicked,
    Banned,
    /// Moved, or taken out of a channel, by a moderator or for being away.
    MovedByOther,
    /// Joined or left a channel themselves.
    Switched,
}

impl LogEntry {
    /// What happened to the person this line is about, if it is one of the
    /// lines about coming, going or moving.
    pub fn happened(&self) -> Option<Happened> {
        self.who.as_ref()?;
        Some(match (self.kind, self.icon) {
            (LogKind::People, "person_add") => Happened::Connected,
            (LogKind::People, "person_remove" | "logout") => Happened::Disconnected,
            (LogKind::People, "wifi_off") => Happened::LostConnection,
            (LogKind::People, "gavel") => Happened::Kicked,
            (LogKind::People, "block") => Happened::Banned,
            // `log_moved`'s lines, and `log_presence`'s own moves.
            (LogKind::Moves, "swap_horiz")
                if self.text.starts_with("was moved to ")
                    || self.text.starts_with("was removed from the channel") =>
            {
                Happened::MovedByOther
            }
            (LogKind::Moves, "swap_horiz" | "logout") => Happened::Switched,
            _ => return None,
        })
    }
}

/// "is away" reads "are away" after "You" (`youVerb`).
fn you_verb(text: &str) -> String {
    if let Some(rest) = text.strip_prefix("is ") {
        format!("are {rest}")
    } else if let Some(rest) = text.strip_prefix("was ") {
        format!("were {rest}")
    } else {
        text.to_owned()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ServerLog {
    /// Changes with each connection the person makes. An automatic
    /// reconnect to the same server keeps the log, and so its source.
    pub source: u64,
    pub entries: Arc<VecDeque<LogEntry>>,
}

impl ServerLog {
    fn push(&mut self, kind: LogKind, icon: &'static str, text: String) {
        self.push_about(kind, icon, None, text);
    }

    fn push_about(&mut self, kind: LogKind, icon: &'static str, who: Option<LogWho>, text: String) {
        debug_assert!(ICONS.contains(&icon), "{icon} must be in ICONS");
        let at = now_ms();
        let entries = Arc::make_mut(&mut self.entries);
        let seq = entries.back().map_or(1, |entry| entry.seq + 1);
        if entries.len() == MAX_ENTRIES {
            entries.pop_front();
        }
        entries.push_back(LogEntry {
            seq,
            at,
            kind,
            icon,
            who,
            text,
        });
    }

    /// "Reconnecting (attempt n)": one line for a whole run of attempts,
    /// its number and time brought up to date by each.
    pub(crate) fn reconnecting(&mut self, attempt: u8) {
        let text = format!("Reconnecting (attempt {attempt})");
        let entries = Arc::make_mut(&mut self.entries);
        if let Some(last) = entries.back_mut()
            && last.kind == LogKind::Server
            && last.icon == RECONNECTING
        {
            last.text = text;
            last.at = now_ms();
            return;
        }
        self.push(LogKind::Server, RECONNECTING, text);
    }
}

pub(super) const RECONNECTING: &str = "sync";

/// Every icon a line has, for reading saved ones back.
const ICONS: [&str; 21] = [
    "block",
    "devices",
    "folder",
    "gavel",
    "gpp_maybe",
    "link",
    "link_off",
    "logout",
    "mic",
    "notifications_active",
    "person_add",
    "person_remove",
    "radio_button_checked",
    "restart_alt",
    "schedule",
    "swap_horiz",
    RECONNECTING,
    "update",
    "volume_off",
    "webhook",
    "wifi_off",
];

/// The icon by its name; a plain one for a name this app doesn't draw.
pub(super) fn icon(name: &str) -> &'static str {
    (ICONS.into_iter().find(|icon| *icon == name)).unwrap_or("history")
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |now| now.as_millis() as u64)
}

/// The log of a session that ended, for the next session of the same feed
/// to carry on (`Connected::log`).
#[derive(Clone, Default)]
pub(crate) struct Carried {
    /// The server's id, from its hello: another server starts a new log.
    pub(crate) server: String,
    pub(crate) log: ServerLog,
    /// Who was here when it ended. None after the server closed, when
    /// everyone went with it and the difference says nothing.
    pub(crate) members: Option<Arc<Vec<Member>>>,
    /// Keeps the log on this computer, where the session had a profile.
    pub(crate) saver: Option<super::Saver>,
}

impl Carried {
    /// What `view`'s session leaves for the next, ended by `error`.
    pub(crate) fn from_view(view: &View, server: &str, error: Option<&Error>) -> Self {
        Self {
            server: server.to_owned(),
            log: view.board.log.clone(),
            members: (!matches!(error, Some(Error::Closing(_)))).then(|| view.members.clone()),
            saver: None,
        }
    }
}

fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn detail(value: &Value) -> String {
    let text = value.as_str().map(clean).unwrap_or_default();
    if text.is_empty() {
        text
    } else {
        format!(": {text}")
    }
}

/// " by {name}" for whoever did it, or nothing when not given. The server
/// gives their account name.
fn by(view: &View, event: &Value) -> String {
    let name = event["by"].as_str().unwrap_or_default();
    let name = clean(view.name_for_account(name));
    if name.is_empty() {
        name
    } else {
        format!(" by {name}")
    }
}

/// The line for `closing`: by its `kind`, or by the reason older servers
/// give without one.
fn closing(event: &Value) -> (&'static str, String) {
    let reason = event["reason"].as_str().map(clean).unwrap_or_default();
    let kind = match event["kind"].as_str() {
        Some(kind @ ("shutdown" | "restart" | "update" | "voice_off")) => kind,
        _ => match reason.as_str() {
            "The server is shutting down." => "shutdown",
            "The server is restarting." => "restart",
            "Voice was stopped from the panel." => "voice_off",
            _ => "",
        },
    };
    match kind {
        "shutdown" => ("link_off", "The server is shutting down".into()),
        "restart" => ("restart_alt", "The server is restarting".into()),
        "update" => ("update", "The server is updating".into()),
        "voice_off" => ("volume_off", "Voice was stopped by an admin".into()),
        _ => (
            "link_off",
            format!("The server is closing{}", detail(&event["reason"])),
        ),
    }
}

/// Who came and went while this connection was down, from the lists
/// before and after. Moves and status are left out; oneself too.
fn log_outage(view: &mut View, me: u64, before: &[Member], after: &[Member]) {
    let was: HashSet<_> = before.iter().map(|m| m.id).collect();
    let is: HashSet<_> = after.iter().map(|m| m.id).collect();
    let came = after.iter().filter(|m| m.id != me && !was.contains(&m.id));
    let went = before.iter().filter(|m| m.id != me && !is.contains(&m.id));
    for (member, icon, text) in came
        .map(|m| (m, "person_add", "connected"))
        .chain(went.map(|m| (m, "person_remove", "disconnected")))
    {
        let who = LogWho {
            id: member.id,
            name: clean(member.shown()),
        };
        view.board
            .log
            .push_about(LogKind::People, icon, Some(who), text.into());
    }
}

fn channel_name<'a>(rows: &'a [Row], channel: &str) -> Option<&'a str> {
    rows.iter().find_map(|row| match row {
        Row::Voice { id, name, .. } | Row::Text { id, name, .. } if id == channel => {
            Some(name.as_str())
        }
        _ => None,
    })
}

impl Moderation {
    /// Starts the log of a new session: a new one, or `carried` on from the
    /// last session of the same feed when it was with the same server.
    /// `view.members` already holds the hello's list.
    pub(crate) fn log_start(&mut self, view: &mut View, hello: &Value, carried: Option<Carried>) {
        let name = hello["server"]["name"]
            .as_str()
            .map(clean)
            .unwrap_or_default();
        let name = if name.is_empty() { "the server" } else { &name };
        let listed = hello["members"]
            .as_array()
            .is_some_and(|members| !members.is_empty());
        self.log_known = listed;
        self.log_gone.clear();
        self.log_moved.clear();
        self.log_before = None;
        let carried = carried.filter(|c| {
            c.log.source != 0 && hello["server"]["id"].as_str() == Some(c.server.as_str())
        });
        let Some(carried) = carried else {
            view.board.log.source = NEXT_SOURCE.fetch_add(1, Ordering::Relaxed);
            view.board
                .log
                .push(LogKind::Server, "link", format!("Connected to {name}"));
            return;
        };
        view.board.log = carried.log;
        view.board
            .log
            .push(LogKind::Server, "link", format!("Reconnected to {name}"));
        let me = hello["me"]["id"].as_u64().unwrap_or(0);
        match carried.members {
            // Compared now with who the hello lists.
            Some(before) if listed => {
                let after = view.members.clone();
                log_outage(view, me, &before, &after);
            }
            // Or with the first presence, which lists everyone.
            Some(before) => self.log_before = Some(before),
            None => {}
        }
    }

    pub(crate) fn log_presence(&mut self, view: &mut View, next: Arc<Vec<Member>>, event: &Value) {
        let gone = std::mem::take(&mut self.log_gone);
        let moved = std::mem::take(&mut self.log_moved);
        if !std::mem::replace(&mut self.log_known, true) {
            // Everyone here was already here: nobody connected or joined,
            // unless it is a reconnect, which tells who came and went
            // while this connection was down.
            if let Some(before) = self.log_before.take() {
                let me = view.board.standing.me;
                log_outage(view, me, &before, &next);
            }
            view.members = next;
            return;
        }
        let before: HashMap<_, _> = view
            .members
            .iter()
            .map(|member| (member.id, member))
            .collect();
        let after: HashSet<_> = next.iter().map(|member| member.id).collect();
        let name =
            |channel: &str| clean(channel_name(&view.channels, channel).unwrap_or("a channel"));
        // The raw elements are in the same order as the validated members.
        for (member, raw) in next
            .iter()
            .zip(event["members"].as_array().into_iter().flatten())
        {
            let who = LogWho {
                id: member.id,
                name: clean(member.shown()),
            };
            // Told apart from the rest: whoever leaves stops as well.
            if let Some(old) = before.get(&member.id)
                && old.recording != member.recording
            {
                let place = if member.recording { member } else { old };
                let verb = if member.recording {
                    "started"
                } else {
                    "stopped"
                };
                let channel = place.channel_id.as_deref().map(&name);
                view.board.log.push_about(
                    LogKind::Status,
                    "radio_button_checked",
                    Some(who.clone()),
                    channel.map_or_else(
                        || format!("{verb} recording"),
                        |channel| format!("{verb} recording in {channel}"),
                    ),
                );
            }
            let (kind, icon, change) = match before.get(&member.id) {
                None => (LogKind::People, "person_add", "connected".into()),
                // Logged with who moved them (`member.moved`).
                Some(old)
                    if old.channel_id != member.channel_id
                        && moved.get(&member.id) == Some(&member.channel_id) =>
                {
                    continue;
                }
                Some(old) if old.channel_id != member.channel_id => {
                    let (icon, movement) = match (&member.channel_id, &old.channel_id) {
                        (Some(channel), _) => ("swap_horiz", format!("joined {}", name(channel))),
                        (None, Some(channel)) => ("logout", format!("left {}", name(channel))),
                        (None, None) => continue,
                    };
                    (LogKind::Moves, icon, movement)
                }
                Some(old) if old.away != member.away => (
                    LogKind::Status,
                    "schedule",
                    if member.away {
                        format!("is away{}", detail(&raw["awayMessage"]))
                    } else {
                        "is back".into()
                    },
                ),
                Some(old) if old.server_muted != member.server_muted => (
                    LogKind::Status,
                    "mic",
                    if member.server_muted {
                        "was muted by an admin"
                    } else {
                        "was unmuted by an admin"
                    }
                    .into(),
                ),
                _ => continue,
            };
            view.board.log.push_about(kind, icon, Some(who), change);
        }
        for member in view
            .members
            .iter()
            .filter(|member| !after.contains(&member.id) && !gone.contains(&member.id))
        {
            view.board.log.push_about(
                LogKind::People,
                "person_remove",
                Some(LogWho {
                    id: member.id,
                    name: clean(member.shown()),
                }),
                "disconnected".into(),
            );
        }
        view.members = next;
    }

    /// Returns true when the files event was visible and should be published.
    pub(crate) fn log_event(
        &mut self,
        view: &mut View,
        event: &Value,
        visible_channels: bool,
    ) -> bool {
        let (kind, icon, change) = match event["event"].as_str() {
            Some("files") if visible_channels => {
                let Some(name) = event["channelId"]
                    .as_str()
                    .and_then(|channel| channel_name(&view.channels, channel))
                else {
                    return false;
                };
                (
                    LogKind::Files,
                    "folder",
                    format!("Files changed in {}", clean(name)),
                )
            }
            Some("moved") => {
                let change = if let Some(channel) = event["channelId"].as_str() {
                    let name = if visible_channels {
                        channel_name(&view.channels, channel)
                    } else {
                        None
                    };
                    format!("You were moved to {}", clean(name.unwrap_or("a channel")))
                } else {
                    "You were removed from the channel".into()
                };
                // The AFK channel's move (`channel.afk`) says why in its own words.
                let why = if event["cause"] == "afk" {
                    " for being away".to_owned()
                } else {
                    detail(&event["reason"])
                };
                (LogKind::Moves, "swap_horiz", format!("{change}{why}"))
            }
            Some("voice.elsewhere") => (
                LogKind::Moves,
                "devices",
                "Voice moved to your other device".into(),
            ),
            Some("closing") => {
                let (icon, text) = closing(event);
                (LogKind::Server, icon, text)
            }
            Some("member.gone") => return self.log_gone(view, event),
            Some("member.moved") if visible_channels => return self.log_moved(view, event),
            // Own removals, kept for a log still on screen after it ends.
            Some("kicked") => (
                LogKind::Server,
                "gavel",
                format!(
                    "You were kicked{}{}",
                    by(view, event),
                    detail(&event["reason"])
                ),
            ),
            Some("banned") => (
                LogKind::Server,
                "block",
                format!(
                    "You were banned{}{}",
                    by(view, event),
                    detail(&event["reason"])
                ),
            ),
            Some("replaced") => (
                LogKind::Server,
                "devices",
                "You connected from another device".into(),
            ),
            Some("left") => (LogKind::Server, "logout", "You left the server".into()),
            // Service changes are sent by older Protocol 2 servers.
            Some("voice") if event["voice"] == "stopped" => (
                LogKind::Server,
                "volume_off",
                "The server's voice service stopped. Text chat still works.".into(),
            ),
            _ => return false,
        };
        view.board.log.push(kind, icon, change);
        true
    }

    /// The server lists a channel as having a webhook, and so gets its text
    /// keys. Said each time, or one listed for a moment would leave no trace.
    pub(crate) fn log_webhook_listed(&mut self, view: &mut View, channel: &str) {
        let name = clean(channel_name(&view.channels, channel).unwrap_or("a channel"));
        let line = format!("Webhooks can post in {name}, so this server can read its messages");
        view.board.log.push(LogKind::Server, "webhook", line);
    }

    /// The server presents another webhook device than the one pinned here:
    /// said once in a log, however often the app reconnects.
    pub(crate) fn log_webhook_key(&mut self, view: &mut View) {
        const CHANGED: &str = "This server's webhook key changed. Webhook messages it signs with the new key can't be verified here.";
        let log = &mut view.board.log;
        if log.entries.iter().all(|e| e.text != CHANGED) {
            log.push(LogKind::Server, "gpp_maybe", CHANGED.into());
        }
    }

    /// `member.gone`: someone's last session ended, and how.
    fn log_gone(&mut self, view: &mut View, event: &Value) -> bool {
        let Some(id) = event["userId"].as_u64() else {
            return false;
        };
        let given = event["username"].as_str().map(clean).unwrap_or_default();
        let given = if given.is_empty() { "Someone" } else { &given };
        let name = clean(view.author_name(id, given));
        let (icon, text) = match event["cause"].as_str() {
            Some("lost") => ("wifi_off", "lost connection".into()),
            Some("left") => ("logout", "left the server".into()),
            Some("kicked") => (
                "gavel",
                format!("was kicked{}{}", by(view, event), detail(&event["reason"])),
            ),
            Some("banned") => (
                "block",
                format!("was banned{}{}", by(view, event), detail(&event["reason"])),
            ),
            _ => ("person_remove", "disconnected".into()),
        };
        self.log_gone.insert(id);
        view.board
            .log
            .push_about(LogKind::People, icon, Some(LogWho { id, name }), text);
        true
    }

    /// `member.moved`: a moderator moved someone, told to everyone else.
    /// Only a move from or to a channel this person can see.
    fn log_moved(&mut self, view: &mut View, event: &Value) -> bool {
        let Some(id) = event["userId"].as_u64() else {
            return false;
        };
        let Some(member) = view.members.iter().find(|m| m.id == id) else {
            return false;
        };
        let to = event["channelId"].as_str();
        let text = match to {
            Some(channel) => match channel_name(&view.channels, channel) {
                Some(name) if event["cause"] == "afk" => {
                    format!("was moved to {}: away too long", clean(name))
                }
                Some(name) => format!("was moved to {}{}", clean(name), by(view, event)),
                None => return false,
            },
            None => {
                let from = member.channel_id.as_deref();
                if from.and_then(|c| channel_name(&view.channels, c)).is_none() {
                    return false;
                }
                format!("was removed from the channel{}", by(view, event))
            }
        };
        let who = LogWho {
            id,
            name: clean(member.shown()),
        };
        self.log_moved.insert(id, to.map(str::to_owned));
        view.board
            .log
            .push_about(LogKind::Moves, "swap_horiz", Some(who), text);
        true
    }

    /// The line for a session that ended with `error`, if it says something
    /// no event already said: a lost connection.
    pub(crate) fn log_end(&mut self, view: &mut View, error: &Error) {
        if matches!(error, Error::Transport | Error::Timeout) {
            view.board.log.push(
                LogKind::Server,
                "link_off",
                "Connection to the server lost".into(),
            );
        }
    }

    pub(super) fn log_poke(&mut self, view: &mut View) {
        if let Some(poke) = view.board.pokes.last() {
            view.board
                .log
                .push(LogKind::People, "notifications_active", clean(&poke.text()));
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LogPreferences {
    pub hidden: Vec<LogKind>,
    pub muted: bool,
}

impl LogPreferences {
    fn read(value: &Value) -> Self {
        let hidden = LogKind::ALL
            .into_iter()
            .filter(|kind| {
                value["logHidden"].as_array().is_some_and(|entries| {
                    entries.iter().any(|entry| {
                        entry
                            .as_str()
                            .is_some_and(|name| name.eq_ignore_ascii_case(kind.label()))
                    })
                })
            })
            .collect();
        Self {
            hidden,
            muted: value["logMuted"] == true,
        }
    }

    pub fn shows(&self, kind: LogKind) -> bool {
        !self.hidden.contains(&kind)
    }
}

fn read_preferences(path: &Path) -> io::Result<Value> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() > MAX_PREFS_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_PREFS_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_PREFS_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    serde_json::from_slice(&bytes).map_err(|_| ErrorKind::InvalidData.into())
}

fn write_preferences(root: &Path, prefs: &LogPreferences) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(
        &mut temp,
        &serde_json::json!({
            "logHidden": prefs.hidden, "logMuted": prefs.muted
        }),
    )?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(LOG_PREFS)).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}

impl NativeProfile {
    pub fn log_preferences(&self) -> LogPreferences {
        match read_preferences(&self.root.join(LOG_PREFS)) {
            Ok(value) => LogPreferences::read(&value),
            Err(e) if e.kind() == ErrorKind::NotFound => self
                .imported
                .as_ref()
                .and_then(|profile| profile.preferences.get("invid.voice.prefs"))
                .and_then(|text| serde_json::from_str(text).ok())
                .map_or_default(|value| LogPreferences::read(&value)),
            Err(_) => LogPreferences::default(),
        }
    }

    pub fn save_log_preferences(&self, prefs: &LogPreferences) -> io::Result<()> {
        write_preferences(&self.root, prefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn log_tracks_visible_changes_and_keeps_the_latest_two_hundred() {
        let mut view = View {
            channels: vec![Row::Voice {
                id: "lobby".into(),
                name: "Lobby".into(),
                details: Default::default(),
                can_connect: true,
                can_speak: true,
            }]
            .into(),
            members: Default::default(),
            board: Default::default(),
            text: Default::default(),
            voice: Default::default(),
            community: Default::default(),
        };
        let mut mod_actions = Moderation::default();
        mod_actions.log_start(&mut view, &json!({"server":{"name":"Test"}}), None);
        // The first list is who was already here, with nobody in it yet.
        mod_actions.log_presence(
            &mut view,
            Arc::default(),
            &json!({"event":"presence","members":[]}),
        );
        let mut member = json!({"id":3, "username":"Sam", "devices":1, "muted":false,
            "deafened":false, "serverMuted":false, "away":false, "admin":false});
        for (key, value) in [
            ("devices", json!(1)),
            ("channelId", json!("private-123")),
            ("away", json!(true)),
            ("devices", json!(2)),
            ("serverMuted", json!(true)),
        ] {
            member[key] = value;
            let event = json!({"event":"presence","members":[member]});
            let next = crate::session::members(&event["members"]).unwrap();
            mod_actions.log_presence(&mut view, next, &event);
        }
        let event = json!({"event":"presence","members":[]});
        mod_actions.log_presence(&mut view, Arc::default(), &event);
        let file_changed = |id| json!({"event":"files","channelId":id});
        assert!(!mod_actions.log_event(&mut view, &file_changed("private-123"), true));
        assert!(!mod_actions.log_event(&mut view, &file_changed("lobby"), false));
        assert!(mod_actions.log_event(&mut view, &file_changed("lobby"), true));
        let items = view
            .board
            .log
            .entries
            .iter()
            .map(|entry| (entry.kind, entry.icon, entry.line(0)))
            .collect::<Vec<_>>();
        let expected = [
            (LogKind::Server, "link", "Connected to Test"),
            (LogKind::People, "person_add", "Sam connected"),
            (LogKind::Moves, "swap_horiz", "Sam joined a channel"),
            (LogKind::Status, "schedule", "Sam is away"),
            (LogKind::Status, "mic", "Sam was muted by an admin"),
            (LogKind::People, "person_remove", "Sam disconnected"),
            (LogKind::Files, "folder", "Files changed in Lobby"),
        ];
        assert_eq!(
            items,
            expected.map(|(kind, icon, text)| (kind, icon, text.to_owned()))
        );
        // Sam's own view reads "You", with "is" and "was" as "are", "were".
        let sam = view.board.log.entries[1].who.as_ref().unwrap().id;
        let own: Vec<_> = view.board.log.entries.iter().map(|e| e.line(sam)).collect();
        assert_eq!(own[3], "You are away");
        assert_eq!(own[4], "You were muted by an admin");
        assert_eq!(
            view.board.log.entries[2].parts(sam),
            (Some("You".into()), "joined a channel".into())
        );
        for _ in 0..205 {
            mod_actions.log_event(&mut view, &file_changed("lobby"), true);
        }
        assert_eq!(view.board.log.entries.len(), 200);
        assert_eq!(view.board.log.entries.front().unwrap().seq, 13);
        assert_eq!(view.board.log.entries.back().unwrap().seq, 212);
    }

    #[test]
    fn people_already_online_when_you_connect_are_not_logged_as_arriving() {
        let mut view = View {
            channels: vec![Row::Voice {
                id: "lobby".into(),
                name: "Lobby".into(),
                details: Default::default(),
                can_connect: true,
                can_speak: true,
            }]
            .into(),
            members: Default::default(),
            board: Default::default(),
            text: Default::default(),
            voice: Default::default(),
            community: Default::default(),
        };
        let person = |id: u64, name: &str, channel: Option<&str>| {
            json!({"id":id, "username":name, "channelId":channel, "devices":1,
                "muted":false, "deafened":false, "serverMuted":false, "away":false,
                "admin":false})
        };
        let mut log = Moderation::default();
        let presence = |log: &mut Moderation, view: &mut View, members: Value| {
            let event = json!({"event":"presence","members":members});
            let next = crate::session::members(&event["members"]).unwrap();
            log.log_presence(view, next, &event);
        };
        let lines = |view: &View| {
            (view.board.log.entries.iter())
                .map(|entry| entry.line(1))
                .collect::<Vec<_>>()
        };
        // The native server's hello lists nobody; its first presence lists
        // everyone, Ana and Ben already sitting in Lobby.
        log.log_start(
            &mut view,
            &json!({"server":{"name":"Test"},"members":[]}),
            None,
        );
        let here = json!([
            person(1, "Me", None),
            person(2, "Ana", Some("lobby")),
            person(3, "Ben", Some("lobby")),
        ]);
        presence(&mut log, &mut view, here.clone());
        assert_eq!(lines(&view), ["Connected to Test"]);
        assert_eq!(view.members.len(), 3);
        // From then on, real changes are logged.
        let mut moved = here.clone();
        moved[0]["channelId"] = json!("lobby");
        moved.as_array_mut().unwrap().push(person(4, "Cara", None));
        presence(&mut log, &mut view, moved);
        assert_eq!(
            lines(&view),
            ["Connected to Test", "You joined Lobby", "Cara connected"]
        );
        // A hello that lists everyone is already the starting point, and
        // a reconnect starts again from its own hello (whose members the
        // session takes as the list, before the log starts).
        view.members = crate::session::members(&here).unwrap();
        log.log_start(
            &mut view,
            &json!({"server":{"name":"Test"},"members":here.clone()}),
            None,
        );
        let before = view.board.log.entries.len();
        let mut back = here.clone();
        back.as_array_mut().unwrap().push(person(5, "Dee", None));
        presence(&mut log, &mut view, back);
        assert_eq!(lines(&view)[before..], ["Dee connected"]);
    }

    #[test]
    fn preferences_round_trip_and_ignore_unknown_filters() {
        let prefs =
            LogPreferences::read(&json!({"logMuted":true,"logHidden":["moves","other","moves"]}));
        assert_eq!(
            prefs,
            LogPreferences {
                hidden: vec![LogKind::Moves],
                muted: true
            }
        );
        let dir = tempfile::tempdir().unwrap();
        write_preferences(dir.path(), &prefs).unwrap();
        let stored = read_preferences(&dir.path().join(LOG_PREFS)).unwrap();
        assert_eq!(LogPreferences::read(&stored), prefs);
    }

    fn lobby_view() -> View {
        View {
            channels: vec![Row::Voice {
                id: "lobby".into(),
                name: "Lobby".into(),
                details: Default::default(),
                can_connect: true,
                can_speak: true,
            }]
            .into(),
            members: Default::default(),
            board: Default::default(),
            text: Default::default(),
            voice: Default::default(),
            community: Default::default(),
        }
    }

    fn person(id: u64, name: &str, channel: Option<&str>) -> Value {
        json!({"id":id, "username":name, "channelId":channel, "devices":1,
            "muted":false, "deafened":false, "serverMuted":false, "away":false,
            "admin":false})
    }

    fn presence(log: &mut Moderation, view: &mut View, members: &Value) {
        let event = json!({"event":"presence","members":members});
        let next = crate::session::members(&event["members"]).unwrap();
        log.log_presence(view, next, &event);
    }

    fn lines(view: &View, me: u64) -> Vec<String> {
        (view.board.log.entries.iter())
            .map(|entry| entry.line(me))
            .collect()
    }

    fn hello(members: &Value) -> Value {
        json!({"server":{"id":"s1","name":"Test"},"me":{"id":1},"members":members})
    }

    /// A session already going, with `members` here, and its log.
    fn started(members: &Value) -> (Moderation, View) {
        let mut view = lobby_view();
        view.board.standing.me = 1;
        view.members = crate::session::members(members).unwrap();
        let mut log = Moderation::default();
        log.log_start(&mut view, &hello(members), None);
        (log, view)
    }

    #[test]
    fn member_gone_tells_how_each_person_went_and_only_once() {
        let mut here = json!([
            person(1, "Me", None),
            person(2, "Ana", Some("lobby")),
            person(3, "Ben", None),
            person(4, "Cara", None),
            person(5, "Dee", None),
            person(6, "Eve", None),
            person(7, "Fay", None),
            person(8, "Gil", None),
        ]);
        let (mut log, mut view) = started(&here);
        let gone = [
            (2, json!({"cause":"closed"})),
            (3, json!({"cause":"lost"})),
            (4, json!({"cause":"left"})),
            (
                5,
                json!({"cause":"kicked","by":"Mod","reason":"spam\u{202e}"}),
            ),
            (6, json!({"cause":"banned","by":"Mod"})),
            (7, json!({"cause":"kicked","reason":"spam"})),
            (8, json!({"cause":"vanished"})),
        ];
        for (id, mut event) in gone {
            event["event"] = json!("member.gone");
            event["userId"] = json!(id);
            let names = ["Me", "Ana", "Ben", "Cara", "Dee", "Eve", "Fay", "Gil"];
            event["username"] = json!(names[id as usize - 1]);
            assert!(log.log_event(&mut view, &event, true));
            here.as_array_mut().unwrap().retain(|m| m["id"] != id);
            presence(&mut log, &mut view, &here);
        }
        assert_eq!(
            lines(&view, 1)[1..],
            [
                "Ana disconnected",
                "Ben lost connection",
                "Cara left the server",
                "Dee was kicked by Mod: spam",
                "Eve was banned by Mod",
                "Fay was kicked: spam",
                "Gil disconnected",
            ]
        );
        assert!(
            view.board
                .log
                .entries
                .iter()
                .skip(1)
                .all(|e| e.kind == LogKind::People)
        );
        // Told apart for the voice sounds.
        let happened: Vec<_> = view
            .board
            .log
            .entries
            .iter()
            .map(LogEntry::happened)
            .collect();
        use Happened::*;
        assert_eq!(
            happened,
            [
                None,
                Some(Disconnected),
                Some(LostConnection),
                Some(Disconnected),
                Some(Kicked),
                Some(Banned),
                Some(Kicked),
                Some(Disconnected),
            ]
        );
        // What was told goes with the presence after it: a later leaving
        // is logged as before.
        assert!(log.log_gone.is_empty());
        let mut later = here.clone();
        later.as_array_mut().unwrap().push(person(9, "Hal", None));
        presence(&mut log, &mut view, &later);
        presence(&mut log, &mut view, &here);
        assert_eq!(lines(&view, 1)[8..], ["Hal connected", "Hal disconnected"]);
    }

    #[test]
    fn without_member_gone_a_leaving_reads_as_before() {
        let here = json!([person(1, "Me", None), person(2, "Ana", None)]);
        let (mut log, mut view) = started(&here);
        presence(&mut log, &mut view, &json!([person(1, "Me", None)]));
        assert_eq!(lines(&view, 1), ["Connected to Test", "Ana disconnected"]);
        // `member.moved` is never sent either: moves read as before.
        let (mut log, mut view) = started(&here);
        let moved = json!([person(1, "Me", None), person(2, "Ana", Some("lobby"))]);
        presence(&mut log, &mut view, &moved);
        assert_eq!(lines(&view, 1)[1..], ["Ana joined Lobby"]);
    }

    #[test]
    fn recordings_are_logged_with_their_channel() {
        let state = |recording: bool, channel: Option<&str>| {
            let mut ana = person(2, "Ana", channel);
            ana["recording"] = json!(recording);
            json!([person(1, "Me", Some("lobby")), ana])
        };
        let (mut log, mut view) = started(&state(false, Some("lobby")));
        for (recording, channel) in [(true, Some("lobby")), (true, Some("lobby")), (false, None)] {
            presence(&mut log, &mut view, &state(recording, channel));
        }
        assert_eq!(
            lines(&view, 2)[1..],
            [
                "You started recording in Lobby",
                "You stopped recording in Lobby",
                "You left Lobby"
            ]
        );
        assert_eq!(lines(&view, 1)[1], "Ana started recording in Lobby");
    }

    #[test]
    fn lines_use_nicknames_for_who_and_by_whom() {
        let named = |id, name: &str, nickname: &str| {
            let mut p = person(id, name, None);
            p["nickname"] = json!(nickname);
            p
        };
        let here = json!([
            person(1, "Me", None),
            named(2, "Ana", "Wren"),
            named(3, "Ben", "Boss")
        ]);
        let (mut log, mut view) = started(&here);
        let gone =
            json!({"event":"member.gone","userId":2,"username":"Ana","cause":"kicked","by":"Ben"});
        assert!(log.log_event(&mut view, &gone, true));
        assert_eq!(lines(&view, 1)[1..], ["Wren was kicked by Boss"]);
    }

    #[test]
    fn moves_by_a_moderator_name_them_once() {
        let here = json!([person(1, "Me", None), person(2, "Ana", None)]);
        let (mut log, mut view) = started(&here);
        let moved = |channel: Value| json!({"event":"member.moved","userId":2,"channelId":channel,"by":"Mod"});
        assert!(log.log_event(&mut view, &moved(json!("lobby")), true));
        presence(
            &mut log,
            &mut view,
            &json!([person(1, "Me", None), person(2, "Ana", Some("lobby"))]),
        );
        assert!(log.log_event(&mut view, &moved(Value::Null), true));
        presence(&mut log, &mut view, &here);
        // A channel this person can't see is left to the presence line.
        assert!(!log.log_event(&mut view, &moved(json!("hidden")), true));
        presence(
            &mut log,
            &mut view,
            &json!([person(1, "Me", None), person(2, "Ana", Some("hidden"))]),
        );
        // And nothing while the channels are settling.
        assert!(!log.log_event(&mut view, &moved(Value::Null), false));
        assert_eq!(
            lines(&view, 1)[1..],
            [
                "Ana was moved to Lobby by Mod",
                "Ana was removed from the channel by Mod",
                "Ana joined a channel",
            ]
        );
        let happened: Vec<_> = view
            .board
            .log
            .entries
            .iter()
            .map(LogEntry::happened)
            .collect();
        assert_eq!(
            happened[1..],
            [
                Some(Happened::MovedByOther),
                Some(Happened::MovedByOther),
                Some(Happened::Switched),
            ]
        );
        assert_eq!(
            view.board.log.entries[1].parts(2),
            (Some("You".into()), "were moved to Lobby by Mod".into())
        );
    }

    #[test]
    fn afk_moves_say_why() {
        let here = json!([person(1, "Me", None), person(2, "Ana", None)]);
        let (mut log, mut view) = started(&here);
        let afk = json!({"event":"member.moved","userId":2,"channelId":"lobby",
            "by":"AFK timeout","cause":"afk"});
        assert!(log.log_event(&mut view, &afk, true));
        let own = |cause: Value| {
            json!({"event":"moved","channelId":"lobby",
                "reason":"AFK timeout moved you to Lobby.","cause":cause})
        };
        assert!(log.log_event(&mut view, &own(json!("afk")), true));
        // Without a cause, as before.
        assert!(log.log_event(&mut view, &own(Value::Null), true));
        assert_eq!(
            lines(&view, 1)[1..],
            [
                "Ana was moved to Lobby: away too long",
                "You were moved to Lobby for being away",
                "You were moved to Lobby: AFK timeout moved you to Lobby.",
            ]
        );
    }

    #[test]
    fn the_server_closing_says_why_with_or_without_a_kind() {
        let cases = [
            (
                json!({"kind":"shutdown","reason":"x"}),
                "The server is shutting down",
            ),
            (json!({"kind":"restart"}), "The server is restarting"),
            (json!({"kind":"update"}), "The server is updating"),
            (json!({"kind":"voice_off"}), "Voice was stopped by an admin"),
            (
                json!({"reason":"The server is shutting down."}),
                "The server is shutting down",
            ),
            (
                json!({"reason":"The server is restarting."}),
                "The server is restarting",
            ),
            (
                json!({"reason":"Voice was stopped from the panel."}),
                "Voice was stopped by an admin",
            ),
            (
                json!({"reason":"Back soon\n"}),
                "The server is closing: Back soon",
            ),
            (
                json!({"kind":"later","reason":"Back soon"}),
                "The server is closing: Back soon",
            ),
            (json!({}), "The server is closing"),
        ];
        for (mut event, line) in cases {
            let (mut log, mut view) = started(&json!([]));
            event["event"] = json!("closing");
            assert!(log.log_event(&mut view, &event, true));
            let last = view.board.log.entries.back().unwrap();
            assert_eq!(
                (last.kind, last.line(1)),
                (LogKind::Server, line.to_owned())
            );
        }
        let (mut log, mut view) = started(&json!([]));
        log.log_event(&mut view, &json!({"event":"voice","voice":"stopped"}), true);
        assert_eq!(view.board.log.entries.back().unwrap().kind, LogKind::Server);
    }

    #[test]
    fn own_removals_and_a_lost_connection_are_logged() {
        let (mut log, mut view) = started(&json!([]));
        for event in [
            json!({"event":"kicked","by":"Mod","reason":"spam"}),
            json!({"event":"kicked"}),
            json!({"event":"banned","by":"Mod","reason":"spam"}),
            json!({"event":"replaced"}),
            json!({"event":"left"}),
        ] {
            assert!(log.log_event(&mut view, &event, true));
        }
        log.log_end(&mut view, &Error::Transport);
        log.log_end(&mut view, &Error::Timeout);
        // A closing already said why; a kick, a refusal or leaving too.
        log.log_end(&mut view, &Error::Closing("Bye".into()));
        log.log_end(&mut view, &Error::Kicked("spam".into()));
        log.log_end(&mut view, &Error::Left);
        assert_eq!(
            lines(&view, 1)[1..],
            [
                "You were kicked by Mod: spam",
                "You were kicked",
                "You were banned by Mod: spam",
                "You connected from another device",
                "You left the server",
                "Connection to the server lost",
                "Connection to the server lost",
            ]
        );
        assert!(
            view.board
                .log
                .entries
                .iter()
                .all(|e| e.kind == LogKind::Server)
        );
    }

    #[test]
    fn a_reconnect_carries_the_log_on() {
        let here = json!([
            person(1, "Me", Some("lobby")),
            person(2, "Ana", None),
            person(3, "Ben", None),
        ]);
        let (mut log, mut view) = started(&here);
        presence(&mut log, &mut view, &here);
        log.log_end(&mut view, &Error::Transport);
        let source = view.board.log.source;
        let mut carried = Carried::from_view(&view, "s1", Some(&Error::Transport));
        for attempt in 1..=3 {
            carried.log.reconnecting(attempt);
        }
        // The native server's hello lists nobody: its first presence is
        // compared with who was here before the drop. Ana went and Cara
        // came; this device, out of voice for now, is not news.
        let mut next = lobby_view();
        next.board.standing.me = 1;
        let mut log = Moderation::default();
        log.log_start(&mut next, &hello(&json!([])), Some(carried.clone()));
        presence(
            &mut log,
            &mut next,
            &json!([
                person(1, "Me", None),
                person(3, "Ben", None),
                person(4, "Cara", None)
            ]),
        );
        assert_eq!(next.board.log.source, source);
        assert_eq!(
            lines(&next, 1),
            [
                "Connected to Test",
                "Connection to the server lost",
                "Reconnecting (attempt 3)",
                "Reconnected to Test",
                "Cara connected",
                "Ana disconnected",
            ]
        );
        let seqs: Vec<_> = next.board.log.entries.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, [1, 2, 3, 4, 5, 6]);
        // A hello that lists everyone is compared at once.
        let mut listed = lobby_view();
        listed.members = crate::session::members(&json!([person(1, "Me", None)])).unwrap();
        Moderation::default().log_start(
            &mut listed,
            &hello(&json!([person(1, "Me", None)])),
            Some(carried.clone()),
        );
        assert_eq!(
            lines(&listed, 1)[3..],
            [
                "Reconnected to Test",
                "Ana disconnected",
                "Ben disconnected"
            ]
        );
        // After the server closed, everyone went with it: nothing to compare.
        let mut closed = carried.clone();
        closed.members = None;
        let mut after = lobby_view();
        let mut log = Moderation::default();
        log.log_start(&mut after, &hello(&json!([])), Some(closed));
        presence(&mut log, &mut after, &json!([person(1, "Me", None)]));
        assert_eq!(lines(&after, 1).last().unwrap(), "Reconnected to Test");
        // Another server starts a log of its own.
        let mut other = lobby_view();
        carried.server = "s2".into();
        Moderation::default().log_start(&mut other, &hello(&json!([])), Some(carried));
        assert_eq!(lines(&other, 1), ["Connected to Test"]);
        assert_ne!(other.board.log.source, source);
    }

    #[test]
    fn a_carried_log_still_keeps_the_latest_two_hundred() {
        let (mut log, mut view) = started(&json!([]));
        let files = json!({"event":"files","channelId":"lobby"});
        for _ in 0..250 {
            log.log_event(&mut view, &files, true);
        }
        log.log_end(&mut view, &Error::Transport);
        let mut carried = Carried::from_view(&view, "s1", Some(&Error::Transport));
        carried.log.reconnecting(1);
        carried.log.reconnecting(2);
        let mut next = lobby_view();
        Moderation::default().log_start(&mut next, &hello(&json!([])), Some(carried));
        let entries = &next.board.log.entries;
        assert_eq!(entries.len(), 200);
        assert_eq!(entries.back().unwrap().seq, 254);
        assert_eq!(entries.front().unwrap().seq, 55);
    }

    #[test]
    fn old_preferences_show_the_server_kind() {
        let old = LogPreferences::read(&json!({"logMuted":false,"logHidden":["moves","people"]}));
        assert!(old.shows(LogKind::Server));
        assert!(!old.shows(LogKind::Moves));
        let hidden = LogPreferences::read(&json!({"logHidden":["server"]}));
        assert_eq!(hidden.hidden, [LogKind::Server]);
        let dir = tempfile::tempdir().unwrap();
        write_preferences(dir.path(), &hidden).unwrap();
        let stored = read_preferences(&dir.path().join(LOG_PREFS)).unwrap();
        assert_eq!(stored["logHidden"], json!(["server"]));
        assert_eq!(LogPreferences::read(&stored), hidden);
    }
}
