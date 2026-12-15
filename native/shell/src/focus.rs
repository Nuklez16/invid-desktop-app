//! Keyboard traversal for controls alongside each panel's existing shortcuts.
use gpui::{App, Div, FocusHandle, KeyDownEvent, Stateful, Window, prelude::*, rgb};

pub(crate) trait KeyboardButton {
    fn keyboard_button(self) -> Self;
}

impl KeyboardButton for Stateful<Div> {
    fn keyboard_button(self) -> Self {
        // Equal indices follow paint order, including dynamically rendered controls.
        self.tab_index(0)
            .role(gpui::Role::Button)
            .focus_visible(|style| style.bg(rgb(0x334d82)).text_color(rgb(0xffffff)))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Navigation {
    Next,
    Previous,
    Return,
}

fn navigation(event: &KeyDownEvent, on_control: bool, composing: bool) -> Option<Navigation> {
    let key = &event.keystroke;
    let modifiers = key.modifiers;
    if composing || modifiers.control || modifiers.alt || modifiers.platform || modifiers.function {
        return None;
    }
    match key.key.as_str() {
        key if key == "f6" || (key == "tab" && on_control) => Some(if modifiers.shift {
            Navigation::Previous
        } else {
            Navigation::Next
        }),
        "escape" if on_control => Some(Navigation::Return),
        _ => None,
    }
}

/// With a control focused, Tab moves among controls and Escape gives the
/// keyboard back to the current panel, including its editor and shortcuts.
pub(crate) fn key_down(
    event: &KeyDownEvent,
    panel: &FocusHandle,
    composing: bool,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let on_control = !panel.is_focused(window);
    let Some(action) = navigation(event, on_control, composing) else {
        return false;
    };
    if !event.is_held {
        match action {
            Navigation::Next => window.focus_next(cx),
            Navigation::Previous => window.focus_prev(cx),
            Navigation::Return => window.focus(panel, cx),
        }
    }
    window.prevent_default();
    cx.stop_propagation();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &'static str, on_control: bool, composing: bool) -> Option<Navigation> {
        navigation(
            &KeyDownEvent {
                keystroke: gpui::Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            },
            on_control,
            composing,
        )
    }

    #[test]
    fn tab_preserves_panel_shortcuts_until_control_navigation_starts() {
        assert_eq!(press("tab", false, false), None);
        assert_eq!(press("shift-tab", false, false), None);
        assert_eq!(press("f6", false, false), Some(Navigation::Next));
        assert_eq!(press("shift-f6", false, false), Some(Navigation::Previous));
        assert_eq!(press("tab", true, false), Some(Navigation::Next));
        assert_eq!(press("shift-tab", true, false), Some(Navigation::Previous));
        assert_eq!(press("escape", true, false), Some(Navigation::Return));
        assert_eq!(press("escape", false, false), None);
    }

    #[test]
    fn traversal_respects_ime_and_modified_shortcuts() {
        assert_eq!(press("f6", false, true), None);
        assert_eq!(press("tab", true, true), None);
        assert_eq!(press("escape", true, true), None);
        assert_eq!(press("ctrl-f6", true, false), None);
        assert_eq!(press("alt-tab", true, false), None);
    }
}
