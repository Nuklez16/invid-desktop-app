//! Protocol 2 sidebar. A displayed permission is never a media grant.
mod manage;
pub(crate) use manage::refusal;
pub use manage::{
    AFK_MINUTES_DEFAULT, AFK_MINUTES_MAX, CATEGORY_ICONS, CHANNEL_PERMISSIONS, Change, ChangeKind,
    ChangeResult, ChannelEdit, ChannelFile, ChannelFiles, FileLimit, FileTransfer, FileUploader,
    Kind, NumberField, Override, PASSWORD_MAX, Setup, TextField, UploadProgress, channel_password,
    permission_feature, upload_progress,
};

use crate::session::{Connected, Error};
pub use invid_engine::audio::ChannelAudio;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Channel {
    id: String,
    name: String,
    kind: Kind,
    category_id: Option<String>,
    topic: Option<String>,
    description: Option<String>,
    #[serde(default)]
    is_default: bool,
    #[serde(default)]
    user_limit: u32,
    #[serde(default)]
    slowmode: u32,
    #[serde(default)]
    bitrate: u32,
    #[serde(default)]
    screenshare: bool,
    #[serde(default)]
    audio_mode: Option<ChannelAudio>,
    /// The server never sends the password itself, only that there is one.
    #[serde(default)]
    has_password: bool,
    /// The server's one AFK channel (`channel.afk`), and its timeout.
    #[serde(default)]
    is_afk: bool,
    /// Read leniently: an odd value means the default, not a bad list.
    #[serde(default)]
    afk_minutes: Value,
}
#[derive(Deserialize)]
struct Category {
    id: String,
    name: String,
    icon: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Details {
    pub topic: String,
    pub description: String,
    pub category: Option<String>,
    pub is_default: bool,
    pub user_limit: u32,
    pub slowmode: u32,
    pub bitrate: u32,
    pub screenshare: bool,
    pub audio_mode: Option<ChannelAudio>,
    /// A voice channel that asks for a password to join (`channel.password`).
    pub has_password: bool,
    /// The server's AFK channel (`channel.afk`): minutes idle before
    /// someone is moved here. `None` on every other channel.
    pub afk: Option<u32>,
    pub can_manage_files: bool,
    pub can_upload_files: bool,
    /// This person may send messages in it, a voice channel's chat included.
    pub can_send_text: bool,
    pub overrides: Vec<Override>,
}

#[derive(Debug, PartialEq)]
pub enum Row {
    Category {
        id: String,
        name: String,
        icon: String,
    },
    Voice {
        id: String,
        name: String,
        details: Details,
        can_connect: bool,
        can_speak: bool,
    },
    Text {
        id: String,
        name: String,
        details: Details,
        can_send: bool,
    },
}

impl Connected {
    /// Merge ordered registration events into the initial hello. Reject
    /// incomplete or contradictory snapshots rather than guessing access.
    pub fn sidebar(&self) -> Result<Vec<Row>, Error> {
        snapshot(&self.hello, &self.initial_events)
    }
}

pub(crate) fn snapshot(hello: &Value, events: &[Value]) -> Result<Vec<Row>, Error> {
    let mut channels = &hello["channels"];
    let mut categories = &hello["categories"];
    let mut grants = &hello["channelPermissions"];
    let mut overrides: HashMap<String, Vec<Override>> = HashMap::new();
    for entry in hello["overrides"].as_array().into_iter().flatten() {
        if let (Some(channel), Ok(entry)) =
            (entry["channelId"].as_str(), Override::deserialize(entry))
        {
            overrides.entry(channel.to_owned()).or_default().push(entry);
        }
    }
    for record in events {
        match record["event"].as_str() {
            Some("channels") => channels = &record["channels"],
            Some("categories") => categories = &record["categories"],
            Some("permissions") => grants = &record["permissions"],
            Some("overrides") => {
                if let (Some(channel), Ok(entries)) = (
                    record["channelId"].as_str(),
                    Vec::<Override>::deserialize(&record["overrides"]),
                ) {
                    overrides.insert(channel.to_owned(), entries);
                }
            }
            _ => {}
        }
    }
    let channels = Vec::<Channel>::deserialize(channels).map_err(|_| Error::Invalid)?;
    let categories = Vec::<Category>::deserialize(categories).map_err(|_| Error::Invalid)?;
    let mut grants =
        HashMap::<String, Vec<String>>::deserialize(grants).map_err(|_| Error::Invalid)?;
    let mut groups = HashMap::new();
    let mut rows = Vec::new();
    for category in &categories {
        validate(&category.id, &category.name)?;
        if groups.insert(category.id.as_str(), Vec::new()).is_some() {
            return Err(Error::Invalid);
        }
    }
    for ch in channels {
        validate(&ch.id, &ch.name)?;
        let permissions = grants.remove(&ch.id).ok_or(Error::Invalid)?;
        let keys: HashSet<_> = permissions.iter().map(String::as_str).collect();
        if !keys.contains("channel.view") {
            return Err(Error::Invalid);
        }
        let details = Details {
            topic: ch.topic.unwrap_or_default(),
            description: ch.description.unwrap_or_default(),
            category: ch.category_id.clone(),
            is_default: ch.is_default,
            user_limit: ch.user_limit,
            slowmode: ch.slowmode,
            bitrate: ch.bitrate,
            screenshare: ch.screenshare,
            audio_mode: ch.audio_mode,
            has_password: ch.has_password && ch.kind == Kind::Voice,
            afk: (ch.is_afk && ch.kind == Kind::Voice).then(|| {
                ch.afk_minutes
                    .as_u64()
                    .and_then(|m| u32::try_from(m).ok())
                    .filter(|m| (1..=AFK_MINUTES_MAX).contains(m))
                    .unwrap_or(AFK_MINUTES_DEFAULT)
            }),
            can_manage_files: keys.contains("text.manage"),
            can_upload_files: keys.contains("text.attach"),
            can_send_text: keys.contains("text.send"),
            overrides: overrides.remove(&ch.id).unwrap_or_default(),
        };
        let row = match ch.kind {
            Kind::Text => Row::Text {
                id: ch.id,
                name: ch.name,
                details,
                can_send: keys.contains("text.send"),
            },
            Kind::Voice => Row::Voice {
                id: ch.id,
                name: ch.name,
                details,
                can_connect: keys.contains("voice.connect"),
                can_speak: keys.contains("voice.speak"),
            },
        };
        if let Some(id) = &ch.category_id {
            groups.get_mut(id.as_str()).ok_or(Error::Invalid)?.push(row);
        } else {
            rows.push(row);
        }
    }
    if !grants.is_empty() {
        return Err(Error::Invalid);
    }
    for category in &categories {
        rows.push(Row::Category {
            id: category.id.clone(),
            name: category.name.clone(),
            icon: category.icon.clone().unwrap_or_else(|| "folder".into()),
        });
        rows.extend(groups.remove(category.id.as_str()).ok_or(Error::Invalid)?);
    }
    Ok(rows)
}

fn validate(id: &str, name: &str) -> Result<(), Error> {
    if [id, name]
        .iter()
        .any(|s| s.trim().is_empty() || s.chars().any(char::is_control))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn resolve_ordered_updates_without_stale_visibility() {
        let mut hello = json!({"categories":[{"id":"cat","name":"Team"}],
            "channels":[{"id":"v","name":"Chat","kind":"voice","categoryId":"cat"}],
            "channelPermissions":{"v":["channel.view","voice.connect"]}});
        let update = json!({"event":"permissions","permissions":{"v":["channel.view"]}});
        assert_eq!(
            snapshot(&hello, &[update]).unwrap(),
            vec![
                Row::Category {
                    id: "cat".into(),
                    name: "Team".into(),
                    icon: "folder".into(),
                },
                Row::Voice {
                    id: "v".into(),
                    name: "Chat".into(),
                    details: Details {
                        category: Some("cat".into()),
                        ..Default::default()
                    },
                    can_connect: false,
                    can_speak: false
                }
            ]
        );
        for event in [
            json!({"event":"permissions","permissions":{"v":["voice.connect"]}}),
            json!({"event":"categories","categories":[]}),
            json!({"event":"channels","channels":[]}),
        ] {
            assert!(snapshot(&hello, &[event]).is_err());
        }
        let mut locked = hello.clone();
        locked["channels"][0]["hasPassword"] = json!(true);
        let rows = snapshot(&locked, &[]).unwrap();
        assert!(matches!(&rows[1], Row::Voice { details, .. } if details.has_password));
        assert!(matches!(&snapshot(&hello, &[]).unwrap()[1],
            Row::Voice { details, .. } if !details.has_password));
        let can_send = |hello: &Value| match &snapshot(hello, &[]).unwrap()[1] {
            Row::Voice { details, .. } => details.can_send_text,
            _ => panic!("not the voice channel"),
        };
        assert!(!can_send(&hello));
        let mut writes = hello.clone();
        writes["channelPermissions"]["v"] = json!(["channel.view", "text.send"]);
        assert!(can_send(&writes));
        // The AFK channel and its timeout; a voice channel only, and an odd
        // timeout reads as the default.
        let mut afk = hello.clone();
        afk["channels"][0]["isAfk"] = json!(true);
        afk["channels"][0]["afkMinutes"] = json!(30);
        let rows = snapshot(&afk, &[]).unwrap();
        assert!(matches!(&rows[1], Row::Voice { details, .. } if details.afk == Some(30)));
        afk["channels"][0]["afkMinutes"] = json!("soon");
        let rows = snapshot(&afk, &[]).unwrap();
        assert!(matches!(&rows[1], Row::Voice { details, .. } if details.afk == Some(15)));
        afk["channels"][0]["kind"] = json!("text");
        let rows = snapshot(&afk, &[]).unwrap();
        assert!(matches!(&rows[1], Row::Text { details, .. } if details.afk.is_none()));
        assert!(matches!(&snapshot(&hello, &[]).unwrap()[1],
            Row::Voice { details, .. } if details.afk.is_none()));
        let duplicate = hello["channels"][0].clone();
        hello["channels"].as_array_mut().unwrap().push(duplicate);
        assert!(snapshot(&hello, &[]).is_err());
    }
}

/// Moving onto a row takes that row's place within the same kind and category.
pub enum Destination {
    Up,
    Down,
    Row(String),
}

/// Keep other categories and kinds in their original server-order slots.
pub(crate) fn reordered(channels: &Value, source: &str, to: Destination) -> Option<Vec<String>> {
    let channels = Vec::<Channel>::deserialize(channels).ok()?;
    let moving = channels.iter().find(|c| c.id == source)?;
    let group: Vec<usize> = channels
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            (c.kind == moving.kind && c.category_id == moving.category_id).then_some(i)
        })
        .collect();
    let from = group.iter().position(|&i| channels[i].id == source)?;
    let target = match to {
        Destination::Up => from.checked_sub(1)?,
        Destination::Down => from + 1,
        Destination::Row(id) => group.iter().position(|&i| channels[i].id == id)?,
    };
    if target == from || target >= group.len() {
        return None;
    }
    let mut ids: Vec<_> = channels.into_iter().map(|c| c.id).collect();
    if from < target {
        for pair in group[from..=target].windows(2) {
            ids.swap(pair[0], pair[1]);
        }
    } else {
        for pair in group[target..=from].windows(2).rev() {
            ids.swap(pair[0], pair[1]);
        }
    }
    Some(ids)
}

#[cfg(test)]
mod movement {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_same_kind_and_category_can_trade_positions() {
        let rows = json!([
            {"id":"a","kind":"voice","name":"a"},
            {"id":"b","kind":"text","name":"b"},
            {"id":"c","kind":"voice","name":"c"},
            {"id":"d","kind":"voice","name":"d","categoryId":"team"},
            {"id":"e","kind":"voice","name":"e"}
        ]);
        use Destination::*;
        assert_eq!(
            reordered(&rows, "a", Row("e".into())).unwrap(),
            ["c", "b", "e", "d", "a"]
        );
        assert_eq!(
            reordered(&rows, "e", Up).unwrap(),
            ["a", "b", "e", "d", "c"]
        );
        assert_eq!(
            reordered(&rows, "a", Down).unwrap(),
            ["c", "b", "a", "d", "e"]
        );
        for to in [
            Up,
            Row("b".into()),
            Row("d".into()),
            Row("a".into()),
            Row("gone".into()),
        ] {
            assert!(reordered(&rows, "a", to).is_none());
        }
        assert!(reordered(&rows, "e", Down).is_none());
    }
}
