//! Native desktop tray commands and the notification preference shown in its menu.
use futures_channel::oneshot;
use gpui::{App, BackgroundExecutor, Global};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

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
            _: Arc<AtomicU64>,
            _: bool,
        ) -> Option<Self> {
            None
        }

        pub fn refresh(&mut self, _: bool, _: u64, _: &BackgroundExecutor) {}

        pub fn next_action(&self) -> Option<Action> {
            None
        }
    }
}

// The taskbar's picture, made by scripts/tray-icons.py.
#[cfg(any(target_os = "linux", windows))]
const ICON: &[u8; 32 * 32 * 4] = include_bytes!("../../../src-tauri/icons/tray-app.rgba");
#[cfg(any(target_os = "linux", windows))]
const UNREAD_ICON: &[u8; 32 * 32 * 4] =
    include_bytes!("../../../src-tauri/icons/tray-app-unread.rgba");
#[cfg(any(target_os = "linux", windows))]
const TITLE: &str = "Invid";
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

struct Unread(Arc<AtomicU64>);
impl Global for Unread {}

pub fn set_unread(cx: &App, count: u64) {
    if let Some(state) = cx.try_global::<Unread>() {
        state.0.store(count, Ordering::Relaxed);
    }
}

#[cfg(any(target_os = "linux", windows))]
fn icon_pixels(count: u64) -> &'static [u8; 32 * 32 * 4] {
    if count == 0 { ICON } else { UNREAD_ICON }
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
    unread: Arc<AtomicU64>,
    #[cfg(target_os = "linux")]
    launcher: Option<launcher::LauncherBadge>,
    starting: Option<oneshot::Receiver<Option<platform::Tray>>>,
    platform: Option<platform::Tray>,
}

impl Tray {
    /// `updates`: the menu offers Check for updates.
    pub fn start(cx: &mut App, initially_muted: bool, installed: bool, updates: bool) -> Self {
        let muted = Arc::new(AtomicBool::new(initially_muted));
        let unread = Arc::new(AtomicU64::new(0));
        let online = Arc::new(AtomicBool::new(false));
        cx.set_global(NotificationsMuted(muted.clone()));
        cx.set_global(Unread(unread.clone()));
        #[cfg(target_os = "linux")]
        let launcher = installed
            .then(|| launcher::LauncherBadge::start(cx.background_executor(), unread.clone()));
        #[cfg(not(target_os = "linux"))]
        let _ = installed;
        let (sender, receiver) = oneshot::channel();
        let online_for_service = online.clone();
        let muted_for_service = muted.clone();
        let unread_for_service = unread.clone();
        // Windows creates its native window on the UI thread. On Linux the
        // D-Bus initialization yields while the desktop shell responds.
        cx.spawn(async move |_| {
            let tray = platform::Tray::start(
                online_for_service,
                muted_for_service,
                unread_for_service,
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
            unread,
            #[cfg(target_os = "linux")]
            launcher,
            starting: Some(receiver),
            platform: None,
        }
    }

    #[cfg(windows)]
    pub fn overlay_description(&self) -> String {
        unread_description(self.unread.load(Ordering::Relaxed))
    }

    pub fn availability(&self) -> Rc<Cell<bool>> {
        self.available.clone()
    }

    pub fn refresh(&mut self, executor: &BackgroundExecutor) {
        let unread = self.unread.load(Ordering::Relaxed);
        #[cfg(target_os = "linux")]
        if let Some(launcher) = &mut self.launcher {
            launcher.refresh(unread);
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
            tray.refresh(self.muted.load(Ordering::Relaxed), unread, executor);
        }
        self.available
            .set(self.platform.is_some() && self.online.load(Ordering::Relaxed));
    }

    pub fn next_action(&self) -> Option<Action> {
        self.platform.as_ref()?.next_action()
    }
}
