//! The key local programs show: made with the first start, kept in the state
//! folder beside the bot's own keys.
use aws_lc_rs::{constant_time, rand};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    fs,
    io::{self, ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub const FILE: &str = "api-key";
const LENGTH: usize = 43;

pub struct ApiKey(Zeroizing<String>);

impl ApiKey {
    /// Reads the key, or makes one where there is none. Call with the state
    /// folder held, so that no two programs make one.
    pub fn open(folder: &Path) -> io::Result<(Self, PathBuf)> {
        let path = folder.join(FILE);
        let about = match fs::symlink_metadata(&path) {
            Ok(about) => about,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                let key = Self::make()?;
                write(folder, &path, &key.0)?;
                return Ok((key, path));
            }
            Err(e) => return Err(e),
        };
        let bad = |why: String| io::Error::new(ErrorKind::InvalidData, why);
        if !about.is_file() {
            return Err(bad("it isn't a plain file".into()));
        }
        crate::config::private(&about, &path, None).map_err(bad)?;
        let mut text = Zeroizing::new(String::with_capacity(128));
        fs::File::open(&path)?.take(128).read_to_string(&mut text)?;
        let key = Zeroizing::new(text.trim().to_owned());
        let whole = key.len() == LENGTH
            && (key.bytes()).all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        match whole {
            true => Ok((Self(key), path)),
            false => Err(bad("it is damaged. Delete it to get a new one".into())),
        }
    }

    pub fn make() -> io::Result<Self> {
        let mut bytes = Zeroizing::new([0; 32]);
        rand::fill(&mut *bytes).map_err(|_| io::Error::other("no random numbers"))?;
        Ok(Self(Zeroizing::new(URL_SAFE_NO_PAD.encode(*bytes))))
    }

    /// Takes as long whichever character differs.
    pub fn is(&self, shown: &[u8]) -> bool {
        constant_time::verify_slices_are_equal(self.0.as_bytes(), shown).is_ok()
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.0
    }
}

/// Whole or not at all: under another name first.
fn write(folder: &Path, path: &Path, key: &str) -> io::Result<()> {
    let draft = folder.join("api-key.new");
    match fs::remove_file(&draft) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&draft)?;
    file.write_all(format!("{key}\n").as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&draft, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_made_once_and_kept() {
        let folder = tempfile::tempdir().unwrap();
        let (first, path) = ApiKey::open(folder.path()).unwrap();
        let (again, _) = ApiKey::open(folder.path()).unwrap();
        assert!(again.is(first.text().as_bytes()));
        assert!(!again.is(b"") && !again.is(ApiKey::make().unwrap().text().as_bytes()));
        assert!(!again.is(&first.text().as_bytes()[..42]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |m| fs::set_permissions(&path, PermissionsExt::from_mode(m)).unwrap();
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            mode(0o644);
            assert!(ApiKey::open(folder.path()).is_err());
            mode(0o600);
        }
        fs::write(&path, "").unwrap();
        assert!(ApiKey::open(folder.path()).is_err());
    }
}
