//! Native desktop tray commands and the notification preference shown in its menu.
use futures_channel::oneshot;
use gpui::{App, BackgroundExecutor, Global};
use invid_shell::state::TrayVoice;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
};

#[cfg(any(target_os = "linux", windows))]
#[path = "tray/activity.rs"]
mod activity;
#[cfg(any(target_os = "linux", windows))]
use activity::Activity;

#[cfg(any(target_os = "linux", windows))]
#[cfg_attr(target_os = "linux", path = "tray/linux.rs")]
#[cfg_attr(windows, path = "tray/windows.rs")]
mod platform;

#[cfg(target_os = "linux")]
#[path = "tray/launcher.rs"]
mod launcher;

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub(super) struct Tray;

    impl Tray {
        pub async fn start(
            _: Arc<AtomicBool>,
            _: Arc<AtomicBool>,
            _: Shown,
            _: bool,
        ) -> Option<Self> {
            None
        }

        pub fn refresh(&mut self, _: bool, _: &BackgroundExecutor) {}

        pub fn next_action(&self) -> Option<Action> {
            None
        }
    }
}

#[cfg(any(target_os = "linux", windows))]
const TITLE: &str = "Invid Desktop";
// 1.0.0's tray menu (TrayMenu.tsx); Windows draws it itself
// (screens::tray_menu), Linux hands the same items to the desktop.
#[cfg(target_os = "linux")]
const BRAND: &str = concat!("Invid Desktop v", env!("CARGO_PKG_VERSION"));
#[cfg(target_os = "linux")]
const OPEN: &str = "Open Invid Desktop";
#[cfg(target_os = "linux")]
const MUTE: &str = "Mute notifications";
#[cfg(target_os = "linux")]
const AUTOSTART: &str = "Open when I sign in";
#[cfg(target_os = "linux")]
const UPDATES: &str = "Check for updates…";
#[cfg(target_os = "linux")]
const QUIT: &str = "Quit Invid Desktop";

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub enum Action {
    Open,
    ToggleNotifications,
    ToggleAutostart,
    CheckUpdates,
    Quit,
    /// Windows: the icon was right-clicked at this point (physical pixels);
    /// show the menu window there.
    #[cfg_attr(not(windows), allow(dead_code))]
    Menu(f64, f64),
}

struct NotificationsMuted(Arc<AtomicBool>);
impl Global for NotificationsMuted {}

pub fn notifications_muted(cx: &App) -> bool {
    cx.try_global::<NotificationsMuted>()
        .is_some_and(|muted| muted.0.load(Ordering::Relaxed))
}

pub fn set_notifications_muted(cx: &App, muted: bool) {
    if let Some(state) = cx.try_global::<NotificationsMuted>() {
        state.0.store(muted, Ordering::Relaxed);
    }
}

/// What the tray shows, set from the UI thread and read by the tray on its
/// next refresh (and on Linux by the desktop when it asks).
#[derive(Clone, Default)]
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub struct Shown {
    unread: Arc<AtomicU64>,
    voice: Arc<AtomicU8>,
}

impl Shown {
    #[cfg(any(target_os = "linux", windows))]
    fn activity(&self) -> Activity {
        Activity {
            count: self.unread.load(Ordering::Relaxed),
            voice: TrayVoice::from_u8(self.voice.load(Ordering::Relaxed)),
        }
    }
}

impl Global for Shown {}

pub fn set_unread(cx: &mut App, count: u64) {
    let shown = cx.default_global::<Shown>();
    shown.unread.store(count, Ordering::Relaxed);
}

/// The voice state for the icon. Only a store: the tray picks it up on its
/// next refresh, so speaking never waits on the tray.
pub fn set_voice(cx: &mut App, voice: TrayVoice) {
    let shown = cx.default_global::<Shown>();
    shown.voice.store(voice as u8, Ordering::Relaxed);
}

#[cfg(any(target_os = "linux", windows))]
fn unread_description(count: u64) -> String {
    match count {
        0 => String::new(),
        1 => "1 unread message".into(),
        n => format!("{n} unread messages"),
    }
}

pub struct Tray {
    online: Arc<AtomicBool>,
    available: Rc<Cell<bool>>,
    muted: Arc<AtomicBool>,
    shown: Shown,
    #[cfg(target_os = "linux")]
    launcher: Option<launcher::LauncherBadge>,
    starting: Option<oneshot::Receiver<Option<platform::Tray>>>,
    platform: Option<platform::Tray>,
}

impl Tray {
    /// `updates`: the menu offers Check for updates.
    pub fn start(cx: &mut App, initially_muted: bool, installed: bool, updates: bool) -> Self {
        let muted = Arc::new(AtomicBool::new(initially_muted));
        // Kept if the session set it before the tray started.
        let shown = cx.default_global::<Shown>().clone();
        let online = Arc::new(AtomicBool::new(false));
        cx.set_global(NotificationsMuted(muted.clone()));
        #[cfg(target_os = "linux")]
        let launcher = installed.then(|| {
            launcher::LauncherBadge::start(cx.background_executor(), shown.unread.clone())
        });
        #[cfg(not(target_os = "linux"))]
        let _ = installed;
        let (sender, receiver) = oneshot::channel();
        let online_for_service = online.clone();
        let muted_for_service = muted.clone();
        let shown_for_service = shown.clone();
        // Windows creates its native window on the UI thread. On Linux the
        // D-Bus initialization yields while the desktop shell responds.
        cx.spawn(async move |_| {
            let tray = platform::Tray::start(
                online_for_service,
                muted_for_service,
                shown_for_service,
                updates,
            )
            .await;
            let _ = sender.send(tray);
        })
        .detach();
        Self {
            online,
            available: Rc::new(Cell::new(false)),
            muted,
            shown,
            #[cfg(target_os = "linux")]
            launcher,
            starting: Some(receiver),
            platform: None,
        }
    }

    /// Unread messages, for the taskbar badge.
    #[cfg(windows)]
    pub fn unread(&self) -> u64 {
        self.shown.unread.load(Ordering::Relaxed)
    }

    #[cfg(windows)]
    pub fn overlay_description(&self) -> String {
        unread_description(self.shown.unread.load(Ordering::Relaxed))
    }

    pub fn availability(&self) -> Rc<Cell<bool>> {
        self.available.clone()
    }

    pub fn refresh(&mut self, executor: &BackgroundExecutor) {
        #[cfg(target_os = "linux")]
        if let Some(launcher) = &mut self.launcher {
            launcher.refresh(self.shown.unread.load(Ordering::Relaxed));
        }
        if let Some(starting) = &mut self.starting {
            match starting.try_recv() {
                Ok(Some(platform)) => {
                    self.platform = platform;
                    self.starting = None;
                }
                Ok(None) => {}
                Err(_) => self.starting = None,
            }
        }
        if let Some(tray) = &mut self.platform {
            tray.refresh(self.muted.load(Ordering::Relaxed), executor);
        }
        self.available
            .set(self.platform.is_some() && self.online.load(Ordering::Relaxed));
    }

    pub fn next_action(&self) -> Option<Action> {
        self.platform.as_ref()?.next_action()
    }
}
