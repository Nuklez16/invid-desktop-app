//! The computers and phones signed in to the person's Invid.au account: what
//! this one tells the website about itself, and listing, naming and signing
//! them out. Not a voice server's Devices, which hold encryption keys and
//! belong to one server (`device.rs`).
//!
//! A computer's own name often has a person's name in it, so it goes to the
//! website only, never to a voice server or anyone else.
use crate::{
    account::{Api, Error},
    community::display,
    migration::NativeProfile,
};
use hyper::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Write, path::Path, sync::OnceLock};

const PATH: &str = "/devices";
/// This install's random id. It lets the website find a device's name again
/// after signing out and in. It proves nothing, so it isn't sealed.
const FILE: &str = "native-install-v1";
/// The longest name the website takes, in characters.
pub const NAME_MAX: usize = 50;

static COMPUTER: OnceLock<String> = OnceLock::new();

/// Say what this computer is called, once at startup.
pub fn introduce(computer: &str) {
    let name = display(&json!(computer), NAME_MAX).trim().to_owned();
    if !name.is_empty() {
        let _ = COMPUTER.set(name);
    }
}

fn is_id(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

fn new_id() -> Option<String> {
    let mut b = [0u8; 16];
    aws_lc_rs::rand::fill(&mut b).ok()?;
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// The id kept in the profile folder, made the first time.
fn install_id(root: &Path) -> Option<String> {
    let path = root.join(FILE);
    if let Ok(kept) = std::fs::read_to_string(&path)
        && is_id(kept.trim())
    {
        return Some(kept.trim().to_owned());
    }
    let id = new_id()?;
    let mut temp = tempfile::NamedTempFile::new_in(root).ok()?;
    temp.write_all(id.as_bytes()).ok()?;
    temp.persist(path).ok()?;
    Some(id)
}

/// What signing in says of this computer. Whatever isn't known is left out,
/// and never holds up the sign-in.
pub(crate) fn describe(root: &Path) -> Value {
    let (version, system) = crate::client_info::client()
        .map(|c| c.described())
        .unwrap_or_default();
    let mut device = json!({"kind": "computer", "app": "desktop"});
    for (key, value) in [
        ("installId", install_id(root)),
        ("name", COMPUTER.get().cloned()),
        ("system", Some(system.to_owned())),
        ("version", Some(version.to_owned())),
    ] {
        if let Some(value) = value.filter(|v| !v.is_empty()) {
            device[key] = json!(value);
        }
    }
    device
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Computer,
    Phone,
    Tablet,
    Unknown,
}

/// One app signed in to the account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountDevice {
    pub id: String,
    /// The name its owner gave it, or else what it calls itself.
    pub name: String,
    pub default_name: String,
    pub renamed: bool,
    pub kind: Kind,
    /// "Invid Desktop", with its version when known.
    pub app: String,
    /// "Windows 11 24H2", "Android 16"; empty when unknown.
    pub system: String,
    /// In seconds.
    pub signed_in: i64,
    pub last_active: i64,
    /// The one asking.
    pub current: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    id: String,
    name: String,
    default_name: String,
    #[serde(default)]
    renamed: bool,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    app: String,
    system: Option<String>,
    app_version: Option<String>,
    signed_in_at: String,
    last_active_at: String,
    #[serde(default)]
    current: bool,
}

impl AccountDevice {
    fn from_wire(wire: Wire) -> Option<Self> {
        let text = |t: &str, max| display(&json!(t), max).trim().to_owned();
        let at = |t: &str| Some(t.parse::<jiff::Timestamp>().ok()?.as_second());
        let name = text(&wire.name, NAME_MAX);
        if !is_id(&wire.id) || name.is_empty() {
            return None;
        }
        let app = match wire.app.as_str() {
            "desktop" => "Invid Desktop",
            "voice" => "Invid Voice",
            _ => "Invid app",
        };
        let version = text(wire.app_version.as_deref().unwrap_or_default(), 32);
        Some(Self {
            id: wire.id,
            name,
            default_name: text(&wire.default_name, NAME_MAX),
            renamed: wire.renamed,
            kind: match wire.kind.as_str() {
                "computer" => Kind::Computer,
                "phone" => Kind::Phone,
                "tablet" => Kind::Tablet,
                _ => Kind::Unknown,
            },
            app: format!("{app} {version}").trim_end().to_owned(),
            system: text(wire.system.as_deref().unwrap_or_default(), 64),
            signed_in: at(&wire.signed_in_at)?,
            last_active: at(&wire.last_active_at)?,
            current: wire.current,
        })
    }
}

/// What to do before the list is read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceRequest {
    List,
    /// An empty name goes back to what the device calls itself.
    Rename(String, String),
    SignOut(String),
    /// Every app but this one, including any too old to be listed.
    SignOutOthers,
}

/// A name as it is sent, or what is wrong with it.
pub fn device_name(typed: &str) -> Result<String, &'static str> {
    let name = typed.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.chars().count() > NAME_MAX {
        return Err("Use up to 50 characters.");
    }
    Ok(name)
}

impl NativeProfile {
    /// Does `request`, then answers the devices as the website now has them:
    /// this one first, then the most recently active.
    pub(crate) async fn account_devices(
        &self,
        api: &impl Api,
        request: DeviceRequest,
    ) -> Result<Vec<AccountDevice>, Error> {
        let user = self.remembered().await?.ok_or(Error::Expired)?.id;
        let at = |id: &str| -> Result<String, Error> {
            is_id(id)
                .then(|| format!("{PATH}/{id}"))
                .ok_or(Error::Invalid)
        };
        let change = match request {
            DeviceRequest::List => None,
            DeviceRequest::Rename(id, name) => {
                let name = device_name(&name).map_err(|_| Error::Invalid)?;
                Some((Method::PATCH, at(&id)?, Some(json!({ "name": name }))))
            }
            DeviceRequest::SignOut(id) => Some((Method::DELETE, at(&id)?, None)),
            DeviceRequest::SignOutOthers => {
                Some((Method::POST, format!("{PATH}/sign-out-others"), None))
            }
        };
        if let Some((method, path, body)) = change {
            self.authorised(api, user, method, path, body).await?;
        }
        let reply = self
            .authorised(api, user, Method::GET, PATH.into(), None)
            .await?;
        let wire: Vec<Wire> =
            serde_json::from_value(reply["devices"].clone()).map_err(|_| Error::Invalid)?;
        Ok(wire
            .into_iter()
            .filter_map(AccountDevice::from_wire)
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_keeps_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let id = install_id(dir.path()).unwrap();
        assert!(is_id(&id) && id.as_bytes()[14] == b'4', "{id}");
        assert_eq!(install_id(dir.path()).unwrap(), id);
        std::fs::write(dir.path().join(FILE), "damaged").unwrap();
        let next = install_id(dir.path()).unwrap();
        assert!(is_id(&next) && next != id);
        assert_eq!(describe(dir.path())["installId"], next);
        // Nowhere to keep one: signing in goes on without it.
        let gone = dir.path().join("missing");
        assert!(describe(&gone).get("installId").is_none());
        assert_eq!(describe(&gone)["kind"], "computer");
    }

    #[test]
    fn names_are_tidied_and_limited() {
        assert_eq!(device_name("  Gaming   PC ").unwrap(), "Gaming PC");
        assert_eq!(device_name(" ").unwrap(), "");
        assert!(device_name(&"é".repeat(50)).is_ok());
        assert!(device_name(&"é".repeat(51)).is_err());
    }

    fn wire(change: Value) -> Option<AccountDevice> {
        let mut device = json!({"id":"0a0a0a0a-1111-4222-8333-444444444444","name":"OFFICE-PC",
            "defaultName":"OFFICE-PC","renamed":false,"kind":"computer","app":"desktop",
            "system":"Windows 11 24H2","appVersion":"1.16.0","current":true,
            "signedInAt":"2026-12-03T00:00:00.000Z","lastActiveAt":"2026-12-29T01:00:00.000Z"});
        for (key, value) in change.as_object().unwrap() {
            device[key] = value.clone();
        }
        AccountDevice::from_wire(serde_json::from_value(device).ok()?)
    }

    #[test]
    fn a_device_is_read_from_the_websites_answer() {
        let pc = wire(json!({})).unwrap();
        assert_eq!(
            (pc.kind, pc.app.as_str()),
            (Kind::Computer, "Invid Desktop 1.16.0")
        );
        assert_eq!(pc.last_active - pc.signed_in, 26 * 86400 + 3600);
        let old =
            wire(json!({"kind":"watch","app":"later","system":null,"appVersion":null})).unwrap();
        assert_eq!(
            (old.kind, old.app.as_str(), old.system.as_str()),
            (Kind::Unknown, "Invid app", "")
        );
        assert!(wire(json!({"id":"../logout"})).is_none());
        assert!(wire(json!({"name":" "})).is_none());
        assert!(wire(json!({"lastActiveAt":"soon"})).is_none());
    }
}
