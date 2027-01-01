//! Slash commands in the message box (docs/native/slash-commands.md). `/` at
//! the start of an empty box lists what the server's bots can be asked for;
//! one chosen takes the box's place as a form with its options; and one sent
//! is drawn from its signed record, never from the words beside it, which a
//! changed app could make say something else.
use super::*;
use crate::theme::sp;
use crate::ui::{Scrollbar, segmented::Segmented};
use gpui::{EventEmitter, FocusHandle, KeyDownEvent, ScrollHandle};
use invid_core::command::{
    Argument, ArgumentValue, BotCommands, CommandOption, Invocation, OptionKind, SlashCommand,
    clean, yes_no,
};
use invid_core::sidebar::Row;
use std::cell::Cell;

const CHANGED: &str = "This command has changed. Choose it again.";

/// The most people, channels or roles listed for an option at once: typing
/// finds the rest.
const LISTED: usize = 50;

// ---- What was sent -------------------------------------------------------------------

/// A name as an argument shows it, or `gone` for one nobody knows any more.
fn named(view: &View, value: &ArgumentValue) -> String {
    match value {
        ArgumentValue::String(s) => s.clone(),
        ArgumentValue::Integer(n) => n.to_string(),
        ArgumentValue::Boolean(yes) => yes_no(*yes).into(),
        ArgumentValue::User(id) => match view.name_of(*id) {
            Some(name) => format!("@{name}"),
            None => format!("unknown person ({id})"),
        },
        ArgumentValue::Channel(id) => match model::find_channel(&view.channels, id) {
            Some(c) => format!("#{}", c.name),
            None => "unknown channel".into(),
        },
        ArgumentValue::Role(id) => match view.community.role(id) {
            Some(role) => format!("@{}", role.name.trim_start_matches('@')),
            None => "unknown role".into(),
        },
    }
}

/// A command's record, to draw in place of the message's text. The names of
/// its options are bold, and texts are in quotes, so that no text can pass
/// for another option. Only a text option can mention someone; those chosen
/// from a list are named.
pub(super) fn parts(
    view: &View,
    command: &Invocation,
    custom: &dyn Fn(&str) -> bool,
) -> Vec<lines::Part> {
    let bold = markup::Style {
        bold: true,
        ..Default::default()
    };
    let text = |text: String| vec![Piece::Text(text)];
    let mut runs = vec![(bold, text(format!("/{}", command.name)))];
    for Argument { name, value } in &command.args {
        runs.push((bold, text(format!(" {name}:"))));
        let mut said = text(" ".into());
        match value {
            ArgumentValue::String(s) => {
                said.push(Piece::Text("\u{201C}".into()));
                said.extend(lines::pieces(&clean(s), custom));
                said.push(Piece::Text("\u{201D}".into()));
            }
            other => said.push(Piece::Text(clean(&named(view, other)))),
        }
        runs.push((Default::default(), said));
    }
    vec![lines::Part::Inline { quote: false, runs }]
}

/// The same as plain words, for a reply's quote, a pin and Copy text.
pub(in crate::screens::voice) fn words(view: &View, command: &Invocation) -> String {
    command.as_read(|value| match value {
        ArgumentValue::String(s) => (lines::pieces(&clean(s), &|_| false).iter())
            .map(|piece| match piece {
                Piece::Text(text) | Piece::Link { text, .. } => text.clone(),
                Piece::Emoji { name, .. } => format!(":{name}:"),
                mention => model::mention_text(view, mention).unwrap_or_default(),
            })
            .collect(),
        other => named(view, other),
    })
}

/// A message's text as plain words: a command's from its record.
pub(in crate::screens::voice) fn plain(view: &View, m: &Message) -> String {
    match &m.command {
        Some(command) => words(view, command),
        None => m.plain().unwrap_or_default(),
    }
}

/// Whether one's own message may be edited: a command was asked once, and an
/// edit wouldn't ask again.
pub(super) fn editable(m: &Message) -> bool {
    m.mine && m.command.is_none() && matches!(m.content, Content::Text { verified: true, .. })
}

fn bot_name(view: &View, command: &Invocation) -> String {
    let listed = || (view.community.commands.iter()).find(|b| b.id == command.bot);
    (view.name_of(command.bot))
        .or_else(|| listed().map(|b| b.name.as_str()))
        .map_or_else(|| "a bot that is gone".into(), str::to_owned)
}

/// The line under a command: "Used /roll from Dice".
pub(super) fn used(view: &View, command: &Invocation) -> AnyElement {
    let bot = bot_name(view, command);
    let known = view.kind_of(command.bot) == AuthorKind::Bot;
    div()
        .id("vcommand-used")
        .debug_selector(|| "vcommand-used".into())
        .role(gpui::Role::Label)
        .aria_label(format!("Used /{} from {bot}", command.name))
        .flex()
        .items_center()
        .gap(sp(4.))
        .h(sp(18.))
        .min_w_0()
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(Icon::new("bolt").size(sp(14.)).color(theme::TEXT_3))
        .child(
            div()
                .min_w_0()
                .truncate()
                .child(format!("Used /{} from {bot}", command.name)),
        )
        .when(known, |d| d.children(Tag::for_author(AuthorKind::Bot)))
        .into_any_element()
}

// ---- The picker ----------------------------------------------------------------------

/// A command that can be chosen, and whose it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Found {
    bot: u64,
    name: String,
    online: bool,
    command: SlashCommand,
}

/// What was typed after a `/` that starts the message, while it may still be
/// a command's name.
fn typed(text: &str) -> Option<&str> {
    let word = text.strip_prefix('/')?;
    let name = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    word.chars().all(name).then_some(word)
}

/// The commands that begin with `word`, those of connected bots first.
fn matching(view: &View, word: &str) -> Vec<Found> {
    let word = word.to_lowercase();
    let mut bots: Vec<&BotCommands> = view.community.commands.iter().collect();
    bots.sort_by_key(|b| (!view.online(b.id), b.name.to_lowercase(), b.id));
    (bots.into_iter())
        .flat_map(|b| {
            let name = view.author_name(b.id, &b.name).to_owned();
            let online = view.online(b.id);
            (b.commands.iter())
                .filter(|c| c.name.starts_with(&word))
                .map(move |c| Found {
                    bot: b.id,
                    name: name.clone(),
                    online,
                    command: c.clone(),
                })
        })
        .collect()
}

/// Said of a bot that isn't connected: it isn't told later what was asked.
fn away(bot: &str) -> String {
    format!("{bot} is offline, so it won't answer")
}

/// The commands to choose from, over the message box.
pub(super) struct Slash {
    found: Vec<Found>,
    chosen: usize,
    scroll: ScrollHandle,
}

/// The forms being filled in, by server address and channel.
pub(super) type Forms = HashMap<(String, String), (Entity<CommandForm>, Subscription)>;

impl Chat {
    fn here(&self) -> Option<(String, String)> {
        Some((self.server.clone()?, self.shown.clone()?))
    }

    /// The command being filled in for the channel on screen, unless a
    /// message is being edited or a voice message recorded.
    pub(super) fn form(&self) -> Option<Entity<CommandForm>> {
        if matches!(self.write, Write::Edit(_)) || self.taking.is_some() {
            return None;
        }
        Some(self.forms.get(&self.here()?)?.0.clone())
    }

    /// Opens, narrows or closes the command picker for what is in the box.
    pub(super) fn update_slash(&mut self, cx: &App) {
        let text = self.composer.read(cx).value();
        if !text.starts_with('/') {
            self.slash_closed = false;
        }
        let found = match typed(text) {
            Some(word)
                if !self.slash_closed
                    && !self.slash_draft
                    && !matches!(self.write, Write::Edit(_))
                    && self.files.is_empty()
                    && self.taking.is_none()
                    && self.form().is_none() =>
            {
                (self.session.read(cx).connected_view())
                    .filter(|v| v.text.can_command && v.text.channel == self.shown)
                    .map(|v| (matching(v, word), word.to_lowercase()))
            }
            _ => None,
        };
        let Some((found, word)) = found.filter(|(found, _)| !found.is_empty()) else {
            self.slash = None;
            return;
        };
        let exact = found.iter().position(|f| f.command.name == word);
        // The same one stays chosen while the list changes under it.
        let kept = self.slash.as_ref().and_then(|s| {
            let was = s.found.get(s.chosen)?;
            (found.iter()).position(|f| f.bot == was.bot && f.command.name == was.command.name)
        });
        let same = self.slash.as_ref().is_some_and(|s| s.found == found);
        let chosen = match same {
            true => kept,
            false => exact.or(kept),
        }
        .unwrap_or(0);
        let scroll = self.slash.take().map(|s| s.scroll).unwrap_or_default();
        self.slash = Some(Slash {
            found,
            chosen,
            scroll,
        });
    }

    /// The picker goes until the box is no longer about a command.
    pub(super) fn close_slash(&mut self, cx: &mut Context<Self>) {
        self.slash = None;
        self.slash_closed = true;
        cx.notify();
    }

    /// A key while the picker is open; whether it was for the picker.
    pub(super) fn slash_key(
        &mut self,
        key: FieldKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(slash) = &mut self.slash else {
            return false;
        };
        let n = slash.found.len();
        match key {
            FieldKey::Up => slash.chosen = (slash.chosen + n - 1) % n,
            FieldKey::Down => slash.chosen = (slash.chosen + 1) % n,
            FieldKey::Enter => {
                let (at, this) = (slash.chosen, cx.weak_entity());
                // The box is busy with the key.
                window.defer(cx, move |window, cx| {
                    let _ = this.update(cx, |chat, cx| chat.choose_command(at, window, cx));
                });
                return true;
            }
            FieldKey::Escape => self.close_slash(cx),
            FieldKey::ShiftEnter => return false,
        }
        if let Some(slash) = &self.slash {
            slash.scroll.scroll_to_item(slash.line_of(slash.chosen));
        }
        cx.notify();
        true
    }

    /// Tab chooses, as Enter does.
    pub(super) fn slash_tab(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        if key.key != "tab" || key.modifiers.modified() {
            return;
        }
        // An input method has Tab while it composes.
        if self.composer.read(cx).buffer().composing() {
            return;
        }
        if let Some(at) = self.slash.as_ref().map(|s| s.chosen) {
            window.prevent_default();
            cx.stop_propagation();
            self.choose_command(at, window, cx);
        }
    }

    /// A command takes the box's place, to fill in its options.
    pub(super) fn choose_command(
        &mut self,
        at: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.slash.as_ref().and_then(|s| s.found.get(at)).cloned();
        let (Some(found), Some((server, channel))) = (found, self.here()) else {
            return;
        };
        self.slash = None;
        self.composer.update(cx, |f, cx| f.clear(cx));
        let session = self.session.clone();
        let form = cx.new(|cx| CommandForm::new(session, server.clone(), found, cx));
        let heard = cx.subscribe_in(&form, window, Self::command_event);
        self.forms.insert((server, channel), (form.clone(), heard));
        form.update(cx, |f, cx| f.focus_first(window, cx));
        cx.notify();
    }

    fn command_event(
        &mut self,
        form: &Entity<CommandForm>,
        event: &CommandEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.form().as_ref() != Some(form) {
            return;
        }
        let Some(here) = self.here() else {
            return;
        };
        match event {
            CommandEvent::Changed => {}
            CommandEvent::Cancel => {
                self.forms.remove(&here);
                window.focus(&self.composer.focus_handle(cx), cx);
            }
            CommandEvent::Send(command) => {
                let Some(view) = self.session.read(cx).connected_view() else {
                    return;
                };
                let body = command.words(view);
                self.forms.remove(&here);
                let reply = match self.write {
                    Write::Reply(id) => Some(id),
                    _ => None,
                };
                self.write = Write::New;
                self.forget_unread_line(cx);
                window.focus(&self.composer.focus_handle(cx), cx);
                self.ask_bot(here.1, body, command.clone(), reply, cx);
            }
        }
        cx.notify();
    }

    /// The commands to choose from: each bot's under its name.
    pub(super) fn slash_list(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let slash = self.slash.as_ref()?;
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut last = None;
        for (i, f) in slash.found.iter().enumerate() {
            if last != Some(f.bot) {
                last = Some(f.bot);
                rows.push(slash_head(f));
            }
            rows.push(slash_row(i, f, i == slash.chosen, cx));
        }
        let bounds = self.box_bounds.get().unwrap_or_default();
        // Under the title bar.
        let above = bounds.top() - theme::scaled(56., window);
        let most = theme::scaled(320., window).min(above.max(theme::scaled(80., window)));
        Some(
            popover_surface()
                .id("vslash")
                .debug_selector(|| "vslash".into())
                .role(gpui::Role::ListBox)
                .aria_label("Commands")
                .w(bounds.size.width)
                .max_h(most)
                .p(sp(4.))
                .overflow_y_scroll()
                .track_scroll(&slash.scroll)
                // The box keeps the keyboard.
                .capture_any_mouse_down(|_, window, _| window.prevent_default())
                .children(rows)
                .into_any_element(),
        )
    }
}

impl Slash {
    pub(super) fn chosen(&self) -> usize {
        self.chosen
    }

    /// Where a command is among the rows drawn, its bot's names included.
    fn line_of(&self, at: usize) -> usize {
        let heads = (self.found.iter().take(at + 1))
            .fold((0, None), |(n, last), f| match last == Some(f.bot) {
                true => (n, last),
                false => (n + 1, Some(f.bot)),
            })
            .0;
        at + heads
    }
}

fn slash_head(f: &Found) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(sp(6.))
        .h(sp(26.))
        .px(sp(8.))
        .text_size(theme::TEXT_META)
        .text_color(theme::TEXT_3)
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::SEMIBOLD)
                .child(f.name.clone()),
        )
        .children(Tag::for_author(AuthorKind::Bot))
        .when(!f.online, |d| {
            d.child(div().flex_none().child(away(&f.name)))
        })
        .into_any_element()
}

fn slash_row(i: usize, f: &Found, active: bool, cx: &mut Context<Chat>) -> AnyElement {
    let (name, about) = (&f.command.name, &f.command.description);
    let of = tag::spoken(&f.name, AuthorKind::Bot);
    let label = match f.online {
        true => format!("/{name}, {about}, {of}"),
        false => format!("/{name}, {about}, {of}, {}", away(&f.name)),
    };
    div()
        .id(("vslash-row", i))
        .debug_selector(move || format!("vslash-row-{i}"))
        .role(gpui::Role::ListBoxOption)
        .aria_label(label)
        .aria_selected(active)
        .flex()
        .items_center()
        .gap(sp(10.))
        .h(sp(32.))
        .px(sp(8.))
        .rounded(theme::RADIUS_CONTROL)
        .cursor_pointer()
        .text_size(theme::TEXT_CONTROL)
        .when(active, |d| d.bg(theme::CONTROL_HOVER))
        .when(!f.online, |d| d.opacity(0.6))
        .child(
            div()
                .flex_none()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::TEXT)
                .child(format!("/{name}")),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme::TEXT_3)
                .child(about.clone()),
        )
        .on_hover(cx.listener(move |this, over: &bool, _, cx| {
            if *over && let Some(slash) = &mut this.slash {
                slash.chosen = i;
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, window, cx| this.choose_command(i, window, cx)))
        .into_any_element()
}

#[cfg(any(test, feature = "preview"))]
impl Chat {
    /// The preview's states of the picker and the form.
    pub(in crate::screens::voice) fn fixture_slash(
        &mut self,
        state: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = match state {
            "voice-slash" => "/",
            "voice-slash-filter" => "/re",
            "voice-slash-form-offline" => "/play",
            _ => "/remind",
        };
        window.focus(&self.composer.focus_handle(cx), cx);
        self.composer.update(cx, |f, cx| f.set_value(typed, cx));
        self.update_slash(cx);
        if !state.starts_with("voice-slash-form") {
            return;
        }
        self.choose_command(0, window, cx);
        let Some(form) = self.form() else {
            return;
        };
        form.update(cx, |form, cx| {
            let fill = |at: usize, text: &str, cx: &mut Context<CommandForm>| {
                if let Input::Text(field) | Input::Pick { field, .. } = &form.fields[at].input {
                    field.update(cx, |f, cx| f.set_value(text, cx));
                }
            };
            match state {
                "voice-slash-form-wrong" => {
                    fill(1, "soon", cx);
                    form.submit(cx);
                }
                "voice-slash-form-find" => {
                    fill(0, "Stretch", cx);
                    fill(1, "30", cx);
                    form.fields[2].input = Input::Truth(Some(false));
                    form.focus(3, window, cx);
                }
                _ => {}
            }
        });
    }
}

// ---- The form ------------------------------------------------------------------------

pub(super) enum CommandEvent {
    /// It may be another height now.
    Changed,
    Send(Invocation),
    Cancel,
}

/// Someone or something an option can be: what it is, what it is called and,
/// for a member, whether they are a bot.
#[derive(Clone, Debug, PartialEq)]
struct Choice {
    value: ArgumentValue,
    name: String,
    icon: Option<&'static str>,
    kind: AuthorKind,
}

enum Input {
    Text(Entity<TextField>),
    Truth(Option<bool>),
    /// Someone, a channel or a role, found by typing.
    Pick {
        field: Entity<TextField>,
        chosen: Option<Choice>,
        open: bool,
        /// What the arrow keys are on, not its row: the list changes under
        /// it as people come and go. None until something is typed, so that
        /// Enter in an empty field sends.
        active: Option<ArgumentValue>,
        scroll: ScrollHandle,
    },
}

struct OptionField {
    option: CommandOption,
    input: Input,
}

/// A chosen command and its options, in the message box's place.
pub(super) struct CommandForm {
    session: Entity<VoiceSession>,
    server: String,
    bot: u64,
    bot_name: String,
    command: SlashCommand,
    fields: Vec<OptionField>,
    /// Send was pressed: what is missing is said.
    tried: bool,
    /// Why it couldn't be sent as a whole.
    refused: Option<&'static str>,
    send: FocusHandle,
    scroll: ScrollHandle,
    /// How high the options may be.
    room: gpui::Rems,
    /// Whether they are higher than that, and how many aren't wholly in
    /// sight below, as last drawn.
    below: Rc<Cell<(bool, usize)>>,
}

impl EventEmitter<CommandEvent> for CommandForm {}

impl CommandForm {
    fn new(
        session: Entity<VoiceSession>,
        server: String,
        found: Found,
        cx: &mut Context<Self>,
    ) -> Self {
        // Names, and whether the bot is there, change.
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        // Those it needs first, each part as the bot lists them.
        let mut options = found.command.options.clone();
        options.sort_by_key(|o| !o.required);
        let fields = (options.into_iter().enumerate())
            .map(|(i, option)| Self::field(i, option, cx))
            .collect();
        Self {
            session,
            server,
            bot: found.bot,
            bot_name: found.name,
            command: found.command,
            fields,
            tried: false,
            refused: None,
            send: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            room: sp(200.),
            below: Default::default(),
        }
    }

    fn field(i: usize, option: CommandOption, cx: &mut Context<Self>) -> OptionField {
        if option.kind == OptionKind::Boolean {
            return OptionField {
                option,
                input: Input::Truth(None),
            };
        }
        let needed = if option.required { ", required" } else { "" };
        let label = format!("{}, {}{needed}", option.name, option.description);
        let hint = match option.kind {
            OptionKind::Integer => "A whole number",
            OptionKind::User => "Find someone",
            OptionKind::Channel => "Find a channel",
            OptionKind::Role => "Find a role",
            _ => "",
        };
        let keys = cx.weak_entity();
        let field = cx.new(|cx| {
            TextField::new(cx)
                .label(label)
                .placeholder(hint)
                .on_key(move |key, window, cx| {
                    keys.update(cx, |form, cx| form.key(i, key, window, cx))
                        .unwrap_or(false)
                })
        });
        cx.subscribe(&field, move |form: &mut Self, _, event: &FieldEvent, cx| {
            form.typed(i, event, cx)
        })
        .detach();
        let input = match option.kind {
            OptionKind::User | OptionKind::Channel | OptionKind::Role => Input::Pick {
                field,
                chosen: None,
                open: false,
                active: None,
                scroll: ScrollHandle::new(),
            },
            _ => Input::Text(field),
        };
        OptionField { option, input }
    }

    fn typed(&mut self, i: usize, event: &FieldEvent, cx: &mut Context<Self>) {
        match event {
            FieldEvent::Submit => self.submit(cx),
            FieldEvent::Focused => self.open_list(i, true),
            FieldEvent::Blurred => self.open_list(i, false),
            FieldEvent::Changed => {
                self.refused = None;
                let first = self.choices(i, cx).into_iter().next().map(|c| c.value);
                if let Input::Pick {
                    field,
                    chosen,
                    open,
                    active,
                    ..
                } = &mut self.fields[i].input
                {
                    let text = field.read(cx).value();
                    // Not the name just put there.
                    if chosen.as_ref().is_none_or(|c| c.name != text) {
                        *chosen = None;
                        *open = true;
                        *active = first.filter(|_| !text.trim().is_empty());
                    }
                }
            }
            _ => return,
        }
        cx.emit(CommandEvent::Changed);
        cx.notify();
    }

    fn open_list(&mut self, i: usize, on: bool) {
        self.scroll.scroll_to_item(i);
        if let Input::Pick {
            open,
            active,
            chosen,
            ..
        } = &mut self.fields[i].input
        {
            *open = on && chosen.is_none();
            if !on {
                *active = None;
            }
        }
    }

    /// The keys of option `i` before its field has them. The field is busy
    /// with the key, so changes to it come after.
    fn key(
        &mut self,
        i: usize,
        key: FieldKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let this = cx.weak_entity();
        // The typed text is being read by its own field.
        let listed = match &self.fields[i].input {
            Input::Pick { open: true, .. } => true,
            _ if key != FieldKey::Escape => return false,
            _ => false,
        };
        match key {
            FieldKey::Escape if !listed => {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |_, cx| cx.emit(CommandEvent::Cancel));
                });
            }
            FieldKey::Escape => {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |form, cx| {
                        // A list with nobody in it isn't seen: nothing to
                        // close but the command.
                        match form.choices(i, cx).is_empty() {
                            true => cx.emit(CommandEvent::Cancel),
                            false => form.open_list(i, false),
                        }
                        cx.notify();
                    });
                });
            }
            FieldKey::Up | FieldKey::Down => {
                window.defer(cx, move |_, cx| {
                    let _ = this.update(cx, |form, cx| form.step(i, key == FieldKey::Down, cx));
                });
            }
            FieldKey::Enter => {
                let Input::Pick {
                    active: Some(on), ..
                } = &self.fields[i].input
                else {
                    return false;
                };
                let on = on.clone();
                window.defer(cx, move |window, cx| {
                    let _ = this.update(cx, |form, cx| form.pick(i, &on, window, cx));
                });
            }
            FieldKey::ShiftEnter => return false,
        }
        cx.notify();
        true
    }

    fn step(&mut self, i: usize, down: bool, cx: &mut Context<Self>) {
        let found = self.choices(i, cx);
        let n = found.len();
        if let Input::Pick { active, scroll, .. } = &mut self.fields[i].input
            && n > 0
        {
            let was = (active.as_ref()).and_then(|on| found.iter().position(|c| c.value == *on));
            let at = match (was, down) {
                (None, true) => 0,
                (None, false) => n - 1,
                (Some(at), true) => (at + 1) % n,
                (Some(at), false) => (at + n - 1) % n,
            };
            *active = Some(found[at].value.clone());
            scroll.scroll_to_item(at);
            cx.notify();
        }
    }

    /// One of the list was chosen for option `i`: on to the next empty one.
    fn pick(
        &mut self,
        i: usize,
        value: &ArgumentValue,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = (self.choices(i, cx).into_iter()).find(|c| c.value == *value);
        let Some(picked) = picked else {
            // Gone from the list meanwhile, and nobody takes its place
            // unasked: said under the field.
            self.tried = true;
            cx.notify();
            return;
        };
        if let Input::Pick {
            field,
            chosen,
            open,
            active,
            ..
        } = &mut self.fields[i].input
        {
            let name = picked.name.clone();
            *chosen = Some(picked);
            (*open, *active) = (false, None);
            field.update(cx, |f, cx| f.set_value(&name, cx));
        }
        self.next_after(i, window, cx);
        cx.emit(CommandEvent::Changed);
        cx.notify();
    }

    fn next_after(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.fields.get(i + 1) {
            Some(_) => self.focus(i + 1, window, cx),
            None => window.focus(&self.send, cx),
        }
    }

    fn focus(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let handle = match &self.fields[i].input {
            Input::Text(field) | Input::Pick { field, .. } => field.focus_handle(cx),
            // Its first button.
            Input::Truth(_) => {
                let id = gpui::ElementId::from(("vcommand-truth", i));
                crate::ui::focus::handle(SharedString::from(format!("{id:?}-0")), window, cx)
            }
        };
        self.scroll.scroll_to_item(i);
        window.focus(&handle, cx);
    }

    pub(super) fn focus_first(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.fields.is_empty() {
            true => window.focus(&self.send, cx),
            false => self.focus(0, window, cx),
        }
    }

    fn view<'a>(&self, cx: &'a App) -> Option<&'a View> {
        self.session.read(cx).connection(&self.server)?.now()
    }

    /// Whom or what option `i` can be, going by what is typed.
    fn choices(&self, i: usize, cx: &App) -> Vec<Choice> {
        let (OptionField { option, input }, Some(view)) = (&self.fields[i], self.view(cx)) else {
            return Vec::new();
        };
        let Input::Pick { field, .. } = input else {
            return Vec::new();
        };
        choices(view, option.kind, field.read(cx).value())
    }

    /// What option `i` is now: nothing, a value, or why it can't be that.
    fn value(&self, i: usize, cx: &App) -> Result<Option<ArgumentValue>, &'static str> {
        let OptionField { option, input } = &self.fields[i];
        match input {
            Input::Truth(yes) => Ok(yes.map(ArgumentValue::Boolean)),
            Input::Text(field) => {
                let text = field.read(cx).value();
                if text.trim().is_empty() {
                    return Ok(None);
                }
                text_value(option.kind, text).map(Some)
            }
            Input::Pick {
                chosen: Some(choice),
                ..
            } => Ok(Some(choice.value.clone())),
            Input::Pick { field, .. } if field.read(cx).value().trim().is_empty() => Ok(None),
            Input::Pick { .. } => Err(match option.kind {
                OptionKind::User => "Choose someone from the list.",
                OptionKind::Channel => "Choose a channel from the list.",
                _ => "Choose a role from the list.",
            }),
        }
    }

    /// What is wrong with option `i`, to say under it now.
    fn error(&self, i: usize, cx: &App) -> Option<&'static str> {
        let option = &self.fields[i].option;
        match self.value(i, cx) {
            // Still being typed.
            Err(_) if !self.tried && matches!(self.fields[i].input, Input::Pick { .. }) => None,
            Err(why) => Some(why),
            Ok(None) if option.required && self.tried => Some(match option.kind {
                OptionKind::Boolean => "Choose yes or no.",
                OptionKind::User => "Choose someone.",
                OptionKind::Channel => "Choose a channel.",
                OptionKind::Role => "Choose a role.",
                _ => "This is needed.",
            }),
            Ok(_) => None,
        }
    }

    /// Why nothing can be sent here now, whatever is filled in.
    fn barred(&self, cx: &App) -> Option<&'static str> {
        let Some(view) = self.view(cx) else {
            return Some("You aren't connected to this server.");
        };
        if !view.text.can_command {
            return Some("You can't use commands in this channel any more.");
        }
        match self.current(view) {
            None => Some("The bot no longer has this command."),
            Some(_) => None,
        }
    }

    /// The command as its bot has it now.
    fn current<'a>(&self, view: &'a View) -> Option<&'a SlashCommand> {
        (view.community.commands.iter())
            .find(|b| b.id == self.bot)?
            .commands
            .iter()
            .find(|c| c.name == self.command.name)
    }

    /// Sends it, or says what is wrong.
    fn submit(&mut self, cx: &mut Context<Self>) {
        self.tried = true;
        self.refused = None;
        cx.emit(CommandEvent::Changed);
        cx.notify();
        if self.barred(cx).is_some() {
            return;
        }
        if let Some(i) = (0..self.fields.len()).find(|i| self.error(*i, cx).is_some()) {
            self.scroll.scroll_to_item(i);
            return;
        }
        let mut args: Vec<Argument> = Vec::new();
        // In the bot's order.
        for option in &self.command.options {
            let at = (self.fields.iter()).position(|f| f.option.name == option.name);
            if let Some(Ok(Some(value))) = at.map(|i| self.value(i, cx)) {
                args.push(Argument {
                    name: option.name.clone(),
                    value,
                });
            }
        }
        let command = Invocation {
            bot: self.bot,
            name: self.command.name.clone(),
            args,
        };
        let now = self.view(cx).and_then(|v| self.current(v));
        let changed = now.is_some_and(|now| now.options != self.command.options);
        let fits = now.map(|now| command.fits(now));
        match fits {
            Some(Ok(())) => cx.emit(CommandEvent::Send(command)),
            // What it needs isn't on screen when the bot changed it.
            Some(Err(why)) => self.refused = Some(if changed { CHANGED } else { why }),
            None => {}
        }
    }

    pub(super) fn set_room(&mut self, room: gpui::Rems) {
        self.room = room;
    }

    /// Finds how many options are out of sight below, once they are placed,
    /// and draws again when that has changed.
    fn measure(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (this, scroll) = (cx.weak_entity(), self.scroll.clone());
        let (was, n) = (self.below.clone(), self.fields.len());
        gpui::canvas(
            move |_, window, _| {
                let end = scroll.bounds().bottom() - scroll.offset().y + gpui::px(1.);
                let hidden = (0..n)
                    .filter_map(|i| scroll.bounds_for_item(i))
                    .filter(|b| b.bottom() > end)
                    .count();
                let now = (scroll.max_offset().y > gpui::px(0.), hidden);
                if was.replace(now) != now {
                    window.on_next_frame(move |_, cx| {
                        let _ = this.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_0()
    }

    fn header(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(sp(8.))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::TEXT)
                    .child(format!("/{}", self.command.name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(theme::TEXT_3)
                    .child(self.command.description.clone()),
            )
            .child(
                div()
                    .min_w_0()
                    .max_w(sp(160.))
                    .truncate()
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_2)
                    .child(self.bot_name.clone()),
            )
            .children(Tag::for_author(AuthorKind::Bot))
            .child(
                IconButton::new("vcommand-cancel", "close", "Cancel command")
                    .icon_size(sp(16.))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CommandEvent::Cancel))),
            )
            .into_any_element()
    }

    fn row(&self, i: usize, cx: &mut Context<Self>) -> AnyElement {
        let OptionField { option, input } = &self.fields[i];
        let error = self.error(i, cx);
        let input = match input {
            Input::Text(field) => field.clone().into_any_element(),
            Input::Truth(yes) => self.truth(i, option, *yes, cx),
            Input::Pick {
                field,
                open,
                active,
                scroll,
                ..
            } => self.finder(i, field, *open, active.as_ref(), scroll, cx),
        };
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap(sp(4.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(sp(6.))
                    .text_size(theme::TEXT_META)
                    .text_color(theme::TEXT_3)
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT_2)
                            .child(option.name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(option.description.clone()),
                    )
                    .when(!option.required, |d| {
                        d.child(div().flex_none().child("Optional"))
                    }),
            )
            .child(input)
            .when_some(error, |d, why| {
                d.child(
                    div()
                        .id(("vcommand-error", i))
                        .debug_selector(move || format!("vcommand-error-{i}"))
                        .role(gpui::Role::Alert)
                        .text_size(theme::TEXT_META)
                        .text_color(theme::DANGER_TEXT)
                        .child(why),
                )
            })
            .into_any_element()
    }

    fn truth(
        &self,
        i: usize,
        option: &CommandOption,
        yes: Option<bool>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // An option that isn't needed can be left out again.
        let choices: &'static [(&str, Option<bool>)] = match option.required {
            true => &[("Yes", Some(true)), ("No", Some(false))],
            false => &[("Yes", Some(true)), ("No", Some(false)), ("Not set", None)],
        };
        let at = choices.iter().position(|(_, v)| *v == yes);
        let this = cx.entity().downgrade();
        let needed = if option.required { ", required" } else { "" };
        div()
            .w(sp(if option.required { 140. } else { 220. }))
            .child(
                Segmented::new(
                    ("vcommand-truth", i),
                    choices.iter().map(|(words, _)| *words),
                    at.unwrap_or(usize::MAX),
                )
                .label(format!("{}, {}{needed}", option.name, option.description))
                .on_change(move |to, _, cx| {
                    let _ = this.update(cx, |form, cx| {
                        form.fields[i].input = Input::Truth(choices[to].1);
                        cx.emit(CommandEvent::Changed);
                        cx.notify();
                    });
                }),
            )
            .into_any_element()
    }

    /// The field of a person, channel or role, and those it finds.
    fn finder(
        &self,
        i: usize,
        field: &Entity<TextField>,
        open: bool,
        active: Option<&ArgumentValue>,
        scroll: &ScrollHandle,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let found = if open {
            self.choices(i, cx)
        } else {
            Vec::new()
        };
        let this = cx.entity().downgrade();
        let rows: Vec<AnyElement> = (found.iter().enumerate())
            .map(|(at, c)| {
                let on = active == Some(&c.value);
                let (over_it, value) = (c.value.clone(), c.value.clone());
                div()
                    .id(("vcommand-choice", at))
                    .debug_selector(move || format!("vcommand-choice-{at}"))
                    .role(gpui::Role::ListBoxOption)
                    .aria_label(tag::spoken(&c.name, c.kind))
                    .aria_selected(on)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(sp(6.))
                    .h(sp(30.))
                    .px(sp(8.))
                    .rounded(theme::RADIUS_CONTROL)
                    .cursor_pointer()
                    .text_size(theme::TEXT_CONTROL)
                    .text_color(if on { theme::TEXT } else { theme::TEXT_2 })
                    .when(on, |d| d.bg(theme::CONTROL_HOVER))
                    .children(
                        c.icon
                            .map(|i| Icon::new(i).size(sp(16.)).color(theme::TEXT_3)),
                    )
                    .child(div().min_w_0().truncate().child(c.name.clone()))
                    .children(Tag::for_author(c.kind))
                    .on_hover(cx.listener(move |form, over: &bool, _, cx| {
                        if *over && let Input::Pick { active, .. } = &mut form.fields[i].input {
                            *active = Some(over_it.clone());
                            cx.notify();
                        }
                    }))
                    .on_click(
                        cx.listener(move |form, _, window, cx| form.pick(i, &value, window, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        Popover::new(
            ("vcommand-find", i),
            open && !rows.is_empty(),
            field.clone(),
            move |_, cx| {
                let _ = this.update(cx, |form, cx| {
                    form.open_list(i, false);
                    cx.notify();
                });
            },
        )
        .block()
        .beside_players()
        .placement(Placement::AboveStart)
        .content(
            popover_surface()
                .id("vcommand-choices")
                .debug_selector(|| "vcommand-choices".into())
                .role(gpui::Role::ListBox)
                .aria_label(self.fields[i].option.name.clone())
                .flex()
                .flex_col()
                .w(sp(280.))
                .max_h(sp(200.))
                .p(sp(4.))
                .overflow_y_scroll()
                .track_scroll(scroll)
                // The field keeps the keyboard.
                .capture_any_mouse_down(|_, window, _| window.prevent_default())
                .children(rows),
        )
        .into_any_element()
    }
}

/// That the form goes on below what shows of it.
fn more_below(n: usize) -> AnyElement {
    let words = match n {
        1 => "1 more option below".to_owned(),
        n => format!("{n} more options below"),
    };
    div()
        .id("vcommand-more")
        .debug_selector(|| "vcommand-more".into())
        .role(gpui::Role::Label)
        .aria_label(words.clone())
        .flex()
        .items_center()
        .gap(sp(4.))
        .text_color(theme::TEXT_2)
        .child(Icon::new("expand_more").size(sp(16.)).color(theme::TEXT_2))
        .child(words)
        .into_any_element()
}

/// What a text or number option is given, or why it can't be that.
fn text_value(kind: OptionKind, text: &str) -> Result<ArgumentValue, &'static str> {
    use invid_core::command::{INTEGER_MAX, STRING_MAX};
    if kind != OptionKind::Integer {
        return match text.chars().count() > STRING_MAX {
            true => Err("That is too long: 1000 characters at most."),
            false => Ok(ArgumentValue::String(text.to_owned())),
        };
    }
    let text = text.trim();
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Enter a whole number, such as 20.");
    }
    match text.parse::<i64>() {
        Ok(n) if (-INTEGER_MAX..=INTEGER_MAX).contains(&n) => Ok(ArgumentValue::Integer(n)),
        _ => Err("That number is too large."),
    }
}

fn choices(view: &View, kind: OptionKind, typed: &str) -> Vec<Choice> {
    let word = typed.trim().trim_start_matches(['@', '#']).to_lowercase();
    let starts = |name: &str| {
        let name = name.to_lowercase();
        name.starts_with(&word) || name.split_whitespace().any(|w| w.starts_with(&word))
    };
    let mut out: Vec<Choice> = match kind {
        OptionKind::User => {
            let known = view.community.known.as_deref();
            let [online, away, offline] = model::group_users(known, &view.members, &[]);
            (online.into_iter().chain(away).chain(offline))
                .filter(|e| starts(&e.name) || starts(&e.account))
                .map(|e| Choice {
                    value: ArgumentValue::User(e.id),
                    // By both names, so people called alike can be told apart.
                    name: match e.name == e.account {
                        true => e.name,
                        false => format!("{} ({})", e.name, e.account),
                    },
                    icon: None,
                    kind: e.kind,
                })
                .collect()
        }
        OptionKind::Channel => (view.channels.iter())
            .filter_map(|row| match row {
                Row::Text { id, name, .. } => Some((id, name, "chat_bubble")),
                Row::Voice { id, name, .. } => Some((id, name, "volume_up")),
                Row::Category { .. } => None,
            })
            .filter(|(_, name, _)| starts(name))
            .map(|(id, name, icon)| Choice {
                value: ArgumentValue::Channel(id.clone()),
                name: name.clone(),
                icon: Some(icon),
                kind: AuthorKind::Person,
            })
            .collect(),
        OptionKind::Role => {
            let mut roles: Vec<_> = view.community.roles.iter().collect();
            roles.sort_by_key(|r| std::cmp::Reverse(r.position));
            (roles.into_iter())
                .filter(|r| starts(r.name.trim_start_matches('@')))
                .map(|r| Choice {
                    value: ArgumentValue::Role(r.id.clone()),
                    name: r.name.clone(),
                    icon: Some("shield"),
                    kind: AuthorKind::Person,
                })
                .collect()
        }
        _ => Vec::new(),
    };
    out.truncate(LISTED);
    out
}

impl Render for CommandForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (over, below) = self.below.get();
        let offline = (self.view(cx)).is_some_and(|v| !v.online(self.bot));
        let barred = self.barred(cx);
        let wrong = barred.or(self.refused);
        let rows: Vec<AnyElement> = (0..self.fields.len()).map(|i| self.row(i, cx)).collect();
        let note = match wrong {
            Some(why) => Some(
                div()
                    .id("vcommand-wrong")
                    .debug_selector(|| "vcommand-wrong".into())
                    .role(gpui::Role::Alert)
                    .text_color(theme::DANGER_TEXT)
                    .child(why),
            ),
            None => offline.then(|| {
                div()
                    .id("vcommand-offline")
                    .debug_selector(|| "vcommand-offline".into())
                    .role(gpui::Role::Status)
                    .text_color(theme::WARN)
                    .child(format!("{}.", away(&self.bot_name)))
            }),
        };
        div()
            .id("vcommand")
            .debug_selector(|| "vcommand".into())
            .role(gpui::Role::Form)
            .aria_label(format!(
                "Command /{} of {}",
                self.command.name, self.bot_name
            ))
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(CommandEvent::Cancel);
                }
            }))
            .flex()
            .flex_col()
            .gap(sp(10.))
            .px(sp(12.))
            .py(sp(10.))
            .child(self.header(cx))
            .when(!rows.is_empty(), |d| {
                d.child(
                    div()
                        .relative()
                        .child(
                            div()
                                .id("vcommand-options")
                                .flex()
                                .flex_col()
                                .gap(sp(10.))
                                .max_h(self.room)
                                // Beside the fields, not over them.
                                .when(over, |d| d.pr(sp(12.)))
                                .overflow_y_scroll()
                                .track_scroll(&self.scroll)
                                .children(rows),
                        )
                        .child(self.measure(cx))
                        .child(Scrollbar::new("vcommand-options-bar", &self.scroll)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(theme::TEXT_META)
                            .children((below > 0).then(|| more_below(below)))
                            .children(note),
                    )
                    .child(
                        Button::new("vcommand-send", "Send")
                            .primary()
                            .small()
                            .icon("send")
                            .track_focus(&self.send)
                            .disabled(barred.is_some())
                            .on_click(cx.listener(|form, _, window, cx| {
                                form.submit(cx);
                                // On to what is wrong.
                                if let Some(i) =
                                    (0..form.fields.len()).find(|i| form.error(*i, cx).is_some())
                                {
                                    form.focus(i, window, cx);
                                }
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::fixtures::{self, press};
    use gpui::{TestAppContext, VisualTestContext};
    use invid_core::text::Post;

    fn open(cx: &mut TestAppContext) -> (Entity<Chat>, &mut VisualTestContext) {
        let (screen, cx) = fixtures::window("voice-bots", cx);
        let chat = screen.read_with(cx, |s, _| s.chat().clone());
        chat.update_in(cx, |c, window, cx| c.focus_composer(window, cx));
        cx.run_until_parked();
        (chat, cx)
    }

    fn view(chat: &Entity<Chat>, cx: &mut VisualTestContext, change: impl FnOnce(&mut View)) {
        chat.update(cx, |c, cx| {
            c.session.clone().update(cx, |s, cx| {
                let address = s.viewed_address();
                change(s.fixture_view(&address).unwrap());
                cx.notify();
            })
        });
        cx.run_until_parked();
    }

    fn invoked(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<(Post, Invocation)> {
        chat.read_with(cx, |c, cx| {
            let session = c.session.read(cx);
            let live = session.connection(&session.viewed_address()).unwrap();
            live.invoked.borrow().clone()
        })
    }

    fn sent(chat: &Entity<Chat>, what: &str, cx: &mut VisualTestContext) -> usize {
        chat.read_with(cx, |c, cx| {
            let session = c.session.read(cx);
            let live = session.connection(&session.viewed_address()).unwrap();
            live.sent.borrow().iter().filter(|k| **k == what).count()
        })
    }

    fn listed(chat: &Entity<Chat>, cx: &mut VisualTestContext) -> Vec<String> {
        chat.read_with(cx, |c, _| {
            (c.slash.iter().flat_map(|s| &s.found))
                .map(|f| f.command.name.clone())
                .collect()
        })
    }

    #[test]
    fn numbers_and_texts_say_why_not() {
        let number = |text| text_value(OptionKind::Integer, text);
        assert_eq!(number(" -20 "), Ok(ArgumentValue::Integer(-20)));
        for wrong in ["soon", "-", "2.5", "+3", "1e3"] {
            assert_eq!(number(wrong), Err("Enter a whole number, such as 20."));
        }
        assert_eq!(number("9007199254740992"), Err("That number is too large."));
        let long = "x".repeat(1001);
        assert!(text_value(OptionKind::String, &long).is_err());
        assert!(text_value(OptionKind::String, &long[1..]).is_ok());
    }

    #[gpui::test]
    fn a_slash_lists_narrows_and_sends(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("/");
        // Those of the bot that is there first.
        assert_eq!(
            listed(&chat, cx),
            ["roll", "remind", "coin", "play", "repeat"]
        );
        assert!(cx.debug_bounds("vslash").is_some());
        cx.simulate_input("ro");
        assert_eq!(listed(&chat, cx), ["roll"]);
        press("tab", cx);
        assert!(cx.debug_bounds("vcommand").is_some());
        // The one it needs comes first, and Enter without it sends nothing.
        press("enter", cx);
        assert!(cx.debug_bounds("vcommand-error-0").is_some());
        cx.simulate_input("20");
        assert!(cx.debug_bounds("vcommand-error-0").is_none());
        press("tab", cx);
        cx.simulate_input("ev");
        assert!(cx.debug_bounds("vcommand-choices").is_some());
        press("enter", cx);
        assert!(invoked(&chat, cx).is_empty());
        // On to Send.
        press("enter", cx);
        let went = invoked(&chat, cx);
        assert_eq!(went.len(), 1);
        let (post, command) = &went[0];
        assert_eq!(post.body, "/roll for:@eve sides:20");
        let names: Vec<_> = command.args.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["for", "sides"]);
        assert_eq!(command.arg("for"), Some(&ArgumentValue::User(5)));
        assert_eq!(sent(&chat, "post", cx), 0);
        chat.read_with(cx, |c, _| assert!(c.forms.is_empty() && c.slash.is_none()));
        // The keyboard is back in the box.
        cx.simulate_input("hi");
        chat.read_with(cx, |c, cx| assert_eq!(c.composer.read(cx).value(), "hi"));
    }

    #[gpui::test]
    fn a_slash_is_text_where_it_should_be(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        // Not at the start, or with more after the name.
        cx.simulate_input("a /ro");
        assert!(listed(&chat, cx).is_empty());
        chat.update(cx, |c, cx| {
            c.composer.update(cx, |f, cx| f.set_value("/roll 20", cx))
        });
        cx.run_until_parked();
        assert!(listed(&chat, cx).is_empty());
        press("enter", cx);
        assert_eq!(sent(&chat, "post", cx), 1);
        assert!(invoked(&chat, cx).is_empty());
        // Escape closes the list until the box is about something else.
        cx.simulate_input("/r");
        assert!(!listed(&chat, cx).is_empty());
        press("escape", cx);
        cx.simulate_input("o");
        assert!(listed(&chat, cx).is_empty());
        chat.update(cx, |c, cx| c.composer.update(cx, |f, cx| f.clear(cx)));
        cx.run_until_parked();
        cx.simulate_input("/r");
        assert!(!listed(&chat, cx).is_empty());
        // The permission goes.
        view(&chat, cx, |v| v.text.can_command = false);
        assert!(listed(&chat, cx).is_empty());
        view(&chat, cx, |v| v.text.can_command = true);
        assert!(!listed(&chat, cx).is_empty());
        // Editing a message.
        chat.update_in(cx, |c, window, cx| {
            c.composer.update(cx, |f, cx| f.clear(cx));
            let mine = c.messages.iter().find(|m| m.mine).cloned().unwrap();
            c.edit(&mine, window, cx);
            c.composer.update(cx, |f, cx| f.set_value("/r", cx));
        });
        cx.run_until_parked();
        assert!(listed(&chat, cx).is_empty());
    }

    #[gpui::test]
    fn a_form_gives_up_what_no_longer_holds(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("/coin");
        press("enter", cx);
        assert!(cx.debug_bounds("vcommand").is_some());
        // Its bot leaves: said, and it can still be sent.
        view(&chat, cx, |v| {
            let mut members = (*v.members).clone();
            members.retain(|m| m.kind != AuthorKind::Bot);
            v.members = members.into();
        });
        assert!(cx.debug_bounds("vcommand-offline").is_some());
        // The command goes: nothing is sent.
        let commands = chat.read_with(cx, |c, cx| {
            let view = c.session.read(cx).connected_view().unwrap();
            view.community.commands.clone()
        });
        view(&chat, cx, |v| v.community.commands = Default::default());
        assert!(cx.debug_bounds("vcommand-wrong").is_some());
        chat.update(cx, |c, cx| {
            c.form().unwrap().update(cx, |f, cx| f.submit(cx))
        });
        cx.run_until_parked();
        assert!(invoked(&chat, cx).is_empty());
        view(&chat, cx, |v| v.community.commands = commands);
        press("enter", cx);
        assert_eq!(invoked(&chat, cx).len(), 1);
        // Escape gives one up.
        cx.simulate_input("/coin");
        press("enter", cx);
        press("escape", cx);
        assert!(cx.debug_bounds("vcommand").is_none());
        chat.read_with(cx, |c, _| assert!(c.forms.is_empty()));
    }

    #[gpui::test]
    fn a_command_is_drawn_from_its_record_and_not_edited(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        chat.read_with(cx, |c, cx| {
            let view = c.session.read(cx).connected_view().unwrap();
            let mut m = c.messages[0].clone();
            // A changed app may say anything beside it.
            if let Content::Text { body, .. } = &mut m.content {
                *body = "/roll for:@eve sides:2".into();
            }
            m.mine = true;
            assert_eq!(plain(view, &m), "/roll for: @ben sides: 20");
            assert!(m.command.is_some());
            assert!(!editable(&m));
            m.command = None;
            assert_eq!(plain(view, &m), "/roll for:@eve sides:2");
            assert!(editable(&m));
            // Only a text option can mention anyone.
            let say = |value| {
                let command = Invocation {
                    bot: 1 << 52,
                    name: "say".into(),
                    args: vec![Argument {
                        name: "text".into(),
                        value,
                    }],
                };
                let parts = parts(view, &command, &|_| false);
                lines::read_pieces(&parts).any(Piece::mentions)
            };
            assert!(say(ArgumentValue::String("@everyone up".into())));
            assert!(!say(ArgumentValue::User(2)));
        });
        // Up in the empty box passes the command by: the message before it.
        let expect = chat.read_with(cx, |c, _| {
            let last = c.messages.iter().rev().find(|m| m.mine).unwrap();
            assert!(last.command.is_some());
            c.messages.iter().rev().find(|m| editable(m)).unwrap().id
        });
        press("up", cx);
        chat.read_with(cx, |c, _| assert_eq!(c.write, Write::Edit(expect)));
    }

    /// Fills in /roll up to the person it is for, with `typed` there.
    fn roll_for(typed: &str, cx: &mut VisualTestContext) {
        cx.simulate_input("/roll");
        press("enter", cx);
        cx.simulate_input("20");
        press("tab", cx);
        cx.simulate_input(typed);
        cx.run_until_parked();
    }

    fn change_member(chat: &Entity<Chat>, cx: &mut VisualTestContext, id: u64, name: Option<&str>) {
        view(chat, cx, |v| {
            let mut members = (*v.members).clone();
            members.retain(|m| m.id != id);
            members.extend(name.map(|name| fixtures::member(id, name, None)));
            v.members = members.into();
        });
    }

    #[gpui::test]
    fn a_text_cannot_pass_for_another_option(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        chat.read_with(cx, |c, cx| {
            let view = c.session.read(cx).connected_view().unwrap();
            let say = |text: &str| Invocation {
                bot: 1 << 52,
                name: "say".into(),
                args: vec![Argument {
                    name: "text".into(),
                    value: ArgumentValue::String(text.into()),
                }],
            };
            let sly = say("spam who: @eve");
            assert_eq!(
                words(view, &sly),
                "/say text: \u{201C}spam who: @eve\u{201D}"
            );
            let [lines::Part::Inline { runs, .. }] = &parts(view, &sly, &|_| false)[..] else {
                panic!("one paragraph");
            };
            // Only what the command itself names is bold.
            let bold: String = (runs.iter().filter(|(style, _)| style.bold))
                .flat_map(|(_, pieces)| pieces)
                .map(|p| match p {
                    Piece::Text(t) => t.as_str(),
                    other => panic!("{other:?}"),
                })
                .collect();
            assert_eq!(bold, "/say text:");
            // Nor ends its quotes, its line or its direction.
            let odd = "a\u{201D} who: \"x\r\n\u{202E}b\u{2067}\u{2028}c\u{200B}";
            let shown = words(view, &say(odd));
            assert_eq!(shown, "/say text: \u{201C}a' who: 'x b c\u{201D}");
            let drawn: String = lines::read_pieces(&parts(view, &say(odd), &|_| false))
                .map(|p| match p {
                    Piece::Text(t) => t.clone(),
                    other => panic!("{other:?}"),
                })
                .collect();
            assert!(!drawn.contains(['\n', '\r', '\u{202E}', '\u{2067}', '\u{2028}']));
            // An emoji of several people stays one.
            assert_eq!(clean("👩\u{200D}🚀"), "👩\u{200D}🚀");
        });
    }

    #[gpui::test]
    fn the_highlight_stays_on_whom_it_was(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        roll_for("a", cx);
        // Someone comes in above the one highlighted.
        change_member(&chat, cx, 40, Some("aaron"));
        let form = chat.read_with(cx, |c, _| c.form().unwrap());
        form.read_with(cx, |f, cx| {
            let names: Vec<_> = f.choices(1, cx).into_iter().map(|c| c.name).collect();
            assert_eq!(names[..2], ["aaron", "ana"]);
        });
        press("enter", cx);
        press("enter", cx);
        let went = invoked(&chat, cx);
        assert_eq!(
            went[0].1.arg("for"),
            Some(&ArgumentValue::User(fixtures::ANA))
        );
        // It arrived: the next one needn't wait for it.
        let nonce = went[0].0.nonce;
        view(&chat, cx, |v| {
            Arc::make_mut(&mut v.text.sends).insert(nonce, invid_core::text::Sending::Sent(900));
        });
        // The one highlighted leaves: Enter takes nobody else.
        roll_for("aa", cx);
        change_member(&chat, cx, 40, Some("bo"));
        change_member(&chat, cx, 41, Some("aamir"));
        press("enter", cx);
        assert_eq!(invoked(&chat, cx).len(), 1);
        assert!(cx.debug_bounds("vcommand-error-1").is_some());
        press("down", cx);
        press("enter", cx);
        press("enter", cx);
        assert_eq!(
            invoked(&chat, cx)[1].1.arg("for"),
            Some(&ArgumentValue::User(41))
        );
    }

    #[gpui::test]
    fn escape_closes_a_list_seen_and_gives_up_past_one_that_is_not(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        roll_for("ev", cx);
        press("escape", cx);
        assert!(cx.debug_bounds("vcommand-choices").is_none());
        assert!(cx.debug_bounds("vcommand").is_some());
        press("escape", cx);
        assert!(cx.debug_bounds("vcommand").is_none());
        roll_for("nobody", cx);
        assert!(cx.debug_bounds("vcommand-choices").is_none());
        press("escape", cx);
        chat.read_with(cx, |c, _| assert!(c.forms.is_empty()));
    }

    #[gpui::test]
    fn a_file_attached_closes_the_picker(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("/ro");
        assert!(!listed(&chat, cx).is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "a").unwrap();
        let item = gpui::ClipboardItem {
            entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                vec![path].into(),
            ))],
        };
        assert!(chat.update(cx, |c, cx| c.paste(&item, cx)));
        cx.run_until_parked();
        assert!(listed(&chat, cx).is_empty());
        // Enter would send the file with the words, not ask a bot.
        assert!(cx.debug_bounds("vslash").is_none());
        chat.update(cx, |c, cx| {
            c.files.clear();
            c.update_slash(cx);
        });
        assert!(!listed(&chat, cx).is_empty());
    }

    #[gpui::test]
    fn a_form_waits_for_an_edit_and_for_its_channel(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("/roll");
        press("enter", cx);
        cx.simulate_input("2");
        // An edit has the box meanwhile.
        chat.update_in(cx, |c, window, cx| {
            let mine = c.messages.iter().rev().find(|m| editable(m)).cloned();
            c.edit(&mine.unwrap(), window, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("vcommand").is_none());
        press("escape", cx);
        assert!(cx.debug_bounds("vcommand").is_some());
        // And the keyboard is back in the form.
        press("end", cx);
        cx.simulate_input("0");
        let sides = |chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, cx| c.form().map(|f| f.read(cx).value(0, cx)))
        };
        assert_eq!(sides(&chat, cx), Some(Ok(Some(ArgumentValue::Integer(20)))));
        // Another channel has a box of its own, and this one its form.
        view(&chat, cx, |v| v.text.channel = Some("gaming".into()));
        assert_eq!(sides(&chat, cx), None);
        view(&chat, cx, |v| v.text.channel = Some("lobby".into()));
        assert_eq!(sides(&chat, cx), Some(Ok(Some(ArgumentValue::Integer(20)))));
        // What it is sent as a reply to.
        chat.update_in(cx, |c, window, cx| c.reply(91, window, cx));
        cx.run_until_parked();
        press("enter", cx);
        let went = invoked(&chat, cx);
        assert_eq!((went.len(), went[0].0.reply), (1, Some(91)));
        chat.read_with(cx, |c, _| assert_eq!(c.write, Write::New));
    }

    #[gpui::test]
    fn a_command_goes_to_the_thread_it_was_filled_in_for(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        view(&chat, cx, |v| {
            v.text.parent = v.text.channel.replace("thread-0".into());
            v.text.thread = serde_json::from_value(serde_json::json!({
                "id": "thread-0", "name": "Raid plans", "kind": "thread",
                "parentId": "lobby", "originId": null, "creatorId": 1,
                "count": 1, "locked": false, "archived": false
            }))
            .ok();
            assert!(v.text.thread.is_some());
        });
        cx.simulate_input("/coin");
        press("enter", cx);
        press("enter", cx);
        let went = invoked(&chat, cx);
        assert_eq!((went.len(), went[0].0.channel.as_str()), (1, "thread-0"));
    }

    #[gpui::test]
    fn a_command_changed_meanwhile_is_not_sent(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_input("/coin");
        press("enter", cx);
        // It needs something now that the form doesn't have.
        view(&chat, cx, |v| {
            let mut bots = (*v.community.commands).clone();
            let commands = bots.iter_mut().flat_map(|b| &mut b.commands);
            for c in commands.filter(|c| c.name == "coin") {
                c.options.push(CommandOption {
                    name: "times".into(),
                    description: "How often".into(),
                    kind: OptionKind::Integer,
                    required: true,
                });
            }
            v.community.commands = bots.into();
        });
        press("enter", cx);
        assert!(invoked(&chat, cx).is_empty());
        let form = chat.read_with(cx, |c, _| c.form().unwrap());
        form.read_with(cx, |f, _| assert_eq!(f.refused, Some(CHANGED)));
    }

    #[gpui::test]
    fn a_command_that_may_have_arrived_says_so_before_it_goes_again(cx: &mut TestAppContext) {
        use crate::outbox::Stage;
        use invid_core::{
            asked::{Denied, Why},
            text::Sending,
        };
        let (chat, cx) = open(cx);
        let coin = |cx: &mut VisualTestContext| {
            cx.simulate_input("/coin");
            press("enter", cx);
            press("enter", cx);
        };
        let heard = |chat: &Entity<Chat>, nonce, now, cx: &mut VisualTestContext| {
            view(chat, cx, |v| {
                Arc::make_mut(&mut v.text.sends).insert(nonce, now);
            })
        };
        let row = |chat: &Entity<Chat>, cx: &mut VisualTestContext| {
            chat.read_with(cx, |c, _| {
                let p = c.pending_here()?.items().first()?;
                Some((p.stage.clone(), p.draft.unsure()))
            })
        };
        // Refused: it can go again without a word.
        coin(cx);
        let nonce = invoked(&chat, cx)[0].0.nonce;
        heard(&chat, nonce, Sending::Failed("Slow down.".into()), cx);
        assert_eq!(
            row(&chat, cx),
            Some((Stage::Failed(Some("Slow down.".into())), false))
        );
        let again = |cx: &mut VisualTestContext| {
            let retry = cx.debug_bounds("pending-retry").expect("Retry");
            cx.simulate_click(retry.center(), gpui::Modifiers::none());
            cx.run_until_parked();
            invoked(&chat, cx).last().unwrap().0.nonce
        };
        let failed = |why| {
            Sending::Failed(Denied {
                why,
                message: "The connection was lost.".into(),
            })
        };
        // Never sent: the same, whatever the words.
        let nonce = again(cx);
        heard(&chat, nonce, failed(Why::NotYet), cx);
        assert!(matches!(row(&chat, cx), Some((Stage::Failed(_), false))));
        // No answer: the bot may have it.
        let nonce = again(cx);
        heard(&chat, nonce, failed(Why::Unknown), cx);
        let (stage, unsure) = row(&chat, cx).unwrap();
        assert!(matches!(stage, Stage::Failed(Some(_))) && unsure);
        // And it had: the late answer settles it, and nothing goes twice.
        heard(&chat, nonce, Sending::Sent(900), cx);
        assert!(matches!(row(&chat, cx), None | Some((Stage::Sent, _))));
        assert_eq!(invoked(&chat, cx).len(), 3);
    }

    #[gpui::test]
    fn a_long_form_says_there_is_more(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        cx.simulate_resize(gpui::size(gpui::px(940.), gpui::px(600.)));
        cx.simulate_input("/remind");
        press("enter", cx);
        let again = |cx: &mut VisualTestContext| {
            chat.update(cx, |c, cx| {
                c.form().unwrap().update(cx, |_, cx| cx.notify())
            });
            cx.run_until_parked();
        };
        again(cx);
        assert!(cx.debug_bounds("vcommand-more").is_some());
        let form = chat.read_with(cx, |c, _| c.form().unwrap());
        form.read_with(cx, |f, _| assert!(f.below.get().1 >= 3));
        // Not once the last is in sight.
        form.update_in(cx, |f, window, cx| f.focus(5, window, cx));
        again(cx);
        again(cx);
        form.read_with(cx, |f, _| assert_eq!(f.below.get(), (true, 0)));
        assert!(cx.debug_bounds("vcommand-more").is_none());
    }

    #[gpui::test]
    fn the_lists_leave_a_player_in_place(cx: &mut TestAppContext) {
        let (_, cx) = open(cx);
        let hides = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| crate::ui::layers::others_open(window, cx, None))
        };
        let covers = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let id = window.window_handle().window_id();
                (crate::ui::cover::covers(id, cx).iter())
                    .map(|c| c.bounds)
                    .collect::<Vec<_>>()
            })
        };
        cx.simulate_input("/ro");
        let list = cx.debug_bounds("vslash").unwrap();
        assert!(!hides(cx) && covers(cx).contains(&list), "{list:?}");
        press("enter", cx);
        cx.simulate_input("20");
        press("tab", cx);
        cx.simulate_input("e");
        let list = cx.debug_bounds("vcommand-choices").unwrap();
        assert!(!hides(cx) && covers(cx).contains(&list), "{list:?}");
    }

    /// Someone edits a command from elsewhere: it has no record any more,
    /// so it is text like any other, here as in every app.
    #[gpui::test]
    fn a_command_edited_elsewhere_is_ordinary_text(cx: &mut TestAppContext) {
        let (chat, cx) = open(cx);
        let coin = |v: &View| v.text.messages.iter().rposition(|m| m.mine).unwrap();
        let used = |cx: &mut VisualTestContext| cx.debug_bounds("vcommand-used").is_some();
        // Only the last of them stays a command until it is edited too.
        view(&chat, cx, |v| {
            let last = coin(v);
            for (i, m) in Arc::make_mut(&mut v.text.messages).iter_mut().enumerate() {
                if i != last {
                    m.command = None;
                }
            }
        });
        assert!(used(cx));
        let id = chat.read_with(cx, |c, _| {
            let m = c.messages.iter().rev().find(|m| m.mine).unwrap();
            assert!(!editable(m));
            m.id
        });
        view(&chat, cx, |v| {
            let last = coin(v);
            let m = &mut Arc::make_mut(&mut v.text.messages)[last];
            m.command = None;
            m.edited = true;
            if let Content::Text { body, .. } = &mut m.content {
                *body = "/coin twice".into();
            }
        });
        assert!(!used(cx));
        chat.read_with(cx, |c, cx| {
            let view = c.session.read(cx).connected_view().unwrap();
            let m = c.messages.iter().find(|m| m.id == id).unwrap();
            assert!(m.edited && editable(m));
            assert_eq!(plain(view, m), "/coin twice");
        });
        // Up edits it, as the last message of one's own.
        press("up", cx);
        chat.read_with(cx, |c, cx| {
            assert_eq!(c.write, Write::Edit(id));
            assert_eq!(c.composer.read(cx).value(), "/coin twice");
        });
    }
}
