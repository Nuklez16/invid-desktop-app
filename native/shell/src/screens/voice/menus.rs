//! The right-click menus of Voice mode (`menus.ts`): a server, a channel, a
//! category, a person, a channel's notifications and a person's time-out.
use super::{
    model::{self, CategoryAction, ChannelAction, MemberAction, MenuEntry},
    screen::{Ask, ConfirmRun, TextAsk, TextRun, VoiceScreen},
    session::{self, Live, ServerState},
};
use crate::ui::{Confirm, context_menu::Item};
use gpui::{App, Context, Entity, Window};
use invid_core::{
    audio_profile::AudioPrefs,
    bookmark_layout::Spot,
    moderation::Action,
    text::AuthorKind,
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
        webhooks: super::webhooks::may_manage(view),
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
                ChannelAction::Leave => screen.session.read(cx).leave_here(),
                ChannelAction::Files => screen.open_ask(Ask::Files(id), window, cx),
                ChannelAction::Notifications => {
                    let items = notification_items(screen, &id, cx);
                    crate::ui::context_menu::open(at_pointer(window), items, window, cx);
                }
                ChannelAction::Invite => screen.open_ask(Ask::Invite(Some(id)), window, cx),
                ChannelAction::Edit => screen.open_ask(Ask::Channel(id), window, cx),
                ChannelAction::Permissions => screen.open_ask(Ask::Permissions(id), window, cx),
                ChannelAction::Webhooks => screen.open_webhooks(id, window, cx),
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

/// Changes the notification settings of the server on screen, on this
/// computer.
fn change_notify(screen: &VoiceScreen, cx: &App, change: impl FnOnce(&mut ServerNotify)) {
    let address = screen.session.read(cx).viewed_address();
    change_notify_of(screen, &address, cx, change);
}

fn change_notify_of(
    screen: &VoiceScreen,
    address: &str,
    cx: &App,
    change: impl FnOnce(&mut ServerNotify),
) {
    let session = screen.session.read(cx);
    let view = session.connection(address).and_then(Live::now);
    let (Some(view), Some(profile)) = (view, session.profile()) else {
        return;
    };
    let mut prefs = profile.server_notify(&view.community.server.id);
    change(&mut prefs);
    session.send_to(address, Command::Notify(prefs));
}

/// Marks every channel of a connected server read.
fn mark_server_read(screen: &VoiceScreen, address: &str, cx: &mut App) {
    let session = screen.session.read(cx);
    let Some(view) = session.connection(address).and_then(Live::now) else {
        return;
    };
    for channel in view.text.badges.keys() {
        session.send_to(address, Command::MarkChannelRead(channel.clone()));
    }
    // Everything is read: the open channel's unread line goes too.
    if session.viewed_address() == address {
        screen.chat.update(cx, |c, cx| c.forget_unread_line(cx));
    }
}

/// What a click does for a server that isn't connected, or is being won
/// back: the button of its row in All servers and an item of its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Remedy {
    Connect,
    /// Asks it again whether it is there, or tries its Connection now.
    TryAgain,
    /// Shows its page, which asks for its password.
    Password,
    /// Shows its page, with the certificate it presents.
    Certificate,
    /// Shows its page, which says what can be done.
    Look,
}

impl Remedy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connect => "Connect",
            Self::TryAgain => "Try again",
            Self::Password => "Enter password",
            Self::Certificate => "Check certificate",
            Self::Look => "See what's wrong",
        }
    }

    /// Whether its words are long ones.
    pub fn asks(self) -> bool {
        !matches!(self, Self::Connect | Self::TryAgain)
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Connect => "link",
            Self::TryAgain => "refresh",
            Self::Password => "lock",
            Self::Certificate => "gpp_maybe",
            Self::Look => "info",
        }
    }
}

/// What can be done about a server; None while it is connected or being
/// connected for the first time.
pub fn remedy(session: &session::VoiceSession, address: &str) -> Option<Remedy> {
    use model::{Ended, Phase};
    if let Some(live) = session.connection(address) {
        return matches!(live.phase, Some(Phase::Reconnecting(_))).then_some(Remedy::TryAgain);
    }
    Some(match session.ended_at(address).map(|e| &e.why) {
        Some(Ended::Password(_)) => Remedy::Password,
        Some(Ended::Untrusted(_) | Ended::Certificate(_)) => Remedy::Certificate,
        Some(Ended::Identity | Ended::DeviceKeys(_)) => Remedy::Look,
        Some(Ended::GaveUp(_)) => Remedy::TryAgain,
        Some(_) => Remedy::Connect,
        None if session.checked(address).is_some_and(|a| a.unreachable()) => Remedy::TryAgain,
        None => Remedy::Connect,
    })
}

/// A server's menu, wherever it opens: the rail, All servers, the sidebar's
/// header and the bookmark manager. What it does is for the server at
/// `address`, wherever its bookmark moved while the menu was open.
pub fn server_items(
    screen: &VoiceScreen,
    this: &Entity<VoiceScreen>,
    address: &str,
    cx: &App,
) -> Vec<Item> {
    let session = screen.session.read(cx);
    if !session.saved.iter().any(|s| s.address == address) {
        return Vec::new();
    }
    let act = {
        let (this, address) = (this.downgrade(), address.to_owned());
        move |label: &'static str,
              icon: &'static str,
              run: fn(&mut VoiceScreen, &str, &mut Window, &mut Context<VoiceScreen>)| {
            let (this, address) = (this.clone(), address.clone());
            Item::action(label, move |window, cx| {
                let _ = this.update(cx, |screen, cx| run(screen, &address, window, cx));
            })
            .icon(icon)
        }
    };
    let signal = session.server_signal(address);
    let mut out = vec![Item::heading(session.name_of_server(address))];

    if !screen.shows(address, cx) {
        out.push(act("Open server", "visibility", |s, address, _, cx| {
            s.go_to_server(address, cx)
        }));
    }
    if let Some(remedy) = remedy(session, address) {
        out.push(act(
            remedy.label(),
            remedy.icon(),
            |s, address, window, cx| s.remedy(address, window, cx),
        ));
    }
    if let Some(view) = session.connection(address).and_then(Live::now) {
        let muted = session
            .profile()
            .is_some_and(|p| p.server_notify(&view.community.server.id).muted);
        if super::invites::may_invite(view) {
            out.push(act(
                "Invite people…",
                "person_add",
                |s, address, w, cx| {
                    s.go_to_server(address, cx);
                    s.open_ask(Ask::Invite(None), w, cx);
                },
            ));
        }
        out.push(
            act(
                "Mark server as read",
                "mark_chat_read",
                |s, address, _, cx| {
                    mark_server_read(s, address, cx);
                    cx.notify();
                },
            )
            .disabled(view.text.badges.is_empty()),
        );
        out.push(if muted {
            act(
                "Unmute server",
                "notifications_active",
                |s, address, _, cx| {
                    change_notify_of(s, address, cx, |p| p.muted = false);
                    cx.notify();
                },
            )
        } else {
            act("Mute server", "notifications_off", |s, address, _, cx| {
                change_notify_of(s, address, cx, |p| p.muted = true);
                cx.notify();
            })
        });
    }
    out.push(Item::Separator);

    let stays = session.stays(address);
    out.push(
        act("Stay connected", "sync", |s, address, _, cx| {
            s.session.update(cx, |s, cx| {
                let on = s.stays(address);
                s.set_stays(address, !on, cx)
            })
        })
        .ticked(stays)
        .tooltip("Invid Desktop keeps this server connected whenever it's running."),
    );
    {
        let (this, address) = (this.downgrade(), address.to_owned());
        out.push(
            Item::submenu("Move to folder", move |_, cx| {
                (this.upgrade()).map_or_else(Vec::new, |this| folder_items(&this, &address, cx))
            })
            .icon("folder"),
        );
    }
    out.push(act("Edit bookmark…", "edit", |s, address, window, cx| {
        s.edit_bookmark(address, window, cx)
    }));

    if let Some(view) = session.connection(address).and_then(Live::now) {
        if super::server_settings::may_open(view) {
            out.push(Item::Separator);
            out.push(act("Server settings", "settings", |s, address, w, cx| {
                s.open_server_settings(address, None, w, cx)
            }));
        } else if !view.board.standing.admin {
            out.push(Item::Separator);
            out.push(Item::heading("Manage this server"));
            out.push(act(
                "Use privilege key",
                "verified_user",
                |s, address, w, cx| {
                    s.go_to_server(address, cx);
                    let ask = TextAsk {
                        title: "Use privilege key".into(),
                        label: "Privilege key".into(),
                        action: "Redeem".into(),
                        optional: false,
                        max: 64,
                        run: TextRun::PrivilegeKey,
                        value: String::new(),
                        note: None,
                    };
                    s.open_ask(Ask::Text(ask), w, cx);
                },
            ));
        }
    }
    out.push(Item::Separator);
    // Leaving voice is the voice bar's.
    if session.connection(address).is_some() && !signal.voice {
        out.push(
            act(
                "Disconnect from this server",
                "link_off",
                |s, address, _, cx| s.session.update(cx, |s, cx| s.disconnect(address, cx)),
            )
            .tooltip("Until you connect again, or Invid Desktop opens again."),
        );
    }
    out.push(
        act("Remove bookmark", "bookmark_remove", |s, address, _, cx| {
            s.come_forward(cx);
            s.ask_remove(address, cx)
        })
        .danger(true),
    );
    if session
        .connection(address)
        .and_then(Live::now)
        .is_some_and(|view| view.community.server.has("member.leave"))
    {
        out.push(
            act("Leave server", "logout", |s, address, _, cx| {
                s.go_to_server(address, cx);
                s.ask_leave(address, cx)
            })
            .danger(true),
        );
    }
    if !screen.has_rail(cx) {
        out.push(Item::Separator);
        out.extend(rail_items(screen, this, cx));
    }
    out
}

/// "Move to folder": the folders in the menu's place, and the way back.
fn folder_items(this: &Entity<VoiceScreen>, address: &str, cx: &App) -> Vec<Item> {
    let session = this.read(cx).session.read(cx);
    let at = session.saved.iter().position(|s| s.address == address);
    let folders = session.tree().folders;
    let current = at.and_then(|at| {
        (folders.iter())
            .find(|(_, items)| items.contains(&at))
            .map(|(f, _)| f.id.clone())
    });
    let back = {
        let (this, address) = (this.clone(), address.to_owned());
        Item::leads_to("Back", move |_, cx| {
            server_items(this.read(cx), &this, &address, cx)
        })
        .icon("arrow_back")
    };
    let mut out = vec![back, Item::heading("Move to folder")];
    let places = (folders.into_iter())
        .map(|(f, _)| (Some(f.id), f.name, "folder"))
        .chain([(None, "Not in a folder".to_owned(), "folder_off")]);
    for (id, name, icon) in places {
        let here = id == current;
        let (this, address) = (this.downgrade(), address.to_owned());
        out.push(
            Item::action(name, move |_, cx| {
                let spot = Spot::End(id.clone());
                // Where it is already, it keeps its place in the folder.
                if !here {
                    let _ = this.update(cx, |s, cx| s.move_to(address.clone(), spot, cx));
                }
            })
            .icon(icon)
            .ticked(here),
        );
    }
    out
}

/// The + button's menu: another server, a folder, the manager.
pub fn add_items(screen: &VoiceScreen, this: &Entity<VoiceScreen>, cx: &App) -> Vec<Item> {
    let full = screen.session.read(cx).saved.len() >= super::bookmarks::MAX;
    let act = |label: &'static str,
               icon: &'static str,
               run: fn(&mut VoiceScreen, &mut Window, &mut Context<VoiceScreen>)| {
        let this = this.downgrade();
        Item::action(label, move |window, cx| {
            let _ = this.update(cx, |screen, cx| {
                screen.come_forward(cx);
                run(screen, window, cx)
            });
        })
        .icon(icon)
    };
    let mut connect = act("Connect to a server…", "link", |s, window, cx| {
        s.open_connect(None, window, cx)
    })
    .disabled(full);
    if full {
        connect = connect.tooltip(super::bookmarks::FULL);
    }
    vec![
        connect,
        act("New folder…", "create_new_folder", |s, window, cx| {
            s.open_bookmarks(window, cx);
            s.add_folder(window, cx)
        }),
        act("Manage bookmarks…", "bookmarks", |s, window, cx| {
            s.open_bookmarks(window, cx)
        }),
    ]
}

/// What the rail is for, where there is none (signed out).
fn rail_items(screen: &VoiceScreen, this: &Entity<VoiceScreen>, cx: &App) -> Vec<Item> {
    let all = {
        let this = this.downgrade();
        Item::action("All servers", move |window, cx| {
            let _ = this.update(cx, |s, cx| s.open_browse(window, cx));
        })
        .icon("grid_view")
    };
    std::iter::once(all)
        .chain(add_items(screen, this, cx))
        .collect()
}

/// The sidebar header's menu: of the server on screen or, with no bookmark
/// yet, for adding one.
pub fn header_items(screen: &VoiceScreen, this: &Entity<VoiceScreen>, cx: &App) -> Vec<Item> {
    let address = screen.session.read(cx).viewed_address();
    let items = server_items(screen, this, &address, cx);
    if items.is_empty() {
        return add_items(screen, this, cx);
    }
    items
}

/// How a server is, in words that follow its name: "connected, in voice, 3
/// unread mentions", or "unread messages" where none is a mention.
pub fn state_words(session: &session::VoiceSession, address: &str) -> String {
    use model::Ended;
    let signal = session.server_signal(address);
    let state = match signal.state {
        ServerState::Connected => "connected",
        ServerState::Waiting => match session.connection(address).map(|l| &l.phase) {
            Some(Some(model::Phase::Reconnecting(_))) => "reconnecting",
            _ => "connecting",
        },
        ServerState::Offline => "waiting for internet",
        ServerState::Needs => match session.ended_at(address).map(|e| &e.why) {
            Some(Ended::Password(_)) => "needs password",
            Some(Ended::Untrusted(_)) => "not trusted yet",
            Some(Ended::Certificate(_)) => "certificate changed",
            Some(Ended::Identity) => "identity changed",
            _ => "needs new keys",
        },
        ServerState::Lost => "connection lost",
        ServerState::Off => "not connected",
    };
    let mut words = state.to_owned();
    if signal.voice {
        words.push_str(", in voice");
    }
    if signal.mentions > 0 {
        let s = if signal.mentions == 1 { "" } else { "s" };
        words.push_str(&format!(", {} unread mention{s}", signal.mentions));
    } else if signal.unread {
        words.push_str(", unread messages");
    }
    words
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
    let bot = (view.kind_of(id) == AuthorKind::Bot).then(|| {
        (online.as_ref()).is_some_and(|m| {
            let here = view.voice.channel.as_deref();
            let standing = &view.board.standing;
            standing.allowed(m, here, session::now_ms()).lift_timeout
        })
    });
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
        bot,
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
                    MemberAction::About => screen.about_bot(id, window, cx),
                    MemberAction::LiftTimeout => send(screen, cx, Action::Timeout(0)),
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

impl VoiceScreen {
    /// Opens a bot's card where the pointer is.
    pub(super) fn about_bot(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let card = self.chat.update(cx, |chat, cx| chat.mentioned(id, cx));
        if let Some(items) = card.and_then(|c| c.bot_items()) {
            crate::ui::context_menu::open_card(at_pointer(window), items, window, cx);
        }
    }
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
    use gpui::{AppContext as _, Entity, TestAppContext};

    fn screen<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<VoiceScreen>, &'a mut gpui::VisualTestContext) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| super::super::fixtures::session(state, cx));
        let mut screen = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let made = cx.new(|cx| VoiceScreen::new(session, window, cx));
            screen = Some(made.clone());
            Host(made)
        });
        (screen.unwrap(), cx)
    }

    /// The screen with the window's menus, as the app's root shows them.
    struct Host(Entity<VoiceScreen>);

    impl gpui::Render for Host {
        fn render(
            &mut self,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement as _, Styled as _};
            gpui::div()
                .size_full()
                .child(self.0.clone())
                .children(crate::ui::context_menu::render_host(window, cx))
        }
    }

    fn labels(
        screen: &Entity<VoiceScreen>,
        address: &str,
        cx: &mut gpui::VisualTestContext,
    ) -> Vec<String> {
        cx.update(|_, cx| {
            (server_items(screen.read(cx), screen, address, cx).iter())
                .filter_map(|i| i.label())
                .map(|l| l.to_string())
                .collect()
        })
    }

    #[gpui::test]
    fn a_servers_menu_has_what_can_be_done_now(cx: &mut TestAppContext) {
        use super::super::fixtures::{COMMS, CUP, HOME, PRACTICE, SCRIMS, WORK};
        let (screen, cx) = screen("rail", cx);
        const BOOKMARK: [&str; 3] = ["Stay connected", "Move to folder", "Edit bookmark…"];
        const LIVE: [&str; 2] = ["Mark server as read", "Mute server"];
        fn menu(parts: &[&[&'static str]]) -> Vec<&'static str> {
            parts.concat()
        }
        // Voice is on it, and it is on screen: an admin's.
        assert_eq!(
            labels(&screen, COMMS, cx),
            menu(&[
                &["Invid Comms", "Invite people…"],
                &LIVE,
                &BOOKMARK,
                &["Server settings"],
                &["Remove bookmark", "Leave server"],
            ])
        );
        // Connected with no permissions, voice elsewhere.
        assert_eq!(
            labels(&screen, WORK, cx),
            menu(&[
                &["Work", "Open server"],
                &LIVE,
                &BOOKMARK,
                &["Manage this server", "Use privilege key"],
                &[
                    "Disconnect from this server",
                    "Remove bookmark",
                    "Leave server"
                ],
            ])
        );
        // An admin where voice isn't.
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, _| {
                let standing = &mut s.fixture_view(CUP).unwrap().board.standing;
                standing.admin = true;
                standing.permissions = vec!["role.manage".into(), "member.ban".into()];
            })
        });
        assert_eq!(
            labels(&screen, CUP, cx),
            menu(&[
                &["Dota 2 Launch Cup", "Open server"],
                &LIVE,
                &BOOKMARK,
                &["Server settings"],
                &[
                    "Disconnect from this server",
                    "Remove bookmark",
                    "Leave server"
                ],
            ])
        );
        // Not connected, wanting a password, and being won back.
        let off = |name: &'static str, does: &'static str| {
            menu(&[
                &[name, "Open server", does],
                &BOOKMARK,
                &["Remove bookmark"],
            ])
        };
        assert_eq!(labels(&screen, HOME, cx), off("Home", "Connect"));
        assert_eq!(
            labels(&screen, PRACTICE, cx),
            off("Team practice", "Enter password")
        );
        assert_eq!(
            labels(&screen, SCRIMS, cx),
            menu(&[
                &["Scrim server", "Open server", "Try again"],
                &BOOKMARK,
                &["Disconnect from this server", "Remove bookmark"],
            ])
        );
        // Its bookmark went while the menu was about to open.
        assert!(labels(&screen, "gone.example", cx).is_empty());
    }

    #[gpui::test]
    fn a_connected_server_is_left_from_its_own_menu(cx: &mut TestAppContext) {
        use super::super::fixtures::{COMMS, HOME, WORK};
        let (screen, cx) = screen("rail", cx);
        for address in [COMMS, WORK] {
            screen.update(cx, |s, cx| {
                s.session.update(cx, |s, _| {
                    let features = &mut s.fixture_view(address).unwrap().community.server.features;
                    if !features.iter().any(|f| f == "member.leave") {
                        features.push("member.leave".into());
                    }
                })
            });
            assert_eq!(labels(&screen, address, cx).last().unwrap(), "Leave server");
        }
        // One that isn't connected has nothing to ask.
        assert!(!labels(&screen, HOME, cx).contains(&"Leave server".to_owned()));
        // Asked of a server not on screen: it comes there first, and the
        // question is about it.
        screen.update_in(cx, |s, window, cx| {
            assert_ne!(s.session.read(cx).viewed_address(), WORK);
            let items = server_items(s, &cx.entity(), WORK, cx);
            crate::ui::context_menu::open_wide(Default::default(), items, false, window, cx);
        });
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
        screen.read_with(cx, |s, cx| {
            assert_eq!(s.session.read(cx).viewed_address(), WORK);
            assert!(s.confirming_leave(WORK));
        });
    }

    #[gpui::test]
    fn server_settings_need_a_permission_and_a_connection(cx: &mut TestAppContext) {
        use super::super::fixtures::{CUP, HOME};
        let (screen, cx) = screen("rail", cx);
        let offered = |address: &str, cx: &mut gpui::VisualTestContext| {
            let labels = labels(&screen, address, cx);
            let has = |label: &str| labels.iter().any(|l| l == label);
            (has("Server settings"), has("Use privilege key"))
        };
        for (permission, admin, shown) in [
            (None, false, (false, true)),
            (Some("invite.create"), false, (false, true)),
            (Some("channel.manage"), false, (false, true)),
            (Some("server.manage"), false, (true, false)),
            (Some("role.manage"), false, (true, false)),
            (Some("member.ban"), false, (true, false)),
            (Some("*"), false, (true, false)),
            (None, true, (true, false)),
        ] {
            screen.update(cx, |s, cx| {
                s.session.update(cx, |s, _| {
                    let standing = &mut s.fixture_view(CUP).unwrap().board.standing;
                    standing.admin = admin;
                    standing.permissions = permission.map(String::from).into_iter().collect();
                })
            });
            assert_eq!(offered(CUP, cx), shown, "{permission:?} {admin}");
        }
        // Not while it is being won back, nor of one that isn't connected.
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                s.apply(CUP, Some(invid_core::session::Update::Reconnecting(1)), cx);
            })
        });
        assert_eq!(offered(CUP, cx), (false, false));
        assert_eq!(offered(HOME, cx), (false, false));
    }

    #[gpui::test]
    fn the_menu_turns_staying_connected_off_and_closes_one_server(cx: &mut TestAppContext) {
        use super::super::fixtures::{COMMS, CUP, HOME, SCRIMS, WORK};
        let (screen, cx) = screen("rail", cx);
        let pick = |address: &str, keys: &str, cx: &mut gpui::VisualTestContext| {
            screen.update_in(cx, |s, window, cx| {
                let items = server_items(s, &cx.entity(), address, cx);
                let at = gpui::Point::default();
                crate::ui::context_menu::open_wide(at, items, false, window, cx);
            });
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
        };
        let open = |cx: &mut gpui::VisualTestContext| {
            screen.read_with(cx, |s, cx| {
                let s = s.session.read(cx);
                let mut all: Vec<_> = s.connections().map(|l| l.address.clone()).collect();
                all.sort();
                (all, s.server_signal(COMMS).voice)
            })
        };
        let mut all = vec![COMMS, CUP, SCRIMS, WORK];
        all.sort();
        assert_eq!(
            open(cx),
            (all.iter().map(|a| a.to_string()).collect(), true)
        );
        // The third from the end: Disconnect from this server.
        pick(CUP, "up up up enter", cx);
        all.retain(|a| *a != CUP);
        assert_eq!(
            open(cx),
            (all.iter().map(|a| a.to_string()).collect(), true)
        );
        // Third there: Open server, Connect, Stay connected.
        let stays = |cx: &mut gpui::VisualTestContext| {
            screen.read_with(cx, |s, cx| s.session.read(cx).stays(HOME))
        };
        assert!(!stays(cx));
        pick(HOME, "down down down enter", cx);
        assert!(stays(cx));
        pick(HOME, "down down down enter", cx);
        assert!(!stays(cx));
    }

    #[gpui::test]
    fn moving_to_a_folder_from_the_menu(cx: &mut TestAppContext) {
        use super::super::fixtures::HOME;
        let (screen, cx) = screen("rail", cx);
        let items = cx.update(|_, cx| folder_items(&screen, HOME, cx));
        let names: Vec<_> = (items.iter().filter_map(|i| i.label()))
            .map(|l| l.to_string())
            .collect();
        assert_eq!(
            names,
            [
                "Back",
                "Move to folder",
                "Invid events",
                "Teams & scrims",
                "Friends",
                "Not in a folder"
            ]
        );
        cx.update(|window, cx| {
            let at = gpui::Point::default();
            crate::ui::context_menu::open_wide(at, items, false, window, cx);
        });
        cx.simulate_keystrokes("up enter");
        cx.run_until_parked();
        screen.read_with(cx, |s, cx| {
            let s = s.session.read(cx);
            let loose: Vec<_> = (s.tree().loose.iter())
                .map(|i| s.saved[*i].name.clone())
                .collect();
            assert_eq!(loose, ["Work", "Home"]);
        });
    }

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
                let text = &mut session.live_mut().unwrap().view.as_mut().unwrap().text;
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
            let address = s.session.read(cx).viewed_address();
            mark_server_read(s, &address, cx);
            let mut marked = s.session.read(cx).marked.borrow().clone();
            marked.sort();
            assert_eq!(marked, ["gaming", "lobby"]);
        });
    }
}
