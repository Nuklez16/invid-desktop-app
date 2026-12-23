//! What setup may do, given what it found. Everything here is decided from
//! values and plain file checks, so the tests run on any system. The rules
//! and exit codes are the ones the NSIS installer used.
use crate::{Relation, Stop};
use std::{
    cmp::Ordering,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub const APP: &str = "invid-desktop-app.exe";
pub const UNINSTALLER: &str = "uninstall.exe";
pub const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Invid Desktop";
pub const OLD_KEY: &str = r"Software\invid\Invid Desktop";
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const APPROVED: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Opens `invid:` links, such as invites, with the app. The app writes the
/// same for an install that was there before (`integration/windows.rs`).
pub const SCHEME_KEY: &str = r"Software\Classes\invid";
pub const STAGE: &str = ".invid-install-stage";
pub const RECOVERY: &str = ".invid-bridge-recovery";
pub const PROFILE: &str = "au.invid.desktop";
pub const HANDOFF: &str = "handoff-v1.sealed";
/// The profile the native app opens: imported from 1.0.0, or made by its
/// own first run (`NativeProfile::open_installed`).
const NATIVE_PROFILES: [&str; 2] = ["native-profile-v1.sealed", "native-first-run-v1.sealed"];
pub const BRIDGE: &str = "1.0.0";
pub const NATIVE_MIN: &str = "1.1.0";
/// The name of the shortcuts, in the Start menu and on the desktop.
pub const LINK: &str = "Invid Desktop.lnk";

pub const INCOMPATIBLE: i32 = 10;
pub const DOWNGRADE: i32 = 11;
pub const BRIDGE_REQUIRED: i32 = 12;
pub const DAMAGED: i32 = 13;
pub const ROLLED_BACK: i32 = 14;
pub const RECOVERY_KEPT: i32 = 15;
pub const UNCHECKED: i32 = 16;
pub const RUNNING: i32 = 17;
pub const OCCUPIED: i32 = 18;
pub const MACHINE: i32 = 20;
pub const LOCATION: i32 = 21;
pub const FILES: i32 = 22;
pub const NATIVE_VERSION: i32 = 23;
pub const BRIDGE_FILES: i32 = 24;
pub const LEFTOVERS: i32 = 25;
pub const NEW_PROFILE: i32 = 26;
/// NSIS's own code for a script that stopped: the uninstaller's refusals.
pub const ABORTED: i32 = 2;

pub fn stop(code: i32, message: impl Into<String>) -> Stop {
    Stop {
        code,
        message: message.into(),
    }
}

pub fn ambiguous(code: i32) -> Stop {
    stop(
        code,
        "Setup could not verify the existing Invid installation or profile. Keep those \
         files and reopen Invid 1.0.0 before trying again.",
    )
}

pub fn damaged() -> Stop {
    stop(DAMAGED, "This setup file is damaged. Download it again.")
}

pub fn running(checked: bool) -> Stop {
    if checked {
        stop(
            RUNNING,
            "Quit Invid from the notification area and run setup again.",
        )
    } else {
        stop(UNCHECKED, "Setup could not check whether Invid is running.")
    }
}

/// The command Windows runs for an `invid:` link. None for a path that can't
/// be quoted safely.
pub fn link_command(dir: &str) -> Option<String> {
    (!dir.is_empty() && !dir.contains('"')).then(|| format!("\"{dir}\\{APP}\" \"%1\""))
}

/// What is at a path, without following a link or junction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Missing,
    File(u64),
    Dir,
    /// A reparse point, something else, or a path that can't be read.
    Odd,
}

pub fn entry(path: &Path) -> Entry {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Entry::Missing,
        Err(_) => Entry::Odd,
        Ok(meta) if reparse(&meta) => Entry::Odd,
        Ok(meta) if meta.is_dir() => Entry::Dir,
        Ok(meta) if meta.is_file() => Entry::File(meta.len()),
        Ok(_) => Entry::Odd,
    }
}

#[cfg(windows)]
fn reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn reparse(meta: &fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// The uninstall key and the other values setup looks at, as read. A
/// missing value reads as empty, as NSIS's `ReadRegStr` did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Registration {
    /// An all-users install: HKLM's key, in either registry view.
    pub machine: bool,
    pub version: String,
    pub location: String,
    pub binary: String,
    /// `InvidNative`, when it is a DWORD.
    pub marker: Option<u32>,
    /// The key holds anything at all: a named value, a default value or a
    /// subkey.
    pub entries: bool,
    /// 1.0.0's own key, `HKCU\Software\invid\Invid Desktop`, has a folder.
    pub legacy: bool,
    /// The sign-in entry is set.
    pub run: bool,
}

/// The per-user folders setup uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Folders {
    /// `%LOCALAPPDATA%`
    pub local: PathBuf,
    /// `%APPDATA%`, where the profile lives.
    pub roaming: PathBuf,
    /// The Start menu's Programs folder.
    pub programs: PathBuf,
    pub desktop: PathBuf,
}

impl Folders {
    pub fn default_dir(&self) -> PathBuf {
        self.local.join(crate::PRODUCT)
    }
}

/// How setup was asked to run.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mode {
    /// `/UPDATE`: started by an installed app, which may still be closing.
    pub updating: bool,
    /// No one is asked anything: `/S`, or an update.
    pub unattended: bool,
}

/// What an install would do.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// Replace an installed version in its folder.
    Existing {
        dir: PathBuf,
        version: String,
        relation: Relation,
        /// `InvidNative` before setup ran.
        marker: Option<u32>,
    },
    /// Install afresh, into the default folder unless the person picks one.
    New {
        dir: PathBuf,
        /// The account has a native profile from an earlier install.
        returning: bool,
    },
}

/// NSIS's `RegisteredPath`: strip the quotes 1.0.0 wrote around the folder.
/// An opening quote without a closing one leaves nothing.
pub fn unquote(location: &str) -> &str {
    match location.strip_prefix('"') {
        Some(rest) => rest.strip_suffix('"').unwrap_or(""),
        None => location,
    }
}

/// Guard 21's test: a path on a drive (`X:\...`), not a share or device.
pub fn drive_path(path: &str) -> bool {
    path.get(1..3) == Some(":\\")
}

/// The full form of a registered or chosen folder, or `None` when it is not
/// a plain folder on a drive.
fn plain_dir(text: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let full = {
        if !drive_path(text) {
            return None;
        }
        std::path::absolute(text).ok()?
    };
    // Other systems only run the tests, in temporary folders.
    #[cfg(not(windows))]
    let full = Some(PathBuf::from(text)).filter(|path| path.is_absolute())?;
    (full.as_os_str().len() >= 4).then_some(full)
}

fn parse(version: &str) -> Option<Vec<u64>> {
    version.split('.').map(|part| part.parse().ok()).collect()
}

/// Compares dotted versions; missing parts count as zero. `None` when either
/// is not a version.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    let (mut a, mut b) = (parse(a)?, parse(b)?);
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    Some(a.cmp(&b))
}

/// A folder a new install may use: none yet, or an empty one. A folder that
/// holds only an earlier install's bridge recovery files also counts, since
/// uninstalling leaves them behind.
pub fn dir_free(dir: &Path) -> bool {
    match entry(dir) {
        Entry::Missing => true,
        Entry::Dir => fs::read_dir(dir).is_ok_and(|mut entries| {
            entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == RECOVERY))
        }),
        _ => false,
    }
}

fn nonempty_file(path: &Path) -> bool {
    matches!(entry(path), Entry::File(len) if len > 0)
}

/// Whether this account's profile is one the native app opens by itself.
pub fn returning(folders: &Folders) -> bool {
    let profile = folders.roaming.join(PROFILE);
    entry(&profile) == Entry::Dir
        && NATIVE_PROFILES
            .iter()
            .any(|name| nonempty_file(&profile.join(name)))
}

/// `.onInit`: whether and how this setup may install, before anything is
/// changed. `ours` is this setup's version.
pub fn survey(
    registration: &Registration,
    folders: &Folders,
    ours: &str,
    mode: Mode,
    chosen: Option<&Path>,
) -> Result<Found, Stop> {
    if !cfg!(target_pointer_width = "64") || compare(ours, NATIVE_MIN).is_none_or(Ordering::is_lt) {
        return Err(stop(
            INCOMPATIBLE,
            "This setup requires a compatible 64-bit version of Windows and a native Invid \
             package.",
        ));
    }
    // All-user installs are outside this per-user migration.
    if registration.machine {
        return Err(ambiguous(MACHINE));
    }
    let location = unquote(&registration.location);
    if location.is_empty() && registration.version.is_empty() {
        return new_install(registration, folders, mode, chosen);
    }

    let dir = plain_dir(location).ok_or_else(|| ambiguous(LOCATION))?;
    if !matches!(registration.binary.as_str(), APP | "invid-desktop-app")
        || entry(&dir) != Entry::Dir
        || !matches!(entry(&dir.join(APP)), Entry::File(_))
        || !matches!(entry(&dir.join(UNINSTALLER)), Entry::File(_))
    {
        return Err(ambiguous(FILES));
    }
    let version = registration.version.clone();
    let relation = if registration.marker == Some(1) {
        if compare(&version, NATIVE_MIN).is_none_or(Ordering::is_lt) {
            return Err(ambiguous(NATIVE_VERSION));
        }
        match compare(ours, &version) {
            Some(Ordering::Less) | None => {
                return Err(stop(
                    DOWNGRADE,
                    "A newer native version of Invid is already installed.",
                ));
            }
            Some(Ordering::Equal) => Relation::Same,
            Some(Ordering::Greater) => Relation::Older,
        }
    } else {
        let required = || {
            stop(
                BRIDGE_REQUIRED,
                "Open Invid 1.0.0 in the original Windows profile and prepare its upgrade \
                 before running this installer.",
            )
        };
        if version != BRIDGE || registration.marker.is_some() {
            return Err(required());
        }
        if entry(&dir.join(RECOVERY)) != Entry::Missing {
            return Err(ambiguous(BRIDGE_FILES));
        }
        let handoff = folders.roaming.join(PROFILE).join(HANDOFF);
        if !nonempty_file(&handoff) || fs::File::open(&handoff).is_err() {
            return Err(required());
        }
        Relation::Older
    };
    Ok(Found::Existing {
        dir,
        version,
        relation,
        marker: registration.marker,
    })
}

/// No installation is registered. Anything left from one may still hold
/// data a person needs, so only an empty account, or one whose profile the
/// native app opens by itself, gets a new install.
fn new_install(
    registration: &Registration,
    folders: &Folders,
    mode: Mode,
    chosen: Option<&Path>,
) -> Result<Found, Stop> {
    if registration.entries || registration.marker.is_some() || registration.run || mode.updating {
        return Err(ambiguous(LEFTOVERS));
    }
    let returning = returning(folders);
    // A native profile outlives 1.0.0's key, which nothing removes.
    if registration.legacy && !returning {
        return Err(ambiguous(LEFTOVERS));
    }
    let dir = match chosen {
        Some(dir) => plain_dir(&dir.to_string_lossy()).ok_or_else(|| ambiguous(NEW_PROFILE))?,
        None => folders.default_dir(),
    };
    if !dir_free(&dir) {
        return Err(ambiguous(NEW_PROFILE));
    }
    if !returning {
        for root in [&folders.roaming, &folders.local] {
            if entry(&root.join(PROFILE)) != Entry::Missing {
                return Err(ambiguous(NEW_PROFILE));
            }
        }
        // A new profile is only made when a person asked for it.
        if mode.unattended {
            return Err(ambiguous(NEW_PROFILE));
        }
    }
    Ok(Found::New { dir, returning })
}

/// `un.onInit`: the native installation registered for this account, which
/// is the only one setup removes.
pub fn installed(registration: &Registration) -> Result<PathBuf, Stop> {
    let missing = || stop(ABORTED, "Invid is not installed for this Windows account.");
    if registration.marker != Some(1) {
        return Err(missing());
    }
    let dir = plain_dir(unquote(&registration.location)).ok_or_else(missing)?;
    if entry(&dir) != Entry::Dir {
        return Err(missing());
    }
    if entry(&dir.join(STAGE)) != Entry::Missing {
        return Err(stop(
            OCCUPIED,
            "An interrupted install needs recovery before you can uninstall Invid.",
        ));
    }
    Ok(dir)
}

/// One change an install has made, in the order made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    /// Made the install folder for a new install.
    Folder,
    Stage,
    /// Began writing a file into the stage: `new-app.exe`, `new-uninstall.exe`.
    StagedApp,
    StagedUninstaller,
    /// Moved an installed file into the stage as `previous-*.exe`.
    KeptApp,
    KeptUninstaller,
    /// Moved a new file into the install folder.
    PlacedApp,
    PlacedUninstaller,
    /// Began writing a new install's registration.
    Registered,
    /// Set `InvidNative` on an existing registration that lacked it.
    Marked,
}

/// How to take one change back. `must` steps leave the installation broken
/// if they fail, so setup stops there and keeps the stage for recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Undo {
    pub done: Done,
    pub must: bool,
}

/// The rollback: newest change first, the order NSIS used.
pub fn rollback(done: &[Done]) -> Vec<Undo> {
    done.iter()
        .rev()
        .map(|&done| Undo {
            done,
            must: matches!(
                done,
                Done::Marked
                    | Done::PlacedApp
                    | Done::PlacedUninstaller
                    | Done::KeptApp
                    | Done::KeptUninstaller
            ),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const OURS: &str = "1.2.1";

    #[test]
    fn links_open_the_app_with_the_link_as_one_argument() {
        assert_eq!(
            link_command(r"C:\Users\Ana B\AppData\Local\Invid Desktop").unwrap(),
            r#""C:\Users\Ana B\AppData\Local\Invid Desktop\invid-desktop-app.exe" "%1""#
        );
        assert_eq!(link_command(r#"C:\a" --x ""#), None);
        assert_eq!(link_command(""), None);
    }

    struct Home {
        _temp: tempfile::TempDir,
        folders: Folders,
        installed: PathBuf,
    }

    fn home() -> Home {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let folders = Folders {
            local: root.join("local"),
            roaming: root.join("roaming"),
            programs: root.join("programs"),
            desktop: root.join("desktop"),
        };
        for dir in [&folders.local, &folders.roaming] {
            fs::create_dir(dir).unwrap();
        }
        let installed = root.join("Invid Desktop");
        fs::create_dir(&installed).unwrap();
        fs::write(installed.join(APP), b"app").unwrap();
        fs::write(installed.join(UNINSTALLER), b"un").unwrap();
        Home {
            _temp: temp,
            folders,
            installed,
        }
    }

    fn native(home: &Home, version: &str) -> Registration {
        Registration {
            version: version.into(),
            location: format!("\"{}\"", home.installed.display()),
            binary: APP.into(),
            marker: Some(1),
            entries: true,
            ..Default::default()
        }
    }

    fn bridge(home: &Home) -> Registration {
        let profile = home.folders.roaming.join(PROFILE);
        fs::create_dir_all(&profile).unwrap();
        fs::write(profile.join(HANDOFF), b"sealed").unwrap();
        Registration {
            marker: None,
            binary: "invid-desktop-app".into(),
            ..native(home, BRIDGE)
        }
    }

    fn code(result: Result<Found, Stop>) -> i32 {
        result.unwrap_err().code
    }

    fn survey(registration: &Registration, home: &Home, mode: Mode) -> Result<Found, Stop> {
        super::survey(registration, &home.folders, OURS, mode, None)
    }

    const UPDATE: Mode = Mode {
        updating: true,
        unattended: true,
    };
    const SILENT: Mode = Mode {
        updating: false,
        unattended: true,
    };

    #[test]
    fn versions() {
        assert_eq!(compare("1.2.1", "1.2.0"), Some(Ordering::Greater));
        assert_eq!(compare("1.10.0", "1.9.9"), Some(Ordering::Greater));
        assert_eq!(compare("1.2", "1.2.0"), Some(Ordering::Equal));
        assert_eq!(compare("1.2.0", "1.2.0.1"), Some(Ordering::Less));
        assert_eq!(compare("1.2.x", "1.2.0"), None);
        assert_eq!(compare("", "1.2.0"), None);
    }

    #[test]
    fn quotes_and_drives() {
        assert_eq!(unquote(r#""C:\Invid""#), r"C:\Invid");
        assert_eq!(unquote(r"C:\Invid"), r"C:\Invid");
        assert_eq!(unquote(r#""C:\Invid"#), "");
        assert_eq!(unquote("\""), "");
        assert!(drive_path(r"C:\Users\Someone\Invid"));
        assert!(!drive_path(r"\\server\share\Invid"));
        assert!(!drive_path(r"C:Invid"));
        assert!(!drive_path(""));
    }

    #[test]
    fn updates_a_native_install() {
        let home = home();
        let found = survey(&native(&home, "1.2.0"), &home, UPDATE).unwrap();
        assert_eq!(
            found,
            Found::Existing {
                dir: home.installed.clone(),
                version: "1.2.0".into(),
                relation: Relation::Older,
                marker: Some(1),
            }
        );
        let same = survey(&native(&home, OURS), &home, SILENT).unwrap();
        assert!(matches!(
            same,
            Found::Existing {
                relation: Relation::Same,
                ..
            }
        ));
    }

    #[test]
    fn refuses_a_downgrade_and_old_native_versions() {
        let home = home();
        assert_eq!(
            code(survey(&native(&home, "1.3.0"), &home, UPDATE)),
            DOWNGRADE
        );
        assert_eq!(
            code(survey(&native(&home, "1.0.5"), &home, UPDATE)),
            NATIVE_VERSION
        );
        assert_eq!(
            code(survey(&native(&home, "one"), &home, UPDATE)),
            NATIVE_VERSION
        );
    }

    #[test]
    fn refuses_a_setup_older_than_native() {
        let home = home();
        let result = super::survey(
            &native(&home, "1.2.0"),
            &home.folders,
            "1.0.9",
            UPDATE,
            None,
        );
        assert_eq!(code(result), INCOMPATIBLE);
    }

    #[test]
    fn refuses_machine_installs() {
        let home = home();
        let registration = Registration {
            machine: true,
            ..native(&home, "1.2.0")
        };
        assert_eq!(code(survey(&registration, &home, UPDATE)), MACHINE);
    }

    #[test]
    fn checks_the_registered_folder_and_files() {
        let home = home();
        let mut registration = native(&home, "1.2.0");
        registration.location = format!("\"{}", home.installed.display());
        assert_eq!(code(survey(&registration, &home, UPDATE)), LOCATION);
        registration.location = "relative\\folder".into();
        assert_eq!(code(survey(&registration, &home, UPDATE)), LOCATION);

        let mut registration = native(&home, "1.2.0");
        registration.binary = "other.exe".into();
        assert_eq!(code(survey(&registration, &home, UPDATE)), FILES);

        fs::remove_file(home.installed.join(UNINSTALLER)).unwrap();
        assert_eq!(code(survey(&native(&home, "1.2.0"), &home, UPDATE)), FILES);
        fs::create_dir(home.installed.join(UNINSTALLER)).unwrap();
        assert_eq!(code(survey(&native(&home, "1.2.0"), &home, UPDATE)), FILES);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_links() {
        let home = home();
        fs::remove_file(home.installed.join(APP)).unwrap();
        std::os::unix::fs::symlink(home.installed.join(UNINSTALLER), home.installed.join(APP))
            .unwrap();
        assert_eq!(code(survey(&native(&home, "1.2.0"), &home, UPDATE)), FILES);

        let link = home.folders.local.join("linked");
        std::os::unix::fs::symlink(&home.installed, &link).unwrap();
        let mut registration = native(&home, "1.2.0");
        registration.location = link.display().to_string();
        assert_eq!(code(survey(&registration, &home, UPDATE)), FILES);
    }

    #[test]
    fn upgrades_the_bridge_only_with_a_handoff() {
        let home = home();
        let registration = bridge(&home);
        assert!(matches!(
            survey(&registration, &home, UPDATE).unwrap(),
            Found::Existing {
                relation: Relation::Older,
                marker: None,
                ..
            }
        ));

        let handoff = home.folders.roaming.join(PROFILE).join(HANDOFF);
        fs::write(&handoff, b"").unwrap();
        assert_eq!(code(survey(&registration, &home, UPDATE)), BRIDGE_REQUIRED);
        fs::remove_file(&handoff).unwrap();
        assert_eq!(code(survey(&registration, &home, UPDATE)), BRIDGE_REQUIRED);
        fs::write(&handoff, b"sealed").unwrap();

        fs::create_dir(home.installed.join(RECOVERY)).unwrap();
        assert_eq!(code(survey(&registration, &home, UPDATE)), BRIDGE_FILES);
        fs::remove_dir(home.installed.join(RECOVERY)).unwrap();

        for (version, marker) in [("0.7.0", None), (BRIDGE, Some(0)), ("1.2.0", Some(2))] {
            let other = Registration {
                version: version.into(),
                marker,
                ..registration.clone()
            };
            assert_eq!(code(survey(&other, &home, UPDATE)), BRIDGE_REQUIRED);
        }
    }

    #[test]
    fn new_install_needs_an_empty_account_and_a_person() {
        let home = home();
        let empty = Registration::default();
        assert_eq!(
            survey(&empty, &home, Mode::default()).unwrap(),
            Found::New {
                dir: home.folders.default_dir(),
                returning: false,
            }
        );
        assert_eq!(code(survey(&empty, &home, SILENT)), NEW_PROFILE);
        assert_eq!(code(survey(&empty, &home, UPDATE)), LEFTOVERS);

        for leftover in [
            Registration {
                entries: true,
                ..Default::default()
            },
            Registration {
                marker: Some(1),
                ..Default::default()
            },
            Registration {
                legacy: true,
                ..Default::default()
            },
            Registration {
                run: true,
                ..Default::default()
            },
        ] {
            assert_eq!(code(survey(&leftover, &home, Mode::default())), LEFTOVERS);
        }

        fs::create_dir(home.folders.local.join(PROFILE)).unwrap();
        assert_eq!(code(survey(&empty, &home, Mode::default())), NEW_PROFILE);
    }

    #[test]
    fn new_install_folder_must_be_free() {
        let home = home();
        let empty = Registration::default();
        let dir = home.folders.default_dir();
        fs::create_dir_all(dir.join(RECOVERY)).unwrap();
        assert!(survey(&empty, &home, Mode::default()).is_ok());
        fs::write(dir.join("notes.txt"), b"mine").unwrap();
        assert_eq!(code(survey(&empty, &home, Mode::default())), NEW_PROFILE);

        let chosen = home.folders.local.join("Elsewhere");
        let found = super::survey(&empty, &home.folders, OURS, Mode::default(), Some(&chosen));
        assert_eq!(
            found.unwrap(),
            Found::New {
                dir: chosen,
                returning: false,
            }
        );
    }

    #[test]
    fn returning_profiles_install_without_asking() {
        let home = home();
        let profile = home.folders.roaming.join(PROFILE);
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join(HANDOFF), b"sealed").unwrap();
        let empty = Registration::default();
        // 1.0.0's leftovers alone are still refused.
        assert_eq!(code(survey(&empty, &home, Mode::default())), NEW_PROFILE);

        for name in NATIVE_PROFILES {
            fs::write(profile.join(name), b"sealed").unwrap();
            fs::create_dir_all(home.folders.local.join(PROFILE)).unwrap();
            let legacy = Registration {
                legacy: true,
                ..Default::default()
            };
            assert_eq!(
                survey(&legacy, &home, SILENT).unwrap(),
                Found::New {
                    dir: home.folders.default_dir(),
                    returning: true,
                }
            );
            assert_eq!(code(survey(&empty, &home, UPDATE)), LEFTOVERS);
            fs::remove_file(profile.join(name)).unwrap();
        }
    }

    #[test]
    fn uninstall_needs_a_native_registration_and_no_stage() {
        let home = home();
        let registration = native(&home, "1.2.0");
        assert_eq!(installed(&registration).unwrap(), home.installed);
        assert_eq!(installed(&bridge(&home)).unwrap_err().code, ABORTED);
        assert_eq!(
            installed(&Registration::default()).unwrap_err().code,
            ABORTED
        );
        fs::create_dir(home.installed.join(STAGE)).unwrap();
        assert_eq!(installed(&registration).unwrap_err().code, OCCUPIED);
    }

    #[test]
    fn rollback_runs_newest_first() {
        let done = [
            Done::Stage,
            Done::StagedApp,
            Done::StagedUninstaller,
            Done::KeptApp,
            Done::KeptUninstaller,
            Done::PlacedApp,
            Done::PlacedUninstaller,
            Done::Marked,
        ];
        let plan = rollback(&done);
        let order: Vec<_> = plan.iter().map(|undo| undo.done).collect();
        assert_eq!(
            order,
            [
                Done::Marked,
                Done::PlacedUninstaller,
                Done::PlacedApp,
                Done::KeptUninstaller,
                Done::KeptApp,
                Done::StagedUninstaller,
                Done::StagedApp,
                Done::Stage,
            ]
        );
        let must: Vec<_> = plan.iter().map(|undo| undo.must).collect();
        assert_eq!(must, [true, true, true, true, true, false, false, false]);
        assert!(!rollback(&[Done::Folder, Done::Registered])[0].must);
    }
}
