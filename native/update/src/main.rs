use invid_update::{Bot, Package, verify, verify_bot};
use std::{
    env, fs,
    io::{self, Read},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [kind, version, path] = args.as_slice() else {
        return Err("Expected package kind, version and path".into());
    };
    fn read(path: &str, max: u64) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(max + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > max {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(bytes)
    }
    let sig = read(&format!("{path}.sig"), 16384)?;
    let sig = std::str::from_utf8(&sig)?;
    let data = read(path, 512 * 1024 * 1024)?;
    let verified = match kind.as_str() {
        "windows" => verify(&data, sig, version, Package::Windows),
        "appimage" => verify(&data, sig, version, Package::AppImage),
        "deb" => verify(&data, sig, version, Package::Deb),
        "rpm" => verify(&data, sig, version, Package::Rpm),
        "bot-linux" => verify_bot(&data, sig, version, Bot::Linux),
        "bot-windows" => verify_bot(&data, sig, version, Bot::Windows),
        _ => return Err("Unknown package kind".into()),
    };
    if !verified {
        return Err("Package signature, signed version or platform mismatch".into());
    }
    Ok(())
}
