//! Invid's own Windows setup: installs, updates and uninstalls the desktop
//! app. `engine` does the work, `ui` shows it; they meet only in the types
//! here. The window also runs on Linux, over a stand-in engine, for previews.
pub mod engine;
pub mod ui;

use std::path::{Path, PathBuf};

pub const PRODUCT: &str = "Invid Desktop";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// What this run of setup is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    /// Opened by a person: the options first, then the install. It updates
    /// or reinstalls when `Info::existing` is set.
    Install,
    /// Started by an installed app's updater: no questions, only progress.
    Update,
    Uninstall,
}

/// How the installed version compares with this setup's. A newer one is
/// refused by the engine (`Stop`), so it is never shown as a choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Older,
    Same,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Existing {
    pub version: String,
    pub dir: PathBuf,
    pub relation: Relation,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    /// The size of this setup file and of the installed app, in bytes.
    pub download: u64,
    pub installed: u64,
    pub default_dir: PathBuf,
    pub existing: Option<Existing>,
    /// This account already has an Invid profile from an earlier install,
    /// which the new install opens instead of starting afresh.
    pub returning: bool,
    /// What the sign-in and desktop shortcut boxes start as: on for a new
    /// install, as they are now for an installed one.
    pub startup: bool,
    pub shortcut: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub dir: PathBuf,
    /// Open Invid when the person signs in.
    pub startup: bool,
    /// Put a shortcut on the desktop.
    pub shortcut: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// 0 to 100; never goes down.
    pub percent: u8,
    /// The file being written, relative to the install folder.
    pub file: Option<String>,
}

/// Why setup can't start or finish: the process's exit code, and a sentence
/// or two for the person saying what to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub code: i32,
    pub message: String,
}

/// Every call may block; the window makes them off its own thread.
pub trait Engine: Send + Sync + 'static {
    /// Looks at this computer without changing it. An error means setup
    /// can't run here at all.
    fn info(&self) -> Result<Info, Stop>;
    /// Whether a new install can go into `dir`: a full path with room, that
    /// this account can write to. The error is shown under the folder.
    fn check_dir(&self, dir: &Path) -> Result<(), String>;
    /// Installs or updates. On failure the previous version is back in
    /// place. Success may carry a warning about a choice that didn't take.
    fn install(
        &self,
        options: &Options,
        progress: &dyn Fn(Progress),
    ) -> Result<Option<String>, Stop>;
    /// Removes the app and its registration, never the person's profile.
    fn uninstall(&self, progress: &dyn Fn(Progress)) -> Result<(), Stop>;
    /// Opens the app just installed.
    fn launch(&self) -> Result<(), String>;
    fn open_terms(&self);
}
