//! Embeds: the cards a webhook's or bot's message carries, as Discord's
//! webhook payload describes them, and the seam that puts them and a
//! webhook's own name and picture on a [`Message`].
//!
//! What is kept is decided here, whatever the server let through:
//!
//! - A text over its limit is cut to it, ending in "…". Limits are in
//!   characters, as Discord counts them.
//! - Fields past [`MAX_FIELDS`] and embeds past [`MAX_EMBEDS`] are left out.
//! - The embeds that together pass [`MAX_CHARACTERS`] are left out from the
//!   first that does.
//! - An embed with a value of the wrong type is left out, and so is one with
//!   nothing to show. The others stay.
//! - An address that isn't a plain http or https one is left out, and its
//!   embed stays. So does a colour or time that can't be read.
//!
//! A picture is never fetched from its address: the server does that and
//! delivers it with the message ([`PictureSlot`]). An embed names one by its
//! `id` in the message's `pictures`: `"image": {"url": …, "picture": id}`,
//! `"thumbnail"` alike, and `"icon_picture"` beside `"icon_url"` in
//! `"author"` and `"footer"`.
use super::{AuthorKind, Content, Message, markup};
use serde_json::{Map, Value};

pub const MAX_EMBEDS: usize = 10;
/// The most characters in all of a message's embeds together: their titles,
/// descriptions, names, values and footers.
pub const MAX_CHARACTERS: usize = 6000;
pub const MAX_FIELDS: usize = 25;
const MAX_TITLE: usize = 256;
const MAX_DESCRIPTION: usize = 4096;
const MAX_FIELD_NAME: usize = 256;
const MAX_FIELD_VALUE: usize = 1024;
const MAX_FOOTER: usize = 2048;
const MAX_AUTHOR: usize = 256;
/// The longest name a webhook gives itself for one message.
const MAX_NAME: usize = 80;
/// The most pictures a message has room for.
pub const MAX_PICTURES: usize = 64;

/// The `voice::Command::media` index of picture `n` of a message's
/// `pictures`: just below [`super::PREVIEW`], far from any attachment's.
pub const fn picture_index(n: usize) -> usize {
    super::PREVIEW - 1 - n
}

/// The picture that an index of [`picture_index`] is of; None for the index
/// of an attachment or the link preview.
pub fn picture_at(index: usize) -> Option<usize> {
    (super::PREVIEW - 1)
        .checked_sub(index)
        .filter(|n| *n < MAX_PICTURES)
}

/// A card in a message. Its description and its fields' values have
/// formatting ([`AuthorKind::markup`]); its other texts are shown as they
/// are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Embed {
    pub title: Option<String>,
    /// Where the title leads.
    pub url: Option<String>,
    pub description: Option<String>,
    /// The bar at its side, as `0xRRGGBB`. 0 is none, as on Discord.
    pub colour: Option<u32>,
    /// In seconds since the epoch.
    pub timestamp: Option<i64>,
    pub author: Option<EmbedAuthor>,
    pub fields: Vec<EmbedField>,
    pub image: Option<EmbedPicture>,
    pub thumbnail: Option<EmbedPicture>,
    pub footer: Option<EmbedFooter>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedAuthor {
    pub name: String,
    pub url: Option<String>,
    pub icon: Option<EmbedPicture>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedFooter {
    pub text: String,
    pub icon: Option<EmbedPicture>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedField {
    pub name: String,
    pub value: String,
    /// Beside its neighbours that are too, rather than on a line of its own.
    pub inline: bool,
}

/// A picture of an embed: at least one of the two is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedPicture {
    /// Where it was, to link to when it wasn't delivered.
    pub url: Option<String>,
    /// Its place in [`Message::pictures`].
    pub slot: Option<usize>,
}

/// A picture the server fetched for a message, or its empty place when it
/// couldn't. Drawn with `voice::Command::media` at [`picture_index`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PictureSlot {
    /// What the message calls it: its embeds and its webhook's `avatar` name
    /// a picture by this.
    pub name: String,
    /// What the server keeps it as, like an attachment. None: not delivered.
    pub id: Option<String>,
    /// Empty when it isn't known: the bytes then say.
    pub mime: String,
    /// In pixels, to keep room for it while it loads.
    pub size: Option<(u32, u32)>,
}

impl PictureSlot {
    /// The name it is saved under: only what it is comes from the message.
    pub fn file_name(&self) -> String {
        format!("picture.{}", super::files::extension(&self.mime))
    }
}

impl Embed {
    /// Its first words, for places that show a message in a line.
    pub fn headline(&self) -> String {
        let options = AuthorKind::Webhook.markup();
        let described = self.description.as_deref();
        (self.title.clone())
            .or_else(|| self.author.as_ref().map(|a| a.name.clone()))
            .or_else(|| described.map(|d| markup::plain_with(d, options)))
            .or_else(|| self.fields.first().map(|f| f.name.clone()))
            .or_else(|| self.footer.as_ref().map(|f| f.text.clone()))
            .and_then(|words| {
                (words.lines().map(str::trim))
                    .find(|l| !l.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "An embed".into())
    }

    fn characters(&self) -> usize {
        let count = |s: &String| s.chars().count();
        self.title.as_ref().map_or(0, count)
            + self.description.as_ref().map_or(0, count)
            + self.author.as_ref().map_or(0, |a| count(&a.name))
            + self.footer.as_ref().map_or(0, |f| count(&f.text))
            + (self.fields.iter())
                .map(|f| count(&f.name) + count(&f.value))
                .sum::<usize>()
    }

    /// Something of it shows; a colour or a time alone doesn't.
    fn shows(&self) -> bool {
        self.title.is_some()
            || self.description.is_some()
            || self.author.is_some()
            || self.footer.is_some()
            || !self.fields.is_empty()
            || self.image.is_some()
            || self.thumbnail.is_some()
    }

    fn parse(value: &Value, pictures: &[PictureSlot]) -> Result<Self, WrongType> {
        let o = value.as_object().ok_or(WrongType)?;
        let author = object(o, "author")?
            .map(|a| {
                Ok(line(a, "name", MAX_AUTHOR)?.map(|name| EmbedAuthor {
                    name,
                    url: address(a, "url"),
                    icon: picture(a, "icon_url", "icon_picture", pictures),
                }))
            })
            .transpose()?
            .flatten();
        let footer = object(o, "footer")?
            .map(|f| {
                Ok(line(f, "text", MAX_FOOTER)?.map(|text| EmbedFooter {
                    text,
                    icon: picture(f, "icon_url", "icon_picture", pictures),
                }))
            })
            .transpose()?
            .flatten();
        let shown = |key| Ok(object(o, key)?.and_then(|p| picture(p, "url", "picture", pictures)));
        Ok(Self {
            title: line(o, "title", MAX_TITLE)?,
            url: address(o, "url"),
            description: text(o, "description", MAX_DESCRIPTION)?,
            colour: match o.get("color") {
                None | Some(Value::Null) => None,
                Some(Value::Number(n)) => (n.as_u64())
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| (1..=0xff_ffff).contains(n)),
                Some(_) => return Err(WrongType),
            },
            timestamp: string(o, "timestamp")?.and_then(seconds),
            author,
            fields: match o.get("fields") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(all)) => (all.iter().take(MAX_FIELDS))
                    .filter_map(|f| field(f).transpose())
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err(WrongType),
            },
            image: shown("image")?,
            thumbnail: shown("thumbnail")?,
            footer,
        })
    }
}

/// The embeds in `value`, a payload's `embeds`, within the limits. They may
/// name any of the message's `pictures`.
pub fn parse(value: &Value, pictures: &[PictureSlot]) -> Vec<Embed> {
    let mut left = MAX_CHARACTERS;
    (value.as_array().into_iter().flatten())
        .take(MAX_EMBEDS)
        .filter_map(|v| Embed::parse(v, pictures).ok())
        .filter(Embed::shows)
        .map_while(|e| {
            left = left.checked_sub(e.characters())?;
            Some(e)
        })
        .collect()
}

impl Message {
    /// Makes this a webhook's message, from what its opened and verified
    /// plaintext holds: `webhook` (`{"name", "avatar"}`, the name and
    /// picture it was posted under) and `embeds`. `pictures` are the ones
    /// the message really has, in the plaintext's order, one with no `id`
    /// for each that is missing. The avatar is one's name, or null for the
    /// webhook's own picture.
    pub fn set_webhook(&mut self, webhook: &Value, embeds: &Value, pictures: Vec<PictureSlot>) {
        self.kind = AuthorKind::Webhook;
        self.shown_name = name(webhook["name"].as_str().unwrap_or_default());
        self.author = name(&self.author).unwrap_or_else(|| "Webhook".into());
        self.set_embeds(embeds, pictures);
        self.shown_picture = slot(&webhook["avatar"], &self.pictures);
    }

    /// The embeds and pictures of a webhook's or bot's message, as
    /// [`Self::set_webhook`] takes them. A bot's `kind` is the caller's. Its
    /// body is made fit to show too.
    pub fn set_embeds(&mut self, embeds: &Value, mut pictures: Vec<PictureSlot>) {
        pictures.truncate(MAX_PICTURES);
        self.embeds = parse(embeds, &pictures);
        self.pictures = pictures;
        if let Content::Text { body, .. } | Content::Unencrypted(body) = &mut self.content {
            *body = shown_lines(body);
        }
    }

    /// What it says, without markers and with spoilers hidden; for one with
    /// embeds alone, what the first is about. A command's words are made from
    /// its record, never taken from its text. None when it can't be read.
    pub fn plain(&self) -> Option<String> {
        self.plain_naming(|_| None)
    }

    /// The same, with the names `channel` has for the channels in a command.
    pub(crate) fn plain_naming(&self, channel: impl Fn(&str) -> Option<String>) -> Option<String> {
        let (Content::Text { body, .. } | Content::Unencrypted(body)) = &self.content else {
            return None;
        };
        if let Some(command) = &self.command {
            return Some(command.plain(channel));
        }
        let said = markup::plain_with(body, self.kind.markup());
        match self.embeds.first() {
            Some(embed) if said.trim().is_empty() => Some(embed.headline()),
            _ => Some(said),
        }
    }
}

/// A value that isn't of the type Discord's payload has there.
struct WrongType;

fn string<'a>(o: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, WrongType> {
    match o.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(WrongType),
    }
}

fn object<'a>(
    o: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a Map<String, Value>>, WrongType> {
    match o.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Object(inner)) => Ok(Some(inner)),
        Some(_) => Err(WrongType),
    }
}

fn cut(text: String, max: usize) -> Option<String> {
    let text = text.trim();
    if text.chars().count() <= max {
        return (!text.is_empty()).then(|| text.to_owned());
    }
    let kept: String = text.chars().take(max - 1).collect();
    Some(format!("{}…", kept.trim_end()))
}

/// A text on one line, fit to show.
fn line(o: &Map<String, Value>, key: &str, max: usize) -> Result<Option<String>, WrongType> {
    let raw = string(o, key)?.unwrap_or_default();
    Ok(cut(crate::inbox::display_text(raw, usize::MAX), max))
}

/// `raw` line by line, without what isn't fit to show.
fn shown_lines(raw: &str) -> String {
    let raw = raw.replace("\r\n", "\n");
    let lines: Vec<String> = (raw.split('\n'))
        .map(|l| crate::inbox::display_text(l, usize::MAX))
        .collect();
    lines.join("\n")
}

/// `name` without anything that shows as nothing: a webhook may call itself
/// anything, and no two names should look the same.
fn visible(name: &str) -> String {
    let mut kept = String::with_capacity(name.len());
    let mut rest = name.chars().peekable();
    while let Some(c) = rest.next() {
        let hidden = c.is_control() || markup::invisible(c);
        // What is part of an emoji ("👩‍💻", "❤️", "1️⃣", a flag's tags) stays.
        let joins = matches!(
            c,
            '\u{200D}' | '\u{FE0E}' | '\u{FE0F}' | '\u{E0020}'..='\u{E007F}'
        ) && ((kept.chars().next_back())
            .is_some_and(|p| !p.is_ascii() && !p.is_alphabetic())
            || (c == '\u{FE0F}' && rest.peek() == Some(&'\u{20E3}')));
        if !hidden || joins {
            kept.push(c);
        }
    }
    kept.trim().to_owned()
}

/// A webhook's name on one line, with nothing invisible in it; None when
/// that leaves nothing.
pub(super) fn name(raw: &str) -> Option<String> {
    let clean = visible(&crate::inbox::display_text(raw, usize::MAX));
    let name: String = clean.chars().take(MAX_NAME).collect();
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// A text with its line breaks, fit to show.
fn text(o: &Map<String, Value>, key: &str, max: usize) -> Result<Option<String>, WrongType> {
    let raw = string(o, key)?.unwrap_or_default();
    Ok(cut(shown_lines(raw), max))
}

fn field(value: &Value) -> Result<Option<EmbedField>, WrongType> {
    let o = value.as_object().ok_or(WrongType)?;
    let (name, value) = (
        line(o, "name", MAX_FIELD_NAME)?.unwrap_or_default(),
        text(o, "value", MAX_FIELD_VALUE)?.unwrap_or_default(),
    );
    let inline = match o.get("inline") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(WrongType),
    };
    Ok(
        (!name.is_empty() || !value.is_empty()).then_some(EmbedField {
            name,
            value,
            inline,
        }),
    )
}

fn address(o: &Map<String, Value>, key: &str) -> Option<String> {
    o.get(key)?.as_str().and_then(markup::web_address)
}

fn slot(value: &Value, pictures: &[PictureSlot]) -> Option<usize> {
    let name = value.as_str()?;
    pictures.iter().position(|p| p.name == name)
}

fn picture(
    o: &Map<String, Value>,
    url: &str,
    name: &str,
    pictures: &[PictureSlot],
) -> Option<EmbedPicture> {
    let picture = EmbedPicture {
        url: address(o, url),
        slot: o.get(name).and_then(|n| slot(n, pictures)),
    };
    (picture.url.is_some() || picture.slot.is_some()).then_some(picture)
}

/// An ISO 8601 time, in UTC when it doesn't say.
fn seconds(at: &str) -> Option<i64> {
    let at = at.trim();
    at.parse::<jiff::Timestamp>()
        .ok()
        .or_else(|| {
            let civil: jiff::civil::DateTime = at.parse().ok()?;
            Some(civil.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp())
        })
        .map(|t| t.as_second())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Pictures named p0, p1, and so on.
    fn slots(n: usize) -> Vec<PictureSlot> {
        (0..n)
            .map(|n| PictureSlot {
                name: format!("p{n}"),
                ..Default::default()
            })
            .collect()
    }

    fn one(value: Value) -> Embed {
        let mut all = parse(&json!([value]), &slots(3));
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    #[test]
    fn a_whole_embed_is_read() {
        let e = one(json!({
            "title": "Deploy finished",
            "type": "rich",
            "description": "All **green**\r\nin 42 s",
            "url": "https://ci.example.com/run/7",
            "color": 0x2ecc71,
            "timestamp": "2026-12-31T10:00:00.000Z",
            "author": {"name": "CI", "url": "https://ci.example.com", "icon_url": "https://ci.example.com/i.png", "icon_picture": "p0"},
            "footer": {"text": "Runner 3", "icon_url": "http://ci.example.com/f.png"},
            "fields": [
                {"name": "Branch", "value": "develop", "inline": true},
                {"name": "Notes", "value": "one\ntwo"},
            ],
            "image": {"url": "https://ci.example.com/graph.png", "picture": "p2"},
            "thumbnail": {"picture": "p1"},
        }));
        let picture = |url: Option<&str>, slot| {
            Some(EmbedPicture {
                url: url.map(Into::into),
                slot,
            })
        };
        assert_eq!(
            e,
            Embed {
                title: Some("Deploy finished".into()),
                url: Some("https://ci.example.com/run/7".into()),
                description: Some("All **green**\nin 42 s".into()),
                colour: Some(0x2ecc71),
                timestamp: Some(1_798_711_200),
                author: Some(EmbedAuthor {
                    name: "CI".into(),
                    url: Some("https://ci.example.com".into()),
                    icon: picture(Some("https://ci.example.com/i.png"), Some(0)),
                }),
                fields: vec![
                    EmbedField {
                        name: "Branch".into(),
                        value: "develop".into(),
                        inline: true
                    },
                    EmbedField {
                        name: "Notes".into(),
                        value: "one\ntwo".into(),
                        inline: false
                    },
                ],
                image: picture(Some("https://ci.example.com/graph.png"), Some(2)),
                thumbnail: picture(None, Some(1)),
                footer: Some(EmbedFooter {
                    text: "Runner 3".into(),
                    icon: picture(Some("http://ci.example.com/f.png"), None),
                }),
            }
        );
    }

    #[test]
    fn texts_over_their_limits_are_cut() {
        let long = "é".repeat(5000);
        let at = |v: Value| one(v);
        let len = |s: &str| {
            assert!(s.ends_with('…'));
            s.chars().count()
        };
        assert_eq!(len(&at(json!({"title": long})).title.unwrap()), 256);
        assert_eq!(
            len(&at(json!({"description": long})).description.unwrap()),
            4096
        );
        assert_eq!(
            len(&at(json!({"footer": {"text": long}})).footer.unwrap().text),
            2048
        );
        assert_eq!(
            len(&at(json!({"author": {"name": long}})).author.unwrap().name),
            256
        );
        let f = at(json!({"fields": [{"name": long, "value": long}]})).fields;
        assert_eq!((len(&f[0].name), len(&f[0].value)), (256, 1024));
        // At the limit nothing is cut.
        let title = "t".repeat(256);
        assert_eq!(at(json!({"title": title})).title.unwrap(), title);
    }

    #[test]
    fn too_many_fields_and_embeds_are_left_out() {
        let fields = vec![json!({"name": "n", "value": "v"}); 30];
        assert_eq!(one(json!({"fields": fields})).fields.len(), MAX_FIELDS);
        let embeds = vec![json!({"title": "t"}); 12];
        assert_eq!(parse(&json!(embeds), &[]).len(), MAX_EMBEDS);
    }

    #[test]
    fn embeds_past_the_characters_of_a_message_are_left_out() {
        let e = |n: usize| json!({"description": "d".repeat(n)});
        assert_eq!(parse(&json!([e(3000), e(3000)]), &[]).len(), 2);
        // From the first that passes it, even if a later one would fit.
        assert_eq!(parse(&json!([e(3000), e(3001), e(1)]), &[]).len(), 1);
        // One alone may be too long, all of its texts within their limits.
        let field = json!({"name": "n", "value": "v".repeat(1000)});
        let alone = json!([{"description": "d".repeat(4000), "fields": [field, field, field]}]);
        assert!(parse(&alone, &[]).is_empty());
    }

    #[test]
    fn wrong_types_leave_out_their_embed_alone() {
        for wrong in [
            json!("title"),
            json!({"title": 5}),
            json!({"title": "t", "description": ["d"]}),
            json!({"title": "t", "color": "red"}),
            json!({"title": "t", "timestamp": 5}),
            json!({"title": "t", "author": "me"}),
            json!({"title": "t", "footer": {"text": 1}}),
            json!({"title": "t", "fields": {}}),
            json!({"title": "t", "fields": [{"name": "n", "value": 1}]}),
            json!({"title": "t", "fields": [{"name": "n", "value": "v", "inline": "yes"}]}),
            json!({"title": "t", "image": "https://example.com/a.png"}),
            // Nothing to show.
            json!({}),
            json!({"title": "  ", "color": 5, "url": "https://example.com"}),
            json!({"image": {"url": "file:///etc/passwd"}}),
        ] {
            let all = parse(&json!([wrong, {"title": "kept"}]), &[]);
            assert_eq!(all.len(), 1, "{wrong}");
            assert_eq!(all[0].title.as_deref(), Some("kept"));
        }
        assert!(parse(&json!({"title": "not a list"}), &[]).is_empty());
        assert!(parse(&Value::Null, &[]).is_empty());
        // Absent and null are the same.
        assert_eq!(
            one(json!({"title": "t", "color": null, "fields": null, "author": null})),
            one(json!({"title": "t"}))
        );
    }

    #[test]
    fn only_web_addresses_are_kept() {
        for bad in [
            "javascript:alert(1)",
            "attachment://a.png",
            "file:///etc/passwd",
            "//example.com",
            "https://user@example.com",
            "https://example.com/a b",
            "https://example.com/\u{202e}gnp.exe",
        ] {
            let e = one(json!({
                "title": "t", "url": bad,
                "author": {"name": "a", "url": bad, "icon_url": bad},
                "footer": {"text": "f", "icon_url": bad},
                "image": {"url": bad}, "thumbnail": {"url": bad},
            }));
            assert_eq!(e.url, None, "{bad}");
            assert_eq!((e.image, e.thumbnail), (None, None));
            let author = e.author.unwrap();
            assert_eq!((author.url, author.icon), (None, None));
            assert_eq!(e.footer.unwrap().icon, None);
        }
    }

    #[test]
    fn odd_colours_times_and_picture_names_are_left_out() {
        let e = one(json!({
            "title": "t", "color": 0x100_0000, "timestamp": "yesterday",
            "image": {"url": "https://example.com/a.png", "picture": "p3"},
            "thumbnail": {"picture": 0},
        }));
        assert_eq!((e.colour, e.timestamp), (None, None));
        assert_eq!(e.image.unwrap().slot, None);
        assert_eq!(e.thumbnail, None);
        assert_eq!(one(json!({"title": "t", "color": 0})).colour, None);
        // With an offset, and without one.
        assert_eq!(seconds("1970-01-01T01:00:10+01:00"), Some(10));
        assert_eq!(seconds("1970-01-01T00:00:10"), Some(10));
    }

    #[test]
    fn nothing_invisible_turns_or_breaks_a_line() {
        let e = one(json!({"title": "a\nb\u{202e}c\u{0007}", "description": "x\u{202e}\n\ny"}));
        assert_eq!(e.title.as_deref(), Some("a bc"));
        assert_eq!(e.description.as_deref(), Some("x\n\ny"));
    }

    fn message(body: &str) -> Message {
        Message {
            content: Content::Text {
                body: body.into(),
                verified: true,
                attachments: 0,
            },
            ..Message::default()
        }
    }

    #[test]
    fn a_webhook_puts_its_name_and_picture_on_its_message() {
        let mut m = message("");
        assert_eq!(m.kind, AuthorKind::Person);
        let slots = slots(2);
        m.set_webhook(
            &json!({"name": " Deploy\nbot ", "avatar": "p1"}),
            &json!([{"title": "Done", "thumbnail": {"picture": "p0"}}]),
            slots.clone(),
        );
        assert_eq!(m.kind, AuthorKind::Webhook);
        assert_eq!(m.shown_name.as_deref(), Some("Deploy bot"));
        assert_eq!(m.shown_picture, Some(1));
        assert_eq!(m.pictures, slots);
        assert_eq!(m.embeds[0].thumbnail.as_ref().unwrap().slot, Some(0));
        // Without a name of its own it has the webhook's.
        m.set_webhook(
            &json!({"name": "", "avatar": "p2"}),
            &Value::Null,
            Vec::new(),
        );
        assert_eq!((m.shown_name, m.shown_picture), (None, None));
        assert!(m.embeds.is_empty() && m.pictures.is_empty());
    }

    #[test]
    fn a_webhooks_name_is_never_blank_or_hides_anything() {
        let named = |name: &str| {
            let mut m = message("");
            m.author = "Builds".into();
            m.set_webhook(&json!({"name": name}), &Value::Null, Vec::new());
            m.shown_name
        };
        for blank in [
            "\u{200b}",
            "\u{3164}",
            "\u{2800}\u{feff} ",
            "\u{ad}\u{115f}",
            "\n\u{202e}",
        ] {
            assert_eq!(named(blank), None, "{blank:?}");
        }
        for ana in [
            "ana\u{200b}",
            "a\u{2060}na",
            "\u{3164}ana",
            "ana\u{202e}",
            "ana\u{fe0f}",
        ] {
            assert_eq!(named(ana).as_deref(), Some("ana"), "{ana:?}");
        }
        assert_eq!(named("a\nb").as_deref(), Some("a b"));
        assert_eq!(
            named("👩\u{200d}💻 ❤\u{fe0f}").as_deref(),
            Some("👩\u{200d}💻 ❤\u{fe0f}")
        );
    }

    #[test]
    fn a_webhooks_body_never_turns_its_direction() {
        let mut m = message("https://evil.example/\u{202e}moc.knab//:sptth\r\n\tb\u{200e}");
        m.set_webhook(&json!({}), &Value::Null, Vec::new());
        let Content::Text { body, .. } = &m.content else {
            panic!("it is text")
        };
        assert_eq!(body, "https://evil.example/moc.knab//:sptth\n b");
    }

    #[test]
    fn a_message_reads_plainly_by_who_wrote_it() {
        let link = "[notes](https://example.com)";
        let mut m = message(link);
        assert_eq!(m.plain().as_deref(), Some(link));
        m.set_webhook(&json!({}), &json!([{"title": "Done"}]), Vec::new());
        assert_eq!(m.plain().as_deref(), Some("notes"));
        // Embeds alone.
        m.content = Content::Unencrypted(" ".into());
        assert_eq!(m.plain().as_deref(), Some("Done"));
        m.content = Content::Waiting;
        assert_eq!(m.plain(), None);
        let of = |v| one(v).headline();
        assert_eq!(of(json!({"description": "\n**one**\ntwo"})), "one");
        assert_eq!(
            of(json!({"image": {"url": "https://example.com/a.png"}})),
            "An embed"
        );
    }

    #[test]
    fn picture_indices_are_never_an_attachments_or_the_previews() {
        assert_eq!(picture_index(0), super::super::PREVIEW - 1);
        assert!(picture_index(MAX_PICTURES) > usize::MAX / 2);
        for n in [0, 5, MAX_PICTURES - 1] {
            assert_eq!(picture_at(picture_index(n)), Some(n));
        }
        for index in [0, 3, super::super::PREVIEW, picture_index(MAX_PICTURES)] {
            assert_eq!(picture_at(index), None);
        }
    }
}
