//! Read-only Protocol 2 sidebar. A displayed permission is never a media grant.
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
#[derive(Deserialize)]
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
