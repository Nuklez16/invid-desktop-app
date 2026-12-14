//! Desktop session policy independent of the UI, transport and timer executor.
#![forbid(unsafe_code)]
pub mod reconnect;

use serde::Deserialize;
use std::num::NonZeroU16;

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bookmark {
    pub host: String,
    pub port: NonZeroU16,
    pub name: String,
    pub pin: Option<String>,
    pub server_id: Option<String>,
    #[serde(default)]
    pub startup: bool,
}

#[derive(Deserialize)]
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
        if saved.len() > 20 || saved.iter().filter(|b| b.startup).count() > 1 {
            return Err(ImportError::Ambiguous);
        }
        for (i, b) in saved.iter().enumerate() {
            if b.host.is_empty()
                || b.host.len() > 253
                || !b
                    .host
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-:".contains(&c))
                || b.pin.as_ref().is_some_and(|s| s.trim().is_empty())
                || b.server_id.as_ref().is_some_and(|s| s.trim().is_empty())
            {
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
    const SAVED:&[u8]=br#"[{"host":"home","port":9987,"name":"Home","startup":true},{"host":"work","port":9000,"name":"Work","pin":"original","serverId":"srv"}]"#;
    #[test]
    fn resume_uses_saved_trust() {
        let servers = Servers::read(
            SAVED,
            Some(br#"{"host":"WORK","port":9000,"channelId":"c","channelName":"Lobby"}"#),
        )
        .unwrap();
        let t = servers.startup().unwrap();
        assert_eq!(t.server.pin.as_deref(), Some("original"));
        assert_eq!(t.server.server_id.as_deref(), Some("srv"));
        assert_eq!(t.channel_id, Some("c"));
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
