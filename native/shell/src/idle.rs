//! How long since the person last used the computer at all: keyboard or
//! mouse input anywhere, in any program. Windows asks `GetLastInputInfo`;
//! an X11 session asks the X server's screensaver extension. Elsewhere (a
//! Wayland session, or an X server without the extension) only input in
//! this app's window is known (`screens::messages::model::LastInput`).
//!
//! It tells a voice server with an AFK channel that the person is still
//! there (`activity_due`), and could feed "Go away when idle" later.
use gpui::App;
use std::time::Duration;

/// Where the idle time came from, for diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Windows' last input, for the whole session.
    Windows,
    /// The X server's screensaver idle time, for the whole display.
    X11,
    /// Input in this app's window only.
    Window,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows input",
            Self::X11 => "X11 screensaver",
            Self::Window => "This window only",
        }
    }
}

/// How long since the last input, and where that was seen. None when no
/// input has been seen at all: only possible with `Source::Window`, before
/// the first key or pointer movement in the window.
pub fn since_input(cx: &App) -> (Option<Duration>, Source) {
    let window = crate::screens::messages::model::since_window_input(cx);
    choose(system(), window)
}

/// The system's answer where there is one, unless the window saw input
/// more recently (as it may, where the system only sees part of the
/// desktop); otherwise the window's.
pub fn choose(
    system: Option<(Duration, Source)>,
    window: Option<Duration>,
) -> (Option<Duration>, Source) {
    match system {
        Some((idle, source)) => (Some(window.map_or(idle, |w| w.min(idle))), source),
        None => (window, Source::Window),
    }
}

#[cfg(windows)]
fn system() -> Option<(Duration, Source)> {
    invid_taskbar::since_input().map(|idle| (idle, Source::Windows))
}

#[cfg(target_os = "linux")]
fn system() -> Option<(Duration, Source)> {
    x11::since_input().map(|idle| (idle, Source::X11))
}

#[cfg(not(any(windows, target_os = "linux")))]
fn system() -> Option<(Duration, Source)> {
    None
}

/// Whether the X server's idle time speaks for the whole desktop: in an
/// X11 session, not under Wayland, where XWayland only sees input to X
/// programs.
pub fn x11_covers_desktop(session_type: Option<&str>, wayland: bool, display: bool) -> bool {
    display && !wayland && !session_type.is_some_and(|kind| kind.eq_ignore_ascii_case("wayland"))
}

#[cfg(target_os = "linux")]
mod x11 {
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };
    use x11rb::{
        connection::{Connection, RequestConnection},
        protocol::screensaver,
        rust_connection::RustConnection,
    };

    enum State {
        Untried,
        Open(Box<RustConnection>, u32),
        /// Not available; tried again after a while, in case the X server
        /// came back.
        Gone(Instant),
    }

    static STATE: Mutex<State> = Mutex::new(State::Untried);
    const RETRY: Duration = Duration::from_secs(300);

    fn open() -> Option<(RustConnection, u32)> {
        let env = |key| std::env::var(key).ok().filter(|v: &String| !v.is_empty());
        if !super::x11_covers_desktop(
            env("XDG_SESSION_TYPE").as_deref(),
            env("WAYLAND_DISPLAY").is_some(),
            env("DISPLAY").is_some(),
        ) {
            return None;
        }
        let (conn, screen) = x11rb::connect(None).ok()?;
        conn.extension_information(screensaver::X11_EXTENSION_NAME)
            .ok()??;
        let root = conn.setup().roots.get(screen)?.root;
        Some((conn, root))
    }

    pub fn since_input() -> Option<Duration> {
        let mut state = STATE.lock().ok()?;
        if let State::Gone(at) = *state
            && at.elapsed() >= RETRY
        {
            *state = State::Untried;
        }
        if let State::Untried = *state {
            *state = open().map_or(State::Gone(Instant::now()), |(c, r)| {
                State::Open(Box::new(c), r)
            });
        }
        let State::Open(conn, root) = &*state else {
            return None;
        };
        let reply = screensaver::query_info(conn.as_ref(), *root)
            .ok()
            .and_then(|cookie| cookie.reply().ok());
        match reply {
            Some(info) => Some(Duration::from_millis(u64::from(info.ms_since_user_input))),
            None => {
                *state = State::Gone(Instant::now());
                None
            }
        }
    }
}

/// How often at most the server is told the person is active.
pub const ACTIVITY_EVERY: Duration = Duration::from_secs(30);

/// Whether to tell a voice server with an AFK channel that the person is
/// active now. `since_report` is the time since the last report on this
/// connection (None before the first), `connected_for` the time since the
/// connection opened, and `idle` the time since the last input (None if
/// none has been seen). Due at most every `ACTIVITY_EVERY`, when there has
/// been input since the last report (or since connecting), or the person
/// is talking or sharing their screen; never while idle.
pub fn activity_due(
    since_report: Option<Duration>,
    connected_for: Duration,
    idle: Option<Duration>,
    talking: bool,
    sharing: bool,
) -> bool {
    if since_report.is_some_and(|age| age < ACTIVITY_EVERY) {
        return false;
    }
    let window = since_report.unwrap_or(connected_for);
    talking || sharing || idle.is_some_and(|idle| idle < window)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: fn(u64) -> Duration = Duration::from_secs;

    #[test]
    fn the_system_answers_where_it_can() {
        assert_eq!(
            choose(Some((S(90), Source::X11)), Some(S(5))),
            (Some(S(5)), Source::X11)
        );
        assert_eq!(
            choose(Some((S(5), Source::Windows)), Some(S(90))),
            (Some(S(5)), Source::Windows)
        );
        assert_eq!(
            choose(Some((S(5), Source::Windows)), None),
            (Some(S(5)), Source::Windows)
        );
        assert_eq!(choose(None, Some(S(7))), (Some(S(7)), Source::Window));
        assert_eq!(choose(None, None), (None, Source::Window));
    }

    #[test]
    fn x11_only_in_an_x11_session() {
        assert!(x11_covers_desktop(Some("x11"), false, true));
        assert!(x11_covers_desktop(None, false, true));
        assert!(!x11_covers_desktop(Some("wayland"), false, true));
        assert!(!x11_covers_desktop(Some("x11"), true, true));
        assert!(!x11_covers_desktop(Some("x11"), false, false));
    }

    /// Needs an X server: `xvfb-run cargo test -p invid-shell --lib
    /// idle -- --ignored`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn an_x11_display_reports_its_idle_time() {
        let idle = x11::since_input().expect("the screensaver extension");
        assert!(idle < Duration::from_secs(24 * 3600));
        assert_eq!(system().map(|(_, source)| source), Some(Source::X11));
    }

    #[test]
    fn activity_is_reported_at_most_every_thirty_seconds() {
        // Input since the last report.
        assert!(activity_due(Some(S(30)), S(600), Some(S(2)), false, false));
        // Too soon, whatever is happening.
        assert!(!activity_due(Some(S(29)), S(600), Some(S(0)), true, true));
        // First report: input since connecting.
        assert!(activity_due(None, S(5), Some(S(1)), false, false));
        assert!(!activity_due(None, S(5), Some(S(60)), false, false));
    }

    #[test]
    fn talking_or_sharing_counts_without_input() {
        assert!(activity_due(Some(S(45)), S(600), Some(S(900)), true, false));
        assert!(activity_due(Some(S(45)), S(600), Some(S(900)), false, true));
        assert!(activity_due(None, S(5), None, true, false));
    }

    #[test]
    fn nothing_is_sent_while_idle() {
        // No input since the last report, not talking, not sharing.
        assert!(!activity_due(
            Some(S(45)),
            S(600),
            Some(S(46)),
            false,
            false
        ));
        assert!(!activity_due(
            Some(S(300)),
            S(600),
            Some(S(900)),
            false,
            false
        ));
        // No input seen at all.
        assert!(!activity_due(None, S(600), None, false, false));
        assert!(!activity_due(Some(S(60)), S(600), None, false, false));
    }
}
