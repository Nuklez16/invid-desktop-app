fn main() {
    // `devices`: native voice (audio devices, the protected device key, the
    // microphone test) is built on Windows and Linux, as in the engine.
    println!("cargo::rustc-check-cfg=cfg(devices)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if os == "windows" || os == "linux" {
        println!("cargo::rustc-cfg=devices");
    }
    tauri_build::build()
}
