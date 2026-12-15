use super::{Installation, Package, Restart, Staged, VERSION, verify};
use invid_update::desktop::STAGE_PREFIX;
use std::{
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use windows_registry::CURRENT_USER;

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop";
const EXE: &str = "invid-desktop-app.exe";
const STAGE: &str = "INVID_WINDOWS_UPDATE_STAGE";

fn ordinary(path: &Path, directory: bool) -> bool {
    path.symlink_metadata().is_ok_and(|meta| {
        meta.file_attributes() & 0x400 == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            }
    })
}

pub(super) fn detect() -> Option<Installation> {
    let registration = CURRENT_USER.open(KEY).ok()?;
    if registration.get_u32("InvidNative").ok()? != 1
        || registration.get_string("DisplayVersion").ok()? != VERSION
    {
        return None;
    }
    let location = registration.get_string("InstallLocation").ok()?;
    let location = PathBuf::from(
        location
            .strip_prefix('"')
            .and_then(|path| path.strip_suffix('"'))
            .unwrap_or(&location),
    );
    if !location.is_absolute() || !ordinary(&location, true) {
        return None;
    }
    let registered = location.join(EXE);
    let executable = env::current_exe().ok()?;
    if !ordinary(&registered, false)
        || !ordinary(&location.join("uninstall.exe"), false)
        || registered.canonicalize().ok()? != executable.canonicalize().ok()?
    {
        return None;
    }
    cleanup_previous_stage();
    Some(Installation {
        package: Package::Windows,
        executable,
    })
}

pub(super) fn install(installation: &Installation, staged: Staged) -> io::Result<Restart> {
    if detect().is_none_or(|current| current.executable != installation.executable) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let path = staged.path();
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    verify(&staged, &path)?;
    Command::new(&path)
        .args(["/P", "/UPDATE", "/R"])
        .current_dir(directory)
        .env(STAGE, directory)
        .spawn()?;
    staged.keep();
    Ok(Restart::Setup)
}

fn cleanup_previous_stage() {
    let Some(stage) = env::var_os(STAGE).map(PathBuf::from) else {
        return;
    };
    if !stage.is_absolute()
        || !ordinary(&stage, true)
        || stage
            .file_name()
            .and_then(|name| name.to_str())
            .is_none_or(|name| !name.starts_with(STAGE_PREFIX))
        || stage.parent() != env::temp_dir().canonicalize().ok().as_deref()
    {
        return;
    }
    // Setup can still be closing when the new app starts. Delete only the
    // file we named and the directory if it is empty.
    std::thread::spawn(move || {
        let installer = stage.join(Package::Windows.staging_name());
        for _ in 0..40 {
            if !ordinary(&stage, true) || !ordinary(&installer, false) {
                return;
            }
            if fs::remove_file(&installer).is_ok() {
                let _ = fs::remove_dir(stage);
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}
