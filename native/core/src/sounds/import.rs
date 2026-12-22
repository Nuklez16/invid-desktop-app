//! Local imports are additional protected packs. Never modify the bridge archive.
//!
//! A folder imports in one of three ways: by its `pack.ini`, by TeamSpeak's
//! `settings.ini`, or by files named after the events. The whole pack or
//! nothing is added.
use super::{
    B64, EVENTS, Engine, MAX, NativeProfile, decode,
    pack::{self, Choice, Info, Value},
};
use invid_devices::protection::protect;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const DOMAIN: &[u8] = b"au.invid.desktop:native-sounds:v1";
const PREFIX: &str = "native-sound-pack-";
/// Beside a sealed pack: its name, version and author, so the pack list
/// can show them without unsealing every pack each time it is drawn.
const INFO_SUFFIX: &str = ".info.json";
/// Files looked at in a folder without a pack file.
const MAX_FILES: usize = 256;
type Clips = BTreeMap<String, String>;
type Failure = &'static str;

/// A pack as kept: its clips by event, and from 1.8 its description and
/// the events it makes silent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    info: Info,
    clips: Clips,
    #[serde(default)]
    silent: BTreeSet<String>,
}

/// The stored forms: packs added before 1.8 hold only the clips. A pack
/// with no description and no silent events is still written that way, so
/// the same files still give the same pack.
#[derive(Deserialize)]
#[serde(untagged)]
enum Form {
    Described(Stored),
    Clips(Clips),
}

impl Stored {
    fn to_json(&self) -> serde_json::Result<Vec<u8>> {
        if self.info.is_empty() && self.silent.is_empty() {
            serde_json::to_vec(&self.clips)
        } else {
            serde_json::to_vec(self)
        }
    }

    fn from_json(data: &[u8]) -> Option<Self> {
        Some(match serde_json::from_slice(data).ok()? {
            Form::Described(mut stored) => {
                stored.info = stored.info.cleaned();
                stored
            }
            Form::Clips(clips) => Self {
                clips,
                ..Default::default()
            },
        })
    }
}

/// What an import added, for the person to be told.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub id: String,
    pub info: Info,
    /// The events the pack has a sound for.
    pub events: Vec<&'static str>,
    /// How many events it makes silent.
    pub silent: usize,
    /// Read from TeamSpeak's `settings.ini`.
    pub teamspeak: bool,
    /// TeamSpeak sounds with no matching event in Invid.
    pub unmatched: Vec<String>,
    /// TeamSpeak lines passed over, each with why.
    pub skipped: Vec<String>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Imported {
    /// "12 sounds imported, 3 TeamSpeak sounds have no matching event in Invid."
    pub fn summary(&self) -> String {
        let mut text = format!("{} imported", plural(self.events.len(), "sound", "sounds"));
        if self.silent > 0 {
            text += &format!(", {} silent", plural(self.silent, "event", "events"));
        }
        if !self.unmatched.is_empty() {
            text += &format!(
                ", {} no matching event in Invid",
                plural(
                    self.unmatched.len(),
                    "TeamSpeak sound has",
                    "TeamSpeak sounds have"
                )
            );
        }
        if !self.skipped.is_empty() {
            text += &format!(
                ", {} skipped",
                plural(self.skipped.len(), "TeamSpeak line", "TeamSpeak lines")
            );
        }
        text + "."
    }
}

fn format_ok(name: &Path) -> bool {
    name.extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .is_some_and(|ext| {
            matches!(
                ext.as_str(),
                "wav" | "mp3" | "flac" | "m4a" | "ogg" | "oga" | "webm" | "opus"
            )
        })
}

fn file_id(name: &Path) -> Option<&'static str> {
    if !format_ok(name) {
        return None;
    }
    pack::event_id(name.file_stem()?.to_str()?)
}

/// Reads one sound into the pack, within what is left of the size limit.
fn take(path: &Path, budget: &mut usize, error: &str) -> Result<String, String> {
    let mut data = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| error.to_owned())?
        .take((*budget + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| error.to_owned())?;
    *budget = budget
        .checked_sub(data.len())
        .ok_or("A pack can contain up to 20 MiB of audio.")?;
    let encoded = B64.encode(&data);
    decode::decode(data).ok_or_else(|| {
        format!(
            "{}: use a decodable mono or stereo clip of up to ten seconds.",
            path.file_name().unwrap_or_default().to_string_lossy()
        )
    })?;
    Ok(encoded)
}

/// A folder without a pack file: files named after the events.
fn read_pack(files: Vec<PathBuf>) -> Result<Stored, String> {
    let mut clips = Clips::new();
    let mut budget = MAX;
    for path in files {
        let Some(id) = file_id(&path) else {
            continue;
        };
        if clips.contains_key(id) {
            return Err("Choose only one file for each sound.".into());
        }
        let error = "Cannot read the selected sound file.";
        if !path.symlink_metadata().map_err(|_| error)?.is_file() {
            return Err(error.into());
        }
        clips.insert(id.to_owned(), take(&path, &mut budget, error)?);
    }
    if clips.is_empty() {
        return Err(
            "Choose files named for events, such as connected.wav or mic_muted.mp3.".into(),
        );
    }
    Ok(Stored {
        clips,
        ..Default::default()
    })
}

/// A file a pack file names, found inside the folder: not a link, not
/// through one, and no deeper than one folder.
fn locate(folder: &Path, written: &str) -> Result<PathBuf, String> {
    let parts = pack::relative(written)?;
    let mut path = folder.to_path_buf();
    for (i, part) in parts.iter().enumerate() {
        path.push(part);
        let meta = path
            .symlink_metadata()
            .map_err(|_| format!("cannot find {written}"))?;
        let last = i + 1 == parts.len();
        if meta.file_type().is_symlink() {
            return Err(format!("{written} is a link: use the file itself"));
        }
        if last && !meta.is_file() {
            return Err(format!("{written} is not a file"));
        }
        if !last && !meta.is_dir() {
            return Err(format!("cannot find {written}"));
        }
    }
    let inside = match (path.canonicalize(), folder.canonicalize()) {
        (Ok(file), Ok(folder)) => file.starts_with(folder),
        _ => false,
    };
    if !inside {
        return Err(format!("{written} is outside the pack folder"));
    }
    if !format_ok(&path) {
        return Err(format!(
            "{written} is not a sound file Invid reads (wav, mp3, flac, ogg, oga, opus, m4a, webm)"
        ));
    }
    Ok(path)
}

/// A pack or TeamSpeak file's text, if the folder has one (any case).
fn text_file(folder: &Path, name: &str) -> Result<Option<String>, String> {
    let Some(path) = std::fs::read_dir(folder)
        .map_err(|_| "Cannot read the selected folder.".to_owned())?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
    else {
        return Ok(None);
    };
    let unreadable = || format!("Cannot read {name}.");
    if !path.symlink_metadata().map_err(|_| unreadable())?.is_file() {
        return Err(unreadable());
    }
    let mut data = Vec::new();
    std::fs::File::open(&path)
        .map_err(|_| unreadable())?
        .take(pack::MAX_TEXT + 1)
        .read_to_end(&mut data)
        .map_err(|_| unreadable())?;
    if data.len() as u64 > pack::MAX_TEXT {
        return Err(format!("{name} is too long: keep it under 64 KiB."));
    }
    Ok(Some(String::from_utf8_lossy(&data).into_owned()))
}

/// A folder with `pack.ini`.
fn read_pack_file(folder: &Path, text: &str) -> Result<Stored, String> {
    let parsed = pack::parse_pack(text)?;
    let mut stored = Stored {
        info: parsed.info,
        ..Default::default()
    };
    let mut budget = MAX;
    for (line, event, choice) in parsed.sounds {
        match choice {
            Choice::Silent => {
                stored.silent.insert(event.to_owned());
            }
            Choice::File(file) => {
                let at = |problem: String| format!("{}, line {line}: {problem}", pack::PACK_FILE);
                let path = locate(folder, &file).map_err(at)?;
                let clip = take(&path, &mut budget, &format!("Cannot read {file}."))
                    .map_err(|e| at(e.trim_end_matches('.').to_owned()))?;
                stored.clips.insert(event.to_owned(), clip);
            }
        }
    }
    Ok(stored)
}

/// TeamSpeak's way of naming a voice per kind of person, read as neutral.
const CLIENT_TYPE: &str = "${clientType}";

/// A folder with TeamSpeak's `settings.ini`: the lines that map to an
/// event, the most fitting key first for each.
fn read_teamspeak(
    folder: &Path,
    ts: pack::TeamSpeak,
) -> Result<(Stored, Vec<String>, Vec<String>), String> {
    let mut skipped = Vec::new();
    // By event: (rank, line, file), or silent when every key is empty.
    let mut chosen: BTreeMap<&'static str, Option<(usize, usize, PathBuf)>> = BTreeMap::new();
    for m in ts.mapped {
        let file = match m.value {
            Value::Empty => {
                chosen.entry(m.event).or_insert(None);
                continue;
            }
            Value::Other => {
                skipped.push(format!("{}: only a single play(\"file\") is read", m.key));
                continue;
            }
            Value::File(file) => file,
        };
        let found = if file.contains(CLIENT_TYPE) {
            ["neutral", "male", "female"]
                .iter()
                .map(|kind| locate(folder, &file.replace(CLIENT_TYPE, kind)))
                .find(Result::is_ok)
                .unwrap_or_else(|| locate(folder, &file.replace(CLIENT_TYPE, "neutral")))
        } else {
            locate(folder, &file)
        };
        let path = match found {
            Ok(path) => path,
            Err(why) => {
                skipped.push(format!("{}: {why}", m.key));
                continue;
            }
        };
        let slot = chosen.entry(m.event).or_insert(None);
        if slot.as_ref().is_none_or(|(rank, ..)| m.rank < *rank) {
            *slot = Some((m.rank, m.line, path));
        }
    }
    let mut stored = Stored {
        info: ts.info,
        ..Default::default()
    };
    let mut budget = MAX;
    for (event, choice) in chosen {
        match choice {
            None => {
                stored.silent.insert(event.to_owned());
            }
            Some((_, line, path)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let clip = take(&path, &mut budget, &format!("Cannot read {name}."))
                    .map_err(|e| format!("{}, line {line}: {e}", pack::TEAMSPEAK_FILE))?;
                stored.clips.insert(event.to_owned(), clip);
            }
        }
    }
    if stored.clips.is_empty() {
        return Err(format!(
            "{} has no sounds Invid can use.",
            pack::TEAMSPEAK_FILE
        ));
    }
    Ok((stored, ts.unmatched, skipped))
}

/// Reads a pack folder: its pack file, else TeamSpeak's, else file names.
fn read_folder(folder: &Path) -> Result<(Stored, Imported), String> {
    let mut summary = Imported::default();
    let stored = if let Some(text) = text_file(folder, pack::PACK_FILE)? {
        read_pack_file(folder, &text)?
    } else if let Some(ts) =
        text_file(folder, pack::TEAMSPEAK_FILE)?.and_then(|t| pack::parse_teamspeak(&t))
    {
        let (stored, unmatched, skipped) = read_teamspeak(folder, ts)?;
        summary.teamspeak = true;
        summary.unmatched = unmatched;
        summary.skipped = skipped;
        stored
    } else {
        let files: Vec<PathBuf> = std::fs::read_dir(folder)
            .map_err(|_| "Cannot read the selected folder.".to_owned())?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .take(MAX_FILES)
            .collect();
        read_pack(files)?
    };
    summary.info = stored.info.clone();
    summary.events = EVENTS
        .iter()
        .map(|e| e.id)
        .filter(|id| stored.clips.contains_key(*id))
        .collect();
    summary.silent = stored.silent.len();
    Ok((stored, summary))
}

fn valid(key: &str) -> bool {
    key.len() == 64 && key.bytes().all(|c| c.is_ascii_hexdigit())
}
fn fingerprint(data: &[u8]) -> String {
    use aws_lc_rs::digest::{SHA256, digest};
    let mut key = String::new();
    for byte in digest(&SHA256, data).as_ref() {
        use std::fmt::Write;
        write!(key, "{byte:02x}").unwrap();
    }
    key
}
fn load(root: &Path, key: &str) -> Option<Stored> {
    if !valid(key) {
        return None;
    }
    let path = root.join(format!("{PREFIX}{key}.sealed"));
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut sealed = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take((MAX * 2) as u64)
        .read_to_end(&mut sealed)
        .ok()?;
    let data = protect(&mut sealed, &mut DOMAIN.to_vec(), false).ok()?;
    if fingerprint(&data) != key {
        return None;
    }
    Stored::from_json(&data)
}
fn persist(root: &Path, pack: &Stored) -> io::Result<String> {
    let mut data = pack.to_json()?;
    let key = fingerprint(&data);
    let sealed = protect(&mut data, &mut DOMAIN.to_vec(), true)?;
    let mut tmp = tempfile::NamedTempFile::new_in(root)?;
    tmp.write_all(&sealed)?;
    tmp.as_file().sync_all()?;
    let path = root.join(format!("{PREFIX}{key}.sealed"));
    match tmp.persist_noclobber(path) {
        Err(e) if e.error.kind() != io::ErrorKind::AlreadyExists => return Err(e.error),
        _ => {}
    }
    if load(root, &key).as_ref() != Some(pack) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if !pack.info.is_empty() {
        let mut tmp = tempfile::NamedTempFile::new_in(root)?;
        serde_json::to_writer(&mut tmp, &pack.info)?;
        tmp.as_file().sync_all()?;
        tmp.persist(root.join(format!("{PREFIX}{key}{INFO_SUFFIX}")))?;
    }
    Ok(format!("local:{key}"))
}
/// A pack's description, as kept beside it.
pub(super) fn info(root: &Path, key: &str) -> Option<Info> {
    if !valid(key) {
        return None;
    }
    let path = root.join(format!("{PREFIX}{key}{INFO_SUFFIX}"));
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    let info: Info = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(info.cleaned()).filter(|i| !i.is_empty())
}
pub(super) fn local(root: &Path) -> Vec<(String, String)> {
    let mut packs = Vec::new();
    if let Ok(files) = root.read_dir() {
        for entry in files.flatten() {
            let name = entry.file_name();
            let Some(key) = name
                .to_str()
                .and_then(|s| s.strip_prefix(PREFIX))
                .and_then(|s| s.strip_suffix(".sealed"))
                .filter(|k| valid(k))
            else {
                continue;
            };
            let name = info(root, key)
                .map(|i| i.name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| format!("Imported pack {}", &key[..6]));
            packs.push((format!("local:{key}"), name));
        }
    }
    packs.sort();
    packs
}
fn remove(root: &Path, id: &str) -> Result<(), Failure> {
    let key = id
        .strip_prefix("local:")
        .filter(|k| valid(k))
        .ok_or("Only locally imported packs can be removed.")?;
    load(root, key).ok_or("Cannot verify this pack. Unlock your keyring and retry.")?;
    std::fs::remove_file(root.join(format!("{PREFIX}{key}.sealed")))
        .map_err(|_| "Cannot remove the selected pack.")?;
    let _ = std::fs::remove_file(root.join(format!("{PREFIX}{key}{INFO_SUFFIX}")));
    Ok(())
}
impl NativeProfile {
    pub fn remove_sound_pack(&self, id: &str) -> Result<(), Failure> {
        remove(self.folder(), id)
    }

    /// Adds the pack in a folder: by its `pack.ini`, TeamSpeak's
    /// `settings.ini`, or files named after the events.
    pub fn import_sound_folder(&self, folder: &Path) -> Result<Imported, String> {
        let (stored, mut summary) = read_folder(folder)?;
        summary.id = persist(self.folder(), &stored).map_err(|_| {
            "Cannot protect the new sound pack. Unlock your keyring and retry.".to_owned()
        })?;
        Ok(summary)
    }
}

/// What a pack has for one event.
pub(super) enum Lookup<'a> {
    Clip(&'a str),
    Silent,
    Unset,
}

#[derive(Default)]
pub(super) struct Cache(Option<(String, Stored)>);
impl Cache {
    pub(super) fn lookup(&mut self, root: &Path, key: &str, event: &str) -> Lookup<'_> {
        if self.0.as_ref().is_none_or(|(id, _)| id != key) {
            self.0 = load(root, key).map(|pack| (key.into(), pack));
        }
        let Some((_, pack)) = &self.0 else {
            return Lookup::Unset;
        };
        match pack.clips.get(event) {
            Some(data) => Lookup::Clip(data),
            None if pack.silent.contains(event) => Lookup::Silent,
            None => Lookup::Unset,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A short mono 16-bit WAV of `ms` milliseconds at 24 kHz.
    fn wav(ms: usize) -> Vec<u8> {
        let samples = 24 * ms;
        let bytes = samples * 2;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((36 + bytes) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        out.extend_from_slice(&24_000u32.to_le_bytes());
        out.extend_from_slice(&48_000u32.to_le_bytes());
        out.extend_from_slice(b"\x02\0\x10\0data");
        out.extend_from_slice(&(bytes as u32).to_le_bytes());
        for i in 0..samples {
            out.extend_from_slice(&(((i % 48) as i16 - 24) * 500).to_le_bytes());
        }
        out
    }

    fn folder(files: &[(&str, &[u8])]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, data) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, data).unwrap();
        }
        dir
    }

    #[test]
    fn names_are_restricted_to_known_events() {
        assert_eq!(file_id(Path::new("Mic Muted.WAV")), Some("mic_muted"));
        assert_eq!(file_id(Path::new("user-left.mp3")), Some("user_left"));
        assert_eq!(
            file_id(Path::new("member lost connection.ogg")),
            Some("member_lost_connection")
        );
        assert_eq!(file_id(Path::new("connected.mp3.exe")), None);
        assert_eq!(file_id(Path::new("secret.wav")), None);
        assert!(!valid("../pack"));
    }

    #[test]
    fn a_folder_with_a_pack_file() {
        let clip = wav(50);
        let dir = folder(&[
            (
                "pack.ini",
                b"[info]\nname = My pack\nversion = 1.0\nauthor = Someone\n[sounds]\n\
                  connected = play(\"welcome.wav\")  # TeamSpeak style\n\
                  mic_muted = sub/muted.wav\nuser_left =\n",
            ),
            ("welcome.wav", &clip),
            ("sub/muted.wav", &clip),
            // Named for an event but not listed: the pack file decides.
            ("poke.wav", &clip),
        ]);
        let (stored, summary) = read_folder(dir.path()).unwrap();
        assert_eq!(summary.events, ["connected", "mic_muted"]);
        assert_eq!(summary.silent, 1);
        assert_eq!(summary.info.name, "My pack");
        assert!(!summary.teamspeak);
        assert_eq!(summary.summary(), "2 sounds imported, 1 event silent.");
        assert!(stored.silent.contains("user_left"));
        assert!(!stored.clips.contains_key("poke"));
    }

    #[test]
    fn pack_file_errors_name_the_line_and_the_file() {
        let clip = wav(50);
        let err = |ini: &str, extra: &[(&str, &[u8])]| {
            let mut files = vec![("pack.ini", ini.as_bytes())];
            files.extend_from_slice(extra);
            read_folder(folder(&files).path()).unwrap_err()
        };
        assert_eq!(
            err("[sounds]\nconnected = gone.wav\n", &[]),
            "pack.ini, line 2: cannot find gone.wav"
        );
        assert_eq!(
            err("[sounds]\nconnected = ../x.wav\n", &[]),
            "pack.ini, line 2: ../x.wav is outside the pack folder"
        );
        assert_eq!(
            err(
                "[sounds]\npoke = a.wav\nconnected = a/b/c.wav\n",
                &[("a.wav", &clip)]
            ),
            "pack.ini, line 3: a/b/c.wav is too deep: keep sounds in the pack folder or one folder inside it"
        );
        assert_eq!(
            err("[sounds]\nconnected = notes.txt\n", &[("notes.txt", b"hi")]),
            "pack.ini, line 2: notes.txt is not a sound file Invid reads (wav, mp3, flac, ogg, oga, opus, m4a, webm)"
        );
        assert_eq!(
            err(
                "[sounds]\nconnected = bad.wav\n",
                &[("bad.wav", b"RIFF junk")]
            ),
            "pack.ini, line 2: bad.wav: use a decodable mono or stereo clip of up to ten seconds"
        );
        assert_eq!(
            err(
                "[sounds]\nconnected = a.wav\nconnected = a.wav\n",
                &[("a.wav", &clip)]
            ),
            "pack.ini, line 3: connected is already set on line 2"
        );
        assert_eq!(
            err("[sounds]\nconected = a.wav\n", &[("a.wav", &clip)]),
            "pack.ini, line 2: there is no sound called conected. Did you mean connected?"
        );
        // Too long a clip.
        assert!(
            err(
                "[sounds]\nconnected = long.wav\n",
                &[("long.wav", &wav(11_000))]
            )
            .contains("up to ten seconds")
        );
        // An unreadable pack file.
        let dir = folder(&[]);
        std::fs::create_dir(dir.path().join("pack.ini")).unwrap();
        assert_eq!(
            read_folder(dir.path()).unwrap_err(),
            "Cannot read pack.ini."
        );
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_refused() {
        let clip = wav(50);
        let outside = folder(&[("secret.wav", &clip)]);
        let dir = folder(&[("pack.ini", b"[sounds]\nconnected = link.wav\n")]);
        std::os::unix::fs::symlink(
            outside.path().join("secret.wav"),
            dir.path().join("link.wav"),
        )
        .unwrap();
        assert_eq!(
            read_folder(dir.path()).unwrap_err(),
            "pack.ini, line 2: link.wav is a link: use the file itself"
        );
        let dir = folder(&[("pack.ini", b"[sounds]\nconnected = sub/secret.wav\n")]);
        std::os::unix::fs::symlink(outside.path(), dir.path().join("sub")).unwrap();
        assert!(
            read_folder(dir.path())
                .unwrap_err()
                .contains("sub/secret.wav is a link")
        );
    }

    #[test]
    fn a_teamspeak_pack_imports_as_it_is() {
        let clip = wav(40);
        let names = [
            "connected_welcome.wav",
            "disconnected.wav",
            "connection_lost.wav",
            "you_were_poked.wav",
            "filetransfer_complete.wav",
            "whisperlist_is_empty.wav",
            "mic_click_off.wav",
            "mic_click_on.wav",
            "channel_created.wav",
            // Only the male voice of this one, and no voice at all of
            // the "moved to your channel" sound.
            "male_connection_connected_currentchannel.wav",
            "neutral_connection_connectionlost_currentchannel.wav",
            "female_connection_connectionlost_currentchannel.wav",
            "channel_switched.wav",
            "you_were_banned.wav",
            "chat_message_inbound.wav",
            "mic_muted.wav",
            "away_activated.wav",
        ];
        let mut files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, clip.as_slice())).collect();
        let ini = format!(
            "{}OTHER_FILETRANSFER_FAILED = play(\"a.wav\"); play(\"b.wav\")\n",
            pack::tests::TEAMSPEAK_SAMPLE
        );
        files.push(("settings.ini", ini.as_bytes()));
        let dir = folder(&files);
        let neutral = wav(70);
        std::fs::write(
            dir.path()
                .join("neutral_connection_connectionlost_currentchannel.wav"),
            &neutral,
        )
        .unwrap();
        let (stored, summary) = read_folder(dir.path()).unwrap();
        assert!(summary.teamspeak);
        assert_eq!(summary.info.name, "Teamspeak 2 SoundPack");
        assert_eq!(summary.info.version, "1.0");
        assert_eq!(summary.info.author, "Hunterpl");
        assert_eq!(
            summary.events,
            [
                "connected",
                "disconnected",
                "connection_lost",
                "banned",
                "channel_switched",
                "channel_created",
                "user_joined",
                "member_lost_connection",
                "mic_muted",
                "ptt_on",
                "ptt_off",
                "poke",
                "dm_received",
                "away_on",
                "file_done",
            ]
        );
        assert_eq!(summary.unmatched, ["OTHER_WHISPERLIST_EMPTY"]);
        assert_eq!(summary.skipped.len(), 2, "{:?}", summary.skipped);
        assert!(
            summary.skipped[0].starts_with("CLIENT_MOVED_TO_CURRENT_CHANNEL_APPEARS: cannot find")
        );
        assert!(summary.skipped[1].starts_with("OTHER_FILETRANSFER_FAILED: only a single"));
        assert_eq!(
            summary.summary(),
            "15 sounds imported, 1 TeamSpeak sound has no matching event in Invid, 2 TeamSpeak lines skipped."
        );
        // The neutral voice is preferred to the others.
        assert_eq!(stored.clips["member_lost_connection"], B64.encode(&neutral));
        assert!(stored.silent.is_empty());
        // A pack file wins over TeamSpeak's.
        std::fs::write(
            dir.path().join("Pack.INI"),
            "[sounds]\npoke = mic_muted.wav\n",
        )
        .unwrap();
        assert_eq!(read_folder(dir.path()).unwrap().1.events, ["poke"]);
    }

    #[test]
    fn empty_teamspeak_lines_silence_and_the_best_key_wins() {
        let a = wav(30);
        let b = wav(60);
        let dir = folder(&[
            (
                "settings.ini",
                b"[soundfiles]\nCLIENT_CONNECTION_CONNECTED_CURRENT_CHANNEL = play(\"b.wav\")\n\
                  CLIENT_SWITCHED_TO_CURRENT_CHANNEL_APPEARS = play(\"a.wav\")\n\
                  CLIENT_SWITCHED_FROM_CURRENT_CHANNEL_DISAPPEARS =\n\
                  CONNECTION_CONNECTED = play(\"/etc/passwd\")\n",
            ),
            ("a.wav", &a),
            ("b.wav", &b),
        ]);
        let (stored, summary) = read_folder(dir.path()).unwrap();
        assert_eq!(stored.clips["user_joined"], B64.encode(&a));
        assert!(stored.silent.contains("user_left"));
        assert_eq!(
            summary.skipped,
            ["CONNECTION_CONNECTED: /etc/passwd is outside the pack folder"]
        );
    }

    #[test]
    fn a_plain_folder_still_imports_by_file_name() {
        let clip = wav(50);
        let dir = folder(&[
            ("Mic Muted.WAV", &clip),
            ("member-kicked.wav", &clip),
            ("readme.txt", b"hello"),
            // A settings.ini that is not TeamSpeak's is passed over.
            ("settings.ini", b"[general]\nx=1\n"),
        ]);
        let (stored, summary) = read_folder(dir.path()).unwrap();
        assert_eq!(summary.events, ["member_kicked", "mic_muted"]);
        assert!(stored.info.is_empty());
        // Stored as packs were before, so the same files are the same pack.
        let json = stored.to_json().unwrap();
        assert!(serde_json::from_slice::<Clips>(&json).is_ok());
        let dir = folder(&[("a.wav", &clip)]);
        assert_eq!(
            read_folder(dir.path()).unwrap_err(),
            "Choose files named for events, such as connected.wav or mic_muted.mp3."
        );
        let dir = folder(&[("poke.wav", &clip), ("Poke.mp3", &clip)]);
        assert_eq!(
            read_folder(dir.path()).unwrap_err(),
            "Choose only one file for each sound."
        );
    }

    #[test]
    fn the_size_limit_holds_for_every_kind_of_pack() {
        let dir = folder(&[("pack.ini", b"[sounds]\nconnected = big.wav\n")]);
        let big = std::fs::File::create(dir.path().join("big.wav")).unwrap();
        big.set_len((MAX + 10) as u64).unwrap();
        assert_eq!(
            read_folder(dir.path()).unwrap_err(),
            "pack.ini, line 2: A pack can contain up to 20 MiB of audio"
        );
    }

    #[test]
    fn stored_packs_old_and_new_read_back() {
        // Before 1.8: only the clips.
        let old = br#"{"mic_muted":"AAAA","connected":"BBBB"}"#;
        let stored = Stored::from_json(old).unwrap();
        assert_eq!(stored.clips.len(), 2);
        assert!(stored.info.is_empty() && stored.silent.is_empty());
        assert_eq!(
            stored.to_json().unwrap(),
            serde_json::to_vec(&stored.clips).unwrap()
        );
        // From 1.8: with a description and silent events.
        let new = Stored {
            info: Info {
                name: "My pack".into(),
                version: "2".into(),
                author: "Me".into(),
            },
            clips: [("poke".to_owned(), "CCCC".to_owned())].into(),
            silent: ["user_left".to_owned()].into(),
        };
        let back = Stored::from_json(&new.to_json().unwrap()).unwrap();
        assert_eq!(back, new);
        // An altered description is cleaned on the way in.
        let odd = br#"{"info":{"name":"Bad\u0007 name\u202e"},"clips":{}}"#;
        assert_eq!(Stored::from_json(odd).unwrap().info.name, "Bad name");
        assert!(Stored::from_json(b"[1,2]").is_none());
    }

    #[test]
    #[ignore = "requires disposable OS keyring"]
    fn private_pack_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Mic Muted.WAV");
        let wav=b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\xc0\x5d\0\0\x80\xbb\0\0\x02\0\x10\0data\x04\0\0\0\0\0\0\x40";
        std::fs::write(&file, wav).unwrap();
        let pack = read_pack(vec![file.clone()]).unwrap();
        assert!(read_pack(vec![file.clone(), file.clone()]).is_err());
        let id = persist(dir.path(), &pack).unwrap();
        assert_eq!(persist(dir.path(), &pack).unwrap(), id);
        assert_eq!(local(dir.path()).len(), 1);
        let key = id.strip_prefix("local:").unwrap();
        let mut cache = Cache::default();
        assert!(matches!(
            cache.lookup(dir.path(), key, "mic_muted"),
            Lookup::Clip(_)
        ));
        assert!(matches!(
            cache.lookup(dir.path(), key, "poke"),
            Lookup::Unset
        ));
        assert!(remove(dir.path(), "custom:bridge").is_err());
        assert!(remove(dir.path(), "local:../handoff-v1").is_err());
        remove(dir.path(), &id).unwrap();
        assert!(local(dir.path()).is_empty());
        assert_eq!(persist(dir.path(), &pack).unwrap(), id);
        let path = dir.path().join(format!("{PREFIX}{key}.sealed"));
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(remove(dir.path(), &id).is_err());
        assert!(persist(dir.path(), &pack).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
        assert_eq!(std::fs::read(file).unwrap(), wav);
        // A described pack: named in the list, silent events kept.
        let described = Stored {
            info: Info {
                name: "Named".into(),
                ..Default::default()
            },
            silent: ["user_left".to_owned()].into(),
            ..pack
        };
        let id = persist(dir.path(), &described).unwrap();
        let key = id.strip_prefix("local:").unwrap();
        assert!(local(dir.path()).contains(&(id.clone(), "Named".into())));
        assert_eq!(info(dir.path(), key).unwrap().name, "Named");
        assert!(matches!(
            Cache::default().lookup(dir.path(), key, "user_left"),
            Lookup::Silent
        ));
        remove(dir.path(), &id).unwrap();
        assert!(info(dir.path(), key).is_none());
    }
}
