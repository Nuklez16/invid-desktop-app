use super::{HIDDEN, PRODUCT_NAME, startup_exe};
use std::io::{self, ErrorKind};
use windows_registry::{CURRENT_USER, Type};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const ENABLED: &[u8; 12] = &[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
const FILE_NOT_FOUND: i32 = 0x8007_0002_u32 as i32;

/// `invid:` links, as setup registers them for a new install
/// (`setup/src/engine/rules.rs`).
const SCHEME: &str = r"Software\Classes\invid";

fn optional<T>(value: windows_registry::Result<T>) -> io::Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.code().0 == FILE_NOT_FOUND => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn enabled() -> io::Result<bool> {
    let command = optional(
        CURRENT_USER
            .open(RUN)
            .and_then(|key| key.get_string(PRODUCT_NAME)),
    )?;
    if command.is_none_or(|cmd| cmd.trim().is_empty()) {
        return Ok(false);
    }
    let approved = optional(
        CURRENT_USER
            .open(APPROVED)
            .and_then(|key| key.get_value(PRODUCT_NAME)),
    )?;
    // Task Manager records a nonzero FILETIME in the last eight bytes when
    // disabled. Match the bridge's interpretation of absent or short values.
    Ok(approved.is_none_or(|state| {
        state.len() < 8 || state[state.len() - 8..].iter().all(|byte| *byte == 0)
    }))
}

pub(super) fn set(enabled: bool) -> io::Result<()> {
    if !enabled {
        optional(
            CURRENT_USER
                .options()
                .write()
                .open(RUN)
                .and_then(|key| key.remove_value(PRODUCT_NAME)),
        )?;
        return Ok(());
    }

    let exe = startup_exe()?;
    let exe = exe
        .to_str()
        .filter(|path| !path.contains('"'))
        .ok_or(ErrorKind::InvalidInput)?;
    let run = CURRENT_USER.create(RUN)?;
    if let Some(key) = optional(CURRENT_USER.options().write().open(APPROVED))? {
        key.set_bytes(PRODUCT_NAME, Type::Bytes, ENABLED)?;
    }
    run.set_string(PRODUCT_NAME, format!("\"{exe}\" {HIDDEN}"))?;
    Ok(())
}

/// Makes `invid:` links open this app, for installs made before setup did
/// so. Writes only when something else is there. Call only from the
/// installed app.
pub(super) fn register_links() -> io::Result<()> {
    let exe = startup_exe()?;
    let exe = exe
        .to_str()
        .filter(|path| !path.contains('"'))
        .ok_or(ErrorKind::InvalidInput)?;
    let command = format!("\"{exe}\" \"%1\"");
    let open = format!(r"{SCHEME}\shell\open\command");
    let value = |path: &str, name: &str| {
        optional(CURRENT_USER.open(path).and_then(|key| key.get_string(name)))
    };
    if value(SCHEME, "URL Protocol")?.is_some() && value(&open, "")? == Some(command.clone()) {
        return Ok(());
    }
    let key = CURRENT_USER.create(SCHEME)?;
    key.set_string("", "URL:Invid")?;
    key.set_string("URL Protocol", "")?;
    CURRENT_USER.create(&open)?.set_string("", command)?;
    Ok(())
}
