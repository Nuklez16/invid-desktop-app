//! Voice mode's dialogs (`dialogs.tsx`, `ClientInfo.tsx`, `BansDialog.tsx`,
//! `RolesDialog.tsx`, `FilesDialog.tsx`, `ChannelPermissions.tsx`): asking
//! for a line of text, a new channel or category, a person's details,
//! volume, bans, roles and a channel's permissions.
use super::{
    model,
    screen::{Ask, ConfirmRun, VoiceScreen},
    style,
};
use crate::{
    theme,
    ui::{Button, Checkbox, Confirm, Dialog, Icon, Slider, overline},
};
use gpui::{
    AnyElement, Context, Focusable, FontWeight, IntoElement, SharedString, Window, div, prelude::*,
};
use invid_core::{community::Request, sidebar::Change, voice::Command};

fn close(this: &mut VoiceScreen, cx: &mut Context<VoiceScreen>) {
    this.close_ask(cx);
}

pub fn render(
    screen: &mut VoiceScreen,
    ask: Ask,
    window: &mut Window,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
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
        Ask::NewChannel(..) | Ask::Channel(_) | Ask::Category(_) => {
            super::channel_form::render(screen, dismiss, window, cx)
        }
        Ask::Volume(user) => {
            let session = screen.session.read(cx);
            let audio = session
                .connected_view()
                .map(|v| (*v.voice.audio).clone())
                .unwrap_or_default();
            let name = session
                .connected_view()
                .and_then(|v| v.name_of(user))
                .unwrap_or("them")
                .to_owned();
            let level = audio.user_volume.get(&user).copied().unwrap_or(1.);
            let sharing =
                (session.connected_view()).is_some_and(|v| v.voice.share.sharers.contains(&user));
            let stream = audio.share_volume_of(user);
            let voice = volume_row(
                "vask-volume-slider",
                if sharing { "Voice" } else { "Volume" },
                level,
                cx.listener(move |this, v: &f32, _, cx| {
                    let session = this.session.read(cx);
                    if let Some(view) = session.connected_view() {
                        let mut a = (*view.voice.audio).clone();
                        a.user_volume.insert(user, v / 100.);
                        session.send(Command::Audio(a));
                    }
                    cx.notify();
                }),
            );
            Dialog::new("vask-volume", format!("Volume for {name}"), dismiss)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(12.))
                        .child(voice)
                        // Their screen share's sound, apart from their voice.
                        .when(sharing, |d| {
                            d.child(volume_row(
                                "vask-stream-slider",
                                "Stream",
                                stream,
                                cx.listener(move |this, v: &f32, _, cx| {
                                    let session = this.session.read(cx);
                                    super::stage::set_share_volume(session, user, v / 100.);
                                    cx.notify();
                                }),
                            ))
                        }),
                )
                .footer(
                    Button::new("vask-done", "Done")
                        .primary()
                        .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
                )
                .into_any_element()
        }
        Ask::Nickname(user) => nickname(screen, user, dismiss, cx),
        Ask::Status => match screen.status.clone() {
            Some(editor) => Dialog::new("vask-status", "Custom status", dismiss)
                .autofocus(&editor.focus_handle(cx))
                .child(editor)
                .into_any_element(),
            None => div().into_any_element(),
        },
        Ask::Info(user) => client_info(screen, user, dismiss, cx),
        Ask::Bans => bans(screen, dismiss, cx),
        Ask::Invite(_) => super::invites::render(screen, dismiss, cx),
        Ask::ServerIcon => super::server_icon::render(screen, dismiss, cx),
        Ask::MemberRoles(user) => member_roles(screen, user, dismiss, cx),
        Ask::Roles => super::roles::render(screen, dismiss, window, cx),
        Ask::Files(channel) => super::files::render(screen, channel, dismiss, cx),
        Ask::Permissions(channel) => permissions(screen, channel, dismiss, cx),
        Ask::Password { channel, error, .. } => password(screen, &channel, error, dismiss, cx),
    }
}

/// Someone's nickname on this server: one's own, or another person's with
/// the permission for it.
fn nickname(
    screen: &mut VoiceScreen,
    user: u64,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let field = screen.fields.ask.clone();
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return div().into_any_element();
    };
    let me = view.board.standing.me == user;
    let shown = view.name_of(user).unwrap_or("Someone").to_owned();
    let nicknamed = view.account_behind(user).is_some();
    let account = view.account_behind(user).unwrap_or(&shown).to_owned();
    let typed = invid_core::community::nickname(field.read(cx).value());
    // Nothing to save while it is empty (there is a button to remove it) or
    // as it was.
    let ready = matches!(&typed, Ok(Some(n)) if !nicknamed || *n != shown);
    let note = if me {
        format!("What people see on this server only. Your account name stays {account}.")
    } else {
        format!("What people see on this server only. Their account name stays {account}.")
    };
    let (note, tone) = match typed {
        Err(words) => (words.to_owned(), theme::DANGER_TEXT),
        Ok(_) => (note, theme::TEXT_3),
    };
    let title = if me {
        "Change nickname".into()
    } else {
        format!("Change nickname for {shown}")
    };
    let mut dialog = Dialog::new("vask-nickname", title, dismiss)
        .autofocus(&field.focus_handle(cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(6.))
                .child(super::screen::field_label("Nickname"))
                .child(field)
                .child(
                    div()
                        .pt(theme::sp(6.))
                        .text_size(theme::TEXT_META)
                        .text_color(tone)
                        .child(note),
                ),
        );
    if nicknamed {
        dialog = dialog.footer(
            Button::new("vask-nickname-remove", "Remove nickname")
                .ghost()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_nickname(user, None, cx);
                })),
        );
    }
    dialog
        .footer(
            Button::new("vask-cancel", "Cancel")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .footer(
            Button::new("vask-go", "Save")
                .primary()
                .disabled(!ready)
                .on_click(cx.listener(|this, _, w, cx| this.submit_ask(w, cx))),
        )
        .into_any_element()
}

/// Asks for a voice channel's password before joining it, and again
/// after a wrong one. The password is never saved.
fn password(
    screen: &mut VoiceScreen,
    channel: &str,
    error: Option<String>,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let name = screen
        .session
        .read(cx)
        .connected_view()
        .and_then(|v| model::find_channel(&v.channels, channel).map(|c| c.name.to_owned()))
        .unwrap_or_else(|| "This channel".into());
    let leaves = screen.session.read(cx).leaves_words();
    let field = screen.fields.channel_password.clone();
    let empty = field.read(cx).value().is_empty();
    Dialog::new("vask-password", format!("Join {name}"), dismiss)
        .autofocus(&field.focus_handle(cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(6.))
                .child(
                    div()
                        .pb(theme::sp(6.))
                        .text_color(theme::TEXT_2)
                        .child(format!("{name} needs a password to join."))
                        .children(leaves),
                )
                .child(super::screen::field_label("Password"))
                .child(field)
                .when_some(error, |d, error| {
                    d.child(
                        div()
                            .id("vask-password-wrong")
                            .role(gpui::Role::Alert)
                            .pt(theme::sp(6.))
                            .flex()
                            .items_center()
                            .gap(theme::sp(6.))
                            .text_size(theme::TEXT_META)
                            .text_color(theme::DANGER_TEXT)
                            .child(
                                Icon::new("error")
                                    .size(theme::sp(16.))
                                    .color(theme::DANGER_TEXT),
                            )
                            .child(error),
                    )
                }),
        )
        .footer(
            Button::new("vask-password-cancel", "Cancel")
                .ghost()
                .on_click(cx.listener(|this, _, _, cx| close(this, cx))),
        )
        .footer(
            Button::new("vask-password-join", "Join")
                .primary()
                .disabled(empty)
                .on_click(cx.listener(|this, _, _, cx| this.submit_password(cx))),
        )
        .into_any_element()
}

/// A `dl.vinfo` row: the label left, the value right, a rule under it.
fn info_row(label: &'static str, value: AnyElement, n: usize, last: bool) -> impl IntoElement {
    // Chromium's rows come to 38.5px with their rule; laid out in whole
    // pixels they take 39 and 38 in turn, as its did on screen.
    let height = if n.is_multiple_of(2) { 39. } else { 38. } - if last { 1. } else { 0. };
    div()
        .flex()
        .items_baseline()
        .justify_between()
        .gap(theme::sp(16.))
        .py(theme::sp(8.))
        .min_h(theme::sp(height))
        .when(!last, |d| d.border_b_1().border_color(theme::BORDER))
        .child(
            div()
                .flex_none()
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .text_size(theme::sp(14.))
                .text_color(theme::TEXT)
                .text_right()
                .child(value),
        )
}

/// A `.vcode` section's head: a 16px icon and 13px bold title.
pub(super) fn code_title(icon: &'static str, title: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(theme::sp(6.))
        .text_size(theme::TEXT_CONTROL)
        .font_weight(FontWeight::BOLD)
        .child(Icon::new(icon).size(theme::sp(16.)).color(theme::TEXT_3))
        .child(title.into())
}

/// `small.vcode__hint`: 12px.
pub(super) fn code_hint(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(theme::sp(12.))
        .line_height(theme::sp(18.))
        .text_color(theme::TEXT_3)
        .child(text.into())
}

pub(super) fn muted(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(theme::sp(14.))
        .text_color(theme::TEXT_3)
        .child(text.into())
}

/// Client info (1.0.0's `ClientInfoDialog`): a connected person's details
/// and, for oneself, one's devices.
fn client_info(
    screen: &mut VoiceScreen,
    user: u64,
    dismiss: impl Fn(&mut Window, &mut gpui::App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let Some(view) = screen.session.read(cx).connected_view().cloned() else {
        return div().into_any_element();
    };
    let member = view.members.iter().find(|m| m.id == user);
    let name = view.name_of(user).unwrap_or("Someone").to_owned();
    let nickname = view.account_behind(user).is_some().then(|| name.clone());
    let custom = member
        .and_then(|m| m.status_at(super::session::now_ms()))
        .map(|s| super::status::line(&screen.session, &view, s, cx))
        .filter(|s| !s.words.is_empty());
    let info = view.community.info.as_ref().filter(|i| i.id == user);
    // The answer's times keep counting from when it came.
    let since = view
        .community
        .info_at
        .map_or(0, |at| at.elapsed().as_millis() as u64);
    let me = view.board.standing.me == user;
    let devices = view.community.security.own_devices.clone();
    let mut body = div().flex().flex_col();
    match info {
        None => body = body.child(muted("Loading client info…")),
        Some(i) => {
            let none = "Not in a channel";
            let admin = i.admin || member.is_some_and(|m| m.admin);
            let roles: Vec<_> = view
                .community
                .roles
                .iter()
                .filter(|r| {
                    member.is_some_and(|m| m.roles.contains(&r.id)) || (admin && r.id == "admin")
                })
                .collect();
            let roles_value = if roles.is_empty() {
                "None".into_any_element()
            } else {
                let mut wrap = div().flex().flex_wrap().justify_end().gap(theme::sp(4.));
                for r in roles {
                    wrap = wrap.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(6.))
                            .py(theme::sp(1.))
                            .px(theme::sp(8.))
                            .border_1()
                            .border_color(
                                r.colour
                                    .as_deref()
                                    .and_then(style::hex_colour)
                                    .unwrap_or(theme::CONTROL_BORDER),
                            )
                            .rounded_full()
                            .text_size(theme::TEXT_META)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(super::roles::role_dot(r.colour.as_deref()).size(theme::sp(8.)))
                            .child(r.name.clone()),
                    );
                }
                wrap.into_any_element()
            };
            let timeout = member
                .and_then(|m| m.timeout_until)
                .filter(|&t| t > super::session::now_ms());
            // The live roster over the answer, which may be two seconds old.
            let devices_n = member
                .map(|m| u64::from(m.devices))
                .or(i.devices)
                .unwrap_or(1);
            let channel_id = match member {
                Some(m) => m.channel_id.as_ref(),
                None => i.channel_id.as_ref(),
            };
            let channel = channel_id.map(|id| {
                view.channels
                    .iter()
                    .find_map(|row| match row {
                        invid_core::sidebar::Row::Voice {
                            id: found, name, ..
                        }
                        | invid_core::sidebar::Row::Text {
                            id: found, name, ..
                        } if found == id => Some(name.clone()),
                        _ => None,
                    })
                    .unwrap_or_else(|| "A channel you can't see".into())
            });
            // Your own figures are this app's, a second old at most.
            let stats = if me {
                view.community.stats.or(i.stats)
            } else {
                i.stats
            };
            let quality = view.community.quality.get(&user);
            let ping = quality.and_then(|q| q.ping).map(u64::from).or(i.ping);
            let or_none = |f: &dyn Fn(&invid_core::community::MediaStats) -> String| {
                stats.as_ref().map_or_else(|| none.to_owned(), f)
            };
            let mut rows: Vec<(&'static str, AnyElement)> = Vec::new();
            if let Some(nickname) = nickname {
                rows.push(("Nickname", nickname.into_any_element()));
            }
            rows.push((
                "Username",
                member
                    .map_or_else(|| i.username.clone(), |m| m.username.clone())
                    .into_any_element(),
            ));
            if let Some(status) = custom {
                rows.push(("Status", status.wrapped().into_any_element()));
            }
            rows.push(("Roles", roles_value));
            if let Some(t) = timeout {
                rows.push((
                    "Timed out",
                    format!("Until {}", super::menus::until_label(t)).into_any_element(),
                ));
            }
            rows.extend([
                (
                    "Devices",
                    if devices_n > 1 {
                        format!("Connected on {devices_n} devices")
                    } else {
                        "Connected on 1 device".into()
                    }
                    .into_any_element(),
                ),
                (
                    "Channel",
                    channel.unwrap_or_else(|| "None".into()).into_any_element(),
                ),
                (
                    "Connected for",
                    model::duration(i.connected_ms + since).into_any_element(),
                ),
                (
                    "Idle for",
                    model::duration(i.idle_ms + since).into_any_element(),
                ),
            ]);
            // Your own app is known here, even on a server that isn't told.
            let own = me.then(|| (env!("CARGO_PKG_VERSION"), crate::os::name()));
            rows.extend(
                model::app_rows(i, own)
                    .into_iter()
                    .map(|(label, value)| (label, value.into_any_element())),
            );
            rows.extend([
                (
                    "Ping",
                    ping.map_or_else(|| "Measuring…".into(), |p| format!("{p} ms"))
                        .into_any_element(),
                ),
                (
                    "Packet loss",
                    model::packet_loss(
                        stats.as_ref(),
                        quality.and_then(|q| q.loss).filter(|_| !me),
                    )
                    .unwrap_or_else(|| none.to_owned())
                    .into_any_element(),
                ),
                (
                    "Bytes sent",
                    or_none(&|s| model::format_bytes(s.bytes_sent)).into_any_element(),
                ),
                (
                    "Bytes received",
                    or_none(&|s| model::format_bytes(s.bytes_received)).into_any_element(),
                ),
                (
                    "Bandwidth, last second",
                    or_none(&|s| {
                        format!(
                            "{}/s sent · {}/s received",
                            model::format_bytes(s.rate_sent as u64),
                            model::format_bytes(s.rate_received as u64)
                        )
                    })
                    .into_any_element(),
                ),
                (
                    "Voice codec",
                    or_none(&|s| {
                        if s.voice_bitrate > 0 {
                            format!(
                                "Opus, up to {} kbps",
                                (s.voice_bitrate as f64 / 1000.).round()
                            )
                        } else {
                            "Opus, microphone closed".into()
                        }
                    })
                    .into_any_element(),
                ),
            ]);
            let count = rows.len();
            for (n, (label, value)) in rows.into_iter().enumerate() {
                body = body.child(info_row(label, value, n, n + 1 == count));
            }
        }
    }

    // One's devices (`OwnDevices`).
    if me {
        let mut own = div()
            .flex()
            .flex_col()
            .gap(theme::sp(8.))
            .mt(theme::sp(16.))
            .pt(theme::sp(14.))
            .border_t_1()
            .border_color(theme::BORDER)
            .child(code_title("devices", "Your devices on this server"));
        if devices.is_empty() {
            own = own.child(muted("None registered yet."));
        } else {
            let count = devices.len();
            for (i, d) in devices.iter().enumerate() {
                let id = d.device_id.clone();
                let added = invid_core::local_time::date_time(d.created_at as i64);
                let body_text = format!(
                    "Remove the device added {added}? It won't get keys for new messages or voice on this server. If it connects again it is added back as a new device."
                );
                own = own.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(theme::sp(16.))
                        .min_h(theme::sp(36.))
                        .py(theme::sp(4.))
                        .when(i + 1 < count, |d| {
                            d.border_b_1().border_color(theme::BORDER)
                        })
                        .child(
                            div()
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_3)
                                .child(format!("Added {added}")),
                        )
                        .child(if d.current {
                            div()
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_3)
                                .child("This computer")
                                .into_any_element()
                        } else {
                            Button::new(("vdevice-remove", i), "Remove")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_confirm(
                                        Confirm {
                                            title: "Remove device".into(),
                                            body: body_text.clone().into(),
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
        own = own.child(code_hint(
            "Devices unseen for 90 days are removed by the server.",
        ));
        body = body.child(own);
    }
    Dialog::new("vinfo", format!("Client info: {name}"), dismiss)
        .child(body)
        .footer(
            Button::new("vinfo-close", "Close")
                .primary()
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
    use super::roles::{ADMIN, EVERYONE, can_touch, ranked, role_dot};
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return div().into_any_element();
    };
    // The list follows the server: someone else may change their roles
    // meanwhile; someone offline follows the known list instead.
    let online = view.members.iter().find(|m| m.id == user);
    let known = view
        .community
        .known
        .iter()
        .flatten()
        .find(|k| k.user_id == user);
    let held: Vec<String> = online
        .map(|m| m.roles.clone())
        .or_else(|| known.map(|k| k.role_ids.clone()))
        .unwrap_or_default();
    let admin = online.is_some_and(|m| m.admin)
        || known.is_some_and(|k| k.role_ids.iter().any(|r| r == ADMIN));
    let name = view.name_of(user).unwrap_or_default().to_owned();
    let standing = &view.board.standing;
    let roles: Vec<_> = ranked(&view.community.roles)
        .into_iter()
        .filter(|r| r.id != EVERYONE)
        .collect();
    let mut body = div().flex().flex_col().gap(theme::sp(2.));
    if roles.len() <= 1 {
        body = body.child(
            div()
                .text_color(theme::TEXT_3)
                .text_size(theme::TEXT_CONTROL)
                .pb(theme::sp(8.))
                .child(
                    "There are no roles to give yet. Create them under Roles, in the server menu.",
                ),
        );
    }
    let mut list = div()
        .id("vmember-roles-list")
        .flex()
        .flex_col()
        .gap(theme::sp(2.))
        .role(gpui::Role::List)
        .aria_label(format!("{name}'s roles"));
    for (i, role) in roles.iter().enumerate() {
        let is_admin_role = role.id == ADMIN;
        let on = if is_admin_role {
            admin
        } else {
            held.contains(&role.id)
        };
        let locked = if is_admin_role {
            !model::is_admin(standing)
        } else {
            !can_touch(standing, role)
        };
        let rid = role.id.clone();
        let current = held.clone();
        list = list.child(
            div()
                .id(("vmember-role", i))
                .flex()
                .items_center()
                .gap(theme::sp(10.))
                .py(theme::sp(6.))
                .when(locked, |d| {
                    d.tooltip(crate::ui::tooltip(
                        "This role is at or above your highest role.",
                    ))
                })
                .child(
                    Checkbox::new(("vrole", i), on, role.name.clone())
                        .lead(role_dot(role.colour.as_deref()))
                        .disabled(locked)
                        .on_change(style::owned(cx.listener(
                            move |this, checked: &bool, _, cx| {
                                let request = if rid == ADMIN {
                                    Request::MemberAdmin(user, *checked)
                                } else {
                                    let mut next = current.clone();
                                    next.retain(|r| r != &rid && r != ADMIN && r != EVERYONE);
                                    if *checked {
                                        next.push(rid.clone());
                                    }
                                    Request::MemberRoles(user, next)
                                };
                                this.session.update(cx, |s, _| s.request(request));
                            },
                        ))),
                ),
        );
    }
    Dialog::new("vmember-roles", format!("Roles: {name}"), dismiss)
        .child(body.child(list))
        .footer(
            Button::new("vmember-roles-close", "Done")
                .primary()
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
            if voice_only && !c.voice || !view.community.server.offers(key) {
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

/// One labelled 0 to 200% slider in a member's volume dialog.
fn volume_row(
    id: &'static str,
    label: &'static str,
    level: f32,
    on_change: impl Fn(&f32, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(theme::sp(12.))
        .child(
            div()
                .w(theme::sp(56.))
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_2)
                .child(label),
        )
        .child(
            div().flex_1().child(
                Slider::new(id, level * 100., 0., 200.)
                    .step(5.)
                    .label(label)
                    .on_change(style::owned(on_change)),
            ),
        )
        .child(
            div()
                .w(theme::sp(48.))
                .text_right()
                .child(format!("{}%", (level * 100.).round())),
        )
}
