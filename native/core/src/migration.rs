//! First native startup. Acquire the single-instance lock before importing
//! a protected handoff or opening any account. Keep blocking work off the UI.
use crate::vault::{KeyStore, Vault};
use invid_engine::handoff::{self, Profile};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::Path,
};

#[cfg(target_os = "linux")]
mod linux;

const FRESH: &str = "native-first-run-v1.sealed";
const FRESH_DOMAIN: &[u8] = b"au.invid.desktop:native-first-run:v1";
const EMPTY: &[u8] = br#"{"schema":1,"state":"unconfigured"}"#;
const NATIVE: &str = "native-profile-v1.sealed";
const SERVERS: &str = "native-servers-v1.sealed";
const SERVERS_DOMAIN: &[u8] = b"au.invid.desktop:native-servers:v1";
const PINS: &str = "native-pins-v1.sealed";
const PINS_DOMAIN: &[u8] = b"au.invid.desktop:native-pins:v1";
const DEVICES: &str = "native-devices-v1.sealed";
const DEVICES_DOMAIN: &[u8] = b"au.invid.desktop:native-devices:v1";
const EPOCHS: &str = "native-epochs-v1.sealed";
const EPOCHS_DOMAIN: &[u8] = b"au.invid.desktop:native-epochs:v1";
pub(crate) const LOCK: &str = "native-profile.lock";
const LIMIT: u64 = handoff::MAX as u64 + 65536;
/// Marks a device or key slot forgotten here; never a real slot (those
/// start with the server's address).
const FORGOTTEN: &str = "\u{1}forgotten\0";

/// Where to connect on startup: a saved server, and a voice channel to
/// rejoin when the app closed in one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupTarget {
    pub index: usize,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
}

pub(crate) fn write_sealed(root: &Path, name: &str, sealed: &[u8]) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(sealed)?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(name)).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    Ok(())
}

pub(crate) fn read(path: &Path) -> io::Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

/// Keep the OS lock for the entire lifetime of the decrypted session.
/// Never unlink the lock file. A second process must lock the same inode,
/// even across an unclean shutdown.
pub struct NativeProfile {
    pub(crate) root: Vault,
    pub(crate) account: tokio::sync::Mutex<crate::account::State>,
    pub(crate) imported: Option<Profile>,
    servers: std::sync::RwLock<std::sync::Arc<crate::Servers>>,
    pins: std::sync::Mutex<()>,
    /// Held while a device is looked up and, if there is none, made and saved.
    pub(crate) devices: std::sync::Mutex<()>,
    epochs: std::sync::Mutex<()>,
    /// When servers refused the invites kept for them, while this runs, by
    /// their keys. Held while the kept ones are read or changed.
    pub(crate) invites:
        std::sync::Mutex<std::collections::HashMap<String, crate::invite::Refusals>>,
    /// The saved server passwords that were refused while this runs, by
    /// their keys. Held while the kept ones are read or changed.
    pub(crate) passwords: std::sync::Mutex<std::collections::HashSet<String>>,
    /// Held while the server icons kept here are changed.
    pub(crate) icons: std::sync::Mutex<()>,
    /// Mute and deafen, and the audio choices, as last set in this run: a
    /// session takes them up when it goes into voice.
    voice_now: std::sync::Mutex<VoiceNow>,
    /// Held while voice settings are read, changed and saved.
    pub(crate) changing: std::sync::Mutex<()>,
    /// Held while the saved servers or how they are arranged are changed.
    /// Taken before the account's lock, never after it.
    pub(crate) edits: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// The queue every sign-in to a voice server goes through.
    pub(crate) logins: crate::logins::Logins,
    /// Saved servers the account no longer has, by address, kept because
    /// they were connected at the last sync.
    pub(crate) kept_open: std::sync::Mutex<Vec<String>>,
    pub(crate) settings: std::sync::Mutex<crate::settings::Cached>,
    /// The Server logs kept here. Before the lock, which it needs held to
    /// finish writing.
    pub(crate) server_logs: crate::moderation::HeldLogs,
    _lock: File,
}

type VoiceNow = (
    Option<(bool, bool)>,
    Option<crate::audio_profile::AudioPrefs>,
);

impl NativeProfile {
    /// Opens the app's profile. Call before creating a window or starting any
    /// connection attempt.
    pub fn open(app_data: &Path) -> io::Result<Self> {
        Self::open_with(app_data, KeyStore::System)
    }

    /// Opens a profile sealed with `keys`, never one sealed the other way.
    /// With `KeyStore::File`, for programs without a desktop, a folder that
    /// is missing or has no profile yet is given one, and its key. The folder
    /// is given in full, may be reached through a link, and is never the
    /// app's own. Nothing is imported into such a profile.
    pub fn open_with(folder: &Path, keys: KeyStore) -> io::Result<Self> {
        let folder = &match keys {
            KeyStore::System => folder.to_owned(),
            KeyStore::File => own_folder(folder)?,
        };
        let lock = profile_lock(folder)?;
        let root = match keys {
            KeyStore::System => Vault::system(folder)?,
            KeyStore::File => {
                let (root, fresh) = Vault::file(folder)?;
                if fresh {
                    let sealed = first_run(&root)?;
                    write_sealed(&root, FRESH, &sealed)?;
                } else if !exists(&root.join(FRESH))? {
                    return Err(ErrorKind::InvalidData.into());
                }
                root
            }
        };
        if exists(&root.join(FRESH))? {
            if exists(&root.join(NATIVE))? || exists(&root.join(handoff::FILE))? {
                return Err(ErrorKind::InvalidData.into());
            }
            let mut sealed = read(&root.join(FRESH))?;
            validate_first_run(&root, &mut sealed)?;
            let servers = current(&root, None, b"[]")?;
            return Ok(Self::new(root, None, servers, lock));
        }
        let (profile, servers) = load_or_import(&root)?;
        let resume = profile.preferences.get("invid.voice.resume");
        let servers = current(&root, resume.map(String::as_bytes), &servers.to_json())?;
        Ok(Self::new(root, Some(profile), servers, lock))
    }

    fn new(root: Vault, imported: Option<Profile>, servers: crate::Servers, lock: File) -> Self {
        Self {
            root,
            account: Default::default(),
            imported,
            servers: std::sync::Arc::new(servers).into(),
            pins: Default::default(),
            devices: Default::default(),
            epochs: Default::default(),
            invites: Default::default(),
            passwords: Default::default(),
            icons: Default::default(),
            voice_now: Default::default(),
            changing: Default::default(),
            edits: Default::default(),
            logins: Default::default(),
            kept_open: Default::default(),
            settings: Default::default(),
            server_logs: Default::default(),
            _lock: lock,
        }
    }

    /// Resolve the same per-user data location as the installed bridge.
    /// Opening an existing installation never falls back to clean setup.
    pub fn open_installed() -> io::Result<Self> {
        let root = application_path(dirs::data_dir())?;
        if !exists(&root.join(NATIVE))?
            && !exists(&root.join(FRESH))?
            && !exists(&root.join(handoff::FILE))?
        {
            return Err(ErrorKind::NotFound.into());
        }
        #[cfg(target_os = "linux")]
        linux::secure_bridge_directory(&root)?;
        Self::open(&root)
    }

    /// A setup screen may offer creation only after checking every bridge root.
    /// The actual write independently repeats the check to handle races.
    pub fn can_offer_setup() -> bool {
        Self::install_paths().is_ok_and(|paths| empty_roots(&paths).is_ok())
    }

    /// Explicit first installation only. Never call as fallback on import errors.
    /// Check all legacy per-user roots, including the separate Windows WebView store.
    pub fn first_install() -> io::Result<Self> {
        initialise(&Self::install_paths()?)
    }

    fn install_paths() -> io::Result<[std::path::PathBuf; 4]> {
        Ok([
            application_path(dirs::data_dir())?,
            application_path(dirs::data_local_dir())?,
            application_path(dirs::config_dir())?,
            application_path(dirs::cache_dir())?,
        ])
    }

    /// An unconfigured profile has no identity and must not auto-connect.
    pub fn is_unconfigured(&self) -> bool {
        self.imported.is_none()
    }

    /// Provide a probe handle without sharing credentials or archive records.
    pub fn discovery(self: &std::sync::Arc<Self>) -> io::Result<crate::discovery::Discovery> {
        crate::discovery::Discovery::new(self.clone())
    }

    /// Only server names cross into the initial GPUI view.
    /// The saved servers as they stand now. A session keeps the list it started with.
    pub(crate) fn servers(&self) -> std::sync::Arc<crate::Servers> {
        self.servers
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Commit a changed list to its own protected file before using it. The
    /// imported profile is never rewritten, so it stays valid for recovery.
    pub(crate) fn replace_servers(&self, next: crate::Servers) -> io::Result<()> {
        let mut plain = next.to_json();
        let sealed = self.root.seal(&mut plain, SERVERS_DOMAIN)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&sealed)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join(SERVERS)).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        *self
            .servers
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = next.into();
        self.prune_passwords();
        self.prune_server_icons();
        Ok(())
    }

    /// Save a server typed by a person, unpinned and without an identity, and
    /// return its position. Account sync uploads it once its first connection
    /// has been trusted and it has an identity, as for any other new server.
    pub fn add_server(&self, address: &str, name: &str) -> Result<usize, crate::AddError> {
        use crate::{AddError, ImportError};
        let (host, port) = crate::parse_address(address).ok_or(AddError::Invalid)?;
        let servers = self.servers();
        let next = servers.added(&host, port, name).map_err(|e| match e {
            ImportError::TooLarge => AddError::Full,
            ImportError::Ambiguous => AddError::Duplicate,
            ImportError::InvalidRecord => AddError::Invalid,
        })?;
        let index = next.bookmarks().len() - 1;
        self.replace_servers(next).map_err(|_| AddError::Storage)?;
        Ok(index)
    }

    /// Device pins and confirmed security codes whose slot starts with
    /// `prefix`: those written here, else the ones the import carried.
    pub(crate) fn pin_slots(&self, prefix: &str) -> io::Result<HashMap<String, serde_json::Value>> {
        let mut found = HashMap::new();
        let invalid = |_| io::Error::from(ErrorKind::InvalidData);
        for record in self.imported.iter().flat_map(|p| &p.records) {
            if record.store == handoff::Store::Pins && record.slot.starts_with(prefix) {
                let value = serde_json::from_slice(&record.decode()?).map_err(invalid)?;
                found.insert(record.slot.clone(), value);
            }
        }
        let _guard = self.pins.lock().unwrap_or_else(|p| p.into_inner());
        for (slot, value) in self.pin_file()? {
            if slot.starts_with(prefix) {
                found.insert(slot, value);
            }
        }
        Ok(found)
    }

    fn pin_file(&self) -> io::Result<HashMap<String, serde_json::Value>> {
        let path = self.root.join(PINS);
        if !exists(&path)? {
            return Ok(HashMap::new());
        }
        let mut sealed = read(&path)?;
        let plain = self.root.unseal(&mut sealed, PINS_DOMAIN)?;
        serde_json::from_slice(&plain).map_err(|_| ErrorKind::InvalidData.into())
    }

    /// Record newly pinned devices before they are trusted in a roster.
    pub(crate) fn save_pins(&self, changes: Vec<(String, serde_json::Value)>) -> io::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let _guard = self.pins.lock().unwrap_or_else(|p| p.into_inner());
        let mut all = self.pin_file()?;
        all.extend(changes);
        let mut plain = serde_json::to_vec(&all).map_err(|_| ErrorKind::InvalidData)?;
        let sealed = self.root.seal(&mut plain, PINS_DOMAIN)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&sealed)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join(PINS)).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    /// Devices made on this computer, by `address\0user`. The caller holds
    /// `devices` so a device is never made twice for one slot.
    pub(crate) fn device_file(&self) -> io::Result<HashMap<String, serde_json::Value>> {
        let path = self.root.join(DEVICES);
        if !exists(&path)? {
            return Ok(HashMap::new());
        }
        let mut sealed = read(&path)?;
        let plain = self.root.unseal(&mut sealed, DEVICES_DOMAIN)?;
        serde_json::from_slice(&plain).map_err(|_| ErrorKind::InvalidData.into())
    }

    /// Save a device made here before it is ever registered with a server.
    pub(crate) fn save_device(&self, slot: String, device: serde_json::Value) -> io::Result<()> {
        let mut all = self.device_file()?;
        if all.contains_key(&slot) {
            return Err(ErrorKind::AlreadyExists.into());
        }
        all.insert(slot, device);
        let mut plain =
            zeroize::Zeroizing::new(serde_json::to_vec(&all).map_err(|_| ErrorKind::InvalidData)?);
        let sealed = self.root.seal(&mut plain, DEVICES_DOMAIN)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&sealed)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join(DEVICES)).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    /// Text epoch secrets whose slot starts with `prefix` (base64url), as
    /// 1.0.0 kept them: `host:port\0user\0text\0channel\0epoch` with the
    /// epoch zero-padded to 12 digits. Those received here, else imported.
    pub(crate) fn epoch_slots(
        &self,
        prefix: &str,
    ) -> io::Result<HashMap<String, zeroize::Zeroizing<String>>> {
        let mut found = HashMap::new();
        let gone = self.forgotten(prefix)?;
        for record in self.imported.iter().flat_map(|p| &p.records) {
            if !gone && record.store == handoff::Store::Epochs && record.slot.starts_with(prefix) {
                let secret: String = serde_json::from_slice(&record.decode()?)
                    .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
                found.insert(record.slot.clone(), zeroize::Zeroizing::new(secret));
            }
        }
        let _guard = self.epochs.lock().unwrap_or_else(|p| p.into_inner());
        for (slot, secret) in self.epoch_file()? {
            if slot.starts_with(prefix) {
                found.insert(slot, secret);
            }
        }
        Ok(found)
    }

    fn epoch_file(&self) -> io::Result<Vec<(String, zeroize::Zeroizing<String>)>> {
        let path = self.root.join(EPOCHS);
        if !exists(&path)? {
            return Ok(Vec::new());
        }
        let mut sealed = read(&path)?;
        let plain = self.root.unseal(&mut sealed, EPOCHS_DOMAIN)?;
        let all: HashMap<String, String> =
            serde_json::from_slice(&plain).map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
        Ok(all
            .into_iter()
            .map(|(slot, secret)| (slot, zeroize::Zeroizing::new(secret)))
            .collect())
    }

    /// Keep newly received epoch secrets, sealed under the OS protection
    /// like every other secret here. Never written in a plain file.
    pub(crate) fn save_epochs(
        &self,
        changes: Vec<(String, zeroize::Zeroizing<String>)>,
    ) -> io::Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        let _guard = self.epochs.lock().unwrap_or_else(|p| p.into_inner());
        let mut all: HashMap<String, zeroize::Zeroizing<String>> =
            self.epoch_file()?.into_iter().collect();
        all.extend(changes);
        let view: HashMap<&str, &str> = all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut plain =
            zeroize::Zeroizing::new(serde_json::to_vec(&view).map_err(|_| ErrorKind::InvalidData)?);
        let sealed = self.root.seal(&mut plain, EPOCHS_DOMAIN)?;
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(&sealed)?;
        temp.as_file().sync_all()?;
        temp.persist(self.root.join(EPOCHS)).map_err(|e| e.error)?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }

    /// Lets another process open this profile: for the restart after an
    /// update, once this one has stopped its sessions and saves nothing
    /// more. The lock file stays; the next owner locks the same file.
    pub fn release(&self) -> io::Result<()> {
        self.server_logs.stop();
        self._lock.unlock()
    }

    /// Whether voice starts muted and deafened. Imported push-to-talk users
    /// start muted until they explicitly unmute in the native app.
    pub(crate) fn starts_muted(&self) -> (bool, bool) {
        if let Some(saved) = self.voice_now().0 {
            return saved;
        }
        let prefs = (self.imported.as_ref())
            .and_then(|p| p.preferences.get("invid.voice.prefs"))
            .and_then(|text| serde_json::from_str::<serde_json::Value>(text).ok())
            .unwrap_or_default();
        // Saved here since, else as 1.0.0 left them.
        let saved = self.voice_settings();
        let kept = saved.remember_mute;
        let deafened = kept && saved.deafened;
        let open = prefs["transmit"]
            .as_str()
            .is_none_or(|mode| mode == "voice");
        (deafened || !open || (kept && saved.muted), deafened)
    }

    /// Carry mute and deafen across servers and reconnects in this run.
    /// When the person keeps them (`VoiceSettings::remember_mute`), they
    /// are saved for the next launch too.
    pub(crate) fn remember_mute(&self, muted: bool, deafened: bool) {
        (self.voice_now.lock().unwrap_or_else(|p| p.into_inner())).0 = Some((muted, deafened));
        let saved = self.voice_settings();
        if saved.remember_mute && (saved.muted, saved.deafened) != (muted, deafened) {
            let _ = self.change_voice_settings(|saved| {
                (saved.muted, saved.deafened) = (muted, deafened);
            });
        }
    }

    pub(crate) fn voice_now(&self) -> VoiceNow {
        self.voice_now
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(crate) fn set_audio_now(&self, audio: crate::audio_profile::AudioPrefs) {
        (self.voice_now.lock().unwrap_or_else(|p| p.into_inner())).1 = Some(audio);
    }

    /// Delete this computer's device and text keys for an account on a
    /// server (`host:port`), as 1.0.0's `forgetAccount` did after
    /// `member.leave` or before a key reset. Imported copies cannot be
    /// rewritten, so they are marked forgotten and never used again; the
    /// next connection makes a new device.
    pub(crate) fn forget_account(&self, address: &str, user: u64) -> io::Result<()> {
        let slot = format!("{address}\0{user}");
        {
            let _guard = self.devices.lock().unwrap_or_else(|p| p.into_inner());
            let mut all = self.device_file()?;
            all.remove(&slot);
            all.insert(format!("{FORGOTTEN}{slot}"), serde_json::Value::Bool(true));
            let mut plain = zeroize::Zeroizing::new(
                serde_json::to_vec(&all).map_err(|_| ErrorKind::InvalidData)?,
            );
            let sealed = self.root.seal(&mut plain, DEVICES_DOMAIN)?;
            write_sealed(&self.root, DEVICES, &sealed)?;
        }
        let _guard = self.epochs.lock().unwrap_or_else(|p| p.into_inner());
        let prefix = format!("{slot}\0");
        let mut all: HashMap<String, zeroize::Zeroizing<String>> = self
            .epoch_file()?
            .into_iter()
            .filter(|(k, _)| !k.starts_with(&prefix))
            .collect();
        all.insert(format!("{FORGOTTEN}{prefix}"), Default::default());
        let view: HashMap<&str, &str> = all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        let mut plain =
            zeroize::Zeroizing::new(serde_json::to_vec(&view).map_err(|_| ErrorKind::InvalidData)?);
        let sealed = self.root.seal(&mut plain, EPOCHS_DOMAIN)?;
        write_sealed(&self.root, EPOCHS, &sealed)
    }

    /// "Reset keys for this server", as 1.0.0 did it: forget this
    /// computer's device and text keys for an account on a saved server
    /// (see `forget_account`), so the next connection registers a new
    /// device. Returns the old device's id when it could be read, to remove
    /// with `community::Request::RemoveDevice` once connected again.
    /// Disconnect from the server first. Fails, changing nothing, while the
    /// sealed files cannot be opened.
    pub fn reset_keys(&self, index: usize, user: u64) -> io::Result<Option<String>> {
        let servers = self.servers();
        let bookmark = servers
            .bookmarks()
            .get(index)
            .ok_or(ErrorKind::InvalidInput)?;
        let address = format!("{}:{}", bookmark.host.to_ascii_lowercase(), bookmark.port);
        self.reset_keys_at(&address, user)
    }

    pub fn reset_keys_at(&self, address: &str, user: u64) -> io::Result<Option<String>> {
        if self.servers().at(address).is_none() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let slot = format!("{address}\0{user}");
        let id_of = |value: &serde_json::Value| {
            (value["bundle"]["userId"].as_u64() == Some(user))
                .then(|| value["bundle"]["deviceId"].as_str().map(str::to_owned))
                .flatten()
        };
        let made = self.device_file()?;
        let old = match made.get(&slot) {
            Some(value) => id_of(value),
            None if self.forgotten(&slot)? => None,
            None => self
                .imported
                .iter()
                .flat_map(|p| &p.records)
                .filter(|r| {
                    r.store == handoff::Store::Devices && (r.slot == slot || r.slot == address)
                })
                .find_map(|r| {
                    let data = r.decode().ok()?;
                    id_of(&serde_json::from_slice(&data).ok()?)
                }),
        };
        self.forget_account(address, user)?;
        Ok(old)
    }

    /// Whether an imported slot was forgotten here (see `forget_account`).
    /// Markers match whole `\0`-separated components, so forgetting user 7
    /// never touches user 70. A file that cannot be read is an error: a
    /// locked keyring never brings a forgotten identity or its keys back.
    pub(crate) fn forgotten(&self, slot: &str) -> io::Result<bool> {
        let devices = self.device_file()?;
        let epochs = self.epoch_file()?;
        let slot = format!("{slot}\0");
        Ok(devices
            .keys()
            .chain(epochs.iter().map(|(k, _)| k))
            .filter_map(|key| key.strip_prefix(FORGOTTEN))
            .any(|gone| {
                let gone = format!("{}\0", gone.trim_end_matches('\0'));
                slot.starts_with(&gone)
            }))
    }

    /// Mark one saved server to connect to on startup, or none. Only one
    /// server is ever marked.
    pub fn set_connect_on_startup(&self, index: Option<usize>) -> Result<(), crate::AddError> {
        let next = self
            .servers()
            .with_startup(index)
            .map_err(|_| crate::AddError::Invalid)?;
        self.replace_servers(next)
            .map_err(|_| crate::AddError::Storage)
    }

    /// Where to connect when the app opens: back to the server and voice
    /// channel it closed in (if that server is still saved), else the saved
    /// server marked to connect on startup, as 1.0.0's `startupTarget`. A
    /// server that needs a password is left for the person to open.
    pub fn startup_target(&self) -> Option<StartupTarget> {
        let servers = self.servers();
        let saved = servers.bookmarks();
        let resume = match self.setting("resume") {
            Some(v) => Some(v),
            None => self.imported_json("invid.voice.resume"),
        };
        if let Some(r) = resume.filter(|r| r.is_object()) {
            let port = r["port"].as_u64();
            let host = r["host"].as_str();
            if let Some(index) = saved.iter().position(|b| {
                Some(u64::from(b.port.get())) == port
                    && host.is_some_and(|h| b.host.eq_ignore_ascii_case(h))
            }) {
                let channel_id = crate::community::plain_id(&r["channelId"], 128);
                let channel_name = channel_id
                    .as_ref()
                    .map(|_| crate::community::display(&r["channelName"], 100))
                    .filter(|n| !n.is_empty());
                return Some(StartupTarget {
                    index,
                    channel_id,
                    channel_name,
                });
            }
        }
        // Not going back: the bookmark's default channel, if it has one.
        let index = saved.iter().position(|b| b.startup)?;
        let address = format!("{}:{}", saved[index].host, saved[index].port);
        let channel = self.bookmark_layout().channels.get(&address).cloned();
        Some(StartupTarget {
            index,
            channel_id: channel.as_ref().map(|c| c.id.clone()),
            channel_name: channel.map(|c| c.name),
        })
    }

    /// Remember the server (and voice channel) the person is in, so the
    /// next launch goes back there; None forgets it, as a deliberate
    /// disconnect does. Quitting keeps it.
    pub fn save_resume(
        &self,
        place: Option<(usize, Option<&str>, Option<&str>)>,
    ) -> io::Result<()> {
        let value = match place {
            None => serde_json::json!(false),
            Some((index, channel, name)) => {
                let servers = self.servers();
                let b = servers
                    .bookmarks()
                    .get(index)
                    .ok_or(ErrorKind::InvalidInput)?;
                serde_json::json!({"host": b.host, "port": b.port.get(),
                    "channelId": channel, "channelName": channel.and(name)})
            }
        };
        self.save_setting("resume", value)
    }

    pub fn save_resume_at(
        &self,
        address: &str,
        channel: Option<&str>,
        name: Option<&str>,
    ) -> io::Result<()> {
        let servers = self.servers();
        let bookmark = servers
            .at(address)
            .and_then(|i| servers.bookmarks().get(i))
            .ok_or(ErrorKind::InvalidInput)?;
        self.save_setting(
            "resume",
            serde_json::json!({
                "host": bookmark.host, "port": bookmark.port.get(),
                "channelId": channel, "channelName": channel.and(name)
            }),
        )
    }

    pub fn server_names(&self) -> Vec<String> {
        self.servers()
            .bookmarks()
            .iter()
            .map(|b| b.name.clone())
            .collect()
    }
}

/// The list a person last changed here, else the imported one. A file that
/// cannot be opened is an error: never fall back to older trust silently.
fn current(root: &Vault, resume: Option<&[u8]>, imported: &[u8]) -> io::Result<crate::Servers> {
    let path = root.join(SERVERS);
    let saved = if exists(&path)? {
        let mut sealed = read(&path)?;
        root.unseal(&mut sealed, SERVERS_DOMAIN)?.to_vec()
    } else {
        imported.to_vec()
    };
    crate::Servers::read(&saved, resume).map_err(|_| ErrorKind::InvalidData.into())
}

/// The app's folder in the user's data, configuration and cache folders.
const APP_FOLDER: &str = "au.invid.desktop";

fn application_path(base: Option<std::path::PathBuf>) -> io::Result<std::path::PathBuf> {
    let dir = base
        .filter(|p| p.is_absolute())
        .ok_or(ErrorKind::NotFound)?;
    Ok(dir.join(APP_FOLDER))
}

pub(crate) fn exists(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn validate_first_run(root: &Vault, bytes: &mut [u8]) -> io::Result<()> {
    if root.unseal(bytes, FRESH_DOMAIN)?.as_slice() != EMPTY {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(())
}

/// What marks a profile without an identity. Use a distinct protection
/// domain. Never synthesise a 1.0.0 handoff.
fn first_run(root: &Vault) -> io::Result<zeroize::Zeroizing<Vec<u8>>> {
    let sealed = root.seal(&mut EMPTY.to_vec(), FRESH_DOMAIN)?;
    validate_first_run(root, &mut sealed.to_vec())?;
    Ok(sealed)
}

/// The folder of a profile with a key file, as it is without links: systemd's
/// `DynamicUser=` makes `/var/lib/<name>` one. Made, private to this user, if
/// it is missing.
fn own_folder(folder: &Path) -> io::Result<std::path::PathBuf> {
    if !folder.is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    // Before anything is made: the app sets itself up only where there is
    // nothing, and doesn't open a folder with a key file.
    if is_the_apps(&resolved(folder)?) {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "this folder is the desktop app's",
        ));
    }
    make_folder(folder)?;
    folder.canonicalize()
}

/// Whether a folder, without links, is one of the app's or in one.
fn is_the_apps(folder: &Path) -> bool {
    let named = |part: std::path::Component| part.as_os_str().eq_ignore_ascii_case(APP_FOLDER);
    folder.components().any(named)
        // One that is itself a link elsewhere.
        || NativeProfile::install_paths().is_ok_and(|roots| {
            let mut roots = roots.iter().filter_map(|root| resolved(root).ok());
            roots.any(|root| folder.starts_with(root))
        })
}

/// A path without links, as far as it exists.
fn resolved(path: &Path) -> io::Result<std::path::PathBuf> {
    for base in path.ancestors() {
        match base.canonicalize() {
            Ok(real) => {
                let rest = path.strip_prefix(base).map_err(io::Error::other)?;
                let plain = |part| matches!(part, std::path::Component::Normal(_));
                if !rest.components().all(plain) {
                    return Err(ErrorKind::InvalidInput.into());
                }
                return Ok(real.join(rest));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Err(ErrorKind::NotFound.into())
}

fn make_folder(folder: &Path) -> io::Result<()> {
    let mut options = std::fs::DirBuilder::new();
    options.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        options.mode(0o700);
    }
    options.create(folder)
}

fn empty_roots(paths: &[std::path::PathBuf]) -> io::Result<()> {
    for path in paths {
        if !path.is_absolute() || exists(path)? {
            return Err(ErrorKind::AlreadyExists.into());
        }
    }
    Ok(())
}

fn initialise(paths: &[std::path::PathBuf]) -> io::Result<NativeProfile> {
    let root = paths.first().ok_or(ErrorKind::InvalidInput)?;
    empty_roots(paths)?;
    let sealed = first_run(&Vault::system(root)?)?;
    std::fs::create_dir_all(root.parent().ok_or(ErrorKind::InvalidInput)?)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(root)?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir(root)?;
    for path in paths {
        if path != root && exists(path)? {
            return Err(ErrorKind::AlreadyExists.into());
        }
    }
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&sealed)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(root.join(FRESH))
        .map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(root)?.sync_all()?;
    NativeProfile::open(root)
}

fn profile_lock(root: &Path) -> io::Result<File> {
    if !root.is_absolute() || !root.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut opts = File::options();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        let meta = root.symlink_metadata()?;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o022 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        opts.mode(0o600).custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        if root.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        opts.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let lock = opts.open(root.join(LOCK))?;
    let meta = lock.metadata()?;
    if !meta.is_file() {
        return Err(ErrorKind::InvalidInput.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != rustix::process::geteuid().as_raw() || meta.nlink() != 1 {
            return Err(ErrorKind::PermissionDenied.into());
        }
    }
    lock.try_lock()?;
    Ok(lock)
}

fn decode(mut bytes: Vec<u8>) -> io::Result<(Profile, crate::Servers)> {
    let profile = handoff::parse(&handoff::open(&mut bytes)?)?;
    let stored = |key: &str| profile.preferences.get(key).map(String::as_bytes);
    let servers = crate::Servers::read(
        stored("invid.voice.servers").unwrap_or(b"[]"),
        stored("invid.voice.resume"),
    )
    .map_err(|_| ErrorKind::InvalidData)?;
    Ok((profile, servers))
}

/// Load the committed native profile or import a verified 1.0.0 envelope.
/// Only absence of the native file permits import. A locked keyring can
/// also return NotFound, so never use a decryption error to trigger import.
/// The original stays in place for recovery until migration is accepted.
fn load_or_import(app_data: &Path) -> io::Result<(Profile, crate::Servers)> {
    if !app_data.symlink_metadata()?.is_dir() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let target = app_data.join(NATIVE);
    match target.symlink_metadata() {
        Ok(_) => return decode(read(&target)?),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let sealed = read(&app_data.join(handoff::FILE))?;
    let mut tmp = tempfile::NamedTempFile::new_in(app_data)?;
    tmp.write_all(&sealed)?;
    tmp.as_file().sync_all()?;
    let checked = read(tmp.path())?;
    if checked != sealed {
        return Err(ErrorKind::InvalidData.into());
    }
    let profile = decode(checked)?;
    tmp.persist_noclobber(target).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(app_data)?.sync_all()?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn profile_lock_is_exclusive_and_reusable() {
        let dir = tempfile::tempdir().unwrap();
        let first = profile_lock(dir.path()).unwrap();
        assert_eq!(
            profile_lock(dir.path()).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        // Released for a restart while this process still runs.
        first.unlock().unwrap();
        let second = profile_lock(dir.path()).unwrap();
        drop((first, second));
        assert!(profile_lock(dir.path()).is_ok());
        assert!(NativeProfile::open(dir.path()).is_err());
        assert!(profile_lock(dir.path()).is_ok());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn lock_rejects_links() {
        let dir = tempfile::tempdir().unwrap();
        let lock = dir.path().join("native-profile.lock");
        let other = dir.path().join("other");
        fs::write(&other, b"preserve").unwrap();
        std::os::unix::fs::symlink(&other, &lock).unwrap();
        assert!(profile_lock(dir.path()).is_err());
        fs::remove_file(&lock).unwrap();
        fs::hard_link(&other, &lock).unwrap();
        assert!(profile_lock(dir.path()).is_err());
        assert_eq!(fs::read(other).unwrap(), b"preserve");
    }

    #[test]
    fn existing_or_ambiguous_roots_never_initialise() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("new");
        let previous = dir.path().join("legacy");
        fs::create_dir(&previous).unwrap();
        assert!(initialise(&[new.clone(), previous.clone()]).is_err());
        assert!(!new.exists());
        assert!(initialise(&[previous]).is_err());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn first_install_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("native");
        let paths = std::slice::from_ref(&root);
        let fresh = initialise(paths).unwrap();
        assert!(fresh.is_unconfigured());
        assert_eq!(fresh.server_names().len(), 0);
        assert!(!root.join(handoff::FILE).exists());
        assert!(!root.join(NATIVE).exists());
        drop(fresh);
        assert!(NativeProfile::open(&root).unwrap().is_unconfigured());
        assert!(initialise(paths).is_err());
        fs::write(root.join(handoff::FILE), b"recovered").unwrap();
        assert!(NativeProfile::open(&root).is_err());
        fs::remove_file(root.join(handoff::FILE)).unwrap();
        fs::write(root.join(FRESH), b"broken").unwrap();
        assert!(NativeProfile::open(&root).is_err());
        assert!(initialise(paths).is_err());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn a_fresh_profile_makes_one_device_per_server_and_account() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("native");
        let fresh = initialise(std::slice::from_ref(&root)).unwrap();
        let saved = br#"[{"host":"Home.example","port":9987,"name":"Home"},{"host":"work","port":9000,"name":"Work"}]"#;
        fresh
            .replace_servers(crate::Servers::read(saved, None).unwrap())
            .unwrap();
        let first = fresh.device(0, 7).unwrap();
        assert!(first.bundle.valid());
        assert_eq!(first.bundle.user_id, 7);
        // The same one again, and after a restart; another server or account
        // gets its own.
        assert_eq!(fresh.device(0, 7).unwrap().bundle.sig, first.bundle.sig);
        let other = fresh.device(1, 7).unwrap();
        assert_ne!(other.bundle.device_id, first.bundle.device_id);
        assert_ne!(
            fresh.device(0, 8).unwrap().bundle.device_id,
            first.bundle.device_id
        );
        drop(fresh);
        let reopened = NativeProfile::open(&root).unwrap();
        let again = reopened.device(0, 7).unwrap();
        assert_eq!(again.bundle.device_id, first.bundle.device_id);
        assert_eq!(again.bundle.sig, first.bundle.sig);
        // The credential still signs as the bundle says.
        assert!(again.verify().is_ok());
        drop(reopened);
        // A damaged device file is an error, never a new device.
        fs::write(root.join(DEVICES), b"broken").unwrap();
        assert!(NativeProfile::open(&root).unwrap().device(0, 7).is_err());
        let names: Vec<_> = fs::read_dir(&root).unwrap().count().to_string().into();
        assert!(!names.is_empty());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn forgetting_one_account_leaves_similar_ids_alone_and_fails_closed() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let epoch = |user: u64| {
            serde_json::json!({"store":"epochs","slot":format!("home:9987\x00{user}\x00text\x00c\x00000000000001"),
                "data":B64.encode(b"\"secret\"")})
        };
        let mut raw = serde_json::to_vec(&serde_json::json!({"schema":1,"source":"1.0.0",
            "preferences":{"invid.voice.servers":r#"[{"host":"home","port":9987,"name":"Home"}]"#},
            "records":[epoch(7), epoch(70), epoch(700)],"packs":[]}))
        .unwrap();
        fs::write(root.join(handoff::FILE), handoff::seal(&mut raw).unwrap()).unwrap();
        let profile = NativeProfile::open(root).unwrap();
        let slots = |user: u64| {
            profile
                .epoch_slots(&format!("home:9987\x00{user}\x00text\x00"))
                .map(|s| s.len())
        };
        assert_eq!(
            (slots(7).unwrap(), slots(70).unwrap(), slots(700).unwrap()),
            (1, 1, 1)
        );
        profile.forget_account("home:9987", 7).unwrap();
        assert_eq!(
            (slots(7).unwrap(), slots(70).unwrap(), slots(700).unwrap()),
            (0, 1, 1)
        );
        assert!(profile.forgotten("home:9987\x007").unwrap());
        assert!(!profile.forgotten("home:9987\x0070").unwrap());
        assert!(!profile.forgotten("home:99870\x007").unwrap());
        drop(profile);
        // An unreadable file never brings the forgotten keys back.
        for name in [EPOCHS, DEVICES] {
            let kept = fs::read(root.join(name)).unwrap();
            fs::write(root.join(name), b"locked").unwrap();
            let profile = NativeProfile::open(root).unwrap();
            assert!(profile.forgotten("home:9987\x007").is_err());
            assert!(profile.epoch_slots("home:9987\x007\x00text\x00").is_err());
            if name == DEVICES {
                assert!(profile.device(0, 7).is_err());
            }
            drop(profile);
            fs::write(root.join(name), kept).unwrap();
        }
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn a_saved_server_goes_while_another_one_is_open() {
        use crate::discovery::Failure;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("native");
        let profile = std::sync::Arc::new(initialise(std::slice::from_ref(&root)).unwrap());
        let saved = br#"[{"host":"home","port":9987,"name":"Home"},{"host":"work","port":9000,"name":"Work"}]"#;
        profile
            .replace_servers(crate::Servers::read(saved, None).unwrap())
            .unwrap();
        let discovery = crate::discovery::Discovery::new(profile.clone()).unwrap();
        // A session is open on Work: Home may go, Work itself may not yet.
        let session = discovery.hold("Work:9000");
        assert_eq!(
            discovery.block_on(discovery.remove("work:9000")),
            Err(Failure::Busy)
        );
        assert_eq!(discovery.block_on(discovery.remove("home:9987")), Ok(()));
        // The session still finds its server, now in the first place.
        assert_eq!(profile.server_names(), ["Work"]);
        assert_eq!(profile.servers().at("work:9000"), Some(0));
        drop(session);
        // Every bookmark stays connected until the person says otherwise, the
        // choice is kept, and it goes with the bookmark.
        assert_eq!(discovery.staying(), ["work:9000"]);
        let set = |address: &str, on| {
            discovery.block_on(discovery.set_stay_connected(address.into(), on))
        };
        assert_eq!(set("home:9987", false), Err(Failure::InvalidBookmark));
        assert_eq!(set("work:9000", false), Ok(()));
        assert!(!discovery.stay_connected("work:9000") && discovery.staying().is_empty());
        discovery
            .block_on(discovery.edit("work:9000", "Work", "office:9000"))
            .unwrap();
        assert!(!discovery.stay_connected("office:9000"));
        discovery
            .block_on(discovery.edit("office:9000", "Work", "work:9000"))
            .unwrap();
        // The old mark for startup limits nothing, and stays as it was.
        assert_eq!(set("work:9000", true), Ok(()));
        discovery
            .block_on(discovery.add("later:1", "Later"))
            .unwrap();
        discovery
            .block_on(discovery.set_startup(Some("later:1".into())))
            .unwrap();
        assert_eq!(discovery.staying(), ["work:9000", "later:1"]);
        assert_eq!(profile.startup_target().unwrap().index, 1);
        discovery.block_on(discovery.remove("later:1")).unwrap();
        // The last one can go too, and a second removal finds nothing.
        assert_eq!(discovery.block_on(discovery.remove("work:9000")), Ok(()));
        assert!(profile.server_names().is_empty());
        assert_eq!(
            discovery.block_on(discovery.remove("work:9000")),
            Err(Failure::InvalidBookmark)
        );
        drop(discovery);
        drop(profile);
        let reopened = NativeProfile::open(&root).unwrap();
        assert!(reopened.server_names().is_empty());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn leaving_forgets_the_device_and_keys_and_startup_follows_choices() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("native");
        let fresh = initialise(std::slice::from_ref(&root)).unwrap();
        let saved = br#"[{"host":"home","port":9987,"name":"Home"},{"host":"work","port":9000,"name":"Work"}]"#;
        fresh
            .replace_servers(crate::Servers::read(saved, None).unwrap())
            .unwrap();
        let first = fresh.device(0, 7).unwrap();
        let other = fresh.device(1, 7).unwrap();
        fresh
            .save_epochs(vec![
                (
                    "home:9987\x007\x00text\x00c\x00000000000001".into(),
                    zeroize::Zeroizing::new("k1".into()),
                ),
                (
                    "work:9000\x007\x00text\x00c\x00000000000001".into(),
                    zeroize::Zeroizing::new("k2".into()),
                ),
            ])
            .unwrap();
        fresh.forget_account("home:9987", 7).unwrap();
        // Another server keeps its device and keys; this one starts afresh.
        assert!(fresh.epoch_slots("home:9987\x007\x00").unwrap().is_empty());
        assert_eq!(fresh.epoch_slots("work:9000\x007\x00").unwrap().len(), 1);
        assert_eq!(
            fresh.device(1, 7).unwrap().bundle.device_id,
            other.bundle.device_id
        );
        let new = fresh.device(0, 7).unwrap();
        assert_ne!(new.bundle.device_id, first.bundle.device_id);
        assert!(fresh.forgotten("home:9987\x007\x00text\x00").unwrap());
        // Resetting gives back the device to remove and makes a new one next.
        assert_eq!(
            fresh.reset_keys(0, 7).unwrap(),
            Some(new.bundle.device_id.clone())
        );
        assert_ne!(
            fresh.device(0, 7).unwrap().bundle.device_id,
            new.bundle.device_id
        );
        assert!(fresh.reset_keys(9, 7).is_err());
        assert!(!fresh.forgotten("work:9000\x007\x00text\x00").unwrap());

        // Connect on startup: one server at most, and the place the app
        // closed in comes first while that server is saved.
        assert_eq!(fresh.startup_target(), None);
        fresh.set_connect_on_startup(Some(1)).unwrap();
        assert_eq!(fresh.startup_target().unwrap().index, 1);
        fresh.set_connect_on_startup(Some(0)).unwrap();
        assert_eq!(
            fresh
                .servers()
                .bookmarks()
                .iter()
                .filter(|b| b.startup)
                .count(),
            1
        );
        assert!(fresh.set_connect_on_startup(Some(5)).is_err());
        fresh
            .save_resume(Some((1, Some("lobby"), Some("Lobby"))))
            .unwrap();
        let target = fresh.startup_target().unwrap();
        assert_eq!(
            (
                target.index,
                target.channel_id.as_deref(),
                target.channel_name.as_deref()
            ),
            (1, Some("lobby"), Some("Lobby"))
        );
        // Connected without a voice channel: back to the server only, and
        // ahead of the one marked for startup.
        fresh.save_resume(Some((1, None, Some("Lobby")))).unwrap();
        assert_eq!(
            fresh.startup_target(),
            Some(StartupTarget {
                index: 1,
                channel_id: None,
                channel_name: None
            })
        );
        fresh.save_resume(None).unwrap();
        assert_eq!(fresh.startup_target().unwrap().index, 0);
        fresh.set_connect_on_startup(None).unwrap();
        assert_eq!(fresh.startup_target(), None);
        // The restart after an update opens the profile while this runs.
        fresh.release().unwrap();
        assert!(profile_lock(&root).is_ok());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn added_servers_persist_and_report_why_they_fail() {
        use crate::AddError;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("native");
        let profile = initialise(std::slice::from_ref(&root)).unwrap();
        assert_eq!(profile.add_server("Home.example:9000", " Home "), Ok(0));
        assert_eq!(profile.add_server("[::1]", ""), Ok(1));
        assert_eq!(
            profile.add_server("home.example:9000", "Again"),
            Err(AddError::Duplicate)
        );
        assert_eq!(
            profile.add_server("not an address", ""),
            Err(AddError::Invalid)
        );
        assert_eq!(profile.server_names(), ["Home", "::1"]);
        drop(profile);
        let reopened = NativeProfile::open(&root).unwrap();
        assert_eq!(reopened.server_names(), ["Home", "::1"]);
        assert!(!reopened.is_unconfigured() || reopened.servers().bookmarks().len() == 2);
    }

    #[test]
    fn bridge_required() {
        let dir = tempfile::tempdir().unwrap();
        assert!(NativeProfile::open(dir.path()).is_err());
        fs::create_dir(dir.path().join(handoff::FILE)).unwrap();
        assert!(NativeProfile::open(dir.path()).is_err());
        assert!(!dir.path().join(NATIVE).exists());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn changed_servers_persist_beside_the_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut source = br#"{"schema":1,"source":"1.0.0","preferences":{"invid.voice.servers":"[{\"host\":\"home\",\"port\":9987,\"name\":\"Home\"},{\"host\":\"work\",\"port\":9000,\"name\":\"Work\",\"pin\":\"AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB:AB\",\"serverId\":\"srv\"}]"},"records":[],"packs":[]}"#.to_vec();
        let sealed = handoff::seal(&mut source).unwrap();
        fs::write(root.join(handoff::FILE), &sealed).unwrap();
        let profile = NativeProfile::open(root).unwrap();
        let next = profile
            .servers()
            .trusted(1, [0xcd; 32], "rebuilt", "Work")
            .unwrap();
        profile.replace_servers(next).unwrap();
        profile
            .replace_servers(profile.servers().without(0).unwrap())
            .unwrap();
        assert_eq!(profile.server_names(), ["Work"]);
        // Pins written here are kept beside the import too.
        let slot = "h:1\u{0}2".to_owned();
        let pinned = serde_json::json!([1]);
        profile
            .save_pins(vec![(slot.clone(), pinned.clone())])
            .unwrap();
        assert_eq!(profile.pin_slots("h:1\0").unwrap()[&slot], pinned);
        assert!(profile.pin_slots("h:2\0").unwrap().is_empty());
        drop(profile);
        // The import is untouched and the changed list wins on the next start.
        assert_eq!(read(&root.join(NATIVE)).unwrap(), *sealed);
        let profile = NativeProfile::open(root).unwrap();
        assert_eq!(profile.pin_slots("h:1\0").unwrap().len(), 1);
        let servers = profile.servers();
        assert_eq!(servers.bookmarks().len(), 1);
        assert_eq!(servers.bookmarks()[0].pin, Some([0xcd; 32]));
        assert_eq!(servers.bookmarks()[0].server_id.as_deref(), Some("rebuilt"));
        drop(profile);
        // A damaged list is an error, never a return to the older trust.
        fs::write(root.join(SERVERS), b"broken").unwrap();
        assert!(NativeProfile::open(root).is_err());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn protected_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let bridge = root.join(handoff::FILE);
        let native = root.join(NATIVE);
        let mut source =
            br#"{"schema":1,"source":"1.0.0","preferences":{"invid.name":"original"},"records":[
            {"store":"devices","slot":"account\u0000device","data":"eyJpZCI6MX0"},
            {"store":"epochs","slot":"archive","data":"eyJpZCI6Mn0"},
            {"store":"pins","slot":"server","data":"eyJpZCI6M30"}
        ],"packs":[]}"#
                .to_vec();
        let mut corrupt = br#"{"schema":1,"source":"1.0.0","preferences":{"invid.voice.servers":"[{}]"},"records":[],"packs":[]}"#.to_vec();
        fs::write(&bridge, handoff::seal(&mut corrupt).unwrap()).unwrap();
        assert!(NativeProfile::open(root).is_err());
        assert!(!native.exists());
        let sealed = handoff::seal(&mut source).unwrap();
        fs::write(&bridge, &sealed).unwrap();
        assert_eq!(
            NativeProfile::open(root)
                .unwrap()
                .imported
                .as_ref()
                .unwrap()
                .preferences["invid.name"],
            "original"
        );
        let active = NativeProfile::open(root).unwrap();
        assert!(NativeProfile::open(root).is_err());
        drop(active);
        assert!(NativeProfile::open(root).is_ok());
        assert_eq!(read(&native).unwrap(), *sealed);
        fs::remove_file(&bridge).unwrap();
        assert_eq!(
            NativeProfile::open(root)
                .unwrap()
                .imported
                .as_ref()
                .unwrap()
                .preferences["invid.name"],
            "original"
        );
        let reopened = NativeProfile::open(root).unwrap();
        assert_eq!(reopened.imported.as_ref().unwrap().records.len(), 3);
        for (idx, (store, slot)) in [
            (handoff::Store::Devices, "account\0device"),
            (handoff::Store::Epochs, "archive"),
            (handoff::Store::Pins, "server"),
        ]
        .into_iter()
        .enumerate()
        {
            let record = &reopened.imported.as_ref().unwrap().records[idx];
            assert!(record.store == store && record.slot == slot);
            assert_eq!(
                record.decode().unwrap().as_slice(),
                format!(r#"{{"id":{}}}"#, idx + 1).as_bytes()
            );
        }
        drop(reopened);
        fs::write(&bridge, &sealed).unwrap();
        let mut modified = sealed.to_vec();
        *modified.last_mut().unwrap() ^= 1;
        fs::write(&native, &modified).unwrap();
        assert!(NativeProfile::open(root).is_err());
        assert_eq!(read(&native).unwrap(), modified);
        fs::write(&native, b"broken").unwrap();
        assert!(NativeProfile::open(root).is_err());
        assert_eq!(read(&native).unwrap(), b"broken");
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires disposable OS keyring"]
fn concurrent_first_seal_preserves_every_ciphertext() {
    use invid_devices::protection::protect;
    let domain = tempfile::tempdir().unwrap();
    let entropy = domain.path().as_os_str().as_encoded_bytes();
    let start = std::sync::Barrier::new(6);
    let sealed = std::thread::scope(|scope| {
        let jobs: Vec<_> = (0..6u8)
            .map(|n| {
                let barrier = &start;
                scope.spawn(move || {
                    barrier.wait();
                    protect(&mut [n], &mut entropy.to_vec(), true).unwrap()
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| job.join().unwrap())
            .collect::<Vec<_>>()
    });
    for (n, mut data) in sealed.into_iter().enumerate() {
        assert_eq!(
            protect(&mut data, &mut entropy.to_vec(), false)
                .unwrap()
                .as_slice(),
            &[n as u8]
        );
    }
}
