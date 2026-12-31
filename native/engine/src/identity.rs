//! Only a protected credential crosses the WebView boundary after migration.
//! The entropy domain separates device credentials from other DPAPI blobs.
use crate::groups::Result;
use serde_json::Value;

/// The stored credential could not be unprotected: on Windows it was sealed
/// under another Windows profile or machine; on Linux its key is not in this
/// keyring. Or the blob is damaged.
#[derive(Debug)]
pub struct Unprotected;
impl std::fmt::Display for Unprotected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("protected credential unavailable")
    }
}
impl std::error::Error for Unprotected {}

/// Linux only: no keyring (Secret Service) is running, so the credential can
/// neither be sealed nor opened. It is never kept unprotected instead.
#[derive(Debug)]
pub struct NoKeyring;
impl std::fmt::Display for NoKeyring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no keyring")
    }
}
impl std::error::Error for NoKeyring {}

/// Linux only: the keyring is there but stayed locked (its unlock prompt was
/// dismissed), so the credential could not be sealed or opened this time.
#[derive(Debug)]
pub struct KeyringLocked;
impl std::fmt::Display for KeyringLocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("keyring locked")
    }
}
impl std::error::Error for KeyringLocked {}

/// What a credential is sealed with: the profile's choice.
#[cfg(devices)]
pub use invid_devices::sealing::Protection;
#[cfg(not(devices))]
#[derive(Clone, Debug)]
pub enum Protection {
    System,
}

#[cfg(not(devices))]
pub fn signing_seed(_protection: &Protection, _request: &Value) -> Result<Vec<u8>> {
    // Test builds only: a plain seed stands in for the protected credential.
    #[cfg(feature = "testing")]
    if let Some(seed) = _request["testSeed"].as_str() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        return Ok(B64.decode(seed)?);
    }
    Err("This system has no protected key storage".into())
}

#[cfg(devices)]
pub use protected::{handle, handle_with, signing_seed};
#[cfg(devices)]
mod protected {
    use super::*;
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use ed25519_dalek::{Signer, SigningKey};
    use libcrux_ml_kem::mlkem768;
    use serde_json::json;
    use x25519_dalek::{X25519_BASEPOINT_BYTES, x25519};
    use zeroize::{Zeroize, Zeroizing};

    fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
        v[k].as_str().ok_or_else(|| "missing identity field".into())
    }
    fn protect(
        protection: &Protection,
        data: &mut [u8],
        device: &str,
        seal: bool,
    ) -> Result<Zeroizing<Vec<u8>>> {
        if B64.decode(device)?.len() != 16 {
            return Err("invalid device".into());
        }
        let mut domain = format!("invid-device-v1:{device}").into_bytes();
        (protection.protect(data, &mut domain, seal)).map_err(
            |error| -> Box<dyn std::error::Error + Send + Sync> {
                if error.kind() == std::io::ErrorKind::NotConnected {
                    NoKeyring.into()
                } else if error.kind() == std::io::ErrorKind::PermissionDenied {
                    KeyringLocked.into()
                } else if seal {
                    error.into()
                } else {
                    Unprotected.into()
                }
            },
        )
    }
    fn open(protection: &Protection, v: &Value) -> Result<Zeroizing<Vec<u8>>> {
        let bytes = protect(
            protection,
            &mut B64.decode(field(v, "credential")?)?,
            field(v, "device")?,
            false,
        )?;
        if bytes.len() != 2464 {
            return Err("invalid device key".into());
        }
        Ok(bytes)
    }
    pub fn signing_seed(protection: &Protection, v: &Value) -> Result<Vec<u8>> {
        // Test builds only: a plain seed stands in for the protected credential.
        #[cfg(feature = "testing")]
        if let Some(seed) = v["testSeed"].as_str() {
            return Ok(B64.decode(seed)?);
        }
        Ok(open(protection, v)?[..32].to_vec())
    }

    /// `handle_with` the system's own protection.
    pub fn handle(v: Value) -> Result<Value> {
        handle_with(&Protection::System, v)
    }
    /// Makes a device, signs with it or derives a wrapping key. The
    /// credential it takes or gives is sealed with `protection`.
    pub fn handle_with(protection: &Protection, mut v: Value) -> Result<Value> {
        let result = operate(protection, &v);
        if let Some(keys) = v.get_mut("secrets").and_then(Value::as_object_mut) {
            for key in keys.values_mut() {
                if let Value::String(bytes) = key {
                    bytes.zeroize()
                }
            }
        }
        result
    }
    fn operate(protection: &Protection, v: &Value) -> Result<Value> {
        let id = field(&v, "device")?;
        let op = field(&v, "op")?;
        if op == "create" || op == "import" {
            let mut raw = Zeroizing::new(vec![0u8; 2464]);
            if op == "create" {
                getrandom::fill(&mut raw[..64]).map_err(|_| "randomness unavailable")?;
                let mut seed = Zeroizing::new([0; 64]);
                getrandom::fill(&mut *seed).map_err(|_| "randomness unavailable")?;
                let kem = mlkem768::generate_key_pair(*seed);
                raw[64..].copy_from_slice(kem.sk().as_slice());
            } else {
                for (name, range) in [("ed25519", 0..32), ("x25519", 32..64), ("mlkem", 64..2464)] {
                    let key = Zeroizing::new(B64.decode(field(&v["secrets"], name)?)?);
                    if key.len() != range.len() {
                        return Err("invalid key length".into());
                    }
                    raw[range].copy_from_slice(&key);
                }
            }
            let ed = SigningKey::from_bytes(raw[..32].try_into()?);
            let x = x25519(raw[32..64].try_into()?, X25519_BASEPOINT_BYTES);
            // FIPS 203 decapsulation key contains the encapsulation key after dk_PKE.
            let kem = B64.encode(&raw[64 + 1152..64 + 2336]);
            return Ok(
                json!({"credential":B64.encode(&*protect(protection,&mut raw,id,true)?),
            "ed25519":B64.encode(ed.verifying_key().as_bytes()),"x25519":B64.encode(x),"mlkem":kem}),
            );
        }
        let raw = open(protection, &v)?;
        let input = B64.decode(field(&v, "data")?)?;
        match op {
            "sign" => {
                if ![
                    "invid-e2ee-device-v1\n",
                    "invid-device-proof-v2\n",
                    "invid-e2ee-commit-v1\n",
                    "invid-e2ee-msg-sig-v1\0",
                    "invid-e2ee-file-sig-v1\0",
                    "invid-e2ee-poke-v1\0",
                    "invid-e2ee-preview-sig-v1\0",
                    "invid-e2ee-command-sig-v1\0",
                ]
                .iter()
                .any(|prefix| input.starts_with(prefix.as_bytes()))
                {
                    return Err("wrong signature domain".into());
                }
                let ed = SigningKey::from_bytes(raw[..32].try_into()?);
                Ok(json!(B64.encode(ed.sign(&input).to_bytes())))
            }
            "derive" if input.starts_with(b"invid-e2ee-wrap-v1\0") && input.len() > 1120 => {
                let (_, tail) = input.split_at(input.len() - 1120);
                let (eph, kem) = tail.split_at(32);
                let mut shared = Zeroizing::new([0u8; 64]);
                shared[..32].copy_from_slice(&x25519(raw[32..64].try_into()?, eph.try_into()?));
                if shared[..32] == [0; 32] {
                    return Err("invalid X25519 input".into());
                }
                let key = mlkem768::MlKem768PrivateKey::try_from(&raw[64..])
                    .map_err(|_| "invalid key")?;
                let ciphertext =
                    mlkem768::MlKem768Ciphertext::try_from(kem).map_err(|_| "invalid KEM")?;
                shared[32..].copy_from_slice(&mlkem768::decapsulate(&key, &ciphertext));
                let mut out = Zeroizing::new([0; 32]);
                hkdf::Hkdf::<sha2::Sha384>::new(None, &*shared)
                    .expand(&input, &mut *out)
                    .map_err(|_| "invalid output")?;
                Ok(json!(B64.encode(&*out)))
            }
            _ => Err("unsupported device operation".into()),
        }
    }
}
