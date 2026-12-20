//! What a chat line's text holds, as 1.0.0 read it (`Chat.tsx`,
//! `services/voice/mentions.ts`, `links.ts`): mentions written as `<@id>`,
//! `<@&role>`, `@everyone` and `@here`; `:shortcut:` emoji, standard or the
//! server's own; and web addresses safe to open. Nothing here draws.
use std::ops::Range;

/// Standard emoji with the shortcuts people type for them.
pub const STANDARD_EMOJI: [(&str, &str); 72] = [
    ("smile", "😄"),
    ("grin", "😁"),
    ("joy", "😂"),
    ("rofl", "🤣"),
    ("sweat_smile", "😅"),
    ("wink", "😉"),
    ("blush", "😊"),
    ("heart_eyes", "😍"),
    ("sunglasses", "😎"),
    ("thinking", "🤔"),
    ("neutral", "😐"),
    ("eyeroll", "🙄"),
    ("smirk", "😏"),
    ("sob", "😭"),
    ("angry", "😠"),
    ("rage", "😡"),
    ("triumph", "😤"),
    ("cold", "🥶"),
    ("hot", "🥵"),
    ("scream", "😱"),
    ("skull", "💀"),
    ("clown", "🤡"),
    ("salute", "🫡"),
    ("eyes", "👀"),
    ("thumbsup", "👍"),
    ("thumbsdown", "👎"),
    ("clap", "👏"),
    ("pray", "🙏"),
    ("muscle", "💪"),
    ("wave", "👋"),
    ("ok_hand", "👌"),
    ("raised_hands", "🙌"),
    ("point_up", "☝️"),
    ("fist", "👊"),
    ("v", "✌️"),
    ("handshake", "🤝"),
    ("heart", "❤️"),
    ("broken_heart", "💔"),
    ("fire", "🔥"),
    ("100", "💯"),
    ("star", "⭐"),
    ("sparkles", "✨"),
    ("zap", "⚡"),
    ("boom", "💥"),
    ("tada", "🎉"),
    ("trophy", "🏆"),
    ("medal", "🏅"),
    ("crown", "👑"),
    ("gg", "🤝"),
    ("target", "🎯"),
    ("video_game", "🎮"),
    ("joystick", "🕹️"),
    ("headphones", "🎧"),
    ("mic", "🎤"),
    ("brain", "🧠"),
    ("rocket", "🚀"),
    ("bomb", "💣"),
    ("gun", "🔫"),
    ("shield", "🛡️"),
    ("crossed_swords", "⚔️"),
    ("coffee", "☕"),
    ("beer", "🍺"),
    ("pizza", "🍕"),
    ("sleep", "😴"),
    ("zzz", "💤"),
    ("check", "✅"),
    ("x", "❌"),
    ("warning", "⚠️"),
    ("question", "❓"),
    ("exclamation", "❗"),
    ("lol", "😆"),
    ("cry", "😢"),
];

/// Discord's three most used reactions, one click from any message.
pub const QUICK_REACTIONS: [&str; 3] = ["👍", "❤️", "😂"];

pub const WAITING_TEXT: &str = "Waiting for a member to share the keys";
pub const FAILED_TEXT: &str = "This message can't be decrypted";
pub const DELETED_REPLY_TEXT: &str = "Original message was deleted";

pub fn standard(name: &str) -> Option<&'static str> {
    STANDARD_EMOJI
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, g)| *g)
}

/// How a reaction is named: its shortcut for a standard emoji.
pub fn emoji_label(emoji: &str) -> String {
    if emoji.starts_with(':') {
        return emoji.to_owned();
    }
    match STANDARD_EMOJI.iter().find(|(_, g)| *g == emoji) {
        Some((name, _)) => format!(":{name}:"),
        None => emoji.to_owned(),
    }
}

/// A piece of a message body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece {
    Text(String),
    User(u64),
    Role(String),
    Everyone,
    Here,
    /// A known `:shortcut:`: a standard glyph, or a custom emoji's name.
    Emoji {
        name: String,
        glyph: Option<&'static str>,
    },
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Splits a body into text, mentions and known emoji shortcuts.
/// `custom(name)` says whether the server has a custom emoji by that name.
pub fn pieces(body: &str, custom: &dyn Fn(&str) -> bool) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, out: &mut Vec<Piece>| {
        if !text.is_empty() {
            out.push(Piece::Text(std::mem::take(text)));
        }
    };
    let mut i = 0;
    let b = body.as_bytes();
    while i < body.len() {
        let rest = &body[i..];
        // <@123> and <@&role>
        if let Some(after) = rest.strip_prefix("<@")
            && let Some(end) = after.find('>')
        {
            let token = &after[..end];
            if let Some(role) = token.strip_prefix('&') {
                if (1..=64).contains(&role.len())
                    && role
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                {
                    flush(&mut text, &mut out);
                    out.push(Piece::Role(role.to_owned()));
                    i += 2 + end + 1;
                    continue;
                }
            } else if (1..=15).contains(&token.len())
                && token.bytes().all(|c| c.is_ascii_digit())
                && let Ok(id) = token.parse::<u64>()
            {
                flush(&mut text, &mut out);
                out.push(Piece::User(id));
                i += 2 + end + 1;
                continue;
            }
        }
        // @everyone and @here, as words of their own.
        if rest.starts_with('@') {
            let before = body[..i].chars().next_back();
            let free = !before.is_some_and(|c| word(c) || c == '@');
            let found = [("everyone", Piece::Everyone), ("here", Piece::Here)]
                .into_iter()
                .find(|(name, _)| {
                    free && rest[1..].starts_with(name)
                        && !rest[1 + name.len()..].chars().next().is_some_and(word)
                });
            if let Some((name, piece)) = found {
                flush(&mut text, &mut out);
                out.push(piece);
                i += 1 + name.len();
                continue;
            }
        }
        // :shortcut:
        if b[i] == b':'
            && let Some(len) = rest[1..].find(':')
        {
            let name = &rest[1..1 + len];
            if (2..=32).contains(&name.len())
                && name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            {
                let glyph = standard(name);
                if custom(name) || glyph.is_some() {
                    flush(&mut text, &mut out);
                    out.push(Piece::Emoji {
                        name: name.to_owned(),
                        glyph: if custom(name) { None } else { glyph },
                    });
                    i += len + 2;
                    continue;
                }
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        text.push(c);
        i += c.len_utf8();
    }
    flush(&mut text, &mut out);
    out
}

/// A message of a few emoji alone shows them large.
pub fn only_emoji(pieces: &[Piece]) -> bool {
    let mut emoji = 0;
    for p in pieces {
        match p {
            Piece::Emoji { .. } => emoji += 1,
            Piece::Text(t) if t.trim().is_empty() => {}
            Piece::Text(t) => {
                if !t.chars().all(|c| {
                    c.is_whitespace() || c == '\u{200d}' || c == '\u{fe0f}' || is_pictographic(c)
                }) {
                    return false;
                }
                emoji += 1;
            }
            _ => return false,
        }
    }
    (1..=6).contains(&emoji)
}

fn is_pictographic(c: char) -> bool {
    matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF)
}

const LINK_MAX: usize = 2048;

fn ends_address(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^')
}

/// An http or https address that may be opened: a host, no user name or
/// password, within 2048 characters.
pub fn safe_url(candidate: &str) -> Option<String> {
    if candidate.len() > LINK_MAX {
        return None;
    }
    let lower = candidate.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &candidate[8..]
    } else if lower.starts_with("http://") {
        &candidate[7..]
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host = authority
        .rsplit_once(':')
        .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()))
        .map_or(authority, |(h, _)| h);
    if host.is_empty() || host.starts_with('.') || host.chars().any(|c| c.is_control()) {
        return None;
    }
    Some(candidate.to_owned())
}

fn trim_trailing(candidate: &str) -> &str {
    let mut end = candidate.len();
    while end > 0 {
        let last = candidate[..end].chars().next_back().unwrap_or(' ');
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*') {
            end -= last.len_utf8();
            continue;
        }
        if last == ')' {
            let open = candidate[..end].matches('(').count();
            let close = candidate[..end].matches(')').count();
            if close > open {
                end -= 1;
                continue;
            }
        }
        break;
    }
    &candidate[..end]
}

/// The web addresses in `text` as byte ranges with the address to open.
pub fn links(text: &str) -> Vec<(Range<usize>, String)> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while from < text.len() {
        let Some(found) = lower[from..].find("http").map(|i| i + from) else {
            break;
        };
        let after_word = text[..found]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        let scheme = if lower[found..].starts_with("https://") {
            8
        } else if lower[found..].starts_with("http://") {
            7
        } else {
            0
        };
        if scheme == 0 || after_word {
            from = found + 4;
            continue;
        }
        let end = text[found..]
            .char_indices()
            .find(|(_, c)| ends_address(*c))
            .map_or(text.len(), |(i, _)| found + i);
        let candidate = trim_trailing(&text[found..end]);
        if candidate.len() > scheme
            && let Some(url) = safe_url(candidate)
        {
            out.push((found..found + candidate.len(), url));
        }
        from = end.max(found + scheme);
    }
    out
}

/// "ana is typing…", "ana and bo are typing…", "Several people are typing…".
pub fn typing_text(names: &[String]) -> Option<String> {
    match names.len() {
        0 => None,
        1 => Some(format!("{} is typing…", names[0])),
        2 => Some(format!("{} and {} are typing…", names[0], names[1])),
        3 => Some(format!(
            "{}, {} and {} are typing…",
            names[0], names[1], names[2]
        )),
        _ => Some("Several people are typing…".into()),
    }
}

/// Who reacted: "You, ana and bo", "ana, bo, cy and 2 more".
pub fn reactor_names(names: &[String]) -> String {
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2..=3 => format!(
            "{} and {}",
            names[..names.len() - 1].join(", "),
            names[names.len() - 1]
        ),
        n => format!("{} and {} more", names[..3].join(", "), n - 3),
    }
}

/// The emoji matching a `:shortcut` being typed: custom first, then standard.
pub fn emoji_matches(prefix: &str, custom: &[String]) -> Vec<(String, Option<&'static str>)> {
    let prefix = prefix.to_lowercase();
    // Names starting with what is typed, then names containing it, as
    // Discord lists them; the server's own first within each.
    let named = || {
        custom.iter().map(|n| (n.clone(), None)).chain(
            STANDARD_EMOJI
                .iter()
                .map(|(n, g)| ((*n).to_owned(), Some(*g))),
        )
    };
    let mut out: Vec<(String, Option<&'static str>)> = named()
        .filter(|(n, _)| n.to_lowercase().starts_with(&prefix))
        .collect();
    out.extend(named().filter(|(n, _)| {
        let n = n.to_lowercase();
        !n.starts_with(&prefix) && n.contains(&prefix)
    }));
    out.truncate(8);
    out
}

/// The `@word` or `:word` being typed just before the caret, if any:
/// its start and the word.
pub fn token_before(text: &str, caret: usize, mark: char) -> Option<(usize, &str)> {
    let before = text.get(..caret)?;
    let start = before.rfind(mark)?;
    let word = &before[start + mark.len_utf8()..];
    let free = before[..start]
        .chars()
        .next_back()
        .is_none_or(char::is_whitespace);
    (free
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        && word.len() <= 32)
        .then_some((start, word))
}

/// A thread's name from the message it starts from: its first words, cut
/// at a word (`threadNameFrom`).
pub fn thread_name_from(body: &str, fallback: &str) -> String {
    let mut flat = String::new();
    let mut rest = body;
    // Mentions (`<@12>`, `<@&role>`) are left out.
    while let Some(at) = rest.find("<@") {
        flat.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let after = after.strip_prefix('&').unwrap_or(after);
        let end = after.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'));
        match end {
            Some(e) if after[e..].starts_with('>') && e > 0 => rest = &after[e + 1..],
            _ => {
                flat.push_str("<@");
                rest = &rest[at + 2..];
            }
        }
    }
    flat.push_str(rest);
    let flat = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return fallback.into();
    }
    let chars: Vec<char> = flat.chars().collect();
    if chars.len() <= 40 {
        return flat;
    }
    let cut: String = chars[..40].iter().collect();
    let space = cut.rfind(' ').map(|b| cut[..b].chars().count());
    let kept = match space {
        Some(n) if n > 15 => chars[..n].iter().collect::<String>(),
        _ => cut,
    };
    format!("{}…", kept.trim())
}

#[cfg(test)]
mod thread_name_tests {
    use super::thread_name_from;

    #[test]
    fn names_come_from_the_first_words() {
        assert_eq!(
            thread_name_from("  hi <@12>  there ", "New thread"),
            "hi there"
        );
        assert_eq!(thread_name_from("<@&mods>", "New thread"), "New thread");
        let long = "look at this picture with a very long caption that goes on";
        assert_eq!(
            thread_name_from(long, "New thread"),
            "look at this picture with a very long…"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> bool {
        false
    }

    #[test]
    fn emoji_matches_list_prefixes_then_names_containing_it() {
        let custom = vec!["laptop_party".to_owned(), "LapCat".to_owned()];
        let found: Vec<String> = emoji_matches("lap", &custom)
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(found[..2], ["laptop_party", "LapCat"]);
        let found = emoji_matches("top", &custom);
        assert_eq!(found[0], ("laptop_party".to_owned(), None));
        assert!(found.len() <= 8);
    }

    #[test]
    fn mentions_and_emoji_split_the_body() {
        let p = pieces(
            "hi <@12> and <@&mods> @here :fire: :nope: a@here.com",
            &none,
        );
        assert_eq!(
            p,
            vec![
                Piece::Text("hi ".into()),
                Piece::User(12),
                Piece::Text(" and ".into()),
                Piece::Role("mods".into()),
                Piece::Text(" ".into()),
                Piece::Here,
                Piece::Text(" ".into()),
                Piece::Emoji {
                    name: "fire".into(),
                    glyph: Some("🔥")
                },
                Piece::Text(" :nope: a@here.com".into()),
            ]
        );
        let custom = |n: &str| n == "party";
        assert_eq!(
            pieces(":party:", &custom),
            vec![Piece::Emoji {
                name: "party".into(),
                glyph: None
            }]
        );
        assert!(only_emoji(&pieces(":fire: :heart:", &none)));
        assert!(!only_emoji(&pieces("hot :fire:", &none)));
        assert!(only_emoji(&pieces("🔥", &none)));
    }

    #[test]
    fn only_safe_links_open() {
        let found = links(
            "see https://example.com/a(b). and http://x.test, not javascript:alert(1) or https://u:p@host",
        );
        let urls: Vec<_> = found.iter().map(|(_, u)| u.as_str()).collect();
        assert_eq!(urls, ["https://example.com/a(b)", "http://x.test"]);
        assert!(safe_url("ftp://x").is_none());
    }

    #[test]
    fn typing_and_reactors_read_like_1_0_0() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(typing_text(&n(&["ana"])).unwrap(), "ana is typing…");
        assert_eq!(
            typing_text(&n(&["a", "b", "c", "d"])).unwrap(),
            "Several people are typing…"
        );
        assert_eq!(reactor_names(&n(&["You", "ana", "bo"])), "You, ana and bo");
        assert_eq!(
            reactor_names(&n(&["a", "b", "c", "d", "e"])),
            "a, b, c and 2 more"
        );
        assert_eq!(emoji_label("🔥"), ":fire:");
    }

    #[test]
    fn the_word_being_typed_is_found() {
        assert_eq!(token_before("hi @an", 6, '@'), Some((3, "an")));
        assert_eq!(token_before("mail a@b", 8, '@'), None);
        assert_eq!(token_before(":fi", 3, ':'), Some((0, "fi")));
    }
}
