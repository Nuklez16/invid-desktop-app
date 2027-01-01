//! Invid E2EE v1 text archive: key wraps, commits and sealed messages, byte
//! for byte as the 1.0.0 client built them (see the voice server's
//! docs/e2ee.md). Device secrets never enter this module: the
//! protected identity signs and derives wrapping keys through `DeviceKeys`.
use crate::{command::Invocation, device::Bundle};
use aws_lc_rs::{aead, digest, hmac, rand, signature};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use invid_engine::identity::{self, Protection};
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use zeroize::Zeroizing;

/// An epoch secret or a key derived from one.
pub(crate) type Secret = Zeroizing<[u8; 32]>;

/// Anything malformed, forged or undecryptable. Callers never learn which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Invalid;

type Result<T> = std::result::Result<T, Invalid>;

const SAFE: u64 = 9_007_199_254_740_991;
const DEVICE_BYTES: usize = 16;
const IV_BYTES: usize = 12;
const UID_BYTES: usize = 16;

/// What only this computer's protected device key can do.
pub(crate) trait DeviceKeys: Send + Sync {
    fn device(&self) -> &str;
    /// An Ed25519 signature (b64) over one of the allowed signature domains.
    fn sign(&self, input: &[u8]) -> Result<String>;
    /// The wrapping key for a wrap addressed to this device: HKDF-SHA-384
    /// over both shared secrets, with the wrap context as info.
    fn derive(&self, info: &[u8]) -> Result<Secret>;
}

/// The protected identity, through the engine's device operations.
pub(crate) struct Protected {
    pub(crate) device: String,
    pub(crate) credential: Zeroizing<String>,
    /// What the credential is sealed with.
    pub(crate) protection: Protection,
}

impl Protected {
    pub(crate) fn of(device: &crate::device::Device) -> Self {
        Self {
            device: device.bundle.device_id.clone(),
            credential: Zeroizing::new(device.credential.clone()),
            protection: device.protection.clone(),
        }
    }

    fn ask(&self, op: &str, data: &[u8]) -> Result<serde_json::Value> {
        let request = serde_json::json!({"op":op,"device":self.device,
            "credential":*self.credential,"data":B64.encode(data)});
        identity::handle_with(&self.protection, request).map_err(|_| Invalid)
    }
}

impl DeviceKeys for Protected {
    fn device(&self) -> &str {
        &self.device
    }
    fn sign(&self, input: &[u8]) -> Result<String> {
        let value = self.ask("sign", input)?;
        value.as_str().map(String::from).ok_or(Invalid)
    }
    fn derive(&self, info: &[u8]) -> Result<Secret> {
        let value = self.ask("derive", info)?;
        let key = Zeroizing::new(unb64(value.as_str().ok_or(Invalid)?, Some(32))?);
        Ok(Zeroizing::new(key[..].try_into().map_err(|_| Invalid)?))
    }
}

/// Strict base64url without padding: one byte string has one text form.
pub(crate) fn unb64(text: &str, len: Option<usize>) -> Result<Vec<u8>> {
    let bytes = B64.decode(text).map_err(|_| Invalid)?;
    if len.is_some_and(|len| len != bytes.len()) {
        return Err(Invalid);
    }
    Ok(bytes)
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    rand::fill(&mut out).map_err(|_| Invalid)?;
    Ok(out)
}

pub(crate) fn sha256(data: &[u8]) -> [u8; 32] {
    digest::digest(&digest::SHA256, data)
        .as_ref()
        .try_into()
        .expect("SHA-256 is 32 bytes")
}

pub(crate) fn sha384(data: &[u8]) -> [u8; 48] {
    digest::digest(&digest::SHA384, data)
        .as_ref()
        .try_into()
        .expect("SHA-384 is 48 bytes")
}

/// HKDF-SHA-384 (RFC 5869) with an empty salt and a 32-byte output, from
/// HMAC so that `info` may exceed 1024 bytes as a wrap's does.
pub(crate) fn hkdf384(ikm: &[u8], info: &[u8]) -> Secret {
    let salt = hmac::Key::new(hmac::HMAC_SHA384, &[0; 48]);
    let prk = Zeroizing::new(hmac::sign(&salt, ikm).as_ref().to_vec());
    let key = hmac::Key::new(hmac::HMAC_SHA384, &prk);
    let mut block = hmac::Context::with_key(&key);
    block.update(info);
    block.update(&[1]);
    let tag = block.sign();
    Zeroizing::new(tag.as_ref()[..32].try_into().expect("48-byte tag"))
}

fn gcm(key: &[u8; 32]) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).expect("32-byte key"))
}

pub(crate) fn encrypt(
    key: &[u8; 32],
    iv: [u8; IV_BYTES],
    plain: &[u8],
    aad: &[u8],
) -> Result<Vec<u8>> {
    let mut buffer = plain.to_vec();
    gcm(key)
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(iv),
            aead::Aad::from(aad),
            &mut buffer,
        )
        .map_err(|_| Invalid)?;
    Ok(buffer)
}

pub(crate) fn decrypt(
    key: &[u8; 32],
    iv: &[u8],
    ct: &[u8],
    aad: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let nonce = aead::Nonce::try_assume_unique_for_key(iv).map_err(|_| Invalid)?;
    let mut buffer = Zeroizing::new(ct.to_vec());
    let len = gcm(key)
        .open_in_place(nonce, aead::Aad::from(aad), &mut buffer)
        .map_err(|_| Invalid)?
        .len();
    buffer.truncate(len);
    Ok(buffer)
}

pub(crate) fn verify(bundle: &Bundle, input: &[u8], sig: &str) -> bool {
    let (Ok(key), Ok(sig)) = (unb64(&bundle.ed25519, Some(32)), unb64(sig, Some(64))) else {
        return false;
    };
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(input, &sig)
        .is_ok()
}

fn json<T: Serialize>(value: &T) -> Vec<u8> {
    // Tuples, strings and integers: JSON.stringify's bytes exactly.
    serde_json::to_vec(value).expect("serialisable")
}

/// `key(purpose)` of an epoch: `text` for messages, `files` for file records.
pub(crate) fn derive_key(secret: &[u8; 32], purpose: &str, channel: &str, epoch: u64) -> Secret {
    hkdf384(
        secret,
        format!("invid-e2ee-v1 {purpose}\0{channel}\0{epoch}").as_bytes(),
    )
}

/// What a commit is for: a text channel's epoch, or a whisper's key.
pub(crate) const TEXT: &str = "text";
pub(crate) const WHISPER: &str = "whisper";

/// The key whispered audio is sealed with, from the secret of its commit
/// (the voice server's docs/e2ee.md, "Whispers"). `sender` is the
/// whisperer's media sender number.
pub(crate) fn whisper_key(secret: &[u8; 32], sender: u64, media_epoch: u32) -> Secret {
    let mut info = b"invid/2/whisper/media\0".to_vec();
    info.extend(sender.to_be_bytes());
    info.extend(media_epoch.to_be_bytes());
    hkdf384(secret, &info)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Wrap {
    pub(crate) device: String,
    pub(crate) eph: String,
    pub(crate) kem: String,
    pub(crate) iv: String,
    pub(crate) ct: String,
}

/// Who a wrap is between; its key derivation and AAD are bound to it.
pub(crate) struct Context<'a> {
    pub(crate) scope: &'a str,
    pub(crate) channel: &'a str,
    pub(crate) epoch: u64,
    pub(crate) sender: &'a str,
}

fn wrap_info(ctx: &Context, recipient: &str, eph: &[u8], kem: &[u8]) -> Vec<u8> {
    let mut info = b"invid-e2ee-wrap-v1\0".to_vec();
    info.extend(json(&(
        ctx.scope,
        ctx.channel,
        ctx.epoch,
        ctx.sender,
        recipient,
    )));
    info.extend(eph);
    info.extend(kem);
    info
}

/// Seal a 32-byte secret for one device: X25519 and ML-KEM-768 together.
pub(crate) fn wrap(secret: &[u8; 32], recipient: &Bundle, ctx: &Context) -> Result<Wrap> {
    use libcrux_ml_kem::mlkem768;
    let [_, x, kem] = recipient.keys().ok_or(Invalid)?;
    let x: [u8; 32] = x.try_into().map_err(|_| Invalid)?;
    let eph_secret = Zeroizing::new(random::<32>()?);
    let eph = x25519_dalek::x25519(*eph_secret, x25519_dalek::X25519_BASEPOINT_BYTES);
    let mut shared = Zeroizing::new([0u8; 64]);
    shared[..32].copy_from_slice(&x25519_dalek::x25519(*eph_secret, x));
    if shared[..32] == [0; 32] {
        return Err(Invalid);
    }
    let public = mlkem768::MlKem768PublicKey::try_from(kem.as_slice()).map_err(|_| Invalid)?;
    if !mlkem768::validate_public_key(&public) {
        return Err(Invalid);
    }
    let (ciphertext, ss) = mlkem768::encapsulate(&public, random::<32>()?);
    shared[32..].copy_from_slice(ss.as_ref());
    let info = wrap_info(ctx, &recipient.device_id, &eph, ciphertext.as_ref());
    let key = hkdf384(&*shared, &info);
    let iv = random::<IV_BYTES>()?;
    let ct = encrypt(&key, iv, secret, &info)?;
    Ok(Wrap {
        device: recipient.device_id.clone(),
        eph: B64.encode(eph),
        kem: B64.encode(ciphertext.as_ref()),
        iv: B64.encode(iv),
        ct: B64.encode(ct),
    })
}

/// Open a wrap addressed to this device. Any change to it or its context fails.
pub(crate) fn unwrap(wrap: &Wrap, keys: &dyn DeviceKeys, ctx: &Context) -> Result<Secret> {
    if wrap.device != keys.device() {
        return Err(Invalid);
    }
    let eph = unb64(&wrap.eph, Some(32))?;
    let kem = unb64(&wrap.kem, Some(1088))?;
    let iv = unb64(&wrap.iv, Some(IV_BYTES))?;
    let ct = unb64(&wrap.ct, Some(48))?;
    let info = wrap_info(ctx, &wrap.device, &eph, &kem);
    let key = keys.derive(&info)?;
    let plain = decrypt(&key, &iv, &ct, &info)?;
    Ok(Zeroizing::new(plain[..].try_into().map_err(|_| Invalid)?))
}

/// A signed set of wraps that starts an epoch, or shares one (`share`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Commit {
    pub(crate) scope: String,
    pub(crate) channel_id: String,
    pub(crate) epoch: u64,
    pub(crate) sender: String,
    pub(crate) created_at: u64,
    pub(crate) pairs: Vec<(String, String)>,
    pub(crate) wraps: Vec<Wrap>,
    pub(crate) sig: String,
}

fn wrap_hash(wrap: &Wrap) -> Result<String> {
    let mut data = Vec::with_capacity(1180);
    for part in [&wrap.eph, &wrap.kem, &wrap.iv, &wrap.ct] {
        data.extend(unb64(part, None)?);
    }
    Ok(B64.encode(sha256(&data)))
}

fn pairs(wraps: &[Wrap]) -> Result<Vec<(String, String)>> {
    let mut pairs = (wraps.iter())
        .map(|w| Ok((w.device.clone(), wrap_hash(w)?)))
        .collect::<Result<Vec<_>>>()?;
    pairs.sort();
    Ok(pairs)
}

fn commit_input(c: &Commit, pairs: &[(String, String)]) -> Vec<u8> {
    let mut input = b"invid-e2ee-commit-v1\n".to_vec();
    input.extend(json(&(
        &c.scope,
        &c.channel_id,
        c.epoch,
        &c.sender,
        c.created_at,
        pairs,
    )));
    input
}

impl Commit {
    /// Wrap `secret` for every recipient (once each, in device order) and
    /// sign. `scope` is what it is for: `TEXT`, or `WHISPER`.
    pub(crate) fn create(
        keys: &dyn DeviceKeys,
        scope: &str,
        channel: &str,
        epoch: u64,
        secret: &[u8; 32],
        recipients: &[&Bundle],
        created_at: u64,
    ) -> Result<Self> {
        if !(1..=SAFE).contains(&epoch) || channel.is_empty() {
            return Err(Invalid);
        }
        let mut recipients = recipients.to_vec();
        recipients.sort_by(|a, b| a.device_id.cmp(&b.device_id));
        recipients.dedup_by(|a, b| a.device_id == b.device_id);
        if recipients.is_empty() {
            return Err(Invalid);
        }
        let ctx = Context {
            scope,
            channel,
            epoch,
            sender: keys.device(),
        };
        let wraps = (recipients.iter())
            .map(|r| wrap(secret, r, &ctx))
            .collect::<Result<Vec<_>>>()?;
        let mut commit = Self {
            scope: scope.into(),
            channel_id: channel.into(),
            epoch,
            sender: keys.device().into(),
            created_at,
            pairs: pairs(&wraps)?,
            wraps,
            sig: String::new(),
        };
        commit.sig = keys.sign(&commit_input(&commit, &commit.pairs))?;
        Ok(commit)
    }

    /// The signature of `signer`, which must be the sender's verified, pinned
    /// bundle (or the server's history device). Wraps present must be ones
    /// that were signed; a delivered commit carries only the recipient's.
    /// One for another scope is refused.
    pub(crate) fn verify(&self, scope: &str, signer: &Bundle) -> bool {
        let Ok(computed) = pairs(&self.wraps) else {
            return false;
        };
        let sorted = self.pairs.windows(2).all(|w| w[0].0 < w[1].0);
        self.scope == scope
            && !self.channel_id.is_empty()
            && (1..=SAFE).contains(&self.epoch)
            && self.created_at <= SAFE
            && self.sender == signer.device_id
            && sorted
            && computed.iter().all(|pair| self.pairs.contains(pair))
            && verify(signer, &commit_input(self, &self.pairs), &self.sig)
    }

    /// This device's secret from a verified commit.
    pub(crate) fn open(&self, keys: &dyn DeviceKeys) -> Result<Secret> {
        let wrap = (self.wraps.iter())
            .find(|w| w.device == keys.device())
            .ok_or(Invalid)?;
        let ctx = Context {
            scope: &self.scope,
            channel: &self.channel_id,
            epoch: self.epoch,
            sender: &self.sender,
        };
        unwrap(wrap, keys, &ctx)
    }
}

/// A message's text as the server stores and relays it. `v`, `generation`
/// and `mls` mark the protocol 2 archive envelope; legacy records lack all three.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Sealed {
    pub(crate) epoch: u64,
    pub(crate) device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) v: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) mls: Option<String>,
    pub(crate) iv: String,
    pub(crate) ct: String,
}

fn archive_aad(channel: &str, author: u64, sealed: &Sealed) -> Result<Vec<u8>> {
    match (sealed.v, &sealed.generation, &sealed.mls) {
        (None, None, None) => Ok(format!(
            "invid-e2ee-msg-v1\0{channel}\0{}\0{author}\0{}",
            sealed.epoch, sealed.device
        )
        .into_bytes()),
        (Some(2), Some(generation), Some(mls)) if !generation.is_empty() && !mls.is_empty() => {
            Ok(json(&(
                "invid-archive-v2",
                channel,
                sealed.epoch,
                author,
                &sealed.device,
                generation,
                mls,
            )))
        }
        _ => Err(Invalid),
    }
}

/// The signed input: `attachments` and `mentions` exactly as serialised in
/// the plaintext; v1 (no mentions) signs three elements, v2 four.
fn message_input(
    (channel, epoch, author): (&str, u64, u64),
    uid: &str,
    body: &str,
    attachments: &RawValue,
    sent_at: u64,
    mentions: Option<&RawValue>,
) -> Vec<u8> {
    let signed = match mentions {
        None => json(&(body, attachments, sent_at)),
        Some(mentions) => json(&(body, attachments, sent_at, mentions)),
    };
    let mut input =
        format!("invid-e2ee-msg-sig-v1\0{channel}\0{epoch}\0{author}\0{uid}\0").into_bytes();
    input.extend(sha256(&signed));
    input
}

#[derive(Serialize)]
struct Plain<'a> {
    v: u8,
    uid: &'a str,
    body: &'a str,
    #[serde(rename = "sentAt")]
    sent_at: u64,
    attachments: &'a RawValue,
    #[serde(skip_serializing_if = "Option::is_none")]
    mentions: Option<&'a RawValue>,
    sig: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<&'a RawValue>,
    #[serde(rename = "previewSig", skip_serializing_if = "Option::is_none")]
    preview_sig: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<&'a RawValue>,
    #[serde(rename = "commandSig", skip_serializing_if = "Option::is_none")]
    command_sig: Option<&'a str>,
}

#[derive(Deserialize)]
struct Received {
    v: u8,
    uid: String,
    body: String,
    #[serde(rename = "sentAt")]
    sent_at: u64,
    attachments: Option<Box<RawValue>>,
    mentions: Option<Box<RawValue>>,
    sig: Option<String>,
    preview: Option<Box<RawValue>>,
    #[serde(rename = "previewSig")]
    preview_sig: Option<String>,
    command: Option<Box<RawValue>>,
    #[serde(rename = "commandSig")]
    command_sig: Option<String>,
}

/// The most plaintext a sealed record holds: the archive's 12288 bytes of
/// ciphertext, less the 16-byte tag.
pub(crate) const PLAIN_MAX: usize = 12_288 - 16;

/// A link preview's card as it travels in a message's plaintext
/// (docs/native/link-previews.md). Readers check it against the body and
/// its own signature, `previewSig`, which binds it to the message's `sig`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct SealedPreview {
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) image: Option<SealedImage>,
}

/// The thumbnail of a preview: an upload named in the message's
/// `previews`, encrypted under its own key, and its size in pixels.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SealedImage {
    pub(crate) id: String,
    pub(crate) key: String,
    pub(crate) iv: String,
    pub(crate) w: u32,
    pub(crate) h: u32,
}

impl std::fmt::Debug for SealedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SealedImage")
            .field("id", &self.id)
            .field("w", &self.w)
            .field("h", &self.h)
            .finish_non_exhaustive()
    }
}

impl Drop for SealedImage {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.key.zeroize();
    }
}

/// The largest thumbnail side a reader accepts.
const PREVIEW_SIDE: u32 = 2048;

/// Characters a card's text never holds: controls and the marks that
/// reorder text.
pub(crate) fn hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

impl SealedPreview {
    /// Whether a received card is one this app would make: its link is in
    /// the body, its text within the lengths and clean, its picture whole.
    fn valid(&self, body: &str) -> bool {
        let text = |s: &str, max: usize| {
            !s.trim().is_empty() && s.chars().count() <= max && !s.chars().any(hidden_char)
        };
        let image = self.image.as_ref().is_none_or(|i| {
            crate::text::files::valid_id(&i.id)
                && unb64(&i.key, Some(32)).is_ok()
                && unb64(&i.iv, Some(IV_BYTES)).is_ok()
                && (1..=PREVIEW_SIDE).contains(&i.w)
                && (1..=PREVIEW_SIDE).contains(&i.h)
        });
        crate::link_preview::body_links(body).contains(&self.url)
            && text(&self.title, crate::link_preview::TITLE_MAX)
            && (self.description.as_deref())
                .is_none_or(|d| text(d, crate::link_preview::DESCRIPTION_MAX))
            && (self.site.as_deref()).is_none_or(|s| text(s, crate::link_preview::SITE_MAX))
            && image
    }

    /// Makes the card smaller by at least `over` bytes of JSON where it
    /// can: the description first, then the site name. False when nothing
    /// is left to take.
    fn shrink(&mut self, over: usize) -> bool {
        if let Some(d) = self.description.take() {
            let mut chars: Vec<char> = d.chars().collect();
            let mut gone = 0;
            while gone < over + 3 && !chars.is_empty() {
                let c = chars.pop().unwrap_or(' ');
                gone += serde_json::to_string(&c).map_or(6, |s| s.len() - 2);
            }
            let kept: String = chars.into_iter().collect();
            let kept = kept.trim_end();
            if !kept.is_empty() {
                self.description = Some(format!("{kept}…"));
            }
            return true;
        }
        self.site.take().is_some()
    }
}

/// The signed input of a preview: the message's own signature and the
/// card exactly as serialised in the plaintext.
fn preview_input(at: (&str, u64, u64), uid: &str, sig: &str, preview: &RawValue) -> Vec<u8> {
    beside("invid-e2ee-preview-sig-v1", at, uid, sig, preview)
}

/// The same for a slash command (docs/native/slash-commands.md): the record
/// exactly as serialised in the plaintext.
fn command_input(at: (&str, u64, u64), uid: &str, sig: &str, command: &RawValue) -> Vec<u8> {
    beside("invid-e2ee-command-sig-v1", at, uid, sig, command)
}

/// What signs a record that came to messages later, beside the fields every
/// app knows: it is bound to the message by that one's own signature.
fn beside(
    label: &str,
    (channel, epoch, author): (&str, u64, u64),
    uid: &str,
    sig: &str,
    record: &RawValue,
) -> Vec<u8> {
    let mut input = format!("{label}\0{channel}\0{epoch}\0{author}\0{uid}\0").into_bytes();
    input.extend(sha256(&json(&(sig, record))));
    input
}

/// A message's signed plaintext, ready to seal for the live group and archive.
pub(crate) struct Draft {
    pub(crate) mentions: Option<crate::mentions::Mentions>,
    pub(crate) plaintext: Zeroizing<Vec<u8>>,
    /// The preview as it went in: trimmed to fit, or left out when even
    /// its title would not fit.
    pub(crate) preview: Option<SealedPreview>,
}

/// Use v2 only for messages with mentions.
#[cfg(test)]
pub(crate) fn draft(
    keys: &dyn DeviceKeys,
    channel: &str,
    epoch: u64,
    author: u64,
    body: &str,
    sent_at: u64,
) -> Result<Draft> {
    write_draft(
        keys,
        channel,
        epoch,
        author,
        body,
        sent_at,
        Source::Fresh("[]"),
        None,
        None,
    )
}

pub(crate) enum Source<'a> {
    Fresh(&'a str),
    Edit(&'a Opened),
}

/// An edit keeps the original UID and the sealed attachment descriptors.
/// A preview goes in signed, trimmed to fit the archive's limit. Only a new
/// message may ask a bot for something. An edit drops what the message asked
/// for: nothing signed says that it is an edit, so a server could serve it as
/// a new message, and have an old command followed again.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_draft(
    keys: &dyn DeviceKeys,
    channel: &str,
    epoch: u64,
    author: u64,
    body: &str,
    sent_at: u64,
    source: Source<'_>,
    preview: Option<&SealedPreview>,
    command: Option<&Invocation>,
) -> Result<Draft> {
    if !(1..=SAFE).contains(&epoch) || sent_at > SAFE {
        return Err(Invalid);
    }
    let mentions = crate::mentions::Mentions::extract(body);
    if mentions.as_ref().is_some_and(|m| !m.within_limits()) {
        return Err(Invalid);
    }
    let tags = mentions
        .as_ref()
        .map(serde_json::value::to_raw_value)
        .transpose()
        .map_err(|_| Invalid)?;
    let (uid, descriptors, command) = match source {
        Source::Edit(old) if old.signed => (old.uid.clone(), old.descriptors.as_str(), None),
        Source::Edit(_) => return Err(Invalid),
        Source::Fresh(files) => (B64.encode(random::<UID_BYTES>()?), files, command),
    };
    if command.is_some_and(|c| c.check().is_err()) {
        return Err(Invalid);
    }
    let files: &RawValue = serde_json::from_str(descriptors).map_err(|_| Invalid)?;
    let sig = keys.sign(&message_input(
        (channel, epoch, author),
        &uid,
        body,
        files,
        sent_at,
        tags.as_deref(),
    ))?;
    let command = command
        .map(serde_json::value::to_raw_value)
        .transpose()
        .map_err(|_| Invalid)?;
    let command_sig = (command.as_deref())
        .map(|raw| keys.sign(&command_input((channel, epoch, author), &uid, &sig, raw)))
        .transpose()?;
    let plain = |preview: Option<&RawValue>, preview_sig: Option<&str>| {
        Zeroizing::new(json(&Plain {
            v: if tags.is_some() { 2 } else { 1 },
            mentions: tags.as_deref(),
            uid: &uid,
            body,
            sent_at,
            attachments: files,
            sig: &sig,
            preview,
            preview_sig,
            command: command.as_deref(),
            command_sig: command_sig.as_deref(),
        }))
    };
    // Trimmed until the whole plaintext fits, measured with a stand-in
    // for its signature (always 86 characters).
    let mut card = preview.cloned();
    let raw = loop {
        let Some(c) = card.as_mut() else {
            break None;
        };
        let raw = serde_json::value::to_raw_value(c).map_err(|_| Invalid)?;
        let size = plain(Some(&raw), Some(&"A".repeat(86))).len();
        if size <= PLAIN_MAX {
            break Some(raw);
        }
        if !c.shrink(size - PLAIN_MAX) {
            card = None;
        }
    };
    let plaintext = match &raw {
        Some(raw) => {
            let preview_sig =
                keys.sign(&preview_input((channel, epoch, author), &uid, &sig, raw))?;
            plain(Some(raw), Some(&preview_sig))
        }
        None => plain(None, None),
    };
    // The command stays whole or the message isn't sent.
    if command.is_some() && plaintext.len() > PLAIN_MAX {
        return Err(Invalid);
    }
    Ok(Draft {
        plaintext,
        mentions,
        preview: card,
    })
}

/// Encrypt a draft for the archive, bound to the live record that carries it.
pub(crate) fn seal(
    text_key: &[u8; 32],
    channel: &str,
    epoch: u64,
    author: u64,
    device: &str,
    live: Option<(String, String)>,
    plaintext: &[u8],
) -> Result<Sealed> {
    let (v, generation, mls) = match live {
        Some((generation, mls)) => (Some(2), Some(generation), Some(mls)),
        None => (None, None, None),
    };
    let mut sealed = Sealed {
        epoch,
        device: device.into(),
        v,
        generation,
        mls,
        iv: String::new(),
        ct: String::new(),
    };
    let iv = random::<IV_BYTES>()?;
    let aad = archive_aad(channel, author, &sealed)?;
    sealed.ct = B64.encode(encrypt(text_key, iv, plaintext, &aad)?);
    sealed.iv = B64.encode(iv);
    Ok(sealed)
}

#[derive(Debug, PartialEq)]
pub(crate) struct Opened {
    pub(crate) mentions: Option<crate::mentions::Mentions>,
    pub(crate) body: String,
    pub(crate) uid: String,
    pub(crate) sent_at: u64,
    pub(crate) attachments: usize,
    pub(crate) descriptors: Zeroizing<String>,
    /// The plaintext's signature verifies against `sender`.
    pub(crate) signed: bool,
    /// SHA-384 of the plaintext, for comparing with the live record.
    pub(crate) digest: [u8; 48],
    /// A link preview signed with the message whose link is in its body;
    /// anything else is left out and the message reads without it.
    pub(crate) preview: Option<SealedPreview>,
    /// What it asks a bot for, signed with it. It counts for nothing until
    /// the server's word beside the message agrees (`Invocation::flagged`).
    pub(crate) command: Option<Invocation>,
}

/// Decrypt and check a sealed message. `sender` is the pinned bundle of
/// `sealed.device`, if this computer has one; it must be `author`'s.
pub(crate) fn open(
    text_key: &[u8; 32],
    channel: &str,
    author: u64,
    sealed: &Sealed,
    sender: Option<&Bundle>,
) -> Result<Opened> {
    if !(1..=SAFE).contains(&sealed.epoch) {
        return Err(Invalid);
    }
    unb64(&sealed.device, Some(DEVICE_BYTES))?;
    let aad = archive_aad(channel, author, sealed)?;
    let plain = decrypt(
        text_key,
        &unb64(&sealed.iv, Some(IV_BYTES))?,
        &unb64(&sealed.ct, None)?,
        &aad,
    )?;
    let digest = sha384(&plain);
    let m: Received = serde_json::from_slice(&plain).map_err(|_| Invalid)?;
    unb64(&m.uid, Some(UID_BYTES))?;
    if !matches!(m.v, 1 | 2) || m.sent_at > SAFE || (m.v == 2 && m.mentions.is_none()) {
        return Err(Invalid);
    }
    let empty = RawValue::from_string("[]".into()).map_err(|_| Invalid)?;
    let attachments = m.attachments.unwrap_or(empty);
    let count = serde_json::from_str::<Vec<serde::de::IgnoredAny>>(attachments.get())
        .map_err(|_| Invalid)?
        .len();
    // v1 never carries mentions; a stray field is not signed.
    let mentions = if m.v == 2 {
        m.mentions.as_deref()
    } else {
        None
    };
    let signed = match (sender, &m.sig) {
        (Some(bundle), Some(sig))
            if bundle.device_id == sealed.device && bundle.user_id == author =>
        {
            let input = message_input(
                (channel, sealed.epoch, author),
                &m.uid,
                &m.body,
                &attachments,
                m.sent_at,
                mentions,
            );
            verify(bundle, &input, sig)
        }
        _ => false,
    };
    let mentions = mentions
        .map(|m| serde_json::from_str(m.get()))
        .transpose()
        .map_err(|_| Invalid)?;
    let preview = match (sender, &m.sig, &m.preview, &m.preview_sig) {
        (Some(bundle), Some(sig), Some(raw), Some(preview_sig)) if signed => {
            let input = preview_input((channel, sealed.epoch, author), &m.uid, sig, raw);
            verify(bundle, &input, preview_sig)
                .then(|| serde_json::from_str::<SealedPreview>(raw.get()).ok())
                .flatten()
                .filter(|p| p.valid(&m.body))
        }
        _ => None,
    };
    let command = match (sender, &m.sig, &m.command, &m.command_sig) {
        (Some(bundle), Some(sig), Some(raw), Some(command_sig)) if signed => {
            let input = command_input((channel, sealed.epoch, author), &m.uid, sig, raw);
            verify(bundle, &input, command_sig)
                .then(|| Invocation::read(raw.get()))
                .flatten()
        }
        _ => None,
    };
    Ok(Opened {
        mentions,
        body: m.body,
        uid: m.uid,
        sent_at: m.sent_at,
        attachments: count,
        descriptors: Zeroizing::new(attachments.get().to_owned()),
        signed,
        digest,
        preview,
        command,
    })
}

/// The longest poke note, in characters.
pub(crate) const POKE_TEXT_MAX: usize = 100;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SealedPoke {
    pub(crate) v: u8,
    pub(crate) from: u64,
    pub(crate) to: u64,
    pub(crate) device: String,
    pub(crate) sent_at: u64,
    pub(crate) wraps: Vec<Wrap>,
    pub(crate) iv: String,
    pub(crate) ct: String,
}

fn poke_outside(from: u64, to: u64, device: &str, sent_at: u64) -> Vec<u8> {
    let mut aad = b"invid-e2ee-poke-v1\0".to_vec();
    aad.extend(json(&(from, to, device, sent_at)));
    aad
}

fn poke_signed(aad: &[u8], text: &str) -> Vec<u8> {
    let mut input = aad.to_vec();
    input.push(0);
    input.extend(json(&[text]));
    input
}

fn poke_key(secret: &[u8; 32]) -> Secret {
    hkdf384(secret, b"invid-e2ee-poke-v1 note")
}

/// Seal a poke's note for the devices of one person (docs/e2ee.md, Pokes).
pub(crate) fn seal_poke(
    keys: &dyn DeviceKeys,
    from: u64,
    to: u64,
    recipients: &[&Bundle],
    text: &str,
    sent_at: u64,
) -> Result<SealedPoke> {
    if text.trim().is_empty() || text.chars().count() > POKE_TEXT_MAX || sent_at > SAFE {
        return Err(Invalid);
    }
    let recipients: Vec<_> = recipients.iter().filter(|b| b.user_id == to).collect();
    if recipients.is_empty() {
        return Err(Invalid);
    }
    let device = keys.device().to_owned();
    let channel = format!("poke:{to}");
    let ctx = Context {
        scope: "poke",
        channel: &channel,
        epoch: 1,
        sender: &device,
    };
    let secret = Zeroizing::new(random::<32>()?);
    let wraps = recipients
        .iter()
        .map(|bundle| wrap(&secret, bundle, &ctx))
        .collect::<Result<Vec<_>>>()?;
    let aad = poke_outside(from, to, &device, sent_at);
    let sig = keys.sign(&poke_signed(&aad, text))?;
    let iv = random::<IV_BYTES>()?;
    let plain = Zeroizing::new(json(&serde_json::json!({"text": text, "sig": sig})));
    let ct = encrypt(&poke_key(&secret), iv, &plain, &aad)?;
    Ok(SealedPoke {
        v: 1,
        from,
        to,
        device,
        sent_at,
        wraps,
        iv: B64.encode(iv),
        ct: B64.encode(ct),
    })
}

/// The note of a poke sent to this device, if it is intact and signed by a
/// pinned device of the sender. `sender` is the pinned bundle of `sealed.device`.
pub(crate) fn open_poke(
    sealed: &SealedPoke,
    keys: &dyn DeviceKeys,
    me: u64,
    sender: Option<&Bundle>,
) -> Result<String> {
    if sealed.v != 1 || sealed.to != me || sealed.sent_at > SAFE {
        return Err(Invalid);
    }
    let wrap = sealed
        .wraps
        .iter()
        .find(|w| w.device == keys.device())
        .ok_or(Invalid)?;
    let channel = format!("poke:{}", sealed.to);
    let secret = unwrap(
        wrap,
        keys,
        &Context {
            scope: "poke",
            channel: &channel,
            epoch: 1,
            sender: &sealed.device,
        },
    )?;
    let aad = poke_outside(sealed.from, sealed.to, &sealed.device, sealed.sent_at);
    let plain = decrypt(
        &poke_key(&secret),
        &unb64(&sealed.iv, Some(IV_BYTES))?,
        &unb64(&sealed.ct, None)?,
        &aad,
    )?;
    #[derive(Deserialize)]
    struct Note {
        text: String,
        sig: String,
    }
    let note: Note = serde_json::from_slice(&plain).map_err(|_| Invalid)?;
    if note.text.chars().count() > POKE_TEXT_MAX {
        return Err(Invalid);
    }
    match sender {
        Some(b)
            if b.device_id == sealed.device
                && b.user_id == sealed.from
                && verify(b, &poke_signed(&aad, &note.text), &note.sig) =>
        {
            Ok(note.text)
        }
        _ => Err(Invalid),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::Value;

    /// Raw device keys, standing in for the protected identity in tests.
    #[derive(Clone)]
    pub(crate) struct Raw {
        pub(crate) device: String,
        pub(crate) ed25519: [u8; 32],
        pub(crate) x25519: [u8; 32],
        pub(crate) mlkem: Vec<u8>,
    }

    impl DeviceKeys for Raw {
        fn device(&self) -> &str {
            &self.device
        }
        fn sign(&self, input: &[u8]) -> Result<String> {
            let pair = Ed25519KeyPair::from_seed_unchecked(&self.ed25519).map_err(|_| Invalid)?;
            Ok(B64.encode(pair.sign(input).as_ref()))
        }
        fn derive(&self, info: &[u8]) -> Result<Secret> {
            use libcrux_ml_kem::mlkem768;
            let tail = &info[info.len() - 1120..];
            let mut shared = [0u8; 64];
            shared[..32].copy_from_slice(&x25519_dalek::x25519(
                self.x25519,
                tail[..32].try_into().unwrap(),
            ));
            let key = mlkem768::MlKem768PrivateKey::try_from(self.mlkem.as_slice()).unwrap();
            let ct = mlkem768::MlKem768Ciphertext::try_from(&tail[32..]).unwrap();
            shared[32..].copy_from_slice(mlkem768::decapsulate(&key, &ct).as_ref());
            Ok(hkdf384(&shared, info))
        }
    }

    impl Raw {
        /// A fresh device and its signed bundle.
        pub(crate) fn generate(user: u64, id: u8) -> (Self, Bundle) {
            let ed25519 = random::<32>().unwrap();
            let x25519 = random::<32>().unwrap();
            let pair = libcrux_ml_kem::mlkem768::generate_key_pair(random::<64>().unwrap());
            let raw = Self {
                device: B64.encode([id; 16]),
                ed25519,
                x25519,
                mlkem: pair.sk().as_slice().to_vec(),
            };
            let ed = Ed25519KeyPair::from_seed_unchecked(&ed25519).unwrap();
            let mut bundle = Bundle {
                v: 1,
                user_id: user,
                device_id: raw.device.clone(),
                x25519: B64.encode(x25519_dalek::x25519(
                    x25519,
                    x25519_dalek::X25519_BASEPOINT_BYTES,
                )),
                mlkem: B64.encode(pair.pk().as_slice()),
                ed25519: B64.encode(ed.public_key().as_ref()),
                created_at: 1000,
                sig: String::new(),
            };
            let mut input = b"invid-e2ee-device-v1\n".to_vec();
            input.extend(json(&(
                1,
                user,
                &bundle.device_id,
                &bundle.x25519,
                &bundle.mlkem,
                &bundle.ed25519,
                1000,
            )));
            bundle.sig = raw.sign(&input).unwrap();
            assert!(bundle.valid());
            (raw, bundle)
        }

        fn from_fixture(value: &Value) -> (Self, Bundle) {
            let bundle: Bundle = serde_json::from_value(value["bundle"].clone()).unwrap();
            let key = |name: &str| unb64(value["secrets"][name].as_str().unwrap(), None).unwrap();
            let raw = Self {
                device: bundle.device_id.clone(),
                ed25519: key("ed25519").try_into().unwrap(),
                x25519: key("x25519").try_into().unwrap(),
                mlkem: key("mlkem"),
            };
            (raw, bundle)
        }
    }

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../tests/fixtures/text_vectors.json")).unwrap()
    }

    #[test]
    fn nothing_here_seals_as_a_webhook_does() {
        let key = [1; 32];
        for live in [None, Some(("g".to_owned(), "m".to_owned()))] {
            let sealed = seal(&key, "c", 1, 5, "device", live, b"{}").unwrap();
            assert_ne!(sealed.v, Some(3));
            // Nor does the way people's messages are opened take one.
            let hooked = Sealed {
                v: Some(3),
                device: B64.encode([1; 16]),
                ..sealed
            };
            assert_eq!(archive_aad("c", 5, &hooked), Err(Invalid));
            assert_eq!(open(&key, "c", 5, &hooked, None), Err(Invalid));
        }
    }

    #[test]
    fn hkdf_matches_rfc5869_with_an_empty_salt() {
        // RFC 5869 has no SHA-384 vector; compare with the two-step
        // definition through aws-lc's own HKDF.
        use aws_lc_rs::hkdf;
        struct Len;
        impl hkdf::KeyType for Len {
            fn len(&self) -> usize {
                32
            }
        }
        let info = vec![7u8; 1500];
        let mut expected = [0u8; 32];
        hkdf::Salt::new(hkdf::HKDF_SHA384, &[])
            .extract(b"input key")
            .expand(&[&info[..1000], &info[1000..]], Len)
            .unwrap()
            .fill(&mut expected)
            .unwrap();
        assert_eq!(*hkdf384(b"input key", &info), expected);
    }

    #[test]
    fn keys_commits_and_messages_from_the_typescript_client() {
        let v = vectors();
        let channel = v["channelId"].as_str().unwrap();
        let secret: [u8; 32] = unb64(v["secret"].as_str().unwrap(), Some(32))
            .unwrap()
            .try_into()
            .unwrap();
        let text = derive_key(&secret, "text", channel, 3);
        assert_eq!(B64.encode(*text), v["textKey"].as_str().unwrap());
        assert_eq!(
            B64.encode(*derive_key(&secret, "files", channel, 3)),
            v["filesKey"].as_str().unwrap()
        );

        let (_, sender) = Raw::from_fixture(&v["sender"]);
        let (recipient, recipient_bundle) = Raw::from_fixture(&v["recipient"]);
        assert!(sender.valid() && recipient_bundle.valid());
        let commit: Commit = serde_json::from_value(v["commit"].clone()).unwrap();
        assert!(commit.verify(TEXT, &sender));
        assert!(!commit.verify(TEXT, &recipient_bundle));
        assert_eq!(*commit.open(&recipient).unwrap(), secret);
        // As the server delivers it: only this device's wrap, every pair kept.
        let mut delivered = commit.clone();
        delivered.wraps.retain(|w| w.device == recipient.device);
        assert!(delivered.verify(TEXT, &sender));
        assert_eq!(*delivered.open(&recipient).unwrap(), secret);
        // Any change to what was signed, or a wrap that was not signed, fails.
        let mut later = delivered.clone();
        later.created_at += 1;
        assert!(!later.verify(TEXT, &sender));
        let mut swapped = delivered.clone();
        swapped.wraps[0].ct = commit.wraps[1].ct.clone();
        assert!(!swapped.verify(TEXT, &sender));
        let mut unsorted = delivered.clone();
        unsorted.pairs.reverse();
        assert!(!unsorted.verify(TEXT, &sender));
        // Another device cannot open it, nor this one under another context.
        let mut moved = delivered.clone();
        moved.epoch = 4;
        assert!(moved.open(&recipient).is_err());

        for m in v["messages"].as_array().unwrap() {
            let sealed: Sealed = serde_json::from_value(m["sealed"].clone()).unwrap();
            let opened = open(&text, channel, 7, &sealed, Some(&sender)).unwrap();
            assert_eq!(opened.body, m["body"].as_str().unwrap());
            assert_eq!(opened.uid, m["uid"].as_str().unwrap());
            assert_eq!(opened.sent_at, 1765500000456);
            assert!(opened.signed, "{}", opened.body);
            // Bound to channel, author and envelope; a stranger's key is no signature.
            assert!(open(&text, "other", 7, &sealed, Some(&sender)).is_err());
            assert!(open(&text, channel, 8, &sealed, Some(&sender)).is_err());
            assert!(
                !open(&text, channel, 7, &sealed, Some(&recipient_bundle))
                    .unwrap()
                    .signed
            );
            assert!(!open(&text, channel, 7, &sealed, None).unwrap().signed);
            let mut altered = sealed.clone();
            if altered.mls.is_some() {
                altered.mls = Some("bWxzLW90aGVy".into());
            } else {
                altered.v = Some(2);
            }
            assert!(open(&text, channel, 7, &altered, Some(&sender)).is_err());
        }
    }

    #[test]
    fn a_whispers_key_is_the_servers() {
        // From node:crypto, as native/control/tests/whisper.mjs of the voice
        // server derives it: hkdfSync("sha384", secret, "", info, 32).
        let secret: [u8; 32] = std::array::from_fn(|i| i as u8);
        let key = whisper_key(&secret, 0x0102_0304_0506, 0x8000_0007);
        assert_eq!(
            B64.encode(*key),
            "us1w5IwycqEl8jVZTXWtLbHo8REL3nVXtQTiq1eDC4o"
        );
        for other in [
            whisper_key(&secret, 0x0102_0304_0507, 0x8000_0007),
            whisper_key(&secret, 0x0102_0304_0506, 0x8000_0008),
        ] {
            assert_ne!(*other, *key);
        }
    }

    #[test]
    fn a_text_commit_is_no_whisper_and_a_whisper_no_text() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let (bob, bob_bundle) = Raw::generate(2, 2);
        let secret = random::<32>().unwrap();
        for (scope, other) in [(TEXT, WHISPER), (WHISPER, TEXT)] {
            let commit =
                Commit::create(&alice, scope, "whisper:9", 1, &secret, &[&bob_bundle], 1).unwrap();
            assert!(commit.verify(scope, &alice_bundle));
            assert!(!commit.verify(other, &alice_bundle));
            assert_eq!(*commit.open(&bob).unwrap(), secret);
            // Said to be the other, it is neither signed nor opens.
            let mut turned = commit.clone();
            turned.scope = other.into();
            assert!(!turned.verify(other, &alice_bundle) && turned.open(&bob).is_err());
        }
    }

    #[test]
    fn native_commits_and_messages_round_trip() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let (bob, bob_bundle) = Raw::generate(2, 2);
        let secret = random::<32>().unwrap();
        let commit = Commit::create(
            &alice,
            TEXT,
            "ch_1",
            1,
            &secret,
            &[&bob_bundle, &alice_bundle, &bob_bundle],
            1765500000000,
        )
        .unwrap();
        assert_eq!(commit.wraps.len(), 2);
        assert!(commit.wraps[0].device < commit.wraps[1].device);
        assert!(commit.verify(TEXT, &alice_bundle) && !commit.verify(TEXT, &bob_bundle));
        assert_eq!(*commit.open(&bob).unwrap(), secret);
        assert_eq!(*commit.open(&alice).unwrap(), secret);
        // The signed bytes, as JSON.stringify writes them.
        let input = String::from_utf8(commit_input(&commit, &commit.pairs)).unwrap();
        assert!(input.starts_with(&format!(
            "invid-e2ee-commit-v1\n[\"text\",\"ch_1\",1,\"{}\",1765500000000,[[\"",
            alice.device
        )));

        let key = derive_key(&secret, "text", "ch_1", 1);
        let body = "quote \" and \\ and \u{1} and ✓";
        let d = draft(&alice, "ch_1", 1, 1, body, 1765500000001).unwrap();
        let plain: Value = serde_json::from_slice(&d.plaintext).unwrap();
        assert_eq!(plain["attachments"], serde_json::json!([]));
        assert!(
            std::str::from_utf8(&d.plaintext)
                .unwrap()
                .starts_with("{\"v\":1,\"uid\":")
        );
        let live = Some(("Z2Vu".to_owned(), "bWxz".to_owned()));
        let sealed = seal(&key, "ch_1", 1, 1, &alice.device, live, &d.plaintext).unwrap();
        assert_eq!(sealed.v, Some(2));
        let opened = open(&key, "ch_1", 1, &sealed, Some(&alice_bundle)).unwrap();
        assert_eq!((opened.body.as_str(), opened.signed), (body, true));
        assert_eq!(opened.uid, plain["uid"].as_str().unwrap());
        assert_eq!(opened.digest, sha384(&d.plaintext));
        let tagged = draft(&alice, "ch_1", 1, 1, "hi <@5>", 1).unwrap();
        let sealed = seal(&key, "ch_1", 1, 1, &alice.device, None, &tagged.plaintext).unwrap();
        let opened = open(&key, "ch_1", 1, &sealed, Some(&alice_bundle)).unwrap();
        assert!(opened.signed && opened.mentions.is_some() && opened.mentions == tagged.mentions);
        // Forged by another member who holds the same key: the signature fails.
        let forged = draft(&bob, "ch_1", 1, 1, "not alice", 1).unwrap();
        let sealed = seal(&key, "ch_1", 1, 1, &alice.device, None, &forged.plaintext).unwrap();
        assert!(
            !open(&key, "ch_1", 1, &sealed, Some(&alice_bundle))
                .unwrap()
                .signed
        );
    }
    fn card(url: &str) -> SealedPreview {
        SealedPreview {
            url: url.into(),
            title: "A page".into(),
            description: Some("About it".into()),
            site: Some("Example".into()),
            image: Some(SealedImage {
                id: "att_1".into(),
                key: B64.encode([7; 32]),
                iv: B64.encode([1; 12]),
                w: 480,
                h: 252,
            }),
        }
    }

    #[test]
    fn a_link_preview_is_signed_with_its_message_and_checked_on_opening() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let (bob, _) = Raw::generate(2, 2);
        let key = derive_key(&random::<32>().unwrap(), "text", "ch_1", 1);
        let write = |who: &Raw, body: &str, preview: Option<&SealedPreview>| {
            write_draft(
                who,
                "ch_1",
                1,
                1,
                body,
                5,
                Source::Fresh("[]"),
                preview,
                None,
            )
            .unwrap()
        };
        let open_plain = |plain: &[u8]| {
            let sealed = seal(&key, "ch_1", 1, 1, &alice.device, None, plain).unwrap();
            open(&key, "ch_1", 1, &sealed, Some(&alice_bundle)).unwrap()
        };
        let body = "look at https://example.com/a";
        let made = card("https://example.com/a");
        let d = write(&alice, body, Some(&made));
        assert_eq!(d.preview.as_ref(), Some(&made));
        let opened = open_plain(&d.plaintext);
        assert!(opened.signed);
        assert_eq!(opened.preview.as_ref(), Some(&made));
        // Still a v1 message to older apps, which ignore the two new fields.
        let plain: Value = serde_json::from_slice(&d.plaintext).unwrap();
        assert_eq!(plain["v"], 1);
        assert!(plain["previewSig"].as_str().is_some_and(|s| s.len() == 86));
        // A message without one reads as before.
        let none = open_plain(&write(&alice, body, None).plaintext);
        assert!(none.signed && none.preview.is_none());
        let edited = |change: &dyn Fn(&mut Value)| {
            let mut v = plain.clone();
            change(&mut v);
            open_plain(&serde_json::to_vec(&v).unwrap())
        };
        // Someone else holding the key changes the card: dropped, the
        // message still reads.
        let changed = edited(&|v| v["preview"]["title"] = "Changed".into());
        assert!(changed.signed && changed.preview.is_none() && changed.body == body);
        let unsigned = edited(&|v| {
            v.as_object_mut().unwrap().remove("previewSig");
        });
        assert!(unsigned.signed && unsigned.preview.is_none());
        // Moved onto another of the sender's messages with the same link.
        let other = write(&alice, "again https://example.com/a", None);
        let mut moved: Value = serde_json::from_slice(&other.plaintext).unwrap();
        moved["preview"] = plain["preview"].clone();
        moved["previewSig"] = plain["previewSig"].clone();
        let moved = open_plain(&serde_json::to_vec(&moved).unwrap());
        assert!(moved.signed && moved.preview.is_none());
        // Signed by another member for this message.
        let mut forged = plain.clone();
        let raw = serde_json::value::to_raw_value(&forged["preview"]).unwrap();
        let input = preview_input(
            ("ch_1", 1, 1),
            forged["uid"].as_str().unwrap(),
            forged["sig"].as_str().unwrap(),
            &raw,
        );
        forged["previewSig"] = bob.sign(&input).unwrap().into();
        let forged = open_plain(&serde_json::to_vec(&forged).unwrap());
        assert!(forged.signed && forged.preview.is_none());
        // A card for a link the text doesn't have, or one in code.
        let elsewhere = write(&alice, body, Some(&card("https://other.example/")));
        assert!(open_plain(&elsewhere.plaintext).preview.is_none());
        let coded = write(&alice, "`https://example.com/a`", Some(&made));
        assert!(open_plain(&coded.plaintext).preview.is_none());
        // Text a reader would not show: too long, or hidden characters.
        let mut long = made.clone();
        long.title = "x".repeat(crate::link_preview::TITLE_MAX + 1);
        assert!(
            open_plain(&write(&alice, body, Some(&long)).plaintext)
                .preview
                .is_none()
        );
        let mut hidden = made.clone();
        hidden.site = Some("Exa\u{202e}mple".into());
        assert!(
            open_plain(&write(&alice, body, Some(&hidden)).plaintext)
                .preview
                .is_none()
        );
        // An edit signs it again with the new text.
        let first = open_plain(&d.plaintext);
        let again = write_draft(
            &alice,
            "ch_1",
            1,
            1,
            "now https://example.com/a",
            6,
            Source::Edit(&first),
            first.preview.as_ref(),
            None,
        )
        .unwrap();
        let again = open_plain(&again.plaintext);
        assert_eq!(
            (again.uid.as_str(), again.preview.as_ref()),
            (first.uid.as_str(), Some(&made))
        );
    }

    #[test]
    fn a_link_preview_is_trimmed_to_fit_the_archive() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let key = derive_key(&random::<32>().unwrap(), "text", "ch_1", 1);
        let url = "https://example.com/a";
        let mut wide = card(url);
        wide.description = Some("€".repeat(crate::link_preview::DESCRIPTION_MAX));
        wide.title = "€".repeat(crate::link_preview::TITLE_MAX);
        // 3700 three-byte characters: about 11.1 KB of a 12.27 KB plaintext.
        let body = format!("{url} {}", "€".repeat(3700));
        let d = write_draft(
            &alice,
            "ch_1",
            1,
            1,
            &body,
            5,
            Source::Fresh("[]"),
            Some(&wide),
            None,
        )
        .unwrap();
        assert!(d.plaintext.len() <= PLAIN_MAX, "{}", d.plaintext.len());
        let kept = d.preview.clone().expect("the card, trimmed");
        assert_eq!(kept.title, wide.title);
        assert!(kept.description.as_ref().is_none_or(|d| d.ends_with('…')));
        assert!(kept.description != wide.description);
        let sealed = seal(&key, "ch_1", 1, 1, &alice.device, None, &d.plaintext).unwrap();
        assert!(unb64(&sealed.ct, None).unwrap().len() <= 12_288);
        let opened = open(&key, "ch_1", 1, &sealed, Some(&alice_bundle)).unwrap();
        assert_eq!(opened.preview, Some(kept));
        // A text that fills the record alone leaves no room for a card.
        let full = format!("{url} {}", "€".repeat(4060));
        let d = write_draft(
            &alice,
            "ch_1",
            1,
            1,
            &full,
            5,
            Source::Fresh("[]"),
            Some(&wide),
            None,
        )
        .unwrap();
        assert!(d.preview.is_none());
        assert!(
            !std::str::from_utf8(&d.plaintext)
                .unwrap()
                .contains("previewSig")
        );
    }

    #[test]
    fn a_command_from_the_shared_vector_opens() {
        let v: Value =
            serde_json::from_str(include_str!("../tests/fixtures/command-v1.json")).unwrap();
        let text = |name: &str| v[name].as_str().unwrap();
        let bundle: Bundle = serde_json::from_value(v["device"]["bundle"].clone()).unwrap();
        assert!(bundle.valid());
        let (channel, epoch) = (text("channelId"), v["epoch"].as_u64().unwrap());
        let author = v["authorId"].as_u64().unwrap();
        let secret = unb64(text("epochSecret"), Some(32)).unwrap();
        let key = derive_key(&secret.try_into().unwrap(), "text", channel, epoch);
        assert_eq!(B64.encode(*key), text("textKey"));
        let sealed: Sealed = serde_json::from_value(v["sealed"].clone()).unwrap();
        assert_eq!(
            B64.encode(archive_aad(channel, author, &sealed).unwrap()),
            text("aad")
        );
        let opened = open(&key, channel, author, &sealed, Some(&bundle)).unwrap();
        assert!(opened.signed && opened.body.starts_with("/remind "));
        let command = opened.command.expect("the command");
        assert!(command.flagged(&serde_json::json!({"command": v["flag"]})));
        let plain: Received = serde_json::from_str(text("plaintext")).unwrap();
        let raw = plain.command.unwrap();
        // Written here it is the same, byte for byte.
        assert_eq!(serde_json::to_string(&command).unwrap(), raw.get());
        let sig = plain.sig.unwrap();
        assert_eq!(
            json(&(&sig, &raw)),
            v["commandHashed"].as_str().unwrap().as_bytes()
        );
        let input = command_input((channel, epoch, author), &plain.uid, &sig, &raw);
        assert_eq!(B64.encode(&input), text("commandSigned"));
        let device = Raw {
            device: bundle.device_id.clone(),
            ed25519: unb64(text("ed25519Seed"), Some(32))
                .unwrap()
                .try_into()
                .unwrap(),
            x25519: [0; 32],
            mlkem: Vec::new(),
        };
        assert_eq!(device.sign(&input).unwrap(), plain.command_sig.unwrap());
    }

    #[test]
    fn a_command_counts_only_as_its_sender_signed_it() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let (bob, _) = Raw::generate(2, 2);
        let key = derive_key(&random::<32>().unwrap(), "text", "ch_1", 1);
        let ask = |name: &str| -> Invocation {
            serde_json::from_value(serde_json::json!({"bot":1u64 << 52,"name":name,
                "args":[{"name":"sides","type":"integer","value":20}]}))
            .unwrap()
        };
        let write = |body: &str, source: Source<'_>, command: Option<&Invocation>| {
            write_draft(&alice, "ch_1", 1, 1, body, 5, source, None, command)
        };
        let open_plain = |plain: &[u8], sender: Option<&Bundle>| {
            let sealed = seal(&key, "ch_1", 1, 1, &alice.device, None, plain).unwrap();
            open(&key, "ch_1", 1, &sealed, sender).unwrap()
        };
        let roll = ask("roll");
        let new = Source::Fresh("[]");
        let d = write("/roll sides:20", new, Some(&roll)).unwrap();
        let first = open_plain(&d.plaintext, Some(&alice_bundle));
        assert!(first.signed);
        assert_eq!(first.command.as_ref(), Some(&roll));
        // To older apps it is the message it always was.
        let mut plain: Value = serde_json::from_slice(&d.plaintext).unwrap();
        assert_eq!(
            (&plain["v"], &plain["body"]),
            (&1.into(), &"/roll sides:20".into())
        );
        type Input = fn((&str, u64, u64), &str, &str, &RawValue) -> Vec<u8>;
        // Signed again as `Value` orders its fields, for the changes below.
        let sign = |who: &Raw, how: Input| {
            let text = |name: &str| plain[name].as_str().unwrap();
            let raw = serde_json::value::to_raw_value(&plain["command"]).unwrap();
            let input = how(("ch_1", 1, 1), text("uid"), text("sig"), &raw);
            who.sign(&input).unwrap()
        };
        let [own, preview, bobs] = [
            sign(&alice, command_input),
            sign(&alice, preview_input),
            sign(&bob, command_input),
        ];
        plain["commandSig"] = own.into();
        let edited = |change: &dyn Fn(&mut Value)| {
            let mut v = plain.clone();
            change(&mut v);
            let opened = open_plain(&serde_json::to_vec(&v).unwrap(), Some(&alice_bundle));
            assert!(opened.signed && opened.body == "/roll sides:20");
            opened.command
        };
        assert_eq!(edited(&|_| ()).as_ref(), Some(&roll));
        assert_eq!(
            edited(&|v| v["command"]["args"][0]["value"] = 6.into()),
            None
        );
        assert_eq!(edited(&|v| v["command"]["name"] = "ban".into()), None);
        assert_eq!(edited(&|v| v["command"]["bot"] = 7.into()), None);
        assert_eq!(edited(&|v| v["command"] = 7.into()), None);
        for field in ["command", "commandSig"] {
            let gone = edited(&|v| drop(v.as_object_mut().unwrap().remove(field)));
            assert_eq!(gone, None);
        }
        // The preview's signature, or the message's, is no command's; nor is
        // another member's.
        assert_eq!(edited(&|v| v["commandSig"] = preview.clone().into()), None);
        assert_eq!(edited(&|v| v["commandSig"] = bobs.clone().into()), None);
        assert_eq!(edited(&|v| v["commandSig"] = v["sig"].clone()), None);
        // Moved onto another of the sender's messages with the same words.
        let other = write("/roll sides:20", Source::Fresh("[]"), None).unwrap();
        let mut moved: Value = serde_json::from_slice(&other.plaintext).unwrap();
        for field in ["command", "commandSig"] {
            moved[field] = plain[field].clone();
        }
        let moved = open_plain(&serde_json::to_vec(&moved).unwrap(), Some(&alice_bundle));
        assert!(moved.signed && moved.command.is_none());
        // From a device nobody pinned here.
        assert_eq!(open_plain(&d.plaintext, None).command, None);
        // Signed by the sender, but not written as the format says.
        let signed = |text: &str| {
            let mut v = plain.clone();
            v["command"] = serde_json::Value::Null;
            let raw = RawValue::from_string(text.to_owned()).unwrap();
            let words = |name: &str| v[name].as_str().unwrap();
            let input = command_input(("ch_1", 1, 1), words("uid"), words("sig"), &raw);
            let sig = alice.sign(&input).unwrap();
            v["commandSig"] = sig.into();
            // `Value` would lose what this is about.
            let whole = v.to_string();
            let whole = whole.replace("\"command\":null", &format!("\"command\":{text}"));
            open_plain(whole.as_bytes(), Some(&alice_bundle)).command
        };
        let bot = 1u64 << 52;
        let of = |args: &str| format!(r#"{{"bot":{bot},"name":"roll","args":[{args}]}}"#);
        let arg = r#"{"name":"sides","type":"integer","value":20}"#;
        assert_eq!(signed(&of(arg)).as_ref(), Some(&roll));
        // In another order, and spaced out.
        let odd = r#" { "value" : 20 , "type":"integer","name":"sides" } "#;
        assert_eq!(signed(&of(odd)).as_ref(), Some(&roll));
        for args in [
            r#"["sides","integer",20]"#,
            r#"{"name":"sides","type":"integer","value":20.0}"#,
            r#"{"name":"sides","type":"integer","value":2e1}"#,
            r#"{"name":"sides","type":"integer","value":-0}"#,
            r#"{"name":"sides","type":"integer","value":"20"}"#,
            r#"{"name":"sides","type":"integer","value":6,"value":20}"#,
            r#"{"name":"sides","type":"string","type":"integer","value":20}"#,
            r#"{"name":"why","name":"sides","type":"integer","value":20}"#,
            r#"{"name":"sides","type":"integer","value":20,"unit":"mm"}"#,
            r#"{"name":"sides","type":"integer"}"#,
            r#"{"name":"sides","type":"number","value":20}"#,
            r#"{"name":"sides","type":{"integer":null},"value":20}"#,
        ] {
            assert_eq!(signed(&of(args)), None, "{args}");
        }
        for text in [
            format!(r#"[{bot},"roll",[{arg}]]"#),
            format!(r#"{{"bot":{bot}.0,"name":"roll","args":[]}}"#),
            format!(r#"{{"bot":7,"bot":{bot},"name":"roll","args":[]}}"#),
            format!(r#"{{"bot":{bot},"name":"roll","args":[],"args":[{arg}]}}"#),
            format!(r#"{{"bot":{bot},"name":"roll","args":[{arg}],"dry":true}}"#),
            format!(r#"{{"bot":{bot},"name":"roll"}}"#),
            "null".into(),
        ] {
            assert_eq!(signed(&text), None, "{text}");
        }
        // Signed, but past the limits.
        let mut wide = roll.clone();
        wide.args = vec![wide.args[0].clone(); 2];
        assert!(write("/roll", Source::Fresh("[]"), Some(&wide)).is_err());
        let mut long = roll.clone();
        long.args = (0..10)
            .map(|i| {
                let value = crate::command::ArgumentValue::String("é".repeat(1000));
                crate::command::Argument {
                    name: format!("a{i}"),
                    value,
                }
            })
            .collect();
        assert!(write("/roll", Source::Fresh("[]"), Some(&long)).is_err());
        // An edit asks for nothing, whatever it is given: nothing in it says
        // that it is one, so it could be served as a new message.
        let again = write("/roll it", Source::Edit(&first), Some(&ask("ban"))).unwrap();
        let again = open_plain(&again.plaintext, Some(&alice_bundle));
        assert_eq!((again.uid, again.command), (first.uid.clone(), None));
        let words = open_plain(&other.plaintext, Some(&alice_bundle));
        let still = write("/ban", Source::Edit(&words), Some(&ask("ban"))).unwrap();
        assert_eq!(
            open_plain(&still.plaintext, Some(&alice_bundle)).command,
            None
        );
    }

    #[test]
    fn a_poke_note_is_readable_only_by_its_recipient_and_its_sender_is_checked() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let (bob, bob_bundle) = Raw::generate(2, 2);
        let (carol, carol_bundle) = Raw::generate(3, 3);
        let sealed = seal_poke(&alice, 1, 2, &[&bob_bundle, &carol_bundle], "hello", 5).unwrap();
        // Wraps go to the recipient's devices only.
        assert_eq!(sealed.wraps.len(), 1);
        assert_eq!(
            open_poke(&sealed, &bob, 2, Some(&alice_bundle)),
            Ok("hello".into())
        );
        assert_eq!(
            open_poke(&sealed, &carol, 3, Some(&alice_bundle)),
            Err(Invalid)
        );
        // Unknown sender, someone else's bundle, or an altered outside.
        assert_eq!(open_poke(&sealed, &bob, 2, None), Err(Invalid));
        assert_eq!(
            open_poke(&sealed, &bob, 2, Some(&carol_bundle)),
            Err(Invalid)
        );
        let mut late = sealed.clone();
        late.sent_at = 6;
        assert_eq!(open_poke(&late, &bob, 2, Some(&alice_bundle)), Err(Invalid));
        let mut forged = sealed.clone();
        forged.from = 3;
        assert_eq!(
            open_poke(&forged, &bob, 2, Some(&alice_bundle)),
            Err(Invalid)
        );
        assert!(seal_poke(&alice, 1, 2, &[&bob_bundle], "  ", 5).is_err());
        assert!(seal_poke(&alice, 1, 2, &[&bob_bundle], &"x".repeat(101), 5).is_err());
        assert!(seal_poke(&alice, 1, 2, &[&carol_bundle], "hi", 5).is_err());
    }
}
