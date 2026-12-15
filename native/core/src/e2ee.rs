//! Invid E2EE v1 text archive: key wraps, commits and sealed messages, byte
//! for byte as the 1.0.0 client builds them (src/services/voice/e2ee and the
//! voice server's docs/e2ee.md). Device secrets never enter this module: the
//! protected identity signs and derives wrapping keys through `DeviceKeys`.
use crate::device::Bundle;
use aws_lc_rs::{aead, digest, hmac, rand, signature};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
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
}

impl DeviceKeys for Protected {
    fn device(&self) -> &str {
        &self.device
    }
    fn sign(&self, input: &[u8]) -> Result<String> {
        let value = invid_engine::identity::handle(serde_json::json!({"op":"sign",
            "device":self.device,"credential":*self.credential,"data":B64.encode(input)}))
        .map_err(|_| Invalid)?;
        value.as_str().map(String::from).ok_or(Invalid)
    }
    fn derive(&self, info: &[u8]) -> Result<Secret> {
        let value = invid_engine::identity::handle(serde_json::json!({"op":"derive",
            "device":self.device,"credential":*self.credential,"data":B64.encode(info)}))
        .map_err(|_| Invalid)?;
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
    /// Wrap `secret` for every recipient (once each, in device order) and sign.
    pub(crate) fn create(
        keys: &dyn DeviceKeys,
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
            scope: "text",
            channel,
            epoch,
            sender: keys.device(),
        };
        let wraps = (recipients.iter())
            .map(|r| wrap(secret, r, &ctx))
            .collect::<Result<Vec<_>>>()?;
        let mut commit = Self {
            scope: "text".into(),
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
    pub(crate) fn verify(&self, signer: &Bundle) -> bool {
        let Ok(computed) = pairs(&self.wraps) else {
            return false;
        };
        let sorted = self.pairs.windows(2).all(|w| w[0].0 < w[1].0);
        self.scope == "text"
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
}

/// A message's signed plaintext, ready to seal for the live group and archive.
pub(crate) struct Draft {
    pub(crate) mentions: Option<crate::mentions::Mentions>,
    pub(crate) plaintext: Zeroizing<Vec<u8>>,
}

/// Use v2 only for messages with mentions.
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
    )
}

pub(crate) enum Source<'a> {
    Fresh(&'a str),
    Edit(&'a Opened),
}

/// An edit keeps the original UID and the sealed attachment descriptors.
pub(crate) fn write_draft(
    keys: &dyn DeviceKeys,
    channel: &str,
    epoch: u64,
    author: u64,
    body: &str,
    sent_at: u64,
    source: Source<'_>,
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
    let (uid, descriptors) = match source {
        Source::Edit(old) if old.signed => (old.uid.clone(), old.descriptors.as_str()),
        Source::Edit(_) => return Err(Invalid),
        Source::Fresh(files) => (B64.encode(random::<UID_BYTES>()?), files),
    };
    let files: &RawValue = serde_json::from_str(descriptors).map_err(|_| Invalid)?;
    let sig = keys.sign(&message_input(
        (channel, epoch, author),
        &uid,
        body,
        files,
        sent_at,
        tags.as_deref(),
    ))?;
    let plaintext = Zeroizing::new(json(&Plain {
        v: if tags.is_some() { 2 } else { 1 },
        mentions: tags.as_deref(),
        uid: &uid,
        body,
        sent_at,
        attachments: files,
        sig: &sig,
    }));
    Ok(Draft {
        plaintext,
        mentions,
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
    Ok(Opened {
        mentions,
        body: m.body,
        uid: m.uid,
        sent_at: m.sent_at,
        attachments: count,
        descriptors: Zeroizing::new(attachments.get().to_owned()),
        signed,
        digest,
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
        assert!(commit.verify(&sender));
        assert!(!commit.verify(&recipient_bundle));
        assert_eq!(*commit.open(&recipient).unwrap(), secret);
        // As the server delivers it: only this device's wrap, every pair kept.
        let mut delivered = commit.clone();
        delivered.wraps.retain(|w| w.device == recipient.device);
        assert!(delivered.verify(&sender));
        assert_eq!(*delivered.open(&recipient).unwrap(), secret);
        // Any change to what was signed, or a wrap that was not signed, fails.
        let mut later = delivered.clone();
        later.created_at += 1;
        assert!(!later.verify(&sender));
        let mut swapped = delivered.clone();
        swapped.wraps[0].ct = commit.wraps[1].ct.clone();
        assert!(!swapped.verify(&sender));
        let mut unsorted = delivered.clone();
        unsorted.pairs.reverse();
        assert!(!unsorted.verify(&sender));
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

    /// Writes a commit and a message made here with the fixture's sender
    /// keys, for `text_vectors.mjs check` to open with the 1.0.0 client:
    /// INVID_TEXT_CHECK=out.json cargo test -p invid-core -- --ignored native_output
    #[test]
    #[ignore = "writes output for the TypeScript cross-check"]
    fn native_output_for_the_typescript_client() {
        // Only when asked for: the other keyring tests run with --ignored too.
        let Some(target) = std::env::var_os("INVID_TEXT_CHECK") else {
            eprintln!("skipped: INVID_TEXT_CHECK names no output file");
            return;
        };
        let v = vectors();
        let (sender, _) = Raw::from_fixture(&v["sender"]);
        let recipient: Bundle = serde_json::from_value(v["recipient"]["bundle"].clone()).unwrap();
        let other: Bundle = serde_json::from_value(v["other"].clone()).unwrap();
        let secret = random::<32>().unwrap();
        let commit = Commit::create(
            &sender,
            "ch_native",
            5,
            &secret,
            &[&recipient, &other],
            1765600000000,
        )
        .unwrap();
        let key = derive_key(&secret, "text", "ch_native", 5);
        let d = draft(
            &sender,
            "ch_native",
            5,
            7,
            "from rust ✓ \"quoted\"",
            1765600000001,
        )
        .unwrap();
        let live = Some(("Z2VuZXJhdGlvbg".to_owned(), "bWxzLXJ1c3Q".to_owned()));
        let sealed = seal(&key, "ch_native", 5, 7, &sender.device, live, &d.plaintext).unwrap();
        let legacy = seal(&key, "ch_native", 5, 7, &sender.device, None, &d.plaintext).unwrap();
        let out = serde_json::json!({"secret":B64.encode(secret),"commit":commit,"sealed":sealed,"legacy":legacy});
        std::fs::write(target, out.to_string()).unwrap();
    }

    #[test]
    fn native_commits_and_messages_round_trip() {
        let (alice, alice_bundle) = Raw::generate(1, 1);
        let (bob, bob_bundle) = Raw::generate(2, 2);
        let secret = random::<32>().unwrap();
        let commit = Commit::create(
            &alice,
            "ch_1",
            1,
            &secret,
            &[&bob_bundle, &alice_bundle, &bob_bundle],
            1765500000000,
        )
        .unwrap();
        assert_eq!(commit.wraps.len(), 2);
        assert!(commit.wraps[0].device < commit.wraps[1].device);
        assert!(commit.verify(&alice_bundle) && !commit.verify(&bob_bundle));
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
