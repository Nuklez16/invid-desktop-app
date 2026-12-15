//! The chosen voice profile, kept beside the native profile. It is a
//! preference, not trust material, so it is stored as plain JSON and a
//! missing or unreadable file means the default (Balanced).
use crate::migration::{NativeProfile, exists, read};
pub use invid_engine::profile::Profile;
use std::{
    io::{self, ErrorKind, Write},
    path::Path,
};

const FILE: &str = "native-voice-v1.json";

impl NativeProfile {
    /// The folder the profile lives in, for the app's own plain preferences
    /// (window placement). Never for keys or trust material.
    pub fn folder(&self) -> &Path {
        &self.root
    }

    /// The voice profile last chosen on this device, else Balanced.
    pub fn voice_profile(&self) -> Profile {
        load(&self.root)
    }

    /// Remember the voice profile for later sessions and restarts.
    pub fn save_voice_profile(&self, profile: Profile) -> io::Result<()> {
        store(&self.root, profile)
    }
}

fn load(root: &Path) -> Profile {
    let path = root.join(FILE);
    if !exists(&path).unwrap_or(false) {
        return Profile::default();
    }
    read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|value| value["profile"].as_str()?.parse().ok())
        .unwrap_or_default()
}

fn store(root: &Path, profile: Profile) -> io::Result<()> {
    let plain = serde_json::to_vec(&serde_json::json!({"profile": profile}))
        .map_err(|_| ErrorKind::InvalidData)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&plain)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(FILE)).map_err(|e| e.error)?;
    #[cfg(unix)]
    std::fs::File::open(root)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn balanced_until_another_is_saved() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Profile::Balanced);
        for profile in Profile::ALL {
            store(dir.path(), profile).unwrap();
            assert_eq!(load(dir.path()), profile);
        }
    }

    #[test]
    fn an_unreadable_choice_falls_back_to_balanced() {
        let dir = tempfile::tempdir().unwrap();
        for bad in [&b"{\"profile\":\"loud\"}"[..], b"not json", b"{}", b"[]"] {
            std::fs::write(dir.path().join(FILE), bad).unwrap();
            assert_eq!(load(dir.path()), Profile::Balanced);
        }
        std::fs::write(dir.path().join(FILE), b"{\"profile\":\"studio\"}").unwrap();
        assert_eq!(load(dir.path()), Profile::Studio);
    }
}
