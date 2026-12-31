//! What a chat line's text holds, as 1.0.0 read it (`Chat.tsx`,
//! `services/voice/mentions.ts`, `links.ts`): mentions written as `<@id>`,
//! `<@&role>`, `@everyone` and `@here`; `:shortcut:` emoji, standard or the
//! server's own; and web addresses safe to open. Nothing here draws.
use invid_core::text::{
    Message,
    markup::{self, Style},
};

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
    /// The text of a masked link, and the address it hides: shown before it
    /// is opened. Only in webhooks' and bots' texts.
    Link {
        text: String,
        url: String,
    },
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Piece {
    /// Whether it is a mention: of a person, a role, everyone or here.
    pub fn mentions(&self) -> bool {
        matches!(
            self,
            Piece::User(_) | Piece::Role(_) | Piece::Everyone | Piece::Here
        )
    }
}

/// Splits a body into text, mentions and known emoji shortcuts.
/// `custom(name)` says whether the server has a custom emoji by that name.
pub fn pieces(body: &str, custom: &dyn Fn(&str) -> bool) -> Vec<Piece> {
    (pieces_at(body, custom).into_iter())
        .map(|(_, piece)| piece)
        .collect()
}

/// The same, each with where it is in the body.
pub fn pieces_at(body: &str, custom: &dyn Fn(&str) -> bool) -> Vec<(Range<usize>, Piece)> {
    let mut out: Vec<(Range<usize>, Piece)> = Vec::new();
    let mut text = String::new();
    // Text runs up to the piece starting at `to`.
    let flush = |text: &mut String, to: usize, out: &mut Vec<(Range<usize>, Piece)>| {
        if !text.is_empty() {
            out.push((to - text.len()..to, Piece::Text(std::mem::take(text))));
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
                    flush(&mut text, i, &mut out);
                    let len = 2 + end + 1;
                    out.push((i..i + len, Piece::Role(role.to_owned())));
                    i += len;
                    continue;
                }
            } else if (1..=15).contains(&token.len())
                && token.bytes().all(|c| c.is_ascii_digit())
                && let Ok(id) = token.parse::<u64>()
            {
                flush(&mut text, i, &mut out);
                let len = 2 + end + 1;
                out.push((i..i + len, Piece::User(id)));
                i += len;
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
                flush(&mut text, i, &mut out);
                let len = 1 + name.len();
                out.push((i..i + len, piece));
                i += len;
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
                    flush(&mut text, i, &mut out);
                    let emoji = Piece::Emoji {
                        name: name.to_owned(),
                        glyph: if custom(name) { None } else { glyph },
                    };
                    out.push((i..i + len + 2, emoji));
                    i += len + 2;
                    continue;
                }
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        text.push(c);
        i += c.len_utf8();
    }
    flush(&mut text, body.len(), &mut out);
    out
}

/// A drawn part of a message body (`invid_core::text::markup`): a
/// paragraph or quote of styled stretches, each split into pieces, or a
/// code block. Code is never split: it is one `Piece::Text` as typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Inline {
        quote: bool,
        runs: Vec<(Style, Vec<Piece>)>,
    },
    Code {
        /// The language it says it is in, in lower case.
        lang: Option<String>,
        text: String,
    },
}

/// The body's formatting, with mentions and emoji read inside each styled
/// stretch except code.
pub fn formatted(body: &str, custom: &dyn Fn(&str) -> bool) -> Vec<Part> {
    formatted_with(body, markup::Options::default(), custom)
}

/// The same, reading what `options` adds: `AuthorKind::markup` for a
/// message.
pub fn formatted_with(
    body: &str,
    options: markup::Options,
    custom: &dyn Fn(&str) -> bool,
) -> Vec<Part> {
    let runs = |spans: Vec<markup::Span>| {
        spans
            .into_iter()
            .map(|s| {
                let pieces = if let Some(url) = s.link {
                    // One piece, so that all of it is the link: emoji in it
                    // are drawn, and mentions stay as typed.
                    let text = if s.style.code {
                        s.text
                    } else {
                        with_emoji(&s.text)
                    };
                    vec![Piece::Link { text, url }]
                } else if s.style.code {
                    vec![Piece::Text(s.text)]
                } else {
                    pieces(&s.text, custom)
                };
                (s.style, pieces)
            })
            .collect()
    };
    markup::parse_with(body, options)
        .into_iter()
        .map(|block| match block {
            markup::Block::Text(spans) => Part::Inline {
                quote: false,
                runs: runs(spans),
            },
            markup::Block::Quote(spans) => Part::Inline {
                quote: true,
                runs: runs(spans),
            },
            markup::Block::Code { lang, text } => Part::Code { lang, text },
        })
        .collect()
}

/// `text` with the standard emoji its shortcuts name.
fn with_emoji(text: &str) -> String {
    let none = |_: &str| false;
    let mut out = String::with_capacity(text.len());
    for (range, piece) in pieces_at(text, &none) {
        match piece {
            Piece::Emoji { glyph: Some(g), .. } => out.push_str(g),
            _ => out.push_str(&text[range]),
        }
    }
    out
}

/// The pieces of `parts` outside code, where mentions and emoji count.
pub fn read_pieces(parts: &[Part]) -> impl Iterator<Item = &Piece> {
    parts
        .iter()
        .flat_map(|p| match p {
            Part::Inline { runs, .. } => runs.as_slice(),
            Part::Code { .. } => &[],
        })
        .filter(|(style, _)| !style.code)
        .flat_map(|(_, pieces)| pieces)
}

/// Where the unread line goes in `messages` (oldest first), read up to
/// `read` when the channel was opened: above the first message after it,
/// unless that one is your own. None when everything is read, or when the
/// first one after it may be among earlier messages not loaded yet.
pub fn unread_line_at(messages: &[Message], read: u64, more_before: bool) -> Option<usize> {
    let first = messages.iter().position(|m| m.id > read)?;
    if messages[first].mine || (first == 0 && more_before) {
        return None;
    }
    Some(first)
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

pub use invid_core::text::markup::{links, safe_url};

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
    fn a_masked_link_is_one_piece_and_only_where_asked_for() {
        let body = "[:fire: *hot* <@12>](https://example.com) @here";
        let on = invid_core::text::AuthorKind::Webhook.markup();
        let parts = formatted_with(body, on, &|_| true);
        let link = |text: &str| Piece::Link {
            text: text.into(),
            url: "https://example.com".into(),
        };
        let pieces: Vec<Piece> = read_pieces(&parts).cloned().collect();
        assert_eq!(
            pieces,
            vec![
                link("🔥 "),
                link("hot"),
                link(" <@12>"),
                Piece::Text(" ".into()),
                Piece::Here
            ]
        );
        // A person's is as typed.
        let parts = formatted(body, &none);
        assert!(!read_pieces(&parts).any(|p| matches!(p, Piece::Link { .. })));
        assert!(read_pieces(&parts).any(|p| *p == Piece::User(12)));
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
        // Each knows where it is.
        let body = "é <@12>, <@&mods>:fire: @here é";
        let at = pieces_at(body, &none).into_iter().map(|(r, _)| &body[r]);
        assert_eq!(
            at.collect::<Vec<_>>(),
            [
                "é ", "<@12>", ", ", "<@&mods>", ":fire:", " ", "@here", " é"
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
    fn mentions_emoji_and_links_work_inside_formatting() {
        let custom = |n: &str| n == "party";
        let bold = Style {
            bold: true,
            ..Style::default()
        };
        let parts = formatted("**hi <@12> :party: :fire:** ||@everyone||", &custom);
        let [Part::Inline { quote: false, runs }] = parts.as_slice() else {
            panic!("one paragraph: {parts:?}");
        };
        assert_eq!(
            runs[0],
            (
                bold,
                vec![
                    Piece::Text("hi ".into()),
                    Piece::User(12),
                    Piece::Text(" ".into()),
                    Piece::Emoji {
                        name: "party".into(),
                        glyph: None
                    },
                    Piece::Text(" ".into()),
                    Piece::Emoji {
                        name: "fire".into(),
                        glyph: Some("🔥")
                    },
                ]
            )
        );
        assert_eq!(runs[2].1, vec![Piece::Everyone]);
        assert_eq!(runs[2].0.spoiler, Some(0));
        // A link in italics keeps its whole address.
        let parts = formatted("*see https://x.test/a_b*", &none);
        let [Part::Inline { runs, .. }] = parts.as_slice() else {
            panic!()
        };
        let [(style, pieces)] = runs.as_slice() else {
            panic!()
        };
        assert!(style.italic);
        let [Piece::Text(t)] = pieces.as_slice() else {
            panic!()
        };
        assert_eq!(links(t)[0].1, "https://x.test/a_b");
        // In a quote, and under strike and underline.
        let parts = formatted("> ~~__<@&mods>__~~", &none);
        let [Part::Inline { quote: true, runs }] = parts.as_slice() else {
            panic!()
        };
        assert!(runs[0].0.strike && runs[0].0.underline);
        assert_eq!(runs[0].1, vec![Piece::Role("mods".into())]);
    }

    #[test]
    fn code_is_never_read_for_mentions_or_emoji() {
        let parts = formatted("`<@12> :fire:` and\n```\n@here\n```", &none);
        assert_eq!(read_pieces(&parts).count(), 1);
        let Part::Inline { runs, .. } = &parts[0] else {
            panic!()
        };
        assert!(runs[0].0.code);
        assert_eq!(runs[0].1, vec![Piece::Text("<@12> :fire:".into())]);
        assert_eq!(
            parts[1],
            Part::Code {
                lang: None,
                text: "@here".into()
            }
        );
        assert!(!read_pieces(&parts).any(|p| matches!(p, Piece::Here | Piece::User(_))));
    }

    #[test]
    fn the_unread_line_goes_above_the_first_unread_message_not_yours() {
        use crate::screens::voice::fixtures::{ANA, BEN, message};
        let list = |authors: &[(u64, u64)]| -> Vec<Message> {
            authors
                .iter()
                .map(|(id, who)| {
                    message(
                        *id,
                        (*who, if *who == BEN { "ben" } else { "ana" }),
                        "x",
                        1,
                        false,
                    )
                })
                .collect()
        };
        let messages = list(&[(10, ANA), (11, BEN), (12, ANA), (13, ANA)]);
        assert_eq!(unread_line_at(&messages, 11, false), Some(2));
        // Everything read.
        assert_eq!(unread_line_at(&messages, 13, false), None);
        // The first unread is your own.
        assert_eq!(unread_line_at(&messages, 10, false), None);
        // All loaded messages unread: only when nothing is earlier.
        assert_eq!(unread_line_at(&messages, 5, false), Some(0));
        assert_eq!(unread_line_at(&messages, 5, true), None);
        assert_eq!(unread_line_at(&[], 5, false), None);
    }

    #[test]
    fn the_word_being_typed_is_found() {
        assert_eq!(token_before("hi @an", 6, '@'), Some((3, "an")));
        assert_eq!(token_before("mail a@b", 8, '@'), None);
        assert_eq!(token_before(":fi", 3, ':'), Some((0, "fi")));
    }
}
