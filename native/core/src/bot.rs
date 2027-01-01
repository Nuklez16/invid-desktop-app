//! Bots (the server feature `bot`): programs that are members of a server,
//! and sign in with a token in place of a website account. This is their
//! upkeep, by someone with [`MANAGE`], and the way in for a program that is
//! one (`Discovery::open_bot`). What a bot can be asked for is in
//! [`crate::command`].
use crate::community::{clean_name, display, plain_id, user_id};
use serde_json::{Value, json};
use zeroize::Zeroizing;

/// The server feature for bots.
pub const FEATURE: &str = "bot";
/// The permission to manage them.
pub const MANAGE: &str = "server.manage";
/// The longest name, in UTF-16 units, as the server counts.
pub const NAME_MAX: usize = 64;
/// The most bots a server has.
pub const BOTS_MAX: usize = 50;
/// The most of a bot's devices kept of what a server lists.
const DEVICES_MAX: usize = 8;
/// Bots and webhooks are numbered from here up, people below.
const FIRST: u64 = 1 << 52;

/// Someone named with a bot, by id and account name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    pub id: u64,
    pub name: String,
}

impl Person {
    fn read(v: &Value) -> Self {
        Self {
            id: user_id(&v["id"]).unwrap_or(0),
            name: display(&v["username"], 64),
        }
    }
}

/// A device a bot signed in on. `Request::RemoveDevice` removes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotDevice {
    pub id: String,
    /// In ms since the epoch, as the next.
    pub created_at: u64,
    pub last_seen: Option<u64>,
    pub connected: bool,
}

/// A bot as the server lists it to those who manage them, without its token:
/// that is told once, in [`Made`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bot {
    pub id: u64,
    pub name: String,
    pub creator: Person,
    pub created_at: u64,
    /// Who got its token last. Where they may do less than the bot, it can't
    /// sign in (`needs_token`).
    pub token_by: Person,
    /// It can't sign in until someone gives it a new token.
    pub needs_token: bool,
    pub devices: Vec<BotDevice>,
}

impl Bot {
    pub(crate) fn read(v: &Value) -> Option<Self> {
        let device = |d: &Value| {
            Some(BotDevice {
                id: plain_id(&d["id"], 64)?,
                created_at: d["createdAt"].as_u64().unwrap_or(0),
                last_seen: d["lastSeen"].as_u64(),
                connected: d["connected"] == true,
            })
        };
        Some(Self {
            id: user_id(&v["id"])?,
            name: display(&v["name"], NAME_MAX),
            creator: Person::read(&v["creator"]),
            created_at: v["createdAt"].as_u64().unwrap_or(0),
            token_by: Person::read(&v["tokenBy"]),
            needs_token: v["needsToken"] == true,
            devices: (v["devices"].as_array().into_iter().flatten())
                .filter_map(device)
                .take(DEVICES_MAX)
                .collect(),
        })
    }
}

pub(crate) fn bots(value: &Value) -> Vec<Bot> {
    (value.as_array().into_iter().flatten())
        .filter_map(Bot::read)
        .take(BOTS_MAX)
        .collect()
}

/// A bot's token. Whoever holds it is the bot. Debug leaves it out, and each
/// copy is wiped as it is dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Token(Zeroizing<String>);

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Token")
    }
}

impl Token {
    /// None for something that is no token, such as part of one.
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        let whole = text.len() == 43
            && (text.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        whole.then(|| Self(Zeroizing::new(text.to_owned())))
    }

    /// The token itself, to show once or to sign in with.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

/// A bot just made or given a new token, which the server can't tell again.
/// Keep it only while the token is shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    pub bot: Bot,
    pub token: Token,
}

impl Made {
    pub(crate) fn read(reply: &Value) -> Option<Self> {
        Some(Self {
            bot: Bot::read(&reply["bot"])?,
            token: Token::new(reply["token"].as_str()?)?,
        })
    }
}

/// Bots that can't sign in any more until someone gives each a new token,
/// because of a change just made (`Community::bots_need_token`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NeedToken {
    /// Grows with each change that did this.
    pub seq: u64,
    pub bots: Vec<Person>,
}

/// The bots a reply says need a new token: any reply can.
pub(crate) fn need_token(reply: &Value) -> Vec<Person> {
    (reply["botsNeedToken"].as_array().into_iter().flatten())
        .filter_map(|b| {
            Some(Person {
                id: user_id(&b["id"])?,
                name: display(&b["name"], NAME_MAX),
            })
        })
        .take(BOTS_MAX)
        .collect()
}

/// A bot's name as typed, cleaned as the server cleans names.
pub fn name(text: &str) -> Result<String, &'static str> {
    let name = clean_name(text);
    match (1..=NAME_MAX).contains(&name.encode_utf16().count()) {
        true => Ok(name),
        false => Err("A bot's name is 1 to 64 characters."),
    }
}

/// Whether a number is one a bot has (or a webhook, which never signs in).
pub(crate) fn is_id(id: u64) -> bool {
    (FIRST..(1 << 53) - 1).contains(&id)
}

pub(crate) fn create(text: &str) -> Result<Value, &'static str> {
    Ok(json!({"op":"bot.create","name":name(text)?}))
}

pub(crate) fn update(id: u64, text: &str) -> Result<Value, &'static str> {
    Ok(json!({"op":"bot.update","botId":id,"name":name(text)?}))
}

pub(crate) fn token(id: u64, remove_devices: bool) -> Value {
    json!({"op":"bot.token","botId":id,"removeDevices":remove_devices})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::SlashCommand;
    use crate::community::{Community, Follow, Kind, Pending, Request, Tracker};

    const LAST: u64 = FIRST + 7;
    const TOKEN: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCdE";

    fn one(id: u64, name: &str, needs: bool) -> Value {
        json!({"id":id,"name":name,"avatar":null,"creator":{"id":5,"username":"Sam"},"createdAt":1,
            "tokenBy":{"id":6,"username":"Ana"},"needsToken":needs,
            "devices":[{"id":"dev","createdAt":2,"lastSeen":3,"connected":true}, 4]})
    }

    struct Bench {
        view: Community,
        asks: Tracker,
        re: u64,
    }

    impl Bench {
        fn new() -> Self {
            Self {
                view: Community::default(),
                asks: Tracker::default(),
                re: 0,
            }
        }
        fn ask(&mut self, request: Request, mut reply: Value) -> (Value, Option<Follow>) {
            let (record, pending) = self
                .asks
                .prepare(&mut self.view, request)
                .expect("a record");
            self.re += 1;
            self.asks.sent(self.re, pending);
            reply["re"] = self.re.into();
            let reply: Value = serde_json::from_str(&reply.to_string()).unwrap();
            self.asks.need_token(&mut self.view, &reply);
            (record, self.asks.reply(&mut self.view, &reply))
        }
        fn kind(&self) -> (Kind, bool) {
            let (_, outcome) = self.view.result.as_ref().unwrap();
            (outcome.kind, outcome.ok)
        }
        fn listed(&self) -> Vec<(u64, bool)> {
            let list = self.view.bots.iter().flatten();
            list.map(|b| (b.id, b.needs_token)).collect()
        }
    }

    #[test]
    fn bots_are_made_listed_changed_and_deleted() {
        let mut b = Bench::new();
        let list = json!({"ok":true,"bots":[one(FIRST, "Dice", false), 3, {"id":0}]});
        let (record, _) = b.ask(Request::ListBots, list);
        assert_eq!(record, json!({"op":"bot.list"}));
        assert_eq!(b.view.result, None);
        let dice = &b.view.bots.as_ref().unwrap()[0];
        assert_eq!((dice.creator.id, dice.token_by.name.as_str()), (5, "Ana"));
        assert_eq!((dice.devices.len(), dice.devices[0].connected), (1, true));
        let refused = json!({"ok":false,"error":"busy","message":"Busy."});
        b.ask(Request::ListBots, refused);
        assert_eq!(b.view.bots_refused.as_deref(), Some("Busy."));

        let request = Request::CreateBot {
            number: 1,
            name: " Music ".into(),
        };
        let reply = json!({"ok":true,"bot":one(LAST, "Music", false),"token":TOKEN});
        let (record, _) = b.ask(request, reply);
        assert_eq!(record, json!({"op":"bot.create","name":"Music"}));
        assert_eq!(b.kind(), (Kind::CreateBot, true));
        assert_eq!(b.view.bot_answer, Some((1, true)));
        let (number, made) = b.view.made_bot.clone().unwrap();
        assert_eq!((number, made.bot.id), (1, LAST));
        assert_eq!(made.token.secret(), TOKEN);
        assert!(!format!("{:?}{made:?}", b.view).contains(TOKEN));
        assert_eq!(b.listed(), [(FIRST, false), (LAST, false)]);

        // The server lists oldest first; a renamed one keeps its place.
        let request = Request::UpdateBot {
            number: 2,
            id: FIRST,
            name: "Dice 2".into(),
        };
        let reply = json!({"ok":true,"bot":one(FIRST, "Dice 2", false)});
        let (record, _) = b.ask(request, reply);
        assert_eq!(
            record,
            json!({"op":"bot.update","botId":FIRST,"name":"Dice 2"})
        );
        assert_eq!(b.view.bots.as_ref().unwrap()[0].name, "Dice 2");

        let request = Request::RegenerateBot {
            number: 3,
            id: LAST,
            remove_devices: true,
        };
        let fresh = TOKEN.replace("Ab", "Zz");
        let reply = json!({"ok":true,"bot":one(LAST, "Music", false),"token":fresh});
        let (record, _) = b.ask(request, reply);
        assert_eq!(
            record,
            json!({"op":"bot.token","botId":LAST,"removeDevices":true})
        );
        assert_eq!(b.kind(), (Kind::RegenerateBot, true));
        assert_eq!(b.view.made_bot.as_ref().unwrap().1.token.secret(), fresh);
        b.asks.prepare(&mut b.view, Request::ForgetBotToken(3));
        assert_eq!(b.view.made_bot, None);

        let (record, follow) = b.ask(Request::DeleteBot(FIRST), json!({"ok":true}));
        assert_eq!(record, json!({"op":"bot.delete","botId":FIRST}));
        let list = Follow::Send(json!({"op":"bot.list"}), Pending::Bots);
        assert_eq!(follow, Some(list));
        assert_eq!(b.listed(), [(LAST, false)]);
        let refused = json!({"ok":false,"error":"forbidden"});
        b.ask(Request::DeleteBot(LAST), refused);
        assert_eq!(b.kind(), (Kind::DeleteBot, false));
        assert_eq!(b.listed(), [(LAST, false)]);
    }

    #[test]
    fn a_token_is_kept_only_for_who_waits_for_it() {
        let mut b = Bench::new();
        let renew = |number| Request::RegenerateBot {
            number,
            id: LAST,
            remove_devices: false,
        };
        let reply = json!({"ok":true,"bot":one(LAST, "Music", false),"token":TOKEN});
        b.ask(renew(4), reply.clone());
        assert!(b.view.made_bot.is_some());
        // Gone with the next request, and with the bot.
        assert!(b.asks.prepare(&mut b.view, renew(5)).is_some());
        assert_eq!(b.view.made_bot, None);
        b.ask(renew(6), reply.clone());
        b.ask(Request::DeleteBot(LAST), json!({"ok":true}));
        assert_eq!(b.view.made_bot, None);
        // No longer wanted before it came.
        let (_, pending) = b.asks.prepare(&mut b.view, renew(7)).unwrap();
        b.asks.sent(99, pending);
        b.asks.prepare(&mut b.view, Request::ForgetBotToken(7));
        let mut late = reply;
        late["re"] = 99.into();
        b.asks.reply(&mut b.view, &late);
        assert_eq!(b.view.made_bot, None);
    }

    #[test]
    fn any_reply_can_say_that_bots_need_a_new_token() {
        let mut b = Bench::new();
        let list = json!([one(FIRST, "Dice", false), one(LAST, "Music", false)]);
        b.ask(Request::ListBots, json!({"ok":true,"bots":list}));
        let need = |ids: &[u64]| {
            let bots: Vec<_> = ids.iter().map(|id| json!({"id":id,"name":"Bot"})).collect();
            json!({"ok":true,"botsNeedToken":bots})
        };
        b.ask(Request::MemberRoles(LAST, Vec::new()), need(&[LAST]));
        let told = b.view.bots_need_token.clone().unwrap();
        assert_eq!((told.seq, told.bots[0].id), (1, LAST));
        assert_eq!(b.listed(), [(FIRST, false), (LAST, true)]);
        // An answer that says nothing of it leaves it, and so does a list.
        b.ask(Request::DeleteRole("r".into()), json!({"ok":true}));
        assert_eq!(b.view.bots_need_token, Some(told));
        b.ask(Request::DeleteRole("q".into()), need(&[FIRST, LAST]));
        let told = b.view.bots_need_token.clone().unwrap();
        assert_eq!((told.seq, told.bots.len()), (2, 2));
        // One is given a token, the other goes.
        let request = Request::RegenerateBot {
            number: 1,
            id: LAST,
            remove_devices: false,
        };
        let reply = json!({"ok":true,"bot":one(LAST, "Music", false),"token":TOKEN});
        b.ask(request, reply);
        let left = &b.view.bots_need_token.as_ref().unwrap().bots;
        assert_eq!(left.iter().map(|p| p.id).collect::<Vec<_>>(), [FIRST]);
        b.ask(Request::DeleteBot(FIRST), json!({"ok":true}));
        assert_eq!(b.view.bots_need_token, None);
        // The numbers go on, so the next is seen as new.
        b.ask(Request::DeleteRole("p".into()), need(&[LAST]));
        assert_eq!(b.view.bots_need_token.as_ref().unwrap().seq, 3);
    }

    #[test]
    fn a_name_or_command_the_server_refuses_never_leaves() {
        let mut b = Bench::new();
        for text in ["", " \u{200b} ", &"🦀".repeat(33)] {
            let request = Request::CreateBot {
                number: 3,
                name: text.into(),
            };
            assert_eq!(b.asks.prepare(&mut b.view, request), None);
            assert_eq!(b.view.bot_answer.take(), Some((3, false)));
        }
        assert!(name(&"🦀".repeat(32)).is_ok());
        let command = |name: &str| SlashCommand {
            name: name.into(),
            description: "Says something".into(),
            options: Vec::new(),
        };
        // Only a bot has commands.
        let request = Request::SetCommands(vec![command("say")]);
        assert_eq!(b.asks.prepare(&mut b.view, request.clone()), None);
        assert_eq!(b.kind(), (Kind::SetCommands, false));
        b.view.is_bot = true;
        let (record, _) = b.ask(request, json!({"ok":true,"commands":[]}));
        assert_eq!(record["op"], "command.set");
        assert_eq!(b.kind(), (Kind::SetCommands, true));
        let request = Request::SetCommands(vec![command("Say it")]);
        assert_eq!(b.asks.prepare(&mut b.view, request), None);
        assert_eq!(b.kind(), (Kind::SetCommands, false));
    }

    #[test]
    fn only_a_whole_token_is_one() {
        assert!(Token::new(&format!(" {TOKEN}\n")).is_some());
        for text in ["", &TOKEN[1..], &format!("{}/", &TOKEN[1..])] {
            assert!(Token::new(text).is_none());
        }
        assert!(is_id(FIRST) && !is_id(FIRST - 1) && !is_id((1 << 53) - 1));
    }
}
