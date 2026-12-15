use super::{Action, MUTE, OPEN, QUIT, TITLE, icon_pixels, unread_description};
use gpui::BackgroundExecutor;
use ksni::{
    Icon, ToolTip, TrayMethods,
    menu::{CheckmarkItem, MenuItem, StandardItem},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc::{Receiver, SyncSender, sync_channel},
};

struct StatusItem {
    actions: SyncSender<Action>,
    online: Arc<AtomicBool>,
    muted: Arc<AtomicBool>,
    unread: Arc<AtomicU64>,
}

impl ksni::Tray for StatusItem {
    fn id(&self) -> String {
        crate::integration::APP_ID.into()
    }

    fn title(&self) -> String {
        TITLE.into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let mut data = icon_pixels(self.unread.load(Ordering::Relaxed)).to_vec();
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
        ToolTip {
            title: TITLE.into(),
            description: unread_description(self.unread.load(Ordering::Relaxed)),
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
        vec![
            command(OPEN, Action::Open),
            CheckmarkItem {
                label: MUTE.into(),
                checked: self.muted.load(Ordering::Relaxed),
                activate: Box::new(|item: &mut Self| {
                    let _ = item.actions.try_send(Action::ToggleNotifications);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            command(QUIT, Action::Quit),
        ]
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
    displayed_muted: bool,
    displayed_unread: u64,
}

impl Tray {
    pub async fn start(
        online: Arc<AtomicBool>,
        muted: Arc<AtomicBool>,
        unread: Arc<AtomicU64>,
    ) -> Option<Self> {
        let (sender, actions) = sync_channel(16);
        let displayed_muted = muted.load(Ordering::Relaxed);
        let displayed_unread = unread.load(Ordering::Relaxed);
        let item = StatusItem {
            actions: sender,
            online: online.clone(),
            muted,
            unread,
        };
        // The session watcher can appear after the app's sign-in entry runs.
        // ksni reports watcher loss and reappearance to the item.
        online.store(true, Ordering::Relaxed);
        match item.assume_sni_available(true).spawn().await {
            Ok(handle) => Some(Self {
                handle,
                actions,
                online,
                displayed_muted,
                displayed_unread,
            }),
            Err(_) => {
                online.store(false, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn refresh(&mut self, muted: bool, unread: u64, executor: &BackgroundExecutor) {
        if self.handle.is_closed() {
            self.online.store(false, Ordering::Relaxed);
        } else if self.displayed_muted != muted || self.displayed_unread != unread {
            self.displayed_muted = muted;
            self.displayed_unread = unread;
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
