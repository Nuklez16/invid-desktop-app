//! The loopback WebSocket that carries a screen share's frames to the page.
//!
//! WebRTC needs the frames as a MediaStreamTrack in the page, and Tauri's IPC
//! is too slow for raw video, so the page opens a WebSocket to
//! `ws://127.0.0.1:PORT/TOKEN` and draws what arrives into a track. Only one
//! client is served: the first whose path is the random token and whose
//! `Origin` is the app's own. Anything else is refused and the socket keeps
//! waiting for the right client until `CLIENT_WAIT` passes. A few upgrade
//! requests are heard at once, so a connection that sends nothing cannot hold
//! up the page's.
//!
//! Every message is binary and starts with its type:
//! - 1, video: width u32, height u32 (little-endian), then the I420 planes
//!   (Y, then U, then V), BT.709 limited range. The page stamps each frame's
//!   time as it arrives, on one clock for the whole share.
//! - 2, audio: sample rate u32, channels u8, then interleaved f32 PCM.
//! - 3, ended: a UTF-8 reason. The socket closes after it.
//! - 4, sound ended: no body. The sound stopped while the picture goes on.
//!
//! Video is latest-only: when the page reads slowly, frames are replaced
//! rather than queued. Audio has a short queue and drops when it is full.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep_until, timeout};

/// How long the socket waits for the page to connect before giving up.
const CLIENT_WAIT: Duration = Duration::from_secs(15);
/// How long a connection may take to send its upgrade request.
const REQUEST_WAIT: Duration = Duration::from_secs(2);
/// Upgrade requests heard at once; connections beyond these are closed.
const HANDSHAKES: usize = 4;
const REQUEST_MAX: usize = 8 * 1024;
/// Nothing but control frames is expected from the page.
const CLIENT_FRAME_MAX: u64 = 4 * 1024;
/// WebRTC ends a track's stream when no frame comes for a while, and Windows
/// sends no frames while the picture does not change, so the last frame is
/// sent again after this long.
const RESEND_AFTER: Duration = Duration::from_secs(1);
/// About 320 ms of 10 ms audio chunks.
pub const AUDIO_QUEUE: usize = 32;

pub const VIDEO: u8 = 1;
pub const AUDIO: u8 = 2;
pub const ENDED: u8 = 3;
pub const SOUND_ENDED: u8 = 4;
/// Type, width and height.
pub const VIDEO_HEADER: usize = 1 + 4 + 4;

const OPCODE_BINARY: u8 = 0x2;
const OPCODE_CLOSE: u8 = 0x8;
const OPCODE_PING: u8 = 0x9;
const OPCODE_PONG: u8 = 0xA;
const ACCEPT_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

pub type Packet = Arc<Vec<u8>>;

/// The capture side of a share: video and audio threads send here.
#[derive(Clone)]
pub struct Feed {
    pub video: watch::Sender<Option<Packet>>,
    pub audio: mpsc::Sender<Vec<u8>>,
    pub ended: watch::Sender<Option<String>>,
}

/// The socket side of a share.
pub struct Receivers {
    video: watch::Receiver<Option<Packet>>,
    audio: mpsc::Receiver<Vec<u8>>,
    ended: watch::Receiver<Option<String>>,
}

pub fn feed() -> (Feed, Receivers) {
    let (video, video_rx) = watch::channel(None);
    let (audio, audio_rx) = mpsc::channel(AUDIO_QUEUE);
    let (ended, ended_rx) = watch::channel(None);
    (Feed { video, audio, ended }, Receivers { video: video_rx, audio: audio_rx, ended: ended_rx })
}

impl Feed {
    /// Ends the share with a reason the page can show. The first reason wins.
    pub fn end(&self, reason: &str) {
        self.ended.send_if_modified(|current| {
            if current.is_some() {
                return false;
            }
            *current = Some(reason.to_string());
            true
        });
    }
}

/// The start of a video message; the I420 planes follow.
pub fn video_header(width: u32, height: u32) -> [u8; VIDEO_HEADER] {
    let mut header = [0u8; VIDEO_HEADER];
    header[0] = VIDEO;
    header[1..5].copy_from_slice(&width.to_le_bytes());
    header[5..9].copy_from_slice(&height.to_le_bytes());
    header
}

/// An audio message from interleaved f32 samples, already little-endian.
pub fn audio_message(sample_rate: u32, channels: u8, samples: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(6 + samples.len());
    message.push(AUDIO);
    message.extend_from_slice(&sample_rate.to_le_bytes());
    message.push(channels);
    message.extend_from_slice(samples);
    message
}

/// Tells the page the sound stopped; it goes through the audio queue, after
/// the last sound sent.
pub fn sound_ended_message() -> Vec<u8> {
    vec![SOUND_ENDED]
}

fn ended_message(reason: &str) -> Vec<u8> {
    let mut message = Vec::with_capacity(1 + reason.len());
    message.push(ENDED);
    message.extend_from_slice(reason.as_bytes());
    message
}

/// A fresh 128-bit token for the socket's path, as hex.
pub fn new_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    ::aws_lc_rs::rand::fill(&mut bytes).map_err(|_| "Could not start screen capture.".to_string())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The page's origin: the app's own pages, and the Vite server in development.
/// WebView2 serves the app as http://tauri.localhost; https:// is what it
/// would use with `useHttpsScheme`, tauri://localhost what other systems use.
fn origin_allowed(origin: &str) -> bool {
    matches!(origin, "http://tauri.localhost" | "https://tauri.localhost" | "tauri://localhost")
        || (cfg!(debug_assertions) && origin == "http://localhost:1420")
}

#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// Not a complete HTTP request.
    Malformed,
    /// Wrong path or origin: 403.
    Forbidden,
    /// Right client, but not a WebSocket upgrade: 400.
    NotWebSocket,
}

/// Checks an upgrade request and returns its `Sec-WebSocket-Accept` value.
fn check_request(request: &[u8], token: &str) -> Result<String, Refusal> {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut parsed = httparse::Request::new(&mut headers);
    match parsed.parse(request) {
        Ok(httparse::Status::Complete(_)) => {}
        _ => return Err(Refusal::Malformed),
    }
    let header = |name: &str| {
        parsed
            .headers
            .iter()
            .find(|header| header.name.eq_ignore_ascii_case(name))
            .and_then(|header| std::str::from_utf8(header.value).ok())
            .map(str::trim)
    };

    let expected = format!("/{token}");
    let path = parsed.path.unwrap_or("");
    let path_matches = path.len() == expected.len()
        && ::aws_lc_rs::constant_time::verify_slices_are_equal(path.as_bytes(), expected.as_bytes()).is_ok();
    if parsed.method != Some("GET") || !path_matches || !header("origin").is_some_and(origin_allowed) {
        return Err(Refusal::Forbidden);
    }

    let has_token = |value: Option<&str>, wanted: &str| {
        value.is_some_and(|value| value.split(',').any(|part| part.trim().eq_ignore_ascii_case(wanted)))
    };
    let key = header("sec-websocket-key").filter(|key| !key.is_empty());
    if !has_token(header("upgrade"), "websocket")
        || !has_token(header("connection"), "upgrade")
        || header("sec-websocket-version") != Some("13")
    {
        return Err(Refusal::NotWebSocket);
    }
    let key = key.ok_or(Refusal::NotWebSocket)?;
    Ok(accept_key(key))
}

fn accept_key(key: &str) -> String {
    let digest = ::aws_lc_rs::digest::digest(
        &::aws_lc_rs::digest::SHA1_FOR_LEGACY_USE_ONLY,
        format!("{key}{ACCEPT_GUID}").as_bytes(),
    );
    base64::engine::general_purpose::STANDARD.encode(digest.as_ref())
}

/// The header of an unmasked, final server frame.
fn frame_header(opcode: u8, length: usize) -> ([u8; 10], usize) {
    let mut header = [0u8; 10];
    header[0] = 0x80 | opcode;
    if length < 126 {
        header[1] = length as u8;
        (header, 2)
    } else if length <= usize::from(u16::MAX) {
        header[1] = 126;
        header[2..4].copy_from_slice(&(length as u16).to_be_bytes());
        (header, 4)
    } else {
        header[1] = 127;
        header[2..10].copy_from_slice(&(length as u64).to_be_bytes());
        (header, 10)
    }
}

async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let (header, used) = frame_header(opcode, payload.len());
    writer.write_all(&header[..used]).await?;
    writer.write_all(payload).await?;
    writer.flush().await
}

/// Reads one frame from the page. Client frames are always masked.
async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<(u8, Vec<u8>)> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidData, "bad WebSocket frame");
    let mut start = [0u8; 2];
    reader.read_exact(&mut start).await?;
    let opcode = start[0] & 0x0F;
    if start[1] & 0x80 == 0 {
        return Err(invalid());
    }
    let length = match start[1] & 0x7F {
        126 => u64::from(reader.read_u16().await?),
        127 => reader.read_u64().await?,
        short => u64::from(short),
    };
    if length > CLIENT_FRAME_MAX {
        return Err(invalid());
    }
    let mut mask = [0u8; 4];
    reader.read_exact(&mut mask).await?;
    let mut payload = vec![0u8; length as usize];
    reader.read_exact(&mut payload).await?;
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte ^= mask[index % 4];
    }
    Ok((opcode, payload))
}

/// Waits for the page, then sends it the share until the share ends or the
/// page goes away. Returning ends the share.
pub async fn serve(listener: TcpListener, token: String, receivers: Receivers) {
    let Ok(Some(stream)) = timeout(CLIENT_WAIT, accept_client(&listener, &token)).await else {
        return;
    };
    drop(listener);
    stream_to(stream, receivers).await;
}

async fn accept_client(listener: &TcpListener, token: &str) -> Option<TcpStream> {
    let mut handshakes = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) if handshakes.len() < HANDSHAKES => {
                    handshakes.spawn(handshake(stream, token.to_owned()));
                }
                // Dropped: closed at once.
                Ok(_) => {}
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(Ok(Some(stream))) = handshakes.join_next() => return Some(stream),
        }
    }
}

/// Answers one upgrade request: the page's gets its connection back.
async fn handshake(mut stream: TcpStream, token: String) -> Option<TcpStream> {
    let request = timeout(REQUEST_WAIT, read_request(&mut stream)).await.ok()?.ok()?;
    let reply = match check_request(&request, &token) {
        Ok(accept) => format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        ),
        Err(Refusal::NotWebSocket) => "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
        Err(_) => "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
    };
    stream.write_all(reply.as_bytes()).await.ok()?;
    if !reply.starts_with("HTTP/1.1 101") {
        return None;
    }
    let _ = stream.set_nodelay(true);
    Some(stream)
}

/// Reads up to the blank line that ends the request's headers.
async fn read_request(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut request = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await?;
        if read == 0 || request.len() + read > REQUEST_MAX {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        request.extend_from_slice(&chunk[..read]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            return Ok(request);
        }
    }
}

enum FromPage {
    Ping(Vec<u8>),
    Gone,
}

async fn stream_to(stream: TcpStream, mut receivers: Receivers) {
    let (mut reader, mut writer) = stream.into_split();
    let (page_tx, mut page) = mpsc::channel(4);
    let listen = tokio::spawn(async move {
        loop {
            let event = match read_frame(&mut reader).await {
                Ok((OPCODE_PING, payload)) => FromPage::Ping(payload),
                Ok((OPCODE_CLOSE, _)) | Err(_) => FromPage::Gone,
                Ok(_) => continue,
            };
            let gone = matches!(event, FromPage::Gone);
            if page_tx.send(event).await.is_err() || gone {
                return;
            }
        }
    });

    let mut last: Option<Packet> = None;
    let mut resend_at = Instant::now() + RESEND_AFTER;
    loop {
        let sent = tokio::select! {
            changed = receivers.ended.changed() => {
                let reason = if changed.is_ok() { receivers.ended.borrow().clone() } else { None };
                let reason = reason.unwrap_or_else(|| "The screen share stopped.".into());
                let _ = write_frame(&mut writer, OPCODE_BINARY, &ended_message(&reason)).await;
                let _ = write_frame(&mut writer, OPCODE_CLOSE, &1000u16.to_be_bytes()).await;
                break;
            }
            changed = receivers.video.changed() => {
                if changed.is_err() {
                    break;
                }
                let Some(packet) = receivers.video.borrow_and_update().clone() else { continue };
                resend_at = Instant::now() + RESEND_AFTER;
                let result = write_frame(&mut writer, OPCODE_BINARY, &packet).await;
                last = Some(packet);
                result
            }
            Some(chunk) = receivers.audio.recv() => write_frame(&mut writer, OPCODE_BINARY, &chunk).await,
            () = sleep_until(resend_at) => {
                resend_at = Instant::now() + RESEND_AFTER;
                let Some(packet) = &last else { continue };
                write_frame(&mut writer, OPCODE_BINARY, packet).await
            }
            event = page.recv() => match event {
                Some(FromPage::Ping(payload)) => write_frame(&mut writer, OPCODE_PONG, &payload).await,
                Some(FromPage::Gone) | None => break,
            },
        };
        if sent.is_err() {
            break;
        }
    }
    listen.abort();
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn request(path: &str, origin: &str) -> Vec<u8> {
        format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:5000\r\nUpgrade: websocket\r\nConnection: keep-alive, Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nOrigin: {origin}\r\n\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn accepts_only_the_token_path_from_the_app() {
        // The accept value from RFC 6455's example.
        assert_eq!(
            check_request(&request(&format!("/{TOKEN}"), "http://tauri.localhost"), TOKEN),
            Ok("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=".into())
        );
        let wrong_path = format!("/{}", "0".repeat(32));
        assert_eq!(check_request(&request(&wrong_path, "http://tauri.localhost"), TOKEN), Err(Refusal::Forbidden));
        assert_eq!(check_request(&request("/", "http://tauri.localhost"), TOKEN), Err(Refusal::Forbidden));
        let longer = format!("/{TOKEN}x");
        assert_eq!(check_request(&request(&longer, "http://tauri.localhost"), TOKEN), Err(Refusal::Forbidden));
        let path = format!("/{TOKEN}");
        assert_eq!(check_request(&request(&path, "https://evil.example"), TOKEN), Err(Refusal::Forbidden));
        assert_eq!(check_request(&request(&path, "null"), TOKEN), Err(Refusal::Forbidden));
        let no_origin = String::from_utf8(request(&path, "x")).unwrap().replace("Origin: x\r\n", "");
        assert_eq!(check_request(no_origin.as_bytes(), TOKEN), Err(Refusal::Forbidden));
        let plain =
            String::from_utf8(request(&path, "http://tauri.localhost")).unwrap().replace("Upgrade: websocket\r\n", "");
        assert_eq!(check_request(plain.as_bytes(), TOKEN), Err(Refusal::NotWebSocket));
        assert_eq!(check_request(b"GET / HTTP/1.1\r\n", TOKEN), Err(Refusal::Malformed));
    }

    #[test]
    fn allows_the_app_origins() {
        assert!(origin_allowed("http://tauri.localhost"));
        assert!(origin_allowed("tauri://localhost"));
        assert!(!origin_allowed("http://tauri.localhost.evil.example"));
        assert!(!origin_allowed("http://127.0.0.1:1420"));
        assert_eq!(origin_allowed("http://localhost:1420"), cfg!(debug_assertions));
    }

    #[test]
    fn tokens_are_random_hex() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn frames_messages() {
        let header = video_header(1920, 1080);
        assert_eq!(header[0], VIDEO);
        assert_eq!(&header[1..5], &1920u32.to_le_bytes());
        assert_eq!(&header[5..9], &1080u32.to_le_bytes());
        assert_eq!(sound_ended_message(), [SOUND_ENDED]);

        let audio = audio_message(48_000, 2, &[1, 2, 3, 4]);
        assert_eq!(audio, [AUDIO, 0x80, 0xBB, 0, 0, 2, 1, 2, 3, 4]);
        assert_eq!(ended_message("Gone"), b"\x03Gone");

        assert_eq!(frame_header(OPCODE_BINARY, 5), ([0x82, 5, 0, 0, 0, 0, 0, 0, 0, 0], 2));
        assert_eq!(frame_header(OPCODE_BINARY, 300).0[..4], [0x82, 126, 1, 44]);
        assert_eq!(frame_header(OPCODE_BINARY, 70_000).0, [0x82, 127, 0, 0, 0, 0, 0, 1, 0x11, 0x70]);
    }

    #[test]
    fn ends_once() {
        let (feed, receivers) = feed();
        feed.end("The window was closed.");
        feed.end("Screen capture failed.");
        assert_eq!(receivers.ended.borrow().as_deref(), Some("The window was closed."));
    }

    #[tokio::test]
    async fn reads_masked_frames() {
        // "Hello" masked, from RFC 6455 section 5.7.
        let bytes: &[u8] = &[0x89, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58];
        let mut reader = bytes;
        assert_eq!(read_frame(&mut reader).await.unwrap(), (OPCODE_PING, b"Hello".to_vec()));
        let mut unmasked: &[u8] = &[0x89, 0x05, b'H', b'e', b'l', b'l', b'o'];
        assert!(read_frame(&mut unmasked).await.is_err());
    }

    #[tokio::test]
    async fn a_silent_connection_does_not_hold_up_the_page() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_feed, receivers) = feed();
        let _server = tokio::spawn(serve(listener, TOKEN.into(), receivers));
        let _silent = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut page = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        page.write_all(&request(&format!("/{TOKEN}"), "http://tauri.localhost")).await.unwrap();
        let mut reply = [0u8; 12];
        timeout(Duration::from_millis(500), page.read_exact(&mut reply)).await.unwrap().unwrap();
        assert_eq!(&reply, b"HTTP/1.1 101");
    }

    #[tokio::test]
    async fn serves_one_client_and_resends_still_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (feed, receivers) = feed();
        let server = tokio::spawn(serve(listener, TOKEN.into(), receivers));

        let mut stranger = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stranger.write_all(&request("/nope", "http://tauri.localhost")).await.unwrap();
        let mut reply = String::new();
        stranger.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 403"));

        let mut page = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        page.write_all(&request(&format!("/{TOKEN}"), "http://tauri.localhost")).await.unwrap();
        let mut reply = [0u8; 129];
        page.read_exact(&mut reply).await.unwrap();
        assert!(reply.starts_with(b"HTTP/1.1 101"));

        let mut frame = video_header(2, 2).to_vec();
        frame.extend_from_slice(&[16; 6]);
        feed.video.send_replace(Some(Arc::new(frame.clone())));
        let mut message = [0u8; 2 + VIDEO_HEADER + 6];
        page.read_exact(&mut message).await.unwrap();
        assert_eq!(&message[2..], &frame[..]);
        // Nothing new: the same picture again a second later.
        page.read_exact(&mut message).await.unwrap();
        assert_eq!(&message[2..], &frame[..]);

        // Sound, then word that it stopped, in order.
        let sound = audio_message(48_000, 2, &[0; 8]);
        feed.audio.try_send(sound.clone()).unwrap();
        feed.audio.try_send(sound_ended_message()).unwrap();
        let mut audio = [0u8; 2 + 6 + 8];
        page.read_exact(&mut audio).await.unwrap();
        assert_eq!(&audio[2..], &sound[..]);
        let mut lost = [0u8; 3];
        page.read_exact(&mut lost).await.unwrap();
        assert_eq!(lost[2], SOUND_ENDED);

        feed.end("The window was closed.");
        let mut ended = [0u8; 2 + 1 + 22];
        page.read_exact(&mut ended).await.unwrap();
        assert_eq!(&ended[3..], b"The window was closed.");
        server.await.unwrap();
    }
}
