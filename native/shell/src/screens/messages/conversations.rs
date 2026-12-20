//! The conversation list (`.sidebar` in Messages.tsx and messages.css): the
//! search with its New message button, the Friends link, the bar with the
//! sound toggle and filter menu, the rows, and the account at the bottom.
use super::{
    account_menu::AccountFooter,
    logic::{self, ListLine, RowAction},
    menu_items, menu_key,
    model::{Messenger, View, open_site, profile_path},
    presence,
};
use crate::theme::sp;
use crate::{
    theme,
    ui::{
        Avatar, Button, Count, EmptyState, FieldEvent, Icon, IconButton, MenuRow, Popover,
        Scrollbar, TextField, context_menu, focus, overline, popover::Placement, popover_surface,
        tooltip::tooltip,
    },
};
use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Entity, FocusHandle, Focusable, FontWeight,
    IntoElement, KeyDownEvent, ListAlignment, ListState, MouseButton, Render, SharedString, Task,
    Window, div, list, point, prelude::*, relative,
};
use invid_core::inbox::{Change, Conversation, Filter};
use std::{collections::HashMap, rc::Rc, time::Duration};

/// What the sidebar asks of the screen around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidebarEvent {
    /// Leave a group after asking (the screen owns the confirm dialog).
    Leave(String),
    Settings,
    SignOut,
    Quit,
}

impl gpui::EventEmitter<SidebarEvent> for Sidebar {}

pub struct Sidebar {
    messenger: Entity<Messenger>,
    search: Entity<TextField>,
    debounce: Option<Task<()>>,
    filter_open: bool,
    filter_active: Option<usize>,
    list: ListState,
    lines: Vec<ListLine>,
    order: Vec<String>,
    /// A Show more line ends the list.
    more: bool,
    focus: HashMap<String, FocusHandle>,
    pub account: Entity<AccountFooter>,
    /// The voice bar, supplied by the voice side when it exists.
    pub voice_bar: Option<AnyView>,
}

impl Sidebar {
    pub fn new(messenger: Entity<Messenger>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| {
            TextField::new(cx)
                .placeholder("Search conversations")
                .label("Search conversations")
                .leading_icon("search")
                .background(theme::CANVAS)
        });
        cx.subscribe_in(&search, window, |this, field, event: &FieldEvent, _, cx| {
            if *event == FieldEvent::Changed {
                let text = field.read(cx).value().trim().to_owned();
                let messenger = this.messenger.clone();
                this.debounce = Some(cx.spawn(async move |_, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    messenger.update(cx, |m, cx| m.set_query(text, cx));
                }));
            }
        })
        .detach();
        cx.observe(&messenger, |this, _, cx| {
            this.sync(cx);
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&messenger, window, |this, _, event, window, cx| {
            if *event == super::model::MessengerEvent::Home {
                this.search.update(cx, |f, cx| f.clear(cx));
                this.debounce = None;
                let _ = window;
                cx.notify();
            }
        })
        .detach();
        let account = cx.new(|cx| AccountFooter::new(messenger.clone(), cx));
        cx.subscribe(&account, |_, _, event: &SidebarEvent, cx| {
            cx.emit(event.clone())
        })
        .detach();
        let mut this = Self {
            messenger,
            search,
            debounce: None,
            filter_open: false,
            filter_active: None,
            list: ListState::new(0, ListAlignment::Top, gpui::px(400.)),
            lines: Vec::new(),
            order: Vec::new(),
            more: false,
            focus: HashMap::new(),
            account,
            voice_bar: None,
        };
        this.sync(cx);
        this
    }

    /// The rows changed: work out the lines and keep the scroll place.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let m = self.messenger.read(cx);
        let rows = m.rows.as_deref().unwrap_or_default();
        let sorted = logic::sorted(rows);
        let lines = logic::list_lines(&sorted);
        let order: Vec<String> = sorted.iter().map(|r| r.id.clone()).collect();
        let more = m.has_more;
        let before = self.list.item_count();
        let count = lines.len() + usize::from(more);
        if lines != self.lines || more != self.more {
            if before == 0 || count < before / 2 {
                self.list.reset(count);
            } else {
                if count > before {
                    self.list.splice(before..before, count - before);
                } else if count < before {
                    self.list.splice(count..before, 0);
                }
                self.list.remeasure();
            }
        }
        self.more = more;
        self.focus.retain(|id, _| order.contains(id));
        self.lines = lines;
        self.order = order;
    }

    pub fn search_focus(&self, cx: &App) -> FocusHandle {
        self.search.read(cx).focus_handle(cx)
    }

    fn row_focus(&mut self, id: &str, cx: &mut App) -> FocusHandle {
        self.focus
            .entry(id.to_owned())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn row_key(
        &mut self,
        id: String,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if menu_key(key) {
            cx.stop_propagation();
            let at = self
                .focus
                .get(&id)
                .and_then(|_| self.row_index(&id))
                .and_then(|i| self.list.bounds_for_item(i))
                .map_or(window.mouse_position(), |b| {
                    b.origin + point(theme::scaled(16., window), theme::scaled(32., window))
                });
            self.row_menu(id, at, true, window, cx);
            return;
        }
        if key.modifiers.modified() {
            return;
        }
        let step: isize = match key.key.as_str() {
            "down" => 1,
            "up" => -1,
            "home" => isize::MIN,
            "end" => isize::MAX,
            _ => return,
        };
        cx.stop_propagation();
        let Some(at) = self.order.iter().position(|r| *r == id) else {
            return;
        };
        let to = match step {
            isize::MIN => 0,
            isize::MAX => self.order.len().saturating_sub(1),
            s => (at as isize + s).clamp(0, self.order.len() as isize - 1) as usize,
        };
        let target = self.order[to].clone();
        if let Some(line) = self.row_index(&target) {
            self.list.scroll_to_reveal_item(line);
        }
        let handle = self.row_focus(&target, cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// The right-click menu of a row, at `at` (the preview's 10-menu-conversation).
    pub fn show_row_menu(
        &mut self,
        id: &str,
        at: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu(id.to_owned(), at, false, window, cx);
    }

    fn row_index(&self, id: &str) -> Option<usize> {
        let row = self.order.iter().position(|r| r == id)?;
        self.lines.iter().position(|l| *l == ListLine::Row(row))
    }

    fn row_menu(
        &mut self,
        id: String,
        at: gpui::Point<gpui::Pixels>,
        keyboard: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = self.messenger.read(cx);
        let Some(row) = m.row(&id).cloned() else {
            return;
        };
        let showing = m.active.as_deref() == Some(id.as_str()) && m.view == View::Messages;
        let entries = logic::row_menu(&row, showing);
        let messenger = self.messenger.clone();
        let me = cx.weak_entity();
        let run: super::Run<RowAction> = Rc::new(move |action, _, cx| {
            let id = row.id.clone();
            match action {
                RowAction::Open => messenger.update(cx, |m, cx| m.open(id, cx)),
                RowAction::MarkRead => {
                    messenger.update(cx, |m, cx| m.mark_read(id, row.last_message_id, cx))
                }
                RowAction::Pin => {
                    messenger.update(cx, |m, cx| m.change_row(id, Change::Pin(!row.pinned), cx))
                }
                RowAction::Mute => {
                    messenger.update(cx, |m, cx| m.change_row(id, Change::Mute(!row.muted), cx))
                }
                RowAction::Archive => messenger.update(cx, |m, cx| {
                    m.change_row(id, Change::Archive(!row.archived), cx)
                }),
                RowAction::Profile => {
                    if let Some(p) = &row.primary {
                        open_site(&profile_path(p.id), cx);
                    }
                }
                RowAction::Leave => {
                    let _ = me.update(cx, |_, cx| cx.emit(SidebarEvent::Leave(id)));
                }
            }
        });
        let items = menu_items(entries, run, None);
        if keyboard {
            context_menu::open_from_keyboard(at, items, window, cx);
        } else {
            context_menu::open(at, items, window, cx);
        }
    }

    fn render_line(
        &mut self,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(line) = self.lines.get(ix).cloned() else {
            return div()
                .flex()
                .justify_center()
                .p(sp(12.))
                .child(Button::new("show-more", "Show more").on_click(
                    cx.listener(|this, _, _, cx| {
                        this.messenger.update(cx, |m, cx| m.show_more(cx))
                    }),
                ))
                .into_any_element();
        };
        let heading = |label: &'static str, rest: bool| {
            div()
                .pt(sp(if rest { 18. } else { 8. }))
                .pb(sp(8.))
                .px(sp(12.))
                .child(overline(label))
                .into_any_element()
        };
        match line {
            ListLine::Pinned => heading("Pinned", false),
            ListLine::Rest => heading("Conversations", true),
            ListLine::Row(i) => {
                let Some(id) = self.order.get(i).cloned() else {
                    return div().into_any_element();
                };
                let handle = self.row_focus(&id, cx);
                let m = self.messenger.read(cx);
                let Some(row) = m.row(&id).cloned() else {
                    return div().into_any_element();
                };
                let selected = m.active.as_deref() == Some(id.as_str()) && m.view == View::Messages;
                let draft = (!selected)
                    .then(|| m.drafts.get(&id).map(|d| d.trim().to_owned()))
                    .flatten()
                    .filter(|d| !d.is_empty());
                // The open conversation shows it in its own header instead.
                let typing = (!selected).then(|| m.typing_line(&id)).flatten();
                let me = m.me.id;
                let pictures = m.pictures.clone();
                self.row(
                    row, selected, draft, typing, me, handle, pictures, window, cx,
                )
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        row: Conversation,
        selected: bool,
        draft: Option<String>,
        typing: Option<String>,
        me: u64,
        handle: FocusHandle,
        pictures: Entity<super::model::Pictures>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let unread = logic::shown_unread(&row, selected);
        let surface = if selected {
            theme::RAISED
        } else {
            theme::SUNKEN
        };
        let group = logic::is_group(&row);
        let avatar: AnyElement = if group {
            let others: Vec<_> = row.participants.iter().filter(|p| p.id != me).collect();
            let small = |name: &str, url: Option<&str>, cx: &mut App| {
                let mut a = Avatar::new(name.to_owned()).size(sp(25.));
                if let Some(p) = super::model::picture(&pictures, url, cx) {
                    a = a.picture(p);
                }
                div()
                    .absolute()
                    .rounded(theme::RADIUS_CONTROL)
                    .border_2()
                    .border_color(surface)
                    .m(sp(-2.))
                    .child(a)
            };
            let first = others.first();
            let second = others.get(1);
            div()
                .relative()
                .flex_none()
                .size(sp(36.))
                .child(
                    small(
                        first.map_or(row.name.as_str(), |p| p.username.as_str()),
                        first.and_then(|p| p.avatar.as_deref()),
                        cx,
                    )
                    .top_0()
                    .left_0(),
                )
                .child(
                    small(
                        second.map_or("?", |p| p.username.as_str()),
                        second.and_then(|p| p.avatar.as_deref()),
                        cx,
                    )
                    .bottom_0()
                    .right_0(),
                )
                .into_any_element()
        } else {
            let primary = row.primary.as_ref();
            let mut a = Avatar::new(primary.map_or(row.name.clone(), |p| p.username.clone()))
                .presence(Some(presence(row.presence)))
                .surface(surface);
            if let Some(p) =
                super::model::picture(&pictures, primary.and_then(|p| p.avatar.as_deref()), cx)
            {
                a = a.picture(p);
            }
            a.into_any_element()
        };
        let (is_draft, preview) = logic::row_preview(&row, me, draft.as_deref());
        let line_colour = if unread > 0 {
            theme::TEXT_2
        } else {
            theme::TEXT_3
        };
        let ring = handle.is_focused(window) && window.last_input_was_keyboard();
        let id = row.id.clone();
        let (open_id, menu_id, key_id) = (id.clone(), id.clone(), id.clone());
        let name = div()
            .flex_1()
            .min_w_0()
            .truncate()
            .text_color(if unread > 0 {
                theme::TEXT
            } else {
                theme::TEXT_2
            })
            .font_weight(if unread > 0 {
                FontWeight::BOLD
            } else {
                FontWeight::MEDIUM
            })
            .child(row.name.clone());
        div()
            .id(SharedString::from(format!("row-{id}")))
            .track_focus(&handle)
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(row.name.clone()))
            .when(selected, |d| d.aria_selected(true))
            .relative()
            .flex()
            .items_center()
            .gap(sp(10.))
            .w_full()
            .py(sp(12.))
            .px(sp(16.))
            .border_b_1()
            .border_color(theme::BORDER)
            .cursor_pointer()
            .when(selected, |d| d.bg(theme::RAISED))
            .when(!selected, |d| d.hover(|s| s.bg(theme::SURFACE)))
            .when(selected, |d| {
                d.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom(sp(-1.))
                        .left_0()
                        .w(sp(4.))
                        .bg(theme::ACCENT),
                )
            })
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
                            .flex()
                            .items_center()
                            .gap(sp(6.))
                            .text_color(line_colour)
                            .child(name)
                            .when(row.pinned, |d| {
                                d.child(
                                    Icon::new("push_pin")
                                        .size(sp(14.))
                                        .fill(true)
                                        .color(line_colour),
                                )
                            })
                            .when(row.muted, |d| {
                                d.child(
                                    Icon::new("notifications_off")
                                        .size(sp(14.))
                                        .color(line_colour),
                                )
                            })
                            .child(
                                div()
                                    .flex_none()
                                    .whitespace_nowrap()
                                    .text_size(theme::TEXT_META)
                                    .child(
                                        row.last_message_at
                                            .map(invid_core::local_time::short_time)
                                            .unwrap_or_default(),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(6.))
                            .text_color(line_colour)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(theme::TEXT_CONTROL)
                                    // Who is typing replaces the last message.
                                    .when_some(typing.clone(), |d, line| {
                                        d.text_color(theme::ACCENT_TEXT).child(line)
                                    })
                                    .when(typing.is_none() && is_draft, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .flex_none()
                                                        .text_color(theme::ACCENT_TEXT)
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child("Draft:\u{a0}"),
                                                )
                                                .child(
                                                    div()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(preview.clone()),
                                                ),
                                        )
                                    })
                                    .when(typing.is_none() && !is_draft, |d| {
                                        d.child(preview.clone())
                                    }),
                            )
                            .when(row.mention && unread > 0, |d| {
                                d.child(
                                    div()
                                        .id("mention")
                                        .flex_none()
                                        .h(sp(20.))
                                        .px(sp(6.))
                                        .rounded(theme::RADIUS_CONTROL)
                                        .bg(theme::WARN_TINT)
                                        .text_color(theme::WARN)
                                        .text_size(sp(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .line_height(sp(20.))
                                        .tooltip(tooltip("You were mentioned"))
                                        .child("@"),
                                )
                            })
                            .when(unread > 0, |d| {
                                d.child(Count::new(unread as usize).muted(row.muted))
                            }),
                    ),
            )
            .when(ring, |d| d.child(focus::outline(sp(0.), sp(-2.))))
            .on_click(cx.listener(move |this, _, _, cx| {
                let id = open_id.clone();
                this.messenger.update(cx, |m, cx| m.open(id, cx));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.row_menu(menu_id.clone(), event.position, false, window, cx);
                }),
            )
            .on_key_down(cx.listener(move |this, event, window, cx| {
                this.row_key(key_id.clone(), event, window, cx)
            }))
            .into_any_element()
    }

    fn filter_menu(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (current, unread) = {
            let m = self.messenger.read(cx);
            (m.filter, m.unread_threads)
        };
        let active = self.filter_active;
        popover_surface()
            .id("filters")
            .role(gpui::Role::ListBox)
            .aria_label("Filter conversations")
            .w(sp(200.))
            .p(sp(6.))
            .flex()
            .flex_col()
            .gap(sp(2.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let step = match event.keystroke.key.as_str() {
                    "down" => 1,
                    "up" => 3,
                    _ => return,
                };
                cx.stop_propagation();
                this.filter_active = Some(this.filter_active.map_or(0, |i| (i + step) % 4));
                cx.notify();
            }))
            .children(
                logic::FILTERS
                    .iter()
                    .enumerate()
                    .map(|(i, (filter, label))| {
                        let filter = *filter;
                        let chosen = filter == current;
                        MenuRow::new(("filter", i), *label)
                            .small()
                            .active(chosen || active == Some(i))
                            .trailing(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(sp(6.))
                                    .when(filter == Filter::Unread && unread > 0, |d| {
                                        d.child(
                                            div()
                                                .text_size(theme::TEXT_META)
                                                .text_color(theme::TEXT_3)
                                                .child(unread.to_string()),
                                        )
                                    })
                                    .when(chosen, |d| {
                                        d.child(
                                            Icon::new("check")
                                                .size(sp(16.))
                                                .color(theme::ACCENT_TEXT),
                                        )
                                    }),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter_open = false;
                                this.filter_active = None;
                                this.messenger.update(cx, |m, cx| {
                                    m.show(View::Messages, cx);
                                    m.set_filter(filter, cx);
                                });
                            }))
                    }),
            )
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.messenger.read(cx);
        let (filter, sound, friends_view) = (m.filter, m.prefs.sound, m.view == View::Friends);
        let requests = m.requests.len();
        let online = logic::online_count(&m.friends);
        let loaded = m.rows.as_ref().map(Vec::len);
        let (list_error, searching) = (
            m.list_error
                .map(|error| super::model::inbox_error(cx, error)),
            !m.query.is_empty(),
        );
        let friends_link = {
            let handle = focus::handle("friends-link", window, cx);
            let ring = focus::visible(&handle, window);
            div()
                .id("friends-link")
                .track_focus(&handle)
                .role(gpui::Role::Link)
                .aria_label("Friends")
                .when(friends_view, |d| d.aria_selected(true))
                .relative()
                .flex()
                .items_center()
                .gap(sp(12.))
                .w_full()
                .h(sp(36.))
                .px(sp(10.))
                .border_1()
                .border_color(if friends_view {
                    theme::CONTROL_BORDER
                } else {
                    gpui::transparent_black().into()
                })
                .rounded(theme::RADIUS_CONTROL)
                .cursor_pointer()
                .text_color(if friends_view {
                    theme::TEXT
                } else {
                    theme::TEXT_2
                })
                .font_weight(FontWeight::SEMIBOLD)
                .when(friends_view, |d| d.bg(theme::RAISED))
                .hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
                .child(
                    Icon::new("group")
                        .size(sp(18.))
                        .fill(true)
                        .color(theme::ACCENT),
                )
                .child(div().flex_1().child("Friends"))
                .when(requests > 0, |d| d.child(Count::new(requests)))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(format!("{online} online")),
                )
                .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.messenger.update(cx, |m, cx| m.show(View::Friends, cx))
                }))
        };
        let top = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(sp(12.))
            .p(sp(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(8.))
                    .child(div().flex_1().min_w_0().child(self.search.clone()))
                    .child(
                        Button::new("new-message", "")
                            .primary()
                            .square()
                            .icon("edit_square")
                            .title("New message")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.messenger.update(cx, |m, cx| {
                                    m.show(
                                        View::Compose {
                                            to: Vec::new(),
                                            add_to: None,
                                        },
                                        cx,
                                    )
                                })
                            })),
                    ),
            )
            .child(
                div()
                    .id("inbox-sections")
                    .role(gpui::Role::Navigation)
                    .aria_label("Inbox sections")
                    .child(friends_link),
            );
        let filter_open = self.filter_open;
        let filter_button = {
            let lit = filter != Filter::All || filter_open;
            let handle = focus::handle("filter", window, cx);
            let ring = focus::visible(&handle, window);
            div()
                .id("filter")
                .track_focus(&handle)
                .role(gpui::Role::ComboBox)
                .aria_label(SharedString::from(format!(
                    "Filter: {}",
                    logic::filter_label(filter)
                )))
                .aria_expanded(filter_open)
                .relative()
                .flex()
                .items_center()
                .gap(sp(4.))
                .h(sp(28.))
                .pl(sp(10.))
                .pr(sp(6.))
                .border_1()
                .border_color(if lit {
                    theme::CONTROL_BORDER
                } else {
                    gpui::transparent_black().into()
                })
                .rounded(theme::RADIUS_CONTROL)
                .cursor_pointer()
                .text_size(theme::TEXT_CONTROL)
                .font_weight(FontWeight::MEDIUM)
                .text_color(if lit { theme::TEXT } else { theme::TEXT_2 })
                .when(lit, |d| d.bg(theme::RAISED))
                .hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
                .child(Icon::new("filter_list").size(sp(16.)).color(theme::TEXT_2))
                .child(logic::filter_label(filter))
                .child(Icon::new("expand_more").size(sp(18.)).color(theme::TEXT_2))
                .when(ring, |d| d.child(focus::ring(theme::RADIUS_CONTROL)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filter_open = !this.filter_open;
                    this.filter_active = None;
                    cx.notify();
                }))
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if !this.filter_open && e.keystroke.key == "down" {
                        cx.stop_propagation();
                        this.filter_open = true;
                        this.filter_active = Some(0);
                        cx.notify();
                    } else if this.filter_open {
                        match e.keystroke.key.as_str() {
                            "down" | "up" => {
                                cx.stop_propagation();
                                let step = if e.keystroke.key == "down" { 1 } else { 3 };
                                this.filter_active =
                                    Some(this.filter_active.map_or(0, |i| (i + step) % 4));
                                cx.notify();
                            }
                            "enter" | "space" if this.filter_active.is_some() => {
                                cx.stop_propagation();
                                window.prevent_default();
                                if let Some(i) = this.filter_active {
                                    let filter = logic::FILTERS[i].0;
                                    this.messenger.update(cx, |m, cx| {
                                        m.show(View::Messages, cx);
                                        m.set_filter(filter, cx)
                                    });
                                }
                                this.filter_open = false;
                                this.filter_active = None;
                                cx.notify();
                            }
                            _ => {}
                        }
                    }
                }))
        };
        let menu = self.filter_menu(cx);
        let me = cx.weak_entity();
        let filter_popover = Popover::new(
            "filter-popover",
            filter_open,
            filter_button,
            move |_, cx| {
                let _ = me.update(cx, |this, cx| {
                    this.filter_open = false;
                    this.filter_active = None;
                    cx.notify();
                });
            },
        )
        .placement(Placement::BelowEnd)
        .gap(sp(-2. + 6.))
        .content(menu);
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(sp(8.))
            .h(sp(40.))
            .pl(sp(16.))
            .pr(sp(8.))
            .border_t_1()
            .border_color(theme::BORDER)
            .child(div().flex_1().child(overline("Messages")))
            .child({
                let label = if sound {
                    "Turn message sounds off"
                } else {
                    "Turn message sounds on"
                };
                // 1.0.0's `OffIcon`: the same note, crossed out, its slash
                // parted in the sidebar's colour.
                IconButton::new("sound", "music_note", label)
                    .icon_size(sp(18.))
                    .off(!sound)
                    .surface(theme::SUNKEN)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.messenger.update(cx, |m, cx| {
                            let mut prefs = m.prefs;
                            prefs.sound = !prefs.sound;
                            m.set_prefs(prefs, cx);
                        })
                    }))
            })
            .child(filter_popover);
        let empty = loaded == Some(0) && list_error.is_none();
        let failed = list_error.clone().filter(|_| loaded.unwrap_or(0) == 0);
        let lines = list(
            self.list.clone(),
            cx.processor(|this, ix, window, cx| this.render_line(ix, window, cx)),
        )
        .size_full();
        let footer: Option<AnyElement> =
            if let Some(error) = failed {
                Some(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(sp(6.))
                        .px(sp(24.))
                        .py(sp(48.))
                        .text_center()
                        .text_color(theme::TEXT_3)
                        .child(Icon::new("error").size(sp(32.)).color(theme::TEXT_3))
                        .child(
                            div()
                                .text_color(theme::TEXT_2)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Conversations could not be loaded"),
                        )
                        .child(div().text_size(theme::TEXT_CONTROL).child(error))
                        .child(div().mt(sp(6.)).child(
                            Button::new("list-retry", "Try again").on_click(cx.listener(
                                |this, _, _, cx| this.messenger.update(cx, |m, cx| m.reload(cx)),
                            )),
                        ))
                        .into_any_element(),
                )
            } else if empty {
                let (icon, title, sub) = logic::empty_state(filter, searching);
                Some(EmptyState::new(icon, title, sub).into_any_element())
            } else {
                None
            };
        let list_area = div()
            .id("conversation-list")
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(theme::BORDER)
            .children(footer)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(lines)
                    .child(Scrollbar::list("conversation-scrollbar", &self.list)),
            );
        div()
            .id("sidebar")
            .role(gpui::Role::Complementary)
            .aria_label("Conversations")
            .flex()
            .flex_col()
            .flex_none()
            .w(theme::SIDEBAR_WIDTH)
            .h_full()
            .min_w_0()
            .border_r_1()
            .border_color(theme::BORDER)
            .bg(theme::SUNKEN)
            .line_height(relative(theme::LINE_HEIGHT))
            .child(top)
            .child(bar)
            .child(list_area)
            .children(self.voice_bar.clone())
            .child(self.account.clone())
    }
}

/// The empty page beside the list (`.thread--empty`).
pub fn nothing_open() -> impl IntoElement {
    div()
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .min_w_0()
        .bg(theme::CANVAS)
        .child(EmptyState::new(
            "forum",
            "Select a conversation",
            "Choose a conversation on the left, or start a new message.",
        ))
}

/// The search field's focus, for Ctrl+K-style jumps from the screen.
pub fn focus_search(sidebar: &Entity<Sidebar>, window: &mut Window, cx: &mut App) {
    let handle = sidebar.read(cx).search_focus(cx);
    window.focus(&handle, cx);
}
