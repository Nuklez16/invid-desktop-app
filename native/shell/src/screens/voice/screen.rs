//! Voice mode's screen (1.0.0's `VoiceSidebar` beside `VoiceMain`): the
//! sidebar with the server, its channels and people, the voice bar and the
//! account; the main area with the channel, a way to connect, or how the
//! connection is going; and the dialogs Voice mode opens.
use super::{
    chat::Chat,
    model::{self, Ended, PaneAction, Phase, Ring, Tone},
    server_icon::ServerFace,
    session::{SessionEvent, Step, VoiceSession},
    style,
    voice_bar::VoiceBar,
};
use crate::{
    state::{AppState, Mode},
    theme,
    ui::{
        Button, Checkbox, Confirm, ConfirmDialog, Dialog, EmptyState, FieldChrome, FieldEvent,
        Icon, TextField, Toast, dialog::dialog_text, toast,
    },
};
use gpui::{
    AnyElement, AnyView, App, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    Render, ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, relative,
};
use std::{rc::Rc, time::Duration};
use zeroize::Zeroizing;

/// Which panel beside the chat is open; one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Search,
    Pins,
    Threads,
    Log,
    Users,
    Info,
}

/// How often open client info redraws, and how many redraws between asking
/// the server again.
const INFO_TICK: Duration = Duration::from_secs(1);
const INFO_REFRESH_TICKS: u64 = 2;

/// Whose client info to keep live: the person in the open Client info.
pub(super) fn info_poll_target(ask: Option<&Ask>) -> Option<u64> {
    match ask {
        Some(Ask::Info(user)) => Some(*user),
        _ => None,
    }
}

/// What a one-field dialog does with its text (`TextDialog`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextRun {
    Poke(u64, String),
    Kick(u64),
    Ban(u64),
    Timeout(u64),
    Away,
    PrivilegeKey,
    /// `CreateThreadDialog`: in a channel, from a message or not.
    Thread(String, Option<u64>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextAsk {
    pub title: String,
    pub label: String,
    pub action: String,
    pub optional: bool,
    pub max: usize,
    pub run: TextRun,
    /// What the field starts with.
    pub value: String,
    /// A line under the field.
    pub note: Option<String>,
}

/// The dialog Voice mode has open, if any (`Ask`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    Text(TextAsk),
    Channel(String),
    /// A new channel (text or voice) or category, maybe in a category.
    NewChannel(NewKind, Option<String>),
    Category(String),
    Info(u64),
    /// Someone's nickname on this server.
    Nickname(u64),
    /// One's own custom status.
    Status,
    Volume(u64),
    Files(String),
    MemberRoles(u64),
    Permissions(String),
    /// Making invite links, to a channel or none, and the ones made.
    Invite(Option<String>),
    /// A voice channel's password, before joining it; `error` after the
    /// server refused the one given, in its words.
    Password {
        /// The server's address.
        server: String,
        channel: String,
        error: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewKind {
    Text,
    Voice,
    Category,
}

/// What a confirmation does once confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmRun {
    /// A bookmark, by its address, as are the servers below.
    RemoveSaved(String),
    /// The server at this address, for good.
    LeaveServer(String),
    DeleteChannel(String),
    DeleteCategory(String),
    ResetKeys(String),
    DeleteMessage(String, u64),
    DeleteRole(String),
    Unban(u64),
    /// A channel's file: the channel and the file.
    DeleteFile(String, String),
    /// A bookmark folder that holds bookmarks.
    DeleteFolder(String),
    /// A bookmark's certificate and identity.
    ForgetIdentity(String),
    /// An invite, by its token.
    RevokeInvite(String),
    /// A webhook, by its id, as is the next.
    DeleteWebhook(u64),
    RegenerateWebhook(u64),
}

pub struct VoiceScreen {
    pub(super) session: Entity<VoiceSession>,
    pub(super) bar: Entity<VoiceBar>,
    pub(super) chat: Entity<Chat>,
    pub(super) account: Option<AnyView>,
    /// The app's frame, where there is one: the mode, and signing in.
    app: Option<Entity<AppState>>,
    /// All servers, in place of the sidebar and main pane while open.
    pub browse: super::browse::Browse,
    /// The bookmark manager, in place of the sidebar and main pane while open.
    pub manager: super::bookmarks::Manager,
    /// Server settings, in place of the sidebar and main pane while open.
    pub(super) server_settings: Option<super::server_settings::ServerSettings>,
    /// The notices about bots without a token that were dismissed.
    pub(super) bots_dismissed: super::bots::Dismissed,
    /// A privilege key on its way: to which server, and when.
    pub(super) redeeming: Option<(String, super::server_settings::Asked)>,
    pub(super) collapsed: Vec<String>,
    collapsed_for: String,
    /// The address of the server on screen: what the dialogs are about.
    on_screen: String,
    pub(super) channels_scroll: ScrollHandle,
    pub(super) ask: Option<Ask>,
    /// Server settings' Roles, once shown there.
    pub(super) roles: Option<super::roles::RolesEditor>,
    pub(super) channel_form: Option<super::channel_form::ChannelForm>,
    /// The custom status dialog's editor while it is open.
    pub(super) status: Option<Entity<super::status::StatusEditor>>,
    /// The invite dialog's form while it is open.
    pub(super) invite: Option<Entity<super::invites::InviteEditor>>,
    /// The Files dialog's uploads, going or failed.
    pub(super) uploads: Vec<super::files::Upload>,
    /// The uploads going: dropping one's task cancels it in the core.
    pub(super) upload_tasks: std::collections::HashMap<u64, gpui::Task<()>>,
    pub(super) next_upload: u64,
    /// The channel and connection the Files dialog last asked core to list.
    pub(super) files_asked: Option<(String, u64)>,
    pub(super) confirm: Option<(Confirm, ConfirmRun)>,
    /// The end the connection pane last showed, to focus its password once.
    pane_ended: Option<Ended>,
    pub(super) fields: Fields,
    pub(super) drag: super::sidebar::Drag,
    /// Which member row, and which of its buttons, the pointer is on: a
    /// row doesn't read the profile ahead while the pointer is on a button.
    pub(super) row_hover: std::rc::Rc<super::sidebar::RowHover>,
    /// Redraws once a second while a countdown shows.
    ticker: Option<Task<()>>,
    /// While someone's client info is open: whose, and the task that
    /// redraws it each second and asks the server again every two.
    info_poll: Option<(u64, Task<()>)>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// The text fields Voice mode's dialogs and panes use, kept so their text
/// and caret survive redraws.
pub struct Fields {
    pub address: Entity<TextField>,
    pub password: Entity<TextField>,
    pub pane_password: Entity<TextField>,
    pub ask: Entity<TextField>,
    /// The channel password prompt's field.
    pub channel_password: Entity<TextField>,
}

impl Focusable for VoiceScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl VoiceScreen {
    pub fn new(session: Entity<VoiceSession>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Lock keys GPUI doesn't report on Windows (crate::lock_keys).
        let weak = cx.entity().downgrade();
        crate::lock_keys::on_key(
            false,
            move |keystroke, down, cx| {
                let Some(screen) = weak.upgrade() else {
                    return crate::lock_keys::Handled::Gone;
                };
                let session = screen.read(cx).session.clone();
                let actions = if down {
                    session.read(cx).hotkeys.key(keystroke)
                } else {
                    session.read(cx).hotkeys.key_up(keystroke)
                };
                for action in actions {
                    session.update(cx, |s, cx| s.hotkey(action, down, cx));
                }
                crate::lock_keys::Handled::Passed
            },
            cx,
        );
        let field = |cx: &mut Context<Self>, placeholder: &str, label: &str, secret: bool| {
            let (placeholder, label) = (placeholder.to_owned(), label.to_owned());
            cx.new(|cx| {
                let f = TextField::new(cx)
                    .chrome(FieldChrome::Large)
                    .placeholder(placeholder)
                    .label(label);
                if secret { f.secret() } else { f }
            })
        };
        let fields = Fields {
            address: field(
                cx,
                "voice.example.com or 203.0.113.10",
                "Server address",
                false,
            ),
            password: field(cx, "", "Server password", true),
            pane_password: field(cx, "", "Server password", true),
            ask: cx.new(TextField::new),
            channel_password: cx.new(|cx| {
                TextField::new(cx)
                    .chrome(FieldChrome::Large)
                    .label("Channel password")
                    .secret()
            }),
        };
        let bar = cx.new(|cx| VoiceBar::new(session.clone(), cx));
        let chat = cx.new(|cx| Chat::new(session.clone(), window, cx));
        let mut subscriptions = vec![
            cx.observe_in(&session, window, |this: &mut Self, _, window, cx| {
                // A menu over the server that was on screen acts on it.
                if this.session.read(cx).viewed_address() != this.on_screen {
                    crate::ui::context_menu::close(window, cx);
                }
                this.sync(cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &session,
                window,
                |this, _, event: &SessionEvent, window, cx| this.session_event(event, window, cx),
            ),
        ];
        for f in [
            &fields.address,
            &fields.password,
            &fields.pane_password,
            &fields.ask,
            &fields.channel_password,
        ] {
            subscriptions.push(cx.subscribe_in(f, window, Self::field_event));
        }
        subscriptions.push(cx.subscribe_in(
            &bar,
            window,
            |this: &mut Self, _, event: &super::voice_bar::BarEvent, window, cx| {
                match event {
                    super::voice_bar::BarEvent::Status => this.open_ask(Ask::Status, window, cx),
                    // It put the server voice is on on screen.
                    super::voice_bar::BarEvent::Open => this.clear_pages(cx),
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &chat,
            window,
            |this: &mut Self, _, event: &super::chat::ChatEvent, window, cx| match event {
                super::chat::ChatEvent::DeleteMessage { channel, id } => this.open_confirm(
                    Confirm::delete_message(),
                    ConfirmRun::DeleteMessage(channel.clone(), *id),
                    cx,
                ),
                super::chat::ChatEvent::CreateThread { channel, message, name } => {
                let note = match message {
                    Some(_) => "The thread starts from this message, in its own conversation beside the channel.".to_string(),
                    None => {
                        let view = this.session.read(cx).connected_view().cloned();
                        let named = view
                            .as_ref()
                            .and_then(|v| model::find_channel(&v.channels, channel).map(|c| c.name.to_owned()))
                            .unwrap_or_default();
                        format!("A conversation of its own beside {named}.")
                    }
                };
                this.open_ask(
                    Ask::Text(TextAsk {
                        title: "Create thread".into(),
                        label: "Thread name".into(),
                        action: "Create".into(),
                        optional: false,
                        max: 100,
                        run: TextRun::Thread(channel.clone(), *message),
                        value: name.clone(),
                        note: Some(note),
                    }),
                    window,
                    cx,
                );
            }
            super::chat::ChatEvent::MemberMenu {
                    id,
                    offline,
                    at,
                    opener,
                } => {
                    this.member_menu(*id, *offline, *at, window, cx);
                    if let Some(opener) = opener {
                        crate::ui::context_menu::opened_by(opener.clone(), cx);
                    }
                }
            },
        ));
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.session.update(cx, |s, cx| {
                s.focused = active;
                if !active {
                    s.window_blurred(cx);
                }
            });
            this.settle_page(cx);
            // Back in front: what the open channel shows is read now.
            if active {
                this.chat.update(cx, |c, cx| {
                    c.refocused(cx);
                    c.mark_seen(cx);
                });
            }
        }));
        let (manager, manager_subscriptions) = super::bookmarks::Manager::new(window, cx);
        subscriptions.extend(manager_subscriptions);
        let (browse, browse_subscription) = super::browse::Browse::new(cx);
        subscriptions.push(browse_subscription);
        let session_address = session.read(cx).viewed_address();
        let mut this = Self {
            session,
            bar,
            chat,
            account: None,
            manager,
            app: None,
            browse,
            server_settings: None,
            bots_dismissed: Default::default(),
            redeeming: None,
            collapsed: Vec::new(),
            collapsed_for: String::new(),
            on_screen: session_address,
            channels_scroll: ScrollHandle::new(),
            ask: None,
            roles: None,
            channel_form: None,
            status: None,
            invite: None,
            uploads: Vec::new(),
            upload_tasks: Default::default(),
            next_upload: 0,
            files_asked: None,
            confirm: None,
            pane_ended: None,
            fields,
            drag: Default::default(),
            row_hover: Default::default(),
            ticker: None,
            info_poll: None,
            focus: cx.focus_handle(),
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// The account row under the voice bar, drawn by the frame.
    /// The channel's chat, for previews.
    pub fn chat(&self) -> &Entity<Chat> {
        &self.chat
    }

    pub fn set_account(&mut self, view: AnyView, cx: &mut Context<Self>) {
        self.account = Some(view);
        cx.notify();
    }

    /// Follows the app's mode, for what is only done while this is on
    /// screen, and whether the server rail shows.
    pub fn follow_app(&mut self, app: Entity<AppState>, cx: &mut Context<Self>) {
        cx.observe(&app, |this, _, cx| this.settle_page(cx))
            .detach();
        self.app = Some(app);
        self.settle_page(cx);
    }

    /// Whether this is the screen showing.
    pub(super) fn on_top(&self, cx: &App) -> bool {
        (self.app.as_ref()).is_none_or(|app| app.read(cx).mode == Mode::Voice)
    }

    /// Signed out there is no server rail.
    pub(super) fn has_rail(&self, cx: &App) -> bool {
        (self.app.as_ref()).is_none_or(|app| app.read(cx).signed_in)
    }

    /// Whether this server is what the person looks at.
    pub fn shows(&self, address: &str, cx: &App) -> bool {
        self.on_top(cx)
            && !self.browse.open
            && !self.manager.open
            && self.server_settings.is_none()
            && self.session.read(cx).viewed_address() == address
    }

    /// Opens Voice mode, for something that shows there.
    pub(super) fn come_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(app) = &self.app {
            app.update(cx, |a, cx| a.set_mode(Mode::Voice, cx));
        }
    }

    /// Closes All servers, the bookmark manager and Server settings, which
    /// stand over the server on screen.
    fn clear_pages(&mut self, cx: &mut Context<Self>) {
        self.close_browse(cx);
        self.leave_server_settings(cx);
        self.leave_bookmarks(cx);
    }

    /// What follows from the page on screen: servers are asked who is on
    /// them only for All servers, and the voice bar names its server where
    /// no other one says it.
    pub(super) fn settle_page(&mut self, cx: &mut Context<Self>) {
        let on_top = self.on_top(cx);
        let covered = !on_top || self.browse.open || self.manager.open;
        self.bar.update(cx, |b, cx| b.set_covered(covered, cx));
        let browsing = on_top && self.browse.open;
        self.session
            .update(cx, |s, cx| s.check_all(browsing && s.focused, cx));
    }

    /// Where the keyboard goes when Voice mode opens.
    pub fn take_focus(&self, window: &mut Window, cx: &mut App) {
        let handle = if self.manager.open && self.manager.renaming.is_some() {
            self.manager.folder_name.read(cx).focus_handle(cx)
        } else if self.manager.open {
            self.manager.tree_focus.clone()
        } else if let Some(page) = &self.server_settings {
            page.focus()
        } else {
            self.focus.clone()
        };
        window.focus(&handle, cx);
    }

    pub fn session(&self) -> &Entity<VoiceSession> {
        &self.session
    }

    /// The voice bar, for the Messages sidebar too.
    pub fn bar(&self) -> &Entity<VoiceBar> {
        &self.bar
    }

    /// Keeps what depends on the session in step: the folded categories of
    /// the server on screen, the countdown's timer.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let on_screen = self.session.read(cx).viewed_address();
        if on_screen != self.on_screen {
            // What was open is about the server that was on screen.
            if !matches!(self.ask, Some(Ask::Status)) {
                self.close_ask(cx);
            }
            let kept = |run: &ConfirmRun| {
                matches!(
                    run,
                    ConfirmRun::RemoveSaved(_)
                        | ConfirmRun::ForgetIdentity(_)
                        | ConfirmRun::ResetKeys(_)
                        | ConfirmRun::DeleteFolder(_)
                )
            };
            self.confirm = self.confirm.take().filter(|(_, run)| kept(run));
            self.drag = Default::default();
            // A password half typed for one server is not another's.
            self.fields.pane_password.update(cx, |f, cx| f.clear(cx));
            self.on_screen = on_screen;
        }
        self.sync_key(cx);
        self.sync_server_settings(cx);
        if self.roles.is_some() {
            let community = self
                .session
                .read(cx)
                .connected_view()
                .map(|v| v.community.clone());
            match (self.roles.as_mut(), community) {
                (Some(r), Some(c)) => r.sync(&c, cx),
                _ => self.roles = None,
            }
        }
        let session = self.session.read(cx);
        let server = session
            .connected_view()
            .map(|v| v.community.server.id.clone())
            .unwrap_or_default();
        if server != self.collapsed_for {
            self.collapsed = session.collapsed();
            self.collapsed_for = server;
        }
        let waiting =
            matches!(session.phase(), Some(Phase::Reconnecting(_))) && session.frozen.is_none();
        if waiting && self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }));
        } else if !waiting {
            self.ticker = None;
        }
    }

    /// Keeps open client info live: its times tick each second and its
    /// figures are asked for again every two, quietly, while the person is
    /// connected. Stops when the dialog closes or shows someone else.
    fn keep_info_live(&mut self, cx: &mut Context<Self>) {
        let user = info_poll_target(self.ask.as_ref());
        if self.info_poll.as_ref().map(|(u, _)| *u) == user {
            return;
        }
        self.info_poll = user.map(|user| {
            let task = cx.spawn(async move |this, cx| {
                for tick in 1u64.. {
                    cx.background_executor().timer(INFO_TICK).await;
                    let alive = this.update(cx, |this, cx| {
                        let session = this.session.read(cx);
                        let connected = session
                            .connected_view()
                            .is_some_and(|v| v.members.iter().any(|m| m.id == user));
                        if tick % INFO_REFRESH_TICKS == 0 && connected {
                            session.request(invid_core::community::Request::RefreshInfo(user));
                        }
                        cx.notify();
                    });
                    if alive.is_err() {
                        break;
                    }
                }
            });
            (user, task)
        });
    }

    fn session_event(&mut self, event: &SessionEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Poked(from, note) => {
                let body = if note.is_empty() {
                    format!("{from} poked you.")
                } else {
                    format!("{from}: {note}")
                };
                toast::show(Toast::info("Poke", body), cx);
            }
            SessionEvent::OpenShare => {
                let bar = self.bar.clone();
                bar.update(cx, |b, cx| b.open_share(window, cx));
            }
            SessionEvent::Created(id) => {
                let id = id.clone();
                self.session.update(cx, |s, cx| s.select(id, cx));
            }
            SessionEvent::Password {
                server,
                channel,
                error,
            } => {
                // Where the person asked to join: that server comes with it.
                if !self.shows(server, cx) {
                    self.show_server(server, cx);
                }
                let ask = Ask::Password {
                    server: server.clone(),
                    channel: channel.clone(),
                    error: error.clone(),
                };
                self.open_ask(ask, window, cx);
            }
            // The dialog shows what the session holds.
            SessionEvent::LinkOpened => {
                self.close_browse(cx);
                self.leave_server_settings(cx);
            }
            SessionEvent::Opening => self.clear_pages(cx),
        }
    }

    fn field_event(
        &mut self,
        field: &Entity<TextField>,
        event: &FieldEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FieldEvent::Submit => {
                if field == &self.fields.address || field == &self.fields.password {
                    self.submit_connect(window, cx);
                } else if field == &self.fields.pane_password {
                    self.pane_action(PaneAction::Connect, window, cx);
                } else if field == &self.fields.ask {
                    self.submit_ask(window, cx);
                } else if field == &self.fields.channel_password {
                    self.submit_password(cx);
                }
            }
            FieldEvent::Changed | FieldEvent::Focused | FieldEvent::Blurred | FieldEvent::Moved => {
                cx.notify()
            }
        }
    }

    /// Puts a server on screen, before something about it is opened.
    pub(super) fn show_server(&mut self, address: &str, cx: &mut Context<Self>) {
        self.clear_pages(cx);
        self.session.update(cx, |s, cx| s.view_server(address, cx));
        self.sync(cx);
    }

    // ---- Asking and confirming ------------------------------------------------

    pub(super) fn open_ask(&mut self, ask: Ask, window: &mut Window, cx: &mut Context<Self>) {
        if self.ask.as_ref() != Some(&ask) {
            self.end_uploads(cx);
        }
        if matches!(ask, Ask::Password { .. }) {
            // Each prompt starts empty; a wrong password is typed again.
            self.fields
                .channel_password
                .update(cx, |f, cx| f.set_value("", cx));
        }
        if let Ask::Text(t) = &ask {
            let value = t.value.clone();
            self.fields.ask.update(cx, |f, cx| {
                f.set_value(&value, cx);
                f.set_placeholder(String::new(), cx);
            });
        }
        if let Ask::Nickname(user) = &ask {
            let session = self.session.read(cx);
            let Some(view) = session.connected_view() else {
                return;
            };
            let shown = view.name_of(*user).unwrap_or_default().to_owned();
            let account = view.account_behind(*user).map(str::to_owned);
            self.fields.ask.update(cx, |f, cx| {
                let value = if account.is_some() { &shown } else { "" };
                f.set_value(value, cx);
                f.set_placeholder(account.unwrap_or_else(|| shown.clone()), cx);
            });
        }
        if ask == Ask::Status {
            let session = self.session.clone();
            let editor = cx.new(|cx| super::status::StatusEditor::new(session, true, cx));
            cx.subscribe(&editor, |this, _, _: &super::status::Done, cx| {
                if this.ask == Some(Ask::Status) {
                    this.close_ask(cx);
                }
            })
            .detach();
            self.status = Some(editor);
        }
        if let Ask::Invite(channel) = &ask {
            let (session, channel) = (self.session.clone(), channel.clone());
            self.invite =
                Some(cx.new(|cx| super::invites::InviteEditor::new(session, channel, cx)));
        }
        let form = match &ask {
            Ask::NewChannel(kind, category) => {
                Some((super::channel_form::Target::New, *kind, category.clone()))
            }
            Ask::Channel(id) => Some((
                super::channel_form::Target::Channel(id.clone()),
                NewKind::Text,
                None,
            )),
            Ask::Category(id) => Some((
                super::channel_form::Target::Category(id.clone()),
                NewKind::Category,
                None,
            )),
            _ => None,
        };
        if let Some((target, kind, category)) = form {
            let rows = self
                .session
                .read(cx)
                .connected_view()
                .map(|v| v.channels.clone())
                .unwrap_or_default();
            self.channel_form = Some(super::channel_form::ChannelForm::new(
                target, kind, category, &rows, window, cx,
            ));
        }
        self.ask = Some(ask);
        cx.notify();
    }

    /// Uploads still going when the Files dialog closes are cancelled, and
    /// failed ones go with it (`FilesDialog.tsx`).
    fn end_uploads(&mut self, cx: &mut Context<Self>) {
        if matches!(self.ask, Some(Ask::Files(_))) {
            self.upload_tasks.clear();
            self.uploads.clear();
            self.files_asked = None;
            self.session.read(cx).send_to(
                &self.on_screen,
                invid_core::voice::Command::WatchFiles(None),
            );
        }
    }

    pub(super) fn close_ask(&mut self, cx: &mut Context<Self>) {
        self.end_uploads(cx);
        self.ask = None;
        self.channel_form = None;
        self.status = None;
        self.invite = None;
        cx.notify();
    }

    pub(super) fn open_confirm(
        &mut self,
        confirm: Confirm,
        run: ConfirmRun,
        cx: &mut Context<Self>,
    ) {
        self.confirm = Some((confirm, run));
        cx.notify();
    }

    /// Asks to remove a saved server (`askRemove`).
    pub(super) fn ask_remove(&mut self, address: &str, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(saved) = session.saved.iter().find(|s| s.address == address) else {
            return;
        };
        let live = session
            .connection(address)
            .is_some_and(super::session::Live::connected);
        let body = format!(
            "Remove {} ({}) from your bookmarks?{} You can add it again any time with Connect to a server.",
            saved.label(),
            saved.address,
            if live {
                " You're connected to it now, so you'll be disconnected first."
            } else {
                ""
            }
        );
        self.open_confirm(
            Confirm {
                title: "Remove bookmark".into(),
                body: body.into(),
                label: "Remove".into(),
            },
            ConfirmRun::RemoveSaved(address.to_owned()),
            cx,
        );
    }

    /// Asks to leave the connected server for good (`askLeave`).
    pub(super) fn ask_leave(&mut self, address: &str, cx: &mut Context<Self>) {
        let name = self.session.read(cx).name_of_server(address);
        self.open_confirm(
            Confirm {
                title: "Leave server".into(),
                body: format!("Leave {name}? You'll lose your roles, and this computer's encryption keys for this server are deleted. You can join again any time by connecting, as a new member; older encrypted messages are only readable again if someone online shares keys.").into(),
                label: "Leave".into(),
            },
            ConfirmRun::LeaveServer(address.to_owned()),
            cx,
        );
    }

    /// Whether it is asking to leave this server, for tests.
    #[cfg(test)]
    pub(super) fn confirming_leave(&self, address: &str) -> bool {
        matches!(&self.confirm, Some((_, ConfirmRun::LeaveServer(a))) if a == address)
    }

    pub(super) fn ask_reset(&mut self, address: &str, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(saved) = session.saved.iter().find(|s| s.address == address) else {
            return;
        };
        self.open_confirm(
            reset_confirm(&saved.name),
            ConfirmRun::ResetKeys(saved.address.clone()),
            cx,
        );
    }

    pub(super) fn run_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, run)) = self.confirm.take() else {
            return;
        };
        use invid_core::community::Request;
        use invid_core::voice::Command;
        let session = self.session.clone();
        match run {
            ConfirmRun::RemoveSaved(address) => session.update(cx, |s, cx| s.remove(&address, cx)),
            ConfirmRun::DeleteFolder(id) => self.delete_folder(id, cx),
            ConfirmRun::ForgetIdentity(address) => {
                session.update(cx, |s, cx| s.forget_identity(&address, cx))
            }
            ConfirmRun::LeaveServer(address) => {
                // The request goes to the server on screen: only ever the
                // one that was asked about.
                if session.read(cx).viewed_address() != address {
                    return;
                }
                session.update(cx, |s, _| s.request(Request::Leave));
                // The session ends with "left"; the saved server goes with it.
                cx.spawn(async move |_, cx| {
                    for _ in 0..50 {
                        cx.background_executor()
                            .timer(Duration::from_millis(100))
                            .await;
                        let gone = session.update(cx, |s, _| s.connection(&address).is_none());
                        if gone {
                            session.update(cx, |s, cx| s.remove(&address, cx));
                            break;
                        }
                    }
                })
                .detach();
            }
            ConfirmRun::DeleteChannel(id) => session.update(cx, |s, _| {
                super::channels::delete_channel(s, id);
            }),
            ConfirmRun::DeleteCategory(id) => session.update(cx, |s, _| {
                super::channels::delete_category(s, id);
            }),
            ConfirmRun::ResetKeys(address) => {
                session.update(cx, |s, cx| s.reset_keys_at(address, cx))
            }
            ConfirmRun::DeleteMessage(channel, id) => session.update(cx, |s, _| {
                s.send(Command::ActText(
                    channel,
                    id,
                    invid_core::text::Action::Delete,
                ))
            }),
            ConfirmRun::DeleteRole(id) => {
                session.update(cx, |s, _| s.request(Request::DeleteRole(id)))
            }
            ConfirmRun::Unban(id) => session.update(cx, |s, _| s.request(Request::Unban(id))),
            ConfirmRun::RevokeInvite(token) => {
                session.update(cx, |s, _| s.request(Request::RevokeInvite(token.into())))
            }
            ConfirmRun::DeleteWebhook(id) => {
                session.update(cx, |s, _| s.request(Request::DeleteWebhook(id)))
            }
            ConfirmRun::RegenerateWebhook(id) => self.regenerate_webhook(id, cx),
            ConfirmRun::DeleteFile(channel, file) => {
                let change = invid_core::sidebar::Change::DeleteFile { channel, file };
                let _ = super::channels::manage(session.read(cx), change);
            }
        }
        let _ = window;
        cx.notify();
    }

    /// Sends a nickname (None removes it) and closes its dialog; a refusal
    /// comes as a toast, as for other requests.
    pub(super) fn set_nickname(&mut self, user: u64, name: Option<String>, cx: &mut Context<Self>) {
        self.session.update(cx, |s, _| {
            s.request(invid_core::community::Request::Nickname(user, name))
        });
        self.close_ask(cx);
    }

    pub(super) fn submit_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Ask::Nickname(user)) = self.ask {
            let typed = invid_core::community::nickname(self.fields.ask.read(cx).value());
            // Emptying the field is not a way to remove one: a button is.
            if let Ok(Some(name)) = typed {
                self.set_nickname(user, Some(name), cx);
            }
            return;
        }
        let Some(Ask::Text(t)) = self.ask.clone() else {
            return;
        };
        let value = self.fields.ask.read(cx).value().trim().to_owned();
        if value.is_empty() && !t.optional {
            return;
        }
        let value: String = value.chars().take(t.max).collect();
        use invid_core::{community::Request, moderation::Action, voice::Command};
        let session = self.session.clone();
        let moderate = |user: u64, action: Action, cx: &mut App| {
            session.update(cx, |s, _| s.send(Command::Moderate { user, action }));
        };
        match t.run {
            TextRun::Poke(user, name) => {
                moderate(user, Action::Poke((!value.is_empty()).then_some(value)), cx);
                toast::show(Toast::info("Poked", format!("{name} gets your poke.")), cx);
            }
            TextRun::Kick(user) => moderate(user, Action::Kick(value), cx),
            TextRun::Ban(user) => moderate(user, Action::Ban(value), cx),
            TextRun::Timeout(user) => match model::timeout_minutes(&value) {
                Ok(minutes) => moderate(user, Action::Timeout(minutes), cx),
                Err(words) => {
                    toast::show(Toast::danger("Couldn't time them out", words), cx);
                    return;
                }
            },
            TextRun::Away => {
                self.session.update(cx, |s, _| {
                    s.request(Request::AwayMessage(value));
                    s.send(Command::Away(invid_core::away::Status::Manual, false));
                });
            }
            TextRun::Thread(channel, message) => {
                self.session.update(cx, |s, _| {
                    s.send(Command::Threads(
                        channel,
                        invid_core::text::Threads::Create(value, message),
                    ))
                });
            }
            TextRun::PrivilegeKey => {
                self.redeem_key(value, cx);
            }
        }
        let _ = window;
        self.close_ask(cx);
    }

    /// Joins the channel the password prompt is for, with what was typed.
    pub(super) fn submit_password(&mut self, cx: &mut Context<Self>) {
        let Some(Ask::Password {
            server, channel, ..
        }) = self.ask.clone()
        else {
            return;
        };
        let typed = Zeroizing::new(self.fields.channel_password.read(cx).value().to_owned());
        if typed.is_empty() {
            return;
        }
        self.fields
            .channel_password
            .update(cx, |f, cx| f.set_value("", cx));
        self.session.read(cx).send_to(
            &server,
            invid_core::voice::Command::Join(channel, Some(typed)),
        );
        self.close_ask(cx);
    }

    // ---- Connecting ----------------------------------------------------------------

    pub(super) fn open_connect(
        &mut self,
        server: Option<&str>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.fields
            .address
            .update(cx, |f, cx| f.set_value(server.unwrap_or_default(), cx));
        self.fields.password.update(cx, |f, cx| f.clear(cx));
        self.session.update(cx, |s, cx| s.open_connect(server, cx));
    }

    /// The connect card's button: to the channel chosen in the sidebar.
    fn connect_here(&mut self, address: &str, cx: &mut Context<Self>) {
        self.fields
            .address
            .update(cx, |f, cx| f.set_value(address, cx));
        self.fields.password.update(cx, |f, cx| f.clear(cx));
        self.session.update(cx, |s, cx| {
            let channel = s.wanted_here().map(|c| c.id.clone());
            s.open_connect_to(Some(address), channel, cx)
        });
    }

    fn submit_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(flow) = self.session.read(cx).flow.clone() else {
            return;
        };
        if flow.busy {
            return;
        }
        let password = self.password_value(&self.fields.password, cx);
        match flow.step {
            Step::Trust { fingerprint, .. } => {
                if let Some(server) = flow.server {
                    self.session
                        .update(cx, |s, cx| s.trust(&server, fingerprint, password, cx));
                }
            }
            Step::ConfirmReset => {
                if let Some(server) = flow.server {
                    self.session.update(cx, |s, cx| {
                        s.flow = None;
                        s.reset_keys_at(server, cx);
                    });
                }
            }
            Step::Address => {
                let address = self.fields.address.read(cx).value().to_owned();
                self.session
                    .update(cx, |s, cx| s.submit_connect(address, password, cx));
            }
        }
        let _ = window;
    }

    fn password_value(&self, field: &Entity<TextField>, cx: &App) -> Option<Zeroizing<String>> {
        let value = field.read(cx).value();
        (!value.is_empty()).then(|| Zeroizing::new(value.to_owned()))
    }

    pub(super) fn pane_action(
        &mut self,
        action: PaneAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = self.session.read(cx);
        let address = session.viewed_address();
        let ended = session.ended_here().map(|e| e.why.clone());
        match action {
            PaneAction::Close => self
                .session
                .update(cx, |s, cx| s.dismiss_ended(&address, cx)),
            PaneAction::Cancel | PaneAction::Disconnect => {
                self.session.update(cx, |s, cx| s.disconnect(&address, cx))
            }
            PaneAction::TryNow | PaneAction::RetryNow => session.retry_now(),
            PaneAction::ResetKeys => self.ask_reset(&address, cx),
            PaneAction::TryAgain | PaneAction::ConnectAgain | PaneAction::ConnectHere => {
                self.session.update(cx, |s, cx| {
                    let channel = s.wanted_at(&address);
                    s.connect(&address, None, channel, cx)
                })
            }
            PaneAction::RemoveSaved => self.ask_remove(&address, cx),
            PaneAction::Trust => {
                if let Some(Ended::Certificate(f) | Ended::Untrusted(f)) = ended {
                    self.session
                        .update(cx, |s, cx| s.trust(&address, f, None, cx));
                }
            }
            PaneAction::Connect => {
                let password = self.password_value(&self.fields.pane_password, cx);
                if password.is_some() {
                    self.fields.pane_password.update(cx, |f, cx| f.clear(cx));
                    self.session.update(cx, |s, cx| {
                        let channel = s.wanted_at(&address);
                        s.connect(&address, password, channel, cx)
                    });
                }
            }
        }
        let _ = window;
        cx.notify();
    }

    // ---- Drawing ------------------------------------------------------------------

    fn main(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        if session.viewed().is_none() {
            return self.no_server_pane(cx);
        }
        if session.ended_here().is_some() || (session.here() && session.connected_view().is_none())
        {
            return self.connection_pane(window, cx);
        }
        if !session.here() {
            return self.connect_card(cx);
        }
        if session.shown().is_none() {
            return div()
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .bg(theme::CANVAS)
                .child(EmptyState::new(
                    "volume_up",
                    "No channels yet",
                    "An admin can create the first one.",
                ))
                .into_any_element();
        }
        self.chat.clone().into_any_element()
    }

    /// No bookmark yet: what a voice server is, and connecting to one.
    pub(super) fn no_server_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        empty_pane(
            EmptyState::new(
                "lan",
                "No voice server yet",
                "Connect to a self-hosted voice server by its address to talk, chat and share your screen.",
            ),
            Button::new("vconnect-first", "Connect to a server")
                .primary()
                .icon("add")
                .on_click(cx.listener(|this, _, window, cx| this.open_connect(None, window, cx))),
        )
    }

    /// A saved server not connected to: its tile, how many are online, and
    /// Connect or joining the channel chosen in the sidebar (`.vconnect`).
    fn connect_card(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let name = session.viewed_name();
        let address = session.viewed_address();
        let picture = session.icon_of(&address);
        let wanted = session.wanted_here().map(|c| c.name.clone());
        let checked = session.checked(&address);
        // Nothing while the first answer is awaited, unless it is asked for.
        let online = (checked.is_some() || session.being_checked(&address))
            .then(|| super::browse::check_words(checked))
            .flatten();
        // Only joining a channel takes voice from another server.
        let leaves = wanted.as_ref().and_then(|_| session.leaves_words());
        let (label, icon) = match (&wanted, super::menus::remedy(session, &address)) {
            (Some(channel), _) => (format!("Join {channel}"), "volume_up"),
            (None, Some(super::menus::Remedy::TryAgain)) => ("Try again".to_owned(), "refresh"),
            _ => ("Connect".to_owned(), "link"),
        };
        let again = icon == "refresh";
        let card = div()
            .id("vconnect")
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::sp(16.))
            .w(theme::sp(380.))
            .max_w_full()
            .px(theme::sp(28.))
            .py(theme::sp(32.))
            .border_1()
            .border_t(theme::sp(3.))
            .border_color(theme::CONTROL_BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .text_center()
            .child(ServerFace::new(name.clone(), 56., 24.).icon(picture))
            .child(server_title(&name, &address))
            .when_some(online, |d, (words, colour)| {
                d.child(
                    div()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(colour)
                        .child(words),
                )
            })
            .child(
                Button::new("vconnect-go", label)
                    .primary()
                    .large()
                    .block()
                    .icon(icon)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if again {
                            this.remedy(&address, window, cx);
                        } else {
                            this.connect_here(&address, cx);
                        }
                    })),
            )
            .when_some(leaves, |d, words| {
                d.child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(words),
                )
            });
        // The accent top border: GPUI gives one border colour, so the top is
        // drawn over it.
        let card = div().relative().child(card).child(top_edge(theme::ACCENT));
        empty_pane_card(card.into_any_element(), &name)
    }

    /// The connection pane (`ConnectionPane`).
    fn connection_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ended = self.session.read(cx).ended_here().map(|e| e.why.clone());
        // The one pane that asks for something takes the focus; the others
        // leave it where it was.
        if ended != self.pane_ended {
            if matches!(ended, Some(Ended::Password(_))) {
                window.focus(&self.fields.pane_password.focus_handle(cx), cx);
            }
            self.pane_ended = ended.clone();
        }
        let session = self.session.read(cx);
        let name = session.viewed_name();
        let address = session.viewed_address();
        let icon = session.icon_of(&address);
        let phase = session.phase();
        let Some(view) = model::connection_view(phase.as_ref(), ended.as_ref(), &name, &address)
        else {
            return div().into_any_element();
        };
        let text = model::pane_text(phase.as_ref(), ended.as_ref(), &name);
        let reconnect = match &phase {
            Some(Phase::Reconnecting(r)) if ended.is_none() => Some(r.clone()),
            _ => None,
        };
        let tone = match view.tone {
            Tone::Warn => theme::WARN,
            Tone::Danger => theme::DANGER_TEXT,
            Tone::Idle => theme::TEXT_3,
        };
        let now = session.now();
        let next = session.next_retry();
        let counting = reconnect.as_ref().filter(|r| model::counting(r));
        let seconds = next.map(|at| model::seconds_until(at.saturating_duration_since(now)));
        // The drain ring: what is left of the wait, assuming 1.0.0's waits.
        let (fraction, start) = match view.ring {
            Ring::Full => (1., 0.),
            Ring::Spin => (0.25, 0.),
            Ring::Breathe => (1., 0.),
            Ring::Drain => {
                let wait = reconnect
                    .as_ref()
                    .map(|r| invid_core::reconnect::wait(r.attempt, r.offline))
                    .unwrap_or(Duration::from_secs(1));
                let left = next
                    .map(|at| at.saturating_duration_since(now))
                    .unwrap_or_default();
                let f = (left.as_secs_f32() / wait.as_secs_f32().max(0.001)).clamp(0., 1.);
                (f, 1. - f)
            }
        };
        let status_line = div()
            .flex()
            .flex_col()
            .gap(theme::sp(4.))
            .text_size(theme::TEXT_BODY)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::TEXT)
            .child(div().child(view.status.clone()))
            .when_some(
                reconnect.as_ref().and_then(model::restart_attempt_line),
                |d, line| {
                    d.child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::TEXT_2)
                            .child(line),
                    )
                },
            );
        let ticks = text.ticks.map(|attempt| {
            let spent = attempt > model::RETRY_LIMIT;
            div()
                .flex()
                .gap(theme::sp(3.))
                .mt(theme::sp(4.))
                .w_full()
                .children(model::ticks(attempt).into_iter().map(move |t| {
                    let colour = if spent {
                        style::with_alpha(theme::DANGER_TEXT, 0.55)
                    } else {
                        match t {
                            model::Tick::Used => style::with_alpha(theme::WARN, 0.45),
                            model::Tick::Current => theme::WARN,
                            model::Tick::Ahead => theme::BORDER,
                        }
                    };
                    div()
                        .flex_1()
                        .h(theme::sp(4.))
                        .rounded(theme::sp(2.))
                        .bg(colour)
                }))
        });
        let fingerprint = match &ended {
            Some(Ended::Certificate(f) | Ended::Untrusted(f)) => Some(model::fingerprint(f)),
            _ => None,
        };
        let password = matches!(ended, Some(Ended::Password(_)));
        let action = |a: PaneAction, primary: bool, disabled: bool, cx: &mut Context<Self>| {
            let mut b = Button::new(SharedString::from(format!("vstate-{a:?}")), a.label())
                .icon(a.icon())
                .disabled(disabled)
                .on_click(cx.listener(move |this, _, window, cx| this.pane_action(a, window, cx)));
            if primary {
                b = b.primary();
            } else if matches!(a, PaneAction::Disconnect) {
                b = b.icon_colour(theme::DANGER_TEXT);
            }
            div().flex_grow(1.).flex().child(b.block())
        };
        let trying = reconnect.as_ref().is_some_and(|r| r.trying);
        let empty_password = self.fields.pane_password.read(cx).value().is_empty();
        let card = div()
            .id("vstate")
            .flex()
            .flex_col()
            .items_center()
            .gap(theme::sp(16.))
            .w(theme::sp(380.))
            .max_w_full()
            .px(theme::sp(28.))
            .pt(theme::sp(32.))
            .pb(theme::sp(32.))
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .rounded(theme::RADIUS_PANEL)
            .bg(theme::SURFACE)
            .text_center()
            .role(gpui::Role::Region)
            .aria_label(view.title)
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(theme::sp(72.))
                    .child(style::ring(72., 3., fraction, start, tone))
                    .child(
                        ServerFace::new(name.clone(), 52., 20.)
                            .icon(icon)
                            .radius(theme::RADIUS_PILL),
                    )
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(theme::sp(24.))
                            .rounded_full()
                            .border_2()
                            .border_color(theme::SURFACE)
                            .bg(tone)
                            .child(
                                Icon::new(view.badge)
                                    .fill(true)
                                    .size(theme::sp(14.))
                                    .color(theme::CANVAS),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(theme::sp(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(theme::sp(6.))
                            .child(Icon::new(view.icon).size(theme::sp(16.)).color(tone))
                            .child(
                                crate::ui::Spaced::new(view.title)
                                    .uppercase()
                                    .weight(FontWeight::BOLD)
                                    .size(theme::sp(11.))
                                    .line_height(theme::sp(16.5))
                                    .tracking(0.1)
                                    .color(tone),
                            ),
                    )
                    .child(server_title_inner(&name, &address)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(8.))
                    .w_full()
                    .child(status_line)
                    .when_some(counting, |d, r| {
                        d.child(
                            div()
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_3)
                                .child(model::countdown_text(r.trying, seconds)),
                        )
                    })
                    .children(ticks),
            )
            .when_some(text.reason.clone(), |d, (label, words)| {
                d.child(
                    div()
                        .w_full()
                        .px(theme::sp(12.))
                        .py(theme::sp(8.))
                        .border_l_2()
                        .border_color(tone)
                        .rounded_r(theme::RADIUS_CONTROL)
                        .bg(theme::SUNKEN)
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .text_left()
                        .child(
                            div().mb(theme::sp(2.)).child(
                                crate::ui::Spaced::new(label)
                                    .uppercase()
                                    .weight(FontWeight::SEMIBOLD)
                                    .size(theme::sp(11.))
                                    .tracking(0.06)
                                    .color(theme::TEXT_3),
                            ),
                        )
                        .child(words),
                )
            })
            .when_some(fingerprint, |d, f| d.child(fingerprint_box(f)))
            .when(password, |d| {
                d.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(6.))
                        .text_left()
                        .child(field_label("Server password"))
                        .child(self.fields.pane_password.clone())
                        .child(self.save_box("vpane-save", &address, cx)),
                )
            })
            .child(
                div()
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT_3)
                    .child(text.note.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::sp(8.))
                    .w_full()
                    .when_some(text.secondary, |d, a| d.child(action(a, false, false, cx)))
                    .when_some(text.primary, |d, a| {
                        let disabled = (a == PaneAction::RetryNow && trying)
                            || (a == PaneAction::Connect && empty_password);
                        d.child(action(a, true, disabled, cx))
                    }),
            );
        let card = div().relative().child(card).child(top_edge(tone));
        empty_pane_card(card.into_any_element(), view.title)
    }

    fn dialogs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if let Some(d) = self.connect_dialog(window, cx) {
            out.push(d);
        }
        if let Some(ask) = self.ask.clone() {
            out.push(super::dialogs::render(self, ask, window, cx));
        }
        if let Some((confirm, _)) = self.confirm.clone() {
            out.push(
                ConfirmDialog::new(
                    "vconfirm",
                    confirm,
                    {
                        let this = cx.entity().downgrade();
                        move |_: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| {
                                this.confirm = None;
                                cx.notify();
                            });
                        }
                    },
                    {
                        let this = cx.entity().downgrade();
                        move |window: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |this, cx| this.run_confirm(window, cx));
                        }
                    },
                )
                .into_any_element(),
            );
        }
        // Over the rest: it came from outside.
        out.extend(super::invites::join_dialog(self, cx));
        out
    }

    /// "Save password on this computer", under a server password's field.
    fn save_box(&self, id: &'static str, address: &str, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let on = self.session.read(cx).saves_typed(address);
        div()
            .debug_selector(move || id.into())
            .mt(theme::sp(4.))
            .child(
                Checkbox::new(id, on, "Save password on this computer")
                    .hint(Some("Encrypted, and never synced.".into()))
                    .on_change(move |on, _, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.session.update(cx, |s, cx| s.set_save_typed(on, cx));
                        });
                    }),
            )
    }

    fn connect_dialog(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let flow = self.session.read(cx).flow.clone()?;
        let close = cx.listener(|this, _: &(), _window: &mut Window, cx| {
            this.session.update(cx, |s, cx| s.close_connect(cx));
        });
        let close = Rc::new(move |w: &mut Window, cx: &mut App| close(&(), w, cx));
        let address = self.fields.address.read(cx).value().to_owned();
        let close_btn = {
            let close = close.clone();
            move |id: &'static str, label: &'static str| {
                let close = close.clone();
                Button::new(id, label)
                    .ghost()
                    .on_click(move |_, w, cx| close(w, cx))
            }
        };
        let error = flow
            .error
            .clone()
            .map(|e| crate::ui::Alert::new("error", e).kind(crate::ui::alert::AlertKind::Danger));
        let dialog = match &flow.step {
            Step::ConfirmReset => {
                let text = reset_confirm(&address);
                Dialog::new("vreset", text.title.clone(), {
                    let close = close.clone();
                    move |w, cx| close(w, cx)
                })
                .child(dialog_text(text.body.clone()))
                .footer(
                    Button::new("vreset-back", "Back")
                        .ghost()
                        .disabled(flow.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.update(cx, |s, cx| {
                                if let Some(f) = s.flow.as_mut() {
                                    f.step = Step::Address;
                                }
                                cx.notify();
                            })
                        })),
                )
                .footer(
                    Button::new(
                        "vreset-go",
                        if flow.busy {
                            SharedString::from("Resetting…")
                        } else {
                            text.label.clone()
                        },
                    )
                    .primary()
                    .disabled(flow.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.submit_connect(window, cx))),
                )
            }
            Step::Trust { fingerprint, changed } => {
                let intro = if *changed {
                    " is presenting a different certificate from the one you trusted before. That happens when the server was reinstalled, and also when someone is intercepting the connection. Only continue if the server's owner confirms the new fingerprint."
                } else {
                    " uses its own certificate, so nobody else vouches for it. Ask the server's owner for the fingerprint shown in their web panel and check that it matches. You are asked this once per server."
                };
                Dialog::new(
                    "vtrust",
                    if *changed {
                        "This server's identity changed"
                    } else {
                        "Check this server's identity"
                    },
                    {
                        let close = close.clone();
                        move |w, cx| close(w, cx)
                    },
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme::sp(16.))
                        .child(
                            dialog_text("").child(
                                div()
                                    .child(strong_lead(&address, intro)),
                            ),
                        )
                        .child(fingerprint_box(model::fingerprint(fingerprint)))
                        .children(error),
                )
                .footer(close_btn("vtrust-cancel", "Cancel"))
                .footer(
                    Button::new("vtrust-go", "Trust and connect")
                        .primary()
                        .disabled(flow.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.submit_connect(window, cx))),
                )
            }
            Step::Address => Dialog::new("vconnect-dialog", "Connect to a voice server", {
                let close = close.clone();
                move |w, cx| close(w, cx)
            })
            .autofocus(&self.fields.address.focus_handle(cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(16.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::sp(6.))
                            .child(field_label("Server address"))
                            .child(self.fields.address.clone()),
                    )
                    .when(flow.needs_password, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(theme::sp(6.))
                                .child(field_label("Server password"))
                                .child(self.fields.password.clone())
                                .child(self.save_box(
                                    "vconnect-save",
                                    flow.server.as_deref().unwrap_or_default(),
                                    cx,
                                )),
                        )
                    })
                    .children(error)
                    .when(flow.keys_failed, |d| {
                        d.child(
                            div().flex().child(
                                Button::new("vconnect-reset", "Reset keys for this server")
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.session.update(cx, |s, cx| {
                                            if let Some(f) = s.flow.as_mut() {
                                                f.step = Step::ConfirmReset;
                                            }
                                            cx.notify();
                                        })
                                    })),
                            ),
                        )
                    })
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child("You connect as your Invid account. The server sees your name and picture, never your Invid password or session."),
                    ),
            )
            .footer(close_btn("vconnect-cancel", "Cancel"))
            .footer(
                Button::new(
                    "vconnect-submit",
                    if flow.busy { "Connecting…" } else { "Connect" },
                )
                .primary()
                .disabled(flow.busy)
                .on_click(cx.listener(|this, _, window, cx| this.submit_connect(window, cx))),
            ),
        };
        Some(dialog.into_any_element())
    }
}

pub fn reset_confirm(name: &str) -> Confirm {
    Confirm {
        title: "Reset keys for this server".into(),
        body: format!("This computer gets a new device on {name}, with new keys. Older encrypted messages are readable again only when someone online shares keys with the new device. Your old device for this server is removed when it can be found; otherwise the server removes it after 90 days unseen, or you can remove it in Settings, under Devices.").into(),
        label: "Reset keys".into(),
    }
}

/// A form field's label (`.field label`).
pub fn field_label(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(theme::TEXT_CONTROL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::TEXT_2)
        .child(text.into())
}

/// `.fingerprint`: the certificate's fingerprint in a sunken box.
pub fn fingerprint_box(text: String) -> impl IntoElement {
    div()
        .w_full()
        .px(theme::sp(12.))
        .py(theme::sp(8.))
        .border_1()
        .border_color(theme::BORDER)
        .rounded(theme::RADIUS_CONTROL)
        .bg(theme::SUNKEN)
        .text_size(theme::TEXT_META)
        .line_height(relative(1.5))
        .font(style::mono_font())
        .text_color(theme::TEXT)
        .text_left()
        .child(text)
}

/// A paragraph that starts with a bold name.
pub(super) fn strong_lead(name: &str, rest: &str) -> impl IntoElement {
    let text = format!("{name}{rest}");
    let bold = gpui::HighlightStyle {
        font_weight: Some(FontWeight::BOLD),
        color: Some(theme::colour(theme::TEXT)),
        ..Default::default()
    };
    gpui::StyledText::new(text).with_highlights([(0..name.len(), bold)])
}

/// The card's name and address (`.vconnect__text`, `.vstate__head`).
fn server_title_inner(name: &str, address: &str) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(theme::sp(2.))
        .child(
            crate::ui::Spaced::new(name.to_owned())
                .uppercase()
                .font(theme::display_font())
                .size(theme::sp(24.))
                .line_height(theme::sp(26.4))
                .tracking(0.02),
        )
        .child(
            div()
                .text_size(theme::TEXT_META)
                .font(style::mono_font())
                .text_color(theme::TEXT_3)
                .child(address.to_owned()),
        )
}

fn server_title(name: &str, address: &str) -> impl IntoElement {
    server_title_inner(name, address)
}

use crate::ui::edge::top_edge;

/// `.thread--empty`: the pane centring its content.
fn empty_pane(state: EmptyState, button: Button) -> AnyElement {
    div()
        .flex()
        .flex_1()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme::sp(16.))
        .bg(theme::CANVAS)
        .child(state)
        .child(button)
        .into_any_element()
}

fn empty_pane_card(card: AnyElement, label: impl Into<SharedString>) -> AnyElement {
    div()
        .id("vpane")
        .flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p(theme::sp(24.))
        .bg(theme::CANVAS)
        .role(gpui::Role::Region)
        .aria_label(label.into())
        .child(card)
        .into_any_element()
}

impl Render for VoiceScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The bookmark manager, All servers and Server settings take the
        // sidebar's and main pane's place.
        let content: Vec<AnyElement> = if self.manager.open {
            vec![self.bookmarks_view(window, cx)]
        } else if self.browse.open {
            vec![self.browse_view(window, cx)]
        } else if self.server_settings.is_some() {
            vec![self.server_settings_view(window, cx)]
        } else {
            let sidebar = self.sidebar(window, cx);
            self.keep_info_live(cx);
            let main = self.main(window, cx);
            vec![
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
                    .children(self.account.clone())
                    .into_any_element(),
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(main)
                    .into_any_element(),
            ]
        };
        let dialogs = self.dialogs(window, cx);
        // Above whatever is open, as it's about what was just done there.
        let content: Vec<AnyElement> = match self.token_notice(cx) {
            None => content,
            Some(notice) => vec![
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_w_0()
                    .child(notice)
                    .child(div().flex().flex_1().min_h_0().children(content))
                    .into_any_element(),
            ],
        };
        div()
            .id("voice-screen")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.is_held {
                    return;
                }
                let m = e.keystroke.modifiers;
                if !m.control
                    && !m.alt
                    && !m.platform
                    && e.keystroke.key_char.is_some()
                    && window
                        .context_stack()
                        .iter()
                        .any(|c| c.contains(crate::ui::text_field::CONTEXT))
                {
                    return;
                }
                let actions = this.session.read(cx).hotkeys.key(&e.keystroke);
                // Ctrl+F searches the channel on screen, or All servers.
                if actions.is_empty()
                    && !this.manager.open
                    && this.server_settings.is_none()
                    && e.keystroke.key == "f"
                    && (m.control || m.platform)
                    && !m.alt
                    && !m.shift
                {
                    let took = if this.browse.open {
                        this.focus_browse_search(window, cx);
                        true
                    } else {
                        (this.chat).update(cx, |chat, cx| chat.focus_search(window, cx))
                    };
                    if took {
                        cx.stop_propagation();
                        return;
                    }
                }
                for action in actions {
                    this.session.update(cx, |s, cx| s.hotkey(action, true, cx));
                }
            }))
            .on_key_up(cx.listener(|this, e: &gpui::KeyUpEvent, _, cx| {
                let actions = this.session.read(cx).hotkeys.key_up(&e.keystroke);
                for action in actions {
                    this.session.update(cx, |s, cx| s.hotkey(action, false, cx));
                }
            }))
            // Hotkeys on the middle and side mouse buttons.
            .on_any_mouse_down(cx.listener(|this, e: &gpui::MouseDownEvent, _, cx| {
                let actions = (this.session.read(cx).hotkeys).button(e.button, e.modifiers, true);
                for action in actions {
                    this.session.update(cx, |s, cx| s.hotkey(action, true, cx));
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, e: &gpui::MouseUpEvent, _, cx| {
                let actions = (this.session.read(cx).hotkeys).button(e.button, e.modifiers, false);
                for action in actions {
                    this.session.update(cx, |s, cx| s.hotkey(action, false, cx));
                }
            }))
            .relative()
            .flex()
            .size_full()
            .children(content)
            .children(dialogs)
            .children(self.drag.held(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn ones_own_client_info_leads_to_settings_devices(cx: &mut gpui::TestAppContext) {
        use crate::screens::settings;
        cx.update(crate::ui::init);
        let (screen, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session("voice-client-info-self", cx);
            VoiceScreen::new(session, window, cx)
        });
        let asked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = asked.clone();
        let _holder = cx.update(|_, cx| {
            cx.new(|cx| {
                settings::on_open_at(cx, move |_: &mut (), tab, _| heard.borrow_mut().push(tab))
                    .detach();
            })
        });
        let show = |user: u64, cx: &mut gpui::VisualTestContext| {
            screen.update(cx, |s, cx| {
                s.ask = Some(Ask::Info(user));
                cx.notify();
            });
            cx.run_until_parked();
            cx.debug_bounds("vinfo-devices")
        };
        assert!(show(super::super::fixtures::BEN, cx).is_none());
        let button = show(super::super::fixtures::ANA, cx).expect("Manage devices");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        assert_eq!(*asked.borrow(), ["devices"]);
        assert!(screen.read_with(cx, |s, _| s.ask.is_none()));
    }

    #[gpui::test]
    fn a_servers_dialogs_close_when_another_is_on_screen(cx: &mut gpui::TestAppContext) {
        const FNS: &str = "127.0.0.1:44531";
        const STUDY: &str = "203.0.113.10:4443";
        cx.update(crate::ui::init);
        let (screen, cx) = cx.add_window_view(|window, cx| {
            let session = super::super::fixtures::session("voice-two-servers", cx);
            VoiceScreen::new(session, window, cx)
        });
        let sent = |cx: &mut gpui::VisualTestContext, address: &str| {
            screen.read_with(cx, |s, cx| {
                let live = s.session.read(cx).connection(address).unwrap();
                live.sent.take()
            })
        };
        screen.update_in(cx, |s, window, cx| {
            s.open_ask(Ask::Files("lobby".into()), window, cx);
            s.open_confirm(
                Confirm::delete_message(),
                ConfirmRun::DeleteMessage("lobby".into(), 11),
                cx,
            );
        });
        sent(cx, STUDY);
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| s.view_server(FNS, cx));
        });
        cx.run_until_parked();
        screen.read_with(cx, |s, _| assert!(s.ask.is_none() && s.confirm.is_none()));
        // The list it watched is let go of there, not here.
        assert!(sent(cx, STUDY).contains(&"files"));
        assert!(!sent(cx, FNS).contains(&"files"));
        // A channel's password asked for goes to the server that asked, and
        // brings it on screen.
        screen.update_in(cx, |s, window, cx| {
            let event = SessionEvent::Password {
                server: STUDY.into(),
                channel: "gaming".into(),
                error: None,
            };
            s.session_event(&event, window, cx);
            assert_eq!(s.session.read(cx).viewed_address(), STUDY);
            s.fields
                .channel_password
                .update(cx, |f, cx| f.set_value("hush", cx));
            s.submit_password(cx);
        });
        assert!(sent(cx, STUDY).contains(&"join"));
        assert!(!sent(cx, FNS).contains(&"join"));
    }

    #[test]
    fn only_open_client_info_is_kept_live() {
        assert_eq!(info_poll_target(Some(&Ask::Info(5))), Some(5));
        // Another person's info starts again for them; anything else stops.
        assert_eq!(info_poll_target(Some(&Ask::Info(6))), Some(6));
        assert_eq!(info_poll_target(Some(&Ask::Volume(5))), None);
        assert_eq!(info_poll_target(None), None);
        assert_eq!(
            INFO_TICK * INFO_REFRESH_TICKS as u32,
            Duration::from_secs(2)
        );
    }
}
