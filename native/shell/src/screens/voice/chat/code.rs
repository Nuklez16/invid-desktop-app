//! A code block in a message: its text in the colours of its language,
//! selectable like any other, with a button that copies all of it.
use super::style;
use crate::{
    formatting::code_colours,
    theme,
    ui::{CopyButton, Selection, focus, selectable},
};
use gpui::{
    App, IntoElement, RenderOnce, SharedString, StyledText, TextRun, Window, div, prelude::*,
};

/// A code block, `key` being its place in `selection`.
#[derive(IntoElement)]
pub(super) struct CodeBlock {
    pub key: u64,
    /// The word after its opening fence.
    pub lang: Option<String>,
    pub text: String,
    pub selection: Selection,
}

/// The runs that draw all of `code` in its colours.
fn runs(lang: Option<&str>, code: &str) -> Vec<TextRun> {
    code_colours(lang, code)
        .into_iter()
        .map(|(range, colour)| TextRun {
            len: range.len(),
            font: style::mono_font(),
            color: theme::colour(colour),
            background_color: None,
            underline: None,
            strikethrough: None,
        })
        .collect()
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
