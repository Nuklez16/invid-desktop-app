//! Gives the Windows program the app's icon and its version details. GPUI
//! embeds the manifest in MSVC builds: per-monitor DPI awareness, and
//! asInvoker, which keeps Windows from elevating a program named "setup".
//! A second manifest would clash with it.
use std::{env, fs, path::Path};

fn main() {
    let icon =
        Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let mut numbers = version.split('.').map(|part| part.parse::<u16>().unwrap());
    let [major, minor, patch] = [(); 3].map(|()| numbers.next().unwrap());
    assert!(icon.is_file(), "the app icon");
    // Not canonicalised: Windows would add a `\\?\` prefix the resource
    // compiler doesn't read. Forward slashes need no escaping.
    let icon = icon.display().to_string().replace('\\', "/");
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Invid"
      VALUE "FileDescription", "Invid Desktop Setup"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "invid-setup"
      VALUE "OriginalFilename", "invid-setup.exe"
      VALUE "ProductName", "Invid Desktop"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let path = Path::new(&env::var("OUT_DIR").unwrap()).join("setup.rc");
    fs::write(&path, rc).unwrap();
    embed_resource::compile(&path, embed_resource::NONE)
        .manifest_required()
        .expect("the Windows resources");
}
