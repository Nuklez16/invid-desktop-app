//! First native startup. Run on a blocking worker after obtaining the
//! single-instance lock and before opening any account or creating a device.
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

fn decode(mut bytes: Vec<u8>) -> io::Result<Profile> {
    let profile = handoff::parse(&handoff::open(&mut bytes)?)?;
    let stored = |key: &str| profile.preferences.get(key).map(String::as_bytes);
    crate::Servers::read(
        stored("invid.voice.servers").unwrap_or(b"[]"),
        stored("invid.voice.resume"),
    )
    .map_err(|_| ErrorKind::InvalidData)?;
    Ok(profile)
}

/// Load the committed native profile or import a verified 1.0.0 envelope.
/// Only absence of the native file permits import. A locked keyring can
/// also return NotFound, so never use a decryption error to trigger import.
/// The original stays in place for recovery until migration is accepted.
pub fn load_or_import(app_data: &Path) -> io::Result<Profile> {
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
    fn bridge_required() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_or_import(dir.path()).is_err());
        fs::create_dir(dir.path().join(handoff::FILE)).unwrap();
        assert!(load_or_import(dir.path()).is_err());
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
        assert!(load_or_import(root).is_err());
        assert!(!native.exists());
        let sealed = handoff::seal(&mut source).unwrap();
        fs::write(&bridge, &sealed).unwrap();
        assert_eq!(
            load_or_import(root).unwrap().preferences["invid.name"],
            "original"
        );
        assert_eq!(read(&native).unwrap(), *sealed);
        fs::remove_file(&bridge).unwrap();
        assert_eq!(
            load_or_import(root).unwrap().preferences["invid.name"],
            "original"
        );
        let reopened = load_or_import(root).unwrap();
        assert_eq!(reopened.records.len(), 3);
        for (idx, (store, slot)) in [
            (handoff::Store::Devices, "account\0device"),
            (handoff::Store::Epochs, "archive"),
            (handoff::Store::Pins, "server"),
        ]
        .into_iter()
        .enumerate()
        {
            let record = &reopened.records[idx];
            assert!(record.store == store && record.slot == slot);
            assert_eq!(
                record.decode().unwrap().as_slice(),
                format!(r#"{{"id":{}}}"#, idx + 1).as_bytes()
            );
        }
        fs::write(&bridge, &sealed).unwrap();
        let mut modified = sealed.to_vec();
        *modified.last_mut().unwrap() ^= 1;
        fs::write(&native, &modified).unwrap();
        assert!(load_or_import(root).is_err());
        assert_eq!(read(&native).unwrap(), modified);
        fs::write(&native, b"broken").unwrap();
        assert!(load_or_import(root).is_err());
        assert_eq!(read(&native).unwrap(), b"broken");
    }
}
