//! The installed desktop's stable feed. The publishing scripts determine
//! the host and immutable artifact names. The artifact and release metadata
//! are authenticated independently of HTTPS by the bridge signing key.
use super::{Package, decode, is_release, pinned_key};
use http_body_util::{BodyExt, Empty};
use hyper::{
    Request, StatusCode,
    body::{Bytes, Incoming},
    client::conn::http1,
    header,
};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{net::TcpStream, runtime::Builder, time::timeout};
use tokio_rustls::TlsConnector;

const HOST: &str = "updates.invid.au";
const ORIGIN: &str = "https://updates.invid.au";
const CHECK_TIMEOUT: Duration = Duration::from_secs(8);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const MANIFEST_MAX: u64 = 128 * 1024;
const SIGNATURE_MAX: usize = 16 * 1024;
const ARTIFACT_MAX: u64 = 512 * 1024 * 1024;
pub const STAGE_PREFIX: &str = "invid-update-";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Network,
    Manifest,
    Artifact,
    Signature,
    Storage,
}

#[derive(Debug)]
pub struct Release {
    version: String,
    path: String,
    digest: String,
    signature: String,
    package: Package,
}

impl Package {
    fn prefix(self) -> &'static str {
        match self {
            Self::Windows => "windows-x64",
            _ => "linux-x64",
        }
    }

    fn published_suffix(self) -> &'static str {
        match self {
            Self::Windows => "setup.exe",
            Self::Deb => "amd64.deb",
            Self::Rpm => "x86_64.rpm",
            Self::AppImage => "x86_64.AppImage",
        }
    }

    pub fn staging_name(self) -> &'static str {
        match self {
            Self::Windows => "update-setup.exe",
            Self::Deb => "update.deb",
            Self::Rpm => "update.rpm",
            Self::AppImage => "update.AppImage",
        }
    }
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    platforms: Platforms,
}

#[derive(Deserialize)]
struct Platforms {
    #[serde(rename = "windows-x86_64")]
    windows: Option<Asset>,
    #[serde(rename = "linux-x86_64-deb")]
    deb: Option<Asset>,
    #[serde(rename = "linux-x86_64-rpm")]
    rpm: Option<Asset>,
    #[serde(rename = "linux-x86_64-appimage")]
    appimage: Option<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    url: String,
    signature: String,
}

fn stable(version: &str) -> Option<[u64; 3]> {
    let mut parts = version.split('.');
    let mut result = [0; 3];
    for field in &mut result {
        let part = parts.next()?;
        if part.is_empty()
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        *field = part.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

fn parse(bytes: &[u8], installed: &str, package: Package) -> Result<Option<Release>, Failure> {
    let manifest: Manifest = serde_json::from_slice(bytes).map_err(|_| Failure::Manifest)?;
    let candidate = stable(&manifest.version).ok_or(Failure::Manifest)?;
    if candidate <= stable(installed).ok_or(Failure::Manifest)? {
        return Ok(None);
    }
    let asset = match package {
        Package::Windows => manifest.platforms.windows,
        Package::Deb => manifest.platforms.deb,
        Package::Rpm => manifest.platforms.rpm,
        Package::AppImage => manifest.platforms.appimage,
    }
    .ok_or(Failure::Manifest)?;
    let path = asset.url.strip_prefix(ORIGIN).ok_or(Failure::Manifest)?;
    let prefix = format!("/{}/{}/InvidDesktop-", package.prefix(), manifest.version);
    let suffix = format!("-{}", package.published_suffix());
    let digest = path
        .strip_prefix(&prefix)
        .and_then(|path| path.strip_suffix(&suffix))
        .filter(|hash| {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or(Failure::Manifest)?;
    if asset.signature.is_empty() || asset.signature.len() > SIGNATURE_MAX {
        return Err(Failure::Manifest);
    }
    Ok(Some(Release {
        version: manifest.version,
        path: path.into(),
        digest: digest.into(),
        signature: asset.signature,
        package,
    }))
}

/// Read only the stable feed for this installation. The eight second deadline
/// includes DNS, TLS, headers and the full body.
pub fn check(installed: &str, package: Package) -> Result<Option<Release>, Failure> {
    let path = format!("/{}/stable-v1.json", package.prefix());
    let bytes = run(CHECK_TIMEOUT, async {
        let (status, declared, mut body, _connection) =
            request(&path, "application/json", MANIFEST_MAX).await?;
        if status == StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        receive(&mut body, declared, MANIFEST_MAX, |chunk, _| {
            bytes.extend_from_slice(chunk);
            Ok(())
        })
        .await?;
        Ok(Some(bytes))
    })?;
    bytes
        .map(|bytes| parse(&bytes, installed, package))
        .transpose()
        .map(Option::flatten)
}

impl Release {
    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn download(self, mut progress: impl FnMut(u64, Option<u64>)) -> Result<Staged, Failure> {
        let directory =
            staging_directory(&std::env::temp_dir(), STAGE_PREFIX).map_err(|_| Failure::Storage)?;
        let path = directory.path().join(self.package.staging_name());
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|_| Failure::Storage)?;
        let length = run(DOWNLOAD_TIMEOUT, async {
            let (status, declared, mut body, _connection) =
                request(&self.path, "application/octet-stream", ARTIFACT_MAX).await?;
            if status != StatusCode::OK {
                return Err(Failure::Artifact);
            }
            progress(0, declared);
            receive(&mut body, declared, ARTIFACT_MAX, |chunk, received| {
                file.write_all(chunk).map_err(|_| Failure::Storage)?;
                progress(received, declared);
                Ok(())
            })
            .await
        })?;
        file.sync_all().map_err(|_| Failure::Storage)?;
        drop(file);
        let staged = Staged {
            release: self,
            directory,
            length,
        };
        staged.verify_file(&path)?;
        Ok(staged)
    }
}

pub fn staging_directory(parent: &Path, prefix: &str) -> io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    let parent = parent.canonicalize()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        let uid = rustix::process::geteuid().as_raw();
        for ancestor in parent.ancestors() {
            let meta = ancestor.metadata()?;
            // Only the owner can rename our directory in a sticky parent.
            let shared_without_sticky = meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0;
            if !meta.is_dir() || (meta.uid() != uid && meta.uid() != 0) || shared_without_sticky {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
    }
    builder.tempdir_in(parent)
}

pub struct Staged {
    release: Release,
    directory: TempDir,
    length: u64,
}

impl Staged {
    pub fn path(&self) -> std::path::PathBuf {
        self.directory
            .path()
            .join(self.release.package.staging_name())
    }

    /// Recheck the file to be installed, including a copy staged beside the
    /// installed AppImage when the temporary directory is on another volume.
    pub fn verify_file(&self, path: &Path) -> Result<(), Failure> {
        let release = &self.release;
        let metadata = path.symlink_metadata().map_err(|_| Failure::Storage)?;
        if !metadata.is_file() || metadata.len() != self.length {
            return Err(Failure::Artifact);
        }
        let file = File::open(path).map_err(|_| Failure::Storage)?;
        if file.metadata().map_err(|_| Failure::Storage)?.len() != self.length {
            return Err(Failure::Artifact);
        }
        let key = pinned_key(release.package).ok_or(Failure::Signature)?;
        verify_reader(
            file,
            self.length,
            &release.signature,
            &release.version,
            release.package.suffix(),
            &key,
            &release.digest,
        )
    }

    /// Windows Setup is still using the file when this process exits.
    #[cfg(windows)]
    pub fn keep(self) {
        let _ = self.directory.keep();
    }
}

fn verify_reader(
    mut file: impl Read,
    length: u64,
    signature: &str,
    version: &str,
    suffix: &str,
    key: &str,
    expected_digest: &str,
) -> Result<(), Failure> {
    let (public, sig) = decode(signature, key).ok_or(Failure::Signature)?;
    if !is_release(&sig, version, suffix) {
        return Err(Failure::Signature);
    }
    // Published Tauri signatures use Minisign's prehashed mode.
    let mut verifier = public.verify_stream(&sig).map_err(|_| Failure::Signature)?;
    let mut sha = Sha256::new();
    let mut received = 0;
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|_| Failure::Storage)?;
        if count == 0 {
            break;
        }
        received = bounded(received, count, Some(length), ARTIFACT_MAX)?;
        verifier.update(&buffer[..count]);
        sha.update(&buffer[..count]);
    }
    complete(received, Some(length))?;
    if format!("{:x}", sha.finalize()) != expected_digest {
        return Err(Failure::Signature);
    }
    verifier.finalize().map_err(|_| Failure::Signature)
}

fn run<T>(deadline: Duration, job: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    let runtime = Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Failure::Network)?;
    let result = runtime.block_on(async { timeout(deadline, job).await });
    // A DNS lookup or OS trust-store read may still own a blocking thread.
    runtime.shutdown_background();
    result.map_err(|_| Failure::Network)?
}

struct Connection(tokio::task::JoinHandle<Result<(), hyper::Error>>);

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn request(
    path: &str,
    accept: &str,
    limit: u64,
) -> Result<(StatusCode, Option<u64>, Incoming, Connection), Failure> {
    let certificates = tokio::task::spawn_blocking(rustls_native_certs::load_native_certs)
        .await
        .map_err(|_| Failure::Network)?;
    let mut roots = rustls::RootCertStore::empty();
    roots.add_parsable_certificates(certificates.certs);
    if roots.is_empty() {
        return Err(Failure::Network);
    }
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| Failure::Network)?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let socket = TcpStream::connect((HOST, 443))
        .await
        .map_err(|_| Failure::Network)?;
    let tls = TlsConnector::from(Arc::new(config))
        .connect(HOST.try_into().map_err(|_| Failure::Network)?, socket)
        .await
        .map_err(|_| Failure::Network)?;
    let (mut sender, connection) = http1::Builder::new()
        .max_headers(64)
        .max_buf_size(16384)
        .handshake(TokioIo::new(tls))
        .await
        .map_err(|_| Failure::Network)?;
    let connection = Connection(tokio::spawn(connection));
    let request = Request::get(path)
        .header(header::HOST, HOST)
        .header(header::USER_AGENT, "Invid Desktop native updater")
        .header(header::ACCEPT, accept)
        .header(header::ACCEPT_ENCODING, "identity")
        .header(header::CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|_| Failure::Network)?;
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| Failure::Network)?;
    let status = response.status();
    // Do not follow redirects or accept partial and encoded representations.
    if status != StatusCode::OK && status != StatusCode::NO_CONTENT {
        return Err(Failure::Network);
    }
    if response
        .headers()
        .get(header::CONTENT_ENCODING)
        .is_some_and(|value| value != "identity")
    {
        return Err(Failure::Artifact);
    }
    let declared = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .map(|value| {
            value
                .to_str()
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|&length| length > 0 && length <= limit)
                .ok_or(Failure::Artifact)
        })
        .transpose()?;
    Ok((status, declared, response.into_body(), connection))
}

async fn receive(
    body: &mut Incoming,
    declared: Option<u64>,
    limit: u64,
    mut consume: impl FnMut(&[u8], u64) -> Result<(), Failure>,
) -> Result<u64, Failure> {
    let mut received = 0;
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| Failure::Artifact)?;
        if let Ok(data) = frame.into_data() {
            received = bounded(received, data.len(), declared, limit)?;
            consume(&data, received)?;
        }
    }
    complete(received, declared)?;
    Ok(received)
}

fn bounded(received: u64, count: usize, declared: Option<u64>, limit: u64) -> Result<u64, Failure> {
    received
        .checked_add(count as u64)
        .filter(|&next| next <= limit && declared.is_none_or(|length| next <= length))
        .ok_or(Failure::Artifact)
}

fn complete(received: u64, declared: Option<u64>) -> Result<(), Failure> {
    if received == 0 || declared.is_some_and(|length| length != received) {
        return Err(Failure::Artifact);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(version: &str, kind: &str, url: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "version": version,
            "platforms": { (kind): { "url": url, "signature": "a" } },
        }))
        .unwrap()
    }

    #[test]
    fn matches_each_published_platform_and_uses_numeric_versions() {
        for (package, platform) in [
            (Package::Windows, "windows-x86_64"),
            (Package::Deb, "linux-x86_64-deb"),
            (Package::Rpm, "linux-x86_64-rpm"),
            (Package::AppImage, "linux-x86_64-appimage"),
        ] {
            let url = format!(
                "{ORIGIN}/{}/1.10.0/InvidDesktop-{}-{}",
                package.prefix(),
                "a".repeat(64),
                package.published_suffix(),
            );
            let manifest = fixture("1.10.0", platform, &url);
            assert!(parse(&manifest, "1.9.0", package).unwrap().is_some());
            assert!(parse(&manifest, "1.10.0", package).unwrap().is_none());
            assert!(parse(&manifest, "1.10.1", package).unwrap().is_none());
            assert!(parse(&fixture("1.10.0", "linux-x86_64", &url), "1.9.0", package).is_err());
        }
        for version in [
            "1.2",
            "01.2.3",
            "1.2.3.4",
            "1.2.3-rc.1",
            "1.2.3+ci",
            "v1.2.3",
            "1.+2.3",
        ] {
            assert!(stable(version).is_none(), "{version}");
        }
    }

    #[test]
    fn rejects_artifacts_outside_the_immutable_published_paths() {
        let url = format!(
            "{ORIGIN}/linux-x64/1.2.0/InvidDesktop-{}-amd64.deb",
            "a".repeat(64)
        );
        let parse_deb = |url: &str| {
            parse(
                &fixture("1.2.0", "linux-x86_64-deb", url),
                "1.1.0",
                Package::Deb,
            )
        };
        assert!(parse_deb(&url).is_ok());
        for rejected in [
            url.replace("https://", "http://"),
            url.replace("invid.au", "invid.au.evil.invalid"),
            url.replace("invid.au", "invid.au:443"),
            url.replace("invid.au", "invid.au@evil.invalid"),
            url.replace("invid.au", "invid.au."),
            url.replace("linux-x64", "windows-x64"),
            url.replace("1.2.0", "1.3.0"),
            url.replace("1.2.0", "1.2.0/../1.2.0"),
            url.replace("InvidDesktop", "%49nvidDesktop"),
            url.replace("amd64.deb", "x86_64.rpm"),
            format!("{url}?cache=1"),
            format!("{url}#fragment"),
        ] {
            assert!(parse_deb(&rejected).is_err(), "{rejected}");
        }
    }

    #[test]
    fn length_limits_cover_short_empty_oversize_and_overflow() {
        assert_eq!(bounded(4, 2, None, 6), Ok(6));
        assert!(bounded(4, 2, Some(5), 6).is_err());
        assert!(bounded(4, 3, None, 6).is_err());
        assert!(bounded(u64::MAX, 1, None, u64::MAX).is_err());
        assert!(complete(0, None).is_err());
        assert!(complete(4, Some(6)).is_err());
        assert_eq!(complete(6, Some(6)), Ok(()));
    }

    #[test]
    fn stream_authenticates_bytes_digest_version_and_platform() {
        let data = b"bridge fixture";
        let signature = include_str!("../fixtures/fixture.deb.sig");
        let key = include_str!("../fixtures/test.pub");
        let digest = format!("{:x}", Sha256::digest(data));
        let verify = |bytes: &[u8], version, suffix, hash| {
            verify_reader(
                bytes,
                data.len() as u64,
                signature,
                version,
                suffix,
                key,
                hash,
            )
        };
        assert_eq!(verify(data, "1.0.0", ".deb", &digest), Ok(()));
        assert!(verify(data, "1.0.1", ".deb", &digest).is_err());
        assert!(verify(data, "1.0.0", ".rpm", &digest).is_err());
        assert!(verify(data, "1.0.0", ".deb", "").is_err());
        assert!(verify(&data[..5], "1.0.0", ".deb", &digest).is_err());
        let changed = b"bridge tamper!";
        let tampered_digest = format!("{:x}", Sha256::digest(changed));
        assert_eq!(
            verify(changed, "1.0.0", ".deb", &tampered_digest),
            Err(Failure::Signature)
        );
    }
}
