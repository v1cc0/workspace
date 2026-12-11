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
    let mock = Router::new()
        .route("/v1/auth/flows", post(move |State(challenge): State<Arc<Mutex<String>>>, Json(body): Json<serde_json::Value>| {
            let origin = origin.clone();
            async move {
                *challenge.lock().unwrap() = body["code_challenge"].as_str().unwrap().into();
                (StatusCode::CREATED, Json(json!({"flow_id": ID, "login_url": format!("{origin}{START}?flow_id={ID}"), "expires_in": 300, "interval": 2})))
            }
        }))
        .route("/v1/auth/flows/{id}/exchange", post(|State(challenge): State<Arc<Mutex<String>>>, Json(body): Json<serde_json::Value>| async move {
            let verifier = body["verifier"].as_str().unwrap();
            if URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())) == *challenge.lock().unwrap() {
                (StatusCode::OK, Json(json!({"token": TOKEN})))
            } else {
                (StatusCode::ACCEPTED, Json(json!({"status": "pending"})))
            }
        }))
        .route("/v1/me", get(|headers: HeaderMap| async move {
            if headers.get("authorization").is_some_and(|value| value == format!("Bearer {TOKEN}").as_str()) {
                (StatusCode::OK, Json(json!({"id": 42, "login": "octocat", "tunnel": {"version": 1, "endpoint": "tunnel.example.org:4433", "server_name": "tunnel.example.org"}})))
            } else {
                (StatusCode::UNAUTHORIZED, Json(json!({})))
            }
        }))
        .route("/v1/auth/logout", post(|| async { StatusCode::NO_CONTENT }))
        .with_state(challenge);
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let (flow, verifier) = api.start().await.unwrap();
    assert!(api.poll(&flow, ID).await.unwrap().is_none());
    let session = api.poll(&flow, &verifier).await.unwrap().unwrap();
    let (profile, tunnel) = api.user(&session.token).await.unwrap();
    assert_eq!(profile.login, "octocat");
    assert_eq!(tunnel.unwrap().endpoint, "tunnel.example.org:4433");
    assert_eq!(api.user(ID).await, Err(Error::Unauthorized));
    api.revoke(&session.token).await.unwrap();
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
