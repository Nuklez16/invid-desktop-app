//! The panels beside a channel's chat, one at a time (`SearchPanel.tsx`,
//! `PinsPanel.tsx`, `ThreadPanel.tsx`, `ServerLogPanel`, `MembersPanel.tsx`,
//! `ChannelInfo.tsx`).
use super::{
    chat::{Chat, IntoDismiss},
    model,
    screen::Panel,
    style,
};
use crate::{
    theme,
    ui::{Avatar, EmptyState, Icon, IconButton, Presence, overline},
};
use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, Window, div, prelude::*};
use invid_core::{
    moderation::LogKind,
    session::View,
    text::{Content, Message},
    voice::Command,
};

pub const PANEL_WIDTH: f32 = 300.;

fn title(panel: Panel) -> &'static str {
    match panel {
        Panel::Search => "Search",
        Panel::Pins => "Pinned messages",
        Panel::Threads => "Threads",
        Panel::Log => "Server log",
        Panel::Users => "Members",
        Panel::Info => "Channel info",
    }
}

pub fn render(
    chat: &mut Chat,
    panel: Panel,
    view: &View,
    _window: &mut Window,
    cx: &mut Context<Chat>,
) -> AnyElement {
    let body = match panel {
        Panel::Search => search(view, cx),
        Panel::Pins => pins(view),
        Panel::Threads => threads(view, cx),
        Panel::Log => log(chat, view),
        Panel::Users => users(chat, view, cx),
        Panel::Info => info(chat, view),
    };
    div()
        .id("vpanel")
        .flex()
        .flex_col()
        .flex_none()
        .w(theme::sp(PANEL_WIDTH))
        .h_full()
        .border_l_1()
        .border_color(theme::BORDER)
        .bg(theme::SUNKEN)
        .role(gpui::Role::Complementary)
        .aria_label(title(panel))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(theme::sp(8.))
                .h(theme::sp(48.))
                .pl(theme::sp(16.))
                .pr(theme::sp(8.))
                .border_b_1()
                .border_color(theme::BORDER)
                .child(
                    div()
                        .text_size(theme::sp(15.))
                        .font_weight(FontWeight::BOLD)
                        .child(title(panel)),
                )
                .when(panel == Panel::Users, |d| {
                    let groups = model::group_users(
                        view.community.known.as_deref(),
                        &view.members,
                        &view.community.roles,
                    );
                    d.child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(model::member_summary(
                                &groups,
                                view.community.known.is_some(),
                            )),
                    )
                })
                .when(panel != Panel::Users, |d| d.child(div().flex_1()))
                .when(panel == Panel::Log, |d| d.children(log_options(chat, cx)))
                .child(
                    IconButton::new(
                        "vpanel-close",
                        "close",
                        format!("Close {}", title(panel).to_lowercase()),
                    )
                    .medium()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.save_panels(cx);
                        cx.notify();
                    })),
                ),
        )
        .when(
            panel == Panel::Log && !chat.log_prefs.hidden.is_empty(),
            |d| {
                let showing: Vec<&str> = LogKind::ALL
                    .iter()
                    .filter(|k| chat.log_prefs.shows(**k))
                    .map(|k| k.label())
                    .collect();
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(theme::sp(6.))
                        .py(theme::sp(6.))
                        .px(theme::sp(16.))
                        .border_b_1()
                        .border_color(theme::BORDER)
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(div().flex_1().min_w_0().truncate().child(format!(
                            "Showing {}",
                            if showing.is_empty() {
                                "nothing".to_owned()
                            } else {
                                showing.join(", ")
                            }
                        )))
                        .child(
                            div()
                                .id("vlog-show-all")
                                .flex_none()
                                .text_color(theme::ACCENT_TEXT)
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .role(gpui::Role::Button)
                                .aria_label("Show all")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.log_prefs.hidden.clear();
                                    this.save_log_prefs(cx);
                                    cx.notify();
                                }))
                                .child("Show all"),
                        ),
                )
            },
        )
        .child(
            div()
                .id("vpanel-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when(panel == Panel::Log, |d| {
                    d.pt(theme::sp(6.)).px(theme::sp(8.)).pb(theme::sp(12.))
                })
                .when(panel != Panel::Users && panel != Panel::Log, |d| {
                    d.p(theme::sp(12.)).gap(theme::sp(8.))
                })
                .child(body),
        )
        .into_any_element()
}

fn empty(icon: &'static str, title: &'static str, sub: &'static str) -> AnyElement {
    div()
        .pt(theme::sp(48.))
        .child(EmptyState::new(icon, title, sub))
        .into_any_element()
}

fn card(m: &Message) -> AnyElement {
    let body = match &m.content {
        Content::Text { body, .. } | Content::Unencrypted(body) => body.clone(),
        Content::Waiting => super::lines::WAITING_TEXT.into(),
        Content::Unreadable => super::lines::FAILED_TEXT.into(),
        Content::Deleted => "This message was deleted.".into(),
    };
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(4.))
        .p(theme::sp(10.))
        .rounded(theme::RADIUS_PANEL)
        .bg(theme::SURFACE)
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .child(
                    Avatar::new(m.author.clone())
                        .size(theme::sp(20.))
                        .round(true),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(theme::TEXT_CONTROL)
                        .child(m.author.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(invid_core::local_time::message_time(
                            (m.created_at / 1000) as i64,
                        )),
                ),
        )
        .child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_2)
                .child(body),
        )
        .into_any_element()
}

fn search(view: &View, cx: &mut Context<Chat>) -> AnyElement {
    let status = &view.text.search;
    if status.query.is_empty() {
        return empty(
            "search",
            "Search this server",
            "Type in the search box above and press Enter.",
        );
    }
    let mut out = div().flex().flex_col().gap(theme::sp(8.));
    let summary = model::search_summary(status);
    out = out.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .text_size(theme::TEXT_META)
            .text_color(theme::TEXT_3)
            .child(summary)
            .when(status.running, |d| {
                d.child(
                    crate::ui::Button::new("vsearch-stop", "Stop")
                        .small()
                        .icon("stop")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.read(cx).send(Command::StopSearch);
                            cx.notify();
                        })),
                )
            }),
    );
    if !status.running && status.error.is_none() && status.results.is_empty() {
        out = out.child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child("No messages match."),
        );
    }
    if let Some(e) = &status.error {
        out = out.child(
            div()
                .text_color(theme::DANGER_TEXT)
                .text_size(theme::TEXT_CONTROL)
                .child(e.clone()),
        );
    }
    for (i, hit) in status.results.iter().enumerate() {
        let channel = hit.channel_id.clone();
        let where_ = match &hit.thread {
            Some((_, name, _)) => format!("#{} › {}", hit.channel_name, name),
            None => format!("#{}", hit.channel_name),
        };
        let mut highlights = Vec::new();
        for (a, b) in &hit.ranges {
            if *b <= hit.snippet.len()
                && hit.snippet.is_char_boundary(*a)
                && hit.snippet.is_char_boundary(*b)
            {
                highlights.push((
                    *a..*b,
                    gpui::HighlightStyle {
                        color: Some(theme::colour(theme::TEXT)),
                        background_color: Some(style::with_alpha(theme::WARN, 0.25).into()),
                        ..Default::default()
                    },
                ));
            }
        }
        out = out.child(
            div()
                .id(("vhit", i))
                .flex()
                .flex_col()
                .gap(theme::sp(4.))
                .p(theme::sp(10.))
                .rounded(theme::RADIUS_PANEL)
                .bg(theme::SURFACE)
                .cursor_pointer()
                .hover(|s| s.bg(theme::RAISED))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let channel = channel.clone();
                    this.session.update(cx, |s, cx| s.select(channel, cx));
                }))
                .child(
                    div()
                        .flex()
                        .gap(theme::sp(8.))
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::TEXT_2)
                                .child(hit.author.clone()),
                        )
                        .child(where_)
                        .child(invid_core::local_time::message_time(
                            (hit.created_at / 1000) as i64,
                        )),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .child(
                            gpui::StyledText::new(hit.snippet.clone()).with_highlights(highlights),
                        ),
                ),
        );
    }
    out.into_any_element()
}

fn pins(view: &View) -> AnyElement {
    match &view.text.pins {
        None => empty("push_pin", "Loading pins…", ""),
        Some(p) if p.is_empty() => empty(
            "push_pin",
            "No pinned messages",
            "Pinned messages in this channel show here.",
        ),
        Some(p) => div()
            .flex()
            .flex_col()
            .gap(theme::sp(8.))
            .children(p.iter().map(card))
            .into_any_element(),
    }
}

fn threads(view: &View, cx: &mut Context<Chat>) -> AnyElement {
    let create = (view.text.can_create)
        .then(|| view.text.channel.clone())
        .flatten()
        .map(|channel| {
            crate::ui::Button::new("vthread-new", "New thread")
                .small()
                .icon("add")
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(super::chat::ChatEvent::CreateThread {
                        channel: channel.clone(),
                        message: None,
                        name: String::new(),
                    })
                }))
        });
    let list = threads_list(view, cx);
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(8.))
        .children(create)
        .child(list)
        .into_any_element()
}

fn threads_list(view: &View, cx: &mut Context<Chat>) -> AnyElement {
    match &view.text.threads {
        None => empty("forum", "Loading threads…", ""),
        Some(t) if t.is_empty() => empty(
            "forum",
            "No threads yet",
            "Start one from a message's menu.",
        ),
        Some(t) => div()
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .children(t.iter().enumerate().map(|(i, thread)| {
                let id = thread.id.clone();
                div()
                    .id(("vthread", i))
                    .flex()
                    .items_center()
                    .gap(theme::sp(8.))
                    .h(theme::sp(40.))
                    .px(theme::sp(10.))
                    .rounded(theme::RADIUS_CONTROL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::RAISED))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.session.read(cx).send(Command::OpenText(id.clone()));
                    }))
                    .child(Icon::new("forum").size(theme::sp(18.)).color(theme::TEXT_3))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(thread.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(format!(
                                "{} {}",
                                thread.count,
                                if thread.count == 1 {
                                    "message"
                                } else {
                                    "messages"
                                }
                            )),
                    )
            }))
            .into_any_element(),
    }
}

/// The Server log's muted mark and options button with its menu: the four
/// filters, Mute the feed and Clear the log.
fn log_options(chat: &Chat, cx: &mut Context<Chat>) -> Vec<AnyElement> {
    use crate::ui::{MenuRow, Popover, menu_rule, popover::Placement, popover_surface};
    let mut out = Vec::new();
    let muted = chat.log_prefs.muted;
    if muted {
        out.push(
            div()
                .id("vlog-muted")
                .role(gpui::Role::Image)
                .aria_label("Muted")
                .tooltip(crate::ui::tooltip(
                    "The feed is muted. New events aren't added or counted.",
                ))
                .child(
                    Icon::new("notifications_off")
                        .size(theme::sp(16.))
                        .color(theme::TEXT_3),
                )
                .into_any_element(),
        );
    }
    let open = chat.log_menu;
    let trigger = IconButton::new(
        "vlog-options",
        if chat.log_prefs.hidden.is_empty() {
            "more_horiz"
        } else {
            "filter_list"
        },
        "Server log options",
    )
    .medium()
    .active(open)
    .on_click(cx.listener(|this, _, _, cx| {
        this.log_menu = !this.log_menu;
        cx.notify();
    }));
    let mut menu = popover_surface()
        .id("vlog-menu")
        .w(theme::sp(220.))
        .p(theme::sp(4.))
        .role(gpui::Role::Menu)
        .aria_label("Server log options");
    for (i, kind) in LogKind::ALL.into_iter().enumerate() {
        let on = chat.log_prefs.shows(kind);
        menu = menu.child(
            MenuRow::new(("vlog-filter", i), kind.label())
                .icon(if on {
                    "check_box"
                } else {
                    "check_box_outline_blank"
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.log_prefs.shows(kind) {
                        this.log_prefs.hidden.push(kind);
                    } else {
                        this.log_prefs.hidden.retain(|k| *k != kind);
                    }
                    this.save_log_prefs(cx);
                    cx.notify();
                })),
        );
    }
    menu = menu
        .child(menu_rule())
        .child(
            MenuRow::new(
                "vlog-mute",
                if muted {
                    "Unmute the feed"
                } else {
                    "Mute the feed"
                },
            )
            .icon(if muted {
                "notifications"
            } else {
                "notifications_off"
            })
            .on_click(cx.listener(move |this, _, _, cx| this.set_log_muted(!muted, cx))),
        )
        .child(
            MenuRow::new("vlog-clear", "Clear the log")
                .icon("delete_sweep")
                .on_click(cx.listener(|this, _, _, cx| this.clear_log(cx))),
        );
    out.push(
        Popover::new(
            "vlog-options-menu",
            open,
            trigger,
            cx.listener(|this, _: &(), _, cx| {
                this.log_menu = false;
                cx.notify();
            })
            .into_dismiss(),
        )
        .placement(Placement::BelowEnd)
        .gap(theme::sp(6.))
        .when(open, |p| p.content(menu))
        .into_any_element(),
    );
    out
}

/// The Server log (`ServerLogPanel`): one event a line, time first, the
/// icon in its kind's colour.
fn log(chat: &Chat, view: &View) -> AnyElement {
    let entries = &view.board.log.entries;
    let shown: Vec<_> = entries.iter().filter(|e| chat.log_shows(e)).collect();
    if shown.is_empty() {
        return div()
            .my(theme::sp(24.))
            .mx(theme::sp(8.))
            .text_size(theme::TEXT_CONTROL)
            .text_color(theme::TEXT_3)
            .text_center()
            .child(if entries.iter().all(|e| e.seq <= chat.log_cleared) {
                "Nothing has happened since you connected."
            } else {
                "Nothing matches these filters."
            })
            .into_any_element();
    }
    div()
        .id("vlog-list")
        .flex()
        .flex_col()
        .role(gpui::Role::Log)
        .aria_label("Server events")
        .children(shown.into_iter().map(|e| {
            let (icon, colour) = match e.kind {
                LogKind::People => ("person", theme::ONLINE),
                LogKind::Moves => ("swap_horiz", gpui::rgb(0x5b8def)),
                LogKind::Status => ("info", gpui::rgb(0xf0a73a)),
                LogKind::Files => ("attach_file", gpui::rgb(0xa77bf3)),
            };
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .py(theme::sp(4.))
                .px(theme::sp(8.))
                .rounded(theme::RADIUS_CONTROL)
                .hover(|s| s.bg(theme::SURFACE))
                .text_size(theme::TEXT_CONTROL)
                .line_height(theme::sp(18.2))
                .text_color(theme::TEXT_3)
                .child(
                    div()
                        .flex_none()
                        .w(theme::sp(52.))
                        .text_size(theme::sp(11.))
                        .child(invid_core::local_time::clock_time((e.at / 1000) as i64)),
                )
                .child(Icon::new(icon).size(theme::sp(14.)).color(colour))
                .child(div().flex_1().min_w_0().child(e.text.clone()))
        }))
        .into_any_element()
}

/// `MembersPanel`: everyone the server has seen, searchable, grouped by
/// presence or by highest role; a row opens the person's menu.
fn users(chat: &Chat, view: &View, cx: &mut Context<Chat>) -> AnyElement {
    let known = view.community.known.as_deref();
    let groups = model::group_users(known, &view.members, &view.community.roles);
    let query = chat.members_query.read(cx).value().to_string();
    let by_role = chat.members_by_role;
    let sections = model::member_sections(&groups, &view.community.roles, by_role, &query);
    let me = view.board.standing.me;
    let now = super::session::now_ms();
    let mut list = div()
        .flex()
        .flex_col()
        .px(theme::sp(6.))
        .pt(theme::sp(4.))
        .pb(theme::sp(12.));
    if sections.is_empty() {
        let words = if !query.trim().is_empty() {
            "No members match."
        } else if known.is_none() {
            "Loading members…"
        } else {
            "Nobody here yet."
        };
        list = list.child(
            div()
                .px(theme::sp(8.))
                .py(theme::sp(12.))
                .text_size(theme::TEXT_META)
                .text_color(theme::TEXT_3)
                .child(words),
        );
    }
    for section in sections {
        let dot = match (section.presence, &section.colour) {
            (Some(model::Presence::Online), _) => theme::ONLINE,
            (Some(model::Presence::Away), _) => theme::WARN,
            (_, Some(c)) => style::hex_colour(c).unwrap_or(theme::TEXT_3),
            _ => theme::TEXT_3,
        };
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap(theme::sp(6.))
                .px(theme::sp(8.))
                .pt(theme::sp(12.))
                .pb(theme::sp(4.))
                .child(div().size(theme::sp(8.)).rounded_full().bg(dot))
                .child(overline(format!(
                    "{} — {}",
                    section.label,
                    section.entries.len()
                ))),
        );
        for e in section.entries {
            let id = e.id;
            let offline = e.presence == model::Presence::Offline;
            let held = model::roles_held(&view.community.roles, &e.roles, e.admin);
            let colour = view
                .community
                .name_colour(&e.roles, e.admin)
                .as_deref()
                .and_then(style::hex_colour);
            let (detail, icon, tone): (String, Option<&str>, gpui::Rgba) = match e.presence {
                model::Presence::Offline => (
                    e.last_seen
                        .map_or_else(|| "Offline".into(), |at| model::last_seen_label(at, now)),
                    None,
                    theme::TEXT_3,
                ),
                model::Presence::Away => (
                    if e.away_message.is_empty() {
                        "Away".into()
                    } else {
                        format!("Away: {}", e.away_message)
                    },
                    Some("schedule"),
                    theme::WARN,
                ),
                model::Presence::Online => match e.channel.as_deref() {
                    Some(c) => (
                        model::find_channel(&view.channels, c).map_or_else(
                            || "In a channel you can't see".into(),
                            |c| format!("In {}", c.name),
                        ),
                        Some("volume_up"),
                        theme::ONLINE,
                    ),
                    None => ("Online, not in a channel".into(), None, theme::TEXT_3),
                },
            };
            let presence = match e.presence {
                model::Presence::Online => Presence::Online,
                model::Presence::Away => Presence::Idle,
                model::Presence::Offline => Presence::Offline,
            };
            let picture = chat
                .session
                .read(cx)
                .pictures
                .clone()
                .update(cx, |p, cx| p.avatar(e.avatar.as_deref(), cx));
            let you = if id == me { " (you)" } else { "" };
            let label = [
                Some(format!("{}{you}", e.name)),
                e.admin.then(|| "Admin".to_string()),
                Some(match e.presence {
                    model::Presence::Online => "online".into(),
                    model::Presence::Away => "idle".into(),
                    model::Presence::Offline => "offline".into(),
                }),
                Some(detail.clone()),
                (!held.is_empty()).then(|| {
                    held.iter()
                        .map(|r| r.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                }),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
            let top = (!by_role)
                .then(|| held.first().map(|r| ((*r).clone(), held.len() - 1)))
                .flatten();
            let open = move |at: gpui::Point<gpui::Pixels>, cx: &mut Context<Chat>| {
                cx.emit(super::chat::ChatEvent::MemberMenu { id, offline, at });
            };
            list = list.child(
                div()
                    .id(("vmrow", id as usize))
                    .flex()
                    .items_center()
                    .gap(theme::sp(10.))
                    .h(theme::sp(44.))
                    .px(theme::sp(8.))
                    .mb(theme::sp(1.))
                    .rounded(theme::RADIUS_CONTROL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::RAISED))
                    .when(offline, |d| d.opacity(0.6))
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .on_click(
                        cx.listener(move |_, e: &gpui::ClickEvent, _, cx| open(e.position(), cx)),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |_, e: &gpui::MouseDownEvent, _, cx| open(e.position, cx)),
                    )
                    .child({
                        let avatar = Avatar::new(e.name.clone())
                            .size(theme::sp(32.))
                            .round(true)
                            .presence(Some(presence));
                        match picture {
                            Some(p) => avatar.picture(p),
                            None => avatar,
                        }
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme::sp(5.))
                                    .h(theme::sp(18.9))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(theme::sp(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(colour.unwrap_or(theme::TEXT_2))
                                            .child(format!("{}{you}", e.name)),
                                    )
                                    .when(e.admin, |d| {
                                        d.child(
                                            Icon::new("shield")
                                                .size(theme::sp(14.))
                                                .color(theme::DANGER_TEXT),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(theme::sp(4.))
                                    .h(theme::sp(16.2))
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .when_some(icon, |d, i| {
                                        d.child(Icon::new(i).size(theme::sp(14.)).color(tone))
                                    })
                                    .child(div().truncate().child(detail)),
                            ),
                    )
                    .when_some(top, |d, (role, more)| {
                        let dot = role
                            .colour
                            .as_deref()
                            .and_then(style::hex_colour)
                            .unwrap_or(theme::TEXT_3);
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(theme::sp(4.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(theme::sp(4.))
                                        .h(theme::sp(20.))
                                        .pl(theme::sp(6.))
                                        .pr(theme::sp(7.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme::CONTROL_BORDER)
                                        .text_size(theme::sp(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::TEXT_2)
                                        .child(div().size(theme::sp(6.)).rounded_full().bg(dot))
                                        .child(role.name.clone()),
                                )
                                .when(more > 0, |d| {
                                    d.child(
                                        div()
                                            .h(theme::sp(20.))
                                            .px(theme::sp(6.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(theme::CONTROL_BORDER)
                                            .text_size(theme::sp(11.))
                                            .child(format!("+{more}")),
                                    )
                                }),
                        )
                    }),
            );
        }
    }
    let grouping = crate::ui::Segmented::new(
        "vmembers-grouping",
        ["Status", "Role"],
        usize::from(by_role),
    )
    .on_change(style::owned(cx.listener(
        |this: &mut Chat, at: &usize, _: &mut Window, cx: &mut Context<Chat>| {
            this.members_by_role = *at == 1;
            cx.notify();
        },
    )));
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(8.))
                .px(theme::sp(12.))
                .py(theme::sp(10.))
                .border_b_1()
                .border_color(theme::BORDER)
                .child(chat.members_query.clone())
                .child(grouping),
        )
        .child(list)
        .into_any_element()
}

fn info(chat: &Chat, view: &View) -> AnyElement {
    let _ = chat;
    let Some(id) = view.text.channel.as_deref() else {
        return empty("info", "No channel", "");
    };
    let Some(c) = model::find_channel(&view.channels, id) else {
        return empty("info", "No channel", "");
    };
    let fact = |label: &'static str, value: String| {
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(2.))
            .child(overline(label))
            .child(
                div()
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT_2)
                    .child(value),
            )
    };
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme::sp(8.))
                .text_size(theme::sp(18.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(
                    Icon::new(if c.voice { "volume_up" } else { "tag" })
                        .size(theme::sp(20.))
                        .color(theme::TEXT_3),
                )
                .child(c.name.to_owned()),
        )
        .when(!c.details.topic.is_empty(), |d| {
            d.child(fact("Topic", c.details.topic.clone()))
        })
        .when(!c.details.description.is_empty(), |d| {
            d.child(fact("Description", c.details.description.clone()))
        })
        .when(c.details.slowmode > 0, |d| {
            d.child(fact("Slow mode", model::slowmode_label(c.details.slowmode)))
        })
        .when(c.voice && c.details.user_limit > 0, |d| {
            d.child(fact("User limit", c.details.user_limit.to_string()))
        })
        .when(c.voice && c.details.bitrate > 0, |d| {
            d.child(fact(
                "Bitrate",
                format!("{} kbps", c.details.bitrate / 1000),
            ))
        })
        .when(c.voice, |d| {
            d.child(fact(
                "Screen sharing",
                if c.details.screenshare {
                    "On".into()
                } else {
                    "Off".into()
                },
            ))
        })
        .child(fact(
            "Encryption",
            if view.text.operator_reads {
                "End-to-end encrypted. This server's operator can also read its text history."
                    .into()
            } else {
                "End-to-end encrypted.".into()
            },
        ))
        .into_any_element()
}

#[allow(dead_code)]
fn _s(_: SharedString) {}
