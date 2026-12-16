//! The command line, read as NSIS read it: flags in any case, unknown ones
//! ignored, and `/D=` taking the rest of the line, spaces and all.
use crate::Task;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flags {
    /// `/S`: no window.
    pub silent: bool,
    /// `/P`: progress only, as an installed app's updater asks.
    pub passive: bool,
    /// `/UPDATE`: started by the app, which may still be closing.
    pub update: bool,
    /// `/R`: start the app afterwards.
    pub restart: bool,
    pub uninstall: bool,
    /// The uninstaller running from its temporary copy, and the process ID
    /// of the original it waits for.
    pub copy_of: Option<u32>,
    /// `/D=`: the folder for a new install.
    pub dir: Option<PathBuf>,
}

/// The private flag the uninstaller passes to its temporary copy.
pub const COPY: &str = "/INVID-COPY-OF=";

impl Flags {
    /// `payload` is whether this exe carries the app: without it, it is the
    /// uninstaller.
    pub fn task(&self, payload: bool) -> Task {
        if self.uninstall || !payload {
            Task::Uninstall
        } else if self.passive || self.update {
            Task::Update
        } else {
            Task::Install
        }
    }
}

/// Reads a whole command line, program name first, as Windows passes it.
pub fn parse(line: &str) -> Flags {
    let mut flags = Flags::default();
    let mut rest = skip_program(line);
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        if rest
            .get(..3)
            .is_some_and(|start| start.eq_ignore_ascii_case("/D="))
        {
            let dir = rest[3..].trim_end();
            flags.dir = (!dir.is_empty()).then(|| PathBuf::from(dir));
            break;
        }
        let (token, after) = next_token(rest);
        rest = after;
        let upper = token.to_ascii_uppercase();
        match upper.as_str() {
            "/S" => flags.silent = true,
            "/P" => flags.passive = true,
            "/UPDATE" => flags.update = true,
            "/R" => flags.restart = true,
            "/UNINSTALL" => flags.uninstall = true,
            // What follows are the app's own arguments, for its restart.
            "/ARGS" => break,
            _ => {
                if let Some(pid) = upper.strip_prefix(COPY) {
                    flags.copy_of = pid.parse().ok();
                }
            }
        }
    }
    flags
}

/// The arguments, without the program name.
pub fn arguments(line: &str) -> &str {
    skip_program(line).trim()
}

fn skip_program(line: &str) -> &str {
    match line.strip_prefix('"') {
        Some(quoted) => quoted.find('"').map_or("", |end| &quoted[end + 1..]),
        None => line
            .find(char::is_whitespace)
            .map_or("", |end| &line[end..]),
    }
}

/// One argument, with any quotes kept: a quoted flag is not a flag.
fn next_token(text: &str) -> (&str, &str) {
    let mut quoted = false;
    for (index, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => return (&text[..index], &text[index..]),
            _ => {}
        }
    }
    (text, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_arguments_installs() {
        for line in ["setup.exe", r#""C:\Users\A B\Downloads\setup.exe""#, ""] {
            let flags = parse(line);
            assert_eq!(flags, Flags::default());
            assert_eq!(flags.task(true), Task::Install);
        }
    }

    #[test]
    fn native_updater() {
        let flags = parse(r#""C:\Temp\invid-update-1\update-setup.exe" /P /UPDATE /R"#);
        assert!(flags.passive && flags.update && flags.restart && !flags.silent);
        assert_eq!(flags.task(true), Task::Update);
    }

    #[test]
    fn tauri_updater() {
        // tauri-plugin-updater 2.14: install mode, /UPDATE, /R, /ARGS and the
        // app's own arguments, quoted when they hold a slash.
        let flags = parse(
            r#""C:\Temp\Invid Desktop_1.2.1_x64-setup.exe" /P /UPDATE /R /ARGS "/S" --hidden"#,
        );
        assert!(flags.passive && flags.update && flags.restart);
        assert!(!flags.silent);
        assert_eq!(flags.task(true), Task::Update);
        let flags = parse(r#"setup.exe /P /UPDATE /R /ARGS"#);
        assert!(flags.passive && flags.restart);
    }

    #[test]
    fn tests_and_folders() {
        let flags = parse(r"setup.exe /s /update");
        assert!(flags.silent && flags.update);
        let flags = parse(r"setup.exe /S /D=C:\Users\Runner Admin\Invid Check\Installed  ");
        assert!(flags.silent);
        assert_eq!(
            flags.dir,
            Some(PathBuf::from(
                r"C:\Users\Runner Admin\Invid Check\Installed"
            ))
        );
        assert_eq!(flags.task(true), Task::Install);
        assert_eq!(parse("setup.exe /d=").dir, None);
    }

    #[test]
    fn unknown_and_quoted_flags_are_ignored() {
        let flags = parse(r#"setup.exe /NCRC /Sx "/S" /PASSIVE -R"#);
        assert_eq!(flags, Flags::default());
    }

    #[test]
    fn uninstaller() {
        let plain = parse("uninstall.exe");
        assert_eq!(plain.task(false), Task::Uninstall);
        let flags = parse(r"C:\Temp\x\uninstall.exe /INVID-COPY-OF=4242 /S");
        assert_eq!(flags.copy_of, Some(4242));
        assert!(flags.silent);
        assert_eq!(flags.task(false), Task::Uninstall);
        assert_eq!(parse("setup.exe /uninstall").task(true), Task::Uninstall);
    }
}
