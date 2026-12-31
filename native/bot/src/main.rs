//! The bot helper. A placeholder until the helper itself is written: the
//! release tooling already knows how to build, check and sign this program.
//!
//! What the release needs from the real helper (`scripts/release/bot.py`), with
//! no configuration, network or state folder:
//! - `invid-bot --version` prints exactly `invid-bot X.Y.Z` and succeeds.
//! - `invid-bot --about` succeeds, and its first line is `invid-bot X.Y.Z helper`.
//!
//! This placeholder must NOT answer `--about`: that is what keeps it from being
//! released. Add the flag only with the working helper.
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args == ["--version"] {
        println!("invid-bot {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    eprintln!("Usage: invid-bot --version");
    ExitCode::from(2)
}
