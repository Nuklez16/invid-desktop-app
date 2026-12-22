//! System-wide hotkeys on Wayland through the desktop's GlobalShortcuts
//! portal, as 1.0.0 bound them: X11 grabs never fire while a Wayland app has
//! the focus. Every bound combination is offered with its trigger
//! suggested; the desktop may ask the person to confirm or change each one.
//! Press and release come back, so push to talk can be held.

/// Whether this is a Wayland session, where X11 key grabs do not reach.
pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|display| !display.is_empty())
}

/// What the desktop answered.
pub enum Bound {
    /// Bound: the combination and what the desktop says triggers it.
    Keys(Vec<(String, String)>),
    /// No portal, or it refused: keys work while Invid has the focus.
    Unavailable,
}

/// Binds `shortcuts` (combination, what it does), then calls `fired` with
/// each press and release until `stopped` ends or is dropped. `bound` hears
/// the desktop's answer first.
pub async fn run(
    shortcuts: Vec<(String, String)>,
    stopped: futures_channel::oneshot::Receiver<()>,
    bound: impl FnOnce(Bound),
    mut fired: impl FnMut(String, bool) -> bool,
) {
    use ashpd::desktop::{
        CreateSessionOptions,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
    };
    use futures_util::{FutureExt, StreamExt, select_biased};
    // The connection registered under the app's ID: GPUI's own has made
    // requests already, so the portal won't register it.
    let proxy = match invid_core::share::portal_connection().await {
        Some(connection) => GlobalShortcuts::with_connection(connection).await,
        None => GlobalShortcuts::new().await,
    };
    let Ok(proxy) = proxy else {
        return bound(Bound::Unavailable);
    };
    let Ok(session) = proxy.create_session(CreateSessionOptions::default()).await else {
        return bound(Bound::Unavailable);
    };
    let listen = async {
        let (Ok(down), Ok(up), Ok(closed)) = (
            proxy.receive_activated().await,
            proxy.receive_deactivated().await,
            session.receive_closed().await,
        ) else {
            bound(Bound::Unavailable);
            return;
        };
        let triggers: Vec<Option<String>> = shortcuts.iter().map(|(k, _)| trigger(k)).collect();
        let offered: Vec<NewShortcut> = shortcuts
            .iter()
            .zip(&triggers)
            .map(|((keys, label), t)| {
                NewShortcut::new(keys.as_str(), label.as_str()).preferred_trigger(t.as_deref())
            })
            .collect();
        let response = match proxy
            .bind_shortcuts(&session, &offered, None, BindShortcutsOptions::default())
            .await
        {
            Ok(request) => request.response(),
            Err(e) => Err(e),
        };
        let Ok(response) = response else {
            bound(Bound::Unavailable);
            return;
        };
        bound(Bound::Keys(
            response
                .shortcuts()
                .iter()
                .map(|s| (s.id().to_owned(), s.trigger_description().to_owned()))
                .collect(),
        ));
        let path = serde_json::to_value(&session).unwrap_or_default();
        let presses = down.map(|e| {
            (
                e.shortcut_id().to_owned(),
                e.session_handle().to_string(),
                true,
            )
        });
        let releases = up.map(|e| {
            (
                e.shortcut_id().to_owned(),
                e.session_handle().to_string(),
                false,
            )
        });
        let mut events = futures_util::stream::select(presses, releases);
        let mut closed = closed;
        loop {
            select_biased! {
                _ = closed.next().fuse() => break,
                event = events.next().fuse() => {
                    let Some((keys, handle, pressed)) = event else { break };
                    // Another session's signals are not ours.
                    if path != handle && path != serde_json::Value::Null {
                        continue;
                    }
                    if !fired(keys, pressed) {
                        break;
                    }
                }
            }
        }
    };
    select_biased! {
        _ = stopped.fuse() => {},
        _ = listen.fuse() => {},
    }
    let _ = session.close().await;
}

/// "Control+Shift+KeyM" in the shortcuts specification's form, "CTRL+SHIFT+m":
/// modifiers, then the key's XKB name. None for a key it has no name for;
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
    if code.len() <= 3
        && code.starts_with('F')
        && code[1..].parse::<u8>().is_ok_and(|n| (1..=24).contains(&n))
    {
        return Some(code.into());
    }
    if let Some(digit) = code
        .strip_prefix("Numpad")
        .filter(|d| d.len() == 1 && d.as_bytes()[0].is_ascii_digit())
    {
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
        assert_eq!(
            trigger("Control+Shift+KeyM").as_deref(),
            Some("CTRL+SHIFT+m")
        );
        assert_eq!(trigger("Alt+Digit1").as_deref(), Some("ALT+1"));
        assert_eq!(trigger("Super+F13").as_deref(), Some("LOGO+F13"));
        assert_eq!(trigger("Backquote").as_deref(), Some("grave"));
        assert_eq!(trigger("Control+Numpad5").as_deref(), Some("CTRL+KP_5"));
        assert_eq!(trigger("Control+MediaPlay"), None);
    }
}
