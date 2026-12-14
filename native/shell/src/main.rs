//! 1.1.0 development shell. Fresh setup must be requested explicitly.
#![forbid(unsafe_code)]
mod prompt;
use gpui::{
    App, Bounds, Context, Window, WindowBounds, WindowOptions, div, prelude::*, px, rgb, size,
    uniform_list,
};
use invid_core::{
    discovery::{Discovery, Failure},
    migration::NativeProfile,
    sidebar::Row,
};
use prompt::{Prompt, Step};
use std::{env, io, path::Path, process::ExitCode};

struct ServerList {
    prompt: Option<Prompt>,
    account_busy: bool,
    remember: bool,
    focus: gpui::FocusHandle,
    scroll: gpui::UniformListScrollHandle,
    selected: Option<usize>,
    names: Vec<String>,
    channels: std::sync::Arc<Vec<Row>>,
    members: std::sync::Arc<Vec<invid_core::session::Member>>,
    connected: bool,
    unconfigured: bool,
    discovery: std::sync::Arc<Discovery>,
    pending: Option<gpui::Task<()>>,
    status: String,
    generation: u64,
    /// Whether saved servers sync with the account; None before it is chosen.
    sync: Option<bool>,
}

impl ServerList {
    fn key_down(&mut self, event: &gpui::KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.account_busy {
            return;
        }
        let key = &event.keystroke;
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
            self.channels = Default::default();
            self.members = Default::default();
            self.connected = false;
            self.pending.take();
            self.status = "Press Enter to check this server".into();
        }
        self.selected = Some(index);
        self.scroll
            .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.pending.take();
        self.generation += 1;
        self.channels = Default::default();
        self.members = Default::default();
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
        if p.composing() || (p.value.is_empty() && !p.confirms()) {
            self.prompt = Some(p);
            return;
        }
        let request = match p.step {
            Step::Username => {
                self.prompt = Some(Prompt::new(Step::Password(p.value.to_string())));
                cx.notify();
                return;
            }
            Step::Server(index) => {
                if self.selected == Some(index) {
                    self.start(Some(p.value), cx);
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
            Step::Password(name) => AccountRequest::Login(name, p.value, self.remember),
            Step::Code(c) => AccountRequest::Verify(c, p.value, self.remember),
            Step::Logout => AccountRequest::Logout,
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
                    Ok(Some(Login::SignedIn(u))) => format!("Signed in as {}", u.username),
                    Ok(None) => "Signed out".into(),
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
        self.status = "Signing in and registering this device…".into();
        self.pending = Some(cx.spawn(async move |this, cx| {
            loop {
                let update = feed.next().await;
                let connected = matches!(update, Some(Update::Ready(_) | Update::Synchronising));
                let mut channels = Default::default();
                let mut members = Default::default();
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
                        "Connected · no voice channel joined"
                    }
                    Some(Update::Synchronising) => "Updating channel access…",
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
                    Some(Update::Ended(Error::Banned)) => "Access denied",
                    Some(Update::Ended(Error::SlowDown)) => "Too many attempts · try again later",
                    Some(Update::Ended(Error::Timeout)) => "Connection timed out",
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
                    view.connected = connected;
                    view.channels = channels;
                    view.members = members;
                    view.status = status.into();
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let base = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0b0b0c))
            .text_color(rgb(0xf4f4f5))
            .p_4()
            .gap_3()
            .child(div().text_xl().child("Invid"));
        if self.account_busy {
            return base.child("Contacting Invid.au…");
        }
        if let Some(p) = &self.prompt {
            let handle = cx.entity();
            let focus = self.focus.clone();
            let mut form = base.child(p.label());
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
                form = form.child(
                    div()
                        .relative()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .border_2()
                        .border_color(rgb(0x9bbafa))
                        .p_2()
                        .child(format!("{}│", p.display()))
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
                        .on_click(cx.listener(|view, _, _, cx| view.submit(cx)))
                        .child(go),
                )
                .when_some(removable, |form, index| {
                    form.child(
                        div()
                            .id("remove-untrusted")
                            .cursor_pointer()
                            .p_2()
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
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.prompt = None;
                            view.remember = false;
                            cx.notify();
                        }))
                        .child("Cancel · Esc"),
                );
        }
        base.child(
            div()
                .text_sm()
                .text_color(rgb(0xc3c3cb))
                .child(format!("Saved servers ({})", self.names.len())),
        )
        .when(!self.names.is_empty() || !self.status.is_empty(), |view| {
            view.child(
                div()
                    .text_sm()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(self.status.clone()),
            )
        })
        .when(self.names.is_empty(), |view| {
            view.child(if self.unconfigured {
                "Welcome to Invid"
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
        .when(!self.channels.is_empty(), |view| {
            view.child(div().text_sm().text_color(rgb(0xc3c3cb)).child("Channels"))
                .child(
                    uniform_list(
                        "channel-snapshot",
                        self.channels.len(),
                        cx.processor(|view, range: std::ops::Range<usize>, _, _| {
                            range
                                .map(|index| {
                                    let (heading, label) = match &view.channels[index] {
                                        Row::Category(name) => (true, name.clone()),
                                        Row::Voice { name, can_connect } => (
                                            false,
                                            format!(
                                                "Voice · {name}{}",
                                                if *can_connect { "" } else { " · restricted" }
                                            ),
                                        ),
                                        Row::Text { name, can_send } => (
                                            false,
                                            format!(
                                                "# {name}{}",
                                                if *can_send { "" } else { " · read only" }
                                            ),
                                        ),
                                    };
                                    div()
                                        .h_8()
                                        .px_3()
                                        .flex()
                                        .items_center()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .when(heading, |row| row.bg(rgb(0x24242a)))
                                        .child(label)
                                })
                                .collect()
                        }),
                    )
                    .flex_1(),
                )
        })
        .when(!self.members.is_empty(), |view| {
            view.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xc3c3cb))
                    .child(format!("Online ({})", self.members.len())),
            )
            .child(
                uniform_list(
                    "members",
                    self.members.len(),
                    cx.processor(|view, range: std::ops::Range<usize>, _, _| {
                        range
                            .map(|index| {
                                let member = &view.members[index];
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
                                div()
                                    .h_8()
                                    .px_3()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(parts.join(" · "))
                            })
                            .collect()
                    }),
                )
                .flex_1(),
            )
        })
        .when(self.selected.is_some(), |view| {
            view.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xc3c3cb))
                    .child("Uses your saved sign-in. Voice and chat are unavailable."),
            )
            .child(
                div()
                    .id("register")
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0x303036))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(0x44444c)))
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
                    .child(
                        div()
                            .id("login")
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.prompt = Some(Prompt::new(Step::Username));
                                cx.notify();
                            }))
                            .child("Sign in · Ctrl+L"),
                    )
                    .child(
                        div()
                            .id("logout")
                            .cursor_pointer()
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.prompt = Some(Prompt::new(Step::Logout));
                                cx.notify();
                            }))
                            .child("Sign out · Ctrl+O"),
                    )
                    .child(
                        div()
                            .id("sync")
                            .cursor_pointer()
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
    let args: Vec<_> = env::args_os().skip(1).collect();
    // Resolve and unlock the profile before opening a window. Never use an
    // import error as a signal to create a replacement account.
    let result = match args.as_slice() {
        [] => NativeProfile::open_installed(),
        [flag] if flag == "--first-install" => NativeProfile::first_install(),
        [dir] if Path::new(dir).is_absolute() => NativeProfile::open(Path::new(dir)),
        _ => {
            eprintln!("Usage: invid-shell [--first-install | <absolute profile directory>]");
            return ExitCode::from(2);
        }
    };
    let profile = match result {
        Ok(profile) => profile,
        Err(e) => {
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
            return ExitCode::FAILURE;
        }
    };
    let profile = std::sync::Arc::new(profile);
    let Ok(discovery) = profile.discovery() else {
        eprintln!("Unable to start the network worker.");
        return ExitCode::FAILURE;
    };
    let worker = std::sync::Arc::new(discovery);
    let discovery = worker.clone();
    let unconfigured = profile.is_unconfigured();
    let names = profile.server_names();
    let initial_status = if names.is_empty() {
        String::new()
    } else {
        "Select a server to check its status".into()
    };
    gpui_platform::application().run(move |cx: &mut App| {
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(480.), px(560.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("Invid");
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                cx.new(|cx| {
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
                    ServerList {
                        prompt: None,
                        account_busy: false,
                        remember: false,
                        focus,
                        scroll: gpui::UniformListScrollHandle::new(),
                        selected: None,
                        names,
                        channels: Default::default(),
                        members: Default::default(),
                        connected: false,
                        unconfigured,
                        discovery,
                        generation: 0,
                        pending: None,
                        status: initial_status,
                        sync: None,
                    }
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    worker.shutdown();
    drop(profile);
    ExitCode::SUCCESS
}
