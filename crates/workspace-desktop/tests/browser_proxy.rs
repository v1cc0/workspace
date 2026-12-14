#![cfg(all(target_os = "linux", not(feature = "gpui")))]

use std::{
    cell::Cell,
    net::SocketAddr,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Context;
use nsh_app_workspace::{browser, proxy};
use nsh_core::{JsonValue, prelude::*};
use nsh_platform_linux::{App, AppOptions, AppView, Components, Root, gtk4 as gtk};
use quinn::Endpoint;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use webkit6::prelude::*;

const PASSWORD: &str = "fixture-only";
const SIDEBAR_WIDTH: i32 = 380;

static NAVIGATION: Mutex<(String, bool)> = Mutex::new((String::new(), false));
static EVENTS: Mutex<Vec<(String, JsonValue)>> = Mutex::new(Vec::new());
static ASSISTANT_COMMAND: Mutex<JsonValue> = Mutex::new(JsonValue::Null);
static SIDEBAR: AtomicBool = AtomicBool::new(false);
static RELOAD: AtomicI64 = AtomicI64::new(0);

#[component]
fn BrowserFixture() -> impl IntoElement {
    let (src, local) = NAVIGATION.lock().unwrap().clone();
    let command = signal(JsonValue::Null);
    let sidebar = signal(SIDEBAR.load(Ordering::Relaxed));
    let reload = signal(RELOAD.load(Ordering::Relaxed));
    let split = element_ref();
    set_interval(Duration::from_millis(20), move || {
        command.set(ASSISTANT_COMMAND.lock().unwrap().clone());
        reload.set(RELOAD.load(Ordering::Relaxed));
        let next = SIDEBAR.load(Ordering::Relaxed);
        if next != sidebar.get_untracked() {
            split.animate_layout(nsh_core::LayoutTransition::new(
                nsh_core::LayoutCurve::EaseInEaseOut,
                180.0,
            ));
            sidebar.set(next);
        }
    });
    view()
        .element_ref(&split)
        .flex_1()
        .flex_row()
        .child(
            native(if local {
                "workspace.browser.local"
            } else {
                "workspace.browser"
            })
            .flex_1()
            .min_w_0()
            .prop("src", JsonValue::from(src))
            .prop("zoom", JsonValue::from(1.5))
            .prop("reload", move || JsonValue::from(reload.get()))
            .prop("assistant", move || command.get())
            .on_native_event(|event: &NativeEvent| {
                EVENTS
                    .lock()
                    .unwrap()
                    .push((event.name.to_string(), event.data.clone()));
            }),
        )
        .child(when(
            move || sidebar.get(),
            || view().w(px(SIDEBAR_WIDTH as f32)).bg(rgb(0x224466)),
        ))
}

fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "timeout waiting for {what}; events: {:?}",
            EVENTS.lock().unwrap()
        );
        while gtk::glib::MainContext::default().pending() {
            gtk::glib::MainContext::default().iteration(false);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn embedded_webview(window: &gtk::Window) -> webkit6::WebView {
    let mut widgets = vec![window.child().unwrap()];
    loop {
        let widget = widgets.pop().expect("embedded WebKit view");
        if let Some(web_view) = widget.downcast_ref::<webkit6::WebView>() {
            return web_view.clone();
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            widgets.push(widget);
        }
    }
}

fn load(app: &AppView, src: String) {
    *NAVIGATION.lock().unwrap() = (src, false);
    EVENTS.lock().unwrap().clear();
    app.load(App::Rust(Root::of::<BrowserFixture>()));
}

type Requests = Arc<Mutex<Vec<String>>>;

fn record_error(errors: &Requests, error: anyhow::Error) {
    // Disposing a WebView cancels in-flight sockets, including speculative ones.
    if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        matches!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::UnexpectedEof
        )
    }) {
        return;
    }
    errors.lock().unwrap().push(format!("{error:#}"));
}

async fn origin(
    mut socket: impl AsyncRead + AsyncWrite + Unpin,
    requests: Requests,
) -> anyhow::Result<()> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        anyhow::ensure!(bytes.len() < 32 * 1024, "fixture headers too large");
        bytes.push(socket.read_u8().await?);
    }
    let headers = String::from_utf8(bytes)?;
    let target = headers
        .split_whitespace()
        .nth(1)
        .context("request target")?;
    requests.lock().unwrap().push(target.to_owned());
    // Ordinary origin servers require origin-form, not the proxy's absolute-form.
    anyhow::ensure!(
        target.starts_with('/'),
        "origin received absolute-form: {target}"
    );
    if target == "/ws" {
        let key = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.trim())
            })
            .context("WebSocket key")?;
        let mut checksum = gtk::glib::Checksum::new(gtk::glib::ChecksumType::Sha1).unwrap();
        checksum.update(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
        let accept = gtk::glib::base64_encode(&checksum.digest());
        socket.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n").as_bytes()).await?;
        let mut frame = [0; 2];
        socket.read_exact(&mut frame).await?;
        anyhow::ensure!(
            frame == [0x81, 0x84],
            "expected a masked four-byte text frame"
        );
        let mut mask = [0; 4];
        let mut payload = [0; 4];
        socket.read_exact(&mut mask).await?;
        socket.read_exact(&mut payload).await?;
        for (byte, mask) in payload.iter_mut().zip(mask) {
            *byte ^= mask;
        }
        anyhow::ensure!(&payload == b"ping", "unexpected WebSocket message");
        socket.write_all(b"\x81\x04pong").await?;
    } else {
        let (status, extra, body) = match target {
            "/start" => ("302 Found", "Location: /page\r\n", ""),
            "/page" => (
                "200 OK",
                "Content-Type: text/html\r\n",
                r#"<!doctype html><meta charset="utf-8"><title>loading</title><link rel="stylesheet" href="/style.css"><script src="/script.js"></script><p>Workspace 代理验证</p><img src="/image.svg" alt="fixture">"#,
            ),
            "/script.js" => (
                "200 OK",
                "Content-Type: text/javascript\r\n",
                r#"const ws = new WebSocket(location.origin.replace('http', 'ws') + '/ws'); ws.onopen = () => ws.send('ping'); ws.onmessage = e => { if (e.data === 'pong') fetch('/resource').then(r => r.text()).then(() => document.title = 'ready-' + location.protocol); };"#,
            ),
            "/style.css" => (
                "200 OK",
                "Content-Type: text/css\r\n",
                "body { color: black; }",
            ),
            "/image.svg" => (
                "200 OK",
                "Content-Type: image/svg+xml\r\n",
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>"#,
            ),
            "/resource" => ("200 OK", "Content-Type: text/plain\r\n", "ok"),
            "/inbox" => (
                "200 OK",
                "Content-Type: text/html; charset=utf-8\r\n",
                r#"<!doctype html><title>Fixture inbox</title>
<p>Visible fixture message</p>
<div hidden>Hidden fixture content</div>
<div contenteditable>Editable fixture content</div>
<textarea>Fixture field value</textarea>
<div style="height: 20px; overflow: hidden"><div style="height: 50px"></div><p>Clipped fixture content</p></div>
<a href="/loopback">Open fixture thread</a>
<div style="height: 140vh"></div><p>Below fold message</p>"#,
            ),
            "/blocked-frame" => (
                "200 OK",
                "Content-Type: text/html\r\n",
                r#"<!doctype html><title>Page loaded</title><script>
window.addEventListener('load', () => setTimeout(() => {
  const frame = document.createElement('iframe');
  frame.src = 'workspace-fixture:ignored';
  document.body.append(frame);
  setTimeout(() => document.title = 'Frame navigation attempted', 100);
}, 100));
</script>"#,
            ),
            "/rate-limited" => (
                "429 Too Many Requests",
                "Content-Type: text/html
",
                "<title>Verify manually</title>",
            ),
            "/loopback" => (
                "200 OK",
                "Content-Type: text/html\r\n",
                "<title>loopback-ready</title>",
            ),
            _ => (
                "404 Not Found",
                "Content-Type: text/html\r\n",
                "<title>unexpected-origin-request</title>",
            ),
        };
        socket.write_all(format!("HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
    }
    socket.shutdown().await?;
    Ok(())
}

struct Network {
    http: SocketAddr,
    https: SocketAddr,
    proxy: SocketAddr,
    tunnel: proxy::TunnelState,
    client: Endpoint,
    server: Endpoint,
    proxy_task: tokio::task::JoinHandle<std::io::Result<()>>,
    requests: Requests,
    accepts: Arc<AtomicUsize>,
    targets: Requests,
    errors: Requests,
    cert_pem: String,
}

impl Network {
    async fn start() -> anyhow::Result<Self> {
        let cert = rcgen::generate_simple_self_signed(vec![
            "workspace.invalid".into(),
            "localhost".into(),
        ])?;
        let cert_pem = cert.cert.pem();
        let certificate: CertificateDer<'static> = cert.cert.der().clone();
        let key = || PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
        let http_listener = TcpListener::bind("127.0.0.1:0").await?;
        let tls_listener = TcpListener::bind("127.0.0.1:0").await?;
        let http = http_listener.local_addr()?;
        let https = tls_listener.local_addr()?;
        let requests: Requests = Arc::default();
        let accepts = Arc::new(AtomicUsize::new(0));
        let errors: Requests = Arc::default();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![certificate.clone()], key())?,
        ));
        for (listener, encrypted) in [(http_listener, false), (tls_listener, true)] {
            let requests = requests.clone();
            let accepts = accepts.clone();
            let errors = errors.clone();
            let tls = tls.clone();
            tokio::spawn(async move {
                while let Ok((socket, _)) = listener.accept().await {
                    accepts.fetch_add(1, Ordering::SeqCst);
                    let (requests, errors, tls) = (requests.clone(), errors.clone(), tls.clone());
                    tokio::spawn(async move {
                        let result = async {
                            if encrypted {
                                origin(tls.accept(socket).await?, requests).await
                            } else {
                                origin(socket, requests).await
                            }
                        }
                        .await;
                        if let Err(error) = result {
                            record_error(&errors, error);
                        }
                    });
                }
            });
        }
        let server = Endpoint::server(
            quinn::ServerConfig::with_single_cert(vec![certificate.clone()], key())?,
            "127.0.0.1:0".parse()?,
        )?;
        let targets: Requests = Arc::default();
        tokio::spawn({
            let server = server.clone();
            let targets = targets.clone();
            let errors = errors.clone();
            async move {
                let connection = server.accept().await.unwrap().await.unwrap();
                while let Ok((mut send, mut recv)) = connection.accept_bi().await {
                    let targets = targets.clone();
                    let errors = errors.clone();
                    tokio::spawn(async move {
                        let result = async {
                            let mut length = [0; 2];
                            recv.read_exact(&mut length).await?;
                            let length = usize::from(u16::from_be_bytes(length));
                            anyhow::ensure!(
                                length > 0 && length <= 1024,
                                "invalid fixture target length"
                            );
                            let mut target = vec![0; length];
                            recv.read_exact(&mut target).await?;
                            let target = String::from_utf8(target)?;
                            let destination = if target
                                == format!("workspace.invalid:{}", http.port())
                                || target == http.to_string()
                            {
                                http
                            } else if target == format!("workspace.invalid:{}", https.port()) {
                                https
                            } else {
                                anyhow::bail!("unexpected fixture target: {target}");
                            };
                            targets.lock().unwrap().push(target);
                            let socket = TcpStream::connect(destination).await?;
                            send.write_all(&[0]).await?;
                            let (mut read, mut write) = socket.into_split();
                            let upload = async {
                                tokio::io::copy(&mut recv, &mut write).await?;
                                write.shutdown().await
                            };
                            let download = async {
                                tokio::io::copy(&mut read, &mut send).await?;
                                send.finish()?;
                                anyhow::Ok(())
                            };
                            let (up, down) = tokio::join!(upload, download);
                            up?;
                            down?;
                            anyhow::Ok(())
                        }
                        .await;
                        if let Err(error) = result {
                            record_error(&errors, error);
                        }
                    });
                }
            }
        });
        let mut roots = rustls::RootCertStore::empty();
        roots.add(certificate)?;
        let mut client = Endpoint::client("127.0.0.1:0".parse()?)?;
        client.set_default_client_config(quinn::ClientConfig::with_root_certificates(Arc::new(
            roots,
        ))?);
        let connection = client.connect(server.local_addr()?, "localhost")?.await?;
        let tunnel = proxy::TunnelState::default();
        tunnel.set(Some(connection));
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let proxy = listener.local_addr()?;
        let proxy_task =
            tokio::spawn(proxy::LocalProxy::new(tunnel.clone(), PASSWORD).serve(listener));
        Ok(Self {
            http,
            https,
            proxy,
            tunnel,
            client,
            server,
            proxy_task,
            requests,
            accepts,
            targets,
            errors,
            cert_pem,
        })
    }
}

#[test]
#[ignore = "requires a Linux display and WebKitGTK 6; run with GTK_IM_MODULE=fcitx and --ignored"]
fn native_browser_uses_quic_for_http_https_and_fails_closed() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let _ = env_logger::try_init();
    gtk::init()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let mut network = runtime.block_on(Network::start())?;
    let session = browser::session(network.proxy);
    // Trust only this generated fixture certificate in this ephemeral test session.
    session.allow_tls_certificate_for_host(
        &gtk::gio::TlsCertificate::from_pem(&network.cert_pem)?,
        "workspace.invalid",
    );
    let components = Components::default();
    let password = proxy::session_password(PASSWORD, network.tunnel.snapshot().0);
    browser::register(&components, &session, network.proxy, password);
    let app = AppView::new(AppOptions {
        components,
        ..Default::default()
    });
    let window = gtk::Window::builder()
        .title("Workspace browser proxy test")
        .default_width(1000)
        .default_height(700)
        .child(&app.widget())
        .build();
    window.present();
    load(&app, "file:///etc/passwd".to_owned());
    wait_for("unsupported URL rejection", || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| name == "error")
    });
    assert_eq!(network.accepts.load(Ordering::SeqCst), 0);
    let web = embedded_webview(&window);
    assert_eq!(web.zoom_level(), 1.5);
    for (scheme, address) in [("http", network.http), ("https", network.https)] {
        network.requests.lock().unwrap().clear();
        load(
            &app,
            format!("{scheme}://workspace.invalid:{}/start", address.port()),
        );
        let title = format!("ready-{scheme}:");
        wait_for(&title, || {
            let events = EVENTS.lock().unwrap();
            events
                .iter()
                .any(|(name, value)| name == "titleChanged" && value.as_str() == Some(&title))
                && events.iter().any(|(name, _)| name == "loaded")
        });
        for path in [
            "/start",
            "/page",
            "/style.css",
            "/script.js",
            "/image.svg",
            "/ws",
            "/resource",
        ] {
            assert!(
                network.requests.lock().unwrap().iter().any(|p| p == path),
                "missing {scheme} {path}"
            );
        }
        assert!(
            network
                .targets
                .lock()
                .unwrap()
                .iter()
                .any(|target| target == &format!("workspace.invalid:{}", address.port()))
        );
    }
    let web = embedded_webview(&window);
    let host = web.parent().unwrap();
    let frame_width = || {
        let snapshot = gtk::Snapshot::new();
        host.snapshot_child(&web, &snapshot);
        snapshot.to_node().map(|node| node.bounds().width())
    };
    wait_for("painted page", || frame_width() == Some(web.width() as f32));
    let width = web.width();
    assert!(width > SIDEBAR_WIDTH);
    // Keep the old frame on screen while the assistant split first shrinks the view.
    let armed = Rc::new(Cell::new(false));
    web.evaluate_javascript(
        "addEventListener('resize', () => { const end = performance.now() + 1000; while (performance.now() < end) {} }, { once: true })",
        None,
        None,
        gtk::gio::Cancellable::NONE,
        {
            let armed = armed.clone();
            move |result| {
                result.expect("install resize listener");
                armed.set(true);
            }
        },
    );
    wait_for("resize listener", || armed.get());
    SIDEBAR.store(true, Ordering::Relaxed);
    wait_for("shrinking WebKit allocation", || web.width() < width);
    let painted = frame_width().expect("painted WebKit frame");
    assert!(
        painted <= web.width() as f32,
        "WebKit painted {painted}px in a {}px pane",
        web.width()
    );
    wait_for("open sidebar", || web.width() == width - SIDEBAR_WIDTH);
    EVENTS.lock().unwrap().retain(|(name, _)| name != "loaded");
    RELOAD.fetch_add(1, Ordering::Relaxed);
    wait_for("page reload with sidebar open", || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| name == "loaded")
    });
    SIDEBAR.store(false, Ordering::Relaxed);
    wait_for("closed sidebar", || web.width() == width);
    load(&app, format!("http://{}/loopback", network.http));
    wait_for("proxied loopback page", || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .any(|(_, value)| value.as_str() == Some("loopback-ready"))
    });
    assert!(
        network
            .targets
            .lock()
            .unwrap()
            .contains(&network.http.to_string()),
        "WebKit bypassed the proxy for loopback"
    );
    assert!(
        network.errors.lock().unwrap().is_empty(),
        "fixture errors: {:?}",
        network.errors.lock().unwrap()
    );

    load(&app, format!("http://{}/inbox", network.http));
    let current_page = || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|(name, _)| name == "assistantPage")
            .and_then(|(_, data)| data.as_u64())
    };
    wait_for("assistant page ready", || current_page().is_some());
    let page = current_page().unwrap();
    let operation = |serial, action| {
        *ASSISTANT_COMMAND.lock().unwrap() =
            serde_json::json!({"serial": serial, "page": page, "action": action});
        let result = || {
            EVENTS
                .lock()
                .unwrap()
                .iter()
                .find(|(name, data)| name == "assistantResult" && data[0] == serial)
                .map(|(_, data)| data[1].clone())
        };
        wait_for("assistant browser operation", || result().is_some());
        result().unwrap()
    };
    let excerpt = operation(1, JsonValue::Null);
    let excerpt = excerpt.as_str().expect("viewport text");
    assert!(excerpt.contains("Visible fixture message"), "{excerpt:?}");
    for excluded in [
        "Hidden fixture content",
        "Editable fixture content",
        "Fixture field value",
        "Clipped fixture content",
        "Below fold message",
    ] {
        assert!(!excerpt.contains(excluded), "{excerpt:?}");
    }
    assert!(
        operation(
            2,
            serde_json::json!({"name":"scroll_page", "arguments":{"down":true}})
        )
        .is_string()
    );
    assert!(
        operation(3, JsonValue::Null)
            .as_str()
            .unwrap()
            .contains("Below fold message")
    );
    assert!(
        operation(
            4,
            serde_json::json!({"name":"scroll_page", "arguments":{"down":false}})
        )
        .is_string()
    );
    assert!(operation(5, serde_json::json!({"name":"open_page_link", "arguments":{"label":"Open fixture thread"}})).is_string());
    wait_for("linked fixture thread", || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .any(|(_, data)| data.as_str() == Some("loopback-ready"))
    });
    wait_for("new assistant page", || {
        current_page().is_some_and(|id| id != page)
    });
    assert!(operation(6, JsonValue::Null).is_null());
    *ASSISTANT_COMMAND.lock().unwrap() = JsonValue::Null;

    load(&app, format!("http://{}/blocked-frame", network.http));
    wait_for("the page and its delayed frame navigation", || {
        let events = EVENTS.lock().unwrap();
        events.iter().any(|(name, _)| name == "loaded")
            && events.iter().any(|(name, value)| {
                name == "titleChanged" && value.as_str() == Some("Frame navigation attempted")
            })
    });
    let events = EVENTS.lock().unwrap().clone();
    assert!(
        events.iter().all(|(name, _)| name != "error"),
        "blocked frame navigation must not report a page load failure: {events:?}"
    );

    load(&app, format!("http://{}/rate-limited", network.http));
    wait_for("HTTP 429 and the original page", || {
        let events = EVENTS.lock().unwrap();
        events
            .iter()
            .any(|(name, value)| name == "httpError" && value.as_u64() == Some(429))
            && events.iter().any(|(name, value)| {
                name == "titleChanged" && value.as_str() == Some("Verify manually")
            })
            && events.iter().all(|(name, _)| name != "error")
    });

    let accepts = network.accepts.load(Ordering::SeqCst);
    network.server.close(0_u32.into(), b"P0 disconnect");
    runtime.block_on(async {
        let connection = network.tunnel.snapshot().1.unwrap();
        tokio::time::timeout(Duration::from_secs(3), connection.closed())
            .await
            .unwrap();
        assert!(connection.close_reason().is_some());
    });
    network.requests.lock().unwrap().clear();
    for (scheme, address) in [("http", network.http), ("https", network.https)] {
        load(&app, format!("{scheme}://{address}/no-tunnel"));
        wait_for("strict failure after QUIC disconnect", || {
            EVENTS
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| matches!(name.as_str(), "loaded" | "error" | "interrupted"))
        });
        assert!(
            network.requests.lock().unwrap().is_empty(),
            "strict mode connected directly"
        );
        assert_eq!(
            network.accepts.load(Ordering::SeqCst),
            accepts,
            "strict mode opened an origin TCP connection"
        );
    }
    network.tunnel.set(None);

    network.proxy_task.abort();
    let _ = runtime.block_on(&mut network.proxy_task);
    load(&app, format!("http://{}/no-proxy", network.http));
    wait_for("proxy failure", || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| name == "error")
    });
    assert!(
        network.requests.lock().unwrap().is_empty(),
        "WebKit connected directly after proxy failure"
    );
    assert_eq!(
        network.accepts.load(Ordering::SeqCst),
        accepts,
        "WebKit opened a direct TCP connection"
    );
    window.close();
    network.client.close(0_u32.into(), b"P0 done");
    println!(
        "Browser routes, assistant viewport and actions, and strict proxy failure checks passed"
    );
    Ok(())
}

#[test]
#[ignore = "requires a Linux display and WebKitGTK 6; run with GTK_IM_MODULE=fcitx and --ignored"]
fn native_browser_switches_between_quic_and_direct_requests() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    gtk::init()?;
    let runtime = tokio::runtime::Runtime::new()?;
    let mut network = runtime.block_on(Network::start())?;
    let components = Components::default();
    let session = browser::session(network.proxy);
    let password = proxy::session_password(PASSWORD, network.tunnel.snapshot().0);
    browser::register(&components, &session, network.proxy, password);
    let app = AppView::new(AppOptions {
        components,
        ..Default::default()
    });
    let window = gtk::Window::builder().child(&app.widget()).build();
    window.present();
    let url = format!("http://{}/start", network.http);
    let ready =
        || {
            EVENTS.lock().unwrap().iter().any(|(name, value)| {
                name == "titleChanged" && value.as_str() == Some("ready-http:")
            })
        };

    load(&app, url.clone());
    wait_for("page and subresources over QUIC", ready);
    let tunnel_requests = network.targets.lock().unwrap().len();
    assert!(tunnel_requests > 0);

    network.tunnel.set(None);
    let origin_connections = network.accepts.load(Ordering::SeqCst);
    load(&app, url.clone());
    wait_for("cloud load to finish without a tunnel", || {
        EVENTS
            .lock()
            .unwrap()
            .iter()
            .any(|(name, _)| matches!(name.as_str(), "loaded" | "error" | "interrupted"))
    });
    assert_eq!(network.accepts.load(Ordering::SeqCst), origin_connections);

    network.proxy_task.abort();
    let _ = runtime.block_on(&mut network.proxy_task);
    *NAVIGATION.lock().unwrap() = (url, true);
    EVENTS.lock().unwrap().clear();
    app.load(App::Rust(Root::of::<BrowserFixture>()));
    wait_for("direct page and subresources without a tunnel", ready);
    assert!(network.accepts.load(Ordering::SeqCst) > origin_connections);
    assert_eq!(network.targets.lock().unwrap().len(), tunnel_requests);
    assert!(
        embedded_webview(&window)
            .network_session()
            .unwrap()
            .is_ephemeral()
    );
    window.close();
    Ok(())
}
