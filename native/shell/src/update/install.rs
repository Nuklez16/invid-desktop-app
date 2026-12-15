use super::VERSION;
use invid_update::{Package, desktop::Staged};
use std::{io, path::PathBuf};

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg(any(target_os = "linux", windows))]
mod platform;

#[derive(Clone)]
pub(super) struct Installation {
    pub(super) package: Package,
    executable: PathBuf,
    #[cfg(target_os = "linux")]
    image: Option<platform::Image>,
}

impl Installation {
    pub(super) fn detect() -> Option<Self> {
        #[cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]
        return platform::detect();
        #[cfg(not(all(target_arch = "x86_64", any(target_os = "linux", windows))))]
        None
    }

    pub(super) fn install(&self, staged: Staged) -> io::Result<Restart> {
        #[cfg(any(target_os = "linux", windows))]
        return platform::install(self, staged);
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = staged;
            Err(io::ErrorKind::Unsupported.into())
        }
    }
}

pub(super) enum Restart {
    #[cfg(windows)]
    Setup,
    #[cfg(target_os = "linux")]
    Package(PathBuf),
    #[cfg(target_os = "linux")]
    AppImage(platform::Replacement),
}

impl Restart {
    pub(super) fn start(self) -> io::Result<()> {
        match self {
            #[cfg(windows)]
            Self::Setup => Ok(()),
            #[cfg(target_os = "linux")]
            Self::Package(executable) => std::process::Command::new(executable).spawn().map(|_| ()),
            #[cfg(target_os = "linux")]
            Self::AppImage(replacement) => replacement.restart(),
        }
    }
}

pub(super) fn verify(staged: &Staged, path: &std::path::Path) -> io::Result<()> {
    staged
        .verify_file(path)
        .map_err(|_| io::ErrorKind::InvalidData.into())
}

pub(super) fn acknowledge_restart() -> io::Result<()> {
    #[cfg(target_os = "linux")]
    return platform::acknowledge_restart();
    #[cfg(not(target_os = "linux"))]
    Ok(())
}
