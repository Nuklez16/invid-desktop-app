//! Every sound event: what sets it off, what plays when a pack has no sound
//! for it, and the TeamSpeak `settings.ini` keys that import into it.

/// The headings of the Voice sounds list, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Connection,
    Channel,
    People,
    You,
    Chat,
    Status,
    Files,
    Server,
}

impl Group {
    pub const ALL: [Self; 8] = [
        Self::Connection,
        Self::Channel,
        Self::People,
        Self::You,
        Self::Chat,
        Self::Status,
        Self::Files,
        Self::Server,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Connection => "Connection",
            Self::Channel => "Channel",
            Self::People => "People in your channel",
            Self::You => "You",
            Self::Chat => "Chat",
            Self::Status => "Status",
            Self::Files => "Files",
            Self::Server => "Server",
        }
    }
}

/// What plays for an event when the pack has no sound of its own for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// The event's own standard tone (the 19 events from before 1.8, and
    /// recordings).
    Tone,
    /// Another event's sound, as it would play for that event (its pack
    /// sound, else its own fallback). Newer, more precise events fall back
    /// to the one that played for them before, so nothing sounds different.
    Parent(&'static str),
    /// Nothing: only a pack can give this event a sound.
    Silent,
    /// The app's bundled sound the caller supplies (direct messages).
    Bundled,
}

#[derive(Debug, PartialEq)]
pub struct Event {
    pub id: &'static str,
    pub group: Group,
    pub label: &'static str,
    /// What sets it off, in a few words (for the pack template).
    pub trigger: &'static str,
    pub fallback: Fallback,
    /// The TeamSpeak `[soundfiles]` keys that import into this event, most
    /// fitting first. A `*` stands for any run of characters.
    pub teamspeak: &'static [&'static str],
    pub(super) phrase: &'static str,
    pub(super) hz: &'static [u16],
}

impl Event {
    /// Whether it is on before the person changes anything. Events with a
    /// parent follow their parent until switched by themselves.
    pub fn on_by_default(&self) -> bool {
        !matches!(self.id, "message" | "ptt_on" | "ptt_off") && self.fallback != Fallback::Silent
    }

    pub fn parent(&self) -> Option<&'static Event> {
        match self.fallback {
            Fallback::Parent(id) => event(id),
            _ => None,
        }
    }
}

/// The event with this id.
pub fn event(id: &str) -> Option<&'static Event> {
    EVENTS.iter().find(|e| e.id == id)
}

const fn tone(
    id: &'static str,
    group: Group,
    label: &'static str,
    trigger: &'static str,
    teamspeak: &'static [&'static str],
    phrase: &'static str,
    hz: &'static [u16],
) -> Event {
    Event {
        id,
        group,
        label,
        trigger,
        fallback: Fallback::Tone,
        teamspeak,
        phrase,
        hz,
    }
}

const fn child(
    id: &'static str,
    group: Group,
    label: &'static str,
    trigger: &'static str,
    parent: &'static str,
    teamspeak: &'static [&'static str],
    phrase: &'static str,
) -> Event {
    Event {
        id,
        group,
        label,
        trigger,
        fallback: Fallback::Parent(parent),
        teamspeak,
        phrase,
        hz: &[],
    }
}

const fn silent(
    id: &'static str,
    group: Group,
    label: &'static str,
    trigger: &'static str,
    teamspeak: &'static [&'static str],
) -> Event {
    Event {
        id,
        group,
        label,
        trigger,
        fallback: Fallback::Silent,
        teamspeak,
        phrase: "",
        hz: &[],
    }
}

use Group::*;

pub const EVENTS: &[Event] = &[
    tone(
        "connected",
        Connection,
        "Connected to a server",
        "You connect to a server",
        &["CONNECTION_CONNECTED"],
        "Connected",
        &[523, 659, 784],
    ),
    tone(
        "disconnected",
        Connection,
        "Disconnected",
        "You disconnect",
        &["CONNECTION_DISCONNECTED"],
        "Disconnected",
        &[784, 659, 523],
    ),
    tone(
        "connection_lost",
        Connection,
        "Connection lost",
        "The connection drops",
        &["CONNECTION_LOST_CONNECTION"],
        "Connection lost",
        &[440, 330, 220],
    ),
    tone(
        "kicked",
        Connection,
        "You were kicked",
        "You are kicked from the server",
        &["YOU_WERE_KICKED_FROM_SERVER"],
        "You were kicked from the server",
        &[392, 311, 233],
    ),
    child(
        "banned",
        Connection,
        "You were banned",
        "You are banned from the server",
        "kicked",
        &["YOU_WERE_BANNED"],
        "You were banned from the server",
    ),
    tone(
        "channel_switched",
        Channel,
        "You changed channel",
        "You join or change channel yourself",
        &["YOU_SWITCHED_CHANNEL"],
        "Channel switched",
        &[587, 740],
    ),
    tone(
        "moved",
        Channel,
        "You were moved",
        "Someone moves you to another channel, or out of yours",
        &["YOU_WERE_MOVED*", "YOU_WERE_KICKED_FROM_CHANNEL"],
        "You were moved",
        &[587, 494, 587],
    ),
    silent(
        "channel_created",
        Channel,
        "You created a channel",
        "A channel or category you create is saved",
        &["CHANNEL_CREATED_BY_YOU"],
    ),
    silent(
        "channel_deleted",
        Channel,
        "You deleted a channel",
        "A channel or category you delete is gone",
        &["CHANNEL_DELETED_BY_YOU"],
    ),
    silent(
        "channel_edited",
        Channel,
        "You edited a channel",
        "A change you make to a channel or category is saved",
        &["CHANNEL_EDITED_BY_YOU", "CHANNEL_EDITED_*_BY_YOU"],
    ),
    silent(
        "your_channel_edited",
        Channel,
        "Your channel was edited",
        "Someone else changes the voice channel you are in",
        &["CHANNEL_EDITED_CURRENT_BY_OTHER"],
    ),
    tone(
        "user_joined",
        People,
        "Someone joined your channel",
        "Someone joins your channel, or connects straight into it",
        &[
            "CLIENT_SWITCHED_TO_CURRENT_CHANNEL*",
            "CLIENT_CONNECTION_CONNECTED_CURRENT_CHANNEL",
        ],
        "User joined your channel",
        &[660, 880],
    ),
    tone(
        "user_left",
        People,
        "Someone left your channel",
        "Someone leaves your channel for another one",
        &["CLIENT_SWITCHED_FROM_CURRENT_CHANNEL*"],
        "User left your channel",
        &[880, 660],
    ),
    tone(
        "recording_started",
        People,
        "A recording started in your channel",
        "You or someone else in your channel starts recording it",
        &[],
        "Recording started",
        &[523, 784, 523],
    ),
    tone(
        "recording_stopped",
        People,
        "A recording stopped in your channel",
        "A recording of your channel stops",
        &[],
        "Recording stopped",
        &[784, 523],
    ),
    child(
        "member_moved_in",
        People,
        "Someone was moved into your channel",
        "A moderator moves someone into your channel",
        "user_joined",
        &["CLIENT_MOVED_TO_CURRENT_CHANNEL*"],
        "User moved into your channel",
    ),
    child(
        "member_moved_out",
        People,
        "Someone was moved out of your channel",
        "A moderator moves someone out of your channel",
        "user_left",
        &[
            "CLIENT_MOVED_FROM_CURRENT_CHANNEL*",
            "CLIENT_WAS_KICKED_FROM_CHANNEL_CURRENT_CHANNEL",
        ],
        "User moved out of your channel",
    ),
    child(
        "member_disconnected",
        People,
        "Someone in your channel disconnected",
        "Someone in your channel leaves the server",
        "user_left",
        &["CLIENT_CONNECTION_DISCONNECTED_CURRENT_CHANNEL"],
        "User disconnected",
    ),
    child(
        "member_lost_connection",
        People,
        "Someone in your channel lost connection",
        "Someone in your channel drops off the server",
        "user_left",
        &["CLIENT_CONNECTION_LOST_CONNECTION_CURRENT_CHANNEL"],
        "User lost connection",
    ),
    child(
        "member_kicked",
        People,
        "Someone in your channel was kicked",
        "Someone in your channel is kicked from the server",
        "user_left",
        &["CLIENT_WAS_KICKED_FROM_SERVER_CURRENT_CHANNEL"],
        "User was kicked from the server",
    ),
    child(
        "member_banned",
        People,
        "Someone in your channel was banned",
        "Someone in your channel is banned from the server",
        "user_left",
        &["CLIENT_WAS_BANNED_CURRENT_CHANNEL"],
        "User was banned from the server",
    ),
    tone(
        "share_started",
        People,
        "A screen share started",
        "Someone starts a screen share",
        &[],
        "Screen share started",
        &[698, 880, 1047],
    ),
    tone(
        "mic_muted",
        You,
        "Microphone muted",
        "You mute your microphone",
        &["SOUND_CAPTURE_MUTED"],
        "Microphone muted",
        &[520, 390],
    ),
    tone(
        "mic_unmuted",
        You,
        "Microphone unmuted",
        "You unmute your microphone",
        &["SOUND_CAPTURE_UNMUTED"],
        "Microphone activated",
        &[390, 520],
    ),
    tone(
        "sound_muted",
        You,
        "Deafened",
        "You deafen (mute your sound)",
        &["SOUND_PLAYBACK_MUTED"],
        "Sound muted",
        &[440, 294],
    ),
    tone(
        "sound_unmuted",
        You,
        "Undeafened",
        "You undeafen",
        &["SOUND_PLAYBACK_UNMUTED"],
        "Sound resumed",
        &[294, 440],
    ),
    tone(
        "ptt_on",
        You,
        "Push-to-talk pressed",
        "You press push-to-talk",
        &["SPECIAL_MIC_CLICK_SELF_ON"],
        "",
        &[1175],
    ),
    tone(
        "ptt_off",
        You,
        "Push-to-talk released",
        "You release push-to-talk",
        &["SPECIAL_MIC_CLICK_SELF_OFF"],
        "",
        &[880],
    ),
    tone(
        "server_muted",
        You,
        "Muted by an admin",
        "An admin mutes you",
        &[],
        "You were muted",
        &[349, 262],
    ),
    tone(
        "poke",
        You,
        "You were poked",
        "Someone pokes you",
        &["OTHER_RECEIVED_POKE"],
        "You were poked",
        &[988, 1319, 988, 1319],
    ),
    silent(
        "role_added",
        You,
        "You were given a role",
        "A role is added to you",
        &["YOU_SERVERGROUP_ADDED*"],
    ),
    silent(
        "role_removed",
        You,
        "A role was taken from you",
        "A role is removed from you",
        &["YOU_SERVERGROUP_REMOVED*"],
    ),
    child(
        "test",
        You,
        "Sound test",
        "You press Play test sound in the Audio settings",
        "connected",
        &["SPECIAL_SOUND_TEST"],
        "Sound test",
    ),
    tone(
        "message",
        Chat,
        "New text message",
        "A new message arrives in a channel's chat",
        &["CHAT_RECEIVED_MESSAGE_CHANNEL"],
        "Message received",
        &[988],
    ),
    tone(
        "mention",
        Chat,
        "You were mentioned",
        "Someone mentions you",
        &[],
        "You were mentioned",
        &[784, 1175, 1568],
    ),
    silent(
        "message_sent",
        Chat,
        "You sent a message",
        "A message you send in a channel's chat is delivered",
        &["CHAT_SENT_MESSAGE_CHANNEL", "CHAT_SENT_MESSAGE_CLIENT"],
    ),
    Event {
        id: "dm_received",
        group: Chat,
        label: "New direct message",
        trigger: "A direct message arrives (Messages decides whether one plays)",
        fallback: Fallback::Bundled,
        teamspeak: &["CHAT_RECEIVED_MESSAGE_CLIENT"],
        phrase: "",
        hz: &[],
    },
    silent(
        "away_on",
        Status,
        "You are away",
        "You are set away, by hand or after being idle",
        &["STATUS_SET_AWAY"],
    ),
    silent(
        "away_off",
        Status,
        "You are back",
        "You are no longer away",
        &["STATUS_SET_PRESENT"],
    ),
    silent(
        "file_done",
        Files,
        "File transfer finished",
        "An upload or download of a channel file finishes",
        &["OTHER_FILETRANSFER_COMPLETE"],
    ),
    silent(
        "file_failed",
        Files,
        "File transfer failed",
        "An upload or download of a channel file fails",
        &["OTHER_FILETRANSFER_FAILED"],
    ),
    silent(
        "no_permission",
        Server,
        "Not allowed",
        "The server refuses something you asked for: no permission",
        &["SERVER_INSUFFICIENT_PERMISSIONS"],
    ),
    silent(
        "error",
        Server,
        "Couldn't do that",
        "The server refuses something you asked for, for another reason",
        &["SERVER_ERROR"],
    ),
];

/// Whether a TeamSpeak key fits a pattern from `Event::teamspeak`.
pub(super) fn fits(pattern: &str, key: &str) -> bool {
    match pattern.split_once('*') {
        Some((head, tail)) => {
            key.len() >= head.len() + tail.len() && key.starts_with(head) && key.ends_with(tail)
        }
        None => key == pattern,
    }
}

/// The event a TeamSpeak key imports into, and how fitting it is (0 best).
pub(super) fn teamspeak(key: &str) -> Option<(&'static str, usize)> {
    let key = key.trim().to_ascii_uppercase();
    EVENTS.iter().find_map(|e| {
        e.teamspeak
            .iter()
            .position(|p| fits(p, &key))
            .map(|rank| (e.id, rank))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_parent_is_a_toned_event_and_ids_are_unique() {
        for e in EVENTS {
            assert_eq!(EVENTS.iter().filter(|o| o.id == e.id).count(), 1);
            if let Fallback::Parent(p) = e.fallback {
                let parent = event(p).expect(p);
                assert_eq!(parent.fallback, Fallback::Tone, "{}", e.id);
                assert!(e.hz.is_empty());
            }
            if e.fallback == Fallback::Tone {
                assert!(!e.hz.is_empty(), "{}", e.id);
            }
        }
        // The 19 events from before keep their tones, and recordings have theirs.
        assert_eq!(
            EVENTS
                .iter()
                .filter(|e| e.fallback == Fallback::Tone)
                .count(),
            21
        );
    }

    #[test]
    fn teamspeak_keys_fit_one_event_each() {
        assert_eq!(teamspeak("CONNECTION_CONNECTED"), Some(("connected", 0)));
        assert_eq!(
            teamspeak("client_switched_to_current_channel_appears"),
            Some(("user_joined", 0))
        );
        assert_eq!(
            teamspeak("CLIENT_CONNECTION_CONNECTED_CURRENT_CHANNEL"),
            Some(("user_joined", 1))
        );
        assert_eq!(
            teamspeak("CHANNEL_EDITED_CURRENT_BY_YOU"),
            Some(("channel_edited", 1))
        );
        assert_eq!(
            teamspeak("CHANNEL_EDITED_CURRENT_BY_OTHER"),
            Some(("your_channel_edited", 0))
        );
        assert_eq!(
            teamspeak("YOU_WERE_MOVED_TO_DIFFERENT_CHANNEL"),
            Some(("moved", 0))
        );
        assert_eq!(teamspeak("OTHER_WHISPERLIST_EMPTY"), None);
        assert_eq!(teamspeak("CHANNEL_CREATED_BY_OTHER"), None);
        assert!(!fits("A*B", "AB_"));
        assert!(fits("A*B", "AB"));
        // No key fits two events.
        let keys: Vec<&str> = EVENTS
            .iter()
            .flat_map(|e| e.teamspeak.iter().copied())
            .collect();
        for key in keys.iter().map(|k| k.replace('*', "_X")) {
            let fitting = EVENTS
                .iter()
                .filter(|e| e.teamspeak.iter().any(|p| fits(p, &key)))
                .count();
            assert_eq!(fitting, 1, "{key}");
        }
    }
}
