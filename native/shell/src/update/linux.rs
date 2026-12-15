use super::{Installation, Package, Restart, Staged, VERSION, verify};
use std::{
    env,
    fs::{self, File, Metadata, Permissions},
    io::{self, ErrorKind, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const EXECUTABLE: &str = "/usr/bin/invid-desktop-app";
const DEB_TOOL: &str = "/usr/bin/dpkg-query";
const RPM_TOOL: &str = "/usr/bin/rpm";
const PKEXEC: &str = "/usr/bin/pkexec";
const PACKAGE_NAME: &str = "invid-desktop";
const PREVIOUS: &str = "previous.AppImage";
const TRANSACTION_PREFIX: &str = ".invid-replacement-";
const READY: &str = "ready";
const RESTART_DIRECTORY: &str = "INVID_APPIMAGE_RESTART_DIRECTORY";

#[derive(Clone)]
pub(super) struct Image {
    path: PathBuf,
    device: u64,
    inode: u64,
}

impl Image {
    fn open(path: PathBuf) -> io::Result<Self> {
        let meta = path.symlink_metadata()?;
        if !path.is_absolute() || !meta.is_file() || meta.mode() & 0o111 == 0 {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut header = [0; 11];
        File::open(&path)?.read_exact(&mut header)?;
        if &header[..4] != b"\x7fELF" || &header[8..] != b"AI\x02" {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(Self {
            path: path.canonicalize()?,
            device: meta.dev(),
            inode: meta.ino(),
        })
    }

    fn matches(&self, meta: &Metadata) -> bool {
        owned_executable(meta) && meta.dev() == self.device && meta.ino() == self.inode
    }
}

fn owned_executable(meta: &Metadata) -> bool {
    meta.is_file()
        && meta.uid() == rustix::process::geteuid().as_raw()
        && meta.mode() & 0o022 == 0
        && meta.mode() & 0o100 != 0
}

pub(super) fn detect() -> Option<Installation> {
    let executable = env::current_exe().ok()?.canonicalize().ok()?;
    if let Some(image) = appimage(&executable) {
        return Some(Installation {
            package: Package::AppImage,
            executable,
            image: Some(image),
        });
    }
    if executable != Path::new(EXECUTABLE).canonicalize().ok()? {
        return None;
    }
    let deb = deb_owns(&executable);
    let rpm = rpm_owns(&executable);
    let package = match (deb, rpm) {
        (true, false) => Package::Deb,
        (false, true) => Package::Rpm,
        _ => return None,
    };
    Some(Installation {
        package,
        executable,
        image: None,
    })
}

fn appimage(executable: &Path) -> Option<Image> {
    let directory = PathBuf::from(env::var_os("APPDIR")?);
    if !is_appimage_payload(&directory, executable) {
        return None;
    }
    Image::open(env::var_os("APPIMAGE")?.into()).ok()
}

fn is_appimage_payload(directory: &Path, executable: &Path) -> bool {
    directory.is_absolute()
        && directory
            .canonicalize()
            .is_ok_and(|directory| executable.starts_with(directory))
        && directory
            .join("AppRun")
            .canonicalize()
            .is_ok_and(|target| target == executable)
}

pub(super) fn acknowledge_restart() -> io::Result<()> {
    let Some(directory) = env::var_os(RESTART_DIRECTORY).map(PathBuf::from) else {
        return Ok(());
    };
    let image = appimage(&env::current_exe()?.canonicalize()?).ok_or(ErrorKind::InvalidData)?;
    let meta = directory.symlink_metadata()?;
    if directory.parent() != image.path.parent()
        || !directory
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(TRANSACTION_PREFIX))
        || !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        return Err(ErrorKind::PermissionDenied.into());
    }
    File::create_new(directory.join(READY)).map(|_| ())
}

fn read_tool(executable: &str, arguments: &[&str]) -> Option<String> {
    let output = Command::new(executable)
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    output.status.success().then_some(())?;
    String::from_utf8(output.stdout).ok()
}

fn version_matches(package_version: &str) -> bool {
    package_version == VERSION
        || package_version
            .strip_prefix(VERSION)
            .is_some_and(|suffix| suffix.starts_with('~') || suffix.starts_with('-'))
}

fn deb_owns(path: &Path) -> bool {
    let Some(path) = path.to_str() else {
        return false;
    };
    let owned = read_tool(DEB_TOOL, &["-S", path]);
    if owned.as_deref().map(str::trim_end) != Some(&format!("{PACKAGE_NAME}: {path}")) {
        return false;
    }
    read_tool(DEB_TOOL, &["-W", "-f=${Status}\t${Version}", PACKAGE_NAME])
        .and_then(|data| {
            Some(version_matches(
                data.strip_prefix("install ok installed\t")?,
            ))
        })
        .unwrap_or(false)
}

fn rpm_owns(path: &Path) -> bool {
    let Some(path) = path.to_str() else {
        return false;
    };
    read_tool(RPM_TOOL, &["-qf", "--qf", "%{NAME}\t%{VERSION}\n", path])
        .and_then(|data| {
            let (name, version) = data.trim_end().split_once('\t')?;
            Some(name == PACKAGE_NAME && !version.contains('\n') && version_matches(version))
        })
        .unwrap_or(false)
}

pub(super) fn install(installation: &Installation, staged: Staged) -> io::Result<Restart> {
    let path = staged.path();
    if let Some(image) = &installation.image {
        let replacement = Replacement::swap(image, &path, |copy| verify(&staged, copy))?;
        return Ok(Restart::AppImage(replacement));
    }
    let (manager, flag, still_installed) = match installation.package {
        Package::Deb => (
            "/usr/bin/dpkg",
            "--install",
            deb_owns(&installation.executable),
        ),
        Package::Rpm => (RPM_TOOL, "--upgrade", rpm_owns(&installation.executable)),
        _ => return Err(ErrorKind::Unsupported.into()),
    };
    if !still_installed {
        return Err(ErrorKind::NotFound.into());
    }
    verify(&staged, &path)?;
    let mut command = if rustix::process::geteuid().is_root() {
        Command::new(manager)
    } else {
        let mut command = Command::new(PKEXEC);
        command.arg(manager);
        command
    };
    let status = command.arg(flag).arg(path).stdin(Stdio::null()).status()?;
    if !status.success() {
        return Err(io::Error::other(
            "The package manager could not install the update",
        ));
    }
    Ok(Restart::Package(installation.executable.clone()))
}

pub(in crate::update) struct Replacement {
    path: PathBuf,
    new_device: u64,
    new_inode: u64,
    directory: Option<tempfile::TempDir>,
}

impl Replacement {
    fn swap(
        image: &Image,
        source: &Path,
        verify: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        let old = image.path.symlink_metadata()?;
        if !image.matches(&old) {
            return Err(ErrorKind::InvalidData.into());
        }
        let parent = image.path.parent().ok_or(ErrorKind::InvalidInput)?;
        let directory = invid_update::desktop::staging_directory(parent, TRANSACTION_PREFIX)?;
        let parent_dir = File::open(parent)?;
        let candidate = directory.path().join("candidate.AppImage");
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .open(&candidate)?;
        io::copy(&mut File::open(source)?, &mut file)?;
        verify(&candidate)?;
        file.set_permissions(Permissions::from_mode(old.mode() & 0o777))?;
        file.sync_all()?;
        let candidate_meta = file.metadata()?;
        drop(file);

        // Retain the old inode before replacing the only public pathname.
        // A crash leaves the pathname pointing at a complete old or new image.
        let backup = directory.path().join(PREVIOUS);
        fs::hard_link(&image.path, &backup)?;
        if !image.matches(&backup.symlink_metadata()?)
            || !image.matches(&image.path.symlink_metadata()?)
        {
            return Err(ErrorKind::InvalidData.into());
        }
        File::open(directory.path())?.sync_all()?;
        parent_dir.sync_all()?;
        fs::rename(candidate, &image.path)?;
        let mut replacement = Self {
            path: image.path.clone(),
            new_device: candidate_meta.dev(),
            new_inode: candidate_meta.ino(),
            directory: Some(directory),
        };
        if let Err(error) = parent_dir.sync_all() {
            replacement.restore()?;
            return Err(error);
        }
        Ok(replacement)
    }

    fn restore(&mut self) -> io::Result<()> {
        let Some(directory) = self.directory.take() else {
            return Ok(());
        };
        let result = (|| {
            let installed = self.path.symlink_metadata()?;
            if installed.dev() != self.new_device || installed.ino() != self.new_inode {
                return Err(io::Error::other(
                    "The AppImage was replaced by another process",
                ));
            }
            fs::rename(directory.path().join(PREVIOUS), &self.path)?;
            File::open(self.path.parent().ok_or(ErrorKind::InvalidInput)?)?.sync_all()
        })();
        if result.is_err() {
            let recovery = directory.keep();
            eprintln!("AppImage recovery files retained in {}", recovery.display());
        }
        result
    }

    fn restart_with(mut self, launch: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        if let Err(error) = launch(&self.path) {
            self.restore()?;
            return Err(error);
        }
        self.directory.take();
        Ok(())
    }

    pub(super) fn restart(self) -> io::Result<()> {
        let directory = self
            .directory
            .as_ref()
            .ok_or(ErrorKind::NotFound)?
            .path()
            .to_owned();
        let executable = self.path.clone();
        let old = directory.join(PREVIOUS).symlink_metadata()?;
        let result = self.restart_with(|path| {
            let mut child = launch_image(path)
                .env(RESTART_DIRECTORY, &directory)
                .spawn()?;
            let ready = directory.join(READY);
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                if ready.is_file() {
                    return Ok(());
                }
                if child.try_wait()?.is_some() {
                    return Err(io::Error::other("The updated AppImage could not start"));
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(ErrorKind::TimedOut.into());
                }
                thread::sleep(Duration::from_millis(25));
            }
        });
        if let Err(error) = result {
            if executable
                .symlink_metadata()
                .is_ok_and(|meta| meta.dev() == old.dev() && meta.ino() == old.ino())
            {
                eprintln!("Invid restored the previous AppImage after restart failed: {error}");
                return launch_image(&executable)
                    .arg(super::super::RECOVER)
                    .spawn()
                    .map(|_| ());
            }
            return Err(error);
        }
        Ok(())
    }
}

fn launch_image(path: &Path) -> Command {
    let mut command = Command::new(path);
    command
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("OWD")
        .env_remove("ARGV0")
        .env_remove(RESTART_DIRECTORY);
    command
}

impl Drop for Replacement {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_the_packaged_apprun_target() {
        let dir = tempfile::tempdir().unwrap();
        let executable = dir.path().join("usr/bin/invid-desktop-app");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"payload").unwrap();
        std::os::unix::fs::symlink("usr/bin/invid-desktop-app", dir.path().join("AppRun")).unwrap();
        assert!(is_appimage_payload(
            dir.path(),
            &executable.canonicalize().unwrap()
        ));
        assert!(!is_appimage_payload(
            dir.path(),
            &env::current_exe().unwrap()
        ));
    }

    fn image(dir: &Path) -> Image {
        let path = dir.join("Invid.AppImage");
        fs::write(&path, b"\x7fELF1234AI\x02 old").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        Image::open(path).unwrap()
    }

    #[test]
    fn verified_candidate_replaces_image_and_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let image = image(dir.path());
        let candidate = dir.path().join("download");
        fs::write(&candidate, b"new").unwrap();
        let replacement = Replacement::swap(&image, &candidate, |copy| {
            assert_eq!(fs::read(copy)?, b"new");
            Ok(())
        })
        .unwrap();
        assert_eq!(fs::read(&image.path).unwrap(), b"new");
        assert_eq!(image.path.metadata().unwrap().mode() & 0o777, 0o755);
        replacement
            .restart_with(|path| {
                assert_eq!(fs::read(path)?, b"new");
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(image.path).unwrap(), b"new");
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }

    #[test]
    fn failed_verification_or_restart_preserves_the_previous_inode() {
        let dir = tempfile::tempdir().unwrap();
        let image = image(dir.path());
        let candidate = dir.path().join("download");
        fs::write(&candidate, b"tampered").unwrap();
        assert!(
            Replacement::swap(&image, &candidate, |_| Err(ErrorKind::InvalidData.into())).is_err()
        );
        assert!(image.matches(&image.path.symlink_metadata().unwrap()));
        let replacement = Replacement::swap(&image, &candidate, |_| Ok(())).unwrap();
        assert!(
            replacement
                .restart_with(|_| Err(ErrorKind::NotFound.into()))
                .is_err()
        );
        assert!(image.matches(&image.path.symlink_metadata().unwrap()));
        assert_eq!(dir.path().read_dir().unwrap().count(), 2);
    }

    #[test]
    fn refuses_an_image_changed_since_startup() {
        let dir = tempfile::tempdir().unwrap();
        let image = image(dir.path());
        let candidate = dir.path().join("download");
        fs::write(&candidate, b"new").unwrap();
        fs::rename(&image.path, dir.path().join("renamed")).unwrap();
        fs::write(&image.path, b"someone else").unwrap();
        assert!(Replacement::swap(&image, &candidate, |_| Ok(())).is_err());
        assert_eq!(fs::read(image.path).unwrap(), b"someone else");
    }
}
