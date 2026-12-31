//! Invite links: the dialog that asks before joining the server one leads
//! to, and the one that makes links and manages those made.
use super::{
    model,
    screen::{ConfirmRun, VoiceScreen, field_label},
    server_settings::{self, Section},
    session::{
        VoiceSession,
        links::{Refused, Step},
        now_ms,
    },
};
use crate::theme;
use crate::ui::{
    Alert, Button, Confirm, Dialog, FieldChrome, IconButton, Select, TextField, Toast,
    alert::AlertKind, overline, toast,
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, Focusable, FontWeight,
    SharedString, Task, Window, div, prelude::*,
};
use invid_core::{
    community::{Kind, Request},
    invite::{HOURS, Invite, Link, PANEL, Pause, State},
    invite_link::LinkError,
    session::View,
};

use std::collections::HashSet;

/// The permission to make invites, and the server feature that has them.
const PERMISSION: &str = "invite.create";

/// Whether this person may make invites on the server they are on.
pub fn may_invite(view: &View) -> bool {
    view.community.server.has("invite") && model::has(&view.board.standing, PERMISSION)
}

/// Copies a link, saying so.
fn copy(url: String, words: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(url));
    toast::show(Toast::done("Copied", words.to_owned()), cx);
}

const COPIED: &str = "Invite link copied to the clipboard";
const COPIED_DIRECT: &str = "Direct link copied to the clipboard";

/// Why a link is the direct one after all.
fn no_short(why: LinkError) -> &'static str {
    match why {
        LinkError::Busy => {
            "Invid.au takes no more short links from this network for now, so this is the direct link."
        }
        _ => "Invid.au couldn't make a short link, so this is the direct link.",
    }
}

/// Said where the website isn't asked for a link by itself.
const LOCAL: &str = "Short links are for servers reachable from the internet.";

/// The short link of an invite just made.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shared {
    Making,
    Short(String),
    /// There is none: the direct one is given out.
    Direct(LinkError),
    /// The website wasn't asked: the server is on the person's own network.
    Local,
}

/// "3 hours", for how long an invite still has; a minute at least.
fn time_left(ms: u64) -> String {
    let words = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    let minutes = ms.div_ceil(60_000).max(1);
    let hours = (minutes + 30) / 60;
    if minutes < 60 {
        words(minutes, "minute")
    } else if hours < 48 {
        words(hours, "hour")
    } else {
        words((hours + 12) / 24, "day")
    }
}

/// When an invite ends, or why it no longer works.
pub fn ends(invite: &Invite, now: u64) -> String {
    match (invite.state(now), invite.expires_at) {
        (State::Revoked, _) => "Revoked".into(),
        (State::Expired, _) => "Expired".into(),
        (State::UsedUp, _) => "Used up".into(),
        (State::Paused(why), _) => match why {
            Pause::Banned => "Not working: its maker was banned",
            Pause::Permission => "Not working: its maker can no longer create invites",
            Pause::Other => "Not working for now",
        }
        .into(),
        (State::Live, None) => "Never expires".into(),
        (State::Live, Some(at)) => format!("Expires in {}", time_left(at.saturating_sub(now))),
    }
}

/// "3 of 10 uses", or "3 uses" without a limit.
pub fn used(invite: &Invite) -> String {
    let plural = |n: u32| if n == 1 { "use" } else { "uses" };
    match invite.max_uses {
        Some(max) => format!("{} of {max} {}", invite.uses, plural(max)),
        None => format!("{} {}", invite.uses, plural(invite.uses)),
    }
}

/// What a link just made does, under it.
fn promise(invite: &Invite, now: u64) -> String {
    let until = match invite.expires_at {
        Some(at) => format!(
            "for the next {}, or until you revoke it",
            time_left(at.saturating_sub(now))
        ),
        None => "until you revoke it".into(),
    };
    match invite.max_uses {
        None => format!("Anyone with this link can join {until}."),
        Some(1) => format!("One person with this link can join {until}."),
        Some(n) => format!("The first {n} people with this link can join {until}."),
    }
}

// ---- Joining with a link ---------------------------------------------------------

/// Said of a saved server without `invite.member`. It counts a use for each
/// account that sends an invite, members too, so the app only sends one that
/// is needed, and learns its channel only then (`with_invites` in the core).
const NO_CHANNEL: &str =
    "This opens the server, not the invite's channel, unless this invite is what lets you in.";
/// Said of one that hasn't been asked yet, so may be either.
const MAYBE_CHANNEL: &str =
    "This opens the server, and the invite's channel if the server tells the app which one it is.";
/// Said of the one that is open now.
const HERE: &str = "You're connected to this server now, so this only shows it.";

/// Said of one that is open now and tells where the invite leads.
const HERE_LEADS: &str =
    "You're connected to this server now. This opens the invite's channel, if it's for one.";

/// Which channel the invite is for isn't known before it is opened.
fn leaving((channel, server): &(String, String)) -> String {
    format!("If the invite is for a voice channel, you'll leave {channel} on {server}.")
}

/// The dialog for the link that was opened, if one is.
pub(super) fn join_dialog(
    screen: &VoiceScreen,
    cx: &mut Context<VoiceScreen>,
) -> Option<AnyElement> {
    let session = screen.session.read(cx);
    if let Some(finding) = session.finding_link() {
        let error = finding.words();
        // Only the site being unreachable is worth another try.
        let again = error.is_some() && finding.error != Some(LinkError::Gone);
        return Some(finding_dialog(error, again, cx));
    }
    let opened = session.opened_link()?.clone();
    let leaves = session.link_leaves();
    let known = session.link_known();
    let lands = session.link_lands();
    let address = match (&opened.step, opened.preview()) {
        // The port is told from an IPv6 address.
        (Step::Offered, _) if opened.link.host.contains(':') => {
            format!("[{}]:{}", opened.link.host, opened.link.port)
        }
        (_, Some(preview)) => preview.address(),
        _ => opened.link.address(),
    };
    let close = cx.listener(|this, _: &(), _: &mut Window, cx| {
        this.session.update(cx, |s, cx| s.close_link(cx));
    });
    let close = std::rc::Rc::new(move |w: &mut Window, cx: &mut App| close(&(), w, cx));
    let dismiss = close.clone();
    let button = move |label: &'static str| {
        let close = close.clone();
        Button::new("vjoin-cancel", label)
            .ghost()
            .on_click(move |_, w, cx| close(w, cx))
    };
    let go = |label: &'static str, cx: &mut Context<VoiceScreen>| {
        Button::new("vjoin-go", label)
            .primary()
            .on_click(cx.listener(|this, _, _, cx| {
                this.session.update(cx, |s, cx| s.join_link(cx));
            }))
    };
    let dialog = |title: String| {
        Dialog::new("vjoin", title, move |w: &mut Window, cx: &mut App| {
            dismiss(w, cx)
        })
    };
    let body = |rows: Vec<AnyElement>| div().flex().flex_col().gap(theme::sp(16.)).children(rows);
    let quiet = |text: String| {
        div()
            .text_size(theme::TEXT_CONTROL)
            .text_color(theme::TEXT_3)
            .child(text)
            .into_any_element()
    };
    // The server's name is its own word for itself; its address is not.
    let server = |name: &str, line: String| {
        div()
            .flex()
            .items_center()
            .gap(theme::sp(12.))
            .child(
                super::server_icon::ServerFace::new(name, 44., 18.).radius(theme::RADIUS_CONTROL),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(theme::TEXT_CONTROL)
                            .font(super::style::mono_font())
                            .child(address.clone()),
                    )
                    .child(
                        div()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_3)
                            .child(line),
                    ),
            )
            .into_any_element()
    };
    let online = |n: u32| match n {
        0 => "Nobody is online".to_owned(),
        1 => "1 person online".into(),
        n => format!("{n} people online"),
    };
    let ask = |name: &str| format!("Join {name}?");
    let dialog = match opened.step {
        Step::Offered if let Some(saved) = known => {
            let mut rows = vec![server(&saved, format!("Saved here as {saved}."))];
            rows.push(quiet(
                match lands {
                    Some(true) => HERE_LEADS,
                    Some(false) => HERE,
                    None => MAYBE_CHANNEL,
                }
                .into(),
            ));
            if let Some(leaves) = &leaves {
                rows.push(quiet(leaving(leaves)));
            }
            dialog("Open this invite?".into())
                .child(body(rows))
                .footer(button("Cancel"))
                .footer(go("Open server", cx))
        }
        Step::Offered => dialog("Open this invite?".into())
            .child(body(vec![
                server(&address, "This server hasn't been contacted yet.".into()),
                quiet(
                    "Continue connects to this address to ask the server for its name. You join only if you agree after that.".into(),
                ),
            ]))
            .footer(button("Cancel"))
            .footer(go("Continue", cx)),
        Step::Checking => dialog("Join a voice server?".into())
            .child(body(vec![server(
                &address,
                "Asking the server for its name…".into(),
            )]))
            .footer(button("Cancel"))
            .footer(go("Join", cx).disabled(true)),
        Step::Ready(p) => {
            let mut rows = vec![server(&p.name, online(p.online))];
            if let Some(leaves) = &leaves {
                rows.push(quiet(leaving(leaves)));
            }
            if let Some(saved) = known {
                let saved = format!("You have this server saved as {saved}.");
                rows.push(quiet(match lands {
                    Some(true) => saved,
                    _ => format!("{saved} {NO_CHANNEL}"),
                }));
                return Some(
                    dialog(format!("Open {}?", p.name))
                        .child(body(rows))
                        .footer(button("Cancel"))
                        .footer(go("Open server", cx))
                        .into_any_element(),
                );
            }
            rows.push(quiet(
                "You join as your Invid account. The server sees your name and picture, never your Invid password or session.".into(),
            ));
            dialog(ask(&p.name))
                .child(body(rows))
                .footer(button("Cancel"))
                .footer(go("Join", cx))
        }
        Step::Joining(p) => dialog(ask(&p.name))
            .child(body(vec![server(&p.name, online(p.online))]))
            .footer(button("Cancel"))
            .footer(go("Joining…", cx).disabled(true)),
        Step::Refused(p, why) => {
            let title = p
                .as_ref()
                .map_or("Join a voice server?".into(), |p| ask(&p.name));
            let name = p.map_or(address.clone(), |p| p.name);
            let error = |text: String| {
                Alert::new("error", text)
                    .kind(AlertKind::Danger)
                    .into_any_element()
            };
            match why {
                Refused::Certificate { trusted } => {
                    let against = if trusted {
                        "the one you trusted before"
                    } else {
                        "the one in this link"
                    };
                    let next = if trusted {
                        "If the server's owner confirms it was reinstalled, open Manage bookmarks, choose Forget this server's identity, and open the link again."
                    } else {
                        "Ask for a new link, from someone you trust."
                    };
                    dialog("This server's identity changed".into())
                        .child(
                            div().text_color(theme::TEXT_2).child(super::screen::strong_lead(
                                &address,
                                &format!(
                                    " is presenting a different certificate from {against}. That happens when the server was reinstalled, and also when someone is intercepting the connection. You haven't joined it. {next}"
                                ),
                            )),
                        )
                        .footer(button("Close"))
                }
                Refused::Over(words) => dialog(title)
                    .child(body(vec![
                        server(&name, "Ask for a new link to join this server.".into()),
                        error(words),
                    ]))
                    .footer(button("Close")),
                Refused::Other(words) => dialog(title)
                    .child(body(vec![
                        server(&name, "You haven't joined this server.".into()),
                        error(words),
                    ]))
                    .footer(button("Cancel"))
                    .footer(go("Try again", cx)),
            }
        }
    };
    Some(dialog.into_any_element())
}

/// While the website is asked what a short link stands for, and when it has
/// nothing to say.
fn finding_dialog(
    error: Option<&'static str>,
    again: bool,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let close = |this: &mut VoiceScreen, cx: &mut Context<VoiceScreen>| {
        this.session.update(cx, |s, cx| s.close_link(cx));
    };
    let screen = cx.entity();
    Dialog::new(
        "vjoin",
        "Join a voice server?",
        move |_: &mut Window, cx: &mut App| screen.update(cx, close),
    )
    .child(match error {
        None => div()
            .text_color(theme::TEXT_2)
            .child("Looking up the invite link…")
            .into_any_element(),
        Some(words) => Alert::new("error", words)
            .kind(AlertKind::Danger)
            .into_any_element(),
    })
    .footer(
        Button::new(
            "vjoin-cancel",
            if error.is_some() { "Close" } else { "Cancel" },
        )
        .ghost()
        .on_click(cx.listener(move |this, _, _, cx| close(this, cx))),
    )
    .when(again, |d| {
        d.footer(
            Button::new("vjoin-go", "Try again")
                .primary()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.session.update(cx, |s, cx| s.join_link(cx));
                })),
        )
    })
    .into_any_element()
}

// ---- Making and managing invites ------------------------------------------------

/// "Expires after", in the order offered; None never ends.
const AFTER: [(Option<u32>, &str); 7] = [
    (Some(HOURS[0]), "1 hour"),
    (Some(HOURS[1]), "6 hours"),
    (Some(HOURS[2]), "12 hours"),
    (Some(HOURS[3]), "1 day"),
    (Some(HOURS[4]), "7 days"),
    (Some(HOURS[5]), "30 days"),
    (None, "Never"),
];
/// "Maximum uses", in the order offered.
const USES: [Option<u32>; 7] = [
    None,
    Some(1),
    Some(5),
    Some(10),
    Some(25),
    Some(50),
    Some(100),
];

pub struct InviteEditor {
    session: Entity<VoiceSession>,
    channel: Option<String>,
    after: usize,
    uses: usize,
    /// The connection the list was asked for on.
    listed: Option<u64>,
    /// Creating: the connection, and the last result before it was asked.
    waiting: Option<(u64, u64)>,
    made: Option<Invite>,
    /// The direct link `shared` was made from.
    shared_from: Option<String>,
    shared: Shared,
    /// Asks the website for its short link.
    shorten: Option<Task<()>>,
    /// Revoked invites whose short links were seen to, by token.
    dropped: HashSet<String>,
    /// The made link, to select and copy.
    link: Entity<TextField>,
    focus: FocusHandle,
}

impl Focusable for InviteEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl InviteEditor {
    pub fn new(
        session: Entity<VoiceSession>,
        channel: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&session, |this: &mut Self, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let link = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Invite link")
                .read_only()
        });
        let mut this = Self {
            session,
            channel,
            after: 4,
            uses: 0,
            listed: None,
            waiting: None,
            made: None,
            shared_from: None,
            shared: Shared::Making,
            shorten: None,
            dropped: HashSet::new(),
            link,
            focus: cx.focus_handle(),
        };
        this.follow(cx);
        this
    }

    /// Asks for the list on each new connection, and takes the invite made.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view() else {
            self.waiting = None;
            return;
        };
        let connection = view.voice.connection;
        if self.listed != Some(connection) {
            self.listed = Some(connection);
            session.request(Request::ListInvites);
        }
        // Whoever revoked them, in the app or the panel.
        let over: Vec<String> = (view.community.invites.iter().flatten())
            .filter(|i| i.revoked && !self.dropped.contains(&i.token))
            .map(|i| i.token.clone())
            .collect();
        if !over.is_empty() {
            session.drop_short_links(over.clone());
            self.dropped.extend(over);
        }
        // The server's public address was set or changed: its link moves too.
        let moved = (self.made.clone())
            .filter(|_| self.waiting.is_none())
            .filter(|made| direct(view, made).map(|l| l.url()) != self.shared_from);
        if let Some(invite) = moved {
            self.show_made(invite, cx);
            return;
        }
        let Some((asked_on, before)) = self.waiting else {
            return;
        };
        if asked_on != connection {
            self.waiting = None;
            return;
        }
        let result = (view.community.result.as_ref())
            .filter(|(seq, o)| *seq > before && o.kind == Kind::CreateInvite);
        if let Some((_, outcome)) = result {
            // A refusal comes as a toast, in the server's words.
            let made = (outcome.ok)
                .then(|| view.community.made_invite.clone())
                .flatten();
            self.waiting = None;
            if let Some(invite) = made {
                self.show_made(invite, cx);
            }
        }
    }

    /// Asks for the list again: nobody is told of other people's invites.
    pub(super) fn refresh(&self, cx: &App) {
        self.session.read(cx).request(Request::ListInvites);
    }

    /// Shows a link that was just made, in place of the form.
    pub(super) fn show_made(&mut self, invite: Invite, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let link = (session.connected_view()).and_then(|v| direct(v, &invite));
        let local = link.as_ref().is_some_and(|link| link.is_local());
        self.shared_from = link.map(|l| l.url());
        self.made = Some(invite);
        if local {
            // The website would be told of a server nobody can reach by it.
            self.shorten = None;
            self.share(Shared::Local, cx);
        } else {
            self.shorten(cx);
        }
    }

    /// Asks the website for the short link of the invite made.
    fn shorten(&mut self, cx: &mut Context<Self>) {
        let Some(invite) = &self.made else {
            return;
        };
        let session = self.session.read(cx);
        let direct = session.connected_view().and_then(|v| direct(v, invite));
        let job = direct.map(|link| session.short_link(link, invite.expires_at, cx));
        self.share(Shared::Making, cx);
        self.shorten = job.map(|job| {
            cx.spawn(async move |this, cx| {
                let made = job.await;
                let _ = this.update(cx, |e, cx| {
                    e.share(made.map_or_else(Shared::Direct, Shared::Short), cx)
                });
            })
        });
    }

    /// Shows the link to share, once it is known.
    fn share(&mut self, shared: Shared, cx: &mut Context<Self>) {
        self.shared = shared;
        let text = match &self.shared {
            Shared::Making => "Making the link…".into(),
            Shared::Short(url) => url.clone(),
            Shared::Direct(_) | Shared::Local => self.direct_url(cx).unwrap_or_default(),
        };
        self.link.update(cx, |f, cx| {
            f.set_value(&text, cx);
            f.show_start(cx);
        });
        cx.notify();
    }

    fn direct_url(&self, cx: &App) -> Option<String> {
        let view = self.session.read(cx).connected_view()?;
        Some(direct(view, self.made.as_ref()?)?.url())
    }

    /// Without a short link, for previews and tests.
    #[cfg(any(test, feature = "preview"))]
    pub(super) fn fixture_direct(&mut self, cx: &mut Context<Self>) {
        self.shorten = None;
        self.share(Shared::Direct(LinkError::Unavailable), cx);
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view().filter(|_| self.waiting.is_none()) else {
            return;
        };
        let before = view.community.result.as_ref().map_or(0, |(seq, _)| *seq);
        self.waiting = Some((view.voice.connection, before));
        session.request(Request::CreateInvite {
            // One deleted meanwhile is no longer chosen on screen either.
            channel: (self.channel.clone())
                .filter(|id| model::find_channel(&view.channels, id).is_some()),
            hours: AFTER[self.after].0,
            max_uses: USES[self.uses],
        });
        cx.notify();
    }

    fn form(&mut self, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let channels: Vec<_> = view.channels.iter().filter_map(model::channel).collect();
        let mut ids = vec![None];
        let mut names = vec!["None".to_owned()];
        for c in &channels {
            ids.push(Some(c.id.to_owned()));
            names.push(channel_name(c));
        }
        let at = (ids.iter().position(|id| *id == self.channel)).unwrap_or(0);
        let field = |label: &'static str, select: Select| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(theme::sp(6.))
                .child(field_label(label))
                .child(select.large().label(label))
        };
        // Side by side, unless a large interface size leaves too little room.
        let half = |label, select| field(label, select).min_w(theme::sp(140.));
        let this = cx.entity();
        let set = move |change: fn(&mut Self, usize)| {
            let this = this.clone();
            move |i: usize, _: &mut Window, cx: &mut App| {
                this.update(cx, |e, cx| {
                    change(e, i);
                    cx.notify();
                })
            }
        };
        let uses = USES.map(|n| n.map_or("No limit".to_owned(), |n| n.to_string()));
        let busy = self.waiting.is_some();
        let chosen = cx.entity();
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(14.))
            .child(
                field(
                    "Channel to open",
                    Select::new("vinvite-channel", names, at).on_change(move |i, _, cx| {
                        chosen.update(cx, |e, cx| {
                            e.channel = ids.get(i).cloned().flatten();
                            cx.notify();
                        })
                    }),
                )
                .flex_none(),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(theme::sp(12.))
                    .child(half(
                        "Expires after",
                        Select::new("vinvite-after", AFTER.map(|(_, l)| l), self.after)
                            .on_change(set(|e, i| e.after = i.min(AFTER.len() - 1))),
                    ))
                    .child(half(
                        "Maximum uses",
                        Select::new("vinvite-uses", uses, self.uses)
                            .on_change(set(|e, i| e.uses = i.min(USES.len() - 1))),
                    )),
            )
            .child(
                div().flex().justify_end().child(
                    Button::new(
                        "vinvite-create",
                        if busy { "Creating…" } else { "Create link" },
                    )
                    .primary()
                    .icon("link")
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                ),
            )
            .into_any_element()
    }

    fn made(&self, view: &View, invite: &Invite, cx: &mut Context<Self>) -> AnyElement {
        let direct = direct(view, invite).map(|l| l.url());
        let (link, words, failed) = match &self.shared {
            Shared::Making => (None, COPIED, None),
            Shared::Short(url) => (Some(url.clone()), COPIED, None),
            Shared::Direct(why) => (direct.clone(), COPIED_DIRECT, Some(*why)),
            Shared::Local => (direct.clone(), COPIED_DIRECT, None),
        };
        let unasked = self.shared == Shared::Local;
        // Where the server gave its address, it is not the one dialled that
        // the link has.
        let local = (view.community.reached.as_ref())
            .filter(|r| r.is_local() && view.community.server.address.is_none());
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(6.))
                    .child(field_label("Invite link"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(theme::sp(8.))
                            .child(div().flex_1().min_w_0().child(self.link.clone()))
                            .child(
                                Button::new("vinvite-copy", "Copy")
                                    .primary()
                                    .large()
                                    .icon("content_copy")
                                    .disabled(link.is_none())
                                    .on_click(move |_, _, cx| {
                                        if let Some(link) = link.clone() {
                                            copy(link, words, cx);
                                        }
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(promise(invite, now_ms())),
            )
            .when_some(failed, |d, why| {
                d.child(
                    Alert::new(
                        "info",
                        format!(
                            "{} It works too, for people who have Invid Desktop.",
                            no_short(why)
                        ),
                    )
                    .kind(AlertKind::Info),
                )
            })
            .when(unasked, |d| {
                d.child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .child(LOCAL),
                )
            })
            .when_some(local, |d, at| {
                d.child(
                    Alert::new(
                        "warning",
                        format!(
                            "You're connected as {}, which only works on your own network. Connect with the server's public address to make a link for people elsewhere.",
                            at.host
                        ),
                    )
                    .kind(AlertKind::Info),
                )
            })
            .child(
                div()
                    .flex()
                    .gap(theme::sp(8.))
                    .child(
                        Button::new("vinvite-another", "Make another link")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.made = None;
                                this.shorten = None;
                                cx.notify();
                            })),
                    )
                    .when(unasked, |d| {
                        d.child(
                            Button::new("vinvite-short", "Get a short link anyway")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.shorten(cx))),
                        )
                    })
                    .when_some(direct.filter(|_| failed.is_none() && !unasked), |d, direct| {
                        d.child(
                            Button::new("vinvite-direct", "Copy direct link")
                                .small()
                                .ghost()
                                .on_click(move |_, _, cx| copy(direct.clone(), COPIED_DIRECT, cx)),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// "#general", or a voice channel's name saying so.
pub(super) fn channel_name(c: &model::Channel<'_>) -> String {
    if c.voice {
        format!("{} (voice)", c.name)
    } else {
        format!("#{}", c.name)
    }
}

/// The `invid://` link for one of the connected server's invites.
fn direct(view: &View, invite: &Invite) -> Option<Link> {
    view.community.invite_address()?.link(&invite.token)
}

impl Render for InviteEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.session.read(cx).connected_view().cloned();
        let Some(view) = view else {
            return div()
                .text_color(theme::TEXT_3)
                .child("You're not connected to this server now.");
        };
        // Revoked from the list below, or paused: its link is no use now.
        if let (Some(made), Some(list)) = (&self.made, &view.community.invites)
            && list
                .iter()
                .any(|i| i.token == made.token && (i.revoked || i.paused.is_some()))
        {
            self.made = None;
        }
        let top = match self.made.clone() {
            Some(invite) => self.made(&view, &invite, cx),
            None => self.form(&view, cx),
        };
        div().track_focus(&self.focus).flex().flex_col().child(top)
    }
}

/// The invites made: whose, where to, and until when.
pub(super) fn rows(view: &View, cx: &mut Context<VoiceScreen>) -> AnyElement {
    let words = |text: &'static str| {
        div()
            .py(theme::sp(6.))
            .text_size(theme::TEXT_CONTROL)
            .text_color(theme::TEXT_3)
            .child(text)
            .into_any_element()
    };
    let now = now_ms();
    let rows: Vec<AnyElement> = match &view.community.invites {
        None => vec![words("Loading…")],
        Some(list) if list.is_empty() => vec![words("There are no invites yet.")],
        Some(list) => (list.iter().enumerate())
            .map(|(i, invite)| row(view, i, invite, now, cx))
            .collect(),
    };
    div().flex().flex_col().children(rows).into_any_element()
}

fn row(
    view: &View,
    i: usize,
    invite: &Invite,
    now: u64,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let who = view
        .author_name(invite.creator, &invite.creator_name)
        .to_owned();
    let state = invite.state(now);
    let mut parts = Vec::new();
    if let Some(id) = &invite.channel {
        parts.push(match model::find_channel(&view.channels, id) {
            Some(c) => channel_name(&c),
            None => "A deleted or hidden channel".into(),
        });
    }
    parts.push(used(invite));
    parts.push(ends(invite, now));
    let link = (state == State::Live)
        .then(|| direct(view, invite))
        .flatten();
    let ends_at = invite.expires_at;
    // One used up still lets back in those who came with it, and a paused
    // one works again once its maker could make it.
    let revocable = matches!(state, State::Live | State::UsedUp | State::Paused(_));
    let token = invite.token.clone();
    let whose = if invite.creator == view.board.standing.me {
        "your invite".to_owned()
    } else if invite.creator == PANEL {
        "the web panel's invite".to_owned()
    } else {
        format!("{who}'s invite")
    };
    div()
        .flex()
        .items_center()
        .gap(theme::sp(8.))
        .min_h(theme::sp(48.))
        .py(theme::sp(4.))
        .when(!revocable, |d| d.opacity(0.6))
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
                        .child(who.clone()),
                )
                .child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::TEXT_3)
                        .truncate()
                        .child(parts.join(" · ")),
                ),
        )
        .when_some(link, |d, link| {
            let (direct, local) = (link.clone(), link.is_local());
            // On the person's own network the other button copies the direct
            // link, and this one is the way to a short one.
            let words = if local {
                "Get a short link anyway"
            } else {
                "Copy direct link"
            };
            d.child(
                IconButton::new(
                    SharedString::from(format!("vinvite-direct-{i}")),
                    "link",
                    words,
                )
                .medium()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if local {
                        this.copy_short(direct.clone(), ends_at, cx);
                    } else {
                        copy(direct.url(), COPIED_DIRECT, cx);
                    }
                })),
            )
            .child(
                IconButton::new(
                    SharedString::from(format!("vinvite-copy-{i}")),
                    "content_copy",
                    "Copy invite link",
                )
                .medium()
                .on_click(
                    cx.listener(move |this, _, _, cx| this.copy_invite(link.clone(), ends_at, cx)),
                ),
            )
        })
        .when(revocable, |d| {
            d.child(
                Button::new(("vinvite-revoke", i), "Revoke")
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ask_revoke(&whose, token.clone(), cx)
                    })),
            )
        })
        .into_any_element()
}

impl VoiceScreen {
    /// Copies the link of an invite to share: its short one, or for a server
    /// on the person's own network the direct one, saying so.
    fn copy_invite(&mut self, link: Link, ends: Option<u64>, cx: &mut Context<Self>) {
        if link.is_local() {
            let words = format!("{LOCAL} This is the direct link.");
            copy(link.url(), &words, cx);
        } else {
            self.copy_short(link, ends, cx);
        }
    }

    /// Copies an invite's short link once the website has given it, or the
    /// direct one, saying so.
    fn copy_short(&mut self, link: Link, ends: Option<u64>, cx: &mut Context<Self>) {
        let direct = link.url();
        let job = self.session.read(cx).short_link(link, ends, cx);
        cx.spawn(async move |_, cx| {
            let made = job.await;
            cx.update(|cx| match made {
                Ok(url) => copy(url, COPIED, cx),
                Err(why) => copy(direct, no_short(why), cx),
            });
        })
        .detach();
    }

    pub(super) fn ask_revoke(&mut self, whose: &str, token: String, cx: &mut Context<Self>) {
        self.open_confirm(
            Confirm {
                title: "Revoke invite".into(),
                body: format!(
                    "Revoke {whose}? Its link stops working at once. People who joined with it stay on the server, but if it has a password they'll need it to connect again."
                )
                .into(),
                label: "Revoke".into(),
            },
            ConfirmRun::RevokeInvite(token),
            cx,
        );
    }
}

/// The dialog that makes links. It lists them too, for whoever has no
/// Server settings to do that in.
pub(super) fn render(
    screen: &VoiceScreen,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
    cx: &mut Context<VoiceScreen>,
) -> AnyElement {
    let Some(editor) = screen.invite.clone() else {
        return div().into_any_element();
    };
    let view = screen.session.read(cx).connected_view().cloned();
    let title = match &view {
        Some(v) => format!("Invite people to {}", v.community.server.name),
        None => "Invite people".into(),
    };
    let page = view.as_ref().is_some_and(server_settings::may_open);
    Dialog::new("vinvite", title, dismiss)
        .autofocus(&editor.focus_handle(cx))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme::sp(18.))
                .child(editor)
                .when_some(view.filter(|_| !page), |d, view| {
                    d.child(div().h(theme::sp(1.)).bg(theme::BORDER)).child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(theme::sp(4.))
                            .child(overline("Invites"))
                            .child(rows(&view, cx)),
                    )
                }),
        )
        .when(page, |d| {
            d.footer(
                Button::new("vinvite-manage", "Manage invites")
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        let address = this.session.read(cx).viewed_address();
                        let section = Some(Section::Invites);
                        this.open_server_settings(&address, section, window, cx);
                    })),
            )
        })
        .footer(
            Button::new("vinvite-close", "Close")
                .on_click(cx.listener(|this, _, _, cx| this.close_ask(cx))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::{fixtures, scenes, screen::Ask};
    use gpui::TestAppContext;

    const HOUR: u64 = 3_600_000;

    fn invite(expires_at: Option<u64>, max_uses: Option<u32>, uses: u32) -> Invite {
        Invite {
            token: "t".into(),
            creator: 1,
            creator_name: "ana".into(),
            channel: None,
            created_at: 0,
            expires_at,
            max_uses,
            uses,
            revoked: false,
            paused: None,
        }
    }

    #[test]
    fn invites_say_how_long_and_how_often() {
        let ends_in = |ms| ends(&invite(Some(ms), None, 0), 0);
        for (ms, words) in [
            (1, "Expires in 1 minute"),
            (HOUR - 60_000, "Expires in 59 minutes"),
            (HOUR - 1, "Expires in 1 hour"),
            (24 * HOUR - 5_000, "Expires in 24 hours"),
            (7 * 24 * HOUR - 5_000, "Expires in 7 days"),
            (30 * 24 * HOUR - 5_000, "Expires in 30 days"),
        ] {
            assert_eq!(ends_in(ms), words);
        }
        assert_eq!(ends(&invite(None, None, 9), 5), "Never expires");
        assert_eq!(ends(&invite(Some(5), Some(1), 1), 5), "Expired");
        assert_eq!(ends(&invite(None, Some(1), 1), 5), "Used up");
        for (why, words) in [
            (Pause::Banned, "Not working: its maker was banned"),
            (
                Pause::Permission,
                "Not working: its maker can no longer create invites",
            ),
            (Pause::Other, "Not working for now"),
        ] {
            let mut paused = invite(None, None, 0);
            paused.paused = Some(why);
            assert_eq!(ends(&paused, 5), words);
        }
        assert_eq!(used(&invite(None, Some(10), 3)), "3 of 10 uses");
        assert_eq!(used(&invite(None, Some(1), 0)), "0 of 1 use");
        assert_eq!(used(&invite(None, None, 1)), "1 use");
        // What is offered is what the server takes.
        assert!(
            AFTER
                .iter()
                .all(|(h, _)| h.is_none_or(|h| HOURS.contains(&h)))
        );
        assert_eq!(
            AFTER.iter().filter(|(h, _)| h.is_some()).count(),
            HOURS.len()
        );
    }

    #[test]
    fn inviting_needs_the_feature_and_the_permission() {
        let mut view = fixtures::server_view();
        view.board.standing.permissions = vec![PERMISSION.into()];
        assert!(!may_invite(&view));
        view.community.server.features.push("invite".into());
        assert!(may_invite(&view));
        view.board.standing.permissions = vec!["channel.manage".into()];
        assert!(!may_invite(&view));
        view.board.standing.permissions = vec!["*".into()];
        assert!(may_invite(&view));
    }

    #[gpui::test]
    fn the_link_made_is_shown_until_it_is_revoked(cx: &mut TestAppContext) {
        cx.update(crate::ui::init);
        cx.update(|cx| cx.set_global(crate::screens::voice::together::NoPlayer));
        let (screen, cx) = cx.add_window_view(|window, cx| {
            let session = scenes::session("invite-new", cx).unwrap();
            VoiceScreen::new(session, window, cx)
        });
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_ask(Ask::Invite(Some("lobby".into())), window, cx);
            s.invite.clone().unwrap()
        });
        cx.run_until_parked();
        let session = screen.read_with(cx, |s, _| s.session.clone());
        // What the server answers, as the core shows it.
        let answer = |cx: &mut gpui::VisualTestContext, ok: bool, revoked: bool| {
            session.update(cx, |s, cx| {
                let view = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
                let c = &mut view.community;
                let seq = c.result.as_ref().map_or(1, |(seq, _)| seq + 1);
                let mut made = invite(None, None, 0);
                made.token = "Vq3xJ0aWm-7tYbLr_2KdNg".into();
                c.made_invite = Some(made.clone());
                made.revoked = revoked;
                c.invites = Some(vec![made]);
                c.result = Some((
                    seq,
                    invid_core::community::Outcome {
                        kind: Kind::CreateInvite,
                        ok,
                        message: String::new(),
                        role: None,
                    },
                ));
                cx.notify();
            });
            cx.run_until_parked();
        };
        // A result this dialog didn't ask for is not shown as its link.
        answer(cx, true, false);
        editor.update(cx, |e, cx| {
            assert_eq!(e.channel.as_deref(), Some("lobby"));
            assert_eq!(e.made, None);
            e.create(cx);
            assert!(e.waiting.is_some());
        });
        answer(cx, false, false);
        editor.update(cx, |e, cx| {
            assert!(e.waiting.is_none() && e.made.is_none());
            e.create(cx);
        });
        answer(cx, true, false);
        editor.update(cx, |e, cx| {
            assert!(e.made.is_some());
            assert_eq!(
                e.link.read(cx).value(),
                "https://voice.invid.au/invite/hT7kQm4x"
            );
            // Where the website can't make one, the direct link stands in.
            e.fixture_direct(cx);
            let link = Link::parse(e.link.read(cx).value()).unwrap();
            assert_eq!(link.address(), "voice.example.com:9987");
        });
        // On the person's own network the website is asked only when they
        // say so.
        let asked = |cx: &gpui::VisualTestContext| {
            session.read_with(cx, |s, _| s.shortened.borrow().clone())
        };
        assert_eq!(asked(cx), ["voice.example.com:9987"]);
        session.update(cx, |s, _| {
            let view = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
            view.community.reached.as_mut().unwrap().host = "192.168.1.20".into();
        });
        let lan = editor.update(cx, |e, cx| {
            e.create(cx);
            Link::new("192.168.1.20", 9987, [0x5c; 32], "Vq3xJ0aWm-7tYbLr_2KdNg").unwrap()
        });
        answer(cx, true, false);
        editor.read_with(cx, |e, cx| {
            assert_eq!(e.shared, Shared::Local);
            assert_eq!(e.link.read(cx).value(), lan.url());
        });
        screen.update(cx, |s, cx| s.copy_invite(lan.clone(), None, cx));
        cx.run_until_parked();
        let copied = |cx: &mut gpui::VisualTestContext| {
            cx.read_from_clipboard().and_then(|c| c.text()).unwrap()
        };
        assert_eq!(copied(cx), lan.url());
        assert_eq!(asked(cx).len(), 1);
        screen.update(cx, |s, cx| s.copy_short(lan.clone(), None, cx));
        editor.update(cx, |e, cx| e.shorten(cx));
        cx.run_until_parked();
        assert_eq!(copied(cx), "https://voice.invid.au/invite/hT7kQm4x");
        editor.read_with(cx, |e, _| {
            assert!(matches!(e.shared, Shared::Short(_)), "{:?}", e.shared);
        });
        assert_eq!(asked(cx)[1..], ["192.168.1.20:9987", "192.168.1.20:9987"]);
        // The owner sets the server's public address: the link moves to it
        // at once, and is a short one again.
        let set = |cx: &mut gpui::VisualTestContext, host: Option<&str>| {
            session.update(cx, |s, cx| {
                let view = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
                view.community.server.address =
                    host.map(|host| invid_core::invite::PublicAddress {
                        host: host.into(),
                        port: 9988,
                    });
                cx.notify();
            });
            cx.run_until_parked();
        };
        set(cx, Some("voice.example.net"));
        editor.update(cx, |e, cx| {
            assert!(matches!(e.shared, Shared::Short(_)), "{:?}", e.shared);
            e.fixture_direct(cx);
            let link = Link::parse(e.link.read(cx).value()).unwrap();
            assert_eq!(link.address(), "voice.example.net:9988");
            assert_eq!(link.fingerprint, [0x5c; 32]);
        });
        assert_eq!(asked(cx)[3..], ["voice.example.net:9988"]);
        // Taken away again, the link is the address dialled, as before.
        set(cx, None);
        editor.read_with(cx, |e, cx| {
            assert_eq!(e.shared, Shared::Local);
            assert_eq!(e.link.read(cx).value(), lan.url());
        });
        assert_eq!(asked(cx).len(), 4);
        // Revoked in the list below: the form is back.
        answer(cx, true, true);
        editor.read_with(cx, |e, _| {
            assert_eq!(e.made, None);
            assert!(e.dropped.contains("Vq3xJ0aWm-7tYbLr_2KdNg"));
        });
    }
}
