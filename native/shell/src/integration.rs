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
) {
    let executor = cx.background_executor().clone();
    let installed = installed_root().is_some_and(|installed| installed == root);
    let mut tray = Tray::start(cx, initially_muted, installed);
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
                        let available = tray.availability();
                        let _ = cx.update(|app| {
                            app.set_global(invid_shell::state::CloseToTray(available.clone()));
                            handle.update(app, |_, win, cx| {
                                win.on_window_should_close(cx, move |win, _| {
                                    if available.get() {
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
            };
            tray.refresh(&executor);
            // Windows can stop painting minimized windows. Update on our existing
            // timer and reapply an active overlay if Explorer has restarted.
            #[cfg(windows)]
            if let Some(handle) = window {
                use raw_window_handle::HasWindowHandle;
                let text = tray.overlay_description();
                if overlay.0 != text || overlay.1.is_some_and(|due| Instant::now() >= due) {
                    let applied = cx.update(|app| {
                        handle
                            .update(app, |_, win, _| {
                                HasWindowHandle::window_handle(&*win)
                                    .is_ok_and(|hwnd| invid_taskbar::overlay(hwnd, &text).is_ok())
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
                match tray.next_action() {
                    Some(Action::Open) => requested = true,
                    Some(Action::ToggleNotifications) => {
                        cx.update(|app| toggle_notifications(window, app));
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
                        .update(|app| handle.update(app, |_, w, _| w.activate_window()))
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
}
