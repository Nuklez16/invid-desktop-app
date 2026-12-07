use std::process::Command;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};

const TRAY_ID: &str = "main";
// 32x32 RGBA pixels, generated from icons/128x128.png.
const TRAY_ICON: &[u8] = include_bytes!("../icons/tray.rgba");
const TRAY_ICON_UNREAD: &[u8] = include_bytes!("../icons/tray-unread.rgba");
#[cfg(windows)]
const OVERLAY_UNREAD: &[u8] = include_bytes!("../icons/overlay-unread.rgba");

fn tray_icon(unread: bool) -> Image<'static> {
    Image::new(if unread { TRAY_ICON_UNREAD } else { TRAY_ICON }, 32, 32)
}

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Opens a page of invid.au in the user's browser. The WebView only supplies
/// the path, so nothing but an https://invid.au address reaches the system.
#[tauri::command]
fn open_site(path: String) -> Result<(), String> {
    let safe = path.starts_with('/')
        && !path.starts_with("//")
        && path.len() <= 2048
        && path
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '\'' | '\\' | '<' | '>' | '^' | '`' | '|'));
    if !safe {
        return Err("Unsupported link".into());
    }
    let url = format!("https://invid.au{path}");

    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("rundll32");
        command.args(["url.dll,FileProtocolHandler", url.as_str()]);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(&url);
        command
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(&url);
        command
    };

    command.spawn().map(|_| ()).map_err(|error| error.to_string())
}

/// Shows or clears the red unread dot on the tray icon and, on Windows, on
/// the taskbar button.
#[tauri::command]
fn set_unread(app: AppHandle, unread: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon(Some(tray_icon(unread)));
        let _ = tray.set_tooltip(Some(if unread {
            "Invid Desktop — unread messages"
        } else {
            "Invid Desktop"
        }));
    }
    #[cfg(windows)]
    if let Some(window) = app.get_webview_window("main") {
        let overlay = unread.then(|| Image::new(OVERLAY_UNREAD, 32, 32));
        let _ = window.set_overlay_icon(overlay);
    }
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

pub fn run() {
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_http::init())
        .invoke_handler(tauri::generate_handler![open_site, set_unread, quit_app])
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "Open Invid Desktop", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open, &quit])?;
            TrayIconBuilder::with_id(TRAY_ID)
                .icon(tray_icon(false))
                .tooltip("Invid Desktop")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => show_main_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                })
                .build(app)?;
            Ok(())
        })
        // Closing the window keeps the app in the tray so messages still
        // arrive. Quit from the tray or the account menu exits.
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        });

    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());

    builder
        .run(tauri::generate_context!())
        .expect("failed to run Invid Desktop");
}
