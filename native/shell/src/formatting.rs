//! Formatting drawn in the message box as it is typed, for voice channel
//! chat (docs/user/text-formatting.md): bold in bold, code in its colours,
//! the marks themselves dimmed. Only how the box draws its text changes,
//! never the text. What is formatted comes from [`markup::marks`], the pass
//! the sent message is read with.
//!
//! [`attach`] gives a field all of it, following the one switch, Show
//! formatting as you type. Direct messages have no formatting: never attach
//! their fields.
use crate::{
    screens::voice::style,
    theme,
    ui::{FieldEvent, FieldStyle, Switch, TextField, Toast, toast},
};
use gpui::{AnyElement, App, Context, Entity, FontWeight, Global, IntoElement, Rgba};
use invid_core::{
    migration::NativeProfile,
    text::{
        MAX_BODY,
        highlight::{Token, highlight},
        markup::{self, Mark},
    },
};
use std::{ops::Range, sync::Arc};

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
/// not formatting is shown).
pub fn attach(field: &Entity<TextField>, cx: &mut App) {
    cx.default_global::<Formatting>();
    field.update(cx, |field, cx| {
        field.set_newline_rule(markup::in_open_fence);
        cx.observe_global::<Formatting>(draw).detach();
        // It may hold text already, such as a draft.
        draw(field, cx);
    });
    cx.subscribe(field, |field, event, cx| {
        if matches!(event, FieldEvent::Changed) {
            field.update(cx, draw);
        }
    })
    .detach();
}

fn draw(field: &mut TextField, cx: &mut Context<TextField>) {
    let styles = if enabled(cx) {
        styles(field.value())
    } else {
        Vec::new()
    };
    field.set_styles(styles, cx);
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

fn colour(token: Token) -> gpui::Rgba {
    match token {
        Token::Keyword => theme::SYNTAX_KEYWORD,
        Token::String => theme::SYNTAX_STRING,
        Token::Number => theme::SYNTAX_NUMBER,
        Token::Comment => theme::SYNTAX_COMMENT,
        Token::Name => theme::SYNTAX_NAME,
        Token::Type => theme::SYNTAX_TYPE,
        Token::Added => theme::SYNTAX_ADDED,
        Token::Removed => theme::SYNTAX_REMOVED,
        Token::Heading => theme::SYNTAX_HEADING,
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

    /// A formatted field with the keyboard.
    fn open(cx: &mut TestAppContext) -> (Entity<TextField>, &mut VisualTestContext) {
        cx.update(crate::ui::init);
        let (field, cx) = cx.add_window_view(|_, cx| {
            let field = TextField::new(cx).multiline(theme::sp(200.));
            let this = cx.entity();
            cx.defer(move |cx| attach(&this, cx));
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
