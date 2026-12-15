use super::{HIDDEN, PRODUCT_NAME, startup_exe};
use std::{
    fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

fn entry() -> io::Result<PathBuf> {
    let config = dirs::config_dir()
        .filter(|dir| dir.is_absolute())
        .ok_or(ErrorKind::NotFound)?;
    // Use the same basename as the bridge, avoiding duplicate entries.
    Ok(config
        .join("autostart")
        .join(format!("{PRODUCT_NAME}.desktop")))
}

pub(super) fn enabled() -> io::Result<bool> {
    read_entry(&entry()?)
}

pub(super) fn set(enabled: bool) -> io::Result<()> {
    let path = entry()?;
    if enabled {
        write_entry(&path, &startup_exe()?)
    } else {
        remove_entry(&path)
    }
}

fn read_entry(path: &Path) -> io::Result<bool> {
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    let mut in_entry = false;
    let mut has_exec = false;
    for line in data.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
        }
        if in_entry && let Some((key, value)) = line.split_once('=') {
            match (key.trim(), value.trim()) {
                ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false") => return Ok(false),
                ("Exec", value) if !value.is_empty() => has_exec = true,
                _ => {}
            }
        }
    }
    Ok(has_exec)
}

fn write_entry(path: &Path, exe: &Path) -> io::Result<()> {
    let exe = exe
        .to_str()
        .filter(|_| exe.is_absolute())
        .ok_or(ErrorKind::InvalidInput)?;
    let dir = path.parent().ok_or(ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    writeln!(
        file,
        "[Desktop Entry]\nType=Application\nName={PRODUCT_NAME}\nExec={} {HIDDEN}\nTerminal=false\nStartupNotify=false",
        quote_exec(exe),
    )?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

fn remove_entry(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn quote_exec(arg: &str) -> String {
    // Desktop Entry values are unescaped before Exec arguments are parsed.
    let mut escaped = String::from("\"");
    for c in arg.chars() {
        match c {
            '\\' => escaped.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                escaped.push_str(r"\\");
                escaped.push(c);
            }
            '\n' => escaped.push_str(r"\n"),
            '\t' => escaped.push_str(r"\t"),
            '\r' => escaped.push_str(r"\r"),
            '%' => escaped.push_str("%%"),
            _ => escaped.push(c),
        }
    }
    escaped.push('"');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_entry_can_be_enabled_disabled_and_restored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("autostart/Invid Desktop.desktop");
        let exe = Path::new(r#"/opt/Invid "$5%"`\test"#);
        assert!(!read_entry(&path).unwrap());
        write_entry(&path, exe).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#"Exec="/opt/Invid \\"\\$5%%\\"\\`\\\\test" --hidden"#));
        assert!(read_entry(&path).unwrap());
        fs::write(&path, format!("{text}Hidden=true\n")).unwrap();
        assert!(!read_entry(&path).unwrap());
        write_entry(&path, exe).unwrap();
        assert!(read_entry(&path).unwrap());
        remove_entry(&path).unwrap();
        remove_entry(&path).unwrap();
        assert!(!read_entry(&path).unwrap());
    }

    #[test]
    fn desktop_entry_replacement_does_not_follow_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Invid Desktop.desktop");
        let other = dir.path().join("keep");
        fs::write(&other, b"keep").unwrap();
        std::os::unix::fs::symlink(&other, &path).unwrap();
        write_entry(&path, Path::new("/opt/Invid")).unwrap();
        assert!(read_entry(&path).unwrap());
        assert_eq!(fs::read(&other).unwrap(), b"keep");
    }
}
