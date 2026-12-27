//! The passwords of voice servers that a person has the app save ("Save
//! password" on a bookmark). They are kept on this computer only, sealed as
//! the profile's other secrets are, in a file of their own: a bookmark is
//! synced and refuses fields it doesn't know.
//!
//! One belongs to a bookmark's address, to the account that saved it and to
//! the server that was there. It is sent only when the server asks for a
//! password, and only once its certificate and identity were checked as on
//! any connection (`NativeProfile::connect_with`).
use crate::migration::{NativeProfile, exists, read, write_sealed};
use invid_devices::protection::protect;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::{HashMap, HashSet},
    io,
};
use zeroize::Zeroizing;

const FILE: &str = "native-server-passwords-v1.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:native-server-passwords:v1";
/// The longest one kept, in bytes: as long as a sign-in could send.
const LONGEST: usize = 32 * 1024;

/// A saved password and the server it is for. Debug leaves it out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct KeptPassword {
    #[serde(serialize_with = "seal", deserialize_with = "open")]
    password: Zeroizing<String>,
    /// The identity of the server it was saved for. None until the server
    /// was connected to with it, where the bookmark had none.
    #[serde(default)]
    server: Option<String>,
}

fn seal<S: Serializer>(password: &Zeroizing<String>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(password)
}

fn open<'de, D: Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(d).map(Zeroizing::new)
}

impl std::fmt::Debug for KeptPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptPassword")
            .field("server", &self.server)
            .finish_non_exhaustive()
    }
}

impl KeptPassword {
    /// What to send the server that says it is `server`: nothing to another
    /// one than it was saved for.
    pub(crate) fn sent_to(&self, server: &str) -> Option<&str> {
        (self.server.as_deref())
            .is_none_or(|own| own == server)
            .then_some(self.password.as_str())
    }

    /// Not known yet which server it is for.
    pub(crate) fn unbound(&self) -> bool {
        self.server.is_none()
    }
}

/// A bookmark whose password is saved, as the interface shows it. What the
/// password is, nothing outside the core is told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedPassword {
    /// The bookmark's address.
    pub address: String,
    /// The server refused it since the app opened: it isn't sent again until
    /// another is saved, or the app is opened again.
    pub refused: bool,
}

type Kept = HashMap<String, KeptPassword>;

fn slot(address: &str, user: u64) -> String {
    format!("{}\0{user}", address.to_ascii_lowercase())
}

/// The address of a slot.
fn place(slot: &str) -> &str {
    slot.rsplit_once('\0').map_or(slot, |(address, _)| address)
}

impl NativeProfile {
    fn kept_passwords(&self) -> io::Result<Kept> {
        let path = self.root.join(FILE);
        if !exists(&path)? {
            return Ok(Kept::new());
        }
        let mut sealed = read(&path)?;
        let plain = protect(&mut sealed, &mut DOMAIN.to_vec(), false)?;
        serde_json::from_slice(&plain).map_err(|_| io::ErrorKind::InvalidData.into())
    }

    /// Changes the saved passwords; writes only a real change. A file that
    /// can't be read is started again: losing it costs a password prompt.
    fn change_passwords(
        &self,
        change: impl FnOnce(&mut Kept, &mut HashSet<String>),
    ) -> io::Result<()> {
        let mut refused = self.passwords.lock().unwrap_or_else(|p| p.into_inner());
        let before = self.kept_passwords();
        let mut kept = before.as_ref().cloned().unwrap_or_default();
        change(&mut kept, &mut refused);
        refused.retain(|slot| kept.contains_key(slot));
        if before.is_ok_and(|b| b == kept) {
            return Ok(());
        }
        let mut plain =
            Zeroizing::new(serde_json::to_vec(&kept).map_err(|_| io::ErrorKind::InvalidData)?);
        let sealed = protect(&mut plain, &mut DOMAIN.to_vec(), true)?;
        write_sealed(&self.root, FILE, &sealed)
    }

    /// The password `user` saved for the bookmark at `address`, unless the
    /// server refused it.
    pub(crate) fn server_password(&self, address: &str, user: u64) -> Option<KeptPassword> {
        let refused = self.passwords.lock().unwrap_or_else(|p| p.into_inner());
        let slot = slot(address, user);
        if refused.contains(&slot) {
            return None;
        }
        self.kept_passwords().ok()?.remove(&slot)
    }

    /// Saves a server's password in place of the last one. `server` is the
    /// identity of the server it is for, where that is known.
    pub(crate) fn keep_password(
        &self,
        address: &str,
        user: u64,
        server: Option<&str>,
        password: &str,
    ) -> io::Result<()> {
        if password.is_empty() || password.len() > LONGEST {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.change_passwords(|kept, refused| {
            let slot = slot(address, user);
            refused.remove(&slot);
            kept.insert(
                slot,
                KeptPassword {
                    password: Zeroizing::new(password.to_owned()),
                    server: server.map(str::to_owned),
                },
            );
        })
    }

    /// The server took `used`: from now on it is for that server alone.
    pub(crate) fn bind_password(
        &self,
        address: &str,
        user: u64,
        used: &KeptPassword,
        server: &str,
    ) -> io::Result<()> {
        self.change_passwords(|kept, _| {
            if let Some(now) = kept.get_mut(&slot(address, user))
                && now == used
            {
                now.server = Some(server.to_owned());
            }
        })
    }

    /// The server refused `used`: it isn't sent again while the app runs,
    /// so that a changed password never locks this address out there. It is
    /// kept, for the person to replace, or for a server that takes it again.
    pub(crate) fn refuse_password(&self, address: &str, user: u64, used: &KeptPassword) {
        let mut refused = self.passwords.lock().unwrap_or_else(|p| p.into_inner());
        let slot = slot(address, user);
        // Another may have been saved meanwhile.
        let now = self.kept_passwords().unwrap_or_default().remove(&slot);
        if now.is_none_or(|now| now.password == used.password) {
            refused.insert(slot);
        }
    }

    /// Deletes the password saved for a server, by `user` or by everyone.
    pub(crate) fn forget_password(&self, address: &str, user: Option<u64>) -> io::Result<()> {
        let address = address.to_ascii_lowercase();
        self.change_passwords(|kept, _| {
            kept.retain(|key, _| match user {
                Some(user) => *key != slot(&address, user),
                None => place(key) != address,
            })
        })
    }

    /// Deletes the passwords of bookmarks that are gone, or have another
    /// address or identity now. After every change to the list.
    pub(crate) fn prune_passwords(&self) {
        if !exists(&self.root.join(FILE)).unwrap_or(false) {
            return;
        }
        let servers = self.servers();
        let wanted = |key: &String, kept: &mut KeptPassword| {
            servers.bookmarks().iter().any(|b| {
                format!("{}:{}", b.host, b.port).eq_ignore_ascii_case(place(key))
                    && (b.server_id.as_deref()).is_none_or(|id| kept.sent_to(id).is_some())
            })
        };
        // A file that can't be read now is left for later.
        if self.kept_passwords().is_ok() {
            let _ = self.change_passwords(|kept, _| kept.retain(wanted));
        }
    }

    /// The bookmarks `user` saved a password for.
    pub(crate) fn saved_passwords(&self, user: u64) -> Vec<SavedPassword> {
        let refused = self.passwords.lock().unwrap_or_else(|p| p.into_inner());
        let kept = self.kept_passwords().unwrap_or_default();
        (self.servers().bookmarks().iter())
            .map(|b| format!("{}:{}", b.host, b.port))
            .filter(|address| kept.contains_key(&slot(address, user)))
            .map(|address| SavedPassword {
                refused: refused.contains(&slot(&address, user)),
                address,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Failure,
        invite::tests::{FP, PRIVATE, profile, saved, server_with, servers},
        session::Error,
    };
    use serde_json::{Value, json};
    use std::{
        num::NonZeroU16,
        sync::{Arc, Mutex},
    };

    const HOME: &str = "home:9987";
    const SECRET: &str = "correct horse battery";

    fn kept(password: &str, server: Option<&str>) -> KeptPassword {
        KeptPassword {
            password: Zeroizing::new(password.into()),
            server: server.map(Into::into),
        }
    }

    #[test]
    fn one_goes_to_its_own_server_and_into_no_log() {
        let bound = kept(SECRET, Some("srv"));
        assert_eq!(bound.sent_to("srv"), Some(SECRET));
        assert_eq!(bound.sent_to("another"), None);
        let unbound = kept(SECRET, None);
        assert!(unbound.unbound() && !bound.unbound());
        assert_eq!(unbound.sent_to("srv"), Some(SECRET));
        let shown = format!("{bound:?} {:?}", Some(&unbound));
        assert!(shown.contains("srv") && !shown.contains("horse"), "{shown}");
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn saved_passwords_are_sealed_apart_from_the_bookmarks() {
        let dir = tempfile::tempdir().unwrap();
        let profile = profile(dir.path());
        assert!(profile.server_password(HOME, 7).is_none());
        // Nothing saved writes no file.
        profile.forget_password(HOME, None).unwrap();
        profile.prune_passwords();
        assert!(!dir.path().join(FILE).exists());
        let list = || {
            servers(vec![
                saved("home", Some(FP), Some("srv")),
                saved("other", None, None),
            ])
        };
        profile.replace_servers(list()).unwrap();
        let before = profile.servers().to_json();
        profile
            .keep_password("Home:9987", 7, Some("srv"), SECRET)
            .unwrap();
        profile.keep_password("other:9987", 7, None, "two").unwrap();
        // The bookmarks, which sync, are what they were.
        assert_eq!(*profile.servers().to_json(), *before);
        for file in std::fs::read_dir(dir.path()).unwrap() {
            let bytes = std::fs::read(file.unwrap().path()).unwrap_or_default();
            assert!(!bytes.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
        }
        // It is there after a restart, for that account only.
        drop(profile);
        let profile = NativeProfile::open(dir.path()).unwrap();
        assert_eq!(
            profile.server_password(HOME, 7),
            Some(kept(SECRET, Some("srv")))
        );
        assert!(profile.server_password(HOME, 8).is_none());
        let row = |address: &str, refused| SavedPassword {
            address: address.into(),
            refused,
        };
        assert_eq!(
            profile.saved_passwords(7),
            [row(HOME, false), row("other:9987", false)]
        );
        assert!(profile.saved_passwords(8).is_empty());
        // Used once, it is for the server that took it.
        let other = profile.server_password("other:9987", 7).unwrap();
        profile
            .bind_password("other:9987", 7, &other, "two-id")
            .unwrap();
        assert_eq!(
            profile.server_password("other:9987", 7),
            Some(kept("two", Some("two-id")))
        );
        // Refused: kept, and not sent until another is saved.
        profile.refuse_password(HOME, 7, &kept(SECRET, Some("srv")));
        assert!(profile.server_password(HOME, 7).is_none());
        assert_eq!(profile.saved_passwords(7)[0], row(HOME, true));
        profile.keep_password(HOME, 7, Some("srv"), "new").unwrap();
        assert_eq!(profile.saved_passwords(7)[0], row(HOME, false));
        // The answer to the one before it says nothing of this one.
        profile.refuse_password(HOME, 7, &kept(SECRET, Some("srv")));
        assert_eq!(
            profile.server_password(HOME, 7),
            Some(kept("new", Some("srv")))
        );
        // The mark is of this run only.
        profile.refuse_password(HOME, 7, &kept("new", Some("srv")));
        drop(profile);
        let profile = NativeProfile::open(dir.path()).unwrap();
        assert!(profile.server_password(HOME, 7).is_some());
        assert!(profile.keep_password(HOME, 7, None, "").is_err());
        // A damaged file means none, and is replaced by the next one.
        std::fs::write(dir.path().join(FILE), b"junk").unwrap();
        assert!(profile.saved_passwords(7).is_empty());
        profile.keep_password(HOME, 7, None, SECRET).unwrap();
        assert!(profile.server_password(HOME, 7).is_some());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn a_saved_password_goes_with_its_bookmark() {
        let dir = tempfile::tempdir().unwrap();
        let profile = profile(dir.path());
        let home = || saved("home", Some(FP), Some("srv"));
        let other = || saved("other", Some(FP), Some("two"));
        let fresh = || {
            profile
                .replace_servers(servers(vec![home(), other()]))
                .unwrap();
            for user in [7, 8] {
                profile
                    .keep_password(HOME, user, Some("srv"), SECRET)
                    .unwrap();
            }
            profile
                .keep_password("other:9987", 7, Some("two"), "two")
                .unwrap();
        };
        let there = |address: &str, user| profile.server_password(address, user).is_some();
        // Turned off: this account's alone.
        fresh();
        profile.forget_password(HOME, Some(7)).unwrap();
        assert!(!there(HOME, 7) && there(HOME, 8) && there("other:9987", 7));
        // Identity forgotten: everyone's.
        fresh();
        profile.forget_password(HOME, None).unwrap();
        assert!(!there(HOME, 7) && !there(HOME, 8) && there("other:9987", 7));
        // Removed, here or by sync; at another address; or another server.
        let mut moved = home();
        moved.host = "elsewhere".into();
        for list in [
            vec![other()],
            vec![moved, other()],
            vec![saved("home", Some([9; 32]), Some("three")), other()],
        ] {
            fresh();
            profile.replace_servers(servers(list)).unwrap();
            assert!(!there(HOME, 7) && !there(HOME, 8) && there("other:9987", 7));
            assert_eq!(profile.kept_passwords().unwrap().len(), 1);
        }
        // Renamed, or with a renewed certificate, it is the same server.
        fresh();
        let mut renamed = home();
        (renamed.name, renamed.pin) = ("Den".into(), Some([9; 32]));
        profile
            .replace_servers(servers(vec![renamed, other()]))
            .unwrap();
        assert!(there(HOME, 7));
    }

    #[tokio::test]
    #[ignore = "requires disposable OS keyring"]
    async fn a_saved_password_is_sent_to_its_trusted_server_and_refused_once() {
        let dir = tempfile::tempdir().unwrap();
        let profile = profile(dir.path());
        let asked: Arc<Mutex<Vec<Value>>> = Default::default();
        let log = asked.clone();
        let (port, own) = server_with(PRIVATE, move |body| {
            let password = body["password"].clone();
            log.lock().unwrap().push(password.clone());
            match password.as_str() {
                None => (403, json!({"error":"password_required"})),
                Some("right") => (403, json!({"error":"full"})),
                Some(_) => (403, json!({"error":"wrong_password"})),
            }
        })
        .await;
        let sent = || std::mem::take(&mut *asked.lock().unwrap());
        let address = format!("127.0.0.1:{port}");
        let bookmark = |pin, id: Option<&str>| {
            let mut one = saved("127.0.0.1", pin, id);
            one.port = NonZeroU16::new(port).unwrap();
            profile.replace_servers(servers(vec![one])).unwrap();
        };
        let connect = || async {
            let issue = |_| async { Ok(Zeroizing::new("pass".to_owned())) };
            match profile.connect_saved(0, 7, None, issue).await {
                Ok(_) => panic!("let in"),
                Err(error) => error,
            }
        };
        let keep = |server: Option<&str>, password: &str| {
            profile
                .keep_password(&address, 7, server, password)
                .unwrap();
        };

        // Not trusted yet, another certificate, another identity: the server
        // is told nothing.
        bookmark(None, None);
        keep(None, "right");
        assert!(matches!(
            connect().await,
            Error::Discovery(Failure::Untrusted(_))
        ));
        assert!(profile.worth_connecting(0, 7, false).await.is_err());
        bookmark(Some(FP), None);
        keep(None, "right");
        assert!(matches!(
            connect().await,
            Error::Discovery(Failure::Changed(_))
        ));
        bookmark(Some(own), Some("another"));
        keep(Some("another"), "right");
        assert!(matches!(
            connect().await,
            Error::Discovery(Failure::Identity(_))
        ));
        assert_eq!(sent(), [] as [Value; 0]);
        // One saved for another server than answers here.
        bookmark(Some(own), None);
        keep(Some("another"), "right");
        assert!(matches!(connect().await, Error::PasswordRequired));
        assert_eq!(sent(), [Value::Null]);

        // Its own, trusted: sent without asking anyone.
        bookmark(Some(own), Some("srv"));
        keep(Some("srv"), "right");
        assert!(profile.worth_connecting(0, 7, false).await.is_ok());
        assert!(matches!(connect().await, Error::Full));
        assert_eq!(sent(), ["right"]);

        // Refused: said so, and not sent again.
        keep(Some("srv"), "wrong");
        assert!(matches!(connect().await, Error::SavedPasswordOver));
        assert_eq!(sent(), ["wrong"]);
        assert!(profile.saved_passwords(7)[0].refused);
        let before = profile.worth_connecting(0, 7, false).await;
        assert!(matches!(before, Err(Error::PasswordRequired)));
        assert!(matches!(connect().await, Error::PasswordRequired));
        assert_eq!(sent(), [Value::Null]);
        // A new one is, and one the person types comes before it.
        keep(Some("srv"), "right");
        assert!(matches!(connect().await, Error::Full));
        let issue = |_| async { Ok(Zeroizing::new("pass".to_owned())) };
        let typed = profile.connect_saved(0, 7, Some("typed"), issue).await;
        assert!(matches!(typed, Err(Error::WrongPassword)));
        assert_eq!(sent(), ["right", "typed"]);
        assert!(!profile.saved_passwords(7)[0].refused);
    }
}
