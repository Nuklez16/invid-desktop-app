//! Messages mode (`src/app` and `src/features/messages` in 1.0.0).
pub mod account_menu;
pub mod compose;
pub mod conversations;
pub mod details;
pub mod friends;
pub mod logic;
pub mod login;
pub mod model;
pub mod notifications;
pub mod photo;
pub mod profile_card;
pub mod screen;
pub mod spelling;
pub mod thread;

use crate::ui::context_menu::Item;
use gpui::{App, Window};
use logic::MenuEntry;
use std::rc::Rc;

/// What a menu item does when chosen.
pub type Run<A> = Rc<dyn Fn(A, &mut Window, &mut App)>;

/// A menu from the rules in `logic` as right-click menu items.
/// `Reactions` becomes the quick reactions (the conversation's emoji),
/// sent through `react`.
pub type React = (Vec<String>, Rc<dyn Fn(String, &mut Window, &mut App)>);

pub fn menu_items<A: Copy + 'static>(
    entries: Vec<MenuEntry<A>>,
    run: Run<A>,
    react: Option<React>,
) -> Vec<Item> {
    let mut items = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            MenuEntry::Rule => items.push(Item::Separator),
            MenuEntry::Reactions => {
                if let Some((emojis, react)) = react.clone() {
                    items.push(Item::reactions(
                        emojis.into_iter().map(Into::into).collect(),
                        move |emoji, window, cx| react(emoji.to_string(), window, cx),
                    ));
                }
            }
            MenuEntry::Item {
                action,
                icon,
                label,
                danger,
                hint,
            } => {
                let run = run.clone();
                let mut item = Item::action(label, move |window, cx| run(action, window, cx))
                    .icon(icon)
                    .danger(danger);
                if let Some(hint) = hint {
                    item = item.hint(hint);
                }
                items.push(item);
            }
        }
    }
    items
}

/// The presence dot for an account (`presence ?? "offline"`).
pub fn presence(p: Option<invid_core::inbox::Presence>) -> crate::ui::Presence {
    use invid_core::inbox::Presence as P;
    match p {
        Some(P::Online) => crate::ui::Presence::Online,
        Some(P::Idle) => crate::ui::Presence::Idle,
        _ => crate::ui::Presence::Offline,
    }
}

/// Whether a key event is the menu key or Shift+F10, which open the
/// focused control's right-click menu.
pub fn menu_key(key: &gpui::Keystroke) -> bool {
    let m = key.modifiers;
    (key.key == "f10" && m.shift && !m.control && !m.alt && !m.platform)
        || (key.key == "menu" && !m.modified())
}
