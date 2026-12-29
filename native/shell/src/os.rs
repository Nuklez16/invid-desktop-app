//! The operating system's name and version, as Client info shows it to
//! everyone on a voice server: "Windows 11 24H2", "Ubuntu 24.04". Never a
//! build number, a kernel or anything that tells one computer from another.
//!
//! And [`computer`], which does tell them apart: for the person's own list
//! of devices on Invid.au only, never for a voice server.
use std::sync::OnceLock;

/// This computer's, read once.
pub fn name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(read)
}

/// What this computer is called: "OFFICE-PC". None when it has no name of
/// its own.
pub fn computer() -> Option<String> {
    let name = computer_name()?;
    let name = name.trim();
    // Not a network's domain, and not what an unnamed Linux computer says.
    let bare = name.split('.').next().unwrap_or(name);
    let plain = if name.contains(' ') { name } else { bare };
    (!plain.is_empty() && !plain.eq_ignore_ascii_case("localhost")).then(|| plain.to_owned())
}

#[cfg(windows)]
fn computer_name() -> Option<String> {
    // As typed in Settings; COMPUTERNAME is cut to 15 capitals.
    windows_registry::LOCAL_MACHINE
        .open("SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters")
        .and_then(|key| key.get_string("Hostname"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| std::env::var("COMPUTERNAME").ok())
}

#[cfg(target_os = "linux")]
fn computer_name() -> Option<String> {
    // The name as typed in the desktop's settings, then the hostname.
    std::fs::read_to_string("/etc/machine-info")
        .ok()
        .and_then(|text| pretty(&text))
        .or_else(|| std::fs::read_to_string("/proc/sys/kernel/hostname").ok())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn computer_name() -> Option<String> {
    None
}

/// `PRETTY_HOSTNAME` of a machine-info file.
#[cfg(any(target_os = "linux", test))]
fn pretty(text: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("PRETTY_HOSTNAME="))
        .next_back()
        .map(unquote)
        .filter(|v| !v.is_empty())
}

#[cfg(windows)]
fn read() -> String {
    let release = windows_registry::LOCAL_MACHINE
        .open("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion")
        .and_then(|key| key.get_string("DisplayVersion"))
        .ok();
    windows(invid_taskbar::windows_build(), release.as_deref())
}

#[cfg(target_os = "linux")]
fn read() -> String {
    use std::io::Read;
    ["/etc/os-release", "/usr/lib/os-release"]
        .into_iter()
        .find_map(|path| {
            let mut text = Vec::new();
            let file = std::fs::File::open(path).ok()?;
            file.take(64 * 1024).read_to_end(&mut text).ok()?;
            linux(&String::from_utf8_lossy(&text))
        })
        .unwrap_or_else(|| "Linux".into())
}

#[cfg(not(any(windows, target_os = "linux")))]
fn read() -> String {
    std::env::consts::OS.into()
}

/// Windows by its build number (0 when unknown) and its registry's
/// `DisplayVersion`, which Windows 10 has had since 20H2.
#[cfg(any(windows, test))]
fn windows(build: u32, release: Option<&str>) -> String {
    let name = match build {
        22000.. => "Windows 11",
        10240.. => "Windows 10",
        _ => return "Windows".into(),
    };
    let release = release
        .map(str::trim)
        .filter(|r| (1..=8).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_alphanumeric()));
    match release {
        Some(release) => format!("{name} {release}"),
        None => name.into(),
    }
}

/// `NAME` and `VERSION_ID` of an os-release file, or None without a name.
/// A rolling release has no version.
#[cfg(any(target_os = "linux", test))]
fn linux(text: &str) -> Option<String> {
    // As in a shell, the last of several counts.
    let value = |key: &str| {
        text.lines()
            .filter_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
            .next_back()
            .map(unquote)
            .filter(|v| !v.is_empty())
    };
    let name = value("NAME")?;
    Some(match value("VERSION_ID") {
        Some(version) => format!("{name} {version}"),
        None => name,
    })
}

/// A shell-quoted value on one line, its control characters dropped.
#[cfg(any(target_os = "linux", test))]
fn unquote(value: &str) -> String {
    let value = value.trim();
    let inner = ['"', '\'']
        .into_iter()
        .find_map(|q| value.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or_else(|| value.trim_matches(['"', '\'']));
    let mut plain = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        let c = if c == '\\' { chars.next() } else { Some(c) };
        plain.extend(c.filter(|c| !c.is_control()));
    }
    plain.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_is_its_name_and_version() {
        let ubuntu = "PRETTY_NAME=\"Ubuntu 24.04.1 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"24.04\"\nVERSION=\"24.04.1 LTS\"\nID=ubuntu\n";
        assert_eq!(linux(ubuntu).as_deref(), Some("Ubuntu 24.04"));
        assert_eq!(
            linux("NAME='Fedora Linux'\r\nVERSION_ID=41\r\n").as_deref(),
            Some("Fedora Linux 41")
        );
        assert_eq!(
            linux("NAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"").as_deref(),
            Some("Debian GNU/Linux 13")
        );
        assert_eq!(linux("NAME=\"Arch Linux\"").as_deref(), Some("Arch Linux"));
    }

    #[test]
    fn an_odd_os_release_gives_what_it_can() {
        for none in [
            "",
            "junk",
            "NAME",
            "NAME=",
            "NAME=\"\"",
            "NAME=\"",
            "VERSION_ID=1",
            "# NAME=x",
        ] {
            assert_eq!(linux(none), None, "{none:?}");
        }
        assert_eq!(
            linux("NAME=\"A \\\"b\\\" \\$c\"\nVERSION_ID=\n").as_deref(),
            Some("A \"b\" $c")
        );
        // An unclosed quote, a control character and a repeated key.
        assert_eq!(linux("NAME=\"Mint").as_deref(), Some("Mint"));
        assert_eq!(linux("NAME=One\nNAME=T\u{7}wo\\").as_deref(), Some("Two"));
    }

    #[test]
    fn windows_is_its_name_and_release() {
        assert_eq!(windows(26100, Some("24H2")), "Windows 11 24H2");
        assert_eq!(windows(22000, Some("21H2")), "Windows 11 21H2");
        assert_eq!(windows(21999, None), "Windows 10");
        assert_eq!(windows(19045, Some("22H2")), "Windows 10 22H2");
        assert_eq!(windows(26100, Some("")), "Windows 11");
        assert_eq!(windows(26100, Some("build 26100.1")), "Windows 11");
        assert_eq!(windows(0, Some("24H2")), "Windows");
    }

    #[test]
    fn a_computers_typed_name_is_read() {
        assert_eq!(
            pretty("ICON_NAME=computer\nPRETTY_HOSTNAME=\"Sam's Laptop\"\n").as_deref(),
            Some("Sam's Laptop")
        );
        assert_eq!(pretty("PRETTY_HOSTNAME=\nCHASSIS=laptop"), None);
        assert!(computer().is_none_or(|name| !name.trim().is_empty()));
    }

    #[test]
    fn this_computer_has_a_name() {
        assert!(!name().trim().is_empty());
    }
}
