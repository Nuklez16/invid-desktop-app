//! The same en_AU Hunspell dictionary as the legacy composer.
//! These files are from dictionary-en-au 3.0.0, verified against the
//! SHA-512 integrity value in the repository's package-lock.json.

use regex::Regex;
use spellbook::Dictionary;
use std::{ops::Range, sync::LazyLock};

pub const LICENCE: &str = include_str!("license");
pub const MAX_WORD_BYTES: usize = 96;
const MAX_SUGGESTIONS: usize = 6;

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{L}[\p{L}\p{M}'’]*").unwrap());
static NOT_PROSE: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // Links, "www." and an address with a path (a short invite link).
        r"(?i)\b(?:[a-z][a-z0-9+.-]*://|www\.)\S+",
        r"[\p{L}\p{N}-]+(?:\.[\p{L}\p{N}-]+)+/\S*",
        r"[^\s@<>]+@[^\s@<>]+\.[^\s@<>]+",
        r"(?s:```.*?(?:```|\z))|``.*?(?:``|$)|`[^`\n]*`?",
        r"<[@#][^>\s]*>",
        r"(?:^|[^\p{L}\p{N}])[@#][\p{L}\p{N}_.-]+",
        r"(?i):[a-z0-9_+-]+:",
    ]
    .map(|pattern| Regex::new(pattern).unwrap())
    .into()
});

pub fn parse() -> Option<Dictionary> {
    LazyLock::force(&WORD);
    LazyLock::force(&NOT_PROSE);
    Dictionary::new(include_str!("index.aff"), include_str!("index.dic")).ok()
}

/// Whether what touches a word, nearest first, makes it part of a name such
/// as `mp4` or `snake_case`. Underscores with nothing beyond them are the
/// marks of voice chat's italic and underline.
fn identifier(mut beside: impl Iterator<Item = char>) -> bool {
    match beside.next() {
        Some('_') => (beside.find(|c| *c != '_')).is_some_and(char::is_alphanumeric),
        c => c.is_some_and(char::is_numeric),
    }
}

fn enough_letters(word: &str) -> bool {
    word.chars().filter(|c| c.is_alphabetic()).take(2).count() == 2
}

pub fn valid_personal_word(word: &str) -> bool {
    word.len() <= MAX_WORD_BYTES
        && enough_letters(word)
        && !word.ends_with(['\'', '’'])
        && WORD.find(word).is_some_and(|m| m.len() == word.len())
}

pub fn personal_key(word: &str) -> String {
    word.replace('’', "'").to_lowercase()
}

/// UTF-8 ranges, as used by GPUI's styled text layout.
pub fn words(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut skip = NOT_PROSE
        .iter()
        .flat_map(|pattern| pattern.find_iter(text).map(|m| m.range()))
        .collect::<Vec<_>>();
    skip.sort_unstable_by_key(|range| range.start);
    let mut skipped = skip.into_iter().peekable();

    WORD.find_iter(text).filter_map(move |matched| {
        let raw = matched.as_str().trim_end_matches(['\'', '’']);
        let start = matched.start();
        let end = start + raw.len();
        while skipped.peek().is_some_and(|range| range.end <= start) {
            skipped.next();
        }
        if skipped.peek().is_some_and(|range| range.start < end)
            || raw.len() > MAX_WORD_BYTES
            || !enough_letters(raw)
            || raw.chars().skip(1).any(char::is_uppercase)
            || identifier(text[..start].chars().rev())
            || identifier(text[matched.end()..].chars())
        {
            return None;
        }
        Some(start..end)
    })
}

pub fn suggestions(dictionary: &Dictionary, raw: &str) -> Vec<String> {
    let word = raw.replace('’', "'");
    let mut characters = word.chars().collect::<Vec<_>>();
    let mut suggestions = Vec::new();
    let mut add = |candidate: String| {
        let candidate = if raw.contains('’') {
            candidate.replace('\'', "’")
        } else {
            candidate
        };
        if suggestions.len() < MAX_SUGGESTIONS
            && candidate != raw
            && !suggestions.contains(&candidate)
        {
            suggestions.push(candidate);
        }
    };
    // Put simple transpositions such as "teh" first, as in the old composer.
    for at in 1..characters.len() {
        characters.swap(at - 1, at);
        let candidate = characters.iter().collect::<String>();
        if dictionary.check(&candidate) {
            add(candidate);
        }
        characters.swap(at - 1, at);
    }
    let mut found = Vec::new();
    dictionary.suggest(&word, &mut found);
    found.into_iter().for_each(add);
    suggestions
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_dictionary_checks_australian_spelling_and_ranks_simple_fixes() {
        let dictionary = parse().expect("parse bundled dictionary");
        for word in ["colour", "favourite", "organisation", "travelling", "don’t"] {
            assert!(dictionary.check(word), "{word}");
        }
        for word in ["color", "favourittt", "teh"] {
            assert!(!dictionary.check(word), "{word}");
        }
        assert_eq!(suggestions(&dictionary, "teh").first().unwrap(), "the");
    }

    #[test]
    fn what_voice_chat_writes_for_its_own_use_is_not_prose() {
        let found =
            |text: &str| -> Vec<String> { words(text).map(|r| text[r].to_owned()).collect() };
        // Members, roles, channels, @everyone and custom emoji.
        for text in [
            "<@12>",
            "<@&raider>",
            "<#genral>",
            "@everyone",
            ":partyparrott:",
            "invid://join/?a=hoem&t=abcd",
            "https://voice.invid.au/invite/hTkQmx",
            "voice.invid.au/invite/hTkQmx",
            "``npm ` instal``",
            "```rust\nlet x = teh;",
            "snake_case __init_subclass__",
        ] {
            assert!(found(text).is_empty(), "{text}: {:?}", found(text));
        }
        // Words between formatting marks are.
        for text in [
            "_helo_",
            "__helo__",
            "*helo*",
            "**helo**",
            "***helo***",
            "~~helo~~",
            "||helo||",
            "> helo",
            "(helo)",
            "helo.",
        ] {
            assert_eq!(found(text), ["helo"], "{text}");
        }
        assert_eq!(
            found("**teh** `teh` ||wrld|| <@3> fin"),
            ["teh", "wrld", "fin"]
        );
    }

    #[test]
    fn prose_ranges_skip_link_code_identifiers_and_handles() {
        let draft = concat!(
            "🦘 Helo don’t stop the players' a mp4 snake_case iPhone NASA\n",
            "https://exampel.com/pth www.foo.bar sam@exampel.com `npm instal`\n",
            "```\nwrong in code\n``` <@12> <@&abc> @samm #genral :thumbsup: now",
        );
        let ranges = words(draft).collect::<Vec<_>>();
        assert_eq!(ranges[0], 5..9);
        assert_eq!(
            ranges.into_iter().map(|r| &draft[r]).collect::<Vec<_>>(),
            ["Helo", "don’t", "stop", "the", "players", "now"]
        );
    }
}
