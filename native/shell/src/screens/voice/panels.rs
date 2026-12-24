//! The panels beside a channel's chat, one at a time (`SearchPanel.tsx`,
//! `PinsPanel.tsx`, `ThreadPanel.tsx`, `ServerLogPanel`, `MembersPanel.tsx`,
//! `ChannelInfo.tsx`).
use super::{
    chat::{Chat, IntoDismiss, kept_log::LogRow},
    model,
    screen::Panel,
    style,
};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{Avatar, EmptyState, Icon, IconButton, Presence, overline},
};
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, SharedString, Window, div, prelude::*, relative,
};
use invid_core::{
    moderation::{LogEntry, LogKind},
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

/// The icon before a `.vside__head` title.
fn side_icon(panel: Panel) -> Option<&'static str> {
    match panel {
        Panel::Search => Some("search"),
        Panel::Pins => Some("push_pin"),
        Panel::Threads => Some("forum"),
        Panel::Log | Panel::Users | Panel::Info => None,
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
        Panel::Pins => pins(view, cx),
        Panel::Threads => threads(view, cx),
        Panel::Log => log(chat, view),
        Panel::Users => users(chat, view, cx),
        Panel::Info => info(view, cx),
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
                // Members and Channel info are the DM details panel
                // (`.details__head`; `.vmembers__head` gap 6); Search, Pins
                // and Threads are `.vside__head` (gap 8, the panel's icon
                // first); the log is `.vlogpanel__head` (gap 6). All have
                // 14px bold titles.
                .gap(theme::sp(if matches!(panel, Panel::Users | Panel::Log) {
                    6.
                } else {
                    8.
                }))
                .h(theme::sp(if panel == Panel::Info { 56. } else { 48. }))
                // Centred in an odd height, Chrome drew the 28px buttons
                // and 18px icons half a pixel down, GPUI half a pixel up;
                // 1px at the top puts them where Chrome did, and leaves
                // the title's line where it was.
                .pt(theme::sp(1.))
                .pl(theme::sp(16.))
                .pr(theme::sp(if panel == Panel::Info { 12. } else { 8. }))
                .border_b_1()
                .border_color(theme::BORDER)
                .when_some(side_icon(panel), |d, icon| {
                    d.child(Icon::new(icon).size(theme::sp(18.)).color(theme::TEXT_2))
                })
                .child(
                    div()
                        .text_size(theme::sp(14.))
                        .font_weight(FontWeight::BOLD)
                        .when(panel == Panel::Search, |d| d.min_w_0().truncate())
                        .child(match view.text.search.query.as_str() {
                            query if panel == Panel::Search && !query.is_empty() => {
                                format!("Results for \u{201c}{query}\u{201d}")
                            }
                            _ => title(panel).to_owned(),
                        }),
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
                .when_some(
                    (panel == Panel::Threads && view.text.can_create)
                        .then(|| view.text.channel.clone())
                        .flatten(),
                    |d, channel| {
                        d.child(
                            IconButton::new("vthread-new", "add", "Create thread").on_click(
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(super::chat::ChatEvent::CreateThread {
                                        channel: channel.clone(),
                                        message: None,
                                        name: String::new(),
                                    })
                                }),
                            ),
                        )
                    },
                )
                .child(
                    IconButton::new(
                        "vpanel-close",
                        "close",
                        format!("Close {}", title(panel).to_lowercase()),
                    )
                    // 36px in the details panels, 28px in the others.
                    .when(matches!(panel, Panel::Info | Panel::Users), |b| b.medium())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.save_panels(cx);
                        cx.notify();
                    })),
                ),
        )
        .when_some(
            (panel == Panel::Threads)
                .then(|| view.text.channel.clone())
                .flatten(),
            |d, channel| d.child(thread_filters(&channel, view.text.archived, cx)),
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
                            // `.vlogpanel__filtered .link`: 12px, the
                            // accent's text colour, underlined.
                            crate::ui::Link::new("vlog-show-all", "Show all")
                                .text_size(theme::TEXT_META)
                                .colour(theme::ACCENT_TEXT)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.log_prefs.hidden.clear();
                                    this.save_log_prefs(cx);
                                    cx.notify();
                                })),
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
                .when(!matches!(panel, Panel::Users | Panel::Log), |d| {
                    d.overflow_y_scroll()
                })
                .when(
                    !matches!(panel, Panel::Users | Panel::Log | Panel::Info),
                    |d| d.p(theme::sp(12.)).gap(theme::sp(8.)),
                )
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

fn card(
    view: &View,
    m: &Message,
    channel: &str,
    can_manage: bool,
    cx: &mut Context<Chat>,
) -> AnyElement {
    let author = view.author_name(m.author_id, &m.author).to_owned();
    let channel = channel.to_owned();
    let id = m.id;
    let body = match &m.content {
        Content::Text {
            body, attachments, ..
        } if body.is_empty() && *attachments > 0 => {
            if *attachments == 1 {
                "An attachment".into()
            } else {
                format!("{attachments} attachments")
            }
        }
        // Shown plainly: no formatting markers, spoilers hidden.
        Content::Text { body, .. } | Content::Unencrypted(body) => {
            invid_core::text::markup::plain(body)
        }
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
                .child(Avatar::new(author.clone()).size(theme::sp(20.)).round(true))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(theme::TEXT_CONTROL)
                        .child(author),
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
        .when(can_manage, |d| {
            d.child(
                div().flex().justify_end().child(
                    div()
                        .id(("vpin-actions", id))
                        .debug_selector(move || format!("vpin-unpin-{id}"))
                        .child(
                            crate::ui::Button::new(("vpin-unpin", id), "Unpin")
                                .small()
                                .ghost()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.session.read(cx).send(Command::ActText(
                                        channel.clone(),
                                        id,
                                        invid_core::text::Action::Pin(false),
                                    ));
                                })),
                        ),
                ),
            )
        })
        .into_any_element()
}

/// What can be searched for, before anything was.
fn search_help() -> AnyElement {
    const FILTERS: [(&str, &str); 7] = [
        ("from:", "a person"),
        ("in:", "a channel or thread"),
        ("has:", "image, video, sound, file or link"),
        ("mentions:", "a person or role"),
        ("before:", "a date, such as 2026-12-01"),
        ("after:", "a date, such as 2026-11-01"),
        ("pinned:true", "pinned messages"),
    ];
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .mx(theme::sp(8.))
        .text_size(theme::TEXT_CONTROL)
        .text_color(theme::TEXT_3)
        .child(div().pb(theme::sp(6.)).text_center().child("Search every channel you can see. Messages are decrypted on this computer and never leave it."))
        .children(FILTERS.map(|(filter, hint)| {
            div()
                .flex()
                .gap(theme::sp(6.))
                .child(
                    div()
                        .flex_none()
                        .font(style::mono_font())
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT)
                        .child(filter),
                )
                .child(div().min_w_0().child(hint))
        }))
        .into_any_element()
}

fn search(view: &View, cx: &mut Context<Chat>) -> AnyElement {
    let status = &view.text.search;
    if status.query.is_empty() {
        return search_help();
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
            .child(div().flex_1().min_w_0().child(summary))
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
                .keyboard()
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
                                .child(view.author_name(hit.author_id, &hit.author).to_owned()),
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
                            gpui::StyledText::new(if hit.snippet.is_empty() {
                                match hit.attachments {
                                    1 => "An attachment".into(),
                                    n if n > 1 => format!("{n} attachments"),
                                    _ => "Can't be read on this device".into(),
                                }
                            } else {
                                hit.snippet.clone()
                            })
                            .with_highlights(highlights),
                        ),
                ),
        );
    }
    out.into_any_element()
}

fn pins(view: &View, cx: &mut Context<Chat>) -> AnyElement {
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
            .children(p.iter().map(|m| {
                card(
                    view,
                    m,
                    view.text.channel.as_deref().unwrap_or_default(),
                    view.text.can_manage && view.text.channel.is_some(),
                    cx,
                )
            }))
            .into_any_element(),
    }
}

/// The 1.0.0 `.vside__tabs` / `.vchip` controls. The core owns the selected
/// filter, so a failed request keeps the last successfully loaded list.
fn thread_filters(channel: &str, archived: bool, cx: &mut Context<Chat>) -> AnyElement {
    div()
        .id("vthreads-filters")
        .flex()
        .flex_none()
        .gap(theme::sp(6.))
        .py(theme::sp(10.))
        .px(theme::sp(12.))
        .border_b_1()
        .border_color(theme::BORDER)
        .role(gpui::Role::Group)
        .aria_label("Show threads")
        .children([(false, "Open"), (true, "Archived")].map(|(value, label)| {
            let channel = channel.to_owned();
            let selected = archived == value;
            let id = if value {
                "vthreads-archived"
            } else {
                "vthreads-open"
            };
            div()
                .id(id)
                .debug_selector(move || id.into())
                .keyboard()
                .role(gpui::Role::Button)
                .aria_label(label)
                .aria_toggled(if selected {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .flex()
                .items_center()
                .gap(theme::sp(4.))
                .h(theme::sp(24.))
                .px(theme::sp(8.))
                .border_1()
                .border_color(if selected {
                    theme::ACCENT_LINE
                } else {
                    theme::BORDER
                })
                .rounded(theme::sp(12.))
                .text_size(theme::TEXT_META)
                .text_color(if selected { theme::TEXT } else { theme::TEXT_3 })
                .when(selected, |d| d.bg(style::with_alpha(theme::ACCENT, 0.14)))
                .cursor_pointer()
                .when(value, |d| {
                    d.child(Icon::new("archive").size(theme::sp(14.)))
                })
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.session.read(cx).send(Command::Threads(
                        channel.clone(),
                        invid_core::text::Threads::List(value),
                    ));
                }))
        }))
        .into_any_element()
}

fn threads(view: &View, cx: &mut Context<Chat>) -> AnyElement {
    match &view.text.threads {
        None => empty("forum", "Loading threads…", ""),
        Some(t) if t.is_empty() => empty(
            "forum",
            if view.text.archived {
                "No archived threads"
            } else {
                "No open threads"
            },
            if view.text.archived || !view.text.can_create {
                ""
            } else {
                "Create one here or from a message's menu."
            },
        ),
        Some(t) => div()
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .children(t.iter().enumerate().map(|(i, thread)| {
                let id = thread.id.clone();
                div()
                    .id(("vthread", i))
                    .keyboard()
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
                    .when(thread.locked, |d| {
                        d.child(
                            div()
                                .id(("vthread-lock", i))
                                .flex_none()
                                .role(gpui::Role::Image)
                                .aria_label("Locked thread")
                                .tooltip(crate::ui::tooltip("Locked thread"))
                                .child(Icon::new("lock").size(theme::sp(14.)).color(theme::TEXT_3)),
                        )
                    })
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

/// The Server log's muted mark and options button with its menu: the five
/// filters, Mute the feed, Clear the log and, where it is kept on this
/// computer, Clear saved log.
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
    .icon_size(theme::sp(18.))
    .active(open)
    .on_click(cx.listener(|this, _, _, cx| {
        this.log_menu = !this.log_menu;
        cx.notify();
    }));
    // `.popover.menu.vlogpanel__menu`: 220px, rows 2px apart; the icons
    // 18px, muted, and light for a filter that is on.
    let mut menu = popover_surface()
        .id("vlog-menu")
        .w(theme::sp(220.))
        .flex()
        .flex_col()
        .gap(theme::sp(2.))
        .p(theme::sp(6.))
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
                .icon_size(theme::sp(18.))
                .icon_colour(if on { theme::TEXT } else { theme::TEXT_3 })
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
            .icon_size(theme::sp(18.))
            .icon_colour(theme::TEXT_3)
            .on_click(cx.listener(move |this, _, _, cx| this.set_log_muted(!muted, cx))),
        )
        .child(
            MenuRow::new("vlog-clear", "Clear the log")
                .icon("delete_sweep")
                .icon_size(theme::sp(18.))
                .icon_colour(theme::TEXT_3)
                .on_click(cx.listener(|this, _, _, cx| this.clear_log(cx))),
        )
        .when(chat.log_is_kept(cx), |menu| {
            menu.child(
                MenuRow::new("vlog-clear-saved", "Clear saved log…")
                    .icon("delete")
                    .icon_size(theme::sp(18.))
                    .icon_colour(theme::TEXT_3)
                    .on_click(cx.listener(|this, _, _, cx| this.ask_to_clear_kept_log(cx))),
            )
        });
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
/// icon in its kind's colour. Lines kept from earlier connections come
/// first, under their days.
fn log(chat: &mut Chat, view: &View) -> AnyElement {
    let me = view.board.standing.me;
    let entries = &view.board.log.entries;
    let rows = chat.log_rows(&view.board.log);
    if rows.is_empty() {
        return div()
            .my(theme::sp(30.))
            .mx(theme::sp(16.))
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
    let list = chat.kept_log.list.clone();
    let count = rows.len();
    div()
        .id("vlog-list")
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .role(gpui::Role::Log)
        .aria_label("Server events")
        .child(
            gpui::list(list.clone(), move |ix, _, _| {
                let row = match rows.get(ix) {
                    Some(LogRow::Line(e)) => log_line(ix, e, me),
                    Some(LogRow::Day(day)) => log_rule(day.clone(), theme::BORDER, theme::TEXT_3),
                    Some(LogRow::Now) => log_rule(
                        "Since you connected".into(),
                        theme::ACCENT,
                        theme::ACCENT_TEXT,
                    ),
                    None => div().into_any_element(),
                };
                div()
                    .px(theme::sp(8.))
                    .when(ix == 0, |d| d.pt(theme::sp(6.)))
                    .when(ix + 1 == count, |d| d.pb(theme::sp(12.)))
                    .child(row)
                    .into_any_element()
            })
            .flex_1()
            .min_h_0(),
        )
        .child(crate::ui::Scrollbar::list("vlog-scroll", &list))
        .into_any_element()
}

/// A day's heading, or where this connection starts.
fn log_rule(label: SharedString, rule: gpui::Rgba, text: gpui::Rgba) -> AnyElement {
    let side = || div().flex_1().h(theme::sp(1.)).bg(rule);
    div()
        .flex()
        .items_center()
        .gap(theme::sp(8.))
        .px(theme::sp(8.))
        .py(theme::sp(8.))
        .child(side())
        .child(
            div()
                .flex_none()
                .text_size(theme::sp(11.))
                .line_height(theme::sp(15.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(text)
                .child(label),
        )
        .child(side())
        .into_any_element()
}

fn log_line(ix: usize, e: &LogEntry, me: u64) -> AnyElement {
    let colour = match e.kind {
        LogKind::People => theme::ONLINE,
        LogKind::Moves => gpui::rgb(0x5b8def),
        LogKind::Status => gpui::rgb(0xf0a73a),
        LogKind::Files => gpui::rgb(0xa77bf3),
        LogKind::Server => theme::ACCENT_TEXT,
    };
    // `.vlogline__text`: the name bold in the text colour, then
    // the rest ("You are away" for oneself).
    let (who, rest) = e.parts(me);
    let (line, bold) = match who {
        Some(name) => {
            let space = if rest.starts_with('\'') { "" } else { " " };
            (format!("{name}{space}{rest}"), Some(0..name.len()))
        }
        None => (rest, None),
    };
    let highlights: Vec<_> = bold
        .into_iter()
        .map(|range| {
            (
                range,
                gpui::HighlightStyle {
                    color: Some(theme::colour(theme::TEXT)),
                    font_weight: Some(FontWeight::SEMIBOLD),
                    ..Default::default()
                },
            )
        })
        .collect();
    // `.vlogline`: baseline-aligned in 1.0.0; the 11px time sits
    // 3px below the 13px text's line box top, the icon centred.
    div()
        .id(("vlogline", ix))
        .flex()
        .items_start()
        .gap(theme::sp(8.))
        .py(theme::sp(4.))
        .px(theme::sp(8.))
        .rounded(theme::RADIUS_CONTROL)
        .hover(|s| s.bg(theme::SURFACE))
        .text_size(theme::TEXT_CONTROL)
        .line_height(theme::sp(18.2))
        .text_color(theme::TEXT_3)
        .tooltip(crate::ui::tooltip(invid_core::local_time::date_time(
            (e.at / 1000) as i64,
        )))
        .child(
            div()
                .flex_none()
                .w(theme::sp(52.))
                .mt(theme::sp(3.))
                .text_size(theme::sp(11.))
                .line_height(theme::sp(15.4))
                .whitespace_nowrap()
                .font_features(theme::tabular_nums())
                .child(invid_core::local_time::clock_time((e.at / 1000) as i64)),
        )
        .child(
            div()
                .flex_none()
                .self_center()
                .child(Icon::new(e.icon).size(theme::sp(14.)).color(colour)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(gpui::StyledText::new(line).with_highlights(highlights)),
        )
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
    let mut items: Vec<MemberItem> = Vec::new();
    if sections.is_empty() {
        let words = if !query.trim().is_empty() {
            "No members match."
        } else if known.is_none() {
            "Loading members…"
        } else {
            "Nobody here yet."
        };
        items.push(MemberItem::Empty(words));
    }
    for section in sections {
        let dot = match (section.presence, &section.colour) {
            (Some(model::Presence::Online), _) => theme::ONLINE,
            (Some(model::Presence::Away), _) => theme::WARN,
            (_, Some(c)) => style::hex_colour(c).unwrap_or(theme::TEXT_3),
            _ => theme::TEXT_3,
        };
        if let Some(MemberItem::Row(r)) = items.last_mut() {
            r.last = true;
        }
        let heads = items
            .iter()
            .filter(|i| matches!(i, MemberItem::Head { .. }))
            .count();
        items.push(MemberItem::Head {
            dot,
            round_up: heads % 2 == 0,
            label: format!("{} — {}", section.label, section.entries.len()).into(),
        });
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
            let status = (e.status.as_ref())
                .map(|s| super::status::line(&chat.session, view, s, cx))
                .filter(|s| !s.words.is_empty());
            let online = view.members.iter().find(|m| m.id == id);
            let recording = online.is_some_and(|m| m.recording);
            let priority = online.is_some_and(|m| m.priority);
            let whispering = super::whisper::from(view, id);
            let you = if id == me { " (you)" } else { "" };
            let label = [
                Some(format!("{}{you}", e.name)),
                (e.account != e.name).then(|| format!("account name {}", e.account)),
                e.admin.then(|| "Admin".to_string()),
                Some(match e.presence {
                    model::Presence::Online => "online".into(),
                    model::Presence::Away => "idle".into(),
                    model::Presence::Offline => "offline".into(),
                }),
                Some(detail.clone()),
                recording.then(|| "recording".into()),
                priority.then(|| "priority speaker".into()),
                whispering.then(|| "whispering to you".into()),
                status.as_ref().map(|s| s.words.clone()),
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
            items.push(MemberItem::Row(Box::new(MemberRow {
                id,
                last: false,
                offline,
                name: format!("{}{you}", e.name).into(),
                initials_of: e.name.clone().into(),
                avatar: e.avatar.clone(),
                presence,
                label: label.into(),
                colour,
                admin: e.admin,
                recording,
                priority,
                whispering,
                icon,
                tone,
                detail: detail.into(),
                status,
                top: top.map(|(role, more)| {
                    let dot = role
                        .colour
                        .as_deref()
                        .and_then(style::hex_colour)
                        .unwrap_or(theme::TEXT_3);
                    (dot, SharedString::from(role.name.clone()), more)
                }),
            })));
        }
    }
    if let Some(MemberItem::Row(r)) = items.last_mut() {
        r.last = true;
    }
    let count = items.len();
    // Rows change place as people come and go: measure them again, keeping
    // the scroll position (`splice` does; `reset` would go to the top).
    let shape: Vec<u64> = items.iter().map(MemberItem::key).collect();
    if *chat.members_shape.borrow() != shape {
        let before = chat.members_list.item_count();
        chat.members_list.splice(0..before, count);
        *chat.members_shape.borrow_mut() = shape;
    }
    let items = std::rc::Rc::new(items);
    let weak = cx.entity().downgrade();
    let list = gpui::list(chat.members_list.clone(), move |ix, _, cx| {
        let Some(item) = items.get(ix) else {
            return div().into_any_element();
        };
        weak.update(cx, |chat, cx| {
            member_item(chat, item, (ix == 0, ix + 1 == count), cx)
        })
        .unwrap_or_else(|_| div().into_any_element())
    })
    .flex_1()
    .min_h_0()
    .px(theme::sp(6.));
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
        .size_full()
        .min_h_0()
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

/// One line of the Members panel's list.
enum MemberItem {
    Empty(&'static str),
    /// `round_up`: Chromium's 16.5px line ends on a half pixel; it rounds
    /// every other section's heading up.
    Head {
        dot: gpui::Rgba,
        label: SharedString,
        round_up: bool,
    },
    Row(Box<MemberRow>),
}

impl MemberItem {
    /// What sets the line's height and place.
    fn key(&self) -> u64 {
        match self {
            MemberItem::Empty(_) => 0,
            MemberItem::Head { .. } => 1,
            // A person's row is taller with a status.
            MemberItem::Row(r) => 2 + r.id * 2 + u64::from(r.status.is_some()),
        }
    }
}

/// A person's row, worked out before it is drawn.
struct MemberRow {
    id: u64,
    /// The section's last: no gap after it (`.vmembers__list`'s grid gap).
    last: bool,
    offline: bool,
    name: SharedString,
    initials_of: SharedString,
    avatar: Option<String>,
    presence: Presence,
    label: SharedString,
    colour: Option<gpui::Rgba>,
    admin: bool,
    recording: bool,
    priority: bool,
    whispering: bool,
    icon: Option<&'static str>,
    tone: gpui::Rgba,
    detail: SharedString,
    /// Their custom status, on a line of its own.
    status: Option<crate::ui::StatusLine>,
    top: Option<(gpui::Rgba, SharedString, usize)>,
}

/// Draws one line of the list; only those in sight are drawn, as 1.0.0's
/// `content-visibility: auto` left the rest out.
fn member_item(
    chat: &Chat,
    item: &MemberItem,
    (first, last): (bool, bool),
    cx: &mut Context<Chat>,
) -> AnyElement {
    let line = match item {
        MemberItem::Empty(words) => div()
            .px(theme::sp(8.))
            .py(theme::sp(12.))
            .text_size(theme::TEXT_META)
            .text_color(theme::TEXT_3)
            .child(*words)
            .into_any_element(),
        MemberItem::Head {
            dot,
            label,
            round_up,
        } => div()
            .flex()
            .items_center()
            .gap(theme::sp(6.))
            .px(theme::sp(8.))
            // `.vmembers__heading`: 11px bold, 0.1em, 16.5px lines; the
            // half pixel goes to the line, as Chromium's rounding put it.
            .pt(theme::sp(12.))
            .pb(theme::sp(4.))
            .h(theme::sp(if *round_up { 33. } else { 32. }))
            .child(div().size(theme::sp(8.)).rounded_full().bg(*dot))
            .child(
                crate::ui::Spaced::new(label.clone())
                    .uppercase()
                    .weight(FontWeight::BOLD)
                    .size(theme::sp(11.))
                    .line_height(theme::sp(17.))
                    .tracking(0.1)
                    .color(theme::TEXT_3),
            )
            .into_any_element(),
        MemberItem::Row(r) => {
            let (id, offline) = (r.id, r.offline);
            let picture = chat
                .session
                .read(cx)
                .pictures
                .clone()
                .update(cx, |p, cx| p.avatar(r.avatar.as_deref(), cx));
            let open = move |at: gpui::Point<gpui::Pixels>,
                             opener: Option<SharedString>,
                             cx: &mut Context<Chat>| {
                cx.emit(super::chat::ChatEvent::MemberMenu {
                    id,
                    offline,
                    at,
                    opener,
                });
            };
            div()
                .id(("vmrow", id as usize))
                .keyboard()
                .flex()
                .items_center()
                .gap(theme::sp(10.))
                .h(theme::sp(if r.status.is_some() { 60. } else { 44. }))
                .px(theme::sp(8.))
                .when(!r.last, |d| d.mb(theme::sp(1.)))
                .rounded(theme::RADIUS_CONTROL)
                .cursor_pointer()
                .hover(|s| s.bg(theme::RAISED))
                .when(r.offline, |d| d.opacity(0.6))
                .role(gpui::Role::Button)
                .aria_label(r.label.clone())
                .on_click(cx.listener(move |_, e: &gpui::ClickEvent, window, cx| {
                    // A second click on the row closes its menu.
                    let key = SharedString::from(format!("vmrow-{id}"));
                    if crate::ui::context_menu::toggle(key.clone(), e, window, cx) {
                        open(e.position(), Some(key), cx);
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |_, e: &gpui::MouseDownEvent, _, cx| {
                        open(e.position, None, cx)
                    }),
                )
                .child({
                    let avatar = Avatar::new(r.initials_of.clone())
                        .size(theme::sp(32.))
                        .round(true)
                        .presence(Some(r.presence));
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
                                        .text_color(r.colour.unwrap_or(theme::TEXT_2))
                                        .child(r.name.clone()),
                                )
                                .when(r.recording, |d| d.child(super::recording::mark(14.)))
                                .when(r.whispering, |d| d.child(super::whisper::mark(14.)))
                                .when(r.priority, |d| {
                                    d.child(super::recording::priority_mark(14.))
                                })
                                .when(r.admin, |d| {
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
                                .when_some(r.icon, |d, i| {
                                    d.child(Icon::new(i).size(theme::sp(14.)).color(r.tone))
                                })
                                .child(div().truncate().child(r.detail.clone())),
                        )
                        .when_some(r.status.clone(), |d, status| {
                            d.child(
                                status
                                    .element()
                                    .h(theme::sp(16.2))
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_2),
                            )
                        }),
                )
                .when_some(r.top.clone(), |d, (dot, role, more)| {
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
                                    .max_w(theme::sp(84.))
                                    .h(theme::sp(20.))
                                    .px(theme::sp(6.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(theme::CONTROL_BORDER)
                                    .text_size(theme::sp(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT_2)
                                    .whitespace_nowrap()
                                    .child(
                                        div()
                                            .flex_none()
                                            .size(theme::sp(6.))
                                            .rounded_full()
                                            .bg(dot),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .child(role),
                                    ),
                            )
                            .when(more > 0, |d| {
                                d.child(
                                    // `.vmrow__role--more`
                                    div()
                                        .flex()
                                        .items_center()
                                        .h(theme::sp(20.))
                                        .px(theme::sp(6.))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(theme::CONTROL_BORDER)
                                        .text_size(theme::sp(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme::TEXT_3)
                                        .whitespace_nowrap()
                                        .child(format!("+{more}")),
                                )
                            }),
                    )
                })
                .into_any_element()
        }
    };
    // The list's own padding: 4px above, 12px below.
    div()
        .when(first, |d| d.pt(theme::sp(4.)))
        .when(last, |d| d.pb(theme::sp(12.)))
        .child(line)
        .into_any_element()
}

/// Channel info (`ChannelInfo.tsx`): the DM details panel's sections, an
/// icon tile with the name and facts, the details rows and the description.
fn info(view: &View, cx: &mut Context<Chat>) -> AnyElement {
    let Some(id) = view.text.channel.as_deref() else {
        return empty("info", "No channel", "");
    };
    let Some(c) = model::find_channel(&view.channels, id) else {
        return empty("info", "No channel", "");
    };
    let server = &view.community.server;
    let people = view
        .members
        .iter()
        .filter(|m| m.channel_id.as_deref() == Some(c.id))
        .count();
    let limit = if server.has("channel.limit") {
        c.details.user_limit as usize
    } else {
        0
    };
    let occupancy = if limit > 0 {
        format!("{people} of {limit} people in this channel")
    } else if people == 1 {
        "1 person in this channel".to_owned()
    } else {
        format!("{people} people in this channel")
    };
    let mut rows: Vec<(&str, SharedString)> = Vec::new();
    if c.voice {
        rows.push((
            "Screen sharing",
            if c.details.screenshare { "On" } else { "Off" }.into(),
        ));
        let keyed = c.details.has_password && server.has("channel.password");
        rows.push((
            "Access",
            match (c.allowed, keyed) {
                (false, _) => "Locked",
                (true, true) => "Password",
                (true, false) => "Open",
            }
            .into(),
        ));
        rows.push(("Encryption", "End-to-end".into()));
        if c.details.is_default {
            rows.push(("Default channel", "Yes".into()));
        }
        if let Some(minutes) = c.details.afk.filter(|_| server.has("channel.afk")) {
            rows.push(("AFK channel", model::afk_after(minutes).into()));
        }
    } else {
        rows.push(("Encryption", "End-to-end".into()));
    }
    // Servers from before descriptions had only the topic.
    let description = if server.has("channel.description") {
        c.details.description.clone()
    } else {
        c.details.topic.clone()
    };
    let label = if c.voice {
        c.name.to_owned()
    } else {
        format!("#{}", c.name)
    };
    let server_label = if server.name.is_empty() {
        "Voice server".to_owned()
    } else {
        server.name.clone()
    };
    let section = || {
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(theme::sp(4.))
            .p(theme::sp(16.))
            .border_b_1()
            .border_color(theme::BORDER)
    };
    let label_row = |text: &'static str| {
        div()
            .flex()
            .items_center()
            .min_h(theme::sp(28.))
            .child(overline(text))
    };
    let fact = |icon: &'static str, text: String| {
        div()
            .flex()
            .items_center()
            .gap(theme::sp(4.))
            .child(Icon::new(icon).size(theme::sp(15.)).color(theme::TEXT_3))
            .child(text)
    };
    let about = section()
        .gap(theme::sp(6.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(theme::sp(48.))
                .rounded(theme::RADIUS_CONTROL)
                .bg(theme::MUTED_FILL)
                .child(
                    Icon::new(if c.voice { "volume_up" } else { "tag" })
                        .size(theme::sp(24.))
                        .color(theme::TEXT_2),
                ),
        )
        .child(
            div()
                .mt(theme::sp(4.))
                .text_size(theme::sp(16.))
                .line_height(theme::sp(24.))
                .font_weight(FontWeight::BOLD)
                .whitespace_normal()
                .child(label),
        )
        .child(
            div()
                .text_size(theme::TEXT_META)
                .line_height(theme::sp(18.))
                .text_color(theme::TEXT_3)
                .child(format!(
                    "{} · {server_label}",
                    if c.voice {
                        "Voice channel"
                    } else {
                        "Text channel"
                    }
                )),
        )
        .when(c.voice, |d| {
            d.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(theme::sp(12.))
                    .gap_y(theme::sp(4.))
                    .text_size(theme::TEXT_META)
                    .line_height(theme::sp(18.))
                    .text_color(theme::TEXT_2)
                    .child(
                        div()
                            .id("vinfo-codec")
                            .tooltip(crate::ui::tooltip("Codec"))
                            .child(fact(
                                "graphic_eq",
                                format!("{} kbps Opus", (c.details.bitrate as f64 / 1000.).round()),
                            )),
                    )
                    .child(
                        div()
                            .id("vinfo-people")
                            .role(gpui::Role::Image)
                            .aria_label(SharedString::from(occupancy.clone()))
                            .tooltip(crate::ui::tooltip(occupancy))
                            .child(fact(
                                "group",
                                if limit > 0 {
                                    format!("{people}/{limit}")
                                } else {
                                    people.to_string()
                                },
                            )),
                    ),
            )
        });
    let details = section()
        .gap(theme::sp(2.))
        .child(label_row("Details").mb(theme::sp(2.)))
        .children(rows.into_iter().map(|(name, value)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme::sp(12.))
                .min_h(theme::sp(28.))
                .text_size(theme::TEXT_CONTROL)
                .child(div().text_color(theme::TEXT_3).child(name))
                .child(
                    div()
                        .text_color(theme::TEXT_2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value),
                )
        }));
    let text = description
        .chars()
        .take(DESCRIPTION_MAX)
        .collect::<String>();
    let body: AnyElement = if text.trim().is_empty() {
        div()
            .text_size(theme::TEXT_CONTROL)
            .line_height(relative(1.5))
            .text_color(theme::TEXT_3)
            .child("No description set.")
            .into_any_element()
    } else {
        description_body(text, cx)
    };
    let desc = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(theme::sp(200.))
        .gap(theme::sp(8.))
        .p(theme::sp(16.))
        .child(label_row("Description"))
        .child(
            div()
                .id("vinfo-text")
                .keyboard()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .gap(theme::sp(6.))
                .pr(theme::sp(4.))
                .overflow_y_scroll()
                .role(gpui::Role::Region)
                .aria_label("Description")
                .child(body),
        );
    div()
        .flex()
        .flex_col()
        .size_full()
        .child(about)
        .child(details)
        .child(desc)
        .into_any_element()
}

/// At most this many characters of a description are shown (`DESCRIPTION_MAX`).
const DESCRIPTION_MAX: usize = 2000;
/// At most this many pictures are offered, whatever the server sends.
const IMAGES_MAX: usize = 8;

/// The description with web links, and a "Show image" button under it for
/// each picture address. The site a picture is on would see who looks at it,
/// so nothing loads until the person asks; the native core has no fetcher
/// for remote pictures yet, so the button opens the picture in the browser.
fn description_body(text: String, cx: &mut Context<Chat>) -> AnyElement {
    use gpui::{HighlightStyle, InteractiveText, StyledText, UnderlineStyle};
    let links = super::lines::links(&text);
    let mut images: Vec<String> = Vec::new();
    for (_, url) in &links {
        let path = url
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let picture = [".png", ".jpg", ".jpeg", ".gif", ".webp"]
            .iter()
            .any(|e| path.ends_with(e));
        if picture && !images.contains(url) && images.len() < IMAGES_MAX {
            images.push(url.clone());
        }
    }
    let highlights: Vec<_> = links
        .iter()
        .map(|(r, _)| {
            (
                r.clone(),
                HighlightStyle {
                    color: Some(theme::colour(theme::ACCENT_TEXT)),
                    underline: Some(UnderlineStyle {
                        thickness: gpui::px(1.),
                        color: Some(theme::colour(theme::ACCENT_TEXT)),
                        wavy: false,
                    }),
                    ..Default::default()
                },
            )
        })
        .collect();
    let ranges: Vec<_> = links.iter().map(|(r, _)| r.clone()).collect();
    let urls: Vec<String> = links.into_iter().map(|(_, u)| u).collect();
    let styled = StyledText::new(text).with_highlights(highlights);
    let content = InteractiveText::new("vinfo-desc", styled)
        .on_click(ranges, move |n, _, cx| cx.open_url(&urls[n]));
    div()
        .flex()
        .flex_col()
        .gap(theme::sp(6.))
        .child(
            div()
                .text_size(theme::TEXT_CONTROL)
                .line_height(relative(1.5))
                .text_color(theme::TEXT_2)
                .whitespace_normal()
                .child(content),
        )
        .children(images.into_iter().enumerate().map(|(i, url)| {
            let host = url
                .split("://")
                .nth(1)
                .and_then(|r| r.split(['/', '?', '#']).next())
                .unwrap_or_default()
                .to_owned();
            let open = url.clone();
            div()
                .id(("vinfo-reveal", i))
                .keyboard()
                .flex()
                .flex_none()
                .items_center()
                .gap(theme::sp(10.))
                .min_h(theme::sp(44.))
                .py(theme::sp(6.))
                .px(theme::sp(10.))
                .border_1()
                .border_dashed()
                .border_color(theme::CONTROL_BORDER)
                .rounded(theme::RADIUS_CONTROL)
                .bg(theme::SURFACE)
                .text_color(theme::TEXT_2)
                .text_size(theme::TEXT_CONTROL)
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .role(gpui::Role::Button)
                .tooltip(crate::ui::tooltip(url))
                .hover(|d| d.border_color(theme::CONTROL_HOVER).text_color(theme::TEXT))
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&open)))
                .child(Icon::new("image").size(theme::sp(18.)).color(theme::TEXT_3))
                .child(
                    div().flex().flex_col().min_w_0().child("Show image").child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_OVERLINE)
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme::TEXT_3)
                            .child(format!("{host} will see that you viewed it.")),
                    ),
                )
        }))
        .into_any_element()
}
