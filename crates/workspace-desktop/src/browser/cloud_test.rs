//! Run with a built Servo child in a desktop session. No real accounts or origins.
use super::cloud::Browser;
use crate::proxy::TunnelState;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::timeout,
};
use workspace_protocol::servo::{Command, Viewport, write_line};

#[tokio::test]
#[ignore = "requires workspace-servo and Bubblewrap or a Windows desktop session"]
async fn cloud_page_survives_transport_loss() -> anyhow::Result<()> {
    let name = "browser.fixture.invalid";
    let cert = rcgen::generate_simple_self_signed(vec![name.into()])?;
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let server = quinn::Endpoint::server(
        quinn::ServerConfig::with_single_cert(vec![cert.cert.der().clone()], key)?,
        "127.0.0.1:0".parse()?,
    )?;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert.cert.der().clone())?;
    let mut endpoint = quinn::Endpoint::client("127.0.0.1:0".parse()?)?;
    endpoint.set_default_client_config(quinn::ClientConfig::with_root_certificates(Arc::new(
        roots,
    ))?);
    let state = TunnelState::default();
    let connect = async || -> anyhow::Result<_> {
        let client = endpoint.connect(server.local_addr()?, name)?;
        let (client, upstream) =
            tokio::join!(client, async { server.accept().await.unwrap().await });
        state.set(Some(client?));
        Ok(upstream?)
    };
    let upstream = connect().await?;
    let session = state.browser_snapshot().0;
    #[cfg(target_os = "linux")]
    let executable = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../workspace-servo/target/debug/workspace-servo")
        .canonicalize()?;
    #[cfg(windows)]
    let executable = std::env::current_exe()?.with_file_name("workspace-servo.exe");
    let (reader, mut writer) = std::io::pipe()?;
    let (mut output, frames) = std::io::pipe()?;
    let (mut browser, password) =
        Browser::start(&executable, state.clone(), session, reader, frames)?;
    let drain = std::thread::spawn(move || std::io::copy(&mut output, &mut std::io::sink()));
    let result = timeout(Duration::from_secs(25), async {
        let input = &mut writer;
        write_line(input, &Command::Cloud { password })?;
        write_line(
            input,
            &Command::Resize(Viewport {
                width: 480,
                height: 320,
            }),
        )?;
        write_line(
            input,
            &Command::Navigate {
                url: format!("http://{name}/start"),
            },
        )?;
        let mut seen = std::collections::HashSet::new();
        while seen.len() < 7 {
            let path = serve(&upstream).await?;
            if matches!(
                path.as_str(),
                "/start"
                    | "/page"
                    | "/image"
                    | "/before"
                    | "/ws"
                    | "secure.fixture.invalid:443"
                    | "socket.fixture.invalid:443"
            ) {
                seen.insert(path);
            }
        }
        upstream.close(0u32.into(), b"fixture offline");
        while state.browser_snapshot().1.is_some() {
            tokio::task::yield_now().await;
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
        let restored = connect().await?;
        assert_eq!(state.browser_snapshot().0, session);
        assert_eq!(serve(&restored).await?, "/resumed");
        state.set(None);
        let replacement = connect().await?;
        assert_ne!(state.browser_snapshot().0, session);
        assert!(
            timeout(Duration::from_millis(500), replacement.accept_bi())
                .await
                .is_err()
        );
        Ok::<_, anyhow::Error>(())
    })
    .await;
    browser.stop();
    let bytes = drain.join().unwrap()?;
    result??;
    assert!(bytes > 480 * 320 * 4);
    Ok(())
}

async fn serve(connection: &quinn::Connection) -> anyhow::Result<String> {
    let (mut send, mut recv) = connection.accept_bi().await?;
    let mut size = [0; 2];
    recv.read_exact(&mut size).await?;
    let mut bytes = vec![0; u16::from_be_bytes(size).into()];
    recv.read_exact(&mut bytes).await?;
    let target = String::from_utf8(bytes)?;
    send.write_all(&[workspace_protocol::OK]).await?;
    if target.ends_with(":443") {
        let mut tls = [0; 3];
        recv.read_exact(&mut tls).await?;
        assert_eq!(tls[..2], [22, 3]);
        return Ok(target);
    }
    assert_eq!(target, "browser.fixture.invalid:80");
    let mut recv = BufReader::new(recv);
    let mut head = String::new();
    while recv.read_line(&mut head).await? > 0 && !head.ends_with("\r\n\r\n") {}
    let head = head.to_ascii_lowercase();
    assert!(!head.contains("proxy-authorization:"));
    let path = head.split_ascii_whitespace().nth(1).unwrap();
    let (status, body) = match path {
        "/start" => ("302 Found\r\nLocation: /page", ""),
        "/page" => (
            "200 OK",
            r#"<!doctype html><img src="/image"><script>
            new WebSocket('ws://browser.fixture.invalid/ws');
            new WebSocket('wss://socket.fixture.invalid/ws');
            fetch('https://secure.fixture.invalid/', {mode:'no-cors'}).catch(()=>{});
            let state = 'before';
            setInterval(() => fetch('/' + state).catch(() => state = 'resumed'), 150);
        </script>"#,
        ),
        "/ws" => {
            assert!(head.contains("upgrade: websocket"));
            ("403 Forbidden", "")
        }
        _ => ("200 OK", "ok"),
    };
    send.write_all(format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}",body.len()).as_bytes()).await?;
    send.finish()?;
    Ok(path.to_owned())
}
