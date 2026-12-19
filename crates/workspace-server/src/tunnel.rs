use std::{
    collections::HashMap,
    fs, io,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::{Notify, Semaphore},
    time,
};
use tokio_rustls::TlsAcceptor;
use url::Host;
use workspace_protocol::{self as wire, TunnelConfig};

use crate::{App, StartupResult, digest, now, valid_token};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    listen: SocketAddr,
    endpoint: String,
    server_name: String,
    certificate: PathBuf,
    private_key: PathBuf,
    trust_certificate: Option<PathBuf>,
    pub(crate) he_router_config: Option<PathBuf>,
    #[serde(default)]
    accounts: HashMap<String, wire::CloudProfile>,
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
        let mut host = [0; 16];
        host.copy_from_slice(&hash[..16]);
        Ipv6Addr::from(self.prefix | (u128::from_be_bytes(host) & !self.mask))
    }

    fn contains(&self, ip: IpAddr) -> bool {
        matches!(ip, IpAddr::V6(ip) if u128::from(ip) & self.mask == self.prefix)
    }
}

impl Settings {
    pub(crate) fn take_accounts(&mut self) -> StartupResult<HashMap<i64, wire::CloudProfile>> {
        let mut grants = HashMap::<i64, wire::CloudProfile>::new();
        for (id, profile) in self.accounts.drain() {
            let id = id
                .parse::<i64>()
                .ok()
                .filter(|id| *id > 0)
                .ok_or("tunnel account keys must be positive GitHub user IDs")?;
            if !profile.valid() || !public_ip(profile.hysteria_address.into()) {
                return Err("invalid tunnel account profile".into());
            }
            if grants.contains_key(&id)
                || grants.values().any(|other| {
                    other.hysteria_auth == profile.hysteria_auth
                        || other.vless_id.eq_ignore_ascii_case(&profile.vless_id)
                })
            {
                return Err("tunnel accounts require unique IDs and credentials".into());
            }
            grants.insert(id, profile);
        }
        Ok(grants)
    }

    pub(crate) async fn bind(
        self,
        dir: &Path,
    ) -> StartupResult<(TcpListener, TlsAcceptor, TunnelConfig)> {
        if self.listen.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) || self.listen.port() == 0 {
            return Err("tunnel.listen must use 127.0.0.1 with a nonzero TCP port".into());
        }
        if !dns_hostname(&self.endpoint) {
            return Err("tunnel.endpoint must be a DNS hostname without a port".into());
        }
        ServerName::try_from(self.server_name.as_str())
            .map_err(|_| "tunnel.server_name must be a valid gateway TLS server name")?;
        let listener = TcpListener::bind(self.listen).await?;
        let gateway_port = listener.local_addr()?.port();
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
        Ok((
            listener,
            TlsAcceptor::from(Arc::new(tls_config(chain, key)?)),
            TunnelConfig {
                version: wire::VERSION,
                endpoint: self.endpoint,
                server_name: self.server_name,
                trust_pem,
                gateway_port,
            },
        ))
    }
}

fn dns_hostname(host: &str) -> bool {
    host.len() <= 253
        && host.split('.').all(|label| {
            let bytes = label.as_bytes();
            bytes.len() <= 63
                && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
                && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
                && bytes
                    .iter()
                    .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        })
        && matches!(Host::parse(host), Ok(Host::Domain(_)))
}

fn tls_config(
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

#[derive(Default)]
pub(crate) struct Active {
    streams: Mutex<HashMap<SocketAddr, ActiveStream>>,
}

struct ActiveStream {
    user: i64,
    hash: String,
    cancel: Arc<Notify>,
}

impl Active {
    pub(crate) fn revoke(&self, hash: &str) {
        for stream in self
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|stream| stream.hash == hash)
        {
            stream.cancel.notify_one();
        }
    }

    fn add(&self, user: i64, hash: String, peer: SocketAddr) -> Option<Registration<'_>> {
        let mut active = self.streams.lock().ok()?;
        if active.contains_key(&peer)
            || active.values().filter(|stream| stream.user == user).count() >= 128
        {
            return None;
        }
        let cancel = Arc::new(Notify::new());
        active.insert(
            peer,
            ActiveStream {
                user,
                hash,
                cancel: cancel.clone(),
            },
        );
        Some(Registration {
            active: self,
            peer,
            cancel,
        })
    }
}

struct Registration<'a> {
    active: &'a Active,
    peer: SocketAddr,
    cancel: Arc<Notify>,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        // Cleanup must still work after a panic; keep admission closed.
        self.active
            .streams
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.peer);
    }
}

#[cfg(test)]
#[tokio::test]
async fn poisoned_registry_denies_new_streams_and_still_revokes_existing_ones() {
    let active = Active::default();
    let existing = SocketAddr::from((Ipv4Addr::LOCALHOST, 1));
    let other = SocketAddr::from((Ipv4Addr::LOCALHOST, 2));
    let registration = active.add(42, "test-session".into(), existing).unwrap();
    assert!(
        std::panic::catch_unwind(|| {
            let _guard = active.streams.lock().unwrap();
            panic!("interrupt a registry update");
        })
        .is_err()
    );
    assert!(active.add(42, "test-session".into(), other).is_none());
    active.revoke("test-session");
    assert!(
        time::timeout(Duration::from_secs(1), registration.cancel.notified())
            .await
            .is_ok()
    );
    drop(registration);
    assert!(
        active
            .streams
            .lock()
            .is_err_and(|error| error.into_inner().is_empty())
    );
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

async fn authorize<'a>(
    app: &'a App,
    hash: &str,
    peer: SocketAddr,
) -> Result<(Registration<'a>, i64), u8> {
    // Hold the database lock through registration so logout cannot miss the stream.
    let authorized = time::timeout(wire::TIMEOUT, async {
        let db = app.db.lock().await;
        let Some((user, expires)) = crate::session_identity(&db, hash).await? else {
            return Ok::<_, turso::Error>(Err(wire::REJECTED));
        };
        if !app.tunnel_accounts.contains_key(&user) {
            return Ok(Err(wire::REJECTED));
        }
        Ok(app
            .active
            .add(user, hash.into(), peer)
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
        authorize(app, hash, peer).await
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
            forward(stream, pool, source, connect).await
        } => result,
    }
}

async fn forward(
    stream: &mut tokio_rustls::server::TlsStream<TcpStream>,
    pool: Option<Arc<SourcePool>>,
    source: Option<Ipv6Addr>,
    connect: impl AsyncFnOnce(&[SocketAddr], Option<Ipv6Addr>) -> io::Result<TcpStream>,
) -> anyhow::Result<()> {
    let upstream = time::timeout(wire::TIMEOUT, async {
        let mut length = [0; 2];
        // A TLS health check disconnects without sending any target bytes.
        match stream.read(&mut length[..1]).await {
            Ok(0) => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            result => {
                result?;
            }
        }
        stream.read_exact(&mut length[1..]).await?;
        let length = usize::from(u16::from_be_bytes(length));
        anyhow::ensure!(
            (1..=wire::TARGET_LIMIT).contains(&length),
            "invalid target size"
        );
        let mut target = vec![0; length];
        stream.read_exact(&mut target).await?;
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
    let mut socket = match upstream {
        Ok(Ok(Some(socket))) => socket,
        Ok(Ok(None)) => return Ok(()),
        rejected => {
            if let Ok(Err(error)) = rejected {
                log::warn!("Remote browser egress failed: {error}");
            }
            time::timeout(wire::TIMEOUT, async {
                stream.write_u8(wire::REJECTED).await?;
                stream.shutdown().await
            })
            .await??;
            return Ok(());
        }
    };
    time::timeout(wire::TIMEOUT, async {
        stream.write_u8(wire::OK).await?;
        stream.flush().await
    })
    .await??;
    // shortcut: a stream has a 30-minute lifetime, use activity-based limits when long-lived streams are needed.
    time::timeout(
        Duration::from_secs(1800),
        tokio::io::copy_bidirectional(stream, &mut socket),
    )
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

pub(crate) fn public_ip(ip: IpAddr) -> bool {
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
