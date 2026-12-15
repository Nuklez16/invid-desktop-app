use ashpd::zbus::{Connection, Variant};
use futures_channel::mpsc;
use futures_util::StreamExt;
use gpui::BackgroundExecutor;
use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

pub(super) struct LauncherBadge {
    changes: mpsc::Sender<()>,
    observed: u64,
}

impl LauncherBadge {
    pub fn start(executor: &BackgroundExecutor, unread: Arc<AtomicU64>) -> Self {
        let (changes, mut pending) = mpsc::channel(1);
        executor
            .spawn(async move {
                // A persistent sender lets compatible docks clear its state when
                // the application disconnects, including after a crash.
                let Ok(bus) = Connection::session().await else {
                    return;
                };
                let mut displayed = 0;
                while pending.next().await.is_some() {
                    let count = unread.load(Ordering::Relaxed);
                    if count != displayed && publish(&bus, count).await.is_ok() {
                        displayed = count;
                    }
                }
                if displayed != 0 {
                    let _ = publish(&bus, 0).await;
                }
            })
            .detach();
        Self {
            changes,
            observed: 0,
        }
    }

    pub fn refresh(&mut self, count: u64) {
        if count != self.observed {
            self.observed = count;
            // A queued notification reads the latest count.
            let _ = self.changes.try_send(());
        }
    }
}

async fn publish(bus: &Connection, count: u64) -> ashpd::zbus::Result<()> {
    let uri = format!("application://{}.desktop", crate::integration::APP_ID);
    let properties = HashMap::from([
        (
            "count",
            Variant::I64(i64::try_from(count).unwrap_or(i64::MAX)),
        ),
        ("count-visible", Variant::Bool(count != 0)),
    ]);
    bus.emit_signal(
        None::<&str>,
        "/au/invid/desktop",
        "com.canonical.Unity.LauncherEntry",
        "Update",
        &(uri, properties),
    )
    .await
}
