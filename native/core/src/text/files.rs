//! An attachment is opaque to the server. Its ID, key, IV and descriptive
//! fields travel together inside the signed message.
use super::{B64, Fail, Result, blocking, e2ee, fail};
use base64::Engine;
use hyper::{Request, body::Bytes};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::{Zeroize, Zeroizing};

pub(super) const LIMIT: usize = 64 * 1024 * 1024;
#[derive(Clone)]
pub(crate) struct Endpoint {
    host: String,
    port: u16,
    pin: [u8; 32],
    token: Zeroizing<String>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct File {
    pub id: String,
    key: String,
    iv: String,
    name: String,
    #[serde(rename = "type")]
    mime: String,
    kind: String,
    size: usize,
}

impl Drop for File {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

pub(super) fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

// Match the original client's supported media extensions and signatures.
fn media(path: &Path, data: &[u8]) -> Result<&'static str> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let at = |n: usize, tag: &[u8]| data.get(n..).is_some_and(|b| b.starts_with(tag));
    Ok(match ext.as_str() {
        "png" if at(0, b"\x89PNG\r\n\x1a\n") => "image/png",
        "jpg" | "jpeg" if at(0, b"\xff\xd8\xff") => "image/jpeg",
        "gif" if at(0, b"GIF87a") || at(0, b"GIF89a") => "image/gif",
        "webp" if at(0, b"RIFF") && at(8, b"WEBP") => "image/webp",
        "mp4" if at(4, b"ftyp") => "video/mp4",
        "webm" if at(0, b"\x1a\x45\xdf\xa3") => "video/webm",
        "m4a" if at(4, b"ftyp") => "audio/mp4",
        "mp3" if at(0, b"ID3") || matches!(data,[255,n,..] if n & 0xe0==0xe0) => "audio/mpeg",
        "opus" | "ogg" if at(0, b"OggS") => "audio/ogg",
        "wav" if at(0, b"RIFF") && at(8, b"WAVE") => "audio/wav",
        _ => {
            return fail(
                "Choose a supported image, video or sound with a matching file extension.",
            );
        }
    })
}

fn prepare(path: PathBuf) -> Result<(File, Vec<u8>)> {
    let read = || Fail("Cannot read this file.".into());
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| s.len() <= 255 && !s.chars().any(char::is_control))
        .ok_or_else(read)?;
    if !path.is_file() {
        return Err(read());
    }
    let file = std::fs::File::open(&path).map_err(|_| read())?;
    let mut data = Zeroizing::new(Vec::new());
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| read())?;
    if data.len() > LIMIT {
        return fail("Attachments are limited to 64 MiB each.");
    }
    let mime = media(&path, &data)?;
    let key = Zeroizing::new(e2ee::random::<32>()?);
    let iv = e2ee::random::<12>()?;
    let ciphertext = e2ee::encrypt(&key, iv, &data, b"")?;
    Ok((
        File {
            id: String::new(),
            key: B64.encode(*key),
            iv: B64.encode(iv),
            name: name.to_owned(),
            mime: mime.into(),
            kind: mime.split('/').next().unwrap().into(),
            size: data.len(),
        },
        ciphertext,
    ))
}

fn save(file: File, bytes: Bytes, path: PathBuf) -> Result<()> {
    let key = Zeroizing::new(e2ee::unb64(&file.key, Some(32))?);
    let iv = e2ee::unb64(&file.iv, Some(12))?;
    let plain = e2ee::decrypt(key.as_slice().try_into().unwrap(), &iv, &bytes, b"")?;
    if plain.len() != file.size || !media(&path, &plain)?.starts_with(&format!("{}/", file.kind)) {
        return fail("The attachment does not match its description.");
    }
    save_new(&plain, path)
}

pub(super) fn save_new(plain: &[u8], path: PathBuf) -> Result<()> {
    let write = || Fail("Cannot save here. Choose a new file name.".into());
    let dir = path.parent().ok_or_else(write)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| write())?;
    tmp.write_all(plain)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| write())?;
    tmp.persist_noclobber(path).map_err(|_| write())?;
    Ok(())
}

impl Endpoint {
    pub(crate) fn new(host: String, port: u16, pin: [u8; 32], token: Zeroizing<String>) -> Self {
        Self {
            host,
            port,
            pin,
            token,
        }
    }
    pub(super) async fn request(
        &self,
        builder: hyper::http::request::Builder,
        data: Bytes,
        limit: usize,
    ) -> Result<Bytes> {
        let builder = builder.header("Authorization", format!("Bearer {}", self.token.as_str()));
        let job =
            crate::discovery::http(&self.host, self.port, Some(self.pin), builder, data, limit);
        match tokio::time::timeout(Duration::from_secs(120), job).await {
            Ok(Ok((status, bytes, ..))) if status.is_success() => Ok(bytes),
            _ => fail("The file transfer failed."),
        }
    }
    pub(super) async fn upload(&self, channel: &str, paths: Vec<PathBuf>) -> Result<Vec<File>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        if !valid_id(channel) || paths.len() > 4 {
            return fail("Choose up to four attachments.");
        }
        let mut files = Vec::new();
        for path in paths {
            let (mut file, ct) = blocking(move || prepare(path)).await??;
            let size = ct.len();
            let req = Request::post(format!(
                "/api/attachments?channel={channel}&kind={}",
                file.kind
            ))
            .header("Content-Type", "application/octet-stream");
            let response = self.request(req, ct.into(), 65536).await?;
            let v: Value = serde_json::from_slice(&response)
                .map_err(|_| Fail("Invalid upload response.".into()))?;
            let meta = &v["attachment"];
            let id = meta["id"].as_str().unwrap_or_default();
            if v["ok"] != true || !valid_id(id) || meta["size"] != size || meta["kind"] != file.kind
            {
                return fail("The upload receipt does not match.");
            }
            file.id = id.to_owned();
            files.push(file);
        }
        Ok(files)
    }
    pub(super) async fn download(&self, file: File, path: PathBuf) -> Result<()> {
        if !valid_id(&file.id) || file.size > LIMIT {
            return fail("Invalid attachment or larger than 64 MiB.");
        }
        let req = Request::get(format!("/api/attachments/{}", file.id));
        let data = self.request(req, Bytes::new(), file.size + 16).await?;
        if data.len() != file.size + 16 {
            return fail("Incomplete attachment.");
        }
        blocking(move || save(file, data, path)).await?
    }
}

pub(super) fn verified(opened: &e2ee::Opened, message: &Value) -> Result<Vec<File>> {
    let files: Vec<File> = serde_json::from_str(&opened.descriptors)
        .map_err(|_| Fail("Invalid attachments.".into()))?;
    if !opened.signed
        || files.len() > 4
        || !message["attachments"].as_array().is_some_and(|rows| {
            rows.len() == files.len()
                && rows.iter().zip(&files).all(|(r, f)| {
                    valid_id(&f.id)
                        && r["id"] == f.id
                        && f.size <= LIMIT
                        && r["size"] == f.size + 16
                        && r["kind"] == f.kind
                        && matches!(f.kind.as_str(), "audio" | "image" | "video")
                })
        })
    {
        return fail("Cannot verify attachments.");
    }
    Ok(files)
}

// Avoid feeding remote file names, device paths or shell extensions to a file dialog.
pub(super) fn suggestion(file: &File) -> String {
    let ext = match file.mime.as_str() {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" => "ogg",
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/mp4" | "audio/x-m4a" => "m4a",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        _ => "bin",
    };
    format!("attachment.{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachments_authenticate_before_writing_and_never_replace() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("sample.gif");
        let out = dir.path().join("new.gif");
        std::fs::write(&input, b"GIF89a fixture").unwrap();
        let (file, mut bytes) = prepare(input.clone()).unwrap();
        assert_eq!(bytes.len(), file.size + 16);
        bytes[0] ^= 1;
        assert!(save(file, bytes.into(), out.clone()).is_err());
        assert!(!out.exists());
        let (file, bytes) = prepare(input.clone()).unwrap();
        std::fs::write(&out, b"keep this").unwrap();
        assert!(save(file, bytes.into(), out.clone()).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), b"keep this");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        std::fs::write(&input, b"not a GIF").unwrap();
        assert!(prepare(input).is_err());
        for id in ["", "../secret", "a?query", "a/b", "a%2Fb", "a#b"] {
            assert!(!valid_id(id));
        }
    }
}
