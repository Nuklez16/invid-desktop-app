use crate::groups::Result;
use quinn::{Connection, Endpoint, RecvStream, SendStream, crypto::rustls::QuicClientConfig};
use rustls::crypto::aws_lc_rs as aws;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
use zeroize::Zeroizing;

/// How long each step of opening a connection may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// Datagrams waiting to leave, in bytes. Voice may use all of it; video
/// is held to `share::VIDEO_QUEUE` so speech never waits behind a frame.
pub const SEND_BUFFER: usize = 1024 * 1024;

/// TLS alerts are carried as QUIC transport error codes 0x100 to 0x1ff.
fn is_crypto(code: u64) -> bool {
    (0x100..0x200).contains(&code)
}

/// Why a connection could not be opened, for the app to explain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFailure {
    /// No answer over UDP: the port is closed or only TCP is forwarded.
    Unreachable,
    /// The server's certificate is not the one confirmed for it.
    Certificate,
    /// The server answered but speaks something this app can't.
    Incompatible,
    /// The server dropped the session's ticket.
    Refused,
}

impl OpenFailure {
    /// The stable name the app shows its own message for.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unreachable => "unreachable",
            Self::Certificate => "certificate",
            Self::Incompatible => "incompatible",
            Self::Refused => "refused",
        }
    }
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for OpenFailure {}

/// TLS 1.3 with X25519MLKEM768 only. The suites are listed in preference
/// order. rustls refuses QUIC unless TLS13_AES_128_GCM_SHA256 is also
/// offered, because RFC 9001 protects Initial packets with it, so it goes
/// last: a relay that prefers AES-256 negotiates AES-256.
pub fn tls_config(
    verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
) -> Result<rustls::ClientConfig> {
    let mut provider = aws::default_provider();
    provider.cipher_suites = vec![
        aws::cipher_suite::TLS13_AES_256_GCM_SHA384,
        aws::cipher_suite::TLS13_CHACHA20_POLY1305_SHA256,
        aws::cipher_suite::TLS13_AES_128_GCM_SHA256,
    ];
    provider.kx_groups = vec![aws::kx_group::X25519MLKEM768];
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"invid/2".to_vec()];
    Ok(tls)
}

pub struct Transport {
    _endpoint: Endpoint,
    pub connection: Connection,
    pub send: SendStream,
    pub recv: RecvStream,
    pub text_send: SendStream,
    pub text_recv: RecvStream,
}
impl Transport {
    pub async fn open(
        addr: SocketAddr,
        host: &str,
        verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
        ticket: Zeroizing<String>,
    ) -> Result<Self> {
        if ticket.len() != 64 || !ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid ticket".into());
        }
        let tls = tls_config(verifier)?;
        let initial = aws::cipher_suite::TLS13_AES_128_GCM_SHA256
            .tls13()
            .unwrap()
            .quic_suite()
            .unwrap();
        let crypto = QuicClientConfig::with_initial(Arc::new(tls), initial)?;
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        let mut transport = quinn::TransportConfig::default();
        transport
            // A killed relay sends no close. A first unacknowledged ping can
            // restart QUIC's idle clock once. Leave time for that ping within
            // the desktop's ten-second loss detection budget on healthy paths.
            .keep_alive_interval(Some(Duration::from_secs(2)))
            .max_idle_timeout(Some(Duration::from_secs(7).try_into()?))
            .datagram_send_buffer_size(SEND_BUFFER)
            .datagram_receive_buffer_size(Some(2 * 1024 * 1024));
        config.transport_config(Arc::new(transport));
        let mut endpoint = Endpoint::client(
            if addr.is_ipv4() {
                "0.0.0.0:0"
            } else {
                "[::]:0"
            }
            .parse()?,
        )?;
        endpoint.set_default_client_config(config);
        // The handshake: no answer at all is almost always UDP blocked on the
        // way (only TCP forwarded), as the sign-in before it worked over TCP.
        let connection = match timeout(OPEN_TIMEOUT, endpoint.connect(addr, host)?).await {
            Err(_) | Ok(Err(quinn::ConnectionError::TimedOut)) => {
                return Err(OpenFailure::Unreachable.into());
            }
            Ok(Err(quinn::ConnectionError::TransportError(error)))
                if is_crypto(error.code.into()) =>
            {
                // This side refused the server's certificate.
                return Err(OpenFailure::Certificate.into());
            }
            Ok(Err(quinn::ConnectionError::ConnectionClosed(close)))
                if is_crypto(close.error_code.into()) =>
            {
                // The server refused this side's TLS: no suite or group in common.
                return Err(OpenFailure::Incompatible.into());
            }
            Ok(result) => result?,
        };
        if connection.max_datagram_size().unwrap_or(0) < 1152 {
            return Err(OpenFailure::Incompatible.into());
        }
        // The ticket: a server that drops the connection here did not know it
        // (expired, or its relay restarted since it was issued).
        let streams = timeout(OPEN_TIMEOUT, async {
            let (mut send, mut recv) = connection.open_bi().await?;
            send.write_all(ticket.as_bytes()).await?;
            if recv.read_u8().await? != 2 {
                return Ok(Err(OpenFailure::Incompatible));
            }
            let (mut text_send, mut text_recv) = connection.open_bi().await?;
            text_send.write_all(b"T").await?;
            if text_recv.read_u8().await? != 2 {
                return Ok(Err(OpenFailure::Incompatible));
            }
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(Ok((
                send, recv, text_send, text_recv,
            )))
        })
        .await;
        let (send, recv, text_send, text_recv) = match streams {
            Ok(Ok(Ok(streams))) => streams,
            Ok(Ok(Err(failure))) => return Err(failure.into()),
            Err(_) | Ok(Err(_)) => return Err(OpenFailure::Refused.into()),
        };
        Ok(Self {
            _endpoint: endpoint,
            connection,
            send,
            recv,
            text_send,
            text_recv,
        })
    }
    /// Keep the endpoint alive long enough to transmit CONNECTION_CLOSE.
    /// Locally closed connections can resolve closed() before the peer
    /// has seen a single close packet, especially on process shutdown.
    pub async fn shutdown(&self) {
        self.connection.close(0u32.into(), b"session ended");
        let _ = timeout(Duration::from_secs(2), self._endpoint.wait_idle()).await;
    }

    /// Ends with Ok once the server finishes its side of the stream (after a
    /// kick or ban), having delivered every record before the finish.
    pub async fn records(
        send: &mut SendStream,
        recv: &mut RecvStream,
        mut outgoing: tokio::sync::mpsc::Receiver<String>,
        incoming: impl Fn(String) -> Result<()>,
    ) -> Result<()> {
        // Never cancel a partial read when a request becomes ready.
        let read = async {
            while let Some(record) = Self::next(recv).await? {
                incoming(String::from_utf8(record)?)?
            }
            Ok(())
        };
        let write = async {
            while let Some(record) = outgoing.recv().await {
                Self::write(send, record.as_bytes()).await?
            }
            Ok(())
        };
        tokio::select! { result=read=>result,result=write=>result }
    }
    pub async fn write(send: &mut SendStream, data: &[u8]) -> Result<()> {
        if !(1..=1048576).contains(&data.len()) {
            return Err("invalid record length".into());
        }
        send.write_u32(data.len() as u32).await?;
        send.write_all(data).await?;
        Ok(())
    }
    pub async fn read(recv: &mut RecvStream) -> Result<Vec<u8>> {
        Self::next(recv)
            .await?
            .ok_or_else(|| "stream finished".into())
    }
    /// The next record, or None when the stream finished cleanly between
    /// records. A finish inside a record is an error.
    pub async fn next(recv: &mut RecvStream) -> Result<Option<Vec<u8>>> {
        let mut length = [0; 4];
        match recv.read_exact(&mut length).await {
            Ok(()) => {}
            Err(quinn::ReadExactError::FinishedEarly(0)) => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let n = u32::from_be_bytes(length) as usize;
        // A history page can include 100 archives and their quoted replies.
        if !(1..=16 * 1024 * 1024).contains(&n) {
            return Err("invalid record length".into());
        }
        let mut data = vec![0; n];
        recv.read_exact(&mut data).await?;
        Ok(Some(data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::{
        DigitallySignedStruct, SignatureScheme,
        client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        pki_types::{CertificateDer, ServerName, UnixTime},
    };

    #[derive(Debug)]
    struct Refuse;
    impl ServerCertVerifier for Refuse {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> std::result::Result<ServerCertVerified, rustls::Error> {
            Err(rustls::Error::General("test".into()))
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Err(rustls::Error::General("test".into()))
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Err(rustls::Error::General("test".into()))
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            vec![
                SignatureScheme::ED25519,
                SignatureScheme::ECDSA_NISTP256_SHA256,
            ]
        }
    }

    #[test]
    fn quic_accepts_the_client_config_and_prefers_aes_256() -> Result<()> {
        let tls = Arc::new(tls_config(Arc::new(Refuse))?);
        assert_eq!(
            tls.crypto_provider().cipher_suites[0].suite(),
            rustls::CipherSuite::TLS13_AES_256_GCM_SHA384
        );
        // rustls rejects a QUIC client without the Initial packet suite.
        rustls::quic::ClientConnection::new(
            tls,
            rustls::quic::Version::V1,
            ServerName::try_from("localhost")?,
            Vec::new(),
        )?;
        Ok(())
    }
}
