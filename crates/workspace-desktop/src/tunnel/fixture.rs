//! Synthetic authenticated loopback proxy and TLS gateway. No public network or accounts.
use super::*;
use std::io;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::mpsc::{self, error::TryRecvError},
    task::JoinSet,
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

const GATEWAY_NAME: &str = "gateway.fixture.invalid";

pub(crate) struct Fixture {
    listener: JoinSet<io::Result<()>>,
    // A missing stream records an expected TLS certificate refusal.
    streams: mpsc::Receiver<Option<TlsStream<TcpStream>>>,
}

impl Fixture {
    pub(crate) async fn start() -> anyhow::Result<(Connection, Self)> {
        Self::with_status(GATEWAY_NAME, wire::OK).await
    }

    async fn with_status(name: &str, status: u8) -> anyhow::Result<(Connection, Self)> {
        let server = TcpListener::bind("127.0.0.1:0").await?;
        let address = server.local_addr()?;
        let cert = rcgen::generate_simple_self_signed(vec![GATEWAY_NAME.into()])?;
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
        let expect_bad_certificate = name != GATEWAY_NAME;
        let mut listener = JoinSet::new();
        listener.spawn(async move {
            loop {
                let (socket, _) = server.accept().await?;
                let mut socket = BufReader::new(socket);
                let mut headers = String::new();
                while socket.read_line(&mut headers).await? > 0 && !headers.ends_with("\r\n\r\n") {}
                assert!(headers.starts_with("CONNECT 127.0.0.1:9443 HTTP/1.1\r\n"));
                assert!(headers.contains("Proxy-Authorization: Basic fixture\r\n"));
                socket
                    .get_mut()
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await?;
                let mut stream = match acceptor.accept(socket.into_inner()).await {
                    Ok(stream) => stream,
                    Err(error)
                        if expect_bad_certificate
                            && matches!(
                                error.get_ref().and_then(|cause| cause.downcast_ref()),
                                Some(rustls::Error::AlertReceived(
                                    rustls::AlertDescription::BadCertificate
                                ))
                            ) =>
                    {
                        if sender.send(None).await.is_err() {
                            break;
                        }
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                let mut frame = [0; 1 + wire::TOKEN_LEN];
                stream.read_exact(&mut frame).await?;
                assert_eq!(frame[0], wire::VERSION);
                assert_eq!(frame[1..], [b'a'; wire::TOKEN_LEN]);
                stream.write_all(&[status]).await?;
                if sender.send(Some(stream)).await.is_err() {
                    break;
                }
            }
            Ok(())
        });
        Ok((conn, Self { listener, streams }))
    }

    async fn check_listener(&mut self) -> anyhow::Result<()> {
        if self.streams.is_closed()
            && let Some(result) = self.listener.join_next().await
        {
            result??;
        }
        Ok(())
    }

    async fn recv(&mut self) -> anyhow::Result<Option<TlsStream<TcpStream>>> {
        if let Some(stream) = self.streams.recv().await {
            return Ok(stream);
        }
        self.check_listener().await?;
        anyhow::bail!("fixture stopped")
    }

    pub(crate) async fn accept(&mut self) -> anyhow::Result<TlsStream<TcpStream>> {
        self.recv()
            .await?
            .ok_or_else(|| anyhow::anyhow!("fixture client rejected the TLS certificate"))
    }
}

#[tokio::test]
async fn verifies_name_and_stops_on_rejection() -> anyhow::Result<()> {
    let (conn, mut server) = Fixture::with_status("wrong.invalid", wire::OK).await?;
    let opened = conn.open().await;
    server.check_listener().await?;
    assert!(matches!(opened, Err(Error::Unavailable)));
    assert!(conn.interrupted());
    for _ in 0..2 {
        assert!(timeout(wire::TIMEOUT, server.recv()).await??.is_none());
    }
    assert!(matches!(
        server.streams.try_recv(),
        Err(TryRecvError::Empty)
    ));
    let (conn, mut server) = Fixture::with_status(GATEWAY_NAME, wire::REJECTED).await?;
    let opened = conn.open().await;
    server.check_listener().await?;
    assert!(matches!(opened, Err(Error::Unauthorized)));
    assert!(conn.revoked());
    server.accept().await?;
    assert!(matches!(
        server.streams.try_recv(),
        Err(TryRecvError::Empty)
    ));
    Ok(())
}

#[tokio::test]
async fn retries_only_before_target_and_prefers_working_carrier() -> anyhow::Result<()> {
    let (mut conn, mut server) = Fixture::start().await?;
    let refused = TcpListener::bind("127.0.0.1:0").await?;
    Arc::get_mut(&mut conn.0).unwrap().carriers[0] = cloud::Carrier::fixture(refused.local_addr()?);
    drop(refused);
    let opened = conn.open().await;
    server.check_listener().await?;
    let _stream = opened.map_err(|e| anyhow::anyhow!("{e:?}"))?;
    server.accept().await?;
    assert_eq!(conn.0.preferred.load(Ordering::Relaxed), 1);
    Ok(())
}

#[tokio::test]
async fn accept_reports_incomplete_auth_frame() -> anyhow::Result<()> {
    let (conn, mut server) = Fixture::start().await?;
    let _client = timeout(wire::TIMEOUT, async {
        let socket = conn.0.carriers[0]
            .connect(conn.0.config.gateway_port)
            .await?;
        let mut stream = conn.0.tls.connect(conn.0.name.clone(), socket).await?;
        stream.write_all(&[wire::VERSION]).await?;
        stream.shutdown().await?;
        Ok::<_, io::Error>(stream)
    })
    .await??;
    let Err(error) = timeout(wire::TIMEOUT, server.accept()).await? else {
        anyhow::bail!("fixture accepted an incomplete auth frame");
    };
    assert_eq!(
        error.downcast_ref::<io::Error>().map(io::Error::kind),
        Some(io::ErrorKind::UnexpectedEof)
    );
    Ok(())
}
