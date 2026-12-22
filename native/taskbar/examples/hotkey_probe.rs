//! Checks the system-wide hotkey hooks on a real Windows desktop: it binds
//! a few combinations, presses keys and mouse buttons itself (injected
//! input passes through the hooks like real input), and says what it saw.
//! Prints one line per check and ends with "PASS" or "FAIL".
//!
//!   cargo run -p invid-taskbar --example hotkey_probe
//!
//! It presses Caps Lock, V, M, Shift, Alt, Ctrl and the side mouse button,
//! so run it with nothing important in front. It switches capitals on and
//! off on purpose, and puts them back as they were before it ends.

#[cfg(not(windows))]
fn main() {
    println!("Windows only");
}

#[cfg(windows)]
fn main() {
    use invid_taskbar::hotkeys::{Combo, Hook, Tracker, parse};
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYEVENTF_KEYUP, MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, SendInput, VIRTUAL_KEY,
    };

    const CAPS: u16 = 0x14;
    const SHIFT: u16 = 0x10;
    const CONTROL: u16 = 0x11;
    const ALT: u16 = 0x12;
    const V: u16 = 0x56;
    const M: u16 = 0x4D;
    const W: u16 = 0x57;

    fn key(vk: u16, down: bool) {
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    dwFlags: if down {
                        Default::default()
                    } else {
                        KEYEVENTF_KEYUP
                    },
                    ..Default::default()
                },
            },
        };
        // SAFETY: one well-formed INPUT.
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(60));
    }
    fn side_button(down: bool) {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    mouseData: 1,
                    dwFlags: if down {
                        MOUSEEVENTF_XDOWN
                    } else {
                        MOUSEEVENTF_XUP
                    },
                    ..Default::default()
                },
            },
        };
        // SAFETY: one well-formed INPUT.
        unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
        std::thread::sleep(Duration::from_millis(60));
    }
    /// Whether Caps Lock is on. A new thread starts from the keyboard's
    /// current state, so this never reads a stale one.
    fn caps_on() -> bool {
        std::thread::spawn(|| unsafe { GetKeyState(CAPS as i32) } & 1 == 1)
            .join()
            .unwrap()
    }
    fn seen_down(vk: u16) -> bool {
        // SAFETY: only reads the keyboard's state.
        unsafe { GetAsyncKeyState(vk as i32) < 0 }
    }

    let combo = |keys: &str, held: bool| {
        let (modifiers, key) = parse(keys).unwrap();
        Combo {
            modifiers,
            key,
            held,
        }
    };
    // 0: push to talk on Caps Lock. 1: push to mute on V. 2: a toggle on
    // Ctrl+Shift+M. 3: push to talk on the back side button.
    let combos = vec![
        combo("CapsLock", true),
        combo("KeyV", true),
        combo("Control+Shift+KeyM", false),
        combo("Mouse4", true),
    ];
    type Heard = mpsc::Receiver<(usize, bool)>;
    let start = |tracker: Tracker| -> Option<(Hook, Heard)> {
        let (send, events) = mpsc::channel();
        let hook = Hook::start(tracker, move |index, pressed| {
            let _ = send.send((index, pressed));
        })?;
        Some((hook, events))
    };
    let Some((hook, events)) = start(Tracker::new(combos)) else {
        println!("FAIL: Windows refused the hooks");
        return;
    };
    let heard = || -> Vec<(usize, bool)> { events.try_iter().collect() };
    let mut ok = true;
    let mut check = |name: &str, pass: bool, detail: String| {
        println!("{} {name}{}", if pass { "ok  " } else { "FAIL" }, detail);
        ok &= pass;
    };

    let caps_before = caps_on();

    key(CAPS, true);
    let e = heard();
    check(
        "Caps Lock starts push to talk",
        e == [(0, true)],
        format!(" {e:?}"),
    );
    check(
        "Caps Lock is kept from Windows while it talks",
        !seen_down(CAPS) && caps_on() == caps_before,
        String::new(),
    );
    for other in [W, SHIFT, ALT, CONTROL] {
        key(other, true);
        key(other, false);
    }
    key(CAPS, true); // auto-repeat
    let e = heard();
    check(
        "other keys and repeats don't interrupt the hold",
        e.is_empty(),
        format!(" {e:?}"),
    );
    key(CAPS, false);
    let e = heard();
    check(
        "letting go of Caps Lock stops it",
        e == [(0, false)],
        format!(" {e:?}"),
    );
    check(
        "capitals did not switch",
        caps_on() == caps_before,
        String::new(),
    );

    // Shift too: a player holding it to sprint still talks.
    for (name, modifier) in [("Alt", ALT), ("Ctrl", CONTROL), ("Shift", SHIFT)] {
        key(modifier, true);
        key(CAPS, true);
        let down = heard();
        key(CAPS, false);
        let up = heard();
        key(modifier, false);
        check(
            &format!("{name} held: Caps Lock still talks, and stops"),
            down == [(0, true)] && up == [(0, false)],
            format!(" {down:?} {up:?}"),
        );
    }
    check(
        "capitals still did not switch",
        caps_on() == caps_before,
        String::new(),
    );

    // Ctrl + Shift + Caps Lock is Windows': capitals switch, nothing talks.
    key(CONTROL, true);
    key(SHIFT, true);
    key(CAPS, true);
    let reached = seen_down(CAPS);
    key(CAPS, false);
    key(SHIFT, false);
    key(CONTROL, false);
    let e = heard();
    check(
        "Ctrl + Shift + Caps Lock switches capitals and doesn't talk",
        reached && caps_on() != caps_before && e.is_empty(),
        format!(" {e:?}"),
    );
    // Ctrl and Shift let go first, with repeats: still one switch, back
    // as before.
    key(CONTROL, true);
    key(SHIFT, true);
    key(CAPS, true);
    key(SHIFT, false);
    key(CONTROL, false);
    key(CAPS, true);
    key(CAPS, true);
    key(CAPS, false);
    let e = heard();
    check(
        "Ctrl + Shift let go before Caps Lock: one switch, back, no talking",
        caps_on() == caps_before && e.is_empty(),
        format!(" {e:?}"),
    );
    key(CAPS, true);
    let e = heard();
    key(CAPS, false);
    let up = heard();
    check(
        "Caps Lock alone talks again, without switching",
        e == [(0, true)] && up == [(0, false)] && caps_on() == caps_before,
        format!(" {e:?} {up:?}"),
    );

    key(V, true);
    let e = heard();
    check(
        "a letter key is heard and still reaches Windows",
        e == [(1, true)] && seen_down(V),
        format!(" {e:?}"),
    );
    key(V, false);
    let e = heard();
    check("and its release", e == [(1, false)], format!(" {e:?}"));

    key(CONTROL, true);
    key(M, true);
    key(M, false);
    let alone = heard();
    key(SHIFT, true);
    key(M, true);
    key(M, false);
    let both = heard();
    key(SHIFT, false);
    key(CONTROL, false);
    check(
        "a toggle needs exactly its modifiers",
        alone.is_empty() && both == [(2, true), (2, false)],
        format!(" {alone:?} {both:?}"),
    );

    side_button(true);
    let down = heard();
    side_button(false);
    let up = heard();
    check(
        "the side mouse button talks and stops",
        down == [(3, true)] && up == [(3, false)],
        format!(" {down:?} {up:?}"),
    );

    drop(hook);
    key(CAPS, true);
    key(CAPS, false);
    let switched = caps_on() != caps_before;
    let e = heard();
    check(
        "with the hooks gone, Caps Lock is Windows' again",
        switched && e.is_empty(),
        format!(" {e:?}"),
    );
    if switched {
        key(CAPS, true);
        key(CAPS, false);
    }

    // Ctrl + Shift + Caps Lock bound itself: no gesture passes, so it
    // talks without switching (the keep-the-lock switch is the way).
    let bound = vec![
        combo("Control+Shift+CapsLock", true),
        combo("CapsLock", true),
    ];
    if let Some((hook, events)) = start(Tracker::new(bound)) {
        let heard = || -> Vec<(usize, bool)> { events.try_iter().collect() };
        key(CONTROL, true);
        key(SHIFT, true);
        key(CAPS, true);
        let down = heard();
        key(CAPS, false);
        let up = heard();
        key(SHIFT, false);
        key(CONTROL, false);
        check(
            "bound Ctrl + Shift + Caps Lock talks without switching",
            down.contains(&(0, true)) && up.contains(&(0, false)) && caps_on() == caps_before,
            format!(" {down:?} {up:?}"),
        );
        key(SHIFT, true);
        key(CAPS, true);
        let down = heard();
        key(CAPS, false);
        let up = heard();
        key(SHIFT, false);
        check(
            "and Shift + Caps Lock talks too, without switching",
            down == [(1, true)] && up == [(1, false)] && caps_on() == caps_before,
            format!(" {down:?} {up:?}"),
        );
        drop(hook);
    } else {
        check("hooks for Ctrl + Shift + Caps Lock", false, String::new());
    }
    if caps_on() != caps_before {
        key(CAPS, true);
        key(CAPS, false);
    }

    // Kept: Caps Lock talks and switches capitals on every press.
    let kept = Tracker::new(vec![combo("CapsLock", true)]).keeping([CAPS]);
    if let Some((hook, events)) = start(kept) {
        let heard = || -> Vec<(usize, bool)> { events.try_iter().collect() };
        key(CAPS, true);
        let down = heard();
        let reached = seen_down(CAPS);
        key(CAPS, false);
        let up = heard();
        check(
            "kept: Caps Lock talks and switches capitals",
            down == [(0, true)] && up == [(0, false)] && reached && caps_on() != caps_before,
            format!(" {down:?} {up:?}"),
        );
        key(CAPS, true);
        key(CAPS, false);
        let e = heard();
        check(
            "kept: and again, back as before",
            e == [(0, true), (0, false)] && caps_on() == caps_before,
            format!(" {e:?}"),
        );
        drop(hook);
    } else {
        check("hooks that keep Caps Lock", false, String::new());
    }

    // Leave capitals as they were.
    if caps_on() != caps_before {
        key(CAPS, true);
        key(CAPS, false);
    }
    check(
        "capitals are as they were before the probe",
        caps_on() == caps_before,
        String::new(),
    );
    println!("{}", if ok { "PASS" } else { "FAIL" });
}
