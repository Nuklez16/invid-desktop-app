use super::Row;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const CATEGORY_ICONS: [(&str, &str); 16] = [
    ("folder", "Folder"),
    ("sports_esports", "Gaming"),
    ("emoji_events", "Trophy"),
    ("campaign", "Announcements"),
    ("groups", "Group"),
    ("shield", "Shield"),
    ("school", "School"),
    ("videocam", "Video"),
    ("mic", "Microphone"),
    ("star", "Star"),
    ("bolt", "Lightning"),
    ("local_fire_department", "Fire"),
    ("military_tech", "Medal"),
    ("calendar_month", "Calendar"),
    ("coffee", "Coffee"),
    ("lock", "Lock"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Text,
    Voice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    Name,
    Topic,
    Description,
}

impl TextField {
    pub fn clean(self, text: &str) -> Result<&str, &'static str> {
        let text = text.trim();
        let too_long = match self {
            Self::Name if text.is_empty() => return Err("Enter a name."),
            Self::Name => (40, "Use 40 characters or fewer for the name."),
            Self::Topic => (200, "Use 200 characters or fewer for the topic."),
            Self::Description => (2000, "Use 2,000 characters or fewer for the description."),
        };
        if text.encode_utf16().count() > too_long.0 {
            return Err(too_long.1);
        }
        if text.chars().any(|c| {
            (c.is_control() && !(self == Self::Description && c == '\n'))
                || matches!(c, '\u{200b}'..='\u{200c}' | '\u{200e}'..='\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
        }) || (self == Self::Name && text.chars().all(|c| c.is_whitespace() || c == '\u{200d}'))
        {
            return Err("Remove formatting or control characters from the text.");
        }
        Ok(text)
    }

    fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Topic => "topic",
            Self::Description => "description",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelEdit {
    Text(TextField, String),
    Category(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    CreateChannel {
        name: String,
        kind: Kind,
        category: Option<String>,
    },
    EditChannel {
        id: String,
        edit: ChannelEdit,
    },
    CreateCategory {
        name: String,
    },
    RenameCategory {
        id: String,
        name: String,
    },
    CategoryIcon {
        id: String,
        icon: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeResult {
    pub ticket: u64,
    pub error: Option<&'static str>,
}

impl Change {
    pub(crate) fn record(&self, rows: &[Row]) -> Result<(Value, &'static str), &'static str> {
        let category = |id: &str| {
            rows.iter()
                .any(|row| matches!(row, Row::Category { id: found, .. } if found == id))
                .then_some(())
                .ok_or("The category is no longer available.")
        };
        let channel = |id: &str| {
            rows.iter()
                .any(|row| {
                    matches!(row,
            Row::Voice { id: found, .. } | Row::Text { id: found, .. } if found == id)
                })
                .then_some(())
                .ok_or("The channel is no longer available.")
        };
        Ok(match self {
            Self::CreateChannel {
                name,
                kind,
                category: group,
            } => {
                if let Some(id) = group {
                    category(id)?;
                }
                let name = TextField::Name.clean(name)?;
                (
                    json!({"op":"channel.create","kind":kind,"name":name,"categoryId":group}),
                    "Channel created.",
                )
            }
            Self::EditChannel { id, edit } => {
                channel(id)?;
                let mut request = json!({"op":"channel.update","channelId":id});
                match edit {
                    ChannelEdit::Text(field, text) => {
                        request[field.key()] = json!(field.clean(text)?)
                    }
                    ChannelEdit::Category(group) => {
                        if let Some(category_id) = group {
                            category(category_id)?;
                        }
                        request["categoryId"] = json!(group);
                    }
                }
                (request, "Channel updated.")
            }
            Self::CreateCategory { name } => (
                json!({"op":"category.create","name":TextField::Name.clean(name)?,"icon":"folder"}),
                "Category created.",
            ),
            Self::RenameCategory { id, name } => {
                category(id)?;
                (
                    json!({"op":"category.update","categoryId":id,"name":TextField::Name.clean(name)?}),
                    "Category renamed.",
                )
            }
            Self::CategoryIcon { id, icon } => {
                category(id)?;
                if !CATEGORY_ICONS.iter().any(|(key, _)| key == icon) {
                    return Err("Choose an available category icon.");
                }
                (
                    json!({"op":"category.update","categoryId":id,"icon":icon}),
                    "Category icon changed.",
                )
            }
        })
    }
}

pub(crate) fn refusal(reply: &Value) -> &'static str {
    match reply["error"].as_str() {
        Some("forbidden") => "You do not have permission to manage channels.",
        Some("not_found") => "The channel or category no longer exists.",
        Some("slow_down" | "busy") => "The server is busy. Try again shortly.",
        Some("full") => "The server has reached its category limit.",
        _ => "The server refused the change.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar::Details;

    #[test]
    fn requested_edits_use_only_visible_ids_and_changed_fields() {
        let rows = [
            Row::Category {
                id: "ca".into(),
                name: "Group".into(),
                icon: "folder".into(),
            },
            Row::Text {
                id: "ch".into(),
                name: "Existing".into(),
                details: Details::default(),
                can_send: true,
            },
        ];
        let group = Change::CreateCategory {
            name: "  Games ".into(),
        };
        assert_eq!(
            group.record(&rows).unwrap().0,
            json!({"op":"category.create","name":"Games","icon":"folder"})
        );
        let channel = Change::CreateChannel {
            name: "Talk".into(),
            kind: Kind::Text,
            category: Some("ca".into()),
        };
        assert_eq!(
            channel.record(&rows).unwrap().0,
            json!({"op":"channel.create","name":"Talk","kind":"text","categoryId":"ca"})
        );
        assert!(channel.record(&[]).is_err());
        let topic = Change::EditChannel {
            id: "ch".into(),
            edit: ChannelEdit::Text(TextField::Topic, "".into()),
        };
        assert_eq!(
            topic.record(&rows).unwrap().0,
            json!({"op":"channel.update","channelId":"ch","topic":""})
        );
        let move_out = Change::EditChannel {
            id: "ch".into(),
            edit: ChannelEdit::Category(None),
        };
        assert_eq!(
            move_out.record(&rows).unwrap().0,
            json!({"op":"channel.update","channelId":"ch","categoryId":null})
        );
        assert!(topic.record(&rows[..1]).is_err());
        assert!(TextField::Name.clean(&"🏆".repeat(21)).is_err());
        assert!(TextField::Name.clean("A\u{202e}B").is_err());
        assert!(TextField::Description.clean("First\nSecond").is_ok());
    }
}
