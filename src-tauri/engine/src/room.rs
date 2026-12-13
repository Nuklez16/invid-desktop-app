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

/// A peer's key package was refused. Holds that peer's device ID as the
/// server knows it, so it can be reported with `voice.reject`.
#[derive(Debug)]
pub struct Rejected(pub String);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "key package from {} rejected", self.0)
    }
}
impl std::error::Error for Rejected {}

pub struct Room {
    id: Vec<u8>,
    /// Peer devices in roster order, without the leader: the order the
    /// server sends their key packages in.
    order: Vec<String>,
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
        let order = members[1..].iter().map(|m| m.device.clone()).collect();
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
                // A wrong key here (a stale pin or a substituted roster) would
                // only surface as a bad self-signature at the leader.
                if ed25519_dalek::SigningKey::from_bytes(secret[..].try_into()?)
                    .verifying_key()
                    .to_bytes()
                    != key
                {
                    return Err("local key mismatch".into());
                }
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
            order,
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
        let mut decoded = Vec::with_capacity(packages.len());
        for (package, device) in packages.iter().zip(&self.order) {
            decoded.push(B64.decode(package).map_err(|_| Rejected(device.clone()))?);
        }
        let packages = decoded;
        let mut group = self.device.create(self.scope, &self.id)?;
        let welcome = group
            .add(&self.device, &packages, &self.identities()?, &self.pins)
            .map_err(|error| match error.downcast_ref::<crate::groups::Rejected>() {
                Some(rejected) => match self.order.get(rejected.0) {
                    Some(device) => Rejected(device.clone()).into(),
                    None => error,
                },
                None => error,
            })?;
        group.acknowledge(&self.device, &self.pins)?;
        let confirmation = B64.encode(group.confirmation(&self.device)?);
        self.group = Some(group);
        Ok((B64.encode(welcome), confirmation))
    }
    fn identities(&self) -> Result<Vec<Vec<u8>>> {
        self.order
            .iter()
            .map(|device| Ok(bytes::<16>(device)?.to_vec()))
            .collect()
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
