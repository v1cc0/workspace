//! The offered login route is separate from the normal account tunnel and has no direct fallback.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    os::{
        fd::{AsFd, AsRawFd},
        unix::process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::{Arc, OnceLock},
    time::Instant,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time,
};
use url::Url;
use workspace_protocol::{
    self as wire,
    login::{self, Offer},
};

use crate::{
    session::{Api, Error, Flow, Session},
    tunnel::cloud::Carrier,
};

static STANDALONE: OnceLock<()> = OnceLock::new();

pub(crate) fn supported() -> bool {
    STANDALONE.get().is_some()
}

const SUPERVISE: &str = "--workspace-github-login-browser";
const PROXY_HEADER_LIMIT: usize = 8192;
const PROXY_CONNECTIONS: usize = 12;

pub(crate) async fn login(
    api: &Api,
    flow: &Flow,
    verifier: &str,
    deadline: Instant,
) -> Result<Session, Error> {
    let offer = flow.login_tunnel.as_ref().ok_or(Error::InvalidResponse)?;
    let url = Url::parse(&flow.login_url).map_err(|_| Error::InvalidResponse)?;
    let origin = login::https_host(&url).ok_or(Error::InvalidResponse)?;
    let gateway = Url::parse(login::OAUTH_GATEWAY).map_err(|_| Error::InvalidResponse)?;
    let gateway = login::https_host(&gateway).ok_or(Error::InvalidResponse)?;
    time::timeout_at(deadline.into(), async {
        let route = Arc::new(Route::new(offer.clone()));
        time::timeout(wire::TIMEOUT, route.probe())
            .await
            .map_err(|_| Error::LoginTunnel)?
            .map_err(|_| Error::LoginTunnel)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|_| Error::LoginTunnel)?;
        let address = listener.local_addr().map_err(|_| Error::LoginTunnel)?;
        let mut browser =
            tokio::process::Command::new(std::env::current_exe().map_err(|_| Error::LoginTunnel)?)
                .arg(SUPERVISE)
                .arg(address.to_string())
                .arg(url.as_str())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| Error::LoginTunnel)?;
        // The supervisor owns the browser group and temporary profile until this pipe closes.
        let browser_lifetime = browser.stdin.take().ok_or(Error::LoginTunnel)?;
        let result = tokio::select! {
            biased;
            session = api.wait_for_session(flow, verifier, deadline) => session,
            _ = browser.wait() => Err(Error::LoginTunnel),
            _ = proxy(listener, route, origin, gateway) => Err(Error::LoginTunnel),
        };
        drop(browser_lifetime);
        result
    })
    .await
    .unwrap_or(Err(Error::Expired))
}

struct Route {
    carrier: Carrier,
    offer: Offer,
}

impl Route {
    fn new(offer: Offer) -> Self {
        let ingress = &offer.ingress;
        Self {
            carrier: Carrier::hysteria(
                ingress.address,
                ingress.port,
                &ingress.server_name,
                &offer.carrier_ticket,
            ),
            offer,
        }
    }

    async fn open(&self) -> io::Result<TcpStream> {
        let mut stream = self
            .carrier
            .connect(self.offer.ingress.gateway_port)
            .await?;
        stream.write_all(self.offer.exit_ticket.as_bytes()).await?;
        read_ok(&mut stream).await?;
        Ok(stream)
    }

    async fn probe(&self) -> io::Result<()> {
        let mut stream = self.open().await?;
        stream.write_u8(login::PROBE).await?;
        read_ok(&mut stream).await
    }
}

async fn read_ok(stream: &mut TcpStream) -> io::Result<()> {
    if stream.read_u8().await? == wire::OK {
        Ok(())
    } else {
        Err(io::Error::other("login route rejected"))
    }
}

async fn proxy(
    listener: TcpListener,
    route: Arc<Route>,
    origin: &str,
    gateway: &str,
) -> io::Result<()> {
    // The join set aborts all active CONNECT requests when the login future is dropped.
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            Some(_) = tasks.join_next(), if !tasks.is_empty() => (),
            result = listener.accept(), if tasks.len() < PROXY_CONNECTIONS => {
                let (client, _) = result?;
                let origin = origin.to_owned();
                let gateway = gateway.to_owned();
                let route = route.clone();
                tasks.spawn(async move { let _ = connect(client, &route, &origin, &gateway).await; });
            }
        }
    }
}

async fn connect(
    mut client: TcpStream,
    route: &Route,
    origin: &str,
    gateway: &str,
) -> io::Result<()> {
    let mut buffered = [0u8; PROXY_HEADER_LIMIT];
    let setup = time::timeout(wire::TIMEOUT, async {
        let (start, len, host) = read_connect(&mut client, &mut buffered, origin, gateway).await?;
        let mut upstream = route.open().await?;
        upstream
            .write_all(&[login::CONNECT, host.len() as u8])
            .await?;
        upstream.write_all(host.as_bytes()).await?;
        read_ok(&mut upstream).await?;
        Ok::<_, io::Error>((upstream, start, len))
    })
    .await;
    let Ok(Ok((mut upstream, start, len))) = setup else {
        return client
            .try_write(
                b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .map(|_| ());
    };
    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    upstream.write_all(&buffered[start..len]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}

async fn read_connect(
    client: &mut TcpStream,
    buffer: &mut [u8],
    origin: &str,
    gateway: &str,
) -> io::Result<(usize, usize, String)> {
    let denied = || io::Error::other("login proxy target denied");
    let mut len = 0;
    loop {
        let n = client.read(&mut buffer[len..]).await?;
        if n == 0 {
            return Err(denied());
        }
        len += n;
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut request = httparse::Request::new(&mut headers);
        let httparse::Status::Complete(start) =
            request.parse(&buffer[..len]).map_err(|_| denied())?
        else {
            continue;
        };
        if request.method != Some("CONNECT") {
            return Err(denied());
        }
        let host = request
            .path
            .and_then(|path| path.strip_suffix(":443"))
            .filter(|host| login::allowed_host(host, origin, gateway))
            .ok_or_else(denied)?;
        return Ok((start, len, host.into()));
    }
}

/// Standalone supervisor: sees the pipe close even if Workspace exits without unwinding.
#[doc(hidden)]
pub fn run_browser_supervisor() -> Option<ExitCode> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(SUPERVISE)) {
        let _ = STANDALONE.set(());
        return None;
    }
    let mut run = || {
        let (Some(address), Some(url), None) = (args.next(), args.next(), args.next()) else {
            return Err(io::Error::other("invalid browser supervisor args"));
        };
        let address = address
            .to_str()
            .and_then(|a| a.parse::<SocketAddr>().ok())
            .filter(|a| a.ip() == Ipv4Addr::LOCALHOST && a.port() != 0)
            .ok_or_else(|| io::Error::other("invalid login proxy"))?;
        let url = url
            .to_str()
            .and_then(|url| Url::parse(url).ok())
            .filter(|url| login::https_host(url).is_some() && url.path() == "/v1/auth/github/start")
            .ok_or_else(|| io::Error::other("invalid login URL"))?;
        let executable =
            browser_executable().ok_or_else(|| io::Error::other("no supported login browser"))?;
        supervise(&executable, address, &url, &io::stdin())
    };
    Some(if run().is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

enum Browser {
    Firefox(PathBuf),
    Chromium(PathBuf),
}

fn browser_executable() -> Option<Browser> {
    [
        (
            "/usr/bin/zen-browser",
            Browser::Firefox as fn(PathBuf) -> Browser,
        ),
        ("/usr/bin/firefox", Browser::Firefox),
        ("/usr/bin/chromium", Browser::Chromium),
        ("/usr/bin/chromium-browser", Browser::Chromium),
        ("/usr/bin/google-chrome-stable", Browser::Chromium),
        ("/usr/bin/google-chrome", Browser::Chromium),
    ]
    .into_iter()
    .find_map(|(path, browser)| Path::new(path).is_file().then(|| browser(path.into())))
}

fn browser_command(
    browser: &Browser,
    profile: &Path,
    address: SocketAddr,
    url: &Url,
) -> io::Result<Command> {
    let mut command = match browser {
        Browser::Firefox(executable) => {
            // ohmyrust:allow BLOCKING_IN_ASYNC_FILE reason="Runs in the standalone synchronous browser supervisor process"
            std::fs::write(
                profile.join("user.js"),
                format!(
                    r#"
user_pref("network.proxy.type", 1);
user_pref("network.proxy.http", "127.0.0.1");
user_pref("network.proxy.ssl", "127.0.0.1");
user_pref("network.proxy.http_port", {port});
user_pref("network.proxy.ssl_port", {port});
user_pref("network.proxy.no_proxies_on", "");
user_pref("network.proxy.allow_hijacking_localhost", true);
user_pref("network.proxy.failover_direct", false);
user_pref("network.trr.mode", 5);
user_pref("network.dns.disablePrefetch", true);
user_pref("network.prefetch-next", false);
user_pref("network.predictor.enabled", false);
user_pref("network.http.speculative-parallel-limit", 0);
user_pref("media.peerconnection.enabled", false);
user_pref("network.http.http3.enable", false);
user_pref("network.dns.echconfig.enabled", false);
user_pref("network.dns.echconfig.fallback_to_origin_when_all_failed", false);
user_pref("signon.rememberSignons", false);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("toolkit.crashreporter.enabled", false);
"#,
                    port = address.port()
                ),
            )?;
            let mut command = Command::new(executable);
            command
                .args(["--no-remote", "--profile"])
                .arg(profile)
                .arg("--new-window");
            command
        }
        Browser::Chromium(executable) => {
            let mut command = Command::new(executable);
            command
                .arg(format!("--user-data-dir={}", profile.display()))
                .arg(format!("--proxy-server=http://{address}"))
                .args([
                    "--proxy-bypass-list=<-loopback>",
                    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                    "--disable-quic",
                    "--disable-features=EncryptedClientHello",
                    "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
                    "--disable-background-networking",
                    "--disable-crash-reporter",
                    "--disable-breakpad",
                    "--disable-sync",
                    "--disable-extensions",
                    "--disable-component-update",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--password-store=basic",
                    "--new-window",
                    "--",
                ]);
            command
        }
    };
    command
        .arg(url.as_str())
        .env_remove("SSLKEYLOGFILE")
        .env_remove("CHROME_LOG_FILE")
        .env("MOZ_CRASHREPORTER_DISABLE", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    Ok(command)
}

fn supervise(
    browser: &Browser,
    address: SocketAddr,
    url: &Url,
    parent_pipe: &impl AsFd,
) -> io::Result<()> {
    let profile = tempfile::tempdir()?;
    let mut child = browser_command(browser, profile.path(), address, url)?.spawn()?;
    let pid = child.id() as libc::pid_t;
    let result = wait_for_browser_or_parent(pid, parent_pipe);
    // SAFETY: The leader remains unreaped, so its process group ID cannot be reused.
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let waited = child.wait();
    result.and(waited.map(|_| ()))
}

fn wait_for_browser_or_parent(pid: libc::pid_t, parent_pipe: &impl AsFd) -> io::Result<()> {
    let mut input = libc::pollfd {
        fd: parent_pipe.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: An all-zero siginfo_t is valid and waitid can write to it.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: pid is our child and info is writable; WNOWAIT preserves its PID.
        if unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        } < 0
        {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        // SAFETY: A successful waitid with WNOHANG sets si_pid or leaves it zero.
        if unsafe { info.si_pid() } != 0 {
            return Ok(());
        }
        // SAFETY: input is one writable pollfd and parent_pipe keeps its fd open.
        match unsafe { libc::poll(&mut input, 1, 100) } {
            0 => (),
            n if n > 0 => return Ok(()),
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
