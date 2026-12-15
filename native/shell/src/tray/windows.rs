use super::{Action, ICON, MUTE, OPEN, QUIT, TITLE};
use gpui::BackgroundExecutor;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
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
}

impl Tray {
    pub async fn start(online: Arc<AtomicBool>, muted: Arc<AtomicBool>) -> Option<Self> {
        let menu = Menu::new();
        let open = MenuItem::new(OPEN, true, None);
        let mute = CheckMenuItem::new(MUTE, true, muted.load(Ordering::Relaxed), None);
        let quit = MenuItem::new(QUIT, true, None);
        menu.append_items(&[&open, &mute, &PredefinedMenuItem::separator(), &quit])
            .ok()?;
        let icon = TrayIconBuilder::new()
            .with_tooltip(TITLE)
            .with_icon(Icon::from_rgba(ICON.to_vec(), 32, 32).ok()?)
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
        })
    }

    pub fn refresh(&mut self, muted: bool, _: &BackgroundExecutor) {
        if self.mute.is_checked() != muted {
            self.mute.set_checked(muted);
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
