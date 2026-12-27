//! A code block in a message: its text in the colours of its language,
//! selectable like any other, with a button that copies all of it.
use super::style;
use crate::{
    theme,
    ui::{CopyButton, Selection, focus, selectable},
};
use gpui::{
    App, IntoElement, RenderOnce, SharedString, StyledText, TextRun, Window, div, prelude::*,
};
use invid_core::text::highlight::{Token, highlight};

/// A code block, `key` being its place in `selection`.
#[derive(IntoElement)]
pub(super) struct CodeBlock {
    pub key: u64,
    /// The word after its opening fence.
    pub lang: Option<String>,
    pub text: String,
    pub selection: Selection,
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

/// The runs that draw all of `code`: its coloured stretches, and what is
/// between them in the secondary text colour.
fn runs(lang: Option<&str>, code: &str) -> Vec<TextRun> {
    let run = |len: usize, colour: gpui::Rgba| TextRun {
        len,
        font: style::mono_font(),
        color: theme::colour(colour),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let mut out = Vec::new();
    let mut at = 0;
    for (range, token) in lang.map_or_else(Vec::new, |lang| highlight(lang, code)) {
        if range.start > at {
            out.push(run(range.start - at, theme::TEXT_2));
        }
        out.push(run(range.len(), colour(token)));
        at = range.end;
    }
    if at < code.len() || out.is_empty() {
        out.push(run(code.len() - at, theme::TEXT_2));
    }
    out
}

impl RenderOnce for CodeBlock {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = ("vcode-copy", self.key);
        let handle = focus::handle(id, window, cx);
        let focused = focus::visible(&handle, window);
        let group = SharedString::from(format!("vcode-{}", self.key));
        let styled =
            StyledText::new(self.text.clone()).with_runs(runs(self.lang.as_deref(), &self.text));
        let layout = styled.layout().clone();
        div()
            .group(group.clone())
            .relative()
            .my(theme::sp(2.))
            .pl(theme::sp(10.))
            // The button's room, so that it never lies over the code.
            .pr(theme::sp(34.))
            .py(theme::sp(6.))
            .rounded(theme::RADIUS_CONTROL)
            .border_1()
            .border_color(theme::BORDER)
            .bg(theme::SURFACE)
            .text_size(theme::sp(13.))
            .line_height(theme::sp(19.))
            .child(selectable(
                self.key,
                layout,
                styled,
                self.text.clone(),
                Vec::new(),
                &self.selection,
            ))
            .child(
                div()
                    .debug_selector(move || {
                        if focused {
                            "vcode-copy-focused"
                        } else {
                            "vcode-copy"
                        }
                        .into()
                    })
                    .absolute()
                    .top(theme::sp(2.))
                    .right(theme::sp(2.))
                    // Clear, not gone: Tab reaches it while it can't be seen.
                    .opacity(if focused { 1. } else { 0. })
                    .group_hover(group, |s| s.opacity(1.))
                    .child(CopyButton::new(id, "Copy code", self.text).track_focus(&handle)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_cover_all_of_the_code() {
        for (lang, code, count) in [
            (None, "let x = 1;", 1),
            (Some("nope"), "let x = 1;", 1),
            (Some("rust"), "let x = 1;", 4),
            (Some("rust"), "x // é", 2),
            (Some("diff"), "+a\n-b", 3),
        ] {
            let runs = runs(lang, code);
            assert_eq!(runs.len(), count, "{code}");
            assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), code.len());
        }
    }
}
