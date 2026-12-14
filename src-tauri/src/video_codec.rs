//! Cisco's OpenH264 for screen share video on Linux (engine/devices'
//! video_linux.rs). Cisco pays the H.264 patent royalties for the binary it
//! publishes, as long as each user's computer downloads it from Cisco; so
//! the app fetches it the first time a share is watched or started, rather
//! than shipping it. Pinned to one release and checked by SHA-256 before and
//! after unpacking, then kept in the app's data folder.
//!
//! The settings and the licences name it: "OpenH264 Video Codec provided by
//! Cisco Systems, Inc."
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};
use tauri::{AppHandle, Manager};
use tokio::sync::Mutex;

const FILE: &str = "libopenh264-2.7.0-linux64.8.so";
const URL: &str = "https://ciscobinary.openh264.org/libopenh264-2.7.0-linux64.8.so.bz2";
const PACKED_SHA256: &str = "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980";
const SHA256: &str = "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3";
/// The library is about 1.6 MB; anything far larger isn't it.
const LIMIT: usize = 8 * 1024 * 1024;

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn checked(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|bytes| hex(&bytes) == SHA256)
}

/// Makes the codec ready: the kept copy when it checks out, otherwise a new
/// download from Cisco. Calls wait for one another, so it downloads once.
#[tauri::command]
pub async fn voice_video_codec(app: AppHandle) -> Result<(), String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());
    if invid_engine::video::codec_ready() {
        return Ok(());
    }
    let _turn = ONE_AT_A_TIME.lock().await;
    if invid_engine::video::codec_ready() {
        return Ok(());
    }
    let folder = app.path().app_data_dir().map_err(|e| e.to_string())?.join("openh264");
    let path = folder.join(FILE);
    let kept = path.clone();
    if !tokio::task::spawn_blocking(move || checked(&kept)).await.unwrap_or(false) {
        download(&folder, &path).await.map_err(|error| format!("Couldn't get the video codec from Cisco: {error}"))?;
    }
    invid_engine::video::set_codec_library(path);
    Ok(())
}

async fn download(folder: &Path, path: &Path) -> Result<(), String> {
    let response = tauri_plugin_http::reqwest::get(URL).await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("the server answered {}", response.status()));
    }
    let packed = response.bytes().await.map_err(|e| e.to_string())?;
    if packed.len() > LIMIT || hex(&packed) != PACKED_SHA256 {
        return Err("the download didn't match Cisco's published file".into());
    }
    let (folder, path) = (folder.to_owned(), path.to_owned());
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut library = Vec::new();
        bzip2::read::BzDecoder::new(&packed[..])
            .take(LIMIT as u64 + 1)
            .read_to_end(&mut library)
            .map_err(|e| e.to_string())?;
        if hex(&library) != SHA256 {
            return Err("the unpacked library didn't match Cisco's".into());
        }
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        // Written beside it, then renamed: never a half-written library.
        let partial = folder.join(format!("{FILE}.partial"));
        std::fs::write(&partial, &library).map_err(|e| e.to_string())?;
        std::fs::rename(&partial, &path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
