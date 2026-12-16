use super::{Action, Activity, Shown};
use gpui::BackgroundExecutor;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The icon only: its menu is the app's own small window
/// (`screens::tray_menu`), opened on a right click, as 1.0.0 did so it can
/// wear the app's colours.
pub(super) struct Tray {
    icon: TrayIcon,
    shown: Shown,
    displayed: Activity,
}

impl Tray {
    pub async fn start(
        online: Arc<AtomicBool>,
        _muted: Arc<AtomicBool>,
        shown: Shown,
        _updates: bool,
    ) -> Option<Self> {
        let displayed = shown.activity();
        let icon = TrayIconBuilder::new()
            .with_tooltip(displayed.tooltip())
            .with_icon(Icon::from_rgba(displayed.pixels().to_vec(), 32, 32).ok()?)
            .build()
            .ok()?;
        online.store(true, Ordering::Relaxed);
        Some(Self {
            icon,
            shown,
            displayed,
        })
    }

    /// On the UI thread, from the 250 ms refresh: nothing while nothing
    /// changed, and the icon is made again only for a new picture.
    pub fn refresh(&mut self, _muted: bool, _: &BackgroundExecutor) {
        let next = self.shown.activity();
        if next == self.displayed {
            return;
        }
        if self.displayed.new_picture(next)
            && let Ok(icon) = Icon::from_rgba(next.pixels().to_vec(), 32, 32)
        {
            let _ = self.icon.set_icon(Some(icon));
        }
        let _ = self.icon.set_tooltip(Some(next.tooltip()));
        self.displayed = next;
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
