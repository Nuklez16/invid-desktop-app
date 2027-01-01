//! Custom statuses: how one shows by a person's name, and the editor for
//! one's own, in a dialog and in Settings › Away.
use super::session::{VoiceSession, now_ms};
use crate::theme;
use crate::ui::{
    Button, FieldChrome, FieldEvent, IconButton, Select, StatusLine, TextField, context_menu,
    profile_card::Person,
};
use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window, div, prelude::*,
};
use invid_core::community::Request;
use invid_core::session::View;
use invid_core::status::{ClearAfter, CustomStatus};
use invid_core::text::AuthorKind;

/// A menu's row for one's own status.
pub fn menu_label(set: bool) -> &'static str {
    if set {
        "Edit status…"
    } else {
        "Set status…"
    }
}

/// A status ready to draw; a server emoji's picture comes when it loads.
pub fn line(
    session: &Entity<VoiceSession>,
    view: &View,
    status: &CustomStatus,
    cx: &mut App,
) -> StatusLine {
    let emojis = &view.community.emojis;
    let picture = (status.picture(emojis))
        .and_then(|e| super::pictures::custom_emoji(session, emojis, &e.name, cx));
    StatusLine {
        glyph: status.glyph().map(str::to_owned),
        picture,
        text: status.text.clone(),
        words: status.words(emojis),
    }
}

/// Someone's profile card on this server. `account` finds their profile;
/// the picture is the caller's.
pub fn person(
    session: &Entity<VoiceSession>,
    view: &View,
    id: u64,
    account: &str,
    cx: &mut App,
) -> Person {
    let member = view.members.iter().find(|m| m.id == id);
    let custom = member
        .and_then(|m| m.status_at(now_ms()))
        .map(|s| line(session, view, s, cx))
        .filter(|s| !s.words.is_empty());
    let bot = (view.kind_of(id) == AuthorKind::Bot).then(|| bot(view, id));
    let status = match (&bot, member) {
        (Some(_), Some(_)) => Some("Online".into()),
        (Some(_), None) => Some("Offline".into()),
        _ => member.map(super::sidebar::member_profile_status),
    };
    Person {
        id,
        name: account.to_owned(),
        nickname: (view.account_behind(id)).and_then(|_| view.name_of(id).map(str::to_owned)),
        status,
        custom,
        avatar: None,
        bot,
    }
}

/// What a bot's card says of it.
fn bot(view: &View, id: u64) -> crate::ui::profile_card::Bot {
    let live = view.members.iter().find(|m| m.id == id);
    let known = (view.community.known.iter().flatten()).find(|k| k.user_id == id);
    let (held, admin): (&[String], bool) = match (live, known) {
        (Some(m), _) => (&m.roles, m.admin),
        (None, Some(k)) => (&k.role_ids, false),
        (None, None) => (&[], false),
    };
    let made_by = (view.community.bots.iter().flatten())
        .find(|b| b.id == id)
        .map(|b| (view.author_name(b.creator.id, &b.creator.name)).to_owned());
    crate::ui::profile_card::Bot {
        roles: (super::model::roles_held(&view.community.roles, held, admin).iter())
            .map(|r| r.name.clone())
            .collect(),
        made_by,
        commands: (view.community.commands.iter())
            .find(|b| b.id == id)
            .map(|b| b.commands.iter().map(|c| c.name.clone()).collect())
            .unwrap_or_default(),
    }
}

/// The editor is finished with: saved, cleared or cancelled.
pub struct Done;

/// "Clear after": one of the choices, or the end a saved status has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ends {
    At(u64),
    After(ClearAfter),
}

impl Ends {
    fn of(status: Option<&CustomStatus>) -> Self {
        status
            .and_then(|s| s.until)
            .map_or(Self::After(ClearAfter::Never), Self::At)
    }

    fn until(self) -> Option<u64> {
        match self {
            Self::At(until) => Some(until),
            Self::After(after) => after.until(),
        }
    }
}

pub struct StatusEditor {
    session: Entity<VoiceSession>,
    field: Entity<TextField>,
    emoji: Option<String>,
    /// The server whose emoji it is, if it is one of a server's: the others
    /// can't show it, and aren't sent it.
    emoji_from: Option<String>,
    ends: Ends,
    /// The status the fields were filled from.
    loaded: Option<CustomStatus>,
    /// In a dialog, with a Cancel button.
    dialog: bool,
    _field: Subscription,
}

impl EventEmitter<Done> for StatusEditor {}

impl Focusable for StatusEditor {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.field.focus_handle(cx)
    }
}

impl StatusEditor {
    pub fn new(session: Entity<VoiceSession>, dialog: bool, cx: &mut Context<Self>) -> Self {
        let field = cx.new(|cx| {
            TextField::new(cx)
                .chrome(FieldChrome::Large)
                .label("Custom status")
                .placeholder("What are you up to?")
        });
        let sub = cx.subscribe(&field, |this: &mut Self, _, e: &FieldEvent, cx| match e {
            FieldEvent::Submit => this.save(cx),
            _ => cx.notify(),
        });
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            session,
            field,
            emoji: None,
            emoji_from: None,
            ends: Ends::of(None),
            loaded: None,
            dialog,
            _field: sub,
        };
        let status = this.current(cx);
        this.load(status, cx);
        this
    }

    /// The status set now: the session's, or the saved one while connected
    /// to nothing.
    fn current(&self, cx: &App) -> Option<CustomStatus> {
        let session = self.session.read(cx);
        let status = match session.voice_view() {
            Some(view) => view.community.status.clone(),
            None => session.profile().and_then(|p| p.voice_settings().status),
        };
        status.filter(|s| !s.over(now_ms()))
    }

    fn load(&mut self, status: Option<CustomStatus>, cx: &mut Context<Self>) {
        let text = status.as_ref().map_or("", |s| s.text.as_str());
        self.field.update(cx, |f, cx| f.set_value(text, cx));
        self.emoji = status.as_ref().and_then(|s| s.emoji.clone());
        self.emoji_from = status.as_ref().and_then(|s| s.from.clone());
        self.ends = Ends::of(status.as_ref());
        self.loaded = status;
    }

    fn touched(&self, cx: &App) -> bool {
        let loaded = self.loaded.as_ref();
        self.field.read(cx).value() != loaded.map_or("", |s| s.text.as_str())
            || self.emoji != loaded.and_then(|s| s.emoji.clone())
            || self.emoji_from != loaded.and_then(|s| s.from.clone())
            || self.ends != Ends::of(loaded)
    }

    /// Follow a status set elsewhere or ended meanwhile, unless this one is
    /// being edited.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let now = self.current(cx);
        if now == self.loaded {
            return;
        }
        if self.touched(cx) {
            self.loaded = now;
        } else {
            self.load(now, cx);
        }
    }

    fn made(&self, cx: &App) -> Result<Option<CustomStatus>, &'static str> {
        let text = self.field.read(cx).value();
        let made = CustomStatus::new(text, self.emoji.as_deref(), self.ends.until())?;
        Ok(made.map(|s| s.picked_on(self.emoji_from.as_deref())))
    }

    /// An emoji picked from what the server on screen offers.
    fn picked(&mut self, emoji: String, cx: &mut Context<Self>) {
        self.emoji_from = (self.session.read(cx).connected_view())
            .filter(|_| invid_core::status::is_custom(&emoji))
            .map(|v| v.community.server.id.clone());
        self.emoji = Some(emoji);
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        // Nothing typed is not a way to clear one: a button is.
        if let Ok(Some(status)) = self.made(cx) {
            self.set(Some(status), cx);
        }
    }

    fn set(&mut self, status: Option<CustomStatus>, cx: &mut Context<Self>) {
        self.load(status.clone(), cx);
        self.session.update(cx, |s, _| {
            if s.voice_view().is_some() {
                // Saved by the session, and sent after each connection.
                s.request(Request::Status(status));
            } else if let Some(profile) = s.profile() {
                let _ = profile.change_voice_settings(|saved| saved.status = status);
            }
        });
        cx.emit(Done);
        cx.notify();
    }

    pub(super) fn pick(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let opener = SharedString::from(format!("vstatus-emoji-{}", self.dialog));
        if !context_menu::toggle(opener.clone(), e, window, cx) {
            return;
        }
        let this = cx.entity();
        let pick = move |emoji: String, cx: &mut App| {
            this.update(cx, |s, cx| s.picked(emoji, cx));
        };
        let items = super::chat::emoji_items(&self.session, std::rc::Rc::new(pick), cx);
        context_menu::open(e.position(), items, window, cx);
        context_menu::opened_by(opener, cx);
    }

    /// The emoji chosen, big enough for its button.
    fn emoji_button(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let glyph = CustomStatus::new("", self.emoji.as_deref(), None)
            .ok()
            .flatten();
        let session = self.session.clone();
        // Another server's of the same name is another picture.
        let view = (session.read(cx).connected_view())
            .filter(|v| (self.emoji_from.as_ref()).is_none_or(|id| *id == v.community.server.id))
            .cloned();
        let picture = match (&glyph, &view) {
            (Some(s), Some(v)) => line(&session, v, s, cx).picture,
            _ => None,
        };
        let name = self.emoji.clone().unwrap_or_default();
        let label = if self.emoji.is_some() {
            format!("Change the emoji, now {name}")
        } else {
            "Choose an emoji".into()
        };
        let face = match (picture, glyph.as_ref().and_then(|s| s.glyph())) {
            (Some(p), _) => gpui::img(p)
                .size(theme::sp(22.))
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element(),
            (None, Some(g)) => div()
                .text_size(theme::sp(20.))
                .line_height(theme::sp(26.))
                .child(g.to_owned())
                .into_any_element(),
            // None, or a server's emoji while its picture isn't here.
            _ => crate::ui::Icon::new("mood")
                .size(theme::sp(20.))
                .color(theme::TEXT_3)
                .into_any_element(),
        };
        use crate::ui::Keyboard;
        div()
            .id("vstatus-emoji")
            .keyboard()
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            .tooltip(crate::ui::tooltip(label))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(theme::sp(44.))
            .rounded(theme::RADIUS_CONTROL)
            .border_1()
            .border_color(theme::CONTROL_BORDER)
            .bg(theme::SUNKEN)
            .overflow_hidden()
            .cursor_pointer()
            .hover(|s| s.bg(theme::RAISED))
            .on_click(cx.listener(|this, e: &ClickEvent, window, cx| this.pick(e, window, cx)))
            .child(face)
            .into_any_element()
    }
}

impl Render for StatusEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(cx);
        let made = self.made(cx);
        let ready = matches!(made, Ok(Some(_))) && self.touched(cx);
        let mut choices: Vec<Ends> = ClearAfter::ALL.map(Ends::After).to_vec();
        let mut names: Vec<String> = ClearAfter::ALL.map(|c| c.label().into()).to_vec();
        // A status saved earlier keeps its end unless another is chosen.
        if let end @ Ends::At(until) = Ends::of(self.loaded.as_ref()) {
            choices.push(end);
            names.push(format!("At {}", super::menus::until_label(until)));
        }
        let at = choices.iter().position(|c| *c == self.ends).unwrap_or(0);
        let mut buttons = div().flex().items_center().justify_end().gap(theme::sp(8.));
        if self.loaded.is_some() {
            buttons = buttons
                .child(
                    Button::new("vstatus-clear", "Clear status")
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| this.set(None, cx))),
                )
                .child(div().flex_1());
        }
        if self.dialog {
            buttons = buttons.child(
                Button::new("vstatus-cancel", "Cancel")
                    .ghost()
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Done))),
            );
        }
        buttons = buttons.child(
            Button::new("vstatus-save", "Save")
                .primary()
                .disabled(!ready)
                .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
        );
        div()
            .flex()
            .flex_col()
            .gap(theme::sp(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme::sp(8.))
                    .child(self.emoji_button(cx))
                    .child(div().flex_1().min_w_0().child(self.field.clone()))
                    .when(self.emoji.is_some(), |d| {
                        d.child(
                            IconButton::new("vstatus-no-emoji", "close", "Remove the emoji")
                                .medium()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.emoji = None;
                                    this.emoji_from = None;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .when_some(made.err(), |d, words| {
                d.child(
                    div()
                        .text_size(theme::TEXT_META)
                        .text_color(theme::DANGER_TEXT)
                        .child(words),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme::sp(6.))
                    .child(super::screen::field_label("Clear after"))
                    .child(
                        Select::new("vstatus-after", names, at)
                            .large()
                            .label("Clear after")
                            .on_change({
                                let this = cx.entity();
                                move |i, _, cx| {
                                    if let Some(ends) = choices.get(i).copied() {
                                        this.update(cx, |s, cx| {
                                            s.ends = ends;
                                            cx.notify();
                                        });
                                    }
                                }
                            }),
                    ),
            )
            .child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::voice::screen::{Ask, VoiceScreen};
    use gpui::{TestAppContext, VisualTestContext};

    fn screen(cx: &mut TestAppContext) -> (Entity<VoiceScreen>, &mut VisualTestContext) {
        cx.update(crate::ui::init);
        cx.update(|cx| cx.set_global(crate::screens::voice::together::NoPlayer));
        cx.add_window_view(|window, cx| {
            let session = crate::screens::voice::fixtures::session("nickname-members", cx);
            VoiceScreen::new(session, window, cx)
        })
    }

    #[gpui::test]
    fn a_servers_emoji_is_noted_as_its_own(cx: &mut TestAppContext) {
        let (screen, cx) = screen(cx);
        let id = screen.update_in(cx, |s, window, cx| {
            s.open_ask(Ask::Status, window, cx);
            let view = s.session.read(cx).connected_view().unwrap();
            view.community.server.id.clone()
        });
        let editor = screen.read_with(cx, |s, _| s.status.clone()).unwrap();
        editor.update(cx, |e, cx| {
            let from = |e: &StatusEditor, cx: &App| e.made(cx).unwrap().unwrap().from;
            assert_eq!(from(e, cx), None);
            e.picked(":party:".into(), cx);
            assert_eq!(from(e, cx), Some(id));
            assert!(e.touched(cx));
            // Loaded again, it is still that server's.
            let made = e.made(cx).unwrap();
            e.load(made, cx);
            assert!(!e.touched(cx) && from(e, cx).is_some());
            // A standard one is everyone's.
            e.picked("🎮".into(), cx);
            assert_eq!(from(e, cx), None);
        });
    }

    #[gpui::test]
    fn the_editor_starts_from_the_status_and_follows_it(cx: &mut TestAppContext) {
        let (screen, cx) = screen(cx);
        let session = screen.update_in(cx, |s, window, cx| {
            s.open_ask(Ask::Status, window, cx);
            s.session.clone()
        });
        cx.run_until_parked();
        let editor = screen.read_with(cx, |s, _| s.status.clone()).unwrap();
        editor.update(cx, |e, cx| {
            assert_eq!(e.field.read(cx).value(), "Playing ranked");
            assert_eq!(e.emoji.as_deref(), Some("🎮"));
            assert!(matches!(e.ends, Ends::At(_)) && !e.touched(cx));
            // Being typed: a status that ends meanwhile doesn't wipe it.
            e.field.update(cx, |f, cx| f.set_value("Lunch", cx));
            assert!(e.touched(cx));
        });
        session.update(cx, |s, _| {
            let view = s.live_mut().and_then(|l| l.view.as_mut()).unwrap();
            view.community.status = None;
        });
        editor.update(cx, |e, cx| {
            e.follow(cx);
            assert_eq!(e.loaded, None);
            assert_eq!(e.field.read(cx).value(), "Lunch");
            // Emptied: nothing to save, and Save leaves the dialog open.
            e.field.update(cx, |f, cx| f.set_value("", cx));
            e.emoji = None;
            assert_eq!(e.made(cx), Ok(None));
            e.save(cx);
        });
        cx.run_until_parked();
        assert!(screen.read_with(cx, |s, _| s.ask == Some(Ask::Status)));
        editor.update(cx, |e, cx| {
            e.field.update(cx, |f, cx| f.set_value("Lunch", cx));
            e.save(cx);
        });
        cx.run_until_parked();
        assert!(screen.read_with(cx, |s, _| s.ask.is_none() && s.status.is_none()));
    }

    #[gpui::test]
    fn an_empty_or_long_nickname_keeps_its_dialog_open(cx: &mut TestAppContext) {
        let (screen, cx) = screen(cx);
        let long = "a".repeat(33);
        for (typed, open) in [("  ", true), (long.as_str(), true), (" Finch ", false)] {
            screen.update_in(cx, |s, window, cx| {
                s.open_ask(Ask::Nickname(1), window, cx);
                assert_eq!(s.fields.ask.read(cx).value(), "Wren");
                s.fields.ask.update(cx, |f, cx| f.set_value(typed, cx));
                s.submit_ask(window, cx);
                assert_eq!(s.ask.is_some(), open, "{typed}");
            });
        }
    }

    #[test]
    fn every_emoji_in_the_picker_makes_a_status() {
        for (name, glyph) in super::super::lines::STANDARD_EMOJI {
            let made = CustomStatus::new("", Some(glyph), None).unwrap();
            assert!(made.is_some(), "{name}");
        }
    }

    #[test]
    fn a_saved_end_is_kept_until_another_is_chosen() {
        let status = CustomStatus::new("Out", None, Some(7)).unwrap();
        assert_eq!(Ends::of(status.as_ref()).until(), Some(7));
        assert_eq!(Ends::of(None).until(), None);
        assert!(Ends::After(ClearAfter::Hour).until() > Some(now_ms()));
    }
}
