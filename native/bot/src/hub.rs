//! What the session says, kept for requests and told to clients as numbered
//! events.
use crate::{say, shape};
use invid_core::{
    command::Invocation,
    session::View,
    text::{Changed, Content, Incoming, MissedCounts},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, AtomicUsize},
    },
    time::Duration,
};
use tokio::sync::{broadcast, watch};

/// How many events a client may be behind before it is let go.
pub const BEHIND: usize = 1024;

/// How many changes of members or channels are told one by one. More at once,
/// as after a reconnection on a large server, would push clients out.
const SINGLY: usize = 100;

/// The session as it is now.
#[derive(Clone, Default)]
pub struct Now {
    pub connected: bool,
    /// How many times it was tried again since it was last connected.
    pub attempt: u8,
    /// Since when it isn't connected, in ms since 1970.
    pub away_since: Option<u64>,
    /// Grows as each connection is lost, for a request that waits on one.
    pub session: u64,
    pub view: Option<Arc<View>>,
}

/// Why every client is let go.
#[derive(Clone, Debug)]
pub struct Closing {
    pub code: u16,
    pub reason: &'static str,
}

#[derive(Default)]
struct Told {
    seq: u64,
    view: Option<Arc<View>>,
    members: Option<BTreeMap<u64, Value>>,
    channels: Option<BTreeMap<String, Value>>,
}

pub struct Hub {
    pub verbose: bool,
    pub now: watch::Sender<Now>,
    pub closing: watch::Sender<Option<Closing>>,
    pub clients: AtomicUsize,
    /// Clients let go because they were behind.
    pub slow: AtomicU64,
    /// Messages the core gave up on, by its own count.
    missed: Mutex<MissedCounts>,
    told: Mutex<Told>,
    events: broadcast::Sender<Arc<str>>,
}

impl Hub {
    pub fn new(verbose: bool) -> Self {
        Self {
            verbose,
            now: watch::channel(Now {
                away_since: Some(now_ms()),
                ..Now::default()
            })
            .0,
            closing: watch::channel(None).0,
            clients: Default::default(),
            slow: Default::default(),
            missed: Default::default(),
            told: Default::default(),
            events: broadcast::channel(BEHIND).0,
        }
    }

    fn told(&self) -> MutexGuard<'_, Told> {
        self.told.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn seq(&self) -> u64 {
        self.told().seq
    }

    fn tell(&self, told: &mut Told, kind: &str, data: Value) {
        told.seq += 1;
        if self.verbose {
            let id = data.get("id").or_else(|| data.get("message"));
            say!("event {} {kind} {}", told.seq, id.unwrap_or(&Value::Null));
        }
        // Nobody may be listening.
        let _ = self.events.send(event(told.seq, kind, data));
    }

    /// READY, and every event after it. None until the first connection.
    pub fn join(&self) -> Option<(Arc<str>, broadcast::Receiver<Arc<str>>)> {
        let told = self.told();
        let view = told.view.as_ref()?;
        let data = json!({
            "api": 1,
            "version": env!("CARGO_PKG_VERSION"),
            "connected": self.now.borrow().connected,
            "self": shape::me(view),
            "server": shape::server(view),
            "commands": shape::commands(view).iter().map(|c| &c.name).collect::<Vec<_>>(),
        });
        Some((event(told.seq, "READY", data), self.events.subscribe()))
    }

    /// The session has a new view: tells what is different.
    pub fn view(&self, view: View) {
        let view = Arc::new(view);
        let mut told = self.told();
        let before = told.view.replace(view.clone());
        let was = self.now.borrow().connected;
        self.now.send_modify(|now| {
            (now.connected, now.attempt, now.away_since) = (true, 0, None);
            now.view = Some(view.clone());
        });
        if !was {
            say!("connected to {:?}", view.community.server.name);
            self.tell(&mut told, "CONNECTION", json!({"connected":true}));
        }
        let same_rows = (before.as_ref()).is_some_and(|b| Arc::ptr_eq(&b.channels, &view.channels));
        if !same_rows {
            let next = shape::channels(&view.channels);
            if let Some(old) = told.channels.replace(next.clone()) {
                self.differ(
                    &mut told,
                    &old,
                    &next,
                    [
                        "channels",
                        "CHANNEL_CREATE",
                        "CHANNEL_UPDATE",
                        "CHANNEL_DELETE",
                    ],
                );
            }
        }
        let same_people = before.as_ref().is_some_and(|b| {
            Arc::ptr_eq(&b.members, &view.members) && b.community.known == view.community.known
        });
        // The list comes a moment after each connection. Until then nobody
        // has left.
        if !same_people
            && let Some(next) = shape::members(&view)
            && let Some(old) = told.members.replace(next.clone())
        {
            self.differ(
                &mut told,
                &old,
                &next,
                ["members", "MEMBER_JOIN", "MEMBER_UPDATE", "MEMBER_LEAVE"],
            );
        }
    }

    fn differ<K: Ord>(
        &self,
        told: &mut Told,
        old: &BTreeMap<K, Value>,
        new: &BTreeMap<K, Value>,
        [what, made, changed, gone]: [&str; 4],
    ) {
        let count = (new.iter().filter(|(id, v)| old.get(id) != Some(*v))).count()
            + old.keys().filter(|id| !new.contains_key(id)).count();
        if count > SINGLY {
            return self.tell(told, "RESYNC", json!({"what":what,"count":count}));
        }
        for (id, value) in new {
            match old.get(id) {
                None => self.tell(told, made, value.clone()),
                Some(was) if was != value => self.tell(told, changed, value.clone()),
                Some(_) => {}
            }
        }
        for (id, value) in old {
            if !new.contains_key(id) {
                self.tell(told, gone, json!({"id":value["id"],"name":value["name"]}));
            }
        }
    }

    pub fn lost_connection(&self, attempt: u8) {
        let mut told = self.told();
        let was = self.now.borrow().connected;
        self.now.send_modify(|now| {
            now.session += u64::from(now.connected);
            (now.connected, now.attempt) = (false, attempt);
            now.away_since.get_or_insert_with(now_ms);
        });
        if was {
            say!("the connection was lost; trying again");
            self.tell(&mut told, "CONNECTION", json!({"connected":false}));
        } else if self.verbose || attempt == 1 {
            say!("the server can't be reached; trying again");
        }
    }

    pub fn message(&self, m: &Incoming) {
        let mut told = self.told();
        let view = told.view.clone();
        let view = view.as_deref();
        let mine = |c: &&Invocation| view.is_some_and(|v| v.board.standing.me == c.bot);
        // Only a record its sender signed and the server allowed is a
        // command. The text is never looked at.
        match m.command.as_ref().filter(mine) {
            Some(command) => {
                let known = view.map_or(&[][..], shape::commands);
                let data = shape::asked(view, m, command, known);
                self.tell(&mut told, "COMMAND", data);
            }
            None => self.tell(&mut told, "MESSAGE_CREATE", shape::incoming(view, m)),
        }
    }

    pub fn changed(&self, c: &Changed) {
        let mut told = self.told();
        if c.message.content == Content::Deleted {
            let data = json!({"id":c.message.id,"channel":c.channel});
            return self.tell(&mut told, "MESSAGE_DELETE", data);
        }
        let data = shape::message(told.view.as_deref(), &c.channel, &c.message);
        self.tell(&mut told, "MESSAGE_UPDATE", data);
    }

    pub fn missed(&self) -> MissedCounts {
        *self.missed.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The core's counts of what wasn't told.
    pub fn count_missed(&self, now: MissedCounts) {
        let before = {
            let mut missed = self.missed.lock().unwrap_or_else(|p| p.into_inner());
            std::mem::replace(&mut *missed, now)
        };
        let count = now.total().saturating_sub(before.total());
        if count == 0 {
            return;
        }
        let (full, keys, late) = (
            now.full - before.full,
            now.keys - before.keys,
            now.late - before.late,
        );
        say!(
            "{count} messages weren't told: {full} came too fast, {keys} had no key, \
             {late} were commands signed more than 5 minutes ago or by a wrong clock"
        );
        self.tell(
            &mut self.told(),
            "MESSAGES_LOST",
            json!({"count":count,"full":full,"keys":keys,"late":late,"total":now.total()}),
        );
    }

    /// Waits for `found` in the view of one connection, and says whether it
    /// came.
    pub async fn until(
        &self,
        session: u64,
        limit: Duration,
        found: impl Fn(&View) -> bool,
    ) -> bool {
        let mut now = self.now.subscribe();
        let wait =
            now.wait_for(|now| now.session != session || now.view.as_deref().is_some_and(&found));
        let came = tokio::time::timeout(limit, wait).await;
        matches!(came, Ok(Ok(now)) if now.session == session)
    }

    /// The last event, after which every client is let go.
    pub fn end(&self, last: Option<(&str, Value)>, closing: Closing) {
        if let Some((kind, data)) = last {
            self.tell(&mut self.told(), kind, data);
        }
        self.now.send_modify(|now| {
            now.session += 1;
            now.connected = false;
            now.away_since.get_or_insert_with(now_ms);
        });
        self.closing.send_replace(Some(closing));
    }
}

pub fn now_ms() -> u64 {
    (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH))
        .map_or(0, |d| d.as_millis() as u64)
}

fn event(seq: u64, kind: &str, data: Value) -> Arc<str> {
    json!({"seq":seq,"type":kind,"data":data})
        .to_string()
        .into()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::shape::tests::{known, online, said, view};
    use invid_core::{sidebar::Row, text::Message};

    const BOT: u64 = 1 << 52;

    pub fn next(events: &mut broadcast::Receiver<Arc<str>>) -> Option<(u64, String, Value)> {
        let v: Value = serde_json::from_str(&events.try_recv().ok()?).unwrap();
        let kind = v["type"].as_str().unwrap().to_owned();
        Some((v["seq"].as_u64().unwrap(), kind, v["data"].clone()))
    }

    fn mine(
        members: Vec<invid_core::session::Member>,
        all: Option<Vec<invid_core::community::KnownMember>>,
    ) -> View {
        let mut v = view(members, all);
        v.board.standing.me = BOT;
        v
    }

    fn kinds(events: &mut broadcast::Receiver<Arc<str>>) -> Vec<String> {
        std::iter::from_fn(|| next(events))
            .map(|(_, k, d)| format!("{k} {}", d["id"]))
            .collect()
    }

    #[test]
    fn events_are_numbered_from_ready_on() {
        let hub = Hub::new(false);
        assert!(hub.join().is_none());
        hub.view(mine(vec![], None));
        let (ready, mut events) = hub.join().unwrap();
        let ready: Value = serde_json::from_str(&ready).unwrap();
        assert_eq!(
            (&ready["type"], &ready["data"]["self"]["id"]),
            (&json!("READY"), &json!(BOT))
        );
        hub.message(&said(None));
        let (seq, kind, data) = next(&mut events).unwrap();
        assert_eq!(
            (seq, kind.as_str()),
            (ready["seq"].as_u64().unwrap() + 1, "MESSAGE_CREATE")
        );
        assert_eq!(data["content"], "/roll sides:20");
        let mut counts = MissedCounts::default();
        hub.count_missed(counts);
        assert!(next(&mut events).is_none());
        (counts.full, counts.late) = (1, 2);
        hub.count_missed(counts);
        counts.keys = 4;
        hub.count_missed(counts);
        for data in [
            json!({"count":3,"full":1,"keys":0,"late":2,"total":3}),
            json!({"count":4,"full":0,"keys":4,"late":0,"total":7}),
        ] {
            let (_, kind, told) = next(&mut events).unwrap();
            assert_eq!((kind.as_str(), told), ("MESSAGES_LOST", data));
        }
        assert_eq!(hub.missed(), counts);

        // Since when it is away stays as it was through each new try.
        let since = || hub.now.borrow().away_since;
        assert_eq!(since(), None);
        hub.lost_connection(1);
        let lost = since();
        assert!(lost.is_some());
        hub.now.send_modify(|now| now.away_since = Some(7));
        hub.lost_connection(2);
        assert_eq!(since(), Some(7));
    }

    #[test]
    fn only_a_verified_command_for_this_bot_is_a_command() {
        let hub = Hub::new(false);
        hub.view(mine(vec![], None));
        let (_, mut events) = hub.join().unwrap();
        let to = |bot| {
            said(Some(Invocation {
                bot,
                name: "roll".into(),
                args: vec![],
            }))
        };
        hub.message(&said(None));
        hub.message(&to(BOT + 1));
        hub.message(&to(BOT));
        let told: Vec<_> = std::iter::from_fn(|| next(&mut events))
            .map(|e| e.1)
            .collect();
        assert_eq!(told, ["MESSAGE_CREATE", "MESSAGE_CREATE", "COMMAND"]);
    }

    #[test]
    fn people_come_and_go_but_not_with_the_connection() {
        let hub = Hub::new(false);
        hub.view(mine(vec![online(5, "ana")], None));
        let (_, mut events) = hub.join().unwrap();
        hub.view(mine(
            vec![online(5, "ana")],
            Some(vec![known(5, "ana"), known(6, "sam")]),
        ));
        assert_eq!(kinds(&mut events), [""; 0]);
        hub.lost_connection(1);
        // Back, but not told yet who there is.
        hub.view(mine(vec![], None));
        assert_eq!(kinds(&mut events), ["CONNECTION null", "CONNECTION null"]);
        hub.view(mine(vec![], Some(vec![known(5, "ana"), known(7, "kim")])));
        assert_eq!(
            kinds(&mut events),
            ["MEMBER_UPDATE 5", "MEMBER_JOIN 7", "MEMBER_LEAVE 6"]
        );
        assert_eq!(hub.now.borrow().session, 1);
    }

    #[test]
    fn many_changes_at_once_are_one_event() {
        let hub = Hub::new(false);
        let people = |n: u64| Some((1..=n).map(|id| known(id, "someone")).collect());
        hub.view(mine(vec![], people(1)));
        let (_, mut events) = hub.join().unwrap();
        hub.view(mine(vec![], people(3000)));
        let (_, kind, data) = next(&mut events).unwrap();
        assert_eq!(kind, "RESYNC");
        assert_eq!(data, json!({"what":"members","count":2999}));
        assert!(next(&mut events).is_none());
        hub.view(mine(vec![], people(3001)));
        assert_eq!(kinds(&mut events), ["MEMBER_JOIN 3001"]);
    }

    #[test]
    fn channels_are_told_as_they_change() {
        let hub = Hub::new(false);
        let rows = |list: &[(&str, &str)]| {
            let mut v = mine(vec![], None);
            let row = |(id, name): &(&str, &str)| Row::Text {
                id: (*id).into(),
                name: (*name).into(),
                details: Default::default(),
                can_send: true,
            };
            v.channels = Arc::new(list.iter().map(row).collect());
            v
        };
        hub.view(rows(&[("a", "news"), ("b", "talk")]));
        let (_, mut events) = hub.join().unwrap();
        hub.view(rows(&[("a", "old news"), ("c", "new")]));
        let told = kinds(&mut events);
        assert_eq!(
            told,
            [
                r#"CHANNEL_UPDATE "a""#,
                r#"CHANNEL_CREATE "c""#,
                r#"CHANNEL_DELETE "b""#
            ]
        );
    }

    #[test]
    fn a_deleted_message_leaves_only_its_number() {
        let hub = Hub::new(false);
        hub.view(mine(vec![], None));
        let (_, mut events) = hub.join().unwrap();
        let mut change = Changed {
            channel: "c".into(),
            message: Message {
                id: 4,
                content: Content::Deleted,
                ..Default::default()
            },
        };
        hub.changed(&change);
        let (_, kind, data) = next(&mut events).unwrap();
        assert_eq!(
            (kind.as_str(), data),
            ("MESSAGE_DELETE", json!({"id":4,"channel":"c"}))
        );
        change.message.content = Content::Waiting;
        hub.changed(&change);
        assert_eq!(next(&mut events).unwrap().1, "MESSAGE_UPDATE");
    }
}
