mod capture;
mod downloads;
#[cfg(devices)]
mod handoff;
#[cfg(target_os = "linux")]
mod fonts;
#[cfg(target_os = "linux")]
mod smoke;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod portal_shortcuts;
#[cfg(target_os = "linux")]
mod video_codec;
#[cfg(target_os = "linux")]
mod video_overlay;
mod images;
mod links;
mod tunnel;
mod native_session;
mod tray_activity;

use std::sync::Mutex;
use tray_activity::{Activity, Voice};

use tauri::image::Image;
#[cfg(target_os = "linux")]
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WindowEvent};

const TRAY_ID: &str = "main";
/// How long Quit waits for the main window to go offline before exiting.
const QUIT_GRACE: std::time::Duration = std::time::Duration::from_secs(3);
/// The tray icon's right-click menu: a small window drawn in the app's
/// colours (tray-menu.html), where a native menu would follow the system theme.
const TRAY_MENU: &str = "tray-menu";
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

fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Brings the window forward for something the page must show, such as the
/// screen share popover a hotkey opens while the app is in the tray.
#[tauri::command]
fn show_window(app: AppHandle) {
    show_main_window(&app);
}

/// Windows 11 draws a frameless window's 1px border itself, in the user's
/// accent colour when "Show accent colour on title bars and window borders" is
/// on. The app's own control border (#2E2E31, --ui-control-border) instead.
/// Windows 10 has no such attribute, and the call changes nothing there.
#[cfg(windows)]
fn own_window_border(window: &tauri::WebviewWindow) {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR};
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    // COLORREF is 0x00BBGGRR.
    let colour = COLORREF(0x0031_2E2E);
    // SAFETY: a live window handle, and a COLORREF the size given.
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(hwnd.0),
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&colour).cast(),
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
}

/// Opens the tray menu beside the pointer, as Windows places its own: above
/// and to the right, flipped to stay inside the screen's work area.
fn show_tray_menu(app: &AppHandle, cursor: PhysicalPosition<f64>) {
    let Some(menu) = app.get_webview_window(TRAY_MENU) else {
        return;
    };
    let Ok(size) = menu.outer_size() else {
        return;
    };
    let (width, height) = (f64::from(size.width), f64::from(size.height));
    let (mut x, mut y) = (cursor.x, cursor.y - height);
    if let Ok(Some(monitor)) = app.monitor_from_point(cursor.x, cursor.y) {
        let area = monitor.work_area();
        let (left, top) = (f64::from(area.position.x), f64::from(area.position.y));
        let (right, bottom) = (left + f64::from(area.size.width), top + f64::from(area.size.height));
        if x + width > right {
            x = cursor.x - width;
        }
        if y < top {
            y = cursor.y;
        }
        x = x.clamp(left, (right - width).max(left));
        y = y.clamp(top, (bottom - height).max(top));
    }
    let _ = menu.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32));
    let _ = menu.show();
    let _ = menu.set_focus();
}

/// An item picked in the tray menu window. The menu hides first.
/// Starts the updated app once an update is installed. The Windows installer
/// restarts the app itself; on Linux the new AppImage or package is in place
/// and this process is still the old version. An AppImage restarts from its
/// own file (APPIMAGE), not from its mount.
#[tauri::command]
fn restart_after_update(app: AppHandle) {
    app.restart();
}

#[tauri::command]
fn tray_menu(app: AppHandle, action: String) {
    if let Some(menu) = app.get_webview_window(TRAY_MENU) {
        let _ = menu.hide();
    }
    match action.as_str() {
        "open" => show_main_window(&app),
        "updates" => {
            show_main_window(&app);
            let _ = app.emit_to("main", "check-updates", ());
        }
        "quit" => request_quit(app),
        _ => {}
    }
}

/// Opens a loopback tunnel to a self-hosted voice server and returns its
/// port. `pin` is the certificate fingerprint the person accepted earlier for
/// a server with a self-signed certificate. See tunnel.rs.
#[tauri::command]
async fn voice_tunnel_open(
    tunnels: tauri::State<'_, tunnel::Tunnels>,
    host: String,
    port: u16,
    pin: Option<String>,
) -> Result<tunnel::Opened, tunnel::Failure> {
    // A host name or IP address only: no scheme, path, port or user part.
    let plain = !host.is_empty()
        && host.len() <= 253
        && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    if !plain {
        return Err(tunnel::Failure::Unreachable { message: "That address is not valid.".into() });
    }
    let pin = pin.filter(|text| !text.is_empty());
    tunnels.open(&host, port, pin.as_deref()).await
}

#[tauri::command]
fn voice_tunnel_close(tunnels: tauri::State<'_, tunnel::Tunnels>, port: u16) {
    tunnels.close(port);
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
    links::open_in_browser(&format!("https://invid.au{path}"))
}

fn update_tray(app: &AppHandle, change: impl FnOnce(&mut Activity)) {
    let state = app.state::<Mutex<Activity>>();
    let mut current = state.lock().unwrap_or_else(|error| error.into_inner());
    let previous = *current;
    change(&mut current);
    if previous == *current {
        return;
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        if previous.voice != current.voice || (previous.count == 0) != (current.count == 0) {
            let _ = tray.set_icon(Some(Image::new(current.pixels(), 32, 32)));
        }
        let _ = tray.set_tooltip(Some(current.tooltip()));
    }
    #[cfg(windows)]
    if previous.count != current.count {
        if let Some(window) = app.get_webview_window("main") {
            let count = current.count;
            let overlay = (count > 0).then(|| Image::new(OVERLAYS[(count.min(10) - 1) as usize], 32, 32));
            let _ = window.set_overlay_icon(overlay);
        }
    }
}

#[tauri::command]
fn set_unread(app: AppHandle, count: u32) {
    update_tray(&app, |state| state.count = count);
}

#[tauri::command]
fn set_voice_activity(app: AppHandle, voice: Voice) {
    update_tray(&app, |state| state.voice = voice);
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.state::<tunnel::Tunnels>().close_all();
    app.state::<capture::Capture>().stop();
    app.exit(0);
}

/// Quit, from the tray or the account menu. The main window holds the
/// session, so it is asked to tell Invid.au the person has gone offline and
/// then calls quit_app. The app exits regardless once QUIT_GRACE has passed.
#[tauri::command]
fn request_quit(app: AppHandle) {
    if app.emit_to("main", "quit-requested", ()).is_err() {
        return app.exit(0);
    }
    std::thread::spawn(move || {
        std::thread::sleep(QUIT_GRACE);
        app.exit(0);
    });
}

/// Milliseconds since the last keyboard or mouse input anywhere on the
/// computer, which is what presence follows. None where the system gives no
/// answer; the window then goes by the input it sees itself.
#[tauri::command]
fn system_idle_ms() -> Option<u64> {
    idle_ms()
}

#[cfg(windows)]
fn idle_ms() -> Option<u64> {
    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }
    let mut info = LastInputInfo { size: std::mem::size_of::<LastInputInfo>() as u32, time: 0 };
    // SAFETY: `info` is a valid LASTINPUTINFO with its size set, as the call
    // requires, and GetTickCount takes no arguments.
    let known = unsafe { GetLastInputInfo(&mut info) } != 0;
    let now = unsafe { GetTickCount() };
    // Both are 32-bit tick counts that wrap together every 49 days.
    known.then(|| u64::from(now.wrapping_sub(info.time)))
}

#[cfg(not(windows))]
fn idle_ms() -> Option<u64> {
    None
}

pub fn run() {
    // Before GTK and WebKit start: no system colour fonts (see fonts.rs).
    #[cfg(target_os = "linux")]
    fonts::avoid_system_colour_fonts();

    let context = tauri::generate_context!();
    // CI's check that the app can start and draw (smoke.rs).
    #[cfg(target_os = "linux")]
    if smoke::asked() {
        smoke::run(context);
        return;
    }

    // HTTPS to invid.au (tauri-plugin-http) and to the update feed
    // (tauri-plugin-updater) goes through reqwest 0.12 with rustls, which
    // takes the process-wide default provider when one is installed and only
    // otherwise falls back to ring; the updater installs ring as the default
    // before its first check if none is set. aws-lc-rs installed here first
    // offers X25519MLKEM768 ahead of the classical groups, so those
    // connections are post-quantum wherever the server supports it. It is not
    // limited the way the voice tunnel is (see tunnel.rs): invid.au and the
    // update feed may still answer with classical X25519 or TLS 1.2. The call
    // fails only if a provider is already installed, which nothing does
    // before this point.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let builder = tauri::Builder::default()
        // Must be the first plugin. Starting the app again while it sits in
        // the tray brings the running window forward instead.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main_window(app)))
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_notification::init())
        // Voice hotkeys that work while another app has the focus.
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![HIDDEN_ARG]),
        ))
        .manage(Mutex::new(Activity::default()))
        .manage(tunnel::Tunnels::default())
        .manage(native_session::Monitor::default())
        .manage(capture::Capture::default())
        .invoke_handler(tauri::generate_handler![
            #[cfg(devices)]
            handoff::stage_handoff,
            open_site,
            links::open_external,
            images::load_image,
            downloads::save_download,
            downloads::show_download,
            set_unread,
            set_voice_activity,
            quit_app,
            request_quit,
            system_idle_ms,
            tray_menu,
            restart_after_update,
            voice_tunnel_open,
            voice_tunnel_close,
            native_session::voice_native_open,
            native_session::voice_identity,
            native_session::voice_native_send,
            native_session::voice_native_text,
            #[cfg(devices)]
            native_session::voice_native_devices,
            #[cfg(devices)]
            native_session::voice_monitor_start,
            #[cfg(devices)]
            native_session::voice_monitor,
            #[cfg(target_os = "linux")]
            portal_shortcuts::shortcuts_portal_bind,
            #[cfg(target_os = "linux")]
            portal_shortcuts::shortcuts_portal_release,
            #[cfg(devices)]
            native_session::voice_native_surface,
            #[cfg(target_os = "linux")]
            video_codec::voice_video_codec,
            show_window,
            capture::capture_sources,
            capture::capture_start,
            capture::capture_stop
        ])
        .setup(|app| {
            #[cfg(target_os = "linux")]
            app.manage(portal_shortcuts::PortalShortcuts::default());
            // Screen share tiles are drawn over the main window's page.
            #[cfg(target_os = "linux")]
            if let Some(window) = app.get_webview_window("main") {
                video_overlay::install(&window);
            }
            let tray = TrayIconBuilder::with_id(TRAY_ID)
                .icon(Image::new(Activity::default().pixels(), 32, 32))
                .tooltip("Invid Desktop")
                .on_tray_icon_event(|tray, event| match event {
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } => show_main_window(tray.app_handle()),
                    TrayIconEvent::Click {
                        button: MouseButton::Right,
                        button_state: MouseButtonState::Up,
                        position,
                        ..
                    } => show_tray_menu(tray.app_handle(), position),
                    _ => {}
                });
            // Linux tray hosts report no clicks, only open a native menu.
            #[cfg(target_os = "linux")]
            let tray = {
                let open = MenuItem::with_id(app, "open", "Open Invid Desktop", true, None::<&str>)?;
                let updates = MenuItem::with_id(app, "updates", "Check for updates…", true, None::<&str>)?;
                let quit = MenuItem::with_id(app, "quit", "Quit Invid Desktop", true, None::<&str>)?;
                let rule = PredefinedMenuItem::separator(app)?;
                tray.menu(&Menu::with_items(app, &[&open, &updates, &rule, &quit])?)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "open" => show_main_window(app),
                        "updates" => {
                            show_main_window(app);
                            let _ = app.emit_to("main", "check-updates", ());
                        }
                        "quit" => request_quit(app.clone()),
                        _ => {}
                    })
            };
            tray.build(app)?;
            #[cfg(windows)]
            for label in ["main", TRAY_MENU] {
                if let Some(window) = app.get_webview_window(label) {
                    own_window_border(&window);
                }
            }
            // The window is created hidden. A launch at sign-in stays in the
            // tray; every other launch shows it.
            if !std::env::args().any(|arg| arg == HIDDEN_ARG) {
                show_main_window(app.handle());
            }
            Ok(())
        })
        // Closing the window keeps the app in the tray so messages still
        // arrive. Quit from the tray or the account menu exits.
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                let _ = window.hide();
            }
            // The tray menu closes when a click lands anywhere else.
            WindowEvent::Focused(false) if window.label() == TRAY_MENU => {
                let _ = window.hide();
            }
            // A share has nowhere to go without the page.
            WindowEvent::Destroyed if window.label() == "main" => {
                let app = window.app_handle().clone();
                std::thread::spawn(move || app.state::<capture::Capture>().stop());
            }
            _ => {}
        });

    #[cfg(any(windows, target_os = "linux"))]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new()
        .default_version_comparator(|current, release| {
            let next = release.version;
            next > current && next.pre.is_empty() && next.build.is_empty()
                && next.major == 1 && next.minor >= 1
        })
        .build());

    builder
        .run(context)
        .expect("failed to run Invid Desktop");
}
