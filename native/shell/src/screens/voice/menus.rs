//! The right-click menus of Voice mode (`menus.ts`): a channel, a category,
//! a person, a channel's notifications and a person's time-out.
use super::{
    model::{self, CategoryAction, ChannelAction, MemberAction, MenuEntry},
    screen::{Ask, ConfirmRun, TextAsk, TextRun, VoiceScreen},
    session,
};
use crate::ui::{Confirm, context_menu::Item};
use gpui::{App, Context, Entity, Window};
use invid_core::{
    audio_profile::AudioPrefs,
    moderation::Action,
    voice::Command,
    voice_settings::{NotifyLevel, ServerNotify},
};
use std::rc::Rc;

type Run<A> = Rc<dyn Fn(A, &mut Window, &mut App)>;

/// A menu from the rules in `model` as right-click menu items.
pub fn items<A: Copy + 'static>(entries: Vec<MenuEntry<A>>, run: Run<A>) -> Vec<Item> {
    entries
        .into_iter()
        .map(|e| match e {
            MenuEntry::Rule => Item::Separator,
            MenuEntry::Item {
                action,
                icon,
                label,
                danger,
                disabled,
                hint,
            } => {
                let run = run.clone();
                let mut item = Item::action(label, move |w, cx| run(action, w, cx))
                    .icon(icon)
                    .danger(danger)
                    .disabled(disabled);
                if let Some(h) = hint {
                    item = item.hint(h);
                }
                item
            }
        })
        .collect()
}

fn at_pointer(window: &Window) -> gpui::Point<gpui::Pixels> {
    window.mouse_position()
}

pub fn channel_items(screen: &VoiceScreen, id: &str, cx: &mut Context<VoiceScreen>) -> Vec<Item> {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return Vec::new();
    };
    let Some(c) = model::find_channel(&view.channels, id) else {
        return Vec::new();
    };
    let entries = model::channel_menu(&model::ChannelMenu {
        voice: c.voice,
        mine: view.voice.channel.as_deref() == Some(id),
        may_join: c.allowed,
        service_running: view.community.service == invid_core::community::Service::Running,
        manage: model::has(&view.board.standing, "channel.manage"),
        is_default: c.details.is_default,
        afk_feature: view.community.server.has("channel.afk"),
        is_afk: c.details.afk.is_some(),
        has_password: c.details.has_password,
        invite: super::invites::may_invite(view),
        unread: view.text.badges.contains_key(id),
        muted: session
            .profile()
            .is_some_and(|p| p.server_notify(&view.community.server.id).channel(id).muted),
    });
    let name = c.name.to_owned();
    let id = id.to_owned();
    let this = cx.entity();
    items(
        entries,
        Rc::new(move |action, window, cx| {
            let (id, name) = (id.clone(), name.clone());
            this.update(cx, |screen, cx| match action {
                ChannelAction::MarkRead => {
                    screen.chat.update(cx, |c, cx| c.marked_read(&id, cx));
                    screen.session.read(cx).send(Command::MarkChannelRead(id))
                }
                ChannelAction::Mute => change_notify(screen, cx, |p| {
                    let own = p.channels.entry(id.clone()).or_default();
                    own.muted = !own.muted;
                }),
                ChannelAction::Join => screen.session.update(cx, |s, cx| s.join(id, cx)),
                ChannelAction::Leave => screen.session.read(cx).send(Command::Leave),
                ChannelAction::Files => screen.open_ask(Ask::Files(id), window, cx),
                ChannelAction::Notifications => {
                    let items = notification_items(screen, &id, cx);
                    crate::ui::context_menu::open(at_pointer(window), items, window, cx);
                }
                ChannelAction::Invite => screen.open_ask(Ask::Invite(Some(id)), window, cx),
                ChannelAction::Edit => screen.open_ask(Ask::Channel(id), window, cx),
                ChannelAction::Permissions => screen.open_ask(Ask::Permissions(id), window, cx),
                ChannelAction::MakeDefault => {
                    super::channels::make_default(screen.session.read(cx), id)
                }
                ChannelAction::MakeAfk => {
                    super::channels::set_afk(screen.session.read(cx), id, true)
                }
                ChannelAction::StopAfk => {
                    super::channels::set_afk(screen.session.read(cx), id, false)
                }
                ChannelAction::Delete => screen.open_confirm(
                    Confirm {
                        title: "Delete channel".into(),
                        body: format!(
                            "Delete {name} and its text history? Anyone inside is moved out."
                        )
                        .into(),
                        label: "Delete".into(),
                    },
                    ConfirmRun::DeleteChannel(id),
                    cx,
                ),
            });
        }),
    )
}

/// Changes the connected server's notification settings on this computer.
pub fn change_notify(screen: &VoiceScreen, cx: &App, change: impl FnOnce(&mut ServerNotify)) {
    let session = screen.session.read(cx);
    let (Some(view), Some(profile)) = (session.connected_view(), session.profile()) else {
        return;
    };
    let mut prefs = profile.server_notify(&view.community.server.id);
    change(&mut prefs);
    session.send(Command::Notify(prefs));
}

/// Marks every channel of the connected server read.
pub fn mark_server_read(screen: &VoiceScreen, cx: &mut App) {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return;
    };
    for channel in view.text.badges.keys() {
        session.send(Command::MarkChannelRead(channel.clone()));
    }
    // Everything is read: the open channel's unread line goes too.
    screen.chat.update(cx, |c, cx| c.forget_unread_line(cx));
}

/// The channel's notification level and mute, in place of the channel menu
/// (`notificationsMenu`).
pub fn notification_items(
    screen: &VoiceScreen,
    id: &str,
    cx: &mut Context<VoiceScreen>,
) -> Vec<Item> {
    let session = screen.session.read(cx);
    let (Some(view), Some(profile)) = (session.connected_view(), session.profile().cloned()) else {
        return Vec::new();
    };
    let server = view.community.server.id.clone();
    let prefs = profile.server_notify(&server);
    let own = prefs.channels.get(id).cloned().unwrap_or_default();
    let session_entity = screen.session.clone();
    let apply = move |change: Rc<dyn Fn(&mut ServerNotify)>| {
        let session_entity = session_entity.clone();
        let profile = profile.clone();
        let server = server.clone();
        move |_: &mut Window, cx: &mut App| {
            let mut prefs = profile.server_notify(&server);
            change(&mut prefs);
            session_entity.read(cx).send(Command::Notify(prefs));
        }
    };
    let server_level = match prefs.level {
        NotifyLevel::All => "All",
        NotifyLevel::Mentions => "@mentions",
        NotifyLevel::Nothing => "Nothing",
    };
    let mut out = Vec::new();
    for (level, label) in [
        (None, "Default"),
        (Some(NotifyLevel::All), "All messages"),
        (Some(NotifyLevel::Mentions), "Only @mentions"),
        (Some(NotifyLevel::Nothing), "Nothing"),
    ] {
        let channel = id.to_owned();
        let mut item = Item::action(
            label,
            apply(Rc::new(move |p: &mut ServerNotify| {
                p.channels.entry(channel.clone()).or_default().level = level;
            })),
        )
        .icon(if own.level == level {
            "radio_button_checked"
        } else {
            "radio_button_unchecked"
        });
        if level.is_none() {
            item = item.hint(format!("Server: {server_level}"));
        }
        out.push(item);
    }
    out.push(Item::Separator);
    let channel = id.to_owned();
    let muted = own.muted;
    out.push(
        Item::action(
            if muted {
                "Unmute channel"
            } else {
                "Mute channel"
            },
            apply(Rc::new(move |p: &mut ServerNotify| {
                p.channels.entry(channel.clone()).or_default().muted = !muted;
            })),
        )
        .icon(if muted {
            "notifications_active"
        } else {
            "notifications_off"
        }),
    );
    out
}

pub fn category_items(
    screen: &VoiceScreen,
    id: String,
    name: String,
    cx: &mut Context<VoiceScreen>,
) -> Vec<Item> {
    let _ = screen;
    let this = cx.entity();
    items(
        model::category_menu(),
        Rc::new(move |action, window, cx| {
            let (id, name) = (id.clone(), name.clone());
            this.update(cx, |screen, cx| match action {
                CategoryAction::Edit => screen.open_ask(Ask::Category(id), window, cx),
                CategoryAction::Delete => screen.open_confirm(
                    Confirm {
                        title: "Delete category".into(),
                        body: format!(
                            "Delete {name}? Its channels stay and move out of the category."
                        )
                        .into(),
                        label: "Delete".into(),
                    },
                    ConfirmRun::DeleteCategory(id),
                    cx,
                ),
            });
        }),
    )
}

/// A time like 1.0.0's `untilLabel`: the clock today, else the day too.
pub fn until_label(at_ms: u64) -> String {
    use invid_core::local_time;
    let at = (at_ms / 1000) as i64;
    let now = (session::now_ms() / 1000) as i64;
    if local_time::same_day(at, now) {
        local_time::clock_time(at)
    } else {
        local_time::message_time(at)
    }
}

pub fn member_items(
    screen: &VoiceScreen,
    id: u64,
    offline: bool,
    cx: &mut Context<VoiceScreen>,
) -> Vec<Item> {
    let session = screen.session.read(cx);
    let Some(view) = session.connected_view() else {
        return Vec::new();
    };
    let audio: AudioPrefs = (*view.voice.audio).clone();
    let online = view.members.iter().find(|m| m.id == id).cloned();
    let known = view
        .community
        .known
        .iter()
        .flatten()
        .find(|m| m.user_id == id)
        .cloned();
    let (name, roles, admin, channel, server_muted, timeout) = match (&online, &known) {
        (Some(m), _) => (
            m.shown().to_owned(),
            m.roles.clone(),
            m.admin,
            m.channel_id.clone(),
            m.server_muted,
            m.timeout_until,
        ),
        (None, Some(k)) => (
            k.shown().to_owned(),
            k.role_ids.clone(),
            false,
            None,
            false,
            k.timeout_until,
        ),
        _ => return Vec::new(),
    };
    let me = view.board.standing.me;
    let away_now = view.voice.away != invid_core::away::Status::Here;
    let until = timeout
        .filter(|_| session::timed_out(timeout))
        .map(until_label);
    let entries = model::member_menu(&model::MemberMenu {
        standing: &view.board.standing,
        target: id,
        roles: &roles,
        admin,
        offline,
        muted_for_me: audio.muted_users.contains(&id),
        away_now,
        server_muted,
        target_channel: channel.as_deref(),
        my_channel: view.voice.channel.as_deref(),
        timed_out_until: until,
        nicknames: view.community.server.has("member.nickname"),
        status: (view.community.server.has("member.status"))
            .then_some(view.community.status.is_some()),
    });
    let _ = me;
    let my_channel = view.voice.channel.clone();
    let this = cx.entity();
    items(
        entries,
        Rc::new(move |action, window, cx| {
            let name = name.clone();
            let my_channel = my_channel.clone();
            let audio = audio.clone();
            this.update(cx, |screen, cx| {
                let send = |screen: &VoiceScreen, cx: &mut Context<VoiceScreen>, action: Action| {
                    screen
                        .session
                        .read(cx)
                        .send(Command::Moderate { user: id, action });
                };
                let reason = |title: String, run: TextRun| {
                    Ask::Text(TextAsk {
                        title,
                        label: "Reason (optional)".into(),
                        action: match run {
                            TextRun::Kick(_) => "Kick".into(),
                            _ => "Ban".into(),
                        },
                        optional: true,
                        max: 200,
                        run,
                        value: String::new(),
                        note: None,
                    })
                };
                match action {
                    MemberAction::Info => {
                        screen.session.update(cx, |s, _| {
                            s.request(invid_core::community::Request::Info(id));
                        });
                        screen.open_ask(Ask::Info(id), window, cx);
                    }
                    MemberAction::Profile => {
                        cx.open_url(&format!("https://invid.au/profile/{id}"));
                    }
                    MemberAction::MuteForMe | MemberAction::UnmuteForMe => {
                        let mut a = audio;
                        if action == MemberAction::MuteForMe {
                            a.muted_users.insert(id);
                        } else {
                            a.muted_users.remove(&id);
                        }
                        screen.session.read(cx).send(Command::Audio(a));
                    }
                    MemberAction::Nickname => screen.open_ask(Ask::Nickname(id), window, cx),
                    MemberAction::Status => screen.open_ask(Ask::Status, window, cx),
                    MemberAction::Volume => screen.open_ask(Ask::Volume(id), window, cx),
                    MemberAction::Poke => screen.open_ask(
                        Ask::Text(TextAsk {
                            title: format!("Poke {name}"),
                            label: "Note (optional)".into(),
                            action: "Poke".into(),
                            optional: true,
                            max: invid_core::moderation::NOTE_MAX,
                            run: TextRun::Poke(id, name),
                            value: String::new(),
                            note: None,
                        }),
                        window,
                        cx,
                    ),
                    MemberAction::SetAway => screen.open_ask(
                        Ask::Text(TextAsk {
                            title: "Set away".into(),
                            label: "Away message (optional)".into(),
                            action: "Go away".into(),
                            optional: true,
                            max: 80,
                            run: TextRun::Away,
                            value: String::new(),
                            note: None,
                        }),
                        window,
                        cx,
                    ),
                    MemberAction::ComeBack => screen
                        .session
                        .read(cx)
                        .send(Command::Away(invid_core::away::Status::Here, false)),
                    MemberAction::MoveHere => send(screen, cx, Action::Move(my_channel)),
                    MemberAction::RemoveFromChannel => send(screen, cx, Action::Move(None)),
                    MemberAction::ServerMute => send(screen, cx, Action::ServerMute(!server_muted)),
                    MemberAction::Timeout => {
                        let items =
                            timeout_items(this_entity(cx), id, &name, session::timed_out(timeout));
                        crate::ui::context_menu::open(at_pointer(window), items, window, cx);
                    }
                    MemberAction::Roles => screen.open_ask(Ask::MemberRoles(id), window, cx),
                    MemberAction::Kick => screen.open_ask(
                        reason(format!("Kick {name}"), TextRun::Kick(id)),
                        window,
                        cx,
                    ),
                    MemberAction::Ban => {
                        screen.open_ask(reason(format!("Ban {name}"), TextRun::Ban(id)), window, cx)
                    }
                }
            });
        }),
    )
}

fn this_entity(cx: &mut Context<VoiceScreen>) -> Entity<VoiceScreen> {
    cx.entity()
}

/// Time-out lengths, a custom length, and removing one (`timeoutMenu`).
fn timeout_items(this: Entity<VoiceScreen>, id: u64, name: &str, out: bool) -> Vec<Item> {
    let mut items: Vec<Item> = model::TIMEOUTS
        .iter()
        .map(|&(label, minutes)| {
            let this = this.clone();
            Item::action(label, move |_, cx| {
                this.read(cx).session.read(cx).send(Command::Moderate {
                    user: id,
                    action: Action::Timeout(minutes),
                });
            })
            .icon("timer")
        })
        .collect();
    let custom = this.clone();
    let name = name.to_owned();
    items.push(
        Item::action("Custom…", move |window, cx| {
            let name = name.clone();
            custom.update(cx, |s, cx| {
                s.open_ask(
                    Ask::Text(TextAsk {
                        title: format!("Time out {name}"),
                        label: "Minutes (1 to 10080)".into(),
                        action: "Time out".into(),
                        optional: false,
                        max: 5,
                        run: TextRun::Timeout(id),
                        value: String::new(),
                        note: None,
                    }),
                    window,
                    cx,
                )
            });
        })
        .icon("edit"),
    );
    if out {
        items.push(Item::Separator);
        items.push(
            Item::action("Remove time-out", move |_, cx| {
                this.read(cx).session.read(cx).send(Command::Moderate {
                    user: id,
                    action: Action::Timeout(0),
                });
            })
            .icon("hourglass_empty"),
        );
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, TestAppContext};

    #[gpui::test]
    fn mark_server_as_read_marks_every_channel_with_a_badge(cx: &mut TestAppContext) {
        use invid_core::text::Badge;
        cx.update(crate::ui::init);
        let (screen, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session("voice-server", cx);
            VoiceScreen::new(session, window, cx)
        });
        let screen: Entity<VoiceScreen> = screen;
        screen.update(cx, |s, cx| {
            s.session.update(cx, |session, _| {
                let text = &mut session.live.as_mut().unwrap().view.as_mut().unwrap().text;
                let mut badges = std::collections::HashMap::new();
                for (channel, unread) in [("lobby", 2), ("gaming", 1)] {
                    badges.insert(
                        channel.to_owned(),
                        Badge {
                            unread,
                            ..Default::default()
                        },
                    );
                }
                text.badges = std::sync::Arc::new(badges);
            });
            mark_server_read(s, cx);
            let mut marked = s.session.read(cx).marked.borrow().clone();
            marked.sort();
            assert_eq!(marked, ["gaming", "lobby"]);
        });
    }
}
