// `devices`: the systems with native audio, keyring and capture code
// (invid-devices): Windows and Linux. Elsewhere the engine builds without them.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(devices)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os == "windows" || os == "linux" {
        println!("cargo::rustc-cfg=devices");
    }
}
