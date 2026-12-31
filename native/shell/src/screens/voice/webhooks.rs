//! Server settings, Integrations: makes webhooks, shows the address of one
//! just made, and lists, changes and deletes those there are.
use super::{
    bookmarks::card,
    invites::channel_name,
    model,
    screen::{ConfirmRun, VoiceScreen, field_label},
    server_settings::{Asked, Section},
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
    webhook::{self, FEATURE, MANAGE, Made, Webhook},
};
use std::time::Duration;

/// How often the list is asked for again while a webhook in it waits for its
/// channel's key: the server doesn't say when it has come.
const AGAIN: Duration = Duration::from_secs(10);

const READS: &str = "This server encrypts the messages a webhook posts, so it can read what is written in a channel that has one.";
const NO_PORT: &str = "This server doesn't take messages from other programs yet. Whoever runs it has to turn on the integrations port in the web panel.";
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
}

pub struct WebhookEditor {
    session: Entity<VoiceSession>,
    name: Entity<TextField>,
    channel: Option<String>,
    /// Only the webhooks of this channel are listed, whose menu opened this.
    only: Option<String>,
    waiting: Option<(Kind, Asked)>,
    made: Option<Made>,
    /// The address of `made`, to select and copy.
    address: Entity<TextField>,
    edit: Option<Edit>,
}

impl EventEmitter<WebhookEvent> for WebhookEditor {}

impl WebhookEditor {
    pub fn new(session: Entity<VoiceSession>, cx: &mut Context<Self>) -> Self {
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
                .read_only()
        });
        let this = Self {
            session,
            name,
            channel: None,
            only: None,
            waiting: None,
            made: None,
            address,
            edit: None,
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
        self.session.read(cx).request(Request::ListWebhooks);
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

    /// Asks for the list again now and then while one in it isn't ready.
    pub(super) fn watch(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AGAIN).await;
                let there = this.update(cx, |this, cx| {
                    let view = this.session.read(cx).connected_view();
                    let list = view.and_then(|v| v.community.webhooks.as_ref());
                    if list.is_some_and(|list| list.iter().any(|w| !w.ready)) {
                        this.refresh(cx);
                    }
                });
                if there.is_err() {
                    return;
                }
            }
        })
    }

    /// Takes the answers, and keeps the address shown at where the server is.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let view = self.session.read(cx).connected_view();
        if let Some((kind, asked)) = self.waiting
            && let Some(ok) = asked.answered(view, kind)
        {
            // A refusal comes as a toast, in the server's words.
            let made = view.and_then(|v| v.community.made_webhook.clone());
            self.waiting = None;
            match kind {
                Kind::UpdateWebhook if ok => self.edit = None,
                Kind::CreateWebhook | Kind::RegenerateWebhook if ok => {
                    if kind == Kind::CreateWebhook {
                        self.name.update(cx, |f, cx| f.clear(cx));
                    }
                    if let Some(made) = made {
                        self.show_made(made, cx);
                    }
                }
                _ => {}
            }
            return;
        }
        let Some(view) = view else {
            return;
        };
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
        self.show_address(cx);
    }

    /// Shows the address of a webhook, in place of the form.
    pub(super) fn show_made(&mut self, made: Made, cx: &mut Context<Self>) {
        self.made = Some(made);
        self.show_address(cx);
        cx.emit(WebhookEvent::Shown);
        cx.notify();
    }

    /// The address moves with the server's own, and comes with its port.
    fn show_address(&mut self, cx: &mut Context<Self>) {
        let view = self.session.read(cx).connected_view();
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
        cx.notify();
    }

    fn ask(&mut self, kind: Kind, request: Request, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let Some(view) = session.connected_view().filter(|_| self.waiting.is_none()) else {
            return;
        };
        self.waiting = Some((kind, Asked::now(view)));
        session.request(request);
        cx.notify();
    }

    /// The channel chosen for a new webhook, or the first there is.
    fn chosen(&self, places: &[(String, String)]) -> usize {
        let at = |id: &String| places.iter().position(|(p, _)| p == id);
        self.channel.as_ref().and_then(at).unwrap_or(0)
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let session = self.session.read(cx);
        let places = session.connected_view().map_or_else(Vec::new, places);
        let at = self.chosen(&places);
        let Some((channel, _)) = places.into_iter().nth(at) else {
            return;
        };
        if let Ok(name) = webhook::name(self.name.read(cx).value()) {
            let request = Request::CreateWebhook { name, channel };
            self.ask(Kind::CreateWebhook, request, cx);
        }
    }

    /// Gives a webhook a new address, once the person agreed.
    pub(super) fn regenerate(&mut self, id: u64, cx: &mut Context<Self>) {
        self.ask(Kind::RegenerateWebhook, Request::RegenerateWebhook(id), cx);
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
        let view = self.session.read(cx).connected_view();
        let was = (view.and_then(|v| v.community.webhooks.as_ref()))
            .and_then(|list| list.iter().find(|w| w.id == edit.id));
        let Some(was) = was else {
            return;
        };
        let name = Some(name).filter(|name| *name != was.name);
        let channel = Some(edit.channel.clone()).filter(|channel| *channel != was.channel);
        if name.is_none() && channel.is_none() {
            self.edit = None;
            cx.notify();
            return;
        }
        let request = Request::UpdateWebhook {
            id: was.id,
            name,
            channel,
        };
        self.ask(Kind::UpdateWebhook, request, cx);
    }

    fn doing(&self, kind: Kind) -> bool {
        self.waiting.is_some_and(|(on, _)| on == kind)
    }

    // ---- Drawing --------------------------------------------------------------

    /// The name and the channel side by side, unless there is no room.
    fn fields(name: &Entity<TextField>, channel: Select, cx: &App) -> gpui::Div {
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
            .child(field(
                "Channel",
                channel.large().label("Channel").into_any_element(),
            ))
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
        let channel = Select::new("vwebhook-channel", names, at).on_change(move |i, _, cx| {
            this.update(cx, |e, cx| {
                e.channel = ids.get(i).cloned();
                cx.notify();
            })
        });
        let ready = webhook::name(self.name.read(cx).value()).is_ok();
        let label = match self.doing(Kind::CreateWebhook) {
            true => "Creating…",
            false => "Create webhook",
        };
        div()
            .flex()
            .flex_col()
            .gap(sp(14.))
            .child(Self::fields(&self.name, channel, cx))
            .child(
                div().flex().justify_end().child(
                    Button::new("vwebhook-create", label)
                        .primary()
                        .icon("add")
                        .disabled(busy || !ready)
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
        // Where the server gave its address, that is used and not the one
        // dialled.
        let local = (view.community.reached.as_ref())
            .filter(|r| r.is_local() && view.community.server.address.is_none());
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
        .when_some(local, |d, at| {
            d.child(
                Alert::new(
                    "warning",
                    format!(
                        "You're connected as {}, which only works on your own network. Connect with the server's public address to get an address that programs elsewhere can post to.",
                        at.host
                    ),
                )
                .kind(AlertKind::Info),
            )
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
            None => vec![words("Loading…".into())],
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
                            Some(edit) if edit.id == w.id => self.edit_row(view, w, edit, cx),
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
                                    .title(match may {
                                        true => format!("New address for {name}"),
                                        false => "You can't send messages in this channel".into(),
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

    fn edit_row(
        &self,
        view: &View,
        w: &Webhook,
        edit: &Edit,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut places = places(view);
        // Where it is stays a choice, for someone who can't write there.
        if places.iter().all(|(id, _)| *id != w.channel) {
            places.insert(0, (w.channel.clone(), place(&view.channels, &w.channel)));
        }
        let at = (places.iter().position(|(id, _)| *id == edit.channel)).unwrap_or(0);
        let (ids, names): (Vec<_>, Vec<_>) = places.into_iter().unzip();
        let this = cx.entity();
        let channel = Select::new("vwebhook-move", names, at).on_change(move |i, _, cx| {
            this.update(cx, |e, cx| {
                if let (Some(edit), Some(id)) = (&mut e.edit, ids.get(i)) {
                    edit.channel = id.clone();
                }
                cx.notify();
            })
        });
        let busy = self.waiting.is_some();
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
            .child(Self::fields(&edit.name, channel, cx))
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
                            .disabled(busy || !ready)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .into_any_element()
    }
}

fn meta(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(text.into())
}

impl Render for WebhookEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.session.read(cx).connected_view().cloned() else {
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
    use gpui::{TestAppContext, VisualTestContext};
    use invid_core::community::Outcome;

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

    fn answer(view: &mut View, kind: Kind, ok: bool) {
        let c = &mut view.community;
        let seq = c.result.as_ref().map_or(1, |(seq, _)| seq + 1);
        c.result = Some((
            seq,
            Outcome {
                kind,
                ok,
                message: String::new(),
                role: None,
            },
        ));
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
        let made = |view: &mut View, n: u64, kind| {
            let mut hook = view.community.webhooks.as_ref().unwrap()[0].clone();
            hook.id = (1 << 52) + n;
            let list = view.community.webhooks.as_mut().unwrap();
            if list.iter().all(|w| w.id != hook.id) {
                list.push(hook.clone());
            }
            view.community.made_webhook = Made::new(hook, TOKEN);
            answer(view, kind, true);
        };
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
        // Refused: what was typed stays.
        say(&screen, cx, |v| answer(v, Kind::CreateWebhook, false));
        editor.update(cx, |e, cx| {
            assert!(e.made.is_none() && e.waiting.is_none());
            assert_eq!(e.name.read(cx).value(), " Deploys ");
            e.create(cx);
        });
        say(&screen, cx, |v| made(v, 9, Kind::CreateWebhook));
        let id = (1_u64 << 52) + 9;
        let at = |host: &str, port: u16| format!("https://{host}:{port}/api/webhooks/{id}/{TOKEN}");
        assert_eq!(shown(cx), at("voice.example.com", 9988));
        editor.read_with(cx, |e, cx| assert_eq!(e.name.read(cx).value(), ""));
        // The port changes, goes and comes back.
        say(&screen, cx, |v| v.community.integrations_port = Some(8443));
        assert_eq!(shown(cx), at("voice.example.com", 8443));
        say(&screen, cx, |v| v.community.integrations_port = None);
        assert_eq!(shown(cx), "");
        say(&screen, cx, |v| v.community.integrations_port = Some(9988));
        assert_eq!(shown(cx), at("voice.example.com", 9988));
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
        editor.update(cx, |e, cx| {
            assert_eq!(e.only.as_deref(), Some("alerts"));
            let hook = {
                let view = e.session.read(cx).connected_view().unwrap();
                view.community.webhooks.as_ref().unwrap()[1].clone()
            };
            e.start_edit(&hook, cx);
            e.save(cx);
            assert!(e.edit.is_none() && e.waiting.is_none());
            e.start_edit(&hook, cx);
            e.edit.as_mut().unwrap().channel = "deploys".into();
            e.save(cx);
            assert!(e.edit.is_some());
        });
        assert_eq!(sent(&screen, "update webhook", cx), 1);
        say(&screen, cx, |v| answer(v, Kind::UpdateWebhook, false));
        editor.update(cx, |e, cx| {
            assert!(e.edit.is_some());
            e.save(cx);
        });
        say(&screen, cx, |v| answer(v, Kind::UpdateWebhook, true));
        editor.read_with(cx, |e, _| assert!(e.edit.is_none()));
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
    }
}
