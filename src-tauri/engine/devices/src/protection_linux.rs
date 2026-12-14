//! The Linux counterpart of DPAPI: the credential is sealed with a random key
//! kept in the desktop keyring (Secret Service: GNOME Keyring, KWallet), so
//! the sealed blob the WebView stores is useless without this user's
//! unlocked keyring. One key per entropy domain, reused when resealing.
//!
//! With no keyring running, sealing and unsealing fail with
//! `ErrorKind::NotConnected`, and with `PermissionDenied` when its unlock
//! prompt is dismissed: the credential is never kept unprotected.
//! Never call this from the audio worker; unlocking the keyring may prompt.
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit,
    aead::{Aead, Payload},
};
use secret_service::{EncryptionType, blocking::SecretService};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io};
use zeroize::Zeroizing;

const VERSION: u8 = 1;
const NONCE: usize = 12;
const TAG: usize = 16;
const LABEL: &str = "Invid Desktop voice identity key";

fn no_keyring(error: secret_service::Error) -> io::Error {
    match error {
        // The keyring is there; the person dismissed its prompt.
        secret_service::Error::Prompt | secret_service::Error::Locked => {
            io::Error::new(io::ErrorKind::PermissionDenied, error.to_string())
        }
        _ => io::Error::new(io::ErrorKind::NotConnected, format!("no keyring: {error}")),
    }
}

fn attributes(entropy: &[u8]) -> (String, [(&'static str, &'static str); 2]) {
    let domain = Sha256::digest(entropy).iter().map(|b| format!("{b:02x}")).collect();
    (domain, [("application", "invid-desktop"), ("purpose", "device-credential")])
}

/// The wrapping key for `entropy`'s domain; with `create`, made when missing.
fn key(service: &SecretService, entropy: &[u8], create: bool) -> io::Result<Option<Zeroizing<Vec<u8>>>> {
    let (domain, fixed) = attributes(entropy);
    let mut search: HashMap<&str, &str> = fixed.into_iter().collect();
    search.insert("domain", &domain);
    let found = service.search_items(search.clone()).map_err(no_keyring)?;
    for item in found.locked.iter().chain(&found.unlocked) {
        if item.is_locked().map_err(no_keyring)? {
            item.unlock().map_err(no_keyring)?;
        }
        let secret = Zeroizing::new(item.get_secret().map_err(no_keyring)?);
        if secret.len() == 32 {
            return Ok(Some(secret));
        }
    }
    if !create {
        return Ok(None);
    }
    let mut fresh = Zeroizing::new(vec![0u8; 32]);
    getrandom::fill(&mut fresh).map_err(|_| io::Error::other("randomness unavailable"))?;
    let collection = service.get_default_collection().map_err(no_keyring)?;
    if collection.is_locked().map_err(no_keyring)? {
        collection.unlock().map_err(no_keyring)?;
    }
    collection
        .create_item(LABEL, search, &fresh, true, "application/octet-stream")
        .map_err(no_keyring)?;
    Ok(Some(fresh))
}

pub fn protect(data: &mut [u8], entropy: &mut [u8], seal: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let service = SecretService::connect(EncryptionType::Dh).map_err(no_keyring)?;
    if seal {
        let key = key(&service, entropy, true)?.ok_or_else(|| io::Error::other("no key"))?;
        let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| io::ErrorKind::InvalidData)?;
        let mut nonce = [0u8; NONCE];
        getrandom::fill(&mut nonce).map_err(|_| io::Error::other("randomness unavailable"))?;
        let sealed = cipher
            .encrypt(&nonce.into(), Payload { msg: data, aad: entropy })
            .map_err(|_| io::Error::other("sealing failed"))?;
        let mut out = Zeroizing::new(Vec::with_capacity(1 + NONCE + sealed.len()));
        out.push(VERSION);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        return Ok(out);
    }
    if data.len() < 1 + NONCE + TAG || data[0] != VERSION {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let key = key(&service, entropy, false)?.ok_or(io::ErrorKind::NotFound)?;
    let cipher = ChaCha20Poly1305::new_from_slice(&key).map_err(|_| io::ErrorKind::InvalidData)?;
    let nonce: [u8; NONCE] = data[1..1 + NONCE].try_into().map_err(|_| io::ErrorKind::InvalidData)?;
    let opened = cipher
        .decrypt(&nonce.into(), Payload { msg: &data[1 + NONCE..], aad: entropy })
        .map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(Zeroizing::new(opened))
}
