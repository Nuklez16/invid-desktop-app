use crate::groups::Result;
use quinn::{Connection, Endpoint, RecvStream, SendStream, crypto::rustls::QuicClientConfig};
use rustls::crypto::aws_lc_rs as aws;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};
use zeroize::Zeroizing;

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
            .keep_alive_interval(Some(Duration::from_secs(5)))
            .datagram_send_buffer_size(1024 * 1024)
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
        timeout(Duration::from_secs(10), async {
            let connection = endpoint.connect(addr, host)?.await?;
            if connection.max_datagram_size().unwrap_or(0) < 1152 {
                return Err("datagram support required".into());
            }
            let (mut send, mut recv) = connection.open_bi().await?;
            send.write_all(ticket.as_bytes()).await?;
            if recv.read_u8().await? != 2 {
                return Err("protocol mismatch".into());
            }
            let (mut text_send, mut text_recv) = connection.open_bi().await?;
            text_send.write_all(b"T").await?;
            if text_recv.read_u8().await? != 2 {
                return Err("text protocol mismatch".into());
            }
            Ok(Self {
                _endpoint: endpoint,
                connection,
                send,
                recv,
                text_send,
                text_recv,
            })
        })
        .await?
    }
    pub async fn records(
        send: &mut SendStream,
        recv: &mut RecvStream,
        mut outgoing: tokio::sync::mpsc::Receiver<String>,
        incoming: impl Fn(String) -> Result<()>,
    ) -> Result<()> {
        // Never cancel a partial read when a request becomes ready.
        let read = async {
            loop {
                incoming(String::from_utf8(Self::read(recv).await?)?)?
            }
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
        let n = recv.read_u32().await? as usize;
        // A history page can include 100 archives and their quoted replies.
        if !(1..=16 * 1024 * 1024).contains(&n) {
            return Err("invalid record length".into());
        }
        let mut data = vec![0; n];
        recv.read_exact(&mut data).await?;
        Ok(data)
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
            vec![SignatureScheme::ED25519, SignatureScheme::ECDSA_NISTP256_SHA256]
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
