//! Against a running Secret Service (GNOME Keyring, KWallet), so ignored by
//! default: `cargo test -p invid-devices --test keyring -- --ignored`.
#![cfg(target_os = "linux")]
use invid_devices::protection::protect;
use std::io::ErrorKind;

#[test]
#[ignore = "needs a running keyring"]
fn seals_and_opens_with_the_keyring() {
    let secret = b"device credential bytes".to_vec();
    let mut entropy = b"invid-device-v1:test-device".to_vec();
    let sealed = protect(&mut secret.clone(), &mut entropy.clone(), true).expect("seal");
    assert!(!sealed.windows(secret.len()).any(|w| w == secret), "the sealed blob hides the credential");
    assert_eq!(&*protect(&mut sealed.to_vec(), &mut entropy, false).expect("open"), &secret);
    // Resealing reuses the key, so the first blob still opens.
    let again = protect(&mut secret.clone(), &mut entropy.clone(), true).expect("reseal");
    assert_ne!(&*again, &*sealed, "a fresh nonce each time");
    assert_eq!(&*protect(&mut sealed.to_vec(), &mut entropy.clone(), false).unwrap(), &secret);
    // Another domain's key can't open it; a changed byte fails authentication.
    let other = protect(&mut sealed.to_vec(), &mut b"invid-device-v1:other".to_vec(), false).unwrap_err();
    assert!(matches!(other.kind(), ErrorKind::NotFound | ErrorKind::InvalidData), "{other}");
    let mut damaged = sealed.to_vec();
    *damaged.last_mut().unwrap() ^= 1;
    assert_eq!(protect(&mut damaged, &mut entropy, false).unwrap_err().kind(), ErrorKind::InvalidData);
}

#[test]
#[ignore = "needs no keyring on the session bus"]
fn without_a_keyring_says_so() {
    let error = protect(&mut b"x".to_vec(), &mut b"invid-device-v1:t".to_vec(), true).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotConnected, "{error}");
}
