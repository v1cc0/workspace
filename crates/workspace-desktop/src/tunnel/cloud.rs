//! The sidecar only knows the carrier credentials. Workspace authenticates inside TLS.
use std::{io, net::SocketAddr, process::Stdio};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
    sync::OnceCell,
};
use workspace_protocol::CloudProfile;

use crate::session::Error;

pub(crate) struct Carrier {
    pub(super) outbound: Value,
    relay: OnceCell<Relay>,
}

struct Relay {
    _child: Option<Child>,
    address: SocketAddr,
    authorization: String,
}

pub(super) fn carriers(settings: CloudProfile, host: &str) -> Result<[Carrier; 2], Error> {
    if !settings.valid() {
        return Err(Error::InvalidResponse);
    }
    let xhttp = json!({
        "protocol":"vless",
        "settings":{"address":host,"port":settings.xhttp_port,"id":settings.vless_id,"encryption":"none"},
        "streamSettings":{
            "network":"xhttp", "security":"tls",
            "tlsSettings":{"serverName":host,"alpn":["h2","http/1.1"]},
            "xhttpSettings":{"host":host,"path":settings.xhttp_path}
        }
    });
    Ok([
        Carrier::hysteria(
            settings.hysteria_address,
            settings.hysteria_port,
            host,
            &settings.hysteria_auth,
        ),
        Carrier {
            outbound: xhttp,
            relay: OnceCell::new(),
        },
    ])
}

impl Carrier {
    pub(crate) fn hysteria(
        address: std::net::Ipv6Addr,
        port: u16,
        name: &str,
        ticket: &str,
    ) -> Self {
        let outbound = json!({
            "protocol":"hysteria",
            "settings":{"version":2,"address":address,"port":port},
            "streamSettings":{
                "network":"hysteria", "security":"tls",
                "tlsSettings":{"serverName":name,"alpn":["h3"]},
                "hysteriaSettings":{"version":2,"auth":ticket}
            }
        });
        Self {
            outbound,
            relay: OnceCell::new(),
        }
    }

    async fn launch(&self) -> io::Result<Relay> {
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let password = URL_SAFE_NO_PAD.encode(random);
        let config = json!({
            "inbounds":[{
                "tag":"workspace", "protocol":"http", "listen":"127.0.0.1", "port":0,
                "settings":{"accounts":[{"user":"workspace","pass":password}]}
            }],
            "outbounds":[self.outbound]
        });
        let filename = format!("workspace-cloud{}", std::env::consts::EXE_SUFFIX);
        #[cfg(not(test))]
        let path = std::env::current_exe()?.with_file_name(filename);
        #[cfg(test)]
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../workspace-xray/target/debug")
            .join(filename);
        let mut cmd = Command::new(path);
        cmd.env_clear()
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        cmd.creation_flags(0x08000000).env(
            "SystemRoot",
            std::env::var_os("SystemRoot").unwrap_or_default(),
        );
        let mut child = cmd.spawn()?;
        child
            .stdin
            .as_mut()
            .ok_or_else(|| io::Error::other("workspace-cloud stdin was not piped"))?
            .write_all(format!("{config}\n").as_bytes())
            .await?;
        let mut line = String::new();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| io::Error::other("workspace-cloud stdout was not piped"))?;
        BufReader::new(stdout.take(64)).read_line(&mut line).await?;
        let address = line
            .trim()
            .parse::<SocketAddr>()
            .ok()
            .filter(|addr| addr.ip() == std::net::Ipv4Addr::LOCALHOST && addr.port() != 0)
            .ok_or_else(|| io::Error::other("workspace-cloud did not bind loopback"))?;
        Ok(Relay {
            _child: Some(child),
            address,
            authorization: STANDARD.encode(format!("workspace:{password}")),
        })
    }

    pub(crate) async fn connect(&self, port: u16) -> io::Result<TcpStream> {
        let relay = self.relay.get_or_try_init(|| self.launch()).await?;
        let mut socket = TcpStream::connect(relay.address).await?;
        // This address is resolved by the remote Xray instance, not the desktop.
        let target = format!("127.0.0.1:{port}");
        socket.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\nProxy-Authorization: Basic {}\r\n\r\n", relay.authorization).as_bytes()).await?;
        let mut reader = BufReader::new((&mut socket).take(4096));
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        if !line.starts_with("HTTP/1.1 200 ") {
            return Err(io::Error::other("workspace-cloud refused the gateway"));
        }
        loop {
            line.clear();
            if reader.read_line(&mut line).await? == 0 {
                return Err(io::Error::other("incomplete workspace-cloud response"));
            }
            if line == "\r\n" {
                return Ok(socket);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(address: SocketAddr) -> Self {
        Self {
            outbound: Value::Null,
            relay: OnceCell::new_with(Some(Relay {
                _child: None,
                address,
                authorization: "fixture".into(),
            })),
        }
    }
}

#[test]
fn generated_outbounds_use_ipv6_for_hysteria_and_dns_for_tls_and_xhttp() {
    let host = "cloud.fixture.invalid";
    let config = r#"
hysteria_port = 443
hysteria_auth = "test-only"
xhttp_port = 443
xhttp_path = "/fixture"
vless_id = "27848739-7e62-4138-9fd3-098a63964b6b"
"#;
    assert!(toml::from_str::<CloudProfile>(config).is_err());
    for invalid in ["127.0.0.1", host] {
        assert!(
            toml::from_str::<CloudProfile>(&format!("{config}hysteria_address = \"{invalid}\""))
                .is_err()
        );
    }
    let settings: CloudProfile =
        toml::from_str(&format!("{config}hysteria_address = \"2001:db8::11\"")).unwrap();
    let [hysteria, xhttp] = carriers(settings, host)
        .unwrap()
        .map(|carrier| carrier.outbound);
    assert_eq!(hysteria["settings"]["address"], "2001:db8::11");
    assert_eq!(hysteria["streamSettings"]["security"], "tls");
    assert_eq!(
        hysteria["streamSettings"]["tlsSettings"],
        json!({"serverName":host,"alpn":["h3"]})
    );
    assert_eq!(xhttp["settings"]["address"], host);
    assert_eq!(xhttp["streamSettings"]["xhttpSettings"]["host"], host);
    assert_eq!(xhttp["streamSettings"]["security"], "tls");
    assert_eq!(
        xhttp["streamSettings"]["tlsSettings"],
        json!({"serverName":host,"alpn":["h2","http/1.1"]})
    );
}

#[tokio::test]
#[ignore = "requires workspace-cloud in crates/workspace-xray/target/debug"]
async fn sidecars_contact_only_the_configured_loopback_carriers() -> anyhow::Result<()> {
    use std::net::Ipv6Addr;
    use tokio::{
        net::{TcpListener, UdpSocket},
        time::timeout,
    };
    let udp = UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).await?;
    let tcp = TcpListener::bind("127.0.0.1:0").await?;
    let gateway = TcpListener::bind("127.0.0.1:0").await?;
    let settings = CloudProfile {
        hysteria_address: Ipv6Addr::LOCALHOST,
        hysteria_port: udp.local_addr()?.port(),
        hysteria_auth: "test-only".into(),
        xhttp_port: tcp.local_addr()?.port(),
        xhttp_path: "/fixture".into(),
        vless_id: "27848739-7e62-4138-9fd3-098a63964b6b".into(),
    };
    let mut routes = carriers(settings, "cloud.fixture.invalid").unwrap();
    // Keep XHTTP on loopback without resolving the fixture's TLS name.
    routes[1].outbound["settings"]["address"] = json!("127.0.0.1");
    let port = gateway.local_addr()?.port();
    timeout(workspace_protocol::TIMEOUT, async {
        let mut hy = routes[0].connect(port).await?;
        hy.write_all(b"test").await?;
        let mut packet = [0; 2048];
        assert!(udp.recv(&mut packet).await? >= 1200);
        let mut xhttp = routes[1].connect(port).await?;
        xhttp.write_all(b"test").await?;
        let (mut client, _) = tcp.accept().await?;
        assert_eq!(client.read_u8().await?, 22);
        assert!(
            timeout(std::time::Duration::from_millis(100), gateway.accept())
                .await
                .is_err()
        );
        Ok::<_, io::Error>(())
    })
    .await??;
    let listeners = routes
        .each_ref()
        .map(|route| route.relay.get().unwrap().address);
    drop(routes);
    for addr in listeners {
        timeout(workspace_protocol::TIMEOUT, async {
            while TcpStream::connect(addr).await.is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
    }
    Ok(())
}
