//! The authenticated QUIC connection and its loopback proxy for desktop clients.

use std::{
    net::SocketAddr,
    path::Path,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use quinn::{Connection, Endpoint};
use reqwest::Proxy;
use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use tokio::{net::TcpListener, time::timeout};
use turso::{Builder, params};
use url::Host;
use workspace_protocol::{self as wire, TunnelConfig};

use crate::{
    config,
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

pub(crate) struct LocalTunnel {
    state: TunnelState,
    address: SocketAddr,
    secret: String,
}

impl LocalTunnel {
    #[cfg(target_os = "linux")]
    pub fn browser_proxy(&self) -> (u64, SocketAddr, String) {
        let (generation, _) = self.state.snapshot();
        (
            generation,
            self.address,
            crate::proxy::session_password(&self.secret, generation),
        )
    }

    pub fn http_proxy(&self) -> Option<Proxy> {
        let (generation, connection) = self.state.snapshot();
        if connection?.close_reason().is_some() {
            return None;
        }
        let password = crate::proxy::session_password(&self.secret, generation);
        Proxy::all(format!("http://{}", self.address))
            .ok()
            .map(|proxy| proxy.basic_auth(crate::proxy::USER, &password))
    }
}

pub(crate) fn local() -> std::io::Result<&'static LocalTunnel> {
    LOCAL.as_ref().map_err(std::io::Error::other)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TunnelStatus {
    SignedOut,
    Connecting,
    Connected,
    Failed(&'static str),
}

static STATUS: Mutex<TunnelStatus> = Mutex::new(TunnelStatus::SignedOut);

pub(crate) fn set_status(status: TunnelStatus) {
    *STATUS.lock().unwrap() = status;
}

pub(crate) fn status() -> TunnelStatus {
    let status = *STATUS.lock().unwrap();
    if status == TunnelStatus::Connected && !connected() {
        TunnelStatus::Failed("与服务器的连接已断开。")
    } else {
        status
    }
}

pub(crate) fn connected() -> bool {
    generation().is_some()
}

pub(crate) fn generation() -> Option<u64> {
    let (generation, connection) = local().ok()?.state.snapshot();
    connection
        .filter(|conn| conn.close_reason().is_none())
        .map(|_| generation)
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
) -> Result<Connection, Error> {
    local().map_err(|_| Error::Unavailable)?;
    if transport.version != wire::VERSION
        || transport.endpoint.len() > wire::TARGET_LIMIT
        || wire::authority(&transport.endpoint).is_none()
        || rustls::pki_types::ServerName::try_from(transport.server_name.as_str()).is_err()
    {
        return Err(Error::InvalidResponse);
    }
    let tls = client_tls(transport.trust_pem.as_deref())?;
    let dir = config::config_dir().ok_or(Error::TunnelStorage)?;
    std::fs::create_dir_all(&dir).map_err(|_| Error::TunnelStorage)?;
    save_config(&dir.join("connections.db"), &scope, &transport)
        .await
        .map_err(|_| Error::TunnelStorage)?;
    dial(transport, &token, tls).await
}

async fn save_config(path: &Path, scope: &str, config: &TunnelConfig) -> anyhow::Result<()> {
    let path = path
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Invalid connection database path"))?;
    let conn = Builder::new_local(path).build().await?.connect()?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS tunnel (scope TEXT PRIMARY KEY NOT NULL, config TEXT NOT NULL)",
        (),
    )
    .await?;
    conn.execute(
        "INSERT INTO tunnel (scope, config) VALUES (?1, ?2)
         ON CONFLICT(scope) DO UPDATE SET config = excluded.config WHERE tunnel.config <> excluded.config",
        params![scope, serde_json::to_string(config)?],
    ).await?;
    Ok(())
}

fn client_tls(certificate: Option<&str>) -> Result<quinn::ClientConfig, Error> {
    if let Some(pem) = certificate {
        if pem.len() > wire::TUNNEL_CERT_LIMIT {
            return Err(Error::InvalidResponse);
        }
        let cert =
            CertificateDer::from_pem_slice(pem.as_bytes()).map_err(|_| Error::InvalidResponse)?;
        let mut roots = RootCertStore::empty();
        roots.add(cert).map_err(|_| Error::InvalidResponse)?;
        quinn::ClientConfig::with_root_certificates(Arc::new(roots))
            .map_err(|_| Error::InvalidResponse)
    } else {
        quinn::ClientConfig::try_with_platform_verifier().map_err(|_| Error::Unavailable)
    }
}

async fn dial(
    config: TunnelConfig,
    token: &str,
    mut tls: quinn::ClientConfig,
) -> Result<Connection, Error> {
    let (host, port) = wire::authority(&config.endpoint).ok_or(Error::InvalidResponse)?;
    let addresses: Vec<SocketAddr> = match host {
        Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), port)],
        Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), port)],
        Host::Domain(host) => timeout(wire::TIMEOUT, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| Error::Unavailable)?
            .map_err(|_| Error::Unavailable)?
            .take(4)
            .collect(),
    };
    let mut transport = quinn::TransportConfig::default();
    transport.keep_alive_interval(Some(Duration::from_secs(15)));
    tls.transport_config(Arc::new(transport));
    let mut connection = None;
    for address in addresses {
        let bind = if address.is_ipv4() {
            "0.0.0.0:0"
        } else {
            "[::]:0"
        };
        let Ok(mut endpoint) = Endpoint::client(bind.parse().unwrap()) else {
            continue;
        };
        endpoint.set_default_client_config(tls.clone());
        let Ok(connecting) = endpoint.connect(address, &config.server_name) else {
            break;
        };
        if let Ok(Ok(connected)) = timeout(wire::TIMEOUT, connecting).await {
            connection = Some(connected);
            break;
        }
    }
    let connection = connection.ok_or(Error::Unavailable)?;
    let status = timeout(wire::TIMEOUT, async {
        let (mut send, mut recv) = connection.open_bi().await?;
        let mut frame = [wire::VERSION; 1 + wire::TOKEN_LEN];
        frame[1..].copy_from_slice(token.as_bytes());
        send.write_all(&frame).await?;
        send.finish()?;
        let mut status = [0];
        recv.read_exact(&mut status).await?;
        Ok::<_, anyhow::Error>(status[0])
    })
    .await
    .map_err(|_| Error::Unavailable)?
    .map_err(|_| Error::Unavailable)?;
    match status {
        wire::OK => Ok(connection),
        wire::REJECTED => Err(Error::Unauthorized),
        _ => Err(Error::Unavailable),
    }
}

#[cfg(test)]
#[tokio::test]
async fn quic_trusts_configured_certificate_and_checks_server_name() -> anyhow::Result<()> {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let server = Endpoint::server(
        quinn::ServerConfig::with_single_cert(vec![cert.cert.der().clone()], key)?,
        "127.0.0.1:0".parse()?,
    )?;
    let address = server.local_addr()?;
    tokio::spawn(async move {
        while let Some(incoming) = server.accept().await {
            if let Ok(connection) = incoming.await {
                connection.closed().await;
            }
        }
    });
    let mut client = Endpoint::client("127.0.0.1:0".parse()?)?;
    client.set_default_client_config(client_tls(Some(&cert.cert.pem())).unwrap());
    assert!(
        timeout(wire::TIMEOUT, client.connect(address, "wrong.invalid")?)
            .await?
            .is_err()
    );
    let connection = timeout(wire::TIMEOUT, client.connect(address, "localhost")?).await??;
    assert_eq!(connection.remote_address(), address);
    assert_eq!(
        client_tls(Some("not a PEM")).err(),
        Some(Error::InvalidResponse)
    );
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn tunnel_config_persists_per_account_and_can_be_replaced() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("connections.db");
    let mut transport = TunnelConfig {
        version: wire::VERSION,
        endpoint: "tunnel.example.com:4433".into(),
        server_name: "tunnel.example.com".into(),
        trust_pem: None,
    };
    save_config(&path, "user-1", &transport).await?;
    save_config(&path, "user-2", &transport).await?;
    transport.endpoint = "new.example.com:4433".into();
    save_config(&path, "user-1", &transport).await?;
    let db = Builder::new_local(path.to_str().unwrap())
        .build()
        .await?
        .connect()?;
    let mut rows = db
        .query("SELECT config FROM tunnel ORDER BY scope", ())
        .await?;
    let stored = |row: turso::Row| -> anyhow::Result<TunnelConfig> {
        Ok(serde_json::from_str(&row.get::<String>(0)?)?)
    };
    assert_eq!(stored(rows.next().await?.unwrap())?, transport);
    assert_eq!(
        stored(rows.next().await?.unwrap())?.endpoint,
        "tunnel.example.com:4433"
    );
    assert!(rows.next().await?.is_none());
    Ok(())
}
