use invid_update::Kind;
use std::{
    env, fs,
    io::{self, Read},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [kind, version, path] = args.as_slice() else {
        return Err("Expected package kind, version and path".into());
    };
    let kind = Kind::named(kind).ok_or("Unknown package kind")?;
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
    let data = read(path, 512 * 1024 * 1024)?;
    if !kind.verify(&data, std::str::from_utf8(&sig)?, version) {
        return Err("Package signature, signed version or platform mismatch".into());
    }
    Ok(())
}
