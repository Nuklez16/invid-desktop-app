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

/// Why the app doesn't open a folder with a key file.
#[derive(Debug)]
struct HasKeyFile;
impl std::fmt::Display for HasKeyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the folder has a key file ({KEY_FILE})")
    }
}
impl std::error::Error for HasKeyFile {}

/// Whether [`KeyStore::System`] was refused because the folder has a key
/// file: it is another program's, and unlocking the keyring won't help.
pub fn has_key_file(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<HasKeyFile>())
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
            return Err(io::Error::new(ErrorKind::PermissionDenied, HasKeyFile));
        }
        Ok(Self {
            folder: folder.to_owned(),
            protection: Protection::System,
        })
    }

    /// With the folder's key file, and whether nothing was sealed with it
    /// yet. A key is made only in a folder without anything of a profile: a
    /// lost key is an error, as what it sealed can't be opened again. There,
    /// a damaged one is replaced. The caller holds the profile's lock.
    pub(crate) fn file(folder: &Path) -> io::Result<(Self, bool)> {
        let path = folder.join(KEY_FILE);
        let fresh = !holds_a_profile(folder)?;
        let key = match KeyFile::open(&path) {
            Ok(key) => key,
            Err(e) if fresh && e.kind() == ErrorKind::NotFound => KeyFile::create(&path)?,
            Err(e) if fresh && e.kind() == ErrorKind::InvalidData => {
                std::fs::remove_file(&path)?;
                KeyFile::create(&path)?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let why = format!("this profile has no key file ({KEY_FILE})");
                return Err(io::Error::new(ErrorKind::NotFound, why));
            }
            Err(e) => return Err(e),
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
    fn an_interrupted_key_write_does_not_cost_the_folder() {
        let whole = {
            let dir = tempfile::tempdir().unwrap();
            open(dir.path()).unwrap();
            fs::read(dir.path().join(KEY_FILE)).unwrap()
        };
        for length in [0, 5, 13, whole.len() - 1] {
            let dir = tempfile::tempdir().unwrap();
            let key = dir.path().join(KEY_FILE);
            KeyFile::create(&key).unwrap();
            // Written into the file, which keeps its mode.
            fs::write(&key, &whole[..length]).unwrap();
            // Nothing was sealed with it: a new key takes its place.
            let made = open(dir.path()).unwrap();
            made.add_server("voice.example", "Home").unwrap();
            drop(made);
            assert_eq!(open(dir.path()).unwrap().server_names(), ["Home"]);
            // Now something is, and the key can't be made up for.
            fs::write(&key, &whole[..length]).unwrap();
            assert_eq!(refused(open(dir.path())), ErrorKind::InvalidData);
            assert_eq!(fs::read(&key).unwrap(), whole[..length]);
        }
        // Nothing but the profile's own files is left behind.
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).unwrap();
        for entry in dir.path().read_dir().unwrap() {
            let name = entry.unwrap().file_name();
            assert!(name.to_string_lossy().starts_with("native-"), "{name:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_may_be_reached_through_a_link() {
        // As systemd's DynamicUser= has /var/lib/<name>.
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("private"), dir.path().join("bot"));
        fs::create_dir(&real).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let profile = open(&link).unwrap();
        profile.add_server("voice.example", "Home").unwrap();
        assert_eq!(refused(open(&real)), ErrorKind::WouldBlock);
        drop(profile);
        assert_eq!(open(&real).unwrap().server_names(), ["Home"]);
        // The app's own is still refused.
        assert_eq!(refused(NativeProfile::open(&link)), ErrorKind::InvalidInput);
    }

    #[test]
    fn the_app_s_own_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("au.invid.desktop");
        // Not made either: the app sets itself up only where there is none.
        for folder in [app.clone(), app.join("bot")] {
            assert_eq!(refused(open(&folder)), ErrorKind::PermissionDenied);
            assert!(!app.exists());
        }
        // 1.0.0 before its handoff: only what its web view keeps.
        fs::create_dir_all(app.join("localstorage")).unwrap();
        assert_eq!(refused(open(&app)), ErrorKind::PermissionDenied);
        assert_eq!(app.read_dir().unwrap().count(), 1);
        #[cfg(unix)]
        {
            let link = dir.path().join("bot");
            std::os::unix::fs::symlink(&app, &link).unwrap();
            assert_eq!(refused(open(&link)), ErrorKind::PermissionDenied);
            assert_eq!(app.read_dir().unwrap().count(), 1);
        }
        open(&dir.path().join("au.invid.desktop-bot")).unwrap();
    }

    /// The first-run file, opened with the very key that sealed it.
    #[test]
    fn data_marked_as_the_system_s_is_not_opened_with_a_key() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).unwrap();
        let file = dir.path().join("native-first-run-v1.sealed");
        let sealed = fs::read(&file).unwrap();
        assert_eq!(sealed[0], 2);
        let mut marked = sealed.clone();
        marked[0] = 1;
        fs::write(&file, &marked).unwrap();
        assert_eq!(refused(open(dir.path())), ErrorKind::InvalidData);
        assert_eq!(fs::read(&file).unwrap(), marked);
        fs::write(&file, sealed).unwrap();
        open(dir.path()).unwrap();
    }

    #[test]
    fn a_key_file_does_not_go_with_the_app_s_profile() {
        let dir = tempfile::tempdir().unwrap();
        open(dir.path()).unwrap();
        let error = NativeProfile::open(dir.path()).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert!(has_key_file(&error));
        assert!(!has_key_file(&ErrorKind::PermissionDenied.into()));
        for name in ["native-first-run-v1.sealed", "native-profile-v1.sealed"] {
            let app = tempfile::tempdir().unwrap();
            fs::write(app.path().join(name), [1; 64]).unwrap();
            assert_eq!(refused(open(app.path())), ErrorKind::NotFound);
            assert!(!app.path().join(KEY_FILE).exists());
        }
        let app = tempfile::tempdir().unwrap();
        fs::write(app.path().join("handoff-v1.sealed"), [1; 64]).unwrap();
        assert_eq!(refused(open(app.path())), ErrorKind::NotFound);
    }

    /// With the system's protection working, so that nothing here is refused
    /// for want of a keyring.
    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn neither_way_opens_the_other_s_profile() {
        let app = tempfile::tempdir().unwrap();
        let sealed = Vault::system(app.path())
            .unwrap()
            .seal(&mut b"[]".to_vec(), b"test")
            .unwrap();
        let bot = tempfile::tempdir().unwrap();
        let (keyed, _) = Vault::file(bot.path()).unwrap();
        let own = keyed.seal(&mut b"[]".to_vec(), b"test").unwrap();
        let system = Vault::system(app.path()).unwrap();
        let opened = |vault: &Vault, data: &[u8]| {
            (vault.unseal(&mut data.to_vec(), b"test"))
                .map(|plain| plain.to_vec())
                .map_err(|e| e.kind())
        };
        assert_eq!(opened(&system, &sealed).unwrap(), b"[]");
        assert_eq!(opened(&keyed, &own).unwrap(), b"[]");
        assert_eq!(opened(&keyed, &sealed), Err(ErrorKind::InvalidData));
        // DPAPI has its own error for data that isn't its.
        #[cfg(target_os = "linux")]
        assert_eq!(opened(&system, &own), Err(ErrorKind::InvalidData));
        assert!(opened(&system, &own).is_err());

        // A whole profile, its key file gone.
        drop(open(bot.path()));
        fs::remove_file(bot.path().join(KEY_FILE)).unwrap();
        assert!(NativeProfile::open(bot.path()).is_err());
    }
}
