//! Make a synthetic handoff under a new directory in a disposable keyring.
#![forbid(unsafe_code)]
use invid_engine::handoff;
use std::{env, fs, io, path::PathBuf};

fn main() -> io::Result<()> {
    let dir = PathBuf::from(env::args_os().nth(1).ok_or(io::ErrorKind::InvalidInput)?);
    let mut server =
        serde_json::json!({"name":"Test voice server","host":"voice.invalid","port":9987});
    if let Ok(pin) = env::var("INVID_TEST_LOOPBACK_PIN") {
        server["host"] = "127.0.0.1".into();
        server["pin"] = pin.into();
    }
    // A local test server on another port, and the identity saved for it.
    if let Some(port) = env::var("INVID_TEST_LOOPBACK_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
    {
        server["port"] = port.into();
    }
    if let Ok(id) = env::var("INVID_TEST_SERVER_ID") {
        server["serverId"] = id.into();
    }
    let mut data = serde_json::to_vec(&serde_json::json!({
        "schema":1, "source":"1.0.0",
        "preferences":{"invid.voice.servers":serde_json::json!([server]).to_string()},
        "records":[], "packs":[]
    }))?;
    fs::create_dir(&dir)?;
    fs::write(dir.join(handoff::FILE), handoff::seal(&mut data)?)
}
