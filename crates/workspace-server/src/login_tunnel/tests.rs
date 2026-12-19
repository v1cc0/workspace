use super::*;
use rustls::{ClientConfig, ClientConnection, RootCertStore, pki_types::ServerName};

fn tunnel() -> Arc<LoginTunnel> {
    LoginTunnel::new(
        Ingress {
            address: "2001:4860::8".parse().unwrap(),
            port: 443,
            server_name: "login.fixture.invalid".into(),
            gateway_port: 9444,
        },
        &Url::parse("https://workspace.fixture.invalid/").unwrap(),
        &Url::parse("https://gateway.fixture.invalid/").unwrap(),
    )
    .unwrap()
}

async fn dial(
    tunnel: &Arc<LoginTunnel>,
    ticket: &str,
) -> (TcpStream, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap())
        .await
        .unwrap();
    let server = listener.accept().await.unwrap().0;
    let tunnel = tunnel.clone();
    let task = tokio::spawn(async move { tunnel.handle(server).await });
    client.write_all(ticket.as_bytes()).await.unwrap();
    (client, task)
}

async fn authenticate(tunnel: &Arc<LoginTunnel>, auth: &str) -> Value {
    hysteria_auth(
        State(tunnel.clone()),
        Json(CarrierAuth { auth: auth.into() }),
    )
    .await
    .0
}

#[tokio::test]
async fn login_exit_requires_different_tickets_and_revokes_active_streams() {
    let tunnel = tunnel();
    let offer = tunnel.issue("flow-one").unwrap();
    let second = tunnel.issue("flow-two").unwrap();
    assert_ne!(offer.carrier_ticket, offer.exit_ticket);
    assert_eq!(
        authenticate(&tunnel, &offer.exit_ticket).await,
        json!({"ok": false})
    );
    assert_eq!(
        authenticate(&tunnel, &offer.carrier_ticket).await,
        json!({"ok": true, "id": "workspace-github-login"})
    );
    for denied in [&offer.carrier_ticket, &second.exit_ticket] {
        let (mut client, task) = dial(&tunnel, denied).await;
        assert!(client.read_u8().await.is_err());
        assert!(task.await.unwrap().is_err());
    }
    let (mut probe, task) = dial(&tunnel, &offer.exit_ticket).await;
    assert_eq!(probe.read_u8().await.unwrap(), wire::OK);
    probe.write_u8(login::PROBE).await.unwrap();
    assert_eq!(probe.read_u8().await.unwrap(), wire::OK);
    task.await.unwrap().unwrap();
    let (mut pending, task) = dial(&tunnel, &offer.exit_ticket).await;
    assert_eq!(pending.read_u8().await.unwrap(), wire::OK);
    tunnel.revoke("flow-one");
    assert_eq!(
        authenticate(&tunnel, &offer.carrier_ticket).await,
        json!({"ok": false})
    );
    assert!(
        time::timeout(Duration::from_secs(1), pending.read_u8())
            .await
            .unwrap()
            .is_err()
    );
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn login_exit_denies_wrong_host_and_tls_sni_before_dialing() {
    let tunnel = tunnel();
    let offer = tunnel.issue("flow").unwrap();
    authenticate(&tunnel, &offer.carrier_ticket).await;
    for (host, hello) in [
        ("github.com.evil.invalid", None),
        ("github.com:80", None),
        ("127.0.0.1", None),
        (
            "github.com",
            Some(tls_hello("unexpected.fixture.invalid", true)),
        ),
        ("github.com", Some(tls_hello("github.com", false))),
        (
            "github.com",
            Some(b"GET / HTTP/1.1\r\nHost: github.com\r\n\r\n".to_vec()),
        ),
    ] {
        let (mut client, task) = dial(&tunnel, &offer.exit_ticket).await;
        assert_eq!(client.read_u8().await.unwrap(), wire::OK);
        client
            .write_all(&[login::CONNECT, host.len() as u8])
            .await
            .unwrap();
        client.write_all(host.as_bytes()).await.unwrap();
        if let Some(hello) = hello {
            assert_eq!(client.read_u8().await.unwrap(), wire::OK);
            client.write_all(&hello).await.unwrap();
            client.shutdown().await.unwrap();
        }
        let error = time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert!(matches!(
            error.to_string().as_str(),
            "login host denied"
                | "login TLS hostname denied"
                | "login requires a TLS ClientHello"
                | "invalid login TLS hello size"
        ));
    }
    let hello = tls_hello("github.com", true);
    assert_eq!(
        client_hello(&mut hello.as_slice(), "github.com")
            .await
            .unwrap(),
        hello
    );
}

fn tls_hello(name: &str, sni: bool) -> Vec<u8> {
    let mut config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth();
    config.enable_sni = sni;
    let mut client = ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(name.to_owned()).unwrap(),
    )
    .unwrap();
    let mut out = Vec::new();
    client.write_tls(&mut out).unwrap();
    out
}

#[test]
fn login_doh_rejects_private_mixed_truncated_and_mismatched_answers() {
    let mut reply = json!({"Status":0,"TC":false,"Question":[{"name":"github.com.","type":1}],"Answer":[{"name":"github.com.","type":1,"data":"140.82.112.3"}]});
    let parse = |reply: &Value| dns_answers(reply.to_string().as_bytes(), "github.com", 1);
    assert_eq!(
        parse(&reply).unwrap(),
        ["140.82.112.3".parse::<IpAddr>().unwrap()]
    );
    for private in [
        "127.0.0.1",
        "192.168.0.3",
        "169.254.169.254",
        "100.64.0.3",
        "10.1.2.3",
        "0.0.0.0",
        "203.0.113.1",
    ] {
        let mut mixed = reply.clone();
        mixed["Answer"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"github.com.","type":1,"data":private}));
        assert!(parse(&mixed).is_err());
    }
    reply["Question"][0]["name"] = json!("other.invalid.");
    assert!(parse(&reply).is_err());
    reply["Question"][0]["name"] = json!("github.com.");
    reply["TC"] = json!(true);
    assert!(parse(&reply).is_err());
}

#[tokio::test]
async fn login_grants_bound_issuance_and_expire_an_active_connection() {
    let tunnel = tunnel();
    let offer = tunnel.issue("first").unwrap();
    for i in 1..FLOW_BURST {
        tunnel.issue(&i.to_string()).unwrap();
    }
    assert!(tunnel.issue("overflow").is_err());
    {
        let mut tickets = tunnel.tickets.lock().unwrap();
        Arc::get_mut(&mut tickets.grants[0]).unwrap().expires =
            Instant::now() + Duration::from_millis(300);
    }
    for _ in 0..FLOW_CARRIER_ATTEMPTS {
        assert_eq!(
            authenticate(&tunnel, &offer.carrier_ticket).await["ok"],
            true
        );
    }
    assert_eq!(
        authenticate(&tunnel, &offer.carrier_ticket).await["ok"],
        false
    );
    let (mut client, task) = dial(&tunnel, &offer.exit_ticket).await;
    assert_eq!(client.read_u8().await.unwrap(), wire::OK);
    assert!(
        time::timeout(Duration::from_secs(2), client.read_u8())
            .await
            .unwrap()
            .is_err()
    );
    task.await.unwrap().unwrap();
    assert!(tunnel.authorize(&offer.exit_ticket, false).is_none());
}

#[tokio::test]
async fn login_copy_stops_at_shared_byte_budget() {
    let budget = AtomicUsize::new(5);
    let mut out = Vec::new();
    copy_limited(b"four".as_slice(), &mut out, &budget)
        .await
        .unwrap();
    assert!(
        copy_limited(b"two".as_slice(), &mut out, &budget)
            .await
            .is_err()
    );
    copy_limited(b"x".as_slice(), &mut out, &budget)
        .await
        .unwrap();
    assert_eq!(out, b"fourx");
}

#[tokio::test]
async fn login_flow_offer_is_conditional_and_keeps_the_pkce_exchange() {
    use crate::{App, ExchangeRequest, NewFlow, create_flow, exchange, migrate};
    use axum::{extract::Path, http::StatusCode, response::IntoResponse};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("auth.db");
    let mut db = crate::open(path.to_str().unwrap(), Default::default())
        .await
        .unwrap();
    migrate(&mut db).await.unwrap();
    let origin = Url::parse("https://workspace.fixture.invalid/").unwrap();
    let mut app = App::new(db, origin.clone(), Url::parse(crate::GATEWAY).unwrap()).unwrap();
    let verifier = "a".repeat(wire::TOKEN_LEN);
    let request = |offered: bool| NewFlow {
        code_challenge: digest(&verifier),
        login_transport: offered.then(|| login::CAPABILITY.into()),
    };
    let before = Arc::new(app);
    let without_settings = create_flow(State(before.clone()), Json(request(true)))
        .await
        .unwrap()
        .into_response();
    let json_body = |response: axum::response::Response| async move {
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        serde_json::from_slice::<Value>(&bytes).unwrap()
    };
    assert!(
        json_body(without_settings)
            .await
            .get("login_tunnel")
            .is_none()
    );
    app = Arc::into_inner(before).unwrap();
    let tunnel = tunnel();
    app.login_tunnel = Some(tunnel.clone());
    let app = Arc::new(app);
    let legacy = create_flow(State(app.clone()), Json(request(false)))
        .await
        .unwrap()
        .into_response();
    assert!(json_body(legacy).await.get("login_tunnel").is_none());
    let offered = create_flow(State(app.clone()), Json(request(true)))
        .await
        .unwrap()
        .into_response();
    assert_eq!(offered.status(), StatusCode::CREATED);
    let offered = json_body(offered).await;
    let flow = offered["flow_id"].as_str().unwrap();
    let offer: Offer = serde_json::from_value(offered["login_tunnel"].clone()).unwrap();
    assert_eq!(
        offered["login_url"],
        format!("{origin}v1/auth/github/start?flow_id={flow}")
    );
    assert!(tunnel.authorize(&offer.exit_ticket, false).is_some());
    let poll = |verifier| {
        exchange(
            State(app.clone()),
            Path(flow.to_owned()),
            Json(ExchangeRequest { verifier }),
        )
    };
    assert_eq!(
        poll("b".repeat(wire::TOKEN_LEN)).await.unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        poll(verifier.clone()).await.unwrap().status(),
        StatusCode::ACCEPTED
    );
    {
        let db = app.db.lock().await;
        db.execute(
            "INSERT INTO users (github_user_id, login) VALUES (42, 'fixture')",
            (),
        )
        .await
        .unwrap();
        db.execute(
            "UPDATE login_flows SET github_user_id = 42 WHERE id = ?1",
            [flow],
        )
        .await
        .unwrap();
    }
    let session = json_body(poll(verifier).await.unwrap()).await;
    assert!(valid_token(session["token"].as_str().unwrap()));
    assert!(tunnel.authorize(&offer.exit_ticket, false).is_none());
}
