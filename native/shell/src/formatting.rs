//! Formatting drawn in the message box as it is typed, for voice channel
//! chat (docs/user/text-formatting.md): bold in bold, code in its colours,
//! the marks themselves dimmed. Only how the box draws its text changes,
//! never the text. What is formatted comes from [`markup::marks`], the pass
//! the sent message is read with.
//!
//! A mention shows as it will in the message: `<@12>` as the person's name
//! in the mention's look, one unit to the caret (`prompt::Token`). It does
//! with formatting turned off too, as an id says nothing to anyone.
//!
//! [`attach`] gives a field all of it, formatting following the one switch,
//! Show formatting as you type. Direct messages have no formatting: never
//! attach their fields.
use crate::{
    prompt::Token,
    screens::voice::{
        lines::{self, Piece},
        style,
    },
    theme,
    ui::{FieldEvent, FieldStyle, Switch, TextField, Toast, toast},
};
use gpui::{AnyElement, App, Context, Entity, FontWeight, Global, IntoElement, Rgba};
use invid_core::{
    migration::NativeProfile,
    text::{
        MAX_BODY,
        highlight::{Token as Code, highlight},
        markup::{self, Mark},
    },
};
use std::{ops::Range, rc::Rc, sync::Arc};

/// How a mention reads, `@` and all; None while that can't be told.
pub type Names = Rc<dyn Fn(&Piece, &App) -> Option<String>>;

/// The choice, and where it is saved.
struct Formatting {
    on: bool,
    profile: Option<Arc<NativeProfile>>,
}

impl Global for Formatting {}

/// Without a profile (the preview and tests): on, saving nothing.
impl Default for Formatting {
    fn default() -> Self {
        Self {
            on: true,
            profile: None,
        }
    }
}

/// Reads the choice from the profile, once.
pub fn install(profile: Arc<NativeProfile>, cx: &mut App) {
    cx.set_global(Formatting {
        on: profile.formatting_as_typed(),
        profile: Some(profile),
    });
}

/// Whether message boxes show formatting.
pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Formatting>().is_none_or(|f| f.on)
}

/// Turns it on or off in every attached field, and saves the choice.
pub fn set(on: bool, cx: &mut App) {
    let profile = cx.default_global::<Formatting>().profile.clone();
    if let Some(profile) = &profile
        && let Err(error) = profile.save_formatting_as_typed(on)
    {
        let why = crate::debug::io_error(
            cx,
            "Unlock your keyring and try again.",
            "NativeProfile::save_formatting_as_typed",
            &error,
        );
        toast::show(Toast::danger("Couldn't save the setting", why), cx);
        return;
    }
    cx.set_global(Formatting { on, profile });
    cx.refresh_windows();
}

/// The switch, for Settings' Typing group.
pub fn switch(cx: &App) -> AnyElement {
    Switch::new(
        "pref-formatting",
        enabled(cx),
        "Show formatting as you type",
    )
    .hint("Bold, code and other formatting in the message box of voice channel chat.")
    .on_change(|on, _, cx| set(on, cx))
    .into_any_element()
}

/// Draws `field`'s text with its formatting from now on, and makes Enter add
/// a line inside a code block whose closing fence isn't typed yet (whether or
/// not formatting is shown). Mentions show as `names` has them; call
/// [`rename`] when names may have changed.
pub fn attach(field: &Entity<TextField>, names: Names, cx: &mut App) {
    cx.default_global::<Formatting>();
    let now = names.clone();
    field.update(cx, |field, cx| {
        field.set_newline_rule(markup::in_open_fence);
        let names = names.clone();
        cx.observe_global::<Formatting>(move |field, cx| draw(field, &names, cx))
            .detach();
        // It may hold text already, such as a draft.
        draw(field, &now, cx);
    });
    cx.subscribe(field, move |field, event, cx| {
        if matches!(event, FieldEvent::Changed) {
            field.update(cx, |field, cx| draw(field, &names, cx));
        }
    })
    .detach();
}

/// Shows the mentions in an attached field by the names they have now.
pub fn rename(field: &Entity<TextField>, names: &Names, cx: &mut App) {
    if field.read(cx).value().contains("<@") {
        field.update(cx, |field, cx| draw(field, names, cx));
    }
}

fn draw(field: &mut TextField, names: &Names, cx: &mut Context<TextField>) {
    let body = field.value();
    let mentions = mentions(body);
    let formatted = if enabled(cx) {
        styles(body)
    } else {
        Vec::new()
    };
    // Everyone and here read as they are typed.
    let tokens = (mentions.iter())
        .filter(|(_, piece)| matches!(piece, Piece::User(_) | Piece::Role(_)))
        .filter_map(|(range, piece)| {
            Some(Token {
                range: range.clone(),
                shown: names(piece, cx)?,
            })
        })
        .collect();
    let mentions = mentions.into_iter().map(|(range, _)| range);
    let styles = with_mentions(formatted, mentions);
    field.set_tokens(tokens, cx);
    field.set_styles(styles, cx);
}

/// The mentions in `body` as typed, and where: those the sent message
/// shows, so none in code.
fn mentions(body: &str) -> Vec<(Range<usize>, Piece)> {
    if !body.contains('@') {
        return Vec::new();
    }
    let from = body.len() - body.trim_start().len();
    let mut out = Vec::new();
    for (range, mark) in markup::marks(&body[from..]) {
        let (Mark::Text(style) | Mark::Quote(style)) = mark else {
            continue;
        };
        if style.code {
            continue;
        }
        let start = from + range.start;
        let found = lines::pieces_at(&body[start..from + range.end], &|_| false);
        out.extend(
            (found.into_iter())
                .filter(|(_, piece)| piece.mentions())
                .map(|(r, piece)| (start + r.start..start + r.end, piece)),
        );
    }
    out
}

/// `styles` with the mentions at `mentions` in their own look over them.
/// Both are in order.
fn with_mentions(
    styles: Vec<(Range<usize>, FieldStyle)>,
    mentions: impl Iterator<Item = Range<usize>>,
) -> Vec<(Range<usize>, FieldStyle)> {
    let mut mentions = mentions.peekable();
    let mut out = Vec::with_capacity(styles.len());
    for (mut range, style) in styles {
        while let Some(m) = mentions.next_if(|m| m.start < range.end) {
            if m.start >= range.start {
                if range.start < m.start {
                    out.push((range.start..m.start, style.clone()));
                }
                range.start = m.end;
                out.push((m, mention_look(style.clone())));
            } else {
                // Before this stretch: in plain text.
                out.push((m, mention_look(FieldStyle::default())));
            }
        }
        if !range.is_empty() {
            out.push((range, style));
        }
    }
    out.extend(mentions.map(|m| (m, mention_look(FieldStyle::default()))));
    out
}

/// As a mention in a message, in text of this look.
fn mention_look(over: FieldStyle) -> FieldStyle {
    FieldStyle {
        weight: over.weight.or(Some(FontWeight::SEMIBOLD)),
        colour: Some(theme::ACCENT_TEXT),
        background: Some(style::mention_tint()),
        ..over
    }
}

/// How each stretch of `body` that isn't plain text is drawn. Text too long
/// to send is drawn plain: every edit draws its whole line anew, and past
/// that length typing in densely formatted text would lag.
fn styles(body: &str) -> Vec<(Range<usize>, FieldStyle)> {
    if body.chars().count() > MAX_BODY {
        return Vec::new();
    }
    // Sending leaves out the spaces before the message.
    let from = body.len() - body.trim_start().len();
    let mut out = Vec::new();
    for (range, mark) in markup::marks(&body[from..]) {
        let range = from + range.start..from + range.end;
        match mark {
            Mark::Symbol(around) => out.push((
                range,
                FieldStyle {
                    colour: Some(theme::TEXT_3),
                    background: around.spoiler.map(|_| spoiler_tint()),
                    ..FieldStyle::default()
                },
            )),
            Mark::Text(style) if style == markup::Style::default() => {}
            Mark::Text(style) => out.push((range, look(style))),
            // As a sent quote's text.
            Mark::Quote(style) => out.push((
                range,
                FieldStyle {
                    colour: Some(theme::TEXT_2),
                    ..look(style)
                },
            )),
            Mark::Code(lang) => {
                for (part, colour) in code_colours(lang.as_deref(), &body[range.clone()]) {
                    out.push((
                        range.start + part.start..range.start + part.end,
                        FieldStyle {
                            font: Some(style::mono_font()),
                            colour: Some(colour),
                            background: Some(theme::RAISED),
                            ..FieldStyle::default()
                        },
                    ));
                }
            }
        }
    }
    out
}

/// A spoiler's faint ground, as one shown in the chat has.
fn spoiler_tint() -> Rgba {
    style::with_alpha(theme::TEXT_3, 0.15)
}

fn look(style: markup::Style) -> FieldStyle {
    FieldStyle {
        font: style.code.then(style::mono_font),
        weight: style.bold.then_some(FontWeight::BOLD),
        italic: style.italic,
        underline: style.underline,
        strikethrough: style.strike,
        colour: style.code.then_some(theme::TEXT_2),
        background: if style.code {
            Some(theme::RAISED)
        } else {
            style.spoiler.map(|_| spoiler_tint())
        },
    }
}

/// All of a code block's text, by the colour each stretch has in its
/// language: what the language says nothing of is the secondary text colour.
pub fn code_colours(lang: Option<&str>, code: &str) -> Vec<(Range<usize>, Rgba)> {
    let mut out = Vec::new();
    let mut at = 0;
    for (range, token) in lang.map_or_else(Vec::new, |lang| highlight(lang, code)) {
        if range.start > at {
            out.push((at..range.start, theme::TEXT_2));
        }
        at = range.end;
        out.push((range, colour(token)));
    }
    if at < code.len() || out.is_empty() {
        out.push((at..code.len(), theme::TEXT_2));
    }
    out
}

fn colour(token: Code) -> gpui::Rgba {
    match token {
        Code::Keyword => theme::SYNTAX_KEYWORD,
        Code::String => theme::SYNTAX_STRING,
        Code::Number => theme::SYNTAX_NUMBER,
        Code::Comment => theme::SYNTAX_COMMENT,
        Code::Name => theme::SYNTAX_NAME,
        Code::Type => theme::SYNTAX_TYPE,
        Code::Added => theme::SYNTAX_ADDED,
        Code::Removed => theme::SYNTAX_REMOVED,
        Code::Heading => theme::SYNTAX_HEADING,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Focusable as _, TestAppContext, VisualTestContext};

    /// The styled stretches of `body`, with what is typed there.
    fn styled(body: &str) -> Vec<(&str, FieldStyle)> {
        (styles(body).into_iter())
            .map(|(r, s)| (&body[r], s))
            .collect()
    }

    fn dim() -> FieldStyle {
        FieldStyle {
            colour: Some(theme::TEXT_3),
            ..FieldStyle::default()
        }
    }

    #[test]
    fn each_mark_has_its_look() {
        let none = FieldStyle::default();
        let bold = FieldStyle {
            weight: Some(FontWeight::BOLD),
            ..none.clone()
        };
        let italic = FieldStyle {
            italic: true,
            ..none.clone()
        };
        let mono = FieldStyle {
            font: Some(style::mono_font()),
            colour: Some(theme::TEXT_2),
            background: Some(theme::RAISED),
            ..none.clone()
        };
        for (body, marker, look) in [
            ("**b**", "**", bold.clone()),
            ("*b*", "*", italic.clone()),
            ("_b_", "_", italic),
            (
                "__b__",
                "__",
                FieldStyle {
                    underline: true,
                    ..none.clone()
                },
            ),
            (
                "~~b~~",
                "~~",
                FieldStyle {
                    strikethrough: true,
                    ..none.clone()
                },
            ),
            (
                "||b||",
                "||",
                FieldStyle {
                    background: Some(spoiler_tint()),
                    ..none.clone()
                },
            ),
            ("`b`", "`", mono.clone()),
            (
                "***b***",
                "***",
                FieldStyle {
                    italic: true,
                    ..bold.clone()
                },
            ),
        ] {
            let expected = vec![(marker, dim()), ("b", look), (marker, dim())];
            assert_eq!(styled(body), expected, "{body}");
        }
        assert_eq!(
            styled("> q **b**"),
            vec![
                ("> ", dim()),
                (
                    "q ",
                    FieldStyle {
                        colour: Some(theme::TEXT_2),
                        ..none
                    }
                ),
                ("**", dim()),
                (
                    "b",
                    FieldStyle {
                        colour: Some(theme::TEXT_2),
                        ..bold
                    }
                ),
                ("**", dim()),
            ]
        );
        assert_eq!(
            styled("```rust\nlet x```"),
            vec![
                ("```rust\n", dim()),
                (
                    "let",
                    FieldStyle {
                        colour: Some(theme::SYNTAX_KEYWORD),
                        ..mono.clone()
                    }
                ),
                (" x", mono),
                ("```", dim()),
            ]
        );
        assert_eq!(styled("\\*a"), vec![("\\", dim())]);
        // Sent without the spaces, this is a quote.
        assert_eq!(styled(" \n > q"), styled("> q"));
    }

    #[test]
    fn plain_open_and_very_long_text_has_no_styles() {
        for body in ["", "hello :smile: <@1>", "**open", "```rust\nlet x"] {
            assert!(styles(body).is_empty(), "{body:?}");
        }
        assert!(!styles(&"*é* ".repeat(MAX_BODY / 4)).is_empty());
        assert!(styles(&"*é* ".repeat(MAX_BODY / 4 + 1)).is_empty());
    }

    /// Ana is 1; nobody else is known.
    fn names() -> Names {
        Rc::new(|piece, _| {
            Some(match piece {
                Piece::User(1) => "@Ana Banana".into(),
                Piece::Role(id) => format!("@role {id}"),
                _ => "@unknown".into(),
            })
        })
    }

    fn shown(field: &Entity<TextField>, cx: &VisualTestContext) -> String {
        field.read_with(cx, |f, _| f.buffer().display())
    }

    /// What is drawn as a mention, as it is in the value.
    fn tinted(field: &Entity<TextField>, cx: &VisualTestContext) -> Vec<String> {
        field.read_with(cx, |f, _| {
            (f.styles().iter())
                .filter(|(_, s)| s.background == Some(style::mention_tint()))
                .map(|(r, _)| f.value()[r.clone()].to_owned())
                .collect()
        })
    }

    #[test]
    fn a_mention_keeps_the_formatting_around_it() {
        let drawn = |body: &str| -> Vec<(String, FieldStyle)> {
            let mentions = mentions(body).into_iter().map(|(r, _)| r);
            (with_mentions(styles(body), mentions).into_iter())
                .map(|(r, s)| (body[r].to_owned(), s))
                .collect()
        };
        let plain = mention_look(FieldStyle::default());
        let bold = FieldStyle {
            weight: Some(FontWeight::BOLD),
            ..FieldStyle::default()
        };
        assert_eq!(
            drawn(" <@1> **a <@2>b** @here"),
            vec![
                ("<@1>".to_owned(), plain.clone()),
                ("**".to_owned(), dim()),
                ("a ".to_owned(), bold.clone()),
                ("<@2>".to_owned(), mention_look(bold.clone())),
                ("b".to_owned(), bold),
                ("**".to_owned(), dim()),
                ("@here".to_owned(), plain),
            ]
        );
        assert!(mentions("`<@1>` @ana name@here.com\n```\n@everyone\n```").is_empty());
    }

    #[gpui::test]
    fn mentions_show_as_names_and_are_one_unit(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        cx.simulate_input("hi <@1>, <@&mods> `<@1>` @ana");
        assert_eq!(shown(&field, cx), "hi @Ana Banana, @role mods `<@1>` @ana");
        assert_eq!(tinted(&field, cx), ["<@1>", "<@&mods>"]);
        // The value, which is sent, is as it was typed.
        field.read_with(cx, |f, _| {
            assert_eq!(f.value(), "hi <@1>, <@&mods> `<@1>` @ana");
        });
        cx.simulate_keystrokes("ctrl-home right right right right");
        field.read_with(cx, |f, _| assert_eq!(f.buffer().selected, 7..7));
        cx.simulate_keystrokes("backspace");
        assert_eq!(shown(&field, cx), "hi , @role mods `<@1>` @ana");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(tinted(&field, cx), ["<@1>", "<@&mods>"]);
        cx.simulate_keystrokes("ctrl-home right right right delete");
        assert_eq!(shown(&field, cx), "hi , @role mods `<@1>` @ana");
        // A typed name deletes a letter at a time.
        cx.simulate_keystrokes("ctrl-end backspace");
        assert_eq!(shown(&field, cx), "hi , @role mods `<@1>` @an");
    }

    #[gpui::test]
    fn mentions_show_as_names_with_formatting_off(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        cx.update(|_, cx| set(false, cx));
        cx.simulate_input("**<@1>**");
        assert_eq!(shown(&field, cx), "**@Ana Banana**");
        assert_eq!(tinted(&field, cx), ["<@1>"]);
        assert!(bold_in(&field, cx).iter().all(|b| b == "<@1>"));
    }

    /// A formatted field with the keyboard.
    fn open(cx: &mut TestAppContext) -> (Entity<TextField>, &mut VisualTestContext) {
        cx.update(crate::ui::init);
        let (field, cx) = cx.add_window_view(|_, cx| {
            let field = TextField::new(cx).multiline(theme::sp(200.));
            let this = cx.entity();
            cx.defer(move |cx| attach(&this, names(), cx));
            field
        });
        cx.update(|window, cx| window.focus(&field.focus_handle(cx), cx));
        cx.run_until_parked();
        (field, cx)
    }

    fn bold_in(field: &Entity<TextField>, cx: &VisualTestContext) -> Vec<String> {
        field.read_with(cx, |f, _| {
            (f.styles().iter())
                .filter(|(_, s)| s.weight.is_some())
                .map(|(r, _)| f.value()[r.clone()].to_owned())
                .collect()
        })
    }

    #[gpui::test]
    fn typing_and_selecting_in_formatted_text_edits_it_as_typed(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        cx.simulate_input("é **bold");
        assert!(bold_in(&field, cx).is_empty());
        cx.simulate_input("**");
        assert_eq!(bold_in(&field, cx), ["bold"]);
        field.read_with(cx, |f, _| {
            assert_eq!(f.value(), "é **bold**");
            assert_eq!(f.buffer().selected, 10..10);
        });
        // Into the middle of the bold word.
        cx.simulate_keystrokes("left left left left");
        cx.simulate_input("XY");
        assert_eq!(bold_in(&field, cx), ["boXYld"]);
        field.read_with(cx, |f, _| assert_eq!(f.buffer().selected, 8..8));
        // Across a marker, then over it.
        cx.simulate_keystrokes("shift-right shift-right shift-right");
        field.read_with(cx, |f, _| assert_eq!(f.buffer().selected, 8..11));
        cx.simulate_input("!");
        field.read_with(cx, |f, _| assert_eq!(f.value(), "é **boXY!*"));
        assert!(bold_in(&field, cx).is_empty());
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(bold_in(&field, cx), ["boXYld"]);
    }

    #[gpui::test]
    fn an_input_method_composes_inside_formatted_text(cx: &mut TestAppContext) {
        use gpui::EntityInputHandler as _;
        let (field, cx) = open(cx);
        cx.simulate_input("**ab**");
        cx.simulate_keystrokes("left left left");
        cx.update(|window, cx| {
            field.update(cx, |f, cx| {
                f.replace_and_mark_text_in_range(None, "にほ", Some(1..1), window, cx)
            })
        });
        cx.run_until_parked();
        assert_eq!(bold_in(&field, cx), ["aにほb"]);
        cx.update(|window, cx| {
            field.update(cx, |f, cx| {
                assert_eq!(f.marked_text_range(window, cx), Some(3..5));
                assert_eq!(f.buffer().selected, 4..4);
            });
        });
        // Enter is the input method's while it composes.
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            field.update(cx, |f, cx| {
                f.replace_text_in_range(None, "日本", window, cx)
            })
        });
        cx.run_until_parked();
        assert_eq!(bold_in(&field, cx), ["a日本b"]);
        field.read_with(cx, |f, _| {
            assert_eq!(f.value(), "**a日本b**");
            assert_eq!(f.buffer().selected, 5..5);
            assert!(!f.buffer().composing());
        });
    }

    #[gpui::test]
    fn the_switch_applies_at_once(cx: &mut TestAppContext) {
        let (field, cx) = open(cx);
        cx.simulate_input("**bold**");
        cx.update(|_, cx| set(false, cx));
        cx.run_until_parked();
        field.read_with(cx, |f, _| assert!(f.styles().is_empty()));
        cx.simulate_input(" **more**");
        field.read_with(cx, |f, _| assert!(f.styles().is_empty()));
        cx.update(|_, cx| set(true, cx));
        cx.run_until_parked();
        assert_eq!(bold_in(&field, cx), ["bold", "more"]);
    }
}
