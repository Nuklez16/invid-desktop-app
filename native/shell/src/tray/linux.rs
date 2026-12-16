use super::{AUTOSTART, Action, Activity, BRAND, MUTE, OPEN, QUIT, Shown, TITLE, UPDATES};
use gpui::BackgroundExecutor;
use ksni::{
    Icon, ToolTip, TrayMethods,
    menu::{CheckmarkItem, MenuItem, StandardItem},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, SyncSender, sync_channel},
};

struct StatusItem {
    actions: SyncSender<Action>,
    online: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    shown: Shown,
    updates: bool,
}

impl ksni::Tray for StatusItem {
    fn id(&self) -> String {
        crate::integration::APP_ID.into()
    }

    fn title(&self) -> String {
        TITLE.into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let mut data = self.shown.activity().pixels().to_vec();
        for pixel in data.as_chunks_mut::<4>().0 {
            pixel.rotate_right(1); // StatusNotifierItem uses network-order ARGB.
        }
        vec![Icon {
            width: 32,
            height: 32,
            data,
        }]
    }

    fn tool_tip(&self) -> ToolTip {
        // 1.0.0's one line, "Invid Desktop — Speaking — 2 unread messages".
        ToolTip {
            title: self.shown.activity().tooltip(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.actions.try_send(Action::Open);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let command = |label: &str, action| {
            StandardItem {
                label: label.into(),
                activate: Box::new(move |item: &mut Self| {
                    let _ = item.actions.try_send(action);
                }),
                ..Default::default()
            }
            .into()
        };
        let check = |label: &str, checked: bool, icon: &str, action| {
            CheckmarkItem {
                label: label.into(),
                checked,
                icon_name: icon.into(),
                activate: Box::new(move |item: &mut Self| {
                    let _ = item.actions.try_send(action);
                }),
                ..Default::default()
            }
            .into()
        };
        let muted = self.muted.load(Ordering::Relaxed);
        let mut menu = vec![
            StandardItem {
                label: BRAND.into(),
                icon_name: crate::integration::APP_ID.into(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            command(OPEN, Action::Open),
            MenuItem::Separator,
            check(
                MUTE,
                muted,
                if muted {
                    "notifications-disabled"
                } else {
                    "notifications"
                },
                Action::ToggleNotifications,
            ),
        ];
        // Read each time the menu opens, as 1.0.0's menu did.
        if crate::integration::autostart_available()
            && let Ok(on) = crate::integration::autostart_enabled()
        {
            menu.push(check(AUTOSTART, on, "system-run", Action::ToggleAutostart));
        }
        if self.updates {
            menu.push(command(UPDATES, Action::CheckUpdates));
        }
        menu.push(MenuItem::Separator);
        menu.push(command(QUIT, Action::Quit));
        menu
    }

    fn watcher_online(&self) {
        self.online.store(true, Ordering::Relaxed);
    }

    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        self.online.store(false, Ordering::Relaxed);
        true
    }
}

pub(super) struct Tray {
    handle: ksni::Handle<StatusItem>,
    actions: Receiver<Action>,
    online: Arc<AtomicBool>,
    shown: Shown,
    displayed_muted: bool,
    displayed: Activity,
}

impl Tray {
    pub async fn start(
        online: Arc<AtomicBool>,
        muted: Arc<AtomicBool>,
        shown: Shown,
        updates: bool,
    ) -> Option<Self> {
        let (sender, actions) = sync_channel(16);
        let displayed_muted = muted.load(Ordering::Relaxed);
        let displayed = shown.activity();
        let item = StatusItem {
            actions: sender,
            online: online.clone(),
            muted,
            shown: shown.clone(),
            updates,
        };
        // The session watcher can appear after the app's sign-in entry runs.
        // ksni reports watcher loss and reappearance to the item.
        online.store(true, Ordering::Relaxed);
        match item.assume_sni_available(true).spawn().await {
            Ok(handle) => Some(Self {
                handle,
                actions,
                online,
                shown,
                displayed_muted,
                displayed,
            }),
            Err(_) => {
                online.store(false, Ordering::Relaxed);
                None
            }
        }
    }

    /// From the 250 ms refresh. The update runs off the UI thread; ksni
    /// reads the item again and signals only what changed, so the picture
    /// is sent again only when it is a new one.
    pub fn refresh(&mut self, muted: bool, executor: &BackgroundExecutor) {
        let next = self.shown.activity();
        if self.handle.is_closed() {
            self.online.store(false, Ordering::Relaxed);
        } else if self.displayed_muted != muted || self.displayed != next {
            self.displayed_muted = muted;
            self.displayed = next;
            let handle = self.handle.clone();
            executor
                .spawn(async move { handle.update(|_| {}).await })
                .detach();
        }
    }

    pub fn next_action(&self) -> Option<Action> {
        self.actions.try_recv().ok()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        drop(self.handle.shutdown());
    }
}
