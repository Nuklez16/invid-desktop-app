//! Device pins: trust on first use, as the 1.0.0 client kept them. A roster
//! is approved only when every member's signing key is one pinned here.
use crate::{device::Bundle, migration::NativeProfile, session::Error, text::webhook};
use aws_lc_rs::digest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Where a server's webhook device is pinned, with that server's id: another
/// server at the same address has a device of its own.
const WEBHOOK_SLOT: &str = "webhook\0";

pub(crate) struct Pins {
    /// `host:port`, the key 1.0.0 stored pins under.
    server: String,
    me: u64,
    own: Bundle,
    pinned: HashMap<u64, Vec<Bundle>>,
    /// Security codes this person confirmed, by user.
    codes: HashMap<u64, String>,
    /// Devices a roster may name: those listed now, and this one.
    devices: HashMap<String, Bundle>,
    /// Every device the server lists now.
    listed: HashSet<String>,
    /// Those devices' bundles, for security codes and own devices.
    directory: HashMap<String, Bundle>,
    /// The webhook device as first seen here, by the server's id.
    webhooks: HashMap<String, Bundle>,
    /// This is a bot's session. It acts on what people sign with nobody
    /// watching, so it keeps when each device came, and never takes other
    /// keys for one it knows.
    bot: bool,
    seen: HashMap<String, Seen>,
    /// Devices whose changed keys were refused, each told once.
    refused: HashSet<String>,
}

/// When a bot first saw a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    /// In ms since the epoch, by this computer's clock.
    pub(crate) at: u64,
    /// Its person had another device here by then.
    pub(crate) added: bool,
}

/// The server's webhook device, as it stands against the one pinned here.
#[derive(Clone, Default)]
pub(crate) struct WebhookPin {
    /// The one pinned, which every webhook message is checked against.
    pub(crate) device: Option<Bundle>,
    /// The one the server presents, by its number, pinned here or not:
    /// others may have pinned it, and give it keys.
    pub(crate) shown: Option<String>,
    /// The server presents the one pinned now, so it may be given keys.
    pub(crate) current: bool,
    /// The server presents another. It is never made for a second time, so
    /// nothing takes the pinned one's place.
    pub(crate) changed: bool,
}

#[derive(Default)]
pub(crate) struct Change {
    /// Slots to write before the new pins are relied on.
    pub writes: Vec<(String, Value)>,
    /// Other people whose devices changed since they were first pinned.
    pub changed: Vec<u64>,
    /// Devices, with their person, whose other keys a bot now refuses.
    pub refused: Vec<(u64, String)>,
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
        let mut webhooks = HashMap::new();
        let mut seen = HashMap::new();
        for (slot, value) in profile.pin_slots(&prefix)? {
            let rest = &slot[prefix.len()..];
            if rest == format!("{me}\0verified") {
                let saved = HashMap::<String, String>::deserialize(value).map_err(|_| invalid())?;
                for (user, code) in saved {
                    codes.insert(user.parse().map_err(|_| invalid())?, code);
                }
            } else if rest == format!("{me}\0seen") {
                seen = HashMap::deserialize(value).map_err(|_| invalid())?;
            } else if let Some(id) = rest.strip_prefix(WEBHOOK_SLOT) {
                let bundle = Bundle::deserialize(value).map_err(|_| invalid())?;
                webhooks.insert(id.to_owned(), bundle);
            } else if let Ok(user) = rest.parse::<u64>() {
                let bundles = Vec::<Bundle>::deserialize(value).map_err(|_| invalid())?;
                pinned.insert(user, bundles);
            }
        }
        Ok(Self {
            webhooks,
            seen,
            ..Self::new(server, me, own, pinned, codes)
        })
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
            webhooks: HashMap::new(),
            bot: crate::bot::is_id(me),
            seen: HashMap::new(),
            refused: HashSet::new(),
        }
    }

    /// Take the server's device list. A device seen for the first time is
    /// pinned, and a known device with different keys is pinned again with
    /// them; either is reported as a change of that person's keys. A bot
    /// refuses the second: the device then counts as not listed.
    pub(crate) fn set(&mut self, list: &Value) -> Result<Change, Error> {
        let Some(list) = list.as_array() else {
            return Ok(Change::default());
        };
        let mut directory = HashMap::new();
        for bundle in list {
            let Ok(bundle) = Bundle::deserialize(bundle) else {
                continue;
            };
            // The server's own devices are nobody's, and never listed.
            if !bundle.valid() || matches!(bundle.user_id, 0 | webhook::USER) {
                continue;
            }
            if directory.insert(bundle.device_id.clone(), bundle).is_some() {
                return Err(Error::Identity);
            }
        }
        directory.insert(self.own.device_id.clone(), self.own.clone());
        self.apply(directory)
    }

    fn apply(&mut self, mut directory: HashMap<String, Bundle>) -> Result<Change, Error> {
        let mut change = Change::default();
        if self.bot {
            let known: HashMap<&str, &Bundle> = (self.pinned.values().flatten())
                .map(|p| (p.device_id.as_str(), p))
                .collect();
            directory.retain(|id, bundle| {
                // An honest server never lets a device's keys or owner change.
                let kept = (known.get(id.as_str()))
                    .is_none_or(|pin| pin.user_id == bundle.user_id && same(pin, bundle));
                if !kept && self.refused.insert(id.clone()) {
                    change.refused.push((bundle.user_id, id.clone()));
                }
                kept
            });
            // Its own is never the server's to say.
            directory.insert(self.own.device_id.clone(), self.own.clone());
        }
        let now = crate::text::now_ms();
        let of = |user: u64| -> Vec<&Bundle> {
            directory.values().filter(|b| b.user_id == user).collect()
        };
        let mut noted = false;
        let users: HashSet<u64> = directory.values().map(|b| b.user_id).collect();
        for user in users {
            let pins = self.pinned.entry(user).or_default();
            let first = pins.is_empty();
            let mut moved = false;
            for bundle in of(user) {
                match pins.iter_mut().find(|p| p.device_id == bundle.device_id) {
                    None => {
                        pins.push(bundle.clone());
                        moved = true;
                        if self.bot {
                            let at = Seen {
                                at: now,
                                added: !first,
                            };
                            self.seen.insert(bundle.device_id.clone(), at);
                            noted = true;
                        }
                    }
                    // New keys for a known device are trusted as they come:
                    // people aren't asked to compare security codes.
                    Some(pin) if !same(pin, bundle) => {
                        *pin = bundle.clone();
                        moved = true;
                    }
                    Some(_) => {}
                }
            }
            if moved {
                let value = serde_json::to_value(&*pins).map_err(|_| Error::Invalid)?;
                change
                    .writes
                    .push((format!("{}\0{user}", self.server), value));
            }
            if !first && moved && user != self.me {
                change.changed.push(user);
            }
        }
        if noted {
            let value = serde_json::to_value(&self.seen).map_err(|_| Error::Invalid)?;
            let slot = format!("{}\0{}\0seen", self.server, self.me);
            change.writes.push((slot, value));
        }
        change.changed.sort_unstable();
        self.listed = directory.keys().cloned().collect();
        self.directory = directory.clone();
        self.devices = directory;
        self.devices
            .insert(self.own.device_id.clone(), self.own.clone());
        Ok(change)
    }

    /// Take the webhook device that `server_id` presents, null for none yet.
    /// The first is pinned, with the write to save before relying on it; a
    /// different one later is refused and reported.
    pub(crate) fn webhook(
        &mut self,
        server_id: &str,
        device: &Value,
    ) -> (WebhookPin, Vec<(String, Value)>) {
        let shown = Bundle::deserialize(device)
            .ok()
            .filter(|b| b.valid() && b.user_id == webhook::USER);
        let mut writes = Vec::new();
        if !self.webhooks.contains_key(server_id)
            && let Some(first) = shown.as_ref().filter(|b| !self.anyones(b))
            && let Ok(value) = serde_json::to_value(first)
        {
            let slot = format!("{}\0{WEBHOOK_SLOT}{server_id}", self.server);
            writes.push((slot, value));
            self.webhooks.insert(server_id.to_owned(), first.clone());
        }
        let pinned = self.webhooks.get(server_id);
        let current = pinned.zip(shown.as_ref()).is_some_and(|(a, b)| same(a, b));
        let pin = WebhookPin {
            device: pinned.cloned(),
            shown: shown.map(|b| b.device_id),
            current,
            changed: pinned.is_some() && !device.is_null() && !current,
        };
        (pin, writes)
    }

    /// Whether `bundle` has the number or the key of a person's device.
    fn anyones(&self, bundle: &Bundle) -> bool {
        (self.directory.values())
            .chain(self.pinned.values().flatten())
            .any(|b| b.device_id == bundle.device_id || b.ed25519 == bundle.ed25519)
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
        if self.codes.contains_key(&user) {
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
    /// A listed device's pinned bundle: who keys go to and come from.
    pub(crate) fn device(&self, id: &str) -> Option<&Bundle> {
        self.devices.get(id)
    }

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
            seen: self.seen.clone(),
        }
    }
}

/// A snapshot of the pins for encrypted text.
#[derive(Clone, Default)]
pub(crate) struct Trust {
    pub(crate) own: String,
    pub(crate) listed: HashSet<String>,
    /// Listed devices: who keys go to and come from.
    pub(crate) devices: HashMap<String, Bundle>,
    /// The last pinned bundle of every device seen here, listed now or
    /// not: what an archived message's signature is checked against.
    pub(crate) pinned: HashMap<String, Bundle>,
    /// When a bot first saw each device. Empty in a person's app.
    pub(crate) seen: HashMap<String, Seen>,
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

        // The server swaps the keys of Sam's pinned device: the new keys are
        // trusted, pinned and reported, and the old ones no longer are.
        let mut swapped = device(2, 2);
        swapped.device_id = sam.device_id.clone();
        let swapped = resign(swapped);
        let change = pins.set(&json!([me, swapped])).unwrap();
        assert_eq!(change.changed, [2]);
        assert_eq!(change.writes.len(), 1);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&swapped)])),
            Verdict::Approved
        );
        assert_eq!(pins.approves(&roster), Verdict::Refused);
        assert_eq!(pins.trust().pinned[&sam.device_id].ed25519, swapped.ed25519);
        // Listing the original keys again pins them again.
        let change = pins.set(&json!([me, sam])).unwrap();
        assert_eq!(change.changed, [2]);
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

    #[test]
    fn a_bot_refuses_other_keys_and_keeps_when_a_device_came() {
        const BOT: u64 = 1 << 52;
        let (me, sam, eve) = (device(BOT, 1), device(2, 2), device(3, 3));
        let mut pins = Pins::new("host:1", BOT, me.clone(), HashMap::new(), HashMap::new());
        let change = pins.set(&json!([me, sam])).unwrap();
        assert_eq!(change.refused, []);
        let slot = format!("host:1\0{BOT}\0seen");
        assert!(change.writes.iter().any(|(s, _)| *s == slot));
        let first = pins.trust().seen[&sam.device_id];
        assert!(!first.added && first.at.abs_diff(crate::text::now_ms()) < 60_000);

        // Other keys for Sam's device, or the same device as Eve's.
        let mut swapped = device(2, 2);
        swapped.device_id = sam.device_id.clone();
        let mut taken = device(3, 2);
        taken.device_id = sam.device_id.clone();
        for other in [resign(swapped), resign(taken)] {
            let user = other.user_id;
            pins.refused.clear();
            let change = pins.set(&json!([me, other])).unwrap();
            assert_eq!(change.refused, [(user, sam.device_id.clone())]);
            assert!(change.changed.is_empty() && change.writes.is_empty());
            let trust = pins.trust();
            // What Sam signed before is still Sam's; nothing new is taken.
            assert_eq!(trust.pinned[&sam.device_id].ed25519, sam.ed25519);
            assert!(!trust.devices.contains_key(&sam.device_id));
            assert_ne!(
                pins.approves(&json!([seat(&me), seat(&other)])),
                Verdict::Approved
            );
            // Told once.
            let again = pins.set(&json!([me, other])).unwrap();
            assert_eq!(again.refused, []);
        }
        // The right keys again, and a second device.
        let second = device(2, 4);
        let change = pins.set(&json!([me, sam, second, eve])).unwrap();
        assert_eq!(change.changed, [2]);
        let trust = pins.trust();
        assert!(trust.devices.contains_key(&sam.device_id));
        assert_eq!(trust.seen[&sam.device_id], first);
        assert!(trust.seen[&second.device_id].added);
        assert!(!trust.seen[&eve.device_id].added);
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
    fn a_confirmed_security_code_no_longer_blocks_a_changed_device_set() {
        use crate::community::KeyTrust;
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
        // A code confirmed before codes were hidden.
        let codes = HashMap::from([(2, code)]);
        let mut pins = Pins::new("host:1", 1, me.clone(), HashMap::new(), codes);
        pins.set(&json!([me, sam])).unwrap();
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&sam)])),
            Verdict::Approved
        );
        // Sam adds a device: the code no longer matches, and both devices
        // are still trusted.
        let second = device(2, 4);
        let change = pins.set(&json!([me, sam, second])).unwrap();
        assert_eq!(change.changed, [2]);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&sam), seat(&second)])),
            Verdict::Approved
        );
        assert_ne!(pins.standing(2), KeyTrust::Changed);
    }

    #[test]
    fn a_swapped_device_is_never_reported_as_untrusted() {
        use crate::community::KeyTrust;
        let (me, sam) = (device(1, 1), device(2, 2));
        let mut pins = Pins::new("host:1", 1, me.clone(), HashMap::new(), HashMap::new());
        pins.set(&json!([me, sam])).unwrap();
        assert_eq!(pins.standing(2), KeyTrust::Unverified);
        assert_eq!(pins.code(3), None);
        let mine = pins.own_devices();
        assert_eq!(mine.len(), 1);
        assert!(mine[0].current);
        let mut swapped = device(2, 2);
        swapped.device_id = sam.device_id.clone();
        let swapped = resign(swapped);
        pins.set(&json!([me, swapped])).unwrap();
        assert_eq!(pins.standing(2), KeyTrust::Unverified);
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&swapped)])),
            Verdict::Approved
        );
        // Confirming still records a code that matches, and nothing else.
        let old = security_code(&[&sam]).unwrap();
        assert!(pins.confirm(2, &old).is_err());
        assert!(pins.confirm(1, &pins.code(1).unwrap()).is_err());
        let code = pins.code(2).unwrap();
        let change = pins.confirm(2, &code).unwrap();
        assert_eq!(change.writes[0].0, "host:1\x001\x00verified");
        assert_eq!(change.writes[0].1, json!({"2": code}));
        assert_eq!(pins.standing(2), KeyTrust::Verified);
    }

    #[test]
    fn the_first_webhook_device_is_pinned_and_no_other_takes_its_place() {
        const USER: u64 = webhook::USER;
        let (me, sam) = (device(1, 1), device(2, 2));
        let new = |saved: HashMap<String, Bundle>| Pins {
            webhooks: saved,
            ..Pins::new("host:1", 1, me.clone(), HashMap::new(), HashMap::new())
        };
        let mut pins = new(HashMap::new());
        pins.set(&json!([me, sam])).unwrap();
        // Before the first webhook there is none.
        let (pin, writes) = pins.webhook("s", &Value::Null);
        assert!(pin.device.is_none() && !pin.current && !pin.changed && writes.is_empty());
        // Nobody else's device, the history device's or a person's twin.
        let twin = |mut b: Bundle| {
            b.device_id = sam.device_id.clone();
            resign(b)
        };
        let mut unsigned = device(USER, 7);
        unsigned.created_at += 1;
        for wrong in [device(3, 7), device(0, 7), twin(device(USER, 7)), unsigned] {
            let (pin, writes) = pins.webhook("s", &json!(wrong));
            assert!(pin.device.is_none() && !pin.current && writes.is_empty());
        }

        let hook = device(USER, 8);
        let (pin, writes) = pins.webhook("s", &json!(hook));
        assert!(pin.current && !pin.changed);
        assert_eq!(writes[0].0, "host:1\0webhook\0s");
        let saved = Bundle::deserialize(&writes[0].1).unwrap();
        // After a restart, from what was saved.
        let mut pins = new(HashMap::from([("s".to_owned(), saved)]));
        let (pin, writes) = pins.webhook("s", &json!(hook));
        assert!(pin.current && !pin.changed && writes.is_empty());
        // Another device, also one that only took over its number.
        let mut posing = device(USER, 9);
        posing.device_id = hook.device_id.clone();
        for other in [device(USER, 9), resign(posing), device(5, 9)] {
            let (pin, writes) = pins.webhook("s", &json!(other));
            assert!(pin.changed && !pin.current && writes.is_empty());
            assert_eq!(pin.device.unwrap().ed25519, hook.ed25519);
        }
        // The one pinned is still good; none at all is no change.
        assert!(pins.webhook("s", &json!(hook)).0.current);
        assert!(!pins.webhook("s", &Value::Null).0.changed);
        // Another server at this address, which the person had to trust anew.
        assert!(pins.webhook("t", &json!(device(USER, 9))).0.current);

        // It is never one of the devices keys, pokes and whispers go to.
        pins.set(&json!([me, sam, hook])).unwrap();
        assert!(pins.device(&hook.device_id).is_none());
        let trust = pins.trust();
        assert!(!trust.pinned.contains_key(&hook.device_id));
        assert_eq!(
            pins.approves(&json!([seat(&me), seat(&hook)])),
            Verdict::Waiting
        );
    }

    const REFERENCE: &str =
        "71675 86984 80867 18250 46748 08381 15472 44222 28013 14738 56851 78077";
}
