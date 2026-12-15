//! Acting on another member: pick someone in the online list (click, or
//! Page Up and Page Down), open the action list (Enter, Shift+F10 or the
//! menu key) and choose. Only what the server would allow is listed; the core
//! checks again and the server decides. Results show in the status line and
//! incoming pokes as a notice.
mod log;
use crate::focus::KeyboardButton as _;

use super::ServerList;
use crate::prompt::{Prompt, Step};
use gpui::{Context, IntoElement, ParentElement, Styled, div, prelude::*, rgb};
use invid_core::{
    moderation::{Action, Allowed, Board, REASON_MAX, TIMEOUT_MAX},
    voice::Command,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Item {
    Poke,
    Info,
    Mute {
        remove: bool,
    },
    MoveHere,
    Remove,
    Timeout,
    LiftTimeout,
    Kick,
    Ban,
    /// Local only: this device's volume for the member.
    Volume,
    /// Local only: silence the member on this device.
    LocalMute {
        remove: bool,
    },
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Poke => "Poke…",
            Item::Info => "Client info",
            Item::Mute { remove: false } => "Server mute",
            Item::Mute { remove: true } => "Remove server mute",
            Item::MoveHere => "Move to my channel",
            Item::Remove => "Remove from channel",
            Item::Timeout => "Time out…",
            Item::LiftTimeout => "Lift time-out",
            Item::Kick => "Kick…",
            Item::Ban => "Ban…",
            Item::Volume => "Volume…",
            Item::LocalMute { remove: false } => "Mute for me",
            Item::LocalMute { remove: true } => "Unmute for me",
        }
    }
}

/// The actions to offer, in the order the 1.0.0 menu has them.
/// The two local items (volume, mute for me) are always offered, last.
pub fn items(allowed: &Allowed, server_muted: bool, muted_for_me: bool) -> Vec<Item> {
    [
        (allowed.poke, Item::Poke),
        (allowed.info, Item::Info),
        (allowed.move_here, Item::MoveHere),
        (allowed.remove, Item::Remove),
        (
            allowed.mute,
            Item::Mute {
                remove: server_muted,
            },
        ),
        (allowed.timeout, Item::Timeout),
        (allowed.timeout, Item::LiftTimeout),
        (allowed.kick, Item::Kick),
        (allowed.ban, Item::Ban),
        (true, Item::Volume),
        (
            true,
            Item::LocalMute {
                remove: muted_for_me,
            },
        ),
    ]
    .into_iter()
    .filter_map(|(offered, item)| offered.then_some(item))
    .collect()
}

/// Whole minutes from 1 to a week.
pub fn minutes(text: &str) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|m| (1..=TIMEOUT_MAX).contains(m))
}

/// A volume in whole percent from 0 to 200, as a gain.
pub fn percent(text: &str) -> Option<f32> {
    let n = text
        .trim()
        .trim_end_matches('%')
        .trim()
        .parse::<u32>()
        .ok()?;
    (n <= 200).then_some(n as f32 / 100.0)
}

/// The person `delta` places along the list, wrapping; the first or last
/// when nobody is chosen yet.
pub fn step(ids: &[u64], current: Option<u64>, delta: isize) -> Option<u64> {
    let len = ids.len() as isize;
    if len == 0 {
        return None;
    }
    let at = current.and_then(|id| ids.iter().position(|i| *i == id));
    let next = match at {
        Some(i) => (i as isize + delta).rem_euclid(len),
        None if delta < 0 => len - 1,
        None => 0,
    };
    ids.get(next as usize).copied()
}

pub struct Menu {
    user: u64,
    name: String,
    items: Vec<Item>,
    row: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Need {
    Note,
    Reason { ban: bool },
    Minutes,
    Volume,
}

pub struct Ask {
    user: u64,
    name: String,
    need: Need,
    pub prompt: Prompt,
}

#[derive(Default)]
pub struct State {
    pub who: Option<u64>,
    menu: Option<Menu>,
    pub ask: Option<Ask>,
    pub(super) channel_form: Option<super::channels::Form>,
    board: Board,
    log: log::LogView,
    /// The newest result, shown in the status line until the next action.
    result: Option<String>,
    seen_result: u64,
    seen_poke: u64,
    /// The poke on screen and how many came after it unseen.
    poke: Option<String>,
}

impl State {
    pub fn can_manage_channels(&self) -> bool {
        self.board.standing.can_manage_channels()
    }
    pub(super) fn standing(&self) -> &invid_core::moderation::Standing {
        &self.board.standing
    }
    /// Take in a new view of the session. Returns whether anything shown changed.
    pub fn sync(&mut self, board: Box<Board>) {
        if let Some((seq, outcome)) = &board.result
            && *seq > self.seen_result
        {
            self.seen_result = *seq;
            self.result = Some(outcome.text());
        }
        let fresh: Vec<_> = (board.pokes.iter())
            .filter(|p| p.id > self.seen_poke)
            .collect();
        if let Some(last) = fresh.last() {
            self.seen_poke = last.id;
            self.poke = Some(match fresh.len() {
                1 => last.text(),
                n => format!("{} (and {} more)", last.text(), n - 1),
            });
        }
        self.log.sync(&board.log);
        self.board = *board;
    }

    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }

    pub fn editor(&self) -> Option<&Prompt> {
        if let Some(form) = &self.channel_form {
            return form.editor();
        }
        self.ask.as_ref().map(|a| &a.prompt)
    }

    pub fn editor_mut(&mut self) -> Option<&mut Prompt> {
        if let Some(form) = &mut self.channel_form {
            return form.editor_mut();
        }
        self.ask.as_mut().map(|a| &mut a.prompt)
    }

    pub(super) fn close_member_action(&mut self) {
        self.menu = None;
        self.ask = None;
    }

    /// Back to nothing chosen, when the session ends.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Only a new session's counters start over, so an old poke never returns.
    fn open(
        &mut self,
        user: u64,
        members: &[invid_core::session::Member],
        here: Option<&str>,
        muted_for_me: bool,
    ) {
        let Some(member) = members.iter().find(|m| m.id == user) else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let allowed = self.board.standing.allowed(member, here, now);
        self.who = Some(user);
        self.result = None;
        self.menu = Some(Menu {
            user,
            name: member.username.clone(),
            items: items(&allowed, member.server_muted, muted_for_me),
            row: 0,
        });
    }
}

impl ServerList {
    fn online(&self) -> Vec<u64> {
        self.members.iter().map(|m| m.id).collect()
    }

    pub(super) fn pick_member(&mut self, user: u64, cx: &mut Context<Self>) {
        let here = self.voice.channel.clone();
        let members = self.members.clone();
        let muted = self.voice.audio.muted_users.contains(&user);
        self.people.open(user, &members, here.as_deref(), muted);
        cx.notify();
    }

    fn run_item(&mut self, item: Item, cx: &mut Context<Self>) {
        let Some(menu) = self.people.menu.take() else {
            return;
        };
        let (user, name) = (menu.user, menu.name);
        let action = match item {
            Item::Poke => return self.ask(user, name, Need::Note, cx),
            Item::Kick => return self.ask(user, name, Need::Reason { ban: false }, cx),
            Item::Ban => return self.ask(user, name, Need::Reason { ban: true }, cx),
            Item::Timeout => return self.ask(user, name, Need::Minutes, cx),
            Item::Volume => return self.ask(user, name, Need::Volume, cx),
            Item::LocalMute { .. } => {
                let mut audio = (*self.voice.audio).clone();
                let muted = audio.toggle_user_mute(user);
                self.set_audio(audio, cx);
                self.status = format!(
                    "{name} {} for you.",
                    if muted { "muted" } else { "unmuted" }
                );
                return;
            }
            Item::Info => Action::Info,
            Item::Mute { remove } => Action::ServerMute(!remove),
            Item::MoveHere => Action::Move(self.voice.channel.clone()),
            Item::Remove => Action::Move(None),
            Item::LiftTimeout => Action::Timeout(0),
        };
        self.say(Command::Moderate { user, action }, cx);
    }

    fn ask(&mut self, user: u64, name: String, need: Need, cx: &mut Context<Self>) {
        let label = match need {
            Need::Note => "Note · optional, up to 100 characters",
            Need::Reason { .. } => "Reason · optional, up to 200 characters",
            Need::Minutes => "Minutes · 1 to 10080",
            Need::Volume => "Volume · 0 to 200 percent",
        };
        self.people.ask = Some(Ask {
            user,
            name,
            need,
            prompt: Prompt::new(Step::Ask(label)),
        });
        cx.notify();
    }

    fn send_ask(&mut self, cx: &mut Context<Self>) {
        let Some(ask) = &mut self.people.ask else {
            return;
        };
        if ask.prompt.composing() {
            return;
        }
        let text = ask.prompt.value.trim().to_owned();
        let too_long = match ask.need {
            Need::Note => text.chars().count() > invid_core::moderation::NOTE_MAX,
            Need::Reason { .. } => text.chars().count() > REASON_MAX,
            Need::Minutes | Need::Volume => false,
        };
        if ask.need == Need::Volume {
            let Some(volume) = percent(&text) else {
                ask.prompt.error = Some("Enter a whole percent from 0 to 200");
                cx.notify();
                return;
            };
            let (user, name) = (ask.user, ask.name.clone());
            self.people.ask = None;
            let mut audio = (*self.voice.audio).clone();
            audio.set_user_volume(user, volume);
            self.set_audio(audio, cx);
            self.status = format!("{name} at {}% for you.", (volume * 100.0).round());
            return;
        }
        let action = match ask.need {
            Need::Volume => return,
            Need::Note if text.is_empty() => Action::Poke(None),
            Need::Note => Action::Poke(Some(text)),
            Need::Reason { ban: false } => Action::Kick(text),
            Need::Reason { ban: true } => Action::Ban(text),
            Need::Minutes => match minutes(&text) {
                Some(m) => Action::Timeout(m),
                None => {
                    ask.prompt.error = Some("Enter whole minutes from 1 to 10080");
                    cx.notify();
                    return;
                }
            },
        };
        if too_long {
            ask.prompt.error = Some("That is too long");
            cx.notify();
            return;
        }
        let user = ask.user;
        self.people.ask = None;
        self.say(Command::Moderate { user, action }, cx);
    }

    /// Keys for the member list, its action list and prompts. Returns
    /// whether the key was taken.
    pub(super) fn member_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.channel_form_key(event, cx) {
            return true;
        }
        let key = &event.keystroke;
        if let Some(ask) = &mut self.people.ask {
            if ask.prompt.composing() {
                return true;
            }
            match key.key.as_str() {
                "enter" if !event.is_held => return self.take(Self::send_ask, cx),
                "escape" => self.people.ask = None,
                "backspace" => ask.prompt.backspace(),
                "a" if key.modifiers.control => ask.prompt.select_all(),
                "v" if key.modifiers.control => {
                    if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
                        ask.prompt
                            .edit(None, &value.replace(['\n', '\r'], " "), false, None);
                    }
                }
                _ => return !key.modifiers.control,
            }
            cx.notify();
            return true;
        }
        if let Some(menu) = &mut self.people.menu {
            let last = menu.items.len().saturating_sub(1);
            match key.key.as_str() {
                "up" => menu.row = menu.row.saturating_sub(1),
                "down" => menu.row = (menu.row + 1).min(last),
                "enter" if !event.is_held => {
                    if let Some(item) = menu.items.get(menu.row).copied() {
                        self.run_item(item, cx);
                    }
                }
                "escape" => self.people.menu = None,
                _ => return !key.modifiers.control,
            }
            cx.notify();
            return true;
        }
        if self.people.poke.is_some() && key.key == "escape" {
            self.people.poke = None;
            cx.notify();
            return true;
        }
        if !event.is_held
            && ((key.key == "l" && key.modifiers.alt && !key.modifiers.control)
                || (key.key == "escape" && self.people.log.open))
        {
            self.toggle_server_log(cx);
            return true;
        }
        let ids = self.online();
        let plain = !key.modifiers.control && !key.modifiers.alt && !key.modifiers.platform;
        let menu_key = matches!(key.key.as_str(), "menu" | "contextmenu")
            || (key.key == "f10" && key.modifiers.shift);
        // Enter belongs to the message box while one is open.
        let enter = key.key == "enter" && plain && self.text.is_none();
        match key.key.as_str() {
            "pagedown" | "pageup" if plain && !event.is_held => {
                let delta = if key.key == "pagedown" { 1 } else { -1 };
                self.people.who = step(&ids, self.people.who, delta);
                cx.notify();
                true
            }
            _ if (menu_key || enter) && !event.is_held => match self.people.who {
                Some(user) if ids.contains(&user) => {
                    self.pick_member(user, cx);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn take(&mut self, f: fn(&mut Self, &mut Context<Self>), cx: &mut Context<Self>) -> bool {
        f(self, cx);
        true
    }

    /// The poke notice and the open action list or prompt.
    pub(super) fn member_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let poke = self.people.poke.clone();
        let ask = (self.people.ask.as_ref()).map(|a| {
            (
                a.name.clone(),
                a.prompt.label(),
                a.prompt.display(),
                a.prompt.error,
            )
        });
        let menu = (self.people.menu.as_ref()).map(|m| (m.name.clone(), m.items.clone(), m.row));
        let log = self.server_log_panel(cx);
        let handle = cx.entity();
        let focus = self.focus.clone();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(log)
                .when_some(poke, |p, text| {
                    p.child(
                        div()
                            .id("poke-notice")
                            .cursor_pointer()
                            .p_2()
                            .bg(rgb(0x3a3320))
                            .keyboard_button()
                            .aria_label("Dismiss poke")
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.people.poke = None;
                                cx.notify();
                            }))
                            .child(format!("{text} · Esc dismisses")),
                    )
                })
                .when_some(menu, |p, (name, items, row)| {
                    p.child(
                        div()
                            .text_sm()
                            .child(format!("{name} · Enter chooses · Esc closes")),
                    )
                    .children(items.into_iter().enumerate().map(|(i, item)| {
                        div()
                            .id(("member-action", i))
                            .px_3()
                            .h_8()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .bg(rgb(if i == row { 0x303036 } else { 0x1a1a1e }))
                            .keyboard_button()
                            .aria_label(item.label())
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.run_item(item, cx);
                                cx.notify();
                            }))
                            .child(item.label())
                    }))
                })
                .when_some(ask, |p, (name, label, shown, error)| {
                    p.child(
                        div()
                            .text_sm()
                            .child(format!("{name} · {label} · Enter · Esc cancels")),
                    )
                    .when_some(error, |p, e| {
                        p.child(div().text_color(rgb(0xff8a8a)).child(e))
                    })
                    .child(
                        div()
                            .id("member-action-editor")
                            .role(gpui::Role::TextInput)
                            .aria_label(label)
                            .relative()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .border_2()
                            .border_color(rgb(0x9bbafa))
                            .p_2()
                            .child(format!("{shown}│"))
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
                    )
                }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_allowed_actions_are_listed() {
        assert!(
            items(&Allowed::default(), false, false)
                == [Item::Volume, Item::LocalMute { remove: false }]
        );
        let info = Allowed {
            info: true,
            ..Default::default()
        };
        assert_eq!(
            items(&info, false, true),
            [Item::Info, Item::Volume, Item::LocalMute { remove: true }]
        );
        let all = Allowed {
            poke: true,
            info: true,
            mute: true,
            move_here: true,
            remove: true,
            timeout: true,
            kick: true,
            ban: true,
        };
        let listed = items(&all, true, false);
        assert_eq!(listed.first(), Some(&Item::Poke));
        assert_eq!(listed.last(), Some(&Item::LocalMute { remove: false }));
        assert!(listed.contains(&Item::Ban));
        assert!(listed.contains(&Item::Mute { remove: true }));
        assert!(listed.contains(&Item::LiftTimeout));
        let kick_only = Allowed {
            kick: true,
            ..Default::default()
        };
        assert_eq!(items(&kick_only, false, false)[0], Item::Kick);
    }

    #[test]
    fn volume_is_a_whole_percent_up_to_two_hundred() {
        assert_eq!(percent(" 50% "), Some(0.5));
        assert_eq!(percent("200"), Some(2.0));
        assert_eq!(percent("0"), Some(0.0));
        for bad in ["201", "-1", "1.5", "", "loud"] {
            assert_eq!(percent(bad), None, "{bad}");
        }
    }

    #[test]
    fn time_outs_are_whole_minutes_up_to_a_week() {
        assert_eq!(minutes(" 30 "), Some(30));
        assert_eq!(minutes("10080"), Some(10080));
        for bad in ["0", "10081", "-1", "1.5", "", "ten"] {
            assert_eq!(minutes(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_member_list_is_walked_in_both_directions() {
        let ids = [4, 7, 9];
        assert_eq!(step(&ids, None, 1), Some(4));
        assert_eq!(step(&ids, None, -1), Some(9));
        assert_eq!(step(&ids, Some(9), 1), Some(4));
        assert_eq!(step(&ids, Some(4), -1), Some(9));
        assert_eq!(step(&ids, Some(7), 1), Some(9));
        // Someone who left: start again.
        assert_eq!(step(&ids, Some(5), 1), Some(4));
        assert_eq!(step(&[], Some(1), 1), None);
    }

    #[test]
    fn results_and_pokes_are_taken_in_once() {
        use invid_core::moderation::Outcome;
        let mut state = State::default();
        let board = Board {
            result: Some((1, Outcome::Done("Kicked sam.".into()))),
            ..Default::default()
        };
        state.sync(Box::new(board.clone()));
        assert_eq!(state.result(), Some("Kicked sam."));
        state.result = None;
        state.sync(Box::new(board));
        assert_eq!(state.result(), None, "an old result does not return");
    }
}
