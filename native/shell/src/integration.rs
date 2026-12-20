//! The profile lock owns the running instance. A second launch can ask it to
//! show its window by creating an empty file beside the lock.
use crate::tray::{Action, Tray};
use gpui::{App, Render, Task, WindowHandle};
use std::{
    fs::{self, File, Metadata},
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

#[cfg_attr(target_os = "linux", path = "integration/linux.rs")]
#[cfg_attr(windows, path = "integration/windows.rs")]
#[cfg(any(target_os = "linux", windows))]
mod startup;

pub const HIDDEN: &str = "--hidden";
pub const APP_ID: &str = "au.invid.desktop";
#[cfg(any(target_os = "linux", windows))]
const PRODUCT_NAME: &str = "Invid Desktop";
const POLL: Duration = Duration::from_millis(250);

pub fn installed_root() -> Option<PathBuf> {
    dirs::data_dir()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(APP_ID))
}

pub fn autostart_available() -> bool {
    cfg!(any(target_os = "linux", windows))
}

pub fn autostart_enabled() -> io::Result<bool> {
    #[cfg(any(target_os = "linux", windows))]
    return startup::enabled();
    #[cfg(not(any(target_os = "linux", windows)))]
    Err(ErrorKind::Unsupported.into())
}

pub fn set_autostart(enabled: bool) -> io::Result<()> {
    #[cfg(any(target_os = "linux", windows))]
    return startup::set(enabled);
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = enabled;
        Err(ErrorKind::Unsupported.into())
    }
}

#[cfg(any(target_os = "linux", windows))]
fn startup_exe() -> io::Result<PathBuf> {
    // An AppImage mounts its inner executable at a temporary location.
    #[cfg(target_os = "linux")]
    if let Some(path) = std::env::var_os("APPIMAGE").map(PathBuf::from)
        && path.is_absolute()
        && path.is_file()
    {
        return Ok(path);
    }
    std::env::current_exe()
}

fn activation_path(root: &Path) -> PathBuf {
    root.join("native-activate-v1.request")
}

fn is_request(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_file() && meta.len() == 0
}

/// Call only after the core has verified the profile directory and returned
/// WouldBlock. Require acknowledgment so a lock holder without a UI does
/// not make the second launch report success.
pub fn activate_running(root: &Path) -> io::Result<()> {
    let path = activation_path(root);
    match File::create_new(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            match path.symlink_metadata() {
                Ok(meta) if is_request(&meta) => {}
                Ok(_) => return Err(ErrorKind::InvalidData.into()),
                // Another launch made the same request and the owner took it.
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        Err(e) => return Err(e),
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match path.symlink_metadata() {
            Ok(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
            Ok(_) => return Err(ErrorKind::TimedOut.into()),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
}

/// The app's main window, once it has opened.
#[derive(Clone, Copy)]
pub struct MainWindow(pub gpui::AnyWindowHandle);
impl gpui::Global for MainWindow {}

/// Asks for the main window to be shown, opening it if the app started in
/// the tray (a chosen notification).
#[derive(Default)]
struct OpenRequested(std::rc::Rc<std::cell::Cell<bool>>);
impl gpui::Global for OpenRequested {}

pub fn request_open(cx: &mut App) {
    cx.default_global::<OpenRequested>().0.set(true);
}

fn take_activation(root: &Path) -> bool {
    let path = activation_path(root);
    path.symlink_metadata().is_ok_and(|meta| is_request(&meta)) && fs::remove_file(path).is_ok()
}

pub fn open_on_launch<V: Render>(
    cx: &mut App,
    root: PathBuf,
    hidden: bool,
    initially_muted: bool,
    open: impl FnOnce(&mut App) -> Task<gpui::Result<WindowHandle<V>>> + 'static,
    mut toggle_notifications: impl FnMut(Option<WindowHandle<V>>, &mut App) + 'static,
    mut check_updates: Option<impl FnMut(&mut App) + 'static>,
) {
    let executor = cx.background_executor().clone();
    let installed = installed_root().is_some_and(|installed| installed == root);
    let mut tray = Tray::start(cx, initially_muted, installed, check_updates.is_some());
    // While the tray icon shows, the app runs without a window: closing the
    // last one (the tray menu, or the window itself) doesn't quit.
    let available = tray.availability();
    cx.set_global(invid_shell::state::CloseToTray(available.clone()));
    let asked = cx.default_global::<OpenRequested>().0.clone();
    // Choices from the menu window (Windows) arrive here like tray actions.
    let (chosen, menu_choices) = std::sync::mpsc::channel::<Action>();
    let mut menu_window: Option<gpui::AnyWindowHandle> = None;
    let mut open = Some(open);
    let initial = (!hidden).then(|| open.take().unwrap()(cx));
    cx.spawn(async move |cx| {
        let mut window = None;
        let mut opening = initial;
        #[cfg(windows)]
        let mut overlay = (String::new(), None::<Instant>);
        loop {
            if let Some(task) = opening.take() {
                match task.await {
                    Ok(handle) => {
                        let available = available.clone();
                        let _ = cx.update(|app| {
                            app.set_global(MainWindow(handle.into()));
                            handle.update(app, |_, win, cx| {
                                win.on_window_should_close(cx, move |win, _| {
                                    if available.get() {
                                        #[cfg(windows)]
                                        {
                                            use raw_window_handle::HasWindowHandle;
                                            if HasWindowHandle::window_handle(&*win).is_ok_and(
                                                |hwnd| invid_taskbar::hide_to_tray(hwnd, false),
                                            ) {
                                                return false;
                                            }
                                        }
                                        win.minimize_window();
                                        false
                                    } else {
                                        true
                                    }
                                });
                            })
                        });
                        window = Some(handle);
                    }
                    Err(err) => {
                        eprintln!("Cannot open the Invid window: {err}");
                        cx.update(|app| app.quit());
                        return;
                    }
                }
            }
            let mut requested = {
                let root = root.clone();
                executor.spawn(async move { take_activation(&root) }).await
            } | asked.take();
            tray.refresh(&executor);
            // Windows can stop painting minimized windows. Update on our existing
            // timer and reapply an active overlay if Explorer has restarted.
            #[cfg(windows)]
            if let Some(handle) = window {
                use raw_window_handle::HasWindowHandle;
                // Native minimize controls and keyboard shortcuts all reach this
                // path. Never hide a window without a working notification icon.
                cx.update(|app| {
                    let _ = handle.update(app, |_, win, _| {
                        if available.get()
                            && let Ok(hwnd) = HasWindowHandle::window_handle(&*win)
                        {
                            invid_taskbar::hide_to_tray(hwnd, true);
                        }
                    });
                });
                let text = tray.overlay_description();
                let unread = tray.unread();
                if overlay.0 != text || overlay.1.is_some_and(|due| Instant::now() >= due) {
                    let applied = cx.update(|app| {
                        handle
                            .update(app, |_, win, _| {
                                HasWindowHandle::window_handle(&*win).is_ok_and(|hwnd| {
                                    invid_taskbar::overlay(hwnd, unread, &text).is_ok()
                                })
                            })
                            .unwrap_or(false)
                    });
                    let next = if !applied {
                        Some(Instant::now() + Duration::from_secs(5))
                    } else if text.is_empty() {
                        None
                    } else {
                        Some(Instant::now() + Duration::from_secs(30))
                    };
                    overlay = (text, next);
                }
            }
            for _ in 0..16 {
                let action = menu_choices.try_recv().ok().or_else(|| tray.next_action());
                match action {
                    Some(Action::Open) => requested = true,
                    Some(Action::ToggleNotifications) => {
                        cx.update(|app| toggle_notifications(window, app));
                    }
                    Some(Action::ToggleAutostart) => {
                        if autostart_enabled()
                            .and_then(|on| set_autostart(!on))
                            .is_err()
                        {
                            eprintln!("Could not change the start-up setting.");
                        }
                    }
                    Some(Action::CheckUpdates) => {
                        // Without the window: it says what it found itself.
                        if let Some(check) = check_updates.as_mut() {
                            cx.update(|app| check(app));
                        }
                    }
                    Some(Action::Menu(x, y)) => {
                        if let Some(old) = menu_window.take() {
                            let _ = cx.update(|app| old.update(app, |_, w, _| w.remove_window()));
                        }
                        let send = chosen.clone();
                        let opening = cx.update(|app| {
                            // The pointer comes in physical pixels; the main
                            // window's scale is the closest known.
                            let scale = window
                                .and_then(|h| h.update(app, |_, w, _| w.scale_factor()).ok())
                                .unwrap_or(1.);
                            let at = gpui::point(
                                gpui::px((x / f64::from(scale)) as f32),
                                gpui::px((y / f64::from(scale)) as f32),
                            );
                            let items = invid_shell::screens::tray_menu::TrayItems {
                                muted: crate::tray::notifications_muted(app),
                                autostart: autostart_available()
                                    .then(autostart_enabled)
                                    .and_then(Result::ok),
                                updates: check_updates.is_some(),
                            };
                            invid_shell::screens::tray_menu::open(
                                at,
                                items,
                                move |choice, menu, _| {
                                    use invid_shell::screens::tray_menu::TrayChoice;
                                    let action = match choice {
                                        TrayChoice::Open => Some(Action::Open),
                                        TrayChoice::Mute => Some(Action::ToggleNotifications),
                                        TrayChoice::Autostart => Some(Action::ToggleAutostart),
                                        TrayChoice::Updates => Some(Action::CheckUpdates),
                                        TrayChoice::Quit => Some(Action::Quit),
                                        TrayChoice::Hide => None,
                                    };
                                    if let Some(action) = action {
                                        let _ = send.send(action);
                                    }
                                    menu.remove_window();
                                },
                                app,
                            )
                        });
                        menu_window = opening.await;
                    }
                    Some(Action::Quit) => {
                        drop(tray);
                        cx.update(|app| app.quit());
                        return;
                    }
                    None => break,
                }
            }
            if requested {
                if let Some(handle) = window {
                    if cx
                        .update(|app| {
                            handle.update(app, |_, w, _| {
                                #[cfg(windows)]
                                {
                                    use raw_window_handle::HasWindowHandle;
                                    if let Ok(hwnd) = HasWindowHandle::window_handle(&*w) {
                                        invid_taskbar::show_from_tray(hwnd);
                                    }
                                }
                                w.activate_window();
                            })
                        })
                        .is_err()
                    {
                        return;
                    }
                } else if let Some(open) = open.take() {
                    opening = Some(cx.update(open));
                    continue;
                }
            }
            executor.timer(POLL).await;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_is_acknowledged_and_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        thread::scope(|scope| {
            let request = scope.spawn(|| activate_running(dir.path()));
            let deadline = Instant::now() + Duration::from_secs(2);
            while !take_activation(dir.path()) {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            }
            assert!(request.join().unwrap().is_ok());
        });
        assert!(!take_activation(dir.path()));
    }

    #[test]
    fn activation_preserves_unrelated_contents() {
        let dir = tempfile::tempdir().unwrap();
        let path = activation_path(dir.path());
        fs::write(&path, b"keep").unwrap();
        assert!(activate_running(dir.path()).is_err());
        assert!(!take_activation(dir.path()));
        assert_eq!(fs::read(path).unwrap(), b"keep");
    }

    /// Run by scripts/test-native-profile.sh in a private home: this changes
    /// the desktop's real autostart entry.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a private XDG_CONFIG_HOME"]
    fn autostart_entry_is_written_and_removed() {
        let config = dirs::config_dir().unwrap();
        assert!(
            config.starts_with(std::env::temp_dir()),
            "not a private home"
        );
        let entry = config.join("autostart/Invid Desktop.desktop");
        assert!(!entry.exists() && !autostart_enabled().unwrap());
        set_autostart(true).unwrap();
        assert!(autostart_enabled().unwrap());
        let text = fs::read_to_string(&entry).unwrap();
        assert!(
            text.lines()
                .any(|l| l.starts_with("Exec=") && l.ends_with(" --hidden"))
        );
        set_autostart(false).unwrap();
        assert!(!entry.exists() && !autostart_enabled().unwrap());
    }
}
