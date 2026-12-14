// Prevents an additional console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Invid.au Setup: a branded first-install window around the NSIS installer
//! built in the same CI run. The NSIS installer stays the update payload; this
//! only runs it silently with the options the user picked.

mod install;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::DialogExt;

/// The NSIS installer, embedded at build time (see build.rs).
pub const PAYLOAD: &[u8] = include_bytes!(env!("INVID_SETUP_PAYLOAD_PATH"));
pub const APP_VERSION: &str = env!("INVID_APP_VERSION");
pub const PRODUCT_NAME: &str = env!("INVID_PRODUCT_NAME");
pub const MANUFACTURER: &str = env!("INVID_MANUFACTURER");
pub const MAIN_BINARY: &str = env!("INVID_MAIN_BINARY");
pub const HIDDEN_ARG: &str = env!("INVID_HIDDEN_ARG");
const INSTALLED_BYTES: &str = env!("INVID_INSTALLED_BYTES");
const TERMS_URL: &str = "https://invid.au/page/terms";

pub fn installed_bytes() -> u64 {
    INSTALLED_BYTES.parse().unwrap_or(0)
}

#[derive(Clone, Default, Serialize)]
pub struct Progress {
    pub percent: u8,
    pub file: Option<String>,
}

#[derive(Default)]
pub struct Session {
    installing: AtomicBool,
    pub progress: Mutex<Progress>,
    installed_exe: Mutex<Option<PathBuf>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Existing {
    pub version: String,
    pub dir: String,
    pub relation: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SetupInfo {
    version: &'static str,
    payload_bytes: u64,
    installed_bytes: u64,
    default_dir: String,
    existing: Option<Existing>,
}

#[derive(Serialize)]
struct DirCheck {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Deserialize)]
pub struct InstallOptions {
    pub dir: String,
    pub startup: bool,
    pub shortcut: bool,
}

#[derive(Serialize)]
pub struct InstallResult {
    pub warning: Option<String>,
}

#[tauri::command]
fn setup_info(app: AppHandle) -> Result<SetupInfo, String> {
    // The template's currentUser default: StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}".
    let local = app.path().local_data_dir().map_err(|error| error.to_string())?;
    Ok(SetupInfo {
        version: APP_VERSION,
        payload_bytes: PAYLOAD.len() as u64,
        installed_bytes: installed_bytes(),
        default_dir: local.join(PRODUCT_NAME).display().to_string(),
        existing: install::existing(),
    })
}

#[tauri::command]
fn check_dir(dir: String) -> DirCheck {
    match install::check_dir(Path::new(&dir), installed_bytes()) {
        Ok(()) => DirCheck { ok: true, message: None },
        Err(message) => DirCheck { ok: false, message: Some(message) },
    }
}

/// The folder picker. Like the NSIS directory page, a picked folder gets the
/// product folder appended unless it already is one.
#[tauri::command]
async fn browse(window: WebviewWindow, dir: String) -> Option<String> {
    let start = install::nearest_existing(Path::new(&dir));
    let mut dialog = window.dialog().file().set_parent(&window).set_title("Choose where to install Invid.au");
    if let Some(start) = start {
        dialog = dialog.set_directory(start);
    }
    let picked = dialog.blocking_pick_folder()?.into_path().ok()?;
    let named = picked
        .file_name()
        .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(PRODUCT_NAME));
    Some(if named { picked } else { picked.join(PRODUCT_NAME) }.display().to_string())
}

#[tauri::command]
async fn install(app: AppHandle, session: State<'_, Arc<Session>>, options: InstallOptions) -> Result<InstallResult, String> {
    if session.installing.swap(true, Ordering::SeqCst) {
        return Err("Setup is already installing.".into());
    }
    *session.progress.lock().unwrap() = Progress::default();
    let desktop = app.path().desktop_dir().ok();
    let worker = session.inner().clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let outcome = install::run(&worker, &options, desktop);
        if let Ok((exe, _)) = &outcome {
            *worker.installed_exe.lock().unwrap() = Some(exe.clone());
        }
        outcome.map(|(_, warning)| InstallResult { warning })
    })
    .await
    .unwrap_or_else(|error| Err(format!("Setup stopped unexpectedly: {error}")));
    session.installing.store(false, Ordering::SeqCst);
    result
}

#[tauri::command]
fn install_progress(session: State<'_, Arc<Session>>) -> Progress {
    session.progress.lock().unwrap().clone()
}

#[tauri::command]
fn launch_app(session: State<'_, Arc<Session>>) -> Result<(), String> {
    let exe = session.installed_exe.lock().unwrap().clone().ok_or("Invid.au has not been installed yet.")?;
    install::launch(&exe)
}

#[tauri::command]
fn open_terms() -> Result<(), String> {
    install::open_url(TERMS_URL)
}

#[tauri::command]
fn quit(app: AppHandle, session: State<'_, Arc<Session>>) {
    if !session.installing.load(Ordering::SeqCst) {
        app.exit(0);
    }
}

fn main() {
    let session = Arc::new(Session::default());
    let guard = session.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(session)
        .invoke_handler(tauri::generate_handler![setup_info, check_dir, browse, install, install_progress, launch_app, open_terms, quit])
        .setup(|app| {
            // WebView2 keeps its profile in the temp folder rather than leaving
            // an au.invid.setup folder in the user's app data; it is deleted
            // after setup exits (install::remove_profile_after_exit).
            WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Invid.au Setup")
                .inner_size(640.0, 700.0)
                .resizable(false)
                .maximizable(false)
                .decorations(false)
                .center()
                .data_directory(install::webview_profile())
                .build()?;
            #[cfg(windows)]
            if let Some(window) = app.get_webview_window("main") {
                own_window_border(&window);
            }
            Ok(())
        })
        // Closing mid-install would leave a half-written app behind.
        .on_window_event(move |_window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if guard.installing.load(Ordering::SeqCst) {
                    api.prevent_close();
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to run Invid.au Setup")
        .run(|_app, event| {
            if let RunEvent::Exit = event {
                install::remove_profile_after_exit();
            }
        });
}

/// Windows 11 draws the frameless window's 1px border itself, in the user's
/// accent colour when they have Windows show it on window borders. The app's
/// own control border (#2E2E31) instead; Windows 10 ignores the attribute.
#[cfg(windows)]
fn own_window_border(window: &WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_BORDER_COLOR};
    let Ok(hwnd) = window.hwnd() else {
        return;
    };
    // COLORREF is 0x00BBGGRR.
    let colour: u32 = 0x0031_2E2E;
    // SAFETY: a live window handle, and a COLORREF the size given.
    unsafe {
        DwmSetWindowAttribute(hwnd.0, DWMWA_BORDER_COLOR as u32, std::ptr::from_ref(&colour).cast(), size_of::<u32>() as u32);
    }
}
