//! Server settings, Integrations: makes webhooks, shows the address of one
//! just made, and lists, changes and deletes those there are.
use super::{
    bookmarks::card,
    bots::BotEditor,
    invites::channel_name,
    model,
    screen::{ConfirmRun, VoiceScreen, field_label},
    server_settings::Section,
    session::{VoiceSession, now_ms},
};
use crate::theme::{self, sp};
use crate::ui::{
    Alert, Button, Confirm, FieldChrome, FieldEvent, Icon, IconButton, Select, TextField, Toast,
    alert::AlertKind, toast,
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, Focusable, FontWeight,
    SharedString, Task, Window, div, prelude::*,
};
use invid_core::{
    community::{Kind, Request},
    session::View,
    sidebar::Row,
    voice::Command,
    webhook::{self, FEATURE, MANAGE, Made, Webhook},
};
use std::time::Duration;

/// How often the list is asked for again while a webhook in it waits for its
/// channel's key: the server doesn't say when it has come.
const AGAIN: Duration = Duration::from_secs(10);

/// When it is asked for after a webhook was made or moved: this app gives
/// the server the channel's key at once, so it is ready in a moment.
const SOON: [Duration; 4] = [
    Duration::from_secs(1),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(3),
];

/// How long an answer is waited for.
const PATIENCE: Duration = Duration::from_secs(20);

const CHOOSE: &str = "Choose a channel";
/// As the header of such a channel says it (`chat::WEBHOOK_NOTICE`).
const READS: &str =
    "When webhooks can post in a channel, this server can read that channel's messages.";
const NO_PORT: &str = "This server doesn't take messages from other programs yet. Whoever runs it has to set the webhook port in the web panel.";
const WAITING: &str = "Waiting for the channel's key";
const WAITING_WHY: &str =
    "It can post once someone who uses an up-to-date app is online and can see the channel.";

/// Whether this person may manage webhooks on the server they are on.
pub fn may_manage(view: &View) -> bool {
    view.community.server.has(FEATURE)
        && (model::is_admin(&view.board.standing) || model::has(&view.board.standing, MANAGE))
}

/// The text and voice channels this person may send messages in: id and name.
fn places(view: &View) -> Vec<(String, String)> {
    (view.channels.iter())
        .filter_map(model::channel)
        .filter(|c| writes(c))
        .map(|c| (c.id.to_owned(), channel_name(&c)))
        .collect()
}

fn writes(c: &model::Channel<'_>) -> bool {
    c.details.can_send_text
}

/// A channel's name, where it is still there to see.
fn place(rows: &[Row], id: &str) -> String {
    model::find_channel(rows, id).map_or_else(
        || "a deleted or hidden channel".into(),
        |c| channel_name(&c),
    )
}

/// Why no webhook can be put in the channel chosen for it.
fn cant_send(rows: &[Row], id: &str) -> String {
    match model::find_channel(rows, id) {
        Some(c) => format!(
            "You can't send messages in {}. Choose another channel.",
            channel_name(&c)
        ),
        None => "That channel is gone, or hidden from you. Choose another.".into(),
    }
}

/// Why programs elsewhere can't post to the address, when it leads to
/// somewhere on the server's own network.
fn local_warning(view: &View) -> Option<String> {
    let host = view
        .community
        .invite_address()
        .filter(|a| a.is_local())?
        .host;
    Some(match &view.community.server.address {
        Some(_) => format!(
            "This server's owner set its public address to {host}, which only works on the server's own network. Programs elsewhere can't post to it until the owner sets another."
        ),
        None => format!(
            "You're connected as {host}, which only works on your own network. Connect with the server's public address to get an address that programs elsewhere can post to."
        ),
    })
}

/// "Last used 5 minutes ago".
fn used(webhook: &Webhook, now: u64) -> String {
    match webhook.last_used {
        Some(at) => format!("Last used {}", model::ago(at, now)),
        None => "Never used".into(),
    }
}

/// What the page is asked to do, which has the questions and the scrolling.
pub enum WebhookEvent {
    /// Ask before the address of this one stops working.
    Regenerate(u64, String),
    Delete(u64, String),
    /// An address is shown at the top.
    Shown,
}

/// The name and channel of a webhook, being changed in its row.
struct Edit {
    id: u64,
    name: Entity<TextField>,
    channel: String,
    /// Both as they were when this opened: what differs from them is saved,
    /// so somebody else's change meanwhile stays.
    was: (String, String),
}

/// A request on the way.
struct Waiting {
    number: u64,
    kind: Kind,
    /// Gives up when no answer comes.
    _patience: Task<()>,
}

pub struct WebhookEditor {
    session: Entity<VoiceSession>,
    /// The address of the server the page is about.
    server: String,
    name: Entity<TextField>,
    /// The channel chosen for a new one, if any was.
    channel: Option<String>,
    /// Only the webhooks of this channel are listed, whose menu opened this.
    only: Option<String>,
    waiting: Option<Waiting>,
    /// Asks for the list a few times after a webhook was made or moved.
    soon: Option<Task<()>>,
    /// The only copy the app keeps, until Done or until the page is left.
    made: Option<Made>,
    /// The address of `made`, to select and copy.
    address: Entity<TextField>,
    /// It is hidden until this is set.
    revealed: bool,
    edit: Option<Edit>,
    /// Channels with webhooks in the list that were gone when it was last
    /// asked for because of that.
    missing: Vec<String>,
}

impl EventEmitter<WebhookEvent> for WebhookEditor {}

impl WebhookEditor {
    pub fn new(session: Entity<VoiceSession>, server: String, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |this: &mut Self, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let name = Self::name_field("", cx);
        cx.subscribe(&name, |this: &mut Self, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Submit) {
                this.create(cx);
            }
            cx.notify();
        })
        .detach();
        let address = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Webhook address")
                .secret()
                .read_only()
        });
        let this = Self {
            session,
            server,
            name,
            channel: None,
            only: None,
            waiting: None,
            soon: None,
            made: None,
            address,
            revealed: false,
            edit: None,
            missing: Vec::new(),
        };
        this.refresh(cx);
        this
    }

    fn name_field(value: &str, cx: &mut Context<Self>) -> Entity<TextField> {
        cx.new(|cx| {
            let mut field = TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Webhook name")
                .placeholder("Deploys");
            field.set_value(value, cx);
            field
        })
    }

    /// Asks for the list: nobody is told of other people's changes.
    pub(super) fn refresh(&self, cx: &App) {
        let request = Command::Community(Request::ListWebhooks);
        self.session.read(cx).send_to(&self.server, request);
    }

    /// The server's view, while connected to it.
    fn view<'a>(&self, cx: &'a App) -> Option<&'a View> {
        self.session.read(cx).connection(&self.server)?.now()
    }

    /// Lists one channel's webhooks only, and chooses it for a new one.
    pub(super) fn focus_on(&mut self, channel: String, cx: &mut Context<Self>) {
        self.channel = Some(channel.clone());
        self.only = Some(channel);
        cx.notify();
    }

    pub(super) fn show_all(&mut self, cx: &mut Context<Self>) {
        self.only = None;
        cx.notify();
    }

    /// Asks for the list again if one in it isn't ready, or if it neither
    /// came nor was refused.
    fn again(&self, cx: &App) {
        let Some(c) = self.view(cx).map(|v| &v.community) else {
            return;
        };
        let wanting = match &c.webhooks {
            Some(list) => list.iter().any(|w| !w.ready),
            None => c.webhooks_refused.is_none(),
        };
        if wanting {
            self.refresh(cx);
        }
    }

    /// The first looks at whether a webhook just made or moved is ready.
    fn look_soon(&mut self, cx: &mut Context<Self>) {
        self.soon = Some(cx.spawn(async move |this, cx| {
            for wait in SOON {
                cx.background_executor().timer(wait).await;
                if this.update(cx, |this, cx| this.again(cx)).is_err() {
                    return;
                }
            }
        }));
    }

    /// The section is left: an address shown goes, and so does one that is
    /// still to come.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        let server = self.server.clone();
        (self.session).update(cx, |s, _| s.forget_webhook(&server));
        if (self.waiting.as_ref()).is_some_and(|w| w.kind != Kind::UpdateWebhook) {
            self.set_waiting(None, cx);
        }
        self.soon = None;
        self.done(cx);
    }

    /// Takes the answers, and keeps the address shown at where the server is.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let answer = self.view(cx).and_then(|v| v.community.webhook_answer);
        if let Some(waiting) = &self.waiting
            && let Some((_, ok)) = answer.filter(|(number, _)| *number == waiting.number)
        {
            // A refusal comes as a toast, in the server's words.
            let (kind, number) = (waiting.kind, waiting.number);
            self.set_waiting(None, cx);
            let server = self.server.clone();
            let made = (self.session).update(cx, |s, _| s.take_webhook(&server, number));
            if ok && kind != Kind::RegenerateWebhook {
                self.look_soon(cx);
            }
            match kind {
                Kind::UpdateWebhook if ok => self.edit = None,
                Kind::CreateWebhook | Kind::RegenerateWebhook if ok => {
                    if kind == Kind::CreateWebhook {
                        self.name.update(cx, |f, cx| f.clear(cx));
                    }
                    match made {
                        Some(made) => self.show_made(made, cx),
                        None => toast::show(
                            Toast::danger(
                                "No address came",
                                "Choose New address beside the webhook to get one.",
                            ),
                            cx,
                        ),
                    }
                }
                _ => {}
            }
        }
        let Some(view) = self.view(cx) else {
            return;
        };
        let mut missing: Vec<String> = (view.community.webhooks.iter().flatten())
            .filter(|w| model::find_channel(&view.channels, &w.channel).is_none())
            .map(|w| w.channel.clone())
            .collect();
        missing.dedup();
        let gone = |id: u64| {
            (view.community.webhooks.as_ref()).is_some_and(|list| list.iter().all(|w| w.id != id))
        };
        let (made_gone, edit_gone) = (
            self.made.as_ref().is_some_and(|m| gone(m.webhook.id)),
            self.edit.as_ref().is_some_and(|e| gone(e.id)),
        );
        let only_gone = (self.only.as_ref())
            .is_some_and(|id| model::find_channel(&view.channels, id).is_none());
        if made_gone {
            self.made = None;
        }
        if edit_gone {
            self.edit = None;
        }
        if only_gone {
            self.only = None;
        }
        // Webhooks go with their channel, and nothing says so.
        if missing != self.missing {
            if !missing.is_empty() {
                self.refresh(cx);
            }
            self.missing = missing;
        }
        self.show_address(cx);
    }

    /// Shows the address of a webhook, in place of the form.
    pub(super) fn show_made(&mut self, made: Made, cx: &mut Context<Self>) {
        self.reveal(false, cx);
        self.made = Some(made);
        self.show_address(cx);
        cx.emit(WebhookEvent::Shown);
        cx.notify();
    }

    fn reveal(&mut self, on: bool, cx: &mut Context<Self>) {
        self.revealed = on;
        self.address.update(cx, |f, cx| {
            f.set_revealed(on, cx);
            f.show_start(cx);
        });
        cx.notify();
    }

    /// The address moves with the server's own, and comes with its port.
    fn show_address(&mut self, cx: &mut Context<Self>) {
        let view = self.view(cx);
        let address = (self.made.as_ref().zip(view)).and_then(|(m, v)| m.address(&v.community));
        let text = address.as_ref().map_or("", |a| a.as_str());
        if self.address.read(cx).value() != text {
            self.address.update(cx, |f, cx| {
                f.set_value(text, cx);
                f.show_start(cx);
            });
        }
    }

    fn done(&mut self, cx: &mut Context<Self>) {
        self.made = None;
        self.show_address(cx);
        self.reveal(false, cx);
    }

    /// Sets what is waited for. Its form can't be changed meanwhile, as an
    /// answer closes or empties it.
    fn set_waiting(&mut self, waiting: Option<Waiting>, cx: &mut Context<Self>) {
        let busy = waiting.is_some();
        self.waiting = waiting;
        for field in [&self.name]
            .into_iter()
            .chain(self.edit.as_ref().map(|e| &e.name))
        {
            field.update(cx, |f, cx| f.set_disabled(busy, cx));
        }
        cx.notify();
    }

    fn ask(&mut self, kind: Kind, request: impl FnOnce(u64) -> Request, cx: &mut Context<Self>) {
        if self.waiting.is_some() || self.view(cx).is_none() {
            return;
        }
        let (server, makes_address) = (self.server.clone(), kind != Kind::UpdateWebhook);
        let number =
            (self.session).update(cx, |s, _| s.ask_webhook(&server, makes_address, request));
        let Some(number) = number else {
            let words = "The app is still busy with this server. Try again in a moment.";
            toast::show(Toast::danger("Nothing was sent", words), cx);
            return;
        };
        let patience = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| this.give_up(number, cx));
        });
        let waiting = Waiting {
            number,
            kind,
            _patience: patience,
        };
        self.set_waiting(Some(waiting), cx);
    }

    /// No answer came to this request. It may have been done all the same.
    fn give_up(&mut self, number: u64, cx: &mut Context<Self>) {
        if (self.waiting.as_ref()).is_none_or(|w| w.number != number) {
            return;
        }
        let server = self.server.clone();
        (self.session).update(cx, |s, _| s.forget_webhook(&server));
        self.set_waiting(None, cx);
        self.refresh(cx);
        let words = "It may have been done all the same: look at the list before you try again.";
        toast::show(Toast::danger("The server didn't answer", words), cx);
    }

    /// The channel for a new webhook: the one chosen, if messages can be sent
    /// there. None is taken for it, as the server gets the key of whichever
    /// it is.
    fn chosen(&self, places: &[(String, String)]) -> Option<usize> {
        let id = self.channel.as_ref()?;
        places.iter().position(|(p, _)| p == id)
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let places = self.view(cx).map_or_else(Vec::new, places);
        let at = self.chosen(&places);
        let Some((channel, _)) = at.and_then(|at| places.into_iter().nth(at)) else {
            return;
        };
        if let Ok(name) = webhook::name(self.name.read(cx).value()) {
            let request = |number| Request::CreateWebhook {
                number,
                name,
                channel,
            };
            self.ask(Kind::CreateWebhook, request, cx);
        }
    }

    /// Gives a webhook a new address, once the person agreed.
    pub(super) fn regenerate(&mut self, id: u64, cx: &mut Context<Self>) {
        let request = |number| Request::RegenerateWebhook { number, id };
        self.ask(Kind::RegenerateWebhook, request, cx);
    }

    pub(super) fn start_edit(&mut self, webhook: &Webhook, cx: &mut Context<Self>) {
        let name = Self::name_field(&webhook.name, cx);
        cx.subscribe(&name, |this: &mut Self, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Submit) {
                this.save(cx);
            }
            cx.notify();
        })
        .detach();
        self.edit = Some(Edit {
            id: webhook.id,
            name,
            channel: webhook.channel.clone(),
            was: (webhook.name.clone(), webhook.channel.clone()),
        });
        cx.notify();
    }

    /// Sends what was changed; nothing changed just closes the form.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_ref().filter(|_| self.waiting.is_none()) else {
            return;
        };
        let Ok(name) = webhook::name(edit.name.read(cx).value()) else {
            return;
        };
        let (was_name, was_channel) = &edit.was;
        let name = Some(name).filter(|name| name != was_name);
        let channel = Some(edit.channel.clone()).filter(|channel| channel != was_channel);
        if (self.view(cx)).is_none_or(|v| !Self::may_stay(v, edit)) {
            return;
        }
        if name.is_none() && channel.is_none() {
            self.edit = None;
            cx.notify();
            return;
        }
        let id = edit.id;
        let request = |number| Request::UpdateWebhook {
            number,
            id,
            name,
            channel,
        };
        self.ask(Kind::UpdateWebhook, request, cx);
    }

    /// Whether the channel in the form can be saved: one to move to must
    /// take this person's messages. Staying needs that of nobody, so that a
    /// webhook can be renamed where its keeper can't write.
    fn may_stay(view: &View, edit: &Edit) -> bool {
        model::find_channel(&view.channels, &edit.channel)
            .is_some_and(|c| writes(&c) || edit.channel == edit.was.1)
    }

    fn doing(&self, kind: Kind) -> bool {
        (self.waiting.as_ref()).is_some_and(|w| w.kind == kind)
    }

    // ---- Drawing --------------------------------------------------------------

    /// The name and the channel side by side, unless there is no room.
    /// `blocked`: why the channel chosen won't do.
    fn fields(
        name: &Entity<TextField>,
        channel: Select,
        blocked: Option<String>,
        cx: &App,
    ) -> gpui::Div {
        let field = |label: &'static str, field: AnyElement| {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(sp(140.))
                .gap(sp(6.))
                .child(field_label(label))
                .child(field)
        };
        let typed = name.read(cx).value();
        let error = webhook::name(typed).err().filter(|_| !typed.is_empty());
        div()
            .flex()
            .flex_wrap()
            .items_start()
            .gap(sp(12.))
            .child(
                field("Name", name.clone().into_any_element()).when_some(error, |d, error| {
                    d.child(
                        div()
                            .id("vwebhook-name-error")
                            .role(gpui::Role::Alert)
                            .text_size(theme::TEXT_META)
                            .text_color(theme::DANGER_TEXT)
                            .child(error),
                    )
                }),
            )
            .child(
                field(
                    "Channel",
                    channel.large().label("Channel").into_any_element(),
                )
                .when_some(blocked, |d, why| {
                    d.child(
                        div()
                            .id("vwebhook-channel-error")
                            .role(gpui::Role::Alert)
                            .text_size(theme::TEXT_META)
                            .text_color(theme::DANGER_TEXT)
                            .child(why),
                    )
                }),
            )
    }

    fn form(&self, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let places = places(view);
        if places.is_empty() {
            return meta(
                "A webhook can be made for a channel you can send messages in, and there is none here.",
            )
            .into_any_element();
        }
        let at = self.chosen(&places);
        let (ids, names): (Vec<_>, Vec<_>) = places.into_iter().unzip();
        let busy = self.waiting.is_some();
        let this = cx.entity();
        let channel = Select::new("vwebhook-channel", names, at.unwrap_or(0))
            .when(at.is_none(), |s| s.unset(CHOOSE))
            .disabled(busy)
            .on_change(move |i, _, cx| {
                this.update(cx, |e, cx| {
                    e.channel = ids.get(i).cloned();
                    cx.notify();
                })
            });
        let blocked = (self.channel.as_ref().filter(|_| at.is_none()))
            .map(|id| cant_send(&view.channels, id));
        let ready = webhook::name(self.name.read(cx).value()).is_ok();
        let label = match self.doing(Kind::CreateWebhook) {
            true => "Creating…",
            false => "Create webhook",
        };
        div()
            .flex()
            .flex_col()
            .gap(sp(14.))
            .child(Self::fields(&self.name, channel, blocked, cx))
            .child(
                div().flex().justify_end().child(
                    Button::new("vwebhook-create", label)
                        .primary()
                        .icon("add")
                        .disabled(busy || !ready || at.is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                ),
            )
            .into_any_element()
    }

    fn made(&self, view: &View, made: &Made, cx: &mut Context<Self>) -> AnyElement {
        let id = made.webhook.id;
        // As it is now, should it be renamed or moved meanwhile.
        let now = (view.community.webhooks.iter().flatten())
            .find(|w| w.id == id)
            .unwrap_or(&made.webhook);
        let (name, channel) = (now.name.clone(), place(&view.channels, &now.channel));
        let done = Button::new("vwebhook-done", "Done")
            .small()
            .on_click(cx.listener(|this, _, _, cx| this.done(cx)));
        let body = div().flex().flex_col().gap(sp(12.));
        let Some(address) = made.address(&view.community) else {
            return body
                .child(
                    Alert::new(
                        "info",
                        format!(
                            "{NO_PORT} After that, choose New address in the list below to get the address."
                        ),
                    )
                    .kind(AlertKind::Info)
                    .title(format!("{name} has no working address yet")),
                )
                .child(div().flex().child(done))
                .into_any_element();
        };
        let local = local_warning(view);
        body.child(
            div()
                .flex()
                .flex_col()
                .gap(sp(6.))
                .child(field_label(format!("Address of {name}")))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.))
                        .child(div().flex_1().min_w_0().child(self.address.clone()))
                        .child(
                            reveal_button("vwebhook-reveal", "address", self.revealed)
                                .on_click(cx.listener(|t, _, _, cx| t.reveal(!t.revealed, cx))),
                        )
                        .child(
                            Button::new("vwebhook-copy", "Copy")
                                .primary()
                                .large()
                                .icon("content_copy")
                                .on_click(move |_, _, cx| {
                                    let text = address.as_str().to_owned();
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    let words = "Webhook address copied to the clipboard";
                                    toast::show(Toast::done("Copied", words), cx);
                                }),
                        ),
                ),
        )
        .child(
            meta(format!(
                "Copy it now: it's shown only once. Anyone who has it can post in {channel}, so keep it as safe as a password. If you lose it, choose New address in the list below."
            ))
            .text_color(theme::TEXT_2)
            .id("vwebhook-once")
            .role(gpui::Role::Status),
        )
        .when_some(local, |d, words| {
            d.child(Alert::new("warning", words).kind(AlertKind::Info))
        })
        .child(div().flex().child(done))
        .into_any_element()
    }

    fn list(&self, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let only = self.only.as_deref();
        let words = |text: String| {
            div()
                .py(sp(6.))
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child(text)
                .into_any_element()
        };
        let now = now_ms();
        let rows = match &view.community.webhooks {
            None => match &view.community.webhooks_refused {
                None => vec![words("Loading…".into())],
                Some(why) => vec![
                    div()
                        .id("vwebhooks-failed")
                        .role(gpui::Role::Alert)
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(sp(8.))
                        .child(words(format!("The webhooks couldn't be loaded. {why}")))
                        .child(
                            Button::new("vwebhooks-retry", "Retry")
                                .small()
                                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                        )
                        .into_any_element(),
                ],
            },
            Some(list) => {
                let shown: Vec<_> = (list.iter())
                    .filter(|w| only.is_none_or(|id| w.channel == id))
                    .collect();
                match (shown.is_empty(), only) {
                    (true, None) => vec![words("There are no webhooks yet.".into())],
                    (true, Some(id)) => vec![words(format!(
                        "There are no webhooks in {} yet.",
                        place(&view.channels, id)
                    ))],
                    _ => (shown.into_iter())
                        .map(|w| match &self.edit {
                            Some(edit) if edit.id == w.id => self.edit_row(view, edit, cx),
                            _ => self.row(view, w, now, cx),
                        })
                        .collect(),
                }
            }
        };
        div()
            .flex()
            .flex_col()
            .gap(sp(4.))
            .when_some(only, |d, id| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.))
                        .pb(sp(4.))
                        .child(
                            meta(format!("Only those in {}", place(&view.channels, id)))
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .child(
                            Button::new("vwebhook-all", "Show all channels")
                                .small()
                                .ghost()
                                .on_click(cx.listener(|this, _, _, cx| this.show_all(cx))),
                        ),
                )
            })
            .child(
                div()
                    .id("vwebhooks")
                    .role(gpui::Role::List)
                    .aria_label("Webhooks")
                    .flex()
                    .flex_col()
                    .gap(sp(4.))
                    .children(rows),
            )
            .into_any_element()
    }

    fn row(&self, view: &View, w: &Webhook, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let id = w.id;
        let key = |part: &str| SharedString::from(format!("vwebhook-{part}-{id}"));
        let who = match w.creator == view.board.standing.me {
            true => "you",
            false => view.author_name(w.creator, &w.creator_name),
        };
        let about = format!(
            "{} · Made by {who} · {}",
            place(&view.channels, &w.channel),
            used(w, now)
        );
        // The server gives nobody an address for where they can't write.
        let may = model::find_channel(&view.channels, &w.channel).is_some_and(|c| writes(&c));
        let busy = self.waiting.is_some();
        let (edited, name) = (w.clone(), w.name.clone());
        let (gone, fresh) = (name.clone(), name.clone());
        div()
            .id(key("row"))
            .role(gpui::Role::ListItem)
            .aria_label(format!("{name}, {about}"))
            .flex()
            .flex_col()
            .gap(sp(2.))
            .py(sp(4.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(sp(8.))
                    .min_h(sp(48.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(sp(160.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(name.clone()),
                            )
                            .child(meta(about).truncate()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .max_w_full()
                            .items_center()
                            .gap(sp(8.))
                            .child(
                                IconButton::new(key("edit"), "edit", format!("Edit {name}"))
                                    .medium()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit(&edited, cx);
                                        // This button is gone now.
                                        if let Some(edit) = &this.edit {
                                            let name = edit.name.read(cx).focus_handle(cx);
                                            window.focus(&name, cx);
                                        }
                                    })),
                            )
                            .child(
                                IconButton::new(key("delete"), "delete", format!("Delete {name}"))
                                    .medium()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(WebhookEvent::Delete(id, gone.clone()))
                                    })),
                            )
                            .child(
                                Button::new(key("address"), "New address")
                                    .small()
                                    .disabled(busy || !may)
                                    .title(format!("New address for {name}"))
                                    .when(!may, |b| {
                                        b.why("You can't send messages in this channel")
                                    })
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.emit(WebhookEvent::Regenerate(id, fresh.clone()))
                                    })),
                            ),
                    ),
            )
            .when(!w.ready, |d| {
                d.child(
                    div()
                        .flex()
                        .items_start()
                        .gap(sp(6.))
                        .pb(sp(4.))
                        .child(
                            div().flex_none().child(
                                Icon::new("hourglass_empty")
                                    .size(sp(16.))
                                    .color(theme::TEXT_2),
                            ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme::TEXT_META)
                                .text_color(theme::TEXT_2)
                                .child(format!("{WAITING}. {WAITING_WHY}")),
                        ),
                )
            })
            .into_any_element()
    }

    fn edit_row(&self, view: &View, edit: &Edit, cx: &mut Context<Self>) -> AnyElement {
        let mut places = places(view);
        // Where it is stays a choice, for someone who can't write there.
        let was = &edit.was.1;
        if places.iter().all(|(id, _)| id != was)
            && let Some(c) = model::find_channel(&view.channels, was)
        {
            places.insert(0, (was.clone(), channel_name(&c)));
        }
        let at = places.iter().position(|(id, _)| *id == edit.channel);
        let (ids, names): (Vec<_>, Vec<_>) = places.into_iter().unzip();
        let busy = self.waiting.is_some();
        let this = cx.entity();
        let channel = Select::new("vwebhook-move", names, at.unwrap_or(0))
            .when(at.is_none(), |s| s.unset(CHOOSE))
            .disabled(busy)
            .on_change(move |i, _, cx| {
                this.update(cx, |e, cx| {
                    if let (Some(edit), Some(id)) = (&mut e.edit, ids.get(i)) {
                        edit.channel = id.clone();
                    }
                    cx.notify();
                })
            });
        let blocked = at
            .is_none()
            .then(|| cant_send(&view.channels, &edit.channel));
        let ready = webhook::name(edit.name.read(cx).value()).is_ok();
        let label = match self.doing(Kind::UpdateWebhook) {
            true => "Saving…",
            false => "Save",
        };
        div()
            .flex()
            .flex_col()
            .gap(sp(12.))
            .p(sp(12.))
            .border_1()
            .border_color(theme::BORDER)
            .rounded(theme::RADIUS_PANEL)
            .child(Self::fields(&edit.name, channel, blocked, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(sp(8.))
                    .child(
                        Button::new("vwebhook-cancel", "Cancel")
                            .ghost()
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("vwebhook-save", label)
                            .primary()
                            .disabled(busy || !ready || !Self::may_stay(view, edit))
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .into_any_element()
    }
}

pub(super) fn meta(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(text.into())
}

/// Shows or hides a secret in the field beside it, hidden until asked for as
/// the window may be shared. The caller says what a press does.
pub(super) fn reveal_button(id: &'static str, what: &str, revealed: bool) -> IconButton {
    let (icon, label) = match revealed {
        true => ("visibility_off", format!("Hide {what}")),
        false => ("visibility", format!("Reveal {what}")),
    };
    IconButton::new(id, icon, label).medium()
}

impl Render for WebhookEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view(cx).cloned() else {
            return div();
        };
        let port = view.community.integrations_port.is_some();
        let page = div().flex().flex_col().gap(sp(16.));
        // First on the page, to be seen in a small window too.
        let (page, form) = match &self.made {
            Some(made) => {
                let made = card("Webhook address", self.made(&view, made, cx));
                (page.child(made), None)
            }
            None => (page, Some(card("Make a webhook", self.form(&view, cx)))),
        };
        page.child(
            div().text_color(theme::TEXT_2).child(
                "A webhook lets another program, such as GitHub or Grafana, post messages in a channel.",
            ),
        )
        .child(Alert::new("info", READS).kind(AlertKind::Info))
        .when(!port && form.is_some(), |d| {
            d.child(Alert::new("warning", NO_PORT).kind(AlertKind::Info))
        })
        .children(form)
        .child(card("Webhooks", self.list(&view, cx)))
    }
}

/// Asks for the lists again now and then where they are wanting, for as long
/// as this is kept, when the page can be seen.
pub(super) fn watch(
    hooks: Option<&Entity<WebhookEditor>>,
    bots: Option<&Entity<BotEditor>>,
    cx: &mut Context<VoiceScreen>,
) -> Task<()> {
    let (hooks, bots) = (hooks.map(Entity::downgrade), bots.map(Entity::downgrade));
    cx.spawn(async move |screen, cx| {
        loop {
            cx.background_executor().timer(AGAIN).await;
            let there = screen.update(cx, |screen, cx| {
                if screen.on_top(cx) {
                    if let Some(hooks) = hooks.as_ref().and_then(|h| h.upgrade()) {
                        hooks.read(cx).again(cx);
                    }
                    if let Some(bots) = bots.as_ref().and_then(|b| b.upgrade()) {
                        bots.read(cx).again(cx);
                    }
                }
            });
            if there.is_err() {
                return;
            }
        }
    })
}

impl VoiceScreen {
    /// Opens Server settings at one channel's webhooks.
    pub(super) fn open_webhooks(
        &mut self,
        channel: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let address = self.session.read(cx).viewed_address();
        self.open_server_settings(&address, Some(Section::Integrations), window, cx);
        let editor = self
            .server_settings
            .as_ref()
            .and_then(|p| p.webhooks.clone());
        if let Some(editor) = editor {
            editor.update(cx, |e, cx| e.focus_on(channel, cx));
        }
    }

    pub(super) fn webhook_event(&mut self, event: &WebhookEvent, cx: &mut Context<Self>) {
        match event {
            WebhookEvent::Regenerate(id, name) => self.open_confirm(
                Confirm {
                    title: "New address".into(),
                    body: format!(
                        "Give {name} a new address? The one it has stops working at once, so every program that posts with it needs the new one."
                    )
                    .into(),
                    label: "New address".into(),
                },
                ConfirmRun::RegenerateWebhook(*id),
                cx,
            ),
            WebhookEvent::Delete(id, name) => self.open_confirm(
                Confirm {
                    title: "Delete webhook".into(),
                    body: format!(
                        "Delete {name}? Its address stops working at once. The messages it posted stay."
                    )
                    .into(),
                    label: "Delete".into(),
                },
                ConfirmRun::DeleteWebhook(*id),
                cx,
            ),
            WebhookEvent::Shown => {
                if let Some(page) = &self.server_settings {
                    page.scroll.set_offset(Default::default());
                }
            }
        }
    }

    pub(super) fn regenerate_webhook(&mut self, id: u64, cx: &mut Context<Self>) {
        let editor = (self.server_settings.as_ref()).and_then(|p| p.webhooks.clone());
        if let Some(editor) = editor {
            editor.update(cx, |e, cx| e.regenerate(id, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::fixtures::{self, COMMS};
    use crate::state::{AppState, Mode};
    use gpui::{TestAppContext, VisualTestContext};
    use invid_core::{invite::PublicAddress, session::Update};

    const TOKEN: &str = "Vq3xJ0aWm-7tYbLr_2KdNgVq3xJ0aWm-7tYbLr_2Kd9";

    fn open<'a>(
        state: &str,
        channel: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<VoiceScreen>,
        Entity<WebhookEditor>,
        &'a mut VisualTestContext,
    ) {
        cx.update(crate::ui::init);
        let session = cx.update(|cx| fixtures::session(state, cx));
        let (screen, cx) = cx.add_window_view(|window, cx| VoiceScreen::new(session, window, cx));
        cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_webhooks(channel.into(), window, cx);
            let page = s.server_settings.as_ref().expect("the page");
            assert_eq!(page.section, Section::Integrations);
            page.webhooks.clone().expect("the section")
        });
        cx.run_until_parked();
        (screen, editor, cx)
    }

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

    /// The number of the last webhook request sent.
    fn last(screen: &Entity<VoiceScreen>, cx: &App) -> Option<u64> {
        (requests(screen, cx).iter().rev()).find_map(|r| match r {
            Request::CreateWebhook { number, .. }
            | Request::UpdateWebhook { number, .. }
            | Request::RegenerateWebhook { number, .. } => Some(*number),
            _ => None,
        })
    }

    fn requests(screen: &Entity<VoiceScreen>, cx: &App) -> Vec<Request> {
        let live = screen.read(cx).session.read(cx).connection(COMMS).unwrap();
        live.requests.borrow().clone()
    }

    /// The server's view changes, as the connection tells it.
    fn update(
        screen: &Entity<VoiceScreen>,
        cx: &mut VisualTestContext,
        change: impl FnOnce(&mut View),
    ) {
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let mut view = s.connection(COMMS).unwrap().view.clone().unwrap();
                change(&mut view);
                s.apply(COMMS, Some(Update::Ready(view)), cx);
            })
        });
        cx.run_until_parked();
    }

    fn answer(screen: &Entity<VoiceScreen>, number: u64, ok: bool, cx: &mut VisualTestContext) {
        update(screen, cx, |v| {
            v.community.webhook_answer = Some((number, ok))
        });
    }

    /// The webhook with the id `n` after the first, with its address.
    fn hook(view: &View, n: u64) -> Made {
        let mut hook = view.community.webhooks.as_ref().unwrap()[0].clone();
        hook.id = (1 << 52) + n;
        Made::new(hook, TOKEN).unwrap()
    }

    /// The request of this number made a webhook.
    fn made(screen: &Entity<VoiceScreen>, number: u64, n: u64, cx: &mut VisualTestContext) {
        update(screen, cx, |v| {
            let made = hook(v, n);
            let list = v.community.webhooks.as_mut().unwrap();
            if list.iter().all(|w| w.id != made.webhook.id) {
                list.push(made.webhook.clone());
            }
            v.community.webhook_answer = Some((number, true));
            v.community.made_webhook = Some((number, made));
        });
    }

    /// Whether the session still has an address in its view.
    fn held(screen: &Entity<VoiceScreen>, cx: &App) -> bool {
        let live = screen.read(cx).session.read(cx).connection(COMMS);
        live.and_then(|l| l.view.as_ref())
            .is_some_and(|v| v.community.made_webhook.is_some())
    }

    fn shown(editor: &Entity<WebhookEditor>, cx: &App) -> String {
        let e = editor.read(cx);
        assert_eq!(e.made.is_none(), e.address.read(cx).value().is_empty());
        e.address.read(cx).value().to_owned()
    }

    /// The channels after deploys was deleted: alerts and Lobby.
    fn without_deploys() -> std::sync::Arc<Vec<Row>> {
        let alerts = Row::Text {
            id: "alerts".into(),
            name: "alerts".into(),
            details: invid_core::sidebar::Details {
                can_send_text: true,
                ..Default::default()
            },
            can_send: true,
        };
        vec![alerts, fixtures::voice_row("lobby", "Lobby", true)].into()
    }

    /// Types a name and presses Create; the request's number.
    fn create(
        screen: &Entity<VoiceScreen>,
        editor: &Entity<WebhookEditor>,
        cx: &mut VisualTestContext,
    ) -> u64 {
        editor.update(cx, |e, cx| {
            e.name.update(cx, |f, cx| f.set_value("Deploys", cx));
            e.create(cx);
            assert!(e.waiting.is_some());
        });
        cx.update(|_, cx| last(screen, cx)).unwrap()
    }

    fn sent(screen: &Entity<VoiceScreen>, what: &str, cx: &mut VisualTestContext) -> usize {
        screen.read_with(cx, |s, cx| {
            let live = s.session.read(cx).connection(COMMS).unwrap();
            live.sent.borrow().iter().filter(|k| **k == what).count()
        })
    }

    #[test]
    fn webhooks_say_when_they_were_used() {
        let mut view = fixtures::server_view();
        assert!(!may_manage(&view));
        view.board.standing.admin = true;
        assert!(!may_manage(&view));
        view.community.server.features.push(FEATURE.into());
        assert!(may_manage(&view));
        view.board.standing.admin = false;
        assert!(!may_manage(&view));
        view.board.standing.permissions = vec![MANAGE.into()];
        assert!(may_manage(&view));

        let mut hook = Webhook {
            id: 1 << 52,
            name: "CI".into(),
            channel: "c".into(),
            creator: 1,
            creator_name: "ana".into(),
            created_at: 0,
            last_used: None,
            ready: true,
        };
        assert_eq!(used(&hook, 60_000), "Never used");
        hook.last_used = Some(0);
        assert_eq!(used(&hook, 120_000), "Last used 2 minutes ago");
    }

    #[gpui::test]
    fn an_address_is_shown_once_made_and_follows_the_server(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 1);
        let shown = |cx: &mut VisualTestContext| {
            editor.read_with(cx, |e, cx| e.address.read(cx).value().to_owned())
        };
        // Nothing without a name, and one request however often it is pressed.
        editor.update(cx, |e, cx| {
            e.create(cx);
            assert!(e.waiting.is_none());
            e.name.update(cx, |f, cx| f.set_value(" Deploys ", cx));
            e.create(cx);
            e.create(cx);
        });
        assert_eq!(sent(&screen, "create webhook", cx), 1);
        // Nothing can be typed meanwhile, to be thrown away by the answer.
        editor.read_with(cx, |e, cx| assert!(e.name.read(cx).is_disabled()));
        // Refused: what was typed stays.
        let first = cx.update(|_, cx| last(&screen, cx)).unwrap();
        answer(&screen, first, false, cx);
        editor.update(cx, |e, cx| {
            assert!(e.made.is_none() && e.waiting.is_none());
            assert_eq!(e.name.read(cx).value(), " Deploys ");
            assert!(!e.name.read(cx).is_disabled());
            e.create(cx);
        });
        let second = cx.update(|_, cx| last(&screen, cx)).unwrap();
        assert_ne!(first, second);
        made(&screen, second, 9, cx);
        let id = (1_u64 << 52) + 9;
        let at = |host: &str, port: u16| format!("https://{host}:{port}/api/webhooks/{id}/{TOKEN}");
        assert_eq!(shown(cx), at("voice.example.com", 9989));
        editor.read_with(cx, |e, cx| assert_eq!(e.name.read(cx).value(), ""));
        // The port changes, goes and comes back.
        say(&screen, cx, |v| v.community.integrations_port = Some(8443));
        assert_eq!(shown(cx), at("voice.example.com", 8443));
        say(&screen, cx, |v| v.community.integrations_port = None);
        assert_eq!(shown(cx), "");
        say(&screen, cx, |v| v.community.integrations_port = Some(9989));
        assert_eq!(shown(cx), at("voice.example.com", 9989));
        // Deleted, here or by someone else: its address goes.
        say(&screen, cx, |v| {
            v.community.webhooks.as_mut().unwrap().pop();
        });
        assert_eq!(shown(cx), "");
        editor.read_with(cx, |e, _| assert!(e.made.is_none()));
    }

    #[gpui::test]
    fn a_new_address_and_deleting_are_asked_about(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "deploys", cx);
        let id = 1 << 52;
        for (event, run, what) in [
            (
                WebhookEvent::Regenerate(id, "GitHub".into()),
                ConfirmRun::RegenerateWebhook(id),
                "regenerate webhook",
            ),
            (
                WebhookEvent::Delete(id, "GitHub".into()),
                ConfirmRun::DeleteWebhook(id),
                "delete webhook",
            ),
        ] {
            editor.update(cx, |_, cx| cx.emit(event));
            cx.run_until_parked();
            screen.read_with(cx, |s, _| {
                assert_eq!(s.confirm.as_ref().map(|(_, r)| r), Some(&run));
            });
            assert_eq!(sent(&screen, what, cx), 0);
            screen.update_in(cx, |s, window, cx| s.run_confirm(window, cx));
            cx.run_until_parked();
            assert_eq!(sent(&screen, what, cx), 1);
            screen.read_with(cx, |s, _| assert!(s.confirm.is_none()));
        }
        // The question goes with the page.
        screen.update_in(cx, |s, window, cx| {
            s.webhook_event(&WebhookEvent::Delete(id, "GitHub".into()), cx);
            s.close_server_settings(window, cx);
            assert!(s.confirm.is_none());
        });
    }

    #[gpui::test]
    fn only_what_changed_is_saved(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        let hook = editor.read_with(cx, |e, cx| {
            assert_eq!(e.only.as_deref(), Some("alerts"));
            e.view(cx).unwrap().community.webhooks.as_ref().unwrap()[1].clone()
        });
        let id = hook.id;
        let updates = |cx: &mut VisualTestContext| {
            let all = cx.update(|_, cx| requests(&screen, cx));
            (all.into_iter())
                .filter_map(|r| match r {
                    Request::UpdateWebhook {
                        id, name, channel, ..
                    } => Some((id, name, channel)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        editor.update(cx, |e, cx| {
            e.start_edit(&hook, cx);
            e.save(cx);
            assert!(e.edit.is_none() && e.waiting.is_none());
            e.start_edit(&hook, cx);
            e.edit.as_mut().unwrap().channel = "deploys".into();
        });
        assert_eq!(updates(cx), []);
        // Renamed by someone else meanwhile: that stays.
        update(&screen, cx, |v| {
            v.community.webhooks.as_mut().unwrap()[1].name = "Theirs".into();
        });
        editor.update(cx, |e, cx| {
            e.save(cx);
            let edit = e.edit.as_ref().unwrap();
            assert!(edit.name.read(cx).is_disabled());
        });
        let moved = (id, None, Some("deploys".to_owned()));
        assert_eq!(updates(cx), std::slice::from_ref(&moved));
        let number = cx.update(|_, cx| last(&screen, cx)).unwrap();
        answer(&screen, number, false, cx);
        editor.update(cx, |e, cx| {
            e.save(cx);
        });
        assert_eq!(updates(cx), [moved.clone(), moved]);
        let number = cx.update(|_, cx| last(&screen, cx)).unwrap();
        answer(&screen, number, true, cx);
        editor.read_with(cx, |e, _| assert!(e.edit.is_none()));
        // The other way round, moved by someone else.
        editor.update(cx, |e, cx| e.start_edit(&hook, cx));
        update(&screen, cx, |v| {
            v.community.webhooks.as_mut().unwrap()[1].channel = "deploys".into();
        });
        editor.update(cx, |e, cx| {
            let name = e.edit.as_ref().unwrap().name.clone();
            name.update(cx, |f, cx| f.set_value("Mine", cx));
            e.save(cx);
        });
        assert_eq!(updates(cx)[2], (id, Some("Mine".into()), None));
    }

    #[gpui::test]
    fn an_address_is_kept_no_longer_than_it_is_shown(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        let forgotten = |cx: &mut VisualTestContext| {
            let all = cx.update(|_, cx| requests(&screen, cx));
            (all.into_iter())
                .filter_map(|r| match r {
                    Request::ForgetWebhook(number) => Some(number),
                    _ => None,
                })
                .next_back()
        };
        // Handed over at once: only the page has it.
        let number = create(&screen, &editor, cx);
        made(&screen, number, 9, cx);
        assert!(cx.update(|_, cx| !shown(&editor, cx).is_empty() && !held(&screen, cx)));
        assert_eq!(forgotten(cx), Some(number));
        // A view from before the connection dropped it too.
        made(&screen, number, 9, cx);
        assert!(cx.update(|_, cx| !held(&screen, cx)));
        // Done.
        editor.update(cx, |e, cx| e.done(cx));
        assert_eq!(cx.update(|_, cx| shown(&editor, cx)), "");
        // Another section, with one shown and with one on the way.
        let number = create(&screen, &editor, cx);
        made(&screen, number, 10, cx);
        assert_ne!(cx.update(|_, cx| shown(&editor, cx)), "");
        screen.update(cx, |s, cx| s.show_section(Section::Bans, cx));
        assert_eq!(cx.update(|_, cx| shown(&editor, cx)), "");
        screen.update(cx, |s, cx| s.show_section(Section::Integrations, cx));
        let number = create(&screen, &editor, cx);
        screen.update(cx, |s, cx| s.show_section(Section::Bans, cx));
        assert_eq!(forgotten(cx), Some(number));
        made(&screen, number, 11, cx);
        assert_eq!(cx.update(|_, cx| shown(&editor, cx)), "");
        assert!(cx.update(|_, cx| !held(&screen, cx)));
        // The page closed.
        screen.update(cx, |s, cx| s.show_section(Section::Integrations, cx));
        let number = create(&screen, &editor, cx);
        made(&screen, number, 12, cx);
        assert_ne!(cx.update(|_, cx| shown(&editor, cx)), "");
        screen.update_in(cx, |s, window, cx| s.close_server_settings(window, cx));
        assert_eq!(cx.update(|_, cx| shown(&editor, cx)), "");
    }

    #[gpui::test]
    fn an_address_goes_with_its_connection_and_its_server(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        // Reconnecting keeps the view, without the address on its way.
        let number = create(&screen, &editor, cx);
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let view = s.fixture_view(COMMS).unwrap();
                view.community.made_webhook = Some((number, hook(view, 9)));
                s.apply(COMMS, Some(Update::Reconnecting(1)), cx);
            })
        });
        cx.run_until_parked();
        assert!(cx.update(|_, cx| !held(&screen, cx)));
        assert_eq!(cx.update(|_, cx| shown(&editor, cx)), "");
        screen.read_with(cx, |s, _| assert!(s.server_settings.is_none()));
        // Another server on screen.
        update(&screen, cx, |_| {});
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_webhooks("alerts".into(), window, cx);
            let page = s.server_settings.as_ref().unwrap();
            page.webhooks.clone().unwrap()
        });
        let number = create(&screen, &editor, cx);
        made(&screen, number, 9, cx);
        assert_ne!(cx.update(|_, cx| shown(&editor, cx)), "");
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let other = (s.saved.iter().map(|s| s.address.clone())).find(|a| a != COMMS);
                s.view_server(&other.expect("another server"), cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| shown(&editor, cx)), "");
        assert!(cx.update(|_, cx| !held(&screen, cx)));
    }

    #[gpui::test]
    fn an_answer_is_only_its_own_requests(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        let first = create(&screen, &editor, cx);
        let editor = screen.update_in(cx, |s, window, cx| {
            s.close_server_settings(window, cx);
            s.open_webhooks("alerts".into(), window, cx);
            let page = s.server_settings.as_ref().unwrap();
            page.webhooks.clone().unwrap()
        });
        let second = create(&screen, &editor, cx);
        // The closed page's answer is not this one's.
        made(&screen, first, 8, cx);
        editor.read_with(cx, |e, _| assert!(e.made.is_none() && e.waiting.is_some()));
        made(&screen, second, 9, cx);
        editor.read_with(cx, |e, _| {
            assert_eq!(e.made.as_ref().unwrap().webhook.id, (1 << 52) + 9);
            assert!(e.waiting.is_none());
        });
    }

    #[gpui::test]
    fn no_answer_is_not_waited_for_without_end(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        let number = create(&screen, &editor, cx);
        cx.executor().advance_clock(PATIENCE);
        cx.run_until_parked();
        editor.read_with(cx, |e, cx| {
            assert!(e.waiting.is_none());
            assert!(!e.name.read(cx).is_disabled());
            assert_eq!(e.name.read(cx).value(), "Deploys");
        });
        // Too late.
        made(&screen, number, 9, cx);
        editor.read_with(cx, |e, _| assert!(e.made.is_none()));
        assert!(cx.update(|_, cx| !held(&screen, cx)));
        // Not sent: nothing is waited for.
        screen.update(cx, |s, cx| {
            let session = s.session.read(cx);
            session.connection(COMMS).unwrap().full.set(true);
        });
        editor.update(cx, |e, cx| {
            e.create(cx);
            assert!(e.waiting.is_none());
        });
    }

    #[gpui::test]
    fn a_webhook_goes_only_in_a_channel_that_was_picked(cx: &mut TestAppContext) {
        let (screen, _, cx) = open("server-settings-webhooks", "alerts", cx);
        // From Server settings, not from a channel's menu.
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_server_settings(COMMS, Some(Section::Integrations), window, cx);
            let page = s.server_settings.as_ref().unwrap();
            page.webhooks.clone().unwrap()
        });
        cx.run_until_parked();
        let before = sent(&screen, "create webhook", cx);
        let name = editor.update_in(cx, |e, window, cx| {
            assert_eq!(e.channel, None);
            assert_eq!(e.chosen(&places(e.view(cx).unwrap())), None);
            let focus = e.name.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            e.name.clone()
        });
        name.update(cx, |f, cx| f.set_value("Deploys", cx));
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(&screen, "create webhook", cx), before);
        editor.update(cx, |e, _| e.channel = Some("alerts".into()));
        cx.simulate_keystrokes("enter");
        assert_eq!(sent(&screen, "create webhook", cx), before + 1);
    }

    #[gpui::test]
    fn no_other_channel_takes_the_place_of_the_one_chosen(cx: &mut TestAppContext) {
        // Opened at one this person can see and not write in.
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        let lobby = editor.update(cx, |e, cx| {
            let list = e.view(cx).unwrap().community.webhooks.as_ref().unwrap();
            let lobby = list.iter().find(|w| w.name == "Server status").unwrap();
            lobby.channel.clone()
        });
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_webhooks(lobby.clone(), window, cx);
            let page = s.server_settings.as_ref().unwrap();
            page.webhooks.clone().unwrap()
        });
        let try_create = |channel: Option<&str>, cx: &mut VisualTestContext| {
            let before = sent(&screen, "create webhook", cx);
            editor.update(cx, |e, cx| {
                e.channel = channel.map(Into::into).or(e.channel.take());
                e.name.update(cx, |f, cx| f.set_value("Deploys", cx));
                e.create(cx);
            });
            sent(&screen, "create webhook", cx) - before
        };
        editor.read_with(cx, |e, cx| {
            let view = e.view(cx).unwrap();
            assert_eq!(e.chosen(&places(view)), None);
            assert_eq!(e.channel.as_ref(), Some(&lobby));
            let why = cant_send(&view.channels, &lobby);
            assert!(why.starts_with("You can't send messages in"), "{why}");
        });
        assert_eq!(try_create(None, cx), 0);
        // Chosen, and gone before Create.
        editor.update(cx, |e, _| e.channel = Some("deploys".into()));
        update(&screen, cx, |v| {
            v.channels = without_deploys();
        });
        assert_eq!(try_create(None, cx), 0);
        assert_eq!(try_create(Some("alerts"), cx), 1);
        let number = cx.update(|_, cx| last(&screen, cx)).unwrap();
        answer(&screen, number, false, cx);

        // The same when one is moved; staying where it is is no choice.
        let hook = editor.read_with(cx, |e, cx| {
            let list = e.view(cx).unwrap().community.webhooks.as_ref().unwrap();
            list.iter().find(|w| w.channel == "alerts").unwrap().clone()
        });
        editor.update(cx, |e, cx| {
            e.start_edit(&hook, cx);
            for channel in ["deploys", "lobby"] {
                e.edit.as_mut().unwrap().channel = channel.into();
                e.save(cx);
                assert!(e.edit.is_some() && e.waiting.is_none(), "{channel}");
            }
            let mut stays = hook.clone();
            stays.channel = "lobby".into();
            e.start_edit(&stays, cx);
            let name = e.edit.as_ref().unwrap().name.clone();
            name.update(cx, |f, cx| f.set_value("Renamed", cx));
            e.save(cx);
            assert!(e.waiting.is_some());
        });
    }

    #[gpui::test]
    fn the_list_is_asked_for_again_when_a_channel_goes(cx: &mut TestAppContext) {
        let (screen, _, cx) = open("server-settings-webhooks", "alerts", cx);
        let before = sent(&screen, "list webhooks", cx);
        for _ in 0..2 {
            update(&screen, cx, |v| {
                v.channels = without_deploys();
            });
        }
        assert_eq!(sent(&screen, "list webhooks", cx), before + 1);
    }

    #[test]
    fn an_address_of_no_use_elsewhere_is_said_to_be() {
        let mut view = fixtures::server_view();
        view.community.reached = Some(invid_core::invite::Reached {
            host: "voice.example.com".into(),
            port: 9987,
            fingerprint: [0; 32],
        });
        assert_eq!(local_warning(&view), None);
        for host in ["192.168.1.20", "voice.lan"] {
            view.community.server.address = Some(PublicAddress {
                host: host.into(),
                port: 9987,
            });
            let words = local_warning(&view).unwrap();
            assert!(words.contains("owner") && words.contains(host), "{words}");
        }
        // Reached at home, with an address for everyone else.
        view.community.reached.as_mut().unwrap().host = "192.168.1.20".into();
        view.community.server.address.as_mut().unwrap().host = "voice.example.com".into();
        assert_eq!(local_warning(&view), None);
        view.community.server.address = None;
        assert!(
            local_warning(&view)
                .unwrap()
                .starts_with("You're connected as 192.168.1.20")
        );
    }

    #[gpui::test]
    fn the_list_is_asked_for_again_while_one_waits_for_its_key(cx: &mut TestAppContext) {
        let (screen, _, cx) = open("server-settings-webhooks", "alerts", cx);
        let wait = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(AGAIN);
            cx.run_until_parked();
        };
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 2);
        // Nor while Messages covers the page.
        let app = cx.update(|_, cx| cx.new(|_| AppState::default()));
        screen.update(cx, |s, cx| s.follow_app(app.clone(), cx));
        app.update(cx, |a, cx| {
            a.mode = Mode::Messages;
            cx.notify();
        });
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 2);
        app.update(cx, |a, cx| {
            a.mode = Mode::Voice;
            cx.notify();
        });
        // Not on another section, nor once every one is ready.
        screen.update(cx, |s, cx| s.show_section(Section::Bans, cx));
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 2);
        screen.update(cx, |s, cx| s.show_section(Section::Integrations, cx));
        assert_eq!(sent(&screen, "list webhooks", cx), 3);
        say(&screen, cx, |v| {
            for w in v.community.webhooks.iter_mut().flatten() {
                w.ready = true;
            }
        });
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 3);
        // One that never came is; one that was refused waits for Retry.
        say(&screen, cx, |v| v.community.webhooks = None);
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 4);
        say(&screen, cx, |v| {
            v.community.webhooks_refused = Some("Busy.".into());
        });
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), 4);
    }

    #[gpui::test]
    fn a_webhook_just_made_is_looked_at_within_seconds(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-webhooks", "alerts", cx);
        // Every other one is ready, so only the new one is waited for.
        let ready = |cx: &mut VisualTestContext| {
            say(&screen, cx, |v| {
                for w in v.community.webhooks.iter_mut().flatten() {
                    w.ready = true;
                }
            })
        };
        let wait = |cx: &mut VisualTestContext| {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        };
        ready(cx);
        let number = create(&screen, &editor, cx);
        made(&screen, number, 9, cx);
        say(&screen, cx, |v| {
            let list = v.community.webhooks.as_mut().unwrap();
            list.last_mut().unwrap().ready = false;
        });
        let before = sent(&screen, "list webhooks", cx);
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), before + 1);
        wait(cx);
        assert_eq!(sent(&screen, "list webhooks", cx), before + 2);
        // Once it is ready, no more.
        ready(cx);
        for _ in 0..8 {
            wait(cx);
        }
        assert_eq!(sent(&screen, "list webhooks", cx), before + 2);
    }
}
