//! New messages one by one, for a program that acts on them (a bot). The
//! view shows the open channel as it is now, so what comes in others, or two
//! at once, can't be read from it.
use super::{AuthorKind, Message, REFETCH, Shared, State};
use crate::command::Invocation;
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

/// How far a message's own time may lie from this computer's. For a command
/// it always counts, as it is told; for words only where the live group
/// doesn't show that they are new, as they come.
pub(super) const RECENT_MS: u64 = 5 * 60 * 1000;
/// Messages waiting to be taken before further ones are dropped.
const QUEUE: usize = 1024;
/// How long a message's number is remembered, so none is told twice: past
/// this a repeated command is refused for its age, also one that was signed by
/// a clock ahead of this one.
const REMEMBERED_MS: u64 = 2 * RECENT_MS;
/// The numbers remembered at least, and at most.
const SEEN: usize = 8192;
const SEEN_MAX: usize = 65_536;
/// How often a channel's keys are asked for while a message waits for one.
const TRIES: usize = 6;

/// A new message by someone else, whose sender was verified. Edits, deletions
/// and what was said before this session are never told.
#[derive(Clone, PartialEq)]
pub struct Incoming {
    pub id: u64,
    /// The channel or thread it is in.
    pub channel: String,
    pub author_id: u64,
    pub kind: AuthorKind,
    /// Their account name, or what a webhook called itself.
    pub author: String,
    /// When the server took it, in ms since the epoch.
    pub created_at: u64,
    /// When its sender signed it, by their clock. A command is told only
    /// within 5 minutes of it.
    pub sent_at: u64,
    /// It came through the live group, not from the archive alone.
    pub live: bool,
    /// The device that signed it.
    pub device: String,
    /// When this bot first saw that device, by this computer's clock, over
    /// every start with the same folder. None for a webhook's, and for one
    /// kept from before this was noted.
    pub device_first_seen: Option<u64>,
    /// Its person already had another device here when this one came. Someone
    /// who sets up a new computer has one, and so has a dishonest server that
    /// adds a device of its own in their name.
    pub device_added: bool,
    pub reply_to: Option<u64>,
    pub body: String,
    pub attachments: usize,
    /// It mentions the listener: itself, a role it has, or everyone.
    pub mentioned: bool,
    /// What it asks a bot for, where the server's word and its sender's
    /// signature agree. `Invocation::bot` says which, not always this one.
    pub command: Option<Invocation>,
}

impl Incoming {
    /// Whether the device was added to a person this bot knew by others, less
    /// than `ago` before now: ask for more than a message before doing
    /// something that can't be undone. False for the first device of someone
    /// new here, whom only the server vouches for (`device_first_seen`).
    pub fn device_is_new(&self, ago: Duration) -> bool {
        let since = |at: u64| super::now_ms().saturating_sub(at);
        self.device_added
            && (self.device_first_seen).is_some_and(|at| u128::from(since(at)) < ago.as_millis())
    }
}

/// How many messages a listener wasn't told of, since it was made. Read it
/// from time to time: a number that grew says that something was said which
/// the program never saw.
#[derive(Clone, Default)]
pub struct Missed(Arc<[AtomicU64; 3]>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MissedCounts {
    /// The program didn't take them in time.
    pub full: u64,
    /// No key came for them before too many waited or the session ended.
    pub keys: u64,
    /// They were signed too long before they could be told, or by a clock
    /// more than 5 minutes from this computer's.
    pub late: u64,
}

impl MissedCounts {
    pub fn total(&self) -> u64 {
        self.full + self.keys + self.late
    }
}

impl Missed {
    pub fn counts(&self) -> MissedCounts {
        let [full, keys, late] = [0, 1, 2].map(|n: usize| self.0[n].load(Ordering::Relaxed));
        MissedCounts { full, keys, late }
    }
    fn full(&self) {
        self.0[0].fetch_add(1, Ordering::Relaxed);
    }
    pub(super) fn keys(&self, n: usize) {
        self.0[1].fetch_add(n as u64, Ordering::Relaxed);
    }
    pub(super) fn late(&self) {
        self.0[2].fetch_add(1, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for Incoming {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the text, nor what was chosen for a command.
        f.debug_struct("Incoming")
            .field("id", &self.id)
            .field("channel", &self.channel)
            .field("author_id", &self.author_id)
            .finish_non_exhaustive()
    }
}

/// A message that was there already and is other than it was: edited,
/// deleted, pinned, or given a reaction or a thread. Anyone's, the listener's
/// own too, and as [`super::TextView::messages`] would show it now: only
/// `Content::Text` with `verified` is sure to be by its author.
#[derive(Clone, Debug)]
pub struct Changed {
    pub channel: String,
    pub message: Message,
}

/// Tells one program of new messages, through every reconnection.
#[derive(Clone)]
pub struct Listener(Arc<Inner>);

struct Inner {
    to: mpsc::Sender<Incoming>,
    changes: mpsc::Sender<Changed>,
    seen: Mutex<Seen>,
    missed: Missed,
}

/// The author and signed number of each message told, and when it was.
/// Another member can sign the same number, and must not hide someone's.
#[derive(Default)]
struct Seen {
    known: HashSet<(u64, String)>,
    order: VecDeque<((u64, String), u64)>,
}

impl Seen {
    /// True the first time.
    fn note(&mut self, who: (u64, &str), now: u64) -> bool {
        let key = (who.0, who.1.to_owned());
        if !self.known.insert(key.clone()) {
            return false;
        }
        self.order.push_back((key, now));
        while let Some((_, at)) = self.order.front()
            && self.order.len() > SEEN
            && (now.saturating_sub(*at) > REMEMBERED_MS || self.order.len() > SEEN_MAX)
            && let Some((old, _)) = self.order.pop_front()
        {
            self.known.remove(&old);
        }
        true
    }
}

impl Listener {
    pub fn new() -> (Self, mpsc::Receiver<Incoming>) {
        let (listener, messages, _) = Self::with_changes();
        (listener, messages)
    }

    /// One that is also told of changes to messages.
    pub fn with_changes() -> (Self, mpsc::Receiver<Incoming>, mpsc::Receiver<Changed>) {
        let (to, messages) = mpsc::channel(QUEUE);
        let (changes, changed) = mpsc::channel(QUEUE);
        let (seen, missed) = Default::default();
        let inner = Inner {
            to,
            changes,
            seen,
            missed,
        };
        (Self(Arc::new(inner)), messages, changed)
    }

    /// What it wasn't told, counted for as long as anyone holds this.
    pub fn missed(&self) -> Missed {
        self.0.missed.clone()
    }

    /// Tells of the message with this author and signed number, the first
    /// time it comes.
    pub(super) fn tell(&self, who: (u64, &str), message: impl FnOnce() -> Incoming) {
        let mut seen = self.0.seen.lock().unwrap_or_else(|p| p.into_inner());
        if !seen.note(who, super::now_ms()) {
            return;
        }
        if let Err(mpsc::error::TrySendError::Full(lost)) = self.0.to.try_send(message()) {
            eprintln!("A message wasn't taken in time and is skipped: {lost:?}");
            self.0.missed.full();
        }
    }
}

impl Shared {
    /// Tells the listener of a message that changed, if it takes changes.
    pub(super) fn tell_changed(
        &self,
        channel: &str,
        message: Option<Value>,
        digest: Option<[u8; 48]>,
    ) {
        let (Some(message), Some(listener)) = (message, &self.listener) else {
            return;
        };
        if listener.0.changes.is_closed() {
            return;
        }
        let changed = Changed {
            channel: channel.to_owned(),
            message: self.render_live(channel, &message, false, digest).0,
        };
        if let Err(mpsc::error::TrySendError::Full(_)) = listener.0.changes.try_send(changed) {
            listener.0.missed.full();
        }
    }

    /// Someone who looks at a channel has its keys fetched. A listener looks
    /// at none, so a message that waits for a key has it asked for.
    pub(super) fn fetch_for(self: &Arc<Self>, state: &mut State, channel: &str, message: &Value) {
        let (Some(id), Some(epoch)) = (message["id"].as_u64(), message["sealed"]["epoch"].as_u64())
        else {
            return;
        };
        if self.listener.is_none()
            || !state.activity.waits(id)
            || !state.fetching.insert(channel.to_owned())
        {
            return;
        }
        // Not `Shared`, so that the end of the session ends this too.
        let (weak, channel) = (Arc::downgrade(self), channel.to_owned());
        tokio::spawn(async move {
            for _ in 0..TRIES {
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let _ = shared.sync(&channel, true).await;
                let held = shared.until(REFETCH, |s| s.held(&channel, epoch)).await;
                if held {
                    break;
                }
            }
            if let Some(shared) = weak.upgrade() {
                shared.lock().fetching.remove(&channel);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        device::Bundle,
        e2ee::{self, Opened, Secret, Source, tests::Raw},
        pins::Trust,
        text::{Content, Setup, Text, files, now_ms, search},
    };
    use serde_json::json;
    use zeroize::Zeroizing;

    const BOT: u64 = 1 << 52;
    const SAM: u64 = 6;
    const KEY: [u8; 32] = [9; 32];

    struct Bench {
        text: Text,
        messages: mpsc::Receiver<Incoming>,
        changes: mpsc::Receiver<Changed>,
        sam: Raw,
        bundle: Bundle,
        /// Another bot, with its device.
        other: (u64, Raw, Bundle),
        _ends: (mpsc::Receiver<String>, mpsc::Receiver<String>),
    }

    /// A bot that knows Sam's device, but holds no key of channel "c" yet.
    fn bench() -> Bench {
        let (me, own) = Raw::generate(BOT, 1);
        let (sam, bundle) = Raw::generate(SAM, 2);
        let (dice, dices) = Raw::generate(BOT + 9, 3);
        let devices: std::collections::HashMap<_, _> = [own.clone(), bundle.clone(), dices.clone()]
            .into_iter()
            .map(|b| (b.device_id.clone(), b))
            .collect();
        let trust = Trust {
            own: own.device_id.clone(),
            listed: devices.keys().cloned().collect(),
            pinned: devices.clone(),
            devices,
            seen: Default::default(),
        };
        let (control, sent) = mpsc::channel(64);
        let (stream, texts) = mpsc::channel(64);
        let (listener, messages, changes) = Listener::with_changes();
        let token = Zeroizing::new(String::new());
        let (text, _) = Text::start(Setup {
            media: files::Endpoint::new("127.0.0.1".into(), 1, [0; 32], token),
            keys: Arc::new(me),
            credential: Default::default(),
            protection: invid_engine::identity::Protection::System,
            me: BOT,
            server: "s".into(),
            address: "127.0.0.1:1".into(),
            profile: None,
            trust,
            kept: Default::default(),
            control,
            text: stream,
            listener: Some(listener),
        });
        Bench {
            text,
            messages,
            changes,
            sam,
            bundle,
            other: (BOT + 9, dice, dices),
            _ends: (sent, texts),
        }
    }

    fn roll() -> Invocation {
        serde_json::from_value(json!({"bot":BOT,"name":"roll",
            "args":[{"name":"sides","type":"integer","value":20}]}))
        .unwrap()
    }

    fn text_key() -> Secret {
        e2ee::derive_key(&KEY, "text", "c", 1)
    }

    impl Bench {
        fn seal(&self, source: Source<'_>, at: u64, command: Option<&Invocation>) -> Value {
            let sam = (SAM, self.sam.clone(), self.bundle.clone());
            self.seal_as(&sam, source, at, command)
        }
        fn seal_as(
            &self,
            (user, keys, bundle): &(u64, Raw, Bundle),
            source: Source<'_>,
            at: u64,
            command: Option<&Invocation>,
        ) -> Value {
            let draft = e2ee::write_draft(
                keys,
                "c",
                1,
                *user,
                "/roll sides:20",
                at,
                source,
                None,
                command,
            );
            let device = &bundle.device_id;
            let plain = draft.unwrap().plaintext;
            json!(e2ee::seal(&text_key(), "c", 1, *user, device, None, &plain).unwrap())
        }
        fn opened(&self, sealed: &Value) -> Opened {
            let sealed = serde::Deserialize::deserialize(sealed).unwrap();
            e2ee::open(&text_key(), "c", SAM, &sealed, Some(&self.bundle)).unwrap()
        }
        async fn hold(&self) {
            self.text.shared.hold("c", 1, Secret::new(KEY)).await;
        }
        async fn live(&self, event: &str, message: &Value) {
            let event = json!({"event":event,"edited":true,"message":message});
            self.text.shared.live(&event).await;
        }
        fn told(&mut self) -> Vec<(u64, bool)> {
            std::iter::from_fn(|| self.messages.try_recv().ok())
                .map(|m| (m.id, m.command.is_some()))
                .collect()
        }
    }

    fn message(id: u64, sealed: &Value, flag: Value) -> Value {
        json!({"id":id,"channelId":"c","author":{"id":SAM,"username":"sam"},"body":"",
            "sealed":sealed,"createdAt":1,"editedAt":null,"mentions":null,"command":flag})
    }

    #[tokio::test]
    async fn what_a_command_says_elsewhere_comes_from_its_record() {
        // Its sender signed this one over a text that says "/roll sides:20".
        let ban: Invocation = serde_json::from_value(json!({"bot":BOT,"name":"ban","args":[
            {"name":"who","type":"user","value":SAM},
            {"name":"from","type":"channel","value":"c"},
            {"name":"as","type":"role","value":"r"},
            {"name":"why","type":"string","value":"**spam** ||x|| <@7>"}]}))
        .unwrap();
        let mut b = bench();
        b.hold().await;
        for event in [
            json!({"event":"channels","channels":[{"id":"c","name":"general"}]}),
            json!({"event":"roles","roles":[{"id":"r","name":"Staff","permissions":[]}]}),
            json!({"event":"presence","members":[
                {"id":SAM,"username":"sam","nickname":"Sammy","roles":[]},
                {"id":7,"username":"ana","roles":[]}]}),
        ] {
            b.text.event(event);
        }
        let sealed = b.seal(Source::Fresh("[]"), now_ms(), Some(&ban));
        let flagged = message(1, &sealed, json!({"bot":BOT,"name":"ban"}));
        let plain = message(1, &sealed, Value::Null);
        let shared = b.text.shared.clone();
        let said =
            format!("/ban who: <@{SAM}> from: #general as: <@&r> why: “**spam** ||x|| <@7>”");
        let named = "/ban who: @Sammy from: #general as: @Staff why: “**spam** ||x|| @ana”";
        let scope = search::Scope {
            channels: vec![("c".into(), "general".into())],
            users: [(SAM, "Sammy".into()), (7, "ana".into())].into(),
            accounts: Default::default(),
            roles: [("r".into(), "Staff".into())].into(),
        };
        let typed = "/roll sides:20";

        // The quote of an original that isn't loaded, and what is searched.
        for (message, quote, raw) in [
            (&flagged, named, "**spam** ||x|| <@7>"),
            (&plain, typed, typed),
        ] {
            let (line, _) = shared.render("c", message, true);
            assert_eq!(shared.quoted(&line), quote);
            assert_eq!(
                search::said(&line, &scope),
                (Some(raw.to_owned()), quote.to_owned())
            );
        }
        // Nobody's name is known, but it is still the record that is read.
        let (line, _) = shared.render("c", &flagged, false);
        let unknown = said.replace("#general", "unknown channel");
        assert_eq!(line.plain(), Some(unknown));

        // The notification.
        let all = crate::voice_settings::ServerNotify::from_json(&json!({"level":"all"}));
        b.text.notify(all);
        for (message, words) in [(&flagged, said.as_str()), (&plain, typed)] {
            shared.lock().uids.clear();
            b.live("message", message).await;
            let alert = shared.lock().activity.alert.clone();
            assert_eq!(alert.expect("an alert").text, words);
        }
    }

    #[tokio::test]
    async fn a_command_is_told_only_when_the_server_and_its_sender_agree() {
        let mut b = bench();
        b.hold().await;
        let fresh = || Source::Fresh("[]");
        let flag = roll().flag();
        let asked = |b: &Bench| b.seal(fresh(), now_ms(), Some(&roll()));
        let first = asked(&b);
        b.live("message", &message(1, &first, flag.clone())).await;
        let told = b.messages.try_recv().unwrap();
        assert_eq!(
            (told.id, told.author_id, told.body.as_str()),
            (1, SAM, "/roll sides:20")
        );
        assert_eq!(told.command, Some(roll()));
        // Only words, whatever the server says beside them; and signed, but
        // without the server's word, or with another.
        let words = b.seal(fresh(), now_ms(), None);
        b.live("message", &message(2, &words, flag.clone())).await;
        for (id, other) in [
            (3, Value::Null),
            (4, json!({"bot":BOT,"name":"ban"})),
            (5, json!({"bot":BOT + 1,"name":"roll"})),
        ] {
            let sealed = asked(&b);
            b.live("message", &message(id, &sealed, other)).await;
        }
        assert_eq!(b.told(), [(2, false), (3, false), (4, false), (5, false)]);
        // The same again, under its number or another, and an edit of it.
        b.live("message", &message(1, &first, flag.clone())).await;
        b.live("message", &message(6, &first, flag.clone())).await;
        let edit = b.seal(Source::Edit(&b.opened(&first)), now_ms(), None);
        assert_eq!(b.opened(&edit).command, None);
        b.live("message.updated", &message(1, &edit, flag.clone()))
            .await;
        b.live("message", &message(1, &edit, flag.clone())).await;
        assert_eq!(b.told(), []);
        // Signed long ago, so no longer an order: nothing says it is new.
        let old = b.seal(fresh(), now_ms() - 2 * RECENT_MS, Some(&roll()));
        b.live("message", &message(7, &old, flag)).await;
        assert_eq!(b.told(), []);
    }

    #[tokio::test]
    async fn a_change_is_told_in_any_channel_to_who_asked_for_changes() {
        let mut b = bench();
        b.hold().await;
        let first = b.seal(Source::Fresh("[]"), now_ms(), None);
        b.live("message", &message(1, &first, Value::Null)).await;
        assert!(b.changes.try_recv().is_err());
        let edit = b.seal(Source::Edit(&b.opened(&first)), now_ms(), None);
        b.live("message.updated", &message(1, &edit, Value::Null))
            .await;
        let change = b.changes.try_recv().unwrap();
        assert_eq!((change.channel.as_str(), change.message.id), ("c", 1));
        assert!(matches!(
            change.message.content,
            Content::Text { verified: true, .. }
        ));
        // By nobody's device, so its text isn't shown.
        let mut forged = edit.clone();
        forged["device"] = json!("AAAAAAAAAAAAAAAAAAAAAA");
        b.live("message.updated", &message(1, &forged, Value::Null))
            .await;
        let change = b.changes.try_recv().unwrap();
        assert!(!matches!(
            change.message.content,
            Content::Text { verified: true, .. }
        ));
        let mut gone = message(1, &Value::Null, Value::Null);
        gone["deleted"] = json!(true);
        b.live("message.updated", &gone).await;
        let change = b.changes.try_recv().unwrap();
        assert_eq!(change.message.content, Content::Deleted);
        assert_eq!(b.messages.try_recv().unwrap().id, 1);
        assert!(b.messages.try_recv().is_err());
        assert_eq!(
            b.text
                .shared
                .listener
                .as_ref()
                .unwrap()
                .missed()
                .counts()
                .total(),
            0
        );
    }

    /// What was sent, by operation, each answered by `reply` if it does.
    async fn serve(b: &mut Bench, reply: impl Fn(&Value) -> Option<Value>) -> Vec<Value> {
        let mut asked = Vec::new();
        // Longer than any wait for an answer.
        let limit = Duration::from_secs(60);
        loop {
            let sent = tokio::select! {
                Some(sent) = b._ends.0.recv() => sent,
                Some(sent) = b._ends.1.recv() => sent,
                _ = tokio::time::sleep(limit) => return asked,
            };
            let sent: Value = serde_json::from_str(&sent).unwrap();
            if let Some(mut answer) = reply(&sent) {
                answer["re"] = sent["id"].clone();
                assert!(b.text.reply(&answer));
            }
            asked.push(sent);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn each_request_has_its_own_answer() {
        use super::super::{Action, Request, Write};
        use crate::asked::{Asked, Why};
        let mut b = bench();
        let act = |b: &mut Bench, id| {
            let (to, answer) = tokio::sync::oneshot::channel();
            b.text
                .request(Request::Asked(Asked::Act(id, Action::Delete, to)));
            answer
        };
        let (done, refused, silent) = (act(&mut b, 1), act(&mut b, 2), act(&mut b, 3));
        serve(&mut b, |sent| match sent["messageId"].as_u64() {
            Some(1) => Some(json!({"ok":true})),
            Some(2) => {
                Some(json!({"ok":false,"error":"slow_down","message":"x","retryAfter":1500}))
            }
            _ => None,
        })
        .await;
        assert_eq!(done.await.unwrap(), Ok(()));
        let why = refused.await.unwrap().unwrap_err().why;
        let (code, retry_after) = ("slow_down".into(), Some(1500));
        assert_eq!(why, Why::Refused { code, retry_after });
        assert_eq!(silent.await.unwrap().unwrap_err().why, Why::Unknown);

        // What was never sent may be asked again: here the channel's group.
        let (to, posted) = tokio::sync::oneshot::channel();
        b.hold().await;
        let post = super::super::Post {
            nonce: 1,
            channel: "c".into(),
            body: "hi".into(),
            reply: None,
            paths: Vec::new(),
            voice: None,
            preview: None,
        };
        b.text.request(Request::Asked(Asked::Post(post, to)));
        let asked = serve(&mut b, |_| None).await;
        assert!(asked.iter().all(|a| a["op"] != "text.send"));
        assert_eq!(posted.await.unwrap().unwrap_err().why, Why::NotYet);
        let none = b.text.shared.original("c", Write::New, None).unwrap();
        assert!(none.is_none());
        // Nobody reads what is sent any more.
        b._ends = (mpsc::channel(1).1, mpsc::channel(1).1);
        let lost = act(&mut b, 4).await.unwrap().unwrap_err();
        assert_eq!(lost.why, Why::NotYet);
    }

    #[tokio::test(start_paused = true)]
    async fn history_is_read_whichever_channel_is_open() {
        use super::super::Request;
        use crate::asked::{Asked, Why};
        let mut b = bench();
        b.hold().await;
        let first = b.seal(Source::Fresh("[]"), now_ms(), None);
        let second = b.seal(Source::Fresh("[]"), now_ms(), None);
        let all = [
            message(4, &first, Value::Null),
            message(5, &second, Value::Null),
        ];
        let read = |b: &mut Bench, before| {
            let (answer, page) = tokio::sync::oneshot::channel();
            b.text.request(Request::Asked(Asked::History {
                channel: "c".into(),
                before,
                limit: 2,
                answer,
            }));
            page
        };
        let (latest, older) = (read(&mut b, None), read(&mut b, Some(4)));
        serve(&mut b, |sent| {
            match (sent["op"].as_str(), &sent["before"]) {
                (Some("text.history"), Value::Null) => {
                    Some(json!({"ok":true,"messages":all,"hasBefore":true}))
                }
                (Some("text.history"), _) => {
                    Some(json!({"ok":false,"error":"not_found","message":"No such channel."}))
                }
                _ => Some(json!({"ok":true,"latest":1,"epochs":[]})),
            }
        })
        .await;
        let page = latest.await.unwrap().unwrap();
        assert!(page.more);
        let shown: Vec<_> = page.messages.iter().map(|m| (m.id, m.plain())).collect();
        let words = || Some("/roll sides:20".to_owned());
        assert_eq!(shown, [(4, words()), (5, words())]);
        // The later page that fails says so, and isn't an end.
        let denied = older.await.unwrap().unwrap_err();
        assert!(matches!(denied.why, Why::Refused { code, .. } if code == "not_found"));
        assert!(b.text.shared.lock().open.is_none());

        // Somebody else's message isn't changed.
        let (answer, edited) = tokio::sync::oneshot::channel();
        b.text.request(Request::Asked(Asked::Edit {
            channel: "c".into(),
            id: 5,
            body: "other".into(),
            answer,
        }));
        let asked = serve(&mut b, |_| {
            Some(json!({"ok":true,"messages":all,"hasBefore":false}))
        })
        .await;
        assert_eq!(asked[0]["before"], 6);
        let denied = edited.await.unwrap().unwrap_err();
        assert!(matches!(denied.why, Why::Refused { code, .. } if code == "forbidden"));
    }

    #[tokio::test]
    async fn an_edit_or_a_changed_flag_shows_words() {
        let b = bench();
        b.hold().await;
        b.text.shared.lock().start("c", None, None).unwrap();
        let sealed = b.seal(Source::Fresh("[]"), 5, Some(&roll()));
        let shown = |id, sealed: &Value, flag| {
            let (line, _) = b.text.shared.render("c", &message(id, sealed, flag), false);
            assert!(matches!(line.content, Content::Text { verified: true, .. }));
            line.command
        };
        assert_eq!(shown(1, &sealed, roll().flag()), Some(roll()));
        assert_eq!(shown(1, &sealed, Value::Null), None);
        let edit = b.seal(Source::Edit(&b.opened(&sealed)), 6, None);
        assert_eq!(shown(1, &edit, roll().flag()), None);
    }

    #[tokio::test]
    async fn an_edit_served_as_new_is_no_command_to_a_bot_just_started() {
        let mut b = bench();
        b.hold().await;
        let first = b.seal(
            Source::Fresh("[]"),
            now_ms() - 4 * 24 * 3_600_000,
            Some(&roll()),
        );
        let edit = b.seal(Source::Edit(&b.opened(&first)), now_ms(), None);
        // This bot never saw the first one.
        b.live("message", &message(1, &edit, roll().flag())).await;
        assert_eq!(b.told(), [(1, false)]);
    }

    #[tokio::test]
    async fn a_command_signed_long_ago_is_never_told_though_it_comes_live() {
        let mut b = bench();
        b.hold().await;
        let mut live = |id, at, command: Option<&Invocation>| {
            let sealed = b.seal(Source::Fresh("[]"), at, command);
            let digest = b.opened(&sealed).digest;
            let message = message(id, &sealed, command.map_or(Value::Null, Invocation::flag));
            let mut state = b.text.shared.lock();
            (b.text.shared).incoming(&mut state, "c", &message, Some(digest), now_ms());
            drop(state);
            b.told()
        };
        let old = now_ms() - RECENT_MS - 1000;
        assert_eq!(live(1, old, Some(&roll())), []);
        // Nor one from a clock that far ahead.
        assert_eq!(live(2, now_ms() + RECENT_MS + 5000, Some(&roll())), []);
        assert_eq!(live(3, now_ms(), Some(&roll())), [(3, true)]);
        // Words ask nothing: the live group shows that they are new.
        assert_eq!(live(4, old, None), [(4, false)]);
    }

    #[tokio::test]
    async fn a_command_whose_key_comes_too_late_is_never_told() {
        let mut b = bench();
        // In time as it comes, but no more when its key does.
        let at = now_ms() - RECENT_MS + 1500;
        let sealed = b.seal(Source::Fresh("[]"), at, Some(&roll()));
        b.live("message", &message(1, &sealed, roll().flag())).await;
        let words = b.seal(Source::Fresh("[]"), at, None);
        b.live("message", &message(2, &words, Value::Null)).await;
        assert_eq!(b.told(), []);
        tokio::time::sleep(std::time::Duration::from_millis(1600)).await;
        b.hold().await;
        assert_eq!(b.told(), [(2, false)]);
    }

    #[tokio::test]
    async fn a_bot_asks_no_bot_for_anything() {
        // Whether or not the server says what it is.
        for kind in [json!("bot"), Value::Null] {
            let mut b = bench();
            b.hold().await;
            let sealed = b.seal_as(&b.other, Source::Fresh("[]"), now_ms(), Some(&roll()));
            let mut message = message(1, &sealed, roll().flag());
            message["author"] = json!({"id":BOT + 9,"username":"dice","kind":kind});
            b.live("message", &message).await;
            let told = b.messages.try_recv().unwrap();
            assert_eq!((told.kind, told.command), (AuthorKind::Bot, None));
        }
    }

    #[tokio::test]
    async fn a_message_waits_for_its_key_and_is_told_then() {
        let mut b = bench();
        let sealed = b.seal(Source::Fresh("[]"), now_ms(), Some(&roll()));
        b.live("message", &message(1, &sealed, roll().flag())).await;
        assert_eq!(b.told(), []);
        // Nobody opens the channel: the key is asked for by itself.
        let asked: Value = serde_json::from_str(&b._ends.0.recv().await.unwrap()).unwrap();
        assert_eq!(
            (&asked["op"], &asked["channelId"]),
            (&json!("e2ee.keys"), &json!("c"))
        );
        b.hold().await;
        assert_eq!(b.told(), [(1, true)]);
    }

    #[test]
    fn each_message_is_told_once_and_a_full_queue_holds_nobody_up() {
        let (listener, mut from) = Listener::new();
        let message = |id| Incoming {
            id,
            channel: "c".into(),
            author_id: 5,
            kind: AuthorKind::Person,
            author: "ana".into(),
            created_at: 1,
            sent_at: 1,
            live: true,
            device: "d".into(),
            device_first_seen: None,
            device_added: false,
            reply_to: None,
            body: "secret words".into(),
            attachments: 0,
            mentioned: false,
            command: None,
        };
        // The same signed message under another number, over a new session.
        listener.tell((5, "a"), || message(1));
        listener.clone().tell((5, "a"), || message(2));
        // Someone else's with the same number is another message.
        listener.tell((6, "a"), || message(3));
        assert_eq!(from.try_recv().unwrap().id, 1);
        let next = from.try_recv().unwrap();
        assert_eq!(next.id, 3);
        assert!(!format!("{next:?}").contains("secret"));
        let missed = listener.missed();
        assert_eq!(missed.counts(), MissedCounts::default());
        for n in 0..QUEUE as u64 + 10 {
            listener.tell((5, &format!("u{n}")), || message(n));
        }
        assert_eq!(from.len(), QUEUE);
        assert_eq!((missed.counts().full, missed.counts().total()), (10, 10));
    }

    #[test]
    fn a_number_is_forgotten_only_once_its_command_would_be_too_old() {
        let mut seen = Seen::default();
        let fill = |seen: &mut Seen, from: usize, n: usize, now| {
            (from..from + n).for_each(|n| assert!(seen.note((5, &format!("u{n}")), now)));
        };
        fill(&mut seen, 0, SEEN + 100, 1);
        assert!(!seen.note((5, "u0"), REMEMBERED_MS));
        fill(&mut seen, SEEN + 100, 1, REMEMBERED_MS + 2);
        assert_eq!(seen.known.len(), SEEN);
        assert!(seen.note((5, "u0"), REMEMBERED_MS + 2));
        // However fast they come.
        fill(&mut seen, 2 * SEEN, SEEN_MAX, REMEMBERED_MS + 3);
        assert_eq!((seen.known.len(), seen.order.len()), (SEEN_MAX, SEEN_MAX));
    }

    #[tokio::test]
    async fn many_messages_wait_for_keys_and_what_is_lost_is_counted() {
        let mut b = bench();
        let missed = b.text.shared.listener.as_ref().unwrap().missed();
        // More than wait for a person, and one in another channel whose key
        // never comes.
        let mut other = message(1, &b.seal(Source::Fresh("[]"), now_ms(), None), Value::Null);
        other["channelId"] = "d".into();
        b.live("message", &other).await;
        for id in 2..102 {
            let sealed = b.seal(Source::Fresh("[]"), now_ms(), None);
            b.live("message", &message(id, &sealed, Value::Null)).await;
        }
        b.hold().await;
        assert_eq!(b.told().len(), 100);
        assert_eq!(missed.counts().total(), 0);
        // Past the most that wait in one channel, its oldest go.
        for id in 200..460 {
            let mut sealed = b.seal(Source::Fresh("[]"), now_ms(), None);
            sealed["epoch"] = 2.into();
            b.live("message", &message(id, &sealed, Value::Null)).await;
        }
        assert_eq!(missed.counts().keys, 4);
        assert!(b.text.shared.lock().activity.waits(1));
        assert!(!b.text.shared.lock().activity.waits(203));
        // The session ends with the rest still waiting.
        let state = std::mem::take(&mut *b.text.shared.lock());
        drop(state);
        assert_eq!(missed.counts().keys, 4 + 256 + 1);
    }

    #[tokio::test]
    async fn a_message_says_which_device_signed_it_and_since_when_it_is_known() {
        let mut b = bench();
        b.hold().await;
        let device = b.bundle.device_id.clone();
        for (id, seen, added, new) in [
            (1, None, false, false),
            (2, Some(now_ms() - 60_000), false, false),
            (3, Some(now_ms() - 60_000), true, true),
            (4, Some(now_ms() - 2 * 3_600_000), true, false),
        ] {
            {
                let mut state = b.text.shared.lock();
                let mut trust = (*state.trust).clone();
                trust.seen = seen
                    .map(|at| (device.clone(), crate::pins::Seen { at, added }))
                    .into_iter()
                    .collect();
                state.trust = Arc::new(trust);
            }
            let at = now_ms();
            let sealed = b.seal(Source::Fresh("[]"), at, Some(&roll()));
            b.live("message", &message(id, &sealed, roll().flag()))
                .await;
            let told = b.messages.try_recv().unwrap();
            assert_eq!((told.sent_at, &told.device), (at, &device));
            assert_eq!((told.device_first_seen, told.device_added), (seen, added));
            assert_eq!(told.device_is_new(Duration::from_secs(3600)), new);
            assert_eq!(told.command, Some(roll()));
        }
        // Its keys changed, so the device is known but not listed.
        {
            let mut state = b.text.shared.lock();
            let mut trust = (*state.trust).clone();
            trust.devices.remove(&device);
            state.trust = Arc::new(trust);
        }
        let sealed = b.seal(Source::Fresh("[]"), now_ms(), Some(&roll()));
        b.live("message", &message(5, &sealed, roll().flag())).await;
        assert_eq!(b.told(), []);
    }
}
