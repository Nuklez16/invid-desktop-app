use super::{Channel, Command, Row, ServerList};
use crate::focus::KeyboardButton as _;
use crate::prompt::{Prompt, Step};
use gpui::{Context, Div, IntoElement, ParentElement, Styled, Window, div, prelude::*, rgb};
use invid_core::sidebar::{
    CATEGORY_ICONS, CHANNEL_PERMISSIONS, Change, ChannelEdit, ChannelFile, ChannelFiles,
    FileTransfer, Kind, NumberField, Override, TextField,
};
use std::{
    collections::HashMap,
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
    Number(String, NumberField),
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
            Self::Number(_, field) => field.label(),
        }
    }

    fn change(&self, text: &str) -> Result<Change, &'static str> {
        if let Self::Number(id, field) = self {
            let value = text.trim().parse().map_err(|_| "Enter a whole number.")?;
            return Ok(Change::EditChannel {
                id: id.clone(),
                edit: ChannelEdit::Number(*field, value),
            });
        }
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
            Self::Number(..) => unreachable!(),
        })
    }
}

pub(super) enum Mode {
    Confirm {
        heading: String,
        body: &'static str,
        label: &'static str,
        change: Change,
    },
    Permissions {
        channel: String,
        voice: bool,
        draft: Override,
    },
    Files {
        channel: String,
        listed: Option<ChannelFiles>,
        delete: Option<(String, String)>,
    },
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
    identity: Arc<()>,
    transferring: bool,
    transfer_status: Option<String>,
    file_names: HashMap<String, String>,
    file_names_ticket: Option<u64>,
    rows: Arc<Vec<Row>>,
    mode: Mode,
    pending: Option<(u64, Change)>,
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
        .child(label.clone())
        .keyboard_button()
        .aria_label(label)
        .on_click(cx.listener(move |view, _, _, cx| action(view, cx)))
}

impl ServerList {
    fn open_channel_form(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if (!matches!(mode, Mode::Files { .. }) && !self.people.can_manage_channels())
            || self.people.channel_form.is_some()
            || self.people.ask.is_some()
        {
            return;
        }
        self.channel_menu = None;
        self.people.close_member_action();
        self.people.channel_form = Some(Form {
            generation: self.generation,
            identity: Arc::new(()),
            transferring: false,
            transfer_status: None,
            file_names: HashMap::new(),
            file_names_ticket: None,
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

    fn sync_channel_form(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        if form.generation != self.generation {
            self.people.channel_form = None;
            return;
        }
        if let Mode::Files { channel, .. } = &form.mode
            && !self.channels.iter().any(|row| {
                matches!(row,
                Row::Voice { id, .. } | Row::Text { id, .. } if id == channel)
            })
        {
            self.people.channel_form = None;
            return;
        }
        if let Some(reply) = &self.voice.channel_change
            && form
                .pending
                .as_ref()
                .is_some_and(|(ticket, _)| *ticket == reply.ticket)
            && let Some((_, change)) = form.pending.take()
        {
            if let Some(error) = reply.error {
                form.error = Some(error);
            } else if let Mode::Files { listed, delete, .. } = &mut form.mode {
                match change {
                    Change::ListFiles { channel } => {
                        *listed = reply.files.clone();
                        if let Some(files) = listed {
                            let encrypted = files
                                .files
                                .iter()
                                .filter(|f| !f.meta.is_null())
                                .cloned()
                                .collect::<Vec<_>>();
                            if !encrypted.is_empty() {
                                let (command, answer) = Command::file_names(channel, encrypted);
                                if self
                                    .remote
                                    .as_ref()
                                    .is_some_and(|remote| remote.try_voice(command))
                                {
                                    let ticket = reply.ticket;
                                    let identity = form.identity.clone();
                                    form.file_names_ticket = Some(ticket);
                                    cx.spawn(async move |this, cx| {
                                        let Ok(names) = answer.await else {
                                            return;
                                        };
                                        let _ = this.update(cx, |v, cx| {
                                            if let Some(form) = &mut v.people.channel_form
                                                && Arc::ptr_eq(&identity, &form.identity)
                                                && form.file_names_ticket == Some(ticket)
                                            {
                                                form.file_names.extend(names);
                                                cx.notify();
                                            }
                                        });
                                    })
                                    .detach();
                                }
                            }
                        }
                    }

                    Change::DeleteFile { file, .. } => {
                        if let Some(listed) = listed {
                            listed.files.retain(|row| row.id != file);
                        }
                        *delete = None;
                    }
                    _ => {}
                }
            } else {
                self.people.channel_form = None;
            }
        }
    }

    pub(super) fn channel_files(&mut self, target: &Channel, cx: &mut Context<Self>) {
        let channel = target.id.clone();
        self.channel_mode(
            target,
            Mode::Files {
                channel: channel.clone(),
                listed: None,
                delete: None,
            },
            cx,
        );
        if let Some(Form {
            mode: Mode::Files { channel: open, .. },
            ..
        }) = &self.people.channel_form
            && open == &channel
        {
            self.send_channel_change(Change::ListFiles { channel }, cx);
        }
    }

    fn pick_permission_role(&mut self, target: &str, cx: &mut Context<Self>) {
        let Some(Form {
            rows,
            mode: Mode::Permissions { channel, draft, .. },
            ..
        }) = &mut self.people.channel_form
        else {
            return;
        };
        *draft = rows
            .iter()
            .find_map(|row| match row {
                Row::Voice { id, details, .. } | Row::Text { id, details, .. } if id == channel => {
                    details
                        .overrides
                        .iter()
                        .find(|entry| entry.target == target)
                        .cloned()
                }
                _ => None,
            })
            .unwrap_or_else(|| Override {
                target: target.to_owned(),
                ..Override::default()
            });
        cx.notify();
    }

    fn set_permission(&mut self, key: &str, allow: Option<bool>, cx: &mut Context<Self>) {
        let Some(Form {
            mode: Mode::Permissions { draft, .. },
            ..
        }) = &mut self.people.channel_form
        else {
            return;
        };
        draft.allow.retain(|item| item != key);
        draft.deny.retain(|item| item != key);
        match allow {
            Some(true) => draft.allow.push(key.into()),
            Some(false) => draft.deny.push(key.into()),
            None => {}
        }
        cx.notify();
    }

    fn send_channel_change(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        if form.pending.is_some() {
            return;
        }
        if (change.requires_channel_manager() && !self.people.can_manage_channels())
            || !self.connected
        {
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
            snapshot: if change.requires_channel_manager() {
                form.rows.clone()
            } else {
                self.channels.clone()
            },
            ticket,
            change: change.clone(),
        };
        if self
            .remote
            .as_ref()
            .is_some_and(|remote| remote.try_voice(command))
        {
            form.pending = Some((ticket, change));
            form.error = None;
            let timer = cx.background_executor().timer(Duration::from_secs(12));
            cx.spawn(async move |this, cx| {
                timer.await;
                let _ = this.update(cx, |view, cx| {
                    view.sync_channel_form(cx);
                    if let Some(form) = &mut view.people.channel_form
                        && form.pending.as_ref().is_some_and(|(pending, _)| *pending == ticket)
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
        self.sync_channel_form(cx);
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
        self.sync_channel_form(cx);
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
            Mode::Confirm {
                heading,
                body,
                label,
                change,
            } => {
                let change = change.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading.clone())
                    .child(*body)
                    .when(!waiting, |d| {
                        d.child(button(
                            *label,
                            move |v, cx| v.send_channel_change(change.clone(), cx),
                            cx,
                        ))
                    })
            }
            Mode::Permissions {
                channel,
                voice,
                draft,
            } => {
                let standing = self.people.standing();
                let mut roles = standing
                    .positions
                    .iter()
                    .filter(|(id, _)| id != "admin" && id != "everyone")
                    .collect::<Vec<_>>();
                roles.sort_by_key(|(_, position)| std::cmp::Reverse(*position));
                let roles = std::iter::once(("everyone".to_owned(), "@everyone".to_owned())).chain(
                    roles.into_iter().map(|(id, _)| {
                        (
                            id.clone(),
                            standing.role_names.get(id).unwrap_or(id).clone(),
                        )
                    }),
                );
                let channel = channel.clone();
                let draft = draft.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child("Channel permissions")
                    .when(!waiting, |d| {
                        d.child(
                            div()
                                .id("channel-permission-roles")
                                .max_h(gpui::px(72.))
                                .overflow_y_scroll()
                                .children(roles.map(|(id, mut label)| {
                                    if id == draft.target {
                                        label.insert_str(0, "✓ ");
                                    }
                                    let key = id.clone();
                                    button(label, move |v, cx| v.pick_permission_role(&id, cx), cx)
                                        .id(format!("channel-permission-role-{key}"))
                                })),
                        )
                        .child(
                            div()
                                .id("channel-permission-settings")
                                .max_h(gpui::px(230.))
                                .overflow_y_scroll()
                                .children(
                                    CHANNEL_PERMISSIONS
                                        .iter()
                                        .filter(|(_, _, vocal)| !vocal || *voice)
                                        .map(|&(key, label, _)| {
                                            let state =
                                                if draft.allow.iter().any(|item| item == key) {
                                                    Some(true)
                                                } else if draft.deny.iter().any(|item| item == key)
                                                {
                                                    Some(false)
                                                } else {
                                                    None
                                                };
                                            div().child(label).child(
                                                div().flex().gap_1().children(
                                                    [
                                                        (Some(false), "Deny"),
                                                        (None, "Inherit"),
                                                        (Some(true), "Allow"),
                                                    ]
                                                    .into_iter()
                                                    .map(|(setting, label)| {
                                                        let text = if setting == state {
                                                            format!("✓ {label}")
                                                        } else {
                                                            label.to_owned()
                                                        };
                                                        button(
                                                            text,
                                                            move |v, cx| {
                                                                v.set_permission(key, setting, cx)
                                                            },
                                                            cx,
                                                        )
                                                        .id(format!(
                                                            "channel-permission-{key}-{label}"
                                                        ))
                                                    }),
                                                ),
                                            )
                                        }),
                                ),
                        )
                        .child(button(
                            "Save permissions",
                            move |v, cx| {
                                v.send_channel_change(
                                    Change::Permissions {
                                        id: channel.clone(),
                                        entry: draft.clone(),
                                    },
                                    cx,
                                )
                            },
                            cx,
                        ))
                    })
            }
            Mode::Files {
                channel,
                listed,
                delete,
            } => self.channel_file_list(
                channel,
                listed.as_ref(),
                &form.file_names,
                delete.as_ref(),
                waiting || form.transferring,
                cx,
            ),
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
                            .id("channel-editor")
                            .role(gpui::Role::TextInput)
                            .aria_label(action.label())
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
            .when(form.transferring, |d| d.child("Transferring file…"))
            .when_some(form.transfer_status.clone(), |d, note| d.child(note))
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
    fn choose_channel_upload(&mut self, channel: &str, max_bytes: usize, cx: &mut Context<Self>) {
        let Some(form) = &self.people.channel_form else {
            return;
        };
        let identity = form.identity.clone();
        let channel = channel.to_owned();
        let dialog = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a channel file".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = dialog.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                v.transfer_channel_file(
                    &identity,
                    FileTransfer::Upload {
                        channel,
                        path,
                        max_bytes,
                    },
                    cx,
                )
            });
        })
        .detach();
    }

    fn choose_channel_download(&mut self, file: ChannelFile, name: String, cx: &mut Context<Self>) {
        let Some(form) = &self.people.channel_form else {
            return;
        };
        let Some(dir) = dirs::download_dir()
            .filter(|p| p.is_dir())
            .or_else(dirs::home_dir)
        else {
            return;
        };
        let identity = form.identity.clone();
        let name = name
            .chars()
            .map(|c| {
                if c.is_control()
                    || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                {
                    '_'
                } else {
                    c
                }
            })
            .collect::<String>();
        let name = if name.trim().is_empty() || matches!(name.as_str(), "." | "..") {
            "channel-file"
        } else {
            &name
        };
        let dialog = cx.prompt_for_new_path(&dir, Some(name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = dialog.await else {
                return;
            };
            let _ = this.update(cx, |v, cx| {
                v.transfer_channel_file(&identity, FileTransfer::Download { file, path }, cx)
            });
        })
        .detach();
    }

    fn transfer_channel_file(
        &mut self,
        identity: &Arc<()>,
        transfer: FileTransfer,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.people.channel_form else {
            return;
        };
        if !Arc::ptr_eq(identity, &form.identity)
            || form.generation != self.generation
            || form.pending.is_some()
            || form.transferring
            || !self.connected
        {
            return;
        }
        let uploaded = match &transfer {
            FileTransfer::Upload { channel, .. } => Some(channel.clone()),
            FileTransfer::Download { .. } => None,
        };
        let (command, answer) = Command::transfer_file(transfer);
        if !self
            .remote
            .as_ref()
            .is_some_and(|remote| remote.try_voice(command))
        {
            form.transfer_status = Some("Connection unavailable. Try again shortly.".into());
            cx.notify();
            return;
        }
        form.transferring = true;
        form.transfer_status = None;
        form.error = None;
        let identity = identity.clone();
        cx.spawn(async move |this, cx| {
            let result = answer
                .await
                .unwrap_or_else(|_| Err("The connection was lost during transfer.".into()));
            let _ = this.update(cx, |v, cx| {
                let Some(form) = &mut v.people.channel_form else {
                    return;
                };
                if !Arc::ptr_eq(&identity, &form.identity) || form.generation != v.generation {
                    return;
                }
                form.transferring = false;
                match (result, uploaded) {
                    (Ok(()), Some(channel)) => {
                        form.transfer_status = Some("File uploaded.".into());
                        v.send_channel_change(Change::ListFiles { channel }, cx);
                    }
                    (Ok(()), None) => form.transfer_status = Some("File saved.".into()),
                    (Err(message), _) => form.transfer_status = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn channel_file_list(
        &self,
        channel: &str,
        listed: Option<&ChannelFiles>,
        names: &HashMap<String, String>,
        delete: Option<&(String, String)>,
        waiting: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let Some((name, details)) = self.channels.iter().find_map(|row| match row {
            Row::Voice {
                id, name, details, ..
            }
            | Row::Text {
                id, name, details, ..
            } if id == channel => Some((name, details)),
            _ => None,
        }) else {
            return div();
        };
        let panel = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(format!("Files in {name}"));
        if waiting {
            return panel;
        }
        if let Some((id, name)) = delete {
            let change = Change::DeleteFile {
                channel: channel.to_owned(),
                file: id.clone(),
            };
            return panel
                .child(format!("Permanently delete {name}?"))
                .child(button(
                    "Delete file",
                    move |v, cx| v.send_channel_change(change.clone(), cx),
                    cx,
                ))
                .child(button(
                    "Back to files",
                    |v, cx| {
                        if let Some(Form {
                            mode: Mode::Files { delete, .. },
                            error,
                            ..
                        }) = &mut v.people.channel_form
                        {
                            *delete = None;
                            *error = None;
                        }
                        cx.notify();
                    },
                    cx,
                ));
        }
        let request = Change::ListFiles {
            channel: channel.to_owned(),
        };
        panel
            .child(button(
                "Refresh files",
                move |v, cx| v.send_channel_change(request.clone(), cx),
                cx,
            ))
            .when_some(listed, |panel, listed| {
                let upload = channel.to_owned();
                panel
                    .when_some(
                        listed.limit.max_bytes.filter(|limit| {
                            listed.limit.enabled && details.can_upload_files && *limit > 16.0
                        }),
                        |panel, limit| {
                            panel.child(button(
                                "Upload file…",
                                move |v, cx| v.choose_channel_upload(&upload, limit as usize, cx),
                                cx,
                            ))
                        },
                    )
                    .when(listed.files.is_empty(), |panel| panel.child("No files"))
                    .child(
                        div()
                            .id("channel-files")
                            .max_h(gpui::px(190.))
                            .overflow_y_scroll()
                            .children(listed.files.iter().map(|file| {
                                let id = file.id.clone();
                                let name =
                                    names.get(&id).cloned().unwrap_or_else(|| file.name.clone());
                                let save = file.clone();
                                let save_name = name.clone();
                                let save_key = id.clone();
                                let encryption = if file.meta.is_null() {
                                    "encryption record unavailable"
                                } else {
                                    "encrypted"
                                };
                                let can_delete = details.can_manage_files
                                    || self.people.standing().me == file.uploader.id;
                                div()
                                    .p_1()
                                    .child(format!(
                                        "{} · {} bytes · {} · {encryption}",
                                        name, file.size, file.uploader.username
                                    ))
                                    .when(!file.meta.is_null(), |row| {
                                        row.child(
                                            button(
                                                "Save as…",
                                                move |v, cx| {
                                                    v.choose_channel_download(
                                                        save.clone(),
                                                        save_name.clone(),
                                                        cx,
                                                    )
                                                },
                                                cx,
                                            )
                                            .id(format!("channel-file-save-{save_key}")),
                                        )
                                    })
                                    .when(can_delete, |d| {
                                        let key = id.clone();
                                        d.child(
                                            button(
                                                "Delete…",
                                                move |v, cx| {
                                                    if let Some(Form {
                                                        mode: Mode::Files { delete, .. },
                                                        error,
                                                        ..
                                                    }) = &mut v.people.channel_form
                                                    {
                                                        *delete = Some((id.clone(), name.clone()));
                                                        *error = None;
                                                    }
                                                    cx.notify();
                                                },
                                                cx,
                                            )
                                            .id(format!("channel-file-delete-{key}")),
                                        )
                                    })
                            })),
                    )
            })
    }
}
