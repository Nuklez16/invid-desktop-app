//! Webhooks (the server feature `webhook`): addresses that programs outside
//! post to, each for one channel. This is their upkeep; what they post is
//! read with the other messages (`text`).
use crate::community::{Community, clean_name, display, plain_id, user_id};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// The server feature for the webhook requests.
pub const FEATURE: &str = "webhook";
/// The permission to manage webhooks, which is the whole server's. Making
/// one, moving one and giving one a new address need `text.send` in its
/// channel as well.
pub const MANAGE: &str = "webhook.manage";
/// The longest name, in UTF-16 units, as the server counts.
pub const NAME_MAX: usize = 80;
/// The most webhooks a server lists.
const LISTED: usize = 500;

/// A webhook as the server lists it, without its address: that is told once,
/// in [`Made`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Webhook {
    pub id: u64,
    pub name: String,
    pub channel: String,
    pub creator: u64,
    /// The creator's account name, for someone the member list lacks.
    pub creator_name: String,
    pub created_at: u64,
    /// When something last posted with it, in ms since the epoch.
    pub last_used: Option<u64>,
    /// The server holds the channel's text key. Without it a post is refused.
    pub ready: bool,
}

impl Webhook {
    pub(crate) fn read(v: &Value) -> Option<Self> {
        Some(Self {
            id: user_id(&v["id"])?,
            name: display(&v["name"], NAME_MAX),
            channel: plain_id(&v["channelId"], 128)?,
            creator: v["creator"]["id"].as_u64().unwrap_or(0),
            creator_name: display(&v["creator"]["username"], 64),
            created_at: v["createdAt"].as_u64().unwrap_or(0),
            last_used: v["lastUsed"].as_u64(),
            ready: v["ready"] == true,
        })
    }
}

pub(crate) fn webhooks(value: &Value) -> Vec<Webhook> {
    (value.as_array().into_iter().flatten())
        .filter_map(Webhook::read)
        .take(LISTED)
        .collect()
}

/// A webhook just made or given a new address, with the secret part of that
/// address. The server can't tell it again. Debug leaves the secret out, and
/// each copy is wiped as it is dropped. Whatever the address is written to
/// (a text field, the clipboard) keeps a copy this can't reach, so keep
/// `Made` only while the address is shown.
#[derive(Clone, PartialEq, Eq)]
pub struct Made {
    pub webhook: Webhook,
    token: Zeroizing<String>,
}

impl std::fmt::Debug for Made {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Made({})", self.webhook.id)
    }
}

impl Made {
    pub fn new(webhook: Webhook, token: &str) -> Option<Self> {
        let whole = token.len() == 43
            && (token.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        whole.then(|| Self {
            webhook,
            token: Zeroizing::new(token.to_owned()),
        })
    }

    pub(crate) fn read(reply: &Value) -> Option<Self> {
        Self::new(Webhook::read(&reply["webhook"])?, reply["token"].as_str()?)
    }

    /// The address to give to the program that posts: at the host invites
    /// lead to. None while the server takes no posts from outside, which is
    /// when it names no integrations port.
    pub fn address(&self, community: &Community) -> Option<Zeroizing<String>> {
        let port = community.integrations_port?;
        let host = community.invite_address()?.host;
        let host = match host.contains(':') {
            true => format!("[{host}]"),
            false => host,
        };
        let (id, token) = (self.webhook.id, self.token.as_str());
        Some(format!("https://{host}:{port}/api/webhooks/{id}/{token}").into())
    }
}

/// A webhook's name as typed, cleaned as the server cleans names.
pub fn name(text: &str) -> Result<String, &'static str> {
    let name = clean_name(text);
    if name.is_empty() || name.encode_utf16().count() > NAME_MAX {
        return Err("A webhook's name is 1 to 80 characters.");
    }
    Ok(name)
}

/// The port that takes posts from outside, from the server's `webhooks`
/// record. A server that takes none says 0; an older one leaves it out.
pub(crate) fn integrations_port(record: &Value) -> Option<u16> {
    let port = record["integrationsPort"].as_u64()?;
    u16::try_from(port).ok().filter(|p| *p != 0)
}

/// The record that makes a webhook.
pub(crate) fn create(text: &str, channel: &str) -> Result<Value, &'static str> {
    Ok(json!({"op":"webhook.create","name":name(text)?,"channelId":channel}))
}

/// The record that renames a webhook, moves it, or both.
pub(crate) fn update(
    id: u64,
    text: Option<&str>,
    channel: Option<&str>,
) -> Result<Value, &'static str> {
    let mut record = json!({"op":"webhook.update","webhookId":id});
    if let Some(text) = text {
        record["name"] = name(text)?.into();
    }
    if let Some(channel) = channel {
        record["channelId"] = channel.into();
    }
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::community::{Follow, Kind, Pending, Request, Tracker};
    use crate::invite::{PublicAddress, Reached};

    /// The first id a server gives, and the last.
    const FIRST: u64 = 1 << 52;
    const LAST: u64 = (1 << 53) - 2;
    const TOKEN: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCdE";

    fn one(id: u64, name: &str) -> Value {
        json!({"id":id,"name":name,"avatar":null,"channelId":"c1",
            "creator":{"id":5,"username":"Sam"},"createdAt":1,"lastUsed":null,"ready":false})
    }

    /// As the control stream has it: through text.
    fn wire(value: &Value) -> Value {
        serde_json::from_str(&value.to_string()).unwrap()
    }

    #[test]
    fn webhooks_are_made_listed_changed_and_deleted() {
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        let mut re = 0;
        // Sends a request and gives its record and what follows the answer.
        let mut ask = |view: &mut Community, request, mut reply: Value| {
            let (record, pending) = asks.prepare(view, request).expect("a record");
            re += 1;
            asks.sent(re, pending);
            reply["re"] = re.into();
            (wire(&record), asks.reply(view, &wire(&reply)))
        };
        let kind = |view: &Community| {
            let (_, outcome) = view.result.as_ref().unwrap();
            (outcome.kind, outcome.ok)
        };

        let (record, _) = ask(
            &mut view,
            Request::ListWebhooks,
            json!({"ok":true,"webhooks":[one(FIRST, "CI"), 3, {"id":1.5}]}),
        );
        assert_eq!(record, json!({"op":"webhook.list"}));
        assert_eq!(view.webhooks.as_ref().unwrap().len(), 1);
        // Asked for again and again: it doesn't hide another's outcome.
        assert_eq!(view.result, None);
        let refused = json!({"ok":false,"error":"busy","message":"Busy."});
        ask(&mut view, Request::ListWebhooks, refused);
        assert_eq!(view.result, None);
        assert_eq!(view.webhooks_refused.as_deref(), Some("Busy."));
        assert_eq!(view.webhooks.as_ref().unwrap().len(), 1);
        let reply = json!({"ok":true,"webhooks":[one(FIRST, "CI")]});
        ask(&mut view, Request::ListWebhooks, reply);
        assert_eq!(view.webhooks_refused, None);

        let request = Request::CreateWebhook {
            number: 1,
            name: "  Deploys ".into(),
            channel: "c1".into(),
        };
        let reply = json!({"ok":true,"webhook":one(LAST, "Deploys"),"token":TOKEN});
        let (record, follow) = ask(&mut view, request, reply);
        assert_eq!(
            record,
            json!({"op":"webhook.create","name":"Deploys","channelId":"c1"})
        );
        assert_eq!(follow, Some(Follow::Nothing));
        assert_eq!(kind(&view), (Kind::CreateWebhook, true));
        assert_eq!(view.webhook_answer, Some((1, true)));
        let (number, made) = view.made_webhook.clone().unwrap();
        assert_eq!(number, 1);
        assert_eq!((made.webhook.id, made.token.as_str()), (LAST, TOKEN));
        assert!(!format!("{made:?}{view:?}").contains(TOKEN));
        let ids = |view: &Community| -> Vec<u64> {
            view.webhooks.iter().flatten().map(|w| w.id).collect()
        };
        assert_eq!(ids(&view), [FIRST, LAST]);

        let request = Request::UpdateWebhook {
            number: 2,
            id: LAST,
            name: Some("Builds".into()),
            channel: None,
        };
        let reply = json!({"ok":true,"webhook":one(LAST, "Builds")});
        let (record, _) = ask(&mut view, request, reply);
        assert_eq!(
            record,
            json!({"op":"webhook.update","webhookId":LAST,"name":"Builds"})
        );
        assert_eq!(view.webhooks.as_ref().unwrap()[1].name, "Builds");

        let fresh = TOKEN.replace("Ab", "Zz");
        let reply = json!({"ok":true,"webhook":one(LAST, "Builds"),"token":fresh});
        let (record, _) = ask(
            &mut view,
            Request::RegenerateWebhook {
                number: 3,
                id: LAST,
            },
            reply,
        );
        assert_eq!(record, json!({"op":"webhook.token","webhookId":LAST}));
        assert_eq!(kind(&view), (Kind::RegenerateWebhook, true));
        assert_eq!(
            view.made_webhook.as_ref().unwrap().1.token.as_str(),
            fresh.as_str()
        );
        assert_eq!(ids(&view), [FIRST, LAST]);

        let (record, follow) = ask(&mut view, Request::DeleteWebhook(FIRST), json!({"ok":true}));
        assert_eq!(
            record,
            json!({"op":"webhook.delete","webhookId":4_503_599_627_370_496_u64})
        );
        let list = Follow::Send(json!({"op":"webhook.list"}), Pending::Webhooks);
        assert_eq!(follow, Some(list));
        assert_eq!(ids(&view), [LAST]);

        // Refused: in plain words, with how long to wait.
        for (error, words) in [
            (
                json!({"ok":false,"error":"slow_down","retryAfter":4100,
                    "message":"You're changing webhooks too quickly."}),
                "You're changing webhooks too quickly. Try again in 5 s.",
            ),
            (
                json!({"ok":false,"error":"limit"}),
                "The limit has been reached.",
            ),
        ] {
            ask(&mut view, Request::DeleteWebhook(LAST), error);
            assert_eq!(kind(&view), (Kind::DeleteWebhook, false));
            assert_eq!(view.result.as_ref().unwrap().1.message, words);
        }
    }

    #[test]
    fn an_address_is_kept_only_for_who_waits_for_it() {
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        let create = |number| Request::CreateWebhook {
            number,
            name: "CI".into(),
            channel: "c1".into(),
        };
        let mut re = 0;
        let mut ask = |view: &mut Community, asks: &mut Tracker, request| {
            let (_, pending) = asks.prepare(view, request).expect("a record");
            re += 1;
            asks.sent(re, pending);
            re
        };
        let made =
            |re: u64, id: u64| json!({"re":re,"ok":true,"webhook":one(id, "CI"),"token":TOKEN});
        let kept = |view: &Community| view.made_webhook.as_ref().map(|(n, m)| (*n, m.webhook.id));

        // Two on the way: only the newer one's address is kept.
        let (first, second) = (
            ask(&mut view, &mut asks, create(1)),
            ask(&mut view, &mut asks, create(2)),
        );
        asks.reply(&mut view, &made(first, FIRST));
        assert_eq!(view.webhook_answer, Some((1, true)));
        assert_eq!(kept(&view), None);
        asks.reply(&mut view, &made(second, LAST));
        assert_eq!(view.webhook_answer, Some((2, true)));
        assert_eq!(kept(&view), Some((2, LAST)));
        // Taken: gone. Forgetting an older one leaves it.
        assert_eq!(asks.prepare(&mut view, Request::ForgetWebhook(1)), None);
        assert_eq!(kept(&view), Some((2, LAST)));
        assert_eq!(asks.prepare(&mut view, Request::ForgetWebhook(2)), None);
        assert_eq!(kept(&view), None);
        // No longer wanted before it came.
        let re = ask(&mut view, &mut asks, create(3));
        asks.prepare(&mut view, Request::ForgetWebhook(3));
        asks.reply(&mut view, &made(re, LAST));
        assert_eq!(kept(&view), None);
        // It goes with a newer request, and with its webhook.
        let renew = |number| Request::RegenerateWebhook { number, id: LAST };
        let re = ask(&mut view, &mut asks, renew(4));
        asks.reply(&mut view, &made(re, LAST));
        assert_eq!(kept(&view), Some((4, LAST)));
        let re = ask(&mut view, &mut asks, renew(5));
        assert_eq!(kept(&view), None);
        asks.reply(&mut view, &made(re, LAST));
        for (id, left) in [(FIRST, Some((5, LAST))), (LAST, None)] {
            let re = ask(&mut view, &mut asks, Request::DeleteWebhook(id));
            asks.reply(&mut view, &json!({"re":re,"ok":true}));
            assert_eq!(kept(&view), left);
        }
    }

    #[test]
    fn a_name_the_server_refuses_never_leaves() {
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        for text in ["", " \u{200b} ", &"🦀".repeat(41)] {
            let request = Request::CreateWebhook {
                number: 3,
                name: text.into(),
                channel: "c1".into(),
            };
            assert_eq!(asks.prepare(&mut view, request), None);
            assert_eq!(view.webhook_answer.take(), Some((3, false)));
            let request = Request::UpdateWebhook {
                number: 4,
                id: FIRST,
                name: Some(text.into()),
                channel: None,
            };
            assert_eq!(asks.prepare(&mut view, request), None);
            assert_eq!(view.webhook_answer.take(), Some((4, false)));
            assert!(!view.result.take().unwrap().1.ok);
        }
        assert_eq!(name(&"🦀".repeat(40)).unwrap().chars().count(), 40);
    }

    #[test]
    fn the_address_is_only_told_where_posts_are_taken() {
        let mut view = Community {
            reached: Some(Reached {
                host: "192.168.1.20".into(),
                port: 9987,
                fingerprint: [0; 32],
            }),
            ..Default::default()
        };
        let made = Made::read(&json!({"webhook":one(LAST, "CI"),"token":TOKEN})).unwrap();
        assert_eq!(made.address(&view), None);
        let mut asks = Tracker::default();
        let mut say = |view: &mut Community, port: Value| {
            let event = json!({"event":"webhooks","device":null,"channels":[],
                "integrationsPort":port});
            asks.event(view, &event, &mut false)
        };
        assert!(say(&mut view, 9988.into()));
        assert!(!say(&mut view, 9988.into()));
        let at = |view: &Community| made.address(view).unwrap().to_string();
        let path = format!("/api/webhooks/9007199254740990/{TOKEN}");
        assert_eq!(at(&view), format!("https://192.168.1.20:9988{path}"));
        for (host, shown) in [
            ("voice.example.net", "voice.example.net"),
            ("2001:db8::1", "[2001:db8::1]"),
        ] {
            view.server.address = Some(PublicAddress {
                host: host.into(),
                port: 9987,
            });
            assert_eq!(at(&view), format!("https://{shown}:9988{path}"));
        }
        // An event that doesn't say leaves it on.
        let quiet = json!({"event":"webhooks","device":null,"channels":[]});
        assert!(!asks.event(&mut view, &quiet, &mut false));
        assert_eq!(view.integrations_port, Some(9988));
        let mut say = |view: &mut Community, port: Value| {
            let event = json!({"event":"webhooks","channels":[],"integrationsPort":port});
            asks.event(view, &event, &mut false)
        };
        for port in [json!(null), json!(0), json!(70_000), json!("9988")] {
            say(&mut view, 9988.into());
            assert!(say(&mut view, port));
            assert_eq!(made.address(&view), None);
        }
        // Only a whole token makes an address.
        for token in ["", "short", &format!("{}/", &TOKEN[1..])] {
            assert!(Made::new(made.webhook.clone(), token).is_none());
        }
    }

    #[test]
    fn the_port_comes_with_hello_or_right_after() {
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        let mut hello = json!({"server":{"id":"s"},"webhooks":{"integrationsPort":9988}});
        asks.hello(&mut view, &hello);
        assert_eq!(view.integrations_port, Some(9988));
        // Sent as the device registers, before the rest is read.
        let event = json!({"event":"webhooks","channels":[],"integrationsPort":9990});
        crate::session::apply_event(&mut hello, event).unwrap();
        asks.hello(&mut view, &hello);
        assert_eq!(view.integrations_port, Some(9990));
        for (event, port) in [
            (json!({"event":"webhooks","channels":[]}), Some(9990)),
            (json!({"event":"webhooks","integrationsPort":0}), None),
        ] {
            crate::session::apply_event(&mut hello, event).unwrap();
            asks.hello(&mut view, &hello);
            assert_eq!(view.integrations_port, port);
        }
    }
}
