//! Verify existing Tauri updater artifacts before publication or installation.
#![forbid(unsafe_code)]
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};

#[cfg(feature = "desktop")]
pub mod desktop;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// The bot helper: a release download only. It is deliberately not a
/// [`Package`], so no app can be offered one as an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bot {
    Linux,
    Windows,
}

impl Bot {
    fn file(self, version: &str) -> String {
        match self {
            Self::Linux => format!("invid-bot_{version}_linux-x64"),
            Self::Windows => format!("invid-bot_{version}_windows-x64.exe"),
        }
    }
}

/// What the `invid-update` command can be asked to check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Package(Package),
    Bot(Bot),
}

impl Kind {
    /// The names the release scripts use.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "windows" => Self::Package(Package::Windows),
            "deb" => Self::Package(Package::Deb),
            "rpm" => Self::Package(Package::Rpm),
            "appimage" => Self::Package(Package::AppImage),
            "bot-linux" => Self::Bot(Bot::Linux),
            "bot-windows" => Self::Bot(Bot::Windows),
            _ => return None,
        })
    }

    pub fn verify(self, data: &[u8], signature: &str, version: &str) -> bool {
        match self {
            Self::Package(package) => verify(data, signature, version, package),
            Self::Bot(bot) => verify_bot(data, signature, version, bot),
        }
    }
}

/// The release signing key (minisign), pinned in the app: never taken from the
/// manifest. Windows and Linux packages are signed with the same key, the one
/// every earlier release (1.0.0's Tauri updater included) was checked against.
const PINNED_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IEU3QzZDNkVGMUNBODAwNTEKUldSUkFLZ2M3OGJHNTNtOXBHM1BGaFFBdGhmWFREYkYrdnRQYmV1dXhOQWU1Q0ZldXJtVXhEY0UK";

pub fn verify(data: &[u8], signature: &str, version: &str, package: Package) -> bool {
    pinned_key(package)
        .is_some_and(|key| authenticated(data, signature, version, package.suffix(), &key))
}

/// Check a bot helper before it is published. Same key and format as packages.
pub fn verify_bot(data: &[u8], signature: &str, version: &str, bot: Bot) -> bool {
    authenticated(data, signature, version, &bot.file(version), PINNED_KEY)
}

fn pinned_key(_: Package) -> Option<String> {
    Some(PINNED_KEY.into())
}

fn decode(signature: &str, key: &str) -> Option<(PublicKey, Signature)> {
    let decode = |s: &str| String::from_utf8(STANDARD.decode(s.trim()).ok()?).ok();
    let public = PublicKey::decode(&decode(key)?).ok()?;
    let signature = Signature::decode(&decode(signature)?).ok()?;
    Some((public, signature))
}

fn is_release(sig: &Signature, version: &str, suffix: &str) -> bool {
    let mut versions = sig
        .trusted_comment()
        .split('\t')
        .filter_map(|v| v.strip_prefix("version:"));
    let mut names = sig
        .trusted_comment()
        .split('\t')
        .filter_map(|v| v.strip_prefix("file:"));
    !version.is_empty()
        && versions.next() == Some(version)
        && versions.next().is_none()
        && names.next().is_some_and(|name| name.ends_with(suffix))
        && names.next().is_none()
}

fn authenticated(data: &[u8], signature: &str, version: &str, suffix: &str, key: &str) -> bool {
    decode(signature, key).is_some_and(|(public, sig)| {
        !data.is_empty()
            && is_release(&sig, version, suffix)
            && public.verify(data, &sig, true).is_ok()
    })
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

    #[test]
    fn command_line_names() {
        for (name, kind) in [
            ("windows", Kind::Package(Package::Windows)),
            ("deb", Kind::Package(Package::Deb)),
            ("rpm", Kind::Package(Package::Rpm)),
            ("appimage", Kind::Package(Package::AppImage)),
            ("bot-linux", Kind::Bot(Bot::Linux)),
            ("bot-windows", Kind::Bot(Bot::Windows)),
        ] {
            assert_eq!(Kind::named(name), Some(kind), "{name}");
        }
        for name in ["", "bot", "linux", "Windows", "bot-macos"] {
            assert_eq!(Kind::named(name), None, "{name}");
        }
    }

    #[test]
    fn signed_bot_fixtures() {
        let data = b"bot fixture";
        let key = include_str!("../fixtures/bot.pub");
        let linux = include_str!("../fixtures/invid-bot_1.0.0_linux-x64.sig");
        let windows = include_str!("../fixtures/invid-bot_1.0.0_windows-x64.exe.sig");
        for (bot, sig, other) in [(Bot::Linux, linux, windows), (Bot::Windows, windows, linux)] {
            let file = bot.file("1.0.0");
            assert!(authenticated(data, sig, "1.0.0", &file, key));
            assert!(!authenticated(b"changed", sig, "1.0.0", &file, key));
            assert!(!authenticated(data, other, "1.0.0", &file, key));
            assert!(!authenticated(data, sig, "1.1.0", &bot.file("1.1.0"), key));
            // Only the release key counts, and a bot never passes as a package.
            assert!(!verify_bot(data, sig, "1.0.0", bot));
            for package in [
                Package::Windows,
                Package::Deb,
                Package::Rpm,
                Package::AppImage,
            ] {
                assert!(!authenticated(data, sig, "1.0.0", package.suffix(), key));
            }
        }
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
