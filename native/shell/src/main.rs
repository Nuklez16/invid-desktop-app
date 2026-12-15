//! 1.1.0 development shell. Fresh setup must be requested explicitly.
#![forbid(unsafe_code)]
mod alerts;
mod away;
mod channels;
mod focus;
mod identity;
mod inbox;
mod integration;
mod members;
mod prompt_input;
mod ptt;
mod settings;
mod sounds;
mod spelling;
mod stage;
mod startup;
mod text;
mod tray;
mod update;
use crate::focus::KeyboardButton as _;
use gpui::{App, Context, Window, div, prelude::*, rgb, uniform_list};
use invid_core::{
    discovery::{Discovery, Failure},
    migration::NativeProfile,
    session::{Member, Remote},
    sidebar::Row,
    voice::{Command, Voice},
};
use invid_shell::prompt;
use prompt::{Prompt, Step};
use std::{env, io, path::Path, process::ExitCode};

struct ServerList {
    identity: identity::Identity,
    away: away::Away,
    display: settings::DisplayPreferences,
    spelling: spelling::Spelling,
    alerts: alerts::Alerts,
    ptt: ptt::Binding,
    recording: bool,
    /// Saves where the window is; dropped with the view.
    prompt: Option<Prompt>,
    account_busy: bool,
    remember: bool,
    focus: gpui::FocusHandle,
    focus_page: FocusPage,
    scroll: gpui::UniformListScrollHandle,
    selected: Option<usize>,
    names: Vec<String>,
    channels: std::sync::Arc<Vec<Row>>,
    channel_menu: Option<channels::Channel>,
    members: std::sync::Arc<Vec<Member>>,
    /// Channels with the people in each voice channel beneath it.
    lines: Vec<Line>,
    voice: Voice,
    remote: Option<Remote>,
    connected: bool,
    unconfigured: bool,
    discovery: std::sync::Arc<Discovery>,
    pending: Option<gpui::Task<()>>,
    status: String,
    generation: u64,
    /// Whether saved servers sync with the account; None before it is chosen.
    sync: Option<bool>,
    /// The open settings panel, which replaces the main list.
    settings: Option<settings::Settings>,
    installed: bool,
    updates: Option<invid_update::Package>,
    manual_update: update::Manual,
    profile: std::sync::Arc<NativeProfile>,
    /// The open text channel and what the core shows of it.
    text: Option<text::Panel>,
    text_view: invid_core::text::TextView,
    /// The member chosen in the online list, its actions, and pokes.
    people: members::State,
    /// Screen sharing: the picker and the share shown.
    stage: stage::Stage,
    /// Direct messages and friends from Invid.au, shown instead of the list.
    inbox: inbox::State,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum FocusPage {
    #[default]
    Servers,
    ServerEditor,
    Inbox,
    InboxEditor,
    Settings,
    Prompt(std::mem::Discriminant<Step>, bool),
    Busy,
}

enum Line {
    Heading(String, String),
    /// A voice channel: its ID, label and whether a click may join it.
    Voice(String, String, bool),
    /// A text channel: its ID, name and label.
    Text(String, String, String),
    Person(String),
}

/// What the status line says about voice. Encryption is claimed only once
/// every member has confirmed the same group.
fn voice_status(voice: &Voice) -> String {
    let state = if voice.joining {
        "Joining voice…"
    } else if voice.channel.is_none() {
        "Connected · no voice channel joined"
    } else if !voice.secured {
        "Securing voice…"
    } else if voice.deafened {
        "Voice secured · end-to-end encrypted · deafened"
    } else if voice.server_muted {
        "Voice secured · end-to-end encrypted · muted by the server"
    } else if voice.muted {
        "Voice secured · end-to-end encrypted · muted"
    } else if voice.talking {
        "Voice secured · end-to-end encrypted · speaking"
    } else {
        "Voice secured · end-to-end encrypted"
    };
    let state = if voice.away != invid_core::away::Status::Here {
        format!("Away · {state}")
    } else {
        state.to_owned()
    };
    match &voice.notice {
        Some(notice) => format!("{state} · {notice}"),
        None => state,
    }
}

fn lines(channels: &[Row], members: &[Member], voice: &Voice) -> Vec<Line> {
    let mut lines = Vec::new();
    for row in channels {
        match row {
            Row::Category { id, name, .. } => lines.push(Line::Heading(id.clone(), name.clone())),
            Row::Text {
                id, name, can_send, ..
            } => lines.push(Line::Text(
                id.clone(),
                name.clone(),
                format!("# {name}{}", if *can_send { "" } else { " · read only" }),
            )),
            Row::Voice {
                id,
                name,
                can_connect,
                ..
            } => {
                let joined = voice.channel.as_deref() == Some(id);
                lines.push(Line::Voice(
                    id.clone(),
                    format!(
                        "Voice · {name}{}",
                        match (joined, *can_connect) {
                            (true, _) => " · joined",
                            (false, true) => "",
                            (false, false) => " · restricted",
                        }
                    ),
                    *can_connect && !joined,
                ));
                for member in members
                    .iter()
                    .filter(|m| m.channel_id.as_deref() == Some(id))
                {
                    let mut parts = vec![member.username.as_str()];
                    if joined && voice.speaking.contains(&member.id) {
                        parts.push("speaking");
                    }
                    if member.server_muted {
                        parts.push("server muted");
                    } else if member.muted {
                        parts.push("muted");
                    }
                    if member.deafened {
                        parts.push("deafened");
                    }
                    lines.push(Line::Person(parts.join(" · ")));
                }
            }
        }
    }
    lines
}

impl ServerList {
    fn say(&mut self, command: Command, cx: &mut Context<Self>) {
        if let Some(remote) = self.remote.as_ref().filter(|_| self.connected) {
            remote.voice(command);
            cx.notify();
        }
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        if self.prompt.is_none() && !self.account_busy {
            self.settings = Some(self.settings_panel(cx));
            cx.notify();
        }
    }

    /// Choose a voice profile. A live voice session saves and applies it
    /// itself (`Command::Profile`); otherwise it is saved here for the next.
    fn choose_profile(
        &mut self,
        profile: invid_core::audio_profile::Profile,
        cx: &mut Context<Self>,
    ) {
        if self.remote.is_some() && self.connected {
            self.say(Command::Profile(profile), cx);
        } else if self.profile.save_voice_profile(profile).is_err() {
            self.status = "Cannot save the audio profile".into();
        }
        if let Some(s) = &mut self.settings {
            s.current = profile;
            s.row = invid_core::audio_profile::Profile::ALL
                .iter()
                .position(|p| *p == profile)
                .unwrap_or(s.row);
        }
        cx.notify();
    }

    fn key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.account_busy {
            return;
        }
        self.identity.input();
        self.away.input();
        let key = &event.keystroke;
        let composing = self.settings.is_none() && self.editor().is_some_and(Prompt::composing);
        if focus::key_down(event, &self.focus, composing, window, cx) {
            if let Some(settings) = &self.settings {
                settings.reveal_focused_row(window);
            }
            return;
        }
        if !self.focus.is_focused(window)
            && ((!key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform)
                || (key.modifiers.control && matches!(key.key.as_str(), "a" | "v")))
        {
            // GPUI delivers Enter and Space to the focused control. The
            // panel's typing and list shortcuts resume when it regains focus.
            return;
        }
        if self.channel_menu.take().is_some() {
            cx.notify();
            if event.keystroke.key == "escape" {
                return;
            }
        }
        if self.identity.menu {
            self.identity.menu = false;
            cx.notify();
            if event.keystroke.key == "escape" {
                return;
            }
        }
        if self.settings_key(event, cx) {
            return;
        }
        if let Some(p) = &mut self.prompt {
            if p.composing() {
                return;
            }
            match key.key.as_str() {
                "escape" => {
                    self.prompt = None;
                    self.remember = false;
                    self.status = "Cancelled".into();
                }
                "enter" if !event.is_held => self.submit(cx),
                "backspace" => p.backspace(),
                "a" if key.modifiers.control => p.select_all(),
                "v" if key.modifiers.control => {
                    if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        p.edit(None, &value, false, None);
                    }
                }
                "r" if key.modifiers.control && matches!(p.step, Step::Password(_)) => {
                    self.remember = !self.remember
                }
                _ => return,
            }
            cx.notify();
            return;
        }
        if self.inbox_key(event, cx) {
            return;
        }
        if self.connected && (self.member_key(event, cx) || self.text_key(event, cx)) {
            return;
        }
        if key.modifiers.control && !event.is_held && self.connected {
            let voice = &self.voice;
            let command = match key.key.as_str() {
                "m" => Some(Command::State {
                    muted: !voice.muted,
                    deafened: false,
                }),
                "d" => Some(Command::State {
                    muted: voice.muted || !voice.deafened,
                    deafened: !voice.deafened,
                }),
                "h" => Some(Command::Leave),
                _ => None,
            };
            if let Some(command) = command {
                self.say(command, cx);
                return;
            }
        }
        if key.modifiers.control && !event.is_held && self.pending.is_none() {
            match key.key.as_str() {
                "l" => {
                    self.prompt = Some(Prompt::new(Step::Username));
                    cx.notify();
                    return;
                }
                "o" => {
                    self.prompt = Some(Prompt::new(Step::Logout));
                    cx.notify();
                    return;
                }
                "y" => {
                    self.sync_servers(Some(self.sync != Some(true)), cx);
                    return;
                }
                "n" => {
                    self.prompt = Some(Prompt::new(Step::Address));
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        let Some(last) = self.names.len().checked_sub(1) else {
            return;
        };

        if key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
            && key.key == "enter"
            && !event.is_held
        {
            self.register(cx);
            return;
        }
        if key.modifiers.control || key.modifiers.alt || key.modifiers.platform {
            return;
        }
        let index = match key.key.as_str() {
            "up" => self.selected.map_or(last, |i| i.saturating_sub(1)),
            "down" => self.selected.map_or(0, |i| (i + 1).min(last)),
            "tab" if key.modifiers.shift => self
                .selected
                .map_or(last, |i| i.checked_sub(1).unwrap_or(last)),
            "tab" => self.selected.map_or(0, |i| (i + 1) % self.names.len()),
            "home" => 0,
            "end" => last,
            "enter" | "space" if !event.is_held => {
                if let Some(index) = self.selected {
                    self.check(index, cx);
                }
                return;
            }
            "escape" if self.pending.is_some() => {
                self.stop(cx);
                return;
            }
            "delete" if !event.is_held => {
                if let Some(index) = self.selected {
                    self.prompt = Some(Prompt::new(Step::Remove(index)));
                    cx.notify();
                }
                return;
            }
            _ => return,
        };
        if self.selected != Some(index) {
            self.generation += 1;
            self.channel_menu = None;
            self.channels = Default::default();
            self.members = Default::default();
            self.connected = false;
            self.pending.take();
            self.text = None;
            self.status = "Press Enter to check this server".into();
        }
        self.selected = Some(index);
        self.scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.pending.take();
        self.alerts.sounds.end("disconnected", self.alerts.quiet);
        self.alerts.reset(cx);
        self.text_view = Default::default();
        self.generation += 1;
        self.channel_menu = None;
        self.channels = Default::default();
        self.members = Default::default();
        self.lines.clear();
        self.voice = Voice::default();
        self.text = None;
        self.people.reset();
        self.remote = None;
        self.status = if self.connected {
            "Disconnected"
        } else {
            "Request cancelled"
        }
        .into();
        self.connected = false;
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        use invid_core::{
            account::{Error, Login},
            discovery::AccountRequest,
        };
        let Some(p) = self.prompt.take() else { return };
        if p.composing()
            || (p.value.is_empty() && !p.confirms() && !matches!(p.step, Step::Name(_)))
        {
            self.prompt = Some(p);
            return;
        }
        if matches!(p.step, Step::Address | Step::Name(_)) {
            self.add_step(p, cx);
            return;
        }
        let (step, value) = p.into_parts();
        let request = match step {
            Step::Username => {
                self.prompt = Some(Prompt::new(Step::Password(value.to_string())));
                cx.notify();
                return;
            }
            Step::Server(index) => {
                if self.selected == Some(index) {
                    self.start(Some(value), cx);
                }
                return;
            }
            Step::Trust {
                index, fingerprint, ..
            } => {
                self.trust(index, fingerprint, cx);
                return;
            }
            Step::Remove(index) => {
                self.remove(index, cx);
                return;
            }
            Step::Address | Step::Name(_) => return,
            Step::Password(name) => AccountRequest::Login(name, value, self.remember),
            Step::Code(c) => AccountRequest::Verify(c, value, self.remember),
            Step::Logout => AccountRequest::Logout,
            Step::Inbox | Step::Message | Step::Ask(_) => return,
        };
        self.account_busy = true;
        let job = self.discovery.account(request);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                view.account_busy = false;
                view.status = match result {
                    Ok(Some(Login::TwoFactor(c))) => {
                        view.prompt = Some(Prompt::new(Step::Code(c)));
                        "Verification required".into()
                    }
                    Ok(Some(Login::SignedIn(u))) => {
                        let msg = format!("Signed in as {}", u.username);
                        view.signed_in(u, cx);
                        msg
                    }
                    Ok(None) => {
                        view.signed_out(cx);
                        "Signed out".into()
                    }
                    Err(Error::AlreadySignedIn) => {
                        "Already signed in · sign out to switch accounts".into()
                    }
                    Err(Error::Refused) => "Sign-in refused".into(),
                    Err(Error::Storage) => "Cannot access the protected account".into(),
                    Err(_) => "Account request failed".into(),
                };
                if view.prompt.is_none() {
                    view.remember = false;
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    /// Bring the saved servers in line with the account's other devices,
    /// first recording a new choice. Skipped while connected or busy: a
    /// session addresses its server by position in the list.
    fn sync_servers(&mut self, choice: Option<bool>, cx: &mut Context<Self>) {
        use invid_core::bookmarks_sync::SyncError;
        if self.pending.is_some() || self.prompt.is_some() || self.account_busy {
            return;
        }
        if choice.is_none() && self.sync != Some(true) {
            return;
        }
        let job = self.discovery.sync(choice);
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                if let Some(on) = choice
                    && !matches!(result, Err(SyncError::Storage | SyncError::SignedOut))
                {
                    view.sync = Some(on);
                    view.status = if on {
                        "Saved servers sync with your account · names and addresses only"
                    } else {
                        "Saved servers stay on this computer"
                    }
                    .into();
                }
                match result {
                    Ok(true) if view.pending.is_none() => {
                        view.names = view.discovery.names();
                        view.selected = None;
                        view.status = "Saved servers updated from your account".into();
                    }
                    Err(SyncError::Conflict) => {
                        view.status =
                            "A saved server changed here and on another device · remove it on one"
                                .into();
                    }
                    Err(SyncError::SignedOut) if choice.is_some() => {
                        view.status = "Sign in to sync saved servers".into();
                    }
                    Err(SyncError::Storage) if choice.is_some() => {
                        view.status = "Cannot save to the protected profile".into();
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Save the certificate just confirmed, then connect with it.
    fn trust(&mut self, index: usize, fingerprint: [u8; 32], cx: &mut Context<Self>) {
        if self.selected != Some(index) {
            return;
        }
        self.pending.take();
        self.generation += 1;
        let generation = self.generation;
        let job = self.discovery.trust(index, fingerprint);
        self.status = "Checking the certificate you confirmed…".into();
        self.pending = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                if generation != view.generation {
                    return;
                }
                view.pending.take();
                match result {
                    Ok(_) => {
                        view.names = view.discovery.names();
                        view.start(None, cx);
                    }
                    Err(failure) => {
                        view.status = match failure {
                            Failure::Changed(_) | Failure::Untrusted(_) => {
                                "The server presented another certificate · not saved"
                            }
                            Failure::Identity(_) => {
                                "Another saved server has this identity · not saved"
                            }
                            Failure::Busy => "Disconnect before changing a saved server",
                            Failure::Storage => "Cannot save to the protected profile",
                            _ => "Unable to reach this server · not saved",
                        }
                        .into();
                        cx.notify();
                    }
                }
            });
        }));
        cx.notify();
    }

    /// Remove a saved server, leaving it first when connected.
    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        self.pending.take();
        self.generation += 1;
        self.channel_menu = None;
        self.channels = Default::default();
        self.members = Default::default();
        self.connected = false;
        let generation = self.generation;
        let discovery = self.discovery.clone();
        self.status = "Removing…".into();
        let timer = cx.background_executor().clone();
        self.pending = Some(cx.spawn(async move |this, cx| {
            // A session being left gives up its place within moments.
            let mut result = discovery.remove(index).await;
            for _ in 0..30 {
                if result != Err(Failure::Busy) {
                    break;
                }
                timer.timer(std::time::Duration::from_millis(100)).await;
                result = discovery.remove(index).await;
            }
            let _ = this.update(cx, |view, cx| {
                if generation != view.generation {
                    return;
                }
                view.pending.take();
                view.status = match result {
                    Ok(()) => {
                        view.names = view.discovery.names();
                        view.selected = None;
                        "Removed from saved servers"
                    }
                    Err(Failure::Busy) => "Disconnect before removing this server",
                    Err(Failure::Storage) => "Cannot save to the protected profile",
                    Err(_) => "Unable to remove this server",
                }
                .into();
                // The removal reaches the account's other devices.
                view.sync_servers(None, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn register(&mut self, cx: &mut Context<Self>) {
        self.start(None, cx);
    }
    fn start(&mut self, password: Option<zeroize::Zeroizing<String>>, cx: &mut Context<Self>) {
        use invid_core::{
            account,
            session::{Error, Update},
        };
        let Some(index) = self.selected else { return };
        if self.pending.is_some() {
            self.stop(cx);
            return;
        }
        self.generation += 1;
        let generation = self.generation;
        let mut feed = self.discovery.connect(index, password);
        self.remote = Some(feed.remote());
        self.status = "Signing in and registering this device…".into();
        self.pending = Some(cx.spawn(async move |this, cx| {
            loop {
                let update = feed.next().await;
                let connected = matches!(
                    update,
                    Some(Update::Ready(_) | Update::Synchronising | Update::Reconnecting(_))
                );
                let ready = matches!(update, Some(Update::Ready(_)));
                let lost = matches!(update, Some(Update::Reconnecting(_)));
                let kicked = matches!(update, Some(Update::Ended(Error::Kicked(_))));
                let retrying = match update {
                    Some(Update::Reconnecting(attempt)) => {
                        format!("Connection lost · reconnecting (attempt {attempt} of 15)")
                    }
                    _ => String::new(),
                };
                let mut channels = Default::default();
                let mut members = Default::default();
                let mut voice = Voice::default();
                let mut text = invid_core::text::TextView::default();
                let mut board = Box::<invid_core::moderation::Board>::default();
                let prompt_password = matches!(
                    update,
                    Some(Update::Ended(
                        Error::PasswordRequired | Error::WrongPassword
                    ))
                );
                let trust = match update {
                    Some(Update::Ended(Error::Discovery(Failure::Untrusted(f)))) => {
                        Some((f, false))
                    }
                    Some(Update::Ended(Error::Discovery(Failure::Changed(f)))) => Some((f, true)),
                    _ => None,
                };
                let status = match update {
                    Some(Update::Ready(rows)) => {
                        channels = rows.channels;
                        members = rows.members;
                        voice = rows.voice;
                        text = *rows.text;
                        board = rows.board;
                        ""
                    }
                    Some(Update::Synchronising) => "Updating channel access…",
                    Some(Update::Reconnecting(_)) => "",
                    Some(Update::Ended(Error::Account(account::Error::Expired))) => {
                        "Sign in required · no active account"
                    }
                    Some(Update::Ended(Error::Account(account::Error::Storage))) => {
                        "Cannot open the protected account"
                    }
                    Some(Update::Ended(Error::Account(_))) => "Unable to obtain a voice pass",
                    Some(Update::Ended(Error::Credential)) => {
                        "Unable to open this account’s device"
                    }
                    Some(Update::Ended(Error::PasswordRequired)) => "Server password required",
                    Some(Update::Ended(Error::Discovery(_) | Error::Identity)) => {
                        "Unable to verify this server"
                    }
                    Some(Update::Ended(Error::Full)) => "Server full",
                    Some(Update::Ended(Error::Banned(_))) => "Access denied",
                    Some(Update::Ended(Error::SlowDown)) => "Too many attempts · try again later",
                    Some(Update::Ended(Error::Timeout)) => "Connection timed out",
                    Some(Update::Ended(Error::Kicked(_))) => "You were removed from the server",
                    Some(Update::Ended(Error::Replaced)) => {
                        "This device connected from another window"
                    }
                    Some(Update::Ended(Error::Closing(_))) => "The server is restarting",
                    _ => "Disconnected",
                };
                let current = this.update(cx, |view, cx| {
                    if generation != view.generation {
                        return false;
                    }
                    if !connected {
                        view.pending.take();
                    }
                    if prompt_password {
                        view.prompt = Some(Prompt::new(Step::Server(index)));
                    }
                    if let Some((fingerprint, changed)) = trust {
                        view.prompt = Some(Prompt::new(Step::Trust {
                            index,
                            fingerprint,
                            changed,
                        }));
                    }
                    if ready {
                        view.voice_feedback(&voice, &members, &board);
                    } else if lost || !connected {
                        view.alerts.sounds.end(
                            if kicked {
                                "kicked"
                            } else if lost {
                                "connection_lost"
                            } else {
                                "disconnected"
                            },
                            view.alerts.quiet,
                        );
                    }
                    view.connected = connected;
                    view.lines = lines(&channels, &members, &voice);
                    view.people.sync(board);
                    view.status = if !retrying.is_empty() {
                        retrying
                    } else if status.is_empty() {
                        voice_status(&voice)
                    } else {
                        status.into()
                    };
                    if let Some(result) = view.people.result() {
                        view.status = format!("{} · {result}", view.status);
                    }
                    if !connected {
                        view.remote = None;
                        view.text = None;
                        view.people.reset();
                    }
                    let visible = view
                        .text
                        .as_ref()
                        .filter(|_| {
                            !view.inbox.open && view.settings.is_none() && view.prompt.is_none()
                        })
                        .map(|p| p.channel.as_str());
                    if connected {
                        if !std::sync::Arc::ptr_eq(&text.badges, &view.text_view.badges) {
                            view.alerts.channels(&text, visible, cx);
                        }
                    } else {
                        view.alerts.reset(cx);
                    }
                    view.text_view = text;
                    if !std::sync::Arc::ptr_eq(&view.channels, &channels) {
                        view.channel_menu = None;
                    }
                    view.channels = channels;
                    view.members = members;
                    if voice.talking {
                        view.away.input();
                    }
                    view.voice = voice;
                    cx.notify();
                    connected
                });
                if !matches!(current, Ok(true)) {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn check(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.connected && self.selected == Some(index) {
            return;
        }
        self.selected = Some(index);
        self.pending.take();
        self.generation += 1;
        self.channel_menu = None;
        self.channels = Default::default();
        self.members = Default::default();
        self.connected = false;
        let generation = self.generation;
        let check = self.discovery.check(index);
        let name = self.names[index].clone();
        self.status = format!("Checking {name}…");
        self.pending = Some(cx.spawn(async move |this, cx| {
            let outcome = check.await;
            let trust = match outcome {
                Err(Failure::Untrusted(f)) => Some((f, false)),
                Err(Failure::Changed(f)) => Some((f, true)),
                _ => None,
            };
            let result = match outcome {
                Ok(info) => format!(
                    "{}/{} online · {}",
                    info.online,
                    info.max_users,
                    if info.password_required {
                        "Password required"
                    } else {
                        "No password required"
                    }
                ),
                Err(Failure::Untrusted(_)) => "Certificate is untrusted".into(),
                Err(Failure::Changed(_)) => "Certificate changed".into(),
                Err(Failure::Identity(_)) => {
                    "Server identity mismatch · remove it with Delete to add it again".into()
                }
                Err(Failure::Busy) => "Busy".into(),
                Err(Failure::Storage) => "Cannot open the protected profile".into(),
                Err(Failure::Timeout) => "Check timed out".into(),
                Err(Failure::Protocol) => "Unsupported server protocol".into(),
                Err(Failure::InvalidResponse) => "Invalid server response".into(),
                Err(Failure::InvalidBookmark) => "Invalid bookmark".into(),
                Err(Failure::Transport) => "Secure connection failed".into(),
            };
            let _ = this.update(cx, |view, cx| {
                if generation == view.generation {
                    view.pending.take();
                    view.status = format!("{result} · {name}");
                    if let Some((fingerprint, changed)) = trust {
                        view.prompt = Some(Prompt::new(Step::Trust {
                            index,
                            fingerprint,
                            changed,
                        }));
                    }
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

impl Render for ServerList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.display.apply_scale(window);
        let unread = self.inbox.unread();
        tray::set_unread(cx, unread);
        let title = if unread == 0 {
            "Invid".to_string()
        } else {
            format!("({unread}) Invid")
        };
        if window.window_title() != title {
            window.set_window_title(&title);
        }
        self.inbox
            .reading(self.alerts.focused && self.settings.is_none() && self.prompt.is_none());
        let page = if self.account_busy {
            FocusPage::Busy
        } else if self.settings.is_some() {
            FocusPage::Settings
        } else if let Some(prompt) = &self.prompt {
            FocusPage::Prompt(std::mem::discriminant(&prompt.step), prompt.error.is_some())
        } else if self.inbox.open {
            if self.inbox.editor().is_some() {
                FocusPage::InboxEditor
            } else {
                FocusPage::Inbox
            }
        } else if self.editor().is_some() {
            FocusPage::ServerEditor
        } else {
            FocusPage::Servers
        };
        if self.focus_page != page {
            self.focus_page = page;
            window.focus(&self.focus, cx);
        }
        let base = div()
            .id("main-panel")
            .role(gpui::Role::Group)
            .track_focus(&self.focus)
            .tab_group()
            .on_mouse_move(cx.listener(|v, _, _, _| v.identity.input()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|v, _, window, cx| {
                    v.identity.input();
                    v.away.input();
                    window.focus(&v.focus, cx);
                }),
            )
            .on_scroll(cx.listener(|v, _, _, _| v.identity.input()))
            .capture_key_down(cx.listener(|v, event, window, cx| {
                if !v.account_busy && v.ptt_key(event, cx) {
                    v.identity.input();
                    v.away.input();
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_key_down(cx.listener(Self::key_down))
            .on_key_up(cx.listener(|v, _, _, _| v.key_released()))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0b0b0c))
            .text_color(rgb(0xf4f4f5))
            .p_4()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(div().text_xl().child("Invid"))
                    .when(
                        !matches!(
                            page,
                            FocusPage::Busy | FocusPage::Prompt(..) | FocusPage::Settings
                        ),
                        |header| {
                            header
                                .child(self.inbox_button(cx))
                                .child(self.alerts_button(cx))
                                .child(self.account_button(cx))
                                .child(
                                    div()
                                        .id("settings")
                                        .text_sm()
                                        .cursor_pointer()
                                        .keyboard_button()
                                        .aria_label("Settings")
                                        .on_click(cx.listener(|v, _, _, cx| v.open_settings(cx)))
                                        .child("Settings"),
                                )
                        },
                    ),
            );
        let base = base.when(self.identity.menu, |b| b.child(self.account_menu(cx)));
        if self.account_busy {
            return base.child("Contacting Invid.au…");
        }
        if let Some(s) = &mut self.settings {
            s.prepare_row_focus(cx);
        }
        if let Some(s) = &self.settings {
            return base.child(settings::view(self, s, cx));
        }
        if let Some(p) = &self.prompt {
            let handle = cx.entity();
            let focus = self.focus.clone();
            let label = p.label();
            let mut form = base.child(label.clone());
            if let Step::Name(address) = &p.step {
                form = form.child(address.clone());
            }
            if let Some(error) = p.error {
                form = form.child(div().text_color(rgb(0xff8a8a)).child(error));
            }
            if let Step::Server(i) = p.step {
                form = form
                    .child(self.discovery.address(i).unwrap_or_default())
                    .child(
                        "Use this server’s own password. Never enter your Invid.au password here.",
                    );
            }
            let mut go = "Continue · Enter";
            let mut removable = None;
            match p.step {
                Step::Trust {
                    index,
                    fingerprint,
                    changed,
                } => {
                    go = "Trust and connect · Enter";
                    removable = Some(index);
                    let hex: Vec<String> = fingerprint.iter().map(|b| format!("{b:02X}")).collect();
                    form = form
                        .child(self.discovery.address(index).unwrap_or_default())
                        .child(if changed {
                            "It presents a different certificate from the one you trusted. That happens when the server was reinstalled, and also when someone is intercepting the connection. Only continue if its owner confirms this fingerprint. A reinstalled server is joined as a new one."
                        } else {
                            "It uses its own certificate, so nobody else vouches for it. Ask its owner for the fingerprint in their web panel and check that it matches."
                        })
                        .child(
                            div()
                                .text_sm()
                                .p_2()
                                .bg(rgb(0x1a1a1e))
                                .child(format!("{}\n{}", hex[..16].join(":"), hex[16..].join(":"))),
                        );
                }
                Step::Remove(index) => {
                    go = "Remove · Enter";
                    form = form
                        .child(format!(
                            "{} · {}",
                            self.names.get(index).cloned().unwrap_or_default(),
                            self.discovery.address(index).unwrap_or_default()
                        ))
                        .child(if self.connected && self.selected == Some(index) {
                            "You are connected to it, so you will be disconnected first. This computer’s keys for it are kept. Add it again later by connecting to its address."
                        } else {
                            "This computer’s keys for it are kept. Add it again later by connecting to its address."
                        });
                }
                _ => {}
            }
            if !p.confirms() {
                let protected =
                    matches!(p.step, Step::Password(_) | Step::Server(_) | Step::Code(_));
                let display = p.display();
                form = form.child(
                    div()
                        .id("prompt-input")
                        .role(if protected {
                            gpui::Role::PasswordInput
                        } else {
                            gpui::Role::TextInput
                        })
                        .aria_label(label)
                        .aria_active_descendant()
                        .when(!protected, |field| field.aria_value(display.clone()))
                        .relative()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .border_2()
                        .border_color(rgb(0x9bbafa))
                        .p_2()
                        .child(format!("{display}│"))
                        .child(
                            gpui::canvas(
                                |_, _, _| (),
                                move |bounds, _, w, cx| {
                                    w.handle_input(
                                        &focus,
                                        gpui::ElementInputHandler::new(bounds, handle),
                                        cx,
                                    );
                                },
                            )
                            .absolute()
                            .inset_0(),
                        ),
                );
            }
            if matches!(p.step, Step::Password(_)) {
                form = form.child(
                    div()
                        .id("remember")
                        .cursor_pointer()
                        .keyboard_button()
                        .aria_label("Remember me")
                        .aria_toggled(if self.remember {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.remember = !view.remember;
                            cx.notify();
                        }))
                        .child(if self.remember {
                            "☑ Remember me · Ctrl+R"
                        } else {
                            "☐ Remember me · Ctrl+R"
                        }),
                );
            }
            return form
                .child(
                    div()
                        .id("submit")
                        .cursor_pointer()
                        .p_2()
                        .bg(rgb(0x303036))
                        .keyboard_button()
                        .aria_label(go)
                        .on_click(cx.listener(|view, _, _, cx| view.submit(cx)))
                        .child(go),
                )
                .when_some(removable, |form, index| {
                    form.child(
                        div()
                            .id("remove-untrusted")
                            .cursor_pointer()
                            .p_2()
                            .keyboard_button()
                            .aria_label("Remove this saved server")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.prompt = Some(Prompt::new(Step::Remove(index)));
                                cx.notify();
                            }))
                            .child("Remove this saved server"),
                    )
                })
                .child(
                    div()
                        .id("cancel")
                        .cursor_pointer()
                        .p_2()
                        .keyboard_button()
                        .aria_label("Cancel")
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.prompt = None;
                            view.remember = false;
                            cx.notify();
                        }))
                        .child("Cancel · Esc"),
                );
        }
        if self.inbox.open {
            return base.child(self.inbox_panel(cx));
        }
        let text = self.connected.then(|| self.text_panel(cx)).flatten();
        let people = self.connected.then(|| self.member_panel(cx)).flatten();
        let share = self.connected.then(|| self.share_bar(cx));
        let stage = self.stage_view(window, cx);
        let management = self.connected.then(|| self.channel_management(cx));
        base.child(
            div()
                .text_sm()
                .text_color(rgb(0xc3c3cb))
                .child(format!("Saved servers ({})", self.names.len())),
        )
        .when(!self.names.is_empty() || !self.status.is_empty(), |view| {
            view.child(div().text_sm().overflow_hidden().whitespace_nowrap().child(
                if self.voice.audio.activation == invid_core::audio_profile::Activation::Ptt {
                    format!(
                        "{} · Push to talk · {}",
                        self.status,
                        if self.ptt.status.is_empty() {
                            "Choose a key in Settings"
                        } else {
                            &self.ptt.status
                        }
                    )
                } else {
                    self.status.clone()
                },
            ))
        })
        .when(self.names.is_empty(), |view| {
            view.child(if self.unconfigured {
                "Welcome to Invid · add a server to get started"
            } else {
                "No saved servers"
            })
        })
        .child(
            uniform_list(
                "saved-servers",
                self.names.len(),
                cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|index| {
                            div()
                                .id(index)
                                .w_full()
                                .cursor_pointer()
                                .border_2()
                                .border_color(rgb(if view.selected == Some(index) {
                                    0xf4f4f5
                                } else {
                                    0x1a1a1e
                                }))
                                .hover(|style| style.bg(rgb(0x303036)))
                                .keyboard_button()
                                .aria_label(view.names[index].clone())
                                .on_click(cx.listener(move |view, _, _, cx| view.check(index, cx)))
                                .px_3()
                                .h_10()
                                .flex()
                                .items_center()
                                .bg(rgb(0x1a1a1e))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(view.names[index].clone())
                        })
                        .collect()
                }),
            )
            .track_scroll(&self.scroll)
            .flex_1(),
        )
        .when_some(management, |p, m| p.child(m))
        .when(!self.channels.is_empty(), |view| {
            view.child(div().text_sm().text_color(rgb(0xc3c3cb)).child("Channels"))
                .when(self.channel_menu.is_some(), |p| {
                    p.child(self.channel_actions(cx))
                })
                .child(
                    uniform_list(
                        "channel-snapshot",
                        self.lines.len(),
                        cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|index| {
                                    let id = match &view.lines[index] {
                                        Line::Heading(id, _) => gpui::ElementId::from((
                                            gpui::ElementId::from("category"),
                                            id.clone(),
                                        )),
                                        Line::Text(id, ..) | Line::Voice(id, ..) => {
                                            gpui::ElementId::from((
                                                gpui::ElementId::from("channel"),
                                                id.clone(),
                                            ))
                                        }
                                        Line::Person(_) => ("channel-member", index).into(),
                                    };
                                    let row = div()
                                        .id(id)
                                        .h_8()
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .whitespace_nowrap();
                                    match &view.lines[index] {
                                        Line::Heading(id, name) => view
                                            .category_row(row, id, cx)
                                            .aria_label(name.clone())
                                            .bg(rgb(0x24242a))
                                            .child(name.clone()),
                                        Line::Text(id, name, label) => {
                                            let row = view.channel_row(row, id, cx);
                                            let label = view.badge_label(id, label);
                                            let (id, name) = (id.clone(), name.clone());
                                            row.cursor_pointer()
                                                .keyboard_button()
                                                .aria_label(label.clone())
                                                .on_click(cx.listener(move |view, _, _, cx| {
                                                    view.open_text(id.clone(), name.clone(), cx)
                                                }))
                                                .child(label)
                                        }
                                        Line::Person(label) => row
                                            .pl_8()
                                            .text_color(rgb(0xc3c3cb))
                                            .child(label.clone()),
                                        Line::Voice(id, label, joinable) => {
                                            let row = view.channel_row(row, id, cx);
                                            let label = view.badge_label(id, label);
                                            let id = id.clone();
                                            row.aria_label(label.clone())
                                                .when(*joinable, |row| {
                                                    row.cursor_pointer().keyboard_button().on_click(
                                                        cx.listener(move |view, _, _, cx| {
                                                            view.say(Command::Join(id.clone()), cx)
                                                        }),
                                                    )
                                                })
                                                .child(label)
                                        }
                                    }
                                })
                                .collect()
                        }),
                    )
                    .flex_1(),
                )
        })
        .when(
            self.connected && (self.voice.channel.is_some() || self.voice.joining),
            |view| {
                let voice = self.voice.clone();
                let (muted, deafened, profile) = (voice.muted, voice.deafened, voice.profile);
                view.child(
                    div()
                        .flex()
                        .gap_3()
                        .text_sm()
                        .child(
                            div()
                                .id("mute")
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label(if muted { "Unmute" } else { "Mute" })
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.say(
                                        Command::State {
                                            muted: !muted,
                                            deafened: false,
                                        },
                                        cx,
                                    )
                                }))
                                .child(if muted {
                                    "☑ Muted · Ctrl+M"
                                } else {
                                    "☐ Mute · Ctrl+M"
                                }),
                        )
                        .child(
                            div()
                                .id("deafen")
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label(if deafened { "Undeafen" } else { "Deafen" })
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.say(
                                        Command::State {
                                            muted: muted || !deafened,
                                            deafened: !deafened,
                                        },
                                        cx,
                                    )
                                }))
                                .child(if deafened {
                                    "☑ Deafened · Ctrl+D"
                                } else {
                                    "☐ Deafen · Ctrl+D"
                                }),
                        )
                        .child(
                            // A shortcut into Settings, where the profile is chosen.
                            div()
                                .id("audio-profile")
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label(format!("Audio: {}", profile.label()))
                                .on_click(cx.listener(|v, _, _, cx| v.open_settings(cx)))
                                .child(format!("Audio: {} ▸", profile.label())),
                        )
                        .child(
                            div()
                                .id("leave")
                                .cursor_pointer()
                                .keyboard_button()
                                .aria_label("Leave voice")
                                .on_click(cx.listener(|v, _, _, cx| v.say(Command::Leave, cx)))
                                .child("Leave voice · Ctrl+H"),
                        ),
                )
                .when_some(share, |view, share| view.child(share))
            },
        )
        .when_some(stage, |view, stage| view.child(stage))
        .when_some(text, |view, text| view.child(text))
        .when_some(people, |view, people| view.child(people))
        .when(!self.members.is_empty(), |view| {
            view.child(div().text_sm().text_color(rgb(0xc3c3cb)).child(format!(
                "Online ({}) · click, or Page Up/Down then Enter, for actions",
                self.members.len()
            )))
            .child(
                uniform_list(
                    "members",
                    self.members.len(),
                    cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                        range
                            .map(|index| {
                                let member = &view.members[index];
                                let id = member.id;
                                let chosen = view.people.who == Some(id);
                                let mut parts = vec![member.username.as_str()];
                                if member.admin {
                                    parts.push("Admin");
                                }
                                if member.away {
                                    parts.push("Away");
                                }
                                if member.server_muted {
                                    parts.push("Server muted");
                                } else if member.muted {
                                    parts.push("Muted");
                                }
                                if member.deafened {
                                    parts.push("Deafened");
                                }
                                let label = parts.join(" · ");
                                div()
                                    .id(("member", id))
                                    .h_8()
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .cursor_pointer()
                                    .border_2()
                                    .border_color(rgb(if chosen { 0xf4f4f5 } else { 0x0b0b0c }))
                                    .keyboard_button()
                                    .aria_label(label.clone())
                                    .on_click(
                                        cx.listener(move |view, _, _, cx| view.pick_member(id, cx)),
                                    )
                                    .child(label)
                            })
                            .collect()
                    }),
                )
                .flex_1(),
            )
        })
        .when(self.selected.is_some(), |view| {
            view.child(div().text_sm().text_color(rgb(0xc3c3cb)).child(
                "Uses your saved sign-in. Click a voice channel to join. Chat is unavailable.",
            ))
            .child(
                div()
                    .id("register")
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0x303036))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x44444c)))
                    .keyboard_button()
                    .aria_label(if self.connected {
                        "Disconnect"
                    } else if self.pending.is_none() {
                        "Connect"
                    } else {
                        "Cancel connection"
                    })
                    .on_click(cx.listener(|view, _, _, cx| view.register(cx)))
                    .child(if self.connected {
                        "Disconnect · Esc"
                    } else if self.pending.is_none() {
                        "Connect · Ctrl+Enter"
                    } else {
                        "Cancel · Esc"
                    }),
            )
            // Offered in every state: a server that cannot be joined can still be removed.
            .child(
                div()
                    .id("remove")
                    .text_sm()
                    .cursor_pointer()
                    .keyboard_button()
                    .aria_label("Remove server")
                    .on_click(cx.listener(|v, _, _, cx| {
                        if let Some(index) = v.selected {
                            v.prompt = Some(Prompt::new(Step::Remove(index)));
                            cx.notify();
                        }
                    }))
                    .child("Remove server · Del"),
            )
        })
        .when(self.pending.is_none(), |view| {
            view.child(
                div()
                    .flex()
                    .gap_3()
                    .text_sm()
                    .flex_wrap()
                    .when(!self.identity.menu, |row| {
                        row.child(self.identity.auth_button(cx))
                    })
                    .child(
                        div()
                            .id("add-server")
                            .cursor_pointer()
                            .keyboard_button()
                            .aria_label("Add server")
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.prompt = Some(Prompt::new(Step::Address));
                                cx.notify();
                            }))
                            .child("Add server · Ctrl+N"),
                    )
                    .child(
                        div()
                            .id("sync")
                            .cursor_pointer()
                            .keyboard_button()
                            .aria_label("Sync servers")
                            .aria_toggled(if self.sync == Some(true) {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.sync_servers(Some(v.sync != Some(true)), cx);
                            }))
                            .child(if self.sync == Some(true) {
                                "☑ Sync servers · Ctrl+Y"
                            } else {
                                "☐ Sync servers · Ctrl+Y"
                            }),
                    ),
            )
        })
    }
}

fn main() -> ExitCode {
    if let Err(error) = update::acknowledge_restart() {
        eprintln!("Invid could not acknowledge the AppImage restart: {error}");
        return ExitCode::FAILURE;
    }
    let args: Vec<_> = env::args_os().skip(1).collect();
    // Resolve and unlock the profile before opening a window. Never use an
    // import error as a signal to create a replacement account.
    let hidden = args.len() == 1 && args[0] == integration::HIDDEN;
    let recovering = args.len() == 1 && args[0] == update::RECOVER;
    let (result, custom_root) = match args.as_slice() {
        [] => (NativeProfile::open_installed(), None),
        [_] if hidden || recovering => (NativeProfile::open_installed(), None),
        [flag] if flag == "--first-install" => (NativeProfile::first_install(), None),
        [dir] if Path::new(dir).is_absolute() => {
            let dir = Path::new(dir);
            (NativeProfile::open(dir), Some(dir))
        }
        _ => {
            eprintln!(
                "Usage: invid-shell [--hidden | --first-install | <absolute profile directory>]"
            );
            return ExitCode::from(2);
        }
    };
    let fresh = result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        && args.is_empty()
        && NativeProfile::can_offer_setup();
    let profile = match result {
        Ok(profile) => Some(profile),
        Err(e) => {
            if e.kind() == io::ErrorKind::WouldBlock
                && (hidden
                    || custom_root
                        .map(Path::to_path_buf)
                        .or_else(integration::installed_root)
                        .is_some_and(|root| integration::activate_running(&root).is_ok()))
            {
                return ExitCode::SUCCESS;
            }
            if !fresh {
                eprintln!(
                    "{}",
                    if e.kind() == io::ErrorKind::WouldBlock {
                        "Another instance is using this profile."
                    } else if e.kind() == io::ErrorKind::AlreadyExists {
                        "Existing data detected. Reopen the native profile or upgrade through 1.0.0."
                    } else {
                        "Cannot open the protected profile. Check the 1.0.0 handoff and unlock the original keyring."
                    }
                );
            }
            if !args.is_empty() && !recovering {
                return ExitCode::FAILURE;
            }
            None
        }
    };
    let installed = custom_root.is_none();
    let updates = update::Gate::new(installed, recovering);
    let gate = updates.clone();
    let worker = startup::Worker::default();
    let slot = worker.clone();
    gpui_platform::application()
        .with_assets(invid_shell::assets::Assets)
        .run(move |cx: &mut App| {
            cx.set_app_identity(integration::APP_ID, "Invid");
            invid_shell::ui::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            if let Some(profile) = profile {
                gate.begin(profile, installed, hidden, None, slot, cx);
            } else {
                startup::show(slot, fresh, gate, cx);
            }
        });
    if let Some(worker) = worker.take() {
        worker.offline();
        worker.shutdown();
        ExitCode::SUCCESS
    } else if let Some(restart) = updates.finish() {
        match restart {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Invid could not restart after updating: {error}");
                ExitCode::FAILURE
            }
        }
    } else {
        ExitCode::FAILURE
    }
}

fn launch(
    profile: NativeProfile,
    installed: bool,
    hidden: bool,
    setup: Option<gpui::AnyWindowHandle>,
    slot: startup::Worker,
    updates: Option<invid_update::Package>,
    cx: &mut App,
) {
    let profile = std::sync::Arc::new(profile);
    let Ok(discovery) = profile.discovery() else {
        eprintln!("Unable to start the network worker.");
        cx.quit();
        return;
    };
    let worker = std::sync::Arc::new(discovery);
    *slot.borrow_mut() = Some(worker.clone());
    let discovery = worker.clone();
    let unconfigured = profile.is_unconfigured();
    let display = settings::DisplayPreferences::load(profile.folder());
    cx.set_reduce_motion(display.reduce_motion());
    let profile_for_view = profile.clone();
    let (voice_profile, voice_discovery) = (profile.clone(), worker.clone());

    let root = profile.folder().to_path_buf();
    // Window placement is kept beside the profile.
    let state_dir = Some(profile.folder().to_path_buf()).filter(|dir| dir.is_dir());
    let names = profile.server_names();
    let initial_status = if names.is_empty() {
        String::new()
    } else {
        "Select a server to check its status".into()
    };
    let open = move |cx: &mut App| {
        let window_bounds = invid_shell::window_state::initial_bounds(state_dir.as_deref(), cx);
        let window = cx.open_window(
            invid_shell::root::window_options(window_bounds, Some(integration::APP_ID.into())),
            move |window, cx| {
                if let Some(setup) = setup {
                    cx.defer(move |cx| {
                        let _ = setup.update(cx, |_, window, _| window.remove_window());
                    });
                }
                window.set_window_title("Invid");
                alerts::listen(window, cx);
                let tracker = invid_shell::window_state::Tracker::new(window, cx, state_dir);
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                let list = cx.new(|cx| {
                    // The choice is read from the protected profile, then
                    // the list is kept in step about once a minute.
                    let choice = discovery.sync_choice();
                    let timer = cx.background_executor().clone();
                    cx.spawn(async move |this, cx| {
                        let choice = choice.await;
                        if this
                            .update(cx, |view: &mut ServerList, _| view.sync = choice)
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            if this
                                .update(cx, |view, cx| view.sync_servers(None, cx))
                                .is_err()
                            {
                                return;
                            }
                            timer.timer(std::time::Duration::from_secs(60)).await;
                        }
                    })
                    .detach();
                    cx.on_focus_lost(window, |view: &mut ServerList, window, cx| {
                        window.focus(&view.focus, cx);
                    })
                    .detach();
                    cx.observe_window_activation(window, |v: &mut ServerList, w, _| {
                        v.alerts.focused = w.is_window_active();
                        v.inbox.reading(
                            v.alerts.focused && v.settings.is_none() && v.prompt.is_none(),
                        );
                        if !w.is_window_active() {
                            v.focus_lost();
                        }
                    })
                    .detach();
                    ServerList::watch_devices(cx);
                    ServerList::watch_away(cx);
                    let entity = cx.entity();
                    cx.defer(move |cx| {
                        entity.update(cx, |v: &mut ServerList, cx| {
                            v.restore_identity(cx);
                            v.bind(&v.profile.audio_prefs(), cx)
                        })
                    });
                    ServerList {
                        identity: Default::default(),
                        display,
                        away: away::Away::new(profile_for_view.away_preferences()),
                        spelling: spelling::Spelling::new(profile_for_view.folder().to_path_buf()),
                        alerts: alerts::Alerts::new(window, &profile_for_view),
                        ptt: Default::default(),
                        recording: false,
                        prompt: None,
                        account_busy: false,
                        remember: false,
                        focus,
                        focus_page: FocusPage::default(),
                        scroll: gpui::UniformListScrollHandle::new(),
                        selected: None,
                        names,
                        channels: Default::default(),
                        channel_menu: None,
                        members: Default::default(),
                        lines: Vec::new(),
                        voice: Voice::default(),
                        remote: None,
                        connected: false,
                        unconfigured,
                        discovery,
                        generation: 0,
                        pending: None,
                        status: initial_status,
                        sync: None,
                        settings: None,
                        installed,
                        updates,
                        manual_update: Default::default(),
                        profile: profile_for_view,
                        text: None,
                        text_view: Default::default(),
                        people: Default::default(),
                        stage: Default::default(),
                        inbox: Default::default(),
                    }
                });
                let state = cx.new(|_| invid_shell::state::AppState::default());
                // Voice mode is its own screen (`screens::voice`).
                let voice = invid_shell::screens::voice::start(
                    voice_profile.clone(),
                    voice_discovery.clone(),
                    &state,
                    window,
                    cx,
                );
                cx.new(|cx| {
                    let mut root =
                        invid_shell::root::Root::new(state, list.into(), Some(tracker), cx);
                    root.set_voice(voice.into(), cx);
                    root
                })
            },
        );
        cx.activate(true);
        window
    };
    let muted = alerts::load_quiet(&root).unwrap_or_else(|| profile.mute_notifications());
    integration::open_on_launch(cx, root.clone(), hidden, muted, open, move |window, app| {
        if let Some(handle) = window {
            let _ = handle.update(app, |root, _, cx| {
                if let Ok(list) = root.messages().clone().downcast::<ServerList>() {
                    list.update(cx, |view, cx| view.toggle_alerts(cx));
                }
            });
        } else {
            let muted = !tray::notifications_muted(app);
            if alerts::save_quiet(&root, muted).is_ok() {
                tray::set_notifications_muted(app, muted);
            } else {
                eprintln!("Could not save the notification preference.");
            }
        }
    });
}
