//! Unread counts and notifications for text channels. Only a signed live
//! message, from a device pinned and listed now, whose live record matches
//! the archive and whose mentions agree with the server's, may raise one.
//! As in 1.0.0 (the owner's decision), a notification carries the sender's
//! name and the opened text (`Alert`), held in memory only and never
//! logged; what the desktop shows is cut to 140 characters.
use super::{
    AuthorKind, Incoming, Message, NativeProfile, Sealed, Shared, State, e2ee, listen, webhook,
};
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
    cut(&super::markup::plain_with(body, kind.markup()))
}

fn cut(plain: &str) -> String {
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
    channel: String,
    message: Value,
    digest: Option<[u8; 48]>,
    /// When it came, by this computer's clock.
    at: u64,
}
/// The most messages that wait for a key, in all, for a person.
const WAITING: usize = 32;
/// The same for a listener: in one channel, and in all.
const HEARD: usize = 256;
const HEARD_ALL: usize = 4096;

#[derive(Default)]
pub(super) struct Activity {
    /// Where a listener reads what it wasn't told.
    missed: Option<listen::Missed>,
    pending: BTreeMap<u64, Pending>,
    /// The same for what webhooks posted, apart from it: programs post fast,
    /// and would push out what people said.
    hooked: BTreeMap<u64, Pending>,
    unseen: HashMap<String, BTreeMap<u64, Signal>>,
    markers: HashMap<String, usize>,
    pub(super) badges: Arc<HashMap<String, Badge>>,
    pub(super) alert: Option<Arc<Alert>>,
}

/// What still waits when a session ends is never told.
impl Drop for Activity {
    fn drop(&mut self) {
        if let Some(missed) = &self.missed {
            missed.keys(self.pending.len() + self.hooked.len());
        }
    }
}

impl Activity {
    pub(super) fn heard_by(listener: Option<&listen::Listener>) -> Self {
        let mut activity = Self::default();
        activity.missed = listener.map(|l| l.missed());
        activity
    }
    fn wait(&mut self, id: u64, channel: &str, message: &Value, digest: Option<[u8; 48]>, at: u64) {
        let pending = Pending {
            channel: channel.to_owned(),
            message: message.clone(),
            digest,
            at,
        };
        let queue = match webhook::sealed(message) {
            true => &mut self.hooked,
            false => &mut self.pending,
        };
        queue.insert(id, pending);
        let Some(missed) = &self.missed else {
            while queue.len() > WAITING {
                queue.pop_first();
            }
            return;
        };
        let mut here = (queue.iter()).filter(|(_, p)| p.channel == channel);
        let oldest = here.next().map(|(id, _)| *id);
        let crowded = here.count() >= HEARD;
        let dropped = match crowded {
            true => oldest.and_then(|id| queue.remove(&id)),
            false if queue.len() > HEARD_ALL => queue.pop_first().map(|(_, p)| p),
            false => None,
        };
        if dropped.is_some() {
            missed.keys(1);
        }
    }
    /// Whether a message waits for a key.
    pub(super) fn waits(&self, id: u64) -> bool {
        self.pending.contains_key(&id) || self.hooked.contains_key(&id)
    }
    /// Counts a verified message, and raises `alert` if it may notify.
    fn count(&mut self, channel: &str, signal: Signal, alert: Alert) {
        self.add(channel, alert.message_id, signal);
        if signal.notify {
            let seq = self.alert.as_ref().map_or(0, |a| a.seq) + 1;
            self.alert = Some(Arc::new(Alert { seq, ..alert }));
        }
    }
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
        self.hooked.remove(&id);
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
        at: u64,
    ) {
        let (Some(id), Some(author)) = (message["id"].as_u64(), message["author"]["id"].as_u64())
        else {
            return;
        };
        if author == self.me || message["deleted"] == true {
            return;
        }
        // What was read elsewhere already counts for nothing; a listener is
        // told all the same.
        let read = id <= state.reads.get(channel).copied().unwrap_or_default();
        if read && self.listener.is_none() {
            return;
        }
        if webhook::sealed(message) {
            return self.webhook_posted(state, channel, message, (id, author), read, at);
        }
        let Ok(sealed) = Sealed::deserialize(&message["sealed"]) else {
            return;
        };
        if webhook::claimed(message) || state.webhooks.is_id(&sealed.device) {
            return;
        }
        let Some(secret) = state.secrets.get(&(channel.into(), sealed.epoch)) else {
            state.activity.wait(id, channel, message, digest, at);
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
        state.first(&opened.uid, id);
        let kind = AuthorKind::of(&message["author"]);
        let roles = state
            .access
            .members
            .get(&self.me)
            .map_or(&[][..], Vec::as_slice);
        if let Some(listener) = &self.listener {
            // An old message under a new number passes every check above once
            // this program was started again. The live group rules that out,
            // and otherwise the time it was signed. A command has to be recent
            // now, however it came: the server can hold back a live record,
            // or the key to one.
            let asks = opened.command.is_some();
            let recent = |now: u64| opened.sent_at.abs_diff(now) <= listen::RECENT_MS;
            let new = match asks {
                true => recent(super::now_ms()),
                false => digest.is_some() || recent(at),
            };
            if !new && message["editedAt"].is_null() {
                listener.missed().late();
            }
            if new && message["editedAt"].is_null() {
                let seen = state.trust.seen.get(&sealed.device);
                listener.tell((author, &opened.uid), || Incoming {
                    id,
                    channel: channel.to_owned(),
                    author_id: author,
                    kind,
                    author: crate::community::display(&message["author"]["username"], 64),
                    created_at: message["createdAt"].as_u64().unwrap_or(0),
                    sent_at: opened.sent_at,
                    live: digest.is_some(),
                    device: sealed.device.clone(),
                    device_first_seen: seen.map(|s| s.at),
                    device_added: seen.is_some_and(|s| s.added),
                    reply_to: message["replyTo"]["id"].as_u64(),
                    body: opened.body.clone(),
                    attachments: opened.attachments,
                    mentioned: (opened.mentions.as_ref())
                        .is_some_and(|m| m.includes(self.me, roles, false, false)),
                    command: (opened.command.clone())
                        .filter(|c| c.flagged(message) && kind == AuthorKind::Person),
                });
            }
        }
        if read {
            return;
        }
        if let Some(signal) =
            self.policy
                .classify(channel, self.me, roles, opened.mentions.as_ref())
        {
            // A command's words come from its record, not from its text.
            let asked = (opened.command.as_ref()).filter(|c| c.flagged(message));
            let channels = &state.access.names.channels;
            let text = match asked {
                Some(command) => cut(&command.plain(|id| channels.get(id).cloned())),
                None => alert_text(&opened.body, kind),
            };
            let alert = Alert {
                seq: 0,
                channel: channel.to_owned(),
                message_id: id,
                author_id: author,
                kind,
                shown_name: None,
                author: crate::community::display(&message["author"]["username"], 64),
                text,
                attachments: opened.attachments,
                mentioned: signal.mention,
            };
            state.activity.count(channel, signal, alert);
        }
    }

    /// A webhook's message, which counts once it is verified and its channel
    /// is listed as having a webhook. It notifies as a person's does that
    /// mentions nobody, whatever its text says.
    fn webhook_posted(
        &self,
        state: &mut State,
        channel: &str,
        message: &Value,
        (id, author): (u64, u64),
        read: bool,
        at: u64,
    ) {
        if !state.webhooks.posts_in(channel) {
            return state.activity.wait(id, channel, message, None, at);
        }
        let opened = match webhook::read(state, channel, message) {
            webhook::Read::Opened(opened) => opened,
            webhook::Read::NoKey(_) => {
                return state.activity.wait(id, channel, message, None, at);
            }
            webhook::Read::Refused => return,
        };
        if state.first(opened.uid(), id) != id {
            return;
        }
        let mut line = Message {
            author: message["author"]["username"].as_str().unwrap_or("").into(),
            ..Default::default()
        };
        let (uid, sent_at) = (opened.uid().to_owned(), opened.sent_at());
        opened.show(&mut line, message);
        if let Some(listener) = &self.listener
            && let super::Content::Text { body, .. } = &line.content
        {
            if sent_at.abs_diff(at) > listen::RECENT_MS {
                listener.missed().late();
                return;
            }
            let device = message["sealed"]["device"].as_str().unwrap_or_default();
            listener.tell((author, &uid), || Incoming {
                id,
                channel: channel.to_owned(),
                author_id: author,
                kind: line.kind,
                author: line.shown_name.clone().unwrap_or(line.author.clone()),
                created_at: message["createdAt"].as_u64().unwrap_or(0),
                sent_at,
                live: false,
                device: device.to_owned(),
                device_first_seen: None,
                device_added: false,
                reply_to: None,
                body: body.clone(),
                attachments: 0,
                mentioned: false,
                command: None,
            });
        }
        if read {
            return;
        }
        let Some(signal) = self.policy.classify(channel, self.me, &[], None) else {
            return;
        };
        let said = line.plain().unwrap_or_default();
        let alert = Alert {
            seq: 0,
            channel: channel.to_owned(),
            message_id: id,
            author_id: author,
            kind: line.kind,
            shown_name: line.shown_name,
            author: line.author,
            text: crate::inbox::display_text(said.trim(), ALERT_TEXT),
            attachments: 0,
            mentioned: false,
        };
        state.activity.count(channel, signal, alert);
    }

    /// Webhook messages that came before their channel was listed.
    pub(super) fn retry_webhooks(&self, state: &mut State) {
        for record in std::mem::take(&mut state.activity.hooked).into_values() {
            let Pending {
                channel,
                message,
                digest,
                at,
            } = record;
            self.incoming(state, &channel, &message, digest, at);
        }
    }

    pub(super) fn retry_incoming(&self, state: &mut State, channel: &str, epoch: u64) {
        let mut waiting = std::mem::take(&mut state.activity.pending);
        waiting.append(&mut state.activity.hooked);
        for (id, record) in waiting {
            if record.message["channelId"] == channel && record.message["sealed"]["epoch"] == epoch
            {
                self.incoming(state, channel, &record.message, record.digest, record.at);
            } else {
                state.activity.wait(
                    id,
                    &record.channel,
                    &record.message,
                    record.digest,
                    record.at,
                );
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
