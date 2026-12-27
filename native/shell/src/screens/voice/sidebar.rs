//! Voice mode's sidebar (`VoiceSidebar.tsx`, `sidebar.css`): the server on
//! screen with its switcher, then its channels by category and the people
//! in them, the people elsewhere, channel dragging and Alt+Arrow reordering,
//! and holding a person to move them to another voice channel.
use super::{
    menus,
    model::{self, Channel, DropRow, Edge, Mark},
    screen::{Ask, NewKind, TextAsk, TextRun, VoiceScreen},
    session, style,
};
use crate::ui::Keyboard as _;
use crate::{
    theme,
    ui::{
        Avatar, Icon, IconButton, MenuRow, Popover, Scrollbar, menu_rule, overline,
        popover::Placement, popover_surface,
    },
};
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, Context, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, RenderOnce, SharedString, Styled, Window, div,
    prelude::*,
};
use invid_core::{
    session::{Member, View},
    sidebar::Destination,
    voice::Command,
};
use std::collections::HashMap;
use std::time::Duration;

/// The ring round a 24px picture while its person speaks.
#[derive(IntoElement)]
pub(super) struct SpeakingRing {
    pub in_channel: bool,
    pub speaking: bool,
}

impl RenderOnce for SpeakingRing {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let seen_speech = window.use_keyed_state("speaking-ring", cx, |_, _| false);
        if *seen_speech.read(cx) != self.in_channel && (self.speaking || !self.in_channel) {
            seen_speech.update(cx, |seen, _| *seen = self.in_channel);
        }
        let ring = div()
            .absolute()
            .top(theme::sp(-4.))
            .left(theme::sp(-4.))
            .size(theme::sp(32.))
            .rounded_full()
            .border_2()
            .border_color(theme::ONLINE);
        if self.speaking {
            ring.into_any_element()
        } else if *seen_speech.read(cx) && !cx.reduce_motion() {
            // Brief pauses keep the indicator steady. The release is visual only.
            ring.with_animation(
                "speaking-release",
                Animation::new(Duration::from_millis(240)).with_max_fps(30.),
                |ring, progress| ring.opacity((1.5 * (1. - progress)).min(1.)),
            )
            .into_any_element()
        } else {
            gpui::Empty.into_any_element()
        }
    }
}

/// A channel being dragged to a new place.
#[derive(Clone)]
pub struct ChannelDrag(pub String);

/// A person held to move them to another voice channel.
#[derive(Clone)]
pub struct MemberDrag {
    pub id: u64,
    pub name: String,
}

/// Where a dragged channel would land, from the rows of its group.
#[derive(Default)]
pub struct Drag {
    pub channel: Option<String>,
    pub rows: HashMap<String, DropRow>,
    pub slot: Option<(String, Edge)>,
    pub member: Option<u64>,
    pub over: Option<String>,
    /// Previews: kept without a drag under way, the held name (if any)
    /// drawn at a place in the screen as GPUI draws it under the pointer.
    pub still: Option<Option<(SharedString, gpui::Point<gpui::Pixels>)>>,
}

impl Drag {
    /// While dragging GPUI draws the held name; a preview's still drag
    /// draws it here.
    pub fn held(&self, _: &App) -> Option<AnyElement> {
        let (name, at) = self.still.clone().flatten()?;
        Some(
            div()
                .absolute()
                .left(at.x)
                .top(at.y)
                .child(held_chip(name))
                .into_any_element(),
        )
    }
}

/// The empty view a channel drag carries: the row stays, dimmed.
struct Nothing;
impl Render for Nothing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The held person's name, following the pointer (`.vheld`).
pub struct Held {
    name: SharedString,
}

impl Render for Held {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        held_chip(self.name.clone())
    }
}

/// Which member row the pointer is on, and which row's LIVE or Watch
/// together button: the row reads the person's profile ahead only while
/// the pointer is on the row itself.
#[derive(Default)]
pub struct RowHover {
    row: std::cell::Cell<Option<u64>>,
    button: std::cell::Cell<Option<u64>>,
}

impl RowHover {
    /// The pointer entered or left `id`'s row.
    fn row(&self, id: u64, name: &str, hovered: bool, cx: &mut App) {
        if hovered {
            self.row.set(Some(id));
            if self.button.get() != Some(id) {
                crate::ui::profile_card::hover(id, name, true, cx);
            }
        } else {
            if self.row.get() == Some(id) {
                self.row.set(None);
            }
            crate::ui::profile_card::hover(id, name, false, cx);
        }
    }

    /// The pointer entered or left a button on `id`'s row.
    fn button(&self, id: u64, name: &str, hovered: bool, cx: &mut App) {
        if hovered {
            self.button.set(Some(id));
            crate::ui::profile_card::hover(id, name, false, cx);
        } else {
            if self.button.get() == Some(id) {
                self.button.set(None);
            }
            // Back on the row itself.
            if self.row.get() == Some(id) {
                crate::ui::profile_card::hover(id, name, true, cx);
            }
        }
    }
}

/// The LIVE badge: 20px high, 11px text.
fn live_badge() -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(theme::sp(20.))
        // 5px each side, the border's included.
        .px(theme::sp(4.))
        .rounded(theme::RADIUS_CONTROL)
        .border_1()
        .border_color(theme::ACCENT)
        .bg(theme::ACCENT)
        .child(
            crate::ui::Spaced::new("LIVE")
                .size(theme::sp(11.))
                .weight(FontWeight::BOLD)
                .tracking(0.1)
                .color(theme::WHITE),
        )
}

/// `.vheld`: the held person's avatar and name in a pill.
fn held_chip(name: SharedString) -> gpui::Div {
    {
        div()
            .flex()
            .items_center()
            .gap(theme::sp(6.))
            .pl(theme::sp(4.))
            .pr(theme::sp(10.))
            .py(theme::sp(4.))
            .border_1()
            .border_color(theme::ACCENT_LINE)
            .rounded(theme::RADIUS_PILL)
            .bg(theme::RAISED)
            .shadow(theme::shadow_pop())
            .text_size(theme::TEXT_CONTROL)
            .font_weight(FontWeight::SEMIBOLD)
            .child(Avatar::new(name.clone()).size(theme::sp(20.)).round(true))
            .child(name)
    }
}

impl VoiceScreen {
    pub(super) fn sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if !cx.has_active_drag()
            && self.drag.still.is_none()
            && (self.drag.channel.is_some() || self.drag.member.is_some())
        {
            self.drag = Drag::default();
        }
        let header = self.server_header(window, cx);
        let body = self.channel_list(window, cx);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(header)
            .child(body)
            .into_any_element()
    }

    fn server_header(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let connected = session.connected_view().is_some();
        let here = session.here();
        let ended = session.ended_here().map(|e| e.why.clone());
        let name = if session.viewed().is_some() {
            session.viewed_name()
        } else {
            "Voice servers".into()
        };
        let address = session.viewed_address();
        let phase = session.phase();
        let brief = (!connected && (here || ended.is_some()))
            .then(|| model::connection_view(phase.as_ref(), ended.as_ref(), &name, &address))
            .flatten();
        let sub = if session.viewed().is_none() {
            "No bookmarks yet".to_string()
        } else if let Some(view) = session.connected_view() {
            let off = view.community.service != invid_core::community::Service::Running;
            format!(
                "{} online{}",
                view.members.len(),
                if off { " · voice is offline" } else { "" }
            )
        } else if let Some(b) = &brief {
            b.sub.clone()
        } else {
            format!("Bookmark · {address}")
        };
        let sub_danger = brief
            .as_ref()
            .is_some_and(|b| b.tone == model::Tone::Danger)
            && matches!(ended, Some(model::Ended::GaveUp(_)));
        let dot = if connected {
            Some(theme::ONLINE)
        } else {
            brief.as_ref().and_then(|b| {
                b.dot.map(|_| match b.tone {
                    model::Tone::Warn => theme::WARN,
                    model::Tone::Idle => theme::TEXT_3,
                    model::Tone::Danger => theme::DANGER_TEXT,
                })
            })
        };
        let open = self.switcher;
        let trigger = div()
            .id("vserver-switch")
            .keyboard()
            .flex()
            .flex_1()
            .items_center()
            .gap(theme::sp(12.))
            .min_w_0()
            .h(theme::sp(52.))
            .px(theme::sp(6.))
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .role(gpui::Role::Button)
            .aria_label("Switch server")
            .aria_expanded(open)
            .when(open, |d| d.bg(theme::RAISED))
            .hover(|s| s.bg(theme::RAISED))
            .tooltip(crate::ui::tooltip("Switch server"))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    // Outside dismissal also runs on mouse down. Use the state
                    // from this frame so that one press can only toggle once.
                    this.switcher = !open;
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                if event.mouse_position().is_none() {
                    this.switcher = !open;
                    cx.notify();
                }
            }))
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
                            .gap(theme::sp(6.))
                            .min_w_0()
                            .h(theme::sp(22.))
                            .when_some(dot, |d, c| d.child(style::dot(8., c)))
                            .child(
                                div().min_w_0().overflow_hidden().child(
                                    crate::ui::Spaced::new(name.clone())
                                        .uppercase()
                                        .font(theme::display_font())
                                        .size(theme::sp(20.))
                                        .line_height(theme::sp(22.))
                                        .tracking(0.02),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .line_height(theme::sp(18.))
                            .text_color(if sub_danger {
                                theme::DANGER_TEXT
                            } else {
                                theme::TEXT_3
                            })
                            .truncate()
                            .child(sub),
                    ),
            )
            .child(
                Icon::new("unfold_more")
                    .size(theme::sp(20.))
                    .color(theme::TEXT_3),
            );
        let menu = open.then(|| self.switcher_menu(cx));
        let mut popover = Popover::new(
            "vswitcher",
            open,
            trigger,
            cx.listener(|this, _: &(), _, cx| {
                this.switcher = false;
                cx.notify();
            })
            .into_dismiss(),
        )
        .block()
        .placement(Placement::BelowStart)
        .gap(theme::sp(3.5))
        .shift(theme::sp(2.));
        if let Some(menu) = menu {
            popover = popover.content(menu);
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(theme::sp(12.))
            .h(theme::PANE_HEAD)
            .pl(theme::sp(10.))
            .pr(theme::sp(12.))
            .border_b_1()
            .border_color(theme::BORDER)
            .child(div().flex_1().min_w_0().child(popover))
            .into_any_element()
    }

    /// The switcher's menu: saved servers, connecting, connect on startup,
    /// and managing the connected server.
    fn switcher_menu(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let viewed = session.viewed();
        let words: Vec<_> = (session.saved.iter())
            .map(|s| connection_word(session, &s.address))
            .collect();
        let saved = session.saved.clone();
        let startup = viewed.and_then(|i| saved.get(i).cloned());
        // Connected or on the way: this can be closed here.
        let open = session.viewed_live().map(|l| l.address.clone());
        let manage: Vec<(&'static str, &'static str, u8)> = match session.connected_view() {
            Some(view) => {
                let s = &view.board.standing;
                let mut items = Vec::new();
                if model::has(s, "role.manage") {
                    items.push(("shield_person", "Roles", 0));
                }
                if model::has(s, "member.ban") {
                    items.push(("gavel", "Bans", 1));
                }
                if !s.admin {
                    items.push(("verified_user", "Use privilege key", 2));
                }
                items
            }
            None => Vec::new(),
        };
        // This server: everyone can mark it read or mute it here.
        let this_server = session.connected_view().map(|view| {
            let unread = !view.text.badges.is_empty();
            let muted = session
                .profile()
                .is_some_and(|p| p.server_notify(&view.community.server.id).muted);
            (unread, muted, super::invites::may_invite(view))
        });
        let groups = super::bookmarks::menu_groups(session);
        let full = saved.len() >= super::bookmarks::MAX;
        let mut list = div().flex().flex_col().w(theme::sp(283.)).p(theme::sp(4.));
        if !saved.is_empty() {
            list = list.child(
                div()
                    .px(theme::sp(8.))
                    .pt(theme::sp(6.))
                    .pb(theme::sp(4.))
                    .child(overline("Bookmarks")),
            );
        }
        let folders = groups.iter().any(|(f, _)| f.is_some());
        let order: Vec<(Option<String>, usize)> = groups
            .iter()
            .flat_map(|(folder, items)| {
                items
                    .iter()
                    .enumerate()
                    .map(move |(n, i)| ((n == 0).then(|| folder.clone()).flatten(), *i))
            })
            .collect();
        for (heading, i) in order {
            let server = &saved[i];
            if let Some(heading) = heading {
                list = list.child(
                    div()
                        .px(theme::sp(8.))
                        .pt(theme::sp(8.))
                        .pb(theme::sp(2.))
                        .child(overline(heading).size(theme::sp(10.))),
                );
            } else if folders
                && groups
                    .last()
                    .is_some_and(|(f, items)| f.is_none() && items.first() == Some(&i))
            {
                list = list.child(
                    div()
                        .mx(theme::sp(8.))
                        .my(theme::sp(4.))
                        .h(theme::sp(1.))
                        .bg(theme::BORDER),
                );
            }
            let label = server.label().to_owned();
            let live_word = words[i];
            let (view, remove) = (server.address.clone(), server.address.clone());
            let remove_label = format!("Remove {label} from bookmarks");
            let row = div()
                .id(("vswitcher-row", i))
                .group("vswitcher-row")
                .flex()
                .items_center()
                .gap(theme::sp(2.))
                .rounded(theme::RADIUS_CONTROL)
                .hover(|s| s.bg(theme::RAISED))
                .child(
                    div()
                        .id(("vswitcher-server", i))
                        .keyboard()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(theme::sp(10.))
                        .min_w_0()
                        .min_h(theme::sp(44.))
                        .px(theme::sp(8.))
                        .cursor_pointer()
                        .role(gpui::Role::MenuItem)
                        .aria_label(SharedString::from(label.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switcher = false;
                            this.session.update(cx, |s, cx| s.view_server(&view, cx));
                        }))
                        .child(style::tile(
                            model::server_initials(&label),
                            28.,
                            13.,
                            theme::RADIUS_CONTROL,
                        ))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(label.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(theme::TEXT_META)
                                        .text_color(theme::TEXT_3)
                                        .truncate()
                                        .child(server.address.clone()),
                                ),
                        )
                        .when_some(live_word, |d, (word, colour)| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(theme::sp(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colour)
                                    .child(word),
                            )
                        })
                        .when(viewed == Some(i), |d| {
                            d.child(Icon::new("check").size(theme::sp(16.)).color(theme::ACCENT))
                        }),
                )
                .child(
                    div()
                        .id(("vswitcher-remove", i))
                        .keyboard()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(theme::sp(28.))
                        .mr(theme::sp(6.))
                        .rounded(theme::RADIUS_CONTROL)
                        .cursor_pointer()
                        .group("vremove")
                        .role(gpui::Role::MenuItem)
                        .aria_label(SharedString::from(remove_label.clone()))
                        .tooltip(crate::ui::tooltip(remove_label.clone()))
                        .hover(|s| s.bg(theme::OVERLAY))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switcher = false;
                            this.ask_remove(&remove, cx);
                        }))
                        .child(
                            Icon::new("bookmark_remove")
                                .size(theme::sp(18.))
                                .color(theme::TEXT_3)
                                .hover_color("vremove", theme::DANGER_TEXT),
                        ),
                );
            list = list.child(row);
        }
        if !saved.is_empty() {
            list = list.child(menu_rule());
        }
        list = list.child(
            div()
                .id("vswitcher-connect-tip")
                .when(full, |d| {
                    d.tooltip(crate::ui::tooltip(super::bookmarks::FULL))
                })
                .child(
                    MenuRow::new("vswitcher-connect", "Connect to a server…")
                        .icon("add")
                        .disabled(full)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.switcher = false;
                            this.open_connect(None, window, cx);
                        })),
                ),
        );
        list = list.child(
            MenuRow::new("vswitcher-manage", "Manage bookmarks…")
                .icon("bookmarks")
                .trailing(
                    Icon::new("chevron_right")
                        .size(theme::sp(16.))
                        .color(theme::TEXT_3),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.switcher = false;
                    this.open_bookmarks(window, cx);
                })),
        );
        if let Some(server) = startup {
            let on = server.startup;
            let address = server.address.clone();
            list = list.child(
                div()
                    .id("vswitcher-startup-tip")
                    .tooltip(crate::ui::tooltip(
                        "Connects when Invid Desktop opens, unless you were in another server when it closed: then it goes back there.",
                    ))
                    .child(
                        MenuRow::new(
                            "vswitcher-startup",
                            format!("Connect to {} on startup", server.label()),
                        )
                        .icon(if on { "check_box" } else { "check_box_outline_blank" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.switcher = false;
                            this.session.update(cx, |s, cx| s.set_startup(&address, !on, cx));
                        })),
                    ),
            );
        }
        if let Some(address) = open {
            list = list.child(
                div()
                    .id("vswitcher-disconnect-tip")
                    .tooltip(crate::ui::tooltip(
                        "Until you connect again, or Invid Desktop opens again.",
                    ))
                    .child(
                        MenuRow::new("vswitcher-disconnect", "Disconnect from this server")
                            .icon("link_off")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.switcher = false;
                                this.session.update(cx, |s, cx| s.disconnect(&address, cx));
                            })),
                    ),
            );
        }
        if let Some((unread, muted, invite)) = this_server {
            list = list
                .child(menu_rule())
                .when(invite, |d| {
                    d.child(
                        MenuRow::new("vserver-invite", "Invite people…")
                            .icon("person_add")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.switcher = false;
                                this.open_ask(Ask::Invite(None), window, cx);
                            })),
                    )
                })
                .child(
                    MenuRow::new("vserver-read", "Mark server as read")
                        .icon("mark_chat_read")
                        .disabled(!unread)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.switcher = false;
                            menus::mark_server_read(this, cx);
                            cx.notify();
                        })),
                )
                .child(
                    MenuRow::new(
                        "vserver-mute",
                        if muted {
                            "Unmute server"
                        } else {
                            "Mute server"
                        },
                    )
                    .icon(if muted {
                        "notifications_active"
                    } else {
                        "notifications_off"
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.switcher = false;
                        menus::change_notify(this, cx, |p| p.muted = !muted);
                        cx.notify();
                    })),
                );
        }
        if !manage.is_empty() {
            list = list.child(menu_rule()).child(
                div()
                    .px(theme::sp(8.))
                    .pt(theme::sp(6.))
                    .pb(theme::sp(4.))
                    .child(overline("Manage this server")),
            );
            for (icon, label, which) in manage {
                list = list.child(
                    MenuRow::new(SharedString::from(format!("vmanage-{which}")), label)
                        .icon(icon)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switcher = false;
                            match which {
                                0 => this.open_ask(Ask::Roles, window, cx),
                                1 => this.open_ask(Ask::Bans, window, cx),
                                _ => this.open_ask(
                                    Ask::Text(TextAsk {
                                        title: "Use privilege key".into(),
                                        label: "Privilege key".into(),
                                        action: "Redeem".into(),
                                        optional: false,
                                        max: 64,
                                        run: TextRun::PrivilegeKey,
                                        value: String::new(),
                                        note: None,
                                    }),
                                    window,
                                    cx,
                                ),
                            }
                        })),
                );
            }
        }
        popover_surface()
            .id("vrole-8-441")
            .role(gpui::Role::Menu)
            .aria_label("Voice servers")
            .child(list)
            .into_any_element()
    }

    fn channel_list(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view().cloned() else {
            let here = session.here();
            let name = session.viewed_name();
            let address = session.viewed_address();
            let ended = session.ended_here().map(|e| e.why.clone());
            let brief = (here || ended.is_some())
                .then(|| {
                    model::connection_view(
                        session.phase().as_ref(),
                        ended.as_ref(),
                        &name,
                        &address,
                    )
                })
                .flatten();
            let (label, text, tone) = match &brief {
                Some(b) => (b.label, b.text, Some(b.tone)),
                None => (
                    "Not connected",
                    "Channels and people show once you connect.",
                    None,
                ),
            };
            let colour = match tone {
                Some(model::Tone::Warn) => theme::WARN,
                Some(model::Tone::Danger) => theme::DANGER_TEXT,
                _ => theme::TEXT_3,
            };
            return div()
                .flex()
                .flex_col()
                .flex_1()
                .gap(theme::sp(6.))
                .px(theme::sp(20.))
                .py(theme::sp(24.))
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child(overline(label).color(colour))
                .child(text)
                .into_any_element();
        };
        let _ = window;
        let standing = &view.board.standing;
        let manage = model::has(standing, "channel.manage");
        let shown = session.shown();
        let me = standing.me;
        let notify = session
            .profile()
            .map(|p| p.server_notify(&view.community.server.id))
            .unwrap_or_default();
        let list = model::group_channels(&view.channels);
        let people = model::people(&view.members, &view.channels, &view.community);
        let collapsed = self.collapsed.clone();
        // Chromium kept an 11px gutter for the scrollbar once the list
        // overflowed, so rows end 10px further in (`.vchannels` is 8px in).
        let overflows = self.channels_scroll.max_offset().y > gpui::px(0.);
        let mut nav = div()
            .id("vchannels")
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .size_full()
            .pl(theme::sp(8.))
            .pr(theme::sp(if overflows { 18. } else { 8. }))
            .py(theme::sp(12.))
            .overflow_y_scroll()
            .track_scroll(&self.channels_scroll)
            .role(gpui::Role::Navigation)
            .aria_label("Channels");
        let ctx = RowCtx {
            view: &view,
            shown: shown.as_deref(),
            notify: &notify,
            manage,
            me,
            mine: view.voice.channel.as_deref(),
        };
        let loose_text = !list.loose.text.is_empty() || manage;
        let loose_voice = !list.loose.voice.is_empty() || manage || list.categories.is_empty();
        if loose_text {
            nav = nav.child(self.section_head(
                "Text channels",
                false,
                manage.then_some((NewKind::Text, None, "Create text channel")),
                cx,
            ));
        }
        for c in &list.loose.text {
            nav = nav.child(self.channel_block(c, &ctx, cx));
        }
        if loose_voice {
            nav = nav.child(self.section_head(
                "Voice channels",
                loose_text,
                manage.then_some((NewKind::Voice, None, "Create voice channel")),
                cx,
            ));
        }
        for c in &list.loose.voice {
            nav = nav.child(self.channel_block(c, &ctx, cx));
        }
        for cat in &list.categories {
            let empty = cat.group.text.is_empty() && cat.group.voice.is_empty();
            if empty && !manage {
                continue;
            }
            let open = !collapsed.iter().any(|id| id == cat.id);
            let keep = |c: &&Channel| {
                open || ctx.mine == Some(c.id)
                    || view.text.badges.get(c.id).is_some_and(|b| b.mentions > 0)
            };
            let mut block = div()
                .flex()
                .flex_col()
                .gap(theme::sp(4.))
                .child(self.category_head(cat, open, manage, &view, cx));
            if open && empty {
                block = block.child(
                    div()
                        .px(theme::sp(10.))
                        .pt(theme::sp(4.))
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child("No channels yet. Use + to add one."),
                );
            }
            for c in cat.group.text.iter().filter(keep) {
                block = block.child(self.channel_block(c, &ctx, cx));
            }
            for c in cat.group.voice.iter().filter(keep) {
                block = block.child(self.channel_block(c, &ctx, cx));
            }
            nav = nav.child(block);
        }
        let group = |label: String,
                     colour: Option<gpui::Rgba>,
                     members: Vec<&Member>,
                     nav: gpui::Stateful<gpui::Div>,
                     this: &mut Self,
                     cx: &mut Context<Self>| {
            let mut ul = div()
                .flex()
                .flex_col()
                .gap(theme::sp(4.))
                .mt(theme::sp(4.))
                .mb(theme::sp(6.))
                .pl(theme::sp(22.));
            for m in members {
                ul = ul.child(this.member_row(m, false, &ctx, cx));
            }
            nav.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mt(theme::sp(12.))
                            .mb(theme::sp(4.))
                            .px(theme::sp(10.))
                            .child(overline(label).color(colour.unwrap_or(theme::TEXT_3))),
                    )
                    .child(ul),
            )
        };
        if !people.unseen.is_empty() {
            nav = group(
                "In a channel you can't see".into(),
                None,
                people.unseen.clone(),
                nav,
                self,
                cx,
            );
        }
        for (role, members) in &people.hoisted {
            let colour = role.colour.as_deref().and_then(style::hex_colour);
            nav = group(
                format!("{} — {}", role.name, members.len()),
                colour,
                members.clone(),
                nav,
                self,
                cx,
            );
        }
        if !people.rest.is_empty() {
            nav = group(
                "Not in a channel".into(),
                None,
                people.rest.clone(),
                nav,
                self,
                cx,
            );
        }
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(nav)
            // The thumb as Chromium drew it: 6px, 2px in from the edge,
            // between the 11px arrow buttons.
            .child(
                div()
                    .absolute()
                    .top(theme::sp(11.))
                    .bottom(theme::sp(11.))
                    .right(theme::sp(1.))
                    .w(theme::sp(8.))
                    .child(Scrollbar::new("vchannels-scroll", &self.channels_scroll)),
            )
            .into_any_element()
    }

    fn section_head(
        &mut self,
        label: &'static str,
        next: bool,
        create: Option<(NewKind, Option<String>, &'static str)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .items_center()
            .justify_between()
            .min_h(theme::sp(24.))
            .pl(theme::sp(10.))
            .pr(theme::sp(2.))
            .pb(theme::sp(4.))
            .when(next, |d| d.mt(theme::sp(12.)))
            .child(overline(label))
            .when_some(create, |d, (kind, category, words)| {
                d.child(
                    IconButton::new(SharedString::from(format!("vcreate-{label}")), "add", words)
                        .icon_size(theme::sp(18.))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_ask(Ask::NewChannel(kind, category.clone()), window, cx)
                        })),
                )
            })
            .into_any_element()
    }

    fn category_head(
        &mut self,
        cat: &model::CategoryGroup,
        open: bool,
        manage: bool,
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = cat.id.to_owned();
        let name = cat.name.to_owned();
        let image = view
            .community
            .category_images
            .get(cat.id)
            .cloned()
            .and_then(|path| {
                let key = format!("category:{path}");
                self.server_picture(invid_core::text::ServerPicture::Category(path), &key, cx)
            });
        let icon = model::category_icon(cat.icon).to_owned();
        let toggle_id = id.clone();
        let menu_id = id.clone();
        let menu_name = name.clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(theme::sp(2.))
            .mt(theme::sp(12.))
            .pl(theme::sp(4.))
            .pr(theme::sp(2.))
            .pb(theme::sp(4.))
            .child(
                div()
                    .id(SharedString::from(format!("vcategory-{id}")))
                    .keyboard()
                    .group("vcategory")
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(theme::sp(6.))
                    .min_w_0()
                    .h(theme::sp(28.))
                    .px(theme::sp(6.))
                    .rounded(theme::RADIUS_CONTROL)
                    .cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_expanded(open)
                    .aria_label(SharedString::from(name.clone()))
                    .text_color(theme::TEXT_3)
                    .hover(|s| s.text_color(theme::TEXT))
                    .on_click(cx.listener(move |this, _, _, cx| this.fold(&toggle_id, cx)))
                    .when(manage, |d| {
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                                this.category_menu(
                                    menu_id.clone(),
                                    menu_name.clone(),
                                    e.position,
                                    window,
                                    cx,
                                )
                            }),
                        )
                    })
                    .child(match image {
                        Some(img) => gpui::img(img)
                            .size(theme::sp(16.))
                            .rounded(theme::sp(2.))
                            .flex_none()
                            .into_any_element(),
                        None => Icon::new(icon)
                            .size(theme::sp(16.))
                            .color(theme::TEXT_3)
                            .hover_color("vcategory", theme::TEXT)
                            .into_any_element(),
                    })
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            crate::ui::Spaced::new(name.clone())
                                .uppercase()
                                .weight(FontWeight::SEMIBOLD)
                                .size(theme::sp(11.))
                                .line_height(theme::sp(16.5))
                                .tracking(0.1)
                                .color(theme::TEXT_3),
                        ),
                    )
                    .child(
                        Icon::new(if open { "expand_more" } else { "chevron_right" })
                            .size(theme::sp(16.))
                            .color(theme::TEXT_3)
                            .hover_color("vcategory", theme::TEXT),
                    ),
            )
            .when(manage, |d| {
                let category = id.clone();
                d.child(
                    IconButton::new(
                        SharedString::from(format!("vcreate-in-{id}")),
                        "add",
                        format!("Create channel in {name}"),
                    )
                    .icon_size(theme::sp(18.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_ask(
                            Ask::NewChannel(NewKind::Text, Some(category.clone())),
                            window,
                            cx,
                        )
                    })),
                )
            })
            .into_any_element()
    }

    /// Folds or unfolds a category, remembered per server.
    fn fold(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(at) = self.collapsed.iter().position(|c| c == id) {
            self.collapsed.remove(at);
        } else {
            self.collapsed.push(id.to_owned());
        }
        let session = self.session.read(cx);
        let rows = session.rows();
        // Categories deleted since are forgotten.
        let keep: Vec<String> = self
            .collapsed
            .iter()
            .filter(|c| {
                rows.iter()
                    .any(|r| matches!(r, invid_core::sidebar::Row::Category { id, .. } if id == *c))
            })
            .cloned()
            .collect();
        session.save_collapsed(&keep);
        cx.notify();
    }

    /// A custom emoji or category picture from the server, fetched once.
    pub(super) fn server_picture(
        &mut self,
        picture: invid_core::text::ServerPicture,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        super::pictures::server_picture(&self.session, picture, key, cx)
    }

    fn channel_block(&mut self, c: &Channel, ctx: &RowCtx, cx: &mut Context<Self>) -> AnyElement {
        let id = c.id.to_owned();
        let view = ctx.view;
        let badge = view.text.badges.get(c.id);
        let own = ctx.notify.channels.get(c.id);
        let muted = ctx.notify.muted || own.is_some_and(|n| n.muted);
        let selected = ctx.shown == Some(c.id);
        let mark = model::mark(
            badge.map_or(0, |b| b.unread),
            badge.map_or(0, |b| b.mentions),
            muted,
            selected,
        );
        let unread = mark != Mark::None;
        let mine = c.voice && ctx.mine == Some(c.id);
        let locked = c.voice && !c.allowed;
        let inside: Vec<&Member> = if c.voice {
            view.members
                .iter()
                .filter(|m| m.channel_id.as_deref() == Some(c.id))
                .collect()
        } else {
            Vec::new()
        };
        // A password doesn't stop a double-click: joining asks for it.
        let keyed =
            c.voice && c.details.has_password && view.community.server.has("channel.password");
        // The AFK channel: idle people are moved here (`channel.afk`).
        let afk = c
            .details
            .afk
            .filter(|_| c.voice && view.community.server.has("channel.afk"));
        let limit = if c.voice && view.community.server.has("channel.limit") {
            c.details.user_limit
        } else {
            0
        };
        let title = if !c.voice {
            if c.details.topic.is_empty() {
                c.name.to_owned()
            } else {
                format!("{}: {}", c.name, c.details.topic)
            }
        } else if mine {
            c.name.to_owned()
        } else if locked {
            format!("{}: you can't join this channel", c.name)
        } else if keyed {
            format!("{}: password required, double-click to join", c.name)
        } else {
            format!("{}: double-click to join", c.name)
        };
        let title = match self.session.read(cx).leaves_words() {
            Some(leaves) if c.voice && !mine && !locked => format!("{title}. {leaves}"),
            _ => title,
        };
        let dragging = self.drag.channel.as_deref() == Some(c.id);
        let line = self
            .drag
            .slot
            .as_ref()
            .filter(|(target, _)| target == c.id)
            .map(|(_, edge)| *edge);
        let drop_over = self.drag.over.as_deref() == Some(c.id);
        let manage = ctx.manage;
        let (click_id, menu_id, key_id, dbl_id) = (id.clone(), id.clone(), id.clone(), id.clone());
        let voice = c.voice;
        let icon_colour = if mine { theme::ONLINE } else { theme::TEXT_3 };
        let row = div()
            .id(SharedString::from(format!("vchannel-{id}")))
            .keyboard()
            .flex()
            .items_center()
            .gap(theme::sp(8.))
            .w_full()
            .min_h(theme::sp(36.))
            .px(theme::sp(10.))
            .rounded(theme::RADIUS_CONTROL)
            .relative()
            .cursor_pointer()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if selected || unread {
                theme::TEXT
            } else {
                theme::TEXT_2
            })
            .when(selected, |d| d.bg(theme::RAISED))
            // A drag's target is the row under the pointer, lit as hovered.
            .when(line.is_some() || drop_over, |d| {
                d.bg(theme::RAISED).text_color(theme::TEXT)
            })
            .when(muted && !selected, |d| d.opacity(0.55))
            .hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(c.name.to_owned()))
            .aria_selected(selected)
            .tooltip(crate::ui::tooltip(title))
            .on_click(cx.listener(move |this, e: &gpui::ClickEvent, _, cx| {
                if voice && e.click_count() >= 2 && !mine && !locked {
                    this.session.update(cx, |s, cx| s.join(dbl_id.clone(), cx));
                    return;
                }
                let id = click_id.clone();
                this.session.update(cx, |s, cx| s.select(id, cx));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    this.channel_menu(menu_id.clone(), e.position, window, cx)
                }),
            )
            .on_key_down(cx.listener(move |this, e: &gpui::KeyDownEvent, _, cx| {
                let k = &e.keystroke;
                if manage && k.modifiers.alt && (k.key == "up" || k.key == "down") {
                    let to = if k.key == "up" {
                        Destination::Up
                    } else {
                        Destination::Down
                    };
                    let session = this.session.read(cx);
                    session.send(Command::Reorder(session.rows(), key_id.clone(), to));
                    cx.stop_propagation();
                }
            }))
            .when(unread, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(theme::sp(-8.))
                        .top(theme::sp(14.))
                        .w(theme::sp(4.))
                        .h(theme::sp(8.))
                        .rounded_r(theme::sp(4.))
                        .bg(theme::TEXT),
                )
            })
            .child(
                Icon::new(if c.voice { "volume_up" } else { "tag" })
                    .size(theme::sp(18.))
                    .color(icon_colour),
            )
            .child(div().flex_1().min_w_0().truncate().child(c.name.to_owned()))
            .when(locked, |d| {
                d.child(Icon::new("lock").size(theme::sp(14.)).color(theme::TEXT_3))
            })
            .when(keyed && !locked, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("vchannel-key-{id}")))
                        .flex_none()
                        .role(gpui::Role::Image)
                        .aria_label("Password required")
                        .tooltip(crate::ui::tooltip("Password required"))
                        .child(Icon::new("key").size(theme::sp(14.)).color(theme::TEXT_3)),
                )
            })
            .when_some(afk, |d, minutes| {
                let says = format!(
                    "AFK channel: idle people are moved here {}",
                    model::afk_after(minutes)
                );
                d.child(
                    div()
                        .id(SharedString::from(format!("vchannel-afk-{id}")))
                        .flex_none()
                        .role(gpui::Role::Image)
                        .aria_label(SharedString::from(says.clone()))
                        .tooltip(crate::ui::tooltip(says))
                        .child(
                            Icon::new("bedtime")
                                .size(theme::sp(14.))
                                .color(theme::TEXT_3),
                        ),
                )
            })
            .when(c.details.is_default && c.voice, |d| {
                d.child(
                    Icon::new("star")
                        .size(theme::sp(14.))
                        .color(theme::DISABLED),
                )
            })
            .when(muted, |d| {
                d.child(
                    Icon::new("notifications_off")
                        .size(theme::sp(14.))
                        .color(theme::TEXT_3),
                )
            })
            .when(limit > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(theme::TEXT_META)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::TEXT_3)
                        .whitespace_nowrap()
                        .child(format!("{}/{limit}", inside.len())),
                )
            })
            .when(mark != Mark::None, |d| {
                d.child(style::count(mark.text(), matches!(mark, Mark::Mentions(_))))
            });
        let row = if manage {
            let drag_id = id.clone();
            row.on_drag(ChannelDrag(drag_id), |_, _, _, cx| cx.new(|_| Nothing))
        } else {
            row
        };
        let mut block = div()
            .id(SharedString::from(format!("vblock-{id}")))
            .relative()
            .flex()
            .flex_col()
            .rounded(theme::RADIUS_CONTROL)
            .when(dragging, |d| d.opacity(0.45))
            // `.channel.is-drop`: the tint, and a dashed outline 1px
            // outside the row (the margin keeps the row where it was).
            .when(drop_over, |d| {
                d.bg(theme::ACCENT_TINT)
                    .m(theme::sp(-1.))
                    .border_1()
                    .border_dashed()
                    .border_color(theme::ACCENT_LINE)
            })
            .child(row);
        // Where a dragged channel lands, in its group.
        let group_id = id.clone();
        let rows = model::group_of(&view.channels, c.id);
        block = block.on_drag_move::<ChannelDrag>(cx.listener(
            move |this, e: &gpui::DragMoveEvent<ChannelDrag>, window, cx| {
                let moving = e.drag(cx).0.clone();
                if !rows.contains(&moving) {
                    return;
                }
                // In 100% pixels, as DROP_REACH and the row's 36 are.
                let k = theme::scaled(1., window).as_f32();
                let top = e.bounds.origin.y.as_f32() / k;
                this.drag.channel = Some(moving.clone());
                this.drag.rows.insert(
                    group_id.clone(),
                    DropRow {
                        id: group_id.clone(),
                        top,
                        middle: top + 18.,
                        bottom: top + e.bounds.size.height.as_f32() / k,
                    },
                );
                let mut ordered: Vec<DropRow> = rows
                    .iter()
                    .filter_map(|r| this.drag.rows.get(r).cloned())
                    .collect();
                ordered.sort_by(|a, b| a.top.total_cmp(&b.top));
                let slot = model::drop_slot(&ordered, e.event.position.y.as_f32() / k);
                if slot != this.drag.slot {
                    this.drag.slot = slot;
                    cx.notify();
                }
            },
        ));
        block = block.on_drop::<ChannelDrag>(cx.listener(move |this, d: &ChannelDrag, _, cx| {
            if let Some((target, edge)) = this.drag.slot.take() {
                let session = this.session.read(cx);
                let rows = session.rows();
                let group = model::group_of(&rows, &d.0);
                if let Some(to) = model::drop_target(&group, &d.0, &target, edge) {
                    session.send(Command::Reorder(rows, d.0.clone(), Destination::Row(to)));
                }
            }
            this.drag = Drag::default();
            cx.notify();
        }));
        if c.voice {
            let over_id = id.clone();
            let drop_id = id.clone();
            block = block
                .on_drag_move::<MemberDrag>(cx.listener(
                    move |this, e: &gpui::DragMoveEvent<MemberDrag>, _, cx| {
                        this.drag.member = Some(e.drag(cx).id);
                        let inside = e.bounds.contains(&e.event.position);
                        let now = if inside {
                            Some(over_id.clone())
                        } else if this.drag.over.as_deref() == Some(over_id.as_str()) {
                            None
                        } else {
                            return;
                        };
                        if now != this.drag.over {
                            this.drag.over = now;
                            cx.notify();
                        }
                    },
                ))
                .on_drop::<MemberDrag>(cx.listener(move |this, m: &MemberDrag, _, cx| {
                    this.drop_member(m.id, Some(drop_id.clone()), cx);
                    this.drag = Drag::default();
                    cx.notify();
                }));
        }
        if !inside.is_empty() {
            let mut ul = div()
                .flex()
                .flex_col()
                .gap(theme::sp(4.))
                .mt(theme::sp(4.))
                .mb(theme::sp(6.))
                .pl(theme::sp(22.));
            for m in inside {
                ul = ul.child(self.member_row(m, mine, ctx, cx));
            }
            block = block.child(ul);
        }
        if let Some(edge) = line {
            block = block.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .h(theme::sp(2.))
                    .rounded(theme::sp(1.))
                    .bg(theme::ACCENT)
                    .when(edge == Edge::Before, |d| d.top(theme::sp(-3.)))
                    .when(edge == Edge::After, |d| d.bottom(theme::sp(-3.))),
            );
        }
        block.into_any_element()
    }

    fn member_row(
        &mut self,
        m: &Member,
        in_mine: bool,
        ctx: &RowCtx,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = ctx.view;
        let me = m.id == ctx.me;
        let elsewhere = me
            && m.channel_id.is_some()
            && m.channel_id == view.community.elsewhere
            && m.channel_id.as_deref() != ctx.mine;
        let standing = &view.board.standing;
        let movable = model::has(standing, "member.move")
            && !me
            && model::outranks(standing, m.id, &m.roles, m.admin);
        let speaking =
            in_mine && (view.voice.speaking.contains(&m.id) || (me && view.voice.talking));
        let whispering = super::whisper::from(view, m.id);
        let timed_out = session::timed_out(m.timeout_until);
        let quality = view.community.quality.get(&m.id).copied();
        let colour = if me {
            None
        } else {
            view.community
                .name_colour(&m.roles, m.admin)
                .filter(|_| {
                    // Only a role's colour, not the server default, as 1.0.0's memberColour.
                    view.community.roles.iter().rev().any(|r| {
                        (m.roles.contains(&r.id) || (m.admin && r.id == "admin"))
                            && r.colour.is_some()
                    })
                })
                .as_deref()
                .and_then(style::hex_colour)
        };
        // Watching together in your channel.
        let together = in_mine
            && (view.voice.watch.session.as_ref()).is_some_and(|s| s.viewers.contains(&m.id));
        // This device watches with them.
        let joined =
            (view.voice.watch.session.as_ref()).is_some_and(|s| s.viewers.contains(&ctx.me));
        let mut status = model::member_status(m, elsewhere, timed_out, speaking, whispering);
        if together {
            status.push_str(", watching together");
        }
        // Sharing their screen in your channel, and who watches.
        let live = in_mine
            && if me {
                matches!(
                    view.voice.share.local,
                    invid_core::share::Local::Sharing { .. }
                )
            } else {
                view.voice.share.sharers.contains(&m.id)
            };
        let watchers = live.then(|| super::viewers::watching(view, m.id)).flatten();
        let held = self.drag.member == Some(m.id);
        let picture = self.avatar(m.avatar.as_deref(), cx);
        let id = m.id;
        // The account name finds their profile; the other is what shows.
        let (name, account) = (m.shown().to_owned(), m.username.clone());
        let person = crate::ui::profile_card::Person {
            avatar: picture.clone(),
            ..super::status::person(&self.session, view, id, &m.username, cx)
        };
        let custom = person.custom.clone();
        let title = if elsewhere {
            Some(
                "In voice on your other device. Use Take voice back in the voice bar to join here."
                    .to_string(),
            )
        } else if m.away {
            Some(if m.away_message.is_empty() {
                "Away".to_string()
            } else {
                format!("Away: {}", m.away_message)
            })
        } else {
            None
        };
        // The row has room for the status's emoji; its words are on hover
        // and for screen readers, after why the person is away.
        let title = match (title, &custom) {
            (Some(t), Some(s)) if !elsewhere => Some(format!("{t} · {}", s.words)),
            (None, Some(s)) => Some(s.words.clone()),
            (title, _) => title,
        };
        if let Some(s) = &custom {
            status.push_str(&format!(", {}", s.words));
        }
        let surface = theme::SUNKEN;
        let mut avatar = Avatar::new(name.clone()).size(theme::sp(24.)).round(true);
        if let Some(p) = picture {
            avatar = avatar.picture(p);
        }
        let dim = if elsewhere {
            0.45
        } else if m.away {
            0.55
        } else {
            1.
        };
        let row = div()
            .id(SharedString::from(format!("vmember-{id}")))
            .debug_selector(move || format!("vmember-{id}"))
            .keyboard()
            .group("vmember")
            .flex()
            .items_center()
            .gap(theme::sp(8.))
            .w_full()
            .min_h(theme::sp(32.))
            .px(theme::sp(8.))
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .text_size(theme::TEXT_CONTROL)
            .text_color(if speaking { theme::TEXT } else { theme::TEXT_2 })
            .hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
            .when(held, |d| {
                d.opacity(0.45)
                    .border_1()
                    .border_dashed()
                    .border_color(theme::ACCENT_LINE)
            })
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(status))
            .when_some(title, |d, t| d.tooltip(crate::ui::tooltip(t)))
            .on_hover({
                let name = account.clone();
                let hover = self.row_hover.clone();
                move |hovered, _, cx| hover.row(id, &name, *hovered, cx)
            })
            .on_click(move |event: &gpui::ClickEvent, window, cx| {
                crate::ui::profile_card::show(
                    format!("vmember-{id}"),
                    person.clone(),
                    event,
                    window,
                    cx,
                );
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    this.member_menu(id, false, e.position, window, cx)
                }),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .size(theme::sp(24.))
                    .opacity(dim)
                    .child(avatar)
                    .child(SpeakingRing {
                        in_channel: in_mine,
                        speaking,
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .opacity(dim)
                    .when(elsewhere, |d| d.italic())
                    .when_some(colour, |d, c| d.text_color(c))
                    .child(if me {
                        format!("{name} (you)")
                    } else {
                        name.clone()
                    }),
            )
            .children(
                (custom.as_ref())
                    .and_then(|s| s.emoji())
                    .map(|e| e.opacity(dim)),
            )
            .when(elsewhere, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(theme::sp(3.))
                        .pl(theme::sp(4.))
                        .pr(theme::sp(6.))
                        .py(theme::sp(1.))
                        .border_1()
                        .border_color(theme::BORDER)
                        .rounded(theme::RADIUS_PILL)
                        .text_size(theme::sp(11.))
                        .line_height(theme::sp(16.))
                        .text_color(theme::TEXT_3)
                        .child(
                            Icon::new("devices")
                                .size(theme::sp(14.))
                                .color(theme::TEXT_3),
                        )
                        .child("Other device"),
                )
            })
            .when(live, |d| {
                if me {
                    d.child(
                        live_badge()
                            .id(SharedString::from(format!("vmember-live-{id}")))
                            .debug_selector(move || format!("vmember-badge-{id}"))
                            .tooltip(crate::ui::tooltip("Sharing their screen")),
                    )
                } else {
                    let group = SharedString::from(format!("vmember-live-{id}"));
                    d.child(
                        self.row_button(
                            id,
                            &account,
                            format!("Open {name}'s screen"),
                            model::Live::Share(id),
                            cx,
                        )
                        .group(group.clone())
                        .child(live_badge().group_hover(group, |s| s.border_color(theme::TEXT))),
                    )
                }
            })
            .when_some(watchers, |d, names| {
                d.child(super::viewers::badge(
                    SharedString::from(format!("vmember-viewers-{id}")),
                    &names,
                    theme::TEXT_3,
                ))
            })
            .when(together, |d| {
                if me {
                    d.child(
                        div()
                            .id(SharedString::from(format!("vmember-watch-{id}")))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(theme::CONTROL_SM)
                            .mr(theme::sp(-4.))
                            .tooltip(crate::ui::tooltip("Watching together"))
                            .child(
                                Icon::new("smart_display")
                                    .size(theme::sp(18.))
                                    .color(theme::TEXT_3),
                            ),
                    )
                } else {
                    // Accent until this device joins.
                    let colour = if joined {
                        theme::TEXT_3
                    } else {
                        theme::ACCENT_TEXT
                    };
                    d.child(
                        self.row_button(
                            id,
                            &account,
                            "Open Watch together".to_string(),
                            model::Live::Together,
                            cx,
                        )
                        .size(theme::CONTROL_SM)
                        // The icon lines up with the row's end; its box
                        // reaches into the row's padding.
                        .mr(theme::sp(-4.))
                        .border_1()
                        .border_color(gpui::transparent_black())
                        .hover(|s| s.bg(theme::OVERLAY).border_color(theme::CONTROL_BORDER))
                        .child(
                            Icon::new("smart_display")
                                .size(theme::sp(18.))
                                .color(colour),
                        ),
                    )
                }
            })
            .when(m.recording, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("vmember-recording-{id}")))
                        .debug_selector(move || format!("vmember-recording-{id}"))
                        .tooltip(crate::ui::tooltip("Recording this channel"))
                        .child(super::recording::mark(14.)),
                )
            })
            .when(whispering, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("vmember-whispering-{id}")))
                        .debug_selector(move || format!("vmember-whispering-{id}"))
                        .tooltip(crate::ui::tooltip(super::whisper::MARK))
                        .child(super::whisper::mark(14.)),
                )
            })
            .when(m.priority, |d| {
                d.child(
                    div()
                        .id(SharedString::from(format!("vmember-priority-{id}")))
                        .debug_selector(move || format!("vmember-priority-{id}"))
                        .tooltip(crate::ui::tooltip("Priority speaker"))
                        .child(super::recording::priority_mark(14.)),
                )
            })
            .when(timed_out, |d| {
                d.child(Icon::new("timer").size(theme::sp(14.)).color(theme::WARN))
            })
            .when(m.away, |d| {
                d.child(
                    Icon::new("schedule")
                        .size(theme::sp(14.))
                        .color(theme::TEXT_3),
                )
            })
            .when(m.admin, |d| {
                d.child(
                    Icon::new("shield")
                        .size(theme::sp(14.))
                        .color(theme::ACCENT_TEXT),
                )
            })
            .when(m.server_muted, |d| {
                d.child(style::off_icon(
                    "mic",
                    14.,
                    theme::colour(theme::DANGER_TEXT),
                    surface,
                ))
            })
            .when(!m.server_muted && m.muted, |d| {
                d.child(style::off_icon(
                    "mic",
                    14.,
                    theme::colour(theme::TEXT_3),
                    surface,
                ))
            })
            .when(m.deafened, |d| {
                d.child(
                    Icon::new("volume_off")
                        .size(theme::sp(14.))
                        .color(theme::TEXT_3),
                )
            })
            .when_some(
                quality.and_then(|q| model::signal_level(Some(&q))),
                |d, level| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("vsignal-{id}")))
                            .tooltip(crate::ui::tooltip(
                                model::signal_label(&quality.unwrap_or_default())
                                    .unwrap_or_default(),
                            ))
                            .child(style::signal(level)),
                    )
                },
            );
        if movable {
            row.on_drag(
                MemberDrag {
                    id,
                    name: name.clone(),
                },
                |m, _, _, cx| {
                    let name = m.name.clone();
                    cx.new(|_| Held { name: name.into() })
                },
            )
            .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    /// A button on `member`'s row that opens what `live` is, as its card in
    /// the chat does: it keeps its press from the row (whose click opens
    /// the profile card and whose drag moves the person) and its hover from
    /// the row's reading ahead.
    fn row_button(
        &self,
        member: u64,
        name: &str,
        label: String,
        live: model::Live,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let key = match live {
            model::Live::Share(_) => "live",
            model::Live::Together => "watch",
        };
        let id = format!("vmember-{key}-{member}");
        let debug = id.clone();
        let hover = self.row_hover.clone();
        let name = name.to_owned();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || debug)
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(label.clone()))
            .tooltip(crate::ui::tooltip(label))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(theme::CONTROL_SM)
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .on_hover(move |hovered, _, cx| hover.button(member, &name, *hovered, cx))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                // Already open: it becomes the large one.
                this.chat.update(cx, |chat, cx| chat.open_live(live, cx));
            }))
    }

    /// A website avatar for a member, from the shared cache.
    pub(super) fn avatar(
        &mut self,
        url: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<std::sync::Arc<gpui::RenderImage>> {
        let pictures = self.session.read(cx).pictures.clone();
        pictures.update(cx, |p, cx| p.avatar(url, cx))
    }

    /// Puts a person held and dropped in a channel (`drop`): yourself
    /// joins; others are moved, if this person may.
    fn drop_member(&mut self, id: u64, channel: Option<String>, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            return;
        };
        let Some(member) = view.members.iter().find(|m| m.id == id) else {
            return;
        };
        if member.channel_id == channel {
            return;
        }
        if id == view.board.standing.me {
            match channel {
                Some(c) => self.session.update(cx, |s, cx| s.join(c, cx)),
                None => session.leave_here(),
            }
        } else if model::has(&view.board.standing, "member.move") {
            session.send(Command::Moderate {
                user: id,
                action: invid_core::moderation::Action::Move(channel),
            });
        }
    }

    fn channel_menu(
        &mut self,
        id: String,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = menus::channel_items(self, &id, cx);
        crate::ui::context_menu::open(at, items, window, cx);
    }

    fn category_menu(
        &mut self,
        id: String,
        name: String,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = menus::category_items(self, id, name, cx);
        crate::ui::context_menu::open(at, items, window, cx);
    }

    pub(super) fn member_menu(
        &mut self,
        id: u64,
        offline: bool,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = menus::member_items(self, id, offline, cx);
        if !items.is_empty() {
            crate::ui::context_menu::open(at, items, window, cx);
        }
    }
}

/// How a server's Connection is, beside it in the switcher: nothing for one
/// that isn't connected and needs nothing.
pub(super) fn connection_word(
    session: &super::session::VoiceSession,
    address: &str,
) -> Option<(&'static str, gpui::Rgba)> {
    use super::session::ServerState;
    let signal = session.server_signal(address);
    Some(match signal.state {
        ServerState::Connected if signal.voice => ("In voice", theme::ONLINE),
        ServerState::Connected => ("Connected", theme::ONLINE),
        ServerState::Waiting | ServerState::Offline => {
            match session.connection(address).map(|l| &l.phase) {
                Some(Some(model::Phase::Reconnecting(_))) => ("Reconnecting", theme::WARN),
                _ => ("Connecting", theme::WARN),
            }
        }
        ServerState::Needs => match session.ended_at(address).map(|e| &e.why) {
            Some(model::Ended::Password(_)) => ("Needs password", theme::WARN),
            Some(model::Ended::Untrusted(_)) => ("Not trusted yet", theme::WARN),
            Some(model::Ended::Certificate(_)) => ("Certificate changed", theme::DANGER_TEXT),
            Some(model::Ended::Identity) => ("Identity changed", theme::DANGER_TEXT),
            _ => ("Needs new keys", theme::DANGER_TEXT),
        },
        ServerState::Lost => ("Disconnected", theme::TEXT_3),
        ServerState::Off => return None,
    })
}

/// What every row needs to know.
pub(super) struct RowCtx<'a> {
    pub view: &'a View,
    pub shown: Option<&'a str>,
    pub notify: &'a invid_core::voice_settings::ServerNotify,
    pub manage: bool,
    pub me: u64,
    pub mine: Option<&'a str>,
}

/// A dismiss callback from a listener taking `()`.
pub(super) trait IntoDismiss {
    fn into_dismiss(self) -> impl Fn(&mut Window, &mut App) + 'static;
}

impl<F: Fn(&(), &mut Window, &mut App) + 'static> IntoDismiss for F {
    fn into_dismiss(self) -> impl Fn(&mut Window, &mut App) + 'static {
        move |w, cx| self(&(), w, cx)
    }
}

pub(super) fn member_profile_status(member: &Member) -> String {
    if member.away && !member.away_message.is_empty() {
        member.away_message.clone()
    } else if member.away {
        "Away".into()
    } else if member.channel_id.is_some() {
        "In voice".into()
    } else {
        "On this server".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Entity, TestAppContext, VisualTestContext};

    fn screen<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<VoiceScreen>, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        cx.update(|cx| cx.set_global(super::super::together::NoPlayer));
        let (screen, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session(state, cx);
            VoiceScreen::new(session, window, cx)
        });
        for _ in 0..3 {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        }
        (screen, cx)
    }

    fn click(at: &str, cx: &mut VisualTestContext) {
        let bounds = cx
            .debug_bounds(Box::leak(at.to_owned().into_boxed_str()))
            .unwrap_or_else(|| panic!("{at} on screen"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
    }

    fn card_open(cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| crate::ui::context_menu::is_open(window, cx))
    }

    #[gpui::test]
    fn the_live_and_watch_together_buttons_open_them_not_the_profile_card(cx: &mut TestAppContext) {
        use invid_core::watch::Op;
        // Cara shares; ben and cara watch together; ana (you) neither.
        let (screen, cx) = screen("share-and-watch-cards", cx);
        click("vmember-live-3", cx);
        assert!(!card_open(cx));
        let shown = screen.read_with(cx, |s, cx| s.session.read(cx).shown_asked.borrow().clone());
        assert_eq!(shown, [(Some(3), false, true)]);
        click("vmember-watch-2", cx);
        assert!(!card_open(cx));
        let asked = screen.read_with(cx, |s, cx| s.session.read(cx).together.borrow().clone());
        assert_eq!(asked, [Op::Join]);
        // The row itself still opens the card.
        click("vmember-3", cx);
        assert!(card_open(cx));
    }

    #[gpui::test]
    fn your_own_row_has_no_buttons(cx: &mut TestAppContext) {
        let (_screen, cx) = screen("share-sharing-viewers", cx);
        // Ana shares: her badge is plain.
        assert!(cx.debug_bounds("vmember-badge-1").is_some());
        assert!(cx.debug_bounds("vmember-live-1").is_none());
    }
}
