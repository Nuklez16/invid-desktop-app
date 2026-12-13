//! A fresh group for one exact roster. The application verifies device
//! pins before passing the roster here. Include the user and sender mapping
//! in the group ID so different views cannot yield the same confirmation.
use crate::groups::{Device, Group, Result, Roster, Scope};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use openmls::prelude::SignatureScheme;
use openmls_basic_credential::SignatureKeyPair;
use serde::Deserialize;
use std::collections::HashMap;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    device: String,
    user: u64,
    sender: u64,
    signing_key: String,
}

pub struct Room {
    id: Vec<u8>,
    pins: Roster,
    scope: Scope,
    leader: bool,
    device: Device,
    group: Option<Group>,
    pub generation: String,
    pub local: u64,
    pub peers: HashMap<u64, u64>,
}

fn bytes<const N: usize>(encoded: &str) -> Result<[u8; N]> {
    B64.decode(encoded)?
        .try_into()
        .map_err(|_| "invalid key length".into())
}
impl Room {
    pub fn new(
        scope: Scope,
        server: &str,
        channel: &str,
        generation: String,
        members: Vec<Member>,
        local: &str,
        secret: Vec<u8>,
    ) -> Result<Self> {
        let secret = Zeroizing::new(secret);
        if members.is_empty() || secret.len() != 32 {
            return Err("missing roster or device".into());
        }
        let leader = members[0].device == local;
        let mut id = serde_json::to_vec(&(server, channel))?;
        id.extend_from_slice(&bytes::<32>(&generation)?);
        let mut pins = Roster::new();
        let mut peers = HashMap::new();
        let mut own = None;
        for member in members {
            let identity = bytes::<16>(&member.device)?;
            let key = bytes::<32>(&member.signing_key)?;
            if member.user == 0
                || member.sender == 0
                || peers.insert(member.sender, member.user).is_some()
                || pins.insert(identity.to_vec(), key.to_vec()).is_some()
            {
                return Err("invalid voice roster".into());
            }
            id.extend_from_slice(&identity);
            id.extend_from_slice(&member.user.to_be_bytes());
            id.extend_from_slice(&member.sender.to_be_bytes());
            id.extend_from_slice(&key);
            if member.device == local {
                let signing = SignatureKeyPair::from_raw(
                    SignatureScheme::ED25519,
                    secret.to_vec(),
                    key.to_vec(),
                );
                own = Some((member.sender, Device::new(identity.to_vec(), signing)?));
            }
        }
        let (local, device) = own.ok_or("missing own device")?;
        peers.remove(&local);
        Ok(Self {
            id,
            pins,
            scope,
            leader,
            device,
            group: None,
            generation,
            local,
            peers,
        })
    }
    pub fn package(&self) -> Result<Option<String>> {
        if self.leader {
            return Ok(None);
        }
        Ok(Some(B64.encode(self.device.package()?)))
    }
    pub fn welcome(&mut self, packages: &[String]) -> Result<(String, String)> {
        if !self.leader || self.group.is_some() || packages.len() != self.peers.len() {
            return Err("unexpected key packages".into());
        }
        let packages = packages
            .iter()
            .map(|p| B64.decode(p))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut group = self.device.create(self.scope, &self.id)?;
        let welcome = group.add(&self.device, &packages, &self.pins)?;
        group.acknowledge(&self.device, &self.pins)?;
        let confirmation = B64.encode(group.confirmation(&self.device)?);
        self.group = Some(group);
        Ok((B64.encode(welcome), confirmation))
    }
    pub fn accept(&mut self, welcome: &str) -> Result<String> {
        if self.leader || self.group.is_some() {
            return Err("unexpected welcome".into());
        }
        let group = self
            .device
            .join(self.scope, &self.id, &B64.decode(welcome)?, &self.pins)?;
        if group.epoch()? != 1 {
            return Err("unexpected initial epoch".into());
        }
        let confirmation = B64.encode(group.confirmation(&self.device)?);
        self.group = Some(group);
        Ok(confirmation)
    }
    pub fn solo(&mut self) -> Result<String> {
        if !self.peers.is_empty() || self.group.is_some() {
            return Err("unexpected solo group".into());
        }
        let mut group = self.device.create(self.scope, &self.id)?;
        group.verify(&self.pins)?;
        group.advance(&self.device, &self.pins)?;
        let confirmation = B64.encode(group.confirmation(&self.device)?);
        self.group = Some(group);
        Ok(confirmation)
    }
    pub fn open(&mut self, packet: &[u8]) -> Result<(String, Vec<u8>)> {
        let group = self.group.as_mut().ok_or("text encryption pending")?;
        let (device, data) = group.receive(&self.device, packet, &self.pins)?;
        Ok((B64.encode(device), data))
    }
    pub fn keys(&mut self) -> Result<(&mut Group, &Device)> {
        Ok((
            self.group.as_mut().ok_or("group encryption pending")?,
            &self.device,
        ))
    }
}
