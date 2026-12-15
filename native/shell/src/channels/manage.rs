use super::{Channel, Command, Row, ServerList};
use crate::prompt::{Prompt, Step};
use gpui::{Context, Div, IntoElement, ParentElement, Styled, Window, div, prelude::*, rgb};
use invid_core::sidebar::{CATEGORY_ICONS, Change, ChannelEdit, Kind, TextField};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub(super) enum TextAction {
    NewChannel(Kind, Option<String>),
    NewCategory,
    RenameCategory(String),
    EditChannel(String, TextField),
}

impl TextAction {
    fn field(&self) -> TextField {
        match self {
            Self::EditChannel(_, field) => *field,
            _ => TextField::Name,
        }
    }

    fn label(&self) -> &'static str {
        match self {
            Self::NewChannel(Kind::Voice, _) => "New voice channel",
            Self::NewChannel(Kind::Text, _) => "New text channel",
            Self::NewCategory => "New category",
            Self::RenameCategory(_) => "Rename category",
            Self::EditChannel(_, TextField::Name) => "Rename channel",
            Self::EditChannel(_, TextField::Topic) => "Edit topic",
            Self::EditChannel(_, TextField::Description) => "Edit description",
        }
    }

    fn change(&self, text: &str) -> Result<Change, &'static str> {
        let text = self.field().clean(text)?.to_owned();
        Ok(match self {
            Self::NewChannel(kind, category) => Change::CreateChannel {
                name: text,
                kind: *kind,
                category: category.clone(),
            },
            Self::NewCategory => Change::CreateCategory { name: text },
            Self::RenameCategory(id) => Change::RenameCategory {
                id: id.clone(),
                name: text,
            },
            Self::EditChannel(id, field) => Change::EditChannel {
                id: id.clone(),
                edit: ChannelEdit::Text(*field, text),
            },
        })
    }
}

pub(super) enum Mode {
    Text(TextAction, Prompt),
    Category {
        channel: String,
        current: Option<String>,
    },
    Icon {
        category: String,
        current: String,
    },
}

pub(crate) struct Form {
    generation: u64,
    rows: Arc<Vec<Row>>,
    mode: Mode,
    pending: Option<u64>,
    error: Option<&'static str>,
}

impl Form {
    pub(crate) fn editor(&self) -> Option<&Prompt> {
        match &self.mode {
            Mode::Text(_, prompt) => Some(prompt),
            _ => None,
        }
    }

    pub(crate) fn editor_mut(&mut self) -> Option<&mut Prompt> {
        match &mut self.mode {
            Mode::Text(_, prompt) if self.pending.is_none() => Some(prompt),
            _ => None,
        }
    }
}

fn button(
    label: impl Into<gpui::SharedString>,
    action: impl Fn(&mut ServerList, &mut Context<ServerList>) + 'static,
    cx: &mut Context<ServerList>,
) -> gpui::Stateful<Div> {
    let label = label.into();
    div()
        .id(label.clone())
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .bg(rgb(0x24242a))
        .hover(|style| style.bg(rgb(0x303036)))
        .child(label)
        .on_click(cx.listener(move |view, _, _, cx| action(view, cx)))
}

impl ServerList {
    fn open_channel_form(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if !self.people.can_manage_channels()
            || self.people.channel_form.is_some()
            || self.people.ask.is_some()
        {
            return;
        }
        self.channel_menu = None;
        self.people.close_member_action();
        self.people.channel_form = Some(Form {
            generation: self.generation,
            rows: self.channels.clone(),
            mode,
            pending: None,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn channel_text_form(
        &mut self,
        action: TextAction,
        initial: &str,
        cx: &mut Context<Self>,
    ) {
        let step = if action.field() == TextField::Description {
            Step::Inbox
        } else {
            Step::Ask(action.label())
        };
        let mut prompt = Prompt::new(step);
        prompt.edit(None, initial, false, None);
        prompt.select_all();
        self.open_channel_form(Mode::Text(action, prompt), cx);
    }

    pub(super) fn channel_mode(&mut self, target: &Channel, mode: Mode, cx: &mut Context<Self>) {
        if Arc::ptr_eq(&target.rows, &self.channels) {
            self.open_channel_form(mode, cx);
        } else {
            self.channel_menu = None;
            self.status = "The channel list changed. Open the menu again.".into();
            cx.notify();
        }
    }

    fn sync_channel_form(&mut self) {
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        if form.generation != self.generation {
            self.people.channel_form = None;
            return;
        }
        if let Some(reply) = &self.voice.channel_change
            && form.pending == Some(reply.ticket)
        {
            if let Some(error) = reply.error {
                form.pending = None;
                form.error = Some(error);
            } else {
                self.people.channel_form = None;
            }
        }
    }

    fn send_channel_change(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        if form.pending.is_some() {
            return;
        }
        if !self.people.can_manage_channels() || !self.connected {
            if let Some(form) = &mut self.people.channel_form {
                form.error = Some("Channel management is unavailable.");
            }
            cx.notify();
            return;
        }
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        let ticket = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        let command = Command::ManageChannels {
            snapshot: form.rows.clone(),
            ticket,
            change,
        };
        if self
            .remote
            .as_ref()
            .is_some_and(|remote| remote.try_voice(command))
        {
            form.pending = Some(ticket);
            form.error = None;
            let timer = cx.background_executor().timer(Duration::from_secs(12));
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| {
                    view.sync_channel_form();
                    if let Some(form) = &mut view.people.channel_form
                        && form.pending == Some(ticket)
                    {
                        form.pending = None;
                        form.error = Some("The server did not confirm the change. Check the channel list before retrying.");
                        cx.notify();
                    }
                });
            }).detach();
        } else {
            form.error = Some("Connection unavailable. Try again shortly.");
        }
        cx.notify();
    }

    fn submit_channel_text(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        let Mode::Text(action, prompt) = &form.mode else {
            return;
        };
        if prompt.composing() {
            return;
        }
        match action.change(&prompt.value) {
            Ok(change) => self.send_channel_change(change, cx),
            Err(error) => {
                form.error = Some(error);
                cx.notify();
            }
        }
    }

    pub(crate) fn channel_form_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sync_channel_form();
        let Some(form) = &mut self.people.channel_form else {
            return false;
        };
        let key = &event.keystroke;
        if key.key == "escape" && form.editor().is_none_or(|prompt| !prompt.composing()) {
            self.people.channel_form = None;
        } else if let Some(prompt) = form.editor_mut().filter(|prompt| !prompt.composing()) {
            let multiline = matches!(prompt.step, Step::Inbox);
            match key.key.as_str() {
                "backspace" => prompt.backspace(),
                "a" if key.modifiers.control => prompt.select_all(),
                "v" if key.modifiers.control => {
                    if let Some(value) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let value = value
                            .replace("\r\n", "\n")
                            .replace('\r', "\n")
                            .replace('\t', " ");
                        let value = if multiline {
                            value
                        } else {
                            value.replace('\n', " ")
                        };
                        prompt.edit(None, &value, false, None);
                    }
                }
                "enter" if multiline && key.modifiers.shift => prompt.edit(None, "\n", false, None),
                "enter" if !event.is_held => self.submit_channel_text(cx),
                _ => {}
            }
        }
        cx.notify();
        true
    }

    pub(crate) fn channel_management(
        &mut self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        self.sync_channel_form();
        let Some(form) = &self.people.channel_form else {
            return div().flex().flex_wrap().gap_2().text_sm().when(
                self.people.can_manage_channels() && self.channel_menu.is_none(),
                |d| {
                    d.child(button(
                        "New voice channel",
                        |v, cx| {
                            v.channel_text_form(TextAction::NewChannel(Kind::Voice, None), "", cx)
                        },
                        cx,
                    ))
                    .child(button(
                        "New text channel",
                        |v, cx| {
                            v.channel_text_form(TextAction::NewChannel(Kind::Text, None), "", cx)
                        },
                        cx,
                    ))
                    .child(button(
                        "New category",
                        |v, cx| v.channel_text_form(TextAction::NewCategory, "", cx),
                        cx,
                    ))
                },
            );
        };
        let waiting = form.pending.is_some();
        let body = match &form.mode {
            Mode::Text(action, prompt) => {
                let handle = cx.entity();
                let focus = self.focus.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(action.label())
                    .child(
                        div()
                            .relative()
                            .p_2()
                            .border_1()
                            .border_color(rgb(0x9bbafa))
                            .overflow_hidden()
                            .child(format!("{}│", prompt.display()))
                            .when(!waiting, |d| {
                                d.child(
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
                                )
                            }),
                    )
                    .when(!waiting, |d| {
                        d.child(button(
                            "Save · Enter",
                            |v, cx| v.submit_channel_text(cx),
                            cx,
                        ))
                    })
            }
            Mode::Category { channel, current } => {
                let channel = channel.clone();
                let group = current.clone();
                let listed = self
                    .channels
                    .iter()
                    .filter_map(|row| match row {
                        Row::Category { id, name, .. } => Some((id.clone(), name.clone())),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let choices = std::iter::once((None, "No category".to_owned()))
                    .chain(listed.into_iter().map(|(id, name)| (Some(id), name)));
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Move channel to category")
                    .when(!waiting, |d| {
                        d.child(
                            div()
                                .id("move-channel-categories")
                                .max_h(gpui::px(112.))
                                .overflow_y_scroll()
                                .children(choices.filter(|(id, _)| id != &group).map(
                                    |(id, label)| {
                                        let channel = channel.clone();
                                        let key = id.clone().unwrap_or_default();
                                        button(
                                            label,
                                            move |v, cx| {
                                                v.send_channel_change(
                                                    Change::EditChannel {
                                                        id: channel.clone(),
                                                        edit: ChannelEdit::Category(id.clone()),
                                                    },
                                                    cx,
                                                )
                                            },
                                            cx,
                                        )
                                        .id(format!("move-channel-to-{key}"))
                                    },
                                )),
                        )
                    })
            }
            Mode::Icon { category, current } => {
                let category = category.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Category icon")
                    .when(!waiting, |d| {
                        d.child(div().flex().flex_wrap().gap_1().children(
                            CATEGORY_ICONS.iter().map(|&(icon, label)| {
                                let category = category.clone();
                                let label = if icon == current {
                                    format!("✓ {label}")
                                } else {
                                    label.to_owned()
                                };
                                button(
                                    label,
                                    move |v, cx| {
                                        v.send_channel_change(
                                            Change::CategoryIcon {
                                                id: category.clone(),
                                                icon: icon.to_owned(),
                                            },
                                            cx,
                                        )
                                    },
                                    cx,
                                )
                            }),
                        ))
                    })
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .text_sm()
            .p_2()
            .bg(rgb(0x1a1a1e))
            .child(body)
            .when(waiting, |d| d.child("Waiting for the server…"))
            .when_some(form.error, |d, error| {
                d.child(div().text_color(rgb(0xff8a8a)).child(error))
            })
            .child(button(
                "Close · Esc",
                |v, cx| {
                    v.people.channel_form = None;
                    cx.notify();
                },
                cx,
            ))
    }
}
