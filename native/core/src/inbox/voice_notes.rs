//! Voice notes in direct messages, as the website and the mobile app send
//! and play them: the file goes straight to the website's storage through a
//! link the website signs, is checked, and is then sent like a photo. Links
//! to play one expire after an hour; the website signs a fresh one.

use super::photos::{MEDIA_ROOT, Transfer, media_path};
use super::{Client, Error, Inbox, Media, MediaKind, Message, send_with_media, thread_path};
use crate::account::{SiteRequest, storage_exchange};
use hyper::{Method, body::Bytes};
use serde_json::{Value, json};
use std::{future::Future, time::Duration};

/// The website's limit for one voice note.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const AUDIO_ROOT: &str = "/messages/media/audio";

/// A recording ready to send.
#[derive(Clone)]
pub struct VoiceNote {
    /// Ogg Opus.
    pub ogg: Vec<u8>,
    pub seconds: f64,
    /// 8 to 64 bars of 0 to 100; anything else is left out.
    pub waveform: Vec<u8>,
}

impl std::fmt::Debug for VoiceNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceNote")
            .field("bytes", &self.ogg.len())
            .field("seconds", &self.seconds)
            .finish_non_exhaustive()
    }
}

/// A link the desktop may follow to play a voice note: a path on the
/// website, or an HTTPS link to its file storage (checked again, by host,
/// when it is followed).
pub(super) fn fetchable(url: &str) -> bool {
    url.len() <= 8192 && (media_path(url).is_some() || url.starts_with("https://"))
}

fn client_id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The object key the website gave for an upload, sent back as the
/// message's media.
fn object_key(value: &Value) -> Result<String, Error> {
    value
        .as_str()
        .filter(|k| {
            !k.is_empty()
                && k.len() <= 512
                && !k.contains("..")
                && k.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        })
        .map(str::to_owned)
        .ok_or(Error::Invalid)
}

/// The headers the website said to send with the upload: a flat object of
/// strings, else just its content type.
fn upload_headers(ticket: &Value) -> Result<Vec<(String, String)>, Error> {
    match ticket.get("uploadHeaders") {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                v.as_str()
                    .map(|v| (k.clone(), v.to_owned()))
                    .ok_or(Error::Invalid)
            })
            .collect(),
        _ => Ok(vec![(
            "Content-Type".into(),
            ticket["contentType"]
                .as_str()
                .unwrap_or(crate::voice_note::MIME)
                .to_owned(),
        )]),
    }
}

async fn download(c: &Transfer, url: &str) -> Result<Vec<u8>, Error> {
    let bytes = match media_path(url) {
        Some(path) => {
            debug_assert!(path.starts_with(MEDIA_ROOT));
            c.profile
                .transfer(
                    c.user,
                    c.ended.clone(),
                    SiteRequest {
                        method: Method::GET,
                        path: path.to_owned(),
                        accept: "audio/*",
                        content_type: "application/octet-stream".into(),
                        bytes: Bytes::new(),
                        limit: MAX_BYTES,
                        deadline: Duration::from_secs(30),
                        progress: None,
                    },
                )
                .await?
        }
        None => {
            storage_exchange(
                url,
                Method::GET,
                &[],
                Bytes::new(),
                MAX_BYTES,
                Duration::from_secs(30),
            )
            .await?
        }
    };
    bytes.map(|b| b.to_vec()).ok_or(Error::Invalid)
}

impl Inbox {
    /// A voice note's sound, to play. A link that has expired, or was not
    /// signed yet, is signed again once.
    pub fn fetch_voice_note(
        &self,
        user: u64,
        conversation: String,
        media: Media,
    ) -> impl Future<Output = Result<Vec<u8>, Error>> + use<> {
        self.transfer(user, move |c| async move {
            if media.kind != MediaKind::Audio {
                return Err(Error::Rejected);
            }
            let thread = thread_path(&conversation)?;
            let first = match media.url.as_deref() {
                Some(url) => download(&c, url).await,
                None => Err(Error::Gone),
            };
            if first.is_ok() || matches!(first, Err(Error::SignedOut | Error::Cancelled)) {
                return first;
            }
            let Some(attachment) = media.attachment_id else {
                return first;
            };
            let reply = c
                .request(Method::GET, format!("{thread}/media/{attachment}"), None)
                .await?;
            let url = reply["media"]["url"]
                .as_str()
                .filter(|url| fetchable(url))
                .ok_or(Error::Invalid)?;
            download(&c, url).await
        })
    }

    /// Send a voice note: ask the website where to put it, upload it there,
    /// have the website check it, then send it as the message.
    pub fn send_voice_note(
        &self,
        user: u64,
        id: String,
        note: VoiceNote,
        reply: Option<u64>,
        client_id: String,
    ) -> impl Future<Output = Result<Message, Error>> + use<> {
        self.transfer(user, move |c| async move {
            thread_path(&id)?;
            if !client_id_ok(&client_id)
                || note.ogg.is_empty()
                || note.ogg.len() > MAX_BYTES
                || !note.seconds.is_finite()
                || note.seconds <= 0.
                || reply.is_some_and(|id| super::message_id(id).is_err())
            {
                return Err(Error::Rejected);
            }
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis());
            let mut body = json!({
                "conversationId": id,
                "mimeType": crate::voice_note::MIME,
                "sizeBytes": note.ogg.len(),
                "filename": format!("voice-note-{stamp}.{}", crate::voice_note::EXTENSION),
                "durationSeconds": (note.seconds.min(3600.) * 10.).round() / 10.,
            });
            if (8..=64).contains(&note.waveform.len()) && note.waveform.iter().any(|v| *v > 0) {
                body["waveform"] = json!(
                    note.waveform
                        .iter()
                        .map(|v| (*v).min(100))
                        .collect::<Vec<_>>()
                );
            }
            let ticket = c
                .request(Method::POST, format!("{AUDIO_ROOT}/upload-url"), Some(body))
                .await?;
            let upload = ticket["uploadUrl"].as_str().ok_or(Error::Invalid)?;
            let key = object_key(&ticket["objectKey"])?;
            let attachment = ticket["attachmentId"]
                .as_u64()
                .filter(|id| *id > 0)
                .ok_or(Error::Invalid)?;
            let headers = upload_headers(&ticket)?;
            storage_exchange(
                upload,
                Method::PUT,
                &headers,
                Bytes::from(note.ogg),
                65536,
                Duration::from_secs(120),
            )
            .await?;
            let checked = c
                .request(
                    Method::POST,
                    format!("{AUDIO_ROOT}/confirm"),
                    Some(json!({ "attachmentId": attachment })),
                )
                .await?;
            // Anything but clean was refused by the website's check.
            if checked["scanStatus"] != "clean" {
                return Err(Error::Rejected);
            }
            send_with_media(&c, &id, "", reply, &client_id, &[key]).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_safe_object_keys_and_flat_string_headers_are_taken() {
        assert_eq!(
            object_key(&json!("dm/2026/12/20/abc-1.ogg")).unwrap(),
            "dm/2026/12/20/abc-1.ogg"
        );
        for bad in [
            json!(""),
            json!("a/../b"),
            json!("a b"),
            json!(5),
            json!("é"),
        ] {
            assert!(object_key(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            upload_headers(
                &json!({"uploadHeaders": {"Content-Type": "audio/ogg", "If-None-Match": "*"}})
            )
            .unwrap(),
            vec![
                ("Content-Type".into(), "audio/ogg".into()),
                ("If-None-Match".into(), "*".into())
            ]
        );
        assert!(upload_headers(&json!({"uploadHeaders": {"x": 1}})).is_err());
        assert_eq!(
            upload_headers(&json!({"contentType": "audio/ogg"})).unwrap(),
            vec![("Content-Type".into(), "audio/ogg".into())]
        );
    }

    #[test]
    fn links_to_follow_are_website_paths_or_https() {
        assert!(fetchable("/mobile/messages/media/2026/a.ogg?sig=1"));
        assert!(fetchable("https://files.invid.au/x?sig=1"));
        assert!(!fetchable("http://files.invid.au/x"));
        assert!(!fetchable("/uploads/a.ogg"));
    }

    #[test]
    fn audio_media_keeps_its_link_length_and_bars() {
        let m = super::super::media(&json!({
            "type": "audio",
            "url": "https://files.invid.au/dm/a.ogg?sig=1",
            "attachmentId": 7,
            "durationSeconds": 3.46,
            "waveform": [0, 50, 100, 99, 1, 2, 3, 4],
        }));
        assert_eq!(m.kind, MediaKind::Audio);
        assert_eq!(
            m.url.as_deref(),
            Some("https://files.invid.au/dm/a.ogg?sig=1")
        );
        assert_eq!(m.duration_ms, Some(3460));
        assert_eq!(m.waveform, vec![0, 50, 100, 99, 1, 2, 3, 4]);
        assert!(m.path.is_none());
        // Out-of-range bars are dropped whole, as the website does; photos
        // keep none of this.
        let bad = super::super::media(&json!({"type": "audio", "waveform": [1, 120]}));
        assert!(bad.waveform.is_empty() && bad.url.is_none());
        let short = super::super::media(&json!({"type": "audio", "waveform": [1, 2]}));
        assert_eq!(short.waveform, vec![1, 2]);
        let photo = super::super::media(
            &json!({"type": "image", "url": "https://files.invid.au/a.png", "durationSeconds": 2}),
        );
        assert!(photo.url.is_none() && photo.duration_ms.is_none());
    }
}
