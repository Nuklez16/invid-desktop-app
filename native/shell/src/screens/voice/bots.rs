//! Server settings, Integrations, under the webhooks: makes bots, shows the
//! token of one just made or given a new one, and lists, renames and deletes
//! those there are and removes their devices. Also the notice that a change
//! ended some bots' tokens, which shows over whatever page is open.
use super::{
    bookmarks::card,
    model,
    screen::{VoiceScreen, field_label},
    server_settings::Section,
    session::{VoiceSession, now_ms},
    webhooks::{meta, reveal_button},
};
use crate::theme::{self, sp};
use crate::ui::{
    Alert, Button, Checkbox, Confirm, ConfirmDialog, Dialog, FieldChrome, FieldEvent, Icon,
    IconButton, TextField, Toast, alert::AlertKind, dialog::dialog_text, toast,
};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, Focusable, FontWeight, SharedString, Task,
    Window, div, prelude::*,
};
use invid_core::{
    bot::{self, Bot, BotDevice, FEATURE, MANAGE, Made, NeedToken},
    community::{Kind, Request},
    session::View,
    voice::Command,
};
use std::time::Duration;

/// How long an answer is waited for.
const PATIENCE: Duration = Duration::from_secs(20);

const WHAT: &str = "A bot is a program that takes part in this server as a member. It reads and posts in the channels its roles let it see, and people can ask it for things with commands.";
const RANK: &str = "Its highest role is as high as yours or higher";

/// Whether this person may manage bots on the server they are on.
pub fn may_manage(view: &View) -> bool {
    view.community.server.has(FEATURE)
        && (model::is_admin(&view.board.standing) || model::has(&view.board.standing, MANAGE))
}

/// Whether the server lets this person change this bot: one they rank above,
/// or any without roles.
fn over(view: &View, bot: u64) -> bool {
    let live = view.members.iter().find(|m| m.id == bot);
    let known = (view.community.known.iter().flatten()).find(|k| k.user_id == bot);
    let (roles, admin) = match (live, known) {
        (Some(m), _) => (&m.roles, m.admin),
        (None, Some(k)) => (&k.role_ids, k.role_ids.iter().any(|r| r == "admin")),
        // The server says so if not.
        (None, None) => return true,
    };
    (roles.is_empty() && !admin) || model::outranks(&view.board.standing, bot, roles, admin)
}

/// "Dice", "Dice and Music", "Dice, Music and Trivia".
fn names(list: &[bot::Person]) -> String {
    match list {
        [] => String::new(),
        [one] => one.name.clone(),
        [first @ .., last] => {
            let first: Vec<_> = first.iter().map(|b| b.name.as_str()).collect();
            format!("{} and {}", first.join(", "), last.name)
        }
    }
}

/// Someone in a bot's line: "you", or their name here.
fn who<'a>(view: &'a View, person: &'a bot::Person) -> &'a str {
    match person.id == view.board.standing.me {
        true => "you",
        false => view.author_name(person.id, &person.name),
    }
}

/// "Added 3 days ago · Last seen 5 minutes ago".
fn device_words(device: &BotDevice, now: u64) -> String {
    let seen = match (device.connected, device.last_seen) {
        (true, _) => "Connected now".into(),
        (false, Some(at)) => model::last_seen_label(at, now),
        (false, None) => "Never connected".into(),
    };
    format!("Added {} · {seen}", model::ago(device.created_at, now))
}

/// The name of a bot, being changed in its row.
struct Edit {
    id: u64,
    name: Entity<TextField>,
    was: String,
}

/// A request on the way.
struct Waiting {
    number: u64,
    kind: Kind,
    /// Gives up when no answer comes.
    _patience: Task<()>,
}

/// What a dialog over the page asks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Asking {
    NewToken {
        id: u64,
        name: String,
        remove_devices: bool,
    },
    Delete(u64, String),
    /// A device's id and its bot's name.
    RemoveDevice(String, String),
}

pub struct BotEditor {
    session: Entity<VoiceSession>,
    /// The address of the server the page is about.
    server: String,
    name: Entity<TextField>,
    waiting: Option<Waiting>,
    /// The only copy the app keeps, until its dialog closes or the page is
    /// left.
    made: Option<Made>,
    /// The token of `made`, hidden until it is revealed.
    token: Entity<TextField>,
    revealed: bool,
    edit: Option<Edit>,
    asking: Option<Asking>,
    /// The last answer before a device was removed: the list doesn't follow
    /// that by itself.
    removing: Option<u64>,
    /// Which of the listed bots were connected, once listed: as that
    /// changes, so do their devices.
    online: Option<Vec<u64>>,
}

impl BotEditor {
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
        let token = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Bot token")
                .secret()
                .read_only()
        });
        let this = Self {
            session,
            server,
            name,
            waiting: None,
            made: None,
            token,
            revealed: false,
            edit: None,
            asking: None,
            removing: None,
            online: None,
        };
        this.refresh(cx);
        this
    }

    fn name_field(value: &str, cx: &mut Context<Self>) -> Entity<TextField> {
        cx.new(|cx| {
            let mut field = TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Bot name")
                .placeholder("Dice");
            field.set_value(value, cx);
            field
        })
    }

    /// Asks for the list: nobody is told of other people's changes.
    pub(super) fn refresh(&self, cx: &App) {
        self.send(Request::ListBots, cx);
    }

    fn send(&self, request: Request, cx: &App) {
        let command = Command::Community(request);
        self.session.read(cx).send_to(&self.server, command);
    }

    /// Asks again if the list neither came nor was refused.
    pub(super) fn again(&self, cx: &App) {
        let wanting = (self.view(cx).map(|v| &v.community))
            .is_some_and(|c| c.bots.is_none() && c.bots_refused.is_none());
        if wanting {
            self.refresh(cx);
        }
    }

    /// The server's view, while connected to it.
    fn view<'a>(&self, cx: &'a App) -> Option<&'a View> {
        self.session.read(cx).connection(&self.server)?.now()
    }

    /// The section is left: a token shown goes, and so does one that is still
    /// to come.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        let server = self.server.clone();
        (self.session).update(cx, |s, _| s.forget_token(&server));
        if (self.waiting.as_ref()).is_some_and(|w| w.kind != Kind::UpdateBot) {
            self.set_waiting(None, cx);
        }
        self.asking = None;
        self.done(cx);
    }

    /// Takes the answers, and keeps up with what the server says.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let answer = self.view(cx).and_then(|v| v.community.bot_answer);
        if let Some(waiting) = &self.waiting
            && let Some((_, ok)) = answer.filter(|(number, _)| *number == waiting.number)
        {
            // A refusal comes as a toast, in the server's words.
            let (kind, number) = (waiting.kind, waiting.number);
            self.set_waiting(None, cx);
            let server = self.server.clone();
            let made = (self.session).update(cx, |s, _| s.take_token(&server, number));
            match kind {
                Kind::UpdateBot if ok => self.edit = None,
                Kind::CreateBot | Kind::RegenerateBot if ok => {
                    if kind == Kind::CreateBot {
                        self.name.update(cx, |f, cx| f.clear(cx));
                    }
                    match made {
                        Some(made) => self.show_made(made, cx),
                        None => toast::show(
                            Toast::danger(
                                "No token came",
                                "Choose New token beside the bot to get one.",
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
        let list = view.community.bots.as_ref();
        let gone = |id: u64| list.is_some_and(|list| list.iter().all(|b| b.id != id));
        let made_gone = self.made.as_ref().is_some_and(|m| gone(m.bot.id));
        let edit_gone = self.edit.as_ref().is_some_and(|e| gone(e.id));
        let asking_gone = match &self.asking {
            Some(Asking::NewToken { id, .. } | Asking::Delete(id, _)) => gone(*id),
            Some(Asking::RemoveDevice(device, _)) => list.is_some_and(|list| {
                (list.iter().flat_map(|b| &b.devices)).all(|d| &d.id != device)
            }),
            None => false,
        };
        let removed = self.removing.is_some_and(|before| {
            (view.community.result.as_ref())
                .is_some_and(|(seq, outcome)| *seq > before && outcome.kind == Kind::RemoveDevice)
        });
        // One that comes or goes registers a device, or was seen on it.
        let online: Option<Vec<u64>> = list.map(|list| {
            (list.iter().map(|b| b.id))
                .filter(|id| view.online(*id))
                .collect()
        });
        let moved = self.online.is_some() && online.is_some() && online != self.online;
        if online.is_some() {
            self.online = online;
        }
        if made_gone {
            self.done(cx);
        }
        if edit_gone {
            self.edit = None;
        }
        if asking_gone {
            self.asking = None;
        }
        if removed {
            self.removing = None;
        }
        if removed || moved {
            self.refresh(cx);
        }
    }

    /// Shows a bot's token in a dialog, hidden.
    pub(super) fn show_made(&mut self, made: Made, cx: &mut Context<Self>) {
        self.reveal(false, cx);
        (self.token).update(cx, |f, cx| f.set_value(made.token.secret(), cx));
        self.made = Some(made);
        cx.notify();
    }

    pub(super) fn reveal(&mut self, on: bool, cx: &mut Context<Self>) {
        self.revealed = on;
        self.token.update(cx, |f, cx| {
            f.set_revealed(on, cx);
            f.show_start(cx);
        });
        cx.notify();
    }

    /// The token's dialog closes, and with it goes the token.
    fn done(&mut self, cx: &mut Context<Self>) {
        self.made = None;
        self.token.update(cx, |f, cx| f.set_value("", cx));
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
        let (server, makes_token) = (self.server.clone(), kind != Kind::UpdateBot);
        let number = (self.session).update(cx, |s, _| s.ask_bot(&server, makes_token, request));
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
        (self.session).update(cx, |s, _| s.forget_token(&server));
        self.set_waiting(None, cx);
        self.refresh(cx);
        let words = "It may have been done all the same: look at the list before you try again.";
        toast::show(Toast::danger("The server didn't answer", words), cx);
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        if let Ok(name) = bot::name(self.name.read(cx).value()) {
            let request = |number| Request::CreateBot { number, name };
            self.ask(Kind::CreateBot, request, cx);
        }
    }

    pub(super) fn start_edit(&mut self, bot: &Bot, cx: &mut Context<Self>) {
        let name = Self::name_field(&bot.name, cx);
        cx.subscribe(&name, |this: &mut Self, _, event: &FieldEvent, cx| {
            if matches!(event, FieldEvent::Submit) {
                this.save(cx);
            }
            cx.notify();
        })
        .detach();
        self.edit = Some(Edit {
            id: bot.id,
            name,
            was: bot.name.clone(),
        });
        cx.notify();
    }

    /// Sends the new name; the same one just closes the form.
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.edit.as_ref().filter(|_| self.waiting.is_none()) else {
            return;
        };
        let Ok(name) = bot::name(edit.name.read(cx).value()) else {
            return;
        };
        if name == edit.was {
            self.edit = None;
            cx.notify();
            return;
        }
        let id = edit.id;
        let request = |number| Request::UpdateBot { number, id, name };
        self.ask(Kind::UpdateBot, request, cx);
    }

    pub(super) fn put(&mut self, asking: Asking, cx: &mut Context<Self>) {
        self.asking = Some(asking);
        cx.notify();
    }

    /// Does what the open dialog asks, once the person agreed.
    fn confirm(&mut self, cx: &mut Context<Self>) {
        match self.asking.take() {
            Some(Asking::NewToken {
                id, remove_devices, ..
            }) => {
                let request = |number| Request::RegenerateBot {
                    number,
                    id,
                    remove_devices,
                };
                self.ask(Kind::RegenerateBot, request, cx);
            }
            Some(Asking::Delete(id, _)) => self.send(Request::DeleteBot(id), cx),
            Some(Asking::RemoveDevice(device, _)) => {
                let result = self.view(cx).and_then(|v| v.community.result.as_ref());
                self.removing = Some(result.map_or(0, |(seq, _)| *seq));
                self.send(Request::RemoveDevice(device), cx);
            }
            None => {}
        }
        cx.notify();
    }

    fn doing(&self, kind: Kind) -> bool {
        (self.waiting.as_ref()).is_some_and(|w| w.kind == kind)
    }

    // ---- Drawing --------------------------------------------------------------

    fn name_box(name: &Entity<TextField>, cx: &App) -> gpui::Div {
        let typed = name.read(cx).value();
        let error = bot::name(typed).err().filter(|_| !typed.is_empty());
        div()
            .flex()
            .flex_col()
            .gap(sp(6.))
            .child(field_label("Name"))
            .child(name.clone())
            .when_some(error, |d, error| {
                d.child(
                    div()
                        .id("vbot-name-error")
                        .role(gpui::Role::Alert)
                        .text_size(theme::TEXT_META)
                        .text_color(theme::DANGER_TEXT)
                        .child(error),
                )
            })
    }

    fn form(&self, full: bool, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.waiting.is_some();
        let ready = bot::name(self.name.read(cx).value()).is_ok();
        let label = match self.doing(Kind::CreateBot) {
            true => "Creating…",
            false => "Create bot",
        };
        div()
            .flex()
            .flex_col()
            .gap(sp(14.))
            .child(Self::name_box(&self.name, cx))
            .child(
                div().flex().justify_end().child(
                    Button::new("vbot-create", label)
                        .primary()
                        .icon("add")
                        .disabled(busy || !ready || full)
                        .when(full, |b| {
                            b.why(format!("A server can have {} bots", bot::BOTS_MAX))
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
                ),
            )
            .into_any_element()
    }

    fn list(&self, view: &View, cx: &mut Context<Self>) -> AnyElement {
        let words = |text: String| {
            div()
                .py(sp(6.))
                .text_size(theme::TEXT_CONTROL)
                .text_color(theme::TEXT_3)
                .child(text)
        };
        let now = now_ms();
        let community = &view.community;
        let rows = match (&community.bots, &community.bots_refused) {
            (None, None) => vec![words("Loading…".into()).into_any_element()],
            (None, Some(why)) => vec![
                div()
                    .id("vbots-failed")
                    .role(gpui::Role::Alert)
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(sp(8.))
                    .child(words(format!("The bots couldn't be loaded. {why}")))
                    .child(
                        Button::new("vbots-retry", "Retry")
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                    )
                    .into_any_element(),
            ],
            (Some(list), _) if list.is_empty() => {
                vec![words("There are no bots yet.".into()).into_any_element()]
            }
            (Some(list), _) => (list.iter())
                .map(|b| match &self.edit {
                    Some(edit) if edit.id == b.id => self.edit_row(edit, cx),
                    _ => self.row(view, b, now, cx),
                })
                .collect(),
        };
        div()
            .id("vbots")
            .role(gpui::Role::List)
            .aria_label("Bots")
            .flex()
            .flex_col()
            .gap(sp(12.))
            .children(rows)
            .into_any_element()
    }

    fn row(&self, view: &View, b: &Bot, now: u64, cx: &mut Context<Self>) -> AnyElement {
        let id = b.id;
        let key = |part: &str| SharedString::from(format!("vbot-{part}-{id}"));
        let online = view.online(id);
        let state = if online { "Online" } else { "Offline" };
        let about = format!(
            "Made by {} · Token held by {}",
            who(view, &b.creator),
            who(view, &b.token_by)
        );
        let need = match b.needs_token {
            true => ", needs a new token",
            false => "",
        };
        let over = over(view, id);
        let locked = self.waiting.is_some() || !over;
        let (edited, name) = (b.clone(), b.name.clone());
        let (gone, fresh) = (name.clone(), name.clone());
        let titled = |button: IconButton| match over {
            true => button,
            false => button.why(RANK),
        };
        let dot = match online {
            true => theme::ONLINE,
            false => theme::TEXT_3,
        };
        let named = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(sp(180.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(8.))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(sp(5.))
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_2)
                            .child(div().size(sp(8.)).rounded_full().bg(dot))
                            .child(state),
                    ),
            )
            .child(meta(about.clone()).truncate());
        let rename = titled(IconButton::new(
            key("rename"),
            "edit",
            format!("Rename {name}"),
        ))
        .medium()
        .disabled(locked)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.start_edit(&edited, cx);
            // This button is gone now.
            if let Some(edit) = &this.edit {
                let name = edit.name.read(cx).focus_handle(cx);
                window.focus(&name, cx);
            }
        }));
        let delete = titled(IconButton::new(
            key("delete"),
            "delete",
            format!("Delete {name}"),
        ))
        .medium()
        .disabled(locked)
        .on_click(
            cx.listener(move |this, _, _, cx| this.put(Asking::Delete(id, gone.clone()), cx)),
        );
        let renew = Button::new(key("token"), "New token")
            .small()
            .disabled(locked)
            .title(format!("New token for {name}"))
            .when(!over, |b| b.why(RANK))
            .on_click(cx.listener(move |this, _, _, cx| {
                let asking = Asking::NewToken {
                    id,
                    name: fresh.clone(),
                    remove_devices: false,
                };
                this.put(asking, cx)
            }));
        div()
            .id(key("row"))
            .role(gpui::Role::ListItem)
            .aria_label(format!("{name}, {state}, {about}{need}"))
            .flex()
            .flex_col()
            .gap(sp(4.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(sp(8.))
                    .min_h(sp(48.))
                    .child(named)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(sp(8.))
                            .child(rename)
                            .child(delete)
                            .child(renew),
                    ),
            )
            .when(b.needs_token, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(6.))
                        .pb(sp(4.))
                        .text_size(theme::TEXT_META)
                        .text_color(theme::WARN)
                        .child(Icon::new("warning").size(sp(16.)).color(theme::WARN))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child("Needs a new token: it can't sign in with the one it has."),
                        ),
                )
            })
            .child(self.devices(b, now, over, cx))
            .into_any_element()
    }

    /// Where a bot has signed in, under its name.
    fn devices(&self, b: &Bot, now: u64, over: bool, cx: &mut Context<Self>) -> AnyElement {
        let block = div()
            .flex()
            .flex_col()
            .gap(sp(2.))
            .pl(sp(12.))
            .border_l_2()
            .border_color(theme::BORDER);
        if b.devices.is_empty() {
            return block
                .py(sp(2.))
                .child(meta("No devices: it hasn't been started yet."))
                .into_any_element();
        }
        block
            .children(b.devices.iter().enumerate().map(|(n, device)| {
                let words = device_words(device, now);
                let label = format!("Device {}", n + 1);
                let (id, name) = (device.id.clone(), b.name.clone());
                let key = SharedString::from(format!("vbot-device-{}-{n}", b.id));
                div()
                    .flex()
                    .items_center()
                    .gap(sp(8.))
                    .min_h(sp(32.))
                    .child(Icon::new("storage").size(sp(16.)).color(theme::TEXT_3))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::TEXT_META)
                            .text_color(theme::TEXT_2)
                            .child(format!("{label} · {words}")),
                    )
                    .child(
                        Button::new(key, "Remove")
                            .small()
                            .ghost()
                            .title(format!("Remove {} of {name}", label.to_lowercase()))
                            // The server refuses one that is in use.
                            .disabled(device.connected || !over)
                            .when(device.connected, |b| b.why("Stop the bot first"))
                            .when(!over, |b| b.why(RANK))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.put(Asking::RemoveDevice(id.clone(), name.clone()), cx)
                            })),
                    )
            }))
            .into_any_element()
    }

    fn edit_row(&self, edit: &Edit, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.waiting.is_some();
        let ready = bot::name(edit.name.read(cx).value()).is_ok();
        let label = match self.doing(Kind::UpdateBot) {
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
            .child(Self::name_box(&edit.name, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(sp(8.))
                    .child(
                        Button::new("vbot-cancel", "Cancel")
                            .ghost()
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.edit = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("vbot-save", label)
                            .primary()
                            .disabled(busy || !ready)
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
            .into_any_element()
    }

    /// The token just made. Closing the dialog, however it is done, forgets
    /// it.
    fn token_dialog(&self, view: &View, made: &Made, cx: &mut Context<Self>) -> AnyElement {
        // As it is now, should it be renamed meanwhile.
        let name = (view.community.bots.iter().flatten())
            .find(|b| b.id == made.bot.id)
            .map_or(&made.bot.name, |b| &b.name);
        let token = made.token.clone();
        let (this, revealed) = (cx.entity().downgrade(), self.revealed);
        let warning = format!(
            "Whoever has the token is {name}: they can read every channel it can see and do all its roles allow. Keep it as safe as a password. If it gets out, choose New token."
        );
        Dialog::new("vbot-token", format!("Token for {name}"), move |_, cx| {
            let _ = this.update(cx, |this, cx| this.done(cx));
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(14.))
                .child(
                    dialog_text("Copy it now: it's shown only once. The bot signs in with it.")
                        .id("vbot-token-once")
                        .role(gpui::Role::Status),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(sp(8.))
                        .child(div().flex_1().min_w_0().child(self.token.clone()))
                        .child(
                            reveal_button("vbot-reveal", "token", revealed)
                                .on_click(cx.listener(move |t, _, _, cx| t.reveal(!revealed, cx))),
                        )
                        .child(
                            Button::new("vbot-copy", "Copy")
                                .primary()
                                .large()
                                .icon("content_copy")
                                .on_click(move |_, _, cx| {
                                    let text = token.secret().to_owned();
                                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                                    let words = "Bot token copied to the clipboard";
                                    toast::show(Toast::done("Copied", words), cx);
                                }),
                        ),
                )
                .child(Alert::new("key", warning).kind(AlertKind::Info)),
        )
        .footer(
            Button::new("vbot-token-done", "Done")
                .on_click(cx.listener(|this, _, _, cx| this.done(cx))),
        )
        .into_any_element()
    }

    fn asking(&self, asking: &Asking, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let close = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                cx.notify();
            });
        };
        let (title, body, label) = match asking {
            Asking::NewToken {
                name,
                remove_devices,
                ..
            } => return self.renew_dialog(name, *remove_devices, close, window, cx),
            Asking::Delete(_, name) => (
                "Delete bot",
                format!(
                    "Delete {name}? It's disconnected at once, and its token and commands go with it. The messages it posted stay."
                ),
                "Delete",
            ),
            Asking::RemoveDevice(_, name) => (
                "Remove device",
                format!(
                    "Remove this device of {name}? To run the bot there again, start it with a new, empty state folder."
                ),
                "Remove",
            ),
        };
        let confirm = Confirm {
            title: title.into(),
            body: body.into(),
            label: label.into(),
        };
        let this = cx.entity().downgrade();
        ConfirmDialog::new("vbot-confirm", confirm, close, move |_, cx| {
            let _ = this.update(cx, |this, cx| this.confirm(cx));
        })
        .into_any_element()
    }

    fn renew_dialog(
        &self,
        name: &str,
        remove_devices: bool,
        close: impl Fn(&mut Window, &mut App) + Clone + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const HINT: &str = "Choose this if someone else may have the token, as they may have signed in with it. The bot then has to start again with a new, empty state folder.";
        // Not on New token: Enter would end the old one at once.
        let cancel = crate::ui::focus::handle("vbot-renew-cancel", window, cx);
        let (this, cancelled) = (cx.entity().downgrade(), close.clone());
        let devices = Checkbox::new(
            "vbot-renew-devices",
            remove_devices,
            "Also remove this bot's devices",
        )
        .on_change(move |on, _, cx| {
            let _ = this.update(cx, |this, cx| {
                if let Some(Asking::NewToken { remove_devices, .. }) = &mut this.asking {
                    *remove_devices = on;
                }
                cx.notify();
            });
        });
        Dialog::new("vbot-renew", format!("New token for {name}"), close)
            .autofocus(&cancel)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(16.))
                    .child(dialog_text(
                        "The token it has stops working at once and the bot is disconnected. It can sign in again once the program that runs it has the new one.",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(sp(6.))
                            .child(devices)
                            .child(
                                div()
                                    .pl(sp(28.))
                                    .text_size(theme::TEXT_META)
                                    .text_color(theme::TEXT_2)
                                    .child(HINT),
                            ),
                    ),
            )
            .footer(
                Button::new("vbot-renew-cancel", "Cancel")
                    .ghost()
                    .track_focus(&cancel)
                    .on_click(move |_, window, cx| cancelled(window, cx)),
            )
            .footer(
                Button::new("vbot-renew-confirm", "New token")
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
            )
            .into_any_element()
    }
}

impl Render for BotEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.view(cx).cloned() else {
            return div();
        };
        let dialog = match (&self.made, &self.asking) {
            (Some(made), _) => Some(self.token_dialog(&view, made, cx)),
            (None, Some(asking)) => Some(self.asking(asking, window, cx)),
            (None, None) => None,
        };
        let full = (view.community.bots.as_ref()).is_some_and(|b| b.len() >= bot::BOTS_MAX);
        div()
            .relative()
            .flex()
            .flex_col()
            .gap(sp(16.))
            .child(div().text_color(theme::TEXT_2).child(WHAT))
            .child(card("Make a bot", self.form(full, cx)))
            .child(card("Bots", self.list(&view, cx)))
            .children(dialog.map(|dialog| div().absolute().child(dialog)))
    }
}

// ---- The notice ----------------------------------------------------------------------

/// The notices dismissed: the last of each server's, by address, with the
/// connection it came on, which numbers them from 1.
#[derive(Default)]
pub(super) struct Dismissed(std::collections::HashMap<String, (u64, u64)>);

impl Dismissed {
    fn hides(&self, address: &str, connection: u64, need: &NeedToken) -> bool {
        (self.0.get(address)).is_some_and(|(on, seq)| *on == connection && need.seq <= *seq)
    }
}

impl VoiceScreen {
    /// Opens Server settings at the bots.
    pub(super) fn open_bots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.session.read(cx).viewed_address();
        self.open_server_settings(&address, Some(Section::Integrations), window, cx);
        if let Some(page) = &self.server_settings {
            page.to_bots.set(Some(std::time::Instant::now()));
        }
    }

    /// Says which bots can't sign in any more because of what this person
    /// just did, until it is dismissed or they have new tokens.
    pub(super) fn token_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.session.read(cx);
        let address = session.viewed_address();
        let view = session.connected_view()?;
        let need = view.community.bots_need_token.as_ref()?;
        let connection = view.voice.connection;
        if need.bots.is_empty() || self.bots_dismissed.hides(&address, connection, need) {
            return None;
        }
        let (may, one) = (may_manage(view), need.bots.len() == 1);
        let names = names(&need.bots);
        let title = match one {
            true => format!("{names} needs a new token"),
            false => format!("{names} need new tokens"),
        };
        let what = match (may, one) {
            (true, true) => "it can't sign in any more until you give it a new one.",
            (true, false) => "they can't sign in any more until you give each a new one.",
            (false, true) => {
                "it can't sign in any more until someone who may manage the server gives it a new one."
            }
            (false, false) => {
                "they can't sign in any more until someone who may manage the server gives each a new one."
            }
        };
        let words = format!("Because of the change you just made, {what}");
        let seq = need.seq;
        Some(
            div()
                .id("vbots-need-token")
                .debug_selector(|| "vbots-need-token".into())
                .role(gpui::Role::Alert)
                .aria_label(format!("{title}. {words}"))
                .flex()
                .flex_none()
                .items_center()
                .gap(sp(12.))
                .px(sp(16.))
                .py(sp(10.))
                .border_b_1()
                .border_color(theme::INFO_LINE)
                .bg(theme::INFO_TINT)
                .child(Icon::new("key").size(sp(20.)).color(theme::INFO))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .text_size(theme::TEXT_CONTROL)
                        .text_color(theme::TEXT_2)
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::TEXT)
                                .child(title),
                        )
                        .child(words),
                )
                .when(may, |d| {
                    d.child(
                        Button::new("vbots-need-open", "Open bots")
                            .small()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_bots(window, cx);
                            })),
                    )
                })
                .child(
                    IconButton::new("vbots-need-dismiss", "close", "Dismiss").on_click(
                        cx.listener(move |this, _, _, cx| {
                            (this.bots_dismissed.0).insert(address.clone(), (connection, seq));
                            cx.notify();
                        }),
                    ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::fixtures::{self, COMMS};
    use gpui::{TestAppContext, VisualTestContext};
    use invid_core::{bot::Token, session::Update};

    const TOKEN: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123456789-_AbCdE";

    fn open<'a>(
        state: &str,
        cx: &'a mut TestAppContext,
    ) -> (
        Entity<VoiceScreen>,
        Entity<BotEditor>,
        &'a mut VisualTestContext,
    ) {
        let (screen, cx) = fixtures::window(state, cx);
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_bots(window, cx);
            let page = s.server_settings.as_ref().expect("the page");
            assert_eq!(page.section, Section::Integrations);
            page.bots.clone().expect("the section")
        });
        cx.run_until_parked();
        (screen, editor, cx)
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

    fn requests(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> Vec<Request> {
        screen.read_with(cx, |s, cx| {
            let live = s.session.read(cx).connection(COMMS).unwrap();
            live.requests.borrow().clone()
        })
    }

    fn sent(screen: &Entity<VoiceScreen>, what: &str, cx: &mut VisualTestContext) -> usize {
        screen.read_with(cx, |s, cx| {
            let live = s.session.read(cx).connection(COMMS).unwrap();
            live.sent.borrow().iter().filter(|k| **k == what).count()
        })
    }

    /// The number of the last request that is answered with one.
    fn last(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> u64 {
        let number = requests(screen, cx).iter().rev().find_map(|r| match r {
            Request::CreateBot { number, .. }
            | Request::UpdateBot { number, .. }
            | Request::RegenerateBot { number, .. } => Some(*number),
            _ => None,
        });
        number.expect("a request")
    }

    /// The server's yes to this request, with a token.
    fn made(screen: &Entity<VoiceScreen>, number: u64, cx: &mut VisualTestContext) {
        update(screen, cx, |v| {
            let bot = v.community.bots.as_ref().unwrap()[0].clone();
            let token = Token::new(TOKEN).unwrap();
            v.community.bot_answer = Some((number, true));
            v.community.made_bot = Some((number, Made { bot, token }));
        });
    }

    /// Whether the session still has a token in its view.
    fn held(screen: &Entity<VoiceScreen>, cx: &mut VisualTestContext) -> bool {
        screen.read_with(cx, |s, cx| {
            let live = s.session.read(cx).connection(COMMS);
            live.and_then(|l| l.view.as_ref())
                .is_some_and(|v| v.community.made_bot.is_some())
        })
    }

    fn create(editor: &Entity<BotEditor>, cx: &mut VisualTestContext) {
        editor.update(cx, |e, cx| {
            e.name.update(cx, |f, cx| f.set_value(" Quiz ", cx));
            e.create(cx);
        });
        cx.run_until_parked();
    }

    #[test]
    fn bots_are_for_who_manages_the_server() {
        let mut view = fixtures::server_view();
        view.board.standing.admin = true;
        assert!(!may_manage(&view));
        view.community.server.features.push(FEATURE.into());
        assert!(may_manage(&view));
        view.board.standing.admin = false;
        view.board.standing.permissions = vec!["webhook.manage".into()];
        assert!(!may_manage(&view));
        view.board.standing.permissions = vec![MANAGE.into()];
        assert!(may_manage(&view));

        let person = |id, name: &str| bot::Person {
            id,
            name: name.into(),
        };
        let list = [person(7, "Dice"), person(8, "Music"), person(9, "Quiz")];
        assert_eq!(names(&list[..1]), "Dice");
        assert_eq!(names(&list[..2]), "Dice and Music");
        assert_eq!(names(&list), "Dice, Music and Quiz");
    }

    #[gpui::test]
    fn a_token_is_hidden_shown_once_and_forgotten(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-bots", cx);
        // Enter without a name makes nothing.
        editor.update(cx, |e, cx| e.create(cx));
        assert_eq!(sent(&screen, "create bot", cx), 0);
        create(&editor, cx);
        editor.update(cx, |e, cx| e.create(cx));
        assert_eq!(sent(&screen, "create bot", cx), 1);
        let number = last(&screen, cx);
        made(&screen, number, cx);
        assert!(!held(&screen, cx));
        assert_eq!(sent(&screen, "forget bot token", cx), 1);
        editor.read_with(cx, |e, cx| {
            assert!(e.made.is_some() && !e.revealed);
            assert_eq!(e.name.read(cx).value(), "");
            let field = e.token.read(cx);
            assert_eq!(field.value(), TOKEN);
            // What is drawn and read out.
            assert!(!field.buffer().display().contains("AbCd"));
        });
        editor.update(cx, |e, cx| e.reveal(true, cx));
        editor.read_with(cx, |e, cx| {
            assert_eq!(e.token.read(cx).buffer().display(), TOKEN);
        });
        // Escape closes the dialog, and the token goes.
        fixtures::press("escape", cx);
        editor.read_with(cx, |e, cx| {
            assert!(e.made.is_none() && !e.revealed);
            assert_eq!(e.token.read(cx).value(), "");
        });
    }

    #[gpui::test]
    fn leaving_forgets_a_token_shown_or_still_to_come(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-bots", cx);
        create(&editor, cx);
        let number = last(&screen, cx);
        screen.update(cx, |s, cx| s.show_section(Section::Overview, cx));
        assert_eq!(sent(&screen, "forget bot token", cx), 1);
        // It comes after all: dropped at once.
        made(&screen, number, cx);
        assert!(!held(&screen, cx));
        editor.read_with(cx, |e, _| assert!(e.made.is_none() && e.waiting.is_none()));
        // And one on show goes with the page.
        screen.update(cx, |s, cx| s.show_section(Section::Integrations, cx));
        create(&editor, cx);
        let number = last(&screen, cx);
        made(&screen, number, cx);
        editor.read_with(cx, |e, _| assert!(e.made.is_some()));
        screen.update_in(cx, |s, window, cx| s.close_server_settings(window, cx));
        editor.read_with(cx, |e, cx| {
            assert!(e.made.is_none() && e.token.read(cx).value().is_empty());
        });
    }

    #[gpui::test]
    fn a_token_goes_with_its_connection_and_its_server(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-bots", cx);
        let gone = |editor: &Entity<BotEditor>, cx: &mut VisualTestContext| {
            editor.read_with(cx, |e, cx| {
                e.made.is_none() && e.token.read(cx).value().is_empty()
            })
        };
        create(&editor, cx);
        let number = last(&screen, cx);
        made(&screen, number, cx);
        assert!(!gone(&editor, cx));
        // Reconnecting keeps the view, without a token on its way.
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let view = s.fixture_view(COMMS).unwrap();
                let bot = view.community.bots.as_ref().unwrap()[0].clone();
                let token = Token::new(TOKEN).unwrap();
                view.community.made_bot = Some((number + 1, Made { bot, token }));
                s.apply(COMMS, Some(Update::Reconnecting(1)), cx);
            })
        });
        cx.run_until_parked();
        assert!(!held(&screen, cx) && gone(&editor, cx));
        // Another server on screen.
        update(&screen, cx, |_| {});
        let editor = screen.update_in(cx, |s, window, cx| {
            s.open_bots(window, cx);
            s.server_settings.as_ref().unwrap().bots.clone().unwrap()
        });
        create(&editor, cx);
        let number = last(&screen, cx);
        made(&screen, number, cx);
        assert!(!gone(&editor, cx));
        screen.update(cx, |s, cx| {
            s.session.update(cx, |s, cx| {
                let other = (s.saved.iter().map(|s| s.address.clone())).find(|a| a != COMMS);
                s.view_server(&other.expect("another server"), cx);
            })
        });
        cx.run_until_parked();
        assert!(gone(&editor, cx));
    }

    #[gpui::test]
    fn the_bots_are_asked_for_again_when_the_connection_was_full(cx: &mut TestAppContext) {
        let (screen, cx) = fixtures::window("server-settings-bots", cx);
        let full = |on: bool, cx: &mut VisualTestContext| {
            screen.read_with(cx, |s, cx| {
                let live = s.session.read(cx).connection(COMMS).unwrap();
                live.full.set(on);
            })
        };
        let before = sent(&screen, "list bots", cx);
        full(true, cx);
        update(&screen, cx, |v| v.community.bots = None);
        full(false, cx);
        assert_eq!(sent(&screen, "list bots", cx), before);
        update(&screen, cx, |v| v.community.bots = None);
        assert_eq!(sent(&screen, "list bots", cx), before + 1);
        update(&screen, cx, |v| v.community.bots = None);
        assert_eq!(sent(&screen, "list bots", cx), before + 1);
    }

    #[gpui::test]
    fn a_new_token_is_asked_about_and_can_take_the_devices(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-bots", cx);
        let bot = editor.read_with(cx, |e, cx| {
            e.view(cx).unwrap().community.bots.as_ref().unwrap()[0].clone()
        });
        let ask = |remove_devices| Asking::NewToken {
            id: bot.id,
            name: bot.name.clone(),
            remove_devices,
        };
        // Asking alone ends nothing, and Escape leaves it at that.
        editor.update(cx, |e, cx| e.put(ask(false), cx));
        cx.run_until_parked();
        fixtures::press("escape", cx);
        editor.read_with(cx, |e, _| assert_eq!(e.asking, None));
        assert_eq!(sent(&screen, "regenerate bot", cx), 0);
        editor.update(cx, |e, cx| {
            e.put(ask(true), cx);
            e.confirm(cx);
        });
        let asked = requests(&screen, cx);
        assert!(matches!(
            asked.last(),
            Some(Request::RegenerateBot { id, remove_devices: true, .. }) if *id == bot.id
        ));
    }

    #[gpui::test]
    fn a_device_removed_or_a_bot_come_lists_them_again(cx: &mut TestAppContext) {
        let (screen, editor, cx) = open("server-settings-bots", cx);
        let lists = sent(&screen, "list bots", cx);
        editor.update(cx, |e, cx| {
            e.put(Asking::RemoveDevice("d2".into(), "Dice".into()), cx);
            e.confirm(cx);
        });
        assert_eq!(sent(&screen, "remove device", cx), 1);
        assert_eq!(sent(&screen, "list bots", cx), lists);
        update(&screen, cx, |v| {
            v.community.result = Some((
                1,
                invid_core::community::Outcome {
                    kind: Kind::RemoveDevice,
                    ok: true,
                    message: "Device removed.".into(),
                    role: None,
                },
            ));
        });
        assert_eq!(sent(&screen, "list bots", cx), lists + 1);
        update(&screen, cx, |v| {
            let mut members = (*v.members).clone();
            members.retain(|m| m.kind != invid_core::text::AuthorKind::Bot);
            v.members = members.into();
        });
        assert_eq!(sent(&screen, "list bots", cx), lists + 2);
    }

    #[gpui::test]
    fn the_notice_names_the_bots_until_it_is_dismissed(cx: &mut TestAppContext) {
        let (screen, _, cx) = open("server-settings-bots", cx);
        let need = |seq| {
            Some(NeedToken {
                seq,
                bots: vec![bot::Person {
                    id: 1 << 52,
                    name: "Dice".into(),
                }],
            })
        };
        let shows = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.debug_bounds("vbots-need-token").is_some()
        };
        assert!(!shows(cx));
        update(&screen, cx, |v| v.community.bots_need_token = need(1));
        assert!(shows(cx));
        let connection = screen.update(cx, |s, cx| {
            let on = s
                .session
                .read(cx)
                .connected_view()
                .unwrap()
                .voice
                .connection;
            (s.bots_dismissed.0).insert(COMMS.into(), (on, 1));
            cx.notify();
            on
        });
        assert!(!shows(cx));
        update(&screen, cx, |v| v.community.bots_need_token = need(2));
        assert!(shows(cx));
        // Another connection counts from 1 again.
        screen.update(cx, |s, _| {
            (s.bots_dismissed.0).insert(COMMS.into(), (connection, 2));
        });
        update(&screen, cx, |v| {
            v.voice.connection = connection + 1;
            v.community.bots_need_token = need(1);
        });
        assert!(shows(cx));
    }

    #[gpui::test]
    fn opened_from_the_notice_the_bots_are_in_sight(cx: &mut TestAppContext) {
        let (screen, _, cx) = open("server-settings-webhooks-bots", cx);
        for _ in 0..3 {
            screen.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
        let top = cx.debug_bounds("server-settings-bots").unwrap().top();
        assert!(top > gpui::px(60.) && top < gpui::px(300.), "{top:?}");
        screen.read_with(cx, |s, _| {
            assert!(s.server_settings.as_ref().unwrap().to_bots.get().is_none());
        });
    }
}
