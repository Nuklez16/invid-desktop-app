//! System-wide hotkeys on Windows, heard through low-level keyboard and
//! mouse hooks.
//!
//! `RegisterHotKey` takes a key from every other app, fires only when the
//! modifiers match exactly (so push to talk on Caps Lock is dead while Shift
//! or Alt is held in a game), can't bind mouse buttons, and lets Caps Lock
//! switch capitals. The hooks only listen: keys still reach the app in
//! front. The one exception is a lock key that sets off a hotkey, which is
//! kept from Windows so it doesn't switch its lock.
//!
//! The rules ([`Tracker`]) are plain code, tested on every platform; the
//! hooks ([`Hook`]) are Windows only.

pub const CONTROL: u8 = 1;
pub const ALT: u8 = 2;
pub const SHIFT: u8 = 4;
pub const SUPER: u8 = 8;

/// The middle button and the two side buttons, as Windows' virtual keys.
pub const MOUSE_MIDDLE: u16 = 0x04;
pub const MOUSE_BACK: u16 = 0x05;
pub const MOUSE_FORWARD: u16 = 0x06;

const CAPS_LOCK: u16 = 0x14;
const NUM_LOCK: u16 = 0x90;
const SCROLL_LOCK: u16 = 0x91;
const PAUSE: u16 = 0x13;
/// Ctrl+Pause arrives as Break.
const BREAK: u16 = 0x03;

/// One bound combination: its modifiers, its key (a Windows virtual key),
/// and whether its action lasts while the key is held (push to talk).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Combo {
    pub modifiers: u8,
    pub key: u16,
    pub held: bool,
}

impl Combo {
    pub fn mouse(&self) -> bool {
        mouse(self.key)
    }
}

fn mouse(key: u16) -> bool {
    matches!(key, MOUSE_MIDDLE | MOUSE_BACK | MOUSE_FORWARD)
}

fn lock(key: u16) -> bool {
    matches!(key, CAPS_LOCK | NUM_LOCK | SCROLL_LOCK)
}

/// A stored combination ("Control+Shift+KeyT", "CapsLock", "Alt+Mouse4") as
/// modifiers and a virtual key. `None` for one these hooks can't hear.
pub fn parse(keys: &str) -> Option<(u8, u16)> {
    let mut parts = keys.split('+').rev();
    let key = parts.next()?;
    let mut modifiers = 0;
    for part in parts {
        modifiers |= match part {
            "Control" => CONTROL,
            "Alt" => ALT,
            "Shift" => SHIFT,
            "Super" | "Meta" => SUPER,
            _ => return None,
        };
    }
    let number = |prefix: &str| key.strip_prefix(prefix)?.parse::<u16>().ok();
    let key = match key {
        "Space" => 0x20,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "End" => 0x23,
        "Home" => 0x24,
        "Insert" => 0x2D,
        "Delete" => 0x2E,
        "Pause" => PAUSE,
        "CapsLock" => CAPS_LOCK,
        "NumLock" => NUM_LOCK,
        "ScrollLock" => SCROLL_LOCK,
        "Mouse3" => MOUSE_MIDDLE,
        "Mouse4" => MOUSE_BACK,
        "Mouse5" => MOUSE_FORWARD,
        k if k.len() == 4 && k.starts_with("Key") && k.as_bytes()[3].is_ascii_uppercase() => {
            k.as_bytes()[3] as u16
        }
        k if k.len() == 6 && k.starts_with("Digit") && k.as_bytes()[5].is_ascii_digit() => {
            k.as_bytes()[5] as u16
        }
        _ => match number("F") {
            Some(n @ 1..=24) => 0x70 + n - 1,
            _ => return None,
        },
    };
    Some((modifiers, key))
}

/// What a key or button event did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// Combinations that started (`true`) or ended (`false`), by index.
    pub changes: Vec<(usize, bool)>,
    /// Keep the event from Windows and the app in front.
    pub swallow: bool,
}

/// Which bound combinations are down, from the keys as they come.
#[derive(Debug, Default)]
pub struct Tracker {
    combos: Vec<Combo>,
    down: Vec<bool>,
    /// Checks in a row that found a held key up (see [`Tracker::stale`]).
    strikes: Vec<u8>,
}

impl Tracker {
    pub fn new(combos: Vec<Combo>) -> Self {
        Self {
            down: vec![false; combos.len()],
            strikes: vec![0; combos.len()],
            combos,
        }
    }

    /// A key or mouse button went down or up while `modifiers` were held.
    ///
    /// - A held combination (push to talk) starts when its key goes down
    ///   with at least its own modifiers; others held as well don't matter,
    ///   so Shift or Alt held in a game doesn't block it. It lasts until
    ///   its key goes up, whatever else is pressed or let go meanwhile.
    /// - A pressed combination (toggle mute) needs exactly its modifiers,
    ///   so Ctrl+M doesn't also run on Ctrl+Shift+M.
    /// - Auto-repeat changes nothing.
    /// - A lock key is swallowed while it belongs to a combination that is
    ///   down, so it doesn't switch its lock. Nothing else is.
    pub fn key(&mut self, key: u16, pressed: bool, modifiers: u8) -> Seen {
        let key = if key == BREAK { PAUSE } else { key };
        let mut seen = Seen::default();
        for (index, combo) in self.combos.iter().enumerate() {
            if combo.key != key {
                continue;
            }
            let was = self.down[index];
            seen.swallow |= was && lock(key);
            if pressed && !was {
                let matches = if combo.held {
                    modifiers & combo.modifiers == combo.modifiers
                } else {
                    modifiers == combo.modifiers
                };
                if matches {
                    self.down[index] = true;
                    self.strikes[index] = 0;
                    seen.changes.push((index, true));
                    seen.swallow |= lock(key);
                }
            } else if !pressed && was {
                self.down[index] = false;
                seen.changes.push((index, false));
            }
        }
        seen
    }

    /// Lets go of combinations whose key is no longer down, by `is_down`:
    /// a release the hooks never saw (the lock screen or an administrator's
    /// window took the keyboard). A key must be found up twice running, so
    /// a check that lands between a press and Windows noting it lets go of
    /// nothing. Lock keys are left out: swallowed, Windows never notes them
    /// as down.
    pub fn stale(&mut self, is_down: impl Fn(u16) -> bool) -> Vec<(usize, bool)> {
        let mut changes = Vec::new();
        for (index, combo) in self.combos.iter().enumerate() {
            if !self.down[index] || lock(combo.key) || is_down(combo.key) {
                self.strikes[index] = 0;
                continue;
            }
            self.strikes[index] += 1;
            if self.strikes[index] >= 2 {
                self.down[index] = false;
                self.strikes[index] = 0;
                changes.push((index, false));
            }
        }
        changes
    }

    /// Whether any combination is down.
    pub fn any_down(&self) -> bool {
        self.down.iter().any(|d| *d)
    }
}

/// The hooks, on a thread of their own so a busy app never delays the
/// keyboard or the mouse. Dropping it removes them.
#[cfg(windows)]
pub struct Hook {
    thread: u32,
    join: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
struct State {
    tracker: Tracker,
    sink: Box<dyn Fn(usize, bool)>,
}

#[cfg(windows)]
thread_local! {
    static STATE: std::cell::RefCell<Option<State>> = const { std::cell::RefCell::new(None) };
}

#[cfg(windows)]
impl Hook {
    /// Start listening for `combos`. `sink` runs on the hook thread for
    /// each combination that starts or ends, with its index; it should
    /// only queue. `None` if Windows refused the hook.
    pub fn start(combos: Vec<Combo>, sink: impl Fn(usize, bool) + Send + 'static) -> Option<Self> {
        let (ready, started) = std::sync::mpsc::channel();
        let join = std::thread::Builder::new()
            .name("invid-hotkeys".into())
            .spawn(move || run(combos, Box::new(sink), ready))
            .ok()?;
        match started.recv() {
            Ok(Some(thread)) => Some(Self {
                thread,
                join: Some(join),
            }),
            _ => {
                let _ = join.join();
                None
            }
        }
    }
}

#[cfg(windows)]
impl Drop for Hook {
    fn drop(&mut self) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        // SAFETY: posts a message to this hook's own thread.
        unsafe {
            let _ = PostThreadMessageW(self.thread, WM_QUIT, WPARAM(0), LPARAM(0));
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

#[cfg(windows)]
fn run(
    combos: Vec<Combo>,
    sink: Box<dyn Fn(usize, bool)>,
    ready: std::sync::mpsc::Sender<Option<u32>>,
) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, KillTimer, MSG, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_TIMER,
    };
    let wants_mouse = combos.iter().any(Combo::mouse);
    let wants_keys = combos.iter().any(|c| !c.mouse());
    STATE.with(|state| {
        *state.borrow_mut() = Some(State {
            tracker: Tracker::new(combos),
            sink,
        })
    });
    // SAFETY: the hook procedures are called on this thread, from the
    // message loop below, and are removed before it returns.
    unsafe {
        let module = GetModuleHandleW(None).ok().map(|m| m.into());
        let keys = wants_keys
            .then(|| SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), module, 0).ok())
            .flatten();
        let buttons = wants_mouse
            .then(|| SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0).ok())
            .flatten();
        if (wants_keys && keys.is_none()) || (wants_mouse && buttons.is_none()) {
            for hook in [keys, buttons].into_iter().flatten() {
                let _ = UnhookWindowsHookEx(hook);
            }
            let _ = ready.send(None);
            return;
        }
        let _ = ready.send(Some(GetCurrentThreadId()));
        let timer = SetTimer(None, 0, 250, None);
        let mut message = MSG::default();
        // Ends on WM_QUIT (0) or an error (-1).
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if message.message == WM_TIMER {
                STATE.with(|state| {
                    let mut state = state.borrow_mut();
                    let Some(state) = state.as_mut() else { return };
                    if !state.tracker.any_down() {
                        return;
                    }
                    let changes = state.tracker.stale(|key| GetAsyncKeyState(key as i32) < 0);
                    for (index, pressed) in changes {
                        (state.sink)(index, pressed);
                    }
                });
            }
        }
        let _ = KillTimer(None, timer);
        for hook in [keys, buttons].into_iter().flatten() {
            let _ = UnhookWindowsHookEx(hook);
        }
    }
    STATE.with(|state| *state.borrow_mut() = None);
}

/// The modifiers held now. Inside a low-level hook the state is from just
/// before the event, which is right: the event's own key is never one.
#[cfg(windows)]
fn modifiers() -> u8 {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
    };
    // SAFETY: GetAsyncKeyState only reads the keyboard's state.
    let held = |key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| unsafe {
        GetAsyncKeyState(key.0 as i32) < 0
    };
    let mut modifiers = 0;
    for (on, bit) in [
        (held(VK_CONTROL), CONTROL),
        (held(VK_MENU), ALT),
        (held(VK_SHIFT), SHIFT),
        (held(VK_LWIN) || held(VK_RWIN), SUPER),
    ] {
        if on {
            modifiers |= bit;
        }
    }
    modifiers
}

/// Hands one event to the tracker and the sink. Whether to swallow it.
#[cfg(windows)]
fn heard(key: u16, pressed: bool) -> bool {
    STATE.with(|state| {
        // Never re-entered: the sink only queues.
        let Ok(mut state) = state.try_borrow_mut() else {
            return false;
        };
        let Some(state) = state.as_mut() else {
            return false;
        };
        let seen = state.tracker.key(key, pressed, modifiers());
        for (index, pressed) in seen.changes {
            (state.sink)(index, pressed);
        }
        seen.swallow
    })
}

#[cfg(windows)]
unsafe extern "system" fn key_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
        WM_SYSKEYUP,
    };
    if code == HC_ACTION as i32 {
        let message = wparam.0 as u32;
        let pressed = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
        if pressed || matches!(message, WM_KEYUP | WM_SYSKEYUP) {
            // SAFETY: for HC_ACTION, lparam points at this event's
            // KBDLLHOOKSTRUCT for the length of the call.
            let key = unsafe { (*(lparam.0 as *const KBDLLHOOKSTRUCT)).vkCode } as u16;
            if heard(key, pressed) {
                return windows::Win32::Foundation::LRESULT(1);
            }
        }
    }
    // SAFETY: the arguments are this event's own.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(windows)]
unsafe extern "system" fn mouse_proc(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, HC_ACTION, MSLLHOOKSTRUCT, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_XBUTTONDOWN,
        WM_XBUTTONUP,
    };
    if code == HC_ACTION as i32 {
        let message = wparam.0 as u32;
        let pressed = matches!(message, WM_MBUTTONDOWN | WM_XBUTTONDOWN);
        let key = match message {
            WM_MBUTTONDOWN | WM_MBUTTONUP => Some(MOUSE_MIDDLE),
            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                // SAFETY: for HC_ACTION, lparam points at this event's
                // MSLLHOOKSTRUCT for the length of the call.
                let data = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).mouseData };
                // The high word says which side button: 1 or 2.
                match (data >> 16) as u16 {
                    1 => Some(MOUSE_BACK),
                    2 => Some(MOUSE_FORWARD),
                    _ => None,
                }
            }
            _ => None,
        };
        // Buttons are never swallowed.
        if let Some(key) = key {
            heard(key, pressed);
        }
    }
    // SAFETY: the arguments are this event's own.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(keys: &str, held: bool) -> Combo {
        let (modifiers, key) = parse(keys).unwrap();
        Combo {
            modifiers,
            key,
            held,
        }
    }

    #[test]
    fn stored_combinations_become_virtual_keys() {
        assert_eq!(parse("CapsLock"), Some((0, 0x14)));
        assert_eq!(parse("Control+Shift+KeyT"), Some((CONTROL | SHIFT, 0x54)));
        assert_eq!(parse("Alt+Digit5"), Some((ALT, 0x35)));
        assert_eq!(parse("F1"), Some((0, 0x70)));
        assert_eq!(parse("Super+F24"), Some((SUPER, 0x87)));
        assert_eq!(parse("Space"), Some((0, 0x20)));
        assert_eq!(parse("Alt+Mouse4"), Some((ALT, MOUSE_BACK)));
        assert_eq!(parse("Mouse5"), Some((0, MOUSE_FORWARD)));
        assert_eq!(parse("Mouse3"), Some((0, MOUSE_MIDDLE)));
        for unknown in [
            "",
            "F0",
            "F25",
            "Keyt",
            "KeyTT",
            "Hyper+KeyT",
            "Mouse1",
            "Tab",
        ] {
            assert_eq!(parse(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn push_to_talk_starts_whatever_else_is_held_and_ends_with_its_key() {
        let mut t = Tracker::new(vec![combo("CapsLock", true)]);
        // Alt, Shift and Ctrl held in a game don't block it.
        for modifiers in [0, ALT, SHIFT, CONTROL, ALT | SHIFT | CONTROL | SUPER] {
            assert_eq!(t.key(0x14, true, modifiers).changes, [(0, true)]);
            assert_eq!(t.key(0x14, false, modifiers).changes, [(0, false)]);
        }
        // Held: auto-repeat, other keys and modifiers coming and going
        // don't interrupt it.
        assert_eq!(t.key(0x14, true, 0).changes, [(0, true)]);
        assert!(t.key(0x14, true, 0).changes.is_empty());
        for other in [0x57, 0x41, 0x20, 0x10, 0x12] {
            assert_eq!(t.key(other, true, SHIFT), Seen::default());
            assert_eq!(t.key(other, false, 0), Seen::default());
        }
        assert!(t.any_down());
        assert_eq!(t.key(0x14, false, ALT).changes, [(0, false)]);
        assert!(!t.any_down());
    }

    #[test]
    fn a_held_combination_needs_its_own_modifiers_only_to_start() {
        let mut t = Tracker::new(vec![combo("Alt+CapsLock", true)]);
        assert!(t.key(0x14, true, 0).changes.is_empty());
        assert!(t.key(0x14, false, 0).changes.is_empty());
        assert!(t.key(0x14, true, SHIFT).changes.is_empty());
        assert!(t.key(0x14, false, SHIFT).changes.is_empty());
        assert_eq!(t.key(0x14, true, ALT | SHIFT).changes, [(0, true)]);
        // Alt let go first: still talking until the key itself goes up.
        assert!(t.key(0xA4, false, 0).changes.is_empty());
        assert_eq!(t.key(0x14, false, 0).changes, [(0, false)]);
    }

    #[test]
    fn a_pressed_combination_needs_exactly_its_modifiers() {
        let mut t = Tracker::new(vec![
            combo("Control+KeyM", false),
            combo("Control+Shift+KeyM", false),
        ]);
        assert_eq!(t.key(0x4D, true, CONTROL).changes, [(0, true)]);
        assert_eq!(t.key(0x4D, false, CONTROL).changes, [(0, false)]);
        assert_eq!(t.key(0x4D, true, CONTROL | SHIFT).changes, [(1, true)]);
        assert_eq!(t.key(0x4D, false, 0).changes, [(1, false)]);
        assert!(t.key(0x4D, true, 0).changes.is_empty());
        assert!(t.key(0x4D, true, CONTROL | ALT).changes.is_empty());
    }

    #[test]
    fn only_a_lock_key_that_sets_off_a_hotkey_is_swallowed() {
        let mut t = Tracker::new(vec![
            combo("CapsLock", true),
            combo("KeyV", true),
            combo("Control+NumLock", false),
            combo("Mouse4", true),
        ]);
        // Caps Lock as push to talk never switches capitals: its press,
        // its repeats and its release are all kept from Windows.
        assert!(t.key(0x14, true, 0).swallow);
        assert!(t.key(0x14, true, 0).swallow);
        assert!(t.key(0x14, false, 0).swallow);
        // A letter still reaches the app in front, so typing is untouched.
        let v = t.key(0x56, true, 0);
        assert_eq!((v.changes.as_slice(), v.swallow), (&[(1, true)][..], false));
        assert!(!t.key(0x56, false, 0).swallow);
        // Num Lock alone isn't bound, so it works as ever.
        assert_eq!(t.key(0x90, true, 0), Seen::default());
        assert_eq!(t.key(0x90, false, 0), Seen::default());
        assert!(t.key(0x90, true, CONTROL).swallow);
        assert!(t.key(0x90, false, CONTROL).swallow);
        // Mouse buttons are heard, never taken.
        let side = t.key(MOUSE_BACK, true, 0);
        assert_eq!(
            (side.changes.as_slice(), side.swallow),
            (&[(3, true)][..], false)
        );
        assert_eq!(t.key(MOUSE_BACK, false, 0).changes, [(3, false)]);
    }

    #[test]
    fn two_actions_on_one_key_both_run() {
        let mut t = Tracker::new(vec![combo("F8", true), combo("F8", false)]);
        assert_eq!(t.key(0x77, true, 0).changes, [(0, true), (1, true)]);
        assert_eq!(t.key(0x77, false, 0).changes, [(0, false), (1, false)]);
        // With Shift, only the held one.
        assert_eq!(t.key(0x77, true, SHIFT).changes, [(0, true)]);
    }

    #[test]
    fn ctrl_pause_is_pause() {
        let mut t = Tracker::new(vec![combo("Control+Pause", true)]);
        assert_eq!(t.key(BREAK, true, CONTROL).changes, [(0, true)]);
        assert_eq!(t.key(BREAK, false, CONTROL).changes, [(0, false)]);
    }

    #[test]
    fn a_release_that_was_never_seen_is_noticed_on_the_second_check() {
        let mut t = Tracker::new(vec![combo("KeyV", true), combo("CapsLock", true)]);
        t.key(0x56, true, 0);
        t.key(0x14, true, 0);
        // Still down: nothing.
        assert!(t.stale(|_| true).is_empty());
        // Up once could be a check that came before Windows noted the
        // press; up twice running is a missed release.
        assert!(t.stale(|_| false).is_empty());
        assert!(t.stale(|_| true).is_empty());
        assert!(t.stale(|_| false).is_empty());
        assert_eq!(t.stale(|_| false), [(0, false)]);
        // Caps Lock is swallowed, so Windows never shows it down: it is
        // left to its own release.
        assert!(t.stale(|_| false).is_empty());
        assert!(t.any_down());
        assert_eq!(t.key(0x14, false, 0).changes, [(1, false)]);
    }
}
