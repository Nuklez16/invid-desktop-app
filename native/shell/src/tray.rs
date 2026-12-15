//! Native desktop tray commands and the notification preference shown in its menu.
use futures_channel::oneshot;
use gpui::{App, BackgroundExecutor, Global};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[cfg(any(target_os = "linux", windows))]
#[cfg_attr(target_os = "linux", path = "tray/linux.rs")]
#[cfg_attr(windows, path = "tray/windows.rs")]
mod platform;

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    use super::*;

    pub(super) struct Tray;

    impl Tray {
        pub async fn start(_: Arc<AtomicBool>, _: Arc<AtomicBool>) -> Option<Self> {
            None
        }

        pub fn refresh(&mut self, _: bool, _: &BackgroundExecutor) {}

        pub fn next_action(&self) -> Option<Action> {
            None
        }
    }
}

#[cfg(any(target_os = "linux", windows))]
const ICON: &[u8; 32 * 32 * 4] = include_bytes!("../../../src-tauri/icons/tray.rgba");
#[cfg(any(target_os = "linux", windows))]
const TITLE: &str = "Invid";
#[cfg(any(target_os = "linux", windows))]
const OPEN: &str = "Open Invid";
#[cfg(any(target_os = "linux", windows))]
const MUTE: &str = "Mute notifications";
#[cfg(any(target_os = "linux", windows))]
const QUIT: &str = "Quit";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]
pub enum Action {
    Open,
    ToggleNotifications,
    Quit,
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

pub struct Tray {
    online: Arc<AtomicBool>,
    available: Rc<Cell<bool>>,
    muted: Arc<AtomicBool>,
    starting: Option<oneshot::Receiver<Option<platform::Tray>>>,
    platform: Option<platform::Tray>,
}

impl Tray {
    pub fn start(cx: &mut App, initially_muted: bool) -> Self {
        let muted = Arc::new(AtomicBool::new(initially_muted));
        let online = Arc::new(AtomicBool::new(false));
        cx.set_global(NotificationsMuted(muted.clone()));
        let (sender, receiver) = oneshot::channel();
        let online_for_service = online.clone();
        let muted_for_service = muted.clone();
        // Windows creates its native window on the UI thread. On Linux the
        // D-Bus initialization yields while the desktop shell responds.
        cx.spawn(async move |_| {
            let tray = platform::Tray::start(online_for_service, muted_for_service).await;
            let _ = sender.send(tray);
        })
        .detach();
        Self {
            online,
            available: Rc::new(Cell::new(false)),
            muted,
            starting: Some(receiver),
            platform: None,
        }
    }

    pub fn availability(&self) -> Rc<Cell<bool>> {
        self.available.clone()
    }

    pub fn refresh(&mut self, executor: &BackgroundExecutor) {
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
