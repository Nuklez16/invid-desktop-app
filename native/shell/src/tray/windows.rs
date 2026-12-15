use super::{Action, TITLE, icon_pixels, unread_description};
use gpui::BackgroundExecutor;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The icon only: its menu is the app's own small window
/// (`screens::tray_menu`), opened on a right click, as 1.0.0 did so it can
/// wear the app's colours.
pub(super) struct Tray {
    icon: TrayIcon,
    displayed_unread: u64,
}

impl Tray {
    pub async fn start(
        online: Arc<AtomicBool>,
        _muted: Arc<AtomicBool>,
        unread: Arc<AtomicU64>,
        _updates: bool,
    ) -> Option<Self> {
        let displayed_unread = unread.load(Ordering::Relaxed);
        let icon = TrayIconBuilder::new()
            .with_tooltip(tooltip(displayed_unread))
            .with_icon(Icon::from_rgba(icon_pixels(displayed_unread).to_vec(), 32, 32).ok()?)
            .build()
            .ok()?;
        online.store(true, Ordering::Relaxed);
        Some(Self {
            icon,
            displayed_unread,
        })
    }

    pub fn refresh(&mut self, _muted: bool, unread: u64, _: &BackgroundExecutor) {
        if self.displayed_unread != unread {
            if (self.displayed_unread == 0) != (unread == 0)
                && let Ok(icon) = Icon::from_rgba(icon_pixels(unread).to_vec(), 32, 32)
            {
                let _ = self.icon.set_icon(Some(icon));
            }
            let _ = self.icon.set_tooltip(Some(tooltip(unread)));
            self.displayed_unread = unread;
        }
    }

    pub fn next_action(&self) -> Option<Action> {
        TrayIconEvent::receiver()
            .try_iter()
            .take(16)
            .find_map(|event| match event {
                TrayIconEvent::Click {
                    id,
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } if id == self.icon.id() => Some(Action::Open),
                TrayIconEvent::Click {
                    id,
                    position,
                    button: MouseButton::Right,
                    button_state: MouseButtonState::Up,
                    ..
                } if id == self.icon.id() => Some(Action::Menu(position.x, position.y)),
                _ => None,
            })
    }
}

fn tooltip(count: u64) -> String {
    if count == 0 {
        TITLE.into()
    } else {
        format!("{TITLE} — {}", unread_description(count))
    }
}
