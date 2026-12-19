//! System-wide hotkeys on Wayland, through the desktop's GlobalShortcuts
//! portal (KDE Plasma 5.27+, GNOME 48+, Hyprland). The global-shortcut plugin
//! only grabs keys from X11: in a Wayland session that grab succeeds through
//! XWayland but never fires while a Wayland app has the focus, so there the
//! frontend binds through this instead (services/voice/hotkeys.ts).
//!
//! Each combination is offered to the desktop with its trigger suggested; the
//! desktop may ask the person to confirm or change it. Press and release come
//! back as `portal-shortcut` events, so push-to-talk can be held.
use ashpd::desktop::{
    CreateSessionOptions, Session,
    global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
};
use futures_util::StreamExt;
use serde::Serialize;
use std::sync::Mutex;
use tauri::{Emitter, WebviewWindow};
use tokio::sync::oneshot;

/// The running binding; dropping its sender ends it and closes the session.
#[derive(Default)]
pub struct PortalShortcuts(Mutex<Option<oneshot::Sender<()>>>);

#[derive(Serialize, Clone)]
pub struct Bound {
    /// The combination as the app writes it ("Control+Shift+KeyM").
    keys: String,
    /// What the desktop says triggers it, which the person may have changed.
    trigger: String,
}

#[derive(Serialize, Clone)]
struct Fired {
    keys: String,
    down: bool,
}

/// Whether this is a Wayland session, where X11 key grabs don't reach.
fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
}

/// Binds `shortcuts` (combination, what it does), replacing any binding.
/// `None` outside Wayland: the plugin's X11 grab works there. An error when
/// the desktop has no GlobalShortcuts portal; then keys work while the window
/// has the focus.
#[tauri::command]
pub async fn shortcuts_portal_bind(
    window: WebviewWindow,
    state: tauri::State<'_, PortalShortcuts>,
    shortcuts: Vec<(String, String)>,
) -> Result<Option<Vec<Bound>>, String> {
    if window.label() != "main" {
        return Err("Only the main window binds hotkeys".into());
    }
    if !wayland() {
        return Ok(None);
    }
    release(&state);
    let unsupported = |error: ashpd::Error| format!("This desktop has no system-wide hotkeys for apps ({error}).");
    crate::portal::register_app().await;
    let proxy = GlobalShortcuts::new().await.map_err(unsupported)?;
    let session = proxy.create_session(CreateSessionOptions::default()).await.map_err(unsupported)?;
    let offered: Vec<NewShortcut> = shortcuts
        .iter()
        .map(|(keys, label)| NewShortcut::new(keys.as_str(), label.as_str()).preferred_trigger(trigger(keys).as_deref()))
        .collect();
    let response = proxy
        .bind_shortcuts(&session, &offered, None, BindShortcutsOptions::default())
        .await
        .map_err(unsupported)?
        .response()
        .map_err(|error| format!("The hotkeys weren't set up ({error})."))?;
    let bound: Vec<Bound> = response
        .shortcuts()
        .iter()
        .map(|shortcut| Bound { keys: shortcut.id().to_owned(), trigger: shortcut.trigger_description().to_owned() })
        .collect();
    let (stop, stopped) = oneshot::channel();
    *state.0.lock().map_err(|_| "Hotkeys unavailable")? = Some(stop);
    tauri::async_runtime::spawn(listen(proxy, session, window, stopped));
    Ok(Some(bound))
}

/// Lets go of the portal's hotkeys.
#[tauri::command]
pub fn shortcuts_portal_release(state: tauri::State<'_, PortalShortcuts>) {
    release(&state);
}

fn release(state: &PortalShortcuts) {
    if let Ok(mut running) = state.0.lock() {
        running.take();
    }
}

async fn listen(
    proxy: GlobalShortcuts,
    session: Session<GlobalShortcuts>,
    window: WebviewWindow,
    mut stopped: oneshot::Receiver<()>,
) {
    let (Ok(activated), Ok(deactivated)) = (proxy.receive_activated().await, proxy.receive_deactivated().await) else {
        let _ = session.close().await;
        return;
    };
    // Only one binding is live at a time, and a session being replaced is
    // closed at once; the frontend ignores ids it didn't bind and repeated
    // presses, so the signals need no filtering by session.
    let presses = activated.map(|event| (event.shortcut_id().to_owned(), true));
    let releases = deactivated.map(|event| (event.shortcut_id().to_owned(), false));
    let mut events = futures_util::stream::select(presses, releases);
    loop {
        tokio::select! {
            _ = &mut stopped => break,
            event = events.next() => {
                let Some((keys, down)) = event else { break };
                let _ = window.emit("portal-shortcut", Fired { keys, down });
            }
        }
    }
    let _ = session.close().await;
}

/// "Control+Shift+KeyM" in the shortcuts specification's form, "CTRL+SHIFT+m":
/// modifiers, then the key's XKB name. `None` for a key it has no name for;
/// the desktop then asks the person for a trigger.
pub fn trigger(keys: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for part in keys.split('+') {
        let named = match part {
            "Control" => "CTRL".into(),
            "Alt" => "ALT".into(),
            "Shift" => "SHIFT".into(),
            "Super" => "LOGO".into(),
            code => key_name(code)?,
        };
        parts.push(named);
    }
    Some(parts.join("+"))
}

fn key_name(code: &str) -> Option<String> {
    if let Some(letter) = code.strip_prefix("Key").filter(|l| l.len() == 1) {
        return Some(letter.to_ascii_lowercase());
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return Some(digit.into());
    }
    if code.len() <= 3 && code.starts_with('F') && code[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) {
        return Some(code.into());
    }
    if let Some(digit) = code.strip_prefix("Numpad").filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit()) {
        return Some(format!("KP_{digit}"));
    }
    let name = match code {
        "NumpadAdd" => "KP_Add",
        "NumpadSubtract" => "KP_Subtract",
        "NumpadMultiply" => "KP_Multiply",
        "NumpadDivide" => "KP_Divide",
        "NumpadDecimal" => "KP_Decimal",
        "NumpadEnter" => "KP_Enter",
        "Space" => "space",
        "Backquote" => "grave",
        "Minus" => "minus",
        "Equal" => "equal",
        "BracketLeft" => "bracketleft",
        "BracketRight" => "bracketright",
        "Backslash" => "backslash",
        "Semicolon" => "semicolon",
        "Quote" => "apostrophe",
        "Comma" => "comma",
        "Period" => "period",
        "Slash" => "slash",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "Insert" | "Delete" | "Home" | "End" | "Pause" | "Tab" | "Escape" => code,
        "ScrollLock" => "Scroll_Lock",
        "CapsLock" => "Caps_Lock",
        "NumLock" => "Num_Lock",
        "Enter" => "Return",
        "Backspace" => "BackSpace",
        _ => return None,
    };
    Some(name.into())
}

#[cfg(test)]
mod tests {
    use super::trigger;

    #[test]
    fn lock_key_triggers() {
        for (key, xkb) in [
            ("CapsLock", "Caps_Lock"),
            ("ScrollLock", "Scroll_Lock"),
            ("NumLock", "Num_Lock"),
        ] {
            assert_eq!(trigger(key).as_deref(), Some(xkb));
            assert_eq!(
                trigger(&format!("Control+Shift+{key}")),
                Some(format!("CTRL+SHIFT+{xkb}"))
            );
        }
    }

    #[test]
    fn combinations_in_the_specification_form() {
        assert_eq!(trigger("Control+Shift+KeyM").as_deref(), Some("CTRL+SHIFT+m"));
        assert_eq!(trigger("Alt+Digit1").as_deref(), Some("ALT+1"));
        assert_eq!(trigger("Super+F13").as_deref(), Some("LOGO+F13"));
        assert_eq!(trigger("Backquote").as_deref(), Some("grave"));
        assert_eq!(trigger("Control+Numpad5").as_deref(), Some("CTRL+KP_5"));
        assert_eq!(trigger("PageDown").as_deref(), Some("Page_Down"));
    }

    #[test]
    fn keys_without_a_name_leave_the_trigger_to_the_desktop() {
        assert_eq!(trigger("Control+IntlRo"), None);
        assert_eq!(trigger("F25"), None);
    }
}
