//! Voice server TLS policy shared with the native desktop core.
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    AlertDescription, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

pub(crate) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Shown when the server cannot speak the TLS this app requires, which is
/// what a voice server from before the post-quantum change does.
pub const OUTDATED: &str = "This voice server is out of date and needs updating: it doesn't support the post-quantum \
     encryption (TLS 1.3 with X25519MLKEM768) this app requires.";

pub(crate) type Fingerprint = [u8; 32];

pub(crate) fn fingerprint_of(certificate: &CertificateDer<'_>) -> Fingerprint {
    let digest = ::aws_lc_rs::digest::digest(&::aws_lc_rs::digest::SHA256, certificate.as_ref());
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_ref());
    out
}

/// Whether a failed handshake means the server and this app have no TLS
/// version, key exchange group or cipher suite in common.
fn incompatible(error: &std::io::Error) -> bool {
    let Some(error) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    else {
        return false;
    };
    matches!(
        error,
        rustls::Error::PeerIncompatible(_)
            | rustls::Error::AlertReceived(
                AlertDescription::HandshakeFailure
                    | AlertDescription::ProtocolVersion
                    | AlertDescription::InsufficientSecurity
            )
    )
}

/// The only TLS the tunnel speaks: aws-lc-rs limited to TLS 1.3 suites
/// (AES-256-GCM first) and the X25519MLKEM768 hybrid group.
fn provider() -> CryptoProvider {
    CryptoProvider {
        cipher_suites: vec![
            aws_lc_rs::cipher_suite::TLS13_AES_256_GCM_SHA384,
            aws_lc_rs::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        ],
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..aws_lc_rs::default_provider()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Seen {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) trusted: bool,
}

/// Accepts the pinned certificate when there is a pin, and otherwise only a
/// certificate a public authority vouches for. Either way it notes what the
/// server presented, so a refusal can say which fingerprint to confirm.
#[derive(Debug)]
pub(crate) struct Checker {
    provider: Arc<CryptoProvider>,
    public: Arc<WebPkiServerVerifier>,
    pin: Option<Fingerprint>,
    pub(crate) seen: Mutex<Option<Seen>>,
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
        *self.seen.lock().unwrap() = Some(Seen {
            fingerprint,
            trusted,
        });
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
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Where a tunnel leads and how its certificate is checked.
pub(crate) struct Target {
    pub(crate) host: String,
    pub(crate) port: u16,
    name: ServerName<'static>,
    pub(crate) checker: Arc<Checker>,
    connector: TlsConnector,
}

impl Target {
    pub(crate) fn new(host: &str, port: u16, pin: Option<Fingerprint>) -> Result<Self, String> {
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_| "That address is not valid.".to_string())?;
        let provider = Arc::new(provider());
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        // Stands in for a public authority: it vouches for `localhost` only.
        #[cfg(test)]
        {
            use rustls::pki_types::pem::PemObject;
            let ca = include_bytes!("invite/testdata/ca.pem");
            roots
                .add(CertificateDer::from_pem_slice(ca).unwrap())
                .unwrap();
        }
        let public = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|error| error.to_string())?;
        let checker = Arc::new(Checker {
            provider: provider.clone(),
            public,
            pin,
            seen: Mutex::new(None),
        });
        let config = ClientConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|error| error.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(checker.clone())
            .with_no_client_auth();
        Ok(Self {
            host: host.to_owned(),
            port,
            name,
            checker,
            connector: TlsConnector::from(Arc::new(config)),
        })
    }

    pub(crate) async fn connect(&self) -> Result<TlsStream<TcpStream>, String> {
        let tcp = timeout(
            CONNECT_TIMEOUT,
            TcpStream::connect((self.host.as_str(), self.port)),
        )
        .await
        .map_err(|_| "The server did not answer in time.".to_string())?
        .map_err(|error| format!("Could not reach the server: {error}."))?;
        let _ = tcp.set_nodelay(true);
        timeout(
            CONNECT_TIMEOUT,
            self.connector.connect(self.name.clone(), tcp),
        )
        .await
        .map_err(|_| "The server did not answer in time.".to_string())?
        .map_err(|error| {
            if incompatible(&error) {
                OUTDATED.to_string()
            } else {
                format!("Could not open a secure connection: {error}.")
            }
        })
    }
}
