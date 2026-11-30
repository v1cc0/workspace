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
use url::Host;
use workspace_protocol::{self as wire, TunnelConfig};

use crate::{
    proxy::{LocalProxy, TunnelState},
    session::{self, Api, Error},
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

pub(crate) async fn connect(api: Api, token: String) -> Result<Connection, Error> {
    local().map_err(|_| Error::Unavailable)?;
    let config = api.tunnel(&token).await?;
    let certificate = crate::config::tunnel_certificate()?;
    let tls = client_tls(certificate.as_deref())?;
    dial(config, &token, tls).await
}

fn client_tls(certificate: Option<&Path>) -> Result<quinn::ClientConfig, Error> {
    if let Some(path) = certificate {
        let cert = CertificateDer::from_pem_file(path).map_err(|_| Error::Configuration)?;
        let mut roots = RootCertStore::empty();
        roots.add(cert).map_err(|_| Error::Configuration)?;
        quinn::ClientConfig::with_root_certificates(Arc::new(roots))
            .map_err(|_| Error::Configuration)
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
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("localhost.pem");
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()])?;
    std::fs::write(&path, cert.cert.pem())?;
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
    client.set_default_client_config(client_tls(Some(&path)).unwrap());
    assert!(
        timeout(wire::TIMEOUT, client.connect(address, "wrong.invalid")?)
            .await?
            .is_err()
    );
    let connection = timeout(wire::TIMEOUT, client.connect(address, "localhost")?).await??;
    assert_eq!(connection.remote_address(), address);
    assert_eq!(
        client_tls(Some(&temp.path().join("missing.pem"))).err(),
        Some(Error::Configuration)
    );
    Ok(())
}
