//! Slash commands (the server feature `command`): what bots say they can be
//! asked for, and the message that asks. Such a message is an ordinary sealed
//! one that older apps read as its words, `/roll sides:20`. What the bot goes
//! by is a record beside those words, with a signature of its own
//! (docs/native/slash-commands.md). The server's `command` on the message
//! says only that the sender may use commands there.
use crate::community::{clean_name, display, plain_id, user_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};

/// The server feature for slash commands.
pub const FEATURE: &str = "command";
/// The permission to use them, given for each channel.
pub const USE: &str = "command.use";
/// The most commands a bot has, and options one of them takes.
pub const COMMANDS_MAX: usize = 50;
pub const OPTIONS_MAX: usize = 10;
/// The longest name of a command or an option.
pub const NAME_MAX: usize = 32;
/// The longest description, in UTF-16 units, as the server counts.
pub const DESCRIPTION_MAX: usize = 100;
/// The longest list of a bot's commands, in bytes of JSON.
pub const LIST_MAX: usize = 32 * 1024;
/// The longest text given for an option, in characters.
pub const STRING_MAX: usize = 1000;
/// Whole numbers past this aren't the same in every program.
pub const INTEGER_MAX: i64 = (1 << 53) - 1;
/// The longest id of a channel or a role.
const ID_MAX: usize = 128;
/// The most bots whose commands are kept.
const BOTS_MAX: usize = 200;

/// What an option takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OptionKind {
    String,
    Integer,
    Boolean,
    User,
    Channel,
    Role,
}

/// One option of a command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOption {
    pub name: String,
    pub description: String,
    #[serde(rename = "type")]
    pub kind: OptionKind,
    #[serde(default)]
    pub required: bool,
}

/// Something a bot can be asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub options: Vec<CommandOption>,
}

/// The commands of one bot. Whether it is connected is told by
/// `session::View::online`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BotCommands {
    pub id: u64,
    pub name: String,
    pub commands: Vec<SlashCommand>,
}

/// What was chosen for an option. A person, channel or role is named by id:
/// it may be gone, or never have been, so whoever acts on it looks it up.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "lowercase")]
pub enum ArgumentValue {
    String(String),
    Integer(i64),
    Boolean(bool),
    User(u64),
    Channel(String),
    Role(String),
}

impl ArgumentValue {
    pub fn kind(&self) -> OptionKind {
        match self {
            Self::String(_) => OptionKind::String,
            Self::Integer(_) => OptionKind::Integer,
            Self::Boolean(_) => OptionKind::Boolean,
            Self::User(_) => OptionKind::User,
            Self::Channel(_) => OptionKind::Channel,
            Self::Role(_) => OptionKind::Role,
        }
    }

    fn check(&self) -> Result<(), &'static str> {
        let id = |id: &str| plain_id(&id.into(), ID_MAX).is_some();
        match self {
            Self::String(s) if !(1..=STRING_MAX).contains(&s.chars().count()) => {
                Err("An option's text is 1 to 1000 characters.")
            }
            Self::Integer(n) if !(-INTEGER_MAX..=INTEGER_MAX).contains(n) => {
                Err("That number is too large.")
            }
            Self::User(n) if user_id(&json!(n)).is_none() => Err("Choose someone."),
            Self::Channel(s) if !id(s) => Err("Choose a channel."),
            Self::Role(s) if !id(s) => Err("Choose a role."),
            _ => Ok(()),
        }
    }
}

/// An option and what was chosen for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Argument {
    pub name: String,
    #[serde(flatten)]
    pub value: ArgumentValue,
}

/// A command as someone asked a bot for it: also the exact record in a
/// message's plaintext. On a [`crate::text::Message`] it is there only once
/// the server's word and the sender's signature agree on it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invocation {
    pub bot: u64,
    pub name: String,
    pub args: Vec<Argument>,
}

impl Invocation {
    pub fn arg(&self, name: &str) -> Option<&ArgumentValue> {
        (self.args.iter()).find_map(|a| (a.name == name).then_some(&a.value))
    }

    /// The record as it stands in a signed plaintext, taken only if it is
    /// written as the format says (docs/native/slash-commands.md): objects
    /// with each field once and no others, and whole numbers in plain digits.
    /// Two programs that read one record differently would do different
    /// things on one order.
    pub(crate) fn read(raw: &str) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Record<'a> {
            bot: u64,
            name: String,
            #[serde(borrow)]
            args: Vec<&'a RawValue>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Given<'a> {
            name: String,
            #[serde(borrow, rename = "type")]
            kind: &'a RawValue,
            #[serde(borrow)]
            value: &'a RawValue,
        }
        // Serde would take an array for a struct too.
        fn object<'a, T: Deserialize<'a>>(raw: &'a str) -> Option<T> {
            raw.trim_start().starts_with('{').then_some(())?;
            serde_json::from_str(raw).ok()
        }
        fn value<'a, T: Deserialize<'a>>(raw: &'a RawValue) -> Option<T> {
            serde_json::from_str(raw.get()).ok()
        }
        let given = |raw: &&RawValue| {
            let Given {
                name,
                kind,
                value: v,
            } = object(raw.get())?;
            let kind: String = value(kind)?;
            let value = match kind.as_str() {
                "string" => ArgumentValue::String(value(v)?),
                "integer" => ArgumentValue::Integer(value(v)?),
                "boolean" => ArgumentValue::Boolean(value(v)?),
                "user" => ArgumentValue::User(value(v)?),
                "channel" => ArgumentValue::Channel(value(v)?),
                "role" => ArgumentValue::Role(value(v)?),
                _ => return None,
            };
            Some(Argument { name, value })
        };
        let Record { bot, name, args } = object(raw)?;
        let args = args.iter().map(given).collect::<Option<_>>()?;
        Some(Self { bot, name, args }).filter(|c| c.check().is_ok())
    }

    /// Whether it is one this app would make.
    pub(crate) fn check(&self) -> Result<(), &'static str> {
        if user_id(&json!(self.bot)).is_none() || !is_name(&self.name) {
            return Err("That command isn't valid.");
        }
        if self.args.len() > OPTIONS_MAX
            || !(self.args.iter()).all(|a| is_name(&a.name))
            || !distinct(self.args.iter().map(|a| &a.name))
        {
            return Err("Those options aren't valid.");
        }
        self.args.iter().try_for_each(|a| a.value.check())
    }

    /// Whether `message`, as the server gave it, has this command beside it.
    pub(crate) fn flagged(&self, message: &Value) -> bool {
        let flag = &message["command"];
        flag["bot"] == self.bot && flag["name"] == self.name.as_str()
    }

    /// The record that goes beside the message in `text.send`.
    pub(crate) fn flag(&self) -> Value {
        json!({"bot":self.bot,"name":self.name})
    }

    /// Checked against what the bot said the command takes.
    pub fn fits(&self, command: &SlashCommand) -> Result<(), &'static str> {
        self.check()?;
        let known = |a: &Argument| {
            (command.options.iter()).any(|o| o.name == a.name && o.kind == a.value.kind())
        };
        if !self.args.iter().all(known) {
            return Err("This command has changed. Choose it again.");
        }
        let missing = |o: &&CommandOption| o.required && self.arg(&o.name).is_none();
        match command.options.iter().any(|o| missing(&o)) {
            true => Err("Fill in every option this command needs."),
            false => Ok(()),
        }
    }

    /// The message's words, which every app shows: `/roll sides:20`. People,
    /// channels and roles go by the names `view` has for them. Those mention
    /// nobody: naming someone for an option isn't talking to them.
    pub fn words(&self, view: &crate::session::View) -> String {
        use crate::sidebar::Row;
        self.spelt(|value| match value {
            ArgumentValue::String(s) => s.clone(),
            ArgumentValue::Integer(n) => n.to_string(),
            ArgumentValue::Boolean(b) => b.to_string(),
            ArgumentValue::User(id) => view
                .name_of(*id)
                .map_or_else(|| id.to_string(), |name| unmentioned(name, '@', *id)),
            ArgumentValue::Channel(id) => (view.channels.iter())
                .find_map(|row| match row {
                    Row::Text { id: i, name, .. } | Row::Voice { id: i, name, .. } => {
                        (i == id).then(|| unmentioned(name, '#', id))
                    }
                    Row::Category { .. } => None,
                })
                .unwrap_or_else(|| id.clone()),
            ArgumentValue::Role(id) => (view.community.role(id))
                .map_or_else(|| id.clone(), |role| unmentioned(&role.name, '@', id)),
        })
    }

    /// The words to show where a message's text goes as plain words: a quote,
    /// a notification, a search result. Whoever signed the message may have
    /// written something else in its text. People and roles are `<@...>`
    /// tokens as in any text, for who shows it to name; `channel` names one.
    pub(crate) fn plain(&self, channel: impl Fn(&str) -> Option<String>) -> String {
        self.as_read(|value| match value {
            ArgumentValue::String(s) => s.clone(),
            ArgumentValue::Integer(n) => n.to_string(),
            ArgumentValue::Boolean(yes) => yes_no(*yes).into(),
            ArgumentValue::User(id) => format!("<@{id}>"),
            ArgumentValue::Role(id) => format!("<@&{id}>"),
            ArgumentValue::Channel(id) => channel(id).map_or_else(
                || "unknown channel".into(),
                |name| unmentioned(&name, '#', id),
            ),
        })
    }

    /// A command as a person reads it: `/say text: “for luck” loud: yes`, with
    /// what `shown` makes of each value. Every place that shows one as plain
    /// words goes through here, so that they all read the same and no value
    /// can pass for another option.
    pub fn as_read(&self, shown: impl Fn(&ArgumentValue) -> String) -> String {
        let mut out = format!("/{}", self.name);
        for Argument { name, value } in &self.args {
            let said = clean(&shown(value));
            let said = match value {
                ArgumentValue::String(_) => quoted(&said),
                _ => said,
            };
            out.push_str(&format!(" {name}: {said}"));
        }
        out
    }

    fn spelt(&self, shown: impl Fn(&ArgumentValue) -> String) -> String {
        let mut out = format!("/{}", self.name);
        for Argument { name, value } in &self.args {
            out.push_str(&format!(" {name}:{}", shown(value)));
        }
        out
    }
}

/// A value's text on one line, without what a changed app could put in it to
/// look like more than one: breaks become a space, and characters that turn
/// the direction of text or can't be seen go. The joiners stay: emoji and
/// some scripts need them.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{061C}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' => {}
            '\u{2060}'..='\u{206F}' | '\u{FEFF}' => {}
            '\u{2028}' | '\u{2029}' => out.push(' '),
            c if c.is_control() => {
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// A text in quotes that it can't seem to end: double quotes inside it
/// become single ones.
fn quoted(text: &str) -> String {
    const DOUBLE: [char; 6] = [
        '"', '\u{201C}', '\u{201D}', '\u{201E}', '\u{201F}', '\u{FF02}',
    ];
    format!("\u{201C}{}\u{201D}", text.replace(DOUBLE, "'"))
}

/// How a yes/no option reads.
pub fn yes_no(yes: bool) -> &'static str {
    if yes { "yes" } else { "no" }
}

/// A name with its mark, or the id where that would mention someone.
fn unmentioned(name: &str, mark: char, id: impl std::fmt::Display) -> String {
    let shown = format!("{mark}{name}");
    match crate::mentions::Mentions::extract(&shown) {
        Some(_) => id.to_string(),
        None => shown,
    }
}

/// Whether something may be the name of a command or an option.
pub fn is_name(name: &str) -> bool {
    (1..=NAME_MAX).contains(&name.len())
        && (name.bytes()).all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'))
}

fn distinct<'a>(names: impl Iterator<Item = &'a String>) -> bool {
    let mut seen = std::collections::HashSet::new();
    names.into_iter().all(|name| seen.insert(name))
}

/// The record that sets a bot's commands, refused here where the server
/// would refuse it, in the same words.
pub(crate) fn set(mut commands: Vec<SlashCommand>) -> Result<Value, &'static str> {
    const NAMES: &str = "A name is 1 to 32 characters: a to z, 0 to 9, _ and -.";
    let describe = |text: &mut String| {
        *text = clean_name(text);
        match (1..=DESCRIPTION_MAX).contains(&text.encode_utf16().count()) {
            true => Ok(()),
            false => Err("A description is 1 to 100 characters."),
        }
    };
    if commands.len() > COMMANDS_MAX {
        return Err("A bot can have up to 50 commands.");
    }
    for command in &mut commands {
        if !is_name(&command.name) || !command.options.iter().all(|o| is_name(&o.name)) {
            return Err(NAMES);
        }
        describe(&mut command.description)?;
        if command.options.len() > OPTIONS_MAX {
            return Err("A command can have up to 10 options.");
        }
        if !distinct(command.options.iter().map(|o| &o.name)) {
            return Err("Two options of a command have the same name.");
        }
        (command.options.iter_mut()).try_for_each(|o| describe(&mut o.description))?;
    }
    if !distinct(commands.iter().map(|c| &c.name)) {
        return Err("Two commands have the same name.");
    }
    let list = json!(commands);
    if list.to_string().len() > LIST_MAX {
        return Err("A bot's commands can be up to 32 KB together.");
    }
    Ok(json!({"op":"command.set","commands":list}))
}

/// Every bot's commands, from the `commands` event. A command this app can't
/// make out, such as one with a kind of option it doesn't know, is left out.
pub(crate) fn listed(event: &Value) -> Vec<BotCommands> {
    let command = |v: &Value| {
        let mut c = SlashCommand::deserialize(v).ok()?;
        let whole = is_name(&c.name)
            && c.options.len() <= OPTIONS_MAX
            && c.options.iter().all(|o| is_name(&o.name))
            && distinct(c.options.iter().map(|o| &o.name));
        let clean = |text: &mut String| *text = display(&text.as_str().into(), DESCRIPTION_MAX);
        clean(&mut c.description);
        c.options.iter_mut().for_each(|o| clean(&mut o.description));
        whole.then_some(c)
    };
    (event["bots"].as_array().into_iter().flatten())
        .filter_map(|bot| {
            let commands: Vec<_> = (bot["commands"].as_array().into_iter().flatten())
                .filter_map(command)
                .take(COMMANDS_MAX)
                .collect();
            Some(BotCommands {
                id: user_id(&bot["id"])?,
                name: display(&bot["name"], 64),
                commands,
            })
        })
        .filter(|bot| !bot.commands.is_empty())
        .take(BOTS_MAX)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roll() -> SlashCommand {
        SlashCommand::deserialize(&json!({"name":"roll","description":"Roll a die","options":[
            {"name":"sides","description":"How many","type":"integer","required":true},
            {"name":"for","description":"Who for","type":"user"}]}))
        .unwrap()
    }

    fn ask(args: Value) -> Invocation {
        Invocation::deserialize(&json!({"bot":1u64 << 52,"name":"roll","args":args})).unwrap()
    }

    #[test]
    fn a_list_the_server_would_refuse_never_leaves() {
        let record = set(vec![roll()]).unwrap();
        assert_eq!(record["op"], "command.set");
        assert_eq!(record["commands"][0]["options"][1]["required"], false);
        assert!(set(Vec::new()).is_ok());
        let change = |f: &dyn Fn(&mut SlashCommand)| {
            let mut c = roll();
            f(&mut c);
            set(vec![c])
        };
        assert!(change(&|c| c.name = "Roll".into()).is_err());
        assert!(change(&|c| c.name = "r".repeat(33)).is_err());
        assert!(change(&|c| c.description = " \u{200b}".into()).is_err());
        assert!(change(&|c| c.description = "x".repeat(101)).is_err());
        assert!(change(&|c| c.options[1].name = "sides".into()).is_err());
        assert!(change(&|c| c.options[1].description = String::new()).is_err());
        assert!(change(&|c| c.options = vec![c.options[0].clone(); 11]).is_err());
        assert!(set(vec![roll(), roll()]).is_err());
        let many = |n: usize, long: usize| {
            (0..n).map(move |i| {
                let mut c = roll();
                (c.name, c.options) = (format!("c{i}"), Vec::new());
                for o in 0..long {
                    let mut option = roll().options[0].clone();
                    (option.name, option.description) = (format!("o{o}"), "x".repeat(100));
                    c.options.push(option);
                }
                c
            })
        };
        assert!(set(many(50, 0).collect()).is_ok());
        assert!(set(many(51, 0).collect()).is_err());
        assert!(set(many(50, 10).collect()).is_err());
    }

    #[test]
    fn the_list_is_read_with_care() {
        let known = json!(roll());
        let odd = json!({"name":"x","description":"","options":[
            {"name":"a","description":"","type":"colour"}]});
        let bots = listed(&json!({"bots":[
            {"id":1u64 << 52,"name":"Dice","commands":[known, odd, 5]},
            {"id":"no","name":"?","commands":[known]},
            {"id":9,"name":"Idle","commands":[]}]}));
        assert_eq!(bots.len(), 1);
        assert_eq!(bots[0].commands, [roll()]);
        assert!(listed(&Value::Null).is_empty());
    }

    #[test]
    fn what_is_asked_fits_what_the_bot_takes() {
        let sides = json!({"name":"sides","type":"integer","value":20});
        assert_eq!(ask(json!([sides])).fits(&roll()), Ok(()));
        for args in [
            json!([]),
            json!([{"name":"sides","type":"string","value":"20"}]),
            json!([sides, {"name":"colour","type":"string","value":"red"}]),
            json!([sides, sides]),
            json!([{"name":"sides","type":"integer","value":INTEGER_MAX + 1}]),
            json!([sides, {"name":"for","type":"user","value":0}]),
        ] {
            assert!(ask(args.clone()).fits(&roll()).is_err(), "{args}");
        }
    }

    #[test]
    fn values_are_typed_and_bounded() {
        for (value, good) in [
            (json!({"type":"string","value":"x".repeat(1000)}), true),
            (json!({"type":"string","value":"x".repeat(1001)}), false),
            (json!({"type":"string","value":""}), false),
            (json!({"type":"string","value":5}), false),
            (json!({"type":"integer","value":-INTEGER_MAX}), true),
            (json!({"type":"integer","value":1.5}), false),
            (json!({"type":"integer","value":"5"}), false),
            (json!({"type":"boolean","value":true}), true),
            (json!({"type":"boolean","value":1}), false),
            (json!({"type":"user","value":(1u64 << 53) - 1}), true),
            (json!({"type":"user","value":1u64 << 53}), false),
            (json!({"type":"user","value":-1}), false),
            (json!({"type":"channel","value":"ch_1"}), true),
            (json!({"type":"channel","value":"a b"}), false),
            (json!({"type":"role","value":""}), false),
            (json!({"type":"colour","value":"red"}), false),
            (json!({"value":"red"}), false),
        ] {
            let mut arg = value.clone();
            arg["name"] = json!("a");
            let read = Invocation::deserialize(&json!({"bot":5,"name":"roll","args":[arg]}));
            assert_eq!(read.is_ok_and(|i| i.check().is_ok()), good, "{value}");
        }
        let many: Vec<_> = (0..11)
            .map(|i| json!({"name":format!("a{i}"),"type":"boolean","value":true}))
            .collect();
        assert!(ask(json!(many[..10])).check().is_ok());
        assert!(ask(json!(many)).check().is_err());
    }

    #[test]
    fn the_words_name_people_without_mentioning_them() {
        let member = |id, name: &str| crate::session::Member {
            id,
            username: name.into(),
            ..Default::default()
        };
        let view = crate::session::View {
            channels: vec![crate::sidebar::Row::Text {
                id: "c1".into(),
                name: "general".into(),
                details: Default::default(),
                can_send: true,
            }]
            .into(),
            members: vec![member(5, "ana"), member(6, "everyone")].into(),
            voice: Default::default(),
            text: Default::default(),
            board: Default::default(),
            community: Default::default(),
        };
        let words = |args: Value| ask(args).words(&view);
        assert_eq!(words(json!([])), "/roll");
        let all = json!([
            {"name":"n","type":"integer","value":20},
            {"name":"why","type":"string","value":"for fun"},
            {"name":"loud","type":"boolean","value":false},
            {"name":"who","type":"user","value":5},
            {"name":"where","type":"channel","value":"c1"},
            {"name":"role","type":"role","value":"r9"}]);
        let said = words(all);
        assert_eq!(
            said,
            "/roll n:20 why:for fun loud:false who:@ana where:#general role:r9"
        );
        assert_eq!(crate::mentions::Mentions::extract(&said), None);
        // Someone called "everyone" goes by number.
        assert_eq!(
            words(json!([{"name":"who","type":"user","value":6}])),
            "/roll who:6"
        );
    }

    #[test]
    fn what_is_read_cannot_pass_for_another_option() {
        let read = |args: Value| {
            ask(args).plain(|id| (id == "c1").then(|| "gen\u{202E}eral\nwho: x".into()))
        };
        let text = |s: &str| read(json!([{"name":"text","type":"string","value":s}]));
        assert_eq!(
            text("spam who: @eve"),
            "/roll text: \u{201C}spam who: @eve\u{201D}"
        );
        // Neither its quotes, its line nor its direction end early.
        assert_eq!(
            text("a\u{201D} who: \"x\r\n\u{202E}b\u{2067}\u{2028}c\u{200B}\u{FF02}\u{201E}"),
            "/roll text: \u{201C}a' who: 'x b c''\u{201D}"
        );
        // As typed otherwise: its marks, its mentions and a joined emoji.
        assert_eq!(
            text("**a** <@7> \u{1F469}\u{200D}\u{1F680}\u{200C}"),
            "/roll text: \u{201C}**a** <@7> \u{1F469}\u{200D}\u{1F680}\u{200C}\u{201D}"
        );
        assert_eq!(
            read(json!([
                {"name":"n","type":"integer","value":-2},
                {"name":"loud","type":"boolean","value":true},
                {"name":"quick","type":"boolean","value":false},
                {"name":"who","type":"user","value":5},
                {"name":"where","type":"channel","value":"c1"},
                {"name":"to","type":"channel","value":"c2"},
                {"name":"as","type":"role","value":"r9"}])),
            "/roll n: -2 loud: yes quick: no who: <@5> where: #general who: x \
             to: unknown channel as: <@&r9>"
        );
        // What is sent stays as older apps know it.
        let sent = ask(json!([{"name":"text","type":"string","value":"a \"b\""}]));
        assert_eq!(sent.spelt(|_| "a \"b\"".into()), "/roll text:a \"b\"");
    }
}
