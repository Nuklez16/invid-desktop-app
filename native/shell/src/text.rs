//! The open text channel: its decrypted messages and a box to send one.
//! Encryption happens in the core; this view only shows what it reports.
use super::ServerList;
use crate::prompt::{Prompt, Step};
use gpui::{
    Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, rgb, uniform_list,
};
use invid_core::{
    text::{Content, Message},
    voice::Command,
};

pub struct Panel {
    pub channel: String,
    pub name: String,
    pub draft: Prompt,
    scroll: gpui::UniformListScrollHandle,
    /// How many messages were shown, to follow new ones to the bottom.
    shown: usize,
}

/// One message as a line of text.
pub fn line(m: &Message) -> String {
    let body = match &m.content {
        Content::Text {
            body,
            verified,
            attachments,
        } => {
            let mut text = body.replace(['\n', '\r'], " ");
            if *attachments > 0 {
                text.push_str(&format!(" · {attachments} attachment(s) not shown"));
            }
            if !verified {
                text.push_str(" · sender's device not verified");
            }
            text
        }
        Content::Waiting => "Waiting for a member to share the keys".into(),
        Content::Unreadable => "This message couldn't be opened".into(),
        Content::Unencrypted(body) => {
            format!("{} · not encrypted", body.replace(['\n', '\r'], " "))
        }
        Content::Deleted => "Message deleted".into(),
    };
    let edited = if m.edited { " · edited" } else { "" };
    format!("{}: {body}{edited}", m.author)
}

impl ServerList {
    pub(super) fn open_text(&mut self, channel: String, name: String, cx: &mut Context<Self>) {
        if self.text.as_ref().is_some_and(|t| t.channel == channel) {
            return;
        }
        self.text = Some(Panel {
            channel: channel.clone(),
            name,
            draft: Prompt::new(Step::Message),
            scroll: gpui::UniformListScrollHandle::new(),
            shown: 0,
        });
        self.say(Command::OpenText(channel), cx);
    }

    fn send_text(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.text else { return };
        if panel.draft.composing() || panel.draft.value.trim().is_empty() || self.text_view.sending
        {
            return;
        }
        let body = panel.draft.value.to_string();
        let channel = panel.channel.clone();
        panel.draft = Prompt::new(Step::Message);
        self.say(Command::SendText { channel, body }, cx);
    }

    /// Keys for the message box. Returns whether the key was taken.
    pub(super) fn text_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(panel) = &mut self.text else {
            return false;
        };
        if panel.draft.composing() {
            return true;
        }
        let key = &event.keystroke;
        match key.key.as_str() {
            "enter" if !event.is_held && !key.modifiers.control => self.send_text(cx),
            "backspace" => panel.draft.backspace(),
            "escape" => self.text = None,
            "a" if key.modifiers.control => panel.draft.select_all(),
            "v" if key.modifiers.control => {
                if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    panel
                        .draft
                        .edit(None, &value.replace(['\n', '\r'], " "), false, None);
                }
            }
            // Other shortcuts (mute, deafen) still apply; typing arrives as input.
            _ => return !key.modifiers.control,
        }
        cx.notify();
        true
    }

    /// The panel, when a text channel is open.
    pub(super) fn text_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let panel = self.text.as_mut()?;
        let view = &self.text_view;
        let current = view.channel.as_deref() == Some(panel.channel.as_str());
        let count = if current { view.messages.len() } else { 0 };
        if count != panel.shown && count > 0 {
            panel
                .scroll
                .scroll_to_item(count - 1, gpui::ScrollStrategy::Bottom);
        }
        panel.shown = count;
        let mut state = vec!["End-to-end encrypted"];
        if current && view.loading {
            state.push("loading history…");
        }
        if current && view.sending {
            state.push("sending…");
        }
        if current && view.operator_reads {
            state.push("history on this server can be read by its operator");
        }
        let notice = view.notice.clone().filter(|_| current);
        let handle = cx.entity();
        let focus = self.focus.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .flex_1()
                .child(div().text_sm().text_color(rgb(0xc3c3cb)).child(format!(
                    "# {} · {} · Esc closes",
                    panel.name,
                    state.join(" · ")
                )))
                .when_some(notice, |p, notice| p.child(div().text_sm().child(notice)))
                .child(
                    uniform_list(
                        "text-messages",
                        count,
                        cx.processor(|view, range: std::ops::Range<usize>, _, _| {
                            let messages = view.text_view.messages.clone();
                            range
                                .filter_map(|i| messages.get(i))
                                .map(|m| {
                                    div()
                                        .h_8()
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(rgb(match m.content {
                                            Content::Text { .. } => 0xf4f4f5,
                                            _ => 0xc3c3cb,
                                        }))
                                        .child(line(m))
                                })
                                .collect()
                        }),
                    )
                    .track_scroll(&panel.scroll)
                    .flex_1(),
                )
                .child(
                    div()
                        .relative()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .border_2()
                        .border_color(rgb(0x9bbafa))
                        .p_2()
                        .child(format!("{}│", panel.draft.display()))
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |bounds, _, w: &mut Window, cx| {
                                    w.handle_input(
                                        &focus,
                                        gpui::ElementInputHandler::new(bounds, handle),
                                        cx,
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        ),
                )
                .child(
                    div()
                        .id("send-text")
                        .cursor_pointer()
                        .text_sm()
                        .on_click(cx.listener(|v, _, _, cx| v.send_text(cx)))
                        .child("Send · Enter"),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lines_say_what_could_not_be_read() {
        let mut m = Message {
            id: 1,
            author: "sam".into(),
            author_id: 2,
            created_at: 0,
            edited: false,
            content: Content::Text {
                body: "hi\nthere".into(),
                verified: true,
                attachments: 0,
            },
        };
        assert_eq!(line(&m), "sam: hi there");
        m.content = Content::Text {
            body: "x".into(),
            verified: false,
            attachments: 1,
        };
        assert_eq!(
            line(&m),
            "sam: x · 1 attachment(s) not shown · sender's device not verified"
        );
        m.content = Content::Waiting;
        m.edited = true;
        assert_eq!(
            line(&m),
            "sam: Waiting for a member to share the keys · edited"
        );
    }
}
