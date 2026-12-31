//! What a profile's secrets are sealed with: the system's protection
//! (protection.rs), or a key kept in a file, for programs on machines without
//! a desktop. Whoever can read the key file can open everything sealed with
//! it, so it is trusted as a bot's token file is.
//!
//! The two never open each other's: the data starts with another version and
//! is sealed with another key.
use crate::protection;
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use std::{
    fs::{File, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    path::Path,
    sync::Arc,
};
use zeroize::Zeroizing;

/// The keyring's sealed data starts with 1, as DPAPI's does.
const VERSION: u8 = 2;
const NONCE: usize = 24;
const TAG: usize = 16;
/// The file's first line. The key follows: as it is on Unix, sealed by DPAPI
/// for this user on Windows.
const HEADER: &[u8] = b"invid-key-v1\n";
const LIMIT: u64 = 4096;

/// How to seal and open. Every caller names one: there is no fallback from
/// one to the other.
#[derive(Clone, Debug)]
pub enum Protection {
    /// DPAPI on Windows, the desktop's keyring on Linux.
    System,
    File(KeyFile),
}

impl Protection {
    /// Seals or opens `data`. `domain` names what it is, and has to be the
    /// same for both. As with the system's own, both buffers may be changed.
    pub fn protect(&self, data: &mut [u8], domain: &mut [u8], seal: bool) -> io::Result<Zeroizing<Vec<u8>>> {
        match self {
            Self::System => protection::protect(data, domain, seal),
            Self::File(key) if seal => key.seal(data, domain),
            Self::File(key) => key.unseal(data, domain),
        }
    }
}

/// A key read from its file. Kept in memory while the program runs.
#[derive(Clone)]
pub struct KeyFile(Arc<Zeroizing<[u8; 32]>>);

impl std::fmt::Debug for KeyFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyFile")
    }
}

impl KeyFile {
    /// Makes a new key in a new file only its owner can read. Fails when
    /// there is a file already, whatever it holds. The file has its name only
    /// once it is whole and on the disk.
    pub fn create(path: &Path) -> io::Result<Self> {
        let folder = path.parent().ok_or(ErrorKind::InvalidInput)?;
        let mut key = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *key).map_err(|_| io::Error::other("randomness unavailable"))?;
        // Made with mode 600 on Unix.
        let mut temp = tempfile::NamedTempFile::new_in(folder)?;
        temp.write_all(HEADER)?;
        temp.write_all(&stored(&key)?)?;
        temp.as_file().sync_all()?;
        // Read back as the next start will: nothing is sealed with a key
        // that couldn't be had again.
        let read = Self::open(temp.path())?;
        if *read.0 != key {
            return Err(ErrorKind::InvalidData.into());
        }
        temp.persist_noclobber(path).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(folder)?.sync_all()?;
        Ok(read)
    }

    /// Reads the key. Refuses a file that others can read or change, that
    /// another user owns, or that isn't a plain file of its own.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = open_private(path)?;
        let mut bytes = Zeroizing::new(Vec::with_capacity(LIMIT as usize + 1));
        file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        let damaged = || io::Error::new(ErrorKind::InvalidData, "the key file is damaged");
        let kept = bytes.strip_prefix(HEADER).filter(|_| bytes.len() as u64 <= LIMIT).ok_or_else(damaged)?;
        let key = loaded(kept)?;
        Ok(Self(Arc::new(Zeroizing::new(key[..].try_into().map_err(|_| damaged())?))))
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new_from_slice(&**self.0).expect("a 32-byte key")
    }

    fn seal(&self, data: &[u8], domain: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let mut nonce = [0; NONCE];
        getrandom::fill(&mut nonce).map_err(|_| io::Error::other("randomness unavailable"))?;
        let sealed = (self.cipher())
            .encrypt(&nonce.into(), Payload { msg: data, aad: domain })
            .map_err(|_| io::Error::other("sealing failed"))?;
        let mut out = Zeroizing::new(Vec::with_capacity(1 + NONCE + sealed.len()));
        out.push(VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    fn unseal(&self, data: &[u8], domain: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
        let wrong = || io::Error::new(ErrorKind::InvalidData, "not sealed with this key file");
        let Some((&VERSION, rest)) = data.split_first() else {
            return Err(wrong());
        };
        if rest.len() < NONCE + TAG {
            return Err(wrong());
        }
        let (nonce, sealed) = rest.split_at(NONCE);
        let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| wrong())?;
        let opened = (self.cipher())
            .decrypt(&nonce.into(), Payload { msg: sealed, aad: domain })
            .map_err(|_| wrong())?;
        Ok(Zeroizing::new(opened))
    }
}

/// The key as the file holds it.
#[cfg(unix)]
fn stored(key: &[u8; 32]) -> io::Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(key.to_vec()))
}
#[cfg(unix)]
fn loaded(kept: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(kept.to_vec()))
}

/// Sealed for the current user, instead of an access list on the file: a copy
/// is of no use to another user or on another computer.
#[cfg(windows)]
const DOMAIN: &[u8] = b"au.invid:key-file:v1";
#[cfg(windows)]
fn stored(key: &[u8; 32]) -> io::Result<Zeroizing<Vec<u8>>> {
    protection::protect(&mut *Zeroizing::new(*key), &mut DOMAIN.to_vec(), true)
}
#[cfg(windows)]
fn loaded(kept: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    protection::protect(&mut kept.to_vec(), &mut DOMAIN.to_vec(), false).map_err(|e| {
        let why = format!("the key file is damaged, or another account made it: {e}");
        io::Error::new(ErrorKind::InvalidData, why)
    })
}

#[cfg(unix)]
fn open_private(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let refused = |why: &str| io::Error::new(ErrorKind::PermissionDenied, why.to_owned());
    // Checked on the open file, so that it can't be swapped in between.
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP) => refused("the key file is a link"),
            _ => e,
        })?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(refused("the key file is not a file of its own"));
    }
    // SAFETY: geteuid takes nothing and always succeeds.
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(refused("the key file belongs to another user"));
    }
    // An access list's widest entry shows in the group's bits.
    if meta.mode() & 0o077 != 0 {
        return Err(refused("other users can open the key file: set its mode to 600"));
    }
    Ok(file)
}

#[cfg(windows)]
fn open_private(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(0x0020_0000) // FILE_FLAG_OPEN_REPARSE_POINT
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err(io::Error::new(ErrorKind::PermissionDenied, "the key file is not a file of its own"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };

    /// A folder of its own for each test, removed after it.
    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let name = format!("invid-key-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let folder = std::env::temp_dir().join(name);
            std::fs::create_dir(&folder).unwrap();
            Self(folder)
        }
        fn key(&self) -> PathBuf {
            self.0.join("key")
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn seal(by: &Protection, text: &[u8], domain: &[u8]) -> Vec<u8> {
        by.protect(&mut text.to_vec(), &mut domain.to_vec(), true).unwrap().to_vec()
    }
    fn open(by: &Protection, sealed: &[u8], domain: &[u8]) -> io::Result<Vec<u8>> {
        by.protect(&mut sealed.to_vec(), &mut domain.to_vec(), false).map(|v| v.to_vec())
    }

    #[test]
    fn a_key_file_opens_what_it_sealed() {
        let folder = Folder::new();
        let made = Protection::File(KeyFile::create(&folder.key()).unwrap());
        let sealed = seal(&made, b"secret", b"a");
        assert!(!sealed.windows(6).any(|w| w == b"secret"));
        assert_ne!(sealed, seal(&made, b"secret", b"a"));
        // As the next start reads it.
        let read = Protection::File(KeyFile::open(&folder.key()).unwrap());
        assert_eq!(open(&read, &sealed, b"a").unwrap(), b"secret");
        assert_eq!(open(&read, &seal(&read, b"", b"a"), b"a").unwrap(), b"");
        let invalid = |result: io::Result<Vec<u8>>| assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidData);
        invalid(open(&read, &sealed, b"b"));
        for at in [0, 1, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            invalid(open(&read, &changed, b"a"));
        }
        for length in [0, 1, 1 + NONCE + TAG - 1] {
            invalid(open(&read, &sealed[..length], b"a"));
        }
        let other = Folder::new();
        invalid(open(&Protection::File(KeyFile::create(&other.key()).unwrap()), &sealed, b"a"));
    }

    #[test]
    fn a_key_file_is_never_replaced_or_made_by_opening() {
        let folder = Folder::new();
        assert_eq!(KeyFile::open(&folder.key()).unwrap_err().kind(), ErrorKind::NotFound);
        assert!(!folder.key().exists());
        KeyFile::create(&folder.key()).unwrap();
        let before = std::fs::read(folder.key()).unwrap();
        assert_eq!(KeyFile::create(&folder.key()).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(folder.key()).unwrap(), before);
        for bad in [&b""[..], &before[..before.len() - 1], &[&HEADER[..], b"x"].concat(), &[7; 5000]] {
            // Written into the file, which keeps its mode.
            std::fs::write(folder.key(), bad).unwrap();
            assert!(KeyFile::open(&folder.key()).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_key_file_others_can_open_is_refused() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
        let folder = Folder::new();
        let key = folder.key();
        KeyFile::create(&key).unwrap();
        assert_eq!(key.metadata().unwrap().mode() & 0o7777, 0o600);
        let refused = |path: &Path| {
            assert_eq!(KeyFile::open(path).unwrap_err().kind(), ErrorKind::PermissionDenied);
        };
        for mode in [0o640, 0o604, 0o620, 0o602, 0o610, 0o666] {
            std::fs::set_permissions(&key, PermissionsExt::from_mode(mode)).unwrap();
            refused(&key);
        }
        std::fs::set_permissions(&key, PermissionsExt::from_mode(0o400)).unwrap();
        KeyFile::open(&key).unwrap();
        // A link is no key, and nor is a file with a second name.
        let link = folder.0.join("link");
        symlink(&key, &link).unwrap();
        refused(&link);
        // Nor is a pipe, which is not waited on.
        let pipe = folder.0.join("pipe");
        let name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the name is a string that ends in a zero and outlives the call.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        refused(&pipe);
        std::fs::hard_link(&key, folder.0.join("second")).unwrap();
        refused(&key);
    }
}
