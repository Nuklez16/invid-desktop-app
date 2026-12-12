//! Runs the embedded NSIS installer silently. What it relies on comes from the
//! Tauri 2 NSIS template (tauri-bundler 2.11.0, shipped with @tauri-apps/cli
//! 2.13.0); docs/deployment/windows-updates.md lists the facts and their lines.

use std::path::{Path, PathBuf};

use crate::{Existing, InstallOptions, Session};

/// Bytes free on the drive holding `dir`, when the system can tell.
fn free_bytes(dir: &Path) -> Option<u64> {
    imp::free_bytes(dir)
}

/// The closest folder on the way up from `path` that exists.
pub fn nearest_existing(path: &Path) -> Option<PathBuf> {
    path.ancestors().find(|candidate| candidate.is_dir()).map(Path::to_path_buf)
}

/// Whether setup can install into `dir`: an absolute folder path on a drive
/// with room for the app, in a place this account can write to.
pub fn check_dir(dir: &Path, required: u64) -> Result<(), String> {
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return Err("Choose a full folder path, such as the default.".into());
    }
    if dir.is_file() {
        return Err("That path is a file. Choose a folder.".into());
    }
    let parent = nearest_existing(dir).ok_or_else(|| format!("{} is not on a drive that is connected.", dir.display()))?;

    if let Some(free) = free_bytes(&parent) {
        if free < required {
            let mb = |bytes: u64| bytes.div_ceil(1_048_576);
            return Err(format!(
                "Not enough free space: Invid.au needs {} MB and the drive has {} MB free.",
                mb(required),
                free / 1_048_576
            ));
        }
    }

    // Write and remove a probe file, so nothing is left behind when the user
    // cancels. The folder itself is only created by the installer.
    let probe = parent.join(format!(".invid-setup-{}.tmp", std::process::id()));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(format!(
            "Setup can’t write to {}. Choose a folder in your user profile, such as the default.",
            parent.display()
        )),
    }
}

pub fn existing() -> Option<Existing> {
    imp::existing()
}

/// Installs, then applies the shortcut and sign-in options. Returns the
/// installed executable and a warning when only the sign-in entry failed.
pub fn run(session: &Session, options: &InstallOptions, desktop: Option<PathBuf>) -> Result<(PathBuf, Option<String>), String> {
    imp::run(session, options, desktop)
}

pub fn launch(exe: &Path) -> Result<(), String> {
    imp::launch(exe)
}

pub fn open_url(url: &str) -> Result<(), String> {
    imp::open_url(url)
}

/// Where setup's WebView2 keeps its profile while setup runs: the temp folder,
/// so no au.invid.setup folder is left in the user's app data.
pub fn webview_profile() -> PathBuf {
    std::env::temp_dir().join("invid-setup-webview")
}

/// Deletes setup's WebView2 profile once setup has exited. WebView2's own
/// processes keep the folder open until a moment after setup's window is
/// gone, so it cannot be removed from inside setup. Best effort.
pub fn remove_profile_after_exit() {
    imp::remove_after_exit(&webview_profile())
}

/// How the installed version compares with this setup's: "older", "same" or
/// "newer". An unreadable version counts as older, as in the template.
pub fn relation(installed: &str, ours: &str) -> &'static str {
    let parse = |version: &str| -> Option<Vec<u64>> {
        version.split(['-', '+']).next()?.split('.').map(|part| part.parse().ok()).collect()
    };
    match (parse(installed), parse(ours)) {
        (Some(installed), Some(ours)) => match installed.cmp(&ours) {
            std::cmp::Ordering::Less => "older",
            std::cmp::Ordering::Equal => "same",
            std::cmp::Ordering::Greater => "newer",
        },
        _ => "older",
    }
}

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::thread::sleep;
    use std::time::{Duration, Instant, SystemTime};

    use windows_registry::CURRENT_USER;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS, OpenProcessToken};

    use crate::{APP_VERSION, Existing, HIDDEN_ARG, InstallOptions, MAIN_BINARY, MANUFACTURER, PAYLOAD, PRODUCT_NAME, Session};

    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const POLL: Duration = Duration::from_millis(150);
    // Long enough for the template to download and run the WebView2 bootstrapper.
    const TIMEOUT: Duration = Duration::from_secs(15 * 60);

    /// ${UNINSTKEY}: Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}, in HKCU for currentUser.
    fn uninstall_key() -> String {
        format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{PRODUCT_NAME}")
    }

    /// ${MANUPRODUCTKEY}: Software\${MANUFACTURER}\${PRODUCTNAME}, default value = $INSTDIR.
    fn manufacturer_key() -> String {
        format!(r"Software\{MANUFACTURER}\{PRODUCT_NAME}")
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn unquote(value: &str) -> &str {
        value.trim().trim_matches('"')
    }

    pub fn free_bytes(dir: &Path) -> Option<u64> {
        let mut free = 0u64;
        let path = wide(dir);
        // SAFETY: `path` is NUL-terminated and outlives the call; the other outputs are optional.
        let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
        (ok != 0).then_some(free)
    }

    pub fn existing() -> Option<Existing> {
        let key = CURRENT_USER.open(uninstall_key()).ok()?;
        // The reinstall page treats an empty default value and UninstallString as "not installed".
        if key.get_string("UninstallString").unwrap_or_default().is_empty() {
            return None;
        }
        let version = key.get_string("DisplayVersion").unwrap_or_default();
        let dir = key
            .get_string("InstallLocation")
            .ok()
            .map(|location| unquote(&location).to_string())
            .filter(|location| !location.is_empty())
            .or_else(|| CURRENT_USER.open(manufacturer_key()).ok()?.get_string("").ok())
            .filter(|location| !location.is_empty())?;
        Some(Existing { relation: super::relation(&version, APP_VERSION), version, dir })
    }

    /// The installed executable the uninstall key names (`MainBinaryName`).
    fn installed_exe(dir: &Path) -> PathBuf {
        let name = CURRENT_USER
            .open(uninstall_key())
            .and_then(|key| key.get_string("MainBinaryName"))
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("{MAIN_BINARY}.exe"));
        dir.join(name)
    }

    fn same_dir(a: &Path, b: &Path) -> bool {
        let norm = |path: &Path| path.display().to_string().trim_end_matches('\\').to_lowercase();
        norm(a) == norm(b)
    }

    /// Bytes the installer process has written so far. NSIS silent mode
    /// reports no progress, and almost everything it writes is the app.
    fn bytes_written(process: HANDLE) -> Option<u64> {
        // SAFETY: IO_COUNTERS is plain data; `process` is a live process handle.
        let mut counters: IO_COUNTERS = unsafe { std::mem::zeroed() };
        let ok = unsafe { GetProcessIoCounters(process, &mut counters) };
        (ok != 0).then_some(counters.WriteTransferCount)
    }

    fn snapshot(dir: &Path, files: &mut HashMap<PathBuf, (u64, Option<SystemTime>)>, depth: u8) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                if depth > 0 {
                    snapshot(&entry.path(), files, depth - 1);
                }
            } else {
                files.insert(entry.path(), (meta.len(), meta.modified().ok()));
            }
        }
    }

    /// The file in the install folder that changed most recently since `seen`.
    fn changed_file(dir: &Path, seen: &mut HashMap<PathBuf, (u64, Option<SystemTime>)>) -> Option<String> {
        let mut now = HashMap::new();
        snapshot(dir, &mut now, 3);
        let mut changed: Option<(PathBuf, Option<SystemTime>)> = None;
        for (path, state) in &now {
            if seen.get(path) != Some(state) && changed.as_ref().is_none_or(|(_, time)| state.1 > *time) {
                changed = Some((path.clone(), state.1));
            }
        }
        seen.extend(now);
        changed.map(|(path, _)| path.strip_prefix(dir).unwrap_or(&path).display().to_string())
    }

    fn report(session: &Session, percent: Option<u8>, file: Option<String>) {
        let mut progress = session.progress.lock().unwrap();
        if let Some(percent) = percent {
            progress.percent = progress.percent.max(percent.min(99));
        }
        if file.is_some() {
            progress.file = file;
        }
    }

    fn run_nsis(session: &Session, payload: &Path, dir: &Path) -> Result<(), String> {
        let mut seen = HashMap::new();
        snapshot(dir, &mut seen, 3);

        // `/S` silent; `/D=` must come last and unquoted, so it is passed raw.
        // No `/NS`: it would skip the Start menu shortcut as well as the desktop one.
        let mut child = Command::new(payload)
            .raw_arg("/S")
            .raw_arg(format!("/D={}", dir.display()))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|error| format!("Setup couldn’t start the installer: {error}"))?;
        let process = child.as_raw_handle() as HANDLE;
        let expected = crate::installed_bytes().max(1);
        let started = Instant::now();

        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(error) => return Err(format!("Setup lost track of the installer: {error}")),
            }
            if started.elapsed() > TIMEOUT {
                let _ = child.kill();
                return Err("The installer did not finish within 15 minutes.".into());
            }
            let percent = bytes_written(process).map(|written| (written.saturating_mul(100) / expected).min(99) as u8);
            report(session, percent, changed_file(dir, &mut seen));
            sleep(POLL);
        };
        report(session, None, changed_file(dir, &mut seen));

        // NSIS exit codes: 0 finished, 1 cancelled by the user, 2 aborted by the script.
        // In silent mode the template aborts when the running app can't be closed
        // (process.nsh), the WebView2 runtime can't be downloaded or installed
        // (webview2.nsh), or a file can't be written.
        match status.code() {
            Some(0) => Ok(()),
            Some(2) => Err(format!(
                "The installer stopped before finishing (exit code 2). If {PRODUCT_NAME} is running as administrator, \
                 close it. If this PC has no WebView2 runtime, setup needs to download it, so check your connection. \
                 Then start again."
            )),
            Some(code) => Err(format!("The installer stopped before finishing (exit code {code}). Start again to retry.")),
            None => Err("The installer stopped unexpectedly. Start again to retry.".into()),
        }
    }

    /// Sets the entry the app's own "Open Invid Desktop when I sign in"
    /// setting reads: tauri-plugin-autostart builds the same AutoLaunch from
    /// productName, the executable path and `HIDDEN_ARG`.
    ///
    /// The entry is always the current user's (HKCU). auto-launch's default
    /// mode writes HKLM whenever it can, which it can when setup runs as
    /// administrator: that entry would start the app for every user on the
    /// PC, and neither the app's own setting (unelevated) nor the uninstaller
    /// could remove it. `disable` first removes the value from both HKLM (when
    /// setup has the rights, ignored otherwise) and HKCU, so an entry an
    /// earlier elevated setup left behind is cleaned up too.
    fn set_open_at_sign_in(exe: &Path, on: bool) -> Result<(), String> {
        let launcher = auto_launch::AutoLaunchBuilder::new()
            .set_app_name(PRODUCT_NAME)
            .set_app_path(&exe.display().to_string())
            .set_args(&[HIDDEN_ARG])
            .set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser)
            .build()
            .map_err(|error| error.to_string())?;
        launcher.disable().map_err(|error| error.to_string())?;
        if on {
            launcher.enable().map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn run(session: &Session, options: &InstallOptions, desktop: Option<PathBuf>) -> Result<(PathBuf, Option<String>), String> {
        let dir = PathBuf::from(&options.dir);
        super::check_dir(&dir, crate::installed_bytes())?;

        // The template's silent install always creates $DESKTOP\${PRODUCTNAME}.lnk.
        let link = desktop.map(|desktop| desktop.join(format!("{PRODUCT_NAME}.lnk")));
        let link_existed = link.as_ref().is_some_and(|link| link.exists());

        remove_stale_payloads();
        let payload = std::env::temp_dir().join(format!("invid-desktop-{APP_VERSION}-{}-installer.exe", std::process::id()));
        fs::write(&payload, PAYLOAD).map_err(|error| format!("Setup couldn’t unpack the installer to {}: {error}", payload.display()))?;
        let outcome = run_nsis(session, &payload, &dir);
        let _ = fs::remove_file(&payload);
        outcome?;

        let exe = installed_exe(&dir);
        if !exe.is_file() {
            return Err(format!("The installer finished, but {} is missing, so Invid.au is not installed.", exe.display()));
        }
        let registered = CURRENT_USER
            .open(uninstall_key())
            .and_then(|key| key.get_string("InstallLocation"))
            .map(|location| same_dir(Path::new(unquote(&location)), &dir))
            .unwrap_or(false);
        if !registered {
            return Err("The installer finished, but Windows doesn’t list Invid.au as installed in that folder.".into());
        }

        let mut warnings = Vec::new();
        // Only remove a shortcut this install created; one the user already had stays.
        if !options.shortcut && !link_existed {
            if let Some(link) = link.filter(|link| link.exists()) {
                if fs::remove_file(&link).is_err() {
                    warnings.push("Setup couldn’t remove the desktop shortcut.".to_string());
                }
            }
        }
        if set_open_at_sign_in(&exe, options.startup).is_err() {
            warnings.push(if options.startup {
                "Setup couldn’t set Invid.au to open when you sign in. Turn it on in Message settings."
            } else {
                "Setup couldn’t turn off opening when you sign in. Turn it off in Message settings."
            }.to_string());
        }
        report(session, Some(99), None);
        Ok((exe, (!warnings.is_empty()).then(|| warnings.join(" "))))
    }

    fn is_elevated() -> bool {
        // SAFETY: standard token query on our own process; the handle is closed.
        unsafe {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                return false;
            }
            let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
            let mut size = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                (&mut elevation as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut size,
            );
            CloseHandle(token);
            ok != 0 && elevation.TokenIsElevated != 0
        }
    }

    /// Starts the installed app on its own. Setup runs as the user (asInvoker),
    /// so a direct start is not elevated; if someone ran setup as
    /// administrator, Explorer starts the app as the signed-in user instead,
    /// as the template's RunAsUser does.
    pub fn launch(exe: &Path) -> Result<(), String> {
        if !exe.is_file() {
            return Err(format!("{} is missing.", exe.display()));
        }
        let result = if is_elevated() {
            let windows = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
            Command::new(windows.join("explorer.exe")).arg(exe).spawn()
        } else {
            let mut command = Command::new(exe);
            if let Some(dir) = exe.parent() {
                command.current_dir(dir);
            }
            command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).spawn()
        };
        result.map(|_| ()).map_err(|error| format!("Couldn’t start Invid.au: {error}"))
    }

    /// Starts a hidden cmd.exe that waits about three seconds, for WebView2's
    /// processes to exit, then deletes `dir`. Any path that cmd could read as
    /// more than one quoted folder is left alone.
    pub fn remove_after_exit(dir: &Path) {
        let text = dir.display().to_string();
        if !dir.is_absolute() || !dir.is_dir() || text.contains(['"', '%', '\n', '\r']) {
            return;
        }
        let windows = std::env::var_os("WINDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let _ = Command::new(windows.join("System32").join("cmd.exe"))
            .raw_arg(format!("/d /c ping -n 4 127.0.0.1 >nul & rmdir /s /q \"{text}\""))
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    /// Removes installers unpacked by an earlier setup that was stopped before
    /// it could delete its own. Only ones over an hour old, so another setup
    /// running now keeps its file; one still running is locked anyway.
    fn remove_stale_payloads() {
        let Ok(entries) = fs::read_dir(std::env::temp_dir()) else { return };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("invid-desktop-") && name.ends_with("-installer.exe")) {
                continue;
            }
            let old = entry
                .metadata()
                .and_then(|meta| meta.modified())
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|age| age > Duration::from_secs(60 * 60));
            if old {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    pub fn open_url(url: &str) -> Result<(), String> {
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Lets the window run on other systems for layout work; nothing installs there.
#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    use crate::{Existing, InstallOptions, Session};

    pub fn free_bytes(_dir: &Path) -> Option<u64> {
        None
    }

    pub fn existing() -> Option<Existing> {
        None
    }

    pub fn run(_session: &Session, _options: &InstallOptions, _desktop: Option<PathBuf>) -> Result<(PathBuf, Option<String>), String> {
        Err("Invid.au Setup installs on Windows only.".into())
    }

    pub fn launch(_exe: &Path) -> Result<(), String> {
        Err("Invid.au Setup installs on Windows only.".into())
    }

    pub fn remove_after_exit(_dir: &Path) {}

    pub fn open_url(url: &str) -> Result<(), String> {
        let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(opener).arg(url).spawn().map(|_| ()).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::relation;

    #[test]
    fn compares_versions() {
        assert_eq!(relation("0.2.2", "0.2.3"), "older");
        assert_eq!(relation("0.2.3", "0.2.3"), "same");
        assert_eq!(relation("0.10.0", "0.2.3"), "newer");
        assert_eq!(relation("", "0.2.3"), "older");
    }
}
