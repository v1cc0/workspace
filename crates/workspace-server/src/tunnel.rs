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
use quinn::{Connection, Endpoint, RecvStream, SendStream};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpSocket, TcpStream},
    sync::Semaphore,
    task::JoinSet,
    time,
};
use url::Host;
use workspace_protocol::{self as wire, TunnelConfig};

use crate::{App, StartupResult, digest, now, valid_token};

#[derive(Deserialize)]
pub(crate) struct Settings {
    listen: SocketAddr,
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
    pub(crate) fn bind(self, dir: &Path) -> StartupResult<(Endpoint, TunnelConfig)> {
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
        let endpoint = bind(self.listen, chain, key)?;
        Ok((
            endpoint,
            TunnelConfig {
                version: wire::VERSION,
                endpoint: self.endpoint,
                server_name: self.server_name,
                trust_pem,
            },
        ))
    }
}

pub(crate) fn bind(
    address: SocketAddr,
    chain: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> StartupResult<Endpoint> {
    let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_protocol_versions(&[&rustls::version::TLS13])?
    .with_no_client_auth()
    .with_single_cert(chain, key)?;
    tls.max_early_data_size = 0;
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
pub(crate) struct Active(Mutex<HashMap<usize, (i64, String, Connection)>>);

impl Active {
    pub(crate) fn revoke(&self, hash: &str) {
        for (_, _, connection) in self
            .0
            .lock()
            .unwrap()
            .values()
            .filter(|(_, token, _)| token == hash)
        {
            connection.close(1_u32.into(), b"session revoked");
        }
    }

    fn add(&self, user: i64, hash: String, connection: &Connection) -> Option<Registration<'_>> {
        let mut active = self.0.lock().unwrap();
        if active.values().filter(|(id, _, _)| *id == user).count() >= 4 {
            return None;
        }
        let id = connection.stable_id();
        active.insert(id, (user, hash, connection.clone()));
        Some(Registration(self, id))
    }
}

struct Registration<'a>(&'a Active, usize);

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().remove(&self.1);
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
    if frame[0] != wire::VERSION {
        return Ok(());
    }
    let Ok(token) = std::str::from_utf8(&frame[1..]) else {
        return Ok(());
    };
    if !valid_token(token) {
        return Ok(());
    }
    let hash = digest(token);
    // Serialize registration with logout so no connection can slip past revocation.
    let authorized = time::timeout(wire::TIMEOUT, async {
        let db = app.db.lock().await;
        let Some((user, expires)) = crate::session_identity(&db, &hash).await? else {
            return Ok::<_, turso::Error>(Err(wire::REJECTED));
        };
        Ok(app
            .active
            .add(user, hash.clone(), connection)
            .map(|registration| (registration, expires))
            .ok_or(wire::UNAVAILABLE))
    })
    .await;
    let authorized = match authorized {
        Ok(Ok(Ok(authorized))) => Ok(authorized),
        Ok(Ok(Err(code))) => Err(code),
        _ => Err(wire::UNAVAILABLE),
    };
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
                streams.spawn(forward(send, recv, pool.clone(), source));
            }
        }
    }
    Ok(())
}

async fn forward(
    mut send: SendStream,
    mut recv: RecvStream,
    pool: Option<Arc<SourcePool>>,
    source: Option<Ipv6Addr>,
) -> anyhow::Result<()> {
    let upstream = time::timeout(wire::TIMEOUT, async {
        let mut length = [0; 2];
        recv.read_exact(&mut length).await?;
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
        connect_egress(&addresses, source)
            .await
            .map_err(|error| anyhow::anyhow!("egress connection failed: {:?}", error.kind()))
    })
    .await;
    let socket = match upstream {
        Ok(Ok(socket)) => socket,
        Ok(Err(error)) => {
            log::warn!("Remote browser egress failed: {error}");
            send.write_all(&[wire::REJECTED]).await?;
            send.finish()?;
            return Ok(());
        }
        Err(_) => {
            send.write_all(&[wire::REJECTED]).await?;
            send.finish()?;
            return Ok(());
        }
    };
    send.write_all(&[wire::OK]).await?;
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
                send.finish().map_err(io::Error::other)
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
