use super::{ChannelAudio, Row};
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
    Number(NumberField, u32),
    Screenshare(bool),
    AudioMode(ChannelAudio),
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberField {
    SlowMode,
    UserLimit,
    Bitrate,
}

impl NumberField {
    pub fn label(self) -> &'static str {
        match self {
            Self::SlowMode => "Slow mode in seconds (0–21,600, 0 disables)",
            Self::UserLimit => "Voice user limit (0–99, 0 means unlimited)",
            Self::Bitrate => "Voice bitrate in kbps (16–128)",
        }
    }

    fn setting(
        self,
        value: u32,
        voice: bool,
        default: bool,
    ) -> Result<(&'static str, u32), &'static str> {
        match self {
            Self::SlowMode if value <= 21_600 => Ok(("slowmode", value)),
            Self::UserLimit if voice && !default && value <= 99 => Ok(("userLimit", value)),
            Self::Bitrate if voice && (16..=128).contains(&value) => Ok(("bitrate", value * 1_000)),
            Self::UserLimit if default => Err("The default channel must have room for everyone."),
            Self::SlowMode => Err("Enter a whole number from 0 to 21,600."),
            Self::UserLimit => Err("Enter a whole number from 0 to 99 for a voice channel."),
            Self::Bitrate => Err("Enter a whole number from 16 to 128 for a voice channel."),
        }
    }
}

pub const CHANNEL_PERMISSIONS: [(&str, &str, bool); 11] = [
    ("channel.view", "View channel", false),
    ("voice.connect", "Connect to voice", true),
    ("voice.speak", "Speak", true),
    ("voice.screenshare", "Share screen", true),
    ("text.send", "Send messages", false),
    ("text.attach", "Attach and upload files", false),
    ("text.react", "Add reactions", false),
    (
        "text.mentionEveryone",
        "Mention everyone and all roles",
        false,
    ),
    ("thread.create", "Start threads", false),
    ("text.manage", "Manage messages and files", false),
    ("text.bypassSlowmode", "Ignore slow mode", false),
];

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Override {
    pub target: String,
    pub allow: Vec<String>,
    pub deny: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelFile {
    pub id: String,
    pub channel_id: String,
    pub name: String,
    pub size: u64,
    pub uploader: FileUploader,
    #[serde(default)]
    pub meta: Value,
    /// When it went up, in milliseconds; 0 when the server did not say.
    #[serde(default)]
    pub created_at: u64,
}

/// Where an upload says how much has gone: `(sent, total)` bytes.
pub type UploadProgress = tokio::sync::watch::Receiver<(u64, u64)>;

/// A sender for `FileTransfer::Upload` and the receiver that watches it.
pub fn upload_progress() -> (tokio::sync::watch::Sender<(u64, u64)>, UploadProgress) {
    tokio::sync::watch::channel((0, 0))
}

/// A channel file going up or down. The transfer stops when the answer's
/// receiver is dropped.
pub enum FileTransfer {
    Upload {
        channel: String,
        path: std::path::PathBuf,
        max_bytes: usize,
        /// `(sent, total)` bytes of the encrypted upload, as they go.
        progress: Option<tokio::sync::watch::Sender<(u64, u64)>>,
    },
    Download {
        file: ChannelFile,
        path: std::path::PathBuf,
    },
}

impl FileTransfer {
    pub(crate) fn channel(&self) -> &str {
        match self {
            Self::Upload { channel, .. } => channel,
            Self::Download { file, .. } => &file.channel_id,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct FileUploader {
    pub id: u64,
    pub username: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ChannelFiles {
    pub files: Vec<ChannelFile>,
    pub limit: FileLimit,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FileLimit {
    pub max_bytes: Option<f64>,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    CreateChannel {
        name: String,
        kind: Kind,
        category: Option<String>,
        /// What 1.0.0's Create channel dialog also set; None leaves the
        /// server's defaults.
        setup: Setup,
    },
    EditChannel {
        id: String,
        edit: ChannelEdit,
    },
    Permissions {
        id: String,
        entry: Override,
    },
    DeleteChannel {
        id: String,
    },
    DeleteCategory {
        id: String,
    },
    ListFiles {
        channel: String,
    },
    DeleteFile {
        channel: String,
        file: String,
    },
    CreateCategory {
        name: String,
        /// One of `CATEGORY_ICONS`; None is a folder.
        icon: Option<String>,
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

/// A new channel's settings beyond its name, each sent only when set.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    pub topic: Option<String>,
    pub slowmode: Option<u32>,
    /// Voice quality in kbps (16 to 128).
    pub bitrate: Option<u32>,
    pub screenshare: Option<bool>,
    pub audio_mode: Option<ChannelAudio>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangeResult {
    pub ticket: u64,
    pub error: Option<&'static str>,
    pub files: Option<ChannelFiles>,
}

impl Change {
    pub fn requires_channel_manager(&self) -> bool {
        !matches!(self, Self::ListFiles { .. } | Self::DeleteFile { .. })
    }

    pub(crate) fn record(&self, rows: &[Row]) -> Result<(Value, &'static str), &'static str> {
        let category = |id: &str| {
            rows.iter()
                .any(|row| matches!(row, Row::Category { id: found, .. } if found == id))
                .then_some(())
                .ok_or("The category is no longer available.")
        };
        let channel = |id: &str| {
            rows.iter()
                .find_map(|row| match row {
                    Row::Voice {
                        id: found, details, ..
                    } if found == id => Some((true, details)),
                    Row::Text {
                        id: found, details, ..
                    } if found == id => Some((false, details)),
                    _ => None,
                })
                .ok_or("The channel is no longer available.")
        };
        Ok(match self {
            Self::CreateChannel {
                name,
                kind,
                category: group,
                setup,
            } => {
                if let Some(id) = group {
                    category(id)?;
                }
                let name = TextField::Name.clean(name)?;
                let voice = *kind == Kind::Voice;
                let mut request =
                    json!({"op":"channel.create","kind":kind,"name":name,"categoryId":group});
                if let Some(topic) = &setup.topic {
                    request["topic"] = json!(TextField::Topic.clean(topic)?);
                }
                if let Some(seconds) = setup.slowmode {
                    let (key, value) = NumberField::SlowMode.setting(seconds, voice, false)?;
                    request[key] = json!(value);
                }
                if let Some(kbps) = setup.bitrate {
                    let (key, value) = NumberField::Bitrate.setting(kbps, voice, false)?;
                    request[key] = json!(value);
                }
                if let Some(mode) = setup.audio_mode {
                    if !voice {
                        return Err("Only voice channels have an audio mode.");
                    }
                    request["audioMode"] = json!(mode);
                }
                match setup.screenshare {
                    Some(on) if voice => request["screenshare"] = json!(on),
                    Some(_) => return Err("Only voice channels can share screens."),
                    None => {}
                }
                (request, "Channel created.")
            }
            Self::EditChannel { id, edit } => {
                let (voice, details) = channel(id)?;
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
                    ChannelEdit::Number(field, value) => {
                        let (key, number) = field.setting(*value, voice, details.is_default)?;
                        request[key] = json!(number);
                    }
                    ChannelEdit::AudioMode(mode) if voice && details.audio_mode.is_some() => {
                        request["audioMode"] = json!(mode);
                    }
                    ChannelEdit::AudioMode(_) => {
                        return Err("Audio mode is not supported for this channel.");
                    }
                    ChannelEdit::Screenshare(enabled) if voice => {
                        request["screenshare"] = json!(enabled)
                    }
                    ChannelEdit::Screenshare(_) => {
                        return Err("Only voice channels can share screens.");
                    }
                    ChannelEdit::Default if voice && details.user_limit == 0 => {
                        request["isDefault"] = json!(true)
                    }
                    ChannelEdit::Default => {
                        return Err("Choose a voice channel with no user limit.");
                    }
                }
                (request, "Channel updated.")
            }
            Self::Permissions { id, entry } => {
                channel(id)?;
                if entry.target.is_empty()
                    || entry.target == "admin"
                    || entry.allow.iter().chain(&entry.deny).any(|key| {
                        !CHANNEL_PERMISSIONS
                            .iter()
                            .any(|&(known, _, _)| known == key)
                    })
                    || entry.allow.iter().any(|key| entry.deny.contains(key))
                {
                    return Err("Choose a role and valid channel permissions.");
                }
                (
                    json!({"op":"channel.permissions","channelId":id,"target":entry.target,
                    "allow":entry.allow,"deny":entry.deny}),
                    "Channel permissions updated.",
                )
            }
            Self::DeleteChannel { id } => {
                let (_, details) = channel(id)?;
                if details.is_default {
                    return Err("Make another voice channel the default before deleting this one.");
                }
                (
                    json!({"op":"channel.delete","channelId":id}),
                    "Channel deleted.",
                )
            }
            Self::DeleteCategory { id } => {
                category(id)?;
                (
                    json!({"op":"category.delete","categoryId":id}),
                    "Category deleted.",
                )
            }
            Self::ListFiles { channel: id } => {
                channel(id)?;
                (
                    json!({"op":"files.list","channelId":id}),
                    "Channel files loaded.",
                )
            }
            Self::DeleteFile { channel: id, file } => {
                channel(id)?;
                (
                    json!({"op":"file.delete","fileId":file}),
                    "Channel file deleted.",
                )
            }
            Self::CreateCategory { name, icon } => {
                let icon = icon.as_deref().unwrap_or("folder");
                if !CATEGORY_ICONS.iter().any(|&(known, _)| known == icon) {
                    return Err("Choose one of the category icons.");
                }
                (
                    json!({"op":"category.create","name":TextField::Name.clean(name)?,"icon":icon}),
                    "Category created.",
                )
            }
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
            icon: None,
        };
        assert_eq!(
            group.record(&rows).unwrap().0,
            json!({"op":"category.create","name":"Games","icon":"folder"})
        );
        let channel = Change::CreateChannel {
            name: "Talk".into(),
            kind: Kind::Text,
            category: Some("ca".into()),
            setup: Setup::default(),
        };
        assert_eq!(
            channel.record(&rows).unwrap().0,
            json!({"op":"channel.create","name":"Talk","kind":"text","categoryId":"ca"})
        );
        let trophy = Change::CreateCategory {
            name: "Raids".into(),
            icon: Some("emoji_events".into()),
        };
        assert_eq!(
            trophy.record(&rows).unwrap().0["icon"],
            json!("emoji_events")
        );
        let odd = Change::CreateCategory {
            name: "Raids".into(),
            icon: Some("javascript".into()),
        };
        assert!(odd.record(&rows).is_err());
        let voice = Change::CreateChannel {
            name: "Talk".into(),
            kind: Kind::Voice,
            category: None,
            setup: Setup {
                topic: Some(" Hi ".into()),
                slowmode: Some(30),
                bitrate: Some(96),
                screenshare: Some(false),
                ..Setup::default()
            },
        };
        assert_eq!(
            voice.record(&rows).unwrap().0,
            json!({"op":"channel.create","name":"Talk","kind":"voice","categoryId":null,
                "topic":"Hi","slowmode":30,"bitrate":96000,"screenshare":false})
        );
        let text_share = Change::CreateChannel {
            name: "Talk".into(),
            kind: Kind::Text,
            category: None,
            setup: Setup {
                bitrate: Some(64),
                ..Setup::default()
            },
        };
        assert!(text_share.record(&rows).is_err());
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
