//! `/v1/events`: every event to each client, in order, or an end with the
//! reason. A client is never left to miss one unnoticed.
use crate::{
    http::Api,
    hub::{Closing, Hub},
    ops::Refusal,
    say,
};
use futures_util::{SinkExt, StreamExt};
use http_body_util::Full;
use hyper::{Request, Response, StatusCode, body::Bytes, header, header::HeaderValue};
use hyper_util::rt::TokioIo;
use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    sync::{
        OwnedSemaphorePermit,
        broadcast::error::{RecvError, TryRecvError},
    },
    time::{Instant, timeout},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        Error, Message,
        handshake::derive_accept_key,
        protocol::{CloseFrame, Role, WebSocketConfig, frame::coding::CloseCode},
    },
};

pub type Place = Arc<OwnedSemaphorePermit>;

const CLIENTS: usize = 16;
/// Clients have nothing to say here but pongs.
const SAID: usize = 4 * 1024;
/// How long one event may take to go out.
const PATIENCE: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(30);

/// The client was too slow.
pub const BEHIND: u16 = 4008;
/// The bot can't go on: its token is over, or it was deleted.
pub const OVER: u16 = 4004;
/// The helper was asked to stop.
pub const STOPPING: u16 = 1001;

/// Counts a client for as long as it is there.
struct Client(Arc<Hub>);
impl Client {
    fn new(hub: Arc<Hub>) -> Option<Self> {
        let others = hub.clients.fetch_add(1, Ordering::Relaxed);
        let client = Self(hub);
        (others < CLIENTS).then_some(client)
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn accept<B>(
    api: &Arc<Api>,
    mut request: Request<B>,
    place: Place,
) -> Result<Response<Full<Bytes>>, Refusal> {
    let headers = request.headers();
    let names = |name: header::HeaderName, word: &str| {
        (headers.get(name).and_then(|v| v.to_str().ok()))
            .is_some_and(|v| v.split(',').any(|p| p.trim().eq_ignore_ascii_case(word)))
    };
    let key = headers
        .get(header::SEC_WEBSOCKET_KEY)
        .filter(|k| k.len() == 24);
    let asked = names(header::UPGRADE, "websocket")
        && names(header::CONNECTION, "upgrade")
        && names(header::SEC_WEBSOCKET_VERSION, "13");
    let Some(key) = key.filter(|_| asked) else {
        let why = "Connect here with a WebSocket.";
        return Err(Refusal::new(StatusCode::UPGRADE_REQUIRED, "websocket", why));
    };
    let accept = derive_accept_key(key.as_bytes());
    let Some(client) = Client::new(api.desk.hub.clone()) else {
        let why = "There are 16 clients already.";
        return Err(Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "full", why));
    };
    let upgrade = hyper::upgrade::on(&mut request);
    tokio::spawn(async move {
        let _place = place;
        if let Ok(stream) = upgrade.await {
            follow(TokioIo::new(stream), client).await;
        }
    });
    let mut out = Response::new(Full::default());
    *out.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
    let headers = out.headers_mut();
    headers.insert(header::UPGRADE, HeaderValue::from_static("websocket"));
    headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    let accept = HeaderValue::from_str(&accept).expect("base64 is a header's value");
    headers.insert(header::SEC_WEBSOCKET_ACCEPT, accept);
    Ok(out)
}

async fn follow<S: AsyncRead + AsyncWrite + Unpin>(stream: S, client: Client) {
    let config = WebSocketConfig::default()
        .max_message_size(Some(SAID))
        .max_frame_size(Some(SAID));
    let mut socket = WebSocketStream::from_raw_socket(stream, Role::Server, Some(config)).await;
    if let Some(end) = speak(&mut socket, &client.0).await {
        if end.code == BEHIND {
            client.0.slow.fetch_add(1, Ordering::Relaxed);
            say!("a client was too slow for the events and was let go");
        }
        let frame = CloseFrame {
            code: CloseCode::from(end.code),
            reason: end.reason.into(),
        };
        // The other side answers, or takes too long.
        let _ = timeout(PATIENCE, async {
            socket.close(Some(frame)).await?;
            while let Some(Ok(_)) = socket.next().await {}
            Ok::<_, Error>(())
        })
        .await;
    }
}

const SLOW: Closing = Closing {
    code: BEHIND,
    reason: "Fell behind: read faster, then connect again",
};

/// Sends events until there is a reason to stop; None when the client left.
async fn speak<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    hub: &Hub,
) -> Option<Closing> {
    let mut closing = hub.closing.subscribe();
    let mut now = hub.now.subscribe();
    let mut ping = tokio::time::interval_at(Instant::now() + PING, PING);
    let mut heard = true;
    let mut events = None;
    loop {
        // READY comes with the first connection to the server.
        if events.is_none()
            && let Some((ready, rest)) = hub.join()
        {
            events = Some(rest);
            if let Err(end) = send(socket, Message::text(&*ready)).await {
                return end;
            }
        }
        let next = async {
            match &mut events {
                Some(events) => events.recv().await,
                None => {
                    let _ = now.changed().await;
                    Err(RecvError::Closed)
                }
            }
        };
        tokio::select! {
            biased;
            heard_now = socket.next() => match heard_now {
                // Whatever it says, it is there.
                Some(Ok(Message::Close(_)) | Err(_)) | None => return None,
                Some(Ok(_)) => heard = true,
            },
            event = next => match event {
                Ok(event) => if let Err(end) = send(socket, Message::text(&*event)).await {
                    return end;
                },
                Err(RecvError::Lagged(_)) => return Some(SLOW),
                Err(RecvError::Closed) => {}
            },
            end = async { closing.wait_for(Option::is_some).await.ok()?.clone() } => {
                // The last events say why.
                while let Some(events) = &mut events {
                    match events.try_recv() {
                        Ok(event) => if let Err(end) = send(socket, Message::text(&*event)).await {
                            return end;
                        },
                        Err(TryRecvError::Lagged(_)) => return Some(SLOW),
                        Err(_) => break,
                    }
                }
                return end;
            }
            _ = ping.tick() => {
                if !std::mem::take(&mut heard) {
                    return None;
                }
                if let Err(end) = send(socket, Message::Ping(Bytes::new())).await {
                    return end;
                }
            }
        }
    }
}

async fn send<S: AsyncRead + AsyncWrite + Unpin>(
    socket: &mut WebSocketStream<S>,
    message: Message,
) -> Result<(), Option<Closing>> {
    match timeout(PATIENCE, socket.send(message)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(None),
        Err(_) => Err(Some(SLOW)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hub,
        shape::tests::{said, view},
    };
    use serde_json::Value;

    async fn client(hub: &Arc<Hub>, room: usize) -> WebSocketStream<tokio::io::DuplexStream> {
        let (here, there) = tokio::io::duplex(room);
        tokio::spawn(follow(there, Client::new(hub.clone()).unwrap()));
        WebSocketStream::from_raw_socket(here, Role::Client, None).await
    }

    async fn kind(socket: &mut WebSocketStream<tokio::io::DuplexStream>) -> String {
        match socket.next().await.unwrap().unwrap() {
            Message::Text(text) => {
                let v: Value = serde_json::from_str(&text).unwrap();
                v["type"].as_str().unwrap().into()
            }
            Message::Close(Some(frame)) => format!("{} {}", u16::from(frame.code), frame.reason),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn ready_comes_first_and_the_reason_last() {
        let hub = Arc::new(Hub::new(false));
        let mut socket = client(&hub, 1 << 16).await;
        tokio::task::yield_now().await;
        hub.view(view(Vec::new(), None));
        assert_eq!(kind(&mut socket).await, "READY");
        hub.message(&said(None));
        assert_eq!(kind(&mut socket).await, "MESSAGE_CREATE");
        let closing = Closing {
            code: OVER,
            reason: "The bot's token was replaced",
        };
        hub.end(Some(("BOT_TOKEN_REPLACED", Value::Null)), closing);
        assert_eq!(kind(&mut socket).await, "BOT_TOKEN_REPLACED");
        assert_eq!(kind(&mut socket).await, "4004 The bot's token was replaced");
    }

    #[tokio::test]
    async fn a_client_that_falls_behind_is_told_so_and_let_go() {
        let hub = Arc::new(Hub::new(false));
        hub.view(view(Vec::new(), None));
        let mut socket = client(&hub, 1024).await;
        assert_eq!(kind(&mut socket).await, "READY");
        for _ in 0..hub::BEHIND + 100 {
            hub.message(&said(None));
        }
        let mut last = String::new();
        while last.is_empty() || last == "MESSAGE_CREATE" {
            last = kind(&mut socket).await;
        }
        assert!(last.starts_with("4008 Fell behind"), "{last}");
        assert_eq!(hub.slow.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn there_is_room_for_so_many() {
        let hub = Arc::new(Hub::new(false));
        let all: Vec<_> = (0..CLIENTS)
            .map(|_| Client::new(hub.clone()).unwrap())
            .collect();
        assert!(Client::new(hub.clone()).is_none());
        assert_eq!(hub.clients.load(Ordering::Relaxed), CLIENTS);
        drop(all);
        assert_eq!(hub.clients.load(Ordering::Relaxed), 0);
    }
}
