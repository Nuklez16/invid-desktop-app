use super::{Action, MUTE, OPEN, QUIT, TITLE, icon_pixels, unread_description};
use gpui::BackgroundExecutor;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

pub(super) struct Tray {
    icon: TrayIcon,
    open: MenuItem,
    mute: CheckMenuItem,
    quit: MenuItem,
    displayed_unread: u64,
}

impl Tray {
    pub async fn start(
        online: Arc<AtomicBool>,
        muted: Arc<AtomicBool>,
        unread: Arc<AtomicU64>,
    ) -> Option<Self> {
        let menu = Menu::new();
        let open = MenuItem::new(OPEN, true, None);
        let mute = CheckMenuItem::new(MUTE, true, muted.load(Ordering::Relaxed), None);
        let quit = MenuItem::new(QUIT, true, None);
        menu.append_items(&[&open, &mute, &PredefinedMenuItem::separator(), &quit])
            .ok()?;
        let displayed_unread = unread.load(Ordering::Relaxed);
        let icon = TrayIconBuilder::new()
            .with_tooltip(tooltip(displayed_unread))
            .with_icon(Icon::from_rgba(icon_pixels(displayed_unread).to_vec(), 32, 32).ok()?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        online.store(true, Ordering::Relaxed);
        Some(Self {
            icon,
            open,
            mute,
            quit,
            displayed_unread,
        })
    }

    pub fn refresh(&mut self, muted: bool, unread: u64, _: &BackgroundExecutor) {
        if self.mute.is_checked() != muted {
            self.mute.set_checked(muted);
        }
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
        if let Ok(event) = MenuEvent::receiver().try_recv() {
            let id = event.id();
            if id == self.open.id() {
                return Some(Action::Open);
            }
            if id == self.mute.id() {
                return Some(Action::ToggleNotifications);
            }
            if id == self.quit.id() {
                return Some(Action::Quit);
            }
        }
        TrayIconEvent::receiver()
            .try_iter()
            .take(16)
            .find_map(|event| match event {
                TrayIconEvent::Click {
                    id,
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } if &id == self.icon.id() => Some(Action::Open),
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
