//! Embeds the NSIS installer and the facts setup needs about it. Everything
//! is read from the app's own sources so setup cannot drift from the build it
//! carries: the version from package.json, the product name and manufacturer
//! (the NSIS registry keys) from src-tauri/tauri.conf.json, the main binary
//! name from src-tauri/Cargo.toml and the sign-in argument from
//! src-tauri/src/lib.rs.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn fail(message: String) -> ! {
    panic!("\n\nInvid.au Setup build: {message}\n\n");
}

fn read(path: &Path) -> String {
    println!("cargo:rerun-if-changed={}", path.display());
    fs::read_to_string(path).unwrap_or_else(|error| fail(format!("cannot read {}: {error}", path.display())))
}

fn json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&read(path)).unwrap_or_else(|error| fail(format!("{} is not valid JSON: {error}", path.display())))
}

fn required_env(name: &str, help: &str) -> String {
    println!("cargo:rerun-if-env-changed={name}");
    env::var(name).ok().filter(|value| !value.trim().is_empty()).unwrap_or_else(|| fail(format!("{name} is not set. {help}")))
}

fn main() {
    let crate_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let repo = crate_dir.join("../..");

    let version = json(&repo.join("package.json"))["version"]
        .as_str()
        .unwrap_or_else(|| fail("package.json has no version".into()))
        .to_string();

    let payload = required_env(
        "INVID_SETUP_PAYLOAD",
        "Point it at the NSIS installer built by `npm run tauri build -- --bundles nsis` \
         (src-tauri/target/<target>/release/bundle/nsis/Invid Desktop_<version>_x64-setup.exe).",
    );
    let payload = std::path::absolute(&payload).unwrap_or_else(|error| fail(format!("INVID_SETUP_PAYLOAD {payload}: {error}")));
    let payload_bytes = fs::metadata(&payload)
        .ok()
        .filter(|meta| meta.is_file() && meta.len() > 0)
        .unwrap_or_else(|| fail(format!("INVID_SETUP_PAYLOAD {} is missing or empty.", payload.display())))
        .len();
    let file_name = payload.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if !file_name.ends_with(&format!("_{version}_x64-setup.exe")) {
        fail(format!(
            "INVID_SETUP_PAYLOAD {file_name} is not the x64 NSIS installer for v{version} (package.json). \
             Build the installer from this checkout first."
        ));
    }
    println!("cargo:rerun-if-changed={}", payload.display());

    let installed_bytes: u64 = required_env(
        "INVID_SETUP_INSTALLED_BYTES",
        "Set it to the bytes a silent install of the payload leaves in its folder \
         (the Windows workflow measures this before building setup).",
    )
    .trim()
    .parse()
    .ok()
    .filter(|bytes| *bytes > 0)
    .unwrap_or_else(|| fail("INVID_SETUP_INSTALLED_BYTES must be a positive number of bytes.".into()));

    // The NSIS template's ${PRODUCTNAME} and ${MANUFACTURER}: the bundler uses
    // bundle.publisher, else the second part of the identifier.
    let app = json(&repo.join("src-tauri/tauri.conf.json"));
    let product = app["productName"].as_str().unwrap_or_else(|| fail("src-tauri/tauri.conf.json has no productName".into()));
    let identifier = app["identifier"].as_str().unwrap_or_else(|| fail("src-tauri/tauri.conf.json has no identifier".into()));
    let manufacturer = app["bundle"]["publisher"]
        .as_str()
        .unwrap_or_else(|| identifier.split('.').nth(1).unwrap_or(identifier));

    // ${MAINBINARYNAME}: mainBinaryName when set, else the Cargo package name.
    let main_binary = match app["mainBinaryName"].as_str() {
        Some(name) => name.to_string(),
        None => read(&repo.join("src-tauri/Cargo.toml"))
            .lines()
            .find_map(|line| line.trim().strip_prefix("name = \"").and_then(|rest| rest.strip_suffix('"')).map(str::to_string))
            .unwrap_or_else(|| fail("src-tauri/Cargo.toml has no package name".into())),
    };

    // The argument the app's autostart entry carries (`HIDDEN_ARG`).
    let hidden_arg = read(&repo.join("src-tauri/src/lib.rs"))
        .lines()
        .find_map(|line| line.trim().strip_prefix("const HIDDEN_ARG: &str = \"").and_then(|rest| rest.strip_suffix("\";")).map(str::to_string))
        .unwrap_or_else(|| fail("src-tauri/src/lib.rs no longer defines `const HIDDEN_ARG: &str = \"…\";`".into()));

    for (name, value) in [
        ("INVID_SETUP_PAYLOAD_PATH", payload.display().to_string()),
        ("INVID_PAYLOAD_BYTES", payload_bytes.to_string()),
        ("INVID_INSTALLED_BYTES", installed_bytes.to_string()),
        ("INVID_APP_VERSION", version),
        ("INVID_PRODUCT_NAME", product.to_string()),
        ("INVID_MANUFACTURER", manufacturer.to_string()),
        ("INVID_MAIN_BINARY", main_binary),
        ("INVID_HIDDEN_ARG", hidden_arg),
    ] {
        println!("cargo:rustc-env={name}={value}");
    }

    // Declares asInvoker: an executable named "setup" without it is elevated by
    // Windows installer detection, which would install for the wrong account.
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("setup.manifest"));
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows)).expect("failed to run tauri-build");
}
