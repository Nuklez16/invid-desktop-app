//! Two successive client processes attach to one listener, with one request in flight.
#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    use invid_core::ipc::{Listener, Session};
    use std::{env, io, path::Path, process::Command, time::Instant};
    const WARM: usize = 1000;
    const SAMPLES: usize = 10000;
    if let Some(path) = env::args_os().nth(1) {
        let mut session = Session::connect(Path::new(&path))?;
        let mut times = Vec::with_capacity(SAMPLES);
        for id in 0..WARM + SAMPLES {
            let begin = Instant::now();
            session.ping(id as u64)?;
            if id >= WARM {
                times.push(begin.elapsed().as_nanos())
            }
        }
        times.sort_unstable();
        println!(
            "round-trip ns, p50 {} p95 {} p99 {} max {}",
            times[4999], times[9499], times[9899], times[9999]
        );
        return Ok(());
    }
    let dir = env::var_os("XDG_RUNTIME_DIR").ok_or(io::ErrorKind::NotFound)?;
    let listener = Listener::bind(Path::new(&dir))?;
    for _ in 0..2 {
        let mut client = Command::new(env::current_exe()?)
            .arg(listener.path())
            .spawn()?;
        let mut session = listener.accept()?;
        for _ in 0..WARM + SAMPLES {
            let response = session.receive()?.reply()?;
            session.send(&response)?;
        }
        if !client.wait()?.success() {
            return Err(io::Error::other("client failed"));
        }
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("Linux socket benchmark only");
}
