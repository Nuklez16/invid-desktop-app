//! Server settings: a page for the server whose menu opened it, in place of
//! Voice's sidebar and main pane as All servers is. Its sections are beside
//! what the chosen one holds, each shown only to people who can use it.
use super::{
    bookmarks::{card, panel},
    bots::{self, BotEditor},
    colour::ColourField,
    invites::{self, InviteEditor},
    model,
    roles::RolesEditor,
    screen::{ConfirmRun, VoiceScreen, field_label},
    server_icon::{self, IconEditor, ServerFace},
    session::{Live, VoiceSession},
    webhooks::{self, WebhookEditor, WebhookEvent},
};
use crate::screens::settings::{tab_row, tab_step};
use crate::theme::{self, sp};
use crate::ui::{
    Button, Confirm, FieldChrome, FieldEvent, IconButton, Scrollbar, TextField, Toast, layers,
    toast,
};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    Render, ScrollHandle, Subscription, Task, Window, div, prelude::*,
};
use invid_core::{
    community::{Kind, RENAMES, Request, ServerChange, server_name},
    server_icon::MANAGE,
    session::View,
    voice::Command,
};
use zeroize::Zeroizing;

/// How long the page keeps the bots in place while the webhooks above them
/// are on their way.
const TO_BOTS: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Overview,
    Roles,
    Invites,
    Integrations,
    Bans,
    Key,
}

/// In the order shown.
const SECTIONS: [Section; 6] = [
    Section::Overview,
    Section::Roles,
    Section::Invites,
    Section::Integrations,
    Section::Bans,
    Section::Key,
];

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Roles => "Roles",
            Self::Invites => "Invites",
            Self::Integrations => "Integrations",
            Self::Bans => "Bans",
            Self::Key => "Privilege key",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Self::Overview => "tune",
            Self::Roles => "shield_person",
            Self::Invites => "person_add",
            Self::Integrations => "webhook",
            Self::Bans => "gavel",
            Self::Key => "verified_user",
        }
    }
}

fn can(view: &View, key: &str) -> bool {
    let standing = &view.board.standing;
    model::is_admin(standing) || model::has(standing, key)
}

/// Whether this person has Server settings for the server they are on.
pub fn may_open(view: &View) -> bool {
    [MANAGE, "role.manage", "member.ban"]
        .iter()
        .any(|key| can(view, key))
        || webhooks::may_manage(view)
}

/// The sections this person can use, none for whom the page isn't.
pub fn sections(view: &View) -> Vec<Section> {
    if !may_open(view) {
        return Vec::new();
    }
    (SECTIONS.into_iter())
        .filter(|section| match section {
            Section::Overview => can(view, MANAGE),
            Section::Roles => can(view, "role.manage"),
            Section::Invites => {
                invites::may_invite(view)
                    || (view.community.server.has("invite") && can(view, MANAGE))
            }
            Section::Integrations => webhooks::may_manage(view) || bots::may_manage(view),
            Section::Bans => can(view, "member.ban"),
            Section::Key => !view.board.standing.admin,
        })
        .collect()
}

/// The page while it is open.
pub struct ServerSettings {
    pub(super) address: String,
    pub(super) section: Section,
    /// One for each of `SECTIONS`.
    tabs: [FocusHandle; SECTIONS.len()],
    /// The page itself, so its keys reach it.
    focus: FocusHandle,
    return_to: Option<FocusHandle>,
    pub(super) scroll: ScrollHandle,
    side_scroll: ScrollHandle,
    pub(super) overview: Option<Entity<Overview>>,
    pub(super) invites: Option<Entity<InviteEditor>>,
    pub(super) webhooks: Option<Entity<WebhookEditor>>,
    /// Asks for the webhooks again, while they are on screen.
    webhooks_watch: Option<Task<()>>,
    pub(super) bots: Option<Entity<BotEditor>>,
    /// To be scrolled to the bots, once the webhooks above them are listed.
    /// Until then, and no longer than [`TO_BOTS`], or the person scrolls.
    pub(super) to_bots: std::rc::Rc<std::cell::Cell<Option<std::time::Instant>>>,
    key: Entity<TextField>,
    _key: Subscription,
    /// The bans were asked for.
    bans_asked: bool,
}

impl ServerSettings {
    fn tab(&self, section: Section) -> &FocusHandle {
        let at = SECTIONS.iter().position(|s| *s == section).unwrap_or(0);
        &self.tabs[at]
    }

    /// Integrations is left: secrets shown there go.
    fn leave_integrations(&self, cx: &mut gpui::App) {
        if let Some(editor) = &self.webhooks {
            editor.update(cx, |e, cx| e.leave(cx));
        }
        if let Some(editor) = &self.bots {
            editor.update(cx, |e, cx| e.leave(cx));
        }
    }

    /// Where the keyboard goes when the page has it.
    pub(super) fn focus(&self) -> FocusHandle {
        self.tab(self.section).clone()
    }
}

impl VoiceScreen {
    /// Opens the page of `address` at a section, or the first there is.
    /// Does nothing for someone who has no page there.
    pub(super) fn open_server_settings(
        &mut self,
        address: &str,
        section: Option<Section>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.go_to_server(address, cx);
        self.close_ask(cx);
        let shown = (self.session.read(cx).connected_view()).map_or_else(Vec::new, sections);
        let Some(section) = section
            .filter(|s| shown.contains(s))
            .or_else(|| shown.first().copied())
        else {
            return;
        };
        let key = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Privilege key")
        });
        let submitted = cx.subscribe(&key, |this: &mut Self, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Submit) {
                this.redeem_typed(cx);
            }
            cx.notify();
        });
        // One opened again at another section, as from a channel's menu.
        if let Some(page) = &self.server_settings {
            page.leave_integrations(cx);
        }
        self.server_settings = Some(ServerSettings {
            address: address.to_owned(),
            section,
            tabs: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            focus: cx.focus_handle(),
            return_to: window.focused(cx),
            scroll: ScrollHandle::new(),
            side_scroll: ScrollHandle::new(),
            overview: None,
            invites: None,
            webhooks: None,
            webhooks_watch: None,
            bots: None,
            to_bots: Default::default(),
            key,
            _key: submitted,
            bans_asked: false,
        });
        self.show_section(section, cx);
        self.take_focus(window, cx);
    }

    /// Closes the page and gives the keyboard back to what had it.
    pub(super) fn close_server_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &self.server_settings else {
            return;
        };
        let back = page
            .return_to
            .clone()
            .unwrap_or_else(|| self.focus_handle(cx));
        self.leave_server_settings(cx);
        window.focus(&back, cx);
    }

    /// Closes the page, leaving the keyboard where it is.
    pub(super) fn leave_server_settings(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.server_settings.take() else {
            return;
        };
        page.leave_integrations(cx);
        self.roles = None;
        // What it was asking about.
        self.confirm = self.confirm.take().filter(|(_, run)| {
            !matches!(
                run,
                ConfirmRun::DeleteRole(_)
                    | ConfirmRun::Unban(_)
                    | ConfirmRun::RevokeInvite(_)
                    | ConfirmRun::DeleteWebhook(_)
                    | ConfirmRun::RegenerateWebhook(_)
            )
        });
        cx.notify();
    }

    /// Whether the page open is this server's.
    pub fn manages(&self, address: &str, cx: &gpui::App) -> bool {
        self.on_top(cx)
            && (self.server_settings.as_ref()).is_some_and(|page| page.address == address)
    }

    /// Follows the server: sections come and go with what this person may
    /// do, and the page goes with the last of them or the connection.
    pub(super) fn sync_server_settings(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.server_settings else {
            return;
        };
        let session = self.session.read(cx);
        let view = (session.connected_view()).filter(|_| session.viewed_address() == page.address);
        let shown = view.map_or_else(Vec::new, sections);
        // A part this person may manage since the page opened.
        let more = page.section == Section::Integrations
            && view.is_some_and(|v| {
                (page.webhooks.is_none() && webhooks::may_manage(v))
                    || (page.bots.is_none() && bots::may_manage(v))
            });
        let asks = page.section == Section::Bans
            && !page.bans_asked
            && view.is_some_and(|v| v.community.bans.is_none());
        if !shown.contains(&page.section) {
            match shown.first() {
                Some(first) => self.show_section(*first, cx),
                None => self.leave_server_settings(cx),
            }
        } else if more {
            self.show_integrations(cx);
            cx.notify();
        } else if asks {
            session.request(Request::ListBans);
            if let Some(page) = &mut self.server_settings {
                page.bans_asked = true;
            }
        }
    }

    /// Chooses a section, keeping what was typed in the others.
    pub(super) fn show_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let Some(page) = &mut self.server_settings else {
            return;
        };
        page.section = section;
        page.scroll.set_offset(Default::default());
        page.webhooks_watch = None;
        page.to_bots.set(None);
        if section != Section::Integrations {
            page.leave_integrations(cx);
        }
        let address = page.address.clone();
        match section {
            Section::Overview => {
                if page.overview.is_none() {
                    page.overview = Some(cx.new(|cx| Overview::new(session, address, cx)));
                }
            }
            Section::Roles => {
                let view = session.read(cx).connected_view().cloned();
                if let Some(view) = view.filter(|_| self.roles.is_none()) {
                    self.roles = Some(RolesEditor::new(&view.community, &view.board.standing, cx));
                }
            }
            // Other people's are only told when asked for.
            Section::Invites => match &page.invites {
                Some(editor) => editor.read(cx).refresh(cx),
                None => page.invites = Some(cx.new(|cx| InviteEditor::new(session, None, cx))),
            },
            Section::Integrations => self.show_integrations(cx),
            Section::Bans => self.sync_server_settings(cx),
            Section::Key => {}
        }
        cx.notify();
    }

    /// Makes or refreshes the parts of Integrations this person may manage.
    fn show_integrations(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let (hooks, bots) = (session.read(cx).connected_view()).map_or((false, false), |v| {
            (webhooks::may_manage(v), bots::may_manage(v))
        });
        let Some(page) = &mut self.server_settings else {
            return;
        };
        let address = page.address.clone();
        match &page.webhooks {
            _ if !hooks => {}
            Some(editor) => editor.update(cx, |e, cx| e.refresh(cx)),
            None => {
                let editor = cx.new(|cx| WebhookEditor::new(session.clone(), address.clone(), cx));
                cx.subscribe(&editor, |this: &mut Self, _, event: &WebhookEvent, cx| {
                    this.webhook_event(event, cx)
                })
                .detach();
                page.webhooks = Some(editor);
            }
        }
        match &page.bots {
            _ if !bots => {}
            Some(editor) => editor.read(cx).refresh(cx),
            None => page.bots = Some(cx.new(|cx| BotEditor::new(session, address, cx))),
        }
        page.webhooks_watch = Some(webhooks::watch(
            page.webhooks.as_ref(),
            page.bots.as_ref(),
            cx,
        ));
    }

    /// The webhooks, and the bots under them.
    fn integrations_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = self.session.read(cx).connected_view();
        let (Some(page), Some(view)) = (&self.server_settings, view) else {
            return div().into_any_element();
        };
        let hooks = page.webhooks.clone().filter(|_| webhooks::may_manage(view));
        let bots = page.bots.clone().filter(|_| bots::may_manage(view));
        // The webhooks take their height only once they are listed.
        let settled = hooks.is_none()
            || view.community.webhooks.is_some()
            || view.community.webhooks_refused.is_some();
        let (scroll, wanted) = (page.scroll.clone(), page.to_bots.clone());
        let place = gpui::canvas(
            move |bounds, window, _| {
                let Some(since) = wanted.get() else {
                    return;
                };
                let (view, mut to) = (scroll.bounds(), scroll.offset());
                // Before the page was first drawn there is nothing to scroll.
                let drawn = view.size.height > gpui::Pixels::ZERO;
                if drawn {
                    let done = settled || since.elapsed() >= TO_BOTS;
                    wanted.set((!done).then_some(since));
                    to.y -= bounds.top() - view.top();
                    scroll.set_offset(to);
                }
                window.on_next_frame(|window, _| window.refresh());
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top(sp(-16.))
        .left_0()
        .size(sp(1.));
        div()
            .flex()
            .flex_col()
            .gap(sp(32.))
            .children(hooks)
            .children(bots.map(|bots| {
                div()
                    .debug_selector(|| "server-settings-bots".into())
                    .relative()
                    .child(place)
                    .child(bots)
            }))
            .into_any_element()
    }

    fn redeem_typed(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.server_settings else {
            return;
        };
        let typed = page.key.read(cx).value().trim().to_owned();
        if !typed.is_empty() && self.redeem_key(typed, cx) {
            let key = self.server_settings.as_ref().map(|page| page.key.clone());
            key.inspect(|key| key.update(cx, |f, cx| f.set_value("", cx)));
        }
    }

    /// Sends a privilege key to the server on screen. Whether it was sent;
    /// `sync_key` says when it worked.
    pub(super) fn redeem_key(&mut self, key: String, cx: &mut Context<Self>) -> bool {
        let session = self.session.read(cx);
        let Some(view) = session
            .connected_view()
            .filter(|_| self.redeeming.is_none())
        else {
            return false;
        };
        let asked = Asked::now(view);
        session.request(Request::RedeemKey(Zeroizing::new(key)));
        self.redeeming = Some((session.viewed_address(), asked));
        cx.notify();
        true
    }

    /// Says that a key made this person an Admin, once the server has. A
    /// refusal comes as a toast, as for other requests.
    pub(super) fn sync_key(&mut self, cx: &mut Context<Self>) {
        let Some((address, asked)) = &self.redeeming else {
            return;
        };
        let session = self.session.read(cx);
        let view = session.connection(address).and_then(Live::now);
        let Some(ok) = asked.answered(view, Kind::RedeemKey) else {
            return;
        };
        let name = session.name_of_server(address);
        self.redeeming = None;
        if ok {
            toast::show(
                Toast::info("You're an admin", format!("You can now manage {name}.")),
                cx,
            );
        }
    }

    // ---- The page ----------------------------------------------------------------

    pub(super) fn server_settings_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(page) = &self.server_settings else {
            return div().into_any_element();
        };
        let focus = page.focus.clone();
        let side = self.sections_side(window, cx);
        let main = self.section_page(window, cx);
        div()
            .id("server-settings")
            .track_focus(&focus)
            .flex()
            .size_full()
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                // A dialog or a list open over the page is closed first.
                if e.keystroke.key == "escape"
                    && !e.keystroke.modifiers.modified()
                    && !layers::any_open(window, cx)
                {
                    this.close_server_settings(window, cx);
                    cx.stop_propagation();
                }
            }))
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
                    .child(side)
                    .child(self.bar.clone())
                    .children(self.account.clone()),
            )
            .child(div().flex().flex_1().min_w_0().h_full().child(main))
            .into_any_element()
    }

    fn sections_side(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &self.server_settings else {
            return div().into_any_element();
        };
        let session = self.session.read(cx);
        let name = session.name_of_server(&page.address);
        let icon = session.icon_of(&page.address);
        let shown = session.connected_view().map_or_else(Vec::new, sections);
        let at = (shown.iter().position(|s| *s == page.section)).unwrap_or(0);
        let rows = shown.iter().map(|&section| {
            let id = format!("server-settings-{}", section.label());
            tab_row(
                gpui::SharedString::from(id.clone()),
                section.label(),
                section.icon(),
                section == page.section,
                page.tab(section),
                window,
            )
            .debug_selector(move || id)
            .on_click(cx.listener(move |this, _, _, cx| this.show_section(section, cx)))
            .into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(sp(12.))
                    .h(theme::PANE_HEAD)
                    .px(sp(16.))
                    .border_b_1()
                    .border_color(theme::BORDER)
                    .child(
                        ServerFace::new(name.clone(), 40., 16.)
                            .icon(icon)
                            .selector("server-settings-face"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(crate::ui::display_title(name))
                            .child(
                                div()
                                    .text_size(theme::TEXT_META)
                                    .line_height(sp(16.))
                                    .text_color(theme::TEXT_3)
                                    .child("Server settings"),
                            ),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("server-settings-tabs")
                            .role(gpui::Role::TabList)
                            .aria_label("Server settings sections")
                            .flex()
                            .flex_col()
                            .gap(sp(2.))
                            .size_full()
                            .px(sp(8.))
                            .py(sp(12.))
                            .overflow_y_scroll()
                            .track_scroll(&page.side_scroll)
                            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                                let Some(next) = tab_step(&e.keystroke.key, at, shown.len()) else {
                                    return;
                                };
                                cx.stop_propagation();
                                this.show_section(shown[next], cx);
                                this.take_focus(window, cx);
                            }))
                            .children(rows),
                    )
                    .child(Scrollbar::new(
                        "server-settings-tabs-bar",
                        &page.side_scroll,
                    )),
            )
            .into_any_element()
    }

    fn section_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &self.server_settings else {
            return div().into_any_element();
        };
        let (section, scroll) = (page.section, page.scroll.clone());
        let [wheeled, pressed, typed] = std::array::from_fn(|_| page.to_bots.clone());
        let width = window.viewport_size().width;
        let pad = sp(match width < theme::scaled(1100., window) {
            true => 16.,
            false => 24.,
        });
        // A small window at a large interface size.
        let stacked = width < theme::scaled(900., window);
        let column = |body: AnyElement| {
            div()
                .flex()
                .flex_col()
                .gap(sp(16.))
                .w_full()
                .max_w(sp(760.))
                .mx_auto()
                .child(body)
        };
        // Roles keep their list and Save in view, and scroll inside.
        let body = if section == Section::Roles && !stacked {
            div()
                .size_full()
                .p(pad)
                .child(
                    div()
                        .size_full()
                        .max_w(sp(880.))
                        .mx_auto()
                        .child(super::roles::section(self, false, cx)),
                )
                .into_any_element()
        } else {
            let body = match section {
                Section::Overview => self.overview_section(),
                Section::Roles => super::roles::section(self, true, cx),
                Section::Invites => self.invites_section(cx),
                Section::Integrations => self.integrations_section(cx),
                Section::Bans => self.bans_section(cx),
                Section::Key => self.key_section(cx),
            };
            div()
                .id("server-settings-scroll")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&scroll)
                // The page is the person's as soon as they use it.
                .on_scroll(move |_, _, _| wheeled.set(None))
                .p(pad)
                .child(column(body))
                .into_any_element()
        };
        div()
            .id("server-settings-page")
            .role(gpui::Role::TabPanel)
            .aria_label(section.label())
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
                    .child(
                        div().flex_1().min_w_0().overflow_hidden().child(
                            crate::ui::display_title(section.label())
                                .size(sp(28.))
                                .line_height(sp(32.)),
                        ),
                    )
                    .child(
                        IconButton::new("server-settings-close", "close", "Close server settings")
                            .medium()
                            .title("Close (Esc)")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_server_settings(window, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .capture_any_mouse_down(move |_, _, _| pressed.set(None))
                    .capture_key_down(move |_, _, _| typed.set(None))
                    .child(body)
                    .when(section != Section::Roles || stacked, |d| {
                        d.child(Scrollbar::new("server-settings-bar", &scroll))
                    }),
            )
            .into_any_element()
    }

    fn overview_section(&self) -> AnyElement {
        let page = self.server_settings.as_ref();
        div()
            .children(page.and_then(|p| p.overview.clone()))
            .into_any_element()
    }

    fn invites_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let page = self.server_settings.as_ref();
        let editor = page.and_then(|p| p.invites.clone());
        let Some(view) = self.session.read(cx).connected_view().cloned() else {
            return div().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .gap(sp(16.))
            .children(
                editor
                    .filter(|_| invites::may_invite(&view))
                    .map(|editor| card("Make a link", editor)),
            )
            .child(card("Links made", invites::rows(&view, cx)))
            .into_any_element()
    }

    fn bans_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let bans = (self.session.read(cx).connected_view()).and_then(|v| v.community.bans.clone());
        let words = |text: &'static str| {
            div()
                .text_color(theme::TEXT_3)
                .child(text)
                .into_any_element()
        };
        let list =
            match bans {
                None => words("Loading…"),
                Some(bans) if bans.is_empty() => words("Nobody is banned."),
                Some(bans) => div()
                    .id("vbans")
                    .role(gpui::Role::List)
                    .aria_label("Banned people")
                    .flex()
                    .flex_col()
                    .gap(sp(4.))
                    .children(bans.iter().enumerate().map(|(i, ban)| {
                        let (id, name) = (ban.member_id, ban.username.clone());
                        let why = if ban.reason.is_empty() {
                            format!("Banned by {}", ban.banned_by)
                        } else {
                            format!("{} · by {}", ban.reason, ban.banned_by)
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(8.))
                            .py(sp(6.))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme::TEXT_META)
                                            .text_color(theme::TEXT_3)
                                            .truncate()
                                            .child(why),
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
                            ))
                    }))
                    .into_any_element(),
            };
        panel(list).into_any_element()
    }

    fn key_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(page) = &self.server_settings else {
            return div().into_any_element();
        };
        let empty = page.key.read(cx).value().trim().is_empty();
        let busy = self.redeeming.is_some();
        panel(
            div()
                .flex()
                .flex_col()
                .gap(sp(16.))
                .child(div().text_color(theme::TEXT_2).child(
                    "A privilege key from the server's owner gives you the Admin role. Each key works once.",
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(6.))
                        .child(field_label("Privilege key"))
                        .child(page.key.clone()),
                )
                .child(
                    div().flex().justify_end().child(
                        Button::new("server-key-redeem", "Redeem")
                            .primary()
                            .disabled(empty || busy)
                            .on_click(cx.listener(|this, _, _, cx| this.redeem_typed(cx))),
                    ),
                ),
        )
        .into_any_element()
    }
}

/// When a request was sent: the connection, and the last answer before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Asked {
    connection: u64,
    after: u64,
}

impl Asked {
    fn now(view: &View) -> Self {
        Self {
            connection: view.voice.connection,
            after: view.community.result.as_ref().map_or(0, |(seq, _)| *seq),
        }
    }

    /// Whether it was taken, once answered. A connection that went took the
    /// answer with it.
    fn answered(&self, view: Option<&View>, kind: Kind) -> Option<bool> {
        let Some(view) = view.filter(|v| v.voice.connection == self.connection) else {
            return Some(false);
        };
        (view.community.result.as_ref())
            .filter(|(seq, outcome)| *seq > self.after && outcome.kind == kind)
            .map(|(_, outcome)| outcome.ok)
    }
}

// ---- Overview ------------------------------------------------------------------------

/// What a Save on the way changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Saving {
    Name,
    Colour,
}

/// The server's name, its icon, and the colour of names whose roles have none.
pub struct Overview {
    session: Entity<VoiceSession>,
    address: String,
    pub(super) name: Entity<TextField>,
    pub(super) colour: Entity<ColourField>,
    pub(super) icon: Entity<IconEditor>,
    /// Both as the server last had them: what is shown follows it until
    /// it is changed here.
    was: (String, Option<String>),
    waiting: Option<(Saving, Asked)>,
}

impl Overview {
    fn new(session: Entity<VoiceSession>, address: String, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |this: &mut Self, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let name = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Server name")
        });
        cx.subscribe(&name, |this: &mut Self, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Submit) {
                this.save_name(cx);
            }
            cx.notify();
        })
        .detach();
        let colour = cx.new(|cx| ColourField::new(theme::SURFACE, cx));
        cx.observe(&colour, |_, _, cx| cx.notify()).detach();
        let (of, at) = (session.clone(), address.clone());
        let icon = cx.new(|cx| IconEditor::new(of, at, cx));
        let mut this = Self {
            session,
            address,
            name,
            colour,
            icon,
            was: Default::default(),
            waiting: None,
        };
        this.follow(cx);
        this
    }

    fn view<'a>(&self, cx: &'a gpui::App) -> Option<&'a View> {
        let session = self.session.read(cx);
        session.connection(&self.address).and_then(Live::now)
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let view = self.view(cx);
        let answer = (self.waiting).and_then(|(what, asked)| {
            asked
                .answered(view, Kind::UpdateServer)
                .map(|ok| (what, ok))
        });
        let Some(server) = view.map(|v| &v.community.server) else {
            self.waiting = None;
            return;
        };
        let now = (server.name.clone(), server.name_colour.clone());
        let untouched = self.name.read(cx).value() == self.was.0;
        let plain = self.colour.read(cx).colour() == self.was.1.as_deref();
        if answer.is_some() {
            self.waiting = None;
        }
        // Saved: shown as the server keeps it.
        let saved = |what| answer == Some((what, true));
        if saved(Saving::Name) || (untouched && now.0 != self.was.0) {
            self.name.update(cx, |f, cx| f.set_value(&now.0, cx));
        }
        if saved(Saving::Colour) || (plain && now.1 != self.was.1) {
            self.colour.update(cx, |f, cx| f.set(now.1.clone(), cx));
        }
        self.was = now;
        if saved(Saving::Name) {
            let words = format!("It's called {} now.", self.was.0);
            toast::show(Toast::done("Server name changed", words), cx);
        } else if saved(Saving::Colour) {
            let words = format!("Everyone on {} sees it.", self.was.0);
            toast::show(Toast::done("Default name colour changed", words), cx);
        }
    }

    /// Whether the server takes changes to these from the app.
    fn takes(&self, cx: &gpui::App) -> bool {
        (self.view(cx)).is_some_and(|v| v.community.server.has(RENAMES))
    }

    /// The name to save: None while it is as it was, else why it can't be.
    fn typed(&self, cx: &gpui::App) -> Option<Result<String, &'static str>> {
        let text = self.name.read(cx).value();
        let typed = server_name(text);
        (text != self.was.0 && typed.as_deref() != Ok(self.was.0.as_str())).then_some(typed)
    }

    pub(super) fn save_name(&mut self, cx: &mut Context<Self>) {
        if let Some(Ok(name)) = self.typed(cx) {
            let change = ServerChange {
                name: Some(name),
                ..Default::default()
            };
            self.send(Saving::Name, change, cx);
        }
    }

    fn save_colour(&mut self, cx: &mut Context<Self>) {
        let colour = self.colour.read(cx).colour().map(str::to_owned);
        if colour != self.was.1 {
            let change = ServerChange {
                name_colour: Some(colour),
                ..Default::default()
            };
            self.send(Saving::Colour, change, cx);
        }
    }

    /// A refusal comes as a toast, as for other requests, and what was
    /// typed stays.
    fn send(&mut self, what: Saving, change: ServerChange, cx: &mut Context<Self>) {
        let asked = match self.view(cx) {
            Some(view) if self.waiting.is_none() && view.community.server.has(RENAMES) => {
                Asked::now(view)
            }
            _ => return,
        };
        self.waiting = Some((what, asked));
        let command = Command::Community(Request::UpdateServer(change));
        self.session.read(cx).send_to(&self.address, command);
        cx.notify();
    }

    /// Cancel and Save, side by side.
    fn buttons(
        &self,
        what: Saving,
        ready: bool,
        cancel: fn(&mut Self, &mut Context<Self>),
        save: fn(&mut Self, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let saving = self.waiting.is_some_and(|(on, _)| on == what);
        let busy = self.waiting.is_some();
        let id = match what {
            Saving::Name => "server-name",
            Saving::Colour => "server-colour",
        };
        let id = move |end: &str| gpui::SharedString::from(format!("{id}-{end}"));
        div()
            .flex()
            .justify_end()
            .gap(sp(8.))
            .child(
                Button::new(id("cancel"), "Cancel")
                    .ghost()
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| cancel(this, cx))),
            )
            .child(
                Button::new(id("save"), if saving { "Saving…" } else { "Save" })
                    .primary()
                    .disabled(busy || !ready)
                    .on_click(cx.listener(move |this, _, _, cx| save(this, cx))),
            )
    }
}

/// Said where the server is too old for `RENAMES`.
const OLD: &str = "This server needs updating before its name can be changed here. The server's web panel can still change it.";

fn quiet(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(text.into())
}

impl Render for Overview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let takes = self.takes(cx);
        let name = if takes {
            let typed = self.typed(cx);
            let error = typed.as_ref().and_then(|t| t.as_ref().err().copied());
            div()
                .flex()
                .flex_col()
                .gap(sp(6.))
                .child(self.name.clone())
                .when_some(error, |d, error| {
                    d.child(
                        div()
                            .id("server-name-error")
                            .role(gpui::Role::Alert)
                            .text_size(theme::TEXT_META)
                            .text_color(theme::DANGER_TEXT)
                            .child(error),
                    )
                })
                .when(typed.is_some(), |d| {
                    let cancel = |this: &mut Self, cx: &mut Context<Self>| {
                        let was = this.was.0.clone();
                        this.name.update(cx, |f, cx| f.set_value(&was, cx));
                    };
                    let ready = error.is_none();
                    let buttons = self.buttons(Saving::Name, ready, cancel, Self::save_name, cx);
                    d.child(div().pt(sp(10.)).child(buttons))
                })
        } else {
            div()
                .flex()
                .flex_col()
                .gap(sp(6.))
                .child(
                    div()
                        .debug_selector(|| "server-name-fixed".into())
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.was.0.clone()),
                )
                .child(quiet(OLD))
        };
        let icon = (self.view(cx)).is_some_and(server_icon::may_change);
        let changed = self.colour.read(cx).colour() != self.was.1.as_deref();
        let busy = self.waiting.is_some();
        self.colour.update(cx, |f, _| f.set_enabled(!busy));
        div()
            .flex()
            .flex_col()
            .gap(sp(16.))
            .child(card("Server name", name))
            .when(icon, |d| d.child(card("Server icon", self.icon.clone())))
            .when(takes, |d| {
                let cancel = |this: &mut Self, cx: &mut Context<Self>| {
                    let was = this.was.1.clone();
                    this.colour.update(cx, |f, cx| f.set(was, cx));
                };
                d.child(card(
                    "Default name colour",
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(12.))
                        .child(quiet(
                            "For the names of people whose roles have no colour. Without one they're in the app's own text colour.",
                        ))
                        .child(self.colour.clone())
                        .when(changed, |d| {
                            let save = Self::save_colour;
                            d.child(self.buttons(Saving::Colour, true, cancel, save, cx))
                        }),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{self, COMMS, CUP, WORK};
    use super::super::screen::Ask;
    use super::*;
    use gpui::{TestAppContext, VisualTestContext};
    use invid_core::community::Outcome;

    fn screen<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (Entity<VoiceScreen>, &'a mut VisualTestContext) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session(state, cx));
        let (screen, cx) =
            cx.add_window_view(|window, cx| VoiceScreen::new(session.clone(), window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        (screen, cx)
    }

    fn open(screen: &Entity<VoiceScreen>, section: Option<Section>, cx: &mut VisualTestContext) {
        screen.update_in(cx, |s, window, cx| {
            s.open_server_settings(COMMS, section, window, cx)
        });
        cx.run_until_parked();
    }

    /// Changes what the server says, as its events do.
    fn say(
        screen: &Entity<VoiceScreen>,
        cx: &mut VisualTestContext,
        change: impl FnOnce(&mut View),
    ) {
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                change(s.fixture_view(COMMS).unwrap());
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    fn at(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> Option<Section> {
        screen.read_with(cx, |s, _| s.server_settings.as_ref().map(|p| p.section))
    }

    fn sent(screen: &Entity<VoiceScreen>, what: &str, cx: &mut VisualTestContext) -> usize {
        screen.read_with(cx, |s, cx| {
            let live = s.session.read(cx).connection(COMMS).unwrap();
            live.sent.borrow().iter().filter(|k| **k == what).count()
        })
    }

    fn answer(view: &mut View, kind: Kind, ok: bool) {
        let c = &mut view.community;
        let seq = c.result.as_ref().map_or(1, |(seq, _)| seq + 1);
        let message = String::new();
        c.result = Some((
            seq,
            Outcome {
                kind,
                ok,
                message,
                role: None,
            },
        ));
    }

    #[test]
    fn each_permission_gives_its_sections() {
        use Section::*;
        let mut view = fixtures::server_view();
        view.community.server.features.push("invite".into());
        for (permissions, admin, invites, expected) in [
            (&[][..], false, true, &[][..]),
            (&["invite.create"], false, true, &[]),
            (&["server.manage"], false, true, &[Overview, Invites, Key]),
            (&["server.manage"], false, false, &[Overview, Key]),
            (&["role.manage"], false, true, &[Roles, Key]),
            (&["member.ban"], false, true, &[Bans, Key]),
            (&["webhook.manage"], false, true, &[Integrations, Key]),
            (&["webhook.manage"], false, false, &[]),
            (
                &["role.manage", "member.ban", "invite.create"],
                false,
                true,
                &[Roles, Invites, Bans, Key],
            ),
            (&["*"], false, true, &SECTIONS),
            (
                &["*"],
                true,
                true,
                &[Overview, Roles, Invites, Integrations, Bans],
            ),
        ] {
            view.board.standing.admin = admin;
            view.board.standing.permissions = permissions.iter().map(|p| p.to_string()).collect();
            let features = &mut view.community.server.features;
            features.retain(|f| f != "invite" && f != "webhook");
            if invites {
                features.extend(["invite".into(), "webhook".into()]);
            }
            assert_eq!(sections(&view), expected, "{permissions:?} {admin}");
        }
    }

    #[gpui::test]
    fn the_page_follows_what_the_person_may_do(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings", cx);
        open(&screen, None, cx);
        assert_eq!(at(&screen, cx), Some(Section::Overview));
        let may = |permissions: &'static [&'static str]| {
            move |view: &mut View| {
                view.board.standing.admin = false;
                view.board.standing.permissions =
                    permissions.iter().map(|p| p.to_string()).collect();
            }
        };
        say(&screen, cx, may(&["role.manage", "member.ban"]));
        assert_eq!(at(&screen, cx), Some(Section::Roles));
        // One that is still there stays chosen.
        screen.update(cx, |s, cx| s.show_section(Section::Bans, cx));
        say(&screen, cx, may(&["server.manage", "member.ban"]));
        assert_eq!(at(&screen, cx), Some(Section::Bans));
        // A key alone is no page.
        say(&screen, cx, may(&["invite.create"]));
        assert_eq!(at(&screen, cx), None);
        screen.read_with(cx, |s, cx| assert!(s.shows(COMMS, cx) && s.roles.is_none()));
        // Nor does it open for them.
        open(&screen, Some(Section::Roles), cx);
        assert_eq!(at(&screen, cx), None);
    }

    #[gpui::test]
    fn integrations_gains_what_the_person_may_now_manage(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings-webhooks-bots", cx);
        let may = |permission: &'static [&'static str]| {
            move |view: &mut View| {
                view.board.standing.admin = false;
                view.board.standing.permissions =
                    permission.iter().map(|p| p.to_string()).collect();
            }
        };
        let parts = |screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext| {
            screen.read_with(cx, |s, _| {
                let page = s.server_settings.as_ref().unwrap();
                (page.webhooks.is_some(), page.bots.is_some())
            })
        };
        for (first, before) in [("webhook.manage", (true, false)), (MANAGE, (false, true))] {
            let first: &'static [&'static str] = match first {
                MANAGE => &[MANAGE],
                _ => &["webhook.manage"],
            };
            say(&screen, cx, may(first));
            open(&screen, Some(Section::Integrations), cx);
            assert_eq!(parts(&screen, cx), before);
            say(&screen, cx, may(&["webhook.manage", MANAGE]));
            assert_eq!(parts(&screen, cx), (true, true));
        }
    }

    #[gpui::test]
    fn the_bots_are_held_in_place_only_until_the_person_scrolls(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings-webhooks-bots", cx);
        let held = |screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext| {
            screen.read_with(cx, |s, _| {
                s.server_settings.as_ref().unwrap().to_bots.get().is_some()
            })
        };
        let start = |cx: &mut VisualTestContext| {
            say(&screen, cx, |v| {
                v.community.webhooks = None;
                v.community.webhooks_refused = None;
            });
            screen.update_in(cx, |s, window, cx| s.open_bots(window, cx));
            cx.run_until_parked();
            screen.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        };
        start(cx);
        assert!(held(&screen, cx));
        let page = screen.read_with(cx, |s, _| {
            s.server_settings.as_ref().unwrap().scroll.bounds()
        });
        cx.simulate_event(gpui::ScrollEvent {
            position: page.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(30.))),
            ..Default::default()
        });
        assert!(!held(&screen, cx));
        // Nor for long when the list doesn't come.
        start(cx);
        screen.update(cx, |s, cx| {
            let page = s.server_settings.as_ref().unwrap();
            let long_ago = std::time::Instant::now().checked_sub(TO_BOTS);
            page.to_bots.set(long_ago);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!held(&screen, cx));
    }

    #[gpui::test]
    fn the_page_goes_with_its_connection_and_its_server(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings", cx);
        open(&screen, None, cx);
        screen.read_with(cx, |s, cx| {
            assert!(s.manages(COMMS, cx) && !s.manages(CUP, cx) && !s.shows(COMMS, cx));
        });
        // Another server on screen.
        screen.update(cx, |s, cx| s.go_to_server(WORK, cx));
        cx.run_until_parked();
        assert_eq!(at(&screen, cx), None);
        screen.read_with(cx, |s, cx| assert!(s.shows(WORK, cx)));
        // Opened from its menu, it brings its server along.
        open(&screen, Some(Section::Bans), cx);
        screen.read_with(cx, |s, cx| {
            assert_eq!(s.session.read(cx).viewed_address(), COMMS);
        });
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let lost = invid_core::session::Update::Reconnecting(1);
                s.apply(COMMS, Some(lost), cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(at(&screen, cx), None);
    }

    #[gpui::test]
    fn the_keyboard_goes_in_and_comes_back(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings", cx);
        let before = screen.update_in(cx, |s, window, cx| {
            let handle = s.focus_handle(cx);
            window.focus(&handle, cx);
            handle
        });
        cx.run_until_parked();
        open(&screen, None, cx);
        cx.simulate_keystrokes("down");
        assert_eq!(at(&screen, cx), Some(Section::Roles));
        cx.simulate_keystrokes("end");
        assert_eq!(at(&screen, cx), Some(Section::Bans));
        cx.simulate_keystrokes("down");
        assert_eq!(at(&screen, cx), Some(Section::Overview));
        screen.update_in(cx, |s, window, cx| {
            let page = s.server_settings.as_ref().unwrap();
            assert!(page.tab(Section::Overview).is_focused(window));
            // Escape in a field closes the page too.
            let name = page.overview.as_ref().unwrap().read(cx).name.clone();
            let handle = name.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        });
        cx.run_until_parked();
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(at(&screen, cx), None);
        cx.update(|window, _| assert!(before.is_focused(window)));
    }

    #[gpui::test]
    fn a_name_is_checked_sent_once_and_follows_the_server(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings", cx);
        open(&screen, None, cx);
        let overview = screen.read_with(cx, |s, _| {
            let page = s.server_settings.as_ref().unwrap();
            page.overview.clone().unwrap()
        });
        let name = overview.read_with(cx, |o, _| o.name.clone());
        let shown = |cx: &mut VisualTestContext| name.read_with(cx, |f, _| f.value().to_owned());
        let write = |text: &str, cx: &mut VisualTestContext| {
            name.update(cx, |f, cx| f.set_value(text, cx));
            overview.update(cx, |o, cx| o.save_name(cx));
            cx.run_until_parked();
        };
        assert_eq!(shown(cx), "Invid Comms");
        // Renamed by someone else, in the panel or another app.
        say(&screen, cx, |v| v.community.server.name = "Comms".into());
        assert_eq!(shown(cx), "Comms");
        // The same, nothing at all and too long.
        for text in ["Comms", " Comms ", "  ", &"🦀".repeat(31)] {
            write(text, cx);
            assert_eq!(sent(&screen, "server update", cx), 0, "{text}");
        }
        write(" The Den ", cx);
        write(" The Den ", cx);
        assert_eq!(sent(&screen, "server update", cx), 1);
        // Refused: what was typed stays.
        say(&screen, cx, |v| answer(v, Kind::UpdateServer, false));
        assert_eq!(shown(cx), " The Den ");
        // Another's change doesn't take it away either.
        say(&screen, cx, |v| v.community.server.name = "Cave".into());
        assert_eq!(shown(cx), " The Den ");
        overview.update(cx, |o, cx| o.save_name(cx));
        assert_eq!(sent(&screen, "server update", cx), 2);
        say(&screen, cx, |v| {
            v.community.server.name = "The Den".into();
            answer(v, Kind::UpdateServer, true);
        });
        assert_eq!(shown(cx), "The Den");
        overview.read_with(cx, |o, _| assert!(o.waiting.is_none()));
        screen.read_with(cx, |s, cx| {
            let session = s.session.read(cx);
            assert_eq!(session.name_of_server(COMMS), "The Den");
            // The bookmark keeps the person's own label.
            let saved = session.saved.iter().find(|s| s.address == COMMS).unwrap();
            assert_eq!(saved.name, "Invid Comms");
        });
    }

    #[gpui::test]
    fn an_older_server_only_shows_its_name(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings-old", cx);
        open(&screen, None, cx);
        assert!(cx.debug_bounds("server-name-fixed").is_some());
        let overview = screen.read_with(cx, |s, _| {
            let page = s.server_settings.as_ref().unwrap();
            page.overview.clone().unwrap()
        });
        overview.update(cx, |o, cx| {
            assert!(!o.takes(cx));
            o.name.update(cx, |f, cx| f.set_value("The Den", cx));
            o.save_name(cx);
        });
        assert_eq!(sent(&screen, "server update", cx), 0);
        say(&screen, cx, |v| {
            v.community.server.features.push(RENAMES.into())
        });
        assert!(cx.debug_bounds("server-name-fixed").is_none());
    }

    #[gpui::test]
    fn lists_are_asked_for_when_their_section_shows(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings", cx);
        say(&screen, cx, |v| v.community.bans = None);
        open(&screen, None, cx);
        assert_eq!(sent(&screen, "list bans", cx), 0);
        screen.update(cx, |s, cx| s.show_section(Section::Bans, cx));
        // Once, however often the server says something else.
        say(&screen, cx, |_| {});
        assert_eq!(sent(&screen, "list bans", cx), 1);
        assert_eq!(sent(&screen, "list invites", cx), 0);
        screen.update(cx, |s, cx| s.show_section(Section::Invites, cx));
        assert_eq!(sent(&screen, "list invites", cx), 1);
        // Again on coming back: nobody is told of other people's invites.
        screen.update(cx, |s, cx| s.show_section(Section::Bans, cx));
        screen.update(cx, |s, cx| s.show_section(Section::Invites, cx));
        assert_eq!(sent(&screen, "list invites", cx), 2);
    }

    #[gpui::test]
    fn being_an_admin_is_said_once_the_server_has(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings-key", cx);
        open(&screen, Some(Section::Key), cx);
        let title = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| toast::showing(cx).map(|t| t.title.to_string()))
        };
        screen.update(cx, |s, cx| {
            assert!(s.redeem_key("wrong".into(), cx));
            // Not twice.
            assert!(!s.redeem_key("wrong".into(), cx));
        });
        say(&screen, cx, |v| answer(v, Kind::RedeemKey, false));
        assert_ne!(title(cx).as_deref(), Some("You're an admin"));
        screen.update(cx, |s, cx| assert!(s.redeem_key("right".into(), cx)));
        say(&screen, cx, |v| {
            answer(v, Kind::RedeemKey, true);
            v.board.standing.admin = true;
        });
        assert_eq!(title(cx).as_deref(), Some("You're an admin"));
        // Nothing left to redeem.
        assert_eq!(at(&screen, cx), Some(Section::Overview));
    }

    #[gpui::test]
    fn an_editors_drafts_outlive_the_dialogs_over_the_page(cx: &mut TestAppContext) {
        let (screen, cx) = screen("server-settings", cx);
        open(&screen, Some(Section::Roles), cx);
        screen.update_in(cx, |s, window, cx| {
            s.open_ask(Ask::Status, window, cx);
            s.close_ask(cx);
            assert!(s.roles.is_some());
            s.open_confirm(Confirm::delete_message(), ConfirmRun::Unban(1), cx);
            s.close_server_settings(window, cx);
            assert!(s.roles.is_none() && s.confirm.is_none());
        });
    }
}
