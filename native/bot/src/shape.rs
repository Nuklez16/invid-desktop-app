//! What the API and its events look like in JSON (docs/bots/api.md).
use crate::hub::now_ms;
use invid_core::{
    command::{ArgumentValue, Invocation, OptionKind, SlashCommand},
    community::Role,
    session::{Member, View},
    sidebar::Row,
    text::{AuthorKind, Content, Incoming, Message},
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};

pub fn kind(kind: AuthorKind) -> &'static str {
    match kind {
        AuthorKind::Person => "person",
        AuthorKind::Webhook => "webhook",
        AuthorKind::Bot => "bot",
    }
}

fn author(id: u64, name: &str, of: AuthorKind) -> Value {
    json!({"id":id,"name":name,"kind":kind(of)})
}

/// A new message, as it was told.
pub fn incoming(view: Option<&View>, m: &Incoming) -> Value {
    let name = view.map_or(m.author.as_str(), |v| {
        v.shown_author(m.kind, m.author_id, &m.author)
    });
    json!({
        "id": m.id,
        "channel": m.channel,
        "author": author(m.author_id, name, m.kind),
        "state": match m.kind {
            AuthorKind::Webhook => "webhook",
            _ => "ok",
        },
        "content": m.body,
        "created_at": m.created_at,
        "reply_to": m.reply_to,
        "attachments": m.attachments,
        "mentioned": m.mentioned,
        "command": m.command.as_ref().map(command),
    })
}

fn command(c: &Invocation) -> Value {
    json!({"bot":c.bot,"name":c.name})
}

/// What somebody asked of this bot. `known` is what it says it takes now.
pub fn asked(view: Option<&View>, m: &Incoming, c: &Invocation, known: &[SlashCommand]) -> Value {
    let args: Map<_, _> = (c.args.iter())
        .map(|a| (a.name.clone(), json!(a.value)))
        .collect();
    json!({
        "message": m.id,
        "channel": m.channel,
        "author": author(m.author_id,
            view.map_or(m.author.as_str(), |v| v.shown_author(m.kind, m.author_id, &m.author)), m.kind),
        "name": c.name,
        "args": args,
        "outdated": !fits(c, known),
        "created_at": m.created_at,
        "sent_at": m.sent_at,
        "device": m.device,
        "device_first_seen": m.device_first_seen,
        "device_added": m.device_added,
        // Unknown counts as new: the careful answer for whoever acts on it.
        "device_new": (m.device_first_seen)
            .is_none_or(|seen| now_ms().saturating_sub(seen) < NEW),
        "reply_to": m.reply_to,
    })
}

/// How long a device counts as new: see `device_new` in `docs/bots/api.md`.
const NEW: u64 = 24 * 60 * 60 * 1000;

/// Whether a command is one the bot takes now: whoever sent it may have
/// chosen from an older list.
fn fits(c: &Invocation, known: &[SlashCommand]) -> bool {
    let kind = |v: &ArgumentValue| -> OptionKind { v.kind() };
    known.iter().find(|k| k.name == c.name).is_some_and(|k| {
        (c.args.iter())
            .all(|a| (k.options.iter()).any(|o| o.name == a.name && o.kind == kind(&a.value)))
            && (k.options.iter()).all(|o| !o.required || c.arg(&o.name).is_some())
    })
}

/// A message from a channel's history, or one that changed.
pub fn message(view: Option<&View>, channel: &str, m: &Message) -> Value {
    let (state, content) = match &m.content {
        // Sealed by the server for whoever has the webhook's address: no
        // member signed it.
        Content::Text {
            body,
            verified: true,
            ..
        } if m.kind == AuthorKind::Webhook => ("webhook", Some(body.as_str())),
        Content::Text {
            body,
            verified: true,
            ..
        } => ("ok", Some(body.as_str())),
        Content::Text { body, .. } => ("unverified", Some(body.as_str())),
        Content::Unencrypted(body) => ("unencrypted", Some(body.as_str())),
        Content::Waiting => ("waiting", None),
        Content::Unreadable => ("unreadable", None),
        Content::Deleted => ("deleted", None),
    };
    let name = match view {
        Some(view) => view.message_author(m),
        None => m.shown_name.as_deref().unwrap_or(&m.author),
    };
    let reactions: Vec<_> = (m.reactions.iter().zip(&m.reactors))
        .map(|((emoji, count, me), users)| {
            json!({"emoji":emoji,"count":count,"me":me,"users":users})
        })
        .collect();
    let files: Vec<_> = (m.attachments.iter())
        .map(|a| json!({"name":a.name,"type":a.mime,"size":a.size}))
        .collect();
    json!({
        "id": m.id,
        "channel": channel,
        "author": author(m.author_id, name, m.kind),
        "state": state,
        "content": content,
        "created_at": m.created_at,
        "edited": m.edited,
        "pinned": m.pinned,
        "mine": m.mine,
        "reply_to": m.reply_to,
        "reactions": reactions,
        "attachments": files.len(),
        "files": files,
        "command": m.command.as_ref().map(command),
    })
}

/// Every channel and category the bot can see, by id.
pub fn channels(rows: &[Row]) -> BTreeMap<String, Value> {
    rows.iter().map(channel).collect()
}

/// The same in the order the server has them.
pub fn channel_list(rows: &[Row]) -> Vec<Value> {
    rows.iter().map(|row| channel(row).1).collect()
}

fn channel(row: &Row) -> (String, Value) {
    let (id, name, details, kind) = match row {
        Row::Category { id, name, .. } => {
            return (id.clone(), json!({"id":id,"name":name,"kind":"category"}));
        }
        Row::Text {
            id, name, details, ..
        } => (id, name, details, "text"),
        Row::Voice {
            id, name, details, ..
        } => (id, name, details, "voice"),
    };
    let value = json!({
        "id": id,
        "name": name,
        "kind": kind,
        "category": details.category,
        "topic": details.topic,
        "description": details.description,
        "slowmode": details.slowmode,
        "can_send": details.can_send_text,
        "can_manage_messages": details.can_manage_files,
    });
    (id.clone(), value)
}

/// Everyone the server knows, by id; None until that list has come.
pub fn members(view: &View) -> Option<BTreeMap<u64, Value>> {
    let known = view.community.known.as_ref()?;
    let online: HashMap<u64, &Member> = view.members.iter().map(|m| (m.id, m)).collect();
    let mut all: BTreeMap<u64, Value> = (known.iter())
        .map(|k| {
            let value = match online.get(&k.user_id) {
                Some(m) => present(m),
                None => json!({
                    "id": k.user_id,
                    "name": k.shown(),
                    "username": k.name,
                    "nickname": k.nickname,
                    "kind": kind(k.kind),
                    "roles": k.role_ids,
                    "online": false,
                    "voice_channel": null,
                    "timeout_until": k.timeout_until,
                }),
            };
            (k.user_id, value)
        })
        .collect();
    for m in view.members.iter() {
        all.entry(m.id).or_insert_with(|| present(m));
    }
    Some(all)
}

fn present(m: &Member) -> Value {
    json!({
        "id": m.id,
        "name": m.shown(),
        "username": m.username,
        "nickname": m.nickname,
        "kind": kind(m.kind),
        "roles": roles_of(m),
        "online": true,
        "voice_channel": m.channel_id,
        "timeout_until": m.timeout_until,
    })
}

/// The roles someone holds, Admin among them.
pub fn roles_of(m: &Member) -> Vec<String> {
    let mut roles = m.roles.clone();
    if m.admin && !roles.iter().any(|r| r == "admin") {
        roles.push("admin".into());
    }
    roles
}

pub fn role(r: &Role) -> Value {
    json!({
        "id": r.id,
        "name": r.name,
        "colour": r.colour,
        "position": r.position,
        "permissions": r.permissions,
        "mentionable": r.mentionable,
    })
}

pub fn server(view: &View) -> Value {
    let s = &view.community.server;
    json!({"id":s.id,"name":s.name,"version":s.version})
}

/// The bot itself.
pub fn me(view: &View) -> Value {
    let standing = &view.board.standing;
    let name = view.name_of(standing.me);
    json!({
        "id": standing.me,
        "name": name,
        "roles": standing.roles,
        "permissions": standing.permissions,
        "timeout_until": standing.timeout_until,
    })
}

/// What the bot says it can be asked for now.
pub fn commands(view: &View) -> &[SlashCommand] {
    let me = view.board.standing.me;
    let own = view.community.commands.iter().find(|b| b.id == me);
    own.map_or(&[], |b| &b.commands)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use invid_core::community::KnownMember;

    pub fn known(id: u64, name: &str) -> KnownMember {
        KnownMember {
            user_id: id,
            name: name.into(),
            nickname: None,
            role_ids: Vec::new(),
            last_seen: Some(5),
            timeout_until: None,
            kind: AuthorKind::Person,
        }
    }

    pub fn online(id: u64, name: &str) -> Member {
        Member {
            id,
            username: name.into(),
            devices: 1,
            ..Default::default()
        }
    }

    pub fn view(members: Vec<Member>, known: Option<Vec<KnownMember>>) -> View {
        let mut view = View {
            channels: Default::default(),
            members: members.into(),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Default::default(),
        };
        view.community.known = known;
        view
    }

    pub fn said(command: Option<Invocation>) -> Incoming {
        Incoming {
            id: 9,
            channel: "c".into(),
            author_id: 5,
            kind: AuthorKind::Person,
            author: "ana".into(),
            created_at: 1000,
            sent_at: 900,
            live: true,
            device: "dev".into(),
            device_first_seen: Some(500),
            device_added: false,
            reply_to: Some(3),
            body: "/roll sides:20".into(),
            attachments: 0,
            mentioned: false,
            command,
        }
    }

    /// A message of a channel's history, by its number.
    pub fn said_by(id: u64, there: bool) -> Message {
        let text = Content::Text {
            body: "hi".into(),
            verified: true,
            attachments: 0,
        };
        Message {
            id,
            content: if there { text } else { Content::Deleted },
            ..Default::default()
        }
    }

    fn roll(args: Value) -> Invocation {
        serde_json::from_value(json!({"bot":1u64 << 52,"name":"roll","args":args})).unwrap()
    }

    #[test]
    fn a_command_has_typed_arguments_and_says_when_it_is_outdated() {
        let known: Vec<SlashCommand> = serde_json::from_value(json!([{"name":"roll",
            "description":"Roll","options":[
                {"name":"sides","description":"How many","type":"integer","required":true},
                {"name":"who","description":"Who","type":"user"}]}]))
        .unwrap();
        let c = roll(json!([{"name":"sides","type":"integer","value":20},
            {"name":"who","type":"user","value":5}]));
        let mut ana = online(5, "ana");
        ana.nickname = Some("Ana B".into());
        let view = view(vec![ana], None);
        assert_eq!(
            asked(Some(&view), &said(None), &c, &known),
            json!({"message":9,"channel":"c","author":{"id":5,"name":"Ana B","kind":"person"},
                "name":"roll","args":{"sides":{"type":"integer","value":20},
                "who":{"type":"user","value":5}},"outdated":false,"created_at":1000,"sent_at":900,
                "device":"dev","device_first_seen":500,"device_added":false,"device_new":false,
                "reply_to":3})
        );
        let new = |seen| {
            let mut m = said(None);
            m.device_first_seen = seen;
            asked(None, &m, &c, &known)["device_new"].clone()
        };
        assert_eq!(new(None), true);
        assert_eq!(new(Some(now_ms())), true);
        assert_eq!(new(Some(now_ms() - NEW)), false);
        let old = |args| asked(None, &said(None), &roll(args), &known)["outdated"].clone();
        assert_eq!(old(json!([])), true);
        assert_eq!(
            old(json!([{"name":"sides","type":"string","value":"20"}])),
            true
        );
        assert_eq!(
            old(json!([{"name":"sides","type":"integer","value":1},
            {"name":"gone","type":"boolean","value":true}])),
            true
        );
        assert_eq!(asked(None, &said(None), &c, &[])["outdated"], true);
    }

    #[test]
    fn only_verified_text_is_called_ok() {
        let shown = |content| {
            let m = Message {
                id: 4,
                author: "ana".into(),
                content,
                ..Default::default()
            };
            let v = message(None, "c", &m);
            (v["state"].clone(), v["content"].clone())
        };
        let text = |verified| Content::Text {
            body: "hi".into(),
            verified,
            attachments: 0,
        };
        assert_eq!(shown(text(true)), (json!("ok"), json!("hi")));
        assert_eq!(shown(text(false)), (json!("unverified"), json!("hi")));
        let hook = |verified| {
            let m = Message {
                kind: AuthorKind::Webhook,
                content: text(verified),
                ..Default::default()
            };
            message(None, "c", &m)["state"].clone()
        };
        assert_eq!(
            (hook(true), hook(false)),
            (json!("webhook"), json!("unverified"))
        );
        let mut told = said(None);
        assert_eq!(incoming(None, &told)["state"], "ok");
        told.kind = AuthorKind::Webhook;
        assert_eq!(incoming(None, &told)["state"], "webhook");
        assert_eq!(shown(Content::Waiting), (json!("waiting"), Value::Null));
        assert_eq!(
            shown(Content::Unreadable),
            (json!("unreadable"), Value::Null)
        );
        assert_eq!(shown(Content::Deleted), (json!("deleted"), Value::Null));
    }
}
