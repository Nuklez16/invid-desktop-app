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
use std::sync::Mutex;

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

/// How large the player's window opens on Linux, in logical pixels.
pub const WINDOW: (u32, u32) = (960, 540);

/// Whether `provider`'s player is for sound: made for one height, whatever
/// its width.
pub fn sound_only(provider: &str) -> bool {
    matches!(provider, "soundcloud" | "spotify")
}

/// The size of the player inside a message, as wide as a card's picture
/// where the provider allows. The sound players' heights are the ones those
/// providers make them for; Twitch's is the least it may have, in the shape
/// of a video.
pub fn inline_size(provider: &str, media_id: &str) -> (f32, f32) {
    match provider {
        "twitch" => (534., 300.),
        // Without the picture behind it.
        "soundcloud" => (400., 166.),
        "spotify" if media_id.starts_with("track/") || media_id.starts_with("episode/") => {
            (400., 152.)
        }
        // With a list of what is in it.
        "spotify" => (400., 352.),
        _ => (400., 225.),
    }
}

/// How large the window on Linux is for one item that is played with the
/// provider's own controls: no higher than a sound player is.
pub fn window_size(provider: &str, media_id: &str) -> (u32, u32) {
    if sound_only(provider) {
        (480, inline_size(provider, media_id).1 as u32)
    } else {
        WINDOW
    }
}

/// A box in a window, in logical pixels: left, top, width and height.
pub type Area = (f32, f32, f32, f32);

/// `part` of `whole` in physical pixels from the whole's corner: left, top,
/// right and bottom. None where it is all of it.
#[cfg(any(windows, test))]
fn cut(whole: Area, part: Area, scale: f32) -> Option<[i32; 4]> {
    let px = |v: f32| (f64::from(v) * f64::from(scale)).round() as i32;
    let (x, y) = (px(whole.0), px(whole.1));
    let edges = |a: Area| {
        [
            px(a.0) - x,
            px(a.1) - y,
            px(a.0 + a.2) - x,
            px(a.1 + a.3) - y,
        ]
    };
    let (all, some) = (edges(whole), edges(part));
    (all != some).then_some(some)
}

/// Something the app draws over a player: its box, the part of that which is
/// in sight, and the radius of its corners.
#[derive(Clone, Copy, Debug)]
pub struct Over {
    pub at: Area,
    pub seen: Area,
    pub radius: f32,
}

/// Its place in a player, in physical pixels from the player's corner.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct Hole {
    at: [i32; 4],
    seen: [i32; 4],
    /// The width and height of the ellipse that rounds its corners (0 for
    /// none).
    corner: i32,
}

/// The hole in `whole` for what is `over` it.
#[cfg(any(windows, test))]
fn hole(whole: Area, over: &Over, scale: f32) -> Hole {
    let edges = |part| cut(whole, part, scale).unwrap_or_else(|| all_of(whole, scale));
    Hole {
        at: edges(over.at),
        seen: edges(over.seen),
        corner: (2. * over.radius * scale).round() as i32,
    }
}

/// All of a box, in physical pixels from its corner.
#[cfg(any(windows, test))]
fn all_of(whole: Area, scale: f32) -> [i32; 4] {
    let far = |v: f32| (v * scale).ceil() as i32;
    [0, 0, far(whole.2), far(whole.3)]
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
    /// The person uses the players' own controls, as inside a message:
    /// before the first item. Each then keeps the volume it was left at,
    /// SoundCloud's is its small one, and on Linux the window is as large as
    /// the item's player ([`window_size`]).
    OwnControls(bool),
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
    /// The web view won't start it by itself: it waits for a press in the
    /// player.
    Blocked,
    /// The item can't be played here (embedding off, removed, region).
    Error(String),
    /// The person pressed play, pause or seeked in the provider's controls.
    UserPlay(u64),
    UserPause(u64),
    UserSeek(u64),
    /// Windows: the person pressed Escape with the keyboard in the player.
    /// The web view says so, never its page.
    Escape,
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
        } else if value["blocked"] == true {
            Some(Event::Blocked)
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
            Event::Blocked => serde_json::json!({"blocked":true}),
            Event::Error(e) => serde_json::json!({"error":e}),
            Event::UserPlay(ms) => serde_json::json!({"user":"play","ms":ms}),
            Event::UserPause(ms) => serde_json::json!({"user":"pause","ms":ms}),
            Event::UserSeek(ms) => serde_json::json!({"user":"seek","ms":ms}),
            Event::Escape => serde_json::json!({"escape":true}),
            Event::Closed(why) => serde_json::json!({"closed":why}),
        };
        value.to_string()
    }
}

/// [`PAGE`] as served on 127.0.0.1 for the life of the process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    pub address: String,
    /// What its messages begin with. The web views let every frame post to
    /// the app, and don't say which did; only the page itself has this, as
    /// no frame of another site can read it.
    key: String,
}

impl Served {
    /// A message a web view passed on, if this page sent it. The page
    /// can't say the player closed: only what holds the web view can.
    pub fn event(&self, message: &str) -> Option<Event> {
        Event::parse(message.strip_prefix(&self.key)?)
            .filter(|event| !matches!(event, Event::Closed(_)))
    }

    /// Whether the web view may go to `uri`: nowhere but the page.
    pub fn allows(&self, uri: &str) -> bool {
        uri == self.address
    }

    /// The page with its key.
    fn body(&self) -> String {
        const EMPTY: &str = "const KEY = \"\";";
        debug_assert!(PAGE.contains(EMPTY));
        PAGE.replacen(EMPTY, &format!("const KEY = \"{}\";", self.key), 1)
    }

    /// The answer to a request with this `head`. Anything but `GET /` at
    /// this address is refused, whatever name led here.
    fn answer(&self, head: &str) -> String {
        let host = self.address.trim_start_matches("http://");
        let host = host.trim_end_matches('/');
        let here = head.lines().skip(1).any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("host") && value.trim() == host
            })
        });
        let page = here && (head.starts_with("GET / ") || head.starts_with("GET /? "));
        let (status, body) = if page {
            ("200 OK", self.body())
        } else {
            ("404 Not Found", String::new())
        };
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
             Content-Length: {}\r\nCache-Control: no-store\r\n\
             Referrer-Policy: strict-origin-when-cross-origin\r\n\
             Content-Security-Policy: frame-ancestors 'none'\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        )
    }
}

/// Serves [`PAGE`], once: every player of this process uses the same one.
pub fn serve() -> std::io::Result<Served> {
    static SERVED: Mutex<Option<Served>> = Mutex::new(None);
    let mut served = SERVED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(served) = served.as_ref() {
        return Ok(served.clone());
    }
    let mut key = [0u8; 16];
    getrandom::fill(&mut key).map_err(|e| std::io::Error::other(e.to_string()))?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let page = Served {
        address: format!("http://127.0.0.1:{}/", listener.local_addr()?.port()),
        key: key.iter().map(|b| format!("{b:02x}")).collect(),
    };
    let own = page.clone();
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
                let answer = own.answer(&String::from_utf8_lossy(&head));
                let _ = stream.write_all(answer.as_bytes());
                // Close after the answer is out, not with a reset.
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
        })?;
    *served = Some(page.clone());
    Ok(page)
}

#[cfg(windows)]
pub mod windows {
    //! The player inside the app's window, through WebView2.

    use super::{Area, Command, Event, cut};
    use raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle,
    };
    use std::cell::RefCell;
    use std::rc::Rc;
    use webview2_com::{
        AcceleratorKeyPressedEventHandler,
        Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, ICoreWebView2_8},
    };
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Gdi::{
            CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, HRGN, RGN_AND, RGN_DIFF,
            SetWindowRgn,
        },
        UI::Input::KeyboardAndMouse::{GetFocus, VK_ESCAPE},
        UI::WindowsAndMessaging::{
            DestroyWindow, FindWindowExW, GA_ROOT, GetAncestor, IsChild, IsIconic, SWP_NOACTIVATE,
            SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
        },
    };
    use windows_core::{Interface, PCWSTR, w};
    use wry::{
        NewWindowResponse, Rect, WebView, WebViewBuilder, WebViewExtWindows,
        dpi::{LogicalPosition, LogicalSize},
    };

    /// A web view over part of the app's window, in logical pixels.
    pub struct Embedded {
        view: WebView,
        /// None while it is off the window ([`Embedded::hide`]).
        placed: RefCell<Option<Placed>>,
        /// The part of it that shows, as last given to the system.
        shape: RefCell<Option<Shape>>,
    }

    /// In physical pixels: a box of the web view, less others.
    type Shape = ([i32; 4], Vec<super::Hole>);

    /// The app's window, for the web view to be made in while nothing of the
    /// app is held.
    #[derive(Clone, Copy)]
    pub struct Parent(Win32WindowHandle);

    impl Parent {
        pub fn of(window: &impl HasWindowHandle) -> Option<Self> {
            match window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(handle) => Some(Self(handle)),
                _ => None,
            }
        }
    }

    impl HasWindowHandle for Parent {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: it is only used to make the child window, on the UI
            // thread, which fails if the window has gone meanwhile.
            Ok(unsafe { WindowHandle::borrow_raw(self.0.into()) })
        }
    }

    /// Where the web view is, in logical pixels.
    #[derive(Clone, Copy, PartialEq)]
    struct Placed {
        at: Area,
        scale: f32,
    }

    thread_local! {
        /// The windows of the web views there are. All are made on the UI
        /// thread.
        static LIVE: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
    }

    impl Drop for Embedded {
        fn drop(&mut self) {
            let view = self.view.hwnd();
            LIVE.with_borrow_mut(|live| live.retain(|w| *w != view));
        }
    }

    /// The windows in `window` that wry made for web views.
    fn containers(window: &Parent) -> Vec<HWND> {
        let window = HWND(window.0.hwnd.get() as *mut _);
        let mut found = Vec::new();
        let mut last = None;
        // SAFETY: questions about windows, which fail for one that is gone.
        while let Ok(next) =
            unsafe { FindWindowExW(Some(window), last, w!("WRY_WEBVIEW"), PCWSTR::null()) }
            && !next.is_invalid()
            // They changed meanwhile, and it started over.
            && !found.contains(&next)
        {
            found.push(next);
            last = Some(next);
        }
        found
    }

    /// Removes what a start that failed made in `window`: all that wasn't
    /// there `before` it and isn't of another start, which can come and be
    /// done while one waits. One that began earlier is in `before`.
    fn remove_failed(window: &Parent, before: &[HWND]) {
        for left in containers(window) {
            if !before.contains(&left) && !LIVE.with_borrow(|live| live.contains(&left)) {
                // SAFETY: a window this thread made, and nothing uses.
                let _ = unsafe { DestroyWindow(left) };
            }
        }
    }

    impl Embedded {
        /// Opens the player as a child of `window`, off it until it is given
        /// a place. Windows' messages are handled meanwhile, so nothing of
        /// the app may be borrowed. `sink` runs on the UI thread inside the
        /// window's message handling: it should only queue the event.
        pub fn new(window: &Parent, sink: impl Fn(Event) + 'static) -> Result<Self, String> {
            let sink = Rc::new(sink);
            let escape = sink.clone();
            let page = super::serve().map_err(|e| e.to_string())?;
            let before = containers(window);
            let view = WebViewBuilder::new()
                .with_url(&page.address)
                .with_autoplay(true)
                // Only the page itself is asked about, not its frames.
                .with_navigation_handler({
                    let page = page.clone();
                    move |uri| page.allows(&uri)
                })
                .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
                // The keyboard stays with the app: a web view takes it when
                // it opens unless told not to, and the app's text boxes
                // then get no keys.
                .with_focused(false)
                .with_bounds(rect((AWAY as f32, 0., 400., 300.)))
                .with_background_color((0, 0, 0, 255))
                .with_devtools(false)
                .with_ipc_handler(move |request| {
                    if let Some(event) = page.event(request.body()) {
                        sink(event);
                    }
                })
                .build_as_child(window)
                .map_err(|e| {
                    // wry leaves the window it made for it.
                    remove_failed(window, &before);
                    e.to_string()
                })?;
            LIVE.with_borrow_mut(|live| live.push(view.hwnd()));
            // Escape, wherever in the page the keyboard is: also in a
            // provider's frame, of which the page sees no keys.
            let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let (mut kind, mut key) = Default::default();
                // SAFETY: the event's own arguments, while it is told.
                unsafe {
                    args.KeyEventKind(&mut kind)?;
                    args.VirtualKey(&mut key)?;
                }
                if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && key == u32::from(VK_ESCAPE.0) {
                    escape(Event::Escape);
                }
                Ok(())
            }));
            // SAFETY: a call on the web view just made, on its thread.
            // Without it Escape leaves full screen only from the app itself.
            let _ = unsafe {
                (view.controller()).add_AcceleratorKeyPressed(&handler, &mut Default::default())
            };
            Ok(Self {
                view,
                placed: RefCell::new(None),
                shape: RefCell::new(None),
            })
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

        /// Puts it `at` a box of the window at `scale`, showing only the
        /// part `seen`, and not where the app draws `over` it.
        pub fn place(&self, at: Area, seen: Area, over: &[super::Over], scale: f32) {
            let holes: Vec<_> = over.iter().map(|o| super::hole(at, o, scale)).collect();
            let seen = cut(at, seen, scale);
            let shape = (seen.is_some() || !holes.is_empty())
                .then(|| (seen.unwrap_or_else(|| super::all_of(at, scale)), holes));
            // Before it moves: it never shows outside of its part.
            if *self.shape.borrow() != shape {
                self.cut_to(shape.as_ref());
                *self.shape.borrow_mut() = shape;
            }
            let next = Placed { at, scale };
            let placed = self.placed.replace(Some(next));
            if placed == Some(next) {
                return;
            }
            // Scrolled: its page isn't laid out again.
            if placed.is_some_and(|p| (p.at.2, p.at.3, p.scale) == (at.2, at.3, scale)) {
                self.move_to((at.0 * scale).round() as i32, (at.1 * scale).round() as i32);
            } else {
                let _ = self.view.set_bounds(rect(at));
            }
        }

        fn move_to(&self, x: i32, y: i32) {
            // SAFETY: the web view's own window, on the thread that made it:
            // `Embedded` isn't `Send`.
            let _ = unsafe {
                SetWindowPos(
                    self.view.hwnd(),
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }

        /// Shows only `shape` of it: a box less others.
        fn cut_to(&self, shape: Option<&Shape>) {
            // SAFETY: as in `place`. The system owns the region once the
            // window has it; the others are deleted here.
            unsafe {
                let region = |[l, t, r, b]: [i32; 4]| CreateRectRgn(l, t, r, b);
                let whole = shape.map(|(seen, holes)| {
                    let whole = region(*seen);
                    for hole in holes {
                        let part = region(hole.seen);
                        let hole = match (hole.at, hole.corner) {
                            (at, 0) => region(at),
                            // It leaves out the last row and column.
                            ([l, t, r, b], corner) => {
                                CreateRoundRectRgn(l, t, r + 1, b + 1, corner, corner)
                            }
                        };
                        CombineRgn(Some(hole), Some(hole), Some(part), RGN_AND);
                        CombineRgn(Some(whole), Some(whole), Some(hole), RGN_DIFF);
                        let _ = DeleteObject(part.into());
                        let _ = DeleteObject(hole.into());
                    }
                    whole
                });
                if SetWindowRgn(self.view.hwnd(), whole, true) == 0
                    && let Some(whole) = whole
                {
                    let _ = DeleteObject(HRGN::into(whole));
                }
            }
        }

        /// Moves it off the app's window. It isn't hidden, which its page
        /// would see: Twitch then pauses by itself a few seconds later, and
        /// stays so. The keyboard goes back to the app's window: a player
        /// that was clicked would otherwise keep it, and typing would reach
        /// nothing.
        pub fn hide(&self) {
            if self.placed.take().is_some() {
                self.move_to(AWAY, 0);
                self.focus_app();
            }
        }

        /// Gives the app's window the keyboard, unless another window of the
        /// app has it, such as a screen share's own.
        pub fn focus_app(&self) {
            // SAFETY: questions about live windows.
            let elsewhere = unsafe {
                let (focus, view) = (GetFocus(), self.view.hwnd());
                !focus.is_invalid() && focus != view && !IsChild(view, focus).as_bool()
            };
            if !elsewhere {
                let _ = self.view.focus_parent();
            }
        }

        /// Whether the app's window is minimised, and it with it.
        pub fn minimized(&self) -> bool {
            // SAFETY: questions about live windows.
            unsafe { IsIconic(GetAncestor(self.view.hwnd(), GA_ROOT)) }.as_bool()
        }
    }

    /// Far left of any window it could be in.
    const AWAY: i32 = -20_000;

    fn rect((x, y, w, h): Area) -> Rect {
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

    /// Why there is no player, when its program isn't beside the app's: for
    /// Watch together and Play alike.
    const NOT_INSTALLED: &str = "Its program (invid-watch) isn't installed.";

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
    fn environment(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, String)> {
        let wayland = get("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty())
            || get("XDG_SESSION_TYPE").is_some_and(|t| t == "wayland");
        let mut env = Vec::new();
        if wayland && get("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            env.push(("WEBKIT_DISABLE_DMABUF_RENDERER", "1".into()));
        }
        // WebKitGTK gives its pages the language of the locale's LC_CTYPE
        // (not LC_MESSAGES), and of "C.UTF-8" makes "C", which is none:
        // Spotify's player stops at it. Plain "C" and "POSIX" it knows for
        // English. The person's language is then in what names one, if
        // anything does. A system without that locale falls back to "C".
        let set = |key: &str| get(key).filter(|v| !v.is_empty());
        let language = |v: &str| v.split(['.', '@']).next().unwrap_or(v).to_ascii_uppercase();
        let none = |v: &str| matches!(language(v).as_str(), "C" | "POSIX");
        let all = set("LC_ALL");
        let ruling = if all.is_some() { "LC_ALL" } else { "LC_CTYPE" };
        let locale = all.or_else(|| set("LC_CTYPE")).or_else(|| set("LANG"));
        if locale.is_some_and(|v| none(&v) && !matches!(v.as_str(), "C" | "POSIX")) {
            let named = ["LC_MESSAGES", "LANG"].into_iter().filter_map(set);
            let named = named.into_iter().find(|v| !none(v));
            env.push((ruling, named.unwrap_or_else(|| "en_US.UTF-8".into())));
        }
        env
    }

    impl Helper {
        /// Starts the player window titled `title`, `size` large, brought forward with
        /// `token` on Wayland (see [`activation`]). `sink` gets its events
        /// on a reader thread, ending with `Closed`.
        pub fn start(
            title: &str,
            size: (u32, u32),
            token: Option<&str>,
            sink: impl Fn(Event) + Send + 'static,
        ) -> Result<Self, String> {
            let started = Self::spawn(title, size, token, sink);
            if let Err(why) = &started {
                remember(why);
            }
            started
        }

        fn spawn(
            title: &str,
            size: (u32, u32),
            token: Option<&str>,
            sink: impl Fn(Event) + Send + 'static,
        ) -> Result<Self, String> {
            let program = program().ok_or(NOT_INSTALLED)?;
            let mut command = std::process::Command::new(program);
            if let Some(token) = token {
                command.arg("--activation-token").arg(token);
            }
            command
                .arg("--title")
                .arg(title)
                .arg("--size")
                .arg(format!("{}x{}", size.0, size.1))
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
            fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> {
                move |key| {
                    let set = pairs.iter().find(|(k, _)| *k == key);
                    set.map(|(_, v)| v.to_string())
                }
            }
            assert_eq!(
                environment(env(&[("WAYLAND_DISPLAY", "wayland-0")])),
                [("WEBKIT_DISABLE_DMABUF_RENDERER", "1".to_owned())]
            );
            // A Wayland session whose WAYLAND_DISPLAY didn't reach the app
            // (the player then uses XWayland).
            assert_eq!(
                environment(env(&[("XDG_SESSION_TYPE", "wayland"), ("DISPLAY", ":0")])),
                [("WEBKIT_DISABLE_DMABUF_RENDERER", "1".to_owned())]
            );
            // A locale whose name has no language gets the person's, or
            // English; any other stays.
            for (given, set) in [
                (vec![("LANG", "C.UTF-8")], ("LC_CTYPE", "en_US.UTF-8")),
                (
                    vec![("LC_ALL", ""), ("LANG", "C.utf8")],
                    ("LC_CTYPE", "en_US.UTF-8"),
                ),
                (vec![("LC_ALL", "C.UTF-8")], ("LC_ALL", "en_US.UTF-8")),
                (
                    vec![("LC_ALL", "C.UTF-8"), ("LANG", "de_DE.UTF-8")],
                    ("LC_ALL", "de_DE.UTF-8"),
                ),
                (
                    vec![("LC_CTYPE", "C.UTF-8"), ("LANG", "de_DE.UTF-8")],
                    ("LC_CTYPE", "de_DE.UTF-8"),
                ),
                (
                    vec![("LANG", "C.UTF-8"), ("LC_MESSAGES", "ca_ES@valencia")],
                    ("LC_CTYPE", "ca_ES@valencia"),
                ),
            ] {
                let made = environment(env(&given));
                assert_eq!(made, [(set.0, set.1.to_owned())], "{given:?}");
            }
            for fine in [
                vec![("LANG", "de_DE.UTF-8")],
                vec![("LC_ALL", "ca_ES@valencia"), ("LANG", "C.UTF-8")],
                vec![("LC_CTYPE", "de_DE.UTF-8"), ("LC_MESSAGES", "C.UTF-8")],
                // These it takes for English.
                vec![("LC_ALL", "C"), ("LANG", "de_DE.UTF-8")],
                vec![("LC_CTYPE", "POSIX"), ("LANG", "C.UTF-8")],
                vec![],
            ] {
                assert!(environment(env(&fine)).is_empty(), "{fine:?}");
            }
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
            Event::Blocked,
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
        let served = serve().unwrap();
        // One listener for every player of the process.
        assert_eq!(serve().unwrap(), served);
        let own = served.address.trim_start_matches("http://");
        let own = own.trim_end_matches('/');
        let get = |path: &str, host: &str| {
            let mut stream = std::net::TcpStream::connect(own).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        let page = get("/", own);
        assert!(page.starts_with("HTTP/1.1 200 OK") && page.contains("Watch together"));
        // Its key is in it, and no other page may hold it in a frame.
        assert_eq!(served.key.len(), 32);
        assert!(page.contains(&format!("const KEY = \"{}\";", served.key)));
        assert!(page.contains("frame-ancestors 'none'"));
        for (path, host) in [("/etc/passwd", own), ("/", "evil.example"), ("/", "")] {
            assert!(get(path, host).starts_with("HTTP/1.1 404"), "{path} {host}");
        }
    }

    #[test]
    fn only_the_page_itself_is_heard() {
        let served = Served {
            address: "http://127.0.0.1:4000/".into(),
            key: "k3y".into(),
        };
        let forged = Event::UserSeek(5).message();
        assert_eq!(served.event(&forged), None);
        assert_eq!(served.event(&format!("k3{forged}")), None);
        assert_eq!(
            served.event(&format!("k3y{forged}")),
            Some(Event::UserSeek(5))
        );
        // Not even the page says that the player closed, or that Escape was
        // pressed.
        assert_eq!(
            served.event(&format!("k3y{}", Event::Escape.message())),
            None
        );
        let closed = Event::Closed(Some("anything".into())).message();
        assert_eq!(served.event(&format!("k3y{closed}")), None);
        assert!(served.allows("http://127.0.0.1:4000/"));
        for uri in ["https://evil.example/", "http://127.0.0.1:4001/", ""] {
            assert!(!served.allows(uri), "{uri}");
        }
    }

    #[test]
    fn a_part_of_the_web_view_is_cut_out_in_whole_pixels() {
        let whole = (100.3, 50., 400., 225.);
        assert_eq!(cut(whole, whole, 1.5), None);
        // Something over all of it leaves nothing; of something partly out of
        // sight only the rest is cut, with its corners where they are.
        let over = |at, seen, radius| Over { at, seen, radius };
        assert_eq!(
            hole(whole, &over(whole, whole, 4.), 1.5),
            Hole {
                at: [0, 0, 600, 338],
                seen: [0, 0, 600, 338],
                corner: 12
            }
        );
        let (at, seen) = ((110.3, 60., 50., 40.), (110.3, 80., 50., 20.));
        assert_eq!(
            hole(whole, &over(at, seen, 0.), 1.),
            Hole {
                at: [10, 10, 60, 50],
                seen: [10, 30, 60, 50],
                corner: 0
            }
        );
        // Its top 100 are scrolled out: from there to its end, to the pixel
        // the window itself ends at.
        let part = (100.3, 150., 400., 125.);
        assert_eq!(cut(whole, part, 1.), Some([0, 100, 400, 225]));
        assert_eq!(cut(whole, part, 1.5), Some([0, 150, 600, 338]));
        // Something drawn over it may reach past it.
        assert_eq!(
            cut(whole, (90.3, 260., 50., 40.), 1.),
            Some([-10, 210, 40, 250])
        );
    }

    #[test]
    fn players_in_a_message_have_the_size_they_are_made_for() {
        for provider in ["youtube", "twitch", "kick"] {
            let (w, h) = inline_size(provider, "x");
            let least = least_size(provider);
            assert!(w >= least.0 && h >= least.1, "{provider}");
            assert!((w / h - 16. / 9.).abs() < 0.01, "{provider}");
            assert_eq!(window_size(provider, "x"), WINDOW);
        }
        assert_eq!(inline_size("spotify", "episode/a").1, 152.);
        assert_eq!(inline_size("spotify", "playlist/a").1, 352.);
        assert_eq!(window_size("soundcloud", "a/b"), (480, 166));
    }
}
