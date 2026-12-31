//! The HTTP side of the API, under `/v1`.
use crate::{
    guard::Guard,
    ops::{Desk, PAGE, Refusal, Roles},
    say, shape, ws,
};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Body, Bytes},
    header,
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use invid_core::{command::SlashCommand, moderation::Action, text};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    convert::Infallible,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};
use tokio::{net::TcpListener, sync::Semaphore, time::timeout};

/// Connections at once, those of WebSockets too.
const CONNECTIONS: usize = 128;
/// A whole list of commands is at most 32 KB.
const BODY: usize = 64 * 1024;
/// How long a client may take to send its headers, and then its body.
const PATIENCE: Duration = Duration::from_secs(10);

pub struct Api {
    pub desk: Desk,
    pub guard: Guard,
}

type Answer = Response<Full<Bytes>>;
type Result<T> = std::result::Result<T, Refusal>;

/// Serves until it is dropped.
pub async fn serve(listener: TcpListener, api: Arc<Api>) {
    let room = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            // Out of files, most likely: some may be closed in a moment.
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let Ok(place) = room.clone().try_acquire_owned() else {
            continue;
        };
        let _ = stream.set_nodelay(true);
        let place = Arc::new(place);
        let api = api.clone();
        tokio::spawn(async move {
            let service = service_fn(|request| {
                // Held by a WebSocket for as long as it is open.
                let (api, place) = (api.clone(), place.clone());
                async move { Ok::<_, Infallible>(answer(api, request, place).await) }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(PATIENCE)
                .max_buf_size(16 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .with_upgrades()
                .await;
        });
    }
}

fn reply(status: StatusCode, body: Option<Value>) -> Answer {
    let mut out = Response::new(match &body {
        Some(body) => Full::from(body.to_string()),
        None => Full::default(),
    });
    *out.status_mut() = status;
    if body.is_some() {
        let json = header::HeaderValue::from_static("application/json");
        out.headers_mut().insert(header::CONTENT_TYPE, json);
    }
    out
}

impl From<Refusal> for Answer {
    fn from(r: Refusal) -> Self {
        let mut error = json!({"code":r.code,"message":r.message});
        if let Some(wait) = r.retry_after {
            error["retry_after"] = wait.into();
        }
        let mut out = reply(r.status, Some(json!({"error":error})));
        if let Some(wait) = r.retry_after {
            out.headers_mut().insert(header::RETRY_AFTER, wait.into());
        }
        if r.status == StatusCode::UNAUTHORIZED {
            let bearer = header::HeaderValue::from_static("Bearer");
            out.headers_mut().insert(header::WWW_AUTHENTICATE, bearer);
        }
        out
    }
}

async fn answer<B>(api: Arc<Api>, request: Request<B>, place: ws::Place) -> Answer
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    // Before anything else is looked at.
    if let Err(refusal) = api.guard.check(request.headers()) {
        return refusal.into();
    }
    let line =
        (api.desk.hub.verbose).then(|| format!("{} {:?}", request.method(), request.uri().path()));
    let out = route(&api, request, place).await.unwrap_or_else(Into::into);
    if let Some(line) = line {
        say!("{line} {}", out.status().as_u16());
    }
    out
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewMessage {
    content: String,
    reply_to: Option<u64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    content: String,
}
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reason {
    #[serde(default)]
    reason: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Minutes {
    minutes: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Muted {
    muted: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Nickname {
    nickname: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RoleIds {
    roles: Vec<String>,
}

/// The JSON a request carries; nothing at all counts as `{}`.
async fn read<T: DeserializeOwned, B>(body: B) -> Result<T>
where
    B: Body<Data = Bytes>,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let bytes = match timeout(PATIENCE, Limited::new(body, BODY).collect()).await {
        Ok(Ok(read)) => read.to_bytes(),
        Ok(Err(e)) if e.is::<http_body_util::LengthLimitError>() => {
            let why = "A request is at most 64 KB.";
            return Err(Refusal::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_large",
                why,
            ));
        }
        Ok(Err(_)) => return Err(Refusal::invalid("The request broke off.")),
        Err(_) => {
            let why = "The request took too long.";
            return Err(Refusal::new(StatusCode::REQUEST_TIMEOUT, "timeout", why));
        }
    };
    let bytes = if bytes.is_empty() { &b"{}"[..] } else { &bytes };
    serde_json::from_slice(bytes)
        .map_err(|e| Refusal::invalid(format!("Not the JSON expected: {e}.")))
}

/// `%41` as `A`. None when it isn't whole, or not text.
fn plain(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let mut digit = || (bytes.next()? as char).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

fn number(text: &str) -> Result<u64> {
    // Digits only: `parse` would take a sign.
    (text
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten())
    .filter(|n| (1..1 << 53).contains(n))
    .ok_or_else(|| Refusal::invalid("An id in the path isn't a number."))
}

fn page(query: Option<&str>) -> Result<(Option<u64>, usize)> {
    let (mut before, mut limit) = (None, 50);
    for part in query.unwrap_or("").split('&').filter(|p| !p.is_empty()) {
        match part.split_once('=') {
            Some(("before", id)) => before = Some(number(id)?),
            Some(("limit", n)) => {
                limit = (n.parse().ok().filter(|n| (1..=PAGE).contains(n)))
                    .ok_or_else(|| Refusal::invalid("limit is 1 to 100."))?;
            }
            _ => return Err(Refusal::invalid("The query takes before and limit.")),
        }
    }
    Ok((before, limit))
}

fn ok(body: Value) -> Result<Answer> {
    Ok(reply(StatusCode::OK, Some(body)))
}
fn done((): ()) -> Answer {
    reply(StatusCode::NO_CONTENT, None)
}

async fn route<B>(api: &Arc<Api>, request: Request<B>, place: ws::Place) -> Result<Answer>
where
    B: Body<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let desk = &api.desk;
    let path = request.uri().path().to_owned();
    let parts: Option<Vec<String>> = path.split('/').skip(1).map(plain).collect();
    let parts = parts.ok_or_else(|| Refusal::invalid("The path isn't text."))?;
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let ["v1", rest @ ..] = &parts[..] else {
        return Err(Refusal::not_found("Everything here is under /v1."));
    };
    let (get, put) = (Method::GET, Method::PUT);
    let (post, delete, patch) = (Method::POST, Method::DELETE, Method::PATCH);
    let method = request.method().clone();
    let is = |m: &Method| method == *m;
    match rest {
        ["health"] if is(&get) => Ok(health(api)),
        ["events"] if is(&get) => ws::accept(api, request, place),
        ["self"] if is(&get) => ok(shape::me(&desk.view()?.1)),
        ["server"] if is(&get) => ok(shape::server(&desk.view()?.1)),
        ["roles"] if is(&get) => {
            let (_, view) = desk.view()?;
            ok(view.community.roles.iter().map(shape::role).collect())
        }
        ["channels"] if is(&get) => ok(shape::channel_list(&desk.view()?.1.channels).into()),
        ["channels", id] if is(&get) => {
            let mut all = shape::channels(&desk.view()?.1.channels);
            let why = "There is no such channel, or the bot can't see it.";
            ok(all.remove(*id).ok_or_else(|| Refusal::not_found(why))?)
        }
        ["channels", id, "typing"] if is(&post) => desk.typing(id).await.map(done),
        ["channels", id, "messages"] if is(&get) => {
            let (before, limit) = page(request.uri().query())?;
            let (view, page) = desk.history(id, before, limit).await?;
            let shown = page.iter().map(|m| shape::message(Some(&view), id, m));
            ok(shown.collect())
        }
        ["channels", id, "messages"] if is(&post) => {
            let new: NewMessage = read(request.into_body()).await?;
            let sent = desk.post((*id).into(), new.content, new.reply_to).await?;
            Ok(reply(
                StatusCode::CREATED,
                Some(json!({"id":sent,"channel":id})),
            ))
        }
        ["channels", id, "messages", m] if is(&get) => {
            let (view, message) = desk.message(id, number(m)?).await?;
            ok(shape::message(Some(&view), id, &message))
        }
        ["channels", id, "messages", m] if is(&patch) => {
            let edit: Edit = read(request.into_body()).await?;
            desk.edit(id, number(m)?, edit.content).await.map(done)
        }
        ["channels", _, "messages", m] if is(&delete) => {
            desk.act(number(m)?, text::Action::Delete).await.map(done)
        }
        ["channels", _, "messages", m, "pin"] if is(&put) || is(&delete) => {
            let action = text::Action::Pin(is(&put));
            desk.act(number(m)?, action).await.map(done)
        }
        ["channels", _, "messages", m, "reactions", emoji] if is(&put) || is(&delete) => {
            if !(1..=64).contains(&emoji.len()) {
                return Err(Refusal::invalid("That isn't an emoji."));
            }
            let action = text::Action::Reaction {
                emoji: (*emoji).into(),
                add: is(&put),
            };
            desk.act(number(m)?, action).await.map(done)
        }
        ["commands"] if is(&get) => ok(json!(shape::commands(&desk.view()?.1))),
        ["commands"] if is(&put) => {
            let commands: Vec<SlashCommand> = read(request.into_body()).await?;
            desk.set_commands(commands).await.map(done)
        }
        ["members"] if is(&get) => ok(members(desk)?.into_values().collect()),
        ["members", id] if is(&get) => {
            let member = members(desk)?.remove(&number(id)?);
            ok(member.ok_or_else(|| Refusal::not_found("There is no such member."))?)
        }
        ["members", id, "roles"] if is(&put) => {
            let RoleIds { roles } = read(request.into_body()).await?;
            desk.roles(number(id)?, Roles::Set(roles)).await.map(done)
        }
        ["members", id, "roles", role] if is(&put) || is(&delete) => {
            let change = if is(&put) { Roles::Give } else { Roles::Take };
            desk.roles(number(id)?, change((*role).into()))
                .await
                .map(done)
        }
        ["members", id, "nickname"] if is(&put) => {
            let Nickname { nickname } = read(request.into_body()).await?;
            desk.nickname(number(id)?, nickname).await.map(done)
        }
        ["members", id, "kick"] if is(&post) => {
            let Reason { reason } = read(request.into_body()).await?;
            desk.moderate(number(id)?, Action::Kick(reason))
                .await
                .map(done)
        }
        ["members", id, "timeout"] if is(&put) => {
            let Minutes { minutes } = read(request.into_body()).await?;
            desk.moderate(number(id)?, Action::Timeout(minutes))
                .await
                .map(done)
        }
        ["members", id, "mute"] if is(&put) => {
            let Muted { muted } = read(request.into_body()).await?;
            desk.moderate(number(id)?, Action::ServerMute(muted))
                .await
                .map(done)
        }
        ["bans"] if is(&get) => {
            let view = desk.bans().await?;
            let bans = view.community.bans.iter().flatten().map(|b| {
                json!({"id":b.member_id,"name":b.username,"reason":b.reason,
                    "by":b.banned_by,"created_at":b.created_at})
            });
            ok(bans.collect())
        }
        ["bans", id] if is(&put) => {
            let Reason { reason } = read(request.into_body()).await?;
            desk.moderate(number(id)?, Action::Ban(reason))
                .await
                .map(done)
        }
        ["bans", id] if is(&delete) => desk.unban(number(id)?).await.map(done),
        _ => Err(Refusal::not_found(
            "There is nothing here for that method and path.",
        )),
    }
}

fn members(desk: &Desk) -> Result<std::collections::BTreeMap<u64, Value>> {
    let why = "The list of members hasn't come yet.";
    let early = Refusal {
        retry_after: Some(1),
        ..Refusal::new(StatusCode::SERVICE_UNAVAILABLE, "not_ready", why)
    };
    shape::members(&desk.view()?.1).ok_or(early)
}

fn health(api: &Api) -> Answer {
    let hub = &api.desk.hub;
    let (connected, attempt) = {
        let now = hub.now.borrow();
        (now.connected, now.attempt)
    };
    let status = match connected {
        true => StatusCode::OK,
        false => StatusCode::SERVICE_UNAVAILABLE,
    };
    let body = json!({
        "connected": connected,
        "attempt": attempt,
        "version": env!("CARGO_PKG_VERSION"),
        "seq": hub.seq(),
        "clients": hub.clients.load(Ordering::Relaxed),
        "clients_dropped": hub.slow.load(Ordering::Relaxed),
        "messages_lost": hub.lost.load(Ordering::Relaxed),
    });
    reply(status, Some(body))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::{hub::Hub, key::ApiKey};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
    };

    pub async fn api() -> (Arc<Api>, std::net::SocketAddr, String) {
        let key = ApiKey::make().unwrap();
        let shown = key.text().to_owned();
        let api = Arc::new(Api {
            desk: Desk::new(Arc::new(Hub::new(false))),
            guard: Guard { key, remote: false },
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(serve(listener, api.clone()));
        (api, address, shown)
    }

    async fn ask(
        address: std::net::SocketAddr,
        line: &str,
        headers: &str,
        body: &str,
    ) -> (u16, Value) {
        let mut stream = TcpStream::connect(address).await.unwrap();
        let head = format!(
            "{line} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
            body.len()
        );
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut text = String::new();
        // A refusal may come before the whole body was taken.
        let _ = stream.read_to_string(&mut text).await;
        let (head, body) = text.split_once("\r\n\r\n").expect("an answer");
        let status = head[9..12].parse().unwrap();
        (status, serde_json::from_str(body).unwrap_or_default())
    }

    #[tokio::test]
    async fn every_path_needs_the_key_and_none_answers_a_page() {
        let (_api, address, key) = api().await;
        let right = format!("Authorization: Bearer {key}\r\n");
        for line in [
            "GET /v1/health",
            "GET /v1/events",
            "PUT /v1/commands",
            "GET /nothing",
        ] {
            assert_eq!(ask(address, line, "", "").await.0, 401, "{line}");
            let wrong = format!("Authorization: Bearer {}\r\n", "A".repeat(43));
            let (status, body) = ask(address, line, &wrong, "").await;
            assert_eq!(
                (status, &body["error"]["code"]),
                (401, &json!("unauthorized"))
            );
            let page = format!("{right}Origin: http://localhost\r\n");
            assert_eq!(ask(address, line, &page, "").await.0, 403, "{line}");
        }
        assert_eq!(ask(address, "GET /nothing", &right, "").await.0, 404);
        let (status, body) = ask(address, "GET /v1/health", &right, "").await;
        assert_eq!((status, &body["connected"]), (503, &json!(false)));
        let (status, body) = ask(address, "GET /v1/self", &right, "").await;
        assert_eq!(
            (status, &body["error"]["code"]),
            (503, &json!("not_connected"))
        );
    }

    #[tokio::test]
    async fn a_body_is_small_and_as_expected() {
        let (api, address, key) = api().await;
        api.desk.hub.view(shape::tests::view(Vec::new(), None));
        let right = format!("Authorization: Bearer {key}\r\n");
        let line = "POST /v1/channels/c/messages";
        let ask = |body: String| {
            let right = right.clone();
            async move { ask(address, line, &right, &body).await.0 }
        };
        assert_eq!(ask("x".repeat(BODY + 1)).await, 413);
        assert_eq!(ask("{".into()).await, 400);
        assert_eq!(ask(r#"{"content":"hi","embeds":[]}"#.into()).await, 400);
        assert_eq!(ask(r#"{"content":" "}"#.into()).await, 400);
        assert_eq!(
            ask(json!({"content":"x".repeat(4001)}).to_string()).await,
            400
        );
        // Whole, but nothing is connected to send it.
        assert_eq!(ask(r#"{"content":"hi"}"#.into()).await, 503);
    }

    #[test]
    fn paths_and_queries() {
        assert_eq!(plain("%F0%9F%91%8D").as_deref(), Some("👍"));
        assert_eq!(plain("a%2Fb").as_deref(), Some("a/b"));
        for bad in ["%", "%4", "%zz", "%FF"] {
            assert_eq!(plain(bad), None, "{bad}");
        }
        assert_eq!(page(None).unwrap(), (None, 50));
        assert_eq!(page(Some("limit=100&before=7")).unwrap(), (Some(7), 100));
        for bad in [
            "limit=0",
            "limit=101",
            "before=-1",
            "before=+1",
            "after=1",
            "limit",
        ] {
            assert!(page(Some(bad)).is_err(), "{bad}");
        }
        assert!(number("9007199254740992").is_err() && number("").is_err() && number("0").is_err());
    }
}
