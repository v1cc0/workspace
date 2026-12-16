use super::*;
use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    routing::{get, post},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use tokio::net::TcpListener;

const ID: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const TOKEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn api_url_and_model_request_stay_on_the_configured_origin() {
    const ORIGIN: &str = "https://workspace.invalid:8443";
    let api = Api::new(ORIGIN).unwrap();
    let path = format!("/v1/notes/{ID}?revision=7");
    assert_eq!(api.url(&path).unwrap().as_str(), format!("{ORIGIN}{path}"));

    for path in [
        "v1/me",
        "https://workspace.invalid:8443/v1/me",
        "//other.invalid/v1/me",
        r"/\other.invalid/v1/me",
        r"/\workspace.invalid:9443/v1/me",
        r"/\[invalid/v1/me",
        r"/\user@workspace.invalid:8443/v1/me",
        r"/\:pass@workspace.invalid:8443/v1/me",
        "/v1/me#fragment",
    ] {
        assert_eq!(api.url(path), Err(Error::Configuration), "{path}");
        assert!(
            matches!(api.model_request(path, TOKEN), Err(Error::Configuration)),
            "{path}"
        );
    }

    let path = workspace_protocol::model::RESPOND_PATH;
    let request = api.model_request(path, TOKEN).unwrap().build().unwrap();
    assert_eq!(request.method(), reqwest::Method::POST);
    assert_eq!(request.url().as_str(), format!("{ORIGIN}{path}"));
    assert_eq!(
        request.headers()["authorization"],
        format!("Bearer {TOKEN}")
    );
    assert_eq!(request.timeout().copied(), Some(Duration::from_secs(300)));
}

#[tokio::test]
async fn network_cancels_its_child_when_the_caller_is_dropped() {
    struct DropFlag(Arc<AtomicBool>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let dropped = Arc::new(AtomicBool::new(false));
    let (started, ready) = tokio::sync::oneshot::channel();
    let flag = dropped.clone();
    let caller = tokio::spawn(network(async move {
        let _flag = DropFlag(flag);
        let _ = started.send(());
        std::future::pending::<Result<(), Error>>().await
    }));
    ready.await.unwrap();
    caller.abort();
    let _ = caller.await;
    tokio::time::timeout(Duration::from_secs(1), async {
        while !dropped.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("dropping the caller aborts the network request");
}

#[tokio::test]
async fn github_flow_is_bound_to_workspace_and_verifier() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let api = Api::new(&origin).unwrap();
    let challenge = Arc::new(Mutex::new(String::new()));
    let exchange_outage = Arc::new(AtomicBool::new(true));
    let profile_outage = Arc::new(AtomicBool::new(true));
    let mock = Router::new()
        .route("/v1/auth/flows", post(move |State(challenge): State<Arc<Mutex<String>>>, Json(body): Json<serde_json::Value>| {
            let origin = origin.clone();
            async move {
                *challenge.lock().unwrap() = body["code_challenge"].as_str().unwrap().into();
                (StatusCode::CREATED, Json(json!({"flow_id": ID, "login_url": format!("{origin}{START}?flow_id={ID}"), "expires_in": 300, "interval": 2})))
            }
        }))
        .route("/v1/auth/flows/{id}/exchange", post(move |State(challenge): State<Arc<Mutex<String>>>, Json(body): Json<serde_json::Value>| {
            let outage = exchange_outage.clone();
            async move {
                let verifier = body["verifier"].as_str().unwrap();
                if URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) != *challenge.lock().unwrap() {
                    (StatusCode::ACCEPTED, Json(json!({"status": "pending"})))
                } else if outage.swap(false, Ordering::SeqCst) {
                    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})))
                } else {
                    (StatusCode::OK, Json(json!({"token": TOKEN})))
                }
            }
        }))
        .route("/v1/me", get(move |headers: HeaderMap| {
            let outage = profile_outage.clone();
            async move {
                if !headers.get("authorization").is_some_and(|value| value == format!("Bearer {TOKEN}").as_str()) {
                    (StatusCode::UNAUTHORIZED, Json(json!({})))
                } else if outage.swap(false, Ordering::SeqCst) {
                    (StatusCode::SERVICE_UNAVAILABLE, Json(json!({})))
                } else {
                    (StatusCode::OK, Json(json!({"id": 42, "login": "octocat", "tunnel": {"version": workspace_protocol::VERSION, "endpoint": "tunnel.example.org", "gateway_port": 9443, "server_name": "tunnel.example.org"}})))
                }
            }
        }))
        .route("/v1/auth/logout", post(|| async { StatusCode::NO_CONTENT }))
        .with_state(challenge);
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let (flow, verifier) = api.start().await.unwrap();
    assert!(matches!(
        api.wait_for_session(&flow, ID, Instant::now() + Duration::from_millis(100))
            .await,
        Err(Error::Expired)
    ));
    let session = api
        .wait_for_session(&flow, &verifier, Instant::now() + Duration::from_secs(8))
        .await
        .unwrap();
    let (profile, tunnel) = api.verify_user(&session.token).await.unwrap();
    assert_eq!(profile.login, "octocat");
    assert_eq!(tunnel.unwrap().endpoint, "tunnel.example.org");
    assert_eq!(api.verify_user(ID).await, Err(Error::Unauthorized));
    api.revoke(&session.token).await.unwrap();
    server.abort();
}

#[tokio::test]
async fn login_does_not_depend_on_a_compatible_gateway() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = Api::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let mock = Router::new().route(
        "/v1/me",
        get(|| async { Json(json!({"id":42, "login":"octocat", "tunnel":{"version":1}})) }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let (profile, tunnel) = api.verify_user(TOKEN).await.unwrap();
    assert_eq!(profile.id, 42);
    assert!(tunnel.is_none());
    server.abort();
}

#[tokio::test]
async fn cloud_credentials_require_a_separate_authenticated_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = Api::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let mock = Router::new().route("/v1/tunnel/config", get(|headers: HeaderMap| async move {
        if headers.get("authorization").is_some_and(|v| v == format!("Bearer {TOKEN}").as_str()) {
            (StatusCode::OK, Json(json!({
                "hysteria_address":"2001:db8::11", "hysteria_port":65443,
                "hysteria_auth":"fixture-only", "xhttp_port":443,
                "xhttp_path":"/workspace/", "vless_id":"27848739-7e62-4138-9fd3-098a63964b6b"
            })))
        } else {
            (StatusCode::NOT_FOUND, Json(json!({})))
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    assert!(api.cloud_profile(TOKEN).await.unwrap().valid());
    assert!(matches!(
        api.cloud_profile(ID).await,
        Err(Error::TunnelUnavailable)
    ));
    server.abort();
}

#[tokio::test]
async fn rejects_cross_origin_browser_handoff() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = Api::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let mock = Router::new().route("/v1/auth/flows", post(|| async {
        (StatusCode::CREATED, Json(json!({"flow_id": ID, "login_url": format!("https://example.invalid{START}?flow_id={ID}"), "expires_in": 300, "interval": 2})))
    }));
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    assert!(matches!(api.start().await, Err(Error::InvalidResponse)));
    assert!(matches!(
        Api::new("http://example.invalid"),
        Err(Error::Configuration)
    ));
    server.abort();
}

#[tokio::test]
#[ignore = "requires an isolated Secret Service session"]
async fn isolated_keyring_round_trip() {
    let phase = std::env::var("WORKSPACE_TEST_VAULT_PHASE").expect("isolated keyring test phase");
    let api = Api::new("https://workspace-keyring-test.invalid").unwrap();
    match phase.as_str() {
        "save" => assert_eq!(api.save(TOKEN.into()).await, Ok(())),
        #[cfg(target_os = "linux")]
        "cancel-unlock" => {
            assert_eq!(
                api.save(TOKEN.into()).await,
                Err(VaultError::UnlockCancelled)
            );
            assert_eq!(api.restore().await, Err(VaultError::Locked));
        }
        "restore" => {
            assert_eq!(api.restore().await.unwrap().as_deref(), Some(TOKEN));
            assert_eq!(api.forget().await, Ok(()));
        }
        "empty" => assert_eq!(api.restore().await, Ok(None)),
        "key-modes" => {
            let scope = api.notes_scope(1);
            assert_eq!(
                Api::store_key(scope.clone(), DatabaseKeyMode::ExistingOnly).await,
                Err(Error::LocalNotes)
            );
            let key = Api::store_key(scope.clone(), DatabaseKeyMode::CreateIfMissing)
                .await
                .expect("create the fixture database key");
            assert!(
                Api::store_key(scope, DatabaseKeyMode::ExistingOnly)
                    .await
                    .is_ok_and(|stored| stored == key)
            );
        }
        "unavailable" => {
            assert_eq!(api.save(TOKEN.into()).await, Err(VaultError::Unavailable));
            assert_eq!(api.restore().await, Err(VaultError::Unavailable));
        }
        #[cfg(target_os = "linux")]
        "locked" => {
            assert_eq!(api.restore().await, Err(VaultError::Locked));
            assert_eq!(api.forget().await, Err(VaultError::Locked));
        }
        _ => panic!("unexpected keyring test phase"),
    }
}
