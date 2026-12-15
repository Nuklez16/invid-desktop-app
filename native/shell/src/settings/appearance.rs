//! Local appearance preferences for the main GPUI window.
use super::{ServerList, Settings, details, on_off};
use crate::focus::KeyboardButton as _;
use gpui::{Context, Div, div, prelude::*, rgb};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

const FILE: &str = "native-display-v1.json";
const MAX_FILE_BYTES: u64 = 1024;
const DEFAULT_SCALE: u16 = 100;
pub(crate) const SCALES: [u16; 6] = [80, 90, DEFAULT_SCALE, 110, 125, 150];

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub(crate) struct DisplayPreferences {
    scale: u16,
    reduce_motion: bool,
}

impl Default for DisplayPreferences {
    fn default() -> Self {
        Self {
            scale: DEFAULT_SCALE,
            reduce_motion: false,
        }
    }
}

impl DisplayPreferences {
    pub(crate) fn load(folder: &Path) -> Self {
        let read = || {
            let mut data = Vec::new();
            File::open(folder.join(FILE))
                .ok()?
                .take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut data)
                .ok()?;
            if data.len() as u64 > MAX_FILE_BYTES {
                return None;
            }
            serde_json::from_slice::<Self>(&data).ok()
        };
        let mut display = read().unwrap_or_default();
        if !SCALES.contains(&display.scale) {
            display.scale = DEFAULT_SCALE;
        }
        display
    }

    pub(crate) fn save(self, folder: &Path) -> io::Result<()> {
        let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
        serde_json::to_writer(temporary.as_file_mut(), &self)?;
        temporary.as_file().sync_all()?;
        temporary.persist(folder.join(FILE))?;
        Ok(())
    }

    /// Makes every window follow this scale (see `state::UiScale`).
    pub(crate) fn apply_scale(self, cx: &mut gpui::App) {
        invid_shell::state::UiScale::set(f32::from(self.scale) / 100.0, cx);
    }

    pub(crate) fn scale(self) -> u16 {
        self.scale
    }

    pub(crate) fn with_scale(mut self, scale: u16) -> Self {
        if SCALES.contains(&scale) {
            self.scale = scale;
        }
        self
    }

    pub(crate) fn with_reduce_motion(mut self, on: bool) -> Self {
        self.reduce_motion = on;
        self
    }

    pub(crate) fn reduce_motion(self) -> bool {
        self.reduce_motion
    }

    fn step(mut self, increase: bool) -> Self {
        let at = SCALES
            .iter()
            .position(|scale| *scale == self.scale)
            .unwrap();
        let next = if increase {
            (at + 1).min(SCALES.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        self.scale = SCALES[next];
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum AppearanceRow {
    Scale,
    Motion,
}

impl AppearanceRow {
    fn index(self) -> usize {
        match self {
            Self::Scale => 0,
            Self::Motion => 1,
        }
    }
}

pub(super) fn view(owner: &ServerList, settings: &Settings, cx: &mut Context<ServerList>) -> Div {
    let display = owner.display;
    let row = |which| {
        div()
            .p_2()
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .when(settings.appearance_row == which, |row| {
                row.bg(rgb(0x303036))
            })
    };
    let scale = row(AppearanceRow::Scale)
        .child(format!("UI scale · {}%", display.scale))
        .child(
            div().flex().flex_wrap().gap_2().children(
                [
                    ("scale-smaller", "Smaller", display.step(false)),
                    ("scale-larger", "Larger", display.step(true)),
                    (
                        "scale-reset",
                        "Reset to 100%",
                        DisplayPreferences {
                            scale: DEFAULT_SCALE,
                            ..display
                        },
                    ),
                ]
                .map(|(id, label, next)| {
                    div()
                        .id(id)
                        .child(label)
                        .when(next != display, |button| {
                            button
                                .cursor_pointer()
                                .text_color(rgb(0x9bbafa))
                                .keyboard_button()
                                .aria_label(label)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.apply_display(AppearanceRow::Scale, next, cx)
                                }))
                        })
                        .when(next == display, |button| button.text_color(rgb(0xa0a0a9)))
                }),
            ),
        )
        .child("Left and Right adjust the scale. Enter resets it.");
    let motion = row(AppearanceRow::Motion)
        .child(
            div()
                .id("display-reduced-motion")
                .cursor_pointer()
                .text_color(rgb(0x9bbafa))
                .child(format!(
                    "Reduced motion · {}",
                    on_off(display.reduce_motion)
                ))
                .keyboard_button()
                .aria_label("Reduced motion")
                .aria_toggled(if display.reduce_motion {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .on_click(cx.listener(|view, _, _, cx| {
                    view.apply_display(
                        AppearanceRow::Motion,
                        DisplayPreferences {
                            reduce_motion: !view.display.reduce_motion,
                            ..view.display
                        },
                        cx,
                    )
                })),
        )
        .child(
            "Pause animated images and reduce interface animations. Enter toggles this setting.",
        );
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .child(
            details::scroll(settings)
                .child(scale)
                .child(motion)
                .when(settings.display_error, |body| {
                    body.child("Couldn’t save appearance settings")
                }),
        )
        .child(div().text_sm().child("Up and Down move between controls"))
}

impl ServerList {
    pub(super) fn appearance_key(&mut self, key: &str, held: bool, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        let row = settings.appearance_row;
        match key {
            "up" | "home" | "down" | "end" => {
                settings.appearance_row = if matches!(key, "up" | "home") {
                    AppearanceRow::Scale
                } else {
                    AppearanceRow::Motion
                };
                settings
                    .details_scroll
                    .scroll_to_item(settings.appearance_row.index());
                cx.notify();
            }
            "left" | "right" => {
                let increase = key == "right";
                let next = match row {
                    AppearanceRow::Scale => self.display.step(increase),
                    AppearanceRow::Motion => DisplayPreferences {
                        reduce_motion: increase,
                        ..self.display
                    },
                };
                self.apply_display(row, next, cx);
            }
            "enter" | "space" if !held => {
                let next = match row {
                    AppearanceRow::Scale => DisplayPreferences {
                        scale: DEFAULT_SCALE,
                        ..self.display
                    },
                    AppearanceRow::Motion => DisplayPreferences {
                        reduce_motion: !self.display.reduce_motion,
                        ..self.display
                    },
                };
                self.apply_display(row, next, cx);
            }
            _ => {}
        }
    }

    fn apply_display(
        &mut self,
        row: AppearanceRow,
        next: DisplayPreferences,
        cx: &mut Context<Self>,
    ) {
        let Some(settings) = &mut self.settings else {
            return;
        };
        settings.appearance_row = row;
        if self.display != next {
            settings.display_error = next.save(self.profile.folder()).is_err();
            if !settings.display_error {
                self.display = next;
                cx.set_reduce_motion(next.reduce_motion());
                next.apply_scale(cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scale_steps_and_stops_at_supported_bounds() {
        let normal = DisplayPreferences::default();
        assert_eq!(normal.step(false).scale, 90);
        assert_eq!(normal.step(true).step(true).scale, 125);
        let largest = normal.step(true).step(true).step(true);
        assert_eq!(largest.scale, 150);
        assert_eq!(largest.step(true), largest);
        let smallest = normal.step(false).step(false);
        assert_eq!(smallest.scale, 80);
        assert_eq!(smallest.step(false), smallest);
    }

    #[test]
    fn preferences_persist_and_invalid_scale_does_not_discard_motion() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        assert_eq!(
            DisplayPreferences::load(root),
            DisplayPreferences::default()
        );
        let prefs = DisplayPreferences {
            scale: 125,
            reduce_motion: true,
        };
        prefs.save(root).unwrap();
        assert_eq!(DisplayPreferences::load(root), prefs);
        std::fs::write(root.join(FILE), r#"{"scale":65535,"reduce_motion":true}"#).unwrap();
        let sanitised = DisplayPreferences::load(root);
        assert_eq!(sanitised.scale, DEFAULT_SCALE);
        assert!(sanitised.reduce_motion());
        std::fs::write(root.join(FILE), vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(
            DisplayPreferences::load(root),
            DisplayPreferences::default()
        );
    }
}
