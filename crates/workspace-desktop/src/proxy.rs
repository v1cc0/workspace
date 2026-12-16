use std::sync::{Arc, Mutex, MutexGuard};

use crate::tunnel::Connection;
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
    sync::Semaphore,
    time::timeout,
};
use url::Url;
use workspace_protocol as wire;

const MAX_INITIAL_REQUEST_BYTES: usize = 32 * 1024;
const REALM: &str = "Workspace browser";
pub const USER: &str = "workspace";

#[derive(Clone, Default)]
pub struct TunnelState(Arc<Mutex<Tunnel>>);

#[derive(Default)]
struct Tunnel {
    generation: u64,
    session: u64,
    connection: Option<Connection>,
}

impl TunnelState {
    fn lock(&self) -> MutexGuard<'_, Tunnel> {
        self.0.lock().unwrap_or_else(|error| {
            let mut state = error.into_inner();
            if let Some(connection) = state.connection.take() {
                connection.close();
            }
            state.generation = state.generation.wrapping_add(1);
            state.session = state.session.wrapping_add(1);
            self.0.clear_poison();
            log::warn!("Reset tunnel state after its lock was poisoned");
            state
        })
    }

    pub fn set(&self, conn: Option<Connection>) {
        let mut state = self.lock();
        state.generation += 1;
        // A dropped transport can be redialed. Explicit removal or live replacement revokes the page.
        if state
            .connection
            .as_ref()
            .is_some_and(|c| conn.is_none() || !c.interrupted())
        {
            state.session += 1;
        }
        if let Some(previous) = std::mem::replace(&mut state.connection, conn) {
            previous.close();
        }
    }

    pub fn snapshot(&self) -> (u64, Option<Connection>) {
        let state = self.lock();
        (state.generation, state.connection.clone())
    }

    #[cfg(any(target_os = "linux", windows))]
    pub(crate) fn browser_snapshot(&self) -> (u64, Option<Connection>) {
        let mut state = self.lock();
        if state.connection.as_ref().is_some_and(Connection::revoked) {
            state.connection = None;
            state.session += 1;
        }
        (
            state.session,
            state.connection.clone().filter(Connection::available),
        )
    }
}

pub fn session_password(secret: &str, generation: u64) -> String {
    let mut hash = Sha256::new();
    hash.update(secret);
    hash.update(generation.to_be_bytes());
    STANDARD.encode(hash.finalize())
}

fn authorization(secret: &str, generation: u64) -> String {
    let password = session_password(secret, generation);
    format!("Basic {}", STANDARD.encode(format!("{USER}:{password}")))
}

pub struct LocalProxy {
    tunnel: TunnelState,
    secret: String,
}

impl LocalProxy {
    pub fn new(tunnel: TunnelState, secret: &str) -> Self {
        Self {
            tunnel,
            secret: secret.to_owned(),
        }
    }

    pub async fn serve(self, listener: TcpListener) -> std::io::Result<()> {
        let slots = Arc::new(Semaphore::new(128));
        loop {
            let (socket, _) = listener.accept().await?;
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            // A request and its credentials belong to the same tunnel snapshot.
            let (generation, connection) = self.tunnel.snapshot();
            let authorization = authorization(&self.secret, generation);
            tokio::spawn(async move {
                let _slot = slot;
                let _ = handle_proxy_conn(socket, connection, &authorization).await;
            });
        }
    }
}

struct ParsedRequest {
    method: String,
    path: String,
    header_len: usize,
    bytes: Vec<u8>,
    host_header: Option<String>,
}

pub(crate) async fn handle_proxy_conn(
    mut client_socket: impl AsyncRead + AsyncWrite + Unpin,
    connection: Option<Connection>,
    authorization: &str,
) -> anyhow::Result<()> {
    let Some(request) = timeout(
        wire::TIMEOUT,
        read_initial_request(&mut client_socket, authorization),
    )
    .await??
    else {
        client_socket.write_all(format!("HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"{REALM}\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await?;
        return Ok(());
    };
    let target = target_from_request(&request)?;
    let Some(conn) = connection else {
        return write_http_error(
            &mut client_socket,
            "503 Service Unavailable",
            "Tunnel not connected",
        )
        .await;
    };
    let forward = async {
        let Ok(mut stream) = conn.open().await else {
            return write_http_error(
                &mut client_socket,
                "503 Service Unavailable",
                "Tunnel unavailable",
            )
            .await;
        };
        anyhow::ensure!(
            (1..=wire::TARGET_LIMIT).contains(&target.len()),
            "invalid target size"
        );
        // Never retry after sending the target.
        let ack = timeout(wire::TIMEOUT, async {
            stream.write_u16(target.len() as u16).await?;
            stream.write_all(target.as_bytes()).await?;
            stream.read_u8().await
        })
        .await??;
        if ack == wire::OK {
            proxy_via_tunnel(client_socket, request, stream).await
        } else {
            write_http_error(
                &mut client_socket,
                "502 Bad Gateway",
                "Destination denied or unreachable",
            )
            .await
        }
    };
    tokio::select! {
        biased;
        _ = conn.closed() => Ok(()),
        result = forward => result,
    }
}

async fn read_initial_request(
    socket: &mut (impl AsyncRead + Unpin),
    authorization: &str,
) -> anyhow::Result<Option<ParsedRequest>> {
    let mut bytes = Vec::with_capacity(4096);
    let mut buf = [0u8; 4096];
    let (method, path, header_len, host_header) = loop {
        let n = socket.read(&mut buf).await?;
        if n == 0 {
            anyhow::bail!("client closed before sending request");
        }
        bytes.extend_from_slice(&buf[..n]);
        if bytes.len() > MAX_INITIAL_REQUEST_BYTES {
            anyhow::bail!("request headers too large");
        }

        let mut headers = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(mut header_len) = req.parse(&bytes)? else {
            continue;
        };

        if !req.headers.iter().any(|header| {
            header.name.eq_ignore_ascii_case("Proxy-Authorization")
                && header.value == authorization.as_bytes()
        }) {
            return Ok(None);
        }
        let method = req.method.unwrap_or("").to_string();
        let path = req.path.unwrap_or("").to_string();

        let host_header = req
            .headers
            .iter()
            .find(|h| h.name.eq_ignore_ascii_case("Host"))
            .map(|h| {
                std::str::from_utf8(h.value)
                    .unwrap_or("")
                    .trim()
                    .to_string()
            })
            .filter(|h| !h.is_empty());

        if !method.eq_ignore_ascii_case("CONNECT") {
            let url = if path.starts_with("http://")
                || path.starts_with("https://")
                || path.starts_with("ws://")
                || path.starts_with("wss://")
            {
                Some(Url::parse(&path)?)
            } else {
                None
            };
            let origin_target = url.as_ref().map_or(path.as_str(), |url| {
                &url[url::Position::BeforePath..url::Position::AfterQuery]
            });
            let upgrade = req
                .headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("Upgrade"))
                && req.headers.iter().any(|h| {
                    h.name.eq_ignore_ascii_case("Connection")
                        && h.value
                            .split(|b| *b == b',')
                            .any(|token| token.trim_ascii().eq_ignore_ascii_case(b"upgrade"))
                });
            let mut forwarded = format!(
                "{method} {origin_target} HTTP/1.{}\r\n",
                req.version.unwrap_or(1)
            )
            .into_bytes();
            for header in req.headers.iter() {
                if header.name.eq_ignore_ascii_case("Proxy-Connection")
                    || header.name.eq_ignore_ascii_case("Proxy-Authorization")
                    || (!upgrade && header.name.eq_ignore_ascii_case("Connection"))
                {
                    continue;
                }
                forwarded.extend_from_slice(header.name.as_bytes());
                forwarded.extend_from_slice(b": ");
                forwarded.extend_from_slice(header.value);
                forwarded.extend_from_slice(b"\r\n");
            }
            // One HTTP request per connection; upgraded streams stay bidirectional.
            if !upgrade {
                forwarded.extend_from_slice(b"Connection: close\r\n");
            }
            forwarded.extend_from_slice(b"\r\n");
            let forwarded_header_len = forwarded.len();
            forwarded.extend_from_slice(&bytes[header_len..]);
            bytes = forwarded;
            header_len = forwarded_header_len;
        }

        break (method, path, header_len, host_header);
    };

    Ok(Some(ParsedRequest {
        method,
        path,
        header_len,
        bytes,
        host_header,
    }))
}

fn target_from_request(request: &ParsedRequest) -> anyhow::Result<String> {
    if request.method.eq_ignore_ascii_case("CONNECT") {
        return Ok(request.path.clone());
    }

    if request.path.starts_with("http://")
        || request.path.starts_with("https://")
        || request.path.starts_with("ws://")
        || request.path.starts_with("wss://")
    {
        let url = Url::parse(&request.path)?;
        let host = url.host_str().unwrap_or("");
        if host.is_empty() {
            anyhow::bail!("no host in url");
        }
        let port = url.port_or_known_default().unwrap_or(80);
        return Ok(format!("{host}:{port}"));
    }

    let host = request
        .host_header
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("no host header"))?
        .trim();
    if host.contains(':') {
        Ok(host.to_string())
    } else {
        Ok(format!("{host}:80"))
    }
}

async fn proxy_via_tunnel(
    client_socket: impl AsyncRead + AsyncWrite + Unpin,
    request: ParsedRequest,
    mut upstream: impl AsyncRead + AsyncWrite + Unpin,
) -> anyhow::Result<()> {
    let mut client_socket = client_socket;
    let is_connect = request.method.eq_ignore_ascii_case("CONNECT");
    if is_connect {
        client_socket
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
    }

    let initial_payload = if is_connect {
        request.bytes[request.header_len..].to_vec()
    } else {
        request.bytes
    };

    upstream.write_all(&initial_payload).await?;
    tokio::io::copy_bidirectional(&mut client_socket, &mut upstream).await?;
    Ok(())
}

async fn write_http_error(
    socket: &mut (impl AsyncWrite + Unpin),
    status: &str,
    body: &str,
) -> anyhow::Result<()> {
    let body_bytes = body.as_bytes();
    let headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body_bytes.len()
    );
    socket.write_all(headers.as_bytes()).await?;
    socket.write_all(body_bytes).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpStream;

    #[tokio::test]
    async fn proxy_checks_credentials_and_rewrites_requests() -> anyhow::Result<()> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut client = TcpStream::connect(listener.local_addr()?).await?;
        let (mut socket, _) = listener.accept().await?;
        client
            .write_all(b"GET http://example.com/ HTTP/1.1\r\nHost: example.com\r\n\r\n")
            .await?;
        assert!(
            read_initial_request(&mut socket, "Basic fixture")
                .await?
                .is_none()
        );
        client.write_all(b"POST http://example.com/a%2Fb?query=1 HTTP/1.1\r\nHost: example.com\r\nContent-Length: 2\r\nProxy-Authorization: Basic fixture\r\nProxy-Connection: keep-alive\r\n\r\nok").await?;
        let request = read_initial_request(&mut socket, "Basic fixture")
            .await?
            .unwrap();
        assert_eq!(request.bytes, b"POST /a%2Fb?query=1 HTTP/1.1\r\nHost: example.com\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        Ok(())
    }

    #[tokio::test]
    async fn poisoned_tunnel_revokes_the_old_connection_and_allows_a_fresh_one()
    -> anyhow::Result<()> {
        let state = TunnelState::default();
        let (old, _upstream) = crate::tunnel::fixture::Fixture::start().await?;
        state.set(Some(old.clone()));
        let generation = state.snapshot().0;
        let session = state.lock().session;
        let interrupted = std::panic::catch_unwind(|| {
            let _guard = state.0.lock().unwrap();
            panic!("interrupt an update while it holds the lock");
        });
        assert!(interrupted.is_err());

        let (current, connection) = state.snapshot();
        assert_ne!(current, generation);
        assert_ne!(state.lock().session, session);
        assert!(connection.is_none());
        assert!(old.revoked());

        let (fresh, _upstream) = crate::tunnel::fixture::Fixture::start().await?;
        state.set(Some(fresh));
        assert!(state.snapshot().1.is_some_and(|conn| conn.available()));
        Ok(())
    }

    #[tokio::test]
    async fn removed_tunnel_rejects_previous_proxy_credentials() -> anyhow::Result<()> {
        let tunnel = TunnelState::default();
        let secret = "fixture";
        let old_auth = authorization(secret, tunnel.snapshot().0);
        tunnel.set(None);
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut socket = TcpStream::connect(listener.local_addr()?).await?;
        let task = tokio::spawn(LocalProxy::new(tunnel, secret).serve(listener));
        socket
            .write_all(
                format!(
                    "CONNECT example.com:443 HTTP/1.1\r\nProxy-Authorization: {old_auth}\r\n\r\n"
                )
                .as_bytes(),
            )
            .await?;
        let mut response = String::new();
        timeout(
            std::time::Duration::from_secs(2),
            socket.read_to_string(&mut response),
        )
        .await??;
        task.abort();
        assert!(response.starts_with("HTTP/1.1 407"));
        Ok(())
    }

    #[tokio::test]
    async fn strict_mode_never_connects_directly_without_a_tunnel() -> anyhow::Result<()> {
        for method in ["GET", "CONNECT"] {
            let upstream = std::net::TcpListener::bind("127.0.0.1:0")?;
            upstream.set_nonblocking(true)?;
            let target = upstream.local_addr()?;
            let request = if method == "CONNECT" {
                format!(
                    "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic fixture\r\n\r\n"
                )
            } else {
                format!(
                    "GET http://{target}/probe HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic fixture\r\n\r\n"
                )
            };
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let mut client = TcpStream::connect(listener.local_addr()?).await?;
            let handler = tokio::spawn(async move {
                let (socket, _) = listener.accept().await?;
                handle_proxy_conn(socket, None, "Basic fixture").await
            });
            client.write_all(request.as_bytes()).await?;
            let mut response = String::new();
            timeout(
                std::time::Duration::from_secs(2),
                client.read_to_string(&mut response),
            )
            .await??;
            handler.await??;
            assert!(response.starts_with("HTTP/1.1 503 Service Unavailable"));
            assert_eq!(
                upstream.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock,
                "{method} bypassed the disconnected tunnel"
            );
        }
        Ok(())
    }
}
