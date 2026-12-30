//! Settings' Advanced tab: what the native app adds to 1.0.0 (audio
//! reduced motion, saved-server sync, the keyboard shortcuts and
//! diagnostics). Each control calls the same code as the voice panel.
use super::ServerList;
use gpui::{
    Animation, AnimationExt, App, ClipboardItem, Entity, FontWeight, IntoElement, Rgba, div,
    prelude::*,
};
use invid_shell::theme::sp;
use invid_shell::{
    debug,
    screens::settings::{self, group},
    screens::voice::session::VoiceSession,
    theme,
    ui::{Button, Segmented, Switch, Toast, toast},
};
use std::{rc::Rc, time::Duration};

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

pub fn register(list: Entity<ServerList>, voice: &Entity<VoiceSession>, cx: &mut App) {
    let voice = voice.downgrade();
    let panel: settings::Panel = Rc::new(move |_, cx| {
        let v = list.read(cx);
        let display = v.display;
        let sync_error = v.sync_error;
        let updates = v.updates.is_some();
        let checking = matches!(v.manual_update, crate::update::Manual::Checking);
        let update_note = v.manual_update.label(cx);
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
        let (motion_list, update_list, copy_list) = (list.clone(), list.clone(), list.clone());
        let mut groups = vec![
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
                        .on_change(move |on, _, cx| {
                            motion_list.update(cx, |v, cx| v.set_reduce_motion(on, cx))
                        })
                        .into_any_element(),
                ],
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
        if let Some(error) = sync_error {
            groups.push(group(
                "Bookmarks",
                [note(debug::error(
                    cx,
                    sync_error_message(error),
                    format_args!("SavedServerSync::{error:?}"),
                ))],
            ));
        }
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
        let voice = voice.clone();
        diagnostics.push(
            Button::new("advanced-diagnostics", "Copy diagnostics")
                .on_click(move |_, _, cx| {
                    let list = copy_list.read(cx);
                    let text = if debug::enabled(cx) {
                        debug_diagnostics(list, &voice, cx)
                    } else {
                        list.diagnostics()
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    toast::show(
                        Toast::done("Copied", "Diagnostics copied to the clipboard"),
                        cx,
                    );
                })
                .into_any_element(),
        );
        // Plain text, not a button: clicking it seven times switches debug
        // mode, and only then does it react, with a brief flash.
        let switches = debug::switches(cx);
        let version = div()
            .id("advanced-version")
            .text_size(sp(12.))
            .text_color(theme::TEXT_3)
            .child(format!("Version {}", env!("CARGO_PKG_VERSION")))
            .on_click(|_, _, cx| {
                if let Some(enabled) = debug::version_clicked(cx) {
                    let label = if enabled {
                        "Debug mode on"
                    } else {
                        "Debug mode off"
                    };
                    toast::show(Toast::done(label, ""), cx);
                    cx.refresh_windows();
                }
            });
        diagnostics.push(if switches > 0 && !cx.reduce_motion() {
            version
                .with_animation(
                    ("advanced-version-flash", switches),
                    Animation::new(Duration::from_millis(900))
                        .with_easing(gpui::ease_out_quint())
                        .with_max_fps(60.),
                    |text, progress| text.text_color(blend(theme::ACCENT, theme::TEXT_3, progress)),
                )
                .into_any_element()
        } else {
            version.into_any_element()
        });
        if debug::enabled(cx) {
            diagnostics.push(note("Debug mode on".into()));
        }
        groups.push(group("Diagnostics", diagnostics));
        // On Linux, screen shares use Cisco's OpenH264, which the app
        // downloads, and Cisco's terms ask for this credit.
        if cfg!(target_os = "linux") {
            groups.push(group(
                "Video codec",
                [note("Screen shares use the OpenH264 Video Codec provided by Cisco Systems, Inc. Invid Desktop downloads it from Cisco the first time you watch or share a screen, and checks it before use.".into())],
            ));
        }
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

fn debug_diagnostics(
    servers: &ServerList,
    voice: &gpui::WeakEntity<VoiceSession>,
    cx: &App,
) -> String {
    let sync = match servers.sync_error {
        Some(error) => format!("{error:?}"),
        None if servers.sync_ok => "Up to date".into(),
        None => "Waiting for a signed-in account".into(),
    };
    let mut text = format!(
        "Invid Desktop {}\nBookmarks: {}\nBookmark sync: {sync}\n",
        env!("CARGO_PKG_VERSION"),
        servers.discovery.names().len()
    );
    let voice = voice.upgrade();
    let Some(view) = voice.as_ref().and_then(|voice| voice.read(cx).voice_view()) else {
        text.push_str(&servers.diagnostics());
        return text;
    };
    let devices = view.voice.devices.as_deref().unwrap_or_default();
    for (label, value) in
        invid_shell::diagnostics::report(true, &view.voice, &view.voice.audio, devices)
    {
        text.push_str(&format!("{label}: {value}\n"));
    }
    let share = &view.voice.share;
    if let Some(sending) = share.sending {
        let reduced = match sending.reason {
            Some(invid_core::share::Reduced::Upload) => ", reduced for upload",
            Some(invid_core::share::Reduced::Viewers) => ", reduced for viewers",
            None => "",
        };
        text.push_str(&format!(
            "Share sent at: {} of {} kbps, {} of {} fps, {}p of {}p, level {}{reduced}\n",
            sending.kbps,
            sending.cap_kbps,
            sending.fps,
            sending.chosen_fps,
            sending.height,
            sending.source_height,
            sending.level
        ));
    }
    for arriving in share.arriving.values() {
        text.push_str(&format!(
            "Share watched: {} fps, {}.{}% loss, {} ms delay\n",
            arriving.fps,
            arriving.loss_tenths / 10,
            arriving.loss_tenths % 10,
            arriving.delay_ms
        ));
    }
    if let Some(stats) = view.community.stats {
        text.push_str(&format!("\nTransport\nBytes sent: {}\nBytes received: {}\nSend rate: {:.0} B/s\nReceive rate: {:.0} B/s\nSend loss: {:.1}%\nReceive loss: {:.1}%\nVoice bitrate: {} bps\n", stats.bytes_sent, stats.bytes_received, stats.rate_sent, stats.rate_received, stats.loss_sent, stats.loss_received, stats.voice_bitrate));
    }
    text.push_str(&protection_lines(&view.community.developer));
    text
}

/// Voice protection on a bad uplink, from the engine's figures
/// (`native.stats` diagnostics): only those it reported.
fn protection_lines(figures: &[(String, f64)]) -> String {
    let figure = |key: &str| figures.iter().find(|(k, _)| k == key).map(|(_, v)| *v);
    let mut text = String::new();
    for (key, label) in [
        ("encodeBitrate", "Encode bitrate"),
        ("bitrateStep", "Bitrate step"),
        ("red", "Redundancy (RED)"),
        ("fecRecoveries", "FEC recoveries"),
        ("redRecoveries", "RED recoveries"),
    ] {
        let Some(value) = figure(key) else {
            continue;
        };
        let value = match key {
            "encodeBitrate" => format!("{value:.0} bps"),
            "bitrateStep" => match value as u8 {
                0 => "full grant".into(),
                1 => "75% of grant".into(),
                _ => "50% of grant".into(),
            },
            "red" => if value > 0. { "on" } else { "off" }.into(),
            _ => format!("{value:.0}"),
        };
        text.push_str(&format!("{label}: {value}\n"));
    }
    text
}

fn sync_error_message(error: invid_core::bookmarks_sync::SyncError) -> &'static str {
    use invid_core::bookmarks_sync::SyncError;
    match error {
        SyncError::Conflict => {
            "Bookmarks changed on another device at the same moment. They sync again shortly."
        }
        SyncError::SignedOut => "Sign in to sync bookmarks.",
        SyncError::Network => "Couldn't sync bookmarks. Check your connection and try again.",
        SyncError::Storage => "Couldn't save synced bookmarks on this device.",
        SyncError::Invalid => "Couldn't sync bookmarks because the account returned invalid data.",
    }
}

impl ServerList {
    fn set_scale(&mut self, scale: u16, cx: &mut gpui::Context<Self>) {
        let next = self.display.with_scale(scale);
        if let Err(error) = next.save(self.profile.folder()) {
            toast::show(
                Toast::danger(
                    "Couldn't save the setting",
                    debug::io_error(
                        cx,
                        "Something went wrong. Try again.",
                        "DisplayPreferences::save_scale",
                        &error,
                    ),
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
        if let Err(error) = next.save(self.profile.folder()) {
            toast::show(
                Toast::danger(
                    "Couldn't save the setting",
                    debug::io_error(
                        cx,
                        "Something went wrong. Try again.",
                        "DisplayPreferences::save_reduce_motion",
                        &error,
                    ),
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

/// `from` at 0, `to` at 1.
fn blend(from: Rgba, to: Rgba, t: f32) -> Rgba {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    Rgba {
        r: mix(from.r, to.r),
        g: mix(from.g, to.g),
        b: mix(from.b, to.b),
        a: mix(from.a, to.a),
    }
}

#[cfg(test)]
mod protection_tests {
    #[test]
    fn protection_figures_join_the_transport_block() {
        let figures: Vec<(String, f64)> = [
            ("encodeBitrate", 29600.),
            ("bitrateStep", 2.),
            ("red", 1.),
            ("fecRecoveries", 12.),
            ("redRecoveries", 40.),
            ("rttMs", 80.),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
        assert_eq!(
            super::protection_lines(&figures),
            "Encode bitrate: 29600 bps\nBitrate step: 50% of grant\nRedundancy (RED): on\nFEC recoveries: 12\nRED recoveries: 40\n"
        );
        // An older engine reports none of them: nothing is added.
        assert_eq!(super::protection_lines(&figures[5..]), "");
    }
}
