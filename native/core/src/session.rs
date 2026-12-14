//! Direct Protocol 2 session establishment. No proxy, webview or local listener.
use crate::{
    discovery::{Failure, Verified, exchange},
    voice_tls::Target,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use hyper::{StatusCode, body::Bytes};
use invid_engine::transport::Transport;
use serde::{Deserialize, Serialize};
use std::{net::SocketAddr, time::Duration};
use tokio::time::timeout;
use zeroize::Zeroizing;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Account(crate::account::Error),
    Discovery(Failure),
    Invalid,
    Timeout,
    PasswordRequired,
    WrongPassword,
    BadPass,
    Banned,
    Full,
    SlowDown,
    Unavailable,
    Identity,
    Credential,
    Registration,
    Transport,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Login<'a> {
    protocol: u8,
    pass: &'a str,
    password: Option<&'a str>,
    device_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Grant {
    ok: bool,
    protocol: u8,
    token: String,
    ticket: String,
    port: u16,
    sender: u64,
    expires_at: u64,
}

#[derive(Deserialize)]
struct Refusal {
    error: String,
}

/// A single-use grant. Dropping this before open discards the ticket.
pub struct Pending {
    host: String,
    address: SocketAddr,
    fingerprint: [u8; 32],
    ticket: Zeroizing<String>,
    token: Zeroizing<String>,
    id: String,
    account: u64,
}

/// Both streams are open. Device proof is still required before joining a channel.
pub struct Connected {
    pub transport: Transport,
    pub hello: serde_json::Value,
    pub initial_events: Vec<serde_json::Value>,
    pub token: Zeroizing<String>,
}

impl Verified<'_> {
    /// Request a website pass for server_id() only after discovery. Consume this
    /// destination once and pin both subsequent handshakes to the same leaf.
    pub async fn login(
        self,
        account: u64,
        device: [u8; 16],
        pass: &str,
        password: Option<&str>,
    ) -> Result<Pending, Error> {
        if !(1..=9_007_199_254_740_991).contains(&account)
            || pass.is_empty()
            || pass.len() > 4096
            || password.is_some_and(|s| s.len() > 65536)
        {
            return Err(Error::Invalid);
        }
        let body = Zeroizing::new(
            serde_json::to_vec(&Login {
                protocol: 2,
                pass,
                password,
                device_id: B64.encode(device),
            })
            .map_err(|_| Error::Invalid)?,
        );
        if body.len() > 65536 {
            return Err(Error::Invalid);
        }
        let (status, body, _, address) = timeout(
            Duration::from_secs(10),
            exchange(
                self.bookmark,
                Some(self.fingerprint),
                Some(Bytes::from_owner(body)),
            ),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(Error::Discovery)?;
        if status != StatusCode::OK {
            let refusal: Refusal = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
            return Err(match refusal.error.as_str() {
                "password_required" => Error::PasswordRequired,
                "wrong_password" => Error::WrongPassword,
                "bad_pass" => Error::BadPass,
                "banned" => Error::Banned,
                "full" => Error::Full,
                "slow_down" => Error::SlowDown,
                "unavailable" => Error::Unavailable,
                _ => Error::Invalid,
            });
        }
        let grant: Grant = serde_json::from_slice(&body).map_err(|_| Error::Invalid)?;
        let ticket = Zeroizing::new(grant.ticket);
        let token = Zeroizing::new(grant.token);
        if !grant.ok
            || grant.protocol != 2
            || grant.port != self.bookmark.port.get()
            || !(1..(1 << 48)).contains(&grant.sender)
            || grant.expires_at == 0
            || ticket.len() != 64
            || !ticket.bytes().all(|c| c.is_ascii_hexdigit())
            || !B64.decode(token.as_bytes()).is_ok_and(|v| v.len() == 32)
        {
            return Err(Error::Invalid);
        }
        Ok(Pending {
            host: self.bookmark.host.clone(),
            address,
            fingerprint: self.fingerprint,
            ticket,
            token,
            id: self.id,
            account,
        })
    }
}

impl Pending {
    pub async fn open(self) -> Result<Connected, Error> {
        timeout(Duration::from_secs(12), async move {
            let target = Target::new(&self.host, self.address.port(), Some(self.fingerprint))
                .map_err(|_| Error::Invalid)?;
            let mut transport =
                Transport::open(self.address, &self.host, target.checker, self.ticket)
                    .await
                    .map_err(|_| Error::Transport)?;
            let bytes = Transport::read(&mut transport.recv)
                .await
                .map_err(|_| Error::Transport)?;
            let hello: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
            if hello["event"] != "hello"
                || hello["protocol"] != 2
                || hello["server"]["id"] != self.id
                || hello["me"]["id"] != self.account
                || !hello["challenge"]
                    .as_str()
                    .is_some_and(|s| B64.decode(s).is_ok_and(|v| v.len() == 32))
            {
                return Err(Error::Identity);
            }
            Ok(Connected {
                transport,
                hello,
                initial_events: Vec::new(),
                token: self.token,
            })
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}

/// One latest view per connection. A slow window never holds the network
/// reader up or builds a queue of obsolete permission snapshots.
#[derive(Clone)]
pub enum Update {
    Ready(std::sync::Arc<Vec<crate::sidebar::Row>>),
    Synchronising,
    Ended(Error),
}

pub struct Feed(tokio::sync::watch::Receiver<Option<Update>>);
impl Feed {
    /// Dropping the feed cancels login or closes the existing connection.
    pub async fn next(&mut self) -> Option<Update> {
        self.0.changed().await.ok()?;
        self.0.borrow_and_update().clone()
    }

    pub(crate) fn start(
        runtime: &tokio::runtime::Handle,
        login: impl Future<Output = Result<Connected, Error>> + Send + 'static,
    ) -> Self {
        let (tx, rx) = tokio::sync::watch::channel(None);
        runtime.spawn(async move {
            let login = tokio::select! {
                biased;
                _ = tx.closed()=>return,
                login = login=>login,
            };
            let error = match login {
                Err(error) => error,
                Ok(mut peer) => {
                    let result = tokio::select! {
                        biased;
                        _ = tx.closed()=>Ok(()),
                        result = peer.follow(&tx)=>result,
                    };
                    peer.transport
                        .connection
                        .close(0u32.into(), b"session ended");
                    result.err().unwrap_or(Error::Transport)
                }
            };
            let _ = tx.send(Some(Update::Ended(error)));
        });
        Self(rx)
    }
}

impl Connected {
    /// Transfer a registered connection to the read-only control loop.
    pub fn follow_channels(self) -> Feed {
        Feed::start(&tokio::runtime::Handle::current(), async move { Ok(self) })
    }

    async fn follow(
        &mut self,
        tx: &tokio::sync::watch::Sender<Option<Update>>,
    ) -> Result<(), Error> {
        for event in std::mem::take(&mut self.initial_events) {
            apply_event(&mut self.hello, event)?;
        }
        tx.send(Some(Update::Ready(self.sidebar()?.into())))
            .map_err(|_| Error::Transport)?;
        let connection = self.transport.connection.clone();
        let control = async {
            let mut deadline = None;
            loop {
                let read = Transport::read(&mut self.transport.recv);
                let bytes = if let Some(end) = deadline {
                    tokio::time::timeout_at(end, read)
                        .await
                        .map_err(|_| Error::Invalid)?
                } else {
                    read.await
                }
                .map_err(|_| Error::Transport)?;
                let event = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
                if !apply_event(&mut self.hello, event)? {
                    continue;
                }
                let update = match self.sidebar() {
                    Ok(rows) => {
                        deadline = None;
                        Update::Ready(rows.into())
                    }
                    Err(_) => {
                        // Protocol 2 sends channels, categories and grants
                        // separately. Hide the previous view during transition.
                        deadline.get_or_insert_with(|| {
                            tokio::time::Instant::now() + Duration::from_secs(3)
                        });
                        Update::Synchronising
                    }
                };
                tx.send(Some(update)).map_err(|_| Error::Transport)?;
            }
        };
        // This client has not subscribed to text. Never acknowledge a text
        // record or advance a read marker on the user's behalf.
        tokio::select! {
            result=control=>result,
            _=connection.closed()=>Err(Error::Transport),
        }
    }
}

fn apply_event(hello: &mut serde_json::Value, mut event: serde_json::Value) -> Result<bool, Error> {
    let (src, dst) = match event["event"].as_str() {
        Some("channels") => ("channels", "channels"),
        Some("categories") => ("categories", "categories"),
        Some("permissions") => ("permissions", "channelPermissions"),
        Some("hello" | "kick" | "kicked" | "disconnect") => return Err(Error::Identity),
        Some(name) if !name.is_empty() && !name.starts_with("native.") => return Ok(false),
        _ => return Err(Error::Invalid),
    };
    hello[dst] = event.get_mut(src).ok_or(Error::Invalid)?.take();
    Ok(true)
}
