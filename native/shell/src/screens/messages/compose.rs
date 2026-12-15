//! New message and Add people (`Compose.tsx`, `.compose` in messages.css):
//! chips for the people chosen, suggestions from friends and then from a
//! search of every player, and the first message.
use super::{
    friends::pane_head,
    logic,
    model::{AddTo, Messenger, View, fail},
    presence,
};
use crate::theme::sp;
use crate::{
    theme,
    ui::{
        Alert, Avatar, Button, Chip, FieldChrome, FieldEvent, Icon, IconButton, IconButtonSize,
        TextField, alert::AlertKind, chips_box, overline, toast,
    },
};
use gpui::{
    AppContext, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, Render,
    SharedString, Task, Window, div, prelude::*, relative,
};
use invid_core::inbox::Person;
use std::time::Duration;

pub struct Compose {
    messenger: Entity<Messenger>,
    add_to: Option<AddTo>,
    chosen: Vec<Person>,
    to: Entity<TextField>,
    text: Entity<TextField>,
    found: Option<Vec<Person>>,
    searched_for: String,
    search: Option<Task<()>>,
    busy: bool,
}

impl Compose {
    pub fn new(
        messenger: Entity<Messenger>,
        to: Vec<Person>,
        add_to: Option<AddTo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Bare)
                .placeholder(if to.is_empty() {
                    "Search players by name"
                } else {
                    "Add another player"
                })
                .label("To")
        });
        let text = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Bare)
                .multiline(sp(160.))
                .placeholder("Write the first message")
                .label("First message")
        });
        cx.subscribe_in(&field, window, |c, f, e: &FieldEvent, window, cx| match e {
            FieldEvent::Changed => c.term_changed(f.read(cx).value().to_owned(), cx),
            FieldEvent::Submit => c.pick_first(window, cx),
            _ => cx.notify(),
        })
        .detach();
        cx.subscribe_in(&text, window, |c, _, e: &FieldEvent, window, cx| match e {
            FieldEvent::Submit => c.submit(window, cx),
            _ => cx.notify(),
        })
        .detach();
        cx.observe(&messenger, |_, _, cx| cx.notify()).detach();
        window.focus(&field.focus_handle(cx), cx);
        Self {
            messenger,
            add_to,
            chosen: to,
            to: field,
            text,
            found: None,
            searched_for: String::new(),
            search: None,
            busy: false,
        }
    }

    /// Type the first message (the preview's 04-compose).
    pub fn set_message(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.text.update(cx, |f, cx| f.set_value(text, cx));
        window.focus(&self.text.focus_handle(cx), cx);
    }

    pub fn to_focus(&self, cx: &gpui::App) -> FocusHandle {
        self.to.focus_handle(cx)
    }

    fn term(&self, cx: &gpui::App) -> String {
        self.to.read(cx).value().trim().to_owned()
    }

    fn term_changed(&mut self, term: String, cx: &mut Context<Self>) {
        let q = term.trim().to_owned();
        self.found = None;
        self.search = None;
        if q.chars().count() >= logic::MIN_SEARCH
            && let Some(inbox) = self.messenger.read(cx).inbox().cloned()
        {
            self.search = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let result = inbox.search_people(q.clone()).await;
                let _ = this.update(cx, |c, cx| {
                    c.found = Some(result.unwrap_or_default());
                    c.searched_for = q;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn members(&self) -> Vec<u64> {
        self.add_to
            .as_ref()
            .map(|a| a.members.clone())
            .unwrap_or_default()
    }

    fn matches(&self, cx: &gpui::App) -> Vec<Person> {
        let term = self.term(cx);
        let friends = &self.messenger.read(cx).friends;
        let members = self.members();
        logic::compose_matches(&term, friends, self.found.as_deref(), &members)
            .into_iter()
            .cloned()
            .collect()
    }

    fn toggle(&mut self, person: Person, window: &mut Window, cx: &mut Context<Self>) {
        let picked = self.chosen.iter().any(|p| p.id == person.id);
        if !picked && self.chosen.len() >= logic::MAX_RECIPIENTS {
            toast::show(
                crate::ui::Toast::info(
                    "That's the limit",
                    format!("A message can go to {} people.", logic::MAX_RECIPIENTS),
                ),
                cx,
            );
            return;
        }
        if picked {
            self.chosen.retain(|p| p.id != person.id);
        } else {
            self.chosen.push(person);
        }
        let empty = self.chosen.is_empty();
        self.to.update(cx, |f, cx| {
            f.clear(cx);
            f.set_placeholder(
                if empty {
                    "Search players by name"
                } else {
                    "Add another player"
                },
                cx,
            );
        });
        window.focus(&self.to.focus_handle(cx), cx);
        cx.notify();
    }

    fn pick_first(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.term(cx).is_empty() {
            return;
        }
        if let Some(first) = self.matches(cx).into_iter().next() {
            self.toggle(first, window, cx);
        }
    }

    fn ready(&self, cx: &gpui::App) -> bool {
        !self.chosen.is_empty()
            && (self.add_to.is_some() || !self.text.read(cx).value().trim().is_empty())
            && !self.busy
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chosen.is_empty() {
            window.focus(&self.to.focus_handle(cx), cx);
            return;
        }
        if !self.ready(cx) {
            return;
        }
        let Some(inbox) = self.messenger.read(cx).inbox().cloned() else {
            return;
        };
        self.busy = true;
        let names: Vec<String> = self.chosen.iter().map(|p| p.username.clone()).collect();
        let messenger = self.messenger.clone();
        if let Some(add_to) = self.add_to.clone() {
            let job = inbox.add_participants(add_to.id.clone(), names);
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |c, cx| match result {
                    Ok(added) => {
                        toast::show(crate::ui::Toast::done("People added", added.join(", ")), cx);
                        messenger.update(cx, |m, cx| m.started(add_to.id.clone(), cx));
                    }
                    Err(e) => {
                        c.busy = false;
                        fail("Couldn't add people", e, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            let text = self.text.read(cx).value().trim().to_owned();
            let job = inbox.compose(names, text);
            cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |c, cx| match result {
                    Ok((id, _)) => messenger.update(cx, |m, cx| m.started(id, cx)),
                    Err(e) => {
                        c.busy = false;
                        fail("Message not sent", e, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.messenger
            .update(cx, |m, cx| m.show(View::Messages, cx));
    }
}

impl Render for Compose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = self.add_to.clone();
        let term = self.term(cx);
        let searching = term.chars().count() >= logic::MIN_SEARCH;
        let matches = self.matches(cx);
        let m = self.messenger.read(cx);
        let friend_ids: Vec<u64> = m.friends.iter().map(|f| f.id).collect();
        let has_friends = !m.friends.is_empty();
        let existing = add.is_none() && self.chosen.len() == 1 && m.has_direct(self.chosen[0].id);
        let pictures = m.pictures.clone();
        let ready = self.ready(cx);
        let focused = self.to.read(cx).is_focused(window);
        let group = self.chosen.len() > 1;
        let chips = chips_box(focused)
            .id("compose-to")
            .on_click(cx.listener(|c, _, window, cx| window.focus(&c.to.focus_handle(cx), cx)))
            .on_key_down(cx.listener(|c, e: &gpui::KeyDownEvent, _, cx| {
                if e.keystroke.key == "backspace"
                    && !e.keystroke.modifiers.modified()
                    && c.to.read(cx).value().is_empty()
                    && c.chosen.pop().is_some()
                {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .children(self.chosen.iter().enumerate().map(|(n, p)| {
                let person = p.clone();
                let me = cx.weak_entity();
                Chip::new(("chip", n), p.username.clone()).on_remove(move |window, cx| {
                    let _ = me.update(cx, |c, cx| c.toggle(person.clone(), window, cx));
                })
            }))
            .child(
                div()
                    .flex_1()
                    .min_w(sp(120.))
                    .h(theme::CONTROL_SM)
                    .flex()
                    .items_center()
                    .child(self.to.clone()),
            );
        let rows: Vec<_> = matches
            .iter()
            .enumerate()
            .map(|(n, p)| {
                let picked = self.chosen.iter().any(|c| c.id == p.id);
                let mut a = Avatar::new(p.username.clone())
                    .size(sp(24.))
                    .presence(Some(presence(p.presence)))
                    .surface(theme::SURFACE);
                if let Some(pic) = super::model::picture(&pictures, p.avatar.as_deref(), cx) {
                    a = a.picture(pic);
                }
                let person = p.clone();
                div()
                    .id(("suggestion", n))
                    .role(gpui::Role::Button)
                    .aria_label(SharedString::from(p.username.clone()))
                    .aria_selected(picked)
                    .flex()
                    .items_center()
                    .gap(sp(10.))
                    .w_full()
                    .h(theme::CONTROL)
                    .px(sp(8.))
                    .rounded(theme::RADIUS_CONTROL)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::MUTED_FILL))
                    .child(a)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.username.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(if friend_ids.contains(&p.id) {
                                "Friend"
                            } else {
                                ""
                            }),
                    )
                    .child(
                        Icon::new(if picked { "check_circle" } else { "add_circle" })
                            .size(sp(18.))
                            .color(if picked { theme::ACCENT } else { theme::TEXT_3 }),
                    )
                    .on_click(
                        cx.listener(move |c, _, window, cx| c.toggle(person.clone(), window, cx)),
                    )
            })
            .collect();
        let suggestions = div()
            .id("suggestions")
            .max_h(sp(280.))
            .p(sp(4.))
            .overflow_y_scroll()
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .child(div().py(sp(6.)).px(sp(8.)).child(overline(if searching {
                "Players"
            } else {
                "Friends"
            })))
            .when(rows.is_empty(), |d| {
                d.child(
                    div()
                        .p(sp(8.))
                        .text_color(theme::TEXT_3)
                        .text_size(theme::TEXT_CONTROL)
                        .child(logic::compose_note(
                            searching,
                            self.found.is_some(),
                            has_friends,
                        )),
                )
            })
            .children(rows);
        let note = existing.then(|| {
            Alert::new(
                "info",
                format!(
                    "Your message will be added to your conversation with {}.",
                    self.chosen[0].username
                ),
            )
            .kind(AlertKind::Info)
            .title("You already have a conversation")
        });
        let form = div()
            .flex()
            .flex_col()
            .gap(sp(16.))
            .max_w(sp(640.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(6.))
                    .child(
                        div()
                            .text_color(theme::TEXT_2)
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::MEDIUM)
                            .child("To"),
                    )
                    .child(chips),
            )
            .child(suggestions)
            .children(note);
        let footer = if add.is_some() {
            div()
                .flex()
                .justify_end()
                .gap(sp(8.))
                .child(
                    Button::new("compose-cancel", "Cancel")
                        .ghost()
                        .on_click(cx.listener(|c, _, _, cx| c.close(cx))),
                )
                .child(
                    Button::new("add-to-group", "Add to group")
                        .primary()
                        .icon("person_add")
                        .disabled(!ready)
                        .on_click(cx.listener(|c, _, window, cx| c.submit(window, cx))),
                )
                .into_any_element()
        } else {
            let text_focused = self.text.read(cx).is_focused(window);
            div()
                .overflow_hidden()
                .border_1()
                .border_color(if text_focused {
                    theme::ACCENT
                } else {
                    theme::CONTROL_BORDER
                })
                .when(text_focused, |d| d.shadow(theme::focus_ring()))
                .rounded(theme::RADIUS_PANEL)
                .bg(theme::SUNKEN)
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(sp(4.))
                        .p(sp(4.))
                        .pl(sp(12.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .min_h(sp(36.))
                                .py(sp(8.))
                                .child(self.text.clone()),
                        )
                        .child(
                            Button::new(
                                "compose-send",
                                if group { "Create group" } else { "Send" },
                            )
                            .primary()
                            .small()
                            .icon("send")
                            .disabled(!ready)
                            .on_click(cx.listener(|c, _, window, cx| c.submit(window, cx))),
                        ),
                )
                .into_any_element()
        };
        let (icon, title) = if add.is_some() {
            ("person_add", "Add people")
        } else {
            ("edit_square", "New message")
        };
        let sub = match &add {
            Some(a) => format!("Add players to {}.", a.name),
            None => "Pick one player for a direct message, or several to start a group.".into(),
        };
        let _ = pane_head;
        div()
            .id("compose")
            .role(gpui::Role::Region)
            .aria_label(title)
            .flex()
            .flex_1()
            .flex_col()
            .min_w_0()
            .bg(theme::CANVAS)
            .line_height(relative(theme::LINE_HEIGHT))
            .child(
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
                    .child(Icon::new(icon).color(theme::TEXT_3))
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .flex_col()
                            .min_w_0()
                            .child(crate::ui::display_title(title))
                            .child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_3)
                                    .truncate()
                                    .child(sub),
                            ),
                    )
                    .child(
                        IconButton::new("compose-close", "close", "Cancel")
                            .size(IconButtonSize::Medium)
                            .on_click(cx.listener(|c, _, _, cx| c.close(cx))),
                    ),
            )
            .child(
                div()
                    .id("compose-scroll")
                    .flex_1()
                    .min_h_0()
                    .py(sp(24.))
                    .px(sp(20.))
                    .overflow_y_scroll()
                    .child(form),
            )
            .child(div().flex_none().px(sp(16.)).pb(sp(16.)).child(footer))
    }
}
