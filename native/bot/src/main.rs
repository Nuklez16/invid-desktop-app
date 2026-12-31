//! The bot helper. A placeholder until the helper itself is written: the
//! release tooling builds, signs and checks this program already.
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
