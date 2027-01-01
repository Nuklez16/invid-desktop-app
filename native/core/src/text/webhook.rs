//! Messages a webhook posted (the voice server's docs/e2ee.md, "Webhook
//! messages") and the server's webhook device, which seals them.
//!
//! What a program outside posts reaches the server in plain text, so the
//! server seals it with the channel's own text key, and signs it with a
//! device of its own. That device is given the text keys of the channels
//! the server lists as having a webhook. The app can't know that they do, so
//! a server can list any channel and read it, at the price of a notice in
//! its header and a line in the Server log. What the app sees to itself: the
//! device never gets a thread's, voice group's, whisper's or poke's key, or
//! one more than a day old, or one without a lasting note of it; it is never
//! in the device list and never signs a commit that is taken. [`Webhooks`]
//! is the one place that says when it gets one; [`open`] the one that reads
//! what it sealed.
use super::{
    AuthorKind, Content, Message, PictureSlot, ROTATE_MS, Secret, Shared, State, blocking, embed,
    files::{self, File},
    now_ms,
};
use crate::{
    device::Bundle,
    e2ee::{self, Invalid, Sealed},
    pins::WebhookPin,
    sidebar::Row,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

/// The server feature, and the capability this app declares for it: it wraps
/// text keys for the webhook device, so the server asks it for them first.
pub(crate) const FEATURE: &str = "webhook";
/// The `userId` in the webhook device's bundle, which is nobody's.
pub(crate) const USER: u64 = (1 << 53) - 1;
/// Webhooks are numbered from here up to [`USER`].
const FIRST: u64 = 1 << 52;
/// The version of a webhook message's `sealed` and plaintext.
const VERSION: u64 = 3;
/// The most ciphertext in one, tag included.
const SEALED_MAX: usize = 12_288;
/// How long the app that made a webhook waits to hear of it.
const TOLD: Duration = Duration::from_secs(10);

/// The most threads remembered that aren't numbered as such, and the longest
/// id of a thread or a channel here.
const THREADS: usize = 1000;
const ID_MAX: usize = 128;

/// What is kept about webhooks lies here, after an account's slot and beside
/// its epochs: `given\0channel` with the epoch or nothing, `listed\0channel` with "1" or
/// nothing, and `thread\0id`.
pub(super) const KEPT: &str = "webhook\0";

/// What was kept about webhooks for an account on a server.
#[derive(Debug, Default)]
pub(crate) struct Kept {
    given: HashMap<String, u64>,
    /// Channels with a note of a given key that can't be read.
    unread: HashSet<String>,
    listed: HashSet<String>,
    threads: HashSet<String>,
}

impl<'a> FromIterator<(&'a str, &'a str)> for Kept {
    fn from_iter<T: IntoIterator<Item = (&'a str, &'a str)>>(slots: T) -> Self {
        let mut kept = Self::default();
        for (slot, value) in slots {
            match slot.split_once('\0') {
                // Nothing: taken back, as it was never sent or used.
                Some(("given", id)) if value.is_empty() => {
                    kept.given.remove(id);
                }
                Some(("given", id)) => {
                    match value.parse() {
                        Ok(epoch) => drop(kept.given.insert(id.to_owned(), epoch)),
                        Err(_) => drop(kept.unread.insert(id.to_owned())),
                    };
                }
                Some(("listed", id)) if !value.is_empty() => {
                    kept.listed.insert(id.to_owned());
                }
                Some(("thread", id)) if kept.threads.len() < THREADS => {
                    kept.threads.insert(id.to_owned());
                }
                _ => {}
            }
        }
        kept
    }
}

/// The server's webhook device and the channels it is for.
#[derive(Default)]
pub(super) struct Webhooks {
    pin: WebhookPin,
    /// Listed as having a webhook, among those this person can view.
    channels: HashSet<String>,
    /// The text and voice channels of the server's channel list, once it was
    /// read and found whole. Only one of these can have a webhook here.
    rooms: HashSet<String>,
    /// The `webhooks` event came on this connection.
    told: bool,
    /// Those of `rooms` with a webhook when last looked, kept so that the
    /// next connection knows which are new.
    listed: HashSet<String>,
    /// New ones, for the Server log.
    new: Vec<String>,
    /// Threads met so far, now or before. They have keys of their own, which
    /// the device never gets, whatever the server lists.
    threads: HashSet<String>,
    /// The newest epoch of each channel the device was given, by this app or
    /// by another whose commit says so.
    given: HashMap<String, u64>,
    /// Channels whose `given` was noted for a key that is on its way, and what
    /// it was before, to go back to should that key never be used.
    sending: HashMap<String, Option<u64>>,
    /// To be kept: slots after [`KEPT`], and their values.
    unsaved: Vec<(String, String)>,
    /// The device is also a person's or the history device: used for nothing.
    shared: bool,
    /// This computer can't keep anything.
    #[cfg(test)]
    unkept: bool,
}

/// The server numbers its threads `th_…` and its channels `ch_…`: `random_id`
/// in the voice server's native/control/src/messages.rs and structure.rs.
fn is_thread(id: &str) -> bool {
    id.starts_with("th_")
}

fn twin(a: &Bundle, b: &Bundle) -> bool {
    a.device_id == b.device_id || a.ed25519 == b.ed25519
}

impl Webhooks {
    /// `secrets` are the text keys this computer has kept.
    pub(super) fn new(kept: Kept, secrets: &HashMap<(String, u64), Secret>) -> Self {
        let mut given = kept.given;
        // Some key was given: the newest there was, for all that is known.
        for id in kept.unread {
            let epochs = secrets.keys().filter(|(c, _)| *c == id);
            let newest = epochs.map(|(_, e)| *e).max().unwrap_or(1);
            given.insert(id, newest);
        }
        Self {
            given,
            listed: kept.listed,
            threads: kept.threads,
            ..Default::default()
        }
    }

    /// The device messages are checked against: the one pinned here.
    fn signer(&self) -> Option<&Bundle> {
        self.pin.device.as_ref().filter(|_| !self.shared)
    }

    /// A thread, or an id that may be of one: too long to have been
    /// remembered, or not numbered as a channel when there was no room for
    /// more.
    fn is_thread(&self, id: &str) -> bool {
        is_thread(id)
            || self.threads.contains(id)
            || id.len() > ID_MAX
            || (self.threads.len() >= THREADS && !id.starts_with("ch_"))
    }

    /// Whether the server says `channel` has a webhook.
    pub(super) fn posts_in(&self, channel: &str) -> bool {
        self.channels.contains(channel) && self.rooms.contains(channel) && !self.is_thread(channel)
    }

    /// The device, where it may be given `channel`'s text key now.
    fn recipient(&self, channel: &str) -> Option<&Bundle> {
        (self.signer()).filter(|_| self.pin.current && self.posts_in(channel))
    }

    /// Whether `device` is the webhook device, by its number or its key.
    pub(super) fn is(&self, device: &Bundle) -> bool {
        (self.pin.device.as_ref()).is_some_and(|own| twin(own, device))
    }

    pub(super) fn is_id(&self, device: &str) -> bool {
        (self.pin.device.as_ref()).is_some_and(|own| own.device_id == device)
    }

    pub(super) fn changed(&self) -> bool {
        self.pin.changed
    }

    /// Notes which channels have a webhook now, and which of them are new.
    /// A connection knows nothing of it until it is told.
    fn settle(&mut self) {
        if !self.told {
            return;
        }
        let now: HashSet<String> = (self.channels.iter())
            .filter(|id| self.posts_in(id))
            .cloned()
            .collect();
        let mut new: Vec<String> = now.difference(&self.listed).cloned().collect();
        new.sort();
        for id in &new {
            self.unsaved.push((format!("listed\0{id}"), "1".into()));
        }
        for id in self.listed.difference(&now) {
            self.unsaved.push((format!("listed\0{id}"), String::new()));
        }
        self.new.append(&mut new);
        self.listed = now;
    }

    /// A thread was met. One the server numbers as such needs no note.
    pub(super) fn thread(&mut self, id: &str) {
        if !self.is_thread(id) && self.threads.len() < THREADS && self.threads.insert(id.into()) {
            self.unsaved.push((format!("thread\0{id}"), String::new()));
            self.settle();
        }
    }

    /// The thread `message` started, if it did.
    pub(super) fn learn(&mut self, message: &Value) {
        if let Some(id) = message["thread"]["id"].as_str() {
            self.thread(id);
        }
    }

    /// This device is about to send a new key to the device, which counts as
    /// given from now on, until [`Self::sent`] says otherwise.
    pub(super) fn sending(&mut self, channel: &str, epoch: u64) {
        let before = self.given.get(channel).copied();
        let on_its_way = self.sending.remove(channel);
        self.give(channel, epoch);
        let before = on_its_way.unwrap_or(before);
        self.sending.insert(channel.to_owned(), before);
    }

    /// What came of it. A key that isn't the channel's was given for nothing,
    /// so the note goes, unless another member's says the same.
    pub(super) fn sent(&mut self, channel: &str, epoch: u64, used: bool) {
        let Some(before) = self.sending.remove(channel) else {
            return;
        };
        if used || self.given.get(channel) != Some(&epoch) {
            return;
        }
        let value = before.map_or_else(String::new, |e| e.to_string());
        match before {
            Some(before) => self.given.insert(channel.to_owned(), before),
            None => self.given.remove(channel),
        };
        self.unsaved.push((format!("given\0{channel}"), value));
    }

    /// The device was, or is about to be, given this key.
    /// Says whether that is news.
    pub(super) fn give(&mut self, channel: &str, epoch: u64) -> bool {
        self.sending.remove(channel);
        let newest = self.given.entry(channel.to_owned()).or_default();
        let news = epoch > *newest;
        if news {
            *newest = epoch;
            self.unsaved
                .push((format!("given\0{channel}"), epoch.to_string()));
        }
        news
    }

    /// Looks for the device in the signed list of a commit's receivers: the
    /// one the server presents, also if it isn't the one pinned here.
    pub(super) fn named(&mut self, channel: &str, epoch: u64, pairs: &[(String, String)]) -> bool {
        let shown = self.pin.shown.as_deref();
        (pairs.iter()).any(|(d, _)| self.is_id(d) || Some(d.as_str()) == shown)
            && self.give(channel, epoch)
    }
}

impl State {
    /// Called when the webhook device, the device list or the history device
    /// changes.
    pub(super) fn part_devices(&mut self) {
        let shared = (self.webhooks.pin.device.as_ref()).is_some_and(|own| {
            (self.trust.devices.values())
                .chain(self.trust.pinned.values())
                .chain(&self.history)
                .any(|b| twin(own, b))
        });
        self.webhooks.shared = shared;
    }

    /// The webhook device, for a new text key of `channel`.
    pub(super) fn webhook_recipient(&self, channel: &str) -> Option<Bundle> {
        self.webhooks.recipient(channel).cloned()
    }

    /// The newest text key of `channel` known here, 0 for none: the server's
    /// word for it, or one this computer has kept.
    fn newest(&self, channel: &str) -> u64 {
        (self.secrets.keys())
            .filter(|(c, _)| c == channel)
            .map(|(_, e)| *e)
            .chain(self.latest.get(channel).copied())
            .max()
            .unwrap_or(0)
    }

    /// Whether a text key was made within the last day, as whoever made it
    /// or gave it to this device signed. Unknown is no.
    fn recent(&self, channel: &str, epoch: u64) -> bool {
        (self.born.get(&(channel.to_owned(), epoch)))
            .is_some_and(|at| now_ms().saturating_sub(*at) <= ROTATE_MS)
    }

    /// The webhook device, for text key `epoch` of `channel`: the newest one
    /// only, and no older than a day. It has no business with what was said
    /// before the webhook came, so another is refused, whoever asks.
    pub(super) fn webhook_need(&self, channel: &str, epoch: u64) -> Option<Bundle> {
        self.webhook_recipient(channel)
            .filter(|_| self.newest(channel) == epoch && self.recent(channel, epoch))
    }

    /// The server holds the key `channel` is written with now, though it
    /// lists no webhook there.
    pub(super) fn lingers(&self, channel: &str) -> bool {
        !self.webhooks.posts_in(channel)
            && (self.webhooks.given.get(channel)).is_some_and(|e| *e >= self.newest(channel))
    }

    /// Any text key of `channel` is known here: it isn't without one.
    fn has_epoch(&self, channel: &str) -> bool {
        self.newest(channel) > 0
    }
}

/// Whether a message's envelope is a webhook's.
pub(super) fn sealed(message: &Value) -> bool {
    message["sealed"]["v"] == VERSION
}

/// Whether the server says a webhook posted `message`. That alone proves
/// nothing.
pub(super) fn claimed(message: &Value) -> bool {
    message["author"]["kind"] == "webhook"
}

/// A picture the server fetched for a message, stored encrypted under its
/// own key.
#[derive(Deserialize)]
struct Picture {
    id: String,
    key: String,
    iv: String,
    #[serde(rename = "type")]
    mime: String,
    size: u64,
}

impl Picture {
    /// The file it is kept as, if `message` says that the server has one.
    /// What that is and how it opens is told by the signed plaintext alone.
    fn file(&self, message: &Value) -> Option<File> {
        let types = ["image/png", "image/jpeg", "image/gif", "image/webp"];
        let size = usize::try_from(self.size).ok()?;
        let whole = files::valid_id(&self.id)
            && types.contains(&self.mime.as_str())
            && (1..=crate::avatars::FETCHED_BYTES).contains(&size);
        let mut rows = message["pictures"].as_array().into_iter().flatten();
        (whole
            && rows.any(|row| {
                row["id"] == self.id.as_str()
                    && row["kind"] == "image"
                    && row["size"] == self.size + 16
            }))
        .then(|| File::picture(&self.id, &self.key, &self.iv, &self.mime, size))
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

#[derive(Deserialize)]
struct Shown {
    name: Option<String>,
    avatar: Option<String>,
}

#[derive(Deserialize)]
struct Plain {
    v: u64,
    uid: String,
    body: String,
    #[serde(rename = "sentAt")]
    sent_at: u64,
    webhook: Shown,
    embeds: Value,
    pictures: Vec<Picture>,
    sig: String,
}

/// A webhook message that passed every check of its own.
pub(super) struct Opened {
    plain: Plain,
}

/// `value` as compact JSON with the members of every object sorted by name,
/// whatever order the parser keeps.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Array(list) => {
            out.push('[');
            for (n, item) in list.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_by_key(|(name, _)| *name);
            out.push('{');
            for (n, (name, item)) in fields.into_iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                out.push_str(&json!(name).to_string());
                out.push(':');
                canonical(item, out);
            }
            out.push('}');
        }
        plain => out.push_str(&plain.to_string()),
    }
}

fn signed((channel, epoch, author): (&str, u64, u64), m: &Plain) -> Vec<u8> {
    let mut embeds = String::new();
    canonical(&m.embeds, &mut embeds);
    let pictures: Vec<_> = (m.pictures.iter())
        .map(|p| (&p.id, &p.key, &p.iv, &p.mime, p.size))
        .collect();
    let fields = format!(
        "[{VERSION},{},{},{},{embeds},{}]",
        json!(m.body),
        m.sent_at,
        json!([m.webhook.name, m.webhook.avatar]),
        json!(pictures),
    );
    let uid = &m.uid;
    let mut input =
        format!("invid-webhook-sig-v1\0{channel}\0{epoch}\0{author}\0{uid}\0").into_bytes();
    input.extend(e2ee::sha256(fields.as_bytes()));
    input
}

/// Opens a webhook message with the text key of its epoch, checked in full
/// against `device`. What else it takes, the caller knows: that its `uid` is
/// new and, live, that its channel has a webhook.
fn open(
    text_key: &[u8; 32],
    channel: &str,
    message: &Value,
    device: &Bundle,
) -> Result<Opened, Invalid> {
    let author = (message["author"]["id"].as_u64())
        .filter(|id| claimed(message) && (FIRST..USER).contains(id))
        .ok_or(Invalid)?;
    let sealed = Sealed::deserialize(&message["sealed"]).map_err(|_| Invalid)?;
    // Nobody edits one, so one that was edited isn't what was posted.
    if sealed.v != Some(VERSION)
        || sealed.generation.is_some()
        || sealed.mls.is_some()
        || !(1..=USER).contains(&sealed.epoch)
        || sealed.device != device.device_id
        || device.user_id != USER
        || !message["editedAt"].is_null()
    {
        return Err(Invalid);
    }
    let ct = e2ee::unb64(&sealed.ct, None)?;
    if ct.len() > SEALED_MAX {
        return Err(Invalid);
    }
    let aad = json!([
        "invid-webhook-v1",
        channel,
        sealed.epoch,
        author,
        sealed.device
    ]);
    let iv = e2ee::unb64(&sealed.iv, Some(12))?;
    let plain = e2ee::decrypt(text_key, &iv, &ct, aad.to_string().as_bytes())?;
    let plain: Plain = serde_json::from_slice(&plain).map_err(|_| Invalid)?;
    e2ee::unb64(&plain.uid, Some(16))?;
    let input = signed((channel, sealed.epoch, author), &plain);
    if plain.v != VERSION
        || plain.sent_at > USER
        || !plain.embeds.is_array()
        || !e2ee::verify(device, &input, &plain.sig)
    {
        return Err(Invalid);
    }
    Ok(Opened { plain })
}

impl Opened {
    pub(super) fn uid(&self) -> &str {
        &self.plain.uid
    }

    pub(super) fn sent_at(&self) -> u64 {
        self.plain.sent_at
    }

    /// Puts what it says on `line`, whose author the server named in
    /// `message`.
    pub(super) fn show(self, line: &mut Message, message: &Value) {
        let mut plain = self.plain;
        line.content = Content::Text {
            body: std::mem::take(&mut plain.body),
            verified: true,
            attachments: 0,
        };
        // One the server didn't keep has a place without a file.
        let pictures = (plain.pictures.iter())
            .map(|p| PictureSlot {
                name: p.id.clone(),
                id: p.file(message).map(|_| p.id.clone()),
                mime: p.mime.clone(),
                size: None,
            })
            .collect();
        let shown = json!({"name": plain.webhook.name, "avatar": plain.webhook.avatar});
        line.set_webhook(&shown, &plain.embeds, pictures);
    }
}

/// What there is to say of a webhook message now.
pub(super) enum Read {
    Opened(Box<Opened>),
    /// Its key isn't here.
    NoKey(u64),
    Refused,
}

/// Opens a webhook message as far as `state` allows.
pub(super) fn read(state: &State, channel: &str, message: &Value) -> Read {
    let Some(device) = state.webhooks.signer() else {
        return Read::Refused;
    };
    // Settled without the key, so nobody is asked for one that won't help.
    if !claimed(message) || message["sealed"]["device"] != device.device_id.as_str() {
        return Read::Refused;
    }
    let Some(epoch) = message["sealed"]["epoch"].as_u64() else {
        return Read::Refused;
    };
    let Some(secret) = state.secrets.get(&(channel.to_owned(), epoch)) else {
        return Read::NoKey(epoch);
    };
    let key = e2ee::derive_key(secret, "text", channel, epoch);
    match open(&key, channel, message, device) {
        Ok(opened) => Read::Opened(Box::new(opened)),
        Err(Invalid) => Read::Refused,
    }
}

/// Picture `n` of a webhook's message in the open channel, checked as the
/// message was to be shown.
pub(super) fn picture(
    state: &State,
    channel: &str,
    (id, message): (u64, &Value),
    n: usize,
) -> Option<File> {
    let unlisted = (state.open.as_ref()).is_none_or(|o| o.unlisted.contains(&id));
    let Read::Opened(opened) = read(state, channel, message) else {
        return None;
    };
    if unlisted || message["deleted"] == true || state.uids.get(opened.uid()) != Some(&id) {
        return None;
    }
    opened.plain.pictures.get(n)?.file(message)
}

/// How a message the server says a webhook posted is shown until it proves
/// to be one: with that tag, so its name is never taken for a person's.
pub(super) fn claim(line: &mut Message) {
    line.kind = AuthorKind::Webhook;
    line.author = embed::name(&line.author).unwrap_or_else(|| "Webhook".into());
}

impl super::Text {
    /// The server's webhook device, as it stands against the one pinned
    /// here, and the channels with a webhook (the `webhooks` event).
    pub(crate) fn webhooks(&mut self, pin: WebhookPin, channels: &Value) {
        let listed: HashSet<String> = (channels.as_array().into_iter().flatten())
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        let fresh: Vec<String> = {
            let mut state = self.shared.lock();
            let old = std::mem::replace(&mut state.webhooks.channels, listed);
            state.webhooks.pin = pin;
            state.webhooks.told = true;
            state.webhooks.settle();
            state.part_devices();
            self.shared.relisted(&mut state);
            (state.webhooks.channels.iter())
                .filter(|id| !old.contains(*id))
                .cloned()
                .collect()
        };
        self.settled();
        if !fresh.is_empty() {
            // Whoever made the webhook makes the key. This is for when that
            // app can't, so everyone else waits, each a while of their own.
            let shared = self.shared.clone();
            self.spawn(async move {
                let spread = e2ee::random::<2>().map_or(0, u16::from_ne_bytes);
                let wait = 3000 + u64::from(spread) % 5000;
                tokio::time::sleep(Duration::from_millis(wait)).await;
                for channel in fresh {
                    shared.first_key(&channel).await;
                }
            });
        }
    }

    /// An answer about a webhook this person just made, or moved to another
    /// channel. Its request is still the tracker's to settle.
    pub(crate) fn webhook_answered(&mut self, reply: &Value) {
        if reply["ok"] == true
            && let Some(channel) = reply["webhook"]["channelId"].as_str()
        {
            self.webhook_made(channel);
        }
    }

    fn settled(&mut self) {
        self.shared.changed();
        self.shared.publish();
        let shared = self.shared.clone();
        self.spawn(async move {
            shared.keep().await;
        });
    }

    /// The server's channels, from a list that was read and found whole.
    pub(crate) fn rooms(&mut self, rows: &[Row]) {
        {
            let mut state = self.shared.lock();
            let rooms = (rows.iter())
                .filter_map(|row| match row {
                    Row::Text { id, .. } | Row::Voice { id, .. } => Some(id.clone()),
                    Row::Category { .. } => None,
                })
                .collect();
            if state.webhooks.rooms == rooms {
                return;
            }
            state.webhooks.rooms = rooms;
            state.webhooks.settle();
            self.shared.relisted(&mut state);
        }
        self.settled();
    }

    /// Channels listed as having a webhook since this was last asked.
    pub(crate) fn listed(&self) -> Vec<String> {
        std::mem::take(&mut self.shared.lock().webhooks.new)
    }

    /// This person made a webhook in `channel` or moved one there. Where
    /// nobody has written yet there is no text key for the server to seal
    /// posts with, so this device makes the first, once the server has said
    /// that the webhook is there.
    fn webhook_made(&mut self, channel: &str) {
        let (shared, channel) = (self.shared.clone(), channel.to_owned());
        self.spawn(async move {
            let told = |s: &State| s.webhooks.recipient(&channel).is_some();
            if shared.until(TOLD, told).await {
                shared.first_key(&channel).await;
            }
        });
    }
}

impl Shared {
    /// Looks again at the live messages that came before their channel was
    /// listed.
    pub(super) fn relisted(&self, state: &mut State) {
        if let State {
            open: Some(open),
            webhooks,
            ..
        } = &mut *state
            && webhooks.posts_in(&open.channel)
        {
            open.unlisted.clear();
        }
        self.retry_webhooks(state);
    }

    /// Keeps what was noted about webhooks on this computer. False if it
    /// couldn't be, which the next call tries again.
    pub(super) async fn keep(&self) -> bool {
        #[cfg(test)]
        if self.lock().webhooks.unkept {
            return false;
        }
        let Some(profile) = self.profile.clone() else {
            return true;
        };
        let _one = self.keeping.lock().await;
        let unsaved = std::mem::take(&mut self.lock().webhooks.unsaved);
        if unsaved.is_empty() {
            return true;
        }
        let changes = (unsaved.iter())
            .map(|(slot, value)| {
                let slot = format!("{}\0{KEPT}{slot}", self.slot);
                (slot, Zeroizing::new(value.clone()))
            })
            .collect();
        let saved = blocking(move || profile.save_epochs(changes)).await;
        if matches!(saved, Ok(Ok(()))) {
            return true;
        }
        let mut state = self.lock();
        let later = std::mem::replace(&mut state.webhooks.unsaved, unsaved);
        state.webhooks.unsaved.extend(later);
        false
    }

    /// Whether the webhook device may get text key `epoch` of `channel`,
    /// which the server asks for. Where that key is too old to give, this
    /// device makes the next one instead: only writing would otherwise, and
    /// where just webhooks post nobody writes.
    pub(super) async fn webhook_ready(self: &Arc<Self>, channel: &str, epoch: u64) -> bool {
        let asked = |s: &State| {
            s.webhook_recipient(channel).is_some() && epoch > 0 && s.newest(channel) == epoch
        };
        if !asked(&self.lock()) {
            return false;
        }
        // Its age may not be known yet on this connection.
        if !self.lock().recent(channel, epoch) {
            let _ = self.sync(channel, true).await;
        }
        let (asked, recent, may) = {
            let state = self.lock();
            let may = state.latest.get(channel) == Some(&epoch)
                && state.access.may(channel, self.me, "text.send", true);
            (asked(&state), state.recent(channel, epoch), may)
        };
        if asked && !recent && may {
            let recipients = self.recipients(channel, false);
            let _ = (self.new_epoch(channel, epoch + 1, recipients, true)).await;
        }
        asked && recent
    }

    /// Makes text epoch 1 of a channel with a webhook, unless it has a key
    /// already or this person may not write there.
    async fn first_key(self: &Arc<Self>, channel: &str) {
        let wanted = |s: &State| {
            s.webhooks.recipient(channel).is_some()
                && !s.has_epoch(channel)
                && s.access.may(channel, self.me, "text.send", true)
        };
        if !wanted(&self.lock()) || self.sync(channel, true).await.is_err() || !wanted(&self.lock())
        {
            return;
        }
        let recipients = self.recipients(channel, false);
        let _ = self.new_epoch(channel, 1, recipients, true).await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Setup, Text, TextView, files, page, search};
    use super::*;
    use crate::{
        e2ee::{Commit, DeviceKeys, Secret, tests::Raw},
        pins::Trust,
    };
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
    use tokio::sync::{mpsc, watch};
    use zeroize::Zeroizing;

    const ME: u64 = 5;
    const HOOK: u64 = FIRST + 3;
    const SECRET: [u8; 32] = [9; 32];

    fn vector() -> Value {
        serde_json::from_str(include_str!("../../tests/fixtures/webhook-v3.json")).unwrap()
    }

    /// Seals `plain` as it is, whatever it says.
    fn seal(plain: &str, at: (&str, u64, u64), device: &str, secret: &[u8; 32]) -> Value {
        let (channel, epoch, author) = at;
        let key = e2ee::derive_key(secret, "text", channel, epoch);
        let aad = json!(["invid-webhook-v1", channel, epoch, author, device]).to_string();
        let iv = e2ee::random::<12>().unwrap();
        let ct = e2ee::encrypt(&key, iv, plain.as_bytes(), aad.as_bytes()).unwrap();
        json!({"v":3,"epoch":epoch,"device":device,"iv":B64.encode(iv),"ct":B64.encode(ct)})
    }

    /// A message as the server posts it: `more` replaces or adds fields of
    /// the plaintext before it is signed.
    fn post(hook: &Raw, id: u64, (channel, epoch): (&str, u64), more: Value) -> Value {
        let mut plain = json!({"v":3,"uid":B64.encode([id as u8; 16]),"body":"hi","sentAt":1000,
            "webhook":{"name":null,"avatar":null},"embeds":[],"pictures":[],"sig":""});
        for (name, value) in more.as_object().into_iter().flatten() {
            plain[name] = value.clone();
        }
        let m: Plain = serde_json::from_value(plain.clone()).unwrap();
        let sig = hook.sign(&signed((channel, epoch, HOOK), &m)).unwrap();
        plain["sig"] = sig.into();
        json!({"id":id,"channelId":channel,"createdAt":1000,"editedAt":null,"deleted":false,"body":"",
            "author":{"id":HOOK,"username":"Builds","avatar":null,"kind":"webhook"},"mentions":null,
            "sealed":seal(&plain.to_string(), (channel, epoch, HOOK), hook.device(), &SECRET)})
    }

    struct Bench {
        text: Text,
        view: watch::Receiver<TextView>,
        hook: Raw,
        bundle: Bundle,
        /// The colleague's device.
        sam: Raw,
        sent: mpsc::Receiver<String>,
        texts: mpsc::Receiver<String>,
    }

    /// Someone with a colleague (6) who holds epochs 1 and 2 of channels
    /// "news" and "plain", where only the first has a webhook.
    fn bench() -> Bench {
        let mut bench = started(Kept::default());
        bench.rooms(&["news", "plain", "closed", "fresh"]);
        bench.list(&["news"]);
        bench
    }

    /// The same with what an earlier run kept, before the server said
    /// anything of channels.
    fn started(kept: Kept) -> Bench {
        let device = |user, n| Raw::generate(user, n);
        let (me, own) = device(ME, 1);
        let (hook, bundle) = device(USER, 3);
        let (sam, sams) = device(6, 2);
        let devices: HashMap = [own.clone(), sams]
            .into_iter()
            .map(|b| (b.device_id.clone(), b))
            .collect();
        let trust = Trust {
            own: own.device_id.clone(),
            listed: devices.keys().cloned().collect(),
            pinned: devices.clone(),
            devices,
            seen: Default::default(),
        };
        let secrets = ["news", "plain", "th_talk", "talk"]
            .iter()
            .flat_map(|c| [1, 2].map(|e| ((c.to_string(), e), Secret::new(SECRET))))
            .collect();
        let (control, sent) = mpsc::channel(64);
        let (stream, texts) = mpsc::channel(64);
        let token = Zeroizing::new(String::new());
        let (mut text, view) = Text::start(Setup {
            media: files::Endpoint::new("127.0.0.1".into(), 1, [0; 32], token),
            keys: Arc::new(me),
            credential: Default::default(),
            protection: invid_engine::identity::Protection::System,
            me: ME,
            server: "s".into(),
            address: "127.0.0.1:1".into(),
            profile: None,
            trust,
            kept: super::super::Kept {
                secrets,
                webhooks: kept,
            },
            control,
            text: stream,
            listener: None,
        });
        text.hello(
            &json!({"roles":[{"id":"everyone","permissions":["channel.view","text.send"]}],
            "members":[{"id":ME},{"id":6}]}),
        );
        {
            let mut state = text.shared.lock();
            for channel in ["news", "plain", "th_talk", "talk"] {
                state.note(channel, 2, Some(now_ms()));
            }
        }
        Bench {
            text,
            view,
            hook,
            bundle,
            sam,
            sent,
            texts,
        }
    }

    /// The channel list as the server sends it, read as the session does.
    fn rows(channels: Value) -> Result<Vec<Row>, crate::session::Error> {
        let grants: serde_json::Map<String, Value> = (channels.as_array().into_iter().flatten())
            .filter_map(|c| Some((c["id"].as_str()?.to_owned(), json!(["channel.view"]))))
            .collect();
        let hello = json!({"channels":channels,"categories":[],"channelPermissions":grants});
        crate::sidebar::snapshot(&hello, &[])
    }

    fn room(id: &str) -> Value {
        json!({"id":id,"name":id,"kind":"text","position":0})
    }

    type HashMap = std::collections::HashMap<String, Bundle>;

    impl Bench {
        fn pin(&self) -> WebhookPin {
            WebhookPin {
                device: Some(self.bundle.clone()),
                shown: Some(self.bundle.device_id.clone()),
                current: true,
                changed: false,
            }
        }
        fn rooms(&mut self, ids: &[&str]) {
            let channels = ids.iter().map(|id| room(id)).collect();
            self.text.rooms(&rows(channels).unwrap());
        }
        /// What the next run of the app starts with.
        fn kept(&self) -> Kept {
            let state = self.text.shared.lock();
            (state.webhooks.unsaved.iter())
                .map(|(slot, value)| (slot.as_str(), value.as_str()))
                .collect()
        }
        fn lingers(&self, channel: &str) -> bool {
            self.text.shared.lock().lingers(channel)
        }
        /// The next request, which has to be an `op`.
        async fn asked(&mut self, op: &str) -> Value {
            let asked: Value = {
                let next = tokio::time::timeout(Duration::from_secs(20), self.sent.recv());
                serde_json::from_str(&next.await.expect(op).unwrap()).unwrap()
            };
            assert_eq!(asked["op"], op, "{asked}");
            asked
        }
        fn answer(&mut self, asked: &Value, mut with: Value) {
            with["re"] = asked["id"].clone();
            assert!(self.text.reply(&with));
        }
        /// `e2ee.need` for the webhook device, handled in the background.
        fn need(&self, channel: &str, epoch: u64) -> tokio::task::JoinHandle<()> {
            let shared = self.text.shared.clone();
            let event =
                json!({"channelId":channel,"device":self.bundle.device_id,"epochs":[epoch]});
            tokio::spawn(async move { shared.need(&event).await })
        }
        /// The secret of a commit for the webhook device, if it has one.
        fn stolen(&self, commit: &Value) -> Option<[u8; 32]> {
            let mut commit = commit.clone();
            commit["wraps"]
                .as_array_mut()
                .unwrap()
                .retain(|w| w["device"] == self.bundle.device_id.as_str());
            let commit = Commit::deserialize(&commit).unwrap();
            commit.open(&self.hook).ok().map(|s| *s)
        }
        fn list(&mut self, channels: &[&str]) {
            self.text.webhooks(self.pin(), &json!(channels));
        }
        fn open(&self, channel: &str) {
            let mut state = self.text.shared.lock();
            state.start(channel, None, None).unwrap();
        }
        async fn live(&self, message: &Value) {
            let event = json!({"event":"message","message":message});
            self.text.shared.live(&event).await;
        }
        /// Loaded with a page of history.
        fn history(&self, messages: &[Value]) {
            let reply = json!({"hasBefore":false,"messages":messages});
            let mut state = self.text.shared.lock();
            let open = state.open.as_mut().unwrap();
            for (id, m) in page(&reply, &open.channel, None).unwrap().0 {
                open.raw.entry(id).or_insert_with(|| m.clone());
            }
            drop(state);
            self.text.shared.publish();
        }
        fn shown(&self, id: u64) -> Message {
            let view = self.view.borrow();
            let found = view.messages.iter().find(|m| m.id == id);
            found.expect("the message is listed").clone()
        }
        fn receivers(&self, channel: &str) -> bool {
            let to = self.text.shared.recipients(channel, true);
            assert!(to.iter().any(|b| b.user_id == ME));
            to.iter().any(|b| b.user_id == USER)
        }
    }

    fn says(message: &Message, text: &str) -> bool {
        matches!(&message.content, Content::Text { body, verified: true, .. } if body == text)
    }

    #[test]
    fn the_servers_vector_opens_and_no_signed_field_can_change() {
        let v = vector();
        let device = Bundle::deserialize(&v["device"]["bundle"]).unwrap();
        assert!(device.valid() && device.user_id == USER);
        let text = |name: &str| v[name].as_str().unwrap();
        let (channel, epoch) = (text("channelId"), v["epoch"].as_u64().unwrap());
        let author = v["authorId"].as_u64().unwrap();
        let bytes = |name: &str| e2ee::unb64(text(name), None).unwrap();
        let secret: [u8; 32] = bytes("epochSecret").try_into().unwrap();
        let key = e2ee::derive_key(&secret, "text", channel, epoch);
        assert_eq!(key[..], bytes("textKey"));
        let message =
            |sealed: Value| json!({"id":1,"author":{"id":author,"kind":"webhook"},"sealed":sealed});
        let opened = open(&key, channel, &message(v["sealed"].clone()), &device).unwrap();
        assert_eq!(opened.uid(), v["content"]["uid"].as_str().unwrap());
        assert_eq!(
            signed((channel, epoch, author), &opened.plain),
            bytes("signed")
        );
        // Sorted here, in whatever order they come.
        let mut fields = String::new();
        canonical(&v["content"]["embeds"], &mut fields);
        assert!(text("signedFields").contains(&fields));
        let mut line = Message::default();
        let row =
            |size: u64| json!({"pictures":[{"id":"att_Picture_01","kind":"image","size":size}]});
        opened.show(&mut line, &row(5136));
        assert!(line.kind == AuthorKind::Webhook);
        assert_eq!(line.shown_name.as_deref(), Some("CI – café"));
        assert_eq!(line.shown_picture, Some(0));
        assert_eq!(line.pictures[0].id.as_deref(), Some("att_Picture_01"));
        let thumbnail = line.embeds[0].thumbnail.as_ref().unwrap();
        assert_eq!(thumbnail.slot, Some(0));

        // Sealed again with one thing changed and the old signature.
        let plain: Value = serde_json::from_str(text("plaintext")).unwrap();
        let resealed = |plain: &Value| {
            let at = (channel, epoch, author);
            message(seal(&plain.to_string(), at, &device.device_id, &secret))
        };
        assert!(open(&key, channel, &resealed(&plain), &device).is_ok());
        let changes = [
            ("/v", json!(2)),
            ("/uid", json!(B64.encode([1; 16]))),
            ("/body", json!("other")),
            ("/sentAt", json!(1)),
            ("/webhook/name", json!("ana")),
            ("/webhook/name", json!(null)),
            ("/webhook/avatar", json!(null)),
            ("/embeds", json!([])),
            ("/embeds/0/color", json!(1)),
            ("/embeds/0/fields/0/value", json!("main")),
            ("/embeds/0/footer/icon_picture", json!("att_Picture_01")),
            ("/pictures", json!([])),
            ("/pictures/0/id", json!("att_other")),
            ("/pictures/0/key", json!(B64.encode([1; 32]))),
            ("/pictures/0/iv", json!(B64.encode([1; 12]))),
            ("/pictures/0/type", json!("image/gif")),
            ("/pictures/0/size", json!(5121)),
            ("/sig", json!(B64.encode([1; 64]))),
        ];
        for (at, value) in changes {
            let mut changed = plain.clone();
            *changed.pointer_mut(at).unwrap() = value;
            let read = open(&key, channel, &resealed(&changed), &device);
            assert!(read.is_err(), "{at}");
        }
        for at in ["v", "uid", "body", "webhook", "embeds", "pictures", "sig"] {
            let mut short = plain.clone();
            short.as_object_mut().unwrap().remove(at);
            assert!(open(&key, channel, &resealed(&short), &device).is_err());
        }
        // Moved to another channel, epoch or webhook.
        let whole = message(v["sealed"].clone());
        assert!(open(&key, "ch_other", &whole, &device).is_err());
        for (at, value) in [
            ("/sealed/epoch", json!(8)),
            ("/author/id", json!(author + 1)),
        ] {
            let mut moved = whole.clone();
            *moved.pointer_mut(at).unwrap() = value;
            assert!(open(&key, channel, &moved, &device).is_err(), "{at}");
        }
    }

    #[test]
    fn only_a_webhooks_envelope_from_its_device_opens() {
        let (hook, device) = Raw::generate(USER, 3);
        let key = e2ee::derive_key(&SECRET, "text", "news", 1);
        let good = post(&hook, 1, ("news", 1), json!({}));
        assert!(open(&key, "news", &good, &device).is_ok());
        for (at, value) in [
            ("/author/kind", json!(null)),
            ("/author/kind", json!("bot")),
            ("/author/id", json!(6)),
            ("/author/id", json!(USER)),
            ("/editedAt", json!(2000)),
            ("/sealed", json!(null)),
            ("/sealed", json!("sealed")),
            ("/sealed/v", json!(2)),
            ("/sealed/v", json!(null)),
            ("/sealed/epoch", json!(0)),
            ("/sealed/iv", json!("AAAA")),
            ("/sealed/ct", json!("")),
            ("/sealed/ct", json!(B64.encode(vec![0; SEALED_MAX + 1]))),
            ("/sealed/device", json!(B64.encode([4; 16]))),
        ] {
            let mut bad = good.clone();
            *bad.pointer_mut(at).unwrap() = value.clone();
            assert!(
                open(&key, "news", &bad, &device).is_err(),
                "{at} as {value}"
            );
        }
        for extra in ["generation", "mls"] {
            let mut bad = good.clone();
            bad["sealed"][extra] = json!("x");
            assert!(open(&key, "news", &bad, &device).is_err());
        }
        // Signed by another device that says it is this one.
        let (posing, _) = Raw::generate(USER, 3);
        let forged = post(&posing, 1, ("news", 1), json!({}));
        assert!(open(&key, "news", &forged, &device).is_err());
        // A person's device, whatever it signs.
        let (person, bundle) = Raw::generate(6, 3);
        let theirs = post(&person, 1, ("news", 1), json!({}));
        assert!(open(&key, "news", &theirs, &bundle).is_err());
    }

    #[tokio::test]
    async fn a_live_message_waits_for_its_channel_to_be_listed() {
        let mut b = bench();
        b.list(&[]);
        b.open("news");
        let first = post(&b.hook, 10, ("news", 2), json!({"body":"early"}));
        b.live(&first).await;
        assert_eq!(b.shown(10).content, Content::Unreadable);
        assert!(b.shown(10).kind == AuthorKind::Webhook);
        // A reaction to it changes nothing of that.
        let updated = json!({"event":"message.updated","message":first});
        b.text.shared.live(&updated).await;
        assert_eq!(b.shown(10).content, Content::Unreadable);
        b.list(&["plain"]);
        assert_eq!(b.shown(10).content, Content::Unreadable);
        b.list(&["plain", "news"]);
        assert!(says(&b.shown(10), "early"));
        // Its webhook is gone since: what was read stays, and so does
        // history that was never live here.
        b.list(&[]);
        assert!(says(&b.shown(10), "early"));
        b.history(&[post(&b.hook, 9, ("news", 1), json!({"body":"old"}))]);
        assert!(says(&b.shown(9), "old"));
    }

    #[tokio::test]
    async fn what_fails_a_check_shows_nothing_of_its_text() {
        let b = bench();
        b.open("news");
        let good = post(
            &b.hook,
            10,
            ("news", 1),
            json!({"webhook":{"name":"CI","avatar":null},
            "embeds":[{"title":"Done"}]}),
        );
        b.live(&good).await;
        let line = b.shown(10);
        assert!(says(&line, "hi"));
        assert_eq!(
            (line.shown_name.as_deref(), line.author.as_str()),
            (Some("CI"), "Builds")
        );
        assert_eq!(line.embeds[0].title.as_deref(), Some("Done"));

        let refused = |line: Message| {
            assert_eq!(line.content, Content::Unreadable, "{}", line.id);
            assert!(line.embeds.is_empty() && line.shown_name.is_none());
        };
        // The same text again under another number.
        let mut again = good.clone();
        again["id"] = json!(11);
        b.live(&again).await;
        refused(b.shown(11));
        // Other text under the same number, as an edit or not.
        let other = post(&b.hook, 10, ("news", 1), json!({"body":"other"}));
        let edit = json!({"event":"message.updated","message":other});
        b.text.shared.live(&edit).await;
        refused(b.shown(10));

        // Plain text in a webhook's name, and one sealed as a person's.
        let mut bare = good.clone();
        (bare["id"], bare["sealed"]) = (json!(12), json!(null));
        bare["body"] = json!("plain words");
        let mut posing = post(&b.hook, 13, ("news", 1), json!({}));
        posing["sealed"]["v"] = json!(null);
        let mut person = post(&b.hook, 14, ("news", 1), json!({}));
        person["author"] = json!({"id":6,"username":"sam"});
        let mut nameless = person.clone();
        (nameless["id"], nameless["sealed"]["v"]) = (json!(15), json!(null));
        for message in [&bare, &posing, &person, &nameless] {
            b.live(message).await;
            refused(b.shown(message["id"].as_u64().unwrap()));
        }
        assert!(b.shown(14).kind == AuthorKind::Person);

        // Signed with a key that isn't the one pinned here.
        let (posing, _) = Raw::generate(USER, 3);
        b.live(&post(&posing, 16, ("news", 1), json!({}))).await;
        refused(b.shown(16));
        // Without the key it waits, as any message does.
        b.live(&post(&b.hook, 17, ("news", 7), json!({}))).await;
        assert_eq!(b.shown(17).content, Content::Waiting);

        // A reply names the webhook as it called itself.
        let mut reply = post(&b.hook, 18, ("news", 1), json!({}));
        reply["replyTo"] = post(
            &b.hook,
            3,
            ("news", 1),
            json!({"webhook":{"name":"CI","avatar":null}}),
        );
        b.live(&reply).await;
        let quote = b.shown(18).quote.unwrap();
        assert_eq!((quote.author.as_str(), quote.words.as_str()), ("CI", "hi"));
        assert!(quote.kind == AuthorKind::Webhook);
    }

    #[tokio::test]
    async fn the_device_gets_the_newest_key_of_its_channels_and_nothing_else() {
        let mut b = bench();
        assert!(b.receivers("news"));
        assert!(!b.receivers("plain"));
        let id = b.bundle.device_id.clone();
        let need = |b: &Bench, channel: &str, epoch| {
            let state = b.text.shared.lock();
            state.lacking(channel, &id, epoch).is_some()
        };
        assert!(need(&b, "news", 2));
        // Older, unknown or elsewhere.
        assert!(!need(&b, "news", 1) && !need(&b, "news", 3) && !need(&b, "plain", 2));
        // A newer one exists that this device lacks.
        b.text.shared.lock().note("news", 3, None);
        assert!(!need(&b, "news", 2));

        // A thread the server passes off as a channel, though it was never
        // met on this connection.
        b.rooms(&["news", "plain", "th_talk"]);
        b.list(&["news", "th_talk"]);
        assert!(b.receivers("news"));
        assert!(!b.receivers("th_talk") && !need(&b, "th_talk", 2));
        assert!(!b.text.shared.lock().webhooks.posts_in("th_talk"));
        assert_eq!(b.text.listed(), ["news"]);

        // The server presents another device: neither gets any.
        let changed = WebhookPin {
            current: false,
            changed: true,
            ..b.pin()
        };
        b.text.webhooks(changed, &json!(["news"]));
        assert!(!b.receivers("news"));
        assert!(b.text.shared.lock().webhooks.changed());
        b.list(&["news"]);
        assert!(b.receivers("news"));
        // No webhook there any more.
        b.list(&[]);
        assert!(!b.receivers("news"));
    }

    #[tokio::test]
    async fn a_thread_met_before_is_never_taken_for_a_channel() {
        // Whatever its number, met as a message's or in a list.
        let b = bench();
        b.open("news");
        let mut message = post(&b.hook, 10, ("news", 1), json!({}));
        message["thread"] = json!({"id":"talk","name":"Talk","count":1});
        b.live(&message).await;
        // The next run holds its keys, and hasn't met it.
        let mut b = started(b.kept());
        b.rooms(&["news", "talk"]);
        b.list(&["news", "talk"]);
        assert!(b.receivers("news") && !b.receivers("talk"));
        assert!(b.text.shared.lock().webhook_need("talk", 2).is_none());
        b.need("talk", 2).await.unwrap();
        assert!(b.sent.try_recv().is_err());
        assert!(!b.lingers("talk"));
    }

    #[tokio::test]
    async fn a_channel_list_that_isnt_whole_gives_the_device_nothing() {
        let mut b = bench();
        // One without a name or kind, and one whose kind is a thread's.
        for bad in [
            json!([room("plain"), {"id":"x"}]),
            json!([room("news"), {"id":"talk","name":"Talk","kind":"thread","position":0}]),
        ] {
            assert!(rows(bad.clone()).is_err());
            // The record itself says nothing to the text side.
            b.text.event(json!({"event":"channels","channels":bad}));
        }
        b.list(&["news", "talk"]);
        assert!(!b.receivers("talk"));
        let mut early = started(Kept::default());
        early
            .text
            .event(json!({"event":"channels","channels":[room("news")]}));
        early.list(&["news"]);
        assert!(!early.receivers("news"));
    }

    #[tokio::test]
    async fn a_channel_listed_for_a_moment_leaves_a_lasting_notice() {
        let mut b = bench();
        assert_eq!(b.text.listed(), ["news"]);
        b.open("plain");
        b.list(&["news", "plain"]);
        // For the Server log, once.
        assert_eq!(b.text.listed(), ["plain"]);
        assert!(b.text.listed().is_empty());
        assert!(!b.lingers("plain"));

        let need = b.need("plain", 2);
        let asked = b.asked("e2ee.commit").await;
        assert_eq!(b.stolen(&asked["commit"]), Some(SECRET));
        b.answer(&asked, json!({"ok":true}));
        need.await.unwrap();
        b.list(&["news"]);
        // The header still tells, and does after a restart.
        let view = b.view.borrow().clone();
        assert!(!view.webhook_reads && view.webhook_still_reads);
        assert_eq!(b.kept().given["plain"], 2);
        let mut next = started(b.kept());
        next.rooms(&["news", "plain"]);
        next.list(&["news"]);
        assert!(next.lingers("plain") && !next.lingers("news"));
        // What was listed before is nothing new; what is listed again is.
        assert!(next.text.listed().is_empty());
        next.list(&["news", "plain"]);
        assert_eq!(next.text.listed(), ["plain"]);

        // Nothing more is written under that key.
        b.text.shared.lock().synced.insert("plain".into());
        let shared = b.text.shared.clone();
        let sending = tokio::spawn(async move { shared.sending_epoch("plain").await });
        let asked = b.asked("e2ee.commit").await;
        assert_eq!(asked["commit"]["epoch"], 3);
        assert_eq!(b.stolen(&asked["commit"]), None);
        b.answer(&asked, json!({"ok":true,"created":true}));
        assert_eq!(sending.await.unwrap().ok(), Some(3));
        assert!(!b.lingers("plain") && !b.view.borrow().webhook_still_reads);
    }

    #[tokio::test]
    async fn nothing_is_sealed_where_the_servers_key_cant_be_replaced() {
        let mut b = bench();
        {
            let mut state = b.text.shared.lock();
            state.webhooks.give("plain", 2);
            state.synced.insert("plain".into());
        }
        let shared = b.text.shared.clone();
        let sending = tokio::spawn(async move { shared.sending_epoch("plain").await });
        let asked = b.asked("e2ee.commit").await;
        b.answer(&asked, json!({"ok":false,"error":"forbidden"}));
        assert!(sending.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn a_key_another_member_gave_the_server_shows_too() {
        let b = bench();
        b.open("plain");
        let own = b.text.shared.lock().trust.own.clone();
        let own = b.text.shared.lock().trust.devices[&own].clone();
        let commit = |to: &[&Bundle], epoch| {
            let at = now_ms();
            json!(Commit::create(&b.sam, e2ee::TEXT, "plain", epoch, &[4; 32], to, at).unwrap())
        };
        // As delivered here: without the others' wraps, whose hashes stay.
        let mut whole = commit(&[&own, &b.bundle], 3);
        (whole["wraps"].as_array_mut().unwrap()).retain(|w| w["device"] == own.device_id.as_str());
        b.text.shared.accept(whole).await.map_err(|e| e.0).unwrap();
        assert!(b.lingers("plain"));
        assert!(b.view.borrow().webhook_still_reads);
        // Until the next key, which leaves it out.
        let next = commit(&[&own], 4);
        b.text.shared.accept(next).await.map_err(|e| e.0).unwrap();
        assert!(!b.lingers("plain"));
        // Also a device that is presented but not the one pinned here.
        let (_, other) = Raw::generate(USER, 9);
        b.text.shared.lock().webhooks.pin.shown = Some(other.device_id.clone());
        let named = commit(&[&own, &other], 5);
        b.text.shared.accept(named).await.map_err(|e| e.0).unwrap();
        assert!(b.lingers("plain"));
    }

    #[tokio::test]
    async fn a_retry_without_the_device_has_another_secret() {
        let mut b = bench();
        let shared = b.text.shared.clone();
        let to = shared.recipients("news", false);
        let made = tokio::spawn(async move { shared.new_epoch("news", 3, to, true).await });
        let mut seen = Vec::new();
        for left in [true, true, false] {
            // Refused for whom it is for, then for the device.
            let asked = b.asked("e2ee.commit").await;
            let secret = b.stolen(&asked["commit"]);
            assert_eq!(secret.is_some(), left);
            seen.extend(secret);
            if left {
                b.answer(&asked, json!({"ok":false,"error":"invalid"}));
            } else {
                b.answer(&asked, json!({"ok":true,"created":true}));
            }
        }
        assert!(made.await.unwrap().is_ok());
        let state = b.text.shared.lock();
        let kept = *state.secrets[&("news".to_owned(), 3)];
        assert!(seen[0] != seen[1] && !seen.contains(&kept));
        assert!(!state.webhooks.given.contains_key("news"));
    }

    #[tokio::test]
    async fn a_key_is_noted_as_given_before_it_is_sent() {
        let new = |b: &Bench| {
            let shared = b.text.shared.clone();
            let to = shared.recipients("news", false);
            tokio::spawn(async move { shared.new_epoch("news", 3, to, true).await })
        };
        let mut b = bench();
        let made = new(&b);
        let asked = b.asked("e2ee.commit").await;
        assert!(b.stolen(&asked["commit"]).is_some());
        assert_eq!(b.kept().given.get("news"), Some(&3));
        // Refused, so no such key is in use and nothing was given.
        b.answer(&asked, json!({"ok":false,"error":"forbidden"}));
        assert!(made.await.unwrap().is_err());
        assert_eq!(b.kept().given.get("news"), None);
        assert!(b.text.shared.lock().webhooks.given.is_empty());
        // Someone else's was first, and that one names the device.
        let made = new(&b);
        let asked = b.asked("e2ee.commit").await;
        let own = b.text.shared.lock().trust.own.clone();
        let own = b.text.shared.lock().trust.devices[&own].clone();
        let to = [&own, &b.bundle];
        let first = Commit::create(&b.sam, e2ee::TEXT, "news", 3, &[4; 32], &to, now_ms()).unwrap();
        b.text
            .shared
            .accept(json!(first))
            .await
            .map_err(|e| e.0)
            .unwrap();
        b.answer(&asked, json!({"ok":true,"created":false}));
        assert!(made.await.unwrap().is_ok());
        assert_eq!(b.kept().given.get("news"), Some(&3));
    }

    #[tokio::test]
    async fn a_key_that_cant_be_noted_isnt_given() {
        let mut b = bench();
        b.text.shared.lock().webhooks.unkept = true;
        let shared = b.text.shared.clone();
        let to = shared.recipients("news", false);
        let made = tokio::spawn(async move { shared.new_epoch("news", 3, to, true).await });
        let asked = b.asked("e2ee.commit").await;
        assert!(b.stolen(&asked["commit"]).is_none());
        b.answer(&asked, json!({"ok":true,"created":true}));
        assert!(made.await.unwrap().is_ok());
        assert!(b.text.shared.lock().webhooks.given.is_empty());
    }

    #[tokio::test]
    async fn a_note_that_cant_be_read_counts_until_the_next_key() {
        let b = started(
            [("given\0plain", "?"), ("given\0nowhere", "")]
                .into_iter()
                .collect(),
        );
        assert!(b.lingers("plain") && !b.lingers("nowhere"));
        b.text.shared.lock().note("plain", 3, Some(now_ms()));
        assert!(!b.lingers("plain"));
    }

    #[tokio::test]
    async fn only_so_many_threads_are_remembered() {
        let mut b = bench();
        let long = "x".repeat(1000);
        b.rooms(&["news", "ch_news", &long]);
        b.list(&["news", "ch_news", &long]);
        assert!(b.receivers("news") && !b.receivers(&long));
        for n in 0..3000 {
            b.text.shared.lock().webhooks.thread(&format!("talk{n}"));
        }
        b.text.shared.lock().webhooks.thread(&long);
        let kept = b.kept().threads;
        assert_eq!(kept.len(), 1000);
        assert!(!kept.contains(&long));
        // One that is forgotten is still never taken for a channel.
        b.rooms(&["news", "ch_news", "talk2999"]);
        b.list(&["news", "ch_news", "talk2999"]);
        assert!(b.receivers("ch_news") && !b.receivers("talk2999"));
    }

    #[tokio::test]
    async fn an_old_key_is_replaced_and_never_given() {
        let mut b = bench();
        // The newest here is 2, whatever the server says of 1.
        b.need("news", 1).await.unwrap();
        assert!(b.sent.try_recv().is_err());
        let key = ("news".to_owned(), 2);
        let old = now_ms() - ROTATE_MS - 60_000;
        b.text.shared.lock().born.insert(key.clone(), old);
        let need = b.need("news", 2);
        let asked = b.asked("e2ee.keys").await;
        b.answer(&asked, json!({"ok":true,"latest":2,"epochs":[]}));
        // The next one goes to the device in its place.
        let asked = b.asked("e2ee.commit").await;
        assert_eq!(asked["commit"]["epoch"], 3);
        assert!(b.stolen(&asked["commit"]).is_some_and(|s| s != SECRET));
        b.answer(&asked, json!({"ok":true,"created":true}));
        need.await.unwrap();
        assert!(b.sent.try_recv().is_err());
        assert_eq!(b.text.shared.lock().webhooks.given["news"], 3);
        // One whose age nobody said is as old, and one that isn't the
        // server's newest is nobody's to replace.
        let mut b = bench();
        b.text.shared.lock().born.remove(&key);
        let need = b.need("news", 2);
        let asked = b.asked("e2ee.keys").await;
        b.answer(&asked, json!({"ok":true,"latest":5,"epochs":[]}));
        need.await.unwrap();
        assert!(b.sent.try_recv().is_err());
    }

    /// A PNG of `width` by `height`.
    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(width, height)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    /// `plain` as the server stores it, how the sealed message describes it,
    /// and its row beside that.
    fn kept_picture(id: &str, mime: &str, plain: &[u8]) -> (Vec<u8>, Value, Value) {
        let (key, iv) = ([4; 32], [6; 12]);
        let stored = e2ee::encrypt(&key, iv, plain, b"").unwrap();
        let sealed = json!({"id":id,"key":B64.encode(key),"iv":B64.encode(iv),"type":mime,
            "size":plain.len()});
        let row = json!({"id":id,"kind":"image","type":"application/octet-stream",
            "name":"attachment","size":stored.len()});
        (stored, sealed, row)
    }

    #[tokio::test]
    async fn a_picture_is_fetched_only_as_the_signed_message_says() {
        let b = bench();
        b.open("news");
        let (stored, sealed, row) = kept_picture("att_one", "image/png", &png(8, 4));
        let (_, second, _) = kept_picture("att_two", "image/gif", b"GIF89a");
        let more = |pictures: Value| {
            json!({"pictures":pictures,"webhook":{"name":null,"avatar":"att_one"},
                "embeds":[{"image":{"url":"https://a.example/p.png","picture":"att_two"}}]})
        };
        let mut said = post(&b.hook, 10, ("news", 1), more(json!([sealed, second])));
        // The second isn't here, and nobody signed for the other.
        let mut other = row.clone();
        other["id"] = "att_other".into();
        said["pictures"] = json!([other, row]);
        b.live(&said).await;
        let line = b.view.borrow().messages[0].clone();
        let ids: Vec<_> = line.pictures.iter().map(|p| p.id.as_deref()).collect();
        assert_eq!(ids, [Some("att_one"), None]);
        assert_eq!(line.shown_picture, Some(0));
        assert_eq!(line.pictures[0].file_name(), "picture.png");
        let ask =
            |b: &Bench, id, n| (b.text.shared).attachment("news", id, embed::picture_index(n));
        let file = ask(&b, 10, 0).ok().unwrap();
        assert_eq!((file.id.as_str(), file.mime()), ("att_one", "image/png"));
        let plain = files::open(&file, &stored).ok().unwrap();
        assert!(crate::avatars::fetched(&plain).is_ok());
        for n in [1, 2, embed::MAX_PICTURES] {
            assert!(ask(&b, 10, n).is_err());
        }
        assert!((b.text.shared).attachment("news", 10, 0).is_err());
        // The same post again has no pictures either, nor one of a person's.
        said["id"] = json!(11);
        b.live(&said).await;
        assert!(ask(&b, 11, 0).is_err());

        // Rows that don't fit what was signed, and signed ones that can't be.
        let mut n = 11;
        let refused = [
            (json!({}), json!({"size":1})),
            (json!({}), json!({"kind":"video"})),
            (json!({"type":"image/svg+xml"}), json!({})),
            (json!({"type":"video/mp4"}), json!({})),
            (json!({"size":0}), json!({"size":16})),
            (json!({"size":2_097_153}), json!({"size":2_097_169})),
            (json!({"id":"../att"}), json!({"id":"../att"})),
        ];
        for (signed, outer) in refused {
            let with = |base: &Value, change: &Value| {
                let mut value = base.clone();
                for (name, v) in change.as_object().unwrap() {
                    value[name] = v.clone();
                }
                value
            };
            n += 1;
            let pictures = json!([with(&sealed, &signed)]);
            let mut said = post(&b.hook, n, ("news", 1), json!({"pictures":pictures}));
            said["pictures"] = json!([with(&row, &outer)]);
            b.live(&said).await;
            let line = b.view.borrow().messages.last().unwrap().clone();
            assert_eq!((line.id, line.pictures.len()), (n, 1));
            assert_eq!(line.pictures[0].id, None, "{signed} {outer}");
            assert!(ask(&b, n, 0).is_err(), "{signed} {outer}");
        }
    }

    #[test]
    fn a_picture_that_isnt_as_signed_is_never_shown() {
        let shown = |bytes: &[u8], sealed: &Value, row: &Value| {
            let picture = Picture::deserialize(sealed).unwrap();
            let file = picture.file(&json!({"pictures":[row]}))?;
            let plain = files::open(&file, bytes).ok()?;
            crate::avatars::fetched(&plain).ok()
        };
        let whole = png(8, 4);
        let (stored, sealed, row) = kept_picture("att_one", "image/png", &whole);
        assert!(shown(&stored, &sealed, &row).is_some());
        // Another key or IV, changed or cut bytes, and another size.
        for (name, value) in [
            ("key", B64.encode([5; 32])),
            ("iv", B64.encode([5; 12])),
            ("key", "short".into()),
        ] {
            let mut other = sealed.clone();
            other[name] = value.into();
            assert!(shown(&stored, &other, &row).is_none(), "{name}");
        }
        let mut changed = stored.clone();
        changed[0] ^= 1;
        assert!(shown(&changed, &sealed, &row).is_none());
        assert!(shown(&stored[..stored.len() - 1], &sealed, &row).is_none());
        let (mut longer, mut grown) = (sealed.clone(), row.clone());
        longer["size"] = json!(whole.len() + 1);
        grown["size"] = json!(whole.len() + 17);
        assert!(shown(&stored, &longer, &grown).is_none());
        // More bits than are shown take twice the room.
        let mut deep = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb16(8, 4)
            .write_to(&mut deep, image::ImageFormat::Png)
            .unwrap();
        let deep = deep.into_inner();
        // Encrypted as signed, but something else, cut short, too wide or
        // unpacking to too much.
        for (mime, plain) in [
            ("image/gif", whole.clone()),
            (
                "image/png",
                b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
            ),
            ("image/png", b"\x89PNG\r\n\x1a\n".to_vec()),
            ("image/png", whole[..whole.len() / 2].to_vec()),
            ("image/webp", b"RIFF\x10\0\0\0WEBPVP8 ".to_vec()),
            ("image/png", png(8193, 1)),
            ("image/png", png(5000, 4001)),
            ("image/png", deep),
        ] {
            let (stored, sealed, row) = kept_picture("att_one", mime, &plain);
            assert!(
                shown(&stored, &sealed, &row).is_none(),
                "{mime} {}",
                plain.len()
            );
        }
        let (stored, sealed, row) = kept_picture("att_one", "image/png", &png(5000, 4000));
        assert!(shown(&stored, &sealed, &row).is_some());
    }

    #[tokio::test]
    async fn posts_that_wait_never_push_out_what_people_said() {
        let b = bench();
        let sealed = json!({"epoch":7,"device":"d","iv":"","ct":""});
        let said = json!({"id":1,"channelId":"news","author":{"id":6,"username":"sam"},
            "sealed":sealed});
        b.live(&said).await;
        for id in 2..80 {
            b.live(&post(&b.hook, id, ("news", 7), json!({}))).await;
        }
        let waits = |b: &Bench, id| b.text.shared.lock().activity.waits(id);
        assert!(waits(&b, 1) && waits(&b, 79) && !waits(&b, 2));
        // Nor when another channel's key comes.
        b.text.shared.hold("plain", 9, Secret::new(SECRET)).await;
        assert!(waits(&b, 1) && waits(&b, 79));
    }

    #[tokio::test]
    async fn search_finds_no_mention_in_a_webhooks_text() {
        let mut b = bench();
        b.text.shared.lock().synced.insert("news".into());
        for (words, found) in [("done", 1), ("mentions:sam", 0)] {
            let scope = search::Scope {
                channels: vec![("news".into(), "News".into())],
                users: [(6, "sam".to_owned())].into(),
                accounts: Default::default(),
                roles: Default::default(),
            };
            let run = b.text.shared.lock().search_run;
            let searching = tokio::spawn(b.text.shared.clone().search(words.into(), scope, run));
            for _ in 0..2 {
                let asked = b.asked("threads.list").await;
                b.answer(&asked, json!({"ok":true,"threads":[]}));
            }
            let asked = b.texts.recv().await.unwrap();
            let asked: Value = serde_json::from_str(&asked).unwrap();
            let said = json!({"body":"<@6> done"});
            let page = [post(&b.hook, 10, ("news", 1), said)];
            b.answer(&asked, json!({"ok":true,"hasBefore":false,"messages":page}));
            searching.await.unwrap();
            let results = b.text.shared.lock().search.results.len();
            assert_eq!(results, found, "{words}");
        }
    }

    #[tokio::test]
    async fn a_rekey_names_the_device_for_its_channels_only() {
        let b = bench();
        let own = b.text.shared.lock().trust.own.clone();
        let named = json!([own, b.bundle.device_id, "nobody"]);
        let for_whom = |channel: &str| {
            let to = b.text.shared.lock().rekeyed(channel, &named);
            to.into_iter().map(|b| b.user_id).collect::<Vec<_>>()
        };
        assert_eq!(for_whom("news"), [ME, USER]);
        assert_eq!(for_whom("plain"), [ME]);
        (b.text.shared.lock().webhooks).thread("news");
        assert_eq!(for_whom("news"), [ME]);
    }

    #[tokio::test]
    async fn no_commit_or_share_of_the_device_is_taken() {
        let b = bench();
        let own = b.text.shared.lock().trust.own.clone();
        let own = b.text.shared.lock().trust.devices[&own].clone();
        let accept = async |b: &Bench| {
            let secret = [1; 32];
            let commit =
                Commit::create(&b.hook, e2ee::TEXT, "news", 3, &secret, &[&own], 1).unwrap();
            assert!(commit.verify(e2ee::TEXT, &b.bundle));
            let mut share = json!(commit);
            share["share"] = json!(true);
            for commit in [json!(commit), share] {
                let taken = b.text.shared.accept(commit).await;
                assert_eq!(
                    taken.unwrap_err().0,
                    "A key from an unknown device was ignored.".into()
                );
            }
            // Not even to say that there is such an epoch.
            assert_eq!(b.text.shared.lock().latest.get("news"), Some(&2));
        };
        accept(&b).await;
        // Nor where the server says it is a person's or the history device.
        let id = b.bundle.device_id.clone();
        {
            let mut state = b.text.shared.lock();
            let mut trust = (*state.trust).clone();
            let person = Bundle {
                user_id: 6,
                ..b.bundle.clone()
            };
            trust.devices.insert(id.clone(), person);
            state.trust = Arc::new(trust);
            state.part_devices();
        }
        accept(&b).await;
        // Then it is used for nothing: no keys, and its messages are refused.
        assert!(!b.receivers("news"));
        b.open("news");
        b.live(&post(&b.hook, 10, ("news", 1), json!({}))).await;
        assert_eq!(b.shown(10).content, Content::Unreadable);
        {
            let mut state = b.text.shared.lock();
            let mut trust = (*state.trust).clone();
            trust.devices.remove(&id);
            state.trust = Arc::new(trust);
            state.history = Some(b.bundle.clone());
            state.part_devices();
        }
        accept(&b).await;
        assert!(!b.receivers("news"));
    }

    #[tokio::test]
    async fn a_webhook_counts_as_unread_and_never_as_a_mention() {
        let mut b = bench();
        let mention =
            json!({"body":format!("<@{ME}> @everyone"),"webhook":{"name":"CI","avatar":null}});
        b.live(&post(&b.hook, 10, ("news", 1), mention.clone()))
            .await;
        let badge = |b: &Bench| b.view.borrow().badges.get("news").copied();
        let counted = badge(&b).unwrap();
        // Only mentions notify, unless the person asked for all messages.
        assert_eq!(
            (counted.unread, counted.mentions, counted.alert),
            (1, 0, None)
        );
        assert_eq!(b.view.borrow().alert, None);

        let all = json!({"channels":{"news":{"level":"all"}}});
        (b.text).notify(crate::voice_settings::ServerNotify::from_json(&all));
        b.live(&post(&b.hook, 11, ("news", 1), mention)).await;
        let alert = b.view.borrow().alert.clone().unwrap();
        assert_eq!((alert.message_id, alert.mentioned), (11, false));
        assert!(alert.kind == AuthorKind::Webhook);
        assert_eq!(
            (alert.shown_name.as_deref(), alert.author.as_str()),
            (Some("CI"), "Builds")
        );
        assert_eq!(badge(&b).unwrap().mentions, 0);
        let card = json!({"body":"","embeds":[{"title":"Build passed"}]});
        b.live(&post(&b.hook, 12, ("news", 1), card)).await;
        assert_eq!(b.view.borrow().alert.as_ref().unwrap().text, "Build passed");

        // Not counted until it is verified: forged, or not listed yet.
        let (posing, _) = Raw::generate(USER, 3);
        b.live(&post(&posing, 13, ("news", 1), json!({}))).await;
        assert_eq!(badge(&b).unwrap().unread, 3);
        b.live(&post(&b.hook, 14, ("plain", 1), json!({}))).await;
        assert!(!b.view.borrow().badges.contains_key("plain"));
        b.list(&["news", "plain"]);
        assert_eq!(b.view.borrow().badges["plain"].unread, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_first_key_is_only_made_where_there_is_none_and_one_may_write() {
        let mut b = bench();
        b.text.event(
            json!({"event":"overrides","channelId":"closed","overrides":[
            {"channelId":"closed","target":"everyone","allow":[],"deny":["text.send"]}]}),
        );
        b.list(&["news", "closed", "fresh"]);
        // It asks what keys there are before it makes one: only of the
        // channel that has none and where this person may write.
        let asked = b.sent.recv().await.unwrap();
        let asked: Value = serde_json::from_str(&asked).unwrap();
        assert_eq!(
            (asked["op"].as_str(), asked["channelId"].as_str()),
            (Some("e2ee.keys"), Some("fresh"))
        );
        // Someone made it meanwhile.
        let reply = json!({"re":asked["id"],"ok":true,"latest":1,"epochs":[]});
        assert!(b.text.reply(&reply));
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert!(b.sent.try_recv().is_err());
        // Made here, in a channel the server doesn't list.
        b.text.webhook_made("other");
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert!(b.sent.try_recv().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn the_answer_to_making_a_webhook_starts_its_channels_key() {
        use crate::community::{Community, Request, Tracker};
        let mut b = bench();
        let (mut view, mut asks) = (Community::default(), Tracker::default());
        let request = Request::CreateWebhook {
            number: 4,
            name: "CI".into(),
            channel: "fresh".into(),
        };
        let (_, pending) = asks.prepare(&mut view, request).unwrap();
        asks.sent(40, pending);
        let reply = json!({"re":40,"ok":true,"token":"a".repeat(43),
            "webhook":{"id":HOOK,"name":"CI","channelId":"fresh"}});
        // In the order the connection has them: text's own requests, the
        // channel's key, and the page that asked.
        assert!(!b.text.reply(&reply));
        b.text.webhook_answered(&reply);
        asks.reply(&mut view, &reply);
        assert_eq!(view.webhook_answer, Some((4, true)));
        assert!(b.sent.try_recv().is_err());
        // It starts once the server lists the channel, sooner than anyone
        // else's app would.
        b.list(&["fresh"]);
        let asked = tokio::time::timeout(Duration::from_secs(1), b.sent.recv()).await;
        let asked: Value = serde_json::from_str(&asked.unwrap().unwrap()).unwrap();
        assert_eq!(
            (asked["op"].as_str(), asked["channelId"].as_str()),
            (Some("e2ee.keys"), Some("fresh"))
        );
        // A refusal, or an answer about something else, starts nothing.
        let mut b = bench();
        b.text
            .webhook_answered(&json!({"re":1,"ok":false,"webhook":{"channelId":"fresh"}}));
        b.text.webhook_answered(&json!({"re":2,"ok":true}));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(b.sent.try_recv().is_err());
    }
}
