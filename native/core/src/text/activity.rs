//! Only signed live messages may raise a notification. Never put their
//! bodies or sender names in the notification queue.
use super::{NativeProfile, Sealed, Shared, State, e2ee};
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

pub(super) struct Policy {
    settings: Value,
}

fn imported(profile: Option<&NativeProfile>, key: &str) -> Value {
    profile
        .and_then(|p| p.imported.as_ref())
        .and_then(|p| p.preferences.get(key))
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}

impl NativeProfile {
    pub fn message_sound(&self) -> bool {
        imported(Some(self), "invid.prefs")["sound"] != false
            && imported(Some(self), "invid.voice.prefs")["mentionSound"] != false
    }
    pub fn flash_on_message(&self) -> bool {
        imported(Some(self), "invid.prefs")["flash"] != false
    }
    pub fn mute_notifications(&self) -> bool {
        imported(Some(self), "invid.prefs")["muted"] == true
    }
    pub fn desktop_notifications(&self) -> bool {
        imported(Some(self), "invid.prefs")["desktop"] != false
    }
}

impl Policy {
    pub(super) fn for_server(profile: Option<&NativeProfile>, server: &str) -> Self {
        Self {
            settings: imported(profile, &format!("invid.voice.notify.{server}")),
        }
    }
    fn classify(
        &self,
        channel: &str,
        me: u64,
        roles: &[String],
        mentions: Option<&Mentions>,
    ) -> Option<Signal> {
        let local = &self.settings["channels"][channel];
        if self.settings["muted"] == true || local["muted"] == true {
            return None;
        }
        let mention = mentions.is_some_and(|m| {
            m.includes(
                me,
                roles,
                self.settings["suppressEveryone"] == true,
                self.settings["suppressRoles"] == true,
            )
        });
        let level = local["level"]
            .as_str()
            .filter(|s| *s != "default")
            .or_else(|| self.settings["level"].as_str());
        let notify = match level {
            Some("nothing") => false,
            Some("all") => true,
            _ => mention,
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
    fn notifications_respect_levels_suppression_and_mutes() {
        let mut p = Policy {
            settings: json!({"suppressEveryone":true,"channels":{"all":{"level":"all"},"silent":{"muted":true}}}),
        };
        let roles = vec!["admin".to_owned()];
        let check = |c, s| p.classify(c, 11, &roles, Mentions::extract(s).as_ref());
        assert!(!check("default", "@everyone").unwrap().notify);
        assert!(check("default", "<@&admin>").unwrap().notify);
        assert!(!check("default", "<@12>").unwrap().notify);
        assert!(check("all", "hello").unwrap().notify);
        assert_eq!(check("silent", "<@11>"), None);
        p.settings["channels"]["all"]["level"] = json!("nothing");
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
