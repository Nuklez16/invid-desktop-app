//! Loopback tunnels to self-hosted voice servers.
//!
//! A voice server is reached over TLS on one port. Usually its certificate is
//! from a public authority. When no public authority vouches for it (a
//! self-signed certificate, whether the server is addressed by domain or by
//! IP), the person accepts it once by its SHA-256 fingerprint and the app
//! then pins it. The WebView can do neither the pinning nor the prompt, so
//! the page talks plain HTTP to a port on 127.0.0.1 and this
//! module carries each connection to the server over TLS, checking the
//! certificate on every one.
//!
//! The TLS is 1.3 only, with the hybrid post-quantum key exchange
//! X25519MLKEM768 as the only group and AES-256-GCM or ChaCha20-Poly1305 as
//! the cipher. A server that cannot do that is refused, never downgraded to;
//! the voice server enforces the same policy on its side.
//!
//! Session bootstrap and file transfers use HTTPS. The native engine
//! pins the same leaf certificate for its QUIC streams and datagrams.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[path = "voice_tls.rs"]
mod voice_tls;
use voice_tls::{Fingerprint, Target};
use serde::Serialize;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
/// How long the listener waits after a failed accept before the next one, so
/// a lasting error (out of sockets, say) does not spin.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);
/// An open tunnel: the page connects to `127.0.0.1:port`.
#[derive(Debug, Serialize)]
pub struct Opened {
    pub port: u16,
    /// SHA-256 of the server's certificate, `AA:BB:…`.
    pub fingerprint: String,
    /// True when a public authority vouches for the certificate.
    pub trusted: bool,
}

/// Why a tunnel did not open. `kind` is what the page acts on.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Failure {
    /// No authority vouches for the certificate and it is not pinned yet:
    /// ask the person to confirm `fingerprint`, then open again with it.
    Untrusted { fingerprint: String },
    /// The certificate is not the pinned one.
    Changed { fingerprint: String },
    /// The server could not be reached or did not speak TLS.
    Unreachable { message: String },
}

pub fn format_fingerprint(fingerprint: &Fingerprint) -> String {
    let mut text = String::with_capacity(95);
    for (index, byte) in fingerprint.iter().enumerate() {
        if index > 0 {
            text.push(':');
        }
        let _ = write!(text, "{byte:02X}");
    }
    text
}

/// Reads `AA:BB:…` (colons optional, any case) back into 32 bytes.
pub fn parse_fingerprint(text: &str) -> Option<Fingerprint> {
    let hex: Vec<u8> = text.bytes().filter(|byte| *byte != b':').collect();
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, pair) in hex.chunks(2).enumerate() {
        out[index] = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

/// Carries each connection `accept` yields to the server until the task is
/// aborted. A failed accept (a page connection reset before it was taken,
/// or no sockets left for a moment) is logged and the listener carries on:
/// ending here would leave the tunnel open but refusing every connection.
async fn forward<A, F>(mut accept: A, target: Arc<Target>)
where
    A: FnMut() -> F,
    F: Future<Output = std::io::Result<TcpStream>>,
{
    // Dropping the set, when the tunnel closes, ends every connection.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = accept() => {
                let mut page = match accepted {
                    Ok(page) => page,
                    Err(error) => {
                        eprintln!("voice tunnel: accept failed: {error}");
                        tokio::time::sleep(ACCEPT_BACKOFF).await;
                        continue;
                    }
                };
                let _ = page.set_nodelay(true);
                let target = target.clone();
                connections.spawn(async move {
                    if let Ok(mut server) = target.connect().await {
                        let _ = copy_bidirectional(&mut page, &mut server).await;
                    }
                });
            }
            Some(_) = connections.join_next() => {}
        }
    }
}

struct OpenTunnel {
    peer: std::net::SocketAddr,
    task: JoinHandle<()>,
    target: Arc<Target>,
    fingerprint: Fingerprint,
    native: Option<crate::native_session::Session>,
}

/// The tunnels this app has open, by loopback port.
#[derive(Default)]
pub struct Tunnels {
    open: Mutex<HashMap<u16, OpenTunnel>>,
}

impl Tunnels {
    /// Checks the server's certificate, then starts forwarding. `pin` is a
    /// fingerprint the person has already accepted for this server.
    pub async fn open(&self, host: &str, port: u16, pin: Option<&str>) -> Result<Opened, Failure> {
        let unreachable = |message: String| Failure::Unreachable { message };
        let pin = match pin {
            Some(text) => Some(parse_fingerprint(text).ok_or_else(|| unreachable("The saved fingerprint is not valid.".into()))?),
            None => None,
        };
        let target = Target::new(host.trim(), port, pin).map_err(unreachable)?;

        // One connection up front, to learn the certificate before any page
        // traffic is sent and to give a clear reason when it is refused.
        let probe = target.connect().await;
        let seen = *target.checker.seen.lock().unwrap();
        let (seen, peer) = match (probe, seen) {
            (Ok(stream), Some(seen)) => (seen, stream.get_ref().0.peer_addr().map_err(|e| unreachable(e.to_string()))?),
            (Err(_), Some(seen)) if pin.is_some() && pin != Some(seen.fingerprint) => {
                return Err(Failure::Changed { fingerprint: format_fingerprint(&seen.fingerprint) });
            }
            (Err(_), Some(seen)) if pin.is_none() && !seen.trusted => {
                return Err(Failure::Untrusted { fingerprint: format_fingerprint(&seen.fingerprint) });
            }
            (Err(message), _) => return Err(unreachable(message)),
            (Ok(_), None) => return Err(unreachable("The server sent no certificate.".into())),
        };

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.map_err(|error| unreachable(error.to_string()))?;
        let local = listener.local_addr().map_err(|error| unreachable(error.to_string()))?.port();
        let listener = Arc::new(listener);
        let accept = move || {
            let listener = listener.clone();
            async move { listener.accept().await.map(|(page, _)| page) }
        };
        let target = Arc::new(target);
        let task = tokio::spawn(forward(accept, target.clone()));
        self.open.lock().unwrap().insert(local, OpenTunnel {
            peer,
            task,
            target,
            fingerprint: seen.fingerprint,
            native: None,
        });
        Ok(Opened { port: local, fingerprint: format_fingerprint(&seen.fingerprint), trusted: seen.trusted })
    }

    pub fn native_open(&self, port: u16, ticket: String, events: tauri::ipc::Channel<Option<String>>) -> Result<(), String> {
        let mut tunnels = self.open.lock().unwrap();
        let tunnel = tunnels.get_mut(&port).ok_or("Closed tunnel")?;
        if tunnel.native.is_some() {
            return Err("Native connection already started".into());
        }
        let target = &tunnel.target;
        let fingerprint = tunnel.fingerprint;
        let verifier = Target::new(&target.host, target.port, Some(fingerprint))?.checker;
        tunnel.native = Some(crate::native_session::Session::start(
            target.host.clone(),
            tunnel.peer,
            verifier,
            ticket,
            events,
        ));
        Ok(())
    }

    #[cfg(devices)]
    pub fn native_input(&self, port: u16) -> Result<tokio::sync::mpsc::Sender<invid_engine::session::Input>, String> {
        self.open
            .lock()
            .unwrap()
            .get(&port)
            .and_then(|t| t.native.as_ref())
            .map(|session| session.local.clone())
            .ok_or_else(|| "Closed native connection".to_owned())
    }

    #[cfg(devices)]
    pub fn native_capture(&self, port: u16) -> Result<tokio::sync::mpsc::Sender<invid_engine::share::Capture>, String> {
        self.open
            .lock()
            .unwrap()
            .get(&port)
            .and_then(|t| t.native.as_ref())
            .map(|session| session.capture.clone())
            .ok_or_else(|| "Closed native connection".to_owned())
    }

    pub fn native_text(&self, port: u16) -> Result<crate::native_session::TextGroups, String> {
        self.open
            .lock()
            .unwrap()
            .get(&port)
            .and_then(|t| t.native.as_ref())
            .map(|session| session.text.clone())
            .ok_or_else(|| "Closed native connection".to_owned())
    }

    pub fn native_send(&self, port: u16, record: String, text: bool, local: bool) -> Result<(), String> {
        let tunnels = self.open.lock().unwrap();
        let session = tunnels
            .get(&port)
            .and_then(|t| t.native.as_ref())
            .ok_or("Closed native connection")?;
        session.send(record, text, local)
    }

    pub fn close(&self, port: u16) {
        if let Some(task) = self.open.lock().unwrap().remove(&port) {
            task.task.abort();
        }
    }

    /// Closes every tunnel; called when the app quits.
    pub fn close_all(&self) {
        for (_, task) in self.open.lock().unwrap().drain() {
            task.task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voice_tls::{CONNECT_TIMEOUT, OUTDATED, fingerprint_of};
    use rustls::crypto::{aws_lc_rs, CryptoProvider};
    use rustls::pki_types::CertificateDer;
    use tokio::time::timeout;

    #[test]
    fn fingerprints_round_trip() {
        let bytes: Fingerprint = std::array::from_fn(|index| index as u8 * 7);
        let text = format_fingerprint(&bytes);
        assert_eq!(text.len(), 95);
        assert!(text.starts_with("00:07:0E:"));
        assert_eq!(parse_fingerprint(&text), Some(bytes));
        assert_eq!(parse_fingerprint(&text.to_lowercase().replace(':', "")), Some(bytes));
        assert_eq!(parse_fingerprint("AA:BB"), None);
        assert_eq!(parse_fingerprint(&"ZZ".repeat(32)), None);
    }

    use rustls::crypto::SupportedKxGroup;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::PrivateKeyDer;
    use rustls::{CipherSuite, NamedGroup, ServerConfig, SupportedCipherSuite};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use std::sync::mpsc;
    use tokio_rustls::TlsAcceptor;

    // A self-signed P-256 certificate for 127.0.0.1, valid until 2126.
    const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBlDCCATqgAwIBAgIUeHNWl8sNE3yay7g4EGfzXaRfteEwCgYIKoZIzj0EAwIw
FjEUMBIGA1UEAwwLdHVubmVsLXRlc3QwIBcNMjYxMjEyMTAyMTUzWhgPMjEyNjEx
MTgxMDIxNTNaMBYxFDASBgNVBAMMC3R1bm5lbC10ZXN0MFkwEwYHKoZIzj0CAQYI
KoZIzj0DAQcDQgAEe5WHS5bqtYk+XcvFzpKSw3p0qKRjO908zRmGREVk6J8d6D1Q
dlTkDtTjhU0I3NMoian7Sby+80pl9tpjLp6WeqNkMGIwHQYDVR0OBBYEFELcTT5z
VwakVqjPE7Z2sINZzEzJMB8GA1UdIwQYMBaAFELcTT5zVwakVqjPE7Z2sINZzEzJ
MA8GA1UdEwEB/wQFMAMBAf8wDwYDVR0RBAgwBocEfwAAATAKBggqhkjOPQQDAgNI
ADBFAiEAmQ4q1HC59GFNbrFxehfQ7Y80UIB0uj2/f3QsM8iZ1ZsCIDS2E9mqyXF/
pJXEMhEXJPp3+w3XPTirIrH0MGB8VJrC
-----END CERTIFICATE-----
";
    const KEY: &str = "-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgIvnrY5h4zx7vUg6j
FMlbs+Lt+mih64IhL7vmApqkK8ahRANCAAR7lYdLluq1iT5dy8XOkpLDenSopGM7
3TzNGYZERWTonx3oPVB2VOQO1OOFTQjc0yiJqftJvL7zSmX22mMunpZ6
-----END PRIVATE KEY-----
";

    fn pin() -> String {
        format_fingerprint(&fingerprint_of(&CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap()))
    }

    /// A TLS server on 127.0.0.1 with the given suites, groups and versions.
    /// It answers "pong" to "ping" and reports what each handshake agreed on.
    async fn server(
        suites: Vec<SupportedCipherSuite>,
        groups: Vec<&'static dyn SupportedKxGroup>,
        versions: &[&'static rustls::SupportedProtocolVersion],
    ) -> (u16, Agreed) {
        let provider = CryptoProvider { cipher_suites: suites, kx_groups: groups, ..aws_lc_rs::default_provider() };
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(versions)
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap()],
                PrivateKeyDer::from_pem_slice(KEY.as_bytes()).unwrap(),
            )
            .unwrap();
        let acceptor = TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (agreed, receiver) = mpsc::channel();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let agreed = agreed.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else { return };
                    let (_, connection) = tls.get_ref();
                    let _ = agreed.send((
                        connection.negotiated_cipher_suite().unwrap().suite(),
                        connection.negotiated_key_exchange_group().unwrap().name(),
                    ));
                    let mut buffer = [0u8; 4];
                    if tls.read_exact(&mut buffer).await.is_ok() && &buffer == b"ping" {
                        let _ = tls.write_all(b"pong").await;
                        let _ = tls.flush().await;
                    }
                });
            }
        });
        (port, Agreed(receiver))
    }

    /// What the test server's handshakes agreed on, in order.
    struct Agreed(mpsc::Receiver<(CipherSuite, NamedGroup)>);

    impl Agreed {
        async fn next(&mut self) -> (CipherSuite, NamedGroup) {
            for _ in 0..500 {
                if let Ok(agreed) = self.0.try_recv() {
                    return agreed;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("the server finished no handshake");
        }
    }

    fn all_tls13_suites() -> Vec<SupportedCipherSuite> {
        vec![
            aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256,
            aws_lc_rs::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
            aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384,
        ]
    }

    #[tokio::test]
    async fn a_post_quantum_tls13_server_is_reached_through_the_tunnel() {
        let (port, mut agreed) = server(
            all_tls13_suites(),
            vec![aws_lc_rs::kx_group::X25519, aws_lc_rs::kx_group::X25519MLKEM768],
            &[&rustls::version::TLS13],
        )
        .await;
        let tunnels = Tunnels::default();
        let opened = tunnels.open("127.0.0.1", port, Some(&pin())).await.expect("the tunnel opens");
        assert_eq!(opened.fingerprint, pin());
        assert!(!opened.trusted);

        // The probe connection, then one carried for the page. Each uses the
        // hybrid group and AES-256-GCM, whatever the server would prefer.
        let mut page = TcpStream::connect(("127.0.0.1", opened.port)).await.unwrap();
        page.write_all(b"ping").await.unwrap();
        let mut reply = [0u8; 4];
        timeout(CONNECT_TIMEOUT, page.read_exact(&mut reply)).await.unwrap().unwrap();
        assert_eq!(&reply, b"pong");
        for _ in 0..2 {
            let (suite, group) = agreed.next().await;
            assert_eq!(suite, CipherSuite::TLS13_AES_256_GCM_SHA384);
            assert_eq!(group, NamedGroup::X25519MLKEM768);
        }
        tunnels.close_all();
    }

    #[tokio::test]
    async fn chacha20_is_used_when_the_server_has_no_aes_256() {
        let (port, mut agreed) = server(
            vec![aws_lc_rs::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256],
            vec![aws_lc_rs::kx_group::X25519MLKEM768],
            &[&rustls::version::TLS13],
        )
        .await;
        let tunnels = Tunnels::default();
        tunnels.open("127.0.0.1", port, Some(&pin())).await.expect("the tunnel opens");
        let (suite, group) = agreed.next().await;
        assert_eq!(suite, CipherSuite::TLS13_CHACHA20_POLY1305_SHA256);
        assert_eq!(group, NamedGroup::X25519MLKEM768);
        tunnels.close_all();
    }

    /// The server has no TLS in common with the tunnel: the page is told the
    /// server needs updating, as an `unreachable` failure it shows as is.
    async fn refused(port: u16) {
        match Tunnels::default().open("127.0.0.1", port, Some(&pin())).await {
            Err(Failure::Unreachable { message }) => assert_eq!(message, OUTDATED),
            other => panic!("expected a refused handshake, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_server_that_is_not_tls_is_unreachable_not_out_of_date() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let _ = tcp.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            }
        });
        match Tunnels::default().open("127.0.0.1", port, Some(&pin())).await {
            Err(Failure::Unreachable { message }) => assert!(message.contains("secure connection"), "{message}"),
            other => panic!("expected an unreachable server, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_failed_accept_does_not_end_the_tunnel() {
        let (port, _) = server(all_tls13_suites(), vec![aws_lc_rs::kx_group::X25519MLKEM768], &[&rustls::version::TLS13]).await;
        let target = Arc::new(Target::new("127.0.0.1", port, parse_fingerprint(&pin())).unwrap());
        let listener = Arc::new(TcpListener::bind(("127.0.0.1", 0)).await.unwrap());
        let local = listener.local_addr().unwrap().port();
        // The first two accepts fail, as a reset page connection would.
        let failures = Arc::new(std::sync::atomic::AtomicUsize::new(2));
        let accept = {
            let listener = listener.clone();
            move || {
                let listener = listener.clone();
                let failures = failures.clone();
                async move {
                    let left = failures.load(std::sync::atomic::Ordering::SeqCst);
                    if left > 0 {
                        failures.store(left - 1, std::sync::atomic::Ordering::SeqCst);
                        return Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset));
                    }
                    listener.accept().await.map(|(page, _)| page)
                }
            }
        };
        let task = tokio::spawn(forward(accept, target));

        let mut page = TcpStream::connect(("127.0.0.1", local)).await.unwrap();
        page.write_all(b"ping").await.unwrap();
        let mut reply = [0u8; 4];
        timeout(CONNECT_TIMEOUT, page.read_exact(&mut reply)).await.unwrap().unwrap();
        assert_eq!(&reply, b"pong");
        task.abort();
    }

    #[tokio::test]
    async fn a_server_with_only_classical_x25519_is_refused() {
        let (port, _) = server(all_tls13_suites(), vec![aws_lc_rs::kx_group::X25519], &[&rustls::version::TLS13]).await;
        refused(port).await;
    }

    #[tokio::test]
    async fn a_server_with_only_aes_128_is_refused() {
        let (port, _) = server(
            vec![aws_lc_rs::cipher_suite::TLS13_AES_128_GCM_SHA256],
            vec![aws_lc_rs::kx_group::X25519MLKEM768],
            &[&rustls::version::TLS13],
        )
        .await;
        refused(port).await;
    }
}
