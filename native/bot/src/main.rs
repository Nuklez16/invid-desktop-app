//! `invid-bot` signs in to one Invid voice server as one bot, holds the bot's
//! keys, and offers the bot to programs on this computer over HTTP and a
//! WebSocket (docs/bots/api.md, docs/user/bots.md).
//!
//! What the release needs from it (`scripts/release/bot.py`), with no
//! configuration, network or state folder:
//! - `invid-bot --version` prints exactly `invid-bot X.Y.Z` and succeeds.
//! - `invid-bot --about` succeeds, and its first line is `invid-bot X.Y.Z helper`.
mod access;
mod config;
mod guard;
mod http;
mod hub;
mod key;
mod mention;
mod ops;
mod run;
mod shape;
mod ws;

use std::process::ExitCode;

/// One line for whoever runs the helper. Never a token, a key or what a
/// message says. The bot goes on where nobody takes them any more, such as a
/// pipe whose reader ended.
macro_rules! say {
    ($($part:tt)*) => {{
        use std::io::Write;
        let _ = writeln!(std::io::stderr(), "invid-bot: {}", format_args!($($part)*));
    }};
}
pub(crate) use say;

/// Why the program ended, as its exit code. They are in docs/user/bots.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Exit {
    /// It was asked to stop.
    Stopped = 0,
    /// Something went wrong that has no code of its own.
    Failed = 1,
    /// A flag, a setting or the token's file is wrong.
    Usage = 2,
    /// The token doesn't work, or doesn't any more.
    Token = 3,
    /// The bot was deleted.
    Deleted = 4,
    /// The server's certificate or identity isn't the one trusted.
    Untrusted = 5,
    /// The state folder can't be used, or another `invid-bot` uses it.
    State = 6,
    /// The bot has two devices already.
    Devices = 7,
    /// The local address or port can't be used.
    Listen = 8,
    /// The server refused the bot for another reason.
    Refused = 9,
}

/// An end with its reason, for standard error.
#[derive(Debug)]
pub struct End(pub Exit, pub String);

const ABOUT: &str = "\
Connects a bot to an Invid voice server and offers it to programs on this
computer. It holds the bot's keys, so it can read every channel the bot can.

Guide: https://github.com/Nuklez16/invid-desktop-app/blob/master/docs/user/bots.md";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let version = env!("CARGO_PKG_VERSION");
    // Alone, and before anything is read or opened.
    if let [only] = &args[..] {
        match only.to_str() {
            Some("--version" | "-V") => {
                println!("invid-bot {version}");
                return ExitCode::SUCCESS;
            }
            Some("--about") => {
                println!("invid-bot {version} helper\n{ABOUT}");
                return ExitCode::SUCCESS;
            }
            Some("--help" | "-h") => {
                println!("{}", config::HELP);
                return ExitCode::SUCCESS;
            }
            _ => {}
        }
    }
    let ended = config::load(args, |name| std::env::var_os(name)).and_then(run::run);
    let code = match ended {
        Ok(()) => Exit::Stopped,
        Err(End(code, why)) => {
            say!("{why}");
            code
        }
    };
    ExitCode::from(code as u8)
}
