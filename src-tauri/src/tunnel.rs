//! Loopback tunnels to self-hosted voice servers.
//!
//! A voice server is reached over TLS on one port. One addressed by domain
//! has a certificate from a public authority; one addressed by IP has a
//! self-signed certificate, which the person accepts once by its SHA-256
//! fingerprint and the app then pins. The WebView can do neither the pinning
//! nor the prompt, so the page talks plain HTTP and WebSocket to a port on
//! 127.0.0.1 and this module carries each connection to the server over TLS,
//! checking the certificate on every one.
//!
//! Only the control connection and LiveKit's signalling go through here.
//! Voice and screen share media travel straight from the WebView to the
//! server over WebRTC, which is encrypted end to end by its own keys.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde::Serialize;
use tokio::io::copy_bidirectional;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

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

type Fingerprint = [u8; 32];

fn fingerprint_of(certificate: &CertificateDer<'_>) -> Fingerprint {
    let digest = ::ring::digest::digest(&::ring::digest::SHA256, certificate.as_ref());
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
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

#[derive(Debug, Clone, Copy)]
struct Seen {
    fingerprint: Fingerprint,
    trusted: bool,
}

/// Accepts the pinned certificate when there is a pin, and otherwise only a
/// certificate a public authority vouches for. Either way it notes what the
/// server presented, so a refusal can say which fingerprint to confirm.
#[derive(Debug)]
struct Checker {
    provider: Arc<CryptoProvider>,
    public: Arc<WebPkiServerVerifier>,
    pin: Option<Fingerprint>,
    seen: Mutex<Option<Seen>>,
}

impl ServerCertVerifier for Checker {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let fingerprint = fingerprint_of(end_entity);
        let trusted = self
            .public
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            .is_ok();
        *self.seen.lock().unwrap() = Some(Seen { fingerprint, trusted });
        let accepted = match self.pin {
            Some(pin) => pin == fingerprint,
            None => trusted,
        };
        if accepted {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General("certificate not accepted".into()))
        }
    }

    // The handshake signature proves the server holds the certificate's key.
    // It is checked in full for a pinned certificate too.
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// Where a tunnel leads and how its certificate is checked.
struct Target {
    host: String,
    port: u16,
    name: ServerName<'static>,
    checker: Arc<Checker>,
    connector: TlsConnector,
}

impl Target {
    fn new(host: &str, port: u16, pin: Option<Fingerprint>) -> Result<Self, String> {
        let name = ServerName::try_from(host.to_owned()).map_err(|_| "That address is not valid.".to_string())?;
        // ring is the provider the rest of the app's TLS (the HTTP plugin)
        // already uses; rustls marks it deprecated only for lacking
        // post-quantum key exchange.
        #[allow(deprecated)]
        let provider = Arc::new(ring::default_provider());
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let public = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|error| error.to_string())?;
        let checker = Arc::new(Checker { provider: provider.clone(), public, pin, seen: Mutex::new(None) });
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(checker.clone())
            .with_no_client_auth();
        Ok(Self { host: host.to_owned(), port, name, checker, connector: TlsConnector::from(Arc::new(config)) })
    }

    async fn connect(&self) -> Result<TlsStream<TcpStream>, String> {
        let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect((self.host.as_str(), self.port)))
            .await
            .map_err(|_| "The server did not answer in time.".to_string())?
            .map_err(|error| format!("Could not reach the server: {error}."))?;
        let _ = tcp.set_nodelay(true);
        timeout(CONNECT_TIMEOUT, self.connector.connect(self.name.clone(), tcp))
            .await
            .map_err(|_| "The server did not answer in time.".to_string())?
            .map_err(|error| format!("Could not open a secure connection: {error}."))
    }
}

/// The tunnels this app has open, by loopback port.
#[derive(Default)]
pub struct Tunnels {
    open: Mutex<HashMap<u16, JoinHandle<()>>>,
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
        let seen = match (probe, seen) {
            (Ok(_), Some(seen)) => seen,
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
        let target = Arc::new(target);
        let task = tokio::spawn(async move {
            // Dropping the set, when the tunnel closes, ends every connection.
            let mut connections = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut page, _)) = accepted else { break };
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
        });
        self.open.lock().unwrap().insert(local, task);
        Ok(Opened { port: local, fingerprint: format_fingerprint(&seen.fingerprint), trusted: seen.trusted })
    }

    pub fn close(&self, port: u16) {
        if let Some(task) = self.open.lock().unwrap().remove(&port) {
            task.abort();
        }
    }

    pub fn close_all(&self) {
        for (_, task) in self.open.lock().unwrap().drain() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
