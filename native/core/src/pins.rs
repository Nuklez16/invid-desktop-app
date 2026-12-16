//! Device pins: trust on first use, as the 1.0.0 client kept them. A roster
//! is approved only when every member's signing key is one pinned here.
use crate::{device::Bundle, migration::NativeProfile, session::Error};
use aws_lc_rs::digest;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(crate) struct Pins {
    /// `host:port`, the key 1.0.0 stored pins under.
    server: String,
    me: u64,
    own: Bundle,
    pinned: HashMap<u64, Vec<Bundle>>,
    /// Security codes this person confirmed, by user.
    codes: HashMap<u64, String>,
    /// Devices a roster may name: listed now, and not of a blocked person.
    devices: HashMap<String, Bundle>,
    /// Every device the server lists now, blocked or not.
    listed: HashSet<String>,
    /// Those devices' bundles, for security codes and own devices.
    directory: HashMap<String, Bundle>,
    blocked: HashSet<u64>,
}

#[derive(Default)]
pub(crate) struct Change {
    /// Slots to write before the new pins are relied on.
    pub writes: Vec<(String, Value)>,
    /// Other people whose devices changed since they were first pinned.
    pub changed: Vec<u64>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Verdict {
    Approved,
    /// A member's device is not in the server's list yet.
    Waiting,
    Refused,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Seat {
    device: String,
    user: u64,
    signing_key: String,
}

fn same(a: &Bundle, b: &Bundle) -> bool {
    a.device_id == b.device_id
        && a.x25519 == b.x25519
        && a.mlkem == b.mlkem
        && a.ed25519 == b.ed25519
}

/// The code two people compare: 12 groups of five digits over one person's
/// devices, identical to the 1.0.0 derivation.
pub(crate) fn security_code(bundles: &[&Bundle]) -> Option<String> {
    let mut sorted = bundles.to_vec();
    sorted.sort_by(|a, b| a.device_id.cmp(&b.device_id));
    let mut input = Vec::new();
    for bundle in sorted {
        for key in bundle.keys()? {
            input.extend(key);
        }
    }
    let hash = digest::digest(&digest::SHA384, &input);
    let bytes = hash.as_ref();
    let groups: Vec<String> = (0..12)
        .map(|g| {
            let n = (g * 20..g * 20 + 20).fold(0u32, |n, bit| {
                n * 2 + u32::from((bytes[bit >> 3] >> (7 - (bit & 7))) & 1)
            });
            format!("{:05}", n % 100_000)
        })
        .collect();
    Some(groups.join(" "))
}

impl Pins {
    pub(crate) fn open(
        profile: &NativeProfile,
        server: &str,
        me: u64,
        own: Bundle,
    ) -> std::io::Result<Self> {
        let prefix = format!("{server}\0");
        let invalid = || std::io::Error::from(std::io::ErrorKind::InvalidData);
        let mut pinned = HashMap::new();
        let mut codes = HashMap::new();
        for (slot, value) in profile.pin_slots(&prefix)? {
            let rest = &slot[prefix.len()..];
            if rest == format!("{me}\0verified") {
                let saved = HashMap::<String, String>::deserialize(value).map_err(|_| invalid())?;
                for (user, code) in saved {
                    codes.insert(user.parse().map_err(|_| invalid())?, code);
                }
            } else if let Ok(user) = rest.parse::<u64>() {
                let bundles = Vec::<Bundle>::deserialize(value).map_err(|_| invalid())?;
                pinned.insert(user, bundles);
            }
        }
        Ok(Self::new(server, me, own, pinned, codes))
    }

    fn new(
        server: &str,
        me: u64,
        own: Bundle,
        pinned: HashMap<u64, Vec<Bundle>>,
        codes: HashMap<u64, String>,
    ) -> Self {
        let devices = HashMap::from([(own.device_id.clone(), own.clone())]);
        Self {
            server: server.to_owned(),
            me,
            listed: devices.keys().cloned().collect(),
            directory: devices.clone(),
            own,
            pinned,
            codes,
            devices,
            blocked: HashSet::new(),
        }
    }

    /// Take the server's device list. A device seen for the first time is
    /// pinned. A known device with different keys blocks its owner, as does
    /// a confirmed security code that no longer matches.
    pub(crate) fn set(&mut self, list: &Value) -> Result<Change, Error> {
        let Some(list) = list.as_array() else {
            return Ok(Change::default());
        };
        let mut directory = HashMap::new();
        for bundle in list {
            let Ok(bundle) = Bundle::deserialize(bundle) else {
                continue;
            };
            if !bundle.valid() || bundle.user_id == 0 {
                continue;
            }
            if directory.insert(bundle.device_id.clone(), bundle).is_some() {
                return Err(Error::Identity);
            }
        }
        directory.insert(self.own.device_id.clone(), self.own.clone());
        self.apply(directory)
    }

    fn apply(&mut self, directory: HashMap<String, Bundle>) -> Result<Change, Error> {
        let of = |user: u64| -> Vec<&Bundle> {
            directory.values().filter(|b| b.user_id == user).collect()
        };
        let mut verified = HashSet::new();
        let mut blocked = HashSet::new();
        for (&user, code) in &self.codes {
            let bundles = of(user);
            if bundles.is_empty() {
                continue;
            }
            if security_code(&bundles).as_ref() == Some(code) {
                verified.insert(user);
            } else {
                blocked.insert(user);
            }
        }
        let mut change = Change::default();
        let users: HashSet<u64> = directory.values().map(|b| b.user_id).collect();
        for user in users {
            if blocked.contains(&user) {
                continue;
            }
            let pins = self.pinned.entry(user).or_default();
            let first = pins.is_empty();
            let (mut added, mut replaced) = (false, false);
            for bundle in of(user) {
                match pins.iter().find(|p| p.device_id == bundle.device_id) {
                    None => {
                        pins.push(bundle.clone());
                        added = true;
                    }
                    Some(pin) if !same(pin, bundle) => replaced = true,
                    Some(_) => {}
                }
            }
            if added {
                let value = serde_json::to_value(&*pins).map_err(|_| Error::Invalid)?;
                change
                    .writes
                    .push((format!("{}\0{user}", self.server), value));
            }
            if replaced && !verified.contains(&user) {
                blocked.insert(user);
            }
            if !first && (added || replaced) && user != self.me && !verified.contains(&user) {
                change.changed.push(user);
            }
        }
        for &user in &blocked {
            if !self.blocked.contains(&user) && !change.changed.contains(&user) {
                change.changed.push(user);
            }
        }
        change.changed.sort_unstable();
        self.listed = directory.keys().cloned().collect();
        self.directory = directory.clone();
        self.devices = directory
            .into_iter()
            .filter(|(_, b)| !blocked.contains(&b.user_id))
            .collect();
        self.devices
            .insert(self.own.device_id.clone(), self.own.clone());
        self.blocked = blocked;
        Ok(change)
    }

    /// Someone's security code over the devices the server lists for them
    /// now (this person's own too); None when none are listed.
    pub(crate) fn code(&self, user: u64) -> Option<String> {
        let bundles: Vec<&Bundle> = self
            .directory
            .values()
            .filter(|b| b.user_id == user)
            .collect();
        if bundles.is_empty() {
            return None;
        }
        security_code(&bundles)
    }

    /// Whether someone's devices are confirmed, changed since, or neither.
    pub(crate) fn standing(&self, user: u64) -> crate::community::KeyTrust {
        use crate::community::KeyTrust;
        if self.blocked.contains(&user) {
            KeyTrust::Changed
        } else if self.codes.contains_key(&user) {
            KeyTrust::Verified
        } else {
            KeyTrust::Unverified
        }
    }

    /// Record that this person compared `code` with someone and it matched.
    /// Refused when the devices changed meanwhile (the code differs now).
    /// Returns the pin writes to save before relying on it.
    pub(crate) fn confirm(&mut self, user: u64, code: &str) -> Result<Change, Error> {
        if user == self.me || self.code(user).as_deref() != Some(code) {
            return Err(Error::Identity);
        }
        let before = self.codes.clone();
        self.codes.insert(user, code.to_owned());
        let saved: HashMap<String, &String> =
            self.codes.iter().map(|(u, c)| (u.to_string(), c)).collect();
        let value = serde_json::to_value(saved).map_err(|_| Error::Invalid)?;
        let mut change = match self.apply(self.directory.clone()) {
            Ok(change) => change,
            Err(error) => {
                self.codes = before;
                return Err(error);
            }
        };
        change.writes.insert(
            0,
            (format!("{}\0{}\0verified", self.server, self.me), value),
        );
        Ok(change)
    }

    /// This person's devices as the server lists them, oldest first.
    pub(crate) fn own_devices(&self) -> Vec<crate::community::OwnDevice> {
        let mut own: Vec<_> = self
            .directory
            .values()
            .filter(|b| b.user_id == self.me)
            .map(|b| crate::community::OwnDevice {
                device_id: b.device_id.clone(),
                created_at: b.created_at,
                current: b.device_id == self.own.device_id,
            })
            .collect();
        own.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then(a.device_id.cmp(&b.device_id))
        });
        own
    }

    /// Whether this device may form a group with exactly these members.
    pub(crate) fn approves(&self, roster: &Value) -> Verdict {
        judge(&self.listed, &self.devices, &self.own.device_id, roster)
    }

    /// `host:port`, which this computer's keys for the server are kept under.
    pub(crate) fn server(&self) -> &str {
        &self.server
    }

    /// The devices encrypted text may be shared with and accepted from, as of
    /// the last device list.
    pub(crate) fn trust(&self) -> Trust {
        let mut pinned: HashMap<String, Bundle> = (self.pinned.values().flatten())
            .map(|b| (b.device_id.clone(), b.clone()))
            .collect();
        pinned.insert(self.own.device_id.clone(), self.own.clone());
        Trust {
            own: self.own.device_id.clone(),
            listed: self.listed.clone(),
            devices: self.devices.clone(),
            pinned,
        }
    }
}

/// A snapshot of the pins for encrypted text.
#[derive(Clone, Default)]
pub(crate) struct Trust {
    pub(crate) own: String,
    pub(crate) listed: HashSet<String>,
    /// Listed devices of people not blocked: who keys go to and come from.
    pub(crate) devices: HashMap<String, Bundle>,
    /// The first pinned bundle of every device seen here, listed now or
    /// not: what an archived message's signature is checked against.
    pub(crate) pinned: HashMap<String, Bundle>,
}

impl Trust {
    pub(crate) fn approves(&self, roster: &Value) -> Verdict {
        judge(&self.listed, &self.devices, &self.own, roster)
    }
}

fn judge(
    listed: &HashSet<String>,
    devices: &HashMap<String, Bundle>,
    own: &str,
    roster: &Value,
) -> Verdict {
    let Ok(seats) = Vec::<Seat>::deserialize(roster) else {
        return Verdict::Refused;
    };
    if seats.iter().any(|seat| !listed.contains(&seat.device)) {
        return Verdict::Waiting;
    }
    let known = |seat: &Seat| {
        devices
            .get(&seat.device)
            .is_some_and(|b| b.user_id == seat.user && b.ed25519 == seat.signing_key)
    };
    if seats.iter().any(|seat| seat.device == own) && seats.iter().all(known) {
        Verdict::Approved
    } else {
        Verdict::Refused
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use serde_json::json;

    fn device(user: u64, id: u8) -> Bundle {
        let key = Ed25519KeyPair::generate().unwrap();
        let mut bundle = Bundle {
            v: 1,
            user_id: user,
            device_id: B64.encode([id; 16]),
            x25519: B64.encode([id; 32]),
            mlkem: B64.encode([id; 1184]),
            ed25519: B64.encode(key.public_key().as_ref()),
            created_at: 1000,
            sig: String::new(),
        };
        let mut input = b"invid-e2ee-device-v1\n".to_vec();
        let fields = (
            1,
            user,
            &bundle.device_id,
            &bundle.x25519,
            &bundle.mlkem,
            &bundle.ed25519,
            1000,
        );
        serde_json::to_writer(&mut input, &fields).unwrap();
        bundle.sig = B64.encode(key.sign(&input).as_ref());
        bundle
    }
    fn seat(bundle: &Bundle) -> Value {
        json!({"device":bundle.device_id,"user":bundle.user_id,"signingKey":bundle.ed25519,"sender":1})
    }

    #[test]
    fn a_roster_needs_every_key_pinned_and_unchanged() {
        let (me, sam, eve) = (device(1, 1), device(2, 2), device(3, 3));
        let mut pins = Pins::new("host:1", 1, me.clone(), HashMap::new(), HashMap::new());
        let roster = json!([seat(&me), seat(&sam)]);
        // Sam's device is not listed yet: wait, never guess.
        assert_eq!(pins.approves(&roster), Verdict::Waiting);
        let change = pins.set(&json!([me, sam])).unwrap();
        assert!(change.changed.is_empty());
        assert_eq!(change.writes.len(), 2);
        assert_eq!(pins.approves(&roster), Verdict::Approved);
        // A roster without this device, or naming another key or owner, is refused.
        assert_eq!(pins.approves(&json!([seat(&sam)])), Verdict::Refused);
        let mut forged = seat(&sam);
        forged["signingKey"] = json!(eve.ed25519);
        assert_eq!(pins.approves(&json!([seat(&me), forged])), Verdict::Refused);
        let mut moved = seat(&sam);
        moved["user"] = json!(3);
        assert_eq!(pins.approves(&json!([seat(&me), moved])), Verdict::Refused);
        assert_eq!(pins.approves(&json!("roster")), Verdict::Refused);

        // The server swaps the keys of Sam's pinned device: Sam is blocked.
        let mut swapped = device(2, 2);
        swapped.device_id = sam.device_id.clone();
        let swapped = resign(swapped);
        let change = pins.set(&json!([me, swapped])).unwrap();
        assert_eq!(change.changed, [2]);
        assert!(change.writes.is_empty());
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&swapped)])),
            Verdict::Refused
        );
        assert_eq!(pins.approves(&roster), Verdict::Refused);
        // The original keys are trusted again once the server lists them.
        pins.set(&json!([me, sam])).unwrap();
        assert_eq!(pins.approves(&roster), Verdict::Approved);

        // A further device for a pinned person is pinned and reported.
        let second = device(2, 4);
        let change = pins.set(&json!([me, sam, second])).unwrap();
        assert_eq!(change.changed, [2]);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&second)])),
            Verdict::Approved
        );

        // Unsigned, altered and duplicate bundles never enter the list.
        let mut altered = eve.clone();
        altered.user_id = 2;
        pins.set(&json!([me, altered, {"deviceId":"x"}])).unwrap();
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&eve)])),
            Verdict::Waiting
        );
        assert!(pins.set(&json!([eve, eve])).is_err());
    }

    fn resign(bundle: Bundle) -> Bundle {
        let mut fresh = device(bundle.user_id, 9);
        fresh.device_id = bundle.device_id;
        // Signed again over the reused device ID.
        let key = Ed25519KeyPair::generate().unwrap();
        fresh.ed25519 = B64.encode(key.public_key().as_ref());
        let mut input = b"invid-e2ee-device-v1\n".to_vec();
        let fields = (
            1,
            fresh.user_id,
            &fresh.device_id,
            &fresh.x25519,
            &fresh.mlkem,
            &fresh.ed25519,
            1000,
        );
        serde_json::to_writer(&mut input, &fields).unwrap();
        fresh.sig = B64.encode(key.sign(&input).as_ref());
        fresh
    }

    #[test]
    fn a_confirmed_security_code_blocks_a_changed_device_set() {
        let (me, sam) = (device(1, 1), device(2, 2));
        let code = security_code(&[&sam]).unwrap();
        assert_eq!(code.len(), 12 * 5 + 11);
        // 1.0.0 reference value for all-zero keys.
        let zero = Bundle {
            ed25519: B64.encode([0; 32]),
            x25519: B64.encode([0; 32]),
            mlkem: B64.encode([0; 1184]),
            ..sam.clone()
        };
        assert_eq!(security_code(&[&zero]).unwrap(), REFERENCE);
        let codes = HashMap::from([(2, code)]);
        let mut pins = Pins::new("host:1", 1, me.clone(), HashMap::new(), codes);
        pins.set(&json!([me, sam])).unwrap();
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&sam)])),
            Verdict::Approved
        );
        let second = device(2, 4);
        let change = pins.set(&json!([me, sam, second])).unwrap();
        assert_eq!(change.changed, [2]);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&sam)])),
            Verdict::Refused
        );
    }
    #[test]
    fn confirming_a_code_unblocks_only_while_it_still_matches() {
        use crate::community::KeyTrust;
        let (me, sam) = (device(1, 1), device(2, 2));
        let mut pins = Pins::new("host:1", 1, me.clone(), HashMap::new(), HashMap::new());
        pins.set(&json!([me, sam])).unwrap();
        assert_eq!(pins.standing(2), KeyTrust::Unverified);
        assert_eq!(pins.code(3), None);
        let mut own = me.clone();
        own.created_at = 1000;
        let mine = pins.own_devices();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].current);
        // Sam's device is swapped: blocked until a new code is compared.
        let mut swapped = device(2, 2);
        swapped.device_id = sam.device_id.clone();
        let swapped = resign(swapped);
        pins.set(&json!([me, swapped])).unwrap();
        assert_eq!(pins.standing(2), KeyTrust::Changed);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&swapped)])),
            Verdict::Refused
        );
        let old = security_code(&[&sam]).unwrap();
        assert!(pins.confirm(2, &old).is_err());
        assert!(pins.confirm(1, &pins.code(1).unwrap()).is_err());
        let code = pins.code(2).unwrap();
        let change = pins.confirm(2, &code).unwrap();
        assert_eq!(change.writes[0].0, "host:1\x001\x00verified");
        assert_eq!(change.writes[0].1, json!({"2": code}));
        assert_eq!(pins.standing(2), KeyTrust::Verified);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&swapped)])),
            Verdict::Approved
        );
        // A further device later breaks the confirmed code again.
        pins.set(&json!([me, swapped, device(2, 5)])).unwrap();
        assert_eq!(pins.standing(2), KeyTrust::Changed);
        drop(own);
    }

    const REFERENCE: &str =
        "71675 86984 80867 18250 46748 08381 15472 44222 28013 14738 56851 78077";
}
