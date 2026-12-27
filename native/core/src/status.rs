//! A person's custom status on a voice server (the `member.status`
//! feature): a short text, an emoji and when it ends. Independent of being
//! away, and kept by the server for each connection, so it is sent again
//! after connecting.
use crate::community::Emoji;
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use serde_json::{Value, json};

/// The longest status text the server takes, in UTF-16 units.
pub const TEXT_MAX: usize = 80;
/// The longest emoji it takes, in UTF-16 units.
const EMOJI_MAX: usize = 64;
/// How far ahead the server lets a status end, less a little for clocks
/// that disagree.
const LONGEST_MS: u64 = 7 * 24 * 3_600_000 - 5 * 60_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomStatus {
    pub text: String,
    /// One emoji, or `:name:` for one of the server's own.
    pub emoji: Option<String>,
    /// When it ends, in ms since the epoch; None until it is cleared.
    pub until: Option<u64>,
    /// The identity of the server whose own emoji it is. Kept here only, to
    /// send the emoji to no other (`for_server`). None for a standard emoji,
    /// for a status read from a server, and for one saved by 1.11.0 or before.
    pub from: Option<String>,
}

/// The name in `:name:`, as a server's emoji are named.
fn custom_name(emoji: &str) -> Option<&str> {
    let name = emoji.strip_prefix(':')?.strip_suffix(':')?;
    ((2..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then_some(name)
}

/// Whether an emoji is one of a server's own.
pub fn is_custom(emoji: &str) -> bool {
    custom_name(emoji).is_some()
}

/// An emoji as far as the app can tell: `:name:`, or one short run of
/// characters that is not writing, so a hostile server can't put words where
/// a picture goes.
fn emoji(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.encode_utf16().count() > EMOJI_MAX {
        return None;
    }
    let keycap = text.contains('\u{20e3}');
    let glyph = text.chars().count() <= 16
        && text.chars().all(|c| {
            !c.is_control()
                && !c.is_whitespace()
                && (!c.is_alphabetic() || matches!(c, 'ℹ' | 'Ⓜ' | '\u{1f170}'..='\u{1f18f}'))
                && (!c.is_ascii() || keycap && (c.is_ascii_digit() || matches!(c, '#' | '*')))
        });
    (custom_name(text).is_some() || glyph).then(|| text.to_owned())
}

/// Cut to `max` UTF-16 units, never inside a character.
fn cut(text: &str, max: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|c| {
            used += c.len_utf16();
            used <= max
        })
        .collect()
}

impl CustomStatus {
    /// The status as typed: None when there is nothing to show, an error in
    /// words when the text is too long.
    pub fn new(
        text: &str,
        picked: Option<&str>,
        until: Option<u64>,
    ) -> Result<Option<Self>, &'static str> {
        let text = crate::inbox::display_text(text.trim(), usize::MAX);
        let text = text.trim();
        if text.encode_utf16().count() > TEXT_MAX {
            return Err("A status is at most 80 characters.");
        }
        let status = Self {
            text: text.to_owned(),
            emoji: picked.and_then(emoji),
            until,
            from: None,
        };
        Ok((!status.is_empty()).then_some(status))
    }

    fn is_empty(&self) -> bool {
        self.text.is_empty() && self.emoji.is_none()
    }

    /// Read leniently from a server or from saved settings: odd parts are
    /// left out, and a status with nothing left is None.
    pub(crate) fn read(value: &Value) -> Option<Self> {
        let text = value["text"].as_str().unwrap_or_default();
        let text = cut(&crate::inbox::display_text(text.trim(), TEXT_MAX), TEXT_MAX);
        let status = Self {
            text: text.trim().to_owned(),
            emoji: value["emoji"].as_str().and_then(emoji),
            until: value["until"].as_u64(),
            from: None,
        };
        (!status.is_empty()).then_some(status)
    }

    /// Notes the server whose emoji was picked, if it is one of a server's.
    pub fn picked_on(mut self, server: Option<&str>) -> Self {
        let custom = self.emoji.as_deref().is_some_and(is_custom);
        self.from = server.filter(|_| custom).map(str::to_owned);
        self
    }

    /// The status to show on one server: the emoji of another is left out,
    /// and a status that was only that emoji is none there. `known` are the
    /// server's own, which decide where the status doesn't say whose it is.
    pub(crate) fn for_server(&self, server: &str, known: &[Emoji]) -> Option<Self> {
        let theirs = match &self.from {
            _ if self.glyph().is_some() => true,
            Some(from) => from == server,
            None => self.picture(known).is_some(),
        };
        let shown = Self {
            emoji: self.emoji.clone().filter(|_| theirs),
            ..self.clone()
        };
        (!shown.is_empty()).then_some(shown)
    }

    /// Read from the settings file (`to_saved`).
    pub(crate) fn read_saved(value: &Value) -> Option<Self> {
        let from = value["emojiServer"].as_str().filter(|id| id.len() <= 128);
        Some(Self::read(value)?.picked_on(from))
    }

    /// As the settings file holds it.
    pub(crate) fn to_saved(&self) -> Value {
        let mut value = self.to_json();
        if let Some(from) = &self.from {
            value["emojiServer"] = json!(from);
        }
        value
    }

    /// As `voice.state` holds it.
    pub(crate) fn to_json(&self) -> Value {
        let mut value = json!({"text": self.text});
        if let Some(emoji) = &self.emoji {
            value["emoji"] = json!(emoji);
        }
        if let Some(until) = self.until {
            value["until"] = json!(until);
        }
        value
    }

    /// Whether its time has passed.
    pub fn over(&self, now_ms: u64) -> bool {
        self.until.is_some_and(|until| until <= now_ms)
    }

    /// The standard emoji to draw as text, if it has one.
    pub fn glyph(&self) -> Option<&str> {
        self.emoji.as_deref().filter(|e| custom_name(e).is_none())
    }

    /// The server emoji to draw as a picture. None for a name the server
    /// doesn't have (deleted since), which shows nothing.
    pub fn picture<'a>(&self, known: &'a [Emoji]) -> Option<&'a Emoji> {
        let name = custom_name(self.emoji.as_deref()?)?;
        known.iter().find(|e| e.name == name)
    }

    /// In one line of plain text, for tooltips and screen readers.
    pub fn words(&self, known: &[Emoji]) -> String {
        let emoji = match (self.glyph(), self.picture(known)) {
            (Some(glyph), _) => Some(glyph.to_owned()),
            (None, Some(e)) => Some(format!(":{}:", e.name)),
            _ => None,
        };
        [emoji, Some(self.text.clone()).filter(|t| !t.is_empty())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// "Clear after" in the status editor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClearAfter {
    #[default]
    Never,
    HalfHour,
    Hour,
    FourHours,
    /// The end of today, in this computer's time zone.
    Today,
    /// The end of Sunday.
    Week,
}

impl ClearAfter {
    pub const ALL: [Self; 6] = [
        Self::Never,
        Self::HalfHour,
        Self::Hour,
        Self::FourHours,
        Self::Today,
        Self::Week,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Never => "Don't clear",
            Self::HalfHour => "30 minutes",
            Self::Hour => "1 hour",
            Self::FourHours => "4 hours",
            Self::Today => "Today",
            Self::Week => "This week",
        }
    }

    /// When a status saved now ends, in ms since the epoch.
    pub fn until(self) -> Option<u64> {
        self.until_at(Timestamp::now(), &crate::local_time::system_zone())
    }

    fn until_at(self, now: Timestamp, tz: &TimeZone) -> Option<u64> {
        let now_ms = u64::try_from(now.as_millisecond()).ok()?;
        let midnight = |days: i64| {
            let day = now
                .to_zoned(tz.clone())
                .date()
                .checked_add(days.days())
                .ok()?;
            let at = day.to_zoned(tz.clone()).ok()?.timestamp().as_millisecond();
            u64::try_from(at).ok()
        };
        let until = match self {
            Self::Never => return None,
            Self::HalfHour => now_ms + 30 * 60_000,
            Self::Hour => now_ms + 3_600_000,
            Self::FourHours => now_ms + 4 * 3_600_000,
            Self::Today => midnight(1)?,
            Self::Week => {
                let since_monday = now.to_zoned(tz.clone()).weekday().to_monday_zero_offset();
                midnight(7 - i64::from(since_monday))?
            }
        };
        // Monday's first minutes, or a week in which the clocks go back.
        Some(until.min(now_ms + LONGEST_MS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_checked_as_it_is_typed() {
        let made = |text: &str, emoji| CustomStatus::new(text, emoji, None);
        let status = made("  Playing\u{202e} ranked\n", Some("🎮"))
            .unwrap()
            .unwrap();
        assert_eq!(status.text, "Playing ranked");
        assert_eq!(status.glyph(), Some("🎮"));
        assert_eq!(made("  ", None), Ok(None));
        // An emoji alone is a status.
        assert_eq!(made("", Some("🎮")).unwrap().unwrap().text, "");
        assert!(made(&"a".repeat(80), None).unwrap().is_some());
        assert!(made(&"a".repeat(81), None).is_err());
        // Counted as the server counts, in UTF-16 units.
        assert!(made(&"🦀".repeat(40), None).unwrap().is_some());
        assert!(made(&"🦀".repeat(41), None).is_err());
    }

    #[test]
    fn a_servers_status_is_read_leniently() {
        let read = |v: Value| CustomStatus::read(&v);
        let status = read(json!({"text":"a\nb","emoji":":party_1:","until":5})).unwrap();
        assert_eq!(
            (status.text.as_str(), status.emoji.as_deref(), status.until),
            ("a b", Some(":party_1:"), Some(5))
        );
        assert!(status.over(5) && !status.over(4));
        for odd in [
            json!(null),
            json!("text"),
            json!({"text": 7}),
            json!({"text": "  ", "emoji": "words here"}),
            json!({"text": "", "emoji": "Admin"}),
            json!({"text": "", "emoji": "12"}),
        ] {
            assert_eq!(read(odd.clone()), None, "{odd}");
        }
        for good in ["❤️", "👩‍💻", "🇦🇺", "1️⃣", "#️⃣"] {
            assert_eq!(
                read(json!({"text":"","emoji":good})).unwrap().glyph(),
                Some(good)
            );
        }
        let long = read(json!({"text":"🦀".repeat(60)})).unwrap();
        assert_eq!(long.text.encode_utf16().count(), 80);
        assert_eq!(CustomStatus::read(&status.to_json()), Some(status));
    }

    #[test]
    fn an_emoji_the_server_no_longer_has_shows_nothing() {
        let status = CustomStatus::new("Raiding", Some(":party:"), None)
            .unwrap()
            .unwrap();
        let party = Emoji {
            id: "e1".into(),
            name: "party".into(),
        };
        let known = std::slice::from_ref(&party);
        assert_eq!(status.picture(known), Some(&party));
        assert_eq!(status.words(known), ":party: Raiding");
        assert_eq!(status.picture(&[]), None);
        assert_eq!(status.words(&[]), "Raiding");
        assert_eq!(status.glyph(), None);
    }

    #[test]
    fn a_servers_emoji_is_sent_to_no_other_server() {
        let made = |text: &str, emoji| CustomStatus::new(text, Some(emoji), Some(9)).unwrap();
        let party = [Emoji {
            id: "e1".into(),
            name: "party".into(),
        }];
        let on = |s: &CustomStatus, server: &str| {
            s.for_server(server, &party)
                .map(|s| (s.text, s.emoji, s.until))
        };
        let own = made("Raiding", ":party:").unwrap().picked_on(Some("x"));
        let whole = Some(("Raiding".to_owned(), Some(":party:".to_owned()), Some(9)));
        assert_eq!(on(&own, "x"), whole);
        // The same name there is another picture.
        assert_eq!(on(&own, "y"), Some(("Raiding".into(), None, Some(9))));
        // With nothing else to show, there is no status there.
        let alone = made("", ":party:").unwrap().picked_on(Some("x"));
        assert!(on(&alone, "x").is_some());
        assert_eq!(on(&alone, "y"), None);
        // A standard one goes everywhere.
        let game = made("Raiding", "🎮").unwrap().picked_on(Some("x"));
        assert_eq!(game.from, None);
        assert_eq!(on(&game, "y").unwrap().1.as_deref(), Some("🎮"));
        // One saved before this was kept goes where there is one of its name.
        let old = made("Raiding", ":party:").unwrap();
        assert_eq!(on(&old, "x"), whole);
        assert_eq!(old.for_server("x", &[]).unwrap().emoji, None);
        // Whose it is stays on this computer.
        assert!(!own.to_json().to_string().contains("emojiServer"));
        assert_eq!(CustomStatus::read_saved(&own.to_saved()), Some(own));
    }

    #[test]
    fn clear_after_ends_at_local_midnights() {
        let tz = TimeZone::get("Australia/Sydney").unwrap();
        let ms = |s: &str| {
            let at: jiff::Zoned = format!("{s}[Australia/Sydney]").parse().unwrap();
            u64::try_from(at.timestamp().as_millisecond()).unwrap()
        };
        let until = |after: ClearAfter, at: &str| {
            let at: jiff::Zoned = format!("{at}[Australia/Sydney]").parse().unwrap();
            after.until_at(at.timestamp(), &tz)
        };
        // A Thursday afternoon.
        let now = "2026-12-24T15:10:00+11:00";
        assert_eq!(until(ClearAfter::Never, now), None);
        assert_eq!(
            until(ClearAfter::HalfHour, now),
            Some(ms("2026-12-24T15:40:00+11:00"))
        );
        assert_eq!(
            until(ClearAfter::Hour, now),
            Some(ms("2026-12-24T16:10:00+11:00"))
        );
        assert_eq!(
            until(ClearAfter::FourHours, now),
            Some(ms("2026-12-24T19:10:00+11:00"))
        );
        assert_eq!(
            until(ClearAfter::Today, now),
            Some(ms("2026-12-25T00:00:00+11:00"))
        );
        assert_eq!(
            until(ClearAfter::Week, now),
            Some(ms("2026-12-28T00:00:00+11:00"))
        );
        // On a Sunday the week ends with the day, a 23-hour one here.
        let sunday = "2026-10-04T00:30:00+10:00";
        assert_eq!(
            until(ClearAfter::Today, sunday),
            Some(ms("2026-10-05T00:00:00+11:00"))
        );
        assert_eq!(
            until(ClearAfter::Week, sunday),
            until(ClearAfter::Today, sunday)
        );
        // A week that is an hour longer than seven days, from its start:
        // never further ahead than the server takes.
        let monday = "2026-03-30T00:00:00+11:00";
        assert_eq!(
            until(ClearAfter::Week, monday),
            Some(ms(monday) + LONGEST_MS)
        );
    }
}
