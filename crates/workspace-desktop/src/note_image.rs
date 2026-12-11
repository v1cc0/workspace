use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::{Client, Url, redirect::Policy};
use tokio::sync::Semaphore;

use crate::{
    session::{self, Error},
    tunnel,
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
static DOWNLOADS: Semaphore = Semaphore::const_new(4);

pub(crate) fn remote_url(src: &str) -> Option<Url> {
    let mut url = Url::parse(src).ok()?;
    if !allowed_url(&url) {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn allowed_url(url: &Url) -> bool {
    matches!(
        (url.scheme(), url.port_or_known_default()),
        ("https", Some(443)) | ("http", Some(80))
    ) && url.host().is_some()
        && url.username().is_empty()
        && url.password().is_none()
}

pub(crate) async fn load(url: Url, generation: u64) -> Result<(String, (f32, f32)), Error> {
    session::network(async move {
        let _slot = DOWNLOADS.acquire().await.map_err(|_| Error::Unavailable)?;
        let (current, client) = tunnel::http_client().ok_or(Error::Unavailable)?;
        if current != generation {
            return Err(Error::Unavailable);
        }
        let client = client
            .referer(false)
            .redirect(Policy::custom(|redirect| {
                let downgrade = redirect.url().scheme() == "http"
                    && redirect
                        .previous()
                        .last()
                        .is_some_and(|url| url.scheme() == "https");
                if redirect.previous().len() <= 5 && allowed_url(redirect.url()) && !downgrade {
                    redirect.follow()
                } else {
                    redirect.stop()
                }
            }))
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| Error::Unavailable)?;
        download(&client, url).await.map_err(|_| Error::Unavailable)
    })
    .await
}

async fn download(client: &Client, url: Url) -> Result<(String, (f32, f32)), ()> {
    let mut response = client.get(url).send().await.map_err(|_| ())?;
    if !response.status().is_success()
        || response
            .content_length()
            .is_some_and(|size| size > MAX_BYTES as u64)
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err(());
        }
        bytes.extend_from_slice(&chunk);
    }
    // Only decode raster formats that cannot include external resources or scripts.
    let mime @ ("image/png" | "image/jpeg" | "image/gif" | "image/webp") =
        nsh_core::picker::sniff(&bytes).ok_or(())?
    else {
        return Err(());
    };
    let size = dimensions(&bytes).ok_or(())?;
    Ok((
        format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
        size,
    ))
}

pub(crate) fn dimensions(bytes: &[u8]) -> Option<(f32, f32)> {
    let size = nsh_core::picker::image_size(bytes)?;
    let (width, height) = (size.width.0, size.height.0);
    ((1..=4096).contains(&width) && (1..=4096).contains(&height))
        .then_some((width as f32, height as f32))
}

#[test]
fn remote_note_image_accepts_only_http_and_https_on_their_default_ports() {
    assert!(
        remote_url("https://example.com/image.gif?version=1#fragment")
            .is_some_and(|url| url.fragment().is_none())
    );
    assert!(remote_url("http://example.com/p.png").is_some());
    for url in [
        "file:///tmp/image.png",
        "//example.com/p.png",
        "http://example.com:443/p.png",
        "https://example.com:8443/p.png",
        "https://user:pass@example.com/p.png",
    ] {
        assert!(remote_url(url).is_none());
    }
}

#[tokio::test]
async fn note_image_rejects_non_images_and_oversized_streams() -> anyhow::Result<()> {
    use axum::{
        Router,
        body::{Body, Bytes},
        routing::get,
    };

    let fixture = Router::new()
        .route(
            "/html",
            get(|| async { ([("content-type", "image/png")], "<html>Not an image</html>") }),
        )
        .route(
            "/large",
            get(|| async {
                let mut block = vec![0; MAX_BYTES / 8];
                // Valid GIF header: without the byte limit, the header checks would accept it.
                let gif = STANDARD
                    .decode("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7")
                    .unwrap();
                block[..gif.len()].copy_from_slice(&gif);
                let block = Bytes::from(block);
                Body::from_stream(futures_util::stream::iter(
                    (0..9).map(move |_| Ok::<_, std::io::Error>(block.clone())),
                ))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let server = tokio::spawn(async move { axum::serve(listener, fixture).await.unwrap() });
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()?;
    for path in ["html", "large"] {
        assert!(
            download(&client, Url::parse(&format!("http://{address}/{path}"))?)
                .await
                .is_err()
        );
    }
    server.abort();
    Ok(())
}

#[tokio::test]
async fn note_images_use_quic_and_fail_closed_on_disconnect() -> anyhow::Result<()> {
    const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
    use std::sync::Arc;
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        time::timeout,
    };

    let deadline = Duration::from_secs(5);
    let name = "images.fixture.invalid";
    let target = format!("{name}:80");
    let cert = rcgen::generate_simple_self_signed(vec![name.into()])?;
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let server = quinn::Endpoint::server(
        quinn::ServerConfig::with_single_cert(vec![cert.cert.der().clone()], key)?,
        "127.0.0.1:0".parse()?,
    )?;
    let relay = tokio::spawn({
        let server = server.clone();
        async move {
            let connection = server.accept().await.unwrap().await?;
            let (mut send, mut recv) = connection.accept_bi().await?;
            let mut size = [0; 2];
            recv.read_exact(&mut size).await?;
            let mut data = vec![0; u16::from_be_bytes(size).into()];
            recv.read_exact(&mut data).await?;
            assert_eq!(data, target.as_bytes());
            send.write_all(&[workspace_protocol::OK]).await?;
            let mut recv = BufReader::new(recv);
            let mut head = String::new();
            while recv.read_line(&mut head).await? > 0 && !head.ends_with("\r\n\r\n") {}
            let head = head.to_ascii_lowercase();
            assert!(head.starts_with("get /preview.gif http/1.1\r\n"));
            for header in [
                "proxy-authorization:",
                "authorization:",
                "referer:",
                "cookie:",
            ] {
                assert!(!head.contains(header));
            }
            let gif = STANDARD.decode(GIF)?;
            send.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", gif.len()).as_bytes()).await?;
            send.write_all(&gif).await?;
            send.finish()?;
            Ok::<_, anyhow::Error>(connection)
        }
    });
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.cert.der().clone())?;
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse()?)?;
    endpoint.set_default_client_config(quinn::ClientConfig::with_root_certificates(Arc::new(
        roots,
    ))?);
    assert!(tunnel::http_client().is_none());
    let connection = timeout(deadline, endpoint.connect(server.local_addr()?, name)?).await??;
    tunnel::install(Some(connection.clone()));
    let url = remote_url("http://images.fixture.invalid/preview.gif").unwrap();
    let generation = tunnel::generation().unwrap();
    let (src, size) = timeout(deadline, load(url.clone(), generation))
        .await?
        .unwrap();
    assert_eq!(
        (src, size),
        (format!("data:image/gif;base64,{GIF}"), (1.0, 1.0))
    );
    let relay_connection = timeout(deadline, relay).await???;
    relay_connection.close(0_u32.into(), b"fixture disconnected");
    timeout(deadline, connection.closed()).await?;

    assert!(load(url, generation).await.is_err());
    tunnel::install(None);
    Ok(())
}
