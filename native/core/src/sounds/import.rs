//! Local imports are additional protected packs. Never modify the bridge archive.
use super::{B64, EVENTS, Engine, MAX, NativeProfile, decode};
use invid_devices::protection::protect;
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const DOMAIN: &[u8] = b"au.invid.desktop:native-sounds:v1";
const PREFIX: &str = "native-sound-pack-";
type Clips = BTreeMap<String, String>;
type Failure = &'static str;
fn file_id(name: &Path) -> Option<&'static str> {
    let ext = name.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "wav" | "mp3" | "flac" | "m4a" | "ogg" | "oga" | "webm" | "opus"
    ) {
        return None;
    }
    let id = name
        .file_stem()?
        .to_str()?
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    Some(EVENTS.iter().find(|e| e.id.eq_ignore_ascii_case(&id))?.id)
}

fn read_pack(files: Vec<PathBuf>) -> Result<Clips, Failure> {
    let mut clips = Clips::new();
    let mut budget = MAX;
    for path in files {
        let Some(id) = file_id(&path) else {
            continue;
        };
        if clips.contains_key(id) {
            return Err("Choose only one file for each sound.");
        }
        let error = "Cannot read the selected sound file.";
        if !path.symlink_metadata().map_err(|_| error)?.is_file() {
            return Err(error);
        }
        let mut data = Vec::new();
        std::fs::File::open(path)
            .map_err(|_| error)?
            .take((budget + 1) as u64)
            .read_to_end(&mut data)
            .map_err(|_| error)?;
        budget = budget
            .checked_sub(data.len())
            .ok_or("A pack can contain up to 20 MiB of audio.")?;
        let encoded = B64.encode(&data);
        if decode::decode(data).is_none() {
            return Err("Use decodable mono or stereo clips of up to ten seconds each.");
        }
        clips.insert(id.to_owned(), encoded);
    }
    if clips.is_empty() {
        return Err("Choose files named for events, such as connected.wav or mic_muted.mp3.");
    }
    Ok(clips)
}

fn valid(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit())
}
fn fingerprint(data: &[u8]) -> String {
    use aws_lc_rs::digest::{SHA256, digest};
    let mut key = String::new();
    for byte in digest(&SHA256, data).as_ref() {
        use std::fmt::Write;
        write!(key, "{byte:02x}").unwrap();
    }
    key
}
fn load(root: &Path, key: &str) -> Option<Clips> {
    if !valid(key) {
        return None;
    }
    let path = root.join(format!("{PREFIX}{key}.sealed"));
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut sealed = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((MAX * 2) as u64)
        .read_to_end(&mut sealed)
        .ok()?;
    let data = protect(&mut sealed, &mut DOMAIN.to_vec(), false).ok()?;
    if fingerprint(&data) != key {
        return None;
    }
    serde_json::from_slice(&data).ok()
}
fn persist(root: &Path, clips: &Clips) -> io::Result<String> {
    let mut data = serde_json::to_vec(clips)?;
    let key = fingerprint(&data);
    let sealed = protect(&mut data, &mut DOMAIN.to_vec(), true)?;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(&sealed)?;
    tmp.as_file().sync_all()?;
    let path = root.join(format!("{PREFIX}{key}.sealed"));
    match tmp.persist_noclobber(path) {
        Err(e) if e.error.kind() != io::ErrorKind::AlreadyExists => return Err(e.error),
        _ => {}
    }
    if load(root, &key).as_ref() != Some(clips) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(format!("local:{key}"))
}
pub(super) fn local(root: &Path) -> Vec<(String, String)> {
    let mut packs = Vec::new();
    if let Ok(files) = root.read_dir() {
        for entry in files.flatten() {
            let name = entry.file_name();
            let Some(key) = name
                .to_str()
                .and_then(|s| s.strip_prefix(PREFIX))
                .and_then(|s| s.strip_suffix(".sealed"))
                .filter(|k| valid(k))
            else {
                continue;
            };
            packs.push((
                format!("local:{key}"),
                format!("Imported pack {}", &key[..6]),
            ));
        }
    }
    packs.sort();
    packs
}
fn remove(root: &Path, id: &str) -> Result<(), Failure> {
    let key = id
        .strip_prefix("local:")
        .filter(|k| valid(k))
        .ok_or("Only locally imported packs can be removed.")?;
    load(root, key).ok_or("Cannot verify this pack. Unlock your keyring and retry.")?;
    std::fs::remove_file(root.join(format!("{PREFIX}{key}.sealed")))
        .map_err(|_| "Cannot remove the selected pack.")
}
impl NativeProfile {
    pub fn remove_sound_pack(&self, id: &str) -> Result<(), Failure> {
        remove(self.folder(), id)
    }

    pub fn import_sounds(&self, files: Vec<PathBuf>) -> Result<String, Failure> {
        persist(self.folder(), &read_pack(files)?)
            .map_err(|_| "Cannot protect the new sound pack. Unlock your keyring and retry.")
    }
}

#[derive(Default)]
pub(super) struct Cache(Option<(String, Clips)>);
impl Cache {
    pub(super) fn clip(&mut self, root: &Path, key: &str, event: &str) -> Option<Vec<f32>> {
        if self.0.as_ref().is_none_or(|(id, _)| id != key) {
            self.0 = Some((key.into(), load(root, key)?));
        }
        decode::decode(B64.decode(self.0.as_ref()?.1.get(event)?).ok()?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names_are_restricted_to_known_events() {
        assert_eq!(file_id(Path::new("Mic Muted.WAV")), Some("mic_muted"));
        assert_eq!(file_id(Path::new("user-left.mp3")), Some("user_left"));
        assert_eq!(file_id(Path::new("connected.mp3.exe")), None);
        assert_eq!(file_id(Path::new("secret.wav")), None);
        assert!(!valid("../pack"));
    }
    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn private_pack_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Mic Muted.WAV");
        let wav=b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x04\0\0\0\0\0\0\x40";
        std::fs::write(&file, wav).unwrap();
        let pack = read_pack(vec![file.clone()]).unwrap();
        assert!(read_pack(vec![file.clone(), file.clone()]).is_err());
        let id = persist(dir.path(), &pack).unwrap();
        assert_eq!(persist(dir.path(), &pack).unwrap(), id);
        assert_eq!(local(dir.path()).len(), 1);
        let key = id.strip_prefix("local:").unwrap();
        assert_eq!(
            Cache::default()
                .clip(dir.path(), key, "mic_muted")
                .unwrap()
                .len(),
            8
        );
        assert!(remove(dir.path(), "custom:bridge").is_err());
        assert!(remove(dir.path(), "local:../handoff-v1").is_err());
        remove(dir.path(), &id).unwrap();
        assert!(local(dir.path()).is_empty());
        assert_eq!(persist(dir.path(), &pack).unwrap(), id);
        let path = dir.path().join(format!("{PREFIX}{key}.sealed"));
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(remove(dir.path(), &id).is_err());
        assert!(persist(dir.path(), &pack).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
        assert_eq!(std::fs::read(file).unwrap(), wav);
    }
}
