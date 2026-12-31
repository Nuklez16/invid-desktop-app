//! A profile's folder, and what its files are sealed with: the system's own
//! protection, as the app's are, or a key file beside them, for programs on
//! machines without a desktop. A profile keeps the one it was made with.
use crate::migration::exists;
use invid_devices::sealing::{KeyFile, Protection};
use std::{
    io::{self, ErrorKind},
    ops::Deref,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

/// The key file's name, in the profile's folder.
pub const KEY_FILE: &str = "native-profile.key";
const LOCK: &str = crate::migration::LOCK;

/// What to open a profile with ([`NativeProfile::open_with`]).
///
/// [`NativeProfile::open_with`]: crate::migration::NativeProfile::open_with
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStore {
    /// DPAPI on Windows, the desktop's keyring on Linux: the app's.
    System,
    /// [`KEY_FILE`], which only the user running the program can read. Anyone
    /// who can read it can open the profile.
    File,
}

#[derive(Clone)]
pub(crate) struct Vault {
    folder: PathBuf,
    protection: Protection,
}

impl Vault {
    /// With the system's protection. Refuses a folder with a key file, which
    /// another program's profile is sealed with.
    pub(crate) fn system(folder: &Path) -> io::Result<Self> {
        if exists(&folder.join(KEY_FILE))? {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "this profile is sealed with a key file",
            ));
        }
        Ok(Self {
            folder: folder.to_owned(),
            protection: Protection::System,
        })
    }

    /// With the folder's key file, and whether nothing was sealed with it
    /// yet. A key is made only in a folder without anything of a profile: a
    /// lost key is an error, as what it sealed can't be opened again. The
    /// caller holds the profile's lock.
    pub(crate) fn file(folder: &Path) -> io::Result<(Self, bool)> {
        let path = folder.join(KEY_FILE);
        let fresh = !holds_a_profile(folder)?;
        let key = if exists(&path)? {
            KeyFile::open(&path)?
        } else if fresh {
            let key = KeyFile::create(&path)?;
            #[cfg(unix)]
            std::fs::File::open(folder)?.sync_all()?;
            key
        } else {
            return Err(io::Error::new(
                ErrorKind::NotFound,
                format!("this profile has no key file ({KEY_FILE})"),
            ));
        };
        let vault = Self {
            folder: folder.to_owned(),
            protection: Protection::File(key),
        };
        Ok((vault, fresh))
    }

    /// A folder within this one, sealed the same way.
    pub(crate) fn within(&self, name: &str) -> Self {
        Self {
            folder: self.folder.join(name),
            protection: self.protection.clone(),
        }
    }

    pub(crate) fn protection(&self) -> &Protection {
        &self.protection
    }

    pub(crate) fn seal(&self, plain: &mut [u8], domain: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        self.protection.protect(plain, &mut domain.to_vec(), true)
    }

    pub(crate) fn unseal(
        &self,
        sealed: &mut [u8],
        domain: &[u8],
    ) -> io::Result<Zeroizing<Vec<u8>>> {
        self.protection.protect(sealed, &mut domain.to_vec(), false)
    }
}

impl Deref for Vault {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.folder
    }
}

impl AsRef<Path> for Vault {
    fn as_ref(&self) -> &Path {
        &self.folder
    }
}

/// Whether the folder has anything a profile keeps, besides its lock and key.
/// Other files, such as a program's own settings, don't count.
fn holds_a_profile(folder: &Path) -> io::Result<bool> {
    for entry in folder.read_dir()? {
        let name = entry?.file_name();
        let name = name.to_string_lossy();
        let kept = name.starts_with("native-") || name.ends_with(".sealed");
        if kept && name != LOCK && name != KEY_FILE {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::migration::NativeProfile;
    use std::fs;

    fn open(folder: &Path) -> io::Result<NativeProfile> {
        NativeProfile::open_with(folder, KeyStore::File)
    }

    /// Why a profile didn't open.
    fn refused(result: io::Result<NativeProfile>) -> ErrorKind {
        result.err().expect("a refusal").kind()
    }

    #[test]
    fn a_profile_with_a_key_file_keeps_everything() {
        let dir = tempfile::tempdir().unwrap();
        // Made by opening it, beside what the program itself keeps there.
        let root = dir.path().join("state/bot");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("config.toml"), b"mine").unwrap();
        let profile = open(&root).unwrap();
        assert!(profile.is_unconfigured());
        // Only one program has it open.
        assert_eq!(refused(open(&root)), ErrorKind::WouldBlock);
        let server = profile.add_server("voice.example", "Home").unwrap();
        let device = profile.device(server, 7).unwrap();
        assert_eq!(device.verify().unwrap().len(), 16);
        profile
            .save_epochs(vec![("a\0text".into(), Zeroizing::new("epoch".into()))])
            .unwrap();
        profile
            .save_pins(vec![("a\0pin".into(), serde_json::json!("pinned"))])
            .unwrap();
        profile.save_details_open(false).unwrap();
        drop(profile);

        let profile = open(&root).unwrap();
        assert_eq!(profile.server_names(), ["Home"]);
        // The same device, which still signs.
        let again = profile.device(server, 7).unwrap();
        assert_eq!(again.bundle.device_id, device.bundle.device_id);
        again.verify().unwrap();
        assert_eq!(*profile.epoch_slots("a").unwrap()["a\0text"], "epoch");
        assert_eq!(profile.pin_slots("a").unwrap()["a\0pin"], "pinned");
        assert!(!profile.details_open());
        drop(profile);
        for entry in root.read_dir().unwrap() {
            let entry = entry.unwrap();
            let bytes = fs::read(entry.path()).unwrap();
            for plain in ["voice.example", "epoch", "pinned"] {
                let found = bytes.windows(plain.len()).any(|w| w == plain.as_bytes());
                assert!(!found, "{plain} in {:?}", entry.file_name());
            }
        }
    }

    #[test]
    fn a_folder_that_is_missing_is_made_private() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("a/b");
        open(&root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(root.metadata().unwrap().mode() & 0o777, 0o700);
            let key = root.join(KEY_FILE).metadata().unwrap();
            assert_eq!(key.mode() & 0o777, 0o600);
        }
        assert_eq!(
            refused(open(Path::new("relative"))),
            ErrorKind::InvalidInput
        );
        assert!(!Path::new("relative").exists());
    }

    #[test]
    fn a_lost_or_changed_key_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (root, key) = (dir.path(), dir.path().join(KEY_FILE));
        open(root).unwrap();
        let kept = fs::read(&key).unwrap();
        fs::remove_file(&key).unwrap();
        assert_eq!(refused(open(root)), ErrorKind::NotFound);
        assert!(!key.exists());
        // Another profile's key opens nothing here.
        let other = tempfile::tempdir().unwrap();
        open(other.path()).unwrap();
        fs::copy(other.path().join(KEY_FILE), &key).unwrap();
        assert_eq!(refused(open(root)), ErrorKind::InvalidData);
        fs::write(&key, kept).unwrap();
        open(root).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&key, PermissionsExt::from_mode(0o644)).unwrap();
            assert_eq!(refused(open(root)), ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn a_first_start_cut_short_is_taken_up_again() {
        let dir = tempfile::tempdir().unwrap();
        KeyFile::create(&dir.path().join(KEY_FILE)).unwrap();
        open(dir.path()).unwrap();
        open(dir.path()).unwrap();
    }

    #[test]
    fn neither_way_opens_the_other_s_profile() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).unwrap();
        assert_eq!(
            refused(NativeProfile::open(dir.path())),
            ErrorKind::PermissionDenied
        );
        // Nor with its key file gone, or put where the app's profile is.
        fs::remove_file(dir.path().join(KEY_FILE)).unwrap();
        assert!(NativeProfile::open(dir.path()).is_err());
        for name in ["native-first-run-v1.sealed", "native-profile-v1.sealed"] {
            let app = tempfile::tempdir().unwrap();
            fs::write(app.path().join(name), [1; 64]).unwrap();
            assert_eq!(refused(open(app.path())), ErrorKind::NotFound);
            KeyFile::create(&app.path().join(KEY_FILE)).unwrap();
            assert_eq!(refused(open(app.path())), ErrorKind::InvalidData);
            assert_eq!(fs::read(app.path().join(name)).unwrap(), [1; 64]);
        }
        let app = tempfile::tempdir().unwrap();
        fs::write(app.path().join("handoff-v1.sealed"), [1; 64]).unwrap();
        assert_eq!(refused(open(app.path())), ErrorKind::NotFound);
    }
}
