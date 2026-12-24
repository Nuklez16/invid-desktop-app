//! Whispers (feature `voice.whisper`): talking to chosen people in voice
//! while a key is held, whatever channel they are in. The lists with a key
//! are kept open with the server ahead of time, so pressing one waits for
//! nothing. Keys are wrapped for each device as text epochs are (the voice
//! server's docs/e2ee.md, "Whispers"); the sound is the engine's business
//! (`invid_engine::whisper`).
use crate::{
    device::Bundle,
    e2ee::{self, Commit, DeviceKeys, Secret},
    session::Member,
    voice_settings::{WhisperList, WhisperTarget},
};
use invid_engine::whisper::{EPOCHS, Hold, Order};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use tokio::time::{Duration, Instant};

/// The server feature, and the permission, for whispers.
pub(crate) const WHISPER: &str = "voice.whisper";
/// The capability this app declares while its person takes whispers.
pub(crate) const CAPABILITY: &str = "whisper";

/// A key is replaced after this long.
const REKEY: Duration = Duration::from_secs(30 * 60);
/// Changes that come together make one new key, and a list gets one no more
/// often than every few seconds: the server allows 20 keys a minute.
const GATHER: Duration = Duration::from_millis(200);
const SPACING: Duration = Duration::from_secs(3);
/// The wait after a refusal that gives none.
const LATER: Duration = Duration::from_secs(5);
/// Asked again at once this many times when someone came or went meanwhile.
const TRIES: u32 = 3;
/// The most whispers to this person kept at once, and commits remembered.
const HEARD: usize = 256;
const SEEN: usize = 1024;

/// What a connection needs of the saved whisper lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The lists that have a key.
    pub lists: Vec<WhisperList>,
    /// Others may whisper to this person.
    pub allow: bool,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            lists: Vec::new(),
            allow: true,
        }
    }
}

/// Whispers as the shell shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    /// The server has whispers.
    pub offered: bool,
    /// This person may whisper from the voice channel they are in.
    pub can: bool,
    /// Who is whispering to this person now.
    pub from: Vec<u64>,
    /// The id of the list this person is whispering to now.
    pub to: Option<String>,
    /// Why the last press of a whisper key whispers to nobody, in words;
    /// numbered so each is told once.
    pub refused: Option<(u64, String)>,
}

/// Numbers `View::refused`.
static REFUSALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Why someone on a list can't be whispered to now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreached {
    NotInVoice,
    /// They are in the AFK channel.
    Away,
    /// Their app can't, or they take no whispers.
    Unsupported,
}

/// Who a whisper to `target` reaches now, and who it doesn't and why, by the
/// server's rules (`Selection::resolve`): in order of user id, the first 32.
pub fn reach(
    target: &WhisperTarget,
    members: &[Member],
    me: u64,
    afk: Option<&str>,
) -> (Vec<u64>, Vec<(u64, Unreached)>) {
    let mut wanted: Vec<(u64, Option<&Member>)> = match target {
        WhisperTarget::People(users) => (users.iter())
            .map(|id| (*id, members.iter().find(|m| m.id == *id)))
            .collect(),
        WhisperTarget::Role(role) => (members.iter())
            .filter(|m| role == "everyone" || m.roles.contains(role))
            .map(|m| (m.id, Some(m)))
            .collect(),
        WhisperTarget::Channel(channel) => (members.iter())
            .filter(|m| m.channel_id.as_ref() == Some(channel))
            .map(|m| (m.id, Some(m)))
            .collect(),
    };
    wanted.sort_by_key(|(id, _)| *id);
    let (mut reached, mut skipped) = (Vec::new(), Vec::new());
    for (id, member) in wanted {
        if id == me {
            continue;
        }
        let voice = member.and_then(|m| Some((m, m.channel_id.as_deref()?)));
        match voice {
            None => skipped.push((id, Unreached::NotInVoice)),
            Some((_, channel)) if afk == Some(channel) => skipped.push((id, Unreached::Away)),
            Some((m, _)) if !m.caps.iter().any(|cap| cap == CAPABILITY) => {
                skipped.push((id, Unreached::Unsupported));
            }
            Some(_) if reached.len() < WhisperList::MOST_PEOPLE => reached.push(id),
            Some(_) => {}
        }
    }
    (reached, skipped)
}

/// The server as whispers see it now.
pub(crate) struct Scene<'a> {
    pub me: u64,
    /// Why nobody can be whispered to from here, if so.
    pub refusal: Option<String>,
    pub members: &'a [Member],
    pub afk: Option<&'a str>,
    /// This device's media sender number.
    pub sender: Option<u64>,
}

/// Something for the session to carry out, in order.
pub(crate) enum Act {
    /// Send this request, and tell `asked` its id.
    Ask(Value),
    /// Send this request; its answer says nothing.
    Tell(Value),
    Engine(Order),
    /// Wrap a new secret for these devices, away from the session's own
    /// thread, and hand the commit to `sealed`.
    Seal(Seal),
    /// Open this verified commit likewise, for `opened`.
    Open(Opening),
}

pub(crate) struct Seal {
    serial: u64,
    id: u64,
    epoch: u64,
    secret: Secret,
    devices: Vec<Bundle>,
}

pub(crate) struct Opening {
    from: u64,
    id: u64,
    sender: u64,
    media: u32,
    commit: Commit,
}

/// What came of work done away from the session's thread.
pub(crate) enum Done {
    Sealed(u64, Option<Value>),
    Opened(Opening, Option<Secret>),
}

impl Seal {
    pub fn run(self, keys: &dyn DeviceKeys) -> Done {
        let devices: Vec<&Bundle> = self.devices.iter().collect();
        let commit = Commit::create(
            keys,
            e2ee::WHISPER,
            &channel(self.id),
            self.epoch,
            &self.secret,
            &devices,
            crate::community::now_ms(),
        );
        Done::Sealed(self.serial, commit.ok().map(|commit| json!(commit)))
    }
}

impl Opening {
    pub fn run(self, keys: &dyn DeviceKeys) -> Done {
        let secret = self.commit.open(keys).ok();
        Done::Opened(self, secret)
    }
}

/// What a whisper's commit names as its channel.
fn channel(id: u64) -> String {
    format!("whisper:{id}")
}

/// A line for the terminal, naming nobody.
fn ignored(why: &str) {
    eprintln!("whisper: ignored a key: {why}");
}

/// A list's whisper as the server has it.
struct Open {
    id: u64,
    /// How many keys it has had, and when the last came.
    epoch: u64,
    at: Instant,
}

struct Line {
    serial: u64,
    list: WhisperList,
    open: Option<Open>,
    /// When to ask who can be reached and make a key for them.
    due: Option<Instant>,
    /// Who could be reached when that was last decided.
    seen: Vec<u64>,
    /// Someone was left out: their device's keys are not known here yet.
    missing: bool,
}

enum Step {
    Targets,
    Sealing {
        secret: Secret,
        id: u64,
        epoch: u64,
        red: bool,
    },
    Opening {
        secret: Secret,
        id: u64,
        epoch: u64,
        red: bool,
    },
}

/// The one exchange with the server in progress.
struct Flight {
    line: u64,
    /// Its request, once sent.
    ask: Option<u64>,
    step: Step,
}

struct Heard {
    /// The newest key's place in the whisper, and what plays now.
    epoch: u64,
    playing: Option<(u64, u32)>,
}

/// Both sides of this device's whispers on one connection.
#[derive(Default)]
pub(crate) struct Whispers {
    plan: Plan,
    lines: Vec<Line>,
    serial: u64,
    flight: Option<Flight>,
    /// Requests whose answer no longer matters.
    forgotten: HashSet<u64>,
    /// Nothing is asked before this: the server said to wait.
    wait: Option<Instant>,
    tries: u32,
    /// The whisper keys held, the last pressed last.
    down: Vec<String>,
    /// They may whisper: false once a mute or the like ended it, until the
    /// next press.
    live: bool,
    told: Option<Hold>,
    refused: Option<(u64, String)>,
    heard: HashMap<(u64, u64), Heard>,
    /// The newest key seen of each whisper and device, closed ones too: an
    /// old commit sent again brings nothing back.
    seen: BTreeMap<(u64, String), u64>,
}

impl Whispers {
    /// `down` are the keys held since before this connection: they have to be
    /// pressed again, and nothing goes to the channel until they are let go.
    pub fn new(plan: Plan, down: Vec<String>) -> Self {
        let mut whispers = Self {
            down,
            ..Default::default()
        };
        whispers.set(plan);
        whispers
    }

    pub fn allow(&self) -> bool {
        self.plan.allow
    }

    /// The lists or the choice changed. A list for other people is another
    /// whisper: who is spoken to never changes under a held key.
    pub fn set(&mut self, plan: Plan) -> Vec<Act> {
        let mut out = Vec::new();
        for line in std::mem::take(&mut self.lines) {
            if (plan.lists.iter()).any(|l| l.id == line.list.id && l.target == line.list.target) {
                self.lines.push(line);
            } else {
                close(&line.open, &mut out);
            }
        }
        let mut lines = Vec::new();
        for list in &plan.lists {
            let kept = self.lines.iter().position(|l| l.list.id == list.id);
            lines.push(match kept {
                Some(at) => Line {
                    list: list.clone(),
                    ..self.lines.swap_remove(at)
                },
                None => {
                    self.serial += 1;
                    Line {
                        serial: self.serial,
                        list: list.clone(),
                        open: None,
                        due: None,
                        seen: Vec::new(),
                        missing: false,
                    }
                }
            });
        }
        self.lines = lines;
        if !plan.allow {
            for (_, heard) in self.heard.drain() {
                forget(heard.playing, &mut out);
            }
        }
        self.plan = plan;
        out
    }

    /// Out of voice, or never in: the engine and the server have dropped
    /// every whisper themselves.
    pub fn left(&mut self) {
        self.drop_lines();
        self.heard.clear();
        self.told = None;
        self.live = false;
    }

    fn drop_lines(&mut self) {
        for line in &mut self.lines {
            (line.open, line.due, line.missing) = (None, None, false);
            line.seen.clear();
        }
        self.abandon();
        (self.wait, self.tries) = (None, 0);
    }

    /// Whatever the exchange in progress answers is ignored.
    fn abandon(&mut self) {
        if let Some(ask) = self.flight.take().and_then(|flight| flight.ask) {
            self.forgotten.insert(ask);
        }
    }

    /// Keys may have to be pressed again: `voice::Session::let_go`.
    pub fn let_go(&mut self) {
        self.live = false;
    }

    /// The whisper keys held now, as their lists, the last pressed last.
    /// `refusal` is why a press can't whisper now, if so. While any is held
    /// the microphone is kept from the channel, whether or not somebody is
    /// whispered to.
    pub fn keys(&mut self, down: Vec<String>, refusal: Option<String>, scene: &Scene) {
        let pressed = (down.last().filter(|list| !self.down.contains(list))).cloned();
        self.down = down;
        self.live &= !self.down.is_empty();
        let Some(list) = pressed else {
            return;
        };
        let line = self.lines.iter().find(|line| line.list.id == list);
        let why = (scene.refusal.clone().or(refusal)).or_else(|| match line {
            None => Some("That whisper list is gone.".into()),
            Some(line) => nobody(line, scene),
        });
        self.live = why.is_none();
        if let Some(why) = why {
            self.say(why);
        }
    }

    fn say(&mut self, why: String) {
        let seq = REFUSALS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.refused = Some((seq, why));
    }

    /// A held key opens the microphone, as push to talk does.
    pub fn talks(&self) -> bool {
        self.live && !self.down.is_empty()
    }

    fn hold(&self) -> Option<Hold> {
        let list = self.down.last()?;
        let line = self.lines.iter().find(|line| line.list.id == *list);
        let open = line.and_then(|line| line.open.as_ref());
        Some(match open.filter(|_| self.live) {
            Some(open) => Hold::Whisper(open.id),
            None => Hold::Nobody,
        })
    }

    pub fn view(&self, offered: bool, can: bool, from: &[u64]) -> View {
        let to = match self.hold() {
            Some(Hold::Whisper(_)) => self.down.last().cloned(),
            _ => None,
        };
        View {
            offered,
            can,
            from: from.to_vec(),
            to,
            refused: self.refused.clone(),
        }
    }

    /// Brings the lists in line with the server as it is now. Call after
    /// anything that may have changed, and at `next`.
    pub fn step(&mut self, scene: &Scene, now: Instant) -> Vec<Act> {
        let mut out = Vec::new();
        if scene.refusal.is_some() || scene.sender.is_none() {
            // The server has closed them, for the same reason.
            for line in &self.lines {
                if let Some(open) = &line.open {
                    out.push(Act::Engine(Order::Close(open.id)));
                }
            }
            if self.live && scene.refusal.is_some() {
                self.live = false;
            }
            self.drop_lines();
        } else {
            for line in &mut self.lines {
                let (reached, _) = reach(&line.list.target, scene.members, scene.me, scene.afk);
                if line.seen != reached {
                    line.seen = reached;
                    line.change(now);
                }
                if (line.open.as_ref()).is_some_and(|open| open.at + REKEY <= now) {
                    line.due.get_or_insert(now);
                }
            }
            self.ask(now, &mut out);
        }
        let hold = self.hold();
        if hold != self.told {
            self.told = hold;
            out.push(Act::Engine(Order::Hold(hold)));
        }
        out
    }

    /// Asks for the next list that is due, the one whose key is held first.
    fn ask(&mut self, now: Instant, out: &mut Vec<Act>) {
        if self.flight.is_some() || self.wait.is_some_and(|until| until > now) {
            return;
        }
        let held = self.down.last();
        let next = (self.lines.iter_mut())
            .filter(|line| line.due.is_some_and(|due| due <= now))
            .min_by_key(|line| (Some(&line.list.id) != held, line.due));
        if let Some(line) = next {
            line.due = None;
            line.missing = false;
            let mut record = line.list.target.to_json();
            record["op"] = json!("whisper.targets");
            self.flight = Some(Flight {
                line: line.serial,
                ask: None,
                step: Step::Targets,
            });
            out.push(Act::Ask(record));
        }
    }

    /// When `step` has something to do by itself.
    pub fn next(&self) -> Option<Instant> {
        if self.flight.is_some() {
            return None;
        }
        (self.lines.iter())
            .filter_map(|line| {
                let rekey = line.open.as_ref().map(|open| open.at + REKEY);
                [line.due, rekey].into_iter().flatten().min()
            })
            .min()
            .map(|at| self.wait.map_or(at, |wait| at.max(wait)))
    }

    /// The request of the last `Act::Ask`.
    pub fn asked(&mut self, id: u64) {
        if let Some(flight) = &mut self.flight {
            flight.ask = Some(id);
        }
    }

    /// An answer, if it is to one of these. `known` finds a pinned device.
    pub fn reply(
        &mut self,
        event: &Value,
        scene: &Scene,
        known: impl Fn(&str) -> Option<Bundle>,
        now: Instant,
    ) -> Option<Vec<Act>> {
        let re = event["re"].as_u64()?;
        let mut out = Vec::new();
        if self.forgotten.remove(&re) {
            // It opened after all: nobody would close it.
            if event["mediaEpoch"].is_u64() {
                let id = &event["id"];
                out.push(Act::Tell(json!({"op":"whisper.close","whisperId":id})));
            }
            return Some(out);
        }
        let flight = self.flight.take_if(|flight| flight.ask == Some(re))?;
        let serial = flight.line;
        let Some(line) = self.lines.iter_mut().find(|line| line.serial == serial) else {
            // The list was changed or deleted meanwhile.
            self.forgotten.insert(re);
            return self.reply(event, scene, known, now);
        };
        if event["ok"] != true {
            self.refuse(serial, event, now);
            return Some(out);
        }
        match flight.step {
            Step::Targets => {
                let mut devices = Vec::new();
                for item in event["devices"].as_array().into_iter().flatten() {
                    let (Some(user), Some(device)) =
                        (item["userId"].as_u64(), item["deviceId"].as_str())
                    else {
                        continue;
                    };
                    // Named people are chosen here, not by the server.
                    let chosen = match &line.list.target {
                        WhisperTarget::People(users) => users.contains(&user),
                        _ => user != scene.me,
                    };
                    match known(device).filter(|b| b.user_id == user) {
                        Some(bundle) if chosen => devices.push(bundle),
                        Some(_) => {}
                        None => line.missing = true,
                    }
                }
                devices.truncate(WhisperList::MOST_PEOPLE);
                if devices.is_empty() {
                    // Nobody to hold a key: the next one is a new whisper.
                    close(&line.open.take(), &mut out);
                    return Some(out);
                }
                let (Some(offered), Ok(secret)) = (event["id"].as_u64(), e2ee::random::<32>())
                else {
                    self.later(serial, now + LATER);
                    return Some(out);
                };
                let secret = Secret::new(secret);
                let (id, epoch) =
                    (line.open.as_ref()).map_or((offered, 1), |open| (open.id, open.epoch + 1));
                let red = devices.iter().all(|device| {
                    (scene.members.iter())
                        .find(|m| m.id == device.user_id)
                        .is_some_and(|m| m.caps.iter().any(|cap| cap == crate::voice::RED))
                });
                self.flight = Some(Flight {
                    line: serial,
                    ask: None,
                    step: Step::Sealing {
                        secret: secret.clone(),
                        id,
                        epoch,
                        red,
                    },
                });
                out.push(Act::Seal(Seal {
                    serial,
                    id,
                    epoch,
                    secret,
                    devices,
                }));
            }
            Step::Sealing { .. } => {}
            Step::Opening {
                secret,
                id,
                epoch,
                red,
            } => {
                let media = (event["mediaEpoch"].as_u64())
                    .and_then(|media| u32::try_from(media).ok())
                    .filter(|media| *media >= EPOCHS && event["id"] == id);
                let (Some(media_epoch), Some(sender)) = (media, scene.sender) else {
                    close(&line.open.take(), &mut out);
                    self.later(serial, now + LATER);
                    return Some(out);
                };
                line.open = Some(Open { id, epoch, at: now });
                self.tries = 0;
                out.push(Act::Engine(Order::Own {
                    id,
                    sender,
                    epoch: media_epoch,
                    key: e2ee::whisper_key(&secret, sender, media_epoch),
                    red,
                }));
            }
        }
        Some(out)
    }

    fn later(&mut self, serial: u64, at: Instant) {
        if let Some(line) = self.lines.iter_mut().find(|line| line.serial == serial) {
            line.due = Some(at);
        }
    }

    /// A request for a list was refused: when to try again.
    fn refuse(&mut self, serial: u64, event: &Value, now: Instant) {
        let wait = (event["retryAfter"].as_u64())
            .map(|ms| Duration::from_millis(ms.min(600_000)))
            .unwrap_or(LATER);
        match event["error"].as_str().unwrap_or_default() {
            // Someone came or went between the two requests.
            "stale" if self.tries < TRIES => {
                self.tries += 1;
                self.later(serial, now);
            }
            // The whole connection has to wait.
            "slow_down" | "timed_out" => {
                self.wait = Some(now + wait);
                self.later(serial, now + wait);
            }
            // Its seconds are for people.
            "busy" => {
                self.wait = Some(now + LATER);
                self.later(serial, now + LATER);
            }
            error => {
                self.tries = 0;
                let line = self.lines.iter_mut().find(|line| line.serial == serial);
                if let (Some(line), "not_found") = (line, error) {
                    // Closed there: a new one.
                    line.open = None;
                }
                self.later(serial, now + LATER);
            }
        }
    }

    /// The commit for the exchange in progress is made.
    pub fn sealed(&mut self, serial: u64, commit: Option<Value>, now: Instant) -> Vec<Act> {
        let sealing = |flight: &mut Flight| {
            flight.line == serial && matches!(flight.step, Step::Sealing { .. })
        };
        let Some(flight) = self.flight.take_if(sealing) else {
            return Vec::new();
        };
        let Some(line) = self.lines.iter().find(|line| line.serial == serial) else {
            return Vec::new();
        };
        let (
            Some(commit),
            Step::Sealing {
                secret,
                id,
                epoch,
                red,
            },
        ) = (commit, flight.step)
        else {
            self.later(serial, now + LATER);
            return Vec::new();
        };
        let mut record = json!({"op":"whisper.open","commit":commit});
        if line.open.is_some() {
            record["whisperId"] = json!(id);
        }
        self.flight = Some(Flight {
            line: serial,
            ask: None,
            step: Step::Opening {
                secret,
                id,
                epoch,
                red,
            },
        });
        vec![Act::Ask(record)]
    }

    /// `whisper.changed`: who can be reached has changed.
    pub fn changed(&mut self, event: &Value, now: Instant) {
        let open = |line: &&mut Line| {
            line.open
                .as_ref()
                .is_some_and(|open| event["id"] == open.id)
        };
        if let Some(line) = self.lines.iter_mut().find(open) {
            line.change(now);
        }
    }

    /// Devices were pinned: those left out may be known now.
    pub fn trusted(&mut self, now: Instant) {
        for line in self.lines.iter_mut().filter(|line| line.missing) {
            line.missing = false;
            line.change(now);
        }
    }

    /// `whisper.key`: checks who made it, for this device to open. Anything
    /// that is not wholly right is ignored.
    pub fn offered(
        &mut self,
        event: &Value,
        me: u64,
        device: &str,
        known: impl Fn(&str) -> Option<Bundle>,
    ) -> Option<Act> {
        if !self.plan.allow {
            ignored("this person takes no whispers");
            return None;
        }
        let whole = || {
            Some((
                event["id"].as_u64()?,
                event["from"].as_u64()?,
                event["sender"].as_u64()?,
                u32::try_from(event["mediaEpoch"].as_u64()?).ok()?,
                <Commit as serde::Deserialize>::deserialize(&event["commit"]).ok()?,
            ))
        };
        let Some((id, from, sender, media, commit)) = whole() else {
            ignored("it is not whole");
            return None;
        };
        if from == me || media < EPOCHS || commit.channel_id != channel(id) {
            ignored("it is for something else");
            return None;
        }
        if !commit.wraps.iter().any(|wrap| wrap.device == device) {
            ignored("it is not for this device");
            return None;
        }
        let signer = known(&commit.sender).filter(|bundle| bundle.user_id == from);
        if !signer.is_some_and(|signer| commit.verify(e2ee::WHISPER, &signer)) {
            ignored("the device it names did not sign it, or is not known");
            return None;
        }
        let place = (id, commit.sender.clone());
        if self
            .seen
            .get(&place)
            .is_some_and(|last| *last >= commit.epoch)
        {
            ignored("it is an old one");
            return None;
        }
        let first = !self.heard.contains_key(&(from, id));
        if first && self.heard.len() >= HEARD {
            ignored("there are too many");
            return None;
        }
        self.seen.insert(place, commit.epoch);
        while self.seen.len() > SEEN {
            self.seen.pop_first();
        }
        let epoch = commit.epoch;
        (self.heard.entry((from, id)))
            .or_insert(Heard {
                epoch,
                playing: None,
            })
            .epoch = epoch;
        Some(Act::Open(Opening {
            from,
            id,
            sender,
            media,
            commit,
        }))
    }

    /// The commit was opened: its key is used from now, unless the whisper
    /// was closed or had another key meanwhile.
    pub fn opened(&mut self, opening: Opening, secret: Option<Secret>) -> Option<Act> {
        let Opening {
            from,
            id,
            sender,
            media,
            commit,
        } = opening;
        let heard = (self.heard.get_mut(&(from, id))).filter(|h| h.epoch == commit.epoch)?;
        let Some(secret) = secret else {
            ignored("it did not open");
            return None;
        };
        let last = heard.playing.replace((sender, media));
        Some(Act::Engine(Order::Hear {
            user: from,
            sender,
            epoch: media,
            key: e2ee::whisper_key(&secret, sender, media),
            last: last.map(|(_, media)| media),
        }))
    }

    /// `whisper.closed`: nothing more under that whisper's keys.
    pub fn closed(&mut self, event: &Value) -> Vec<Act> {
        let mut out = Vec::new();
        if let (Some(from), Some(id)) = (event["from"].as_u64(), event["id"].as_u64())
            && let Some(heard) = self.heard.remove(&(from, id))
        {
            forget(heard.playing, &mut out);
        }
        out
    }
}

impl Line {
    fn change(&mut self, now: Instant) {
        let at = match &self.open {
            Some(open) => (now + GATHER).max(open.at + SPACING),
            None if self.seen.is_empty() => {
                self.due = None;
                return;
            }
            None => now + GATHER,
        };
        self.due = Some(self.due.map_or(at, |due| due.min(at)));
    }
}

fn nobody(line: &Line, scene: &Scene) -> Option<String> {
    let (reached, _) = reach(&line.list.target, scene.members, scene.me, scene.afk);
    reached.is_empty().then(|| {
        format!(
            "Nobody on \u{201c}{}\u{201d} can be whispered to now.",
            line.list.name
        )
    })
}

fn close(open: &Option<Open>, out: &mut Vec<Act>) {
    if let Some(Open { id, .. }) = open {
        out.push(Act::Engine(Order::Close(*id)));
        out.push(Act::Tell(json!({"op":"whisper.close","whisperId":id})));
    }
}

fn forget(playing: Option<(u64, u32)>, out: &mut Vec<Act>) {
    if let Some((sender, epoch)) = playing {
        out.push(Act::Engine(Order::Forget { sender, epoch }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::e2ee::tests::Raw;

    const ME: u64 = 1;

    fn member(id: u64, channel: Option<&str>, caps: &[&str]) -> Member {
        Member {
            id,
            channel_id: channel.map(Into::into),
            caps: caps.iter().map(|c| c.to_string()).collect(),
            ..Default::default()
        }
    }

    fn list(id: &str, target: WhisperTarget) -> WhisperList {
        WhisperList {
            id: id.into(),
            name: format!("List {id}"),
            target,
        }
    }

    fn plan(lists: &[WhisperList]) -> Plan {
        Plan {
            lists: lists.to_vec(),
            allow: true,
        }
    }

    /// A device's whispers and a stand-in for the server and the others.
    struct Bench {
        whispers: Whispers,
        keys: Raw,
        bundles: Vec<Bundle>,
        members: Vec<Member>,
        refusal: Option<String>,
        now: Instant,
        asked: u64,
        epochs: u32,
        /// The last hold the engine was told.
        hold: Option<Hold>,
        orders: Vec<Order>,
    }

    /// What was asked of the server.
    #[derive(Debug, PartialEq)]
    struct Request(u64, Value);

    impl Bench {
        /// People 2 to 4 are in voice and can be whispered to.
        fn new(plan: Plan) -> Self {
            let (keys, own) = Raw::generate(ME, 1);
            let mut bundles = vec![own];
            bundles.extend((2..=4).map(|id| Raw::generate(id, id as u8).1));
            Self {
                whispers: Whispers::new(plan, Vec::new()),
                keys,
                bundles,
                members: (1..=4)
                    .map(|id| member(id, Some("a"), &["whisper", "voice.red"]))
                    .collect(),
                refusal: None,
                now: Instant::now(),
                asked: 0,
                epochs: 0,
                hold: None,
                orders: Vec::new(),
            }
        }

        fn carry(&mut self, acts: Vec<Act>) -> Vec<Request> {
            let mut sent = Vec::new();
            for act in acts {
                match act {
                    Act::Ask(record) => {
                        self.asked += 1;
                        self.whispers.asked(self.asked);
                        sent.push(Request(self.asked, record));
                    }
                    Act::Tell(record) => sent.push(Request(0, record)),
                    Act::Engine(Order::Hold(hold)) => self.hold = hold,
                    Act::Engine(order) => self.orders.push(order),
                    Act::Seal(seal) => {
                        let Done::Sealed(serial, commit) = seal.run(&self.keys) else {
                            unreachable!()
                        };
                        let acts = self.whispers.sealed(serial, commit, self.now);
                        sent.extend(self.carry(acts));
                    }
                    Act::Open(_) => unreachable!(),
                }
            }
            sent
        }

        fn step(&mut self) -> Vec<Request> {
            let scene = Scene {
                me: ME,
                refusal: self.refusal.clone(),
                members: &self.members,
                afk: Some("afk"),
                sender: Some(77),
            };
            let acts = self.whispers.step(&scene, self.now);
            self.carry(acts)
        }

        fn keys(&mut self, down: &[&str], refusal: Option<&str>) {
            let scene = Scene {
                me: ME,
                refusal: self.refusal.clone(),
                members: &self.members,
                afk: Some("afk"),
                sender: Some(77),
            };
            let down = down.iter().map(|id| id.to_string()).collect();
            self.whispers.keys(down, refusal.map(str::to_owned), &scene);
            assert!(self.step().is_empty());
        }

        fn wait(&mut self, time: Duration) -> Vec<Request> {
            self.now += time;
            self.step()
        }

        fn reply(&mut self, mut reply: Value, re: u64) -> Vec<Request> {
            reply["re"] = json!(re);
            let scene = Scene {
                me: ME,
                refusal: self.refusal.clone(),
                members: &self.members,
                afk: Some("afk"),
                sender: Some(77),
            };
            let bundles = self.bundles.clone();
            let known = |id: &str| bundles.iter().find(|b| b.device_id == id).cloned();
            let acts = (self.whispers)
                .reply(&reply, &scene, known, self.now)
                .expect("an answer to a whisper's request");
            self.carry(acts)
        }

        fn devices(&self, users: &[u64]) -> Value {
            (users.iter())
                .map(|id| {
                    let bundle = self.bundles.iter().find(|b| b.user_id == *id).unwrap();
                    json!({"userId":id,"deviceId":bundle.device_id})
                })
                .collect()
        }

        /// Answers a `whisper.targets` with these people and lets the open
        /// that follows succeed. Gives that request.
        fn open(&mut self, targets: &Request, id: u64, users: &[u64]) -> Value {
            assert_eq!(targets.1["op"], "whisper.targets", "{targets:?}");
            let devices = self.devices(users);
            let sent = self.reply(json!({"ok":true,"id":id,"devices":devices}), targets.0);
            let [Request(re, open)] = &sent[..] else {
                panic!("{sent:?}")
            };
            assert_eq!(open["op"], "whisper.open");
            let id = open["whisperId"].as_u64().unwrap_or(id);
            let media = EPOCHS + self.epochs;
            self.epochs += 1;
            let reply = json!({"ok":true,"id":id,"mediaEpoch":media,"to":users});
            assert!(self.reply(reply, *re).is_empty());
            assert!(self.step().is_empty());
            open.clone()
        }

        fn said(&self) -> Option<&str> {
            self.whispers.refused.as_ref().map(|(_, why)| why.as_str())
        }
    }

    #[test]
    fn who_is_reached_follows_the_servers_rules() {
        let mut members = vec![
            member(ME, Some("a"), &["whisper"]),
            member(5, Some("b"), &["whisper"]),
            member(3, Some("a"), &["voice.red"]),
            member(2, Some("a"), &["whisper"]),
            member(6, Some("afk"), &["whisper"]),
            member(7, None, &["whisper"]),
        ];
        members[1].roles = vec!["crew".into()];
        members[5].roles = vec!["crew".into()];
        let reach = |target| reach(&target, &members, ME, Some("afk"));
        use Unreached::*;
        // Not in the list's order, never this person; 9 isn't connected.
        let people = WhisperTarget::people([9, 6, 5, 3, 2, ME]);
        let skipped = vec![(3, Unsupported), (6, Away), (9, NotInVoice)];
        assert_eq!(reach(people), (vec![2, 5], skipped));
        let role = WhisperTarget::Role("crew".into());
        assert_eq!(reach(role), (vec![5], vec![(7, NotInVoice)]));
        let channel = WhisperTarget::Channel("a".into());
        assert_eq!(reach(channel), (vec![2], vec![(3, Unsupported)]));
        let many: Vec<Member> = (2..60)
            .map(|id| member(id, Some("a"), &["whisper"]))
            .collect();
        let everyone = WhisperTarget::Role("everyone".into());
        let (reached, _) = super::reach(&everyone, &many, ME, None);
        assert_eq!(reached, (2..34).collect::<Vec<u64>>());
    }

    #[test]
    fn a_list_is_open_before_its_key_is_pressed() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2, 3]))]));
        assert!(b.step().is_empty());
        let sent = b.wait(GATHER);
        assert_eq!(sent[0].1, json!({"op":"whisper.targets","users":[2, 3]}));
        let open = b.open(&sent[0], 500, &[2, 3]);
        assert!(open["whisperId"].is_null());
        // Signed as this device, for the whisper offered and both devices.
        let commit: Commit = serde_json::from_value(open["commit"].clone()).unwrap();
        assert!(commit.verify(e2ee::WHISPER, &b.bundles[0]));
        assert_eq!(
            (commit.channel_id.as_str(), commit.epoch),
            ("whisper:500", 1)
        );
        assert_eq!(commit.wraps.len(), 2);
        let [
            Order::Own {
                id: 500,
                sender: 77,
                epoch: EPOCHS,
                red: true,
                ..
            },
        ] = b.orders[..]
        else {
            panic!("no key for the engine")
        };
        // Pressed, there is nothing left to wait for; let go, it is over.
        b.keys(&["x"], None);
        assert_eq!(b.hold, Some(Hold::Whisper(500)));
        assert!(b.whispers.talks() && b.said().is_none());
        assert_eq!(b.whispers.view(true, true, &[]).to.as_deref(), Some("x"));
        b.keys(&[], None);
        assert_eq!(b.hold, None);
        assert!(!b.whispers.talks());
        assert_eq!(b.whispers.view(true, true, &[]).to, None);
    }

    #[test]
    fn a_new_key_is_made_after_half_an_hour_and_when_who_is_reached_changes() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2, 3, 4]))]));
        b.members[3].channel_id = None;
        b.step();
        let sent = b.wait(GATHER);
        b.open(&sent[0], 500, &[2, 3]);
        assert_eq!(b.whispers.next(), Some(b.now + REKEY));
        let sent = b.wait(REKEY);
        // The id offered with the next targets is not the whisper's.
        let open = b.open(&sent[0], 501, &[2, 3]);
        assert_eq!(
            (&open["whisperId"], &open["commit"]["epoch"]),
            (&json!(500), &json!(2))
        );
        assert_eq!(open["commit"]["channelId"], "whisper:500");
        // Someone joins voice: soon, though not within seconds of the last.
        b.members[3].channel_id = Some("b".into());
        assert!(b.step().is_empty());
        b.whispers.changed(&json!({"id":500}), b.now);
        assert!(b.wait(GATHER).is_empty());
        let sent = b.wait(SPACING);
        assert_eq!(sent.len(), 1);
        let open = b.open(&sent[0], 502, &[2, 3, 4]);
        assert_eq!(open["commit"]["epoch"], 3);
        // One who reconnected looks the same here; the server says so.
        assert!(b.wait(SPACING).is_empty());
        b.whispers.changed(&json!({"id":999}), b.now);
        assert!(b.wait(GATHER).is_empty());
        b.whispers.changed(&json!({"id":500}), b.now);
        let sent = b.wait(GATHER);
        // All gone since: the whisper is closed, for want of anyone to key.
        for m in &mut b.members[1..] {
            m.channel_id = None;
        }
        let sent = b.reply(json!({"ok":true,"id":503,"devices":[]}), sent[0].0);
        assert_eq!(sent[0].1, json!({"op":"whisper.close","whisperId":500}));
        assert!(matches!(b.orders.last(), Some(Order::Close(500))));
        assert!(b.wait(REKEY).is_empty());
        // The first to be back starts a new one.
        b.members[1].channel_id = Some("a".into());
        b.step();
        let sent = b.wait(GATHER);
        let open = b.open(&sent[0], 504, &[2]);
        assert!(open["whisperId"].is_null() && open["commit"]["epoch"] == 1);
    }

    #[test]
    fn someone_cut_from_a_list_is_never_spoken_to_under_the_old_key() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2, 3]))]));
        b.step();
        let sent = b.wait(GATHER);
        b.open(&sent[0], 500, &[2, 3]);
        b.keys(&["x"], None);
        // The list is edited while its key is held.
        let acts = b
            .whispers
            .set(plan(&[list("x", WhisperTarget::people([2]))]));
        assert!(matches!(acts[0], Act::Engine(Order::Close(500))));
        let sent = b.carry(acts);
        assert_eq!(sent[0].1, json!({"op":"whisper.close","whisperId":500}));
        b.step();
        assert_eq!(b.hold, Some(Hold::Nobody));
        // The new whisper takes over under the same press.
        let sent = b.wait(GATHER);
        assert_eq!(sent[0].1["users"], json!([2]));
        b.open(&sent[0], 501, &[2]);
        assert_eq!(b.hold, Some(Hold::Whisper(501)));
        // A new name or another list's key changes nothing.
        let mut renamed = list("x", WhisperTarget::people([2]));
        renamed.name = "Renamed".into();
        let more = [list("y", WhisperTarget::people([3])), renamed];
        assert!(b.whispers.set(plan(&more)).is_empty());
        b.step();
        assert_eq!(b.hold, Some(Hold::Whisper(501)));
    }

    #[test]
    fn a_list_edited_while_it_opens_is_closed_again() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2, 3]))]));
        b.step();
        let sent = b.wait(GATHER);
        let devices = b.devices(&[2, 3]);
        let sent = b.reply(json!({"ok":true,"id":500,"devices":devices}), sent[0].0);
        b.whispers.set(plan(&[]));
        let opened = json!({"ok":true,"id":500,"mediaEpoch":EPOCHS,"to":[2, 3]});
        let sent = b.reply(opened, sent[0].0);
        assert_eq!(sent[0].1, json!({"op":"whisper.close","whisperId":500}));
        assert!(b.orders.is_empty());
    }

    #[test]
    fn a_held_key_with_nobody_to_whisper_to_keeps_the_microphone_from_the_channel() {
        let mut b = Bench::new(plan(&[
            list("x", WhisperTarget::people([2])),
            list("y", WhisperTarget::people([9])),
        ]));
        b.step();
        let sent = b.wait(GATHER);
        b.open(&sent[0], 500, &[2]);
        // Nobody of a list is there, or the list is gone.
        for (list, why) in [("y", "Nobody on"), ("z", "is gone")] {
            b.keys(&[list], None);
            assert_eq!(b.hold, Some(Hold::Nobody));
            assert!(!b.whispers.talks() && b.said().unwrap().contains(why));
            b.keys(&[], None);
        }
        // Muted at the press.
        b.keys(&["x"], Some("Unmute to whisper."));
        assert_eq!(b.said(), Some("Unmute to whisper."));
        assert_eq!(b.hold, Some(Hold::Nobody));
        b.keys(&[], None);
        // A mute, a move or a lost group meanwhile lets go: pressed again it
        // works again, and until it is up nothing goes to the channel.
        b.keys(&["x"], None);
        assert_eq!(b.hold, Some(Hold::Whisper(500)));
        b.whispers.let_go();
        b.step();
        assert_eq!(b.hold, Some(Hold::Nobody));
        b.keys(&["x"], None);
        assert_eq!(b.hold, Some(Hold::Nobody));
        b.keys(&[], None);
        assert_eq!(b.hold, None);
        b.keys(&["x"], None);
        assert_eq!(b.hold, Some(Hold::Whisper(500)));
        // Two keys: the last pressed counts, then the one still down.
        b.keys(&["x", "y"], None);
        assert_eq!(b.hold, Some(Hold::Nobody));
        b.keys(&[], None);
        // A connection that opens with a key down knows it is.
        let mut next = Bench::new(plan(&[list("x", WhisperTarget::people([2]))]));
        next.whispers = Whispers::new(plan(&[]), vec!["x".into()]);
        next.step();
        assert_eq!(next.hold, Some(Hold::Nobody));
        assert!(!next.whispers.talks());
        next.keys(&[], None);
        assert_eq!(next.hold, None);
    }

    #[test]
    fn a_lost_right_or_a_time_out_ends_whispers_until_it_is_back() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2]))]));
        b.step();
        let sent = b.wait(GATHER);
        b.open(&sent[0], 500, &[2]);
        b.keys(&["x"], None);
        b.refusal = Some("You are timed out and can't whisper for now.".into());
        // The server closed it by itself.
        assert!(b.step().is_empty());
        assert!(matches!(b.orders.last(), Some(Order::Close(500))));
        assert_eq!(b.hold, Some(Hold::Nobody));
        assert!(b.wait(REKEY).is_empty() && b.whispers.next().is_none());
        b.keys(&[], None);
        b.keys(&["x"], Some("Unmute to whisper."));
        assert_eq!(b.said(), b.refusal.as_deref());
        b.keys(&[], None);
        b.refusal = None;
        b.step();
        let sent = b.wait(GATHER);
        let open = b.open(&sent[0], 501, &[2]);
        assert!(open["whisperId"].is_null());
    }

    #[test]
    fn refusals_are_tried_again_when_the_server_says() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2]))]));
        b.step();
        let mut sent = b.wait(GATHER);
        // Someone came or went between the two requests, again and again.
        for _ in 0..TRIES {
            let devices = b.devices(&[2]);
            let open = b.reply(json!({"ok":true,"id":500,"devices":devices}), sent[0].0);
            b.reply(json!({"ok":false,"error":"stale"}), open[0].0);
            sent = b.step();
            assert_eq!(sent[0].1["op"], "whisper.targets");
        }
        b.reply(json!({"ok":false,"error":"stale"}), sent[0].0);
        assert!(b.step().is_empty());
        let sent = b.wait(LATER);
        let slow = json!({"ok":false,"error":"slow_down","retryAfter":40_000});
        b.reply(slow, sent[0].0);
        assert_eq!(b.whispers.next(), Some(b.now + Duration::from_secs(40)));
        assert!(b.wait(Duration::from_secs(39)).is_empty());
        let sent = b.wait(Duration::from_secs(1));
        b.open(&sent[0], 502, &[2]);
        // Closed at the server without a word: a new one instead.
        let sent = b.wait(REKEY);
        let devices = b.devices(&[2]);
        let open = b.reply(json!({"ok":true,"id":503,"devices":devices}), sent[0].0);
        assert_eq!(open[0].1["whisperId"], 502);
        b.reply(json!({"ok":false,"error":"not_found"}), open[0].0);
        let sent = b.wait(LATER);
        assert!(b.open(&sent[0], 504, &[2])["whisperId"].is_null());
    }

    #[test]
    fn keys_go_only_to_chosen_people_whose_devices_are_known() {
        let mut b = Bench::new(plan(&[list("x", WhisperTarget::people([2, 3]))]));
        let late = b.bundles.remove(2);
        b.step();
        let sent = b.wait(GATHER);
        // The server names 4, who isn't on the list, a device it says is
        // 3's but is 4's, and one never seen.
        let mut devices = b.devices(&[2, 4]);
        let mut wrong = devices[1].clone();
        wrong["userId"] = json!(3);
        let theirs = json!({"userId":3,"deviceId":late.device_id});
        devices.as_array_mut().unwrap().extend([wrong, theirs]);
        let open = b.reply(json!({"ok":true,"id":500,"devices":devices}), sent[0].0);
        let to = |open: &Value| -> Vec<String> {
            (open["commit"]["wraps"].as_array().unwrap().iter())
                .map(|w| w["device"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(to(&open[0].1), [b.bundles[1].device_id.clone()]);
        let opened = json!({"ok":true,"id":500,"mediaEpoch":EPOCHS,"to":[2]});
        b.reply(opened, open[0].0);
        // Known now: they get the next key.
        b.bundles.push(late);
        b.whispers.trusted(b.now);
        let sent = b.wait(SPACING);
        assert_eq!(to(&b.open(&sent[0], 501, &[2, 3])).len(), 2);
    }

    /// Someone who whispers here.
    struct Caller {
        keys: Raw,
        bundle: Bundle,
        secret: [u8; 32],
    }

    impl Caller {
        fn new(user: u64) -> Self {
            let (keys, bundle) = Raw::generate(user, user as u8);
            Self {
                keys,
                bundle,
                secret: [user as u8; 32],
            }
        }

        fn event(&self, id: u64, epoch: u64, media: u32, to: &Bundle) -> Value {
            let name = channel(id);
            let commit = Commit::create(
                &self.keys,
                e2ee::WHISPER,
                &name,
                epoch,
                &self.secret,
                &[to],
                1,
            );
            json!({"event":"whisper.key","id":id,"from":self.bundle.user_id,"sender":9,
                "mediaEpoch":media,"commit":commit.unwrap()})
        }
    }

    #[test]
    fn a_key_is_used_only_when_all_of_it_is_right() {
        let (raw, own) = Raw::generate(ME, 1);
        let (ana, ben) = (Caller::new(2), Caller::new(3));
        let pins = [own.clone(), ana.bundle.clone(), ben.bundle.clone()];
        let known = |id: &str| pins.iter().find(|b| b.device_id == id).cloned();
        let mut w = Whispers::default();
        let offered = |w: &mut Whispers, event: &Value| w.offered(event, ME, &own.device_id, known);
        let good = ana.event(500, 1, EPOCHS, &own);

        // Someone else's name on it, or a device nobody here knows.
        let changed = |path: &str, value: Value| {
            let mut event = good.clone();
            *event.pointer_mut(path).unwrap() = value;
            event
        };
        let stranger = Caller::new(2);
        let mut forged = ben.event(500, 1, EPOCHS, &own);
        forged["from"] = json!(2);
        let mut posed = ben.event(500, 1, EPOCHS, &own);
        posed["commit"]["sender"] = good["commit"]["sender"].clone();
        let mut text = good.clone();
        let commit = Commit::create(
            &ana.keys,
            e2ee::TEXT,
            "whisper:500",
            1,
            &[2; 32],
            &[&own],
            1,
        )
        .unwrap();
        text["commit"] = json!(commit);
        for bad in [
            changed("/from", json!(3)),
            changed("/from", json!(ME)),
            // For another whisper, a channel's epoch, and signed parts changed.
            changed("/id", json!(501)),
            changed("/mediaEpoch", json!(7)),
            changed("/commit/epoch", json!(2)),
            changed("/commit/createdAt", json!(2)),
            changed(
                "/commit/sig",
                ben.event(500, 1, EPOCHS, &own)["commit"]["sig"].clone(),
            ),
            changed("/commit/wraps/0/ct", json!("AA")),
            // Not for this device, or not whole.
            ana.event(500, 1, EPOCHS, &ben.bundle),
            changed("/commit", json!("junk")),
            changed("/sender", json!(null)),
            forged,
            posed,
            text,
            stranger.event(500, 1, EPOCHS, &own),
        ] {
            assert!(offered(&mut w, &bad).is_none(), "{bad}");
        }
        assert!(w.heard.is_empty() && w.seen.is_empty());

        let open = |act: Option<Act>| match act {
            Some(Act::Open(opening)) => match opening.run(&raw) {
                Done::Opened(opening, secret) => (opening, secret),
                Done::Sealed(..) => unreachable!(),
            },
            _ => panic!("refused"),
        };
        let (opening, secret) = open(offered(&mut w, &good));
        let Some(Act::Engine(Order::Hear {
            user,
            sender,
            epoch,
            key,
            last,
        })) = w.opened(opening, secret)
        else {
            panic!("no key")
        };
        assert_eq!((user, sender, epoch, last), (2, 9, EPOCHS, None));
        assert_eq!(*key, *e2ee::whisper_key(&ana.secret, 9, EPOCHS));
        // The next takes its place; the old one sent again does nothing.
        let next = ana.event(500, 2, EPOCHS + 1, &own);
        let (opening, secret) = open(offered(&mut w, &next));
        let Some(Act::Engine(Order::Hear { last, .. })) = w.opened(opening, secret) else {
            panic!("no key")
        };
        assert_eq!(last, Some(EPOCHS));
        assert!(offered(&mut w, &good).is_none());
        // Another person can't close it, and once closed it stays so.
        assert!(w.closed(&json!({"id":500,"from":3})).is_empty());
        let acts = w.closed(&json!({"id":500,"from":2}));
        let [Act::Engine(Order::Forget { sender: 9, epoch })] = acts[..] else {
            panic!("still heard")
        };
        assert_eq!(epoch, EPOCHS + 1);
        assert!(offered(&mut w, &next).is_none());
        // Closed while its key was being opened: never used.
        let (opening, secret) = open(offered(&mut w, &ana.event(510, 1, EPOCHS + 2, &own)));
        w.closed(&json!({"id":510,"from":2}));
        assert!(w.opened(opening, secret).is_none());
    }

    #[test]
    fn a_person_who_takes_no_whispers_uses_no_key() {
        let (raw, own) = Raw::generate(ME, 1);
        let ana = Caller::new(2);
        let known = |id: &str| (id == ana.bundle.device_id).then(|| ana.bundle.clone());
        let mut w = Whispers::default();
        let Some(Act::Open(opening)) =
            w.offered(&ana.event(500, 1, EPOCHS, &own), ME, &own.device_id, known)
        else {
            panic!("refused")
        };
        let Done::Opened(opening, secret) = opening.run(&raw) else {
            unreachable!()
        };
        assert!(w.opened(opening, secret).is_some());
        // Turned off, what is heard now stops too.
        let none = Plan {
            allow: false,
            ..Default::default()
        };
        assert!(matches!(
            w.set(none)[..],
            [Act::Engine(Order::Forget { .. })]
        ));
        let next = ana.event(501, 1, EPOCHS + 1, &own);
        assert!(w.offered(&next, ME, &own.device_id, known).is_none());
        w.set(Plan::default());
        assert!(w.offered(&next, ME, &own.device_id, known).is_some());
    }
}
