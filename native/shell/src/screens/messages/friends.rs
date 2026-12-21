//! The Friends page (`Friends.tsx`, `.pane` and `.friend` in messages.css):
//! Online, All and Pending tabs, a search, friends to message or pick for a
//! group, and requests to accept or decline.
use super::{
    logic::{self, FriendTab},
    model::{Messenger, fail, open_site, profile_path},
    presence,
};
use crate::theme::sp;
use crate::{
    theme,
    ui::{
        Avatar, Button, Count, FieldEvent, Icon, IconButton, Spaced, TextField, context_menu,
        focus, overline,
    },
};
use gpui::{
    AnyElement, AppContext, Context, Entity, FontWeight, IntoElement, KeyDownEvent, MouseButton,
    Render, SharedString, Window, div, prelude::*, relative,
};
use invid_core::inbox::{Person, Request};

pub struct Friends {
    messenger: Entity<Messenger>,
    tab: FriendTab,
    search: Entity<TextField>,
    selected: Vec<u64>,
    answered: Vec<u64>,
}

/// `.pane__head`: 72px, the title, then the page's own controls.
pub fn pane_head(icon: &'static str, title: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(sp(16.))
        .h(theme::PANE_HEAD)
        .pl(sp(20.))
        .pr(sp(16.))
        .border_b_1()
        .border_color(theme::BORDER)
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(12.))
                .child(Icon::new(icon).color(theme::TEXT_3))
                .child(crate::ui::display_title(title)),
        )
}

/// `.empty.empty--large`.
pub fn large_empty(icon: &'static str, title: &'static str, sub: &'static str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(sp(8.))
        .px(sp(24.))
        .py(sp(48.))
        .text_center()
        .text_color(theme::TEXT_3)
        .child(Icon::new(icon).size(sp(40.)).color(theme::TEXT_3))
        .child(
            Spaced::new(title)
                .uppercase()
                .font(theme::display_font())
                .size(sp(18.))
                .line_height(sp(18. * theme::DISPLAY_LINE_HEIGHT))
                .tracking(theme::DISPLAY_TRACKING)
                .color(theme::TEXT),
        )
        .child(div().text_size(theme::TEXT_BODY).child(sub))
}

impl Friends {
    pub fn new(messenger: Entity<Messenger>, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextField::new(cx)
                .placeholder("Search friends")
                .label("Search friends")
                .leading_icon("search")
        });
        cx.subscribe(&search, |_, _, e: &FieldEvent, cx| {
            if *e == FieldEvent::Changed {
                cx.notify();
            }
        })
        .detach();
        cx.observe(&messenger, |_, _, cx| cx.notify()).detach();
        Self {
            messenger,
            tab: FriendTab::Online,
            search,
            selected: Vec::new(),
            answered: Vec::new(),
        }
    }

    /// The preview's tab.
    pub fn set_tab(&mut self, tab: FriendTab) {
        self.tab = tab;
    }

    pub fn select(&mut self, id: u64) {
        self.selected.push(id);
    }

    fn toggle(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(at) = self.selected.iter().position(|s| *s == id) {
            self.selected.remove(at);
        } else {
            self.selected.push(id);
        }
        cx.notify();
    }

    fn message(&mut self, people: Vec<Person>, cx: &mut Context<Self>) {
        self.messenger.update(cx, |m, cx| m.message(people, cx));
    }

    fn answer(&mut self, request: Request, accept: bool, cx: &mut Context<Self>) {
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        let id = request.person.id;
        let name = request.person.username.clone();
        self.answered.push(id);
        cx.notify();
        let job = inbox.answer(request, accept);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |f, cx| {
                match result {
                    Ok(()) => {
                        if accept {
                            crate::ui::toast::show(
                                crate::ui::Toast::done(
                                    "Friend added",
                                    format!("{name} is now on your friends list."),
                                ),
                                cx,
                            );
                        }
                        f.messenger.update(cx, |m, cx| m.reload_people(cx));
                    }
                    Err(e) => {
                        f.answered.retain(|a| *a != id);
                        fail("Couldn't answer the request", e, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn row(
        &mut self,
        n: usize,
        friend: &Person,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = self.selected.contains(&friend.id);
        let online = logic::is_online(friend.presence);
        let surface = if on { theme::RAISED } else { theme::CANVAS };
        let pictures = self.messenger.read(cx).pictures.clone();
        let mut avatar = Avatar::new(friend.username.clone())
            .size(sp(40.))
            .presence(Some(presence(friend.presence)))
            .surface(surface);
        if let Some(p) = super::model::picture(&pictures, friend.avatar.as_deref(), cx) {
            avatar = avatar.picture(p);
        }
        let (id, name) = (friend.id, friend.username.clone());
        let check = {
            let handle = focus::handle(("friend-check", id as usize), window, cx);
            let ring = focus::visible(&handle, window);
            div()
                .id(("friend-check", id as usize))
                .track_focus(&handle)
                .role(gpui::Role::CheckBox)
                .aria_label(SharedString::from(format!("Select {name}")))
                .aria_toggled(if on {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(sp(18.))
                .border_1()
                .border_color(if on {
                    theme::ACCENT
                } else {
                    theme::CONTROL_HOVER
                })
                .rounded(theme::RADIUS_CONTROL)
                .bg(if on { theme::ACCENT } else { theme::SUNKEN })
                .cursor_pointer()
                .tooltip(crate::ui::tooltip::tooltip(format!(
                    "{} {name}",
                    if on { "Deselect" } else { "Select" }
                )))
                .when(on, |d| {
                    d.child(Icon::new("check").size(sp(14.)).color(theme::WHITE))
                })
                .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
                .on_click(cx.listener(move |f, _, _, cx| f.toggle(id, cx)))
        };
        let person = friend.clone();
        let menu_person = friend.clone();
        div()
            .id(("friend", n))
            .role(gpui::Role::ListItem)
            .aria_label(SharedString::from(friend.username.clone()))
            .flex()
            .items_center()
            .gap(sp(12.))
            .py(sp(10.))
            .px(sp(12.))
            .border_t_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_CONTROL)
            .when(on, |d| d.bg(theme::RAISED))
            .when(!on, |d| d.hover(|s| s.bg(theme::SURFACE)))
            .child(check)
            .child(div().when(!online, |d| d.opacity(0.6)).child(avatar))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .gap(sp(2.))
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if online { theme::TEXT } else { theme::TEXT_2 })
                            .truncate()
                            .child(friend.username.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .truncate()
                            .child(logic::presence_label(friend)),
                    ),
            )
            .child(
                Button::new(("friend-message", n), "Message")
                    .small()
                    .icon("chat_bubble")
                    .icon_size(sp(16.))
                    .title(format!("Message {}", friend.username))
                    .on_click(cx.listener(move |f, _, _, cx| f.message(vec![person.clone()], cx))),
            )
            .child(
                IconButton::new(("friend-profile", n), "person", "View profile")
                    .icon_size(sp(18.))
                    .on_click(move |_, _, cx| open_site(&profile_path(id), cx)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |f, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let (me, me2, me3) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
                    let person = menu_person.clone();
                    let _ = me3;
                    let on = f.selected.contains(&id);
                    let items = vec![
                        context_menu::Item::action("Message", move |_, cx| {
                            let _ = me.update(cx, |f, cx| f.message(vec![person.clone()], cx));
                        })
                        .icon("chat"),
                        context_menu::Item::action("View profile", move |_, cx| {
                            open_site(&profile_path(id), cx)
                        })
                        .icon("person"),
                        context_menu::Item::Separator,
                        context_menu::Item::action(
                            if on { "Deselect" } else { "Select for a group" },
                            move |_, cx| {
                                let _ = me2.update(cx, |f, cx| f.toggle(id, cx));
                            },
                        )
                        .icon(if on { "close" } else { "group_add" }),
                    ];
                    context_menu::open(e.position, items, window, cx);
                }),
            )
            .into_any_element()
    }

    fn request(&mut self, n: usize, request: &Request, cx: &mut Context<Self>) -> AnyElement {
        let pictures = self.messenger.read(cx).pictures.clone();
        let p = &request.person;
        let mut avatar = Avatar::new(p.username.clone())
            .size(sp(40.))
            .presence(Some(presence(p.presence)));
        if let Some(pic) = super::model::picture(&pictures, p.avatar.as_deref(), cx) {
            avatar = avatar.picture(pic);
        }
        let id = p.id;
        let (decline, accept, menu) = (request.clone(), request.clone(), request.clone());
        div()
            .id(("request", n))
            .role(gpui::Role::ListItem)
            .aria_label(SharedString::from(p.username.clone()))
            .flex()
            .items_center()
            .gap(sp(12.))
            .py(sp(10.))
            .px(sp(12.))
            .border_t_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_CONTROL)
            .hover(|s| s.bg(theme::SURFACE))
            .child(avatar)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_col()
                    .gap(sp(2.))
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(p.username.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .truncate()
                            .child(format!("Wants to be friends · {}", request.sent)),
                    ),
            )
            .child(
                Button::new(("decline", n), "Decline")
                    .ghost()
                    .small()
                    .on_click(cx.listener(move |f, _, _, cx| f.answer(decline.clone(), false, cx))),
            )
            .child(
                Button::new(("accept", n), "Accept")
                    .primary()
                    .small()
                    .icon("check")
                    .on_click(cx.listener(move |f, _, _, cx| f.answer(accept.clone(), true, cx))),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, e: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let (a, d) = (cx.weak_entity(), cx.weak_entity());
                    let (ra, rd) = (menu.clone(), menu.clone());
                    let items = vec![
                        context_menu::Item::action("Accept", move |_, cx| {
                            let _ = a.update(cx, |f, cx| f.answer(ra.clone(), true, cx));
                        })
                        .icon("check"),
                        context_menu::Item::action("Decline", move |_, cx| {
                            let _ = d.update(cx, |f, cx| f.answer(rd.clone(), false, cx));
                        })
                        .icon("close"),
                        context_menu::Item::Separator,
                        context_menu::Item::action("View profile", move |_, cx| {
                            open_site(&profile_path(id), cx)
                        })
                        .icon("person"),
                    ];
                    context_menu::open(e.position, items, window, cx);
                }),
            )
            .into_any_element()
    }
}

impl Render for Friends {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.messenger.read(cx);
        let loaded = m.people_loaded;
        let error = m
            .people_error
            .map(|error| super::model::inbox_error(cx, error));
        let friends = m.friends.clone();
        let requests = m.requests.clone();
        let query = self.search.read(cx).value().trim().to_owned();
        let sections =
            logic::friend_sections(self.tab, &query, &friends, &requests, &self.answered);
        let unanswered = logic::unanswered(&requests, &self.answered);
        let picked: Vec<Person> = friends
            .iter()
            .filter(|f| self.selected.contains(&f.id))
            .cloned()
            .collect();
        let tab = self.tab;
        let tabs = div()
            .id("friend-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Filter friends")
            .flex()
            .gap(sp(2.))
            .p(sp(3.))
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_CONTROL)
            .bg(theme::SUNKEN)
            .on_key_down(cx.listener(|f, e: &KeyDownEvent, window, cx| {
                let at = FriendTab::ALL.iter().position(|t| *t == f.tab).unwrap_or(0);
                let next = match e.keystroke.key.as_str() {
                    "right" => (at + 1) % 3,
                    "left" => (at + 2) % 3,
                    "home" => 0,
                    "end" => 2,
                    _ => return,
                };
                cx.stop_propagation();
                f.tab = FriendTab::ALL[next];
                f.selected.clear();
                let handle = focus::handle(("friend-tab", next), window, cx);
                window.focus(&handle, cx);
                cx.notify();
            }))
            .children(FriendTab::ALL.iter().enumerate().map(|(n, t)| {
                let t = *t;
                let active = t == tab;
                let handle = focus::handle(("friend-tab", n), window, cx);
                let ring = focus::visible(&handle, window);
                div()
                    .id(("friend-tab", n))
                    .track_focus(&handle)
                    .role(gpui::Role::Tab)
                    .aria_label(t.label())
                    .aria_selected(active)
                    .relative()
                    .flex()
                    .items_center()
                    .gap(sp(6.))
                    .h(theme::CONTROL_SM)
                    .px(sp(12.))
                    .rounded(theme::RADIUS_CONTROL)
                    .text_size(theme::TEXT_CONTROL)
                    .font_weight(if active {
                        FontWeight::BOLD
                    } else {
                        FontWeight::SEMIBOLD
                    })
                    .text_color(if active { theme::CANVAS } else { theme::TEXT_3 })
                    .when(active, |d| d.bg(theme::TEXT))
                    .cursor_pointer()
                    .child(t.label())
                    .when(t == FriendTab::Pending && unanswered > 0, |d| {
                        d.child(Count::new(unanswered))
                    })
                    .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
                    .on_click(cx.listener(move |f, _, _, cx| {
                        f.tab = t;
                        f.selected.clear();
                        cx.notify();
                    }))
            }));
        let head = pane_head("group", "Friends")
            .child(div().w(sp(1.)).h(sp(20.)).bg(theme::CONTROL_BORDER))
            .child(tabs)
            .child(div().flex_1())
            .child(
                div()
                    .flex_shrink(1.)
                    .w(sp(260.))
                    .min_w_0()
                    .child(self.search.clone()),
            );
        let mut body: Vec<AnyElement> = Vec::new();
        let label = |text: String| {
            div()
                .pt(sp(16.))
                .pb(sp(8.))
                .child(overline(text))
                .into_any_element()
        };
        let nothing = if tab == FriendTab::Pending {
            sections.pending.is_empty()
        } else {
            sections.online.is_empty() && sections.offline.is_empty()
        };
        if tab == FriendTab::Pending {
            if !sections.pending.is_empty() {
                body.push(label(format!(
                    "Incoming requests — {}",
                    sections.pending.len()
                )));
                for (n, &i) in sections.pending.iter().enumerate() {
                    body.push(self.request(n, &requests[i], cx));
                }
            }
        } else {
            if !sections.online.is_empty() {
                body.push(label(format!("Online — {}", sections.online.len())));
            }
            for &i in &sections.online {
                body.push(self.row(i, &friends[i], window, cx));
            }
            if !sections.offline.is_empty() {
                body.push(label(format!("Offline — {}", sections.offline.len())));
            }
            for &i in &sections.offline {
                body.push(self.row(i, &friends[i], window, cx));
            }
        }
        if !loaded {
            // Nothing yet: loading, or why it couldn't, never "No friends".
            let status = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(sp(12.))
                .py(sp(64.))
                .px(sp(24.))
                .text_color(theme::TEXT_3)
                .text_center();
            body.push(match error {
                Some(error) => status
                    .child(error)
                    .child(
                        Button::new("friends-retry", "Try again").on_click(cx.listener(
                            |f, _, _, cx| f.messenger.update(cx, |m, cx| m.reload_people(cx)),
                        )),
                    )
                    .into_any_element(),
                None => status
                    .child(crate::ui::Busy::new("Loading friends"))
                    .into_any_element(),
            });
        } else if nothing {
            let (title, sub) = logic::friends_empty(tab, !query.is_empty(), !friends.is_empty());
            body.push(large_empty("person_search", title, sub).into_any_element());
        }
        let bar = (!picked.is_empty() && tab != FriendTab::Pending).then(|| {
            let group = picked.len() > 1;
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(sp(8.))
                .py(sp(12.))
                .px(sp(20.))
                .border_t_1()
                .border_color(theme::BORDER)
                .bg(theme::SURFACE)
                .child(
                    div()
                        .flex_1()
                        .text_color(theme::TEXT_2)
                        .child(format!("{} selected", picked.len())),
                )
                .child(
                    Button::new("clear-selection", "Clear")
                        .ghost()
                        .on_click(cx.listener(|f, _, _, cx| {
                            f.selected.clear();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(
                        "message-selection",
                        if group { "Start group" } else { "Message" },
                    )
                    .primary()
                    .icon(if group { "group_add" } else { "chat_bubble" })
                    .on_click(cx.listener(move |f, _, _, cx| f.message(picked.clone(), cx))),
                )
        });
        div()
            .id("friends")
            .role(gpui::Role::Region)
            .aria_label("Friends")
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .bg(theme::CANVAS)
            .line_height(relative(theme::LINE_HEIGHT))
            .child(head)
            .child(
                div()
                    .id("friends-scroll")
                    .flex_1()
                    .min_h_0()
                    .pt(sp(8.))
                    .px(sp(20.))
                    .pb(sp(20.))
                    .overflow_y_scroll()
                    .children(body),
            )
            .children(bar)
    }
}
