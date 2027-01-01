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
    /// A new password for a voice channel, or `None` to remove it
    /// (`channel.password`). Without this edit the password stays as it is.
    Password(Option<String>),
    Default,
    /// Make this voice channel the server's AFK channel, or stop using it
    /// as that (`channel.afk`). Making one keeps the server's timeout.
    Afk(bool),
    /// The AFK channel's timeout in minutes (`AFK_MINUTES_MAX` at most).
    AfkMinutes(u32),
}

/// The AFK timeout a server starts with, and the longest it takes.
pub const AFK_MINUTES_DEFAULT: u32 = 15;
pub const AFK_MINUTES_MAX: u32 = 240;

/// The AFK refusals the server words itself (`invalid`), shown as it says
/// them; anything else it says is not repeated.
const AFK_REFUSALS: [&str; 7] = [
    "Only a voice channel can be the AFK channel.",
    "The default channel can't be the AFK channel; everyone lands there when they connect.",
    "A channel with a password can't be the AFK channel. Remove its password first.",
    "The AFK channel can't have a password.",
    "The AFK channel can't be the default. Stop using it as the AFK channel first.",
    "The AFK timeout must be a whole number from 1 to 240.",
    "Only the AFK channel has an AFK timeout.",
];

/// The longest channel password, in UTF-16 units as the server counts.
pub const PASSWORD_MAX: usize = 128;

/// A channel password as typed: kept exactly, at most `PASSWORD_MAX` long.
/// An empty one means none.
pub fn channel_password(text: &str) -> Result<Option<&str>, &'static str> {
    if text.is_empty() {
        return Ok(None);
    }
    if text.encode_utf16().count() > PASSWORD_MAX {
        return Err("Use 128 characters or fewer for the password.");
    }
    Ok(Some(text))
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

/// The feature a server lists when a permission does something there; None
/// for the permissions every server has.
pub fn permission_feature(key: &str) -> Option<&'static str> {
    Some(match key {
        "poll.create" => "poll.create",
        "nickname.manage" => "member.nickname",
        "invite.create" => "invite",
        crate::webhook::MANAGE => crate::webhook::FEATURE,
        "voice.record" => "voice.record",
        "voice.priority" => "voice.priority",
        "voice.whisper" => "voice.whisper",
        crate::command::USE => crate::command::FEATURE,
        _ => return None,
    })
}

pub const CHANNEL_PERMISSIONS: [(&str, &str, bool); 16] = [
    ("channel.view", "View channel", false),
    ("voice.connect", "Connect to voice", true),
    ("voice.speak", "Speak", true),
    ("voice.screenshare", "Share screen", true),
    ("voice.record", "Record", true),
    ("voice.priority", "Priority speaker", true),
    ("voice.whisper", "Whisper", true),
    ("text.send", "Send messages", false),
    ("text.attach", "Attach and upload files", false),
    ("text.react", "Add reactions", false),
    ("poll.create", "Create polls", false),
    (crate::command::USE, "Use bot commands", false),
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
    /// The name to show: the opened record's for an encrypted file (see
    /// `file_list::display_name`). Empty until core has put it there.
    #[serde(skip)]
    pub display: String,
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
    /// Several edits of one channel in one request, so they succeed or
    /// fail together.
    UpdateChannel {
        id: String,
        edits: Vec<ChannelEdit>,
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
    /// A voice channel's password (`channel.password`); never logged.
    pub password: Option<String>,
}

/// What kind of change a channel-management answer is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChangeKind {
    Create,
    Delete,
    #[default]
    Edit,
    /// Listing or deleting a channel's files.
    Files,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangeResult {
    pub ticket: u64,
    pub kind: ChangeKind,
    pub error: Option<&'static str>,
    pub files: Option<ChannelFiles>,
}

impl Change {
    pub fn kind(&self) -> ChangeKind {
        match self {
            Self::CreateChannel { .. } | Self::CreateCategory { .. } => ChangeKind::Create,
            Self::DeleteChannel { .. } | Self::DeleteCategory { .. } => ChangeKind::Delete,
            Self::ListFiles { .. } | Self::DeleteFile { .. } => ChangeKind::Files,
            Self::EditChannel { .. }
            | Self::UpdateChannel { .. }
            | Self::Permissions { .. }
            | Self::RenameCategory { .. }
            | Self::CategoryIcon { .. } => ChangeKind::Edit,
        }
    }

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
                if let Some(password) = &setup.password {
                    if !voice {
                        return Err("Only voice channels can have a password.");
                    }
                    if let Some(password) = channel_password(password)? {
                        request["password"] = json!(password);
                    }
                }
                (request, "Channel created.")
            }
            Self::EditChannel { id, edit } => {
                let (voice, details) = channel(id)?;
                if let ChannelEdit::Category(Some(group)) = edit {
                    category(group)?;
                }
                let mut request = json!({"op":"channel.update","channelId":id});
                edit.apply(&mut request, voice, details)?;
                (request, "Channel updated.")
            }
            Self::UpdateChannel { id, edits } => {
                let (voice, details) = channel(id)?;
                if edits.is_empty() {
                    return Err("Nothing changed.");
                }
                let mut request = json!({"op":"channel.update","channelId":id});
                for edit in edits {
                    if let ChannelEdit::Category(Some(group)) = edit {
                        category(group)?;
                    }
                    edit.apply(&mut request, voice, details)?;
                }
                (request, "Channel updated.")
            }
            Self::Permissions { id, entry } => {
                let (_, details) = channel(id)?;
                // What the entry holds from a newer server, or was set by a
                // newer app, stays as it is: the whole entry is sent.
                let held = (details.overrides.iter()).filter(|o| o.target == entry.target);
                let held: Vec<_> = held.flat_map(|o| o.allow.iter().chain(&o.deny)).collect();
                if entry.target.is_empty()
                    || entry.target == "admin"
                    || entry.allow.iter().chain(&entry.deny).any(|key| {
                        !held.contains(&key)
                            && !CHANNEL_PERMISSIONS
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

impl ChannelEdit {
    /// Adds this edit's field to a `channel.update` request.
    fn apply(
        &self,
        request: &mut Value,
        voice: bool,
        details: &super::Details,
    ) -> Result<(), &'static str> {
        match self {
            Self::Text(field, text) => request[field.key()] = json!(field.clean(text)?),
            Self::Category(group) => request["categoryId"] = json!(group),
            Self::Number(field, value) => {
                let (key, number) = field.setting(*value, voice, details.is_default)?;
                request[key] = json!(number);
            }
            Self::AudioMode(mode) if voice && details.audio_mode.is_some() => {
                request["audioMode"] = json!(mode);
            }
            Self::AudioMode(_) => {
                return Err("Audio mode is not supported for this channel.");
            }
            Self::Screenshare(enabled) if voice => request["screenshare"] = json!(enabled),
            Self::Screenshare(_) => {
                return Err("Only voice channels can share screens.");
            }
            Self::Password(_) if !voice => {
                return Err("Only voice channels can have a password.");
            }
            Self::Password(Some(text)) if details.afk.is_some() && !text.is_empty() => {
                return Err(AFK_REFUSALS[3]);
            }
            Self::Password(_) if details.is_default => {
                return Err(
                    "The default channel can't have a password, as everyone arrives there.",
                );
            }
            // `null` removes it; an empty one is no password too.
            Self::Password(password) => {
                request["password"] = json!(match password {
                    Some(text) => channel_password(text)?,
                    None => None,
                });
            }
            Self::Default if details.afk.is_some() => return Err(AFK_REFUSALS[4]),
            Self::Default if voice && details.user_limit == 0 && !details.has_password => {
                request["isDefault"] = json!(true)
            }
            Self::Default if details.has_password => {
                return Err("Remove this channel's password before making it the default.");
            }
            Self::Default => {
                return Err("Choose a voice channel with no user limit.");
            }
            Self::Afk(true) if !voice => return Err(AFK_REFUSALS[0]),
            Self::Afk(true) if details.is_default => return Err(AFK_REFUSALS[1]),
            Self::Afk(true) if details.has_password => return Err(AFK_REFUSALS[2]),
            Self::Afk(on) => request["isAfk"] = json!(on),
            Self::AfkMinutes(minutes) if !(1..=AFK_MINUTES_MAX).contains(minutes) => {
                return Err(AFK_REFUSALS[5]);
            }
            Self::AfkMinutes(minutes) if details.afk.is_some() || request["isAfk"] == true => {
                request["afkMinutes"] = json!(minutes)
            }
            Self::AfkMinutes(_) => return Err(AFK_REFUSALS[6]),
        }
        Ok(())
    }
}

pub(crate) fn refusal(reply: &Value) -> &'static str {
    match reply["error"].as_str() {
        Some("forbidden") => "You do not have permission to manage channels.",
        Some("not_found") => "The channel or category no longer exists.",
        Some("slow_down" | "busy") => "The server is busy. Try again shortly.",
        Some("full") => "The server has reached its category limit.",
        Some("invalid") => reply["message"]
            .as_str()
            .and_then(|said| AFK_REFUSALS.iter().find(|known| **known == said))
            .copied()
            .unwrap_or("The server refused the change."),
        _ => "The server refused the change.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidebar::Details;

    #[test]
    fn permissions_this_app_does_not_know_pass_through_where_they_were() {
        let entry = |target: &str, allow: &[&str], deny: &[&str]| Override {
            target: target.into(),
            allow: allow.iter().map(|s| s.to_string()).collect(),
            deny: deny.iter().map(|s| s.to_string()).collect(),
        };
        let rows = [Row::Text {
            id: "ch".into(),
            name: "Existing".into(),
            details: Details {
                overrides: vec![entry("mod", &["future.use"], &["future.see"])],
                ..Details::default()
            },
            can_send: true,
        }];
        let save = |entry| {
            Change::Permissions {
                id: "ch".into(),
                entry,
            }
            .record(&rows)
        };
        let changed = entry("mod", &["future.use", "text.send"], &["future.see"]);
        let record = save(changed).unwrap().0;
        assert_eq!(record["allow"], json!(["future.use", "text.send"]));
        assert_eq!(record["deny"], json!(["future.see"]));
        // Never new, nor for another role.
        assert!(save(entry("mod", &["future.other"], &[])).is_err());
        assert!(save(entry("everyone", &["future.use"], &[])).is_err());
    }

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

    #[test]
    fn passwords_are_set_removed_or_left_alone() {
        let voice = |id: &str, is_default: bool| Row::Voice {
            id: id.into(),
            name: id.into(),
            details: Details {
                is_default,
                ..Details::default()
            },
            can_connect: true,
            can_speak: true,
        };
        let rows = [
            voice("lobby", true),
            voice("den", false),
            Row::Text {
                id: "chat".into(),
                name: "chat".into(),
                details: Details::default(),
                can_send: true,
            },
        ];
        let edit = |id: &str, edits: Vec<ChannelEdit>| Change::UpdateChannel {
            id: id.into(),
            edits,
        };
        // Set: sent as typed, spaces and all, with the other changes.
        assert_eq!(
            edit(
                "den",
                vec![
                    ChannelEdit::Text(TextField::Name, "Den".into()),
                    ChannelEdit::Password(Some(" open sesame ".into())),
                ]
            )
            .record(&rows)
            .unwrap()
            .0,
            json!({"op":"channel.update","channelId":"den","name":"Den","password":" open sesame "})
        );
        // Removed: null, and an empty one is none as well.
        for removed in [None, Some(String::new())] {
            assert_eq!(
                edit("den", vec![ChannelEdit::Password(removed)])
                    .record(&rows)
                    .unwrap()
                    .0,
                json!({"op":"channel.update","channelId":"den","password":null})
            );
        }
        // Left alone: no field at all.
        let name_only = edit(
            "den",
            vec![ChannelEdit::Text(TextField::Topic, "Hi".into())],
        );
        assert!(name_only.record(&rows).unwrap().0.get("password").is_none());
        // Never on the default channel or a text channel, nor too long.
        let set = |id: &str, text: String| edit(id, vec![ChannelEdit::Password(Some(text))]);
        assert!(set("lobby", "pw".into()).record(&rows).is_err());
        assert!(set("chat", "pw".into()).record(&rows).is_err());
        assert!(set("den", "é".repeat(128)).record(&rows).is_ok());
        assert!(set("den", "😀".repeat(65)).record(&rows).is_err());
        assert!(edit("den", vec![]).record(&rows).is_err());
        // On create: optional, voice only.
        let create = |kind, password: Option<&str>| Change::CreateChannel {
            name: "Den".into(),
            kind,
            category: None,
            setup: Setup {
                password: password.map(Into::into),
                ..Setup::default()
            },
        };
        assert_eq!(
            create(Kind::Voice, Some("pw")).record(&rows).unwrap().0["password"],
            json!("pw")
        );
        for none in [None, Some("")] {
            let request = create(Kind::Voice, none).record(&rows).unwrap().0;
            assert!(request.get("password").is_none());
        }
        assert!(create(Kind::Text, Some("pw")).record(&rows).is_err());
        // A passworded channel can't become the default.
        let locked = [Row::Voice {
            id: "den".into(),
            name: "Den".into(),
            details: Details {
                has_password: true,
                ..Details::default()
            },
            can_connect: true,
            can_speak: true,
        }];
        let default = Change::EditChannel {
            id: "den".into(),
            edit: ChannelEdit::Default,
        };
        assert!(default.record(&locked).is_err());
        assert!(default.record(&rows[1..2]).is_ok());
    }

    #[test]
    fn the_afk_channel_is_set_cleared_and_timed() {
        let voice = |id: &str, details: Details| Row::Voice {
            id: id.into(),
            name: id.into(),
            details,
            can_connect: true,
            can_speak: true,
        };
        let rows = [
            voice(
                "lobby",
                Details {
                    is_default: true,
                    ..Details::default()
                },
            ),
            voice("den", Details::default()),
            voice(
                "away",
                Details {
                    afk: Some(15),
                    ..Details::default()
                },
            ),
            voice(
                "vault",
                Details {
                    has_password: true,
                    ..Details::default()
                },
            ),
            Row::Text {
                id: "chat".into(),
                name: "chat".into(),
                details: Details::default(),
                can_send: true,
            },
        ];
        let edit = |id: &str, edits: Vec<ChannelEdit>| {
            Change::UpdateChannel {
                id: id.into(),
                edits,
            }
            .record(&rows)
            .map(|(request, _)| request)
        };
        assert_eq!(
            edit("den", vec![ChannelEdit::Afk(true)]).unwrap(),
            json!({"op":"channel.update","channelId":"den","isAfk":true})
        );
        // A timeout with it, or alone on the AFK channel.
        assert_eq!(
            edit(
                "den",
                vec![ChannelEdit::Afk(true), ChannelEdit::AfkMinutes(30)]
            )
            .unwrap(),
            json!({"op":"channel.update","channelId":"den","isAfk":true,"afkMinutes":30})
        );
        assert_eq!(
            edit("away", vec![ChannelEdit::AfkMinutes(240)]).unwrap(),
            json!({"op":"channel.update","channelId":"away","afkMinutes":240})
        );
        assert_eq!(
            edit("away", vec![ChannelEdit::Afk(false)]).unwrap(),
            json!({"op":"channel.update","channelId":"away","isAfk":false})
        );
        // Refused before asking, in the server's words.
        let refused = |id: &str, e: ChannelEdit| edit(id, vec![e]).unwrap_err();
        assert_eq!(refused("chat", ChannelEdit::Afk(true)), AFK_REFUSALS[0]);
        assert_eq!(refused("lobby", ChannelEdit::Afk(true)), AFK_REFUSALS[1]);
        assert_eq!(refused("vault", ChannelEdit::Afk(true)), AFK_REFUSALS[2]);
        assert_eq!(refused("away", ChannelEdit::AfkMinutes(0)), AFK_REFUSALS[5]);
        assert_eq!(
            refused("away", ChannelEdit::AfkMinutes(241)),
            AFK_REFUSALS[5]
        );
        assert_eq!(refused("den", ChannelEdit::AfkMinutes(20)), AFK_REFUSALS[6]);
        assert_eq!(refused("away", ChannelEdit::Default), AFK_REFUSALS[4]);
        assert_eq!(
            refused("away", ChannelEdit::Password(Some("pw".into()))),
            AFK_REFUSALS[3]
        );
        assert!(edit("away", vec![ChannelEdit::Password(None)]).is_ok());
        // The server's own words come through only when known.
        for said in AFK_REFUSALS {
            assert_eq!(
                refusal(&json!({"ok":false,"error":"invalid","message":said})),
                said
            );
        }
        assert_eq!(
            refusal(&json!({"ok":false,"error":"invalid","message":"\u{202e}anything"})),
            "The server refused the change."
        );
        assert_eq!(
            refusal(&json!({"ok":false,"error":"invalid"})),
            "The server refused the change."
        );
    }
}
