//! The pack file (`pack.ini`) and TeamSpeak's `settings.ini`: which file
//! plays for which event, and the pack's name. Only text is read here;
//! `import.rs` checks the files themselves.
use super::events::{self, EVENTS};
use serde::{Deserialize, Serialize};

pub const PACK_FILE: &str = "pack.ini";
pub(super) const TEAMSPEAK_FILE: &str = "settings.ini";
/// The most of a pack file read.
pub(super) const MAX_TEXT: u64 = 64 * 1024;

/// A pack's own description, from its `[info]` section.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub name: String,
    pub version: String,
    pub author: String,
}

impl Info {
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.version.is_empty() && self.author.is_empty()
    }

    /// The same, cleaned and cut to length (as read from a file, or from a
    /// stored pack that may be older or altered).
    pub(super) fn cleaned(&self) -> Self {
        Self {
            name: clean(&self.name, 40),
            version: clean(&self.version, 20),
            author: clean(&self.author, 60),
        }
    }

    fn set(&mut self, key: &str, value: &str) {
        let value = unquote(value).unwrap_or(value);
        match key.to_ascii_lowercase().as_str() {
            "name" => self.name = clean(value, 40),
            "version" => self.version = clean(value, 20),
            "author" => self.author = clean(value, 60),
            _ => {}
        }
    }
}

/// Text without control or direction characters, trimmed and cut.
fn clean(text: &str, max: usize) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

/// What a pack file gives one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    /// A path inside the pack folder, as written.
    File(String),
    /// An empty value: this event makes no sound.
    Silent,
}

/// A value: empty, one file, or something else (a TeamSpeak expression
/// other than a single `play("file")`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Value {
    Empty,
    File(String),
    Other,
}

/// `"x"` or `'x'` as x, when the whole text is one quoted string.
fn unquote(text: &str) -> Option<&str> {
    let text = text.trim();
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
    (!inner.contains(quote)).then_some(inner)
}

pub(super) fn value(raw: &str) -> Value {
    let text = raw.trim();
    if text.is_empty() {
        return Value::Empty;
    }
    let call = text
        .get(..4)
        .filter(|head| head.eq_ignore_ascii_case("play"))
        .and_then(|_| text[4..].trim_start().strip_prefix('('))
        .and_then(|rest| rest.strip_suffix(')'));
    if let Some(inner) = call {
        return match unquote(inner) {
            Some(file) if !file.trim().is_empty() => Value::File(file.trim().to_owned()),
            _ => Value::Other,
        };
    }
    if let Some(file) = unquote(text) {
        return if file.trim().is_empty() {
            Value::Empty
        } else {
            Value::File(file.trim().to_owned())
        };
    }
    if text.contains(['(', ')', '"', '\'', ';']) {
        Value::Other
    } else {
        Value::File(text.to_owned())
    }
}

/// A file path from a pack file, checked as text: relative, inside the
/// folder, at most one folder deep. The parts to join onto the folder.
pub(super) fn relative(path: &str) -> Result<Vec<&str>, String> {
    let outside = || format!("{path} is outside the pack folder");
    if path.chars().any(char::is_control) {
        return Err(format!(
            "{} has a control character in it",
            path.escape_debug()
        ));
    }
    let bytes = path.as_bytes();
    if path.starts_with(['/', '\\'])
        || (bytes.len() >= 2 && bytes[1] == b':')
        || path.starts_with('~')
    {
        return Err(outside());
    }
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    if parts.contains(&"..") {
        return Err(outside());
    }
    if parts.iter().any(|p| p.is_empty() || *p == ".") {
        return Err(format!("{path} is not a file name"));
    }
    if parts.len() > 2 {
        return Err(format!(
            "{path} is too deep: keep sounds in the pack folder or one folder inside it"
        ));
    }
    Ok(parts)
}

/// An event name as files and pack files may write it: any case, with
/// spaces or hyphens for underscores.
pub(super) fn event_id(name: &str) -> Option<&'static str> {
    let id = name
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    Some(EVENTS.iter().find(|e| e.id.eq_ignore_ascii_case(&id))?.id)
}

/// The event name closest to a mistyped one.
fn closest(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase().replace([' ', '-'], "_");
    EVENTS
        .iter()
        .map(|e| (distance(&name, e.id), e.id))
        .min()
        .map_or("connected", |(_, id)| id)
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (row[j + 1] + 1)
                .min(row[j] + 1)
                .min(last + usize::from(ca != *cb));
            last = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// One `key = value` line.
struct Line<'a> {
    number: usize,
    /// The section it is under, lower case; empty before any.
    section: String,
    key: &'a str,
    value: &'a str,
}

/// The text before a comment: `#` or `;` at the start, or after a space,
/// outside double quotes (an apostrophe is too common in names to count).
fn uncommented(text: &str) -> &str {
    let mut quoted = false;
    let mut after_space = true;
    for (i, c) in text.char_indices() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted && matches!(c, '#' | ';') && after_space {
            return &text[..i];
        }
        after_space = c.is_whitespace();
    }
    text
}

/// An ini file's lines, and the numbers of lines that are neither a
/// section, a `key = value` pair, a comment nor blank.
fn lines(text: &str) -> (Vec<Line<'_>>, Vec<usize>) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut section = String::new();
    let (mut found, mut bad) = (Vec::new(), Vec::new());
    for (i, raw) in text.lines().enumerate() {
        let number = i + 1;
        let line = uncommented(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        match line.split_once('=') {
            Some((key, value)) if !key.trim().is_empty() => found.push(Line {
                number,
                section: section.clone(),
                key: key.trim(),
                value,
            }),
            _ => bad.push(number),
        }
    }
    (found, bad)
}

/// What `pack.ini` says: the pack's description and, by event, a file or
/// silence with the line it is on.
#[derive(Debug)]
pub(super) struct Pack {
    pub info: Info,
    pub sounds: Vec<(usize, &'static str, Choice)>,
}

/// Reads `pack.ini`. Errors name the line and the problem.
pub(super) fn parse_pack(text: &str) -> Result<Pack, String> {
    let at = |line: usize, problem: String| format!("{PACK_FILE}, line {line}: {problem}");
    let (found, bad) = lines(text);
    if let Some(line) = bad.first() {
        return Err(at(
            *line,
            "write each sound as event = file.wav, or a section as [sounds]".into(),
        ));
    }
    let mut pack = Pack {
        info: Info::default(),
        sounds: Vec::new(),
    };
    for line in found {
        match line.section.as_str() {
            "info" => pack.info.set(line.key, uncommented(line.value)),
            "sounds" => {
                let Some(event) = event_id(line.key) else {
                    return Err(at(
                        line.number,
                        format!(
                            "there is no sound called {}. Did you mean {}?",
                            line.key,
                            closest(line.key)
                        ),
                    ));
                };
                if let Some((first, ..)) = pack.sounds.iter().find(|(_, e, _)| *e == event) {
                    return Err(at(
                        line.number,
                        format!("{event} is already set on line {first}"),
                    ));
                }
                let choice = match value(line.value) {
                    Value::Empty => Choice::Silent,
                    Value::File(file) => {
                        relative(&file).map_err(|e| at(line.number, e))?;
                        Choice::File(file)
                    }
                    Value::Other => {
                        return Err(at(
                            line.number,
                            "write the file as play(\"file.wav\") or just file.wav".into(),
                        ));
                    }
                };
                pack.sounds.push((line.number, event, choice));
            }
            "" => {
                return Err(at(
                    line.number,
                    "put sounds under [sounds] and the name under [info]".into(),
                ));
            }
            // Other sections are left for other programs.
            _ => {}
        }
    }
    if pack.sounds.is_empty() {
        return Err(format!(
            "{PACK_FILE} lists no sounds: add them under [sounds], such as connected = connected.wav"
        ));
    }
    Ok(pack)
}

/// One TeamSpeak `[soundfiles]` line that imports into an event.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Mapped {
    pub line: usize,
    pub key: String,
    pub event: &'static str,
    /// How well the key fits the event: 0 best.
    pub rank: usize,
    pub value: Value,
}

/// What TeamSpeak's `settings.ini` says.
#[derive(Debug, Default)]
pub(super) struct TeamSpeak {
    pub info: Info,
    pub mapped: Vec<Mapped>,
    /// Keys with a sound but no Invid event.
    pub unmatched: Vec<String>,
}

/// Reads TeamSpeak's `settings.ini`; None without a `[soundfiles]`
/// section. Lines it cannot read are passed over, as TeamSpeak does.
pub(super) fn parse_teamspeak(text: &str) -> Option<TeamSpeak> {
    let (found, _) = lines(text);
    if !found.iter().any(|l| l.section == "soundfiles") {
        return None;
    }
    let mut pack = TeamSpeak::default();
    for line in found {
        match line.section.as_str() {
            "info" => pack.info.set(line.key, uncommented(line.value)),
            "soundfiles" => {
                let value = value(line.value);
                match events::teamspeak(line.key) {
                    Some((event, rank)) => pack.mapped.push(Mapped {
                        line: line.number,
                        key: line.key.to_ascii_uppercase(),
                        event,
                        rank,
                        value,
                    }),
                    None if value != Value::Empty => {
                        pack.unmatched.push(line.key.to_ascii_uppercase());
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
    Some(pack)
}

/// `Save a pack template…`: a `pack.ini` with every event, each line
/// commented out until filled in.
pub fn template() -> String {
    let mut text = String::from(
        "# An Invid Desktop sound pack. Put your audio files in this folder, fill in\n\
         # the lines below, then choose Add a pack… in Voice sounds and pick the folder.\n\
         # Lines starting with # or ; are comments. Formats: wav, mp3, flac, ogg, oga,\n\
         # opus, m4a (AAC), webm. Up to 10 seconds per sound, 20 MiB in all.\n\
         #\n\
         #   mic_muted = muted.wav             a file in this folder\n\
         #   mic_muted = play(\"sounds/m.wav\")  TeamSpeak style, one folder down at most\n\
         #   mic_muted =                       empty: no sound for this event\n\
         #   (a line left out, or commented): the standard sound\n\
         \n\
         [info]\n\
         name    = My pack\n\
         version = 1.0\n\
         author  =\n\
         \n\
         [sounds]\n",
    );
    for group in events::Group::ALL {
        text.push_str(&format!("\n# {}\n", group.label()));
        for e in EVENTS.iter().filter(|e| e.group == group) {
            let otherwise = match e.fallback {
                events::Fallback::Tone => "otherwise the standard tone".to_owned(),
                events::Fallback::Parent(p) => format!("otherwise plays {p}"),
                events::Fallback::Silent => "otherwise silent".to_owned(),
                events::Fallback::Bundled => "otherwise the standard message sound".to_owned(),
            };
            text.push_str(&format!(
                "# {} ({otherwise})\n# {} = {}.wav\n",
                e.trigger, e.id, e.id
            ));
        }
    }
    text
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn values_quoted_or_plain_and_teamspeak_calls() {
        assert_eq!(value(" play(\"a b.wav\") "), Value::File("a b.wav".into()));
        assert_eq!(value("PLAY ('x.ogg')"), Value::File("x.ogg".into()));
        assert_eq!(value("muted.ogg"), Value::File("muted.ogg".into()));
        assert_eq!(value("\"my #1.wav\""), Value::File("my #1.wav".into()));
        assert_eq!(value("   "), Value::Empty);
        assert_eq!(value("\"\""), Value::Empty);
        assert_eq!(value("play(\"a.wav\"); play(\"b.wav\")"), Value::Other);
        assert_eq!(value("say(\"hello\")"), Value::Other);
        assert_eq!(value("play()"), Value::Other);
    }

    #[test]
    fn comments_only_after_a_space_and_outside_quotes() {
        assert_eq!(uncommented("a.wav # note"), "a.wav ");
        assert_eq!(uncommented("a#b.wav"), "a#b.wav");
        assert_eq!(uncommented("\"x ;y.wav\" ; note"), "\"x ;y.wav\" ");
        assert_eq!(uncommented("# all"), "");
        assert_eq!(uncommented("; all"), "");
    }

    #[test]
    fn paths_stay_inside_the_folder() {
        assert_eq!(relative("a.wav").unwrap(), ["a.wav"]);
        assert_eq!(relative("sub\\a.wav").unwrap(), ["sub", "a.wav"]);
        for bad in [
            "/etc/a.wav",
            "\\\\host\\a.wav",
            "C:\\a.wav",
            "c:a.wav",
            "../a.wav",
            "sub/../../a.wav",
            "~/a.wav",
        ] {
            assert!(relative(bad).unwrap_err().contains("outside"), "{bad}");
        }
        assert!(relative("a/b/c.wav").unwrap_err().contains("too deep"));
        assert!(relative("a//b.wav").is_err());
        assert!(relative("./a.wav").is_err());
        assert!(relative("a\u{7}.wav").is_err());
    }

    const SAMPLE: &str = "\u{feff}; made by hand\n\
        [Info]\n\
        name    = My pack   # shown in the list\n\
        version = \"1.0\"\n\
        author  = Some\u{7}one\n\
        [sounds]\n\
        connected   = play(\"welcome.wav\")     # TeamSpeak style\n\
        Mic Muted   = muted.ogg\n\
        user-left   =                         # silent\n\
        poke = sub/poke.wav\n";

    #[test]
    fn a_pack_file_with_comments_quotes_and_loose_names() {
        let pack = parse_pack(SAMPLE).unwrap();
        assert_eq!(
            pack.info,
            Info {
                name: "My pack".into(),
                version: "1.0".into(),
                author: "Someone".into()
            }
        );
        assert_eq!(
            pack.sounds,
            [
                (7, "connected", Choice::File("welcome.wav".into())),
                (8, "mic_muted", Choice::File("muted.ogg".into())),
                (9, "user_left", Choice::Silent),
                (10, "poke", Choice::File("sub/poke.wav".into())),
            ]
        );
        // Absent is not silent: the event keeps its standard sound.
        assert!(!pack.sounds.iter().any(|(_, e, _)| *e == "user_joined"));
    }

    #[test]
    fn pack_file_errors_name_the_line() {
        let err = |text: &str| parse_pack(text).unwrap_err();
        assert_eq!(
            err("[sounds]\nconnected = a.wav\nmic_mute = b.wav\n"),
            "pack.ini, line 3: there is no sound called mic_mute. Did you mean mic_muted?"
        );
        assert_eq!(
            err("[sounds]\nmic_muted = a.wav\n\nMic-Muted = b.wav\n"),
            "pack.ini, line 4: mic_muted is already set on line 2"
        );
        assert_eq!(
            err("[sounds]\nconnected = ../a.wav\n"),
            "pack.ini, line 2: ../a.wav is outside the pack folder"
        );
        assert_eq!(
            err("[sounds]\nconnected\n"),
            "pack.ini, line 2: write each sound as event = file.wav, or a section as [sounds]"
        );
        assert!(err("connected = a.wav\n").starts_with("pack.ini, line 1: put sounds under"));
        assert!(err("[sounds]\nconnected = play(\"a.wav\") + 1\n").contains("line 2"));
        assert!(err("[info]\nname = x\n").contains("lists no sounds"));
        // A very long name is cut, and other sections are left alone.
        let long = format!(
            "[info]\nname={}\n[other]\nx=y\n[sounds]\npoke=\n",
            "n".repeat(99)
        );
        assert_eq!(parse_pack(&long).unwrap().info.name.len(), 40);
    }

    #[test]
    fn the_template_is_a_valid_pack_once_a_line_is_filled_in() {
        let text = template();
        for e in EVENTS {
            assert!(
                text.contains(&format!("# {} = {}.wav", e.id, e.id)),
                "{}",
                e.id
            );
        }
        // As written it lists nothing yet.
        assert!(parse_pack(&text).unwrap_err().contains("lists no sounds"));
        let filled = text.replace("# poke = poke.wav", "poke = poke.wav");
        let pack = parse_pack(&filled).unwrap();
        assert_eq!(pack.info.name, "My pack");
        assert_eq!(
            pack.sounds,
            [(pack.sounds[0].0, "poke", Choice::File("poke.wav".into()))]
        );
    }

    pub(in crate::sounds) const TEAMSPEAK_SAMPLE: &str = r#"[info]
name     = Teamspeak 2 SoundPack
version  = 1.0
author   = Hunterpl
readonly = 1
[soundfiles]
CONNECTION_CONNECTED       = play("connected_welcome.wav")
CONNECTION_DISCONNECTED    = play("disconnected.wav")
CONNECTION_LOST_CONNECTION = play("connection_lost.wav")
OTHER_RECEIVED_POKE           = play("you_were_poked.wav")
OTHER_FILETRANSFER_COMPLETE   = play("filetransfer_complete.wav")
OTHER_WHISPERLIST_EMPTY       = play("whisperlist_is_empty.wav")
SPECIAL_MIC_CLICK_SELF_OFF  = play("mic_click_off.wav")
SPECIAL_MIC_CLICK_SELF_ON   = play("mic_click_on.wav")
CHANNEL_CREATED_BY_YOU   = play("channel_created.wav")
CHANNEL_CREATED_BY_OTHER =
CLIENT_CONNECTION_CONNECTED_CURRENT_CHANNEL = play("${clientType}_connection_connected_currentchannel.wav")
CLIENT_CONNECTION_LOST_CONNECTION_CURRENT_CHANNEL = play("${clientType}_connection_connectionlost_currentchannel.wav")
CLIENT_MOVED_TO_CURRENT_CHANNEL_APPEARS = play("${clientType}_moved_tocurrentchannel.wav")
YOU_SWITCHED_CHANNEL                = play("channel_switched.wav")
YOU_WERE_BANNED              = play("you_were_banned.wav")
CHAT_RECEIVED_MESSAGE_CLIENT  = play("chat_message_inbound.wav")
SOUND_CAPTURE_MUTED    = play("mic_muted.wav")
STATUS_SET_AWAY    = play("away_activated.wav")
"#;

    #[test]
    fn the_teamspeak_sample_maps_through_the_table() {
        let ts = parse_teamspeak(TEAMSPEAK_SAMPLE).unwrap();
        assert_eq!(ts.info.name, "Teamspeak 2 SoundPack");
        assert_eq!(ts.info.author, "Hunterpl");
        assert_eq!(ts.unmatched, ["OTHER_WHISPERLIST_EMPTY"]);
        let events: Vec<&str> = ts.mapped.iter().map(|m| m.event).collect();
        assert_eq!(
            events,
            [
                "connected",
                "disconnected",
                "connection_lost",
                "poke",
                "file_done",
                "ptt_off",
                "ptt_on",
                "channel_created",
                "user_joined",
                "member_lost_connection",
                "member_moved_in",
                "channel_switched",
                "banned",
                "dm_received",
                "mic_muted",
                "away_on",
            ]
        );
        assert_eq!(
            ts.mapped[8].value,
            Value::File("${clientType}_connection_connected_currentchannel.wav".into())
        );
        assert_eq!(ts.mapped[8].rank, 1);
        // Without [soundfiles] it is some other program's settings.ini.
        assert!(parse_teamspeak("[info]\nname=x\n").is_none());
    }
}
