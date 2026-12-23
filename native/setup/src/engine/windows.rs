//! Windows: the registry, processes, shortcuts and folders.
use super::{
    Host,
    rules::{APP, APPROVED, Folders, KEY, OLD_KEY, RUN_KEY, Registration, SCHEME_KEY, UNINSTALLER},
};
use crate::PRODUCT;
use std::{
    env,
    io::{self, BufRead, BufReader, ErrorKind, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        Storage::FileSystem::{GetDiskFreeSpaceExW, MOVE_FILE_FLAGS, MoveFileExW},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Environment::GetCommandLineW,
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_SYNCHRONIZE,
                WaitForSingleObject,
            },
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, FOLDERID_RoamingAppData,
            IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath, ShellLink,
        },
    },
    core::{GUID, HSTRING, Interface},
};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE, Type};

const KEY_WOW64_64KEY: u32 = 0x0100;
const KEY_WOW64_32KEY: u32 = 0x0200;
const FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// The app's own sign-in entry: `integration/windows.rs` in the shell.
const HIDDEN: &str = "--hidden";
const ENABLED: &[u8; 12] = &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// Where the uninstaller's temporary copies go, in the temporary folder.
pub const COPY_DIR: &str = "invid-uninstall-";

fn optional<T>(value: windows_registry::Result<T>) -> io::Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code().0 == FILE_NOT_FOUND => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// A string value, empty when missing, as NSIS's `ReadRegStr` read it.
fn string(key: &Key, name: &str) -> io::Result<String> {
    Ok(optional(key.get_string(name))?.unwrap_or_default())
}

fn known(folder: &GUID) -> io::Result<PathBuf> {
    // SAFETY: a valid folder ID, and no token: the current user. The shell
    // allocates the string; it is copied, then freed as documented.
    unsafe {
        let path = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None)?;
        let text = path.to_string();
        CoTaskMemFree(Some(path.0 as _));
        Ok(PathBuf::from(text.map_err(|_| ErrorKind::InvalidData)?))
    }
}

/// COM for this thread, for the length of one shortcut call.
struct Com(bool);

impl Com {
    fn new() -> Self {
        // SAFETY: balanced by `drop` when it succeeded. A thread that set up
        // COM another way already has it.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: matches the successful `CoInitializeEx` above.
            unsafe { CoUninitialize() };
        }
    }
}

fn shell_link() -> io::Result<IShellLinkW> {
    // SAFETY: COM is set up on this thread by the caller's `Com`.
    Ok(unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }?)
}

/// Registers `invid:` links to the app in `dir`.
fn register_links(dir: &str) -> io::Result<()> {
    let command = super::rules::link_command(dir).ok_or(ErrorKind::InvalidInput)?;
    let key = CURRENT_USER.create(SCHEME_KEY)?;
    key.set_string("", "URL:Invid")?;
    key.set_string("URL Protocol", "")?;
    key.create(r"shell\open\command")?.set_string("", command)?;
    Ok(())
}

/// Removes that, unless the links open something else now.
fn unregister_links() -> io::Result<()> {
    let location = match optional(CURRENT_USER.options().read().open(KEY))? {
        Some(key) => string(&key, "InstallLocation")?,
        None => return Ok(()),
    };
    let path = format!(r"{SCHEME_KEY}\shell\open\command");
    let command = match optional(CURRENT_USER.options().read().open(path))? {
        Some(key) => string(&key, "")?,
        None => return Ok(()),
    };
    let ours = super::rules::link_command(super::rules::unquote(&location));
    if ours.is_some_and(|ours| ours.eq_ignore_ascii_case(&command)) {
        optional(CURRENT_USER.remove_tree(SCHEME_KEY))?;
    }
    Ok(())
}

pub struct System;

impl Host for System {
    fn folders(&self) -> io::Result<Folders> {
        Ok(Folders {
            local: known(&FOLDERID_LocalAppData)?,
            roaming: known(&FOLDERID_RoamingAppData)?,
            programs: known(&FOLDERID_Programs)?,
            desktop: known(&FOLDERID_Desktop)?,
        })
    }

    fn registration(&self) -> io::Result<Registration> {
        let mut registration = Registration::default();
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            if let Some(key) = optional(LOCAL_MACHINE.options().read().access(view).open(KEY))? {
                registration.machine |= !string(&key, "InstallLocation")?.is_empty()
                    || !string(&key, "DisplayVersion")?.is_empty();
            }
        }
        if let Some(key) = optional(CURRENT_USER.options().read().open(KEY))? {
            registration.version = string(&key, "DisplayVersion")?;
            registration.location = string(&key, "InstallLocation")?;
            registration.binary = string(&key, "MainBinaryName")?;
            registration.marker = match optional(key.get_type("InvidNative"))? {
                Some(Type::U32) => Some(key.get_u32("InvidNative")?),
                _ => None,
            };
            registration.entries = key.values()?.any(|(name, _)| !name.is_empty())
                || key.keys()?.next().is_some()
                || !string(&key, "")?.is_empty();
        }
        if let Some(key) = optional(CURRENT_USER.options().read().open(OLD_KEY))? {
            registration.legacy = !string(&key, "")?.is_empty();
        }
        if let Some(key) = optional(CURRENT_USER.options().read().open(RUN_KEY))? {
            registration.run = !string(&key, PRODUCT)?.is_empty();
        }
        Ok(registration)
    }

    fn register(&self, dir: &Path) -> io::Result<()> {
        let dir = dir.to_str().ok_or(ErrorKind::InvalidInput)?;
        let key = CURRENT_USER.create(KEY)?;
        key.set_string("DisplayName", PRODUCT)?;
        key.set_string("InstallLocation", format!("\"{dir}\""))?;
        key.set_string("MainBinaryName", APP)?;
        key.set_string("UninstallString", format!("\"{dir}\\{UNINSTALLER}\""))?;
        key.set_u32("NoModify", 1)?;
        key.set_u32("NoRepair", 1)?;
        // The app does this too when it starts, so failing here is no reason
        // to undo the install.
        let _ = register_links(dir);
        Ok(())
    }

    fn set_marker(&self) -> io::Result<()> {
        Ok(CURRENT_USER.create(KEY)?.set_u32("InvidNative", 1)?)
    }

    fn set_version(&self, version: &str) -> io::Result<()> {
        Ok(CURRENT_USER
            .create(KEY)?
            .set_string("DisplayVersion", version)?)
    }

    fn remove_marker(&self) -> io::Result<()> {
        let key = CURRENT_USER.options().read().write().open(KEY)?;
        optional(key.remove_value("InvidNative"))?;
        Ok(())
    }

    fn unregister(&self) -> io::Result<()> {
        // Links to an app that is gone only fail; the rest must still go.
        let _ = unregister_links();
        optional(CURRENT_USER.remove_tree(KEY))?;
        Ok(())
    }

    fn set_startup(&self, exe: Option<&Path>) -> io::Result<()> {
        let Some(exe) = exe else {
            optional(
                CURRENT_USER
                    .options()
                    .write()
                    .open(RUN_KEY)
                    .and_then(|key| key.remove_value(PRODUCT)),
            )?;
            return Ok(());
        };
        let exe = exe
            .to_str()
            .filter(|path| !path.contains('"'))
            .ok_or(ErrorKind::InvalidInput)?;
        let run = CURRENT_USER.create(RUN_KEY)?;
        if let Some(key) = optional(CURRENT_USER.options().write().open(APPROVED))? {
            key.set_bytes(PRODUCT, Type::Bytes, ENABLED)?;
        }
        run.set_string(PRODUCT, format!("\"{exe}\" {HIDDEN}"))?;
        Ok(())
    }

    fn app_running(&self) -> io::Result<bool> {
        // SAFETY: the snapshot handle is closed below; the entry is plain
        // data with its size set, as the API requires.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?;
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut found = false;
            let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
            while more && !found {
                let name = &entry.szExeFile;
                let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
                found = String::from_utf16_lossy(&name[..len]).eq_ignore_ascii_case(APP);
                more = Process32NextW(snapshot, &mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
            Ok(found)
        }
    }

    fn shortcut(&self, link: &Path, target: &Path) -> io::Result<()> {
        let _com = Com::new();
        let shortcut = shell_link()?;
        // SAFETY: COM calls on a live object with owned strings.
        unsafe {
            shortcut.SetPath(&HSTRING::from(target))?;
            if let Some(dir) = target.parent() {
                shortcut.SetWorkingDirectory(&HSTRING::from(dir))?;
            }
            shortcut
                .cast::<IPersistFile>()?
                .Save(&HSTRING::from(link), true)?;
        }
        Ok(())
    }

    fn shortcut_target(&self, link: &Path) -> io::Result<PathBuf> {
        let _com = Com::new();
        let shortcut = shell_link()?;
        let mut path = [0u16; 32768];
        // SAFETY: COM calls on a live object; the buffer's length is passed
        // with it, and the find data is optional.
        unsafe {
            shortcut
                .cast::<IPersistFile>()?
                .Load(&HSTRING::from(link), STGM_READ)?;
            shortcut.GetPath(&mut path, std::ptr::null_mut(), 0)?;
        }
        let len = path.iter().position(|&c| c == 0).unwrap_or(path.len());
        Ok(PathBuf::from(String::from_utf16_lossy(&path[..len])))
    }

    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        let mut free = 0u64;
        // SAFETY: an owned path and one output the call fills in.
        unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir), Some(&mut free), None, None) }.ok()?;
        Some(free)
    }

    fn start(&self, exe: &Path, args: &[&str]) -> io::Result<()> {
        // A program started by an elevated setup would be elevated too.
        // Explorer starts it as the signed-in user, without arguments: the
        // app then offers its own first-run screen.
        if elevated() {
            let windows =
                env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
            Command::new(windows.join("explorer.exe"))
                .arg(exe)
                .spawn()?;
            return Ok(());
        }
        let mut command = Command::new(exe);
        command
            .args(args)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        if let Some(dir) = exe.parent() {
            command.current_dir(dir);
        }
        command.spawn()?;
        Ok(())
    }

    fn open_url(&self, url: &str) {
        let _ = Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn();
    }
}

fn elevated() -> bool {
    // SAFETY: a token query on this process; the handle is closed.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elevation.TokenIsElevated != 0
    }
}

/// The whole command line, as typed: `/D=` may hold unquoted spaces.
pub fn command_line() -> String {
    // SAFETY: Windows keeps this string for the life of the process.
    unsafe { GetCommandLineW().to_string() }.unwrap_or_default()
}

/// Renames without replacing anything already at `to`, as NSIS's `Rename`.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    // SAFETY: two owned paths; no flags, so an existing target fails.
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), MOVE_FILE_FLAGS(0)) }?;
    Ok(())
}

/// Starts the uninstaller's copy and returns the exit code it reports.
pub fn run_copy(copy: &Path, arguments: &str) -> io::Result<i32> {
    let mut child = Command::new(copy)
        .raw_arg(arguments)
        .current_dir(env::temp_dir())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        BufReader::new(out).read_line(&mut line)?;
    }
    match line.trim().parse() {
        Ok(code) => Ok(code),
        Err(_) => Ok(child.wait()?.code().unwrap_or(1)),
    }
}

/// The copy tells its original how the uninstall went.
pub fn report(code: i32) {
    let mut out = io::stdout();
    let _ = writeln!(out, "{code}");
    let _ = out.flush();
}

/// The original uninstaller, which the copy waits for.
pub struct Process(Option<HANDLE>);

impl Process {
    pub fn open(pid: u32) -> Self {
        // SAFETY: a plain open; the handle is closed on drop.
        Self(unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.ok())
    }

    pub fn wait(&self, limit: Duration) {
        if let Some(handle) = self.0 {
            // SAFETY: a handle this value owns.
            unsafe { WaitForSingleObject(handle, limit.as_millis() as u32) };
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Some(handle) = self.0 {
            // SAFETY: closed once, here.
            let _ = unsafe { CloseHandle(handle) };
        }
    }
}

/// A running program can't delete itself: a hidden command prompt removes
/// the copy and its folder a few seconds after this process exits. Only a
/// copy in its own folder in the temporary folder, with a path the command
/// prompt reads as one name.
pub fn remove_later(copy: &Path) {
    let Some(dir) = copy.parent() else {
        return;
    };
    let ours = dir.parent() == Some(env::temp_dir().as_path())
        && dir
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(COPY_DIR));
    let text = copy.display().to_string();
    if !ours || text.contains(['"', '%', '\r', '\n']) {
        return;
    }
    let windows = env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let _ = Command::new(windows.join("System32").join("cmd.exe"))
        .raw_arg(format!(
            "/d /c ping -n 4 127.0.0.1 >nul & del /f /q \"{text}\" & rmdir \"{}\"",
            dir.display()
        ))
        .current_dir(env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
