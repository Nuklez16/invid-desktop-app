use invid_update::{Package, verify};
use std::{
    env, fs,
    io::{self, Read},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [kind, version, path] = args.as_slice() else {
        return Err("Expected package kind, version and path".into());
    };
    let package = match kind.as_str() {
        "windows" => Package::Windows,
        "appimage" => Package::AppImage,
        "deb" => Package::Deb,
        "rpm" => Package::Rpm,
        _ => return Err("Unknown package kind".into()),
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
    if !verify(
        &read(path, 512 * 1024 * 1024)?,
        std::str::from_utf8(&sig)?,
        version,
        package,
    ) {
        return Err("Package signature, signed version or platform mismatch".into());
    }
    Ok(())
}
