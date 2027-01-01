//! Settings: flags first, then the environment, then the file `--config`
//! names. The token is never a flag, as those show in the list of processes.
use crate::{End, Exit};
use invid_core::bot::Token;
use serde::Deserialize;
use std::{
    ffi::OsString,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub const PORT: u16 = 7087;

pub const HELP: &str = "\
Usage: invid-bot --server <address> --state <folder> [options]

  --server <address>       The voice server: host or host:port
  --state <folder>         Where the bot's keys are kept, one folder for each bot
  --token-file <file>      A file with the bot's token, private to this user.
                           Or set INVID_BOT_TOKEN. There is no flag for the token
  --fingerprint <sha256>   Trust the server's certificate with this fingerprint
  --trust-first-use        Trust the certificate the server shows the first time
  --port <port>            Local port for programs (7087)
  --listen <ip>            Local address (127.0.0.1)
  --allow-remote           Let --listen be an address other computers can reach
  --allow-host <name>      Let programs use this name for this computer too
  --config <file>          Read settings from a JSON file
  --verbose                Also log each request and event, never what they say
  --version, --about, --help

Each option but the last line's can be set as INVID_BOT_<NAME> too, such as
INVID_BOT_SERVER, or in the file, such as \"token_file\".";

pub struct Settings {
    /// `host:port`, as the core names a saved server.
    pub server: String,
    /// The same as it was given, to save it by.
    pub typed: String,
    pub fingerprint: Option<[u8; 32]>,
    pub trust_first_use: bool,
    pub token: Token,
    pub state: PathBuf,
    pub listen: SocketAddr,
    /// A name programs may use for this computer, beside localhost.
    pub host: Option<String>,
    /// The file the token came from.
    pub token_file: Option<PathBuf>,
    pub verbose: bool,
}

#[derive(Default, Deserialize, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
struct Layer {
    server: Option<String>,
    fingerprint: Option<String>,
    trust_first_use: Option<bool>,
    token_file: Option<PathBuf>,
    state: Option<PathBuf>,
    listen: Option<IpAddr>,
    port: Option<u16>,
    allow_remote: Option<bool>,
    allow_host: Option<String>,
    verbose: Option<bool>,
}

fn usage<T>(why: impl Into<String>) -> Result<T, End> {
    Err(End(Exit::Usage, why.into()))
}

const NAMES: [&str; 7] = [
    "server",
    "fingerprint",
    "token-file",
    "state",
    "listen",
    "port",
    "allow-host",
];
const SWITCHES: [&str; 3] = ["trust-first-use", "allow-remote", "verbose"];

impl Layer {
    fn set(&mut self, name: &str, value: OsString) -> Result<(), End> {
        // Paths may be anything the system allows.
        match name {
            "token-file" => {
                self.token_file = Some(value.into());
                return Ok(());
            }
            "state" => {
                self.state = Some(value.into());
                return Ok(());
            }
            _ => {}
        }
        let Some(text) = value.to_str() else {
            return usage(format!("The value of {name} isn't text."));
        };
        let on = || match text {
            "1" | "true" | "yes" => Ok(Some(true)),
            "0" | "false" | "no" | "" => Ok(Some(false)),
            _ => usage(format!("{name} is true or false.")),
        };
        match name {
            "server" => self.server = Some(text.into()),
            "fingerprint" => self.fingerprint = Some(text.into()),
            "allow-host" => self.allow_host = Some(text.into()),
            "listen" => match text.parse() {
                Ok(ip) => self.listen = Some(ip),
                Err(_) => return usage("listen is an IP address, such as 127.0.0.1."),
            },
            "port" => match text.parse() {
                Ok(port) => self.port = Some(port),
                Err(_) => return usage("port is a number up to 65535."),
            },
            "trust-first-use" => self.trust_first_use = on()?,
            "allow-remote" => self.allow_remote = on()?,
            "verbose" => self.verbose = on()?,
            _ => unreachable!("a name out of the lists"),
        }
        Ok(())
    }

    fn or(self, less: Self) -> Self {
        Self {
            server: self.server.or(less.server),
            fingerprint: self.fingerprint.or(less.fingerprint),
            trust_first_use: self.trust_first_use.or(less.trust_first_use),
            token_file: self.token_file.or(less.token_file),
            state: self.state.or(less.state),
            listen: self.listen.or(less.listen),
            port: self.port.or(less.port),
            allow_remote: self.allow_remote.or(less.allow_remote),
            allow_host: self.allow_host.or(less.allow_host),
            verbose: self.verbose.or(less.verbose),
        }
    }
}

fn flags(args: Vec<OsString>) -> Result<(Layer, Option<PathBuf>), End> {
    let (mut layer, mut file) = (Layer::default(), None);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_str().and_then(|a| a.strip_prefix("--"));
        let (name, given) = match text.map(|t| t.split_once('=').unwrap_or((t, "\0"))) {
            Some((name, "\0")) => (name, None),
            Some((name, value)) => (name, Some(OsString::from(value))),
            // Not repeated: it may be a token given by mistake.
            None => return usage("Unexpected argument. See invid-bot --help."),
        };
        if name == "token" {
            return usage(
                "The token can't be a flag, because other users could see it. \
                 Use --token-file or INVID_BOT_TOKEN, and get a new token if this one was real.",
            );
        }
        if SWITCHES.contains(&name) {
            layer.set(name, given.unwrap_or_else(|| "true".into()))?;
            continue;
        }
        if name != "config" && !NAMES.contains(&name) {
            return usage(format!("There is no flag --{name}. See invid-bot --help."));
        }
        let Some(value) = given.or_else(|| args.next()) else {
            return usage(format!("--{name} needs a value."));
        };
        match name {
            "config" => file = Some(value.into()),
            _ => layer.set(name, value)?,
        }
    }
    Ok((layer, file))
}

fn environment(get: &impl Fn(&str) -> Option<OsString>) -> Result<Layer, End> {
    let mut layer = Layer::default();
    for name in NAMES.iter().chain(&SWITCHES) {
        let variable = format!("INVID_BOT_{}", name.to_uppercase().replace('-', "_"));
        if let Some(value) = get(&variable) {
            layer.set(name, value)?;
        }
    }
    Ok(layer)
}

/// `AA:BB:…` or the same without colons, in either case.
fn fingerprint(text: &str) -> Option<[u8; 32]> {
    let digits: String = text.trim().chars().filter(|c| *c != ':').collect();
    if digits.len() != 64 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// Refuses a secret's file that others can read. `credentials` is the folder
/// systemd puts them in, which it guards itself: there it may show the
/// service's own access as the group's.
#[cfg(unix)]
pub fn private(
    file: &std::fs::Metadata,
    path: &Path,
    credentials: Option<&Path>,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let systemd = credentials.is_some_and(|folder| path.starts_with(folder));
    let others = if systemd { 0o007 } else { 0o077 };
    match file.permissions().mode() & others {
        0 => Ok(()),
        _ => Err(format!(
            "Other users can open {}. Make it private: chmod 600",
            path.display()
        )),
    }
}
/// Windows has no mode: `access` looks at the permissions there.
#[cfg(not(unix))]
pub fn private(_: &std::fs::Metadata, _: &Path, _: Option<&Path>) -> Result<(), String> {
    Ok(())
}

fn token(
    file: Option<&Path>,
    get: &impl Fn(&str) -> Option<OsString>,
) -> Result<Zeroizing<String>, End> {
    let Some(path) = file else {
        return match get("INVID_BOT_TOKEN").map(OsString::into_string) {
            Some(Ok(token)) => Ok(Zeroizing::new(token)),
            Some(Err(_)) => usage("INVID_BOT_TOKEN isn't a bot token."),
            None => usage("Give the bot's token with --token-file or INVID_BOT_TOKEN."),
        };
    };
    let read = || -> std::io::Result<_> {
        use std::io::Read;
        let file = std::fs::File::open(path)?;
        let about = file.metadata()?;
        let mut text = Zeroizing::new(String::with_capacity(256));
        file.take(256).read_to_string(&mut text)?;
        Ok((about, text))
    };
    let (about, text) = match read() {
        Ok(read) => read,
        Err(e) => return usage(format!("Can't read the token in {}: {e}", path.display())),
    };
    let credentials = get("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    private(&about, path, credentials.as_deref()).map_err(|why| End(Exit::Usage, why))?;
    Ok(text)
}

pub fn load(args: Vec<OsString>, get: impl Fn(&str) -> Option<OsString>) -> Result<Settings, End> {
    let (flags, file) = flags(args)?;
    let mut layer = flags.or(environment(&get)?);
    if let Some(path) = file.or_else(|| get("INVID_BOT_CONFIG").map(Into::into)) {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| End(Exit::Usage, format!("Can't read {}: {e}", path.display())))?;
        layer = layer
            .or(parse(&text)
                .map_err(|why| End(Exit::Usage, format!("{}: {why}", path.display())))?);
    }
    let Some(server) = &layer.server else {
        return usage("Give the voice server's address with --server.");
    };
    let Some((host, port)) = invid_core::parse_address(server) else {
        return usage("The server's address is a host name or IP address, with a port if needed.");
    };
    let fingerprint = match &layer.fingerprint {
        None => None,
        Some(text) => match fingerprint(text) {
            None => return usage("The fingerprint is a SHA-256: 64 characters of 0 to 9, A to F."),
            some => some,
        },
    };
    // systemd's StateDirectory=, when it names one folder.
    let state = layer
        .state
        .or_else(|| get("STATE_DIRECTORY").map(Into::into));
    let Some(state) = state.filter(|s| !s.as_os_str().is_empty()) else {
        return usage("Give a folder for the bot's keys with --state.");
    };
    let state = std::path::absolute(&state)
        .map_err(|e| End(Exit::Usage, format!("Can't use {}: {e}", state.display())))?;
    let listen = layer.listen.unwrap_or(Ipv4Addr::LOCALHOST.into());
    if !listen.is_loopback() && layer.allow_remote != Some(true) {
        return usage(format!(
            "{listen} can be reached from other computers. The connection isn't encrypted, and \
             whoever has the API key can act as the bot. Add --allow-remote if you want that."
        ));
    }
    let called = layer.allow_host.filter(|name| !name.is_empty());
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    if called.as_ref().is_some_and(|name| !name.bytes().all(plain)) {
        return usage("allow-host is one name without a port, such as bot.");
    }
    let secret = token(layer.token_file.as_deref(), &get)?;
    let Some(token) = Token::new(&secret) else {
        return usage("That isn't a bot token: one is 43 letters, digits, - and _.");
    };
    Ok(Settings {
        server: format!("{host}:{port}"),
        typed: server.clone(),
        fingerprint,
        trust_first_use: layer.trust_first_use == Some(true),
        token,
        state,
        listen: SocketAddr::new(listen, layer.port.unwrap_or(PORT)),
        host: called,
        token_file: layer.token_file,
        verbose: layer.verbose == Some(true),
    })
}

/// The settings file. Its errors name a place, never what stands there: a
/// token may have been put in it.
fn parse(text: &str) -> Result<Layer, String> {
    serde_json::from_str(text).map_err(|e| {
        format!(
            "line {}, column {} isn't a setting. The names are server, fingerprint, \
             trust_first_use, token_file, state, listen, port, allow_remote, \
             allow_host and verbose.",
            e.line(),
            e.column()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO-_";

    fn with(args: &[&str], env: &[(&str, &str)]) -> Result<Settings, End> {
        let env: std::collections::HashMap<_, _> = env.iter().copied().collect();
        load(args.iter().map(OsString::from).collect(), |name| {
            env.get(name).map(OsString::from)
        })
    }

    fn refused(args: &[&str], env: &[(&str, &str)]) -> String {
        match with(args, env) {
            Ok(_) => panic!("taken"),
            Err(End(code, why)) => {
                assert_eq!(code, Exit::Usage);
                assert!(!why.contains(TOKEN), "{why}");
                why
            }
        }
    }

    #[test]
    fn flags_come_before_the_environment_and_that_before_the_file() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("bot.json");
        std::fs::write(
            &file,
            r#"{"server":"file.example","port":1,"state":"/tmp/from-file","verbose":true}"#,
        )
        .unwrap();
        let file = file.to_str().unwrap();
        let env = [
            ("INVID_BOT_TOKEN", TOKEN),
            ("INVID_BOT_SERVER", "env.example"),
            ("INVID_BOT_PORT", "2"),
        ];
        let s = with(&["--config", file, "--port=3"], &env).unwrap();
        assert_eq!(s.server, "env.example:9987");
        assert_eq!(s.listen, "127.0.0.1:3".parse().unwrap());
        assert!(s.verbose && !s.trust_first_use && s.fingerprint.is_none());
        assert!(s.state.ends_with("from-file"));
        let s = with(&["--config", file, "--verbose=false"], &env).unwrap();
        assert!(!s.verbose);
        assert_eq!(s.listen.port(), 2);
    }

    #[test]
    fn a_token_is_never_a_flag_and_never_repeated() {
        let env = [("STATE_DIRECTORY", "/tmp/x"), ("INVID_BOT_SERVER", "a")];
        assert!(refused(&["--token", TOKEN], &env).contains("can't be a flag"));
        refused(&[&format!("--token={TOKEN}")], &env);
        refused(&[TOKEN], &env);
        refused(&[], &env);
        refused(&[], &[env[0], env[1], ("INVID_BOT_TOKEN", "short")]);
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("bot.json");
        std::fs::write(&file, format!(r#"{{"token":"{TOKEN}"}}"#)).unwrap();
        refused(&["--config", file.to_str().unwrap()], &env);
        assert!(
            !parse(&format!(r#"{{"port":"{TOKEN}"}}"#))
                .unwrap_err()
                .contains(TOKEN)
        );
    }

    #[test]
    fn a_reachable_address_has_to_be_asked_for() {
        let env = [
            ("INVID_BOT_TOKEN", TOKEN),
            ("STATE_DIRECTORY", "/tmp/x"),
            ("INVID_BOT_SERVER", "[::1]:9000"),
        ];
        assert_eq!(with(&[], &env).unwrap().server, "::1:9000");
        assert!(refused(&["--listen", "0.0.0.0"], &env).contains("--allow-remote"));
        with(&["--listen", "0.0.0.0", "--allow-remote"], &env).unwrap();
        with(&["--listen", "::1"], &env).unwrap();
        let named = with(&["--allow-host", "bot"], &env).unwrap();
        assert_eq!(named.host.as_deref(), Some("bot"));
        refused(&["--allow-host", "bot:7087"], &env);
        for bad in [
            &["--listen", "here"][..],
            &["--port", "70000"],
            &["--port"],
            &["--what"],
        ] {
            refused(bad, &env);
        }
    }

    #[test]
    fn fingerprints_with_and_without_colons() {
        let colons = vec!["aB"; 32].join(":");
        assert_eq!(fingerprint(&colons), Some([0xab; 32]));
        assert_eq!(fingerprint(&"ab".repeat(32)), Some([0xab; 32]));
        assert_eq!(fingerprint(&"ab".repeat(31)), None);
        assert_eq!(fingerprint(&"+b".repeat(32)), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_token_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("token");
        std::fs::write(&file, format!("{TOKEN}\n")).unwrap();
        let path = file.to_str().unwrap();
        let args = ["--server", "a", "--state", "/tmp/x", "--token-file", path];
        let mode = |m| std::fs::set_permissions(&file, PermissionsExt::from_mode(m)).unwrap();
        mode(0o640);
        assert!(refused(&args, &[]).contains("chmod 600"));
        // As systemd hands one over with LoadCredential=.
        let folder = folder.path().to_str().unwrap();
        with(&args, &[("CREDENTIALS_DIRECTORY", folder)]).unwrap();
        mode(0o600);
        assert!(with(&args, &[]).unwrap().token == Token::new(TOKEN).unwrap());
    }
}
