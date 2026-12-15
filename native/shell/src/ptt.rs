//! Own one global shortcut for the life of the selected binding.
use super::ServerList;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use gpui::{Context, Keystroke};
use invid_core::audio_profile::{Activation, AudioPrefs};

#[derive(Default)]
pub(super) struct Binding {
    key: String,
    focused: bool,
    down: bool,
    pub status: String,
    grab: Option<Grab>,
    #[cfg(target_os = "linux")]
    stop: Option<futures_channel::oneshot::Sender<()>>,
}
struct Grab {
    manager: GlobalHotKeyManager,
    key: HotKey,
    _task: gpui::Task<()>,
}
impl Drop for Grab {
    fn drop(&mut self) {
        let _ = self.manager.unregister(self.key);
    }
}

fn shortcut(k: &Keystroke) -> Option<String> {
    let key = k.key.as_str();
    let mut s = String::new();
    for (on, name) in [
        (k.modifiers.control, "Control+"),
        (k.modifiers.alt, "Alt+"),
        (k.modifiers.shift, "Shift+"),
        (k.modifiers.platform, "Super+"),
    ] {
        if on {
            s.push_str(name);
        }
    }
    if key
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
    {
        s.push_str(&key.to_ascii_uppercase());
    } else if key.len() == 1
        && key.as_bytes()[0].is_ascii_alphabetic()
        && (k.modifiers.control || k.modifiers.alt || k.modifiers.platform)
    {
        s.push_str("Key");
        s.push_str(&key.to_ascii_uppercase());
    } else {
        return None;
    }
    Some(s)
}

impl ServerList {
    fn hold(&mut self, down: Option<bool>) {
        if down == Some(true) && self.ptt.down {
            return;
        }
        if self.ptt.down != (down == Some(true)) && self.connected && !self.alerts.quiet {
            self.alerts.sounds.play(if down == Some(true) {
                "ptt_on"
            } else {
                "ptt_off"
            });
        }
        self.ptt.down = down == Some(true);
        if let Some(r) = &self.remote {
            r.push_to_talk(down);
        }
    }
    pub(super) fn focus_lost(&mut self) {
        if self.ptt.focused {
            self.hold(None);
        }
    }
    pub(super) fn key_released(&mut self) {
        // Releasing a modifier before the primary key must also close capture.
        if self.ptt.focused && self.ptt.down {
            self.hold(Some(false));
        }
    }
    pub(super) fn ptt_key(&mut self, event: &gpui::KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.recording {
            if event.is_held {
                return true;
            }
            let mut audio = self.settings.as_ref().unwrap().audio.clone();
            match event.keystroke.key.as_str() {
                "escape" => {}
                "backspace" => audio.ptt_key.clear(),
                _ => match shortcut(&event.keystroke) {
                    Some(key) => audio.ptt_key = key,
                    None => return true,
                },
            }
            self.recording = false;
            self.set_audio(audio, cx);
            return true;
        }
        if self.ptt.focused && shortcut(&event.keystroke).as_ref() == Some(&self.ptt.key) {
            if !event.is_held && !self.ptt.down {
                self.hold(Some(true));
            }
            return true;
        }
        false
    }
    pub(super) fn bind(&mut self, a: &AudioPrefs, cx: &mut Context<Self>) {
        let key = if a.activation == Activation::Ptt {
            a.ptt_key.clone()
        } else {
            String::new()
        };
        if self.ptt.key == key {
            return;
        }
        self.hold(None);
        self.ptt = Binding {
            key: key.clone(),
            ..Default::default()
        };
        if key.is_empty() {
            return;
        }
        let Ok(hotkey) = key.parse::<HotKey>() else {
            self.ptt.status = "Select a new shortcut".into();
            return;
        };
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
            let (stop, stopped) = futures_channel::oneshot::channel();
            self.ptt.stop = Some(stop);
            self.ptt.status = "Waiting for desktop permission…".into();
            cx.spawn(async move |this, cx| {
                let _ = portal(key.clone(), stopped, &this, cx).await;
                let _ = this.update(cx, |v, cx| {
                    if v.ptt.key == key && v.ptt.stop.as_ref().is_some_and(|s| s.is_canceled()) {
                        v.fallback();
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        let Ok(manager) = GlobalHotKeyManager::new() else {
            return self.fallback();
        };
        if manager.register(hotkey).is_err() {
            return self.fallback();
        }
        let events = GlobalHotKeyEvent::receiver();
        while events.try_recv().is_ok() {}
        let timer = cx.background_executor().clone();
        let task = cx.spawn(async move |this, cx| {
            loop {
                timer.timer(std::time::Duration::from_millis(10)).await;
                while let Ok(e) = events.try_recv() {
                    if e.id() == hotkey.id()
                        && this
                            .update(cx, |v, _| v.hold(Some(e.state() == HotKeyState::Pressed)))
                            .is_err()
                    {
                        return;
                    }
                }
            }
        });
        self.ptt.grab = Some(Grab {
            manager,
            key: hotkey,
            _task: task,
        });
        self.ptt.status = "System-wide".into();
    }
    fn fallback(&mut self) {
        self.hold(None);
        self.ptt.focused = true;
        self.ptt.status = "Global shortcut unavailable · Invid must have focus".into();
    }
}

#[cfg(target_os = "linux")]
async fn portal(
    key: String,
    stopped: futures_channel::oneshot::Receiver<()>,
    this: &gpui::WeakEntity<ServerList>,
    cx: &mut gpui::AsyncApp,
) -> Result<(), ashpd::Error> {
    use ashpd::desktop::{
        CreateSessionOptions,
        global_shortcuts::{BindShortcutsOptions, GlobalShortcuts, NewShortcut},
    };
    use futures_util::{FutureExt, StreamExt, select_biased};
    if let Ok(id) = ashpd::AppID::try_from("au.invid.desktop") {
        let _ = ashpd::register_host_app(id).await;
    }
    let proxy = GlobalShortcuts::new().await?;
    let session = proxy
        .create_session(CreateSessionOptions::default())
        .await?;
    let listen = async {
        let mut closed = session.receive_closed().await?;
        let mut up = proxy.receive_deactivated().await?;
        let mut down = proxy.receive_activated().await?;
        let trigger = key
            .replace("Control+", "CTRL+")
            .replace("Shift+", "SHIFT+")
            .replace("Alt+", "ALT+")
            .replace("Super+", "LOGO+")
            .replace("Key", "");
        let offered = [NewShortcut::new("ptt", "Push to talk").preferred_trigger(trigger.as_str())];
        let response = proxy
            .bind_shortcuts(&session, &offered, None, BindShortcutsOptions::default())
            .await?
            .response()?;
        let Some(binding) = response.shortcuts().iter().find(|b| b.id() == "ptt") else {
            return Ok(());
        };
        let path = serde_json::to_value(&session).unwrap_or_default();
        let _ = this.update(cx, |v, cx| {
            v.ptt.status = format!("Desktop shortcut · {}", binding.trigger_description());
            cx.notify();
        });
        let mut stamp = None;
        loop {
            let (id, handle, time, pressed) = select_biased! {
                _=closed.next().fuse()=>break,
                event=up.next().fuse()=>{let Some(e)=event else{break};(e.shortcut_id().to_owned(),e.session_handle().to_string(),e.timestamp(),false)},
                event=down.next().fuse()=>{let Some(e)=event else{break};(e.shortcut_id().to_owned(),e.session_handle().to_string(),e.timestamp(),true)},
            };
            if id == "ptt"
                && path == handle
                && stamp.is_none_or(|last| time > last || (!pressed && time == last))
            {
                stamp = Some(time);
                let _ = this.update(cx, |v, _| v.hold(Some(pressed)));
            }
        }
        Ok(())
    };
    let result = select_biased! {_=stopped.fuse()=>Ok(()),r=listen.fuse()=>r};
    // Revoke capture before waiting for a potentially unresponsive desktop.
    let _ = this.update(cx, |v, _| {
        if v.ptt.key == key && v.ptt.stop.as_ref().is_some_and(|s| s.is_canceled()) {
            v.hold(None);
        }
    });
    let _ = session.close().await;
    result
}

#[test]
fn shortcuts_round_trip_without_grabbing_plain_letters() {
    for key in ["f8", "ctrl-shift-t", "alt-x"] {
        let name = shortcut(&Keystroke::parse(key).unwrap()).unwrap();
        assert!(name.parse::<HotKey>().is_ok());
    }
    assert!(shortcut(&Keystroke::parse("x").unwrap()).is_none());
}
