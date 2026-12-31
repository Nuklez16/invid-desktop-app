//! Discord-style formatting in channel messages: `**bold**`, `*italic*`
//! and `_italic_`, `__underline__`, `~~strike~~`, `` `code` ``, fenced
//! code blocks, `> ` quotes and `||spoilers||`, with `\` to keep a marker
//! as typed. The text is stored and sent exactly as typed; this only reads
//! it, so the app can draw it ([`parse`]), show it plainly elsewhere
//! ([`plain`]: previews, notifications, search) or draw the message box as
//! it is typed ([`marks`]).
//!
//! Web addresses and mentions (`<@12>`, `<@&role>`) are read whole first,
//! so markers inside them never change them. Nothing inside code is read.
//! Matching follows CommonMark's delimiter runs, with one stack per marker:
//! each character is looked at a bounded number of times, so a message of
//! any length is read in linear time.
//!
//! Masked links, `[text](https://…)`, are read only where the caller asks
//! ([`Options::masked_links`]): in what webhooks and bots post. In a
//! person's message they stay as typed.
use std::ops::Range;

/// What a spoiler shows wherever its text can't be hidden and revealed.
pub const SPOILER: &str = "[spoiler]";

/// How a stretch of text is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    /// Inline code: shown as typed, in the monospace face.
    pub code: bool,
    /// Inside a spoiler: its number in the message, from 0. A spoiler
    /// inside another is part of the outer one.
    pub spoiler: Option<usize>,
}

/// Text with one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub style: Style,
    /// The address of the masked link this is the text of, or part of it.
    /// The text hides where it goes: show the address before opening it.
    pub link: Option<String>,
}

/// What to read besides the formatting everyone has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// `[text](https://…)` is a link shown as its text, and `\` keeps a
    /// bracket as typed. Never for a person's message: anyone could then
    /// disguise an address.
    pub masked_links: bool,
}

/// A paragraph, a quote or a code block, in the order written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Text(Vec<Span>),
    /// Lines that began with `> `, without it.
    Quote(Vec<Span>),
    /// A fenced block's text, as typed, without its language word, which is
    /// `lang` in lower case.
    Code {
        lang: Option<String>,
        text: String,
    },
}

/// The most blocks [`parse`] gives one message. Past them, the rest of the
/// body is one last plain block, shown as typed, so a part's number in its
/// message always fits below this (the app keys selections by it).
pub const MAX_BLOCKS: usize = 64;

/// What a stretch of a body, as typed, is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Characters that format and aren't shown: markers, a backslash that
    /// keeps one, a quote's `> `, a fence with its language word. The style
    /// is that of the text around them.
    Symbol(Style),
    /// Text of a paragraph.
    Text(Style),
    /// Text of a quote.
    Quote(Style),
    /// A fenced block's text, with its language in lower case.
    Code(Option<String>),
}

/// What each stretch of a body, as typed, is: byte ranges in order that
/// don't overlap. The line breaks between blocks are in none of them.
///
/// It is the pass [`parse`] makes its blocks from: they hold the text of
/// everything here but the symbols, in the same styles.
pub fn marks(body: &str) -> Vec<(Range<usize>, Mark)> {
    let mut out = Vec::new();
    for scanned in scan(body, Options::default()).0 {
        for (range, piece) in scanned.pieces {
            let mark = match (piece, &scanned.kind) {
                (Piece::Symbol(style), _) => Mark::Symbol(style),
                (Piece::Text(style, _), Scan::Text) => Mark::Text(style),
                (Piece::Text(style, _), Scan::Quote) => Mark::Quote(style),
                (Piece::Text(..), Scan::Code(lang)) => Mark::Code(lang.clone()),
            };
            out.push((range, mark));
        }
    }
    out
}

/// Whether `before`, the text up to the caret, ends inside a fenced block:
/// its opening fence typed and its closing one not. A pair of fences with
/// nothing inside counts as closed until something follows it.
pub fn in_open_fence(before: &str) -> bool {
    sections(before).1.is_some()
}

/// The blocks of a message body. A body with no formatting is one
/// [`Block::Text`] holding one plain [`Span`] of the whole body. At most
/// [`MAX_BLOCKS`].
pub fn parse(body: &str) -> Vec<Block> {
    parse_with(body, Options::default())
}

/// [`parse`], reading what `options` adds.
pub fn parse_with(body: &str, options: Options) -> Vec<Block> {
    let mut out = Vec::new();
    let (scanned, links) = scan(body, options);
    for Scanned { kind, pieces, .. } in scanned {
        let mut spans: Vec<Span> = Vec::new();
        let mut linked = None;
        for (range, piece) in pieces {
            let Piece::Text(style, link) = piece else {
                continue;
            };
            let text = &body[range];
            // Two links side by side stay two, whatever their addresses.
            match spans.last_mut() {
                Some(last) if last.style == style && linked == link => last.text.push_str(text),
                _ => spans.push(Span {
                    text: text.to_owned(),
                    style,
                    link: link.and_then(|n| links.get(n).cloned()),
                }),
            }
            linked = link;
        }
        if spans.is_empty() {
            continue;
        }
        out.push(match kind {
            Scan::Text => Block::Text(spans),
            Scan::Quote => Block::Quote(spans),
            Scan::Code(lang) => Block::Code {
                lang,
                text: spans.into_iter().map(|s| s.text).collect(),
            },
        });
    }
    out
}

/// A part of a block, as typed: a symbol, or text that shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Piece {
    Symbol(Style),
    /// With the number of the masked link it is in.
    Text(Style, Option<usize>),
}

#[derive(Debug)]
enum Scan {
    Text,
    Quote,
    Code(Option<String>),
}

/// A block as read: where it starts in the body, and its pieces by where
/// they are in the body. One of symbols alone shows nothing.
struct Scanned {
    kind: Scan,
    from: usize,
    pieces: Vec<(Range<usize>, Piece)>,
}

/// The one pass over a body that [`parse`] and [`marks`] both come from,
/// and the addresses of its masked links by their number.
fn scan(body: &str, options: Options) -> (Vec<Scanned>, Vec<String>) {
    let mut out: Vec<Scanned> = Vec::new();
    let mut spoilers = 0;
    let mut links = Vec::new();
    let plain = Style::default();
    for section in sections(body).0 {
        match section {
            Section::Code { open, inside, end } => {
                let (lang, text) = fenced(&body[inside.clone()]);
                let text = inside.start + text.start..inside.start + text.end;
                out.push(Scanned {
                    kind: Scan::Code(lang.map(str::to_ascii_lowercase)),
                    from: open,
                    pieces: vec![
                        (open..text.start, Piece::Symbol(plain)),
                        (text.clone(), Piece::Text(plain, None)),
                        (text.end..end, Piece::Symbol(plain)),
                    ],
                });
            }
            Section::Prose(prose) => {
                for run in quoted(&body[prose.clone()]) {
                    out.push(Scanned {
                        kind: if run.quote { Scan::Quote } else { Scan::Text },
                        from: prose.start + run.lines[0].1,
                        pieces: run.place(
                            inline(&run.text, options, &mut spoilers, &mut links),
                            prose.start,
                        ),
                    });
                }
            }
        }
    }
    // Past the most blocks, counting those that show something.
    let mut shown = (out.iter().enumerate())
        .filter(|(_, s)| s.pieces.iter().any(|(_, p)| matches!(p, Piece::Text(..))))
        .map(|(i, _)| i);
    if let Some(last) = shown.nth(MAX_BLOCKS - 1)
        && shown.next().is_some()
    {
        out.truncate(last + 1);
        if let Some(rest) = out.last_mut() {
            rest.kind = Scan::Text;
            rest.pieces = vec![(rest.from..body.len(), Piece::Text(plain, None))];
        }
    }
    (out, links)
}

/// The body as it reads, without markers, for places that show text plainly:
/// each spoiler is [`SPOILER`], blocks are separate lines, and code is kept
/// as typed. Mentions stay as `<@id>` tokens.
pub fn plain(body: &str) -> String {
    plain_with(body, Options::default())
}

/// [`plain`], reading what `options` adds: a masked link is its text.
pub fn plain_with(body: &str, options: Options) -> String {
    let mut out = String::with_capacity(body.len());
    for (i, block) in parse_with(body, options).iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        match block {
            Block::Text(spans) | Block::Quote(spans) => {
                let mut last = None;
                for span in spans {
                    match span.style.spoiler {
                        Some(n) => {
                            if last != Some(n) {
                                out.push_str(SPOILER);
                            }
                        }
                        None => out.push_str(&span.text),
                    }
                    last = span.style.spoiler;
                }
            }
            Block::Code { text, .. } => out.push_str(text),
        }
    }
    out
}

// ---- Blocks -----------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
enum Section {
    Prose(Range<usize>),
    Code {
        /// Where the opening fence is.
        open: usize,
        /// All there is between the fences, for [`fenced`].
        inside: Range<usize>,
        /// Just after the closing fence.
        end: usize,
    },
}

/// The body cut at fenced code blocks (```` ``` ````…```` ``` ````, on lines
/// of their own or within one). A fence with nothing inside is text. Also
/// where a fence was opened and not closed, if one was.
fn sections(body: &str) -> (Vec<Section>, Option<usize>) {
    let mut out = Vec::new();
    let mut open = None;
    // The closing fence of the last pair with nothing inside.
    let mut empty = None;
    let mut from = 0;
    let mut at = 0;
    while let Some(found) = body[at..].find("```").map(|i| at + i) {
        // An escaped fence (`\```) is text.
        if body[..found].ends_with('\\') {
            at = found + 1;
            continue;
        }
        let inside = found + 3;
        let Some(close) = body[inside..].find("```").map(|i| inside + i) else {
            if empty != Some(found) || !body[inside..].trim().is_empty() {
                open = Some(found);
            }
            break;
        };
        if body[inside..close].trim().is_empty() {
            // Not a block: the closing fence may open the next one.
            empty = Some(close);
            at = close;
            continue;
        }
        let before = &body[from..found];
        let before = before.strip_suffix('\n').unwrap_or(before);
        if !before.is_empty() {
            out.push(Section::Prose(from..from + before.len()));
        }
        // A run of more backticks closes at its last three.
        let mut end = close + 3;
        while body[end..].starts_with('`') {
            end += 1;
        }
        out.push(Section::Code {
            open: found,
            inside: inside..close,
            end,
        });
        if body[end..].starts_with('\n') {
            end += 1;
        }
        from = end;
        at = end;
    }
    if from < body.len() {
        out.push(Section::Prose(from..body.len()));
    }
    (out, open)
}

/// A fenced block's language word, if there is one on the opening line, and
/// where its text is, without it and without the line breaks just inside the
/// fences.
fn fenced(inside: &str) -> (Option<&str>, Range<usize>) {
    let mut start = 0;
    let mut lang = None;
    if let Some((first, rest)) = inside.split_once('\n') {
        let word = !first.is_empty()
            && first.len() <= 32
            && first.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'#' | b'.')
            });
        if word && !rest.trim().is_empty() {
            lang = Some(first);
            start = first.len() + 1;
        }
    }
    if inside[start..].starts_with('\n') {
        start += 1;
    }
    let text = &inside[start..];
    let text = text.strip_suffix('\n').unwrap_or(text);
    (lang, start..start + text.len())
}

/// What a quoted line starts with.
const QUOTE: &str = "> ";

/// Lines of prose, all quoted or none.
struct Lines {
    quote: bool,
    /// The lines, without their `> `.
    text: String,
    /// Where each line starts, in `text` and in the prose, its `> `
    /// included.
    lines: Vec<(usize, usize)>,
}

/// Prose split into runs of quoted (`> `) and other lines.
fn quoted(prose: &str) -> Vec<Lines> {
    let mut out: Vec<Lines> = Vec::new();
    let mut at = 0;
    for line in prose.split('\n') {
        let start = at;
        at += line.len() + 1;
        let (quote, line) = match line.strip_prefix(QUOTE) {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        match out.last_mut() {
            Some(run) if run.quote == quote => {
                run.text.push('\n');
                run.lines.push((run.text.len(), start));
                run.text.push_str(line);
            }
            _ => out.push(Lines {
                quote,
                text: line.to_owned(),
                lines: vec![(0, start)],
            }),
        }
    }
    out
}

impl Lines {
    /// Pieces of `text`, which cover all of it in order, as pieces of the
    /// body, in which the prose starts at `base`: cut where a `> ` stands
    /// between two lines, with the `> ` a piece too.
    fn place(&self, pieces: Vec<(Range<usize>, Piece)>, base: usize) -> Vec<(Range<usize>, Piece)> {
        if !self.quote {
            // As typed, line breaks and all.
            let from = base + self.lines[0].1;
            return (pieces.into_iter())
                .map(|(r, piece)| (from + r.start..from + r.end, piece))
                .collect();
        }
        let mut out = Vec::with_capacity(pieces.len() + self.lines.len());
        let mut pieces = pieces.into_iter().peekable();
        for (i, (from, typed)) in self.lines.iter().enumerate() {
            let typed = base + typed;
            out.push((typed..typed + QUOTE.len(), Piece::Symbol(Style::default())));
            // The line with its line break, which the last has none of.
            let end = (self.lines.get(i + 1)).map_or(self.text.len(), |(next, _)| *next);
            let place = |at: usize| typed + QUOTE.len() + at - from;
            while let Some((range, piece)) = pieces.peek_mut() {
                if range.start >= end {
                    break;
                }
                let to = range.end.min(end);
                out.push((place(range.start)..place(to), *piece));
                range.start = to;
                if range.start == range.end {
                    pieces.next();
                }
            }
        }
        out
    }
}

// ---- Inline -----------------------------------------------------------------

/// The markers that pair up, and the fewest of each a pair needs.
fn least(marker: u8) -> usize {
    match marker {
        b'~' | b'|' => 2,
        _ => 1,
    }
}

const MARKERS: [u8; 4] = *b"*_~|";

fn slot(marker: u8) -> usize {
    MARKERS.iter().position(|m| *m == marker).unwrap_or(0)
}

/// What a backslash keeps as typed.
fn escapable(c: char, options: Options) -> bool {
    matches!(c, '\\' | '*' | '_' | '~' | '|' | '`' | '>')
        || (options.masked_links && matches!(c, '[' | ']' | '(' | ')'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Bold,
    Italic,
    Underline,
    Strike,
    Spoiler,
}

/// A part of the text as read, by where it is in it.
#[derive(Debug)]
enum Atom {
    /// `content` when there is something other than spaces in it.
    Text { range: Range<usize>, content: bool },
    /// A backslash that keeps the marker after it.
    Escape(usize),
    /// The `[` before a masked link's text, and the link's number.
    LinkStart(usize, usize),
    /// The `](address)` after it.
    LinkEnd(Range<usize>),
    /// Inline code, and all of it with its backticks and padding.
    Code {
        range: Range<usize>,
        whole: Range<usize>,
    },
    Run {
        marker: u8,
        at: usize,
        len: usize,
        /// Taken from its left end by pairs it closes…
        closed: usize,
        /// …and from its right end by pairs it opens.
        opened: usize,
        can_open: bool,
        can_close: bool,
    },
}

impl Atom {
    fn left(&self) -> usize {
        match self {
            Atom::Run {
                len,
                closed,
                opened,
                ..
            } => len - closed - opened,
            _ => 0,
        }
    }

    /// Text or code with something other than spaces in it.
    fn content(&self) -> bool {
        match self {
            Atom::Text { content, .. } => *content,
            Atom::Code { .. } => true,
            Atom::Escape(_) | Atom::LinkStart(..) | Atom::LinkEnd(_) | Atom::Run { .. } => false,
        }
    }
}

fn push_text(atoms: &mut Vec<Atom>, text: &str, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    let more = !text[range.clone()].trim().is_empty();
    match atoms.last_mut() {
        Some(Atom::Text { range: r, content }) if r.end == range.start => {
            r.end = range.end;
            *content |= more;
        }
        _ => atoms.push(Atom::Text {
            range,
            content: more,
        }),
    }
}

fn word(c: Option<char>) -> bool {
    c.is_some_and(char::is_alphanumeric)
}

fn space(c: Option<char>) -> bool {
    c.is_none_or(char::is_whitespace)
}

/// A web address starting at `at` that may be opened, read whole: its
/// length, or 0. Closing markers just after it (`__`, `~~`) are not part
/// of it.
fn address(text: &str, at: usize) -> usize {
    let rest = &text[at..];
    let head = rest.as_bytes();
    let scheme = if head.len() >= 8 && head[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if head.len() >= 7 && head[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return 0;
    };
    if word(text[..at].chars().next_back()) {
        return 0;
    }
    let end = rest.find(ends_address).unwrap_or(rest.len());
    let mut candidate = trim_trailing(&rest[..end]);
    for marker in ["__", "~~"] {
        while candidate.len() > scheme && candidate.ends_with(marker) {
            candidate = candidate.trim_end_matches(&marker[..1]);
        }
    }
    if candidate.len() > scheme && safe_url(candidate).is_some() {
        candidate.len()
    } else {
        0
    }
}

/// A mention token (`<@12>`, `<@&role>`) starting at `at`: its length, or 0.
fn mention(text: &str, at: usize) -> usize {
    let Some(after) = text[at..].strip_prefix("<@") else {
        return 0;
    };
    let Some(end) = after.bytes().take(70).position(|b| b == b'>') else {
        return 0;
    };
    let token = &after[..end];
    let ok = match token.strip_prefix('&') {
        Some(role) => {
            (1..=64).contains(&role.len())
                && role
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        }
        None => (1..=15).contains(&token.len()) && token.bytes().all(|c| c.is_ascii_digit()),
    };
    if ok { 2 + end + 1 } else { 0 }
}

/// The longest text of a masked link, in bytes as typed. A longer one stays
/// as typed.
const MASKED_MAX: usize = 1024;

/// A masked link: where its text is, its address and where it ends.
struct Masked {
    label: Range<usize>,
    url: String,
    end: usize,
}

/// The masked link (`[text](https://…)`) starting at `at`. Its text is on
/// one line, isn't blank, may hold brackets in pairs, and has no address or
/// other masked link in it: text that reads as one address must never lead
/// to another.
fn masked(text: &str, at: usize) -> Option<Masked> {
    let bytes = text.as_bytes();
    let from = at + 1;
    let mut depth = 0;
    let mut i = from;
    let close = loop {
        if i - from > MASKED_MAX {
            return None;
        }
        match bytes.get(i)? {
            b'\n' => return None,
            // What it escapes is part of the text, but a line break ends it.
            b'\\' => {
                i += 1;
                if bytes.get(i) == Some(&b'\n') {
                    return None;
                }
            }
            b'[' => depth += 1,
            b']' if depth == 0 => break i,
            b']' if bytes.get(i + 1) == Some(&b'(') => return None,
            b']' => depth -= 1,
            _ => {}
        }
        i += 1;
    };
    let label = from..close;
    let words = &text[label.clone()];
    if bytes.get(close + 1) != Some(&b'(') || words.trim().is_empty() {
        return None;
    }
    // Up to the bracket that closes it, past those opened in the address.
    let start = close + 2;
    let mut depth = 0;
    let (length, _) = (text[start..].char_indices())
        .take_while(|(i, c)| *i <= LINK_MAX && !ends_address(*c))
        .find(|(_, c)| {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return true,
                ')' => depth -= 1,
                _ => {}
            }
            false
        })?;
    let url = web_address(&text[start..start + length])?;
    if reads_as_address(words, &url) {
        return None;
    }
    Some(Masked {
        label,
        url,
        end: start + length + 1,
    })
}

/// A link's text that, as it shows, has a web address in it, or another
/// site's name with a path (`invid.au/login`) than the one `url` leads to.
fn reads_as_address(label: &str, url: &str) -> bool {
    let shown = (label.chars())
        .filter(|c| !invisible(*c) && !matches!(c, '*' | '_' | '~' | '|' | '`' | '\\'))
        .collect::<String>()
        .to_lowercase();
    if shown.contains("http://") || shown.contains("https://") {
        return true;
    }
    let host = |address: &str| {
        let host = url::Url::parse(address).ok()?.host_str()?.replace('_', "");
        Some(
            host.strip_prefix("www.")
                .map_or(host.clone(), str::to_owned),
        )
    };
    let target = host(url);
    let elsewhere = |name: &str| site(name) && host(&format!("https://{name}/")) != target;
    let part = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-');
    let with_path = shown.match_indices('/').any(|(slash, _)| {
        let before = match shown[..slash].rsplit_once(':') {
            Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
                name
            }
            _ => &shown[..slash],
        };
        let lead = before.trim_end_matches(part);
        // Further along a path it is a folder's name.
        let folder = lead.ends_with('/') && !lead.ends_with("//");
        !folder && elsewhere(&before[lead.len()..])
    });
    with_path || (shown.split(|c| !part(c))).any(|name| name.starts_with("www.") && elsewhere(name))
}

/// Has the form of a site's name: `invid.au`, `10.0.0.1`.
fn site(name: &str) -> bool {
    let Some((rest, last)) = name.rsplit_once('.') else {
        return false;
    };
    let top = last.chars().count() >= 2 && last.chars().all(char::is_alphabetic);
    (rest.split('.').all(|part| !part.is_empty()) && (top || last.starts_with("xn--")))
        || name.parse::<std::net::Ipv4Addr>().is_ok()
}

/// A character that shows as nothing or as a blank, or that turns the
/// direction of the text after it.
pub(crate) fn invisible(c: char) -> bool {
    matches!(
        c,
        '\u{AD}'
            | '\u{34F}'
            | '\u{61C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{17B4}'
            | '\u{17B5}'
            | '\u{180B}'..='\u{180F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}'
            | '\u{2800}'
            | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{E0000}'..='\u{E0FFF}'
    )
}

/// `url`, in a message by an author of this kind, doesn't show all that is in
/// it, or not in its order: ask before opening it, showing its
/// [`real_address`]. People's links may have what emoji and some scripts are
/// written with, which is left out of this for them.
pub fn hides_something(url: &str, by: super::AuthorKind) -> bool {
    let misleads = |c: char| {
        crate::e2ee::hidden_char(c) || matches!(c, '\u{200B}' | '\u{E0000}'..='\u{E007F}')
    };
    (url.chars()).any(|c| misleads(c) || (by != super::AuthorKind::Person && invisible(c)))
}

/// The length of the run of `byte` at the start of `text`.
fn run(text: &str, byte: u8) -> usize {
    text.bytes().take_while(|b| *b == byte).count()
}

/// Reads `text` into text, code and marker runs. The addresses of its
/// masked links go on the end of `links`.
fn atoms(text: &str, options: Options, links: &mut Vec<String>) -> Vec<Atom> {
    let mut atoms = Vec::new();
    let mut within: Option<Masked> = None;
    let bytes = text.as_bytes();
    // A backtick run of this length found no closing run after this offset,
    // so a later one won't either.
    let mut unclosed: std::collections::HashMap<usize, usize> = Default::default();
    let mut plain_from = 0;
    let mut i = 0;
    while i < text.len() {
        if let Some(link) = within.take_if(|l| l.label.end <= i) {
            push_text(&mut atoms, text, plain_from..i);
            atoms.push(Atom::LinkEnd(i..link.end.max(i)));
            i = link.end.max(i);
            plain_from = i;
            continue;
        }
        // Nothing read as one runs out of a link's text.
        let to = within.as_ref().map_or(text.len(), |l| l.label.end);
        let b = bytes[i];
        let taken = match b {
            b'[' if options.masked_links && within.is_none() => match masked(text, i) {
                Some(link) => {
                    push_text(&mut atoms, text, plain_from..i);
                    atoms.push(Atom::LinkStart(i, links.len()));
                    links.push(link.url.clone());
                    within = Some(link);
                    Some(1)
                }
                None => None,
            },
            b'\\' => {
                let next = text[i + 1..to].chars().next();
                match next.filter(|c| escapable(*c, options)) {
                    Some(c) => {
                        push_text(&mut atoms, text, plain_from..i);
                        atoms.push(Atom::Escape(i));
                        push_text(&mut atoms, text, i + 1..i + 1 + c.len_utf8());
                        Some(1 + c.len_utf8())
                    }
                    None => None,
                }
            }
            b'`' => {
                let n = run(&text[i..], b'`');
                let inside = i + n;
                let mut close = None;
                if unclosed.get(&n).is_none_or(|from| inside < *from) {
                    let mut at = inside;
                    while let Some(found) = text[at..to].find('`').map(|k| at + k) {
                        let m = run(&text[found..], b'`');
                        if m == n {
                            close = Some(found);
                            break;
                        }
                        at = found + m;
                    }
                    // Beyond a link's text there may still be one.
                    if close.is_none() && within.is_none() {
                        unclosed.insert(n, inside);
                    }
                }
                push_text(&mut atoms, text, plain_from..i);
                match close.filter(|c| !text[inside..*c].trim().is_empty()) {
                    Some(close) => {
                        let mut range = inside..close;
                        let code = &text[range.clone()];
                        // `` ` a ` ``: one space each side is padding.
                        if code.len() >= 2 && code.starts_with(' ') && code.ends_with(' ') {
                            range = inside + 1..close - 1;
                        }
                        atoms.push(Atom::Code {
                            range,
                            whole: i..close + n,
                        });
                        Some(close + n - i)
                    }
                    None => {
                        push_text(&mut atoms, text, i..inside);
                        Some(n)
                    }
                }
            }
            b'<' => match mention(&text[..to], i) {
                0 => None,
                n => {
                    push_text(&mut atoms, text, plain_from..i);
                    push_text(&mut atoms, text, i..i + n);
                    Some(n)
                }
            },
            b'h' | b'H' => match address(&text[..to], i) {
                0 => None,
                n => {
                    push_text(&mut atoms, text, plain_from..i);
                    push_text(&mut atoms, text, i..i + n);
                    Some(n)
                }
            },
            b'*' | b'_' | b'~' | b'|' => {
                let n = run(&text[i..], b);
                let before = text[..i].chars().next_back();
                let after = text[i + n..].chars().next();
                let mut can_open = !space(after);
                let mut can_close = !space(before);
                if b == b'_' {
                    // Never inside a word: snake_case stays as typed.
                    can_open &= !word(before);
                    can_close &= !word(after);
                }
                push_text(&mut atoms, text, plain_from..i);
                if n < least(b) || !(can_open || can_close) {
                    push_text(&mut atoms, text, i..i + n);
                } else {
                    atoms.push(Atom::Run {
                        marker: b,
                        at: i,
                        len: n,
                        closed: 0,
                        opened: 0,
                        can_open,
                        can_close,
                    });
                }
                Some(n)
            }
            _ => None,
        };
        match taken {
            Some(n) => {
                i += n;
                plain_from = i;
            }
            None => i += text[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    push_text(&mut atoms, text, plain_from..text.len());
    atoms
}

/// Pairs the marker runs, and gives what each part of the text is, in order
/// and with nothing left out.
fn inline(
    text: &str,
    options: Options,
    spoilers: &mut usize,
    links: &mut Vec<String>,
) -> Vec<(Range<usize>, Piece)> {
    let mut atoms = atoms(text, options, links);
    // Pairs opened at and closed at each atom.
    let mut opens: Vec<Vec<Kind>> = (0..atoms.len()).map(|_| Vec::new()).collect();
    let mut closes: Vec<Vec<Kind>> = (0..atoms.len()).map(|_| Vec::new()).collect();
    // How many atoms before each one have content.
    let mut content = Vec::with_capacity(atoms.len() + 1);
    content.push(0usize);
    for a in &atoms {
        content.push(content.last().copied().unwrap_or(0) + usize::from(a.content()));
    }
    // Runs that may still open, one stack per marker, oldest first.
    let mut stacks: [Vec<usize>; 4] = Default::default();
    for i in 0..atoms.len() {
        let Atom::Run {
            marker,
            can_open,
            can_close,
            ..
        } = atoms[i]
        else {
            continue;
        };
        let need = least(marker);
        let s = slot(marker);
        if can_close {
            while atoms[i].left() >= need {
                let Some(&o) = stacks[s].last() else { break };
                if atoms[o].left() < need {
                    stacks[s].pop();
                    continue;
                }
                if content[i] == content[o + 1] {
                    // Nothing inside: `****` and `** **` stay as typed.
                    break;
                }
                let both = atoms[o].left().min(atoms[i].left());
                let (kind, n) = match marker {
                    b'*' if both >= 2 => (Kind::Bold, 2),
                    b'*' => (Kind::Italic, 1),
                    b'_' if both >= 2 => (Kind::Underline, 2),
                    b'_' => (Kind::Italic, 1),
                    b'~' => (Kind::Strike, 2),
                    _ => (Kind::Spoiler, 2),
                };
                if let Atom::Run { opened, .. } = &mut atoms[o] {
                    *opened += n;
                }
                if let Atom::Run { closed, .. } = &mut atoms[i] {
                    *closed += n;
                }
                opens[o].push(kind);
                closes[i].push(kind);
                // Runs between the pair can no longer open: pairs nest,
                // they never cross.
                for (k, stack) in stacks.iter_mut().enumerate() {
                    while stack.last().is_some_and(|&x| x > o || (k == s && x == o)) {
                        stack.pop();
                    }
                }
                if atoms[o].left() >= need {
                    stacks[s].push(o);
                }
            }
        }
        if can_open && atoms[i].left() >= need {
            stacks[s].push(i);
        }
    }
    // Draw: each run's closing markers, what is left of it as text, then
    // its opening markers.
    let mut pieces: Vec<(Range<usize>, Piece)> = Vec::with_capacity(atoms.len());
    let mut depth = [0usize; 5];
    let mut spoiler: Option<usize> = None;
    let mut link: Option<usize> = None;
    let style = |depth: &[usize; 5], spoiler: Option<usize>| Style {
        bold: depth[0] > 0,
        italic: depth[1] > 0,
        underline: depth[2] > 0,
        strike: depth[3] > 0,
        code: false,
        spoiler,
    };
    let index = |k: Kind| match k {
        Kind::Bold => 0,
        Kind::Italic => 1,
        Kind::Underline => 2,
        Kind::Strike => 3,
        Kind::Spoiler => 4,
    };
    let mut add = |range: Range<usize>, piece: Piece| match pieces.last_mut() {
        _ if range.is_empty() => {}
        Some((last, p)) if *p == piece && last.end == range.start => last.end = range.end,
        _ => pieces.push((range, piece)),
    };
    for (i, atom) in atoms.iter().enumerate() {
        for k in &closes[i] {
            let d = &mut depth[index(*k)];
            *d = d.saturating_sub(1);
            if *k == Kind::Spoiler && *d == 0 {
                spoiler = None;
            }
        }
        // Its symbols have the style outside the pairs they make.
        let now = style(&depth, spoiler);
        match atom {
            Atom::Text { range, .. } => add(range.clone(), Piece::Text(now, link)),
            Atom::Escape(at) => add(*at..*at + 1, Piece::Symbol(now)),
            Atom::LinkStart(at, n) => {
                add(*at..*at + 1, Piece::Symbol(now));
                link = Some(*n);
            }
            Atom::LinkEnd(range) => {
                add(range.clone(), Piece::Symbol(now));
                link = None;
            }
            Atom::Code { range, whole } => {
                add(whole.start..range.start, Piece::Symbol(now));
                add(
                    range.clone(),
                    Piece::Text(Style { code: true, ..now }, link),
                );
                add(range.end..whole.end, Piece::Symbol(now));
            }
            Atom::Run {
                at,
                len,
                closed,
                opened,
                ..
            } => {
                let (from, to) = (at + closed, at + len - opened);
                add(*at..from, Piece::Symbol(now));
                add(from..to, Piece::Text(now, link));
                add(to..at + len, Piece::Symbol(now));
            }
        }
        for k in &opens[i] {
            if *k == Kind::Spoiler && depth[4] == 0 {
                spoiler = Some(*spoilers);
                *spoilers += 1;
            }
            depth[index(*k)] += 1;
        }
    }
    pieces
}

// ---- Web addresses ----------------------------------------------------------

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
    // Brackets are an IPv6 address's alone.
    let v6 = |h: &str| {
        (h.strip_prefix('[').and_then(|h| h.strip_suffix(']')))
            .is_some_and(|h| h.parse::<std::net::Ipv6Addr>().is_ok())
    };
    if host.contains(['[', ']']) && !v6(host) {
        return None;
    }
    Some(candidate.to_owned())
}

/// [`safe_url`] for an address that isn't picked out of text, as a masked
/// link's or an embed's: also nothing in it that would end one in text, or
/// that is invisible or turns the direction of what is shown.
pub fn web_address(candidate: &str) -> Option<String> {
    let url = safe_url(candidate)?;
    let shown = crate::inbox::display_text(&url, LINK_MAX);
    (shown == url && !url.contains(ends_address) && url::Url::parse(&url).is_ok()).then_some(url)
}

/// An address as it is really opened, to show before opening one whose link
/// says something else: letters of other scripts in its host, which can look
/// like Latin ones, are written out (`xn--…`).
pub fn real_address(url: &str) -> String {
    url::Url::parse(url).map_or_else(|_| url.to_owned(), String::from)
}

fn trim_trailing(candidate: &str) -> &str {
    let mut end = candidate.len();
    let count = |c: char| candidate.matches(c).count();
    // Counted once: only closing ones are trimmed.
    let mut brackets: Option<(usize, usize)> = None;
    while end > 0 {
        let last = candidate[..end].chars().next_back().unwrap_or(' ');
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*') {
            end -= last.len_utf8();
            continue;
        }
        if last == ')' {
            let (open, close) = brackets.get_or_insert_with(|| (count('('), count(')')));
            if close > open {
                *close -= 1;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str, style: Style) -> Span {
        Span {
            text: text.into(),
            style,
            link: None,
        }
    }

    fn plain_span(text: &str) -> Span {
        s(text, Style::default())
    }

    fn code(lang: Option<&str>, text: &str) -> Block {
        Block::Code {
            lang: lang.map(Into::into),
            text: text.into(),
        }
    }

    const B: Style = Style {
        bold: true,
        italic: false,
        underline: false,
        strike: false,
        code: false,
        spoiler: None,
    };
    const I: Style = Style {
        italic: true,
        bold: false,
        ..B
    };
    const U: Style = Style {
        underline: true,
        bold: false,
        ..B
    };
    const X: Style = Style {
        strike: true,
        bold: false,
        ..B
    };
    const C: Style = Style {
        code: true,
        bold: false,
        ..B
    };

    fn spoiler(n: usize) -> Style {
        Style {
            spoiler: Some(n),
            ..Style::default()
        }
    }

    /// The one paragraph's spans.
    fn line(body: &str) -> Vec<Span> {
        match parse(body).as_slice() {
            [Block::Text(spans)] => spans.clone(),
            other => panic!("not one paragraph: {other:?}"),
        }
    }

    #[test]
    fn plain_text_is_one_plain_span() {
        assert_eq!(line("hello there"), vec![plain_span("hello there")]);
        assert_eq!(parse(""), Vec::<Block>::new());
        assert_eq!(line("multi\nline"), vec![plain_span("multi\nline")]);
    }

    #[test]
    fn each_marker_styles_its_text() {
        assert_eq!(line("**bold**"), vec![s("bold", B)]);
        assert_eq!(line("*it*"), vec![s("it", I)]);
        assert_eq!(line("_it_"), vec![s("it", I)]);
        assert_eq!(line("__under__"), vec![s("under", U)]);
        assert_eq!(line("~~gone~~"), vec![s("gone", X)]);
        assert_eq!(line("`x = 1`"), vec![s("x = 1", C)]);
        assert_eq!(line("||secret||"), vec![s("secret", spoiler(0))]);
        assert_eq!(
            line("a **b** c"),
            vec![plain_span("a "), s("b", B), plain_span(" c")]
        );
    }

    #[test]
    fn markers_nest() {
        let bi = Style { italic: true, ..B };
        assert_eq!(
            line("**bold *and italic***"),
            vec![s("bold ", B), s("and italic", bi)]
        );
        assert_eq!(line("***both***"), vec![s("both", bi)]);
        assert_eq!(
            line("||**bold spoiler**||"),
            vec![s(
                "bold spoiler",
                Style {
                    spoiler: Some(0),
                    ..B
                }
            )]
        );
        assert_eq!(
            line("__~~*all*~~__"),
            vec![s(
                "all",
                Style {
                    underline: true,
                    strike: true,
                    italic: true,
                    ..Style::default()
                }
            )]
        );
        // Spoilers are numbered in order; one inside another is the outer.
        assert_eq!(
            line("||a|| ||b ||c|| d||"),
            vec![s("a", spoiler(0)), plain_span(" "), s("b c d", spoiler(1)),]
        );
    }

    #[test]
    fn unmatched_empty_or_spaced_markers_stay_as_typed() {
        for typed in [
            "* not italic *",
            "** not bold **",
            "****",
            "** **",
            "||||",
            "~~ ~~",
            "``",
            "` `",
            "**open",
            "close**",
            "a * b",
            "2 * 3 * 4",
            "~single~",
            "|pipe|",
            "*",
            "_",
            "`",
            "\\",
        ] {
            assert_eq!(plain(typed), typed, "{typed:?}");
        }
        // Unbalanced: the extra markers are text.
        assert_eq!(line("**a*"), vec![plain_span("*"), s("a", I)]);
        assert_eq!(line("*a**"), vec![s("a", I), plain_span("*")]);
    }

    #[test]
    fn pairs_never_cross() {
        // `*a _b* c_`: italic a _b, and the underscores stay.
        assert_eq!(line("*a _b* c_"), vec![s("a _b", I), plain_span(" c_")]);
    }

    #[test]
    fn underscores_inside_words_are_text() {
        assert_eq!(line("snake_case_name"), vec![plain_span("snake_case_name")]);
        assert_eq!(line("a_b_c _d_"), vec![plain_span("a_b_c "), s("d", I)]);
        assert_eq!(line("my__var__name"), vec![plain_span("my__var__name")]);
        // Stars may be inside a word, as Discord has it.
        assert_eq!(
            line("a*b*c"),
            vec![plain_span("a"), s("b", I), plain_span("c")]
        );
    }

    #[test]
    fn addresses_and_mentions_are_never_changed_by_markers() {
        let url = "https://example.com/a_b_c/*x*/~~y~~";
        assert_eq!(line(url), vec![plain_span(url)]);
        assert_eq!(
            line("**see https://x.test/a_b**"),
            vec![s("see https://x.test/a_b", B)]
        );
        assert_eq!(
            line("__https://x.test/page__"),
            vec![s("https://x.test/page", U)]
        );
        assert_eq!(
            line("*<@12>* <@&mod_team_>"),
            vec![s("<@12>", I), plain_span(" <@&mod_team_>")]
        );
        // Not an address: markers count.
        assert_eq!(
            line("xhttps://a*b*"),
            vec![plain_span("xhttps://a"), s("b", I)]
        );
    }

    #[test]
    fn nothing_inside_code_is_read() {
        assert_eq!(line("`**not bold** <@1>`"), vec![s("**not bold** <@1>", C)]);
        assert_eq!(line("``a ` b``"), vec![s("a ` b", C)]);
        assert_eq!(
            line("**`code` in bold**"),
            vec![s("code", Style { code: true, ..B }), s(" in bold", B)]
        );
        assert_eq!(
            parse("```\n**x** \\* ||y||\n```"),
            vec![code(None, "**x** \\* ||y||")]
        );
    }

    #[test]
    fn backslash_keeps_a_marker() {
        assert_eq!(line("\\*not italic\\*"), vec![plain_span("*not italic*")]);
        assert_eq!(line("\\||no\\||"), vec![plain_span("||no||")]);
        assert_eq!(line("a\\\\b"), vec![plain_span("a\\b")]);
        assert_eq!(line("C:\\path"), vec![plain_span("C:\\path")]);
        assert_eq!(
            parse("\\> not a quote"),
            vec![Block::Text(vec![plain_span("> not a quote")])]
        );
        assert_eq!(plain("\\```x```"), "```x```");
    }

    #[test]
    fn fenced_code_blocks() {
        assert_eq!(
            parse("before\n```rust\nfn main() {}\n```\nafter"),
            vec![
                Block::Text(vec![plain_span("before")]),
                code(Some("rust"), "fn main() {}"),
                Block::Text(vec![plain_span("after")]),
            ]
        );
        // On one line, and a lone word is code, not a language.
        assert_eq!(
            parse("run ```make all``` now"),
            vec![
                Block::Text(vec![plain_span("run ")]),
                code(None, "make all"),
                Block::Text(vec![plain_span(" now")]),
            ]
        );
        assert_eq!(parse("```rust```"), vec![code(None, "rust")]);
        assert_eq!(parse("```rust\n```"), vec![code(None, "rust")]);
        // The language in lower case, with the signs some have.
        assert_eq!(parse("```C++\nx\n```"), vec![code(Some("c++"), "x")]);
        assert_eq!(parse("```c#\nx```"), vec![code(Some("c#"), "x")]);
        assert_eq!(
            parse("```two words\nx```"),
            vec![code(None, "two words\nx")]
        );
        // Unclosed or empty fences are text.
        assert_eq!(plain("```open"), "```open");
        assert_eq!(plain("``````"), "``````");
        assert_eq!(plain("``` ```"), "``` ```");
    }

    #[test]
    fn quotes_are_lines_starting_with_a_marker_and_space() {
        assert_eq!(
            parse("> quoted **bold**\n> more\nreply"),
            vec![
                Block::Quote(vec![
                    plain_span("quoted "),
                    s("bold", B),
                    plain_span("\nmore")
                ]),
                Block::Text(vec![plain_span("reply")]),
            ]
        );
        assert_eq!(line(">not a quote"), vec![plain_span(">not a quote")]);
        assert_eq!(line("a > b"), vec![plain_span("a > b")]);
    }

    #[test]
    fn plain_drops_markers_and_hides_spoilers() {
        assert_eq!(
            plain("**hi** _there_ ||the ending|| `code` ~~x~~"),
            "hi there [spoiler] code x"
        );
        assert_eq!(plain("||**a** b||"), SPOILER);
        assert_eq!(plain("> q\n```\nc\n```\nend"), "q\nc\nend");
        assert_eq!(plain("hey <@12> *you*"), "hey <@12> you");
        assert_eq!(
            plain("snake_case https://x.test/a_b_"),
            "snake_case https://x.test/a_b_"
        );
    }

    #[test]
    fn multibyte_text_beside_markers() {
        assert_eq!(line("**é**"), vec![s("é", B)]);
        assert_eq!(line("日本*語*"), vec![plain_span("日本"), s("語", I)]);
        assert_eq!(line("é_日_é"), vec![plain_span("é_日_é")]);
        assert_eq!(line("||🔥||"), vec![s("🔥", spoiler(0))]);
        assert_eq!(line("`🔥`*é*"), vec![s("🔥", C), s("é", I)]);
        assert_eq!(plain("\\é"), "\\é");
        assert_eq!(plain("é\\"), "é\\");
        assert_eq!(parse("> é"), vec![Block::Quote(vec![plain_span("é")])]);
        assert_eq!(line("hé"), vec![plain_span("hé")]);
        assert_eq!(line("Hé*x*"), vec![plain_span("Hé"), s("x", I)]);
    }

    #[test]
    fn adversarial_input_never_panics_and_stays_quick() {
        let started = std::time::Instant::now();
        // 4000 characters of `*` and `|`, every way round.
        let alternating: String = "*|".repeat(2000);
        let halves = format!("{}{}", "*".repeat(2000), "|".repeat(2000));
        let pairs: String = "**||".repeat(1000);
        let spaced: String = "* | ".repeat(1000);
        let openers: String = "*a ".repeat(1333);
        let backticks: String = "`a``b```".repeat(500);
        let mixed: String = "_*~|`\\>é ".repeat(450);
        let nested = format!("{}x{}", "**||__~~".repeat(250), "~~__||**".repeat(250));
        for body in [
            alternating.as_str(),
            &halves,
            &pairs,
            &spaced,
            &openers,
            &backticks,
            &mixed,
            &nested,
            &"*".repeat(4000),
            &"|".repeat(4000),
            &"`".repeat(4000),
            &"\\".repeat(4000),
            &"> ".repeat(2000),
            &"é*".repeat(2000),
        ] {
            // Markers are dropped, never added.
            let kept: usize = parse(body)
                .iter()
                .map(|b| match b {
                    Block::Text(s) | Block::Quote(s) => s.iter().map(|s| s.text.len()).sum(),
                    Block::Code { text, .. } => text.len(),
                })
                .sum();
            assert!(kept <= body.len());
            let _ = plain(body);
        }
        assert_eq!(plain(&"*".repeat(4000)), "*".repeat(4000));
        assert_eq!(plain(&"|".repeat(4000)), "|".repeat(4000));
        // Each `*|*` is an italic `|`.
        assert_eq!(plain(&alternating), "|".repeat(2000));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn random_marker_soup_never_panics() {
        let alphabet: Vec<char> = "*_~|`\\> \nabé日🔥<@&1:h".chars().collect();
        let mut seed: u64 = 0x2545_f491_4f6c_dd1d;
        for _ in 0..3000 {
            let len = (seed % 40) as usize;
            let mut body = String::new();
            for _ in 0..len {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                body.push(alphabet[(seed % alphabet.len() as u64) as usize]);
            }
            let _ = parse(&body);
            let _ = plain(&body);
        }
    }

    #[test]
    fn deep_nesting_is_read_in_order() {
        let body = format!("{}x{}", "**||__~~".repeat(250), "~~__||**".repeat(250));
        let spans = line(&body);
        let x = spans.iter().find(|s| s.text == "x").expect("x is there");
        assert!(x.style.bold && x.style.underline && x.style.strike);
        assert_eq!(x.style.spoiler, Some(0));
    }

    #[test]
    fn links_are_found_in_text() {
        let found = links("see https://example.com/a(b). and http://x.test, not https://u:p@host");
        let urls: Vec<_> = found.iter().map(|(_, u)| u.as_str()).collect();
        assert_eq!(urls, ["https://example.com/a(b)", "http://x.test"]);
    }

    #[test]
    fn past_the_most_blocks_the_rest_is_one_plain_block_as_typed() {
        // 70 blocks: quotes and paragraphs in turn.
        let lines: Vec<String> = (0..70)
            .map(|i| {
                if i % 2 == 0 {
                    format!("> **q{i}**")
                } else {
                    format!("t{i} ||s||")
                }
            })
            .collect();
        let body = lines.join("\n");
        let blocks = parse(&body);
        assert_eq!(blocks.len(), MAX_BLOCKS);
        assert_eq!(blocks[0], Block::Quote(vec![s("q0", B)]));
        assert_eq!(
            blocks[MAX_BLOCKS - 3],
            Block::Text(vec![plain_span("t61 "), s("s", spoiler(30))])
        );
        let rest = lines[MAX_BLOCKS - 1..].join("\n");
        assert_eq!(blocks[MAX_BLOCKS - 1], Block::Text(vec![plain_span(&rest)]));
        // Code blocks are cut at the fence that opens the first one left.
        let fences: Vec<String> = (0..70).map(|i| format!("```\nc{i}\n```")).collect();
        let blocks = parse(&fences.join("\n"));
        assert_eq!(blocks.len(), MAX_BLOCKS);
        assert_eq!(blocks[MAX_BLOCKS - 2], code(None, "c62"));
        let rest = fences[MAX_BLOCKS - 1..].join("\n");
        assert_eq!(blocks[MAX_BLOCKS - 1], Block::Text(vec![plain_span(&rest)]));
        // Exactly as many as fit: all read.
        let body = lines[..MAX_BLOCKS].join("\n");
        let blocks = parse(&body);
        assert_eq!(blocks.len(), MAX_BLOCKS);
        assert_eq!(
            blocks[MAX_BLOCKS - 1],
            Block::Text(vec![plain_span("t63 "), s("s", spoiler(31))])
        );
    }

    /// What `marks` gives, put back together as `parse` gives it: what is
    /// between two marks starts another block, as code does.
    fn from_marks(body: &str) -> Vec<Block> {
        let mut out: Vec<Block> = Vec::new();
        let mut at = 0;
        let mut fresh = true;
        for (range, mark) in marks(body) {
            assert!(range.start < range.end, "{body:?}: {range:?} is empty");
            assert!(range.start >= at, "{body:?}: {range:?} overlaps");
            if range.start > at {
                // An empty line between two quotes is a block of nothing.
                let between = &body[at..range.start];
                assert!(between.bytes().all(|b| b == b'\n'), "{body:?}");
                fresh = true;
            }
            at = range.end;
            // Panics off a character boundary.
            let text = &body[range];
            let (style, quote) = match mark {
                Mark::Symbol(_) => continue,
                Mark::Code(lang) => {
                    let text = text.to_owned();
                    out.push(Block::Code { lang, text });
                    fresh = true;
                    continue;
                }
                Mark::Text(style) => (style, false),
                Mark::Quote(style) => (style, true),
            };
            if std::mem::take(&mut fresh) {
                out.push(if quote {
                    Block::Quote(Vec::new())
                } else {
                    Block::Text(Vec::new())
                });
            }
            let spans = match out.last_mut() {
                Some(Block::Text(spans)) if !quote => spans,
                Some(Block::Quote(spans)) if quote => spans,
                other => panic!("{body:?}: {other:?} goes on as another kind"),
            };
            match spans.last_mut() {
                Some(last) if last.style == style => last.text.push_str(text),
                _ => spans.push(s(text, style)),
            }
        }
        assert!(body[at..].bytes().all(|b| b == b'\n'), "{body:?}");
        out
    }

    fn agree(body: &str) {
        assert_eq!(from_marks(body), parse(body), "{body:?}");
    }

    #[test]
    fn marks_without_their_symbols_are_what_parse_gives() {
        for body in [
            "",
            "hello there",
            "multi\n\nline\n",
            "a **b** c",
            "**bold *and italic***",
            "***both***",
            "||**bold spoiler**||",
            "__~~*all*~~__",
            "||a|| ||b ||c|| d||",
            "* not italic *",
            "****",
            "**open",
            "**a*",
            "*a**",
            "*a _b* c_",
            "snake_case_name a*b*c",
            "**see https://x.test/a_b** *<@12>*",
            "`**not bold** <@1>` ``a ` b`` `` ` ``",
            "**`code` in bold**",
            "\\*not italic\\* \\||no\\|| a\\\\b C:\\path \\```x```",
            "\\> not a quote",
            "before\n```rust\nfn main() {}\n```\nafter",
            "run ```make all``` now",
            "```rust```",
            "```C++\nx\n```",
            "```two words\nx````",
            "```\n\n\nx\n\n```\n\ny",
            "```open",
            "``` ``` ```x```",
            "> quoted **bold**\n> more\nreply",
            "> **over\n> two** `co\n> de`\n>\n> \n> ",
            "a\n> \nb",
            "> ",
            "> ```\n> x\n> ```\n> y",
            "> é **日**\n🔥 *é*",
        ] {
            agree(body);
        }
        // Past the most blocks: the rest as typed.
        let many: String = (0..70).map(|i| format!("> **q{i}**\n> \n*t*\n")).collect();
        agree(&many);
        agree(&"```\nc\n```\n".repeat(70));
        agree(&"> **q**\nt\n".repeat(MAX_BLOCKS / 2));
    }

    #[test]
    fn marks_say_what_each_stretch_is() {
        let symbol = Mark::Symbol(Style::default());
        assert_eq!(
            marks("a **b** \\*"),
            vec![
                (0..2, Mark::Text(Style::default())),
                (2..4, symbol.clone()),
                (4..5, Mark::Text(B)),
                (5..7, symbol.clone()),
                (7..8, Mark::Text(Style::default())),
                (8..9, symbol.clone()),
                (9..10, Mark::Text(Style::default())),
            ]
        );
        // A symbol has the style around it, not the one it makes.
        assert_eq!(
            marks("||*a*||"),
            vec![
                (0..2, symbol.clone()),
                (2..3, Mark::Symbol(spoiler(0))),
                (
                    3..4,
                    Mark::Text(Style {
                        spoiler: Some(0),
                        ..I
                    })
                ),
                (4..5, Mark::Symbol(spoiler(0))),
                (5..7, symbol.clone()),
            ]
        );
        assert_eq!(
            marks("> `x`\n```Rust\nlet\n```"),
            vec![
                (0..2, symbol.clone()),
                (2..3, symbol.clone()),
                (3..4, Mark::Quote(C)),
                (4..5, symbol.clone()),
                (6..14, symbol.clone()),
                (14..17, Mark::Code(Some("rust".into()))),
                (17..21, symbol),
            ]
        );
        // What isn't closed is as typed.
        for open in ["**open", "`open", "||open", "```rust\nopen"] {
            let all = 0..open.len();
            assert_eq!(marks(open), vec![(all, Mark::Text(Style::default()))]);
        }
    }

    #[test]
    fn a_fence_is_open_until_it_is_closed() {
        for open in [
            "```",
            "```rust",
            "```rust\nlet x;\n",
            "a ```b``` c ```\nd",
            "``````\nx",
            "> ```\n> x",
        ] {
            assert!(in_open_fence(open), "{open:?}");
        }
        for closed in [
            "",
            "a",
            "``",
            "`a",
            "\\```",
            "```x```",
            "```\nx\n```",
            "```\nx\n````",
            "``````",
            "```\n\n```\n",
        ] {
            assert!(!in_open_fence(closed), "{closed:?}");
        }
    }

    #[test]
    fn marks_agree_on_random_input() {
        let parts = [
            "*",
            "**",
            "_",
            "__",
            "~~",
            "|",
            "||",
            "`",
            "``",
            "```",
            "\\",
            "> ",
            "\n",
            "\n",
            " ",
            "a",
            "é",
            "日",
            "🔥",
            "rust",
            "<@1>",
            "http://x.y",
            "x",
            "[",
            "](",
            ")",
            "https://",
            "[https://",
            "](https://e.com)",
        ];
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        for _ in 0..20_000 {
            let body: String = (0..next(24)).map(|_| parts[next(parts.len())]).collect();
            agree(&body);
            let _ = plain_with(&body, MASKED);
            for (at, _) in body.char_indices() {
                let _ = in_open_fence(&body[..at]);
            }
        }
    }

    #[test]
    fn marks_stay_quick_on_long_input() {
        const LONG: usize = 64 * 1024;
        for part in [
            "*",
            "|",
            "`",
            "\\",
            "*|",
            "**||",
            "*a ",
            "`a``b```",
            "_*~|`\\>é ",
            "> *a*\n",
            "```a```\n",
            "``` ",
            "\\```",
            "> \n",
            ")",
            "http://a) ",
        ] {
            let body = format!("http://x{}", part.repeat(LONG / part.len()));
            let started = std::time::Instant::now();
            assert!(!marks(&body).is_empty());
            let _ = in_open_fence(&body);
            let took = started.elapsed();
            assert!(
                took < std::time::Duration::from_secs(1),
                "{part:?}: {took:?}"
            );
        }
    }

    const MASKED: Options = Options { masked_links: true };

    /// The one paragraph of a webhook's message.
    fn masked_line(body: &str) -> Vec<Span> {
        match parse_with(body, MASKED).as_slice() {
            [Block::Text(spans)] => spans.clone(),
            other => panic!("not one paragraph: {other:?}"),
        }
    }

    fn l(text: &str, style: Style, url: &str) -> Span {
        Span {
            text: text.into(),
            style,
            link: Some(url.into()),
        }
    }

    #[test]
    fn masked_links_are_read_only_when_asked_for() {
        let body = "see [the notes](https://example.com/a_b_c) now";
        // A person's message: as typed, as it was before there were any.
        assert_eq!(line(body), vec![plain_span(body)]);
        assert_eq!(plain(body), body);
        assert_eq!(
            marks(body),
            vec![(0..body.len(), Mark::Text(Style::default()))]
        );
        assert_eq!(line(r"\[a\]"), vec![plain_span(r"\[a\]")]);
        assert_eq!(
            masked_line(body),
            vec![
                plain_span("see "),
                l("the notes", Style::default(), "https://example.com/a_b_c"),
                plain_span(" now"),
            ]
        );
        assert_eq!(plain_with(body, MASKED), "see the notes now");
    }

    #[test]
    fn a_body_without_masked_links_reads_the_same_with_them_on() {
        for body in [
            "**b** *i* __u__ ~~s~~ `c` ||sp||",
            "> quote\n```rust\nfn main() {}\n```\nhttps://example.com/x_(y)_z",
            "[brackets] (and more) [ ]( ) a[0](1)",
            "[a](ftp://example.com) [b](javascript:alert(1))",
        ] {
            assert_eq!(parse_with(body, MASKED), parse(body), "{body}");
        }
    }

    #[test]
    fn masked_links_hold_formatting_and_brackets() {
        let url = "https://example.com";
        assert_eq!(
            masked_line(&format!("[**bold** and `code`]({url})")),
            vec![
                l("bold", B, url),
                l(" and ", Style::default(), url),
                l("code", C, url)
            ]
        );
        assert_eq!(
            masked_line(&format!("**[all]({url})**")),
            vec![l("all", B, url)]
        );
        assert_eq!(
            masked_line(&format!("[[repo] fix \\]]({url})")),
            vec![l("[repo] fix ]", Style::default(), url)]
        );
        // Brackets in the address, in pairs.
        assert_eq!(
            masked_line("[w](https://example.com/a_(b)) x"),
            vec![
                l("w", Style::default(), "https://example.com/a_(b)"),
                plain_span(" x")
            ]
        );
        // Side by side, two links.
        assert_eq!(
            masked_line(&format!("[a]({url})[b]({url})")),
            vec![l("a", Style::default(), url), l("b", Style::default(), url)]
        );
        // In quotes, and across a quote's lines.
        assert_eq!(
            parse_with(&format!("> x\n> [a]({url})"), MASKED),
            vec![Block::Quote(vec![
                plain_span("x\n"),
                l("a", Style::default(), url)
            ])]
        );
        // Code beginning in the text doesn't run out of it.
        assert_eq!(
            masked_line(&format!("[a`b]({url}) `c`")),
            vec![l("a`b", Style::default(), url), plain_span(" "), s("c", C)]
        );
        // Not in code.
        assert_eq!(
            masked_line(&format!("`[a]({url})`")),
            vec![s(&format!("[a]({url})"), C)]
        );
    }

    #[test]
    fn what_is_not_a_masked_link_stays_as_typed() {
        let long = format!("[{}](https://example.com)", "a".repeat(MASKED_MAX + 1));
        let far = format!("[a](https://example.com/{})", "a".repeat(LINK_MAX));
        for body in [
            "[a](example.com)",
            "[a](mailto:me@example.com)",
            "[a](https://me@example.com)",
            "[a](https://)",
            "[a](https://example.com/\u{202e}x)",
            "[a] (https://example.com)",
            "[ ](https://example.com)",
            "[a\nb](https://example.com)",
            "[a](https://example.com",
            // Text that reads as an address: bare, styled, with something
            // invisible in it, or without its scheme.
            "[https://](https://e.com) x",
            "[HTTP://a b](https://e.com)",
            "[**https**://invid.au](https://evil.example)",
            "[https:/\u{200b}/invid.au](https://evil.example)",
            "[invid.au/login](https://evil.example)",
            "[see **invid.au**/login now](https://evil.example)",
            "[(www.invid.au)](https://evil.example)",
            // A backslash doesn't hide a line break.
            "[a\\\nb](https://example.com)",
            "[https://invid.au](https://example.com)",
            &long,
            &far,
        ] {
            let spans = parse_with(body, MASKED);
            assert!(
                spans.iter().all(|b| match b {
                    Block::Text(s) | Block::Quote(s) => s.iter().all(|s| s.link.is_none()),
                    Block::Code { .. } => true,
                }),
                "{body}"
            );
            assert_eq!(plain_with(body, MASKED), body.replace("**", ""));
        }
        // A link in a link's text: only the inner one is a link.
        assert_eq!(
            plain_with("[a [b](https://b.example) c](https://c.example)", MASKED),
            "[a b c](https://c.example)"
        );
        // The same place by its short name, and dots that aren't a host's.
        for label in [
            "example.com/a",
            "www.example.com/a?b",
            "v1.2/3 src/main.rs",
            "a.b",
        ] {
            let body = format!("[{label}](https://example.com/a)");
            assert_eq!(plain_with(&body, MASKED), label);
        }
        // An escaped bracket.
        assert_eq!(
            plain_with(r"\[a](https://example.com)", MASKED),
            "[a](https://example.com)"
        );
    }

    #[test]
    fn an_address_in_a_links_text_never_runs_out_of_it() {
        // Panicked: the backtick was looked for before where it was.
        parse_with("[https://](https://e.com) `x`", MASKED);
        // Took the rest of the line into the first link.
        let good = "https://good.example";
        let spans = masked_line(&format!(
            "[https://](https://evil.example) see [docs]({good})"
        ));
        let linked: Vec<_> = spans.iter().filter(|s| s.link.is_some()).collect();
        assert_eq!(linked, [&l("docs", Style::default(), good)]);
    }

    #[test]
    fn a_host_has_no_brackets_but_an_ipv6_ones() {
        for bad in ["https://](https://e.com", "http://a[b]", "https://[a]b/"] {
            assert_eq!(safe_url(bad), None, "{bad}");
        }
        for good in [
            "https://[::1]/",
            "http://[2001:db8::1]:8080/a",
            "https://a.com/b(c)[d]",
        ] {
            assert!(safe_url(good).is_some(), "{good}");
        }
    }

    #[test]
    fn masked_links_stay_quick_and_never_panic() {
        let start = std::time::Instant::now();
        for body in [
            "[".repeat(6000),
            "[a](".repeat(1500),
            "[a](https://e.x/(".repeat(400),
            "[é`*_](https://é.example)||".repeat(200),
            format!("{}](https://e.example)", "[".repeat(900)),
        ] {
            parse_with(&body, MASKED);
        }
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn only_what_misleads_is_asked_about_in_peoples_links() {
        use super::super::AuthorKind::{Bot, Person, Webhook};
        let asks = |c: char, by| hides_something(&format!("https://example.com/a{c}b"), by);
        for c in [
            '\u{7}',
            '\u{85}',
            '\u{61c}',
            '\u{200b}',
            '\u{200e}',
            '\u{200f}',
            '\u{202a}',
            '\u{202e}',
            '\u{2066}',
            '\u{2069}',
            '\u{e0001}',
            '\u{e0061}',
            '\u{e007f}',
        ] {
            assert!(
                [Person, Webhook, Bot].iter().all(|by| asks(c, *by)),
                "{c:?}"
            );
        }
        for c in ['\u{fe0f}', '\u{200c}', '\u{200d}', '\u{2060}', '\u{ad}'] {
            assert!(
                !asks(c, Person) && asks(c, Webhook) && asks(c, Bot),
                "{c:?}"
            );
        }
        for by in [Person, Webhook, Bot] {
            assert!(!asks('é', by) && !asks('👩', by));
        }
    }

    #[test]
    fn the_real_address_writes_out_other_scripts() {
        assert_eq!(
            real_address("https://ex\u{0430}mple.com/a"),
            "https://xn--exmple-4nf.com/a"
        );
        assert_eq!(
            real_address("https://example.com/a?b=c"),
            "https://example.com/a?b=c"
        );
    }
}
