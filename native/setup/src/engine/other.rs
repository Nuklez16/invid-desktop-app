//! Other systems: nothing installs here. Enough for the crate to build and
//! the window's previews to run; the tests bring their own `Host`.
use super::{
    Host,
    rules::{Folders, Registration},
};
use std::{
    env,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    time::Duration,
};

pub const COPY_DIR: &str = "invid-uninstall-";

fn unsupported<T>() -> io::Result<T> {
    Err(ErrorKind::Unsupported.into())
}

pub struct System;

impl Host for System {
    fn folders(&self) -> io::Result<Folders> {
        unsupported()
    }
    fn registration(&self) -> io::Result<Registration> {
        unsupported()
    }
    fn register(&self, _dir: &Path) -> io::Result<()> {
        unsupported()
    }
    fn set_marker(&self) -> io::Result<()> {
        unsupported()
    }
    fn set_version(&self, _version: &str) -> io::Result<()> {
        unsupported()
    }
    fn remove_marker(&self) -> io::Result<()> {
        unsupported()
    }
    fn unregister(&self) -> io::Result<()> {
        unsupported()
    }
    fn set_startup(&self, _exe: Option<&Path>) -> io::Result<()> {
        unsupported()
    }
    fn app_running(&self) -> io::Result<bool> {
        unsupported()
    }
    fn shortcut(&self, _link: &Path, _target: &Path) -> io::Result<()> {
        unsupported()
    }
    fn shortcut_target(&self, _link: &Path) -> io::Result<PathBuf> {
        unsupported()
    }
    fn free_bytes(&self, _dir: &Path) -> Option<u64> {
        None
    }
    fn start(&self, _exe: &Path, _args: &[&str]) -> io::Result<()> {
        unsupported()
    }
    fn open_url(&self, url: &str) {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

pub fn command_line() -> String {
    env::args().collect::<Vec<_>>().join(" ")
}

/// Renames unless something is at `to`; only the tests use this.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    if to.symlink_metadata().is_ok() {
        return Err(ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

pub fn run_copy(_copy: &Path, _arguments: &str) -> io::Result<i32> {
    unsupported()
}

pub fn report(_code: i32) {}

pub struct Process;

impl Process {
    pub fn open(_pid: u32) -> Self {
        Self
    }

    pub fn wait(&self, _limit: Duration) {}
}

pub fn remove_later(_copy: &Path) {}
