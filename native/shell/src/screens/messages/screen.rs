//! Messages mode as one view (`App.tsx` and `Messages.tsx`): the log-in card
//! while signed out, "Loading messages" until the list arrives, then the
//! sidebar beside a conversation, Friends, or New message. It also owns the
//! Settings dialog and the questions asked from the list.
use super::{
    compose::Compose,
    conversations::{Sidebar, SidebarEvent, nothing_open},
    friends::Friends,
    login::Login,
    model::{Account, AccountEvent, LastInput, Messenger, MessengerEvent, View, fail},
    notifications::Notifications,
    spelling::Speller,
    thread::ThreadView,
};
use crate::theme::sp;
use crate::{
    screens::settings::{self, Settings},
    state::{AppState, StateEvent},
    theme,
    titlebar::TitleBar,
    ui::{Busy, ConfirmDialog, Switch, confirm::Confirm},
};
use gpui::{
    AnyView, App, AppContext, Context, Entity, EventEmitter, Global, IntoElement, Render,
    Subscription, Window, div, prelude::*,
};
use invid_core::settings::MessagePrefs;
use std::{io, rc::Rc};

/// What the app asks of the screen's owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenEvent {
    /// Quit Invid Desktop from the account menu.
    Quit,
    /// Signed out: leave voice and forget what was shown.
    SignedOut,
    /// Message settings changed (the tray menu shows Mute).
    Prefs(MessagePrefs),
}

/// Open Invid Desktop at sign-in, where the platform has it (the app sets this).
#[derive(Clone)]
pub struct Autostart {
    pub get: Rc<dyn Fn() -> io::Result<bool>>,
    pub set: Rc<dyn Fn(bool) -> io::Result<()>>,
}
impl Global for Autostart {}

struct Signed {
    messenger: Entity<Messenger>,
    sidebar: Entity<Sidebar>,
    friends: Entity<Friends>,
    thread: Option<Entity<ThreadView>>,
    compose: Option<(View, Entity<Compose>)>,
    _subscriptions: Vec<Subscription>,
}

pub struct MessagesScreen {
    account: Option<Entity<Account>>,
    state: Entity<AppState>,
    titlebar: Option<Entity<TitleBar>>,
    login: Option<Entity<Login>>,
    signed: Option<Signed>,
    speller: Speller,
    settings: Option<Entity<Settings>>,
    leave: Option<(String, bool)>,
    voice: Option<Entity<crate::screens::voice::session::VoiceSession>>,
    confirm_sign_out: bool,
    window: Option<gpui::AnyWindowHandle>,
}

impl EventEmitter<ScreenEvent> for MessagesScreen {}

impl MessagesScreen {
    pub fn new(
        account: Entity<Account>,
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let folder = account.read(cx).profile.folder().to_path_buf();
        cx.subscribe_in(
            &account,
            window,
            |this, account, event, window, cx| match event {
                AccountEvent::SignedIn => {
                    if let Some(messenger) = account.read(cx).messenger.clone() {
                        this.signed_in(messenger, window, cx);
                    }
                }
                AccountEvent::SignedOut => this.signed_out(window, cx),
            },
        )
        .detach();
        cx.observe(&account, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&state, window, |this, _, event, window, cx| {
            if *event == StateEvent::Home
                && let Some(s) = &this.signed
            {
                s.messenger.update(cx, |m, cx| m.go_home(cx));
                let _ = window;
            }
        })
        .detach();
        if cx.try_global::<LastInput>().is_none() {
            super::model::input(cx);
        }
        // Signed in already, while the app ran in the tray.
        let messenger = account.read(cx).messenger.clone();
        let mut this = Self {
            account: Some(account),
            state,
            titlebar: None,
            login: None,
            signed: None,
            speller: Speller::new(Some(folder)),
            settings: None,
            leave: None,
            voice: None,
            confirm_sign_out: false,
            window: Some(window.window_handle()),
        };
        match messenger {
            Some(messenger) => this.signed_in(messenger, window, cx),
            None => this.show_login(window, cx),
        }
        this
    }

    /// A screen with fixture data and no account (the preview).
    pub fn fixture(
        messenger: Entity<Messenger>,
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            account: None,
            state,
            titlebar: None,
            login: None,
            signed: None,
            speller: Speller::new(None),
            settings: None,
            leave: None,
            voice: None,
            confirm_sign_out: false,
            window: None,
        };
        this.attach_messenger(messenger, window, cx);
        this
    }

    /// The preview's log-in card.
    pub fn fixture_login(
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let login = cx.new(|cx| Login::new(None, None, window, cx));
        Self {
            account: None,
            state,
            titlebar: None,
            login: Some(login),
            signed: None,
            speller: Speller::new(None),
            settings: None,
            leave: None,
            voice: None,
            confirm_sign_out: false,
            window: None,
        }
    }

    pub fn login(&self) -> Option<&Entity<Login>> {
        self.login.as_ref()
    }

    pub fn messenger(&self) -> Option<&Entity<Messenger>> {
        self.signed.as_ref().map(|s| &s.messenger)
    }

    pub fn sidebar(&self) -> Option<&Entity<Sidebar>> {
        self.signed.as_ref().map(|s| &s.sidebar)
    }

    pub fn thread(&self) -> Option<&Entity<ThreadView>> {
        self.signed.as_ref().and_then(|s| s.thread.as_ref())
    }

    pub fn compose(&self) -> Option<&Entity<Compose>> {
        self.signed
            .as_ref()
            .and_then(|s| s.compose.as_ref().map(|(_, c)| c))
    }

    pub fn friends(&self) -> Option<&Entity<Friends>> {
        self.signed.as_ref().map(|s| &s.friends)
    }

    pub fn speller(&self) -> Speller {
        self.speller.clone()
    }

    /// Gives the title bar the notifications panel once signed in.
    pub fn attach(&mut self, titlebar: Entity<TitleBar>, cx: &mut Context<Self>) {
        self.titlebar = Some(titlebar);
        self.give_notifications(cx);
    }

    pub fn attach_voice(
        &mut self,
        voice: Entity<crate::screens::voice::session::VoiceSession>,
        cx: &mut Context<Self>,
    ) {
        use crate::screens::voice::session::SessionEvent;
        // Settings would cover the dialog of an invite link that was opened.
        cx.subscribe(&voice, |this, _, event, cx| {
            if *event == SessionEvent::LinkOpened && this.settings.take().is_some() {
                cx.notify();
            }
        })
        .detach();
        self.voice = Some(voice);
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.confirm_sign_out = false;
        if let Some(voice) = &self.voice {
            voice.update(cx, |voice, cx| {
                if voice.live.is_some() {
                    voice.disconnect(cx);
                }
            });
        }
        if let Some(account) = &self.account {
            account.update(cx, |account, cx| account.sign_out(cx));
        }
        cx.notify();
    }

    fn give_notifications(&mut self, cx: &mut Context<Self>) {
        if let (Some(bar), Some(s)) = (&self.titlebar, &self.signed) {
            let messenger = s.messenger.clone();
            let view: AnyView = cx.new(|cx| Notifications::new(messenger, cx)).into();
            bar.update(cx, |b, cx| b.set_notifications(view, cx));
        }
    }

    fn show_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let notice = self
            .account
            .as_ref()
            .and_then(|a| a.read(cx).notice.clone());
        let account = self.account.clone();
        self.login = Some(cx.new(|cx| Login::new(account, notice, window, cx)));
    }

    /// Shows the inbox the account opened, in this window.
    fn signed_in(
        &mut self,
        messenger: Entity<Messenger>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.window {
            let active = window.is_window_active();
            messenger.update(cx, |m, cx| {
                m.set_window(handle);
                m.set_reading(active, cx);
            });
        }
        self.attach_messenger(messenger, window, cx);
        self.login = None;
        self.give_notifications(cx);
        cx.notify();
    }

    fn attach_messenger(
        &mut self,
        messenger: Entity<Messenger>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sidebar = cx.new(|cx| Sidebar::new(messenger.clone(), window, cx));
        let friends = cx.new(|cx| Friends::new(messenger.clone(), cx));
        let mut subscriptions = vec![
            cx.subscribe_in(
                &messenger,
                window,
                |this, _, event, window, cx| match event {
                    MessengerEvent::Opened(id) => this.open(id.clone(), window, cx),
                    MessengerEvent::Home => cx.notify(),
                    // The open conversation fetches itself.
                    MessengerEvent::Changed(_) => {}
                    // The account goes back to the log-in card.
                    MessengerEvent::SignedOut => {}
                },
            ),
            cx.observe_in(&messenger, window, |this, messenger, window, cx| {
                this.sync_view(&messenger, window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
                SidebarEvent::Leave(id) => {
                    this.leave = Some((id.clone(), false));
                    cx.notify();
                }
                SidebarEvent::Settings => this.open_settings("messages", window, cx),
                SidebarEvent::SignOut => {
                    if this
                        .voice
                        .as_ref()
                        .is_some_and(|v| v.read(cx).live.is_some())
                    {
                        this.confirm_sign_out = true;
                        this.state
                            .update(cx, |s, cx| s.set_mode(crate::state::Mode::Messages, cx));
                        cx.notify();
                    } else {
                        this.sign_out(cx);
                    }
                }
                SidebarEvent::Quit => cx.emit(ScreenEvent::Quit),
            }),
        ];
        // The window in front marks open conversations read.
        let reading = messenger.downgrade();
        subscriptions.push(cx.observe_window_activation(window, move |_, window, cx| {
            let active = window.is_window_active();
            let _ = reading.update(cx, |m, cx| m.set_reading(active, cx));
        }));
        register_messages_tab(messenger.clone(), cx);
        self.signed = Some(Signed {
            messenger,
            sidebar,
            friends,
            thread: None,
            compose: None,
            _subscriptions: subscriptions,
        });
    }

    fn signed_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.signed = None;
        self.settings = None;
        self.leave = None;
        // The tab stays for the Link previews switch.
        crate::link_previews::register_tab(cx);
        self.state.update(cx, |s, cx| {
            s.signed_in = false;
            s.messages_unread = 0;
            s.notifications_unread = 0;
            s.notifications_open = false;
            s.set_mode(crate::state::Mode::Messages, cx);
        });
        self.show_login(window, cx);
        cx.emit(ScreenEvent::SignedOut);
        cx.notify();
    }

    pub fn open(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.signed else {
            return;
        };
        if s.thread.as_ref().is_some_and(|t| t.read(cx).id == id) {
            return;
        }
        let messenger = s.messenger.clone();
        let speller = self.speller.clone();
        let thread = cx.new(|cx| ThreadView::new(id, messenger, speller, window, cx));
        let focus = thread.read(cx).composer_focus(cx);
        window.focus(&focus, cx);
        s.thread = Some(thread);
        cx.notify();
    }

    /// Show the page the messenger asks for, making Compose when it changes.
    pub fn sync_view(
        &mut self,
        messenger: &Entity<Messenger>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = &mut self.signed else {
            return;
        };
        let m = messenger.read(cx);
        let view = m.view.clone();
        if m.active.is_none() {
            s.thread = None;
        }
        match &view {
            View::Compose { to, add_to } => {
                if s.compose.as_ref().is_none_or(|(v, _)| *v != view) {
                    let (to, add_to) = (to.clone(), add_to.clone());
                    let messenger = messenger.clone();
                    let compose = cx.new(|cx| Compose::new(messenger, to, add_to, window, cx));
                    s.compose = Some((view, compose));
                }
            }
            _ => s.compose = None,
        }
    }

    /// Settings, while open (voice mode shows them too).
    pub fn settings_dialog(&self) -> Option<Entity<Settings>> {
        self.settings.clone()
    }

    pub fn open_settings(
        &mut self,
        tab: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let me = cx.weak_entity();
        self.settings = Some(cx.new(|cx| {
            Settings::new(
                tab,
                move |_, cx| {
                    let _ = me.update(cx, |s, cx| {
                        s.settings = None;
                        cx.notify();
                    });
                },
                cx,
            )
        }));
        let _ = window;
        cx.notify();
    }

    /// Ask before leaving a group (the list's menu; the preview).
    pub fn ask_leave(&mut self, id: &str, cx: &mut Context<Self>) {
        self.leave = Some((id.to_owned(), false));
        cx.notify();
    }

    fn confirm_leave(&mut self, cx: &mut Context<Self>) {
        let (Some((id, _)), Some(s)) = (self.leave.clone(), &self.signed) else {
            return;
        };
        self.leave = Some((id.clone(), true));
        let task = s.messenger.update(cx, |m, cx| m.leave(id, cx));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                s.leave = None;
                if let Err(e) = result {
                    fail("Couldn't leave the conversation", e, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

/// Settings' Messages tab (`MessageSettings`).
fn register_messages_tab(messenger: Entity<Messenger>, cx: &mut App) {
    let panel: settings::Panel = Rc::new(move |_, cx| {
        let prefs = messenger.read(cx).prefs;
        let set = |m: &Entity<Messenger>, change: fn(&mut MessagePrefs, bool)| {
            let m = m.clone();
            move |on: bool, _: &mut Window, cx: &mut App| {
                m.update(cx, |m, cx| {
                    let mut prefs = m.prefs;
                    change(&mut prefs, on);
                    m.set_prefs(prefs, cx);
                })
            }
        };
        let mut groups = vec![
            settings::group(
                "Notifications",
                [
                    Switch::new("pref-muted", prefs.muted, "Mute all notifications")
                        .on_change(set(&messenger, |p, on| p.muted = on))
                        .into_any_element(),
                ],
            ),
            settings::group(
                "Sounds",
                [
                    Switch::new("pref-sound", prefs.sound, "Message sounds")
                        .on_change(set(&messenger, |p, on| p.sound = on))
                        .into_any_element(),
                    Switch::new(
                        "pref-sound-focused",
                        prefs.sound_focused,
                        "Play while Invid Desktop is in front",
                    )
                    .on_change(set(&messenger, |p, on| p.sound_focused = on))
                    .into_any_element(),
                ],
            ),
            settings::group(
                "Typing",
                [
                    Switch::new("pref-spellcheck", prefs.spellcheck, "Check spelling")
                        .on_change(set(&messenger, |p, on| p.spellcheck = on))
                        .into_any_element(),
                ],
            ),
            crate::link_previews::group(cx),
        ];
        if let Some(auto) = cx.try_global::<Autostart>().cloned() {
            let on = (auto.get)().unwrap_or(false);
            groups.push(settings::group(
                "Desktop",
                [
                    Switch::new("pref-desktop", prefs.desktop, "Desktop notifications")
                        .on_change(set(&messenger, |p, on| p.desktop = on))
                        .into_any_element(),
                    Switch::new("pref-flash", prefs.flash, "Flash the taskbar button")
                        .on_change(set(&messenger, |p, on| p.flash = on))
                        .into_any_element(),
                    Switch::new(
                        "pref-autostart",
                        on,
                        "Open Invid Desktop when I sign in to my computer",
                    )
                    .on_change(move |on, window, cx| {
                        if let Err(error) = (auto.set)(on) {
                            crate::ui::toast::show(
                                crate::ui::Toast::danger(
                                    "Couldn't change the start-up setting",
                                    crate::debug::io_error(
                                        cx,
                                        "Something went wrong. Try again.",
                                        "Autostart::set",
                                        &error,
                                    ),
                                ),
                                cx,
                            );
                        }
                        window.refresh();
                    })
                    .into_any_element(),
                ],
            ));
        }
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(sp(24.))
            .children(groups)
            .into_any_element()
    });
    settings::register("messages", panel, cx);
}

impl Render for MessagesScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.settings.clone();
        let sign_out = self.confirm_sign_out.then(|| {
            let (close, run) = (cx.weak_entity(), cx.weak_entity());
            ConfirmDialog::new(
                "sign-out-confirm",
                Confirm {
                    title: "Sign out?".into(),
                    body: "Signing out will also disconnect you from this voice server.".into(),
                    label: "Sign out".into(),
                },
                move |_, cx| {
                    let _ = close.update(cx, |s, cx| {
                        s.confirm_sign_out = false;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = run.update(cx, |s, cx| s.sign_out(cx));
                },
            )
        });
        let leave = self.leave.clone().map(|(_, busy)| {
            let (close, run) = (cx.weak_entity(), cx.weak_entity());
            ConfirmDialog::new(
                "leave-confirm",
                Confirm {
                    title: "Leave this conversation?".into(),
                    body: "You will stop receiving messages from this group.".into(),
                    label: "Leave".into(),
                },
                move |_, cx| {
                    let _ = close.update(cx, |s, cx| {
                        s.leave = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = run.update(cx, |s, cx| s.confirm_leave(cx));
                },
            )
            .busy(busy)
        });
        let root = div()
            .id("messages-screen")
            .flex()
            .flex_1()
            .size_full()
            .min_h_0()
            .bg(theme::CANVAS);
        if let Some(login) = &self.login {
            return root.child(login.clone()).into_any_element();
        }
        let restoring = self.account.as_ref().is_some_and(|a| a.read(cx).restoring);
        let Some(s) = &self.signed else {
            return root
                .items_center()
                .justify_center()
                .when(restoring, |d| d.child(Busy::new("Loading messages")))
                .into_any_element();
        };
        let m = s.messenger.read(cx);
        if !m.ready {
            return root
                .flex_col()
                .items_center()
                .justify_center()
                .gap(sp(24.))
                .child(Busy::new("Loading messages"))
                .into_any_element();
        }
        let main: AnyView = match (&m.view, &s.compose, &s.thread) {
            (View::Friends, ..) => s.friends.clone().into(),
            (View::Compose { .. }, Some((_, compose)), _) => compose.clone().into(),
            (_, _, Some(thread)) => thread.clone().into(),
            _ => {
                let _ = window;
                return root
                    .child(s.sidebar.clone())
                    .child(nothing_open())
                    .children(settings)
                    .children(leave)
                    .children(sign_out)
                    .into_any_element();
            }
        };
        root.child(s.sidebar.clone())
            .child(main)
            .children(settings)
            .children(leave)
            .children(sign_out)
            .into_any_element()
    }
}

/// Focus for Ctrl+1: the open conversation's message box, else the search.
pub fn focus_messages(screen: &Entity<MessagesScreen>, window: &mut Window, cx: &mut App) {
    let s = screen.read(cx);
    if let Some(thread) = s.thread() {
        let handle = thread.read(cx).composer_focus(cx);
        window.focus(&handle, cx);
    } else if let Some(sidebar) = s.sidebar() {
        let handle = sidebar.read(cx).search_focus(cx);
        window.focus(&handle, cx);
    } else if let Some(login) = s.login() {
        let handle = login.read(cx).username_focus(cx);
        window.focus(&handle, cx);
    }
}
