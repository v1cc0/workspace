//! Synthetic authenticated loopback proxy and TLS gateway. No public network or accounts.
use super::*;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::mpsc,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

pub(crate) struct Fixture {
    listener: tokio::task::JoinHandle<()>,
    streams: mpsc::Receiver<TlsStream<TcpStream>>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

impl Fixture {
    pub(crate) async fn start() -> anyhow::Result<(Connection, Self)> {
        Self::with_status("gateway.fixture.invalid", wire::OK).await
    }

    async fn with_status(name: &str, status: u8) -> anyhow::Result<(Connection, Self)> {
        let server = TcpListener::bind("127.0.0.1:0").await?;
        let address = server.local_addr()?;
        let cert = rcgen::generate_simple_self_signed(vec!["gateway.fixture.invalid".into()])?;
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
        let tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)?;
        let acceptor = TlsAcceptor::from(Arc::new(tls));
        let config = TunnelConfig {
            version: wire::VERSION,
            endpoint: "cloud.fixture.invalid".into(),
            gateway_port: 9443,
            server_name: name.into(),
            trust_pem: Some(cert.cert.pem()),
        };
        let conn = Connection::new(
            "a".repeat(wire::TOKEN_LEN),
            config,
            [
                cloud::Carrier::fixture(address),
                cloud::Carrier::fixture(address),
            ],
        )
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let (sender, streams) = mpsc::channel(16);
        let listener = tokio::spawn(async move {
            while let Ok((socket, _)) = server.accept().await {
                let mut socket = BufReader::new(socket);
                let mut headers = String::new();
                while socket.read_line(&mut headers).await.unwrap() > 0
                    && !headers.ends_with("\r\n\r\n")
                {}
                assert!(headers.starts_with("CONNECT 127.0.0.1:9443 HTTP/1.1\r\n"));
                assert!(headers.contains("Proxy-Authorization: Basic fixture\r\n"));
                socket
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .unwrap();
                let Ok(mut stream) = acceptor.accept(socket.into_inner()).await else {
                    continue;
                };
                let mut frame = [0; 1 + wire::TOKEN_LEN];
                stream.read_exact(&mut frame).await.unwrap();
                assert_eq!(frame[0], wire::VERSION);
                assert_eq!(frame[1..], [b'a'; wire::TOKEN_LEN]);
                stream.write_all(&[status]).await.unwrap();
                if sender.send(stream).await.is_err() {
                    break;
                }
            }
        });
        Ok((conn, Self { listener, streams }))
    }

    pub(crate) async fn accept(&mut self) -> anyhow::Result<TlsStream<TcpStream>> {
        self.streams
            .recv()
            .await
            .ok_or_else(|| anyhow::anyhow!("fixture stopped"))
    }
}

#[tokio::test]
async fn verifies_name_and_stops_on_rejection() -> anyhow::Result<()> {
    let (conn, mut server) = Fixture::with_status("wrong.invalid", wire::OK).await?;
    assert!(matches!(conn.open().await, Err(Error::Unavailable)));
    assert!(conn.interrupted());
    assert!(server.streams.try_recv().is_err());
    let (conn, mut server) =
        Fixture::with_status("gateway.fixture.invalid", wire::REJECTED).await?;
    assert!(matches!(conn.open().await, Err(Error::Unauthorized)));
    assert!(conn.revoked());
    server.accept().await?;
    assert!(server.streams.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn retries_only_before_target_and_prefers_working_carrier() -> anyhow::Result<()> {
    let (mut conn, mut server) = Fixture::start().await?;
    let refused = TcpListener::bind("127.0.0.1:0").await?;
    Arc::get_mut(&mut conn.0).unwrap().carriers[0] = cloud::Carrier::fixture(refused.local_addr()?);
    drop(refused);
    let _stream = conn.open().await.map_err(|e| anyhow::anyhow!("{e:?}"))?;
    server.accept().await?;
    assert_eq!(conn.0.preferred.load(Ordering::Relaxed), 1);
    Ok(())
}
