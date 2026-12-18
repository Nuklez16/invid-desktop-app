//! Settings' Advanced tab: what the native app adds to 1.0.0 (audio
//! profiles, reduced motion, saved-server sync, the keyboard shortcuts and
//! diagnostics). Each control calls the same code as the voice panel.
use super::ServerList;
use gpui::{App, ClipboardItem, Entity, FontWeight, IntoElement, ParentElement, Styled, div};
use invid_core::audio_profile::Profile;
use invid_shell::theme::sp;
use invid_shell::{
    screens::settings::{self, group},
    theme,
    ui::{Button, Segmented, Switch, Toast, toast},
};
use std::rc::Rc;

/// What Advanced lists under Keyboard shortcuts.
pub const SHORTCUTS: [(&str, &str); 7] = [
    ("Ctrl+1", "Messages"),
    ("Ctrl+2", "Voice"),
    ("Tab", "Move to the next control, or back with Shift"),
    ("Esc", "Close the newest menu, dialog or banner"),
    ("Shift+F10", "Open the menu for a conversation or message"),
    ("Ctrl+F", "Search the open voice server channel"),
    ("Shift+Enter", "Insert a line break in a message"),
];

pub fn register(list: Entity<ServerList>, cx: &mut App) {
    let panel: settings::Panel = Rc::new(move |_, cx| {
        let v = list.read(cx);
        let current = v.profile.voice_profile();
        let at = Profile::ALL.iter().position(|p| *p == current).unwrap_or(1);
        let display = v.display;
        let sync = v.sync;
        let sync_error = v.sync_error;
        let updates = v.updates.is_some();
        let checking = matches!(v.manual_update, crate::update::Manual::Checking);
        let update_note = v.manual_update.label();
        let note = |text: String| {
            div()
                .text_size(sp(12.))
                .text_color(theme::TEXT_3)
                .child(text)
                .into_any_element()
        };
        let scale_list = list.clone();
        let scales = crate::settings::SCALES;
        let scale_at = scales
            .iter()
            .position(|s| *s == display.scale())
            .unwrap_or(2);
        let (profile_list, motion_list, sync_list, update_list, copy_list) = (
            list.clone(),
            list.clone(),
            list.clone(),
            list.clone(),
            list.clone(),
        );
        let mut groups = vec![
            group(
                "Voice audio profile",
                [
                    Segmented::new("advanced-profile", Profile::ALL.map(Profile::label), at)
                        .on_change(move |i, _, cx| {
                            if let Some(p) = Profile::ALL.get(i).copied() {
                                profile_list.update(cx, |v, cx| v.choose_profile(p, cx));
                            }
                        })
                        .into_any_element(),
                    note(format!(
                        "{} kbps, {} ms jitter buffer. Applies to the next voice channel you join, or now if you are in one.",
                        current.preferred_bitrate() / 1000,
                        current.jitter_target().as_millis()
                    )),
                ],
            ),
            group(
                "Display",
                [
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(6.))
                        .child(
                            div()
                                .text_size(theme::TEXT_CONTROL)
                                .text_color(theme::TEXT_2)
                                .child("Interface size"),
                        )
                        .child(
                            Segmented::new(
                                "advanced-scale",
                                scales.map(|s| format!("{s}%")),
                                scale_at,
                            )
                            .on_change(move |i, _, cx| {
                                if let Some(s) = scales.get(i).copied() {
                                    scale_list.update(cx, |v, cx| v.set_scale(s, cx));
                                }
                            }),
                        )
                        .into_any_element(),
                    Switch::new("advanced-motion", display.reduce_motion(), "Reduce motion")
                        .hint("Pause animated images and reduce interface animations")
                        .on_change(move |on, _, cx| {
                            motion_list.update(cx, |v, cx| v.set_reduce_motion(on, cx))
                        })
                        .into_any_element(),
                ],
            ),
            group(
                "Saved servers",
                [Switch::new(
                    "advanced-sync",
                    sync == Some(true),
                    "Sync saved servers with my account",
                )
                .hint("Names and addresses only")
                .on_change(move |on, _, cx| {
                    sync_list.update(cx, |v, cx| v.sync_servers(Some(on), cx))
                })
                .into_any_element()]
                .into_iter()
                .chain(sync_error.map(|error| note(sync_error_message(error).into()))),
            ),
            group(
                "Keyboard shortcuts",
                SHORTCUTS.iter().map(|(keys, what)| {
                    div()
                        .flex()
                        .gap(sp(12.))
                        .min_w_0()
                        .child(
                            div()
                                .w(sp(120.))
                                .flex_none()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(*keys),
                        )
                        .child(div().min_w_0().text_color(theme::TEXT_2).child(*what))
                        .into_any_element()
                }),
            ),
        ];
        let mut diagnostics = Vec::new();
        if updates {
            diagnostics.push(
                Button::new("advanced-updates", "Check for updates")
                    .disabled(checking)
                    .on_click(move |_, _, cx| update_list.update(cx, |v, cx| v.check_updates(cx)))
                    .into_any_element(),
            );
            if let Some(label) = update_note {
                diagnostics.push(note(label.to_string()));
            }
        }
        diagnostics.push(note(
            "Copy this snapshot when reporting a connection or audio problem.".into(),
        ));
        diagnostics.push(
            Button::new("advanced-diagnostics", "Copy diagnostics")
                .on_click(move |_, _, cx| {
                    let text = copy_list.read(cx).diagnostics();
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    toast::show(
                        Toast::done("Copied", "Diagnostics copied to the clipboard"),
                        cx,
                    );
                })
                .into_any_element(),
        );
        groups.push(group("Diagnostics", diagnostics));
        div()
            .flex()
            .flex_col()
            .w_full()
            .gap(sp(24.))
            .children(groups)
            .into_any_element()
    });
    settings::register("advanced", panel, cx);
}

fn sync_error_message(error: invid_core::bookmarks_sync::SyncError) -> &'static str {
    use invid_core::bookmarks_sync::SyncError;
    match error {
        SyncError::Conflict => {
            "Saved servers changed on another device. Review the saved lists before trying again."
        }
        SyncError::SignedOut => "Sign in to sync saved servers.",
        SyncError::Deferred => "Sync will resume after you leave voice.",
        SyncError::Network => "Couldn't sync saved servers. Check your connection and try again.",
        SyncError::Storage => "Couldn't save the sync setting on this device.",
        SyncError::Invalid => {
            "Couldn't sync saved servers because the account returned invalid data."
        }
    }
}

impl ServerList {
    fn set_scale(&mut self, scale: u16, cx: &mut gpui::Context<Self>) {
        let next = self.display.with_scale(scale);
        if next.save(self.profile.folder()).is_err() {
            toast::show(
                Toast::danger(
                    "Couldn't save the setting",
                    "Something went wrong. Try again.",
                ),
                cx,
            );
            return;
        }
        self.display = next;
        next.apply_scale(cx);
        cx.notify();
    }

    fn set_reduce_motion(&mut self, on: bool, cx: &mut gpui::Context<Self>) {
        let next = self.display.with_reduce_motion(on);
        if next.save(self.profile.folder()).is_err() {
            toast::show(
                Toast::danger(
                    "Couldn't save the setting",
                    "Something went wrong. Try again.",
                ),
                cx,
            );
            return;
        }
        self.display = next;
        cx.set_reduce_motion(on);
        cx.notify();
    }
}
