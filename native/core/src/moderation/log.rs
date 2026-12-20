//! A local history of events already delivered to this connection. Server
//! log entries stay in memory and are never requested as a separate feed.
use super::Moderation;
use crate::{
    migration::NativeProfile,
    session::{Member, View},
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
}

impl LogKind {
    pub const ALL: [Self; 4] = [Self::People, Self::Moves, Self::Status, Self::Files];

    pub fn label(self) -> &'static str {
        match self {
            Self::People => "People",
            Self::Moves => "Moves",
            Self::Status => "Status",
            Self::Files => "Files",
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
    /// Changes with each core connection, including automatic reconnects.
    pub source: u64,
    pub entries: Arc<VecDeque<LogEntry>>,
}

impl ServerLog {
    fn push(&mut self, kind: LogKind, icon: &'static str, text: String) {
        self.push_about(kind, icon, None, text);
    }

    fn push_about(&mut self, kind: LogKind, icon: &'static str, who: Option<LogWho>, text: String) {
        let at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |now| now.as_millis() as u64);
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

fn channel_name<'a>(rows: &'a [Row], channel: &str) -> Option<&'a str> {
    rows.iter().find_map(|row| match row {
        Row::Voice { id, name, .. } | Row::Text { id, name, .. } if id == channel => {
            Some(name.as_str())
        }
        _ => None,
    })
}

impl Moderation {
    pub(crate) fn log_start(&mut self, view: &mut View, hello: &Value) {
        view.board.log.source = NEXT_SOURCE.fetch_add(1, Ordering::Relaxed);
        let name = hello["server"]["name"]
            .as_str()
            .map(clean)
            .unwrap_or_default();
        let name = if name.is_empty() { "the server" } else { &name };
        view.board
            .log
            .push(LogKind::People, "link", format!("Connected to {name}"));
        self.log_known = hello["members"]
            .as_array()
            .is_some_and(|members| !members.is_empty());
    }

    pub(crate) fn log_presence(&mut self, view: &mut View, next: Arc<Vec<Member>>, event: &Value) {
        if !std::mem::replace(&mut self.log_known, true) {
            // Everyone here was already here: nobody connected or joined.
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
                name: clean(&member.username),
            };
            let (kind, icon, change) = match before.get(&member.id) {
                None => (LogKind::People, "person_add", "connected".into()),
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
            .filter(|member| !after.contains(&member.id))
        {
            view.board.log.push_about(
                LogKind::People,
                "person_remove",
                Some(LogWho {
                    id: member.id,
                    name: clean(&member.username),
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
                (
                    LogKind::Moves,
                    "swap_horiz",
                    format!("{change}{}", detail(&event["reason"])),
                )
            }
            Some("voice.elsewhere") => (
                LogKind::Moves,
                "devices",
                "Voice moved to your other device".into(),
            ),
            Some("closing") => (
                LogKind::People,
                "link_off",
                format!("The server is closing{}", detail(&event["reason"])),
            ),
            // Service changes are sent by older Protocol 2 servers.
            Some("voice") if event["voice"] == "stopped" => (
                LogKind::Status,
                "volume_off",
                "The server's voice service stopped. Text chat still works.".into(),
            ),
            _ => return false,
        };
        view.board.log.push(kind, icon, change);
        true
    }

    pub(crate) fn log_security(&mut self, view: &mut View, users: &[u64]) {
        for id in users {
            let who = view
                .members
                .iter()
                .find(|member| member.id == *id)
                .map(|member| LogWho {
                    id: member.id,
                    name: clean(&member.username),
                });
            let text = if who.is_some() {
                "'s security keys changed. Check their security code."
            } else {
                "Someone's security keys changed. Check their security code."
            };
            view.board
                .log
                .push_about(LogKind::People, "warning", who, text.into());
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
        mod_actions.log_start(&mut view, &json!({"server":{"name":"Test"}}));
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
            (LogKind::People, "link", "Connected to Test"),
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
        log.log_start(&mut view, &json!({"server":{"name":"Test"},"members":[]}));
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
}
