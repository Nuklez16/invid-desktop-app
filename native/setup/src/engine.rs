//! The work behind the window. See `Engine` in lib.rs.
//!
//! The rules (`rules`), command line (`flags`) and setup file (`package`)
//! are plain code. The install itself uses files directly and asks `Host`
//! for the registry, processes and shell; `system` is Windows's, or a
//! stand-in elsewhere so the crate builds and its tests run.
pub mod flags;
pub mod package;
pub mod rules;
#[cfg_attr(windows, path = "engine/windows.rs")]
#[cfg_attr(not(windows), path = "engine/other.rs")]
pub mod system;

use crate::{Engine, Existing, Info, Options, Progress, Relation, Stop, Task, VERSION};
use flags::Flags;
use package::{Contents, Payload};
use rules::{
    ABORTED, APP, BRIDGE, Done, Entry, Folders, Found, INCOMPATIBLE, LINK, Mode, NEW_PROFILE,
    OCCUPIED, RECOVERY, RECOVERY_KEPT, ROLLED_BACK, Registration, STAGE, UNINSTALLER, entry, stop,
};
use std::{
    env,
    fs::{self, File},
    io::{self, BufWriter, ErrorKind, Write},
    path::{Path, PathBuf},
    process,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const TERMS: &str = "https://invid.au/page/terms";
const FIRST_INSTALL: &str = "--first-install";
/// How long an update waits for the app that started it to close.
const CLOSING: Duration = Duration::from_secs(10);

/// What setup needs from the system besides files.
pub trait Host: Send + Sync {
    fn folders(&self) -> io::Result<Folders>;
    fn registration(&self) -> io::Result<Registration>;
    /// Writes a new install's registration, all but the marker and version,
    /// and makes `invid:` links open the app.
    fn register(&self, dir: &Path) -> io::Result<()>;
    fn set_marker(&self) -> io::Result<()>;
    fn set_version(&self, version: &str) -> io::Result<()>;
    fn remove_marker(&self) -> io::Result<()>;
    fn unregister(&self) -> io::Result<()>;
    /// Sets or clears the sign-in entry, as the app's own setting does.
    fn set_startup(&self, exe: Option<&Path>) -> io::Result<()>;
    /// Whether any `invid-desktop-app.exe` is running.
    fn app_running(&self) -> io::Result<bool>;
    fn shortcut(&self, link: &Path, target: &Path) -> io::Result<()>;
    fn shortcut_target(&self, link: &Path) -> io::Result<PathBuf>;
    fn free_bytes(&self, dir: &Path) -> Option<u64>;
    /// Starts a program for the signed-in user.
    fn start(&self, exe: &Path, args: &[&str]) -> io::Result<()>;
    fn open_url(&self, url: &str);
}

pub struct Setup {
    flags: Flags,
    task: Task,
    /// This program's own file.
    file: Vec<u8>,
    contents: Contents,
    host: Box<dyn Host>,
    /// The app just installed, and whether it starts a new profile.
    installed: Mutex<Option<(PathBuf, bool)>>,
    /// The folder just uninstalled, while the uninstaller in it waits for
    /// its original to exit.
    removed: Mutex<Option<PathBuf>>,
}

impl Setup {
    pub fn new(flags: Flags, file: Vec<u8>, host: Box<dyn Host>) -> Self {
        let contents = package::inspect(&file);
        let task = flags.task(contents != Contents::Stub);
        Self {
            flags,
            task,
            file,
            contents,
            host,
            installed: Mutex::default(),
            removed: Mutex::default(),
        }
    }

    pub fn task(&self) -> Task {
        self.task
    }

    fn mode(&self) -> Mode {
        Mode {
            updating: self.flags.update,
            unattended: self.flags.silent || self.task == Task::Update,
        }
    }

    /// Whether the person chooses the folder and options in the window.
    fn asks(&self) -> bool {
        self.task == Task::Install && !self.flags.silent
    }

    fn payload(&self) -> Result<&Payload, Stop> {
        match &self.contents {
            Contents::Setup(payload) => Ok(payload),
            _ => Err(rules::damaged()),
        }
    }

    fn folders(&self) -> Result<Folders, Stop> {
        self.host.folders().map_err(|e| {
            let message = if e.kind() == ErrorKind::Unsupported {
                "Invid Setup runs on Windows only.".to_string()
            } else {
                format!("Setup could not find this account's folders: {e}")
            };
            stop(INCOMPATIBLE, message)
        })
    }

    fn registration(&self) -> Result<Registration, Stop> {
        self.host
            .registration()
            .map_err(|_| rules::ambiguous(rules::FILES))
    }

    fn survey(&self, chosen: Option<&Path>) -> Result<(Folders, Found), Stop> {
        self.payload()?;
        let folders = self.folders()?;
        let registration = self.registration()?;
        let found = rules::survey(&registration, &folders, VERSION, self.mode(), chosen)?;
        Ok((folders, found))
    }

    /// `RefuseRunning`. An update gives the app that started it time to close.
    fn refuse_running(&self) -> Result<(), Stop> {
        let mut waited = Duration::ZERO;
        loop {
            match self.host.app_running() {
                Ok(false) => return Ok(()),
                Ok(true) if self.flags.update && waited < CLOSING => {
                    thread::sleep(Duration::from_millis(500));
                    waited += Duration::from_millis(500);
                }
                Ok(true) => return Err(rules::running(true)),
                Err(_) => return Err(rules::running(false)),
            }
        }
    }

    /// Whether `dir` is the registered install, which is replaced in place.
    fn is_installed_in(&self, dir: &Path) -> bool {
        self.host.registration().is_ok_and(|registration| {
            let location = rules::unquote(&registration.location);
            !location.is_empty() && same_path(dir, Path::new(location))
        })
    }

    fn is_shortcut_to(&self, link: &Path, exe: &Path) -> bool {
        matches!(entry(link), Entry::File(_))
            && self
                .host
                .shortcut_target(link)
                .is_ok_and(|target| same_path(&target, exe))
    }

    /// The person's choices from the window, applied after the install.
    fn apply(&self, options: &Options, exe: &Path, folders: &Folders) -> Vec<String> {
        let mut warnings = Vec::new();
        let link = folders.desktop.join(LINK);
        if options.shortcut {
            if self.host.shortcut(&link, exe).is_err() {
                warnings.push("Setup couldn't put a shortcut on the desktop.");
            }
        } else if self.is_shortcut_to(&link, exe) && fs::remove_file(&link).is_err() {
            warnings.push("Setup couldn't remove the desktop shortcut.");
        }
        if self
            .host
            .set_startup(options.startup.then_some(exe))
            .is_err()
        {
            warnings.push(if options.startup {
                "Setup couldn't set Invid to open when you sign in. Turn it on in Invid's settings."
            } else {
                "Setup couldn't stop Invid opening when you sign in. Turn it off in Invid's \
                 settings."
            });
        }
        warnings.into_iter().map(String::from).collect()
    }

    /// Removes what the uninstaller couldn't while it ran from the folder:
    /// itself, then the folder if nothing else is left in it.
    pub fn finish_uninstall(&self) {
        let Some(dir) = self.removed.lock().unwrap().take() else {
            return;
        };
        let uninstaller = dir.join(UNINSTALLER);
        if matches!(entry(&uninstaller), Entry::File(_)) {
            let _ = fs::remove_file(uninstaller);
        }
        let _ = fs::remove_dir(dir);
    }

    /// Runs the task without a window.
    fn unattended(&self) -> i32 {
        let result = match self.task {
            Task::Uninstall => self.uninstall(&|_| {}),
            _ => {
                let options = Options {
                    dir: PathBuf::new(),
                    startup: false,
                    shortcut: false,
                };
                self.install(&options, &|_| {}).map(drop)
            }
        };
        result.map_or_else(|stop| stop.code, |()| 0)
    }

    /// The uninstaller can't remove itself, so it runs again from a copy in
    /// the temporary folder, as NSIS's did, and returns the copy's code.
    fn uninstall_from_copy(&self, me: &Path) -> i32 {
        // `un.onInit`: only the uninstaller in the registered folder.
        let registered = self.host.registration().ok().filter(|registration| {
            registration.marker == Some(1)
                && me.parent().is_some_and(|dir| {
                    same_path(dir, Path::new(rules::unquote(&registration.location)))
                })
        });
        if registered.is_none() {
            return ABORTED;
        }
        let Some(temp) = (0..100).find_map(|attempt| {
            let dir =
                env::temp_dir().join(format!("{}{}-{attempt}", system::COPY_DIR, process::id()));
            fs::create_dir(&dir).ok().map(|()| dir)
        }) else {
            return ABORTED;
        };
        let copy = temp.join(UNINSTALLER);
        let arguments = format!(
            "{}{} {}",
            flags::COPY,
            process::id(),
            flags::arguments(&system::command_line())
        );
        match fs::write(&copy, &self.file).and_then(|()| system::run_copy(&copy, &arguments)) {
            Ok(code) => code,
            Err(_) => {
                let _ = fs::remove_file(&copy);
                let _ = fs::remove_dir(&temp);
                ABORTED
            }
        }
    }

    /// The program: reads the command line and this file, then runs the
    /// task in the window, or without one. Returns the exit code.
    pub fn main(ui: impl FnOnce(Task, Arc<dyn Engine>) -> Result<i32, String>) -> i32 {
        let flags = flags::parse(&system::command_line());
        let Ok(me) = env::current_exe() else {
            return INCOMPATIBLE;
        };
        let Ok(file) = fs::read(&me) else {
            return rules::DAMAGED;
        };
        // Held from the start, so the process ID can't be reused meanwhile.
        let original = flags.copy_of.map(system::Process::open);
        let setup = Arc::new(Self::new(flags, file, Box::new(system::System)));
        if setup.task == Task::Uninstall && setup.contents == Contents::Stub && original.is_none() {
            return setup.uninstall_from_copy(&me);
        }
        let code = if setup.flags.silent {
            setup.unattended()
        } else {
            match ui(setup.task, setup.clone()) {
                Ok(code) => code,
                Err(_) if setup.task == Task::Update => setup.unattended(),
                Err(_) => 1,
            }
        };
        if code == 0 && setup.flags.restart && setup.task != Task::Uninstall && !setup.asks() {
            let _ = setup.launch();
        }
        if let Some(original) = original {
            system::report(code);
            original.wait(Duration::from_secs(30));
            setup.finish_uninstall();
            system::remove_later(&me);
        }
        code
    }
}

/// The installer's file steps, recorded so a failure can put back what changed.
struct Transaction<'a> {
    host: &'a dyn Host,
    dir: &'a Path,
    stage: PathBuf,
    fresh: bool,
    done: Vec<Done>,
}

const STAGED_APP: &str = "new-app.exe";
const STAGED_UNINSTALLER: &str = "new-uninstall.exe";
const PREVIOUS_APP: &str = "previous-app.exe";
const PREVIOUS_UNINSTALLER: &str = "previous-uninstall.exe";

impl Transaction<'_> {
    fn staged(&self, name: &str) -> PathBuf {
        self.stage.join(name)
    }

    fn write(
        &mut self,
        done: Done,
        name: &str,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<()> {
        self.done.push(done);
        let file = File::create_new(self.staged(name))?;
        let mut out = BufWriter::new(&file);
        write(&mut out)?;
        out.flush()?;
        drop(out);
        file.sync_all()
    }

    fn rename(&mut self, done: Done, from: &Path, to: &Path) -> io::Result<()> {
        system::rename_new(from, to)?;
        self.done.push(done);
        Ok(())
    }

    /// The NSIS install section, from staging to registration.
    fn run(
        &mut self,
        file: &[u8],
        payload: &Payload,
        marker: Option<u32>,
        progress: &dyn Fn(Progress),
    ) -> Result<(), &'static str> {
        const STAGING: &str = "Setup could not stage the native files.";
        const REPLACING: &str = "Setup could not replace the installed files.";
        const REGISTERING: &str = "Setup could not register the new version.";
        let report = |percent: u8, file: &str| {
            progress(Progress {
                percent,
                file: Some(file.into()),
            })
        };
        let total = payload.app_len.max(1);
        let mut last = 0;
        self.write(Done::StagedApp, STAGED_APP, |out| {
            package::unpack(file, payload, out, &mut |written| {
                let percent = (written * 85 / total) as u8;
                if percent > last {
                    last = percent;
                    report(percent, APP);
                }
            })
        })
        .map_err(|_| STAGING)?;
        report(88, UNINSTALLER);
        self.write(Done::StagedUninstaller, STAGED_UNINSTALLER, |out| {
            out.write_all(&file[..payload.stub])
        })
        .map_err(|_| STAGING)?;

        report(92, APP);
        let (dir, stage) = (self.dir, self.stage.clone());
        if !self.fresh {
            self.rename(Done::KeptApp, &dir.join(APP), &stage.join(PREVIOUS_APP))
                .map_err(|_| REPLACING)?;
            self.rename(
                Done::KeptUninstaller,
                &dir.join(UNINSTALLER),
                &stage.join(PREVIOUS_UNINSTALLER),
            )
            .map_err(|_| REPLACING)?;
        }
        self.rename(Done::PlacedApp, &stage.join(STAGED_APP), &dir.join(APP))
            .map_err(|_| REPLACING)?;
        self.rename(
            Done::PlacedUninstaller,
            &stage.join(STAGED_UNINSTALLER),
            &dir.join(UNINSTALLER),
        )
        .map_err(|_| REPLACING)?;

        report(96, UNINSTALLER);
        if self.fresh {
            self.done.push(Done::Registered);
            self.host.register(dir).map_err(|_| REGISTERING)?;
        }
        self.host.set_marker().map_err(|_| REGISTERING)?;
        if !self.fresh && marker != Some(1) {
            self.done.push(Done::Marked);
        }
        self.host.set_version(VERSION).map_err(|_| REGISTERING)
    }

    /// Puts back everything changed, newest first. Stops at a step whose
    /// failure would leave the installation broken, keeping the stage.
    fn roll_back(&self, failure: &str) -> Stop {
        let (dir, stage) = (self.dir, &self.stage);
        let gone = |result: io::Result<()>| match result {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            other => other,
        };
        for undo in rules::rollback(&self.done) {
            let result = match undo.done {
                Done::Folder => fs::remove_dir(dir),
                Done::Stage => fs::remove_dir(stage),
                Done::StagedApp => gone(fs::remove_file(self.staged(STAGED_APP))),
                Done::StagedUninstaller => gone(fs::remove_file(self.staged(STAGED_UNINSTALLER))),
                Done::KeptApp => system::rename_new(&stage.join(PREVIOUS_APP), &dir.join(APP)),
                Done::KeptUninstaller => {
                    system::rename_new(&stage.join(PREVIOUS_UNINSTALLER), &dir.join(UNINSTALLER))
                }
                Done::PlacedApp => fs::remove_file(dir.join(APP)),
                Done::PlacedUninstaller => fs::remove_file(dir.join(UNINSTALLER)),
                Done::Registered => self.host.unregister(),
                Done::Marked => self.host.remove_marker(),
            };
            if result.is_err() && undo.must {
                return stop(
                    RECOVERY_KEPT,
                    format!(
                        "{failure} Recovery files were retained in {}.",
                        stage.display()
                    ),
                );
            }
        }
        stop(ROLLED_BACK, failure)
    }
}

impl Engine for Setup {
    fn info(&self) -> Result<Info, Stop> {
        let download = self.file.len() as u64;
        if self.task == Task::Uninstall {
            let registration = self.registration()?;
            let dir = rules::installed(&registration)?;
            let installed = match entry(&dir.join(APP)) {
                Entry::File(len) => len,
                _ => 0,
            };
            return Ok(Info {
                download,
                installed,
                default_dir: dir.clone(),
                existing: Some(Existing {
                    version: registration.version,
                    dir,
                    relation: Relation::Same,
                }),
                returning: false,
                startup: false,
                shortcut: false,
            });
        }
        let (folders, found) = self.survey(self.flags.dir.as_deref())?;
        let installed = self.payload()?.app_len;
        Ok(match found {
            Found::Existing {
                dir,
                version,
                relation,
                ..
            } => Info {
                startup: self.registration()?.run,
                shortcut: self.is_shortcut_to(&folders.desktop.join(LINK), &dir.join(APP)),
                download,
                installed,
                default_dir: dir.clone(),
                existing: Some(Existing {
                    version,
                    dir,
                    relation,
                }),
                returning: false,
            },
            Found::New { dir, returning } => Info {
                download,
                installed,
                default_dir: dir,
                existing: None,
                returning,
                startup: true,
                shortcut: true,
            },
        })
    }

    fn check_dir(&self, dir: &Path) -> Result<(), String> {
        let text = dir.to_string_lossy();
        if !dir.is_absolute() || (cfg!(windows) && !rules::drive_path(&text)) {
            return Err("Choose a full folder path on a drive, such as the default.".into());
        }
        match entry(dir) {
            Entry::File(_) => return Err("That path is a file. Choose a folder.".into()),
            _ if !self.is_installed_in(dir) && !rules::dir_free(dir) => {
                return Err("That folder isn't empty. Choose a new or empty folder.".into());
            }
            _ => {}
        }
        let parent = dir
            .ancestors()
            .find(|path| path.is_dir())
            .ok_or_else(|| format!("{} is not on a drive that is connected.", dir.display()))?;
        let needed = self.payload().map_err(|stop| stop.message)?.app_len;
        if let Some(free) = self.host.free_bytes(parent)
            && free < needed
        {
            let mb = |bytes: u64| bytes.div_ceil(1 << 20);
            return Err(format!(
                "Not enough free space: Invid needs {} MB and the drive has {} MB free.",
                mb(needed),
                free >> 20
            ));
        }
        // Nothing is left behind if the person changes their mind.
        let probe = parent.join(format!(".invid-setup-{}.tmp", process::id()));
        match File::create_new(&probe) {
            Ok(file) => {
                drop(file);
                let _ = fs::remove_file(&probe);
                Ok(())
            }
            Err(_) => Err(format!(
                "Setup can't write to {}. Choose a folder in your user profile, such as the \
                 default.",
                parent.display()
            )),
        }
    }

    fn install(
        &self,
        options: &Options,
        progress: &dyn Fn(Progress),
    ) -> Result<Option<String>, Stop> {
        if self.task == Task::Uninstall {
            return Err(stop(ABORTED, "This is Invid's uninstaller."));
        }
        let chosen = if self.asks() {
            Some(options.dir.as_path())
        } else {
            self.flags.dir.as_deref()
        };
        let (folders, found) = self.survey(chosen)?;
        let payload = self.payload()?;
        let (dir, fresh, bridge, marker) = match &found {
            Found::Existing {
                dir,
                version,
                marker,
                ..
            } => (dir, false, version == BRIDGE, *marker),
            Found::New { dir, .. } => {
                if self.asks() {
                    self.check_dir(dir)
                        .map_err(|message| stop(NEW_PROFILE, message))?;
                }
                (dir, true, false, None)
            }
        };
        self.refuse_running()?;
        progress(Progress::default());

        let stage = dir.join(STAGE);
        let occupied = || {
            stop(
                OCCUPIED,
                format!(
                    "Setup could not reserve the install directory. Retain any files in {} \
                     before retrying.",
                    stage.display()
                ),
            )
        };
        let mut transaction = Transaction {
            host: &*self.host,
            dir,
            stage: stage.clone(),
            fresh,
            done: Vec::new(),
        };
        // The stage is the reservation: a second setup can't make it too.
        if fresh && entry(dir) == Entry::Missing {
            fs::create_dir(dir).map_err(|_| occupied())?;
            transaction.done.push(Done::Folder);
        }
        if fs::create_dir(&stage).is_err() {
            transaction.roll_back("");
            return Err(occupied());
        }
        transaction.done.push(Done::Stage);
        if let Err(failure) = transaction.run(&self.file, payload, marker, progress) {
            return Err(transaction.roll_back(failure));
        }

        let mut warnings = Vec::new();
        // The app checks the profile when it starts. Keep 1.0.0's files so
        // a handoff it can't read can be retried.
        if bridge {
            if system::rename_new(&stage, &dir.join(RECOVERY)).is_err() {
                warnings.push(format!(
                    "Setup kept the files of Invid 1.0.0 in {}.",
                    stage.display()
                ));
            }
        } else {
            let _ = fs::remove_file(stage.join(PREVIOUS_APP));
            let _ = fs::remove_file(stage.join(PREVIOUS_UNINSTALLER));
            let _ = fs::remove_dir(&stage);
        }
        let exe = dir.join(APP);
        if fresh
            && self
                .host
                .shortcut(&folders.programs.join(LINK), &exe)
                .is_err()
        {
            warnings.push("Setup couldn't add Invid to the Start menu.".into());
        }
        if self.asks() {
            warnings.extend(self.apply(options, &exe, &folders));
        }
        let first = matches!(
            found,
            Found::New {
                returning: false,
                ..
            }
        );
        *self.installed.lock().unwrap() = Some((exe, first));
        progress(Progress {
            percent: 100,
            file: None,
        });
        Ok((!warnings.is_empty()).then(|| warnings.join(" ")))
    }

    fn uninstall(&self, progress: &dyn Fn(Progress)) -> Result<(), Stop> {
        let registration = self.registration()?;
        let dir = rules::installed(&registration)?;
        self.refuse_running()?;
        progress(Progress {
            percent: 10,
            file: Some(APP.into()),
        });
        let exe = dir.join(APP);
        let removed = match entry(&exe) {
            Entry::Missing => true,
            Entry::File(_) => fs::remove_file(&exe).is_ok(),
            _ => false,
        };
        if !removed {
            return Err(stop(
                ABORTED,
                "Setup could not remove the installed executable. Quit Invid and retry.",
            ));
        }
        progress(Progress {
            percent: 50,
            file: None,
        });
        let _ = self.host.set_startup(None);
        let _ = self.host.unregister();
        if let Ok(folders) = self.host.folders() {
            for link in [folders.programs.join(LINK), folders.desktop.join(LINK)] {
                if self.is_shortcut_to(&link, &exe) {
                    let _ = fs::remove_file(link);
                }
            }
        }
        progress(Progress {
            percent: 90,
            file: Some(UNINSTALLER.into()),
        });
        *self.removed.lock().unwrap() = Some(dir);
        // A copy waits for its original to exit first.
        if self.flags.copy_of.is_none() {
            self.finish_uninstall();
        }
        progress(Progress {
            percent: 100,
            file: None,
        });
        Ok(())
    }

    fn launch(&self) -> Result<(), String> {
        let Some((exe, first)) = self.installed.lock().unwrap().clone() else {
            return Err("Invid has not been installed yet.".into());
        };
        let args: &[&str] = if first { &[FIRST_INSTALL] } else { &[] };
        self.host
            .start(&exe, args)
            .map_err(|e| format!("Setup couldn't start Invid: {e}"))
    }

    fn open_terms(&self) {
        self.host.open_url(TERMS);
    }
}

/// Paths as Windows compares them: without regard to case.
fn same_path(a: &Path, b: &Path) -> bool {
    let text = |path: &Path| {
        let text = path.to_string_lossy();
        let text = text.trim_end_matches(['\\', '/']);
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text.to_string()
        }
    };
    text(a) == text(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use package::tests::program;
    use rules::{HANDOFF, PROFILE};
    use std::collections::BTreeMap;

    #[derive(Clone, Debug, PartialEq)]
    enum Value {
        Text(String),
        Number(u32),
    }

    /// The registry, processes and shell, kept in memory.
    #[derive(Default)]
    struct Fake {
        folders: Option<Folders>,
        key: Mutex<Option<BTreeMap<String, Value>>>,
        legacy: Mutex<bool>,
        startup: Mutex<Option<PathBuf>>,
        /// Answers to "is the app running?", then "no".
        running: Mutex<Vec<bool>>,
        links: Mutex<BTreeMap<PathBuf, PathBuf>>,
        started: Mutex<Vec<(PathBuf, Vec<String>)>>,
        /// Calls that fail.
        failing: Mutex<Vec<&'static str>>,
    }

    impl Fake {
        fn fail(&self, call: &'static str) -> io::Result<()> {
            if self.failing.lock().unwrap().contains(&call) {
                Err(io::Error::other(call))
            } else {
                Ok(())
            }
        }

        fn set(&self, name: &str, value: Value) {
            self.key
                .lock()
                .unwrap()
                .get_or_insert_default()
                .insert(name.into(), value);
        }

        fn get(&self, name: &str) -> Option<Value> {
            self.key.lock().unwrap().as_ref()?.get(name).cloned()
        }
    }

    impl Host for Fake {
        fn folders(&self) -> io::Result<Folders> {
            Ok(self.folders.clone().unwrap())
        }
        fn registration(&self) -> io::Result<Registration> {
            let text = |name| match self.get(name) {
                Some(Value::Text(text)) => text,
                _ => String::new(),
            };
            Ok(Registration {
                version: text("DisplayVersion"),
                location: text("InstallLocation"),
                binary: text("MainBinaryName"),
                marker: match self.get("InvidNative") {
                    Some(Value::Number(n)) => Some(n),
                    _ => None,
                },
                entries: self
                    .key
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|key| !key.is_empty()),
                legacy: *self.legacy.lock().unwrap(),
                run: self.startup.lock().unwrap().is_some(),
                machine: false,
            })
        }
        fn register(&self, dir: &Path) -> io::Result<()> {
            self.set("DisplayName", Value::Text(crate::PRODUCT.into()));
            self.fail("register")?;
            self.set(
                "InstallLocation",
                Value::Text(format!("\"{}\"", dir.display())),
            );
            self.set("MainBinaryName", Value::Text(APP.into()));
            let uninstaller = dir.join(UNINSTALLER);
            self.set(
                "UninstallString",
                Value::Text(format!("\"{}\"", uninstaller.display())),
            );
            self.set("NoModify", Value::Number(1));
            self.set("NoRepair", Value::Number(1));
            Ok(())
        }
        fn set_marker(&self) -> io::Result<()> {
            self.fail("set_marker")?;
            self.set("InvidNative", Value::Number(1));
            Ok(())
        }
        fn set_version(&self, version: &str) -> io::Result<()> {
            self.fail("set_version")?;
            self.set("DisplayVersion", Value::Text(version.into()));
            Ok(())
        }
        fn remove_marker(&self) -> io::Result<()> {
            self.fail("remove_marker")?;
            if let Some(key) = self.key.lock().unwrap().as_mut() {
                key.remove("InvidNative");
            }
            Ok(())
        }
        fn unregister(&self) -> io::Result<()> {
            *self.key.lock().unwrap() = None;
            Ok(())
        }
        fn set_startup(&self, exe: Option<&Path>) -> io::Result<()> {
            *self.startup.lock().unwrap() = exe.map(Path::to_path_buf);
            Ok(())
        }
        fn app_running(&self) -> io::Result<bool> {
            let mut running = self.running.lock().unwrap();
            Ok(!running.is_empty() && running.remove(0))
        }
        fn shortcut(&self, link: &Path, target: &Path) -> io::Result<()> {
            fs::create_dir_all(link.parent().unwrap())?;
            fs::write(link, b"link")?;
            self.links
                .lock()
                .unwrap()
                .insert(link.into(), target.into());
            Ok(())
        }
        fn shortcut_target(&self, link: &Path) -> io::Result<PathBuf> {
            self.links
                .lock()
                .unwrap()
                .get(link)
                .cloned()
                .ok_or(ErrorKind::NotFound.into())
        }
        fn free_bytes(&self, _dir: &Path) -> Option<u64> {
            None
        }
        fn start(&self, exe: &Path, args: &[&str]) -> io::Result<()> {
            let args = args.iter().map(|arg| arg.to_string()).collect();
            self.started.lock().unwrap().push((exe.into(), args));
            Ok(())
        }
        fn open_url(&self, _url: &str) {}
    }

    /// A Windows account in a temporary folder.
    struct Account {
        temp: tempfile::TempDir,
        host: Arc<Fake>,
        stub: Vec<u8>,
        app: Vec<u8>,
        file: Vec<u8>,
    }

    struct Shared(Arc<Fake>);

    impl Host for Shared {
        fn folders(&self) -> io::Result<Folders> {
            self.0.folders()
        }
        fn registration(&self) -> io::Result<Registration> {
            self.0.registration()
        }
        fn register(&self, dir: &Path) -> io::Result<()> {
            self.0.register(dir)
        }
        fn set_marker(&self) -> io::Result<()> {
            self.0.set_marker()
        }
        fn set_version(&self, version: &str) -> io::Result<()> {
            self.0.set_version(version)
        }
        fn remove_marker(&self) -> io::Result<()> {
            self.0.remove_marker()
        }
        fn unregister(&self) -> io::Result<()> {
            self.0.unregister()
        }
        fn set_startup(&self, exe: Option<&Path>) -> io::Result<()> {
            self.0.set_startup(exe)
        }
        fn app_running(&self) -> io::Result<bool> {
            self.0.app_running()
        }
        fn shortcut(&self, link: &Path, target: &Path) -> io::Result<()> {
            self.0.shortcut(link, target)
        }
        fn shortcut_target(&self, link: &Path) -> io::Result<PathBuf> {
            self.0.shortcut_target(link)
        }
        fn free_bytes(&self, dir: &Path) -> Option<u64> {
            self.0.free_bytes(dir)
        }
        fn start(&self, exe: &Path, args: &[&str]) -> io::Result<()> {
            self.0.start(exe, args)
        }
        fn open_url(&self, url: &str) {
            self.0.open_url(url)
        }
    }

    impl Account {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path();
            let folders = Folders {
                local: root.join("Local"),
                roaming: root.join("Roaming"),
                programs: root.join("Programs"),
                desktop: root.join("Desktop"),
            };
            for dir in [&folders.local, &folders.roaming] {
                fs::create_dir(dir).unwrap();
            }
            let stub = program(b"new setup");
            let app = program(&b"new app ".repeat(10_000));
            let file = package::pack(&stub, &app).unwrap();
            Self {
                temp,
                host: Arc::new(Fake {
                    folders: Some(folders),
                    ..Default::default()
                }),
                stub,
                app,
                file,
            }
        }

        fn folders(&self) -> Folders {
            self.host.folders.clone().unwrap()
        }

        fn dir(&self) -> PathBuf {
            self.temp.path().join("Installed Invid")
        }

        /// An installed copy of `version`, registered as the NSIS installer did.
        fn installed(&self, version: &str, native: bool) {
            let dir = self.dir();
            fs::create_dir(&dir).unwrap();
            fs::write(dir.join(APP), b"old app").unwrap();
            fs::write(dir.join(UNINSTALLER), b"old uninstaller").unwrap();
            self.host.register(&dir).unwrap();
            self.host.set_version(version).unwrap();
            if native {
                self.host.set_marker().unwrap();
            } else {
                let profile = self.folders().roaming.join(PROFILE);
                fs::create_dir(&profile).unwrap();
                fs::write(profile.join(HANDOFF), b"sealed").unwrap();
            }
        }

        fn setup(&self, flags: Flags) -> Setup {
            Setup::new(
                flags,
                self.file.clone(),
                Box::new(Shared(self.host.clone())),
            )
        }

        fn options(&self) -> Options {
            Options {
                dir: self.dir(),
                startup: true,
                shortcut: true,
            }
        }

        fn check_installed(&self, version: &str) {
            let dir = self.dir();
            assert_eq!(fs::read(dir.join(APP)).unwrap(), self.app);
            assert_eq!(fs::read(dir.join(UNINSTALLER)).unwrap(), self.stub);
            assert_eq!(entry(&dir.join(STAGE)), Entry::Missing);
            assert_eq!(
                self.host.get("DisplayVersion"),
                Some(Value::Text(version.into()))
            );
            assert_eq!(self.host.get("InvidNative"), Some(Value::Number(1)));
        }
    }

    fn silent_update() -> Flags {
        Flags {
            silent: true,
            update: true,
            restart: true,
            ..Default::default()
        }
    }

    fn passive_update() -> Flags {
        Flags {
            passive: true,
            update: true,
            restart: true,
            ..Default::default()
        }
    }

    #[test]
    fn updates_a_native_install_in_place() {
        let account = Account::new();
        account.installed("1.2.0", true);
        let setup = account.setup(passive_update());
        assert_eq!(setup.task(), Task::Update);
        let info = setup.info().unwrap();
        assert_eq!(info.existing.as_ref().unwrap().relation, Relation::Older);
        assert_eq!(info.installed, account.app.len() as u64);
        let seen = Mutex::new(Vec::new());
        let warning = setup
            .install(&account.options(), &|progress| {
                seen.lock().unwrap().push(progress.percent)
            })
            .unwrap();
        assert_eq!(warning, None);
        account.check_installed(VERSION);
        let seen = seen.into_inner().unwrap();
        assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(seen.last(), Some(&100));
        // The person's choices are left as they were.
        assert!(account.host.startup.lock().unwrap().is_none());
        assert!(account.host.links.lock().unwrap().is_empty());
        setup.launch().unwrap();
        assert_eq!(
            account.host.started.lock().unwrap()[0],
            (account.dir().join(APP), vec![])
        );
    }

    #[test]
    fn keeps_the_bridge_for_recovery() {
        let account = Account::new();
        account.installed(BRIDGE, false);
        let setup = account.setup(silent_update());
        assert_eq!(setup.unattended(), 0);
        account.check_installed(VERSION);
        let recovery = account.dir().join(RECOVERY);
        assert_eq!(fs::read(recovery.join(PREVIOUS_APP)).unwrap(), b"old app");
        assert_eq!(
            fs::read(recovery.join(PREVIOUS_UNINSTALLER)).unwrap(),
            b"old uninstaller"
        );
    }

    #[test]
    fn new_install_in_the_window() {
        let account = Account::new();
        let setup = account.setup(Flags::default());
        let info = setup.info().unwrap();
        assert_eq!(info.default_dir, account.folders().default_dir());
        assert!(info.existing.is_none() && !info.returning);
        assert!(info.startup && info.shortcut);
        assert!(setup.check_dir(&account.dir()).is_ok());
        assert!(setup.check_dir(Path::new("relative")).is_err());
        assert_eq!(setup.install(&account.options(), &|_| {}).unwrap(), None);
        account.check_installed(VERSION);
        let dir = account.dir();
        let exe = dir.join(APP);
        assert_eq!(
            account.host.get("InstallLocation"),
            Some(Value::Text(format!("\"{}\"", dir.display())))
        );
        assert_eq!(account.host.get("NoRepair"), Some(Value::Number(1)));
        let links = account.host.links.lock().unwrap().clone();
        let folders = account.folders();
        assert_eq!(links.get(&folders.programs.join(LINK)), Some(&exe));
        assert_eq!(links.get(&folders.desktop.join(LINK)), Some(&exe));
        assert_eq!(*account.host.startup.lock().unwrap(), Some(exe.clone()));
        setup.launch().unwrap();
        assert_eq!(
            account.host.started.lock().unwrap()[0],
            (exe, vec![FIRST_INSTALL.to_string()])
        );
        // Reinstalling shows the choices as they are now.
        account.host.set_startup(None).unwrap();
        let info = account.setup(Flags::default()).info().unwrap();
        assert!(info.existing.is_some() && !info.startup);
        // Its own folder is not "in use" to a reinstall, as the window asks.
        let again = account.setup(Flags::default());
        assert_eq!(again.check_dir(&info.default_dir), Ok(()));
        again.install(&account.options(), &|_| {}).unwrap();
        account.check_installed(VERSION);
    }

    #[test]
    fn new_profiles_need_a_person() {
        let account = Account::new();
        for flags in [
            silent_update(),
            Flags {
                silent: true,
                ..Default::default()
            },
            passive_update(),
        ] {
            let setup = account.setup(flags);
            assert!(setup.info().is_err());
            assert_ne!(setup.unattended(), 0);
        }
        assert_eq!(entry(&account.folders().default_dir()), Entry::Missing);
        assert!(account.host.key.lock().unwrap().is_none());
    }

    #[test]
    fn returning_install_opens_the_old_profile() {
        let account = Account::new();
        let profile = account.folders().roaming.join(PROFILE);
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("native-profile-v1.sealed"), b"sealed").unwrap();
        let setup = account.setup(Flags {
            silent: true,
            dir: Some(account.dir()),
            ..Default::default()
        });
        assert!(setup.info().unwrap().returning);
        assert_eq!(setup.unattended(), 0);
        account.check_installed(VERSION);
        assert_eq!(
            fs::read(profile.join("native-profile-v1.sealed")).unwrap(),
            b"sealed"
        );
        // Silent: no choices applied, and no app started without /R.
        assert!(account.host.startup.lock().unwrap().is_none());
        assert!(account.host.started.lock().unwrap().is_empty());
        setup.launch().unwrap();
        assert!(account.host.started.lock().unwrap()[0].1.is_empty());
    }

    #[test]
    fn rolls_back_an_update() {
        let account = Account::new();
        account.installed(BRIDGE, false);
        account.host.failing.lock().unwrap().push("set_version");
        let stop = account
            .setup(silent_update())
            .install(&account.options(), &|_| {})
            .unwrap_err();
        assert_eq!(stop.code, ROLLED_BACK);
        let dir = account.dir();
        assert_eq!(fs::read(dir.join(APP)).unwrap(), b"old app");
        assert_eq!(fs::read(dir.join(UNINSTALLER)).unwrap(), b"old uninstaller");
        assert_eq!(entry(&dir.join(STAGE)), Entry::Missing);
        assert_eq!(entry(&dir.join(RECOVERY)), Entry::Missing);
        assert_eq!(account.host.get("InvidNative"), None);
        assert_eq!(
            account.host.get("DisplayVersion"),
            Some(Value::Text(BRIDGE.into()))
        );
    }

    #[test]
    fn keeps_the_stage_when_it_cannot_roll_back() {
        let account = Account::new();
        account.installed(BRIDGE, false);
        account
            .host
            .failing
            .lock()
            .unwrap()
            .extend(["set_version", "remove_marker"]);
        let stop = account
            .setup(silent_update())
            .install(&account.options(), &|_| {})
            .unwrap_err();
        assert_eq!(stop.code, RECOVERY_KEPT);
        let stage = account.dir().join(STAGE);
        assert!(stop.message.contains(&stage.display().to_string()));
        assert_eq!(fs::read(stage.join(PREVIOUS_APP)).unwrap(), b"old app");
    }

    #[test]
    fn rolls_back_a_new_install() {
        let account = Account::new();
        account.host.failing.lock().unwrap().push("register");
        let stop = account
            .setup(Flags::default())
            .install(&account.options(), &|_| {})
            .unwrap_err();
        assert_eq!(stop.code, ROLLED_BACK);
        assert_eq!(entry(&account.dir()), Entry::Missing);
        assert!(account.host.key.lock().unwrap().is_none());
        assert!(account.host.links.lock().unwrap().is_empty());
    }

    #[test]
    fn refuses_while_the_app_runs() {
        let account = Account::new();
        account.installed("1.2.0", true);
        *account.host.running.lock().unwrap() = vec![true; 2];
        let silent = Flags {
            silent: true,
            ..Default::default()
        };
        assert_eq!(account.setup(silent).unattended(), rules::RUNNING);
        assert_eq!(fs::read(account.dir().join(APP)).unwrap(), b"old app");
        // An update waits for the app that started it to close.
        *account.host.running.lock().unwrap() = vec![true; 2];
        assert_eq!(account.setup(silent_update()).unattended(), 0);
        account.check_installed(VERSION);
    }

    #[test]
    fn refuses_an_occupied_stage() {
        let account = Account::new();
        account.installed("1.2.0", true);
        fs::create_dir(account.dir().join(STAGE)).unwrap();
        assert_eq!(account.setup(silent_update()).unattended(), OCCUPIED);
        assert_eq!(fs::read(account.dir().join(APP)).unwrap(), b"old app");
    }

    #[test]
    fn refuses_a_damaged_file() {
        let mut account = Account::new();
        account.installed("1.2.0", true);
        let at = account.file.len() / 2;
        account.file[at] ^= 1;
        let setup = account.setup(silent_update());
        assert_eq!(setup.task(), Task::Update);
        assert_eq!(setup.info().unwrap_err().code, rules::DAMAGED);
        assert_eq!(setup.unattended(), rules::DAMAGED);
        assert_eq!(fs::read(account.dir().join(APP)).unwrap(), b"old app");
        assert_eq!(entry(&account.dir().join(STAGE)), Entry::Missing);
    }

    #[test]
    fn uninstalls_only_what_it_installed() {
        let account = Account::new();
        assert_eq!(
            account
                .setup(Flags::default())
                .install(&account.options(), &|_| {})
                .unwrap(),
            None
        );
        let dir = account.dir();
        fs::create_dir(dir.join(RECOVERY)).unwrap();
        let profile = account.folders().roaming.join(PROFILE);
        fs::create_dir(&profile).unwrap();
        fs::write(profile.join("native-first-run-v1.sealed"), b"sealed").unwrap();
        let other = account.folders().desktop.join("Other.lnk");
        account.host.shortcut(&other, &dir.join(APP)).unwrap();

        let uninstall = Setup::new(
            Flags {
                silent: true,
                copy_of: Some(1),
                ..Default::default()
            },
            account.stub.clone(),
            Box::new(Shared(account.host.clone())),
        );
        assert_eq!(uninstall.task(), Task::Uninstall);
        *account.host.running.lock().unwrap() = vec![true];
        assert_eq!(uninstall.unattended(), rules::RUNNING);
        assert_eq!(uninstall.unattended(), 0);
        assert_eq!(entry(&dir.join(APP)), Entry::Missing);
        assert!(account.host.key.lock().unwrap().is_none());
        assert!(account.host.startup.lock().unwrap().is_none());
        let folders = account.folders();
        assert_eq!(entry(&folders.programs.join(LINK)), Entry::Missing);
        assert_eq!(entry(&folders.desktop.join(LINK)), Entry::Missing);
        assert!(matches!(entry(&other), Entry::File(_)));
        // The copy removes the uninstaller once its original has exited.
        assert!(matches!(entry(&dir.join(UNINSTALLER)), Entry::File(_)));
        uninstall.finish_uninstall();
        assert_eq!(entry(&dir.join(UNINSTALLER)), Entry::Missing);
        assert_eq!(entry(&dir.join(RECOVERY)), Entry::Dir);
        assert!(matches!(
            entry(&profile.join("native-first-run-v1.sealed")),
            Entry::File(_)
        ));

        // Then it installs again, into the same folder, for the same profile.
        let again = account.setup(Flags {
            silent: true,
            dir: Some(dir),
            ..Default::default()
        });
        assert!(again.info().unwrap().returning);
        assert_eq!(again.unattended(), 0);
        account.check_installed(VERSION);
    }

    #[test]
    fn uninstaller_refuses_what_is_not_installed() {
        let account = Account::new();
        let uninstall = Setup::new(
            Flags {
                silent: true,
                ..Default::default()
            },
            account.stub.clone(),
            Box::new(Shared(account.host.clone())),
        );
        assert_eq!(uninstall.unattended(), ABORTED);
        account.installed(BRIDGE, false);
        assert_eq!(uninstall.unattended(), ABORTED);
        assert_eq!(fs::read(account.dir().join(APP)).unwrap(), b"old app");
    }
}
