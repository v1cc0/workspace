//! Authenticated Workspace streams over Xray. There is no direct network fallback.
pub(crate) mod cloud;
#[cfg(test)]
pub(crate) mod fixture;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Proxy;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, ServerName, pem::PemObject},
};
use rustls_platform_verifier::BuilderVerifierExt;
use std::{
    net::SocketAddr,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::watch,
    time::timeout,
};
use tokio_rustls::{TlsConnector, client::TlsStream};
use workspace_protocol::{self as wire, TunnelConfig};

use crate::{
    local_db,
    proxy::{LocalProxy, TunnelState},
    session::{self, Error},
};

static LOCAL: LazyLock<std::io::Result<LocalTunnel>> = LazyLock::new(|| {
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(std::io::Error::other)?;
    let secret = URL_SAFE_NO_PAD.encode(random);
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    let state = TunnelState::default();
    let proxy = LocalProxy::new(state.clone(), &secret);
    session::start_proxy(async move { proxy.serve(TcpListener::from_std(listener)?).await })?;
    Ok(LocalTunnel {
        state,
        address,
        secret,
    })
});

struct LocalTunnel {
    state: TunnelState,
    address: SocketAddr,
    secret: String,
}

impl LocalTunnel {
    fn http_proxy(&self) -> Option<(u64, Proxy)> {
        let (generation, connection) = self.state.snapshot();
        if !connection?.available() {
            return None;
        }
        let password = crate::proxy::session_password(&self.secret, generation);
        Proxy::all(format!("http://{}", self.address))
            .ok()
            .map(|proxy| (generation, proxy.basic_auth(crate::proxy::USER, &password)))
    }
}

fn local() -> std::io::Result<&'static LocalTunnel> {
    LOCAL.as_ref().map_err(std::io::Error::other)
}

#[cfg(any(target_os = "linux", windows))]
pub(crate) fn browser_state() -> std::io::Result<TunnelState> {
    Ok(local()?.state.clone())
}

pub(crate) fn matches_session(token: &str, config: Option<&TunnelConfig>) -> bool {
    let Some(config) = config else { return false };
    let Some((_, Some(conn))) = LOCAL.as_ref().ok().map(|local| local.state.snapshot()) else {
        return true;
    };
    conn.0.token == token && &conn.0.config == config
}

pub(crate) fn http_client() -> Option<(u64, reqwest::ClientBuilder)> {
    let (generation, proxy) = local().ok()?.http_proxy()?;
    Some((generation, reqwest::Client::builder().proxy(proxy)))
}

pub(crate) fn generation() -> Option<u64> {
    let (generation, connection) = local().ok()?.state.snapshot();
    connection.filter(Connection::available).map(|_| generation)
}

pub(crate) fn install(connection: Option<Connection>) {
    if let Ok(tunnel) = local() {
        tunnel.state.set(connection);
    }
}

pub(crate) async fn connect(
    scope: String,
    token: String,
    transport: TunnelConfig,
    profile: wire::CloudProfile,
) -> Result<Option<Connection>, Error> {
    let state = &local().map_err(|_| Error::Unavailable)?.state;
    let carriers = cloud::carriers(profile, &transport.endpoint)?;
    if let (_, Some(current)) = state.snapshot() {
        let unchanged = current
            .0
            .carriers
            .iter()
            .zip(&carriers)
            .all(|(a, b)| a.outbound == b.outbound);
        if !unchanged {
            current.close();
        } else if current.available() {
            return Ok(None);
        }
    }
    let connection = Connection::new(token, transport.clone(), carriers)?;
    local_db::open()
        .await?
        .save(
            "tunnel",
            &scope,
            Some(serde_json::to_string(&transport).map_err(|_| Error::TunnelStorage)?),
        )
        .await
        .map_err(|_| Error::TunnelStorage)?;
    // A local CONNECT response alone is not proof of an authenticated route.
    connection.open().await?;
    Ok(Some(connection))
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Online,
    Interrupted,
    Revoked,
}

#[derive(Clone)]
pub(crate) struct Connection(Arc<Gateway>);

struct Gateway {
    token: String,
    config: TunnelConfig,
    name: ServerName<'static>,
    tls: TlsConnector,
    carriers: [cloud::Carrier; 2],
    preferred: AtomicUsize,
    status: watch::Sender<Status>,
}

impl Connection {
    fn new(
        token: String,
        config: TunnelConfig,
        carriers: [cloud::Carrier; 2],
    ) -> Result<Self, Error> {
        if token.len() != wire::TOKEN_LEN
            || config.version != wire::VERSION
            || config.gateway_port == 0
            || rustls::pki_types::DnsName::try_from(config.endpoint.as_str()).is_err()
        {
            return Err(Error::InvalidResponse);
        }
        let name =
            ServerName::try_from(config.server_name.clone()).map_err(|_| Error::InvalidResponse)?;
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|_| Error::Unavailable)?;
        let tls = if let Some(pem) = &config.trust_pem {
            if pem.len() > wire::TUNNEL_CERT_LIMIT {
                return Err(Error::InvalidResponse);
            }
            let cert = CertificateDer::from_pem_slice(pem.as_bytes())
                .map_err(|_| Error::InvalidResponse)?;
            let mut roots = RootCertStore::empty();
            roots.add(cert).map_err(|_| Error::InvalidResponse)?;
            tls.with_root_certificates(roots)
        } else {
            tls.with_platform_verifier()
                .map_err(|_| Error::Unavailable)?
        };
        Ok(Self(Arc::new(Gateway {
            token,
            config,
            name,
            tls: TlsConnector::from(Arc::new(tls.with_no_client_auth())),
            carriers,
            preferred: AtomicUsize::new(0),
            status: watch::Sender::new(Status::Online),
        })))
    }

    pub(crate) fn available(&self) -> bool {
        *self.0.status.borrow() == Status::Online
    }
    pub(crate) fn interrupted(&self) -> bool {
        *self.0.status.borrow() == Status::Interrupted
    }
    pub(crate) fn revoked(&self) -> bool {
        *self.0.status.borrow() == Status::Revoked
    }
    pub(crate) fn close(&self) {
        self.0.status.send_replace(Status::Revoked);
    }
    pub(crate) async fn closed(&self) {
        let _ = self
            .0
            .status
            .subscribe()
            .wait_for(|state| *state == Status::Revoked)
            .await;
    }

    pub(crate) async fn open(&self) -> Result<TlsStream<TcpStream>, Error> {
        let gateway = &self.0;
        let first = gateway.preferred.load(Ordering::Relaxed);
        for index in [first, 1 - first] {
            if !self.available() {
                return Err(Error::Unavailable);
            }
            let attempt = async {
                let socket = gateway.carriers[index]
                    .connect(gateway.config.gateway_port)
                    .await?;
                let mut stream = gateway.tls.connect(gateway.name.clone(), socket).await?;
                let mut frame = [wire::VERSION; 1 + wire::TOKEN_LEN];
                frame[1..].copy_from_slice(gateway.token.as_bytes());
                stream.write_all(&frame).await?;
                let status = stream.read_u8().await?;
                Ok::<_, std::io::Error>((stream, status))
            };
            match timeout(wire::TIMEOUT, attempt).await {
                Ok(Ok((stream, wire::OK))) if self.available() => {
                    gateway.preferred.store(index, Ordering::Relaxed);
                    return Ok(stream);
                }
                Ok(Ok((_, wire::REJECTED))) => {
                    self.close();
                    return Err(Error::Unauthorized);
                }
                Ok(Ok(_)) => return Err(Error::Unavailable),
                _ => continue,
            }
        }
        gateway.status.send_if_modified(|state| {
            if *state != Status::Online {
                return false;
            }
            *state = Status::Interrupted;
            true
        });
        Err(Error::Unavailable)
    }
}
