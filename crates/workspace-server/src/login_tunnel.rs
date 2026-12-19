use std::{
    io::{self, Cursor},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    routing::post,
};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    time::{self, Instant},
};
use workspace_protocol::{
    self as wire,
    login::{self, Ingress, Offer},
};

use crate::{
    ApiError, ApiResult, FLOW_TTL, StartupResult, digest, random_token, tunnel::public_ip,
    valid_token,
};

const ACTIVE_FLOWS: usize = 64;
const FLOW_ISSUE_INTERVAL: Duration = Duration::from_secs(2);
const FLOW_BURST: usize = 12;
const CONNECTIONS: usize = 128;
const FLOW_CONNECTIONS: usize = 12;
const FLOW_DIALS: usize = 96;
const FLOW_CARRIER_ATTEMPTS: usize = 8;
const FLOW_BYTES: usize = 24 * 1024 * 1024;
const CLIENT_HELLO_LIMIT: usize = 16 * 1024;
const DNS_LIMIT: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    ingress: Ingress,
    auth_listen: SocketAddr,
}

impl Settings {
    pub(crate) async fn start(
        self,
        origin: &Url,
        gateway: &Url,
    ) -> StartupResult<Arc<LoginTunnel>> {
        if !self.ingress.valid()
            || !public_ip(self.ingress.address.into())
            || self.auth_listen.ip() != IpAddr::from([127, 0, 0, 1])
            || self.auth_listen.port() == 0
        {
            return Err("login_tunnel requires public IPv6 Hysteria ingress and a private loopback auth hook".into());
        }
        let auth = TcpListener::bind(self.auth_listen).await?;
        let exit = TcpListener::bind((Ipv4Addr::LOCALHOST, self.ingress.gateway_port)).await?;
        let tunnel = LoginTunnel::new(self.ingress, origin, gateway)?;
        let routes = Router::new()
            .route("/auth", post(hysteria_auth))
            .layer(DefaultBodyLimit::max(1024))
            .with_state(tunnel.clone());
        tokio::spawn(async move {
            if axum::serve(auth, routes).await.is_err() {
                log::error!("GitHub login Hysteria auth listener stopped");
            }
        });
        tokio::spawn(tunnel.clone().serve(exit));
        Ok(tunnel)
    }
}

pub(crate) struct LoginTunnel {
    ingress: Ingress,
    origin: String,
    gateway: String,
    dns: Client,
    tickets: Mutex<Tickets>,
}

struct Tickets {
    grants: Vec<Arc<Grant>>,
    issue_at: Instant,
}

struct Grant {
    flow: String,
    carrier_hash: String,
    exit_hash: String,
    expires: Instant,
    revoked: watch::Sender<bool>,
    carrier_attempts: AtomicUsize,
    dials: AtomicUsize,
    bytes: AtomicUsize,
    connections: Semaphore,
}

impl Grant {
    fn live(&self) -> bool {
        !*self.revoked.borrow() && Instant::now() < self.expires
    }
}

impl LoginTunnel {
    pub(crate) fn new(ingress: Ingress, origin: &Url, gateway: &Url) -> StartupResult<Arc<Self>> {
        let origin = login::https_host(origin)
            .ok_or("login_tunnel requires an HTTPS public hostname on port 443")?;
        let gateway = login::https_host(gateway)
            .ok_or("login_tunnel requires an HTTPS OAuth gateway hostname on port 443")?;
        let dns = Client::builder()
            .no_proxy()
            .resolve("dns.google", SocketAddr::from(([8, 8, 8, 8], 443)))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .http1_only()
            .timeout(wire::TIMEOUT)
            .build()?;
        Ok(Arc::new(Self {
            ingress,
            origin: origin.into(),
            gateway: gateway.into(),
            dns,
            tickets: Mutex::new(Tickets {
                grants: Vec::new(),
                issue_at: Instant::now(),
            }),
        }))
    }

    pub(crate) fn issue(&self, flow: &str) -> ApiResult<Offer> {
        let mut tickets = self.tickets.lock().map_err(|_| {
            ApiError(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "login_tunnel_unavailable",
            )
        })?;
        tickets.grants.retain(|grant| grant.live());
        let now = Instant::now();
        let issue_at = tickets.issue_at.max(now) + FLOW_ISSUE_INTERVAL;
        if tickets.grants.len() >= ACTIVE_FLOWS
            || issue_at > now + FLOW_ISSUE_INTERVAL * FLOW_BURST as u32
        {
            return Err(ApiError(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "too_many_login_tunnels",
            ));
        }
        let carrier_ticket = random_token()?;
        let exit_ticket = random_token()?;
        tickets.issue_at = issue_at;
        tickets.grants.push(Arc::new(Grant {
            flow: flow.into(),
            carrier_hash: digest(&carrier_ticket),
            exit_hash: digest(&exit_ticket),
            expires: now + Duration::from_secs(FLOW_TTL as u64),
            revoked: watch::channel(false).0,
            carrier_attempts: AtomicUsize::new(FLOW_CARRIER_ATTEMPTS),
            dials: AtomicUsize::new(FLOW_DIALS),
            bytes: AtomicUsize::new(FLOW_BYTES),
            connections: Semaphore::new(FLOW_CONNECTIONS),
        }));
        Ok(Offer {
            ingress: self.ingress.clone(),
            carrier_ticket,
            exit_ticket,
        })
    }

    pub(crate) fn revoke(&self, flow: &str) {
        let Ok(mut tickets) = self.tickets.lock() else {
            log::error!("GitHub login ticket store unavailable");
            return;
        };
        tickets.grants.retain(|grant| {
            if grant.flow == flow {
                grant.revoked.send_replace(true);
                false
            } else {
                grant.live()
            }
        });
    }

    fn authorize(&self, token: &str, carrier: bool) -> Option<Arc<Grant>> {
        if !valid_token(token) {
            return None;
        }
        let hash = digest(token);
        self.tickets
            .lock()
            .ok()?
            .grants
            .iter()
            .find(|grant| {
                grant.live()
                    && hash
                        == if carrier {
                            &grant.carrier_hash
                        } else {
                            &grant.exit_hash
                        }
                        .as_str()
            })
            .cloned()
    }

    async fn serve(self: Arc<Self>, listener: TcpListener) {
        let slots = Arc::new(Semaphore::new(CONNECTIONS));
        while let Ok((socket, _)) = listener.accept().await {
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            let tunnel = self.clone();
            tokio::spawn(async move {
                let _slot = slot;
                let _ = tunnel.handle(socket).await;
            });
        }
        log::error!("GitHub login exit listener stopped");
    }

    async fn handle(&self, mut socket: TcpStream) -> anyhow::Result<()> {
        let mut token = [0; wire::TOKEN_LEN];
        time::timeout(wire::TIMEOUT, socket.read_exact(&mut token)).await??;
        let grant = self
            .authorize(std::str::from_utf8(&token)?, false)
            .filter(|grant| grant.carrier_attempts.load(Ordering::Relaxed) < FLOW_CARRIER_ATTEMPTS)
            .ok_or_else(|| anyhow::anyhow!("login ticket denied"))?;
        let _slot = grant.connections.try_acquire()?;
        anyhow::ensure!(take(&grant.dials, 1), "login connection limit");
        let mut revoked = grant.revoked.subscribe();
        tokio::select! {
            biased;
            _ = revoked.wait_for(|value| *value) => Ok(()),
            _ = time::sleep_until(grant.expires) => Ok(()),
            result = self.forward(socket, &grant.bytes) => result,
        }
    }

    async fn forward(&self, mut socket: TcpStream, budget: &AtomicUsize) -> anyhow::Result<()> {
        let upstream = time::timeout(wire::TIMEOUT, async {
            socket.write_u8(wire::OK).await?;
            match socket.read_u8().await? {
                login::PROBE => {
                    socket.write_u8(wire::OK).await?;
                    return Ok::<_, anyhow::Error>(None);
                }
                login::CONNECT => (),
                _ => anyhow::bail!("unsupported login frame"),
            }
            let size = usize::from(socket.read_u8().await?);
            anyhow::ensure!((1..=253).contains(&size), "invalid login hostname size");
            let mut host = vec![0; size];
            socket.read_exact(&mut host).await?;
            let host = std::str::from_utf8(&host)?;
            anyhow::ensure!(
                login::allowed_host(host, &self.origin, &self.gateway),
                "login host denied"
            );
            anyhow::ensure!(
                budget.load(Ordering::Relaxed) > 0,
                "login byte budget exhausted"
            );
            socket.write_u8(wire::OK).await?;
            let hello = client_hello(&mut socket, host).await?;
            anyhow::ensure!(take(budget, hello.len()), "login byte budget exhausted");
            let addresses = self.resolve(host).await?;
            let mut upstream = TcpStream::connect(addresses.as_slice()).await?;
            upstream.write_all(&hello).await?;
            Ok(Some(upstream))
        })
        .await??;
        if let Some(upstream) = upstream {
            let (cr, cw) = socket.into_split();
            let (ur, uw) = upstream.into_split();
            tokio::try_join!(copy_limited(cr, uw, budget), copy_limited(ur, cw, budget))?;
        }
        Ok(())
    }

    async fn resolve(&self, host: &str) -> anyhow::Result<Vec<SocketAddr>> {
        let (mut v4, v6) =
            tokio::try_join!(self.lookup(host, "A", 1), self.lookup(host, "AAAA", 28))?;
        v4.extend(v6);
        anyhow::ensure!(
            !v4.is_empty() && v4.len() <= 32,
            "login DNS answers unavailable"
        );
        Ok(v4.into_iter().map(|ip| SocketAddr::new(ip, 443)).collect())
    }

    async fn lookup(&self, host: &str, kind: &str, rr: u8) -> anyhow::Result<Vec<IpAddr>> {
        let mut url = Url::parse("https://dns.google/resolve")?;
        url.query_pairs_mut()
            .append_pair("name", host)
            .append_pair("type", kind);
        let mut response = self.dns.get(url).send().await?.error_for_status()?;
        anyhow::ensure!(
            response.status().is_success(),
            "unexpected login DNS HTTP status"
        );
        let mut body = Vec::new();
        while let Some(bytes) = response.chunk().await? {
            anyhow::ensure!(
                bytes.len() <= DNS_LIMIT - body.len(),
                "login DNS response too large"
            );
            body.extend_from_slice(&bytes);
        }
        dns_answers(&body, host, rr)
    }
}

#[derive(Deserialize)]
struct CarrierAuth {
    auth: String,
}

async fn hysteria_auth(
    State(tunnel): State<Arc<LoginTunnel>>,
    Json(auth): Json<CarrierAuth>,
) -> Json<Value> {
    let grant = tunnel
        .authorize(&auth.auth, true)
        .filter(|grant| take(&grant.carrier_attempts, 1));
    // Hysteria logs the returned ID, so never return an authentication value.
    Json(match grant {
        Some(_) => json!({"ok": true, "id": "workspace-github-login"}),
        None => json!({"ok": false}),
    })
}

fn take(budget: &AtomicUsize, count: usize) -> bool {
    budget
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
            left.checked_sub(count)
        })
        .is_ok()
}

async fn client_hello(
    socket: &mut (impl AsyncRead + Unpin),
    host: &str,
) -> anyhow::Result<Vec<u8>> {
    let mut acceptor = rustls::server::Acceptor::default();
    let mut saved = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = socket.read(&mut buf).await?;
        anyhow::ensure!(
            n != 0 && n <= CLIENT_HELLO_LIMIT - saved.len(),
            "invalid login TLS hello size"
        );
        saved.extend_from_slice(&buf[..n]);
        let mut input = Cursor::new(&buf[..n]);
        while input.position() < n as u64 {
            anyhow::ensure!(
                acceptor.read_tls(&mut input)? != 0,
                "empty login TLS record"
            );
            if let Some(hello) = acceptor
                .accept()
                .map_err(|_| anyhow::anyhow!("login requires a TLS ClientHello"))?
            {
                anyhow::ensure!(
                    hello.client_hello().server_name() == Some(host),
                    "login TLS hostname denied"
                );
                return Ok(saved);
            }
        }
    }
}

async fn copy_limited(
    mut reader: impl AsyncRead + Unpin,
    mut writer: impl AsyncWrite + Unpin,
    budget: &AtomicUsize,
) -> io::Result<()> {
    let mut buf = [0; 8192];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            return writer.shutdown().await;
        }
        if !take(budget, n) {
            return Err(io::Error::other("login byte budget exhausted"));
        }
        writer.write_all(&buf[..n]).await?;
    }
}

fn dns_answers(body: &[u8], host: &str, rr: u8) -> anyhow::Result<Vec<IpAddr>> {
    #[derive(Deserialize)]
    struct Record {
        #[serde(rename = "type")]
        kind: u8,
        data: Option<String>,
        name: String,
    }
    #[derive(Deserialize)]
    struct Answer {
        #[serde(rename = "Status")]
        status: u8,
        #[serde(rename = "TC")]
        truncated: bool,
        #[serde(rename = "Question")]
        question: Vec<Record>,
        #[serde(rename = "Answer", default)]
        answers: Vec<Record>,
    }
    let answer: Answer = serde_json::from_slice(body)?;
    anyhow::ensure!(
        answer.status == 0 && !answer.truncated,
        "login DNS resolution failed"
    );
    let [question] = answer.question.as_slice() else {
        anyhow::bail!("unexpected DNS question")
    };
    anyhow::ensure!(
        question.name.strip_suffix('.') == Some(host) && question.kind == rr,
        "mismatched DNS question"
    );
    answer
        .answers
        .iter()
        .filter(|record| matches!(record.kind, 1 | 28))
        .map(|record| {
            let ip: IpAddr = record.data.as_deref().unwrap_or_default().parse()?;
            anyhow::ensure!(
                record.kind == rr && ip.is_ipv4() == (rr == 1) && public_ip(ip),
                "login DNS address denied"
            );
            Ok(ip)
        })
        .collect()
}

#[cfg(test)]
mod tests;
