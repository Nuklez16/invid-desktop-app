//! Adopt an owned 1.0.0 handoff when the desktop login uses umask 002.
use super::{LIMIT, decode, handoff};
use rustix::fs::{Dir, Mode, OFlags, fchmod, open, openat};
use std::{
    fs::{File, Metadata},
    io::{self, ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::Path,
};

const GROUP_WRITE: u32 = 0o020;
const OTHER_WRITE: u32 = 0o002;

pub(super) fn secure_bridge_directory(path: &Path) -> io::Result<()> {
    if path.symlink_metadata()?.mode() & GROUP_WRITE == 0 {
        return Ok(());
    }
    let dir = File::from(open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let owner = rustix::process::geteuid().as_raw();
    let original = dir.metadata()?;
    if original.uid() != owner || original.mode() & OTHER_WRITE != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    if original.mode() & GROUP_WRITE == 0 {
        // An overlapping startup already tightened the directory.
        return Ok(());
    }

    require_bridge_only(&dir)?;
    let envelope = bridge_file(&dir, owner)?;
    let envelope_metadata = envelope.metadata()?;
    let mut sealed = Vec::new();
    envelope.take(LIMIT + 1).read_to_end(&mut sealed)?;
    if sealed.len() as u64 != envelope_metadata.len() {
        return Err(ErrorKind::InvalidData.into());
    }
    // Validate against the original account's keyring before any mutation.
    decode(sealed)?;

    let current = dir.metadata()?;
    if current.uid() != owner
        || current.mode() & OTHER_WRITE != 0
        || !same_file(&original, &path.symlink_metadata()?)
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    fchmod(
        &dir,
        Mode::from_bits_truncate(current.mode() & !GROUP_WRITE),
    )?;
    require_bridge_only(&dir)?;
    if !same_file(&envelope_metadata, &bridge_file(&dir, owner)?.metadata()?)
        || !same_file(&original, &path.symlink_metadata()?)
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

fn require_bridge_only(dir: &File) -> io::Result<()> {
    for entry in Dir::read_from(dir)? {
        if entry?.file_name().to_bytes().starts_with(b"native-") {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

fn bridge_file(dir: &File, owner: u32) -> io::Result<File> {
    let file = File::from(openat(
        dir,
        handoff::FILE,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != owner
        || metadata.nlink() != 1
        || metadata.mode() & (GROUP_WRITE | OTHER_WRITE) != 0
        || metadata.len() > LIMIT
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

fn same_file(first: &Metadata, second: &Metadata) -> bool {
    first.dev() == second.dev() && first.ino() == second.ino()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::{NATIVE, NativeProfile, profile_lock};
    use std::{
        fs::{self, Permissions},
        os::unix::fs::{PermissionsExt, symlink},
    };

    fn chmod(path: &Path, mode: u32) {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn refuses_unsafe_directories_and_existing_native_data() {
        let temporary = tempfile::tempdir().unwrap();
        let profile = temporary.path().join("profile");
        let alias = temporary.path().join("alias");
        fs::create_dir(&profile).unwrap();
        chmod(&profile, 0o777);
        assert!(secure_bridge_directory(&profile).is_err());
        assert_eq!(profile.metadata().unwrap().mode() & 0o777, 0o777);

        chmod(&profile, 0o775);
        symlink(&profile, &alias).unwrap();
        assert!(secure_bridge_directory(&alias).is_err());
        assert!(secure_bridge_directory(&profile).is_err());

        let original = temporary.path().join("original");
        fs::write(&original, b"keep").unwrap();
        let handoff = profile.join(handoff::FILE);
        symlink(&original, &handoff).unwrap();
        assert!(secure_bridge_directory(&profile).is_err());
        fs::remove_file(&handoff).unwrap();
        fs::hard_link(&original, &handoff).unwrap();
        assert!(secure_bridge_directory(&profile).is_err());
        fs::remove_file(&handoff).unwrap();

        fs::write(&handoff, b"sealed").unwrap();
        chmod(&handoff, 0o660);
        assert!(secure_bridge_directory(&profile).is_err());
        chmod(&handoff, 0o600);
        let dir = File::open(&profile).unwrap();
        assert!(bridge_file(&dir, dir.metadata().unwrap().uid().wrapping_add(1)).is_err());
        fs::write(profile.join(NATIVE), b"existing native profile").unwrap();
        assert!(secure_bridge_directory(&profile).is_err());
        assert!(profile_lock(&profile).is_err());
        assert_eq!(profile.metadata().unwrap().mode() & 0o777, 0o775);
        assert_eq!(
            fs::read(profile.join(NATIVE)).unwrap(),
            b"existing native profile"
        );
        assert_eq!(fs::read(original).unwrap(), b"keep");
    }

    #[test]
    #[ignore = "requires a private unlocked Secret Service"]
    fn authentic_bridge_handoff_can_be_opened_after_fixing_umask_002() {
        let temporary = tempfile::tempdir().unwrap();
        let profile = temporary.path();
        let mut plain =
            br#"{"schema":1,"source":"1.0.0","preferences":{},"records":[],"packs":[]}"#.to_vec();
        let sealed = handoff::seal(&mut plain).unwrap();
        let path = profile.join(handoff::FILE);
        fs::write(&path, &*sealed).unwrap();
        chmod(&path, 0o600);
        chmod(profile, 0o775);
        assert!(profile_lock(profile).is_err());

        let mut corrupted = sealed.to_vec();
        *corrupted.last_mut().unwrap() ^= 1;
        fs::write(&path, corrupted).unwrap();
        assert!(secure_bridge_directory(profile).is_err());
        assert_eq!(profile.metadata().unwrap().mode() & 0o777, 0o775);
        fs::write(&path, &*sealed).unwrap();

        secure_bridge_directory(profile).unwrap();
        assert_eq!(profile.metadata().unwrap().mode() & 0o777, 0o755);
        let opened = NativeProfile::open(profile).unwrap();
        assert!(!opened.is_unconfigured());
        assert_eq!(fs::read(path).unwrap(), *sealed);
        assert_eq!(fs::read(profile.join(NATIVE)).unwrap(), *sealed);
    }
}
