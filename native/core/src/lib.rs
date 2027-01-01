//! Desktop session policy independent of the UI, transport and timer executor.
#![forbid(unsafe_code)]
pub mod account;
pub mod account_devices;
pub mod asked;
pub mod audio_profile;
pub mod avatars;
pub mod away;
pub mod bookmark_layout;
pub mod bookmarks_sync;
pub mod bot;
pub mod client_info;
pub mod command;
pub mod community;
pub mod connections;
mod device;
pub mod discovery;
mod e2ee;
pub mod file_list;
pub mod inbox;
pub mod invite;
pub mod invite_link;
pub mod link_preview;
pub mod local_time;
mod logins;
mod loss;
mod mentions;
pub mod migration;
pub mod moderation;
pub mod network;
mod pins;
pub mod profile_preview;
pub mod reconnect;
pub mod recording;
pub mod server_icon;
pub mod server_password;
pub mod session;
pub mod settings;
pub mod share;
pub mod sidebar;
pub mod sounds;
pub mod status;
pub mod text;
pub mod vault;
pub mod video;
#[cfg_attr(not(feature = "desktop"), path = "video_codec/headless.rs")]
mod video_codec;
pub mod voice;
pub mod voice_note;
pub mod voice_settings;
mod voice_tls;
pub mod watch;
pub mod webhook;
pub mod whisper;

use serde::{Deserialize, Serialize};
use std::num::NonZeroU16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityError {
    ChangedCertificate,
    ChangedServer,
    ClaimedElsewhere,
}

// Omitted fields represent a legacy bookmark. Explicit nulls and malformed
// values require investigation instead of silently dropping trust material.
fn read_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn read_pin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<[u8; 32]>, D::Error> {
    use serde::de::Error;
    let s = String::deserialize(d)?;
    let mut pin = [0; 32];
    let mut digits = s.bytes().filter(|c| *c != b':');
    for byte in &mut pin {
        let mut digit = || {
            digits
                .next()
                .and_then(|c| char::from(c).to_digit(16))
                .ok_or_else(|| D::Error::custom("invalid SHA-256 pin"))
        };
        *byte = (digit()? * 16 + digit()?) as u8;
    }
    if digits.next().is_some() {
        return Err(D::Error::custom("invalid SHA-256 pin"));
    }
    Ok(Some(pin))
}

fn write_pin<S: serde::Serializer>(pin: &Option<[u8; 32]>, s: S) -> Result<S::Ok, S::Error> {
    let hex: Vec<String> = pin
        .iter()
        .flatten()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    s.serialize_str(&hex.join(":"))
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bookmark {
    pub host: String,
    pub port: NonZeroU16,
    pub name: String,
    #[serde(
        default,
        deserialize_with = "read_pin",
        serialize_with = "write_pin",
        skip_serializing_if = "Option::is_none"
    )]
    pub pin: Option<[u8; 32]>,
    #[serde(
        default,
        deserialize_with = "read_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub server_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub startup: bool,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Resume {
    host: String,
    port: NonZeroU16,
    channel_id: Option<String>,
    channel_name: Option<String>,
}

/// Validated 0.7 records. Sensitive values are deliberately excluded from Debug.
pub struct Servers {
    saved: Vec<Bookmark>,
    resume: Option<Resume>,
}

pub struct Target<'a> {
    pub server: &'a Bookmark,
    pub channel_id: Option<&'a str>,
    pub channel_name: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    TooLarge,
    InvalidRecord,
    Ambiguous,
}

/// Most saved servers a list holds.
const MAX_SERVERS: usize = 20;
/// The port 1.0.0 assumes when an address has none.
pub const DEFAULT_PORT: u16 = 9987;

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
}

/// Read `host`, `host:port` or `[ipv6]:port`, optionally with a scheme or path
/// as pasted from a browser. The host comes back lowercase.
pub fn parse_address(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    let text = text.split_once("://").map_or(text, |(scheme, rest)| {
        if scheme.bytes().all(|c| c.is_ascii_alphabetic()) && !scheme.is_empty() {
            rest
        } else {
            text
        }
    });
    parse_endpoint(text.split('/').next().unwrap_or_default())
}

/// `host`, `host:port` or `[ipv6]:port` and nothing else.
fn parse_endpoint(text: &str) -> Option<(String, u16)> {
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (host, tail) = rest.split_once(']')?;
            host.parse::<std::net::Ipv6Addr>().ok()?;
            (
                host,
                if tail.is_empty() {
                    ""
                } else {
                    tail.strip_prefix(':')?
                },
            )
        }
        None => text.split_once(':').unwrap_or((text, "")),
    };
    let port = if port.is_empty() && !text.ends_with(':') {
        DEFAULT_PORT
    } else if (1..=5).contains(&port.len()) && port.bytes().all(|c| c.is_ascii_digit()) {
        port.parse().ok().filter(|p| *p != 0)?
    } else {
        return None;
    };
    valid_endpoint(host)?;
    Some((host.to_ascii_lowercase(), port))
}

/// A name or IP address; a colon is only valid in an IPv6 address.
fn valid_endpoint(host: &str) -> Option<()> {
    let plain = !host.contains(':') || host.parse::<std::net::Ipv6Addr>().is_ok();
    (valid_host(host) && plain).then_some(())
}

/// Why a typed address could not be saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddError {
    /// Not a host name or IP address, with an optional port, or a bad name.
    Invalid,
    /// Already saved.
    Duplicate,
    /// The list holds as many servers as it can.
    Full,
    /// A session or another change is in progress.
    Busy,
    Storage,
}

impl Servers {
    /// Decode localStorage values without writing or replacing existing trust.
    /// Never salvage a partial list by discarding an invalid pin.
    pub fn read(saved: &[u8], resume: Option<&[u8]>) -> Result<Self, ImportError> {
        if saved.len() > 256 * 1024 || resume.is_some_and(|r| r.len() > 16384) {
            return Err(ImportError::TooLarge);
        }
        let saved: Vec<Bookmark> =
            serde_json::from_slice(saved).map_err(|_| ImportError::InvalidRecord)?;
        let resume = resume
            .map(serde_json::from_slice)
            .transpose()
            .map_err(|_| ImportError::InvalidRecord)?;
        Self::checked(saved, resume)
    }

    fn checked(saved: Vec<Bookmark>, resume: Option<Resume>) -> Result<Self, ImportError> {
        if saved.len() > MAX_SERVERS || saved.iter().filter(|b| b.startup).count() > 1 {
            return Err(ImportError::Ambiguous);
        }
        for (i, b) in saved.iter().enumerate() {
            if !valid_host(&b.host) || b.server_id.as_ref().is_some_and(|s| s.trim().is_empty()) {
                return Err(ImportError::InvalidRecord);
            }
            if saved[..i]
                .iter()
                .any(|other| other.port == b.port && other.host.eq_ignore_ascii_case(&b.host))
            {
                return Err(ImportError::Ambiguous);
            }
        }
        Ok(Self { saved, resume })
    }

    /// The list in the 0.7 bookmark format, for the protected native store.
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(&self.saved).unwrap_or_else(|_| b"[]".to_vec())
    }

    /// The list with one server's trust replaced by what a person has just
    /// confirmed: the certificate they saw and the identity served under it.
    pub fn trusted(
        &self,
        index: usize,
        pin: [u8; 32],
        server_id: &str,
        name: &str,
    ) -> Result<Self, ImportError> {
        let mut saved = self.saved.clone();
        let entry = saved.get_mut(index).ok_or(ImportError::InvalidRecord)?;
        entry.pin = Some(pin);
        entry.server_id = Some(server_id.to_owned());
        entry.name = name.to_owned();
        Self::checked(saved, self.resume.clone())
    }

    /// The list after a sync with the account: servers without an identity
    /// stay as they are, synced ones keep their place and local trust (an
    /// address taken from the account keeps it too: the server's identity
    /// is still checked on connect), ones removed elsewhere go, and new ones
    /// arrive last with no trust.
    pub(crate) fn synced<'a>(
        &self,
        result: impl Iterator<Item = (&'a str, &'a str, &'a str, u16)> + Clone,
    ) -> Result<Self, ImportError> {
        let mut saved = Vec::new();
        for b in &self.saved {
            match &b.server_id {
                None => saved.push(b.clone()),
                Some(id) => {
                    if let Some((_, name, host, port)) =
                        result.clone().find(|(other, ..)| other == id)
                    {
                        saved.push(Bookmark {
                            name: name.to_owned(),
                            host: host.to_owned(),
                            port: NonZeroU16::new(port).ok_or(ImportError::InvalidRecord)?,
                            ..b.clone()
                        });
                    }
                }
            }
        }
        for (id, name, host, port) in result {
            if self
                .saved
                .iter()
                .any(|b| b.server_id.as_deref() == Some(id))
            {
                continue;
            }
            saved.push(Bookmark {
                host: host.to_owned(),
                port: NonZeroU16::new(port).ok_or(ImportError::InvalidRecord)?,
                name: name.to_owned(),
                pin: None,
                server_id: Some(id.to_owned()),
                startup: false,
            });
        }
        Self::checked(saved, self.resume.clone())
    }

    /// The list with a server added after the others, with no trust yet: the
    /// first connection asks the person to confirm its certificate. The
    /// address is read as `parse_address` does; a blank name shows the address.
    /// A full list is `TooLarge`, a saved address `Ambiguous`.
    pub fn added(&self, host: &str, port: u16, name: &str) -> Result<Self, ImportError> {
        let host = host.trim().to_ascii_lowercase();
        valid_endpoint(&host).ok_or(ImportError::InvalidRecord)?;
        let name = name.trim();
        let name = if name.is_empty() {
            if port == DEFAULT_PORT {
                host.clone()
            } else {
                format!("{host}:{port}")
            }
        } else {
            name.to_owned()
        };
        if name.chars().count() > 128 || name.chars().any(char::is_control) {
            return Err(ImportError::InvalidRecord);
        }
        if self.saved.len() >= MAX_SERVERS {
            return Err(ImportError::TooLarge);
        }
        let mut saved = self.saved.clone();
        saved.push(Bookmark {
            host,
            port: NonZeroU16::new(port).ok_or(ImportError::InvalidRecord)?,
            name,
            pin: None,
            server_id: None,
            startup: false,
        });
        Self::checked(saved, self.resume.clone())
    }

    /// The list with only `index` (or none) marked to connect on startup.
    pub fn with_startup(&self, index: Option<usize>) -> Result<Self, ImportError> {
        if index.is_some_and(|i| i >= self.saved.len()) {
            return Err(ImportError::InvalidRecord);
        }
        let mut saved = self.saved.clone();
        for (i, b) in saved.iter_mut().enumerate() {
            b.startup = Some(i) == index;
        }
        Self::checked(saved, self.resume.clone())
    }

    /// The list without one server. Its device and archive keys are kept.
    /// The position of the server at `host:port`.
    pub(crate) fn at(&self, address: &str) -> Option<usize> {
        (self.saved.iter()).position(|b| format!("{}:{}", b.host, b.port) == address)
    }

    /// The list with one server's name and address changed. Its certificate
    /// pin and identity stay: if the new address answers as another server,
    /// connecting is refused until the person forgets the old identity. A
    /// blank name shows the address. An address another server holds is
    /// `Ambiguous`.
    pub fn edited(
        &self,
        index: usize,
        name: &str,
        host: &str,
        port: u16,
    ) -> Result<Self, ImportError> {
        let host = host.trim().to_ascii_lowercase();
        valid_endpoint(&host).ok_or(ImportError::InvalidRecord)?;
        let name = name.trim();
        let name = if name.is_empty() {
            if port == DEFAULT_PORT {
                host.clone()
            } else {
                format!("{host}:{port}")
            }
        } else {
            name.to_owned()
        };
        if name.chars().count() > 128 || name.chars().any(char::is_control) {
            return Err(ImportError::InvalidRecord);
        }
        let mut saved = self.saved.clone();
        let entry = saved.get_mut(index).ok_or(ImportError::InvalidRecord)?;
        entry.host = host;
        entry.port = NonZeroU16::new(port).ok_or(ImportError::InvalidRecord)?;
        entry.name = name;
        Self::checked(saved, self.resume.clone())
    }

    /// The list with one server's certificate pin and identity forgotten:
    /// its next connection asks about it as a new server.
    pub fn forgotten(&self, index: usize) -> Result<Self, ImportError> {
        let mut saved = self.saved.clone();
        let entry = saved.get_mut(index).ok_or(ImportError::InvalidRecord)?;
        entry.pin = None;
        entry.server_id = None;
        Self::checked(saved, self.resume.clone())
    }

    pub fn without(&self, index: usize) -> Result<Self, ImportError> {
        let mut saved = self.saved.clone();
        if index >= saved.len() {
            return Err(ImportError::InvalidRecord);
        }
        saved.remove(index);
        Self::checked(saved, self.resume.clone())
    }

    /// Additional identity checks after a successful, policy-compliant TLS
    /// handshake and before requesting a website voice pass. The handshake
    /// must separately verify public trust or explicit self-signed consent.
    pub fn verify_identity(
        &self,
        destination: &Bookmark,
        peer_pin: &[u8; 32],
        claimed: &str,
        trusted: Option<&[u8; 32]>,
    ) -> Result<(), IdentityError> {
        if claimed.trim().is_empty() {
            return Err(IdentityError::ChangedServer);
        }
        let same = |b: &Bookmark| {
            b.port == destination.port && b.host.eq_ignore_ascii_case(&destination.host)
        };
        for b in self.saved.iter().chain(std::iter::once(destination)) {
            if same(b) {
                // A person who has just trusted a certificate other than the
                // saved one accepts a rebuilt server: its identity is new too.
                // An identity another saved server holds is still refused.
                if trusted == Some(peer_pin) && b.pin.as_ref().is_some_and(|pin| pin != peer_pin) {
                    continue;
                }
                if b.pin.as_ref().is_some_and(|pin| pin != peer_pin) {
                    return Err(IdentityError::ChangedCertificate);
                }
                if b.server_id.as_deref().is_some_and(|id| id != claimed) {
                    return Err(IdentityError::ChangedServer);
                }
            } else if b.server_id.as_deref() == Some(claimed) {
                return Err(IdentityError::ClaimedElsewhere);
            }
        }
        Ok(())
    }

    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.saved
    }

    /// Only a saved entry can supply the destination and trust material.
    /// The caller still verifies the certificate, server ID and channel authorisation.
    pub fn startup(&self) -> Option<Target<'_>> {
        if let Some(r) = &self.resume
            && let Some(server) = self
                .saved
                .iter()
                .find(|b| b.port == r.port && b.host.eq_ignore_ascii_case(&r.host))
        {
            let channel_id = r.channel_id.as_deref().filter(|id| !id.is_empty());
            return Some(Target {
                server,
                channel_id,
                channel_name: channel_id.and(r.channel_name.as_deref()),
            });
        }
        self.saved.iter().find(|b| b.startup).map(|server| Target {
            server,
            channel_id: None,
            channel_name: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAVED:&[u8]=br#"[{"host":"home","port":9987,"name":"Home","startup":true},{"host":"work","port":9000,"name":"Work","pin":"AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB","serverId":"srv"}]"#;
    #[test]
    fn resume_uses_saved_trust() {
        let servers = Servers::read(
            SAVED,
            Some(br#"{"host":"WORK","port":9000,"channelId":"c","channelName":"Lobby"}"#),
        )
        .unwrap();
        let t = servers.startup().unwrap();
        assert_eq!(t.server.pin, Some([0xab; 32]));
        assert_eq!(t.server.server_id.as_deref(), Some("srv"));
        assert_eq!(t.channel_id, Some("c"));
    }
    #[test]
    fn addresses_are_read_like_1_0_0() {
        let ok = |t: &str| parse_address(t);
        assert_eq!(ok("example.com"), Some(("example.com".into(), 9987)));
        assert_eq!(ok(" Example.COM:9000 "), Some(("example.com".into(), 9000)));
        assert_eq!(ok("[::1]:9987"), Some(("::1".into(), 9987)));
        assert_eq!(ok("[2001:DB8::1]"), Some(("2001:db8::1".into(), 9987)));
        assert_eq!(ok("203.0.113.5"), Some(("203.0.113.5".into(), 9987)));
        assert_eq!(
            ok("https://host.example:1/path"),
            Some(("host.example".into(), 1))
        );
        for bad in [
            "",
            " ",
            "::1",
            "[::1",
            "[::1]:",
            "[::1]x",
            "[host]:9",
            "a:",
            "a:0",
            "a:65536",
            "a:12x",
            "a:1:2",
            "a b",
            "ex_ample",
            "[::1]:99999",
            &"a".repeat(254),
        ] {
            assert_eq!(parse_address(bad), None, "{bad}");
        }
    }
    #[test]
    fn added_servers_are_validated_like_saved_ones() {
        let servers = Servers::read(SAVED, None).unwrap();
        let next = servers.added(" New.Example ", 9987, "  ").unwrap();
        let b = &next.bookmarks()[2];
        assert_eq!(
            (b.host.as_str(), b.port.get(), b.name.as_str()),
            ("new.example", 9987, "new.example")
        );
        assert!(b.pin.is_none() && b.server_id.is_none() && !b.startup);
        // The result is a list `read` accepts as it is.
        assert!(Servers::read(&next.to_json(), None).is_ok());
        assert_eq!(
            servers.added("::1", 9000, "Me").unwrap().bookmarks()[2].name,
            "Me"
        );
        assert_eq!(
            servers.added("h", 9000, "").unwrap().bookmarks()[2].name,
            "h:9000"
        );
        assert_eq!(
            servers.added("h", 0, "x").err(),
            Some(ImportError::InvalidRecord)
        );
        assert_eq!(
            servers.added("bad host", 1, "x").err(),
            Some(ImportError::InvalidRecord)
        );
        assert_eq!(
            servers.added("a:b", 1, "x").err(),
            Some(ImportError::InvalidRecord)
        );
        assert_eq!(
            servers.added("h", 1, "a\nb").err(),
            Some(ImportError::InvalidRecord)
        );
        assert_eq!(
            servers.added("h", 1, &"n".repeat(129)).err(),
            Some(ImportError::InvalidRecord)
        );
        // Same host and port, whatever the case; another port is another server.
        assert_eq!(
            servers.added("HOME", 9987, "x").err(),
            Some(ImportError::Ambiguous)
        );
        assert!(servers.added("home", 9988, "x").is_ok());
        // The original is untouched.
        assert_eq!(servers.bookmarks().len(), 2);
    }
    #[test]
    fn added_servers_stop_at_the_limit() {
        let mut servers = Servers::read(b"[]", None).unwrap();
        for i in 0..20 {
            servers = servers.added(&format!("h{i}"), 9987, "").unwrap();
        }
        assert_eq!(
            servers.added("extra", 9987, "").err(),
            Some(ImportError::TooLarge)
        );
        assert_eq!(servers.bookmarks().len(), 20);
    }
    #[test]
    fn cannot_hide_pins_or_claim_another_bookmark() {
        let servers = Servers::read(SAVED, None).unwrap();
        let mut destination: Bookmark =
            serde_json::from_str(r#"{"host":"WORK","port":9000,"name":"Direct"}"#).unwrap();
        assert_eq!(
            servers.verify_identity(&destination, &[0xab; 32], "srv", None),
            Ok(())
        );
        assert_eq!(
            servers.verify_identity(&destination, &[0xcd; 32], "srv", None),
            Err(IdentityError::ChangedCertificate)
        );
        assert_eq!(
            servers.verify_identity(&destination, &[0xab; 32], "other", None),
            Err(IdentityError::ChangedServer)
        );
        destination.host = "other".into();
        assert_eq!(
            servers.verify_identity(&destination, &[0xab; 32], "srv", None),
            Err(IdentityError::ClaimedElsewhere)
        );
        for pin in ["null", r#""no""#, r#""ab:cd""#] {
            let data = format!(r#"[{{"host":"a","port":1,"name":"A","pin":{pin}}}]"#);
            assert!(Servers::read(data.as_bytes(), None).is_err());
        }
    }

    #[test]
    fn explicit_trust_accepts_a_rebuilt_server_only() {
        let servers = Servers::read(SAVED, None).unwrap();
        let work = &servers.bookmarks()[1];
        let new = [0xcd; 32];
        // Trusting the new certificate lets the server change its identity.
        assert_eq!(
            servers.verify_identity(work, &new, "rebuilt", Some(&new)),
            Ok(())
        );
        // The trust names one certificate: another is still a change.
        assert_eq!(
            servers.verify_identity(work, &[0xee; 32], "rebuilt", Some(&new)),
            Err(IdentityError::ChangedCertificate)
        );
        // The saved certificate with another identity was never trusted again.
        assert_eq!(
            servers.verify_identity(work, &[0xab; 32], "rebuilt", Some(&[0xab; 32])),
            Err(IdentityError::ChangedServer)
        );
        // Nor may the other saved server claim this one's identity.
        let home = &servers.bookmarks()[0];
        assert_eq!(
            servers.verify_identity(home, &new, "srv", Some(&new)),
            Err(IdentityError::ClaimedElsewhere)
        );
    }

    #[test]
    fn trust_and_removal_round_trip() {
        let servers = Servers::read(SAVED, None).unwrap();
        let next = servers.trusted(1, [0xcd; 32], "rebuilt", "Work 2").unwrap();
        let next = Servers::read(&next.to_json(), None).unwrap();
        assert_eq!(next.bookmarks()[1].pin, Some([0xcd; 32]));
        assert_eq!(next.bookmarks()[1].server_id.as_deref(), Some("rebuilt"));
        assert!(next.bookmarks()[0].startup && next.bookmarks()[0].pin.is_none());
        let next = Servers::read(&next.without(0).unwrap().to_json(), None).unwrap();
        assert_eq!(next.bookmarks().len(), 1);
        assert_eq!(next.bookmarks()[0].name, "Work 2");
        assert!(next.without(1).is_err());
        assert!(next.without(0).unwrap().bookmarks().is_empty());
    }

    #[test]
    fn edits_keep_trust_and_forgetting_clears_it() {
        let servers = Servers::read(SAVED, None).unwrap();
        let trusted = servers.trusted(1, [0xcd; 32], "work-id", "Work").unwrap();
        let moved = trusted.edited(1, " Office ", "NEW.example", 9000).unwrap();
        let moved = Servers::read(&moved.to_json(), None).unwrap();
        let b = &moved.bookmarks()[1];
        assert_eq!(
            (b.name.as_str(), b.host.as_str(), b.port.get()),
            ("Office", "new.example", 9000)
        );
        assert_eq!(
            (b.pin, b.server_id.as_deref()),
            (Some([0xcd; 32]), Some("work-id"))
        );
        // A blank name shows the address; another server's address is refused.
        assert_eq!(
            moved.edited(1, "", "lan", 9987).unwrap().bookmarks()[1].name,
            "lan"
        );
        let other = moved.bookmarks()[0].host.clone();
        let port = moved.bookmarks()[0].port.get();
        assert_eq!(
            moved.edited(1, "x", &other, port).err(),
            Some(ImportError::Ambiguous)
        );
        assert_eq!(
            moved.edited(1, "x", "bad host", 1).err(),
            Some(ImportError::InvalidRecord)
        );
        assert_eq!(
            moved.edited(9, "x", "lan", 1).err(),
            Some(ImportError::InvalidRecord)
        );
        let forgot = moved.forgotten(1).unwrap();
        assert_eq!(
            (
                forgot.bookmarks()[1].pin,
                forgot.bookmarks()[1].server_id.as_deref()
            ),
            (None, None)
        );
        assert_eq!(forgot.bookmarks()[1].name, "Office");
    }

    #[test]
    fn removed_destination_cannot_supply_channel() {
        let servers = Servers::read(
            SAVED,
            Some(br#"{"host":"work","port":9001,"channelId":"c"}"#),
        )
        .unwrap();
        let t = servers.startup().unwrap();
        assert_eq!(t.server.host, "home");
        assert!(t.channel_id.is_none());
        assert!(Servers::read(b"[]", None).unwrap().startup().is_none());
    }
    #[test]
    fn reject_ambiguous_or_corrupt_trust() {
        assert!(
            Servers::read(
                br#"[{"host":"a","name":"A","port":1},{"host":"A","name":"B","port":1}]"#,
                None
            )
            .is_err()
        );
        assert!(
            Servers::read(SAVED, Some(br#"{"host":"work","port":9000,"pin":"other"}"#)).is_err()
        );
        assert!(Servers::read(br#"[{"host":"a","port":0,"name":"A"}]"#, None).is_err());
        assert!(Servers::read(&vec![0; 262145], None).is_err());
    }
}

#[cfg(target_os = "linux")]
pub mod ipc;
