//! Channel file records use the history epoch's files key and a pinned device signature.
use super::{B64, Fail, Result, Shared, Text, blocking, e2ee, fail, files};
use crate::{
    e2ee::DeviceKeys,
    sidebar::{ChannelFile, FileTransfer},
};
use base64::Engine;
use hyper::{Request, body::Bytes};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{io::Read, path::PathBuf, sync::Arc};
use tokio::sync::oneshot;
use zeroize::{Zeroize, Zeroizing};

#[derive(Deserialize, Serialize)]
struct Record {
    name: String,
    #[serde(rename = "type")]
    mime: String,
    key: String,
    iv: String,
    sig: String,
}

impl Drop for Record {
    fn drop(&mut self) {
        self.key.zeroize();
    }
}

impl Record {
    fn signature_input(&self, channel: &str, epoch: u64) -> Vec<u8> {
        let fields = serde_json::to_vec(&(&self.name, &self.mime, &self.key, &self.iv))
            .expect("serializable file record");
        let mut input = format!("invid-e2ee-file-sig-v1\0{channel}\0{epoch}\0").into_bytes();
        input.extend(e2ee::sha256(&fields));
        input
    }
}

fn aad(channel: &str, epoch: u64, device: &str) -> String {
    format!("invid-e2ee-file-v1\0{channel}\0{epoch}\0{device}")
}

impl Text {
    pub(crate) fn file_names(
        &mut self,
        channel: String,
        files: Vec<ChannelFile>,
        reply: oneshot::Sender<std::collections::HashMap<String, String>>,
    ) {
        let shared = self.shared.clone();
        self.spawn(async move {
            if files.iter().any(|file| {
                file.meta["epoch"]
                    .as_u64()
                    .is_some_and(|e| !shared.lock().held(&channel, e))
            }) {
                let _ = shared.sync(&channel, true).await;
                let _ = shared
                    .until(super::SHARE_WAIT, |s| {
                        files.iter().all(|file| {
                            file.meta["epoch"]
                                .as_u64()
                                .is_none_or(|epoch| s.held(&channel, epoch))
                        })
                    })
                    .await;
            }
            let names = files
                .into_iter()
                .filter_map(|file| {
                    let record = shared.open_file_record(&file).ok()?;
                    Some((file.id, record.name.clone()))
                })
                .collect();
            let _ = reply.send(names);
        });
    }

    pub(crate) fn channel_file(
        &mut self,
        transfer: FileTransfer,
        reply: oneshot::Sender<std::result::Result<(), String>>,
    ) {
        let shared = self.shared.clone();
        let mut reply = reply;
        self.spawn(async move {
            let work = async {
                match transfer {
                    FileTransfer::Upload {
                        channel,
                        path,
                        max_bytes,
                        progress,
                    } => {
                        shared
                            .upload_file(&channel, path, max_bytes, progress)
                            .await
                    }
                    FileTransfer::Download { file, path } => {
                        shared.download_file(file, path).await
                    }
                }
            };
            // Nobody waiting for the answer cancels the transfer, and
            // dropping it closes the connection mid-body.
            let result = tokio::select! {
                result = work => result,
                () = reply.closed() => return,
            };
            let _ = reply.send(result.map_err(|Fail(message)| message));
        });
    }
}

impl Shared {
    async fn upload_file(
        self: &Arc<Self>,
        channel: &str,
        path: PathBuf,
        max_bytes: usize,
        progress: Option<tokio::sync::watch::Sender<(u64, u64)>>,
    ) -> Result<()> {
        if !files::valid_id(channel) {
            return fail("This channel is unavailable.");
        }
        let limit = files::LIMIT.min(max_bytes).saturating_sub(16);
        let (mut record, ciphertext) = blocking(move || prepare(path, limit)).await??;
        let epoch = self.sending_epoch(channel).await?;
        let secret = self
            .lock()
            .secrets
            .get(&(channel.to_owned(), epoch))
            .cloned()
            .ok_or_else(|| Fail("The channel's encryption key is unavailable.".into()))?;
        let key = e2ee::derive_key(&secret, "files", channel, epoch);
        let device = self.keys.device().to_owned();
        let input = record.signature_input(channel, epoch);
        let keys = self.keys.clone();
        record.sig = blocking(move || keys.sign(&input)).await??;
        let iv = e2ee::random::<12>()?;
        let plain = Zeroizing::new(
            serde_json::to_vec(&record).map_err(|_| Fail("Invalid file record.".into()))?,
        );
        let ct = e2ee::encrypt(&key, iv, &plain, aad(channel, epoch, &device).as_bytes())?;
        let metadata =
            json!({"epoch":epoch,"device":device,"iv":B64.encode(iv),"ct":B64.encode(ct)});
        let request = Request::post(format!("/api/files?channel={channel}"))
            .header("Content-Type", "application/octet-stream")
            .header("X-Invid-Meta", B64.encode(metadata.to_string()));
        let size = ciphertext.len();
        let response = match progress {
            Some(progress) => {
                self.media
                    .request_counted(request, ciphertext.into(), 65_536, progress)
                    .await?
            }
            None => {
                self.media
                    .request(request, ciphertext.into(), 65_536)
                    .await?
            }
        };
        let response: Value = serde_json::from_slice(&response)
            .map_err(|_| Fail("Invalid upload response.".into()))?;
        let file = &response["file"];
        if response["ok"] != true
            || file["channelId"] != channel
            || file["size"] != size
            || file["meta"] != metadata
            || file["uploader"]["id"] != self.me
        {
            return fail("The server did not confirm the uploaded file.");
        }
        Ok(())
    }

    fn open_file_record(&self, file: &ChannelFile) -> Result<Record> {
        let channel = &file.channel_id;
        let get = || Fail("Could not verify this file's encryption record.".into());
        let epoch = file.meta["epoch"]
            .as_u64()
            .filter(|n| (1..=9_007_199_254_740_991).contains(n))
            .ok_or_else(get)?;
        let device = file.meta["device"].as_str().ok_or_else(get)?;
        let ct = e2ee::unb64(
            file.meta["ct"]
                .as_str()
                .filter(|text| text.len() <= 8192)
                .ok_or_else(get)?,
            None,
        )?;
        let iv = e2ee::unb64(file.meta["iv"].as_str().ok_or_else(get)?, Some(12))?;
        let (secret, signer) = {
            let state = self.lock();
            let secret = state
                .secrets
                .get(&(channel.to_owned(), epoch))
                .cloned()
                .ok_or_else(get)?;
            let signer = state
                .trust
                .pinned
                .get(device)
                .filter(|bundle| bundle.user_id == file.uploader.id)
                .cloned()
                .ok_or_else(get)?;
            (secret, signer)
        };
        let key = e2ee::derive_key(&secret, "files", channel, epoch);
        let plain = e2ee::decrypt(&key, &iv, &ct, aad(channel, epoch, device).as_bytes())?;
        let record: Record = serde_json::from_slice(&plain).map_err(|_| get())?;
        if !e2ee::verify(
            &signer,
            &record.signature_input(channel, epoch),
            &record.sig,
        ) {
            return Err(get());
        }
        Ok(record)
    }

    async fn download_file(self: &Arc<Self>, file: ChannelFile, path: PathBuf) -> Result<()> {
        if !files::valid_id(&file.id) || file.size == 0 || file.size > files::LIMIT as u64 {
            return fail("Channel files are limited to 64 MiB per transfer.");
        }
        if file.meta.is_null() {
            return fail("This file has no verifiable encryption record.");
        }
        let channel = &file.channel_id;
        let epoch = file.meta["epoch"]
            .as_u64()
            .ok_or_else(|| Fail("Invalid file epoch.".into()))?;
        if !self.lock().held(channel, epoch) {
            self.sync(channel, true).await?;
            if !self
                .until(super::SHARE_WAIT, |s| s.held(channel, epoch))
                .await
            {
                return fail("This file's encryption key is unavailable.");
            }
        }
        let record = self.open_file_record(&file)?;
        let request = Request::get(format!("/api/files/{}", file.id));
        let bytes = self
            .media
            .request(request, Bytes::new(), file.size as usize)
            .await?;
        if bytes.len() != file.size as usize {
            return fail("The download is incomplete.");
        }
        blocking(move || {
            let key = Zeroizing::new(e2ee::unb64(&record.key, Some(32))?);
            let iv = e2ee::unb64(&record.iv, Some(12))?;
            let plain = e2ee::decrypt(
                key.as_slice().try_into().expect("32-byte key"),
                &iv,
                &bytes,
                b"",
            )?;
            files::save_new(&plain, path)
        })
        .await?
    }
}

fn prepare(path: PathBuf, limit: usize) -> Result<(Record, Vec<u8>)> {
    let read = || Fail("Cannot read this file.".into());
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| s.len() <= 255 && !s.chars().any(char::is_control))
        .ok_or_else(read)?
        .to_owned();
    if !path.is_file() {
        return Err(read());
    }
    let mut plain = Zeroizing::new(Vec::new());
    std::fs::File::open(&path)
        .map_err(|_| read())?
        .take(limit as u64 + 1)
        .read_to_end(&mut plain)
        .map_err(|_| read())?;
    if plain.is_empty() || plain.len() > limit {
        return fail("Choose a nonempty file within the server's limit and 64 MiB desktop limit.");
    }
    let key = Zeroizing::new(e2ee::random::<32>()?);
    let iv = e2ee::random::<12>()?;
    let ciphertext = e2ee::encrypt(&key, iv, &plain, b"")?;
    Ok((
        Record {
            name,
            mime: "application/octet-stream".into(),
            key: B64.encode(*key),
            iv: B64.encode(iv),
            sig: String::new(),
        },
        ciphertext,
    ))
}
