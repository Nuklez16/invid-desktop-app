//! The bridge runs inside the existing profile. Only the OS-protected envelope
//! reaches disk. Do not log the request, decrypted records or keyring errors.
use invid_engine::handoff::{self, FILE, MAX};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use tauri::{
    Manager, WebviewWindow,
    ipc::{InvokeBody, Request},
};
use zeroize::Zeroizing;

fn save(dir: &Path, plain: &mut [u8]) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let sealed = handoff::seal(plain)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(&sealed)?;
    temp.as_file().sync_all()?;
    let mut check = Zeroizing::new(fs::read(temp.path())?);
    if handoff::open(&mut check)?.as_slice() != plain {
        return Err(io::ErrorKind::InvalidData.into());
    }
    temp.persist(dir.join(FILE)).map_err(|e| e.error)?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[tauri::command]
pub async fn stage_handoff(window: WebviewWindow, request: Request<'_>) -> Result<(), ()> {
    if window.label() != "main" {
        return Err(());
    }
    let InvokeBody::Raw(body) = request.body() else {
        return Err(());
    };
    if body.is_empty() || body.len() > MAX {
        return Err(());
    }
    let mut bytes = Zeroizing::new(body.clone());
    let dir = window.path().app_data_dir().map_err(|_| ())?;
    tauri::async_runtime::spawn_blocking(move || save(&dir, &mut bytes))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
