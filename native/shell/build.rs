//! Embeds everything under assets/ (fonts, icons, brand, sound) as a sorted
//! path table for src/assets.rs, and the Windows program's icon.
use std::{env, fs, path::Path};

fn walk(dir: &Path, root: &Path, files: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("assets folder")
        .map(|e| e.expect("asset entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(&path, root, files);
        } else {
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .expect("UTF-8 asset path");
            files.push(relative.replace('\\', "/"));
        }
    }
}

fn main() {
    // Icon 1 is the one GPUI gives its windows; Windows shows it for the
    // program, its shortcuts and the taskbar.
    println!("cargo:rerun-if-changed=windows.rc");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");
    embed_resource::compile("windows.rc", embed_resource::NONE)
        .manifest_required()
        .expect("the Windows icon");
    let manifest = env::var("CARGO_MANIFEST_DIR").unwrap();
    let root = Path::new(&manifest).join("assets");
    println!("cargo:rerun-if-changed={}", root.display());
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    files.sort();
    let mut table = String::from("pub(crate) static FILES: &[(&str, &[u8])] = &[\n");
    for file in &files {
        let full = root.join(file);
        println!("cargo:rerun-if-changed={}", full.display());
        table.push_str(&format!(
            "    ({file:?}, include_bytes!({:?})),\n",
            full.to_str().unwrap()
        ));
    }
    table.push_str("];\n");
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("assets.rs");
    fs::write(out, table).unwrap();
}
