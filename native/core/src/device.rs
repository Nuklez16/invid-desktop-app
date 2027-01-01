//! Bind a protected device identity to its account and server: one imported
//! from 1.0.0, or one made here when this computer has none for that server
//! and account. Never create a key or select another account if an existing
//! identity fails.
use crate::{
    migration::NativeProfile,
    session::{Connected, Error},
    text::now_ms,
};
use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_engine::{
    handoff::Store,
    identity::{self, Protection},
    transport::Transport,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use zeroize::Zeroize;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Device {
    pub(crate) credential: String,
    pub(crate) bundle: Bundle,
    /// What the credential is sealed with: the profile's own. Not kept.
    #[serde(skip, default = "unread")]
    pub(crate) protection: Protection,
}
/// Until `NativeProfile::device_for` says which.
fn unread() -> Protection {
    Protection::System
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
    /// New protected keys for `user`, with a bundle signed by them, as 1.0.0
    /// makes them (`protectedDevice`).
    fn create(user: u64, created_at: u64, protection: &Protection) -> Result<Self, Error> {
        let mut id = [0u8; 16];
        aws_lc_rs::rand::fill(&mut id).map_err(|_| Error::Credential)?;
        let device_id = B64.encode(id);
        let made = identity::handle_with(protection, json!({"op":"create","device":device_id}))
            .map_err(|_| Error::Credential)?;
        let field = |name: &str| {
            made[name]
                .as_str()
                .map(String::from)
                .ok_or(Error::Credential)
        };
        let mut device = Device {
            credential: field("credential")?,
            bundle: Bundle {
                v: 1,
                user_id: user,
                device_id,
                x25519: field("x25519")?,
                mlkem: field("mlkem")?,
                ed25519: field("ed25519")?,
                created_at,
                sig: String::new(),
            },
            protection: protection.clone(),
        };
        let input = device.bundle.signed().ok_or(Error::Credential)?;
        device.bundle.sig = device.sign(&input)?;
        if !device.bundle.valid() {
            return Err(Error::Credential);
        }
        Ok(device)
    }

    fn sign(&self, input: &[u8]) -> Result<String, Error> {
        let request = json!({"op":"sign","credential":self.credential,
            "device":self.bundle.device_id,"data":B64.encode(input)});
        let signature =
            identity::handle_with(&self.protection, request).map_err(|_| Error::Credential)?;
        signature
            .as_str()
            .map(String::from)
            .ok_or(Error::Credential)
    }

    /// Whether it can join voice: only the app's can. A headless build has no
    /// sound, and the engine's voice opens no key file.
    pub(crate) fn has_voice(&self) -> bool {
        cfg!(feature = "desktop") && matches!(self.protection, Protection::System)
    }

    pub(crate) fn verify(&self) -> Result<[u8; 16], Error> {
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

/// Runs work that may wait for the system's key store, without holding up
/// the other sessions on this thread: one of them may be in voice.
fn aside<T>(work: impl FnOnce() -> T) -> T {
    use tokio::runtime::{Handle, RuntimeFlavor};
    match Handle::try_current().map(|h| h.runtime_flavor()) {
        Ok(RuntimeFlavor::MultiThread) => tokio::task::block_in_place(work),
        _ => work(),
    }
}

/// What a sign-in shows to be let in, besides who the person is.
#[derive(Clone, Copy, Default)]
struct Proof<'a> {
    /// The password the person typed.
    password: Option<&'a str>,
    /// The one saved for the server, sent only where it asks for one.
    saved: Option<&'a crate::server_password::KeptPassword>,
    /// An invite's token.
    invite: Option<&'a str>,
}

impl Proof<'_> {
    /// The password to send a server that was just verified.
    fn password_for(
        &self,
        server: &crate::discovery::Verified<'_>,
    ) -> Option<zeroize::Zeroizing<String>> {
        let saved = || {
            (self.saved)
                .filter(|_| server.status.password_required)
                .and_then(|kept| kept.sent_to(server.server_id()))
        };
        (self.password.or_else(saved)).map(|p| zeroize::Zeroizing::new(p.to_owned()))
    }
}

impl NativeProfile {
    #[cfg(test)]
    pub(crate) fn device(&self, index: usize, user: u64) -> Result<Device, Error> {
        let servers = self.servers();
        self.device_for(servers.bookmarks().get(index).ok_or(Error::Invalid)?, user)
    }

    fn device_for(&self, bookmark: &crate::Bookmark, user: u64) -> Result<Device, Error> {
        let address = format!("{}:{}", bookmark.host.to_ascii_lowercase(), bookmark.port);
        let slot = format!("{address}\0{user}");
        let _guard = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        // One made on this computer comes first: an imported device is not
        // written again, and one made here replaces no imported device.
        let mut made = self.device_file().map_err(|_| Error::Credential)?;
        if let Some(value) = made.remove(&slot) {
            let mut device: Device =
                serde_json::from_value(value).map_err(|_| Error::Credential)?;
            device.protection = self.root.protection().clone();
            if device.bundle.user_id != user {
                return Err(Error::Credential);
            }
            return Ok(device);
        }
        let records = self.imported.iter().flat_map(|p| &p.records);
        let find = |key: &str| {
            records
                .clone()
                .find(|r| r.store == Store::Devices && r.slot == key)
        };
        // A device forgotten here (left the server, reset keys) is not used again.
        let forgotten = made.contains_key(&format!("\u{1}forgotten\0{slot}"));
        if let Some(record) = (!forgotten)
            .then(|| find(&slot).or_else(|| find(&address)))
            .flatten()
        {
            // An imported identity that fails stops here; it is never replaced.
            let data = record.decode().map_err(|_| Error::Credential)?;
            let mut device: Device =
                serde_json::from_slice(&data).map_err(|_| Error::Credential)?;
            device.protection = self.root.protection().clone();
            if device.bundle.user_id != user {
                return Err(Error::Credential);
            }
            return Ok(device);
        }
        // None for this server and account: make one, and keep it before use.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| Error::Credential)?
            .as_millis() as u64;
        let device = Device::create(user, now, self.root.protection())?;
        let value = serde_json::to_value(&device).map_err(|_| Error::Credential)?;
        self.save_device(slot, value)
            .map_err(|_| Error::Credential)?;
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
        let proof = Proof {
            password,
            ..Default::default()
        };
        self.connect_with(&self.servers(), index, user, proof, issue)
            .await
    }

    /// As `connect_imported`, with what is kept here for the server when no
    /// password is given: the invite from joining by a link, and the saved
    /// password. Where the server refuses the invite, the connection is
    /// tried once more without it, and it is not sent again for a day; a
    /// saved password that is refused isn't sent again while the app runs.
    pub async fn connect_saved<F, Fut>(
        &self,
        index: usize,
        user: u64,
        password: Option<&str>,
        issue: F,
    ) -> Result<Connected, Error>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<zeroize::Zeroizing<String>, Error>>,
    {
        self.connect_known(index, user, password, None, issue).await
    }

    /// As `connect_saved`, for a link that leads to a server saved here
    /// already. The bookmark stays as it is. The link's invite is sent for its
    /// channel where that costs a member nothing, and elsewhere only where the
    /// server would ask for its password (see `with_invites`). Once it let
    /// `user` in it is kept, unless one that works is.
    pub async fn connect_opened<F, Fut>(
        &self,
        index: usize,
        user: u64,
        link: &crate::invite::Link,
        issue: F,
    ) -> Result<Connected, Error>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<zeroize::Zeroizing<String>, Error>>,
    {
        self.connect_known(index, user, None, Some(link), issue)
            .await
    }

    async fn connect_known<F, Fut>(
        &self,
        index: usize,
        user: u64,
        password: Option<&str>,
        link: Option<&crate::invite::Link>,
        issue: F,
    ) -> Result<Connected, Error>
    where
        F: Fn(String) -> Fut,
        Fut: Future<Output = Result<zeroize::Zeroizing<String>, Error>>,
    {
        use crate::invite::Stand;
        let servers = self.servers();
        if password.is_some() {
            let proof = Proof {
                password,
                ..Default::default()
            };
            return self.connect_with(&servers, index, user, proof, issue).await;
        }
        // Discovery refuses a server that is not this one, before the invite
        // is sent.
        let bookmark = servers.bookmarks().get(index);
        let id = bookmark.and_then(|b| b.server_id.clone());
        let pin = bookmark.and_then(|b| b.pin);
        let address = bookmark.map(|b| format!("{}:{}", b.host, b.port));
        let own = (address.as_deref()).and_then(|a| self.server_password(a, user));
        let refused = AtomicBool::new(false);
        let saved = id.as_deref().and_then(|id| self.invite(id, user));
        // One for another certificate than the bookmark's is not this
        // server's.
        let opened = link
            .filter(|l| pin.is_none_or(|pin| pin == l.fingerprint))
            .map(|l| l.token());
        let (kept, opened) = crate::invite::sent(saved.as_ref(), opened, now_ms());
        // What the server can do is asked before the invite's turn is chosen;
        // nothing is kept of it with the bookmark.
        let free = opened.is_some()
            && (servers.verify(index).await)
                .map_err(Error::Discovery)?
                .member_invites;
        let (servers, issue, id) = (&servers, &issue, &id);
        let (address, own, refused) = (address.as_deref(), own.as_ref(), &refused);
        let attempt = |stand| async move {
            let proof = match stand {
                Stand::Kept => Proof {
                    invite: kept,
                    ..Default::default()
                },
                // Without an invite, so with the password if one is saved.
                Stand::Nothing => Proof {
                    saved: own,
                    ..Default::default()
                },
                Stand::Opened => Proof {
                    invite: opened,
                    ..Default::default()
                },
            };
            let result = self.connect_with(servers, index, user, proof, issue).await;
            if stand == Stand::Nothing
                && let (Some(address), Some(own)) = (address, own)
            {
                match &result {
                    Err(Error::WrongPassword) => {
                        self.refuse_password(address, user, own);
                        refused.store(true, Ordering::Relaxed);
                        return Err(Error::PasswordRequired);
                    }
                    Ok(peer) if own.unbound() => {
                        if let Some(server) = peer.hello["server"]["id"].as_str() {
                            let _ = self.bind_password(address, user, own, server);
                        }
                    }
                    _ => {}
                }
            }
            if stand == Stand::Kept
                && matches!(result, Err(Error::InviteInvalid(_)))
                && let Some(id) = id
            {
                let _ = self.refuse_invite(id, user, now_ms());
            }
            result
        };
        let (used, mut peer) =
            crate::invite::with_invites(kept.is_some(), opened.is_some(), free, attempt)
                .await
                .map_err(|error| match error {
                    Error::PasswordRequired | Error::InviteOver
                        if refused.load(Ordering::Relaxed) =>
                    {
                        Error::SavedPasswordOver
                    }
                    error => error,
                })?;
        if used == Stand::Kept
            && let (Some(id), Some(invite)) = (id, &saved)
            && invite.refused.is_some()
        {
            // It works again.
            let _ = self.keep_invite(id, user, &invite.token);
        }
        match (used, link, id) {
            (Stand::Opened, Some(link), Some(id)) => {
                // Without it the server asks for its password another time.
                let _ = self.keep_opened(id, user, link.token());
            }
            // The link that was opened is the one kept: it leads there again.
            (Stand::Kept, Some(link), _) if kept == Some(link.token()) => {}
            // It led there once, when the link was opened.
            _ => peer.invite_channel = None,
        }
        Ok(peer)
    }

    /// Joins the server a link leads to. The server is saved, trusted as
    /// `Servers::invited` says, and the invite kept, only once it let `user`
    /// in.
    pub async fn connect_link<F, Fut>(
        &self,
        preview: &crate::invite::Preview,
        user: u64,
        issue: F,
    ) -> Result<Connected, Error>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<zeroize::Zeroizing<String>, Error>>,
    {
        use crate::discovery::Failure;
        let link = &preview.link;
        let refused = |e| {
            Error::Discovery(match e {
                crate::invite::JoinError::Changed | crate::invite::JoinError::Distrusted => {
                    Failure::Changed(link.fingerprint)
                }
                crate::invite::JoinError::Full => Failure::InvalidBookmark,
                crate::invite::JoinError::Failed(failure) => failure,
            })
        };
        let invited = self
            .servers()
            .invited(link, &preview.id, &preview.name, preview.certificate)
            .map_err(refused)?;
        let proof = Proof {
            invite: Some(link.token()),
            ..Default::default()
        };
        let peer = self
            .connect_with(&invited.servers, invited.index, user, proof, issue)
            .await?;
        // The list may have changed while the server was asked: what is
        // saved is worked out again from the one there is now.
        let saved = async {
            let _edit = self.edits.lock().await;
            let invited = self
                .servers()
                .invited(link, &preview.id, &preview.name, preview.certificate)
                .map_err(refused)?;
            self.replace_servers(invited.keep)
                .map_err(|_| Error::Discovery(Failure::Storage))
        }
        .await;
        if let Err(error) = saved {
            peer.transport.shutdown().await;
            return Err(error);
        }
        // Without it the server asks for its password another time.
        let _ = self.keep_invite(&preview.id, user, link.token());
        Ok(peer)
    }

    /// Asks the server whether signing in is worth it, before a place in the
    /// queue and a voice pass are spent on it: it has to answer, be the one
    /// saved and not want a password that only the person can give.
    pub(crate) async fn worth_connecting(
        &self,
        index: usize,
        user: u64,
        password: bool,
    ) -> Result<(), Error> {
        let servers = self.servers();
        let found = servers.verify(index).await.map_err(Error::Discovery)?;
        if !found.status.password_required || password {
            return Ok(());
        }
        let bookmark = servers.bookmarks().get(index);
        let own =
            bookmark.and_then(|b| self.server_password(&format!("{}:{}", b.host, b.port), user));
        if own.is_some_and(|own| own.sent_to(found.server_id()).is_some()) {
            return Ok(());
        }
        let id = bookmark.and_then(|b| b.server_id.as_deref());
        let invite = id.and_then(|id| self.invite(id, user));
        match crate::invite::sent(invite.as_ref(), None, now_ms()) {
            (Some(_), _) => Ok(()),
            (None, _) => Err(Error::PasswordRequired),
        }
    }

    async fn connect_with<F, Fut>(
        &self,
        servers: &crate::Servers,
        index: usize,
        user: u64,
        proof: Proof<'_>,
        issue: F,
    ) -> Result<Connected, Error>
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = Result<zeroize::Zeroizing<String>, Error>>,
    {
        let bookmark = servers.bookmarks().get(index).ok_or(Error::Invalid)?;
        let device = aside(|| self.device_for(bookmark, user))?;
        let (device, id) = tokio::task::spawn_blocking(move || {
            let id = device.verify()?;
            Ok::<_, Error>((device, id))
        })
        .await
        .map_err(|_| Error::Credential)??;
        let address = format!("{}:{}", bookmark.host.to_ascii_lowercase(), bookmark.port);
        let destination = servers.verify(index).await.map_err(Error::Discovery)?;
        let pass = tokio::time::timeout(
            Duration::from_secs(65),
            issue(destination.server_id().to_owned()),
        )
        .await
        .map_err(|_| Error::Timeout)??;
        // Only now is it known who the server is: one that shows another
        // certificate or identity got no further than `verify`.
        let password = proof.password_for(&destination);
        let password = password.as_ref().map(|p| p.as_str());
        let grant = (destination.login(user, id, &pass, password, proof.invite)).await?;
        drop(pass);
        let peer = grant.open().await?;
        self.register(peer, device, &address, user).await
    }

    /// Signs a bot in on the server at `index`, which has to be trusted
    /// already. `known` holds the bot's number once a sign-in has told it, or
    /// 0; the device it goes on with is the one kept here for that bot.
    pub(crate) async fn connect_bot(
        &self,
        index: usize,
        token: &crate::bot::Token,
        known: &AtomicU64,
    ) -> Result<Connected, Error> {
        let servers = self.servers();
        let bookmark = servers.bookmarks().get(index).ok_or(Error::Invalid)?;
        let address = format!("{}:{}", bookmark.host.to_ascii_lowercase(), bookmark.port);
        let mut bot = Some(known.load(Ordering::Relaxed)).filter(|id| *id != 0);
        if bot.is_none() {
            bot = aside(|| self.kept_bot(&address))?;
        }
        // A token doesn't say whose it is. Without a device, or with another
        // bot's, the first sign-in only tells, and registers nothing.
        for _ in 0..2 {
            let device = match bot {
                Some(bot) => {
                    let device = aside(|| self.device_for(bookmark, bot))?;
                    let checked = tokio::task::spawn_blocking(move || {
                        let id = device.verify()?;
                        Ok::<_, Error>((device, id))
                    });
                    Some(checked.await.map_err(|_| Error::Credential)??)
                }
                None => None,
            };
            let id = match &device {
                Some((_, id)) => *id,
                None => crate::e2ee::random::<16>().map_err(|_| Error::Credential)?,
            };
            let destination = servers.verify(index).await.map_err(Error::Discovery)?;
            let peer = destination.login_bot(token, id).await?.open().await?;
            let me = peer.hello["me"]["id"].as_u64().ok_or(Error::Invalid)?;
            known.store(me, Ordering::Relaxed);
            match device {
                Some((device, _)) if bot == Some(me) => {
                    return self.register(peer, device, &address, me).await;
                }
                _ => {
                    peer.transport.shutdown().await;
                    bot = Some(me);
                }
            }
        }
        Err(Error::Identity)
    }

    /// A bot that has a device here for the server at `address`.
    fn kept_bot(&self, address: &str) -> Result<Option<u64>, Error> {
        let _guard = self.devices.lock().unwrap_or_else(|p| p.into_inner());
        let made = self.device_file().map_err(|_| Error::Credential)?;
        let bot = |slot: &String| {
            let id = slot
                .strip_prefix(address)?
                .strip_prefix('\0')?
                .parse()
                .ok()?;
            crate::bot::is_id(id).then_some(id)
        };
        Ok(made.keys().filter_map(bot).max())
    }

    /// Proves which device this is on a connection just opened, and registers
    /// it with the server.
    async fn register(
        &self,
        mut peer: Connected,
        device: Device,
        address: &str,
        user: u64,
    ) -> Result<Connected, Error> {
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
        let (pins, epochs) = aside(|| {
            let pins = crate::pins::Pins::open(self, address, user, device.bundle.clone())?;
            Ok::<_, std::io::Error>((pins, crate::text::load(self, address, user)?))
        })
        .map_err(|_| Error::Credential)?;
        peer.pins = Some(pins);
        peer.epochs = epochs;
        peer.device = Some(device);
        tokio::time::timeout(Duration::from_secs(10), async {
            Transport::write(&mut peer.transport.send, &request)
                .await
                .map_err(|_| Error::Transport)?;
            // The released server may send presence and quality before the
            // acknowledgement. Retain these in order for the session owner.
            let mut budget = 4 * 1024 * 1024usize;
            loop {
                let bytes = Transport::read(&mut peer.transport.recv).await.ok();
                if registered(user, &mut budget, &mut peer.initial_events, bytes)? {
                    return Ok::<_, Error>(());
                }
            }
        })
        .await
        .map_err(|_| Error::Timeout)??;
        Ok(peer)
    }
}
/// Takes a record that comes after `device.register`: true for the server's
/// yes, false for an event, which is kept. `bytes` is None once the
/// connection is lost, as when a server stops, or has no room for the answer.
fn registered(
    user: u64,
    budget: &mut usize,
    events: &mut Vec<Value>,
    bytes: Option<Vec<u8>>,
) -> Result<bool, Error> {
    let bytes = bytes.ok_or(Error::Transport)?;
    *budget = budget.checked_sub(bytes.len()).ok_or(Error::Invalid)?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if value["re"] == 1 {
        if value["ok"] == true {
            return Ok(true);
        }
        let message = || crate::community::display(&value["message"], 300);
        return Err(match value["error"].as_str() {
            Some("busy" | "unavailable") => Error::Unavailable,
            Some("bad_token") => Error::BadToken,
            // A bot has two devices at most, on machines that may be long
            // gone: someone has to take one away.
            Some("full") if crate::bot::is_id(user) => Error::TooManyDevices(message()),
            Some("too_many_devices") => Error::TooManyDevices(message()),
            _ => Error::Registration,
        });
    }
    match value["event"].as_str() {
        Some("closing") => return Err(crate::session::closing(&value)),
        Some(name) if !name.starts_with("native.") => events.push(value),
        _ => return Err(Error::Invalid),
    }
    // Up to 200 channel override records plus registration events.
    match events.len() < 264 {
        true => Ok(false),
        false => Err(Error::Registration),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What registering gives after these records, and then nothing more.
    fn after(user: u64, records: &[Value]) -> (Result<(), Error>, usize) {
        let mut left = records.iter();
        let (mut budget, mut events) = (1 << 20, Vec::new());
        let result = loop {
            let next = left.next().map(|r| serde_json::to_vec(r).unwrap());
            match registered(user, &mut budget, &mut events, next) {
                Ok(false) => {}
                done => break done.map(drop),
            }
        };
        (result, events.len())
    }

    #[test]
    fn a_server_that_stops_while_a_device_registers_is_tried_again() {
        let bot = 1 << 52;
        let presence = json!({"event":"presence","members":[]});
        let ok = json!({"re":1,"ok":true});
        assert_eq!(after(bot, &[presence.clone(), ok]), (Ok(()), 1));
        let refused = |code: &str| json!({"re":1,"ok":false,"error":code,"message":"Why."});
        let closing = |kind: &str| json!({"event":"closing","kind":kind,"reason":"Bye."});
        let many = Error::TooManyDevices("Why.".into());
        for (record, error, again) in [
            // The connection is lost.
            (presence.clone(), Error::Transport, true),
            (refused("busy"), Error::Unavailable, true),
            (refused("unavailable"), Error::Unavailable, true),
            (closing("restart"), Error::Closing("Bye.".into()), true),
            (closing("bot_token"), Error::BotTokenOver, false),
            (closing("bot_deleted"), Error::BotDeleted, false),
            (refused("bad_token"), Error::BadToken, false),
            (refused("full"), many.clone(), false),
            (refused("too_many_devices"), many, false),
            (refused("invalid"), Error::Registration, false),
        ] {
            let (result, _) = after(bot, &[presence.clone(), record.clone()]);
            assert_eq!(result, Err(error.clone()), "{record}");
            assert_eq!(error.retryable(), again, "{record}");
        }
        let native = json!({"event":"native.joined"});
        assert_eq!(after(bot, &[native]).0, Err(Error::Invalid));
    }
}
