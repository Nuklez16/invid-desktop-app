//! The settings panel: today only the audio profile. The pure parts (row
//! movement, key mapping, label text) are separate so they can be tested
//! without a window.
use gpui::{Context, div, prelude::*, rgb};
use invid_core::audio_profile::Profile;

/// What a key press asks of the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move(usize),
    Choose(Profile),
    Back,
}

pub struct Settings {
    /// Index into `Profile::ALL` of the highlighted row.
    pub row: usize,
    /// The profile in effect, marked in the list.
    pub current: Profile,
}

impl Settings {
    /// Open with the current profile highlighted.
    pub fn new(current: Profile) -> Self {
        let row = Profile::ALL.iter().position(|p| *p == current).unwrap_or(0);
        Self { row, current }
    }

    /// Map a key to an action. Held Enter does not re-choose.
    pub fn key(&self, key: &str, held: bool) -> Option<Action> {
        match key {
            "up" => Some(Action::Move(self.row.saturating_sub(1))),
            "down" => Some(Action::Move((self.row + 1).min(Profile::ALL.len() - 1))),
            "home" => Some(Action::Move(0)),
            "end" => Some(Action::Move(Profile::ALL.len() - 1)),
            "enter" | "space" if !held => Some(Action::Choose(Profile::ALL[self.row])),
            "escape" => Some(Action::Back),
            _ => None,
        }
    }
}

/// The text of one row: a mark for the current profile, its name, then the
/// values the profile prefers.
pub fn row_label(profile: Profile, current: bool) -> String {
    format!(
        "{} {} · {} ms frames · {} kbps · {} ms jitter",
        if current { "●" } else { "○" },
        profile.label(),
        profile.preferred_frame_ms(),
        profile.preferred_bitrate() / 1000,
        profile.jitter_target().as_millis(),
    )
}

/// Draw the panel. `back` and `choose` are called on clicks; row choice by
/// click also highlights the row.
pub fn view<T: 'static>(
    settings: &Settings,
    cx: &mut Context<T>,
    back: fn(&mut T, &mut Context<T>),
    choose: fn(&mut T, Profile, &mut Context<T>),
) -> gpui::Div {
    let mut rows = div().flex().flex_col();
    for (index, profile) in Profile::ALL.into_iter().enumerate() {
        let current = profile == settings.current;
        rows = rows.child(
            div()
                .id(("profile", index))
                .h_8()
                .px_3()
                .flex()
                .items_center()
                .cursor_pointer()
                .when(index == settings.row, |row| row.bg(rgb(0x303036)))
                .hover(|style| style.bg(rgb(0x44444c)))
                .on_click(cx.listener(move |view, _, _, cx| choose(view, profile, cx)))
                .child(row_label(profile, current)),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .id("settings-back")
                .text_sm()
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, cx| back(view, cx)))
                .child("◂ Back · Esc"),
        )
        .child(div().text_lg().child("Settings"))
        .child(div().text_sm().text_color(rgb(0xc3c3cb)).child("Audio"))
        .child(rows)
        .child(
            div()
                .text_sm()
                .text_color(rgb(0xc3c3cb))
                .child("Up/Down to move, Enter to choose. Applies to a voice session at once."),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_on_the_current_profile() {
        for (i, p) in Profile::ALL.into_iter().enumerate() {
            assert_eq!(Settings::new(p).row, i);
        }
    }

    #[test]
    fn movement_stops_at_the_ends() {
        let mut s = Settings::new(Profile::ALL[0]);
        assert_eq!(s.key("up", false), Some(Action::Move(0)));
        s.row = Profile::ALL.len() - 1;
        assert_eq!(s.key("down", false), Some(Action::Move(s.row)));
        assert_eq!(s.key("home", false), Some(Action::Move(0)));
        assert_eq!(s.key("up", true), Some(Action::Move(s.row - 1)));
    }

    #[test]
    fn enter_chooses_the_highlighted_row_once() {
        let mut s = Settings::new(Profile::Balanced);
        s.row = 2;
        assert_eq!(s.key("enter", false), Some(Action::Choose(Profile::ALL[2])));
        assert_eq!(s.key("enter", true), None);
        assert_eq!(s.key("escape", false), Some(Action::Back));
        assert_eq!(s.key("x", false), None);
    }

    #[test]
    fn labels_mark_the_current_profile_and_show_values() {
        let on = row_label(Profile::Competitive, true);
        assert!(on.starts_with('●') && on.contains("Competitive"));
        assert!(
            on.contains("5 ms frames") && on.contains("64 kbps") && on.contains("20 ms jitter")
        );
        assert!(row_label(Profile::Studio, false).starts_with('○'));
        assert!(row_label(Profile::Studio, false).contains("128 kbps"));
    }
}
