//! Checks the system-wide hotkey hooks on a real Windows desktop: it binds
//! a few combinations, presses keys and mouse buttons itself (injected
//! input passes through the hooks like real input), and says what it saw.
//! Prints one line per check and ends with "PASS" or "FAIL".
//!
//!   cargo run -p invid-taskbar --example hotkey_probe
//!
//! It presses Caps Lock, V, M, Shift, Alt, Ctrl and the side mouse button,
//! so run it with nothing important in front.

#[cfg(not(windows))]
fn main() {
    println!("Windows only");
}

#[cfg(windows)]
fn main() {
    use invid_taskbar::hotkeys::{Combo, Hook, parse};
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
    let (send, events) = mpsc::channel();
    let Some(hook) = Hook::start(combos, move |index, pressed| {
        let _ = send.send((index, pressed));
    }) else {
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

    for (name, modifier) in [("Alt", ALT), ("Shift", SHIFT), ("Ctrl", CONTROL)] {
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
    println!("{}", if ok { "PASS" } else { "FAIL" });
}
