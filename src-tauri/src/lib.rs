use std::process::Command;

use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, WindowEvent};

const TRAY_ID: &str = "main";
// 32x32 RGBA pixels on a transparent background, rendered from
// src/assets/brand/logo.svg.
const TRAY_ICON: &[u8] = include_bytes!("../icons/tray.rgba");
const TRAY_ICON_UNREAD: &[u8] = include_bytes!("../icons/tray-unread.rgba");
// Taskbar badges for 1 to 9 unread messages, then "9+".
#[cfg(windows)]
const OVERLAYS: [&[u8]; 10] = [
    include_bytes!("../icons/overlay-1.rgba"),
    include_bytes!("../icons/overlay-2.rgba"),
    include_bytes!("../icons/overlay-3.rgba"),
    include_bytes!("../icons/overlay-4.rgba"),
    include_bytes!("../icons/overlay-5.rgba"),
    include_bytes!("../icons/overlay-6.rgba"),
    include_bytes!("../icons/overlay-7.rgba"),
    include_bytes!("../icons/overlay-8.rgba"),
    include_bytes!("../icons/overlay-9.rgba"),
    include_bytes!("../icons/overlay-9plus.rgba"),
];
/// Passed by the "open when I sign in" entry so the app starts in the tray.
const HIDDEN_ARG: &str = "--hidden";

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

/// Shows the unread state the way chat apps do: a red dot on the tray icon
/// and, on Windows, a red count badge on the taskbar button.
#[tauri::command]
fn set_unread(app: AppHandle, count: u32) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_icon(Some(tray_icon(count > 0)));
        let tooltip = match count {
            0 => "Invid Desktop".to_string(),
            1 => "Invid Desktop — 1 unread message".to_string(),
            many => format!("Invid Desktop — {many} unread messages"),
        };
        let _ = tray.set_tooltip(Some(tooltip));
    }
    #[cfg(windows)]
    if let Some(window) = app.get_webview_window("main") {
        let overlay = (count > 0).then(|| Image::new(OVERLAYS[(count.min(10) - 1) as usize], 32, 32));
        let _ = window.set_overlay_icon(overlay);
    }
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

pub fn run() {
    let builder = tauri::Builder::default()
        // Must be the first plugin. Starting the app again while it sits in
        // the tray brings the running window forward instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main_window(app)))
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_ARG]),
        ))
        .invoke_handler(tauri::generate_handler![open_site, set_unread, quit_app])
        .setup(|app| {
            let open = MenuItem::with_id(app, "open", "Open Invid Desktop", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Invid Desktop", true, None::<&str>)?;
            let rule = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&open, &rule, &quit])?;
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
            // The window is created hidden. A launch at sign-in stays in the
            // tray; every other launch shows it.
            if !std::env::args().any(|arg| arg == HIDDEN_ARG) {
                show_main_window(app.handle());
            }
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
