//! Voice mode's dialogs (`dialogs.tsx`, `ClientInfo.tsx`, `BansDialog.tsx`,
//! `RolesDialog.tsx`, `FilesDialog.tsx`, `ChannelPermissions.tsx`): asking
//! for a line of text, a new channel or category, a person's details,
//! security code and volume, bans, roles and a channel's permissions.
use super::{
    model,
    screen::{Ask, ConfirmRun, NewKind, VoiceScreen},
    style,
};
use crate::{
    theme,
    ui::{Button, Checkbox, Confirm, Dialog, Icon, Slider, overline},
};
use gpui::{
    AnyElement, Context, Focusable, FontWeight, IntoElement, SharedString, Window, div, prelude::*,
};
use invid_core::{
    community::{KeyTrust, Request},
    sidebar::{Change, ChannelEdit, Kind, TextField as Field},
    voice::Command,
};

fn close(this: &mut VoiceScreen, cx: &mut Context<VoiceScreen>) {
    this.close_ask(cx);
}

fn fact(label: &'static str, value: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .justify_between()
        .gap(theme::sp(12.))
        .py(theme::sp(4.))
        .text_size(theme::TEXT_CONTROL)
        .child(div().text_color(theme::TEXT_3).child(label))
        .child(div().text_color(theme::TEXT_2).child(value.into()))
}

pub fn render(
    screen: &mut VoiceScreen,
    ask: Ask,
    window: &mut Window,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let _ = window;
    let on_close = cx.listener(|this, _: &(), _, cx| close(this, cx));
    let dismiss = move |w: &mut Window, cx: &mut gpui::App| on_close(&(), w, cx);
    let cancel = || {
        Button::new("vask-cancel", "Cancel")
            .ghost()
            .on_click(|_, _, _| {})
    };
    let field = screen.fields.ask.clone();
    match ask {
        Ask::Text(t) => {
            let empty = field.read(cx).value().trim().is_empty();
            Dialog::new("vask-text", t.title.clone(), dismiss)
                .autofocus(&field.focus_handle(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .child(super::screen::field_label(t.label.clone()))
                        .child(field)
                        .when_some(t.note.clone(), |d, note| {
                            d.child(
                                div()
                                    .pt(theme::sp(6.))
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .child(note),
                            )
                        }),
                )
                .footer(cancel().on_click(cx.listener(|this, _, _, cx| close(this, cx))))
                .footer(
                    Button::new("vask-go", t.action.clone())
                        .primary()
                        .disabled(empty && !t.optional)
                        .on_click(cx.listener(|this, _, w, cx| this.submit_ask(w, cx))),
                )
                .into_any_element()
        }
        Ask::NewChannel(kind, category) => {
            let title = match kind {
                NewKind::Text => "Create text channel",
                NewKind::Voice => "Create voice channel",
                NewKind::Category => "Create category",
            };
            let value = field.read(cx).value().to_owned();
            let error = (!value.is_empty())
                .then(|| Field::Name.clean(&value).err())
                .flatten();
            Dialog::new("vask-new", title, dismiss)
                .autofocus(&field.focus_handle(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .child(super::screen::field_label("Name"))
                        .child(field)
                        .when_some(error, |d, e| {
                            d.child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::DANGER_TEXT)
                                    .child(e),
                            )
                        }),
                )
                .when(kind != NewKind::Category, |d| {
                    d.child(
                        Checkbox::new("vask-kind", kind == NewKind::Voice, "Voice channel")
                            .on_change(style::owned(cx.listener(move |this, on: &bool, _, cx| {
                                this.ask = Some(Ask::NewChannel(
                                    if *on { NewKind::Voice } else { NewKind::Text },
                                    category.clone(),
                                ));
                                cx.notify();
                            }))),
                    )
                })
                .footer(cancel().on_click(cx.listener(|this, _, _, cx| close(this, cx))))
                .footer(
                    Button::new("vask-create", "Create")
                        .primary()
                        .disabled(value.trim().is_empty() || error.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let Some(Ask::NewChannel(kind, category)) = this.ask.clone() else {
                                return;
                            };
                            let name = this.fields.ask.read(cx).value().trim().to_owned();
                            let change = match kind {
                                NewKind::Category => Change::CreateCategory { name },
                                NewKind::Text => Change::CreateChannel {
                                    name,
                                    kind: Kind::Text,
                                    category,
                                },
                                NewKind::Voice => Change::CreateChannel {
                                    name,
                                    kind: Kind::Voice,
                                    category,
                                },
                            };
                            super::channels::manage(this.session.read(cx), change);
                            close(this, cx);
                        })),
                )
                .into_any_element()
        }
        Ask::Channel(id) | Ask::Category(id) => {
            let is_category = matches!(screen.ask, Some(Ask::Category(_)));
            let value = field.read(cx).value().to_owned();
            let error = (!value.is_empty())
                .then(|| Field::Name.clean(&value).err())
                .flatten();
            let title = if is_category {
                "Edit category"
            } else {
                "Edit channel"
            };
            let mut dialog = Dialog::new("vask-edit", title, dismiss)
                .autofocus(&field.focus_handle(cx))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .child(super::screen::field_label("Name"))
                        .child(field)
                        .when_some(error, |d, e| {
                            d.child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::DANGER_TEXT)
                                    .child(e),
                            )
                        }),
                );
            if is_category {
                let mut icons = div().flex().flex_wrap().gap(theme::sp(4.));
                for (i, (icon, label)) in invid_core::sidebar::CATEGORY_ICONS.iter().enumerate() {
                    let cat = id.clone();
                    icons = icons.child(
                        crate::ui::IconButton::new(("vask-icon", i), *icon, *label).on_click(
                            cx.listener(move |this, _, _, cx| {
                                super::channels::manage(
                                    this.session.read(cx),
                                    Change::CategoryIcon {
                                        id: cat.clone(),
                                        icon: (*icon).to_owned(),
                                    },
                                );
                            }),
                        ),
                    );
                }
                dialog = dialog.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .child(overline("Icon"))
                        .child(icons),
                );
            }
            dialog
                .footer(cancel().on_click(cx.listener(|this, _, _, cx| close(this, cx))))
                .footer(
                    Button::new("vask-save", "Save")
                        .primary()
                        .disabled(value.trim().is_empty() || error.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let name = this.fields.ask.read(cx).value().trim().to_owned();
                            let change = if is_category {
                                Change::RenameCategory {
                                    id: id.clone(),
                                    name,
                                }
                            } else {
                                Change::EditChannel {
                                    id: id.clone(),
                                    edit: ChannelEdit::Text(Field::Name, name),
                                }
                            };
                            super::channels::manage(this.session.read(cx), change);
                            close(this, cx);
                        })),
                )
                .into_any_element()
        }
        Ask::Volume(user) => {
            let session = screen.session.read(cx);
            let audio = session
                .connected_view()
                .map(|v| (*v.voice.audio).clone())
                .unwrap_or_default();
            let name = session
                .connected_view()
                .and_then(|v| v.members.iter().find(|m| m.id == user))
                .map_or("them".into(), |m| m.username.clone());
            let level = audio.user_volume.get(&user).copied().unwrap_or(1.);
            Dialog::new("vask-volume", format!("Volume for {name}"), dismiss)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(12.))
                        .child(
                            div().flex_1().child(
                                Slider::new("vask-volume-slider", level * 100., 0., 200.)
                                    .step(5.)
                                    .label("Volume")
                                    .on_change(style::owned(cx.listener(
                                        move |this, v: &f32, _, cx| {
                                            let session = this.session.read(cx);
                                            if let Some(view) = session.connected_view() {
                                                let mut a = (*view.voice.audio).clone();
                                                a.user_volume.insert(user, v / 100.);
                                                session.send(Command::Audio(a));
                                            }
                                            cx.notify();
                                        },
                                    ))),
                            ),
                        )
                        .child(
                            div()
                                .w(theme::sp(48.))
                                .text_right()
                                .child(format!("{}%", (level * 100.).round())),
                        ),
                )
                .footer(
                    Button::new("vask-done", "Done")
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
                )
                .into_any_element()
        }
        Ask::Info(user) => client_info(screen, user, dismiss, cx),
        Ask::Bans => bans(screen, dismiss, cx),
        Ask::MemberRoles(user) => member_roles(screen, user, dismiss, cx),
        Ask::Roles => roles(screen, dismiss, cx),
        Ask::Files(channel) => files(screen, channel, dismiss, cx),
        Ask::Permissions(channel) => permissions(screen, channel, dismiss, cx),
    }
}

fn client_info(
    screen: &mut VoiceScreen,
    user: u64,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return div().into_any_element();
    };
    let member = view.members.iter().find(|m| m.id == user);
    let name = member.map_or_else(
        || {
            view.community
                .known
                .iter()
                .flatten()
                .find(|k| k.user_id == user)
                .map_or("Someone".into(), |k| k.name.clone())
        },
        |m| m.username.clone(),
    );
    let info = view.community.info.as_ref().filter(|i| i.id == user);
    let me = view.board.standing.me == user;
    let roles: Vec<String> = member
        .map(|m| {
            view.community
                .roles
                .iter()
                .filter(|r| m.roles.contains(&r.id))
                .map(|r| r.name.clone())
                .collect()
        })
        .unwrap_or_default();
    let code = view
        .community
        .security
        .code
        .clone()
        .filter(|(id, _, _)| *id == user);
    let own_code = view.community.security.own_code.clone();
    let devices = view.community.security.own_devices.clone();
    let quality = view.community.quality.get(&user).copied();
    let mut body = div().flex().flex_col().gap(theme::sp(4.));
    body = body.child(
        div()
            .flex()
            .items_center()
            .gap(theme::sp(12.))
            .pb(theme::sp(8.))
            .child(
                crate::ui::Avatar::new(name.clone())
                    .size(theme::sp(48.))
                    .round(true),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(theme::sp(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(if roles.is_empty() {
                                "No roles".into()
                            } else {
                                roles.join(", ")
                            }),
                    ),
            ),
    );
    if let Some(i) = info {
        body = body
            .child(fact("Connected for", model::duration(i.connected_ms)))
            .child(fact("Idle for", model::duration(i.idle_ms)))
            .when_some(i.ping, |d, p| d.child(fact("Ping", format!("{p} ms"))))
            .when_some(i.devices, |d, n| d.child(fact("Devices", n.to_string())))
            .when_some(i.stats, |d, s| {
                d.child(fact("Sent", model::format_bytes(s.bytes_sent)))
                    .child(fact("Received", model::format_bytes(s.bytes_received)))
                    .child(fact("Loss sent", model::percent(s.loss_sent)))
                    .child(fact("Loss received", model::percent(s.loss_received)))
            });
    } else {
        body = body.child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child("Loading…"),
        );
    }
    if let Some(q) = quality {
        body = body.child(fact("Connection", model::quality_text(&q)));
    }
    body = body.child(div().pt(theme::sp(12.)).child(overline("Security code")));
    if me {
        body = body
            .child(
                div()
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT_3)
                    .child("Others compare this with what their app shows for you."),
            )
            .child(super::screen::fingerprint_box(
                own_code.unwrap_or_else(|| "Loading…".into()),
            ));
        if !devices.is_empty() {
            body = body.child(
                div()
                    .pt(theme::sp(12.))
                    .child(overline("Your devices on this server")),
            );
            for (i, d) in devices.iter().enumerate() {
                let id = d.device_id.clone();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .py(theme::sp(4.))
                        .child(Icon::new("devices").size(theme::sp(16.)).color(theme::TEXT_3))
                        .child(div().flex_1().truncate().font(style::mono_font()).text_size(theme::TEXT_META).child(d.device_id.clone()))
                        .child(if d.current {
                            div().text_size(theme::TEXT_META).text_color(theme::ONLINE).child("This device").into_any_element()
                        } else {
                            Button::new(("vdevice-remove", i), "Remove")
                                .small()
                                .danger(true)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_confirm(
                                        Confirm {
                                            title: "Remove device".into(),
                                            body: "That device can't read new messages on this server until it connects again as a new device.".into(),
                                            label: "Remove".into(),
                                        },
                                        ConfirmRun::RemoveDevice(id.clone()),
                                        cx,
                                    )
                                }))
                                .into_any_element()
                        }),
                );
            }
        }
    } else {
        match code {
            Some((_, Some(text), trust)) => {
                let verified = trust == KeyTrust::Verified;
                let changed = trust == KeyTrust::Changed;
                body = body
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(if changed { theme::WARN } else { theme::TEXT_3 })
                            .child(if verified {
                                format!("You verified {name}'s security code.")
                            } else if changed {
                                format!("{name}'s security code changed since you verified it. Compare it again before trusting it.")
                            } else {
                                format!("Compare this with what {name}'s app shows for themselves, in person or on a call.")
                            }),
                    )
                    .child(super::screen::fingerprint_box(text.clone()))
                    .when(!verified, |d| {
                        d.child(
                            div().flex().child(
                                Button::new("vcode-confirm", "Mark as verified")
                                    .small()
                                    .icon("verified_user")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.session.update(cx, |s, _| s.request(Request::ConfirmCode(user, text.clone())));
                                    })),
                            ),
                        )
                    });
            }
            Some((_, None, _)) => {
                body = body.child(
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_3)
                        .child(format!("{name} has no keys on this server yet.")),
                );
            }
            None => {
                body = body.child(
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_3)
                        .child("Loading…"),
                );
            }
        }
    }
    Dialog::new("vinfo", "Client info", dismiss)
        .child(body)
        .footer(
            Button::new("vinfo-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .into_any_element()
}

fn bans(
    screen: &mut VoiceScreen,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let list = session
        .connected_view()
        .and_then(|v| v.community.bans.clone());
    if list.is_none() {
        session.request(Request::ListBans);
    }
    let mut body = div().flex().flex_col().gap(theme::sp(4.));
    match list {
        None => body = body.child(div().text_color(theme::TEXT_3).child("Loading…")),
        Some(b) if b.is_empty() => {
            body = body.child(div().text_color(theme::TEXT_3).child("Nobody is banned."))
        }
        Some(b) => {
            for (i, ban) in b.iter().enumerate() {
                let id = ban.member_id;
                let name = ban.username.clone();
                body =
                    body.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(8.))
                            .py(theme::sp(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(ban.username.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::TEXT_META)
                                            .text_color(theme::TEXT_3)
                                            .truncate()
                                            .child(if ban.reason.is_empty() {
                                                format!("Banned by {}", ban.banned_by)
                                            } else {
                                                format!("{} · by {}", ban.reason, ban.banned_by)
                                            }),
                                    ),
                            )
                            .child(Button::new(("vunban", i), "Unban").small().on_click(
                                cx.listener(move |this, _, _, cx| {
                                    this.open_confirm(
                                        Confirm {
                                            title: "Unban".into(),
                                            body: format!(
                                                "Let {name} connect to this server again?"
                                            )
                                            .into(),
                                            label: "Unban".into(),
                                        },
                                        ConfirmRun::Unban(id),
                                        cx,
                                    )
                                }),
                            )),
                    );
            }
        }
    }
    Dialog::new("vbans", "Bans", dismiss)
        .child(body)
        .footer(
            Button::new("vbans-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .into_any_element()
}

fn member_roles(
    screen: &mut VoiceScreen,
    user: u64,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return div().into_any_element();
    };
    let held: Vec<String> = view
        .members
        .iter()
        .find(|m| m.id == user)
        .map(|m| m.roles.clone())
        .or_else(|| {
            view.community
                .known
                .iter()
                .flatten()
                .find(|k| k.user_id == user)
                .map(|k| k.role_ids.clone())
        })
        .unwrap_or_default();
    let standing = &view.board.standing;
    let mut body = div().flex().flex_col().gap(theme::sp(6.));
    for (i, role) in view.community.roles.iter().rev().enumerate() {
        if role.id == "everyone" {
            continue;
        }
        let on = held.contains(&role.id);
        let mine_above =
            model::is_admin(standing) || standing.positions.iter().any(|(_, p)| *p > role.position);
        let rid = role.id.clone();
        let current = held.clone();
        body = body.child(
            Checkbox::new(("vrole", i), on, role.name.clone())
                .disabled(!mine_above)
                .on_change(style::owned(cx.listener(
                    move |this, checked: &bool, _, cx| {
                        let mut next = current.clone();
                        if *checked {
                            next.push(rid.clone());
                        } else {
                            next.retain(|r| r != &rid);
                        }
                        this.session
                            .update(cx, |s, _| s.request(Request::MemberRoles(user, next)));
                    },
                ))),
        );
    }
    Dialog::new("vmember-roles", "Roles", dismiss)
        .child(body)
        .footer(
            Button::new("vmember-roles-close", "Done")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .into_any_element()
}

fn roles(
    screen: &mut VoiceScreen,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return div().into_any_element();
    };
    let mut body = div().flex().flex_col().gap(theme::sp(2.));
    for (i, role) in view.community.roles.iter().rev().enumerate() {
        let colour = role
            .colour
            .as_deref()
            .and_then(style::hex_colour)
            .unwrap_or(theme::TEXT_2);
        let id = role.id.clone();
        let name = role.name.clone();
        let fixed = role.id == "everyone" || role.id == "admin";
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .h(theme::sp(36.))
                .child(style::dot(10., colour))
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(role.name.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(format!("{} permissions", role.permissions.len())),
                )
                .when(!fixed, |d| {
                    d.child(
                        crate::ui::IconButton::new(
                            ("vrole-delete", i),
                            "delete",
                            format!("Delete {name}"),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_confirm(
                                Confirm {
                                    title: "Delete role".into(),
                                    body: format!("Delete {name}? Everyone with it loses it.")
                                        .into(),
                                    label: "Delete".into(),
                                },
                                ConfirmRun::DeleteRole(id.clone()),
                                cx,
                            )
                        })),
                    )
                }),
        );
    }
    Dialog::new("vroles", "Roles", dismiss)
        .width(theme::sp(560.))
        .child(body)
        .footer(
            Button::new("vroles-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .into_any_element()
}

fn files(
    screen: &mut VoiceScreen,
    channel: String,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let name = session
        .connected_view()
        .and_then(|v| model::find_channel(&v.channels, &channel).map(|c| c.name.to_owned()))
        .unwrap_or_default();
    let files = session
        .connected_view()
        .and_then(|v| v.voice.channel_change.clone())
        .and_then(|r| r.files);
    if files.is_none() {
        super::channels::manage(
            session,
            Change::ListFiles {
                channel: channel.clone(),
            },
        );
    }
    let mut body = div().flex().flex_col().gap(theme::sp(4.));
    match files {
        None => body = body.child(div().text_color(theme::TEXT_3).child("Loading…")),
        Some(list) if list.files.is_empty() => {
            body = body.child(
                div()
                    .text_color(theme::TEXT_3)
                    .child("No files in this channel yet."),
            )
        }
        Some(list) => {
            for (i, f) in list.files.iter().enumerate() {
                let file = f.clone();
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme::sp(8.))
                        .py(theme::sp(4.))
                        .child(Icon::new("draft").size(theme::sp(18.)).color(theme::TEXT_3))
                        .child(div().flex_1().truncate().child(f.name.clone()))
                        .child(
                            div()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_3)
                                .child(model::format_bytes(f.size)),
                        )
                        .child(Button::new(("vfile-save", i), "Download").small().on_click(
                            cx.listener(move |this, _, _, cx| {
                                let Some(dir) = dirs::download_dir().or_else(dirs::home_dir) else {
                                    return;
                                };
                                let dialog = cx.prompt_for_new_path(&dir, Some(&file.name));
                                let session = this.session.clone();
                                let file = file.clone();
                                cx.spawn(async move |_, cx| {
                                    let Ok(Ok(Some(path))) = dialog.await else {
                                        return;
                                    };
                                    session.update(cx, |s, _| {
                                        let (command, _reply) = Command::transfer_file(
                                            invid_core::sidebar::FileTransfer::Download {
                                                file,
                                                path,
                                            },
                                        );
                                        s.send(command);
                                    });
                                })
                                .detach();
                            }),
                        )),
                );
            }
        }
    }
    Dialog::new("vfiles", format!("Files in #{name}"), dismiss)
        .width(theme::sp(560.))
        .child(body)
        .footer(
            Button::new("vfiles-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .into_any_element()
}

fn permissions(
    screen: &mut VoiceScreen,
    channel: String,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return div().into_any_element();
    };
    let Some(c) = model::find_channel(&view.channels, &channel) else {
        return div().into_any_element();
    };
    let mut body = div().flex().flex_col().gap(theme::sp(12.));
    for role in view.community.roles.iter().rev() {
        let entry = c
            .details
            .overrides
            .iter()
            .find(|o| o.target == role.id)
            .cloned()
            .unwrap_or(invid_core::sidebar::Override {
                target: role.id.clone(),
                ..Default::default()
            });
        let mut grid = div().flex().flex_col().gap(theme::sp(2.));
        for (key, label, voice_only) in invid_core::sidebar::CHANNEL_PERMISSIONS {
            if voice_only && !c.voice {
                continue;
            }
            let state = if entry.allow.iter().any(|a| a == key) {
                1
            } else if entry.deny.iter().any(|d| d == key) {
                2
            } else {
                0
            };
            let id = channel.clone();
            let base = entry.clone();
            grid = grid.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(theme::TEXT_CONTROL)
                    .child(label)
                    .child(
                        crate::ui::Segmented::new(
                            SharedString::from(format!("vperm-{}-{key}", role.id)),
                            ["Inherit", "Allow", "Deny"],
                            state,
                        )
                        .compact()
                        .on_change(style::owned(cx.listener(
                            move |this, choice: &usize, _, cx| {
                                let mut e = base.clone();
                                e.allow.retain(|a| a != key);
                                e.deny.retain(|d| d != key);
                                match choice {
                                    1 => e.allow.push(key.to_owned()),
                                    2 => e.deny.push(key.to_owned()),
                                    _ => {}
                                }
                                super::channels::manage(
                                    this.session.read(cx),
                                    Change::Permissions {
                                        id: id.clone(),
                                        entry: e,
                                    },
                                );
                            },
                        ))),
                    ),
            );
        }
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(6.))
                .child(overline(role.name.clone()))
                .child(grid),
        );
    }
    Dialog::new("vperms", format!("Permissions for #{}", c.name), dismiss)
        .width(theme::sp(560.))
        .child(body)
        .footer(
            Button::new("vperms-close", "Done")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .into_any_element()
}
