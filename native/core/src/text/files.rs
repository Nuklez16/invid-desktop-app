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

/// Says how far an attachment upload is: `(index, bytes sent, bytes in all)`.
pub(super) type Progress = std::sync::Arc<dyn Fn(usize, u64, u64) + Send + Sync>;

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
    /// A voice message's length and waveform, as direct messages show one.
    /// Older clients ignore it and show a sound file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    voice: Option<super::VoiceInfo>,
}

impl Drop for File {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

pub(crate) fn valid_id(s: &str) -> bool {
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
    seal_file(name, mime, &data)
}

/// Encrypt `data` under a fresh key as an attachment named `name`.
fn seal_file(name: &str, mime: &str, data: &[u8]) -> Result<(File, Vec<u8>)> {
    let key = Zeroizing::new(e2ee::random::<32>()?);
    let iv = e2ee::random::<12>()?;
    let ciphertext = e2ee::encrypt(&key, iv, data, b"")?;
    Ok((
        File {
            id: String::new(),
            key: B64.encode(*key),
            iv: B64.encode(iv),
            name: name.to_owned(),
            mime: mime.into(),
            kind: mime.split('/').next().unwrap().into(),
            size: data.len(),
            voice: None,
        },
        ciphertext,
    ))
}

/// Whether decrypted bytes are what their claimed type says, by signature,
/// for the types the original client sent.
fn matches(mime: &str, data: &[u8]) -> bool {
    let at = |n: usize, tag: &[u8]| data.get(n..).is_some_and(|b| b.starts_with(tag));
    match mime {
        "image/png" => at(0, b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => at(0, b"\xff\xd8\xff"),
        "image/gif" => at(0, b"GIF87a") || at(0, b"GIF89a"),
        "image/webp" => at(0, b"RIFF") && at(8, b"WEBP"),
        "video/mp4" | "audio/mp4" | "audio/x-m4a" => at(4, b"ftyp"),
        "video/webm" => at(0, b"\x1a\x45\xdf\xa3"),
        "audio/mpeg" | "audio/mp3" => {
            at(0, b"ID3") || matches!(data, [255, n, ..] if n & 0xe0 == 0xe0)
        }
        "audio/ogg" => at(0, b"OggS"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => at(0, b"RIFF") && at(8, b"WAVE"),
        _ => false,
    }
}

impl File {
    /// A link preview's picture as its sealed card names it: always a
    /// JPEG, `size` plain bytes by the server's account of it.
    pub(super) fn preview(image: &e2ee::SealedImage, size: usize) -> Self {
        Self {
            id: image.id.clone(),
            key: image.key.clone(),
            iv: image.iv.clone(),
            name: "preview.jpg".into(),
            mime: "image/jpeg".into(),
            kind: "image".into(),
            size,
            voice: None,
        }
    }

    /// A picture the server fetched for a webhook's message, as the sealed
    /// message describes it.
    pub(super) fn picture(id: &str, key: &str, iv: &str, mime: &str, size: usize) -> Self {
        Self {
            id: id.into(),
            key: key.into(),
            iv: iv.into(),
            name: String::new(),
            mime: mime.into(),
            kind: "image".into(),
            size,
            voice: None,
        }
    }

    /// How a link preview's card names this upload as its picture.
    pub(super) fn sealed_image(&self, w: u32, h: u32) -> e2ee::SealedImage {
        e2ee::SealedImage {
            id: self.id.clone(),
            key: self.key.clone(),
            iv: self.iv.clone(),
            w,
            h,
        }
    }

    /// `image`, `audio` or `video`, as checked by `verified`.
    pub(super) fn kind(&self) -> &str {
        &self.kind
    }
    pub(super) fn mime(&self) -> &str {
        &self.mime
    }
    pub(super) fn size(&self) -> usize {
        self.size
    }
    /// A voice message's length and waveform, when it is one.
    pub(super) fn voice(&self) -> Option<super::VoiceInfo> {
        self.voice.clone().filter(|_| self.mime == "audio/ogg")
    }
    /// The sender's file name, cleaned for display only (never a path).
    pub(super) fn display_name(&self) -> String {
        let name = crate::community::display(&Value::String(self.name.clone()), 120);
        if name.trim().is_empty() {
            suggestion(self)
        } else {
            name
        }
    }
}

/// Decrypt an attachment's bytes and check them against its signed
/// description: size, and a signature matching its type and kind.
pub(super) fn open(file: &File, bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let key = Zeroizing::new(e2ee::unb64(&file.key, Some(32))?);
    let iv = e2ee::unb64(&file.iv, Some(12))?;
    let plain = e2ee::decrypt(key.as_slice().try_into().unwrap(), &iv, bytes, b"")?;
    if plain.len() != file.size
        || !file.mime.starts_with(&format!("{}/", file.kind))
        || !matches(&file.mime, &plain)
    {
        return fail("The attachment does not match its description.");
    }
    Ok(plain)
}

fn save(file: File, bytes: Bytes, path: PathBuf) -> Result<()> {
    let plain = open(&file, &bytes)?;
    if !media(&path, &plain)?.starts_with(&format!("{}/", file.kind)) {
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
    /// Where the server was reached, without the session's token.
    pub(crate) fn reached(&self) -> crate::invite::Reached {
        crate::invite::Reached {
            host: self.host.clone(),
            port: self.port,
            fingerprint: self.pin,
        }
    }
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
        self.send(builder, http_body_util::Full::new(data), limit)
            .await
    }

    /// An upload whose body says how much of it has gone.
    pub(super) async fn request_counted(
        &self,
        builder: hyper::http::request::Builder,
        data: Bytes,
        limit: usize,
        progress: tokio::sync::watch::Sender<(u64, u64)>,
    ) -> Result<Bytes> {
        let body = crate::discovery::Counted::new(data, progress);
        self.send(builder, body, limit).await
    }

    async fn send<B>(
        &self,
        builder: hyper::http::request::Builder,
        body: B,
        limit: usize,
    ) -> Result<Bytes>
    where
        B: hyper::body::Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        match self.answer(builder, body, limit).await {
            Some((status, bytes)) if status.is_success() => Ok(bytes),
            Some((status, _)) if status.as_u16() == 413 => {
                fail("The file is too large for this server.")
            }
            Some((status, _)) if status.as_u16() == 429 => {
                fail("Too many uploads. Try again in a minute.")
            }
            _ => fail("The file transfer failed."),
        }
    }

    /// Sends a request with the session's token and gives the server's
    /// answer, whatever its status; None when there was none.
    async fn answer<B>(
        &self,
        builder: hyper::http::request::Builder,
        body: B,
        limit: usize,
    ) -> Option<(hyper::StatusCode, Bytes)>
    where
        B: hyper::body::Body<Data = Bytes> + Send + 'static,
        B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        let builder = builder.header("Authorization", format!("Bearer {}", self.token.as_str()));
        let job = crate::discovery::http_body(
            &self.host,
            self.port,
            Some(self.pin),
            builder,
            body,
            limit,
        );
        let (status, bytes, ..) = tokio::time::timeout(Duration::from_secs(120), job)
            .await
            .ok()?
            .ok()?;
        Some((status, bytes))
    }
    /// Sets the server's icon, or removes it with None. The error is in
    /// words for the person.
    pub(super) async fn server_icon(
        &self,
        picked: Option<crate::server_icon::Picked>,
    ) -> Result<()> {
        use crate::server_icon::{ROUTE, UNREACHED, refusal};
        let (builder, body) = match &picked {
            Some(picked) => (
                Request::put(ROUTE).header("Content-Type", picked.mime()),
                Bytes::copy_from_slice(picked.bytes()),
            ),
            None => (Request::delete(ROUTE), Bytes::new()),
        };
        let body = http_body_util::Full::new(body);
        match self.answer(builder, body, 65536).await {
            Some((status, _)) if status.is_success() => Ok(()),
            Some((status, reply)) => fail(&refusal(status.as_u16(), &reply)),
            None => fail(UNREACHED),
        }
    }

    /// Uploads the files in turn; `progress` hears of each as
    /// `(index, bytes sent, bytes in all)`.
    pub(super) async fn upload(
        &self,
        channel: &str,
        paths: Vec<PathBuf>,
        progress: Option<Progress>,
    ) -> Result<Vec<File>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        if !valid_id(channel) || paths.len() > 4 {
            return fail("Choose up to four attachments.");
        }
        let mut files = Vec::new();
        for (index, path) in paths.into_iter().enumerate() {
            let (file, ct) = blocking(move || prepare(path)).await??;
            let heard = progress.clone().map(|p| (index, p));
            files.push(self.upload_one(channel, file, ct, heard).await?);
        }
        Ok(files)
    }

    /// A recorded voice message (Ogg Opus), as one attachment carrying its
    /// length and waveform.
    pub(super) async fn upload_voice(
        &self,
        channel: &str,
        ogg: Vec<u8>,
        info: super::VoiceInfo,
    ) -> Result<File> {
        if !valid_id(channel) {
            return fail("Choose up to four attachments.");
        }
        if ogg.len() > LIMIT || !ogg.starts_with(b"OggS") {
            return fail("The voice message couldn't be prepared.");
        }
        let ogg = Zeroizing::new(ogg);
        let (mut file, ct) =
            blocking(move || seal_file("voice-message.ogg", "audio/ogg", &ogg)).await??;
        file.voice = Some(info);
        self.upload_one(channel, file, ct, None).await
    }

    /// A link preview's picture (a JPEG made by `crate::link_preview`),
    /// encrypted like an attachment, within the server's 512 KiB.
    pub(super) async fn upload_preview(
        &self,
        channel: &str,
        jpeg: std::sync::Arc<Vec<u8>>,
    ) -> Result<File> {
        if !valid_id(channel) || !jpeg.starts_with(b"\xff\xd8\xff") || jpeg.len() + 16 > 512 * 1024
        {
            return fail("The link preview's picture couldn't be prepared.");
        }
        let (file, ct) = blocking(move || seal_file("preview.jpg", "image/jpeg", &jpeg)).await??;
        self.upload_one(channel, file, ct, None).await
    }

    async fn upload_one(
        &self,
        channel: &str,
        mut file: File,
        ct: Vec<u8>,
        progress: Option<(usize, Progress)>,
    ) -> Result<File> {
        {
            let size = ct.len();
            let req = Request::post(format!(
                "/api/attachments?channel={channel}&kind={}",
                file.kind
            ))
            .header("Content-Type", "application/octet-stream");
            let response = match progress {
                None => self.request(req, ct.into(), 65536).await?,
                Some((index, hear)) => {
                    let (tx, mut rx) = tokio::sync::watch::channel((0, 0));
                    let watcher = tokio::spawn(async move {
                        while rx.changed().await.is_ok() {
                            let (sent, total) = *rx.borrow_and_update();
                            hear(index, sent, total);
                        }
                    });
                    let response = self.request_counted(req, ct.into(), 65536, tx).await;
                    watcher.abort();
                    response?
                }
            };
            let v: Value = serde_json::from_slice(&response)
                .map_err(|_| Fail("Invalid upload response.".into()))?;
            let meta = &v["attachment"];
            let id = meta["id"].as_str().unwrap_or_default();
            if v["ok"] != true || !valid_id(id) || meta["size"] != size || meta["kind"] != file.kind
            {
                return fail("The upload receipt does not match.");
            }
            file.id = id.to_owned();
        }
        Ok(file)
    }
    async fn fetch(&self, file: &File) -> Result<Bytes> {
        if !valid_id(&file.id) || file.size > LIMIT {
            return fail("Invalid attachment or larger than 64 MiB.");
        }
        let req = Request::get(format!("/api/attachments/{}", file.id));
        let data = self.request(req, Bytes::new(), file.size + 16).await?;
        if data.len() != file.size + 16 {
            return fail("Incomplete attachment.");
        }
        Ok(data)
    }
    pub(super) async fn download(&self, file: File, path: PathBuf) -> Result<()> {
        let data = self.fetch(&file).await?;
        blocking(move || save(file, data, path)).await?
    }
    /// An attachment's checked plain bytes, in memory only.
    pub(super) async fn plain(&self, file: File) -> Result<Zeroizing<Vec<u8>>> {
        let data = self.fetch(&file).await?;
        blocking(move || open(&file, &data)).await?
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
    format!("attachment.{}", extension(&file.mime))
}

/// The file extension of a type that `matches` knows.
pub(super) fn extension(mime: &str) -> &'static str {
    match mime {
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input_gif(dir: &tempfile::TempDir) -> PathBuf {
        let path = dir.path().join("memory.gif");
        std::fs::write(&path, b"GIF89a fixture").unwrap();
        path
    }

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
        // In memory: the same checks, and a type that disagrees is refused.
        let (file, bytes) = prepare(input_gif(&dir)).unwrap();
        assert_eq!(&open(&file, &bytes).unwrap()[..], b"GIF89a fixture");
        let (mut file, bytes) = prepare(input_gif(&dir)).unwrap();
        file.mime = "image/png".into();
        assert!(open(&file, &bytes).is_err());
        let (mut file, bytes) = prepare(input_gif(&dir)).unwrap();
        file.kind = "video".into();
        assert!(open(&file, &bytes).is_err());
        let (mut file, bytes) = prepare(input_gif(&dir)).unwrap();
        file.size += 1;
        assert!(open(&file, &bytes).is_err());
        let (mut file, bytes) = prepare(input_gif(&dir)).unwrap();
        file.name = "\u{202e}evil\nname.gif".into();
        assert_eq!(file.display_name(), "evil name.gif");
        file.name = "\u{200f}".into();
        assert_eq!(file.display_name(), "attachment.gif");
        drop(bytes);
        for id in ["", "../secret", "a?query", "a/b", "a%2Fb", "a#b"] {
            assert!(!valid_id(id));
        }
    }
}
