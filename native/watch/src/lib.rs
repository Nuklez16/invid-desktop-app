//! The players for links: YouTube's, SoundCloud's, Twitch's, Kick's and
//! Spotify's own embedded players in a web view, steered by the app as far as
//! each allows. Watch together uses it, and Play on a link in the chat.
//!
//! The page ([`PAGE`]) is served from 127.0.0.1, because the providers'
//! embeds refuse a page without a web origin. On Windows the web view is a
//! child of the app's window ([`windows::Embedded`]); on Linux it is the
//! invid-watch program's own window ([`linux::Helper`]), so the app never
//! links WebKitGTK and runs without it.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::TcpListener;

/// The player page.
pub const PAGE: &str = include_str!("player.html");

/// What to play, and from where.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Load {
    /// "youtube", "soundcloud", "twitch", "kick" or "spotify"; the page
    /// answers any other with an error.
    pub provider: String,
    pub media_id: String,
    pub url: String,
    pub start_ms: u64,
    pub playing: bool,
}

/// The least width and height the player of `provider` may have, in logical
/// pixels. Twitch asks for 400 x 300 and may not play in less.
pub fn least_size(provider: &str) -> (f32, f32) {
    match provider {
        "twitch" => (400., 300.),
        _ => (320., 180.),
    }
}

/// A command to the player.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Command {
    Load(Load),
    /// Play from this position.
    Play(u64),
    /// Pause at this position.
    Pause(u64),
    Seek(u64),
    /// 0 to 100. At 0 the web view itself is muted too, for the players
    /// that take no volume.
    Volume(u8),
    /// Play at this speed, in percent (100 is normal), where the player
    /// allows it: Watch together's catch-up.
    Rate(u16),
    Stop(bool),
    /// Linux: the window's title.
    Title(String),
    /// Linux: bring the window forward, with the app's xdg-activation
    /// token on Wayland (see `linux::activation`).
    Show(Option<String>),
    /// Linux: close the window and end the program.
    Quit(bool),
}

impl Command {
    /// The page's form of it, for `invid.run`.
    pub fn script(&self) -> Option<String> {
        match self {
            Command::Title(_) | Command::Show(_) | Command::Quit(_) => None,
            command => serde_json::to_string(command)
                .ok()
                .map(|json| format!("window.invid && window.invid.run({json});")),
        }
    }
}

/// What the app can do with the loaded item, as its provider's player
/// allows. What isn't here the person does in the player itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Can {
    /// Play and pause, and it tells which it does.
    pub play: bool,
    pub seek: bool,
    /// It tells where playback is ([`Event::Time`]).
    pub time: bool,
    /// Volume at any level.
    pub volume: bool,
    /// Volume 0, and back: any player, as the web view does it.
    pub mute: bool,
}

/// What the player tells the app.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The page is up and can take commands.
    Loaded,
    /// What can be done with the item now loading.
    Can(Can),
    /// The item is loaded and positioned.
    Ready,
    /// Where playback is, and how long the item is (0 for live or unknown).
    Time {
        ms: u64,
        /// Playing, or meaning to: buffering counts.
        playing: bool,
        /// Waiting for data, its position held.
        buffering: bool,
        duration: u64,
    },
    /// Whether it plays, from a player that doesn't tell where (a live
    /// stream), in place of `Time`.
    State {
        playing: bool,
        buffering: bool,
    },
    /// The speeds the player offers, in percent; empty when it can't
    /// change speed (SoundCloud).
    Rates(Vec<u16>),
    Ended,
    /// The item can't be played here (embedding off, removed, region).
    Error(String),
    /// The person pressed play, pause or seeked in the provider's controls.
    UserPlay(u64),
    UserPause(u64),
    UserSeek(u64),
    /// The player window was closed (Linux), or the player couldn't start.
    Closed(Option<String>),
}

impl Event {
    /// Reads one message from the page.
    pub fn parse(message: &str) -> Option<Event> {
        let value: serde_json::Value = serde_json::from_str(message).ok()?;
        let ms = value["ms"].as_f64().map(|v| v.max(0.0) as u64).unwrap_or(0);
        if value["loaded"] == true {
            Some(Event::Loaded)
        } else if value["ready"] == true {
            Some(Event::Ready)
        } else if value["ended"] == true {
            Some(Event::Ended)
        } else if let Some(time) = value["time"].as_f64() {
            Some(Event::Time {
                ms: time.max(0.0) as u64,
                playing: value["playing"] == true,
                buffering: value["buffering"] == true,
                duration: value["duration"].as_f64().map_or(0, |d| d.max(0.0) as u64),
            })
        } else if let Some(playing) = value["playing"].as_bool() {
            Some(Event::State {
                playing,
                buffering: value["buffering"] == true,
            })
        } else if value["can"].is_object() {
            serde_json::from_value(value["can"].clone())
                .ok()
                .map(Event::Can)
        } else if let Some(rates) = value["rates"].as_array() {
            Some(Event::Rates(
                rates
                    .iter()
                    .filter_map(serde_json::Value::as_f64)
                    .filter(|r| r.is_finite() && *r > 0.0 && *r <= 16.0)
                    .map(|r| (r * 100.0).round() as u16)
                    .take(16)
                    .collect(),
            ))
        } else if let Some(error) = value["error"].as_str() {
            Some(Event::Error(error.into()))
        } else if let Some(closed) = value.get("closed") {
            Some(Event::Closed(closed.as_str().map(str::to_owned)))
        } else {
            match value["user"].as_str()? {
                "play" => Some(Event::UserPlay(ms)),
                "pause" => Some(Event::UserPause(ms)),
                "seek" => Some(Event::UserSeek(ms)),
                _ => None,
            }
        }
    }

    /// The same, for the Linux program to pass on.
    pub fn message(&self) -> String {
        let value = match self {
            Event::Loaded => serde_json::json!({"loaded":true}),
            Event::Can(can) => serde_json::json!({"can":can}),
            Event::Ready => serde_json::json!({"ready":true}),
            Event::State { playing, buffering } => {
                serde_json::json!({"playing":playing,"buffering":buffering})
            }
            Event::Time {
                ms,
                playing,
                buffering,
                duration,
            } => serde_json::json!({"time":ms,"playing":playing,"buffering":buffering,
                "duration":duration}),
            Event::Rates(rates) => serde_json::json!({
                "rates": rates.iter().map(|r| f64::from(*r) / 100.0).collect::<Vec<_>>()
            }),
            Event::Ended => serde_json::json!({"ended":true}),
            Event::Error(e) => serde_json::json!({"error":e}),
            Event::UserPlay(ms) => serde_json::json!({"user":"play","ms":ms}),
            Event::UserPause(ms) => serde_json::json!({"user":"pause","ms":ms}),
            Event::UserSeek(ms) => serde_json::json!({"user":"seek","ms":ms}),
            Event::Closed(why) => serde_json::json!({"closed":why}),
        };
        value.to_string()
    }
}

/// Serves [`PAGE`] on 127.0.0.1 for the life of the process; the page's
/// address. Anything but `GET /` is refused.
pub fn serve() -> std::io::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    std::thread::Builder::new()
        .name("watch-page".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                // The request line and headers, which may come in pieces.
                let mut head = Vec::with_capacity(1024);
                let mut chunk = [0u8; 1024];
                while head.len() < 8192 && !head.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => head.extend_from_slice(&chunk[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&head);
                let page = request.starts_with("GET / ") || request.starts_with("GET /? ");
                let (status, body) = if page {
                    ("200 OK", PAGE)
                } else {
                    ("404 Not Found", "")
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nCache-Control: no-store\r\n\
                     Referrer-Policy: strict-origin-when-cross-origin\r\n\
                     Connection: close\r\n\r\n{body}",
                    body.len()
                );
                // Close after the answer is out, not with a reset.
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
        })?;
    Ok(format!("http://127.0.0.1:{port}/"))
}

#[cfg(windows)]
pub mod windows {
    //! The player inside the app's window, through WebView2.

    use super::{Command, Event};
    use raw_window_handle::HasWindowHandle;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
    use windows_core::Interface;
    use wry::{
        Rect, WebView, WebViewBuilder, WebViewExtWindows,
        dpi::{LogicalPosition, LogicalSize},
    };

    /// A web view over part of the app's window, in logical pixels.
    pub struct Embedded {
        view: WebView,
    }

    impl Embedded {
        /// Opens the player as a child of `window`. `sink` runs on the UI
        /// thread inside the window's message handling: it should only
        /// queue the event.
        pub fn new(
            window: &impl HasWindowHandle,
            bounds: (f32, f32, f32, f32),
            sink: impl Fn(Event) + 'static,
        ) -> Result<Self, String> {
            let page = super::serve().map_err(|e| e.to_string())?;
            let view = WebViewBuilder::new()
                .with_url(page)
                .with_autoplay(true)
                // The keyboard stays with the app: a web view takes it when
                // it opens unless told not to, and the app's text boxes
                // then get no keys.
                .with_focused(false)
                .with_bounds(rect(bounds))
                .with_background_color((0, 0, 0, 255))
                .with_devtools(false)
                .with_ipc_handler(move |request| {
                    if let Some(event) = Event::parse(request.body()) {
                        sink(event);
                    }
                })
                .build_as_child(window)
                .map_err(|e| e.to_string())?;
            Ok(Self { view })
        }

        pub fn run(&self, command: &Command) {
            if let Command::Volume(volume) = command {
                self.mute(*volume == 0);
            }
            if let Some(script) = command.script() {
                let _ = self.view.evaluate_script(&script);
            }
        }

        /// A WebView2 from before 2021 can't: the page still tells the
        /// players that take a volume.
        fn mute(&self, muted: bool) {
            if let Ok(view) = self.view.webview().cast::<ICoreWebView2_8>() {
                // SAFETY: a call on a live web view, on the UI thread that
                // made it: `Embedded` isn't `Send`.
                let _ = unsafe { view.SetIsMuted(muted) };
            }
        }

        pub fn set_bounds(&self, bounds: (f32, f32, f32, f32)) {
            let _ = self.view.set_bounds(rect(bounds));
        }

        /// Hiding it gives the keyboard back to the app's window: a hidden
        /// player that was clicked would otherwise keep it, and typing
        /// would reach nothing.
        pub fn set_visible(&self, visible: bool) {
            if !visible {
                let _ = self.view.focus_parent();
            }
            let _ = self.view.set_visible(visible);
        }
    }

    fn rect((x, y, w, h): (f32, f32, f32, f32)) -> Rect {
        Rect {
            position: LogicalPosition::new(x as f64, y as f64).into(),
            size: LogicalSize::new(w.max(1.0) as f64, h.max(1.0) as f64).into(),
        }
    }
}

#[cfg(target_os = "linux")]
pub mod linux {
    //! The invid-watch program: its own window, driven over stdin/stdout,
    //! one JSON message a line.

    pub mod activation;

    use super::{Command, Event};
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, Stdio};

    pub struct Helper {
        child: Child,
        stdin: ChildStdin,
    }

    /// Why the player went, when it ended before its page was up and the
    /// system couldn't load WebKitGTK (or said nothing at all).
    pub const NEEDS_WEBKIT: &str = "It needs WebKitGTK 4.1 (libwebkit2gtk-4.1).";

    /// The most of the player's error output kept, from its end.
    const KEPT: usize = 4096;

    /// The last reason the player couldn't start or stopped, for the
    /// diagnostics report.
    static LAST_ERROR: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    /// The last reason the player couldn't start or stopped unexpectedly.
    pub fn last_error() -> Option<String> {
        LAST_ERROR.lock().ok()?.clone()
    }

    fn remember(why: &str) {
        if let Ok(mut last) = LAST_ERROR.lock() {
            *last = Some(why.to_string());
        }
    }

    /// The last word on a player that has gone quiet: `Closed` as it said,
    /// else gone before its page was up means it couldn't start, for the
    /// reason its error output gives.
    fn ended(closed: bool, loaded: bool, errors: &str) -> Option<Event> {
        match (closed, loaded) {
            (true, _) => None,
            (false, false) => Some(Event::Closed(Some(why_it_failed(errors)))),
            (false, true) => {
                // Gone without being closed: it crashed. Keep why for the
                // diagnostics; the app says the window is closed.
                if let Some(line) = last_line(errors) {
                    remember(&line);
                }
                Some(Event::Closed(None))
            }
        }
    }

    /// The reason in the player's error output: WebKitGTK missing when
    /// the system couldn't load it or nothing was said, else its last line
    /// (GTK couldn't open the display, a panic).
    fn why_it_failed(errors: &str) -> String {
        let missing = errors.contains("error while loading shared libraries")
            && (errors.contains("webkit") || errors.contains("javascriptcore"));
        match last_line(errors) {
            Some(line) if !missing => line,
            _ => NEEDS_WEBKIT.into(),
        }
    }

    /// The last line worth showing, without file paths' home folders, cut
    /// to a sentence's length. A Rust panic's message is the line after
    /// "panicked at".
    fn last_line(errors: &str) -> Option<String> {
        let lines: Vec<&str> = errors
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("note: run with"))
            .collect();
        let line = match lines.iter().position(|l| l.contains("panicked at")) {
            Some(at) => lines.get(at + 1).or(lines.get(at))?,
            None => lines.last()?,
        };
        let mut line = line.to_string();
        if let Some(home) = std::env::var_os("HOME").and_then(|h| h.into_string().ok())
            && home.len() > 1
        {
            line = line.replace(&home, "~");
        }
        if line.chars().count() > 300 {
            line = line.chars().take(300).collect::<String>() + "…";
        }
        Some(line)
    }

    /// The program beside the app's own.
    pub fn program() -> Option<std::path::PathBuf> {
        let here = std::env::current_exe().ok()?;
        let path = here.parent()?.join("invid-watch");
        path.is_file().then_some(path)
    }

    /// What the player's environment changes: WebKitGTK's DMA-BUF renderer
    /// is turned off in Wayland sessions, where with many GPU drivers
    /// (NVIDIA's above all) it shows a black or empty page or the window
    /// closes with a Wayland protocol error. The player run through
    /// XWayland there (GDK_BACKEND=x11) needs it off too: under KWin its
    /// video stays black, buffering forever. Whatever the person set stays.
    fn environment(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str)> {
        let wayland = get("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
            || get("XDG_SESSION_TYPE").is_some_and(|t| t == "wayland");
        let mut env = Vec::new();
        if wayland && get("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            env.push(("WEBKIT_DISABLE_DMABUF_RENDERER", "1"));
        }
        // WebKitGTK takes a page's language from the locale, and "C.UTF-8"
        // is none: Spotify's player stops at the invalid language. Plain
        // "C" it knows for English. A system without en_US falls back to
        // that one.
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"]
            .into_iter()
            .find_map(|key| get(key).filter(|v| !v.is_empty()));
        let bare = |v: &str| {
            let name = v.split(['.', '@']).next().unwrap_or(v);
            name.eq_ignore_ascii_case("C") || name.eq_ignore_ascii_case("POSIX")
        };
        if locale.is_some_and(|v| bare(&v)) {
            env.push(("LC_ALL", "en_US.UTF-8"));
        }
        env
    }

    impl Helper {
        /// Starts the player window titled `title`, brought forward with
        /// `token` on Wayland (see [`activation`]). `sink` gets its events
        /// on a reader thread, ending with `Closed`.
        pub fn start(
            title: &str,
            token: Option<&str>,
            sink: impl Fn(Event) + Send + 'static,
        ) -> Result<Self, String> {
            let started = Self::spawn(title, token, sink);
            if let Err(why) = &started {
                remember(why);
            }
            started
        }

        fn spawn(
            title: &str,
            token: Option<&str>,
            sink: impl Fn(Event) + Send + 'static,
        ) -> Result<Self, String> {
            let program = program().ok_or("The Watch together player isn't installed.")?;
            let mut command = std::process::Command::new(program);
            if let Some(token) = token {
                command.arg("--activation-token").arg(token);
            }
            command
                .arg("--title")
                .arg(title)
                .envs(environment(|key| std::env::var(key).ok()))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = command.spawn().map_err(|e| e.to_string())?;
            let stdin = child.stdin.take().ok_or("no stdin")?;
            let stdout = child.stdout.take().ok_or("no stdout")?;
            let stderr = child.stderr.take().ok_or("no stderr")?;
            // Its error output, the last few lines kept, read until it ends.
            let kept = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
            let errors = kept.clone();
            let reader = std::thread::Builder::new()
                .name("watch-player-errors".into())
                .spawn(move || {
                    for line in BufReader::new(stderr).lines() {
                        let Ok(line) = line else { break };
                        let Ok(mut kept) = errors.lock() else { break };
                        kept.push_str(&line);
                        kept.push('\n');
                        if kept.len() > KEPT {
                            let mut cut = kept.len() - KEPT;
                            while !kept.is_char_boundary(cut) {
                                cut += 1;
                            }
                            kept.drain(..cut);
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            std::thread::Builder::new()
                .name("watch-player".into())
                .spawn(move || {
                    let (mut closed, mut loaded) = (false, false);
                    for line in BufReader::new(stdout).lines() {
                        let Ok(line) = line else { break };
                        if let Some(event) = Event::parse(&line) {
                            closed |= matches!(event, Event::Closed(_));
                            loaded |= matches!(event, Event::Loaded);
                            if let Event::Closed(Some(why)) = &event {
                                remember(why);
                            }
                            sink(event);
                        }
                    }
                    // Its output has ended, so it has (or is about to). Its
                    // web processes share the error output and may outlive
                    // it briefly: wait a moment, not for them.
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
                    while !reader.is_finished() && std::time::Instant::now() < deadline {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    let errors = kept.lock().map(|k| k.clone()).unwrap_or_default();
                    if let Some(last) = ended(closed, loaded, &errors) {
                        if let Event::Closed(Some(why)) = &last {
                            remember(why);
                        }
                        sink(last);
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok(Self { child, stdin })
        }

        pub fn run(&mut self, command: &Command) {
            if let Ok(line) = serde_json::to_string(command) {
                let _ = writeln!(self.stdin, "{line}");
                let _ = self.stdin.flush();
            }
        }
    }

    impl Drop for Helper {
        fn drop(&mut self) {
            self.run(&Command::Quit(true));
            // It quits on its own; don't leave it behind if it can't.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while std::time::Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::{Event, NEEDS_WEBKIT, ended, environment, why_it_failed};

        #[test]
        fn a_player_gone_before_its_page_says_why() {
            // Nothing said: as before, WebKitGTK is the likely cause.
            assert_eq!(
                ended(false, false, ""),
                Some(Event::Closed(Some(NEEDS_WEBKIT.into())))
            );
            // The loader couldn't find WebKitGTK.
            let missing = "invid-watch: error while loading shared libraries: \
                           libwebkit2gtk-4.1.so.0: cannot open shared object file\n";
            assert_eq!(why_it_failed(missing), NEEDS_WEBKIT);
            // GTK couldn't open the display (reproduced under Wayland
            // without XWayland and GDK_BACKEND=x11): its words, not WebKit's.
            let gtk = "thread 'main' (1466712) panicked at /x/tao-0.38.0/src/event_loop.rs:219:53:\n\
                       Failed to initialize gtk backend!: BoolError { message: \"Failed to initialize GTK\" }\n\
                       note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n";
            assert_eq!(
                ended(false, false, gtk),
                Some(Event::Closed(Some(
                    "Failed to initialize gtk backend!: BoolError { message: \"Failed to initialize GTK\" }".into()
                )))
            );
            assert_eq!(
                why_it_failed(
                    "Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display.\n"
                ),
                "Gdk-Message: Error 71 (Protocol error) dispatching to Wayland display."
            );
            // Closed after the page was up without a word: closed.
            assert_eq!(ended(false, true, "boom\n"), Some(Event::Closed(None)));
            // It said why (or that the window was closed): nothing more.
            assert_eq!(ended(true, false, ""), None);
            assert_eq!(ended(true, true, ""), None);
        }

        #[test]
        fn the_environment_changes_only_where_webkit_needs_it() {
            let env = |pairs: &'static [(&'static str, &'static str)]| {
                move |key: &str| {
                    pairs
                        .iter()
                        .find(|(k, _)| *k == key)
                        .map(|(_, v)| v.to_string())
                }
            };
            assert_eq!(
                environment(env(&[("WAYLAND_DISPLAY", "wayland-0")])),
                [("WEBKIT_DISABLE_DMABUF_RENDERER", "1")]
            );
            // A Wayland session whose WAYLAND_DISPLAY didn't reach the app
            // (the player then uses XWayland).
            assert_eq!(
                environment(env(&[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")])),
                [("WEBKIT_DISABLE_DMABUF_RENDERER", "1")]
            );
            // A locale without a language gets one; any other stays.
            for bare in [
                env(&[("LC_ALL", "C.UTF-8"), ("LANG", "de_DE.UTF-8")]),
                env(&[("LC_CTYPE", "POSIX")]),
                env(&[("LC_ALL", ""), ("LANG", "C.utf8")]),
            ] {
                assert_eq!(environment(bare), [("LC_ALL", "en_US.UTF-8")]);
            }
            assert!(environment(env(&[("LANG", "de_DE.UTF-8")])).is_empty());
            assert!(environment(env(&[("LC_ALL", "ca_ES@valencia"), ("LANG", "C")])).is_empty());
            // X11 sessions are left as they were.
            assert!(environment(env(&[("DISPLAY", ":0")])).is_empty());
            assert!(environment(env(&[("XDG_SESSION_TYPE", "x11"), ("DISPLAY", ":0")])).is_empty());
            assert!(environment(env(&[("WAYLAND_DISPLAY", "")])).is_empty());
            // The person's own choice stays.
            assert!(
                environment(env(&[
                    ("WAYLAND_DISPLAY", "wayland-0"),
                    ("WEBKIT_DISABLE_DMABUF_RENDERER", "0")
                ]))
                .is_empty()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_become_page_calls() {
        let load = Command::Load(Load {
            provider: "youtube".into(),
            media_id: "M7lc1UVf-VE".into(),
            url: "https://www.youtube.com/watch?v=M7lc1UVf-VE".into(),
            start_ms: 1500,
            playing: true,
        });
        assert_eq!(
            load.script().unwrap(),
            "window.invid && window.invid.run({\"load\":{\"provider\":\"youtube\",\
             \"mediaId\":\"M7lc1UVf-VE\",\"url\":\"https://www.youtube.com/watch?v=M7lc1UVf-VE\",\
             \"startMs\":1500,\"playing\":true}});"
        );
        assert_eq!(
            Command::Seek(5).script().unwrap(),
            "window.invid && window.invid.run({\"seek\":5});"
        );
        assert_eq!(
            Command::Rate(125).script().unwrap(),
            "window.invid && window.invid.run({\"rate\":125});"
        );
        assert_eq!(Command::Quit(true).script(), None);
        let line = serde_json::to_string(&Command::Title("A".into())).unwrap();
        assert_eq!(
            serde_json::from_str::<Command>(&line).unwrap(),
            Command::Title("A".into())
        );
        // Show carries the app's activation token to the player, or none.
        let show = Command::Show(Some("kwin-7".into()));
        assert_eq!(show.script(), None);
        assert_eq!(
            serde_json::to_string(&show).unwrap(),
            r#"{"show":"kwin-7"}"#
        );
        assert_eq!(
            serde_json::from_str::<Command>(r#"{"show":null}"#).unwrap(),
            Command::Show(None)
        );
    }

    #[test]
    fn page_messages_become_events() {
        for event in [
            Event::Loaded,
            Event::Ready,
            Event::Time {
                ms: 1200,
                playing: true,
                buffering: false,
                duration: 60_000,
            },
            Event::Time {
                ms: 1300,
                playing: true,
                buffering: true,
                duration: 60_000,
            },
            Event::State {
                playing: true,
                buffering: false,
            },
            Event::Can(Can {
                play: true,
                mute: true,
                ..Default::default()
            }),
            Event::Rates(vec![25, 50, 75, 100, 125, 150, 175, 200]),
            Event::Rates(vec![]),
            Event::Ended,
            Event::Error("youtube-150".into()),
            Event::UserPlay(5),
            Event::UserPause(6),
            Event::UserSeek(7),
            Event::Closed(None),
            Event::Closed(Some("no webkit".into())),
        ] {
            assert_eq!(Event::parse(&event.message()), Some(event));
        }
        assert_eq!(
            Event::parse("{\"time\":12.7,\"playing\":false}"),
            Some(Event::Time {
                ms: 12,
                playing: false,
                buffering: false,
                duration: 0,
            })
        );
        // YouTube's getAvailablePlaybackRates(), as the page passes it on.
        assert_eq!(
            Event::parse("{\"rates\":[0.25,0.5,1,1.25,\"x\",-1,1e9]}"),
            Some(Event::Rates(vec![25, 50, 100, 125]))
        );
        assert_eq!(
            Event::parse("{\"can\":{\"play\":true,\"dance\":true}}"),
            Some(Event::Can(Can {
                play: true,
                ..Default::default()
            }))
        );
        assert_eq!(Event::parse("{\"user\":\"dance\"}"), None);
        assert_eq!(Event::parse("nope"), None);
    }

    #[test]
    fn the_page_is_served_and_nothing_else() {
        let address = serve().unwrap();
        let get = |path: &str| {
            let host = address.trim_start_matches("http://").trim_end_matches('/');
            let mut stream = std::net::TcpStream::connect(host).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let page = get("/");
        assert!(page.starts_with("HTTP/1.1 200 OK") && page.contains("Watch together"));
        assert!(get("/etc/passwd").starts_with("HTTP/1.1 404"));
    }
}
