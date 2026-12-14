//! First native startup. Acquire the single-instance lock before importing
//! a protected handoff or opening any account. Keep blocking work off the UI.
use invid_engine::handoff::{self, Profile};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::Path,
};

const NATIVE: &str = "native-profile-v1.sealed";
const LIMIT: u64 = handoff::MAX as u64 + 65536;

fn read(path: &Path) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

/// Keep the OS lock for the entire lifetime of the decrypted session.
/// Never unlink the lock file. A second process must lock the same inode,
/// even across an unclean shutdown.
pub struct NativeProfile {
    _profile: Profile,
    servers: crate::Servers,
    _lock: File,
}

impl NativeProfile {
    /// Call before creating a window or starting any connection attempt.
    pub fn open(app_data: &Path) -> io::Result<Self> {
        let lock = profile_lock(app_data)?;
        let (profile, servers) = load_or_import(app_data)?;
        Ok(Self {
            _profile: profile,
            servers,
            _lock: lock,
        })
    }

    /// Only server names cross into the initial GPUI view.
    pub fn server_names(&self) -> impl Iterator<Item = &str> {
        self.servers
            .bookmarks()
            .iter()
            .map(|server| server.name.as_str())
    }
}

fn profile_lock(root: &Path) -> io::Result<File> {
    if !root.is_absolute() || !root.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut opts = File::options();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let meta = root.symlink_metadata()?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o022 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        opts.mode(0o600).custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        if root.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let lock = opts.open(root.join("native-profile.lock"))?;
    let meta = lock.metadata()?;
    if !meta.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.nlink() != 1 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    lock.try_lock()?;
    Ok(lock)
}

fn decode(mut bytes: Vec<u8>) -> io::Result<(Profile, crate::Servers)> {
    let profile = handoff::parse(&handoff::open(&mut bytes)?)?;
    let stored = |key: &str| profile.preferences.get(key).map(String::as_bytes);
    let servers = crate::Servers::read(
        stored("invid.voice.servers").unwrap_or(b"[]"),
        stored("invid.voice.resume"),
    )
    .map_err(|_| ErrorKind::InvalidData)?;
    Ok((profile, servers))
}

/// Load the committed native profile or import a verified 1.0.0 envelope.
/// Only absence of the native file permits import. A locked keyring can
/// also return NotFound, so never use a decryption error to trigger import.
/// The original stays in place for recovery until migration is accepted.
fn load_or_import(app_data: &Path) -> io::Result<(Profile, crate::Servers)> {
    if !app_data.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let target = app_data.join(NATIVE);
    match target.symlink_metadata() {
        Ok(_) => return decode(read(&target)?),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let sealed = read(&app_data.join(handoff::FILE))?;
    let mut tmp = tempfile::NamedTempFile::new_in(app_data)?;
    tmp.write_all(&sealed)?;
    tmp.as_file().sync_all()?;
    let checked = read(tmp.path())?;
    if checked != sealed {
        return Err(ErrorKind::InvalidData.into());
    }
    let profile = decode(checked)?;
    tmp.persist_noclobber(target).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(app_data)?.sync_all()?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn profile_lock_is_exclusive_and_reusable() {
        let dir = tempfile::tempdir().unwrap();
        let first = profile_lock(dir.path()).unwrap();
        assert_eq!(
            profile_lock(dir.path()).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        drop(first);
        assert!(profile_lock(dir.path()).is_ok());
        assert!(NativeProfile::open(dir.path()).is_err());
        assert!(profile_lock(dir.path()).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn lock_rejects_links() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("native-profile.lock");
        let other = dir.path().join("other");
        fs::write(&other, b"preserve").unwrap();
        std::os::unix::fs::symlink(&other, &lock).unwrap();
        assert!(profile_lock(dir.path()).is_err());
        fs::remove_file(&lock).unwrap();
        fs::hard_link(&other, &lock).unwrap();
        assert!(profile_lock(dir.path()).is_err());
        assert_eq!(fs::read(other).unwrap(), b"preserve");
    }

    #[test]
    fn bridge_required() {
        let dir = tempfile::tempdir().unwrap();
        assert!(NativeProfile::open(dir.path()).is_err());
        fs::create_dir(dir.path().join(handoff::FILE)).unwrap();
        assert!(NativeProfile::open(dir.path()).is_err());
        assert!(!dir.path().join(NATIVE).exists());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn protected_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bridge = root.join(handoff::FILE);
        let native = root.join(NATIVE);
        let mut source =
            br#"{"schema":1,"source":"1.0.0","preferences":{"invid.name":"original"},"records":[
            {"store":"devices","slot":"account\u0000device","data":"eyJpZCI6MX0"},
            {"store":"epochs","slot":"archive","data":"eyJpZCI6Mn0"},
            {"store":"pins","slot":"server","data":"eyJpZCI6M30"}
        ],"packs":[]}"#
                .to_vec();
        let mut corrupt = br#"{"schema":1,"source":"1.0.0","preferences":{"invid.voice.servers":"[{}]"},"records":[],"packs":[]}"#.to_vec();
        fs::write(&bridge, handoff::seal(&mut corrupt).unwrap()).unwrap();
        assert!(NativeProfile::open(root).is_err());
        assert!(!native.exists());
        let sealed = handoff::seal(&mut source).unwrap();
        fs::write(&bridge, &sealed).unwrap();
        assert_eq!(
            NativeProfile::open(root).unwrap()._profile.preferences["invid.name"],
            "original"
        );
        let active = NativeProfile::open(root).unwrap();
        assert!(NativeProfile::open(root).is_err());
        drop(active);
        assert!(NativeProfile::open(root).is_ok());
        assert_eq!(read(&native).unwrap(), *sealed);
        fs::remove_file(&bridge).unwrap();
        assert_eq!(
            NativeProfile::open(root).unwrap()._profile.preferences["invid.name"],
            "original"
        );
        let reopened = NativeProfile::open(root).unwrap();
        assert_eq!(reopened._profile.records.len(), 3);
        for (idx, (store, slot)) in [
            (handoff::Store::Devices, "account\0device"),
            (handoff::Store::Epochs, "archive"),
            (handoff::Store::Pins, "server"),
        ]
        .into_iter()
        .enumerate()
        {
            let record = &reopened._profile.records[idx];
            assert!(record.store == store && record.slot == slot);
            assert_eq!(
                record.decode().unwrap().as_slice(),
                format!(r#"{{"id":{}}}"#, idx + 1).as_bytes()
            );
        }
        drop(reopened);
        fs::write(&bridge, &sealed).unwrap();
        let mut modified = sealed.to_vec();
        *modified.last_mut().unwrap() ^= 1;
        fs::write(&native, &modified).unwrap();
        assert!(NativeProfile::open(root).is_err());
        assert_eq!(read(&native).unwrap(), modified);
        fs::write(&native, b"broken").unwrap();
        assert!(NativeProfile::open(root).is_err());
        assert_eq!(read(&native).unwrap(), b"broken");
    }
}
