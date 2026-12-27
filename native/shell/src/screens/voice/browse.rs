//! All servers: every bookmark in its folder, with how many people are
//! online and the voice channels. It takes the place of Voice's sidebar and
//! main pane, as the bookmark manager does. A server that is connected shows
//! what it says itself; the others are asked for their count while the page
//! is on screen (`session::checks`). Showing a server connects nothing.
use super::{
    bookmarks, menus, model,
    screen::VoiceScreen,
    session::{Live, ServerState, VoiceSession, checks::Answer},
    style,
};
use crate::theme::{self, sp};
use crate::ui::{
    Avatar, Button, Count, Icon, IconButton, Keyboard as _, Scrollbar, Spaced,
    context_menu::{self, Side},
    overline,
    text_field::TextField,
};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, MouseButton, ScrollHandle,
    SharedString, Subscription, Window, div, prelude::*,
};
use invid_core::discovery::Failure;
use std::collections::HashSet;

/// Which bookmarks All servers shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    /// The ones with somebody online.
    Online,
    /// A folder's, or the ones in none.
    Folder(Option<String>),
}

pub struct Browse {
    pub open: bool,
    pub filter: Filter,
    pub search: Entity<TextField>,
    /// The rows opened to show their voice channels, by address.
    pub opened: HashSet<String>,
    scroll: ScrollHandle,
    side_scroll: ScrollHandle,
}

impl Browse {
    pub fn new(cx: &mut Context<VoiceScreen>) -> (Self, Subscription) {
        let search = cx.new(|cx| {
            TextField::new(cx)
                .placeholder("Search servers and channels")
                .label("Search servers and channels")
                .leading_icon("search")
                .leading_room(12., 16., 36.)
        });
        let subscription = cx.observe(&search, |_, _, cx| cx.notify());
        let browse = Self {
            open: false,
            filter: Filter::All,
            search,
            opened: HashSet::new(),
            scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
        };
        (browse, subscription)
    }
}

/// A voice channel in an opened row.
struct RowChannel {
    id: String,
    name: String,
    /// Who is in it: None for one from the last visit.
    who: Option<String>,
    occupied: bool,
    mine: bool,
}

/// A bookmark, as its row shows it.
struct Server {
    address: String,
    name: String,
    connected: bool,
    /// How many are online, where that is known.
    online: Option<usize>,
    words: Option<(String, gpui::Rgba)>,
    channels: Vec<RowChannel>,
    /// Up to three of the people online: their names and pictures.
    faces: Vec<(String, Option<String>)>,
    mentions: usize,
    remedy: Option<menus::Remedy>,
}

/// Beside the name of a server with unread messages, none a mention.
fn unread_dot(address: &str) -> gpui::Div {
    let selector = format!("browse-unread-{address}");
    div()
        .debug_selector(move || selector)
        .flex_none()
        .size(sp(8.))
        .rounded_full()
        .bg(theme::TEXT)
}

/// A folder's ID and name, None for the servers in none, and its servers.
type Group = (Option<(String, String)>, Vec<Server>);

/// What the last check of a server says beside its name.
pub fn check_words(answer: Option<&Answer>) -> Option<(String, gpui::Rgba)> {
    let warn = |words: &str| Some((words.to_owned(), theme::WARN));
    let quiet = |words: &str| Some((words.to_owned(), theme::TEXT_3));
    match answer {
        None => quiet("Checking…"),
        Some(Answer::Online { online: 0, of }) => quiet(&format!("0 of {of} online")),
        Some(Answer::Online { online, of }) => {
            Some((format!("{online} of {of} online"), theme::TEXT))
        }
        Some(Answer::Failed(failure)) => match failure {
            Failure::Untrusted(_) => quiet("Not connected yet"),
            Failure::Changed(_) | Failure::Identity(_) => warn("Certificate or identity changed"),
            Failure::Transport | Failure::Timeout => warn("Can't reach it"),
            Failure::InvalidResponse | Failure::Protocol => warn("Version not supported"),
            Failure::InvalidBookmark | Failure::Busy | Failure::Storage => None,
        },
    }
}

fn server(session: &VoiceSession, address: &str) -> Server {
    let signal = session.server_signal(address);
    let live = session.connection(address);
    let checked = session.checked(address);
    let mut out = Server {
        address: address.to_owned(),
        name: session.name_of_server(address),
        connected: false,
        online: None,
        words: None,
        channels: Vec::new(),
        faces: Vec::new(),
        mentions: signal.mentions,
        remedy: menus::remedy(session, address),
    };
    if let Some(view) = live.and_then(Live::now) {
        let n = view.members.len();
        out.connected = true;
        out.online = Some(n);
        // Its size is only known from a check before it connected.
        let words = match checked {
            Some(Answer::Online { of, .. }) => format!("{n} of {of} online"),
            _ => format!("{n} online"),
        };
        out.words = Some((words, theme::TEXT));
        out.faces = (view.members.iter().take(3))
            .map(|m| (m.shown().to_owned(), m.avatar.clone()))
            .collect();
        out.channels = (view.channels.iter().filter_map(model::channel))
            .filter(|c| c.voice)
            .map(|c| {
                let me = view.board.standing.me;
                let mut people: Vec<String> = Vec::new();
                for m in view.members.iter() {
                    if m.channel_id.as_deref() != Some(c.id) {
                    } else if m.id == me {
                        people.insert(0, format!("{} (you)", m.shown()));
                    } else {
                        people.push(m.shown().to_owned());
                    }
                }
                RowChannel {
                    id: c.id.to_owned(),
                    name: c.name.to_owned(),
                    occupied: !people.is_empty(),
                    who: Some(if people.is_empty() {
                        "Empty".to_owned()
                    } else {
                        people.join(", ")
                    }),
                    mine: view.voice.channel.as_deref() == Some(c.id),
                }
            })
            .collect();
        return out;
    }
    out.channels = (session.last_channels(address).iter())
        .map(|c| RowChannel {
            id: c.id.clone(),
            name: c.name.clone(),
            who: None,
            occupied: false,
            mine: false,
        })
        .collect();
    if let Some(Answer::Online { online, .. }) = checked {
        out.online = Some(*online as usize);
    }
    let states = |words: String, colour| {
        let mut words = words;
        if let Some(first) = words.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        Some((words, colour))
    };
    out.words = match signal.state {
        ServerState::Waiting => states(
            format!("{}…", menus::state_words(session, address)),
            theme::WARN,
        ),
        ServerState::Offline => states(menus::state_words(session, address), theme::TEXT_3),
        ServerState::Needs | ServerState::Lost if out.online.is_none() => {
            states(menus::state_words(session, address), theme::WARN)
        }
        _ => check_words(checked),
    };
    out
}

impl VoiceScreen {
    pub fn open_browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.come_forward(cx);
        self.leave_bookmarks(cx);
        if !self.browse.open {
            self.browse.open = true;
            self.browse.filter = Filter::All;
            self.browse.search.update(cx, |f, cx| f.set_value("", cx));
        }
        self.settle_page(cx);
        let _ = window;
        cx.notify();
    }

    pub(super) fn close_browse(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.browse.open) {
            self.settle_page(cx);
            cx.notify();
        }
    }

    /// Shows a server in place of All servers and the manager, in Voice
    /// mode. No Connection changes.
    pub fn go_to_server(&mut self, address: &str, cx: &mut Context<Self>) {
        self.come_forward(cx);
        self.show_server(address, cx);
    }

    /// As `go_to_server`, with a voice channel chosen: one that isn't
    /// connected offers to join it.
    fn go_to_channel(&mut self, address: &str, channel: String, cx: &mut Context<Self>) {
        self.go_to_server(address, cx);
        self.session.update(cx, |s, cx| {
            if s.here() {
                s.select(channel, cx);
            } else {
                s.want_channel(address, channel, cx);
            }
        });
    }

    /// What the button of a server that isn't connected does.
    pub(super) fn remedy(&mut self, address: &str, window: &mut Window, cx: &mut Context<Self>) {
        use menus::Remedy;
        let session = self.session.read(cx);
        let ended = session.ended_at(address).is_some();
        let live = session.connection(address).is_some();
        match menus::remedy(session, address) {
            Some(Remedy::Connect) => {
                self.go_to_server(address, cx);
                self.open_connect(Some(address), window, cx);
            }
            Some(Remedy::TryAgain) if live => session.retry(address),
            Some(Remedy::TryAgain) if ended => {
                self.go_to_server(address, cx);
                self.session
                    .update(cx, |s, cx| s.connect(address, None, None, cx));
            }
            Some(Remedy::TryAgain) => {
                self.session
                    .update(cx, |s, cx| s.check_one(address, true, cx));
            }
            Some(Remedy::Password | Remedy::Certificate | Remedy::Look) | None => {
                self.go_to_server(address, cx)
            }
        }
    }

    /// Ctrl+F on All servers.
    pub(super) fn focus_browse_search(&self, window: &mut Window, cx: &mut App) {
        let handle = gpui::Focusable::focus_handle(self.browse.search.read(cx), cx);
        window.focus(&handle, cx);
    }

    /// The page and its sidebar, in place of the server's.
    pub(super) fn browse_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let session = self.session.read(cx);
        let groups = bookmarks::groups(session);
        // A folder that went, or was emptied.
        if let Filter::Folder(at) = &self.browse.filter
            && !groups
                .iter()
                .any(|(f, _)| f.as_ref().map(|f| &f.id) == at.as_ref())
        {
            self.browse.filter = Filter::All;
        }
        let groups: Vec<Group> = groups
            .into_iter()
            .map(|(folder, items)| {
                let servers = (items.into_iter())
                    .filter_map(|i| session.saved.get(i))
                    .map(|s| server(session, &s.address))
                    .collect();
                (folder.map(|f| (f.id, f.name)), servers)
            })
            .collect();
        let sidebar = self.browse_sidebar(&groups, cx);
        let main = if session_empty(&groups) {
            self.no_server_pane(cx)
        } else {
            self.browse_page(groups, window, cx)
        };
        div()
            .id("browse")
            .flex()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(theme::SIDEBAR_WIDTH)
                    .h_full()
                    .border_r_1()
                    .border_color(theme::BORDER)
                    .bg(theme::SUNKEN)
                    .child(sidebar)
                    .child(self.bar.clone())
                    .children(self.account.clone()),
            )
            .child(div().flex().flex_1().min_w_0().h_full().child(main))
            .into_any_element()
    }

    fn browse_sidebar(&self, groups: &[Group], cx: &mut Context<Self>) -> AnyElement {
        let all: usize = groups.iter().map(|(_, s)| s.len()).sum();
        let online = (groups.iter().flat_map(|(_, s)| s))
            .filter(|s| s.online.is_some_and(|n| n > 0))
            .count();
        let folders = groups.iter().any(|(f, _)| f.is_some());
        let mut rows = vec![
            self.filter_row(Filter::All, "grid_view", "All servers".into(), all, cx),
            self.filter_row(Filter::Online, "group", "People online".into(), online, cx),
        ];
        if folders {
            rows.push(
                div()
                    .px(sp(10.))
                    .pt(sp(16.))
                    .pb(sp(8.))
                    .child(overline("Folders"))
                    .into_any_element(),
            );
            for (folder, servers) in groups {
                let (id, name, icon) = match folder {
                    Some((id, name)) => (Some(id.clone()), name.clone(), "folder"),
                    None => (None, "Not in a folder".to_owned(), "folder_off"),
                };
                rows.push(self.filter_row(Filter::Folder(id), icon, name, servers.len(), cx));
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .justify_center()
                    .h(theme::PANE_HEAD)
                    .px(sp(16.))
                    .border_b_1()
                    .border_color(theme::BORDER)
                    .child(crate::ui::display_title("Servers"))
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .line_height(sp(16.))
                            .text_color(theme::TEXT_3)
                            .child(format!("{all} of {} bookmarks", bookmarks::MAX)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("browse-filters")
                            .role(gpui::Role::Navigation)
                            .aria_label("Which servers to show")
                            .flex()
                            .flex_col()
                            .gap(sp(2.))
                            .size_full()
                            .px(sp(8.))
                            .py(sp(12.))
                            .overflow_y_scroll()
                            .track_scroll(&self.browse.side_scroll)
                            .children(rows),
                    )
                    .child(Scrollbar::new(
                        "browse-filters-bar",
                        &self.browse.side_scroll,
                    )),
            )
            .into_any_element()
    }

    fn filter_row(
        &self,
        filter: Filter,
        icon: &'static str,
        name: String,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.browse.filter == filter;
        div()
            .id(SharedString::from(format!("browse-filter-{filter:?}")))
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("{name}, {count}")))
            .aria_selected(selected)
            .flex()
            .flex_none()
            .items_center()
            .gap(sp(10.))
            .h(theme::CONTROL)
            .px(sp(10.))
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if selected { theme::TEXT } else { theme::TEXT_2 })
            .when(selected, |d| d.bg(theme::RAISED))
            .hover(|s| s.bg(theme::RAISED).text_color(theme::TEXT))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.browse.filter = filter.clone();
                this.browse.scroll.set_offset(Default::default());
                cx.notify();
            }))
            .child(Icon::new(icon).size(sp(18.)).color(if selected {
                theme::TEXT
            } else {
                theme::TEXT_3
            }))
            .child(div().flex_1().min_w_0().truncate().child(name))
            .child(
                div()
                    .flex_none()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    fn browse_page(
        &mut self,
        groups: Vec<Group>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let narrow = window.viewport_size().width < theme::scaled(1100., window);
        // A small window at a large interface size: a row takes two lines.
        let tight = tight(window);
        let query = (self.browse.search.read(cx).value().trim()).to_lowercase();
        let filter = self.browse.filter.clone();
        let title = match &filter {
            Filter::All => "All servers".to_owned(),
            Filter::Online => "People online".to_owned(),
            Filter::Folder(id) => (groups.iter())
                .find(|(f, _)| f.as_ref().map(|(i, _)| i) == id.as_ref())
                .and_then(|(f, _)| f.as_ref().map(|(_, name)| name.clone()))
                .unwrap_or_else(|| "Not in a folder".to_owned()),
        };
        let folders = groups.iter().any(|(f, _)| f.is_some());
        let mut shown: Vec<AnyElement> = Vec::new();
        let (mut kept, mut asks) = (Vec::new(), false);
        for (folder, servers) in groups {
            if let Filter::Folder(id) = &filter
                && folder.as_ref().map(|(i, _)| i) != id.as_ref()
            {
                continue;
            }
            let rows: Vec<(Server, bool)> = (servers.into_iter())
                .filter(|s| filter != Filter::Online || s.online.is_some_and(|n| n > 0))
                .filter_map(|s| {
                    let has = |text: &str| text.to_lowercase().contains(&query);
                    // A row whose channels match opens to show them.
                    let inside = !query.is_empty() && s.channels.iter().any(|c| has(&c.name));
                    (inside || has(&s.name) || has(&s.address)).then_some((s, inside))
                })
                .collect();
            if rows.is_empty() {
                continue;
            }
            asks |= rows
                .iter()
                .any(|(s, _)| s.remedy.is_some_and(menus::Remedy::asks));
            kept.push((folder, rows));
        }
        // The buttons are as wide as each other, so what is before them
        // lines up; a narrow window has no room for that.
        let button = sp(match (narrow, asks) {
            (false, true) => 148.,
            (false, false) => 100.,
            (true, _) => 92.,
        });
        for (folder, rows) in kept {
            let heading = match folder {
                Some((_, name)) => Some(name),
                None => folders.then(|| "Not in a folder".to_owned()),
            };
            let rows: Vec<AnyElement> = (rows.into_iter().enumerate())
                .map(|(i, (s, inside))| {
                    self.server_row(s, i == 0, inside, narrow, button, window, cx)
                })
                .collect();
            shown.push(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .when_some(heading, |d, name| {
                        d.child(div().mb(sp(8.)).overflow_hidden().child(overline(name)))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .border_1()
                            .border_color(theme::BORDER)
                            .rounded(theme::RADIUS_PANEL)
                            .bg(theme::SURFACE)
                            .children(rows),
                    )
                    .into_any_element(),
            );
        }
        if shown.is_empty() {
            shown.push(self.no_match(cx));
        }
        div()
            .id("browse-page")
            .role(gpui::Role::Main)
            .aria_label("All servers")
            .flex()
            .flex_col()
            .size_full()
            .min_w_0()
            .bg(theme::CANVAS)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(sp(16.))
                    .h(theme::PANE_HEAD)
                    .px(sp(24.))
                    .border_b_1()
                    .border_color(theme::BORDER)
                    .when(!tight, |d| {
                        d.child(
                            div().flex_1().min_w_0().overflow_hidden().child(
                                crate::ui::display_title(title)
                                    .size(sp(28.))
                                    .line_height(sp(32.)),
                            ),
                        )
                    })
                    .child(
                        div()
                            .map(|d| match tight {
                                true => d.flex_1().min_w_0(),
                                false => d.flex_none().w(sp(260.)),
                            })
                            .child(self.browse.search.clone()),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("browse-list")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.browse.scroll)
                            .p(sp(if narrow { 16. } else { 24. }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(sp(24.))
                                    .w_full()
                                    .max_w(sp(1120.))
                                    .mx_auto()
                                    .children(shown),
                            ),
                    )
                    .child(Scrollbar::new("browse-list-bar", &self.browse.scroll)),
            )
            .into_any_element()
    }

    fn no_match(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(sp(16.))
            .px(sp(24.))
            .py(sp(48.))
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .text_center()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(4.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("No servers here"),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .text_color(theme::TEXT_3)
                            .child("None of your bookmarks match."),
                    ),
            )
            .child(
                Button::new("browse-show-all", "Show all servers").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.browse.filter = Filter::All;
                        this.browse.search.update(cx, |f, cx| f.set_value("", cx));
                        cx.notify();
                    },
                )),
            )
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn server_row(
        &mut self,
        s: Server,
        first: bool,
        inside: bool,
        narrow: bool,
        width: gpui::Rems,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tight = tight(window);
        let session = self.session.read(cx);
        let signal = session.server_signal(&s.address);
        let label = format!("{}, {}", s.name, menus::state_words(session, &s.address));
        let opened = inside || self.browse.opened.contains(&s.address);
        let known = !s.channels.is_empty();
        let more: SharedString = format!("browse-more-{}", s.address).into();
        let expanded = context_menu::opened(&more, cx);
        let faces: Vec<_> = if narrow {
            Vec::new()
        } else {
            (s.faces.iter())
                .map(|(name, url)| (name.clone(), self.avatar(url.as_deref(), cx)))
                .collect()
        };
        let (fold, open, act, menu, keyed, ask) = (
            s.address.clone(),
            s.address.clone(),
            s.address.clone(),
            s.address.clone(),
            s.address.clone(),
            s.address.clone(),
        );
        let chevron = if known {
            let words = if opened {
                format!("Hide the voice channels of {}", s.name)
            } else {
                format!("Show the voice channels of {}", s.name)
            };
            IconButton::new(
                SharedString::from(format!("browse-fold-{fold}")),
                if opened {
                    "expand_more"
                } else {
                    "chevron_right"
                },
                words,
            )
            .surface(theme::SURFACE)
            .color(theme::TEXT_3)
            .expanded(opened)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.browse.opened.remove(&fold) {
                    this.browse.opened.insert(fold.clone());
                }
                cx.notify();
            }))
            .into_any_element()
        } else {
            div().flex_none().size(theme::CONTROL_SM).into_any_element()
        };
        let tile = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(sp(40.))
                    .rounded(theme::RADIUS_PANEL)
                    .bg(theme::OVERLAY)
                    .child(
                        Spaced::new(model::server_initials(&s.name))
                            .font(theme::display_font())
                            .size(sp(16.))
                            .line_height(sp(16.))
                            .tracking(0.04),
                    ),
            )
            .children(style::server_mark(&signal, theme::SURFACE));
        let name = div()
            .id(SharedString::from(format!("browse-name-{open}")))
            .debug_selector({
                let address = open.clone();
                move || format!("browse-name-{address}")
            })
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(label))
            .flex()
            .flex_1()
            .items_center()
            .gap(sp(12.))
            .min_w_0()
            .rounded(theme::RADIUS_CONTROL)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.go_to_server(&open, cx)))
            .on_key_down(
                cx.listener(move |this, e: &gpui::KeyDownEvent, window, cx| {
                    if context_menu::asked_by_key(e) {
                        let items = menus::server_items(this, &cx.entity(), &keyed, cx);
                        let key = format!("browse-more-{keyed}").into();
                        let side = Side::BelowEnd;
                        context_menu::open_beside_button(key, side, items, true, window, cx);
                        cx.stop_propagation();
                    }
                }),
            )
            .child(tile)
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
                            .gap(sp(8.))
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .line_height(sp(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(s.name.clone()),
                            )
                            .map(|d| match (s.mentions, signal.unread) {
                                (0, false) => d,
                                (0, true) => d.child(unread_dot(&s.address)),
                                (n, _) => d.child(Count::new(n)),
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::TEXT_META)
                            .line_height(sp(16.))
                            .text_color(theme::TEXT_3)
                            .child(s.address.clone()),
                    ),
            );
        let online = div()
            .flex()
            .items_center()
            .gap(sp(8.))
            .map(|d| match (tight, narrow) {
                (true, _) => d.flex_1().min_w_0(),
                (_, true) => d.flex_none().w(sp(108.)),
                (_, false) => d.flex_none().w(sp(184.)),
            })
            .text_size(theme::TEXT_CONTROL)
            .when(!faces.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .pl(sp(6.))
                        .children(faces.into_iter().map(|(name, picture)| {
                            let mut face = Avatar::new(name).size(sp(20.)).round(true);
                            if let Some(p) = picture {
                                face = face.picture(p);
                            }
                            div()
                                .flex_none()
                                .ml(sp(-6.))
                                .p(sp(2.))
                                .rounded_full()
                                .bg(theme::SURFACE)
                                .child(face)
                        })),
                )
            })
            .when_some(s.words.clone(), |d, (words, colour)| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .line_height(sp(18.))
                        .text_color(colour)
                        .child(words),
                )
            });
        let button = match s.remedy {
            None => Button::new(SharedString::from(format!("browse-open-{act}")), "Open")
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_server(&act, cx))),
            Some(remedy) => Button::new(
                SharedString::from(format!("browse-act-{act}")),
                remedy.label(),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.remedy(&act, window, cx))),
        };
        let key = more.clone();
        let menu_button = div()
            .relative()
            .flex_none()
            .debug_selector({
                let key = more.clone();
                move || key.to_string()
            })
            .child(context_menu::place(more.clone()))
            .child(
                IconButton::new(more, "more_horiz", format!("Menu for {}", s.name))
                    .surface(theme::SURFACE)
                    .expanded(expanded)
                    .on_click(cx.listener(move |this, event, window, cx| {
                        let items = menus::server_items(this, &cx.entity(), &menu, cx);
                        let side = Side::BelowEnd;
                        context_menu::press(key.clone(), side, event, |_, _| items, window, cx);
                        cx.notify();
                    })),
            );
        let button = div().flex().flex_none().min_w(width).child(button.block());
        let line = || div().flex().items_center().gap(sp(12.));
        let row = div()
            .flex()
            .flex_col()
            .justify_center()
            .gap(sp(8.))
            .min_h(sp(68.))
            .px(sp(12.))
            .py(sp(8.))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                    let items = menus::server_items(this, &cx.entity(), &ask, cx);
                    context_menu::open_wide(e.position, items, false, window, cx);
                }),
            )
            .map(|d| {
                let first = line().child(chevron).child(name);
                if tight {
                    d.child(first.child(menu_button))
                        .child(line().pl(sp(40.)).child(online).child(button))
                } else {
                    d.child(first.child(online).child(button).child(menu_button))
                }
            });
        div()
            .flex()
            .flex_col()
            .when(!first, |d| d.border_t_1().border_color(theme::BORDER))
            .child(row)
            .when(opened && known, |d| {
                d.child(self.row_channels(&s, narrow, window, cx))
            })
            .into_any_element()
    }

    /// An opened row's voice channels, as a grid of cards.
    fn row_channels(
        &self,
        s: &Server,
        narrow: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // As many 200px cards as fit beside the rail and the sidebar.
        let width = window.viewport_size().width / theme::scaled(1., window)
            - theme::design(theme::RAIL_WIDTH)
            - theme::design(theme::SIDEBAR_WIDTH)
            - if narrow { 32. } else { 48. };
        let columns = ((width.min(1120.) - 70. + 8.) / 208.).floor().max(1.) as u16;
        let cards = (s.channels.iter().enumerate()).map(|(i, c)| {
            let (address, id) = (s.address.clone(), c.id.clone());
            let words = match &c.who {
                Some(who) => format!("{}, {who}", c.name),
                None => c.name.clone(),
            };
            let selector = format!("browse-channel-{address}-{i}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .keyboard()
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(words))
                .flex()
                .items_center()
                .gap(sp(10.))
                .min_w_0()
                .px(sp(12.))
                .py(sp(10.))
                .border_1()
                .border_color(theme::BORDER)
                .rounded(theme::RADIUS_CONTROL)
                .bg(theme::SUNKEN)
                .cursor_pointer()
                .hover(|s| s.border_color(theme::CONTROL_HOVER))
                .on_click(
                    cx.listener(move |this, _, _, cx| this.go_to_channel(&address, id.clone(), cx)),
                )
                .child(Icon::new("volume_up").size(sp(18.)).color(if c.mine {
                    theme::ONLINE
                } else {
                    theme::TEXT_3
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::TEXT_CONTROL)
                                .line_height(sp(18.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .when(c.mine, |d| d.text_color(theme::ONLINE))
                                .child(c.name.clone()),
                        )
                        .when_some(c.who.clone(), |d, who| {
                            d.child(
                                div()
                                    .truncate()
                                    .text_size(theme::TEXT_META)
                                    .line_height(sp(16.))
                                    .text_color(if c.occupied {
                                        theme::TEXT_2
                                    } else {
                                        theme::TEXT_3
                                    })
                                    .child(who),
                            )
                        }),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(sp(8.))
            .pr(sp(16.))
            .pb(sp(16.))
            .pl(sp(52.))
            .when(!s.connected, |d| {
                d.child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child("Voice channels from your last visit"),
                )
            })
            .child(div().grid().grid_cols(columns).gap(sp(8.)).children(cards))
            .into_any_element()
    }
}

fn tight(window: &Window) -> bool {
    window.viewport_size().width < theme::scaled(900., window)
}

fn session_empty(groups: &[Group]) -> bool {
    groups.iter().all(|(_, servers)| servers.is_empty())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures;
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use invid_core::IdentityError;

    #[test]
    fn every_failed_check_has_its_words() {
        let says = |failure: Failure| check_words(Some(&Answer::Failed(failure)));
        let warn = |words: &str| Some((words.to_owned(), theme::WARN));
        assert_eq!(
            says(Failure::Untrusted([1; 32])),
            Some(("Not connected yet".to_owned(), theme::TEXT_3))
        );
        let changed = warn("Certificate or identity changed");
        assert_eq!(says(Failure::Changed([1; 32])), changed);
        assert_eq!(
            says(Failure::Identity(IdentityError::ChangedServer)),
            changed
        );
        assert_eq!(says(Failure::Transport), warn("Can't reach it"));
        assert_eq!(says(Failure::Timeout), warn("Can't reach it"));
        assert_eq!(
            says(Failure::InvalidResponse),
            warn("Version not supported")
        );
        assert_eq!(says(Failure::Protocol), warn("Version not supported"));
        assert_eq!(says(Failure::Busy), None);
        assert_eq!(says(Failure::Storage), None);
        assert_eq!(says(Failure::InvalidBookmark), None);
        let online = |online, of| check_words(Some(&Answer::Online { online, of }));
        assert_eq!(online(3, 64), Some(("3 of 64 online".into(), theme::TEXT)));
        assert_eq!(
            online(0, 64),
            Some(("0 of 64 online".into(), theme::TEXT_3))
        );
        assert_eq!(check_words(None), Some(("Checking…".into(), theme::TEXT_3)));
    }

    #[gpui::test]
    fn a_connected_row_is_live_and_the_others_offer_what_they_need(cx: &mut TestAppContext) {
        use fixtures::{COMMS, CUP, HOME, PRACTICE, SCRIMS};
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session("browse", cx));
        session.read_with(cx, |s, _| {
            let comms = server(s, COMMS);
            assert_eq!(comms.words, Some(("4 online".into(), theme::TEXT)));
            assert_eq!((comms.faces.len(), comms.remedy), (3, None));
            let who: Vec<_> = (comms.channels.iter())
                .map(|c| (c.name.as_str(), c.who.as_deref().unwrap(), c.mine))
                .collect();
            assert_eq!(
                who,
                [
                    ("Lobby", "ben (you), ana", true),
                    ("Team A", "cara, dev", false),
                    ("Casters", "Empty", false),
                ]
            );
            assert_eq!(server(s, CUP).mentions, 3);
            assert_eq!(server(s, SCRIMS).remedy, Some(menus::Remedy::TryAgain));
            assert_eq!(server(s, PRACTICE).remedy, Some(menus::Remedy::Password));
            let home = server(s, HOME);
            assert_eq!(home.remedy, Some(menus::Remedy::Connect));
            assert_eq!(home.words.unwrap().0, "4 of 10 online");
            assert!(home.channels.iter().all(|c| c.who.is_none()));
        });
    }

    #[gpui::test]
    fn servers_are_asked_only_while_the_page_is_open(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session("browse", cx));
        let (screen, cx) =
            cx.add_window_view(|window, cx| VoiceScreen::new(session.clone(), window, cx));
        let asked = |cx: &mut VisualTestContext| {
            session.read_with(cx, |s, _| {
                (s.asks.borrow().iter())
                    .filter(|(_, answer)| !answer.is_canceled())
                    .map(|(address, _)| address.clone())
                    .collect::<Vec<_>>()
            })
        };
        session.update(cx, |s, _| s.focused = true);
        assert!(asked(cx).is_empty());
        screen.update_in(cx, |s, window, cx| s.open_browse(window, cx));
        cx.run_until_parked();
        let now = asked(cx);
        assert!(now.contains(&fixtures::HOME.to_owned()));
        assert!(!now.contains(&fixtures::COMMS.to_owned()));
        assert!(!now.contains(&fixtures::CUP.to_owned()));
        screen.update(cx, |s, cx| s.go_to_server(fixtures::COMMS, cx));
        cx.run_until_parked();
        assert!(asked(cx).is_empty());
    }
}
