//! Cisco's OpenH264 for screen share video on Linux, as the WebView app gets
//! it (src-tauri/src/video_codec.rs): Cisco pays the H.264 patent royalties
//! for the binary it publishes as long as each computer downloads it from
//! Cisco, so it is fetched the first time a share is watched or started,
//! never shipped. Pinned to one release and checked by SHA-256 before and
//! after unpacking (the engine checks it again before loading it), then kept
//! in the app's data folder. Windows decodes with the system's codec.
use std::path::{Path, PathBuf};

#[cfg(target_os = "linux")]
const FILE: &str = "libopenh264-2.7.0-linux64.8.so";
#[cfg(target_os = "linux")]
const HOST: &str = "ciscobinary.openh264.org";
#[cfg(target_os = "linux")]
const PATH: &str = "/libopenh264-2.7.0-linux64.8.so.bz2";
#[cfg(target_os = "linux")]
const PACKED_SHA256: &str = "44ad0dd2c5af2bac84d26f89f2eb4e268708b8739323d15d33837f7221ce4980";
#[cfg(target_os = "linux")]
const SHA256: &str = "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3";
/// The library is about 1.6 MB; anything far larger isn't it.
#[cfg(target_os = "linux")]
const LIMIT: usize = 8 * 1024 * 1024;

/// Where the codec is kept: beside the profile, or in the app's data folder.
pub(crate) fn folder(profile: Option<&Path>) -> Option<PathBuf> {
    match profile {
        Some(root) => Some(root.join("openh264")),
        None => dirs::data_dir()
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join("au.invid.desktop").join("openh264")),
    }
}

/// Where `prepare` keeps the checked library in `folder` (Linux).
#[cfg(target_os = "linux")]
pub(crate) fn library(folder: &Path) -> PathBuf {
    folder.join(FILE)
}

/// Whether the engine can encode and decode share video now.
pub fn ready() -> bool {
    #[cfg(target_os = "linux")]
    return invid_engine::video::codec_ready();
    #[cfg(not(target_os = "linux"))]
    true
}

/// Makes the codec ready: the kept copy when it checks out, otherwise a new
/// download from Cisco. Calls wait for one another, so it downloads once.
pub(crate) async fn prepare(folder: Option<PathBuf>) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        if ready() {
            return Ok(());
        }
        let _turn = ONE_AT_A_TIME.lock().await;
        if ready() {
            return Ok(());
        }
        let folder = folder.ok_or("There is no folder to keep the video codec in.")?;
        let path = folder.join(FILE);
        let kept = path.clone();
        let checked = tokio::task::spawn_blocking(move || {
            std::fs::read(&kept).is_ok_and(|bytes| hex(&bytes) == SHA256)
        })
        .await
        .unwrap_or(false);
        if !checked {
            download(&folder, &path)
                .await
                .map_err(|error| format!("Couldn't get the video codec from Cisco: {error}"))?;
        }
        invid_engine::video::set_codec_library(path);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = folder;
    Ok(())
}

#[cfg(target_os = "linux")]
fn hex(bytes: &[u8]) -> String {
    aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Checks what was downloaded and unpacks it: the library, or why not.
#[cfg(target_os = "linux")]
fn unpack(packed: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read;
    if packed.len() > LIMIT || hex(packed) != PACKED_SHA256 {
        return Err("the download didn't match Cisco's published file".into());
    }
    let mut library = Vec::new();
    bzip2::read::BzDecoder::new(packed)
        .take(LIMIT as u64 + 1)
        .read_to_end(&mut library)
        .map_err(|e| e.to_string())?;
    if hex(&library) != SHA256 {
        return Err("the unpacked library didn't match Cisco's".into());
    }
    Ok(library)
}

#[cfg(target_os = "linux")]
async fn download(folder: &Path, path: &Path) -> Result<(), String> {
    use http_body_util::{BodyExt, Empty, Limited};
    use hyper::{Request, body::Bytes, client::conn::http1};
    use hyper_util::rt::TokioIo;
    use std::{sync::Arc, time::Duration};
    let fetch = async {
        let roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let tcp = tokio::net::TcpStream::connect((HOST, 443))
            .await
            .map_err(|e| e.to_string())?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(HOST.try_into().map_err(|_| "invalid host")?, tcp)
            .await
            .map_err(|e| e.to_string())?;
        let (mut tx, conn) = http1::Builder::new()
            .handshake(TokioIo::new(tls))
            .await
            .map_err(|e| e.to_string())?;
        let driver = tokio::spawn(conn);
        let request = Request::get(PATH)
            .header("Host", HOST)
            .header("Connection", "close")
            .body(Empty::<Bytes>::new())
            .map_err(|e| e.to_string())?;
        let reply = tx.send_request(request).await.map_err(|e| e.to_string());
        let result = async {
            let reply = reply?;
            if !reply.status().is_success() {
                return Err(format!("the server answered {}", reply.status()));
            }
            Ok(Limited::new(reply.into_body(), LIMIT)
                .collect()
                .await
                .map_err(|e| e.to_string())?
                .to_bytes())
        }
        .await;
        driver.abort();
        result
    };
    let packed = tokio::time::timeout(Duration::from_secs(60), fetch)
        .await
        .map_err(|_| "the download timed out".to_string())??;
    let (folder, path) = (folder.to_owned(), path.to_owned());
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let library = unpack(&packed)?;
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        // Written beside it, then renamed: never a half-written library.
        let partial = folder.join(format!("{FILE}.partial"));
        std::fs::write(&partial, &library).map_err(|e| e.to_string())?;
        std::fs::rename(&partial, &path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn only_cisco_s_file_unpacks() {
        assert!(unpack(b"not the codec").is_err());
        assert!(unpack(&vec![0; LIMIT + 1]).is_err());
    }

    #[test]
    fn the_codec_is_kept_beside_the_profile() {
        let root = Path::new("/profile");
        assert_eq!(folder(Some(root)), Some(root.join("openh264")));
    }
}
