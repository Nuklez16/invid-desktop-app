//! Channel actions follow the current server snapshot, never row indices.
mod manage;
pub(super) use manage::Form;
use manage::{Mode, TextAction};

use super::{Command, Row, ServerList};
use crate::focus::KeyboardButton as _;
use gpui::{
    App, ClipboardItem, Context, Div, MouseButton, Render, Stateful, Window, div, prelude::*, rgb,
};
use invid_core::sidebar::{
    Change, ChannelEdit, Destination, Kind, NumberField, Override, TextField,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct Channel {
    id: String,
    category: bool,
    rows: Arc<Vec<Row>>,
    focus: Option<gpui::FocusHandle>,
}
impl Channel {
    fn row(&self) -> Option<&Row> {
        self.rows.iter().find(|r| match r {
            Row::Voice { id, .. } | Row::Text { id, .. } => !self.category && id == &self.id,
            Row::Category { id, .. } => self.category && id == &self.id,
        })
    }
    fn name(&self) -> String {
        match self.row() {
            Some(Row::Voice { name, .. } | Row::Text { name, .. } | Row::Category { name, .. }) => {
                name.clone()
            }
            _ => String::new(),
        }
    }
}
impl Render for Channel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(0x334d82))
            .text_color(rgb(0xffffff))
            .rounded_md()
            .p_2()
            .child(self.name())
    }
}

impl ServerList {
    fn move_channel(&mut self, ch: &Channel, to: Destination, cx: &mut Context<Self>) {
        self.channel_menu = None;
        if Arc::ptr_eq(&self.channels, &ch.rows) && self.people.can_manage_channels() {
            self.say(Command::Reorder(ch.rows.clone(), ch.id.clone(), to), cx);
        }
        cx.notify();
    }
    pub fn channel_row(
        &self,
        row: Stateful<Div>,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let channel = Channel {
            id: id.to_owned(),
            category: false,
            rows: self.channels.clone(),
            focus: None,
        };
        let target = id.to_owned();
        let drag = channel.clone();
        let keyboard = channel.clone();
        row.keyboard_button()
            .aria_label(channel.name())
            .on_key_down(
                cx.listener(move |v, event: &gpui::KeyDownEvent, window, cx| {
                    if context_key(event) {
                        v.show_channel_menu(&keyboard, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, _, _, cx| {
                    v.channel_menu = Some(channel.clone());
                    cx.notify();
                }),
            )
            .when(self.people.can_manage_channels(), |row| {
                row.on_drag(drag, |item, _, _, cx: &mut App| cx.new(|_| item.clone()))
                    .drag_over::<Channel>(|s, _, _, _| s.bg(rgb(0x334d82)))
                    .on_drop(cx.listener(move |v, source: &Channel, _, cx| {
                        if source.id != target {
                            v.move_channel(source, Destination::Row(target.clone()), cx);
                        }
                    }))
            })
    }
    pub fn category_row(
        &self,
        row: Stateful<Div>,
        id: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = Channel {
            id: id.to_owned(),
            category: true,
            rows: self.channels.clone(),
            focus: None,
        };
        row.when(self.people.can_manage_channels(), |row| {
            let keyboard = target.clone();
            row.cursor_pointer()
                .keyboard_button()
                .aria_label(target.name())
                .on_key_down(
                    cx.listener(move |v, event: &gpui::KeyDownEvent, window, cx| {
                        if context_key(event) {
                            v.show_channel_menu(&keyboard, window, cx);
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |v, _, _, cx| {
                        v.channel_menu = Some(target.clone());
                        cx.notify();
                    }),
                )
        })
    }

    fn show_channel_menu(
        &mut self,
        channel: &Channel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Arc::ptr_eq(&channel.rows, &self.channels) {
            let focus = cx.focus_handle();
            let mut menu = channel.clone();
            menu.focus = Some(focus.clone());
            self.channel_menu = Some(menu);
            window.on_next_frame(move |window, cx| window.focus(&focus, cx));
            window.prevent_default();
            cx.stop_propagation();
            cx.notify();
        }
    }

    pub fn channel_actions(&self, cx: &mut Context<Self>) -> Div {
        let Some(channel) = &self.channel_menu else {
            return div();
        };
        let mut menu = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .rounded_md()
            .p_2()
            .bg(rgb(0x24242a))
            .text_sm()
            .child(channel.name());
        let mut first_focus = channel.focus.clone();
        let action = match channel.row() {
            Some(Row::Text { .. }) => Some("Open chat"),
            Some(Row::Voice { id, .. }) if self.voice.channel.as_ref() == Some(id) => Some("Leave"),
            Some(Row::Voice {
                can_connect: true, ..
            }) => Some("Join"),
            _ => None,
        };
        if let Some(action) = action {
            menu = menu.child(
                div()
                    .id("channel-open")
                    .cursor_pointer()
                    .child(action)
                    .keyboard_button()
                    .aria_label(action)
                    .when_some(first_focus.take(), |control, focus| {
                        control.track_focus(&focus)
                    })
                    .on_click(cx.listener(|v, _, _, cx| {
                        if let Some(ch) = v
                            .channel_menu
                            .take()
                            .filter(|ch| Arc::ptr_eq(&ch.rows, &v.channels))
                        {
                            match ch.row() {
                                Some(Row::Text { id, name, .. }) => {
                                    v.open_text(id.clone(), name.clone(), cx)
                                }
                                Some(Row::Voice { id, .. })
                                    if v.voice.channel.as_ref() == Some(id) =>
                                {
                                    v.say(Command::Leave, cx)
                                }
                                Some(Row::Voice {
                                    id,
                                    can_connect: true,
                                    ..
                                }) => v.say(Command::Join(id.clone()), cx),
                                _ => {}
                            }
                        }
                        cx.notify();
                    })),
            );
        }
        if matches!(channel.row(), Some(Row::Text { .. } | Row::Voice { .. })) {
            let target = channel.clone();
            menu = menu.child(
                div()
                    .id("channel-files")
                    .cursor_pointer()
                    .child("Files")
                    .keyboard_button()
                    .aria_label("Files")
                    .when_some(first_focus.take(), |control, focus| {
                        control.track_focus(&focus)
                    })
                    .on_click(cx.listener(move |v, _, _, cx| v.channel_files(&target, cx))),
            );
        }
        if self.people.can_manage_channels() && Arc::ptr_eq(&self.channels, &channel.rows) {
            match channel.row() {
                Some(
                    Row::Voice {
                        id, name, details, ..
                    }
                    | Row::Text {
                        id, name, details, ..
                    },
                ) => {
                    for (label, field, initial) in [
                        ("Rename", TextField::Name, name),
                        ("Edit topic", TextField::Topic, &details.topic),
                        (
                            "Edit description",
                            TextField::Description,
                            &details.description,
                        ),
                    ] {
                        let target = channel.clone();
                        let action = TextAction::EditChannel(id.clone(), field);
                        let initial = initial.clone();
                        menu = menu.child(
                            div()
                                .id(label)
                                .cursor_pointer()
                                .child(label)
                                .keyboard_button()
                                .aria_label(label)
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if Arc::ptr_eq(&target.rows, &v.channels) {
                                        v.channel_text_form(action.clone(), &initial, cx);
                                    }
                                })),
                        );
                    }
                    let voice = matches!(channel.row(), Some(Row::Voice { .. }));
                    let target = channel.clone();
                    let (channel_id, everyone) = (
                        id.clone(),
                        details
                            .overrides
                            .iter()
                            .find(|entry| entry.target == "everyone")
                            .cloned()
                            .unwrap_or_else(|| Override {
                                target: "everyone".into(),
                                ..Override::default()
                            }),
                    );
                    menu = menu.child(
                        div()
                            .id("channel-permissions")
                            .cursor_pointer()
                            .child("Permissions")
                            .keyboard_button()
                            .aria_label("Permissions")
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.channel_mode(
                                    &target,
                                    Mode::Permissions {
                                        channel: channel_id.clone(),
                                        voice,
                                        draft: everyone.clone(),
                                    },
                                    cx,
                                )
                            })),
                    );
                    for (label, field, value, show) in [
                        ("Slow mode", NumberField::SlowMode, details.slowmode, true),
                        (
                            "Voice user limit",
                            NumberField::UserLimit,
                            details.user_limit,
                            voice && !details.is_default,
                        ),
                        (
                            "Voice bitrate",
                            NumberField::Bitrate,
                            details.bitrate / 1_000,
                            voice,
                        ),
                    ] {
                        if show {
                            let target = channel.clone();
                            let action = TextAction::Number(id.clone(), field);
                            let initial = value.to_string();
                            menu = menu.child(
                                div()
                                    .id(label)
                                    .cursor_pointer()
                                    .child(label)
                                    .keyboard_button()
                                    .aria_label(label)
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        if Arc::ptr_eq(&target.rows, &v.channels) {
                                            v.channel_text_form(action.clone(), &initial, cx);
                                        }
                                    })),
                            );
                        }
                    }
                    if voice {
                        if details.is_default {
                            menu = menu.child("Default voice channel");
                        } else if details.user_limit == 0 {
                            menu = menu.child(self.channel_confirmation(
                                channel,
                                "Make default channel",
                                "New members will land here when they connect.",
                                "Make default",
                                Change::EditChannel {
                                    id: id.clone(),
                                    edit: ChannelEdit::Default,
                                },
                                cx,
                            ));
                        }
                        let (label, body) = if details.screenshare {
                            (
                                "Disable screen sharing",
                                "Members will no longer be able to share their screen here.",
                            )
                        } else {
                            (
                                "Enable screen sharing",
                                "Members with permission will be able to share their screen here.",
                            )
                        };
                        menu = menu.child(self.channel_confirmation(
                            channel,
                            label,
                            body,
                            label,
                            Change::EditChannel {
                                id: id.clone(),
                                edit: ChannelEdit::Screenshare(!details.screenshare),
                            },
                            cx,
                        ));
                    }
                    if !details.is_default {
                        menu = menu.child(self.channel_confirmation(channel, "Delete channel…",
                            "This permanently removes its messages, threads and files. Anyone in voice will be moved out.",
                            "Delete channel", Change::DeleteChannel { id: id.clone() }, cx));
                    }
                    let target = channel.clone();
                    let (channel_id, current) = (id.clone(), details.category.clone());
                    menu = menu.child(
                        div()
                            .id("move-category")
                            .cursor_pointer()
                            .child("Change category")
                            .keyboard_button()
                            .aria_label("Change category")
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.channel_mode(
                                    &target,
                                    Mode::Category {
                                        channel: channel_id.clone(),
                                        current: current.clone(),
                                    },
                                    cx,
                                );
                            })),
                    );
                }
                Some(Row::Category { id, name, icon }) => {
                    for (label, action, initial) in [
                        (
                            "Rename category",
                            TextAction::RenameCategory(id.clone()),
                            name.clone(),
                        ),
                        (
                            "New voice channel here",
                            TextAction::NewChannel(Kind::Voice, Some(id.clone())),
                            String::new(),
                        ),
                        (
                            "New text channel here",
                            TextAction::NewChannel(Kind::Text, Some(id.clone())),
                            String::new(),
                        ),
                    ] {
                        let target = channel.clone();
                        menu = menu.child(
                            div()
                                .id(label)
                                .cursor_pointer()
                                .child(label)
                                .keyboard_button()
                                .aria_label(label)
                                .when_some(first_focus.take(), |control, focus| {
                                    control.track_focus(&focus)
                                })
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    if Arc::ptr_eq(&target.rows, &v.channels) {
                                        v.channel_text_form(action.clone(), &initial, cx);
                                    }
                                })),
                        );
                    }
                    menu = menu.child(self.channel_confirmation(
                        channel,
                        "Delete category…",
                        "The channels in this category will move to the uncategorised list.",
                        "Delete category",
                        Change::DeleteCategory { id: id.clone() },
                        cx,
                    ));
                    let target = channel.clone();
                    let (category, current) = (id.clone(), icon.clone());
                    menu = menu.child(
                        div()
                            .id("category-icon")
                            .cursor_pointer()
                            .child("Change icon")
                            .keyboard_button()
                            .aria_label("Change icon")
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.channel_mode(
                                    &target,
                                    Mode::Icon {
                                        category: category.clone(),
                                        current: current.clone(),
                                    },
                                    cx,
                                );
                            })),
                    );
                }
                None => {}
            }
        }
        if self.people.can_manage_channels() && !matches!(channel.row(), Some(Row::Category { .. }))
        {
            for (label, up) in [("Move up", true), ("Move down", false)] {
                let ch = channel.clone();
                menu = menu.child(
                    div()
                        .id(label)
                        .cursor_pointer()
                        .child(label)
                        .keyboard_button()
                        .aria_label(label)
                        .on_click(cx.listener(move |v, _, _, cx| {
                            v.move_channel(
                                &ch,
                                if up {
                                    Destination::Up
                                } else {
                                    Destination::Down
                                },
                                cx,
                            );
                        })),
                );
            }
        }
        menu.child(
            div()
                .id("copy-channel")
                .cursor_pointer()
                .child("Copy ID")
                .keyboard_button()
                .aria_label("Copy ID")
                .when_some(first_focus.take(), |control, focus| {
                    control.track_focus(&focus)
                })
                .on_click(cx.listener(|v, _, _, cx| {
                    if let Some(ch) = v.channel_menu.take() {
                        cx.write_to_clipboard(ClipboardItem::new_string(ch.id));
                    }
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("channel-dismiss")
                .cursor_pointer()
                .child("Close · Esc")
                .keyboard_button()
                .aria_label("Close · Esc")
                .on_click(cx.listener(|v, _, _, cx| {
                    v.channel_menu = None;
                    cx.notify();
                })),
        )
    }
    fn channel_confirmation(
        &self,
        channel: &Channel,
        menu_label: &'static str,
        body: &'static str,
        label: &'static str,
        change: Change,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let target = channel.clone();
        let heading = format!("{} · {}", label, channel.name());
        div()
            .id(menu_label)
            .cursor_pointer()
            .child(menu_label)
            .keyboard_button()
            .aria_label(menu_label)
            .on_click(cx.listener(move |v, _, _, cx| {
                v.channel_mode(
                    &target,
                    Mode::Confirm {
                        heading: heading.clone(),
                        body,
                        label,
                        change: change.clone(),
                    },
                    cx,
                )
            }))
    }
}

fn context_key(event: &gpui::KeyDownEvent) -> bool {
    !event.is_held
        && (event.keystroke.key == "menu"
            || (event.keystroke.key == "f10" && event.keystroke.modifiers.shift))
}
