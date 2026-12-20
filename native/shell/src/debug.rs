//! App-wide diagnostic detail for user-facing failures.
use gpui::{App, Global};
use std::{fmt, io};

#[derive(Default)]
struct Mode {
    enabled: bool,
    version_clicks: u8,
    /// How often debug mode was switched, so each switch replays the
    /// version's flash.
    switches: u32,
}

impl Global for Mode {}

pub fn enabled(cx: &App) -> bool {
    cx.try_global::<Mode>().is_some_and(|mode| mode.enabled)
}

/// How many times debug mode was switched this run.
pub fn switches(cx: &App) -> u32 {
    cx.try_global::<Mode>().map_or(0, |mode| mode.switches)
}

pub fn version_clicked(cx: &mut App) -> Option<bool> {
    let mode = cx.default_global::<Mode>();
    mode.version_clicks += 1;
    if mode.version_clicks != 7 {
        return None;
    }
    mode.version_clicks = 0;
    mode.enabled = !mode.enabled;
    mode.switches += 1;
    Some(mode.enabled)
}

/// Pass structured failure codes or explicitly selected diagnostic fields.
/// Request bodies, credentials, remote text and local paths don't belong here.
pub fn error(cx: &App, friendly: impl Into<String>, detail: fmt::Arguments<'_>) -> String {
    let mut message = friendly.into();
    if enabled(cx) {
        use fmt::Write;
        if !message.is_empty() {
            message.push_str("\n\n");
        }
        let _ = write!(message, "Debug: {detail}");
    }
    message
}

pub fn io_error(cx: &App, friendly: &str, operation: &str, error: &io::Error) -> String {
    self::error(
        cx,
        friendly,
        format_args!(
            "{operation}: {:?}, OS error {:?}",
            error.kind(),
            error.raw_os_error()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn seven_version_clicks_toggle_details(cx: &mut gpui::TestAppContext) {
        cx.update(|app| {
            let message = |app: &App| error(app, "Try again.", format_args!("Account::Expired"));
            assert_eq!(message(app), "Try again.");
            for _ in 0..6 {
                assert_eq!(version_clicked(app), None);
                assert!(!enabled(app));
            }
            assert_eq!(version_clicked(app), Some(true));
            assert_eq!(message(app), "Try again.\n\nDebug: Account::Expired");
            for _ in 0..6 {
                assert_eq!(version_clicked(app), None);
                assert!(enabled(app));
            }
            assert_eq!(version_clicked(app), Some(false));
            assert_eq!(message(app), "Try again.");
        });
    }
}
