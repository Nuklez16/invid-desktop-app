//! Builds the setup file: `invid-setup-pack SETUP_PROGRAM APP OUTPUT`.
//! The output is unpacked again and compared before it is kept.
use invid_setup::engine::package::{self, Contents};
use std::{env, fs, process::ExitCode};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [stub, app, output] = args.as_slice() else {
        eprintln!("Usage: invid-setup-pack SETUP_PROGRAM APP OUTPUT");
        return ExitCode::from(2);
    };
    let result = (|| -> Result<u64, String> {
        let stub = fs::read(stub).map_err(|e| format!("setup program: {e}"))?;
        let app = fs::read(app).map_err(|e| format!("app: {e}"))?;
        let file = package::pack(&stub, &app).map_err(|e| e.to_string())?;
        let Contents::Setup(payload) = package::inspect(&file) else {
            return Err("the packed file failed its check".into());
        };
        let mut unpacked = Vec::new();
        package::unpack(&file, &payload, &mut unpacked, &mut |_| {}).map_err(|e| e.to_string())?;
        if unpacked != app || file[..payload.stub] != stub[..] {
            return Err("the packed file does not unpack to its inputs".into());
        }
        fs::write(output, &file).map_err(|e| format!("output: {e}"))?;
        Ok(file.len() as u64)
    })();
    match result {
        Ok(len) => {
            println!("Packed {len} bytes.");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("invid-setup-pack: {e}");
            ExitCode::FAILURE
        }
    }
}
