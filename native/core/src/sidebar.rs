//! Protocol 2 sidebar. A displayed permission is never a media grant.
use crate::session::{Connected, Error};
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
}
#[derive(Deserialize)]
struct Category {
    id: String,
    name: String,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Text,
    Voice,
}

#[derive(Debug, PartialEq)]
pub enum Row {
    Category(String),
    Voice {
        id: String,
        name: String,
        can_connect: bool,
        can_speak: bool,
    },
    Text {
        id: String,
        name: String,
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
    for record in events {
        match record["event"].as_str() {
            Some("channels") => channels = &record["channels"],
            Some("categories") => categories = &record["categories"],
            Some("permissions") => grants = &record["permissions"],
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
        let row = match ch.kind {
            Kind::Text => Row::Text {
                id: ch.id,
                name: ch.name,
                can_send: keys.contains("text.send"),
            },
            Kind::Voice => Row::Voice {
                id: ch.id,
                name: ch.name,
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
        rows.push(Row::Category(category.name.clone()));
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
                Row::Category("Team".into()),
                Row::Voice {
                    id: "v".into(),
                    name: "Chat".into(),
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
