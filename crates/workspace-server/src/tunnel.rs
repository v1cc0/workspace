use std::{
    collections::HashMap,
    fs, io,
    io::Read,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use quinn::{Connection, Endpoint};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{Notify, Semaphore},
    task::JoinSet,
    time,
};
use tokio_rustls::TlsAcceptor;
use url::Host;
use workspace_protocol::{self as wire, TunnelConfig};

use crate::{App, StartupResult, digest, now, valid_token};

#[derive(Deserialize)]
pub(crate) struct Settings {
    listen: SocketAddr,
    xray_listen: Option<SocketAddr>,
    endpoint: String,
    server_name: String,
    certificate: PathBuf,
    private_key: PathBuf,
    trust_certificate: Option<PathBuf>,
    pub(crate) he_router_config: Option<PathBuf>,
}

#[derive(Deserialize)]
pub(crate) struct HeEgress {
    ipv6_prefix: String,
    server: HeCredentials,
}

#[derive(Deserialize)]
struct HeCredentials {
    #[serde(rename = "auth-token")]
    auth_token: String,
}

pub(crate) struct SourcePool {
    prefix: u128,
    mask: u128,
    salt: [u8; 32],
}

impl SourcePool {
    pub(crate) fn load(path: &Path) -> StartupResult<Self> {
        let contents = fs::read_to_string(path)?;
        let config: HeEgress = toml::from_str(&contents)
            .map_err(|_| format!("Invalid HE router settings in {}", path.display()))?;
        Self::new(&config.ipv6_prefix, &config.server.auth_token)
    }

    fn new(prefix: &str, secret: &str) -> StartupResult<Self> {
        let (ip, length) = prefix
            .split_once('/')
            .ok_or("Missing HE IPv6 prefix length")?;
        let ip: Ipv6Addr = ip.parse()?;
        let length: u32 = length.parse()?;
        if !public_ip(ip.into()) || !(3..=128).contains(&length) || secret.trim().is_empty() {
            return Err(
                "HE egress requires a public IPv6 prefix and a non-empty server token".into(),
            );
        }
        let mask = u128::MAX << (128 - length);
        let salt = Sha256::new()
            .chain_update(b"workspace-he-egress-v1\0")
            .chain_update(secret.as_bytes())
            .finalize()
            .into();
        Ok(Self {
            prefix: u128::from(ip) & mask,
            mask,
            salt,
        })
    }

    fn source(&self, session_hash: &str) -> Ipv6Addr {
        let hash = Sha256::new()
            .chain_update(self.salt)
            .chain_update(session_hash)
            .finalize();
        let host = u128::from_be_bytes(hash[..16].try_into().unwrap());
        Ipv6Addr::from(self.prefix | (host & !self.mask))
    }

    fn contains(&self, ip: IpAddr) -> bool {
        matches!(ip, IpAddr::V6(ip) if u128::from(ip) & self.mask == self.prefix)
    }
}

impl Settings {
    pub(crate) async fn bind(
        self,
        dir: &Path,
    ) -> StartupResult<(Endpoint, Option<(TcpListener, TlsAcceptor)>, TunnelConfig)> {
        if self
            .xray_listen
            .is_some_and(|address| !address.ip().is_loopback())
        {
            return Err("tunnel.xray_listen must use a loopback address".into());
        }
        if wire::authority(&self.endpoint).is_none() {
            return Err("tunnel.endpoint must be a hostname or IP with a UDP port".into());
        }
        ServerName::try_from(self.server_name.as_str())
            .map_err(|_| "tunnel.server_name must match the QUIC TLS certificate")?;
        let chain = CertificateDer::pem_file_iter(dir.join(self.certificate))?
            .collect::<Result<Vec<_>, _>>()?;
        let key = PrivateKeyDer::from_pem_file(dir.join(self.private_key))?;
        let trust_pem = self
            .trust_certificate
            .map(|path| -> StartupResult<String> {
                let mut file =
                    fs::File::open(dir.join(path))?.take(wire::TUNNEL_CERT_LIMIT as u64 + 1);
                let mut pem = String::new();
                file.read_to_string(&mut pem)?;
                if pem.len() > wire::TUNNEL_CERT_LIMIT || pem.contains("PRIVATE KEY") {
                    return Err(
                        "tunnel.trust_certificate must contain only a public certificate".into(),
                    );
                }
                let cert = CertificateDer::from_pem_slice(pem.as_bytes())?;
                Ok(format!(
                    "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
                    STANDARD.encode(cert.as_ref())
                ))
            })
            .transpose()?;
        let xray = match self.xray_listen {
            Some(address) => Some((
                TcpListener::bind(address).await?,
                TlsAcceptor::from(Arc::new(tls_config(chain.clone(), key.clone_key())?)),
            )),
            None => None,
        };
        let endpoint = bind_quic(self.listen, tls_config(chain, key)?)?;
        Ok((
            endpoint,
            xray,
            TunnelConfig {
                version: wire::VERSION,
                endpoint: self.endpoint,
                server_name: self.server_name,
                trust_pem,
            },
        ))
    }
}

pub(crate) fn tls_config(
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> StartupResult<rustls::ServerConfig> {
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(chain, key)?;
    tls.max_early_data_size = 0;
    Ok(tls)
}

pub(crate) fn bind_quic(address: SocketAddr, tls: rustls::ServerConfig) -> StartupResult<Endpoint> {
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(
        quinn::crypto::rustls::QuicServerConfig::try_from(tls)?,
    ));
    let mut transport = quinn::TransportConfig::default();
    transport.max_concurrent_bidi_streams(32_u32.into());
    transport.max_concurrent_uni_streams(0_u32.into());
    transport.max_idle_timeout(Some(Duration::from_secs(60).try_into()?));
    config.transport_config(Arc::new(transport));
    Ok(Endpoint::server(config, address)?)
}

#[derive(Default)]
pub(crate) struct Active {
    quic: Mutex<HashMap<usize, (i64, String, Connection)>>,
    xray: Mutex<HashMap<SocketAddr, (i64, String, Arc<Notify>)>>,
}

impl Active {
    pub(crate) fn revoke(&self, hash: &str) {
        for (_, _, connection) in self
            .quic
            .lock()
            .unwrap()
            .values()
            .filter(|(_, token, _)| token == hash)
        {
            connection.close(1_u32.into(), b"session revoked");
        }
        for (_, _, cancel) in self
            .xray
            .lock()
            .unwrap()
            .values()
            .filter(|(_, token, _)| token == hash)
        {
            cancel.notify_one();
        }
    }

    fn add_quic(
        &self,
        user: i64,
        hash: String,
        connection: &Connection,
    ) -> Option<QuicRegistration<'_>> {
        let mut active = self.quic.lock().unwrap();
        if active.values().filter(|(id, _, _)| *id == user).count() >= 4 {
            return None;
        }
        let id = connection.stable_id();
        active.insert(id, (user, hash, connection.clone()));
        Some(QuicRegistration(self, id))
    }

    fn add_xray(&self, user: i64, hash: String, peer: SocketAddr) -> Option<XrayRegistration<'_>> {
        let mut active = self.xray.lock().unwrap();
        if active.values().filter(|(id, _, _)| *id == user).count() >= 128 {
            return None;
        }
        let cancel = Arc::new(Notify::new());
        active.insert(peer, (user, hash, cancel.clone()));
        Some(XrayRegistration {
            active: self,
            peer,
            cancel,
        })
    }
}

struct QuicRegistration<'a>(&'a Active, usize);

impl Drop for QuicRegistration<'_> {
    fn drop(&mut self) {
        self.0.quic.lock().unwrap().remove(&self.1);
    }
}

struct XrayRegistration<'a> {
    active: &'a Active,
    peer: SocketAddr,
    cancel: Arc<Notify>,
}

impl Drop for XrayRegistration<'_> {
    fn drop(&mut self) {
        self.active.xray.lock().unwrap().remove(&self.peer);
    }
}

pub(crate) async fn serve_xray(
    listener: TcpListener,
    acceptor: TlsAcceptor,
    app: Arc<App>,
    pool: Option<Arc<SourcePool>>,
) {
    let slots = Arc::new(Semaphore::new(512));
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(incoming) => incoming,
            Err(error) => {
                log::error!("Workspace Xray listener failed: {error}");
                time::sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let acceptor = acceptor.clone();
        let app = app.clone();
        let pool = pool.clone();
        tokio::spawn(async move {
            let _slot = slot;
            if let Ok(Ok(mut stream)) = time::timeout(wire::TIMEOUT, acceptor.accept(stream)).await
            {
                let _ = xray_session(&mut stream, peer, &app, pool, connect_egress).await;
            }
        });
    }
}

fn auth_hash(frame: &[u8; 1 + wire::TOKEN_LEN]) -> Option<String> {
    let token = std::str::from_utf8(&frame[1..]).ok()?;
    (frame[0] == wire::VERSION && valid_token(token)).then(|| digest(token))
}

async fn authorize<R>(
    app: &App,
    hash: &str,
    register: impl FnOnce(i64) -> Option<R>,
) -> Result<(R, i64), u8> {
    // Hold the database lock through registration so logout cannot miss the stream.
    let authorized = time::timeout(wire::TIMEOUT, async {
        let db = app.db.lock().await;
        let Some((user, expires)) = crate::session_identity(&db, hash).await? else {
            return Ok::<_, turso::Error>(Err(wire::REJECTED));
        };
        Ok(register(user)
            .map(|registration| (registration, expires))
            .ok_or(wire::UNAVAILABLE))
    })
    .await;
    match authorized {
        Ok(Ok(result)) => result,
        _ => Err(wire::UNAVAILABLE),
    }
}

pub(crate) async fn xray_session(
    stream: &mut tokio_rustls::server::TlsStream<TcpStream>,
    peer: SocketAddr,
    app: &App,
    pool: Option<Arc<SourcePool>>,
    connect: impl AsyncFnOnce(&[SocketAddr], Option<Ipv6Addr>) -> io::Result<TcpStream>,
) -> anyhow::Result<()> {
    let mut frame = [0; 1 + wire::TOKEN_LEN];
    time::timeout(wire::TIMEOUT, stream.read_exact(&mut frame)).await??;
    let hash = auth_hash(&frame);
    let authorized = if let Some(hash) = &hash {
        authorize(app, hash, |user| {
            app.active.add_xray(user, hash.clone(), peer)
        })
        .await
    } else {
        Err(wire::REJECTED)
    };
    let (registration, expires) = match authorized {
        Ok(value) => value,
        Err(code) => {
            time::timeout(wire::TIMEOUT, async {
                stream.write_u8(code).await?;
                stream.shutdown().await
            })
            .await??;
            return Ok(());
        }
    };
    let source = pool
        .as_ref()
        .zip(hash.as_ref())
        .map(|(pool, hash)| pool.source(hash));
    tokio::select! {
        biased;
        _ = registration.cancel.notified() => Ok(()),
        _ = time::sleep(Duration::from_secs(expires.saturating_sub(now()).max(0) as u64)) => Ok(()),
        result = async {
            time::timeout(wire::TIMEOUT, async {
                stream.write_u8(wire::OK).await?;
                stream.flush().await
            }).await??;
            let (recv, send) = tokio::io::split(stream);
            forward(send, recv, pool, source, connect).await
        } => result,
    }
}

pub(crate) async fn serve(endpoint: Endpoint, app: Arc<App>, pool: Option<Arc<SourcePool>>) {
    let slots = Arc::new(Semaphore::new(128));
    while let Some(incoming) = endpoint.accept().await {
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let app = app.clone();
        let pool = pool.clone();
        tokio::spawn(async move {
            let _slot = slot;
            if let Ok(Ok(connection)) = time::timeout(wire::TIMEOUT, incoming).await {
                let _ = session(&connection, &app, pool).await;
                connection.close(1_u32.into(), b"tunnel closed");
            }
        });
    }
}

async fn session(
    connection: &Connection,
    app: &App,
    pool: Option<Arc<SourcePool>>,
) -> anyhow::Result<()> {
    let (mut send, mut recv) = time::timeout(wire::TIMEOUT, connection.accept_bi()).await??;
    let mut frame = [0; 1 + wire::TOKEN_LEN];
    time::timeout(wire::TIMEOUT, recv.read_exact(&mut frame)).await??;
    let Some(hash) = auth_hash(&frame) else {
        return Ok(());
    };
    let authorized = authorize(app, &hash, |user| {
        app.active.add_quic(user, hash.clone(), connection)
    })
    .await;
    let code = authorized.as_ref().map_or_else(|code| *code, |_| wire::OK);
    time::timeout(wire::TIMEOUT, send.write_all(&[code])).await??;
    send.finish()?;
    let (_registration, expires) = match authorized {
        Ok(authorized) => authorized,
        Err(_) => {
            let _ = time::timeout(wire::TIMEOUT, send.stopped()).await;
            return Ok(());
        }
    };
    let source = pool.as_ref().map(|pool| pool.source(&hash));
    let expiry = time::sleep(Duration::from_secs(
        expires.saturating_sub(now()).max(0) as u64
    ));
    let mut check = time::interval_at(
        time::Instant::now() + Duration::from_secs(50),
        Duration::from_secs(50),
    );
    let mut streams = JoinSet::new();
    tokio::pin!(expiry);
    loop {
        tokio::select! {
            biased;
            _ = &mut expiry => break,
            _ = connection.closed() => break,
            _ = check.tick() => {
                let valid = time::timeout(wire::TIMEOUT, async {
                    let db = app.db.lock().await;
                    crate::session_identity(&db, &hash).await
                }).await;
                if !matches!(valid, Ok(Ok(Some(_)))) { break; }
            }
            Some(_) = streams.join_next(), if !streams.is_empty() => {}
            stream = connection.accept_bi(), if streams.len() < 32 => {
                let (send, recv) = stream?;
                streams.spawn(forward(send, recv, pool.clone(), source, connect_egress));
            }
        }
    }
    Ok(())
}

async fn forward(
    mut send: impl AsyncWrite + Unpin,
    mut recv: impl AsyncRead + Unpin,
    pool: Option<Arc<SourcePool>>,
    source: Option<Ipv6Addr>,
    connect: impl AsyncFnOnce(&[SocketAddr], Option<Ipv6Addr>) -> io::Result<TcpStream>,
) -> anyhow::Result<()> {
    let upstream = time::timeout(wire::TIMEOUT, async {
        let mut length = [0; 2];
        // A TLS health check disconnects without sending any target bytes.
        match recv.read(&mut length[..1]).await {
            Ok(0) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            result => {
                result?;
            }
        }
        recv.read_exact(&mut length[1..]).await?;
        let length = usize::from(u16::from_be_bytes(length));
        anyhow::ensure!(
            (1..=wire::TARGET_LIMIT).contains(&length),
            "invalid target size"
        );
        let mut target = vec![0; length];
        recv.read_exact(&mut target).await?;
        let (host, port) = wire::authority(std::str::from_utf8(&target)?)
            .ok_or_else(|| anyhow::anyhow!("invalid target"))?;
        anyhow::ensure!(matches!(port, 80 | 443), "port denied");
        let addresses = match host {
            Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), port)],
            Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), port)],
            Host::Domain(host) => tokio::net::lookup_host((host, port))
                .await?
                .take(33)
                .collect(),
        };
        anyhow::ensure!(addresses.len() <= 32, "too many DNS results");
        anyhow::ensure!(allowed(&addresses), "address denied");
        anyhow::ensure!(
            pool.as_ref()
                .is_none_or(|pool| addresses.iter().all(|address| !pool.contains(address.ip()))),
            "address in local HE prefix"
        );
        connect(&addresses, source)
            .await
            .map(Some)
            .map_err(|error| anyhow::anyhow!("egress connection failed: {:?}", error.kind()))
    })
    .await;
    let socket = match upstream {
        Ok(Ok(Some(socket))) => socket,
        Ok(Ok(None)) => return Ok(()),
        rejected => {
            if let Ok(Err(error)) = rejected {
                log::warn!("Remote browser egress failed: {error}");
            }
            time::timeout(wire::TIMEOUT, async {
                send.write_u8(wire::REJECTED).await?;
                send.shutdown().await
            })
            .await??;
            return Ok(());
        }
    };
    time::timeout(wire::TIMEOUT, async {
        send.write_u8(wire::OK).await?;
        send.flush().await
    })
    .await??;
    let (mut read, mut write) = socket.into_split();
    // shortcut: a stream has a 30-minute lifetime, use activity-based limits when long-lived streams are needed.
    time::timeout(Duration::from_secs(1800), async {
        tokio::try_join!(
            async {
                tokio::io::copy(&mut recv, &mut write).await?;
                write.shutdown().await
            },
            async {
                tokio::io::copy(&mut read, &mut send).await?;
                send.shutdown().await
            }
        )
    })
    .await??;
    Ok(())
}

async fn connect_egress(
    addresses: &[SocketAddr],
    source: Option<Ipv6Addr>,
) -> io::Result<TcpStream> {
    let Some(source) = source else {
        return TcpStream::connect(addresses).await;
    };
    let v6 = async {
        let mut error = io::Error::new(io::ErrorKind::AddrNotAvailable, "no IPv6 destination");
        for &address in addresses.iter().filter(|address| address.is_ipv6()) {
            let socket = TcpSocket::new_v6()?;
            socket.bind(SocketAddr::new(source.into(), 0))?;
            match socket.connect(address).await {
                Ok(stream) => return Ok(stream),
                Err(err) => error = err,
            }
        }
        Err(error)
    };
    let v4 = addresses
        .iter()
        .copied()
        .filter(SocketAddr::is_ipv4)
        .collect::<Vec<_>>();
    if v4.is_empty() {
        return v6.await;
    }
    // Give HE IPv6 a head start while keeping a broken IPv6 route from blocking IPv4.
    if let Ok(Ok(stream)) = time::timeout(Duration::from_secs(2), v6).await {
        return Ok(stream);
    }
    TcpStream::connect(v4.as_slice()).await
}

#[cfg(test)]
#[tokio::test]
async fn he_egress_prefers_ipv6_and_keeps_ipv4_fallback() -> anyhow::Result<()> {
    use tokio::net::TcpListener;
    let pool = SourcePool::new("2001:470:abcd::/48", "test-secret").unwrap();
    let source = pool.source("session-a");
    assert!(pool.contains(source.into()));
    assert_eq!(source, pool.source("session-a"));
    assert_ne!(source, pool.source("session-b"));

    let v6 = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).await?;
    let v4 = TcpListener::bind("127.0.0.1:0").await?;
    let addresses = [v4.local_addr()?, v6.local_addr()?];
    let stream = connect_egress(&addresses, Some(Ipv6Addr::LOCALHOST)).await?;
    assert_eq!(stream.local_addr()?.ip(), IpAddr::V6(Ipv6Addr::LOCALHOST));
    let stream = connect_egress(&addresses[..1], Some(Ipv6Addr::LOCALHOST)).await?;
    assert!(stream.local_addr()?.is_ipv4());
    Ok(())
}

fn allowed(addresses: &[SocketAddr]) -> bool {
    !addresses.is_empty() && addresses.iter().all(|address| public_ip(address.ip()))
}

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => !matches!(
            ip.octets(),
            [0 | 10 | 127 | 224..=255, ..]
                | [100, 64..=127, ..]
                | [169, 254, ..]
                | [172, 16..=31, ..]
                | [192, 0, 0 | 2, _]
                | [192, 88, 99, _]
                | [192, 168, ..]
                | [198, 18 | 19, ..]
                | [198, 51, 100, _]
                | [203, 0, 113, _]
        ),
        IpAddr::V6(ip) => {
            matches!(ip.segments()[0], 0x2000..=0x3fff)
                && !matches!(
                    ip.segments(),
                    [0x2001, 0..=0x01ff | 0x0db8, ..] | [0x2002, ..] | [0x3fff, 0..=0x0fff, ..]
                )
        }
    }
}

#[cfg(test)]
#[test]
fn egress_requires_all_dns_results_to_be_public() {
    let public = "8.8.8.8:443".parse().unwrap();
    assert!(allowed(&[public, "[2606:4700::1111]:443".parse().unwrap()]));
    assert!(allowed(&["93.184.216.34:80".parse().unwrap()]));
    assert!(!allowed(&[]));
    for restricted in [
        "127.0.0.1:80",
        "10.0.0.4:80",
        "100.64.0.4:80",
        "169.254.169.254:80",
        "[::ffff:8.8.8.8]:80",
        "[::1]:80",
        "[fc00::1]:80",
        "[fe80::1]:80",
        "[2001:db8::1]:80",
    ] {
        assert!(
            !allowed(&[public, restricted.parse().unwrap()]),
            "{restricted}"
        );
    }
}
