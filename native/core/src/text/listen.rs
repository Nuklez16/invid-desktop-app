//! New messages one by one, for a program that acts on them (a bot). The
//! view shows the open channel as it is now, so what comes in others, or two
//! at once, can't be read from it.
use super::{AuthorKind, REFETCH, Shared, State};
use crate::command::Invocation;
use serde_json::Value;
use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc;

/// How far a message's own time may lie from this computer's, where the live
/// group doesn't show that it is new.
pub(super) const RECENT_MS: u64 = 5 * 60 * 1000;
/// Messages waiting to be taken before further ones are dropped.
const QUEUE: usize = 1024;
/// Message numbers remembered, so none is told twice.
const SEEN: usize = 8192;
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
    pub reply_to: Option<u64>,
    pub body: String,
    pub attachments: usize,
    /// It mentions the listener: itself, a role it has, or everyone.
    pub mentioned: bool,
    /// What it asks a bot for, where the server's word and its sender's
    /// signature agree. `Invocation::bot` says which, not always this one.
    pub command: Option<Invocation>,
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

/// Tells one program of new messages, through every reconnection.
#[derive(Clone)]
pub struct Listener(Arc<Inner>);

struct Inner {
    to: mpsc::Sender<Incoming>,
    seen: Mutex<(HashSet<String>, VecDeque<String>)>,
}

impl Listener {
    pub fn new() -> (Self, mpsc::Receiver<Incoming>) {
        let (to, from) = mpsc::channel(QUEUE);
        let seen = Default::default();
        (Self(Arc::new(Inner { to, seen })), from)
    }

    /// Tells of the message with this number, the first time it comes.
    pub(super) fn tell(&self, uid: &str, message: impl FnOnce() -> Incoming) {
        let mut seen = self.0.seen.lock().unwrap_or_else(|p| p.into_inner());
        let (known, order) = &mut *seen;
        if !known.insert(uid.to_owned()) {
            return;
        }
        order.push_back(uid.to_owned());
        if order.len() > SEEN
            && let Some(old) = order.pop_front()
        {
            known.remove(&old);
        }
        if let Err(mpsc::error::TrySendError::Full(lost)) = self.0.to.try_send(message()) {
            eprintln!("A message wasn't taken in time and is skipped: {lost:?}");
        }
    }
}

impl Shared {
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
        text::{Content, Setup, Text, files, now_ms},
    };
    use serde_json::json;
    use zeroize::Zeroizing;

    const BOT: u64 = 1 << 52;
    const SAM: u64 = 6;
    const KEY: [u8; 32] = [9; 32];

    struct Bench {
        text: Text,
        messages: mpsc::Receiver<Incoming>,
        sam: Raw,
        bundle: Bundle,
        _ends: (mpsc::Receiver<String>, mpsc::Receiver<String>),
    }

    /// A bot that knows Sam's device, but holds no key of channel "c" yet.
    fn bench() -> Bench {
        let (me, own) = Raw::generate(BOT, 1);
        let (sam, bundle) = Raw::generate(SAM, 2);
        let devices: std::collections::HashMap<_, _> = [own.clone(), bundle.clone()]
            .into_iter()
            .map(|b| (b.device_id.clone(), b))
            .collect();
        let trust = Trust {
            own: own.device_id.clone(),
            listed: devices.keys().cloned().collect(),
            pinned: devices.clone(),
            devices,
        };
        let (control, sent) = mpsc::channel(64);
        let (stream, texts) = mpsc::channel(64);
        let (listener, messages) = Listener::new();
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
            sam,
            bundle,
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
            let draft = e2ee::write_draft(
                &self.sam,
                "c",
                1,
                SAM,
                "/roll sides:20",
                at,
                source,
                None,
                command,
            );
            let device = &self.bundle.device_id;
            let plain = draft.unwrap().plaintext;
            json!(e2ee::seal(&text_key(), "c", 1, SAM, device, None, &plain).unwrap())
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
        assert_eq!(b.opened(&edit).command, Some(roll()));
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
    async fn an_edit_shows_what_was_asked_and_a_changed_flag_shows_words() {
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
        assert_eq!(shown(1, &edit, roll().flag()), Some(roll()));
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
            reply_to: None,
            body: "secret words".into(),
            attachments: 0,
            mentioned: false,
            command: None,
        };
        // The same signed message under another number, over a new session.
        listener.tell("a", || message(1));
        listener.clone().tell("a", || message(2));
        listener.tell("b", || message(3));
        assert_eq!(from.try_recv().unwrap().id, 1);
        let next = from.try_recv().unwrap();
        assert_eq!(next.id, 3);
        assert!(!format!("{next:?}").contains("secret"));
        for n in 0..SEEN as u64 + 10 {
            listener.tell(&format!("u{n}"), || message(n));
        }
        assert_eq!(from.len(), QUEUE);
        assert_eq!(listener.0.seen.lock().unwrap().0.len(), SEEN);
    }
}
