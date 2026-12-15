//! Verify existing Tauri updater artifacts before publication or installation.
#![forbid(unsafe_code)]
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};

#[derive(Clone, Copy)]
pub enum Package {
    Windows,
    Deb,
    Rpm,
    AppImage,
}

impl Package {
    fn suffix(self) -> &'static str {
        match self {
            Self::Windows => "_x64-setup.exe",
            Self::Deb => "_amd64.deb",
            Self::Rpm => ".x86_64.rpm",
            Self::AppImage => "_amd64.AppImage",
        }
    }
}

/// The same pinned keys as the bridge. Never take the key from the manifest.
pub fn verify(data: &[u8], signature: &str, version: &str, package: Package) -> bool {
    let config = match package {
        Package::Windows => include_str!("../../../src-tauri/tauri.windows.conf.json"),
        _ => include_str!("../../../src-tauri/tauri.linux.conf.json"),
    };
    let Ok(config) = serde_json::from_str::<serde_json::Value>(config) else {
        return false;
    };
    config["plugins"]["updater"]["pubkey"]
        .as_str()
        .is_some_and(|key| authenticated(data, signature, version, package.suffix(), key))
}

fn authenticated(data: &[u8], signature: &str, version: &str, suffix: &str, key: &str) -> bool {
    let decode = |s: &str| String::from_utf8(STANDARD.decode(s.trim()).ok()?).ok();
    let Some(public) = decode(key).and_then(|v| PublicKey::decode(&v).ok()) else {
        return false;
    };
    let Some(sig) = decode(signature).and_then(|v| Signature::decode(&v).ok()) else {
        return false;
    };
    if data.is_empty() || version.is_empty() || public.verify(data, &sig, true).is_err() {
        return false;
    }
    let mut versions = sig
        .trusted_comment()
        .split('\t')
        .filter_map(|v| v.strip_prefix("version:"));
    let mut names = sig
        .trusted_comment()
        .split('\t')
        .filter_map(|v| v.strip_prefix("file:"));
    versions.next() == Some(version)
        && versions.next().is_none()
        && names.next().is_some_and(|name| name.ends_with(suffix))
        && names.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_tauri_fixture() {
        let data = b"bridge fixture";
        let key = include_str!("../fixtures/test.pub");
        let sig = include_str!("../fixtures/fixture.deb.sig");
        assert!(authenticated(data, sig, "1.0.0", ".deb", key));
        assert!(!authenticated(b"changed", sig, "1.0.0", ".deb", key));
        assert!(!authenticated(data, sig, "1.1.0", ".deb", key));
        assert!(!authenticated(data, sig, "1.0.0", ".rpm", key));
        assert!(!verify(data, sig, "1.0.0", Package::Deb));
    }
}

#[cfg(test)]
mod packages {
    use super::*;
    use std::{env, fs, path::PathBuf};

    #[test]
    #[ignore = "scripts/test-linux-packages.py supplies disposable signed packages"]
    fn detached_signatures() {
        let dir = PathBuf::from(env::var_os("INVID_TEST_BUNDLES").unwrap());
        let key = fs::read_to_string(dir.join("key.pub")).unwrap();
        let version = env::var("INVID_TEST_VERSION").unwrap();
        let packages = if env::var_os("INVID_TEST_WINDOWS_SETUP").is_some() {
            &[Package::Windows][..]
        } else {
            &[Package::Deb, Package::Rpm, Package::AppImage][..]
        };
        for &kind in packages {
            let name = format!("fixture{}", kind.suffix());
            let bytes = fs::read(dir.join(&name)).unwrap();
            let sig = fs::read_to_string(dir.join(format!("{name}.sig"))).unwrap();
            assert!(authenticated(&bytes, &sig, &version, kind.suffix(), &key));
            assert!(!verify(&bytes, &sig, &version, kind));
            assert!(!authenticated(&bytes, &sig, "999.0.0", kind.suffix(), &key));
            assert!(!authenticated(
                &bytes[..bytes.len() - 1],
                &sig,
                &version,
                kind.suffix(),
                &key
            ));
        }
    }
}
