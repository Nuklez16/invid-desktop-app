//! MLS state is per device. Reject a group that does not match the exact
//! authenticated roster supplied by the channel membership controller.
use openmls::prelude::{
    tls_codec::{Deserialize, Serialize},
    *,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::Provider;
use std::sync::{Arc, Weak};
use std::{
    collections::{HashMap, HashSet},
    error::Error,
};
use zeroize::Zeroize;

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const SUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_AES256GCM_SHA384_Ed25519;
// OpenMLS validates explicit capabilities strictly. Both leaf builders
// must advertise the credential used to bind the pinned Ed25519 key.
fn capabilities() -> Capabilities {
    Capabilities::new(
        None,
        Some(&[SUITE]),
        None,
        None,
        Some(&[CredentialType::Basic]),
    )
}

pub type Roster = HashMap<Vec<u8>, Vec<u8>>;

/// Leaf node lifetimes are not checked. A key package's `not_before` is its
/// creator's clock minus one hour, so more than an hour of skew between two
/// Windows clocks would otherwise fail every group with that device. This is
/// safe here: each group lives for one generation (rotated at least every 30
/// or 60 minutes), packages are made fresh for that generation, and every
/// leaf must match the exact pinned roster (`verify`) before any key is used.
const LIFETIMES: LeafNodeLifetimePolicy = LeafNodeLifetimePolicy::Skip;

pub struct Device {
    provider: Provider,
    signing: SignatureKeyPair,
    credential: CredentialWithKey,
}
// Each device owns one ephemeral provider. Wipe records still held by its
// memory store when the roster is retired, including failed handshakes.
impl Drop for Device {
    fn drop(&mut self) {
        let mut records = self
            .provider
            .storage()
            .values
            .write()
            .unwrap_or_else(|e| e.into_inner());
        for (mut key, mut value) in records.drain() {
            key.zeroize();
            value.zeroize();
        }
    }
}
#[derive(Copy, Clone, PartialEq, Eq)]
pub enum Scope {
    Voice,
    Text,
}
impl Scope {
    fn id(self, id: &[u8]) -> Vec<u8> {
        let prefix: &[u8] = match self {
            Self::Voice => b"invid/2/voice/",
            Self::Text => b"invid/2/text/",
        };
        [prefix, id].concat()
    }
}

/// The key package at this position (in the order given to `add`) failed
/// validation or did not match its pinned device.
#[derive(Debug)]
pub struct Rejected(pub usize);
impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "key package {} rejected", self.0)
    }
}
impl Error for Rejected {}

pub struct Group {
    group: MlsGroup,
    scope: Scope,
    active: Option<Arc<()>>,
    issued: HashSet<Vec<u8>>,
}

impl Device {
    pub fn new(identity: Vec<u8>, signing: SignatureKeyPair) -> Result<Self> {
        let provider = Provider::new().map_err(|_| "cannot initialise libcrux")?;
        if !provider.crypto().supported_ciphersuites().contains(&SUITE) {
            return Err("hybrid suite unavailable".into());
        }
        let credential = CredentialWithKey {
            credential: BasicCredential::new(identity).into(),
            signature_key: signing.to_public_vec().into(),
        };
        Ok(Self {
            provider,
            signing,
            credential,
        })
    }
    pub fn package(&self) -> Result<Vec<u8>> {
        let bundle = KeyPackage::builder()
            .leaf_node_capabilities(capabilities())
            .build(
                SUITE,
                &self.provider,
                &self.signing,
                self.credential.clone(),
            )?;
        Ok(bundle.key_package().tls_serialize_detached()?)
    }
    pub fn create(&self, scope: Scope, id: &[u8]) -> Result<Group> {
        let id = scope.id(id);
        let config = MlsGroupCreateConfig::builder()
            .capabilities(capabilities())
            .ciphersuite(SUITE)
            .use_ratchet_tree_extension(true)
            .build();
        let group = MlsGroup::new_with_group_id(
            &self.provider,
            &self.signing,
            &config,
            GroupId::from_slice(&id),
            self.credential.clone(),
        )?;
        Ok(Group {
            group,
            scope,
            active: None,
            issued: HashSet::new(),
        })
    }
    pub fn join(&self, scope: Scope, id: &[u8], welcome: &[u8], pins: &Roster) -> Result<Group> {
        let MlsMessageBodyIn::Welcome(w) = MlsMessageIn::tls_deserialize_exact(welcome)?.extract()
        else {
            return Err("invalid welcome".into());
        };
        let config = MlsGroupJoinConfig::builder()
            .use_ratchet_tree_extension(true)
            .build();
        // Leaf lifetimes are skipped: see LIFETIMES.
        let group = StagedWelcome::build_from_welcome(&self.provider, &config, w)?
            .skip_lifetime_validation()
            .build()?
            .into_group(&self.provider)?;
        if group.group_id().as_slice() != scope.id(id) || group.ciphersuite() != SUITE {
            return Err("wrong group or suite".into());
        }
        let mut result = Group {
            group,
            scope,
            active: None,
            issued: HashSet::new(),
        };
        result.verify(pins)?;
        Ok(result)
    }
}
impl Group {
    pub fn verify(&mut self, pins: &Roster) -> Result<()> {
        let prior = self.active.take();
        if !self.group.is_active() || self.group.pending_commit().is_some() {
            return Err("inactive epoch".into());
        }
        let mut seen = HashSet::new();
        for member in self.group.members() {
            let identity = member.credential.serialized_content();
            if member.credential.credential_type() != CredentialType::Basic
                || !seen.insert(identity.to_vec())
                || pins.get(identity) != Some(&member.signature_key)
            {
                return Err("unverified member".into());
            }
        }
        if seen.len() != pins.len() {
            return Err("incomplete membership".into());
        }
        self.active = Some(prior.unwrap_or_default());
        Ok(())
    }
    pub fn suspend(&mut self) {
        self.active = None;
    }
    /// `expected[i]` is the device identity that must have made `packages[i]`.
    pub fn add(
        &mut self,
        device: &Device,
        packages: &[Vec<u8>],
        expected: &[Vec<u8>],
        pins: &Roster,
    ) -> Result<Vec<u8>> {
        if packages.len() != expected.len() {
            return Err("unexpected key packages".into());
        }
        self.suspend();
        let mut validated = Vec::with_capacity(packages.len());
        // Check each package on its own so the caller can name the device
        // that sent a bad one instead of failing the whole roster blindly.
        for (index, package) in packages.iter().enumerate() {
            let Ok(pkg) = KeyPackageIn::tls_deserialize_exact(package).map_err(drop).and_then(|p| {
                p.validate_with_lifetime_policy(
                    device.provider.crypto(),
                    ProtocolVersion::Mls10,
                    LIFETIMES,
                )
                .map_err(drop)
            }) else {
                return Err(Rejected(index).into());
            };
            let leaf = pkg.leaf_node();
            let identity = leaf.credential().serialized_content();
            if pkg.ciphersuite() != SUITE
                || identity != expected[index].as_slice()
                || leaf.credential().credential_type() != CredentialType::Basic
                || pins
                    .get(leaf.credential().serialized_content())
                    .map(Vec::as_slice)
                    != Some(leaf.signature_key().as_slice())
            {
                return Err(Rejected(index).into());
            }
            validated.push(pkg);
        }
        let (_, welcome, _) =
            self.group
                .add_members(&device.provider, &device.signing, &validated)?;
        Ok(welcome.to_bytes()?)
    }
    pub fn advance(&mut self, device: &Device, pins: &Roster) -> Result<()> {
        self.suspend();
        let _ = self.group.self_update(
            &device.provider,
            &device.signing,
            LeafNodeParameters::default(),
        )?;
        self.acknowledge(device, pins)
    }
    pub fn acknowledge(&mut self, device: &Device, pins: &Roster) -> Result<()> {
        if self.group.pending_commit().is_none() {
            return Err("no commit".into());
        }
        self.group.merge_pending_commit(&device.provider)?;
        self.issued.clear();
        self.verify(pins)
    }
    pub fn send(&mut self, device: &Device, data: &[u8]) -> Result<Vec<u8>> {
        if self.scope != Scope::Text || self.active.is_none() {
            return Err("group not ready".into());
        }
        Ok(self
            .group
            .create_message(&device.provider, &device.signing, data)?
            .to_bytes()?)
    }
    pub fn receive(
        &mut self,
        device: &Device,
        bytes: &[u8],
        pins: &Roster,
    ) -> Result<(Vec<u8>, Vec<u8>)> {
        let packet = MlsMessageIn::tls_deserialize_exact(bytes)?.try_into_protocol_message()?;
        let msg = self.group.process_message(&device.provider, packet)?;
        let sender = msg.credential().serialized_content().to_vec();
        match msg.into_content() {
            ProcessedMessageContent::ApplicationMessage(body)
                if self.scope == Scope::Text && self.active.is_some() =>
            {
                self.verify(pins)?;
                Ok((sender, body.into_bytes()))
            }
            _ => Err("unexpected group record".into()),
        }
    }
    pub fn confirmation(&self, device: &Device) -> Result<Vec<u8>> {
        if self.active.is_none() {
            return Err("unverified group".into());
        }
        let key = self.group.export_secret(
            device.provider.crypto(),
            "Invid 2 group confirmation",
            self.group.group_id().as_slice(),
            32,
        )?;
        Ok(key.as_slice().to_vec())
    }
    pub fn epoch(&self) -> Result<u32> {
        Ok(self.group.epoch().as_u64().try_into()?)
    }
    pub(crate) fn lease(&self) -> Result<Weak<()>> {
        Ok(Arc::downgrade(
            self.active.as_ref().ok_or("inactive group")?,
        ))
    }
    pub(crate) fn media_key(&mut self, device: &Device, kind: u8, sender: u64) -> Result<Vec<u8>> {
        if self.scope != Scope::Voice
            || self.active.is_none()
            || self.epoch()? == 0
            || !(1..=3).contains(&kind)
        {
            return Err("media epoch unavailable".into());
        }
        let mut context = vec![kind];
        context.extend_from_slice(&sender.to_be_bytes());
        if !self.issued.insert(context.clone()) {
            return Err("stream already initialised in this epoch".into());
        }
        let key =
            self.group
                .export_secret(device.provider.crypto(), "Invid 2 SFrame", &context, 32)?;
        Ok(key.as_slice().to_vec())
    }
}
