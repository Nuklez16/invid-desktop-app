//! Protected migration envelope shared by the bridge and the native reader.
//! A missing or unreadable envelope is never permission to create an identity.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_devices::protection::protect;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    io::{self, ErrorKind},
};
use zeroize::{Zeroize, Zeroizing};

pub const MAX: usize = 64 * 1024 * 1024;
const DOMAIN: &[u8] = b"au.invid.desktop:upgrade:1.0.0:v1";
pub const FILE: &str = "handoff-v1.sealed";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    schema: u8,
    source: String,
    pub preferences: BTreeMap<String, String>,
    pub records: Vec<Record>,
    pub packs: Vec<Pack>,
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Store {
    Devices,
    Epochs,
    Pins,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub store: Store,
    pub slot: String,
    data: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub files: Vec<Sound>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sound {
    pub event: String,
    #[serde(rename = "type")]
    pub mime: String,
    pub data: String,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.data.zeroize();
    }
}
impl Drop for Profile {
    fn drop(&mut self) {
        for value in self.preferences.values_mut() {
            value.zeroize();
        }
    }
}
impl Record {
    /// Original UTF-8 JSON bytes, with the exact device or epoch slot preserved.
    pub fn decode(&self) -> io::Result<Zeroizing<Vec<u8>>> {
        let bytes = Zeroizing::new(B64.decode(&self.data).map_err(|_| ErrorKind::InvalidData)?);
        serde_json::from_slice::<serde::de::IgnoredAny>(&bytes)
            .map_err(|_| ErrorKind::InvalidData)?;
        Ok(bytes)
    }
}

pub fn parse(bytes: &[u8]) -> io::Result<Profile> {
    if bytes.len() > MAX {
        return Err(ErrorKind::InvalidData.into());
    }
    let value: Profile = serde_json::from_slice(bytes).map_err(|_| ErrorKind::InvalidData)?;
    if value.schema != 1
        || value.source != "1.0.0"
        || value.preferences.keys().any(|k| !k.starts_with("invid."))
    {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut slots = HashSet::new();
    for row in &value.records {
        if row.slot.is_empty() || !slots.insert((&row.store, &row.slot)) {
            return Err(ErrorKind::InvalidData.into());
        }
        row.decode()?;
    }
    for pack in &value.packs {
        for file in &pack.files {
            B64.decode(&file.data).map_err(|_| ErrorKind::InvalidData)?;
        }
    }
    Ok(value)
}

pub fn seal(bytes: &mut [u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    parse(bytes)?;
    protect(bytes, &mut DOMAIN.to_vec(), true)
}

pub fn open(bytes: &mut [u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    if bytes.len() > MAX + 65536 {
        return Err(ErrorKind::InvalidData.into());
    }
    let plain = protect(bytes, &mut DOMAIN.to_vec(), false)?;
    parse(&plain)?;
    Ok(plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROFILE: &str = r#"{"schema":1,"source":"1.0.0","preferences":{"invid.prefs":"{}"},"records":[{"store":"pins","slot":"a\u0000b","data":"e30"}],"packs":[]}"#;
    #[test]
    fn validate_profile() {
        let profile = parse(PROFILE.as_bytes()).unwrap();
        assert_eq!(profile.records[0].slot, "a\0b");
        assert_eq!(&**profile.records[0].decode().unwrap(), b"{}");
        for bad in [
            PROFILE.replace("1.0.0", "0.7.0"),
            PROFILE.replace("e30", "!"),
            PROFILE.replace("pins", "meta"),
            PROFILE.replace("invid.", "other."),
        ] {
            assert!(parse(bad.as_bytes()).is_err());
        }
        let mut duplicate: serde_json::Value = serde_json::from_str(PROFILE).unwrap();
        let row = duplicate["records"][0].clone();
        duplicate["records"].as_array_mut().unwrap().push(row);
        assert!(parse(&serde_json::to_vec(&duplicate).unwrap()).is_err());
    }
    #[test]
    #[ignore = "requires an isolated OS credential store"]
    fn protected_roundtrip() {
        let mut sealed = seal(&mut PROFILE.as_bytes().to_vec()).unwrap();
        assert_ne!(sealed.as_slice(), PROFILE.as_bytes());
        assert_eq!(open(&mut sealed).unwrap().as_slice(), PROFILE.as_bytes());
        *sealed.last_mut().unwrap() ^= 1;
        assert!(open(&mut sealed).is_err());
    }
}
