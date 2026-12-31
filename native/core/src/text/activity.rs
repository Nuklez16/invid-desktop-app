//! Unread counts and notifications for text channels. Only a signed live
//! message, from a device pinned and listed now, whose live record matches
//! the archive and whose mentions agree with the server's, may raise one.
//! As in 1.0.0 (the owner's decision), a notification carries the sender's
//! name and the opened text (`Alert`), held in memory only and never
//! logged; what the desktop shows is cut to 140 characters.
use super::{AuthorKind, NativeProfile, Sealed, Shared, State, e2ee};
use crate::mentions::Mentions;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Badge {
    pub unread: usize,
    pub mentions: usize,
    /// ID of the latest notification allowed by this server's settings.
    pub alert: Option<u64>,
}

/// The latest message allowed to notify, for the desktop notification.
#[derive(Clone, PartialEq)]
pub struct Alert {
    /// Grows with each alert: show one notification per new value.
    pub seq: u64,
    pub channel: String,
    pub message_id: u64,
    pub author_id: u64,
    pub kind: AuthorKind,
    /// Cleaned for display.
    pub author: String,
    /// What a webhook called itself ([`Message::shown_name`]).
    pub shown_name: Option<String>,
    /// The opened text, on one line, without formatting markers and with
    /// spoilers hidden (`markup::plain`), mentions still as `<@id>` tokens
    /// (`session::View::notification` writes them as names).
    pub text: String,
    pub attachments: usize,
    /// It mentions this person (after suppression): play the mention sound.
    pub mentioned: bool,
}

impl std::fmt::Debug for Alert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the text.
        f.debug_struct("Alert")
            .field("seq", &self.seq)
            .field("channel", &self.channel)
            .field("message_id", &self.message_id)
            .finish_non_exhaustive()
    }
}

/// The longest text an alert keeps, in characters.
const ALERT_TEXT: usize = 600;

/// What an alert keeps of a message: one line, formatting markers out and
/// spoilers hidden, so a notification never gives one away.
fn alert_text(body: &str, kind: AuthorKind) -> String {
    let plain = super::markup::plain_with(body, kind.markup());
    crate::inbox::display_text(plain.trim(), ALERT_TEXT)
}

impl Alert {
    /// Who a notification says it is from: "ana", or "ana (webhook)".
    pub fn sender(&self, view: &crate::session::View) -> String {
        let stored = self.shown_name.as_deref().unwrap_or(&self.author);
        (self.kind).named(view.shown_author(self.kind, self.author_id, stored))
    }
}

pub(super) struct Policy {
    settings: std::sync::Mutex<crate::voice_settings::ServerNotify>,
}

impl NativeProfile {
    pub fn mute_notifications(&self) -> bool {
        self.message_prefs().muted
    }
    pub fn desktop_notifications(&self) -> bool {
        self.message_prefs().desktop
    }
}

impl Policy {
    pub(super) fn for_server(profile: Option<&NativeProfile>, server: &str) -> Self {
        Self {
            settings: std::sync::Mutex::new(
                profile.map(|p| p.server_notify(server)).unwrap_or_default(),
            ),
        }
    }
    /// Follow changed settings from now on.
    pub(super) fn set(&self, settings: crate::voice_settings::ServerNotify) {
        *self.settings.lock().unwrap_or_else(|p| p.into_inner()) = settings;
    }
    fn classify(
        &self,
        channel: &str,
        me: u64,
        roles: &[String],
        mentions: Option<&Mentions>,
    ) -> Option<Signal> {
        use crate::voice_settings::NotifyLevel;
        let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        if settings.muted_in(channel) {
            return None;
        }
        let mention = mentions.is_some_and(|m| {
            m.includes(
                me,
                roles,
                settings.suppress_everyone,
                settings.suppress_roles,
            )
        });
        let notify = match settings.level_in(channel) {
            NotifyLevel::Nothing => false,
            NotifyLevel::All => true,
            NotifyLevel::Mentions => mention,
        };
        Some(Signal { mention, notify })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Signal {
    mention: bool,
    notify: bool,
}
struct Pending {
    message: Value,
    digest: Option<[u8; 48]>,
}
#[derive(Default)]
pub(super) struct Activity {
    pending: BTreeMap<u64, Pending>,
    unseen: HashMap<String, BTreeMap<u64, Signal>>,
    markers: HashMap<String, usize>,
    pub(super) badges: Arc<HashMap<String, Badge>>,
    pub(super) alert: Option<Arc<Alert>>,
}

impl Activity {
    fn refresh(&mut self, channel: &str) {
        let mut badge = Badge {
            mentions: self.markers.get(channel).copied().unwrap_or_default(),
            ..Default::default()
        };
        if let Some(messages) = self.unseen.get(channel) {
            badge.unread = messages.len();
            badge.mentions = badge
                .mentions
                .max(messages.values().filter(|s| s.mention).count());
            badge.alert = messages
                .iter()
                .rev()
                .find(|(_, s)| s.notify)
                .map(|(id, _)| *id);
        }
        let badges = Arc::make_mut(&mut self.badges);
        if badge == Badge::default() {
            badges.remove(channel);
        } else {
            badges.insert(channel.into(), badge);
        }
    }
    pub(super) fn read(&mut self, channel: &str, id: u64, mentions: usize) {
        if mentions == 0 {
            self.markers.remove(channel);
        } else {
            self.markers.insert(channel.into(), mentions);
        }
        if let Some(rows) = self.unseen.get_mut(channel) {
            rows.retain(|n, _| *n > id);
        }
        self.refresh(channel);
    }
    /// The newest unread message counted in a channel.
    pub(super) fn newest(&self, channel: &str) -> Option<u64> {
        self.unseen.get(channel)?.keys().next_back().copied()
    }
    fn add(&mut self, channel: &str, id: u64, signal: Signal) {
        let messages = self.unseen.entry(channel.into()).or_default();
        messages.insert(id, signal);
        while messages.len() > 999 {
            messages.pop_first();
        }
        self.refresh(channel);
    }
    pub(super) fn deleted(&mut self, channel: &str, id: u64) {
        self.pending.remove(&id);
        if let Some(rows) = self.unseen.get_mut(channel) {
            rows.remove(&id);
        }
        self.refresh(channel);
    }
}

impl Shared {
    /// A wrap may still be opening on a worker. Hold a small number of
    /// encrypted records until the relevant key arrives.
    pub(super) fn incoming(
        &self,
        state: &mut State,
        channel: &str,
        message: &Value,
        digest: Option<[u8; 48]>,
    ) {
        let (Some(id), Some(author)) = (message["id"].as_u64(), message["author"]["id"].as_u64())
        else {
            return;
        };
        if author == self.me
            || id <= state.reads.get(channel).copied().unwrap_or_default()
            || message["deleted"] == true
        {
            return;
        }
        let Ok(sealed) = Sealed::deserialize(&message["sealed"]) else {
            return;
        };
        let Some(secret) = state.secrets.get(&(channel.into(), sealed.epoch)) else {
            state.activity.pending.insert(
                id,
                Pending {
                    message: message.clone(),
                    digest,
                },
            );
            while state.activity.pending.len() > 32 {
                state.activity.pending.pop_first();
            }
            return;
        };
        let Some(sender) = state.trust.pinned.get(&sealed.device).filter(|b| {
            b.user_id == author
                && state
                    .trust
                    .devices
                    .get(&sealed.device)
                    .is_some_and(|d| d.ed25519 == b.ed25519)
        }) else {
            return;
        };
        let key = e2ee::derive_key(secret, "text", channel, sealed.epoch);
        let Ok(opened) = e2ee::open(&key, channel, author, &sealed, Some(sender)) else {
            return;
        };
        if !opened.signed
            || digest.is_some_and(|d| d != opened.digest)
            || !opened.mentions.as_ref().map_or_else(
                || message["mentions"].is_null(),
                |m| m.agrees(&message["mentions"]),
            )
            || state.uids.get(&opened.uid).is_some_and(|n| *n != id)
        {
            return;
        }
        state.uids.insert(opened.uid, id);
        let roles = state
            .access
            .members
            .get(&self.me)
            .map_or(&[][..], Vec::as_slice);
        if let Some(signal) =
            self.policy
                .classify(channel, self.me, roles, opened.mentions.as_ref())
        {
            state.activity.add(channel, id, signal);
            if signal.notify {
                let seq = state.activity.alert.as_ref().map_or(0, |a| a.seq) + 1;
                state.activity.alert = Some(Arc::new(Alert {
                    seq,
                    channel: channel.to_owned(),
                    message_id: id,
                    author_id: author,
                    kind: AuthorKind::Person,
                    shown_name: None,
                    author: crate::community::display(&message["author"]["username"], 64),
                    text: alert_text(&opened.body, AuthorKind::Person),
                    attachments: opened.attachments,
                    mentioned: signal.mention,
                }));
            }
        }
    }
    pub(super) fn retry_incoming(&self, state: &mut State, channel: &str, epoch: u64) {
        let waiting = std::mem::take(&mut state.activity.pending);
        for (id, record) in waiting {
            if record.message["channelId"] == channel && record.message["sealed"]["epoch"] == epoch
            {
                self.incoming(state, channel, &record.message, record.digest);
            } else {
                state.activity.pending.insert(id, record);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn alerts_never_show_markers_or_spoilers() {
        assert_eq!(
            alert_text(
                "**gg** <@5>, the boss is ||behind you||\n> `ok`",
                AuthorKind::Person
            ),
            "gg <@5>, the boss is [spoiler] ok"
        );
        assert_eq!(alert_text("plain words", AuthorKind::Person), "plain words");
        let link = "see [the log](https://ci.example.com/7)";
        assert_eq!(alert_text(link, AuthorKind::Person), link);
        assert_eq!(alert_text(link, AuthorKind::Webhook), "see the log");
        assert!(
            alert_text(&"x".repeat(900), AuthorKind::Person)
                .chars()
                .count()
                == ALERT_TEXT
        );
    }

    #[test]
    fn notifications_respect_levels_suppression_and_mutes() {
        let p = Policy {
            settings: std::sync::Mutex::new(crate::voice_settings::ServerNotify::from_json(
                &json!({"suppressEveryone":true,"channels":{"all":{"level":"all"},"silent":{"muted":true}}}),
            )),
        };
        let roles = vec!["admin".to_owned()];
        let check = |c, s| p.classify(c, 11, &roles, Mentions::extract(s).as_ref());
        assert!(!check("default", "@everyone").unwrap().notify);
        assert!(check("default", "<@&admin>").unwrap().notify);
        assert!(!check("default", "<@12>").unwrap().notify);
        assert!(check("all", "hello").unwrap().notify);
        assert_eq!(check("silent", "<@11>"), None);
        let mut changed = p.settings.lock().unwrap().clone();
        changed.set_channel(
            "all",
            crate::voice_settings::ChannelNotify {
                level: Some(crate::voice_settings::NotifyLevel::Nothing),
                muted: false,
            },
        );
        p.set(changed);
        assert!(!p.classify("all", 11, &roles, None).unwrap().notify);
    }
    #[test]
    fn duplicate_delivery_partial_read_and_delete() {
        let mut a = Activity::default();
        for n in [10, 10, 11] {
            a.add(
                "c",
                n,
                Signal {
                    mention: n == 10,
                    notify: true,
                },
            );
        }
        assert_eq!(
            a.badges["c"],
            Badge {
                unread: 2,
                mentions: 1,
                alert: Some(11)
            }
        );
        a.read("c", 10, 0);
        assert_eq!(a.badges["c"].unread, 1);
        a.deleted("c", 11);
        assert!(a.badges.is_empty());
    }
}
