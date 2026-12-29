//! The website's live connection for direct messages: Socket.IO over a
//! WebSocket to `wss://invid.au/socket.io/`, authenticated with the access
//! token as the mobile app does (`handshake.auth.token`). It tells the views
//! at once when the inbox changes, when something changes in an open
//! conversation, and who is typing; the views still fetch over HTTPS, and
//! their polls stay as the fallback when this connection is down.
//!
//! The website treats a token it no longer accepts by keeping the socket as
//! a guest, never by closing it: it says `presence:revoked` when one expires
//! on a connection, and says nothing when one connects. Either is answered
//! with a fresh token and a new connection, as is a connection that is not
//! sent the inbox (only a signed-in one is). `dm:rooms:lost` is answered
//! with a new connection.
//! A connected socket counts as online on the website, as the heartbeat
//! does; `activity:ping` is never sent, so idle still follows the heartbeat.
//!
//! "Viewing" a conversation stops the website notifying this person about
//! it anywhere (push, email, `dm:notify`), so it is set only while the
//! window is in front with that conversation open.

use super::wire::{self, Incoming};
use super::{Cancel, Error};
use crate::account::{HOST, site_tls};
use crate::migration::NativeProfile;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};
use tokio::time::{sleep_until, timeout};
use tokio_tungstenite::tungstenite::{
    Message, client::IntoClientRequest, protocol::WebSocketConfig,
};
use zeroize::Zeroizing;

/// The longest wait for the connection, the website's handshake and its
/// acceptance.
const CONNECT_WITHIN: Duration = Duration::from_secs(15);
/// The website sends a signed-in socket the inbox within this long.
const SIGNED_IN_WITHIN: Duration = Duration::from_secs(10);
/// A connection that lasted this long starts the waits again from the first.
const STEADY: Duration = Duration::from_secs(60);
/// Waits between attempts double from the first to the last.
const RETRY_FIRST: Duration = Duration::from_secs(1);
const RETRY_LAST: Duration = Duration::from_secs(30);
/// `dm:typing` at most this often for one conversation; the website clears
/// a typist 4 seconds after their last one.
const TYPING_EVERY: Duration = Duration::from_secs(2);
/// No keystroke for this long sends `dm:stop_typing`.
const TYPING_IDLE: Duration = Duration::from_secs(3);
/// The most names kept from one typing list, and characters of each.
const MAX_TYPISTS: usize = 20;
const MAX_NAME: usize = 64;

/// Whether the live connection is up now. While it is, the views are told
/// when something changes and ask the website far less often.
static UP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(super) fn up() -> bool {
    UP.load(std::sync::atomic::Ordering::Relaxed)
}

/// Marks the connection up, and down again when dropped: on a lost
/// connection, a sign-out, or the views letting go of it.
struct Up;
impl Up {
    fn new() -> Self {
        UP.store(true, std::sync::atomic::Ordering::Relaxed);
        Self
    }
}
impl Drop for Up {
    fn drop(&mut self) {
        UP.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What the live connection reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Update {
    /// Connected, with every open conversation joined again.
    Connected,
    /// The connection dropped: who is typing is no longer known.
    Lost,
    /// The conversation list, the unread counts or the notifications
    /// changed: fetch them again.
    Inbox,
    /// Something changed in an open conversation: a message, an edit, a
    /// reaction or who is in it. Fetch it again.
    Conversation(String),
    /// How far people have read an open conversation: the newest message
    /// each has seen, by user id. Nothing needs fetching, and the list may
    /// leave people out, so a cursor only ever moves forward.
    Seen {
        conversation: String,
        cursors: Vec<(u64, u64)>,
    },
    /// An attachment finished processing (the website does not say where).
    Attachment,
    /// Who is typing in a conversation now, by name, never this person.
    Typing {
        conversation: String,
        names: Vec<String>,
    },
}

enum Command {
    Open { conversation: String, viewing: bool },
    Close(String),
    Typing(String),
    StopTyping,
    Seen { conversation: String, message: u64 },
}

/// What the live connection reports, while it is held. Dropping it
/// disconnects.
pub struct Live {
    rx: mpsc::Receiver<Update>,
    _task: Cancel,
}

impl Live {
    pub async fn next(&mut self) -> Option<Update> {
        self.rx.recv().await
    }
}

/// What to follow and say on the live connection.
#[derive(Clone)]
pub struct LiveHandle {
    commands: mpsc::UnboundedSender<Command>,
}

impl LiveHandle {
    /// Follow a conversation that is open on screen: its messages, changes
    /// and typing. `viewing` while the window is in front with it showing
    /// (the website then does not notify this person about it). Call again
    /// when that changes.
    pub fn open(&self, conversation: String, viewing: bool) {
        let _ = self.commands.send(Command::Open {
            conversation,
            viewing,
        });
    }

    /// Stop following a conversation.
    pub fn close(&self, conversation: String) {
        let _ = self.commands.send(Command::Close(conversation));
    }

    /// A keystroke in a conversation's message box. Sent on at most every
    /// 2 seconds; 3 seconds without one says this person stopped.
    pub fn typing(&self, conversation: String) {
        let _ = self.commands.send(Command::Typing(conversation));
    }

    /// The newest message from someone else in a followed conversation was
    /// read: the website shows it as seen at once (`dm:seen`).
    pub fn seen(&self, conversation: String, message: u64) {
        let _ = self.commands.send(Command::Seen {
            conversation,
            message,
        });
    }

    /// The message was sent or the box emptied.
    pub fn stop_typing(&self) {
        let _ = self.commands.send(Command::StopTyping);
    }
}

pub(super) fn start(
    runtime: &tokio::runtime::Handle,
    profile: Arc<NativeProfile>,
) -> (Live, LiveHandle) {
    let (tx, rx) = mpsc::channel(64);
    let (commands, inbox) = mpsc::unbounded_channel();
    let job = runtime.spawn(run(profile, tx, inbox));
    (
        Live {
            rx,
            _task: Cancel(job.abort_handle()),
        },
        LiveHandle { commands },
    )
}

/// How a connection ended.
enum End {
    /// Sign-out, or the views let go: stop.
    Stop,
    /// The website no longer accepts the token.
    Revoked,
    /// The connection failed or dropped.
    Dropped,
}

/// What is followed, kept across connections.
#[derive(Default)]
struct Rooms {
    /// Each followed conversation, and whether it is viewed.
    open: HashMap<String, bool>,
    /// The conversation being typed in: when the last keystroke came and
    /// when `dm:typing` was last sent.
    typing: Option<(String, Instant, Option<Instant>)>,
}

impl Rooms {
    /// Note a command; returns the frames to send when connected.
    fn apply(&mut self, command: Command, now: Instant) -> Vec<String> {
        match command {
            Command::Open {
                conversation,
                viewing,
            } => match self.open.insert(conversation.clone(), viewing) {
                Some(old) if old == viewing => vec![],
                Some(_) => vec![wire::event(
                    "dm:viewing",
                    &viewing_payload(&conversation, viewing),
                    None,
                )],
                None => vec![join(&conversation, viewing)],
            },
            Command::Close(conversation) => {
                let mut out = vec![];
                if self
                    .typing
                    .as_ref()
                    .is_some_and(|(c, ..)| *c == conversation)
                {
                    self.typing = None;
                }
                if self.open.remove(&conversation).is_some() {
                    out.push(wire::event(
                        "dm:leave",
                        &json!({"conversationId": conversation}),
                        None,
                    ));
                }
                out
            }
            Command::Typing(conversation) => {
                if !self.open.contains_key(&conversation) {
                    return vec![];
                }
                let mut out = vec![];
                let sent = match self.typing.take() {
                    Some((c, _, sent)) if c == conversation => sent,
                    Some((other, _, Some(_))) => {
                        out.push(stop(&other));
                        None
                    }
                    _ => None,
                };
                let due = sent.is_none_or(|at| now.duration_since(at) >= TYPING_EVERY);
                if due {
                    out.push(wire::event(
                        "dm:typing",
                        &json!({"conversationId": conversation}),
                        None,
                    ));
                }
                self.typing = Some((conversation, now, if due { Some(now) } else { sent }));
                out
            }
            // Only said while connected and following it: the website has
            // the read from the HTTPS fetch either way.
            Command::Seen {
                conversation,
                message,
            } => {
                if self.open.contains_key(&conversation) {
                    vec![wire::event(
                        "dm:seen",
                        &json!({"conversationId": conversation, "messageId": message}),
                        None,
                    )]
                } else {
                    vec![]
                }
            }
            Command::StopTyping => match self.typing.take() {
                Some((c, _, Some(_))) => vec![stop(&c)],
                _ => vec![],
            },
        }
    }

    /// When typing goes quiet, if anything is being typed.
    fn quiet_at(&self) -> Option<Instant> {
        self.typing
            .as_ref()
            .filter(|(.., sent)| sent.is_some())
            .map(|(_, last, _)| *last + TYPING_IDLE)
    }

    /// Every open conversation, joined again on a new connection.
    fn rejoin(&self) -> Vec<String> {
        self.open
            .iter()
            .map(|(c, viewing)| join(c, *viewing))
            .collect()
    }
}

fn viewing_payload(conversation: &str, viewing: bool) -> Value {
    // `upToMessageId: null` cancels none of the website's pending email or
    // Discord deliveries (leaving it out would cancel them all): those stay
    // the website's to decide, as before this connection.
    json!({
        "conversationId": conversation,
        "viewing": viewing,
        "upToMessageId": null,
    })
}

fn join(conversation: &str, viewing: bool) -> String {
    // Acknowledged: an `unauthenticated` refusal means the token was not taken.
    wire::event(
        "dm:join",
        &viewing_payload(conversation, viewing),
        Some(JOIN_ACK),
    )
}

fn stop(conversation: &str) -> String {
    wire::event(
        "dm:stop_typing",
        &json!({"conversationId": conversation}),
        None,
    )
}

/// Every join asks for the same acknowledgement id: only a refusal matters.
const JOIN_ACK: u64 = 1;

/// An update for a website event, or why the connection must end.
fn read_event(name: &str, data: &Value, me: &str) -> Result<Option<Update>, End> {
    let conversation = || {
        data["conversationId"]
            .as_str()
            .filter(|c| !c.is_empty() && c.len() <= 128)
            .map(str::to_owned)
    };
    Ok(match name {
        "inbox:update" | "notifications:update" => Some(Update::Inbox),
        "dm:message" | "dm:message:update" | "dm:reaction:update" | "dm:participants:update" => {
            conversation().map(Update::Conversation)
        }
        // The website says this to everyone in the conversation each time
        // one of them fetches it, the fetcher included: fetching again for
        // it would never end. An update that cannot be read is fetched.
        "dm:seen:update" => conversation().map(|conversation| match seen_by(&data["seenBy"]) {
            Some(cursors) => Update::Seen {
                conversation,
                cursors,
            },
            None => Update::Conversation(conversation),
        }),
        "dm:attachment:update" => Some(Update::Attachment),
        "dm:typing" | "dm:typing:list" => conversation().map(|conversation| Update::Typing {
            conversation,
            names: data["typingUsers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|n| !n.is_empty() && !n.eq_ignore_ascii_case(me))
                .map(|n| n.chars().take(MAX_NAME).collect())
                .take(MAX_TYPISTS)
                .collect(),
        }),
        "presence:revoked" => return Err(End::Revoked),
        // Rooms dropped when a token, a session or a membership ended: a new
        // connection joins again, and finds out which it was.
        "dm:rooms:lost" => return Err(End::Dropped),
        _ => None,
    })
}

/// The read cursors of a `dm:seen:update`: user id to message id.
fn seen_by(value: &Value) -> Option<Vec<(u64, u64)>> {
    let id = |n: u64| (1..=super::MAX_ID).contains(&n).then_some(n);
    value
        .as_object()
        .filter(|all| all.len() <= super::MAX_PEOPLE)?
        .iter()
        .map(|(user, at)| Some((id(user.parse().ok()?)?, id(at.as_u64()?)?)))
        .collect()
}

async fn run(
    profile: Arc<NativeProfile>,
    tx: mpsc::Sender<Update>,
    mut commands: mpsc::UnboundedReceiver<Command>,
) {
    let mut ended = profile.sign_outs().await;
    let Ok(Some(user)) = profile.remembered().await else {
        return;
    };
    let mut rooms = Rooms::default();
    let mut failed: Option<Zeroizing<String>> = None;
    let mut retry = RETRY_FIRST;
    loop {
        if ended.has_changed().unwrap_or(true) {
            return;
        }
        let end = match profile.live_token(user.id, failed.take()).await {
            Ok(token) => {
                let began = Instant::now();
                let (end, connected) = connection(
                    &token,
                    &user.username,
                    &mut rooms,
                    &tx,
                    &mut commands,
                    &mut ended,
                )
                .await;
                if connected {
                    if began.elapsed() >= STEADY {
                        retry = RETRY_FIRST;
                    }
                    if tx.send(Update::Lost).await.is_err() {
                        return;
                    }
                }
                if matches!(end, End::Revoked) {
                    failed = Some(token);
                }
                end
            }
            Err(crate::account::Error::Expired | crate::account::Error::Refused) => End::Stop,
            Err(_) => End::Dropped,
        };
        if matches!(end, End::Stop) {
            return;
        }
        // Wait, still noting what the views open and close meanwhile.
        let wake = tokio::time::Instant::now() + retry;
        retry = (retry * 2).min(RETRY_LAST);
        loop {
            tokio::select! {
                biased;
                _ = ended.changed() => return,
                command = commands.recv() => match command {
                    Some(command) => drop(rooms.apply(command, Instant::now())),
                    None => return,
                },
                _ = sleep_until(wake) => break,
            }
        }
    }
}

/// One connection to the website, until it ends. Also says whether it was
/// accepted.
async fn connection(
    token: &str,
    me: &str,
    rooms: &mut Rooms,
    tx: &mpsc::Sender<Update>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    ended: &mut watch::Receiver<u64>,
) -> (End, bool) {
    let Ok(Ok(tls)) = timeout(CONNECT_WITHIN, site_tls()).await else {
        return (End::Dropped, false);
    };
    let url = format!("wss://{HOST}/socket.io/?EIO=4&transport=websocket");
    session(tls, &url, token, me, rooms, tx, commands, ended).await
}

/// A Socket.IO session over `stream`, connected to the server at `url`.
#[allow(clippy::too_many_arguments)]
async fn session<S>(
    stream: S,
    url: &str,
    token: &str,
    me: &str,
    rooms: &mut Rooms,
    tx: &mpsc::Sender<Update>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    ended: &mut watch::Receiver<u64>,
) -> (End, bool)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let setup = timeout(CONNECT_WITHIN, async {
        let request = url.into_client_request().map_err(|_| Error::Invalid)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(1 << 20))
            .max_frame_size(Some(1 << 20));
        let (mut socket, _) =
            tokio_tungstenite::client_async_with_config(request, stream, Some(config))
                .await
                .map_err(|_| Error::Network)?;
        // Engine.IO's open, then the namespace's acceptance.
        let mut heartbeat = None;
        while let Some(frame) = socket.next().await {
            let Ok(Message::Text(text)) = frame else {
                continue;
            };
            match wire::parse(&text) {
                Incoming::Open {
                    ping_interval,
                    ping_timeout,
                } => {
                    heartbeat = Some(Duration::from_millis(
                        ping_interval.saturating_add(ping_timeout).min(300_000),
                    ));
                    socket
                        .send(Message::text(wire::connect(&json!({ "token": token }))))
                        .await
                        .map_err(|_| Error::Network)?;
                }
                Incoming::Connected => {
                    return heartbeat.map(|h| (socket, h)).ok_or(Error::Invalid);
                }
                Incoming::Refused(_) | Incoming::Close | Incoming::Disconnected => {
                    return Err(Error::Network);
                }
                _ => {}
            }
        }
        Err(Error::Network)
    })
    .await;
    let Ok(Ok((mut socket, heartbeat))) = setup else {
        return (End::Dropped, false);
    };
    let _up = Up::new();
    if tx.send(Update::Connected).await.is_err() {
        return (End::Stop, true);
    }
    for frame in rooms.rejoin() {
        if socket.send(Message::text(frame)).await.is_err() {
            return (End::Dropped, true);
        }
    }
    let mut alive = tokio::time::Instant::now() + heartbeat;
    // The website takes a token it no longer accepts as a guest, silently;
    // only a signed-in socket is sent the inbox on connecting.
    let mut signed_in = false;
    let signed_in_by = tokio::time::Instant::now() + SIGNED_IN_WITHIN;
    let end = loop {
        let quiet = rooms.quiet_at().map(tokio::time::Instant::from_std);
        let mut out = vec![];
        tokio::select! {
            biased;
            _ = ended.changed() => break End::Stop,
            frame = socket.next() => {
                let text = match frame {
                    Some(Ok(Message::Text(text))) => text,
                    Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break End::Dropped,
                    Some(Ok(_)) => continue,
                };
                alive = tokio::time::Instant::now() + heartbeat;
                match wire::parse(&text) {
                    Incoming::Ping => out.push(wire::PONG.to_owned()),
                    Incoming::Close | Incoming::Disconnected => break End::Dropped,
                    Incoming::Ack(JOIN_ACK, reply)
                        if reply["ok"] == false && reply["reason"] == "unauthenticated" =>
                    {
                        break End::Revoked;
                    }
                    Incoming::Event(name, data) => match read_event(&name, &data, me) {
                        Ok(Some(Update::Inbox)) if !signed_in => {
                            signed_in = true;
                            if tx.send(Update::Inbox).await.is_err() {
                                break End::Stop;
                            }
                        }
                        Ok(Some(update)) => {
                            if tx.send(update).await.is_err() {
                                break End::Stop;
                            }
                        }
                        Ok(None) => {}
                        Err(end) => break end,
                    },
                    _ => {}
                }
            }
            command = commands.recv() => match command {
                Some(command) => out = rooms.apply(command, Instant::now()),
                None => break End::Stop,
            },
            _ = sleep_until(quiet.unwrap_or(alive)), if quiet.is_some() => {
                out = rooms.apply(Command::StopTyping, Instant::now());
            }
            // No ping from the website within its own timeout: it is gone.
            _ = sleep_until(alive) => break End::Dropped,
            _ = sleep_until(signed_in_by), if !signed_in => break End::Revoked,
        }
        for frame in out {
            if socket.send(Message::text(frame)).await.is_err() {
                return (End::Dropped, true);
            }
        }
    };
    let _ = timeout(Duration::from_secs(2), socket.close(None)).await;
    (end, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(out: &[String]) -> Vec<Value> {
        out.iter()
            .map(|f| {
                let body = f.trim_start_matches(|c: char| c.is_ascii_digit());
                serde_json::from_str(body).unwrap()
            })
            .collect()
    }

    #[test]
    fn opening_joins_once_then_only_reports_viewing_and_closing_leaves() {
        let mut rooms = Rooms::default();
        let now = Instant::now();
        let out = rooms.apply(
            Command::Open {
                conversation: "c1".into(),
                viewing: true,
            },
            now,
        );
        // Key order depends on serde_json's features: compare values.
        assert!(out[0].starts_with("421["));
        assert_eq!(
            frames(&out),
            vec![json!(["dm:join", {"conversationId":"c1","upToMessageId":null,"viewing":true}])]
        );
        // The same again sends nothing; a change is a viewing update.
        assert!(
            rooms
                .apply(
                    Command::Open {
                        conversation: "c1".into(),
                        viewing: true,
                    },
                    now
                )
                .is_empty()
        );
        let out = rooms.apply(
            Command::Open {
                conversation: "c1".into(),
                viewing: false,
            },
            now,
        );
        assert_eq!(
            frames(&out),
            vec![
                json!(["dm:viewing", {"conversationId":"c1","viewing":false,"upToMessageId":null}])
            ]
        );
        assert_eq!(rooms.rejoin().len(), 1);
        let out = rooms.apply(Command::Close("c1".into()), now);
        assert_eq!(
            frames(&out),
            vec![json!(["dm:leave", {"conversationId":"c1"}])]
        );
        assert!(rooms.rejoin().is_empty());
        assert!(rooms.apply(Command::Close("c1".into()), now).is_empty());
    }

    #[test]
    fn seen_is_said_only_for_a_followed_conversation() {
        let mut rooms = Rooms::default();
        let now = Instant::now();
        let seen = |c: &str| Command::Seen {
            conversation: c.into(),
            message: 42,
        };
        assert!(rooms.apply(seen("c1"), now).is_empty());
        rooms.apply(
            Command::Open {
                conversation: "c1".into(),
                viewing: true,
            },
            now,
        );
        assert_eq!(
            frames(&rooms.apply(seen("c1"), now)),
            vec![json!(["dm:seen", {"conversationId":"c1","messageId":42}])]
        );
    }

    #[test]
    fn typing_is_sent_at_most_every_two_seconds_and_stops_when_quiet() {
        let mut rooms = Rooms::default();
        let t0 = Instant::now();
        // Not open: nothing is said.
        assert!(rooms.apply(Command::Typing("c1".into()), t0).is_empty());
        rooms.apply(
            Command::Open {
                conversation: "c1".into(),
                viewing: true,
            },
            t0,
        );
        assert_eq!(
            frames(&rooms.apply(Command::Typing("c1".into()), t0)),
            vec![json!(["dm:typing", {"conversationId":"c1"}])]
        );
        assert!(
            rooms
                .apply(
                    Command::Typing("c1".into()),
                    t0 + Duration::from_millis(500)
                )
                .is_empty()
        );
        assert_eq!(
            rooms.quiet_at(),
            Some(t0 + Duration::from_millis(500) + TYPING_IDLE)
        );
        assert_eq!(
            rooms
                .apply(Command::Typing("c1".into()), t0 + TYPING_EVERY)
                .len(),
            1
        );
        assert_eq!(
            frames(&rooms.apply(Command::StopTyping, t0 + TYPING_EVERY)),
            vec![json!(["dm:stop_typing", {"conversationId":"c1"}])]
        );
        assert_eq!(rooms.quiet_at(), None);
        assert!(rooms.apply(Command::StopTyping, t0).is_empty());
    }

    fn heard_json(line: &str, prefix: &str) -> Value {
        serde_json::from_str(line.strip_prefix(prefix).expect(prefix)).unwrap()
    }

    /// Against the socket.io package itself (the website's own, by
    /// default; skipped without it): run with `INVID_SITE_DIR=<directory holding
    /// node_modules/socket.io> cargo test -p invid-core live -- --ignored`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs node and the socket.io package"]
    async fn speaks_socket_io_with_the_real_server() {
        use std::io::BufRead;
        let site = std::env::var("INVID_SITE_DIR").unwrap_or("/srv/invid/app/current".into());
        // CI runs every ignored test; without the package there is nothing
        // to speak to.
        let has_node = std::process::Command::new("node")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if !has_node
            || !std::path::Path::new(&site)
                .join("node_modules/socket.io")
                .is_dir()
        {
            eprintln!("skipped: needs node and {site}/node_modules/socket.io");
            return;
        }
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/live_socket.mjs"
        );
        // Stopped however the test ends.
        struct Server(std::process::Child);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut node = std::process::Command::new("node")
            .args([script, &site])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("node");
        let (said, heard) = std::sync::mpsc::channel::<String>();
        let out = std::io::BufReader::new(node.stdout.take().unwrap());
        let _node = Server(node);
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                let _ = said.send(line);
            }
        });
        let next = || {
            heard
                .recv_timeout(Duration::from_secs(10))
                .expect("server line")
        };
        let port = next().strip_prefix("port ").unwrap().to_owned();
        let url = format!("ws://127.0.0.1:{port}/socket.io/?EIO=4&transport=websocket");
        let addr = format!("127.0.0.1:{port}");
        let connect = || tokio::net::TcpStream::connect(addr.clone());
        let (_end, mut ended) = watch::channel(0u64);

        // A refused token is not a connection.
        let (tx, _rx) = mpsc::channel(64);
        let (_commands, mut inbox) = mpsc::unbounded_channel();
        let (end, accepted) = session(
            connect().await.unwrap(),
            &url,
            "bad",
            "me",
            &mut Rooms::default(),
            &tx,
            &mut inbox,
            &mut ended,
        )
        .await;
        assert!(matches!(end, End::Dropped) && !accepted);

        // A token the website no longer takes connects as a guest, which is
        // never sent the inbox.
        let (end, accepted) = session(
            connect().await.unwrap(),
            &url,
            "guest",
            "me",
            &mut Rooms::default(),
            &tx,
            &mut inbox,
            &mut ended,
        )
        .await;
        assert!(matches!(end, End::Revoked) && accepted);

        let (tx, mut rx) = mpsc::channel(64);
        let (commands, mut inbox) = mpsc::unbounded_channel();
        let mut rooms = Rooms::default();
        rooms.apply(
            Command::Open {
                conversation: "c1".into(),
                viewing: true,
            },
            Instant::now(),
        );
        let stream = connect().await.unwrap();
        let client = tokio::spawn(async move {
            let result = session(
                stream, &url, "good", "me", &mut rooms, &tx, &mut inbox, &mut ended,
            )
            .await;
            drop(_end);
            result
        });
        macro_rules! update {
            () => {
                timeout(Duration::from_secs(10), rx.recv())
                    .await
                    .unwrap()
                    .unwrap()
            };
        }
        assert_eq!(update!(), Update::Connected);
        assert_eq!(
            heard_json(&next(), "join "),
            json!({"conversationId":"c1","upToMessageId":null,"viewing":true})
        );
        // The inbox pushed on connecting, and who is typing, in either order.
        let mut first = [update!(), update!()];
        first.sort_by_key(|u| matches!(u, Update::Typing { .. }));
        assert_eq!(
            first,
            [
                Update::Inbox,
                Update::Typing {
                    conversation: "c1".into(),
                    names: vec!["ana".into()]
                }
            ]
        );
        // Several of the server's 300 ms pings come and are answered.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        commands.send(Command::Typing("c1".into())).unwrap();
        assert_eq!(next(), "typing c1");
        assert_eq!(update!(), Update::Conversation("c1".into()));
        commands.send(Command::StopTyping).unwrap();
        assert_eq!(next(), "stop c1");
        commands
            .send(Command::Open {
                conversation: "c1".into(),
                viewing: false,
            })
            .unwrap();
        assert_eq!(
            heard_json(&next(), "viewing "),
            json!({"conversationId":"c1","upToMessageId":null,"viewing":false})
        );
        commands.send(Command::Close("c1".into())).unwrap();
        assert_eq!(next(), "leave c1");
        let (end, accepted) = timeout(Duration::from_secs(10), client)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(end, End::Dropped) && accepted);
    }

    #[test]
    fn events_become_updates_without_this_person_and_revocation_ends() {
        let typing = json!({"conversationId":"c1","typingUsers":["Sam","ana",""]});
        assert_eq!(
            read_event("dm:typing", &typing, "sam").ok().flatten(),
            Some(Update::Typing {
                conversation: "c1".into(),
                names: vec!["ana".into()]
            })
        );
        assert_eq!(
            read_event("inbox:update", &json!({"count":3}), "sam")
                .ok()
                .flatten(),
            Some(Update::Inbox)
        );
        assert_eq!(
            read_event("dm:message", &json!({"conversationId":"c9","id":1}), "sam")
                .ok()
                .flatten(),
            Some(Update::Conversation("c9".into()))
        );
        // Who has seen what comes with the update: nothing to fetch.
        assert_eq!(
            read_event(
                "dm:seen:update",
                &json!({"conversationId":"c9","seenBy":{"7":42,"8":40}}),
                "sam"
            )
            .ok()
            .flatten(),
            Some(Update::Seen {
                conversation: "c9".into(),
                cursors: vec![(7, 42), (8, 40)],
            })
        );
        for unreadable in [
            json!({"x":1}),
            json!({"7":"42"}),
            json!({"7":0}),
            json!(null),
        ] {
            assert_eq!(
                read_event(
                    "dm:seen:update",
                    &json!({"conversationId":"c9","seenBy":unreadable}),
                    "sam"
                )
                .ok()
                .flatten(),
                Some(Update::Conversation("c9".into()))
            );
        }
        assert_eq!(
            read_event("dm:message", &json!({"conversationId":""}), "sam")
                .ok()
                .flatten(),
            None
        );
        assert_eq!(
            read_event("presence:guest_count", &json!(4), "sam")
                .ok()
                .flatten(),
            None
        );
        assert!(matches!(
            read_event("dm:rooms:lost", &json!({}), "sam"),
            Err(End::Dropped)
        ));
        assert!(matches!(
            read_event("presence:revoked", &Value::Null, "sam"),
            Err(End::Revoked)
        ));
    }
}
