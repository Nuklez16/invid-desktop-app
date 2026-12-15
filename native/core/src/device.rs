//! Bind a protected 1.0.0 identity to its original account and server. Never
//! create a key or select another account if an imported identity fails.
use crate::{
    migration::NativeProfile,
    session::{Connected, Error},
};
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_engine::{handoff::Store, identity, transport::Transport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use zeroize::Zeroize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Device {
    pub(crate) credential: String,
    pub(crate) bundle: Bundle,
}
impl Drop for Device {
    fn drop(&mut self) {
        self.credential.zeroize();
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Bundle {
    pub(crate) v: u8,
    pub(crate) user_id: u64,
    pub(crate) device_id: String,
    pub(crate) x25519: String,
    pub(crate) mlkem: String,
    pub(crate) ed25519: String,
    pub(crate) created_at: u64,
    pub(crate) sig: String,
}

impl Bundle {
    /// The three public keys, when each has its exact length.
    pub(crate) fn keys(&self) -> Option<[Vec<u8>; 3]> {
        let key = |text: &str, len| B64.decode(text).ok().filter(|v| v.len() == len);
        Some([
            key(&self.ed25519, 32)?,
            key(&self.x25519, 32)?,
            key(&self.mlkem, 1184)?,
        ])
    }

    fn signed(&self) -> Option<Vec<u8>> {
        let mut input = b"invid-e2ee-device-v1\n".to_vec();
        serde_json::to_writer(
            &mut input,
            &(
                self.v,
                self.user_id,
                &self.device_id,
                &self.x25519,
                &self.mlkem,
                &self.ed25519,
                self.created_at,
            ),
        )
        .ok()?;
        Some(input)
    }

    /// Another device's bundle as the server lists it: well formed and
    /// signed by the key it names. Whose it is stays for the pins to decide.
    pub(crate) fn valid(&self) -> bool {
        const SAFE: u64 = 9_007_199_254_740_991;
        let Some([ed, ..]) = self.keys() else {
            return false;
        };
        self.v == 1
            && self.user_id <= SAFE
            && self.created_at <= SAFE
            && B64.decode(&self.device_id).is_ok_and(|v| v.len() == 16)
            && self.signed().is_some_and(|input| {
                B64.decode(&self.sig).is_ok_and(|sig| {
                    sig.len() == 64
                        && UnparsedPublicKey::new(&ED25519, ed)
                            .verify(&input, &sig)
                            .is_ok()
                })
            })
    }
}

impl Device {
    fn sign(&self, input: &[u8]) -> Result<String, Error> {
        let signature = identity::handle(json!({"op":"sign","credential":self.credential,
            "device":self.bundle.device_id,"data":B64.encode(input)}))
        .map_err(|_| Error::Credential)?;
        signature
            .as_str()
            .map(String::from)
            .ok_or(Error::Credential)
    }

    fn verify(&self) -> Result<[u8; 16], Error> {
        let b = &self.bundle;
        if b.v != 1
            || b.created_at > 9_007_199_254_740_991
            || self.credential.is_empty()
            || !B64.decode(&b.x25519).is_ok_and(|v| v.len() == 32)
            || !B64.decode(&b.mlkem).is_ok_and(|v| v.len() == 1184)
        {
            return Err(Error::Credential);
        }
        let input = b.signed().ok_or(Error::Credential)?;
        let ed = B64.decode(&b.ed25519).map_err(|_| Error::Credential)?;
        let sig = B64.decode(&b.sig).map_err(|_| Error::Credential)?;
        UnparsedPublicKey::new(&ED25519, ed)
            .verify(&input, &sig)
            .map_err(|_| Error::Credential)?;
        if self.sign(&input)? != b.sig {
            return Err(Error::Credential);
        }
        B64.decode(&b.device_id)
            .map_err(|_| Error::Credential)?
            .try_into()
            .map_err(|_| Error::Credential)
    }
}

impl NativeProfile {
    fn device(&self, index: usize, user: u64) -> Result<Device, Error> {
        let servers = self.servers();
        let bookmark = servers.bookmarks().get(index).ok_or(Error::Invalid)?;
        let address = format!("{}:{}", bookmark.host.to_ascii_lowercase(), bookmark.port);
        let slot = format!("{address}\0{user}");
        let records = &self.imported.as_ref().ok_or(Error::Credential)?.records;
        let find = |key: &str| {
            records
                .iter()
                .find(|r| r.store == Store::Devices && r.slot == key)
        };
        let record = find(&slot)
            .or_else(|| find(&address))
            .ok_or(Error::Credential)?;
        let data = record.decode().map_err(|_| Error::Credential)?;
        let device: Device = serde_json::from_slice(&data).map_err(|_| Error::Credential)?;
        if device.bundle.user_id != user {
            return Err(Error::Credential);
        }
        Ok(device)
    }

    /// Open an imported profile's session. Invoke the website pass provider
    /// only after checking the device and the live TLS and server identities.
    pub async fn connect_imported<F, Fut>(
        &self,
        index: usize,
        user: u64,
        password: Option<&str>,
        issue: F,
    ) -> Result<Connected, Error>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<zeroize::Zeroizing<String>, Error>>,
    {
        let device = self.device(index, user)?;
        let (device, id) = tokio::task::spawn_blocking(move || {
            let id = device.verify()?;
            Ok::<_, Error>((device, id))
        })
        .await
        .map_err(|_| Error::Credential)??;
        let servers = self.servers();
        let address = servers
            .bookmarks()
            .get(index)
            .map(|b| format!("{}:{}", b.host.to_ascii_lowercase(), b.port))
            .ok_or(Error::Invalid)?;
        let destination = servers.verify(index).await.map_err(Error::Discovery)?;
        let pass = tokio::time::timeout(
            Duration::from_secs(65),
            issue(destination.server_id().to_owned()),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        let grant = destination.login(user, id, &pass, password).await?;
        drop(pass);
        let mut peer = grant.open().await?;
        let mut input = b"invid-device-proof-v2\n".to_vec();
        serde_json::to_writer(
            &mut input,
            &(&device.bundle.device_id, &peer.hello["challenge"]),
        )
        .map_err(|_| Error::Invalid)?;
        let (request, device) = tokio::task::spawn_blocking(move || {
            let proof = device.sign(&input)?;
            let request = serde_json::to_vec(
                &json!({"id":1,"op":"device.register","bundle":device.bundle,"proof":proof}),
            )
            .map_err(|_| Error::Invalid)?;
            Ok::<_, Error>((request, device))
        })
        .await
        .map_err(|_| Error::Credential)??;
        // Pins this computer already holds for the server, read before any
        // roster can arrive. A damaged pin file ends the attempt.
        peer.pins = Some(
            crate::pins::Pins::open(self, &address, user, device.bundle.clone())
                .map_err(|_| Error::Credential)?,
        );
        peer.device = Some(device);
        tokio::time::timeout(Duration::from_secs(10), async {
            Transport::write(&mut peer.transport.send, &request)
                .await
                .map_err(|_| Error::Transport)?;
            // The released server may send presence and quality before the
            // acknowledgement. Retain these in order for the session owner.
            let mut budget = 4 * 1024 * 1024usize;
            while peer.initial_events.len() < 64 {
                let bytes = Transport::read(&mut peer.transport.recv)
                    .await
                    .map_err(|_| Error::Registration)?;
                budget = budget.checked_sub(bytes.len()).ok_or(Error::Invalid)?;
                let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
                if value["re"] == 1 {
                    if value["ok"] != true {
                        return Err(Error::Registration);
                    }
                    return Ok(peer);
                }
                if !value["event"]
                    .as_str()
                    .is_some_and(|e| !e.starts_with("native."))
                {
                    return Err(Error::Invalid);
                }
                peer.initial_events.push(value);
            }
            Err(Error::Registration)
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}
