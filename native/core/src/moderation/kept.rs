//! The Server log kept on this computer, when the person asks for it
//! ([`Keep`]): one file per server and account in a folder of the profile.
//!
//! The lines are the ones the Server log shows, never the server's messages.
//! They are sealed with a key of their own (AES-256-GCM), and that key is
//! sealed under the operating system's protection like the profile's other
//! private files. So adding a line appends one sealed record, without asking
//! the keyring again or writing the file anew. A record cut short by a crash
//! is dropped the next time the file is opened.
//!
//! Everything here runs on one thread of its own; the session and the window
//! only send it work. 1.9.0 and earlier know nothing of the folder and leave
//! it alone, as they do the setting (`settings.rs` keeps what it doesn't
//! know).
use super::log::{LogEntry, LogKind, LogWho, RECONNECTING, ServerLog, icon};
use crate::{
    e2ee::{decrypt, encrypt},
    migration::{NativeProfile, exists, read, write_sealed},
    vault::Vault,
};
use aws_lc_rs::{digest, rand};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, ErrorKind, Seek, SeekFrom, Write},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

const SETTING: &str = "serverLogKeep";
const FOLDER: &str = "native-server-logs-v1";
const KEY: &str = "key.sealed";
const DOMAIN: &[u8] = b"au.invid.desktop:native-server-log:v1";
/// The most lines kept for one server, whatever the setting: the oldest go.
pub const MAX_LINES: usize = 20_000;
/// How far past it a file grows before it is written anew.
const SLACK: usize = 1_000;
/// Lines sealed together when several are written at once.
const BATCH: usize = 200;
const NONCE: usize = 12;
const TAG: usize = 16;
const MAX_RECORD: usize = 1024 * 1024;
/// How often lines are looked at for having grown too old.
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);
/// How long quitting waits for lines still being written.
const STOP_WITHIN: Duration = Duration::from_secs(2);
const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// How long the Server log is kept on this computer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keep {
    AllTime,
    /// Nothing is saved: the log lasts as long as the connection.
    #[default]
    OnConnection,
    Days7,
    Days14,
    Days30,
}

impl Keep {
    /// In the order the setting lists them.
    pub const ALL: [Self; 5] = [
        Self::AllTime,
        Self::OnConnection,
        Self::Days7,
        Self::Days14,
        Self::Days30,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AllTime => "Keep All time",
            Self::OnConnection => "On Connection",
            Self::Days7 => "7 Days",
            Self::Days14 => "14 Days",
            Self::Days30 => "30 Days",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::AllTime => "all",
            Self::OnConnection => "connection",
            Self::Days7 => "7",
            Self::Days14 => "14",
            Self::Days30 => "30",
        }
    }

    /// Whether anything is saved.
    pub fn saves(self) -> bool {
        self != Self::OnConnection
    }

    /// The oldest time still kept, in ms.
    fn since(self, now: u64) -> u64 {
        let days = match self {
            Self::AllTime | Self::OnConnection => return 0,
            Self::Days7 => 7,
            Self::Days14 => 14,
            Self::Days30 => 30,
        };
        now.saturating_sub(days * DAY_MS)
    }
}

/// A line read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedLine {
    pub entry: LogEntry,
    /// From the connection open now, rather than an earlier one.
    pub current: bool,
}

/// Whose log: a server's as one account sees it. Hashed, so that file names
/// tell neither.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Slot(String);

pub(crate) fn hashed(text: &str) -> String {
    let digest = digest::digest(&digest::SHA256, text.as_bytes());
    (digest.as_ref()[..16].iter())
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Slot {
    fn new(server: &str, account: u64) -> Self {
        let whose = hashed(&format!("{server}\0{account}"));
        Self(format!("{}-{whose}.log", hashed(server)))
    }
}

fn of_server(file: &str, server: &str) -> bool {
    file.strip_prefix(&hashed(server))
        .is_some_and(|rest| rest.starts_with('-'))
}

/// One saved line, by short names: thousands are read at once.
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Line {
    /// The connection it is from, and its number there.
    #[serde(rename = "c")]
    connection: u64,
    #[serde(rename = "q")]
    seq: u64,
    #[serde(rename = "t")]
    at: u64,
    #[serde(rename = "k")]
    kind: LogKind,
    #[serde(rename = "i")]
    icon: String,
    #[serde(rename = "w", default, skip_serializing_if = "Option::is_none")]
    who: Option<(u64, String)>,
    #[serde(rename = "x")]
    text: String,
}

impl Line {
    fn new(connection: u64, e: &LogEntry) -> Self {
        Self {
            connection,
            seq: e.seq,
            at: e.at,
            kind: e.kind,
            icon: e.icon.to_owned(),
            who: e.who.as_ref().map(|w| (w.id, w.name.clone())),
            text: e.text.clone(),
        }
    }

    fn entry(self) -> LogEntry {
        LogEntry {
            seq: self.seq,
            at: self.at,
            kind: self.kind,
            icon: icon(&self.icon),
            who: self.who.map(|(id, name)| LogWho { id, name }),
            text: self.text,
        }
    }
}

type Key = Zeroizing<[u8; 32]>;

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    rand::fill(&mut bytes).map_err(|_| io::Error::other("randomness unavailable"))?;
    Ok(bytes)
}

/// The key the files are sealed with, made when there is none.
fn profile_key(folder: &Vault) -> io::Result<Key> {
    let path = folder.join(KEY);
    if exists(&path)? {
        let plain = folder.unseal(&mut read(&path)?, DOMAIN)?;
        let key = plain[..].try_into().map_err(|_| ErrorKind::InvalidData)?;
        return Ok(Zeroizing::new(key));
    }
    let key = Zeroizing::new(random::<32>()?);
    let mut plain = Zeroizing::new(key.to_vec());
    let sealed = folder.seal(&mut plain, DOMAIN)?;
    write_sealed(folder, KEY, &sealed)?;
    Ok(key)
}

/// Each record is its length, a nonce and the sealed lines. The file's name
/// is authenticated, so one server's lines never read as another's.
fn sealed(key: &Key, slot: &Slot, lines: &[Line]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    for batch in lines.chunks(BATCH) {
        let plain = Zeroizing::new(serde_json::to_vec(batch).map_err(|_| ErrorKind::InvalidData)?);
        let nonce = random::<NONCE>()?;
        let body = encrypt(key, nonce, &plain, slot.0.as_bytes())
            .map_err(|_| io::Error::other("sealing failed"))?;
        out.extend_from_slice(&((NONCE + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&body);
    }
    Ok(out)
}

/// The lines of a file, and how much of it is whole records.
fn opened(key: &Key, slot: &Slot, bytes: &[u8]) -> (Vec<Line>, u64) {
    let (mut lines, mut rest) = (Vec::new(), bytes);
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let length = u32::from_le_bytes(*length) as usize;
        if !(NONCE + TAG..=MAX_RECORD).contains(&length) || length > after.len() {
            break;
        }
        let (record, next) = after.split_at(length);
        // One that doesn't open is passed over; those after it still count.
        if let Ok(plain) = decrypt(key, &record[..NONCE], &record[NONCE..], slot.0.as_bytes())
            && let Ok(batch) = serde_json::from_slice::<Vec<Line>>(&plain)
        {
            lines.extend(batch);
        }
        rest = next;
    }
    (lines, (bytes.len() - rest.len()) as u64)
}

/// What is known of a file without reading it again.
#[derive(Clone, Copy, Debug)]
struct Meta {
    length: u64,
    lines: usize,
    oldest: u64,
}

impl Meta {
    fn of(lines: &[Line], length: u64) -> Self {
        Self {
            length,
            lines: lines.len(),
            oldest: lines.iter().map(|l| l.at).min().unwrap_or(u64::MAX),
        }
    }
}

/// The log of the connection open now.
struct Current {
    slot: Slot,
    /// `ServerLog::source`, and the number saved with its lines: sources
    /// start again with the app.
    source: u64,
    connection: u64,
    log: ServerLog,
    /// Lines up to this one were saved, or cleared.
    saved: u64,
    /// Lines up to this one were cleared, and are never saved again.
    cleared: u64,
    ended: bool,
}

struct Store {
    folder: Vault,
    keep: Keep,
    /// The person chose `keep`, rather than it being the default or the
    /// settings not opening.
    chosen: bool,
    make_key: fn(&Vault) -> io::Result<Key>,
    key: Option<Key>,
    /// The key couldn't be had: not asked for again until the next
    /// connection or a change of the setting, as asking may put up the
    /// keyring's prompt.
    refused: bool,
    files: HashMap<Slot, Meta>,
    current: Option<Current>,
    changes: Arc<AtomicU64>,
}

impl Store {
    fn new(root: &Vault, keep: Option<Keep>, make_key: fn(&Vault) -> io::Result<Key>) -> Self {
        Self {
            folder: root.within(FOLDER),
            keep: keep.unwrap_or_default(),
            chosen: keep.is_some(),
            make_key,
            key: None,
            refused: false,
            files: HashMap::new(),
            current: None,
            changes: Default::default(),
        }
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::Relaxed);
    }

    fn key(&mut self) -> io::Result<Key> {
        if let Some(key) = &self.key {
            return Ok(key.clone());
        }
        if self.refused {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let key = self
            .make_folder()
            .and_then(|()| (self.make_key)(&self.folder));
        match key {
            Ok(key) => {
                self.key = Some(key.clone());
                Ok(key)
            }
            Err(error) => {
                self.refused = true;
                Err(error)
            }
        }
    }

    fn make_folder(&self) -> io::Result<()> {
        if exists(&self.folder)? {
            return Ok(());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&self.folder)
        }
        #[cfg(not(unix))]
        fs::create_dir(&self.folder)
    }

    /// The files here, by name.
    fn slots(&self) -> io::Result<Vec<Slot>> {
        if !exists(&self.folder)? {
            return Ok(Vec::new());
        }
        let mut found = Vec::new();
        for file in fs::read_dir(&self.folder)? {
            if let Ok(name) = file?.file_name().into_string()
                && name.ends_with(".log")
            {
                found.push(Slot(name));
            }
        }
        Ok(found)
    }

    fn read(&mut self, slot: &Slot) -> io::Result<Vec<Line>> {
        let path = self.folder.join(&slot.0);
        if !exists(&path)? {
            self.files.insert(slot.clone(), Meta::of(&[], 0));
            return Ok(Vec::new());
        }
        let key = self.key()?;
        let (lines, length) = opened(&key, slot, &read(&path)?);
        self.files.insert(slot.clone(), Meta::of(&lines, length));
        Ok(lines)
    }

    /// Replaces a file, or removes it with no lines left. The old one stays
    /// until the new one is whole.
    fn rewrite(&mut self, slot: &Slot, lines: &[Line]) -> io::Result<()> {
        if lines.is_empty() {
            return self.remove(slot);
        }
        let bytes = sealed(&self.key()?, slot, lines)?;
        write_sealed(&self.folder, &slot.0, &bytes)?;
        (self.files).insert(slot.clone(), Meta::of(lines, bytes.len() as u64));
        Ok(())
    }

    fn remove(&mut self, slot: &Slot) -> io::Result<()> {
        self.files.remove(slot);
        match fs::remove_file(self.folder.join(&slot.0)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn append(&mut self, slot: &Slot, lines: &[Line]) -> io::Result<()> {
        let key = self.key()?;
        let meta = match self.files.get(slot) {
            Some(meta) => *meta,
            None => {
                self.read(slot)?;
                self.files[slot]
            }
        };
        let bytes = sealed(&key, slot, lines)?;
        let path = self.folder.join(&slot.0);
        let new = !exists(&path)?;
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path)?;
        // A record cut short goes before another follows it.
        file.set_len(meta.length)?;
        file.seek(SeekFrom::Start(meta.length))?;
        file.write_all(&bytes)?;
        file.sync_data()?;
        #[cfg(unix)]
        if new {
            fs::File::open(&self.folder)?.sync_all()?;
        }
        #[cfg(not(unix))]
        let _ = new;
        let added = Meta::of(lines, bytes.len() as u64);
        let meta = Meta {
            length: meta.length + added.length,
            lines: meta.lines + added.lines,
            oldest: meta.oldest.min(added.oldest),
        };
        self.files.insert(slot.clone(), meta);
        // Windows doesn't replace a file that is still open.
        drop(file);
        if meta.lines > MAX_LINES + SLACK {
            // The new lines are saved whether or not this works: failing here
            // would save them again. It is tried again with the next ones.
            let _ = self.trim(slot);
        }
        Ok(())
    }

    /// Drops the oldest lines past the most kept.
    fn trim(&mut self, slot: &Slot) -> io::Result<()> {
        let mut all = self.read(slot)?;
        all.drain(..all.len().saturating_sub(MAX_LINES));
        self.rewrite(slot, &all)
    }

    /// The log as it stands: what is new in it is saved.
    fn follow(&mut self, slot: Slot, log: ServerLog, ended: bool, now: u64) {
        match &mut self.current {
            Some(c) if c.slot == slot && c.source == log.source => {
                c.log = log;
                c.ended = ended;
            }
            _ => {
                self.refused = false;
                self.current = Some(Current {
                    slot,
                    source: log.source,
                    connection: random().map_or(now, u64::from_le_bytes),
                    log,
                    saved: 0,
                    cleared: 0,
                    ended,
                });
            }
        }
        self.save_current(now);
    }

    fn save_current(&mut self, now: u64) {
        let Some(c) = self.current.as_ref().filter(|_| self.keep.saves()) else {
            return;
        };
        let since = self.keep.since(now);
        let entries = &c.log.entries;
        // "Reconnecting (attempt 2)" still changes until a line follows it.
        let waiting = (entries.back())
            .filter(|e| !c.ended && e.icon == RECONNECTING)
            .map(|e| e.seq);
        let fresh: Vec<&LogEntry> = (entries.iter())
            .filter(|e| e.seq > c.saved && Some(e.seq) != waiting)
            .collect();
        let Some(last) = fresh.last().map(|e| e.seq) else {
            return;
        };
        let lines: Vec<Line> = (fresh.into_iter())
            .filter(|e| e.at >= since)
            .map(|e| Line::new(c.connection, e))
            .collect();
        let slot = c.slot.clone();
        // What can't be written stays to be tried with the next line.
        if (lines.is_empty() || self.append(&slot, &lines).is_ok())
            && let Some(c) = &mut self.current
        {
            c.saved = last;
        }
    }

    /// The saved lines of a server, oldest first.
    fn load(&mut self, slot: &Slot, now: u64) -> io::Result<Vec<SavedLine>> {
        if !self.keep.saves() {
            return Ok(Vec::new());
        }
        let since = self.keep.since(now);
        let mut lines = self.read(slot)?;
        lines.retain(|l| l.at >= since);
        lines.drain(..lines.len().saturating_sub(MAX_LINES));
        let open = (self.current.as_ref())
            .filter(|c| c.slot == *slot)
            .map(|c| c.connection);
        Ok(lines
            .into_iter()
            .map(|l| SavedLine {
                current: Some(l.connection) == open,
                entry: l.entry(),
            })
            .collect())
    }

    /// Deletes the lines too old to keep; all of them where the person
    /// chose to save none.
    fn prune(&mut self, now: u64) -> io::Result<()> {
        if !self.keep.saves() {
            return if self.chosen {
                self.clear_all()
            } else {
                Ok(())
            };
        }
        let since = self.keep.since(now);
        if since == 0 {
            return Ok(());
        }
        let mut result = Ok(());
        for slot in self.slots()? {
            if (self.files.get(&slot)).is_some_and(|m| m.oldest >= since) {
                continue;
            }
            // One file failing leaves the others to be done.
            let done = self.read(&slot).and_then(|mut lines| {
                let before = lines.len();
                lines.retain(|l| l.at >= since);
                // A file none of which opens says nothing of its age: it goes.
                if lines.len() < before || lines.is_empty() {
                    self.rewrite(&slot, &lines)?;
                    self.changed();
                }
                Ok(())
            });
            result = result.and(done);
        }
        result
    }

    fn set_keep(&mut self, keep: Keep, now: u64) -> io::Result<()> {
        (self.keep, self.chosen, self.refused) = (keep, true, false);
        let done = self.prune(now);
        self.save_current(now);
        self.changed();
        done
    }

    fn clear_all(&mut self) -> io::Result<()> {
        self.files.clear();
        self.key = None;
        if let Some(c) = &mut self.current {
            // Kept again if saving is turned back on.
            c.saved = c.cleared;
        }
        match fs::remove_dir_all(&self.folder) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn clear(&mut self, slot: &Slot) -> io::Result<()> {
        if let Some(c) = self.current.as_mut().filter(|c| c.slot == *slot) {
            c.cleared = c.log.entries.back().map_or(0, |e| e.seq);
            c.saved = c.cleared;
        }
        let done = self.remove(slot);
        self.changed();
        done
    }

    /// Deletes the logs of servers other than these, which are all those
    /// saved: what a removal didn't get to.
    fn sweep(&mut self, servers: &[String]) -> io::Result<()> {
        for slot in self.slots()? {
            if !servers.iter().any(|id| of_server(&slot.0, id)) {
                self.clear(&slot)?;
            }
        }
        Ok(())
    }

    /// Deletes every account's log of a server.
    fn forget(&mut self, server: &str) -> io::Result<()> {
        for slot in self.slots()? {
            if of_server(&slot.0, server) {
                self.clear(&slot)?;
            }
        }
        Ok(())
    }
}

type Reply<T> = Result<T, ErrorKind>;
type Answer<T> = oneshot::Sender<Reply<T>>;

enum Job {
    Follow(Slot, ServerLog, bool),
    Load(Slot, Answer<Vec<SavedLine>>),
    Keep(Keep, Answer<()>),
    Clear(Slot, Answer<()>),
    Forget(String),
    Sweep(Vec<String>),
    Stop(mpsc::Sender<()>),
}

/// The thread that reads and writes the logs. Cheap to clone.
#[derive(Clone)]
pub(crate) struct Logs {
    jobs: mpsc::Sender<Job>,
    changes: Arc<AtomicU64>,
}

fn now_ms() -> u64 {
    super::log::now_ms()
}

impl Logs {
    fn start(mut store: Store) -> Self {
        let (jobs, work) = mpsc::channel();
        let changes = store.changes.clone();
        // Without the thread nothing is saved: every request then fails.
        let _ = std::thread::Builder::new()
            .name("server-log".into())
            .spawn(move || {
                // What fails to be deleted is tried again within the hour.
                let _ = store.prune(now_ms());
                let mut pruned = now_ms();
                loop {
                    let job = work.recv_timeout(PRUNE_EVERY);
                    let now = now_ms();
                    let plain = |r: io::Result<()>| r.map_err(|e| e.kind());
                    match job {
                        Ok(Job::Follow(slot, log, ended)) => store.follow(slot, log, ended, now),
                        Ok(Job::Load(slot, answer)) => {
                            let _ = answer.send(store.load(&slot, now).map_err(|e| e.kind()));
                        }
                        Ok(Job::Keep(keep, answer)) => {
                            let _ = answer.send(plain(store.set_keep(keep, now)));
                        }
                        Ok(Job::Clear(slot, answer)) => {
                            let _ = answer.send(plain(store.clear(&slot)));
                        }
                        Ok(Job::Forget(server)) => {
                            let _ = store.forget(&server);
                        }
                        Ok(Job::Sweep(servers)) => {
                            let _ = store.sweep(&servers);
                        }
                        Ok(Job::Stop(done)) => {
                            let _ = done.send(());
                            return;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                    if now.abs_diff(pruned) >= PRUNE_EVERY.as_millis() as u64 {
                        let _ = store.prune(now);
                        pruned = now;
                    }
                }
            });
        Self { jobs, changes }
    }

    /// Finishes what was sent, then saves nothing more.
    fn stop(&self) {
        let (done, stopped) = mpsc::channel();
        if self.jobs.send(Job::Stop(done)).is_ok() {
            let _ = stopped.recv_timeout(STOP_WITHIN);
        }
    }
}

/// The logs of a profile, once asked for. Dropped with the profile, whose
/// lock must outlast the last write.
#[derive(Default)]
pub(crate) struct Held(OnceLock<Logs>);

impl Held {
    pub(crate) fn stop(&self) {
        if let Some(logs) = self.0.get() {
            logs.stop();
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Saves one feed's log as it grows.
#[derive(Clone)]
pub(crate) struct Saver {
    logs: Logs,
    slot: Slot,
    /// The source, number and time of the last line sent.
    last: (u64, u64, u64),
}

impl Saver {
    pub(crate) fn new(profile: &NativeProfile, server: &str, account: u64) -> Self {
        Self {
            logs: profile.server_logs().clone(),
            slot: Slot::new(server, account),
            last: Default::default(),
        }
    }

    /// Sends the log on if it has a new line. Never waits.
    pub(crate) fn follow(&mut self, log: &ServerLog) {
        let last = log.entries.back().map_or((0, 0), |e| (e.seq, e.at));
        let last = (log.source, last.0, last.1);
        if last != self.last {
            self.last = last;
            self.send(log, false);
        }
    }

    /// The feed ended for good: nothing in its log changes any more.
    pub(crate) fn end(&self, log: &ServerLog) {
        self.send(log, true);
    }

    fn send(&self, log: &ServerLog, ended: bool) {
        let job = Job::Follow(self.slot.clone(), log.clone(), ended);
        let _ = self.logs.jobs.send(job);
    }
}

impl NativeProfile {
    fn server_logs(&self) -> &Logs {
        self.server_logs.0.get_or_init(|| {
            let keep = self.saved_keep();
            Logs::start(Store::new(&self.root, keep, profile_key))
        })
    }

    fn saved_keep(&self) -> Option<Keep> {
        let saved = self.setting(SETTING)?;
        Keep::ALL.into_iter().find(|k| saved == k.id())
    }

    /// How long the Server log is kept on this computer.
    pub fn server_log_keep(&self) -> Keep {
        self.saved_keep().unwrap_or_default()
    }

    /// Deletes lines that grew too old while the app was closed, and goes on
    /// doing so while it runs.
    pub fn start_server_logs(&self) {
        let logs = self.server_logs();
        let servers = self.servers();
        // One not yet known by its identity may be any of them.
        let known: Option<Vec<String>> = (servers.bookmarks().iter())
            .map(|b| b.server_id.clone())
            .collect();
        if let Some(known) = known {
            let _ = logs.jobs.send(Job::Sweep(known));
        }
    }

    /// Saves the choice, and at once deletes the lines it no longer keeps:
    /// for [`Keep::OnConnection`], every server's. The answer says when they
    /// are gone.
    pub fn set_server_log_keep(
        &self,
        keep: Keep,
    ) -> io::Result<impl Future<Output = Result<(), ErrorKind>> + Send + use<>> {
        self.save_setting(SETTING, keep.id().into())?;
        Ok(reply(self.log_job(|answer| Job::Keep(keep, answer))))
    }

    /// The lines saved for `account` on a server, oldest first, read off
    /// the calling thread.
    pub fn saved_server_log(
        &self,
        server: &str,
        account: u64,
    ) -> impl Future<Output = Result<Vec<SavedLine>, ErrorKind>> + Send + use<> {
        let slot = Slot::new(server, account);
        reply(self.log_job(|answer| Job::Load(slot, answer)))
    }

    /// Deletes the lines saved for `account` on a server. Later ones are
    /// saved again.
    pub fn clear_saved_server_log(
        &self,
        server: &str,
        account: u64,
    ) -> impl Future<Output = Result<(), ErrorKind>> + Send + use<> {
        let slot = Slot::new(server, account);
        reply(self.log_job(|answer| Job::Clear(slot, answer)))
    }

    /// Grows whenever saved lines were deleted, so that they are read again.
    pub fn server_log_changes(&self) -> u64 {
        self.server_logs().changes.load(Ordering::Relaxed)
    }

    /// Deletes what was saved of a server that is removed.
    pub(crate) fn forget_server_log(&self, server: &str) {
        let _ = (self.server_logs().jobs).send(Job::Forget(server.to_owned()));
    }

    fn log_job<T>(&self, job: impl FnOnce(Answer<T>) -> Job) -> oneshot::Receiver<Reply<T>> {
        let (answer, answered) = oneshot::channel();
        // Refused only once the thread has stopped: then nothing answers.
        let _ = self.server_logs().jobs.send(job(answer));
        answered
    }
}

/// For the desktop's own test of its Server log panel, which can't write
/// lines itself. Not in release builds.
#[cfg(debug_assertions)]
#[doc(hidden)]
impl NativeProfile {
    /// Makes a profile in an empty folder, and leaves in it the log an
    /// earlier run saved.
    pub fn fixture_with_server_log(
        root: &std::path::Path,
        keep: Keep,
        server: &str,
        account: u64,
        log: &ServerLog,
    ) -> io::Result<Self> {
        use invid_engine::handoff;
        let mut archive = serde_json::to_vec(&serde_json::json!({
            "schema": 1, "source": "1.0.0", "preferences": {}, "records": [], "packs": [],
        }))?;
        std::fs::write(root.join(handoff::FILE), handoff::seal(&mut archive)?)?;
        let profile = Self::open(root)?;
        drop(profile.set_server_log_keep(keep)?);
        Saver::new(&profile, server, account).end(log);
        // Dropping the profile waits only so long for the lines to be
        // written: a busy disk may take longer.
        let (done, stopped) = mpsc::channel();
        let _ = profile.server_logs().jobs.send(Job::Stop(done));
        let _ = stopped.recv();
        drop(profile);
        Self::open(root)
    }
}

async fn reply<T>(answered: oneshot::Receiver<Reply<T>>) -> Reply<T> {
    answered.await.unwrap_or(Err(ErrorKind::BrokenPipe))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const NOW: u64 = 1_800_000_000_000;

    fn test_key(folder: &Vault) -> io::Result<Key> {
        let path = folder.join(KEY);
        if !exists(&path)? {
            fs::write(&path, random::<32>()?)?;
        }
        Ok(Zeroizing::new(fs::read(path)?.try_into().unwrap()))
    }

    fn store(root: &Path, keep: Keep) -> Store {
        Store::new(&Vault::system(root).unwrap(), Some(keep), test_key)
    }

    /// A log whose lines are `(seq, age in days)`.
    fn log(source: u64, lines: &[(u64, u64)]) -> ServerLog {
        let entries = lines.iter().map(|&(seq, days)| LogEntry {
            seq,
            at: NOW - days * DAY_MS,
            kind: LogKind::People,
            icon: "person_add",
            who: Some(LogWho {
                id: 7,
                name: "ana".into(),
            }),
            text: format!("connected {source}.{seq}"),
        });
        ServerLog {
            source,
            entries: Arc::new(entries.collect()),
        }
    }

    fn texts(store: &mut Store, slot: &Slot) -> Vec<(String, bool)> {
        (store.load(slot, NOW).unwrap().into_iter())
            .map(|l| {
                let text = l.entry.text.strip_prefix("connected ").unwrap().to_owned();
                (text, l.current)
            })
            .collect()
    }

    fn shown(lines: &[(&str, bool)]) -> Vec<(String, bool)> {
        (lines.iter().map(|(text, now)| (text.to_string(), *now))).collect()
    }

    #[test]
    fn the_setting_lists_the_five_choices_in_order() {
        assert_eq!(
            Keep::ALL.map(Keep::label),
            [
                "Keep All time",
                "On Connection",
                "7 Days",
                "14 Days",
                "30 Days"
            ]
        );
        assert_eq!(Keep::default(), Keep::OnConnection);
    }

    #[test]
    fn earlier_connections_are_read_back_after_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut first = store(root.path(), Keep::AllTime);
        first.follow(slot.clone(), log(1, &[(1, 0)]), false, NOW);
        first.follow(slot.clone(), log(1, &[(1, 0), (2, 0)]), false, NOW);
        drop(first);
        // Sources and numbers start again with the app.
        let mut second = store(root.path(), Keep::AllTime);
        second.follow(slot.clone(), log(1, &[(1, 0)]), false, NOW);
        assert_eq!(
            texts(&mut second, &slot),
            shown(&[("1.1", false), ("1.2", false), ("1.1", true)])
        );
        let line = second.load(&slot, NOW).unwrap().remove(0).entry;
        assert_eq!(line, log(1, &[(1, 0)]).entries[0]);
        // A new connection in the same run makes the last one earlier.
        second.follow(slot.clone(), log(2, &[(1, 0)]), false, NOW);
        assert_eq!(
            texts(&mut second, &slot)[2..],
            shown(&[("1.1", false), ("2.1", true)])
        );
    }

    #[test]
    fn each_choice_keeps_its_own_time() {
        let ages: Vec<(u64, u64)> = (1..).zip([400, 31, 29, 15, 13, 8, 6, 0]).collect();
        for (keep, left) in [
            (Keep::AllTime, 8),
            (Keep::Days30, 6),
            (Keep::Days14, 4),
            (Keep::Days7, 2),
        ] {
            // Saved under another choice, then opened again under this one.
            let root = tempfile::tempdir().unwrap();
            let slot = Slot::new("srv", 1);
            store(root.path(), Keep::AllTime).follow(slot.clone(), log(1, &ages), false, NOW);
            let mut again = store(root.path(), keep);
            // Never shown, even before they are deleted.
            assert_eq!(again.load(&slot, NOW).unwrap().len(), left, "{keep:?}");
            again.prune(NOW).unwrap();
            assert_eq!(again.read(&slot).unwrap().len(), left, "{keep:?}");
            // Or changed while running.
            let root = tempfile::tempdir().unwrap();
            let mut running = store(root.path(), Keep::AllTime);
            running.follow(slot.clone(), log(1, &ages), false, NOW);
            running.set_keep(keep, NOW).unwrap();
            assert_eq!(running.read(&slot).unwrap().len(), left, "{keep:?}");
        }
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut none = store(root.path(), Keep::OnConnection);
        none.follow(slot.clone(), log(1, &ages), false, NOW);
        assert!(none.load(&slot, NOW).unwrap().is_empty());
        assert!(!root.path().join(FOLDER).exists());
    }

    #[test]
    fn lines_go_as_they_age_while_the_app_runs() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut store = store(root.path(), Keep::Days7);
        store.follow(slot.clone(), log(1, &[(1, 6), (2, 0)]), false, NOW);
        let before = store.changes.load(Ordering::Relaxed);
        store.prune(NOW + DAY_MS / 2).unwrap();
        assert_eq!(store.changes.load(Ordering::Relaxed), before);
        store.prune(NOW + 2 * DAY_MS).unwrap();
        assert_eq!(store.read(&slot).unwrap().len(), 1);
        assert!(store.changes.load(Ordering::Relaxed) > before);
        store.prune(NOW + 8 * DAY_MS).unwrap();
        assert!(!store.folder.join(&slot.0).exists());
    }

    #[test]
    fn on_connection_deletes_every_server_and_saving_again_starts_from_the_open_log() {
        let root = tempfile::tempdir().unwrap();
        let (one, two) = (Slot::new("one", 1), Slot::new("two", 1));
        let mut store = store(root.path(), Keep::Days30);
        store.follow(one.clone(), log(1, &[(1, 0)]), false, NOW);
        store.follow(two.clone(), log(2, &[(1, 0), (2, 0)]), false, NOW);
        store.set_keep(Keep::OnConnection, NOW).unwrap();
        assert!(!store.folder.exists());
        store.follow(two.clone(), log(2, &[(1, 0), (2, 0), (3, 0)]), false, NOW);
        assert!(!store.folder.exists());
        // The open connection's lines are saved without waiting for another.
        store.set_keep(Keep::Days7, NOW).unwrap();
        assert_eq!(texts(&mut store, &two).len(), 3);
        assert!(texts(&mut store, &one).is_empty());
    }

    #[test]
    fn nothing_is_deleted_when_the_choice_is_not_known() {
        // As when the settings can't be opened: a locked keyring.
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        store(root.path(), Keep::AllTime).follow(slot.clone(), log(1, &[(1, 0)]), false, NOW);
        Store::new(&Vault::system(root.path()).unwrap(), None, test_key)
            .prune(NOW)
            .unwrap();
        assert_eq!(
            texts(&mut store(root.path(), Keep::AllTime), &slot).len(),
            1
        );
        // Chosen, what a crash left behind goes at the next start.
        store(root.path(), Keep::OnConnection).prune(NOW).unwrap();
        assert!(!root.path().join(FOLDER).exists());
    }

    #[test]
    fn a_record_cut_short_costs_only_itself() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut writing = store(root.path(), Keep::AllTime);
        writing.follow(slot.clone(), log(1, &[(1, 0)]), false, NOW);
        let path = writing.folder.join(&slot.0);
        let whole = fs::read(&path).unwrap();
        writing.follow(slot.clone(), log(1, &[(1, 0), (2, 0)]), false, NOW);
        let both = fs::read(&path).unwrap();
        for cut in whole.len()..both.len() {
            fs::write(&path, &both[..cut]).unwrap();
            let mut again = store(root.path(), Keep::AllTime);
            assert_eq!(texts(&mut again, &slot), shown(&[("1.1", false)]), "{cut}");
            again.follow(slot.clone(), log(5, &[(1, 0)]), false, NOW);
            drop(again);
            assert_eq!(
                texts(&mut store(root.path(), Keep::AllTime), &slot),
                shown(&[("1.1", false), ("5.1", false)]),
                "{cut}"
            );
        }
        // Space the disk never filled in, and a record damaged in place.
        fs::write(&path, [&both[..], &[0; 64]].concat()).unwrap();
        assert_eq!(
            texts(&mut store(root.path(), Keep::AllTime), &slot).len(),
            2
        );
        let mut damaged = both.clone();
        damaged[whole.len() - 1] ^= 1;
        fs::write(&path, damaged).unwrap();
        assert_eq!(
            texts(&mut store(root.path(), Keep::AllTime), &slot),
            shown(&[("1.2", false)])
        );
    }

    #[test]
    fn servers_and_accounts_are_kept_apart_and_sealed() {
        let root = tempfile::tempdir().unwrap();
        let slots = [("one", 1), ("one", 2), ("two", 1)].map(|(s, a)| Slot::new(s, a));
        let mut store = store(root.path(), Keep::AllTime);
        for (source, slot) in (1..).zip(&slots) {
            store.follow(slot.clone(), log(source, &[(1, 0)]), false, NOW);
        }
        for (source, slot) in (1..).zip(&slots) {
            assert_eq!(texts(&mut store, slot)[0].0, format!("{source}.1"));
            let bytes = fs::read(store.folder.join(&slot.0)).unwrap();
            assert!(!bytes.windows(3).any(|w| w == b"ana"));
        }
        // One server's file never reads as another's.
        let [one, other, two] = &slots;
        fs::copy(store.folder.join(&one.0), store.folder.join(&two.0)).unwrap();
        assert!(store.read(two).unwrap().is_empty());
        // Removing a server removes it for every account, and only it.
        store.follow(two.clone(), log(9, &[(1, 0)]), false, NOW);
        store.forget("one").unwrap();
        assert!(texts(&mut store, one).is_empty() && texts(&mut store, other).is_empty());
        assert_eq!(texts(&mut store, two).len(), 1);
        store.sweep(&["one".into()]).unwrap();
        assert!(store.slots().unwrap().is_empty());
    }

    #[test]
    fn a_cleared_log_stays_cleared_and_later_lines_are_saved() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut store = store(root.path(), Keep::AllTime);
        store.follow(slot.clone(), log(1, &[(1, 0), (2, 0)]), false, NOW);
        store.clear(&slot).unwrap();
        store.set_keep(Keep::OnConnection, NOW).unwrap();
        store.set_keep(Keep::AllTime, NOW).unwrap();
        assert!(texts(&mut store, &slot).is_empty());
        store.follow(slot.clone(), log(1, &[(1, 0), (2, 0), (3, 0)]), false, NOW);
        assert_eq!(texts(&mut store, &slot), shown(&[("1.3", true)]));
    }

    #[test]
    fn the_oldest_lines_go_past_the_most_kept() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut store = store(root.path(), Keep::AllTime);
        let all: Vec<_> = (1..=(MAX_LINES + SLACK) as u64).map(|n| (n, 0)).collect();
        store.follow(slot.clone(), log(1, &all), false, NOW);
        let path = store.folder.join(&slot.0);
        let full = fs::metadata(&path).unwrap().len();
        // The file may run over, but no more than the most is shown.
        assert_eq!(store.load(&slot, NOW).unwrap().len(), MAX_LINES);
        let last = all.len() as u64 + 1;
        store.follow(slot.clone(), log(1, &[(last, 0)]), false, NOW);
        assert!(fs::metadata(&path).unwrap().len() < full);
        let kept = store.read(&slot).unwrap();
        assert_eq!((kept.len(), kept.last().unwrap().seq), (MAX_LINES, last));
    }

    #[test]
    fn a_line_still_changing_is_saved_once_it_is_done() {
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut store = store(root.path(), Keep::AllTime);
        let mut lost = log(1, &[(1, 0)]);
        for attempt in 1..=3 {
            lost.reconnecting(attempt);
            store.follow(slot.clone(), lost.clone(), false, NOW);
        }
        assert_eq!(store.read(&slot).unwrap().len(), 1);
        store.follow(slot.clone(), lost, true, NOW);
        let lines = store.read(&slot).unwrap();
        assert_eq!(lines[1].text, "Reconnecting (attempt 3)");
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn a_refused_key_is_not_asked_for_with_every_line() {
        use std::sync::atomic::AtomicUsize;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn refuse(_: &Vault) -> io::Result<Key> {
            ASKED.fetch_add(1, Ordering::Relaxed);
            Err(ErrorKind::PermissionDenied.into())
        }
        let root = tempfile::tempdir().unwrap();
        let slot = Slot::new("srv", 1);
        let mut store = Store::new(
            &Vault::system(root.path()).unwrap(),
            Some(Keep::AllTime),
            refuse,
        );
        store.follow(slot.clone(), log(1, &[(1, 0)]), false, NOW);
        store.follow(slot.clone(), log(1, &[(1, 0), (2, 0)]), false, NOW);
        assert_eq!(ASKED.load(Ordering::Relaxed), 1);
        // Once it can be had, what was missed is saved.
        store.make_key = test_key;
        store.set_keep(Keep::AllTime, NOW).unwrap();
        assert_eq!(texts(&mut store, &slot).len(), 2);
    }

    #[test]
    fn every_icon_reads_back() {
        for name in ["sync", "gavel", "notifications_active"] {
            assert_eq!(icon(name), name);
        }
        assert_eq!(icon("from a later version"), "history");
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn the_choice_and_the_log_survive_1_9_0_and_a_restart() {
        use invid_engine::handoff;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut raw = serde_json::to_vec(&serde_json::json!({"schema":1,"source":"1.0.0",
            "preferences":{},"records":[],"packs":[]}))
        .unwrap();
        fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let profile = NativeProfile::open(root).unwrap();
        assert_eq!(profile.server_log_keep(), Keep::OnConnection);
        runtime
            .block_on(profile.set_server_log_keep(Keep::Days30).unwrap())
            .unwrap();
        let mut lately = log(1, &[(1, 0)]);
        Arc::make_mut(&mut lately.entries)[0].at = now_ms();
        Saver::new(&profile, "srv", 1).follow(&lately);
        // Dropping the profile waits for the line to be written.
        drop(profile);
        // 1.9.0 saves its own settings among those it doesn't know, whole.
        let older = NativeProfile::open(root).unwrap();
        older.save_details_open(false).unwrap();
        drop(older);
        let profile = NativeProfile::open(root).unwrap();
        assert_eq!(profile.server_log_keep(), Keep::Days30);
        let lines = runtime
            .block_on(profile.saved_server_log("srv", 1))
            .unwrap();
        assert_eq!((lines.len(), lines[0].current), (1, false));
        assert_eq!(lines[0].entry, lately.entries[0]);
        let key = fs::read(root.join(FOLDER).join(KEY)).unwrap();
        assert!(key.len() > 32);
        // The servers saved don't include it: it is swept at the next start.
        profile.start_server_logs();
        let lines = runtime
            .block_on(profile.saved_server_log("srv", 1))
            .unwrap();
        assert!(lines.is_empty());
    }
}
