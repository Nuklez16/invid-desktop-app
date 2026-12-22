use super::{
    Client, Error, Inbox, Media, MediaKind, Message, clean, obj, send_with_media, thread_path,
};
use crate::{
    account::{SiteRequest, json_object},
    migration::NativeProfile,
};
use hyper::{Method, body::Bytes};
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

pub const MAX_PHOTOS: usize = 4;
const UPLOAD_BYTES: usize = 10 * 1024 * 1024;
const DOWNLOAD_BYTES: usize = 20 * 1024 * 1024;
const ACCEPT_IMAGES: &str = "image/jpeg,image/png,image/webp,image/gif";
pub(super) const MEDIA_ROOT: &str = "/mobile/messages/media/";

/// Converts a website URL to a fixed-origin HTTP request target without
/// accepting other origins, ambiguous path separators or encoded traversal.
pub(super) fn media_path(url: &str) -> Option<&str> {
    let path = url.strip_prefix(super::SITE).unwrap_or(url);
    let route = path.split_once('?').map_or(path, |(route, _)| route);
    let key = route.strip_prefix(MEDIA_ROOT)?;
    if path.len() > 2048
        || !path
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\\\"<> `#".contains(&b))
        || !key.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
        })
    {
        return None;
    }
    Some(path)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoKind {
    Jpeg,
    Png,
    Webp,
    Gif,
}

impl PhotoKind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Gif => "gif",
        }
    }

    fn mime(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Webp => "image/webp",
            Self::Gif => "image/gif",
        }
    }
}

/// Validated raster format and bounded source bytes. Debug output never
/// includes the bytes or their website address.
#[derive(Clone)]
pub struct Photo {
    kind: PhotoKind,
    data: Bytes,
}

impl Photo {
    fn parse(data: Bytes) -> Option<Self> {
        let kind = if data.starts_with(b"\xff\xd8\xff") {
            PhotoKind::Jpeg
        } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            PhotoKind::Png
        } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
            PhotoKind::Webp
        } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
            PhotoKind::Gif
        } else {
            return None;
        };
        Some(Self { kind, data })
    }

    /// A pasted or dropped picture's bytes, within the upload limit.
    pub fn from_bytes(data: Vec<u8>) -> Result<Self, Error> {
        if data.len() > UPLOAD_BYTES {
            return Err(Error::Rejected);
        }
        Self::parse(data.into()).ok_or(Error::Rejected)
    }

    /// Read a user-selected regular file, bounded even if it grows during the read.
    pub fn read(path: &Path) -> Result<Self, Error> {
        if !path.is_file() {
            return Err(Error::Rejected);
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32);
        }
        let file = options.open(path).map_err(|_| Error::Rejected)?;
        let meta = file.metadata().map_err(|_| Error::Rejected)?;
        if !meta.is_file() || meta.len() > UPLOAD_BYTES as u64 {
            return Err(Error::Rejected);
        }
        let mut data = Vec::with_capacity(meta.len() as usize);
        file.take(UPLOAD_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|_| Error::Rejected)?;
        if data.len() > UPLOAD_BYTES {
            return Err(Error::Rejected);
        }
        Self::parse(data.into()).ok_or(Error::Rejected)
    }

    pub fn kind(&self) -> PhotoKind {
        self.kind
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    /// Keep the exact source bytes, including GIF animation. The caller
    /// validates decoding before displaying a download button.
    pub fn save(&self, path: PathBuf) -> Result<(), Error> {
        let ext = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
        if !(ext.eq_ignore_ascii_case(self.kind.extension())
            || self.kind == PhotoKind::Jpeg && ext.eq_ignore_ascii_case("jpeg"))
        {
            return Err(Error::Rejected);
        }
        let dir = path.parent().ok_or(Error::Storage)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| Error::Storage)?;
        tmp.write_all(&self.data)
            .and_then(|()| tmp.as_file().sync_all())
            .map_err(|_| Error::Storage)?;
        tmp.persist_noclobber(path).map_err(|_| Error::Storage)?;
        Ok(())
    }
}

fn multipart(photos: &[Photo]) -> Result<(String, Bytes), Error> {
    if !(1..=MAX_PHOTOS).contains(&photos.len())
        || photos.iter().any(|photo| photo.data.len() > UPLOAD_BYTES)
    {
        return Err(Error::Rejected);
    }
    let boundary = super::client_msg_id();
    let mut bytes = Vec::with_capacity(photos.iter().map(|photo| photo.data.len() + 256).sum());
    for (i, photo) in photos.iter().enumerate() {
        write!(
            bytes,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"media\"; filename=\"photo-{}.{}\"\r\nContent-Type: {}\r\n\r\n",
            i + 1,
            photo.kind.extension(),
            photo.kind.mime(),
        )
        .map_err(|_| Error::Rejected)?;
        bytes.extend_from_slice(&photo.data);
        bytes.extend_from_slice(b"\r\n");
    }
    write!(bytes, "--{boundary}--\r\n").map_err(|_| Error::Rejected)?;
    Ok((
        format!("multipart/form-data; boundary={boundary}"),
        bytes.into(),
    ))
}

fn upload_urls(reply: &Value, count: usize) -> Result<Vec<String>, Error> {
    let files = obj(reply)?.list("files", MAX_PHOTOS)?;
    if files.len() != count {
        return Err(Error::Invalid);
    }
    files
        .iter()
        .map(|file| {
            let url = obj(file)?.text("url", 2048, false)?;
            media_path(&url).ok_or(Error::Invalid)?;
            Ok(url)
        })
        .collect()
}

pub(super) struct Transfer {
    pub(super) profile: Arc<NativeProfile>,
    pub(super) user: u64,
    pub(super) ended: tokio::sync::watch::Receiver<u64>,
}

impl Transfer {
    async fn json(&self, request: SiteRequest) -> Result<Value, crate::account::Error> {
        let bytes = self
            .profile
            .transfer(self.user, self.ended.clone(), request)
            .await?;
        bytes.map_or(Ok(Value::Null), |bytes| json_object(&bytes))
    }
}

impl Client for Transfer {
    async fn request(
        &self,
        method: Method,
        path: String,
        body: Option<Value>,
    ) -> Result<Value, crate::account::Error> {
        let bytes = body
            .map_or_else(|| Ok(Vec::new()), |body| serde_json::to_vec(&body))
            .map_err(|_| crate::account::Error::Invalid)?;
        self.json(SiteRequest {
            method,
            path: format!("/mobile{path}"),
            accept: "application/json",
            content_type: "application/json".into(),
            bytes: bytes.into(),
            limit: 1 << 20,
            deadline: Duration::from_secs(15),
            progress: None,
        })
        .await
    }
}

impl Inbox {
    pub(super) fn transfer<T, F, Fut>(
        &self,
        user: u64,
        work: F,
    ) -> impl Future<Output = Result<T, Error>> + use<T, F, Fut>
    where
        T: Send + 'static,
        F: FnOnce(Transfer) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, Error>> + Send + 'static,
    {
        let profile = self.profile.clone();
        let job = self.runtime.spawn(async move {
            let ended = profile.sign_outs().await;
            work(Transfer {
                profile,
                user,
                ended,
            })
            .await
        });
        let cancel = super::Cancel(job.abort_handle());
        async move {
            let _cancel = cancel;
            job.await.map_err(|_| Error::Cancelled)?
        }
    }

    pub fn fetch_photo(
        &self,
        user: u64,
        media: Media,
    ) -> impl Future<Output = Result<Photo, Error>> + use<> {
        self.transfer(user, move |c| async move {
            if media.kind != MediaKind::Image {
                return Err(Error::Rejected);
            }
            let path = media
                .path
                .as_deref()
                .and_then(media_path)
                .ok_or(Error::Rejected)?
                .to_owned();
            let data = c
                .profile
                .transfer(
                    c.user,
                    c.ended,
                    SiteRequest {
                        method: Method::GET,
                        path,
                        accept: ACCEPT_IMAGES,
                        content_type: "application/octet-stream".into(),
                        bytes: Bytes::new(),
                        limit: DOWNLOAD_BYTES,
                        deadline: Duration::from_secs(15),
                        progress: None,
                    },
                )
                .await?
                .ok_or(Error::Invalid)?;
            Photo::parse(data).ok_or(Error::Invalid)
        })
    }

    /// Uploads the photos, then sends the message with them. `progress`
    /// hears how much of the upload has gone, `(sent, total)` bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn send_photos(
        &self,
        user: u64,
        id: String,
        text: String,
        reply: Option<u64>,
        client_id: String,
        photos: Vec<Photo>,
        progress: Option<crate::account::UploadProgress>,
    ) -> impl Future<Output = Result<Message, Error>> + use<> {
        self.transfer(user, move |c| async move {
            thread_path(&id)?;
            if !clean(text.trim(), super::MAX_SEND, true)
                || reply.is_some_and(|id| super::message_id(id).is_err())
                || client_id.is_empty()
                || client_id.len() > 128
                || !client_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Err(Error::Rejected);
            }
            let count = photos.len();
            let (content_type, bytes) = multipart(&photos)?;
            let upload = c
                .json(SiteRequest {
                    method: Method::POST,
                    path: format!("{MEDIA_ROOT}upload"),
                    accept: "application/json",
                    content_type,
                    bytes,
                    limit: 65536,
                    deadline: Duration::from_secs(120),
                    progress,
                })
                .await?;
            let urls = upload_urls(&upload, count)?;
            send_with_media(&c, &id, &text, reply, &client_id, &urls).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn media_routes_stay_under_the_fixed_origin() {
        let good = "/mobile/messages/media/2026/12/15/p.png?sig=ab%2Fcd&expires=44";
        assert_eq!(media_path(good), Some(good));
        assert_eq!(media_path(&format!("https://invid.au{good}")), Some(good));
        for invalid in [
            "https://invid.au.evil/mobile/messages/media/a.png",
            "https://invid.au@evil/mobile/messages/media/a.png",
            "//invid.au/mobile/messages/media/a.png",
            "/mobile/messages/media/../a.png",
            "/mobile/messages/media/%2e%2e/a.png",
            "/mobile/messages/media/x%2fy.png",
            "/mobile/messages/media//a.png",
            "/mobile/messages/media/a.png#fragment",
        ] {
            assert_eq!(media_path(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn multipart_and_upload_replies_match_the_website_contract() {
        let photo = Photo::parse(Bytes::from_static(b"GIF89a-example")).unwrap();
        let (header, bytes) = multipart(&[photo]).unwrap();
        let boundary = header
            .strip_prefix("multipart/form-data; boundary=")
            .unwrap();
        assert_eq!(&bytes[..], format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"media\"; filename=\"photo-1.gif\"\r\nContent-Type: image/gif\r\n\r\nGIF89a-example\r\n--{boundary}--\r\n"
        ).as_bytes());
        let good = serde_json::json!({"files":[{"url":"/mobile/messages/media/a.gif?sig=1"}]});
        assert_eq!(upload_urls(&good, 1).unwrap().len(), 1);
        assert_eq!(upload_urls(&good, 2), Err(Error::Invalid));
        let bad = serde_json::json!({"files":[{"url":"https://example.com/a.gif"}]});
        assert_eq!(upload_urls(&bad, 1), Err(Error::Invalid));
    }

    #[test]
    fn photo_save_preserves_bytes_and_never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.gif");
        let photo = Photo::parse(Bytes::from_static(b"GIF89a-example")).unwrap();
        photo.save(path.clone()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), photo.as_bytes());
        assert_eq!(photo.save(path), Err(Error::Storage));
        assert_eq!(
            photo.save(dir.path().join("photo.exe")),
            Err(Error::Rejected)
        );
        assert!(Photo::parse(Bytes::from_static(b"<svg/>")).is_none());
    }
}
