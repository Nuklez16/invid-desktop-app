//! Saving a file the app decrypted (a voice channel's file) into the
//! Downloads folder, and showing it there. The WebView's own download would
//! save it too, but on Windows it opens Edge's download flyout and tells the
//! app nothing, so the app could not say where the file went.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Manager};

/// The longest name kept, in characters, before " (2)" and the extension.
const STEM_MAX: usize = 120;
/// Names tried, "name.ext" then "name (2).ext" and on, before giving up.
const TRIES: u32 = 1000;

/// Names Windows keeps for devices, whatever the extension.
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A file name that is safe on Windows and Linux: no folders, no characters
/// Windows refuses, no trailing dots or spaces, no device names.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']).trim_start_matches('.');
    let (stem, ext) = split(cleaned);
    let stem: String = stem.chars().take(STEM_MAX).collect();
    let ext: String = ext.chars().take(16).collect();
    let stem = if stem.is_empty() { "file".to_string() } else { stem };
    let stem = if RESERVED.iter().any(|reserved| stem.eq_ignore_ascii_case(reserved)) { format!("_{stem}") } else { stem };
    if ext.is_empty() { stem } else { format!("{stem}.{ext}") }
}

/// "photo.final.png" is ("photo.final", "png"); ".bashrc" has no extension.
fn split(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => (&name[..at], &name[at + 1..]),
        _ => (name, ""),
    }
}

/// The name to try the `n`th time: the name itself, then "stem (n).ext".
fn numbered(name: &str, n: u32) -> String {
    if n < 2 {
        return name.to_string();
    }
    match split(name) {
        (stem, "") => format!("{stem} ({n})"),
        (stem, ext) => format!("{stem} ({n}).{ext}"),
    }
}

/// Writes `bytes` into `dir` under `name`, or a numbered name beside a file
/// already there. Never replaces a file.
fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|error| format!("Couldn't open the Downloads folder: {error}"))?;
    for n in 1..=TRIES {
        let path = dir.join(numbered(name, n));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(format!("Couldn't save the file: {error}"));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("Couldn't save the file: {error}")),
        }
    }
    Err("Couldn't save the file: too many files with that name in Downloads.".into())
}

fn downloads(app: &AppHandle) -> Result<PathBuf, String> {
    app.path().download_dir().map_err(|_| "This computer has no Downloads folder.".to_string())
}

/// Saves the request's body, raw bytes, into Downloads. The name comes in
/// the `x-name` header as base64 UTF-8, since headers carry only ASCII.
/// Returns the path it was saved to.
#[tauri::command]
pub fn save_download(app: AppHandle, request: Request<'_>) -> Result<String, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Couldn't save the file.".into());
    };
    let name = request
        .headers()
        .get("x-name")
        .and_then(|value| STANDARD.decode(value.as_bytes()).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .unwrap_or_default();
    let path = write_new(&downloads(&app)?, &safe_name(&name), bytes)?;
    Ok(path.to_string_lossy().into_owned())
}

/// Shows a saved file in the file manager, selected where the system can.
/// Only a file directly inside Downloads: the page names the path.
#[tauri::command]
pub fn show_download(app: AppHandle, path: String) -> Result<(), String> {
    let folder = fs::canonicalize(downloads(&app)?).map_err(|error| error.to_string())?;
    let file = fs::canonicalize(&path).map_err(|_| "The file is no longer there.".to_string())?;
    if file.parent() != Some(folder.as_path()) || !file.is_file() {
        return Err("The file is no longer there.".into());
    }
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        // canonicalize gives a \\?\ path, which Explorer does not take.
        let shown = file.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        let mut command = Command::new("explorer.exe");
        // Explorer reads its own command line: the path is quoted as a whole.
        command.raw_arg(format!("/select,\"{shown}\""));
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(&folder);
        command
    };
    command.spawn().map(|_| ()).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{numbered, safe_name, write_new};

    #[test]
    fn names_lose_folders_and_characters_windows_refuses() {
        assert_eq!(safe_name("report.pdf"), "report.pdf");
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(r"C:\Windows\evil.exe"), "C__Windows_evil.exe");
        assert_eq!(safe_name("a<b>c:d\"e|f?g*h.txt"), "a_b_c_d_e_f_g_h.txt");
        assert_eq!(safe_name("tab\there\u{0}.txt"), "tab_here_.txt");
    }

    #[test]
    fn names_windows_cannot_hold_are_changed() {
        assert_eq!(safe_name(""), "file");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name("notes. . "), "notes");
        assert_eq!(safe_name("CON"), "_CON");
        assert_eq!(safe_name("nul.txt"), "_nul.txt");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name(&"x".repeat(400)).len(), 120);
    }

    #[test]
    fn a_name_in_use_gets_a_number() {
        assert_eq!(numbered("a.txt", 1), "a.txt");
        assert_eq!(numbered("a.txt", 2), "a (2).txt");
        assert_eq!(numbered("archive.tar.gz", 3), "archive.tar (3).gz");
        assert_eq!(numbered("README", 2), "README (2)");
    }

    #[test]
    fn saving_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("invid-downloads-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let first = write_new(&dir, "a.txt", b"one").unwrap();
        let second = write_new(&dir, "a.txt", b"two").unwrap();
        assert_eq!(first.file_name().unwrap(), "a.txt");
        assert_eq!(second.file_name().unwrap(), "a (2).txt");
        assert_eq!(std::fs::read(&first).unwrap(), b"one");
        assert_eq!(std::fs::read(&second).unwrap(), b"two");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
