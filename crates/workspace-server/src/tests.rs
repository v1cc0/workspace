use super::*;
use serde_json::Value;
use tokio::task::JoinHandle;

const VERIFIER: &str = "desktop_verifier_abcdefghijklmnopqrstuvwxyz";

async fn open(path: &str) -> StartupResult<Connection> {
    super::open(path, config::Storage::default()).await
}

async fn serve(listener: TcpListener, router: Router) -> JoinHandle<()> {
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() })
}

struct TestServer {
    app: Arc<App>,
    http: reqwest::Client,
    task: JoinHandle<()>,
}

impl TestServer {
    async fn start(db: Connection, gateway: Url) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let app = Arc::new(App::new(db, origin, gateway).unwrap());
        let task = serve(listener, app.clone().routes()).await;
        Self {
            http: app.http.clone(),
            app,
            task,
        }
    }

    fn url(&self, path: &str) -> Url {
        self.app.origin.join(path).unwrap()
    }

    async fn flow(&self) -> (String, Url) {
        let response = self
            .http
            .post(self.url("/v1/auth/flows"))
            .json(&json!({"code_challenge": digest(VERIFIER)}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body: Value = response.json().await.unwrap();
        (
            body["flow_id"].as_str().unwrap().into(),
            Url::parse(body["login_url"].as_str().unwrap()).unwrap(),
        )
    }

    async fn start_flow(&self, start: Url, code: &str) -> (Url, String) {
        let response = self.http.get(start).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Lax"));
        let gateway_login =
            Url::parse(response.headers()[header::LOCATION].to_str().unwrap()).unwrap();
        assert_eq!(gateway_login.path(), "/api/login");
        let query: std::collections::HashMap<_, _> = gateway_login.query_pairs().collect();
        assert_eq!(query["provider"], "github");
        assert_eq!(query["scope"], "read:user");
        assert_ne!(query["code_challenge"], digest(VERIFIER));
        let mut callback = Url::parse(&query["redirect_uri"]).unwrap();
        assert_eq!(callback, self.url(CALLBACK));
        let ticket = format!("{code}:{}", query["code_challenge"]);
        callback
            .query_pairs_mut()
            .extend_pairs([("state", query["state"].as_ref()), ("code", &ticket)]);
        (callback, cookie.split(';').next().unwrap().into())
    }

    async fn exchange(&self, id: &str, verifier: &str) -> reqwest::Response {
        self.http
            .post(self.url(&format!("/v1/auth/flows/{id}/exchange")))
            .json(&json!({"verifier": verifier}))
            .send()
            .await
            .unwrap()
    }

    async fn me(&self, token: &str) -> reqwest::Response {
        self.http
            .get(self.url("/v1/me"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn mock_gateway() -> (Url, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = serve(listener, Router::new().route("/api/exchange", post(|Json(request): Json<Value>| async move {
        let verifier = request["code_verifier"].as_str().unwrap();
        assert!(valid_token(verifier));
        assert_ne!(verifier, VERIFIER);
        assert_eq!(Url::parse(request["redirect_uri"].as_str().unwrap()).unwrap().path(), CALLBACK);
        let (code, challenge) = request["code"].as_str().unwrap().split_once(':').unwrap();
        assert_eq!(digest(verifier), challenge);
        Json(match code {
            "missing-user" => json!({"access_token": "gateway-only", "user": null}),
            "google-user" => json!({"provider": "google", "user": {"id": "42", "login": "google"}}),
            "valid-ticket" => json!({"access_token": "gateway-only", "user": {"id": 42, "login": "octocat"}}),
            code => panic!("unexpected mock ticket {code}"),
        })
    }))).await;
    (origin, task)
}

#[tokio::test]
async fn github_session_survives_reopen_and_is_revocable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("auth.db");
    let mut db = open(path.to_str().unwrap()).await.unwrap();
    assert_eq!(schema_version(&db).await.unwrap(), 0);
    migrate(&mut db).await.unwrap();
    migrate(&mut db).await.unwrap();
    let (gateway, gateway_task) = mock_gateway().await;
    let server = TestServer::start(db, gateway.clone()).await;
    assert_eq!(
        server
            .http
            .get(server.url("/health/ready"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );

    let (id, start) = server.flow().await;
    assert_eq!(
        server.exchange(&id, VERIFIER).await.status(),
        StatusCode::ACCEPTED
    );
    assert_eq!(
        server.exchange(&id, &"a".repeat(43)).await.status(),
        StatusCode::UNAUTHORIZED
    );
    let (callback, cookie) = server.start_flow(start, "valid-ticket").await;
    assert_eq!(
        server
            .http
            .get(callback.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let response = server
        .http
        .get(callback.clone())
        .header(header::COOKIE, &cookie)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        server
            .http
            .get(callback)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let (first, second) = tokio::join!(
        server.exchange(&id, VERIFIER),
        server.exchange(&id, VERIFIER)
    );
    let (issued, denied) = if first.status() == StatusCode::OK {
        (first, second)
    } else {
        (second, first)
    };
    assert_eq!(denied.status(), StatusCode::CONFLICT);
    let issued: Value = issued.error_for_status().unwrap().json().await.unwrap();
    let token = issued["token"].as_str().unwrap();
    assert!(valid_token(token));
    assert_eq!(issued["expires_in"], SESSION_TTL);
    {
        let db = server.app.db.lock().await;
        let row = super::first(&db, "SELECT token_hash FROM sessions", ())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.get::<String>(0).unwrap(), digest(token));
    }
    server.task.abort();
    drop(server);
    let db = open(path.to_str().unwrap()).await.unwrap();
    let server = TestServer::start(db, gateway).await;
    assert_eq!(
        server.me(token).await.json::<Value>().await.unwrap(),
        json!({"id": 42, "login": "octocat"})
    );
    for _ in 0..2 {
        let response = server
            .http
            .post(server.url("/v1/auth/logout"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }
    assert_eq!(server.me(token).await.status(), StatusCode::UNAUTHORIZED);
    gateway_task.abort();
}

#[tokio::test]
async fn rejects_missing_identity_other_provider_expiration_and_denial() {
    let mut db = open(":memory:").await.unwrap();
    migrate(&mut db).await.unwrap();
    let (gateway, gateway_task) = mock_gateway().await;
    let server = TestServer::start(db, gateway).await;
    for code in ["missing-user", "google-user"] {
        let (id, start) = server.flow().await;
        let (callback, cookie) = server.start_flow(start, code).await;
        let response = server
            .http
            .get(callback)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(
            server.exchange(&id, VERIFIER).await.status(),
            StatusCode::FORBIDDEN
        );
    }

    let (id, start) = server.flow().await;
    let (mut callback, cookie) = server.start_flow(start, "valid-ticket").await;
    let state = callback
        .query_pairs()
        .find(|(key, _)| key == "state")
        .unwrap()
        .1
        .into_owned();
    callback
        .query_pairs_mut()
        .clear()
        .append_pair("state", &state)
        .append_pair("error", "access_denied");
    assert_eq!(
        server
            .http
            .get(callback)
            .header(header::COOKIE, cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        server.exchange(&id, VERIFIER).await.status(),
        StatusCode::FORBIDDEN
    );

    let (id, _) = server.flow().await;
    server
        .app
        .db
        .lock()
        .await
        .execute(
            "UPDATE login_flows SET expires_at = 0 WHERE id = ?1",
            [id.clone()],
        )
        .await
        .unwrap();
    assert_eq!(
        server.exchange(&id, VERIFIER).await.status(),
        StatusCode::GONE
    );
    gateway_task.abort();
}

#[tokio::test]
async fn initializes_default_files_and_preserves_existing_settings() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("workspace/server");
    config::Config::load(&dir).unwrap();
    let config_path = dir.join("config.toml");
    assert!(
        std::fs::read_to_string(&config_path)
            .unwrap()
            .contains("listen = \"127.0.0.1:8789\"")
    );
    let new_config = "listen = \"127.0.0.1:8790\"\n";
    std::fs::write(&config_path, new_config).unwrap();
    config::Config::load(&dir).unwrap();
    assert_eq!(std::fs::read_to_string(config_path).unwrap(), new_config);

    let path = dir.join("auth.db");
    config::create_default_db(&path).unwrap();
    let mut db = open(path.to_str().unwrap()).await.unwrap();
    migrate(&mut db).await.unwrap();
    config::create_default_db(&path).unwrap();
    assert_eq!(schema_version(&db).await.unwrap(), SCHEMA_VERSION);
}

#[tokio::test]
async fn server_database_encryption_preserves_notes_and_rejects_wrong_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("encrypted.db");
    let path = path.to_str().unwrap();
    let storage = |key: &str| config::Storage {
        encryption: Some(turso::EncryptionOpts {
            cipher: "aegis256".into(),
            hexkey: key.repeat(32),
        }),
        ..Default::default()
    };
    let title = "Unique encrypted note title";
    let mut db = super::open(path, storage("e1")).await.unwrap();
    migrate(&mut db).await.unwrap();
    db.execute("INSERT INTO users VALUES (42, 'octocat')", ())
        .await
        .unwrap();
    db.execute(
        "INSERT INTO notes VALUES (42, 'id', ?1, 'private', 1, 0)",
        [title],
    )
    .await
    .unwrap();
    for entry in std::fs::read_dir(dir.path()).unwrap() {
        let bytes = std::fs::read(entry.unwrap().path()).unwrap();
        assert!(
            !bytes
                .windows(title.len())
                .any(|part| part == title.as_bytes())
        );
    }
    drop(db);
    assert!(super::open(path, storage("d1")).await.is_err());
    assert!(open(path).await.is_err());
    let plain = dir.path().join("plain.db");
    let plain = plain.to_str().unwrap();
    let mut db = open(plain).await.unwrap();
    migrate(&mut db).await.unwrap();
    drop(db);
    let original = std::fs::read(plain).unwrap();
    assert!(super::open(plain, storage("e1")).await.is_err());
    assert_eq!(std::fs::read(plain).unwrap(), original);
    let db = super::open(path, storage("e1")).await.unwrap();
    let row = first(
        &db,
        "SELECT title FROM notes WHERE fts_match(title, markdown, 'encrypted')",
        (),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(row.get::<String>(0).unwrap(), title);
}

#[tokio::test]
async fn notes_upgrade_and_persist_per_account_without_overwriting_newer_edits() {
    use workspace_protocol::{Note, NotePage, NoteText};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("auth.db");
    let mut db = open(path.to_str().unwrap()).await.unwrap();
    db.execute_batch(include_str!("schema.sql")).await.unwrap();
    let first_user = random_token().unwrap();
    let second_user = random_token().unwrap();
    for (user, token) in [(42_i64, &first_user), (43, &second_user)] {
        db.execute("INSERT INTO users VALUES (?1, 'octocat')", [user])
            .await
            .unwrap();
        db.execute(
            "INSERT INTO sessions VALUES (?1, ?2, ?3)",
            params![digest(token), user, now() + 300],
        )
        .await
        .unwrap();
    }
    migrate(&mut db).await.unwrap();
    migrate(&mut db).await.unwrap();
    let server = TestServer::start(db, Url::parse(GATEWAY).unwrap()).await;
    let id = random_token().unwrap();
    let url = server.url(&format!("/v1/notes/{id}"));
    let note = Note {
        revision: 0,
        text: NoteText {
            title: "中文笔记".into(),
            markdown: "中文正文🙂
"
            .repeat(800),
        },
    };
    let put = |token: &str, note: &Note| server.http.put(url.clone()).bearer_auth(token).json(note);
    let get = |token: &str| server.http.get(url.clone()).bearer_auth(token);
    assert_eq!(
        server.http.get(url.clone()).send().await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let saved = put(&first_user, &note).send().await.unwrap();
    assert_eq!(saved.status(), StatusCode::OK);
    assert_eq!(saved.json::<i64>().await.unwrap(), 1);
    let retry = put(&first_user, &note).send().await.unwrap();
    assert_eq!(retry.json::<i64>().await.unwrap(), 1);
    assert_eq!(
        get(&second_user).send().await.unwrap().status(),
        StatusCode::NOT_FOUND
    );

    let index = |token: &str, revision, vector: &[f32]| {
        server
            .http
            .put(server.url(&format!("/v1/notes/{id}/embedding")))
            .bearer_auth(token)
            .json(&json!({"revision": revision, "model": "test:v1", "vector": vector}))
    };
    let vector_search = |token: &str, model: &str, vector: &[f32]| {
        server
            .http
            .post(server.url("/v1/notes/search/vector"))
            .bearer_auth(token)
            .json(&json!({"model": model, "vector": vector}))
    };
    assert_eq!(
        index(&second_user, 1, &[1.0, 0.0])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        index(&first_user, 1, &[0.0, 0.0])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        index(&first_user, 1, &[3.0, 0.0])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NO_CONTENT
    );
    for (token, model, vector, count) in [
        (&first_user, "test:v1", &[1.0, 0.0][..], 1),
        (&first_user, "test:v2", &[1.0, 0.0][..], 0),
        (&first_user, "test:v1", &[1.0, 0.0, 0.0][..], 0),
        (&second_user, "test:v1", &[1.0, 0.0][..], 0),
    ] {
        let matches = vector_search(token, model, vector)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Vec<serde_json::Value>>()
            .await
            .unwrap();
        assert_eq!(matches.len(), count);
        if let Some(found) = matches.first() {
            assert_eq!(found["id"], id);
            assert!(found["distance"].as_f64().unwrap().abs() < 0.000_001);
        }
    }

    let updated = Note {
        revision: 1,
        text: NoteText {
            title: "新标题".into(),
            markdown: note.text.markdown.clone(),
        },
    };
    assert_eq!(
        put(&second_user, &updated).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        put(&first_user, &updated)
            .send()
            .await
            .unwrap()
            .json::<i64>()
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        put(&first_user, &note).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    let matches = vector_search(&first_user, "test:v1", &[1.0, 0.0])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Vec<serde_json::Value>>()
        .await
        .unwrap();
    assert!(matches.is_empty());
    assert_eq!(
        index(&first_user, 1, &[1.0, 0.0])
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    for (token, expected) in [(&first_user, 1), (&second_user, 0)] {
        let page = server
            .http
            .get(server.url("/v1/notes"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap();
        assert_eq!(page.headers()[header::CACHE_CONTROL], "no-store");
        let page = page.json::<NotePage>().await.unwrap();
        assert_eq!(page.total, Some(expected as u64));
        assert_eq!(page.notes.len(), expected);
        let search = |term: &str| {
            let mut url = server.url("/v1/notes");
            url.query_pairs_mut().append_pair("q", term);
            server.http.get(url).bearer_auth(token)
        };
        for (term, count) in [
            ("新标题", expected),
            ("中文正文", expected),
            ("中文笔记", 0),
        ] {
            let page = search(term)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json::<NotePage>()
                .await
                .unwrap();
            assert_eq!(page.notes.len(), count, "search: {term}");
            assert_eq!(page.total, None);
        }
        if let Some(head) = page.notes.first() {
            assert_eq!(head.id, id);
            assert_eq!(head.title, "新标题");
        }
    }
    drop(server);
    let db = open(path.to_str().unwrap()).await.unwrap();
    let server = TestServer::start(db, Url::parse(GATEWAY).unwrap()).await;
    let result = server
        .http
        .get(server.url(&format!("/v1/notes/{id}")))
        .bearer_auth(&first_user)
        .send()
        .await
        .unwrap()
        .json::<Note>()
        .await
        .unwrap();
    assert_eq!(result.revision, 2);
    assert_eq!(result.text.title, updated.text.title);
    assert_eq!(result.text.markdown, updated.text.markdown);

    let url = server.url(&format!("/v1/notes/{id}"));
    let delete = |token: &str, revision: i64| {
        let mut url = url.clone();
        url.query_pairs_mut()
            .append_pair("revision", &revision.to_string());
        server.http.delete(url).bearer_auth(token)
    };
    for (token, revision, status) in [
        (&first_user, 0, StatusCode::BAD_REQUEST),
        (&second_user, 2, StatusCode::NO_CONTENT),
        (&first_user, 1, StatusCode::CONFLICT),
        (&first_user, 2, StatusCode::NO_CONTENT),
        (&first_user, 2, StatusCode::NO_CONTENT),
    ] {
        assert_eq!(
            delete(token, revision).send().await.unwrap().status(),
            status
        );
    }
    assert_eq!(
        server
            .http
            .get(url)
            .bearer_auth(&first_user)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    for search in ["", "中文正文"] {
        let mut url = server.url("/v1/notes");
        url.query_pairs_mut().append_pair("q", search);
        let page = server
            .http
            .get(url)
            .bearer_auth(&first_user)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<NotePage>()
            .await
            .unwrap();
        assert!(page.notes.is_empty());
        assert_eq!(page.total, search.is_empty().then_some(0));
    }
}

#[tokio::test]
async fn quic_checks_certificate_session_and_egress_and_closes_at_logout() {
    use quinn::Endpoint;
    use rustls::{RootCertStore, pki_types::PrivateKeyDer};
    use workspace_protocol as wire;

    let mut db = open(":memory:").await.unwrap();
    migrate(&mut db).await.unwrap();
    db.execute("INSERT INTO users VALUES (42, 'octocat')", ())
        .await
        .unwrap();
    let token = "a".repeat(wire::TOKEN_LEN);
    let expired = "b".repeat(wire::TOKEN_LEN);
    for (value, expires) in [(&token, now() + 300), (&expired, now() - 1)] {
        db.execute(
            "INSERT INTO sessions VALUES (?1, 42, ?2)",
            params![digest(value), expires],
        )
        .await
        .unwrap();
    }
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let der = cert.cert.der().clone();
    let key = PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
    let tls = tunnel::tls_config(vec![der.clone()], key).unwrap();
    let endpoint = tunnel::bind_quic("127.0.0.1:0".parse().unwrap(), tls).unwrap();
    let address = endpoint.local_addr().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let mut app = App::new(db, origin.clone(), Url::parse(GATEWAY).unwrap()).unwrap();
    app.tunnel_config = Some(wire::TunnelConfig {
        version: wire::VERSION,
        endpoint: address.to_string(),
        server_name: "localhost".into(),
        trust_pem: Some(cert.cert.pem()),
    });
    let app = Arc::new(app);
    let http_task = serve(listener, app.clone().routes()).await;
    let quic_task = tokio::spawn(tunnel::serve(endpoint, app.clone(), None));
    let config_url = origin.join("/v1/tunnel/config").unwrap();
    assert_eq!(
        app.http
            .get(config_url.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let config: wire::TunnelConfig = app
        .http
        .get(config_url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(config.endpoint, address.to_string());
    let profile: Value = app
        .http
        .get(origin.join("/v1/me").unwrap())
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(profile["id"], 42);
    assert_eq!(profile["tunnel"], json!(config));
    assert_eq!(config.trust_pem.as_deref(), Some(cert.cert.pem().as_str()));

    let mut roots = RootCertStore::empty();
    roots.add(der).unwrap();
    let mut client = Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
    client.set_default_client_config(
        quinn::ClientConfig::with_root_certificates(Arc::new(roots)).unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        assert!(
            client
                .connect(address, "wrong.invalid")
                .unwrap()
                .await
                .is_err()
        );
        let unauthenticated = client.connect(address, "localhost").unwrap().await.unwrap();
        let (mut send, mut recv) = unauthenticated.open_bi().await.unwrap();
        send.write_all(b"\0\x0c127.0.0.1:80").await.unwrap();
        send.finish().unwrap();
        assert!(recv.read_to_end(32).await.is_err());
        for invalid in [&expired, &"c".repeat(wire::TOKEN_LEN)] {
            assert_eq!(quic_auth(&client, address, invalid).await.1, wire::REJECTED);
        }
        let (connection, result) = quic_auth(&client, address, &token).await;
        assert_eq!(result, wire::OK);
        for target in [
            "127.0.0.1:80",
            "169.254.169.254:80",
            "8.8.8.8:22",
            "[::ffff:127.0.0.1]:443",
        ] {
            let (mut send, mut recv) = connection.open_bi().await.unwrap();
            send.write_all(&(target.len() as u16).to_be_bytes())
                .await
                .unwrap();
            send.write_all(target.as_bytes()).await.unwrap();
            send.finish().unwrap();
            let mut ack = [0];
            recv.read_exact(&mut ack).await.unwrap();
            assert_eq!(ack, [wire::REJECTED]);
        }
        let attempts = (0..8)
            .map(|_| {
                let client = client.clone();
                let token = token.clone();
                tokio::spawn(async move { racing_quic_auth(&client, address, &token).await })
            })
            .collect::<Vec<_>>();
        let response = app
            .http
            .post(origin.join("/v1/auth/logout").unwrap())
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
        connection.closed().await;
        for attempt in attempts {
            if let Ok(Ok((attempt, wire::OK))) = attempt.await {
                tokio::time::timeout(Duration::from_secs(1), attempt.closed())
                    .await
                    .unwrap();
            }
        }
        assert_eq!(quic_auth(&client, address, &token).await.1, wire::REJECTED);
    })
    .await
    .unwrap();
    quic_task.abort();
    http_task.abort();
}

async fn racing_quic_auth(
    client: &quinn::Endpoint,
    address: std::net::SocketAddr,
    token: &str,
) -> anyhow::Result<(quinn::Connection, u8)> {
    let connection = client.connect(address, "localhost")?.await?;
    let (mut send, mut recv) = connection.open_bi().await?;
    send.write_all(&[workspace_protocol::VERSION]).await?;
    send.write_all(token.as_bytes()).await?;
    send.finish()?;
    let mut status = [0];
    recv.read_exact(&mut status).await?;
    Ok((connection, status[0]))
}

async fn quic_auth(
    client: &quinn::Endpoint,
    address: std::net::SocketAddr,
    token: &str,
) -> (quinn::Connection, u8) {
    let connection = client.connect(address, "localhost").unwrap().await.unwrap();
    let (mut send, mut recv) = connection.open_bi().await.unwrap();
    send.write_all(&[workspace_protocol::VERSION])
        .await
        .unwrap();
    send.write_all(token.as_bytes()).await.unwrap();
    send.finish().unwrap();
    let mut status = [0];
    recv.read_exact(&mut status).await.unwrap();
    (connection, status[0])
}

mod xray {
    use super::*;
    use rustls::{RootCertStore, pki_types::ServerName};
    use std::net::SocketAddr;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };
    use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};
    use workspace_protocol as wire;

    fn settings(address: &str) -> tunnel::Settings {
        toml::from_str(&format!(
            r#"
            listen = "127.0.0.1:0"
            endpoint = "localhost:4433"
            server_name = "localhost"
            certificate = "cert.pem"
            private_key = "key.pem"
            {address}
            "#
        ))
        .unwrap()
    }

    async fn setup() -> (TestServer, TcpListener, TlsAcceptor, TlsConnector) {
        let mut db = open(":memory:").await.unwrap();
        migrate(&mut db).await.unwrap();
        db.execute(
            "INSERT INTO users VALUES (42, 'octocat'), (43, 'another')",
            (),
        )
        .await
        .unwrap();
        for (char, user, expires) in [
            ('a', 42, now() + 300),
            ('b', 42, now() + 300),
            ('c', 42, now() - 1),
            ('d', 43, now() + 300),
        ] {
            db.execute(
                "INSERT INTO sessions VALUES (?1, ?2, ?3)",
                params![digest(&token(char)), user, expires],
            )
            .await
            .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(dir.path().join("cert.pem"), cert.cert.pem()).unwrap();
        std::fs::write(dir.path().join("key.pem"), cert.signing_key.serialize_pem()).unwrap();
        let (_, xray, info) = settings(r#"xray_listen = "127.0.0.1:0""#)
            .bind(dir.path())
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            json!({
                "version": wire::VERSION, "endpoint": "localhost:4433", "server_name": "localhost"
            })
        );
        assert!(settings("").bind(dir.path()).await.unwrap().1.is_none());
        let (listener, acceptor) = xray.unwrap();
        let mut roots = RootCertStore::empty();
        roots.add(cert.cert.der().clone()).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let server = TestServer::start(db, Url::parse("http://127.0.0.1:1/").unwrap()).await;
        (
            server,
            listener,
            acceptor,
            TlsConnector::from(Arc::new(client)),
        )
    }

    fn token(char: char) -> String {
        char.to_string().repeat(wire::TOKEN_LEN)
    }

    async fn authenticate(
        client: &TlsConnector,
        address: SocketAddr,
        version: u8,
        token: char,
    ) -> (TlsStream<TcpStream>, u8) {
        let socket = TcpStream::connect(address).await.unwrap();
        let mut stream = client
            .connect(ServerName::try_from("localhost").unwrap(), socket)
            .await
            .unwrap();
        stream.write_u8(version).await.unwrap();
        stream
            .write_all(self::token(token).as_bytes())
            .await
            .unwrap();
        stream.flush().await.unwrap();
        let status = stream.read_u8().await.unwrap();
        (stream, status)
    }

    async fn target(stream: &mut TlsStream<TcpStream>, authority: &str) -> u8 {
        stream
            .write_u16(authority.len().try_into().unwrap())
            .await
            .unwrap();
        stream.write_all(authority.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
        stream.read_u8().await.unwrap()
    }

    async fn logout(server: &TestServer, char: char) {
        assert_eq!(
            server
                .http
                .post(server.url("/v1/auth/logout"))
                .bearer_auth(token(char))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NO_CONTENT,
        );
    }

    async fn assert_closed(stream: &mut TlsStream<TcpStream>) {
        assert!(matches!(
            timeout(Duration::from_secs(1), stream.read(&mut [0]))
                .await
                .unwrap(),
            Ok(0) | Err(_),
        ));
    }

    #[tokio::test]
    async fn xray_listen_rejects_non_loopback_addresses() {
        for address in ["0.0.0.0:0", "[::]:0", "192.0.2.1:443", "[2001:db8::1]:443"] {
            let error = settings(&format!("xray_listen = {address:?}"))
                .bind(Path::new(""))
                .await
                .err()
                .unwrap();
            assert_eq!(
                error.to_string(),
                "tunnel.xray_listen must use a loopback address"
            );
        }
    }

    #[tokio::test]
    async fn xray_checks_tls_auth_and_egress_and_accepts_health_checks() {
        let (server, listener, acceptor, client) = setup().await;
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(tunnel::serve_xray(
            listener,
            acceptor,
            server.app.clone(),
            None,
        ));
        timeout(Duration::from_secs(5), async {
            assert!(
                client
                    .connect(
                        ServerName::try_from("wrong.invalid").unwrap(),
                        TcpStream::connect(address).await.unwrap()
                    )
                    .await
                    .is_err()
            );
            for (version, token) in [
                (0, 'a'),
                (wire::VERSION, '!'),
                (wire::VERSION, 'c'),
                (wire::VERSION, 'e'),
            ] {
                assert_eq!(
                    authenticate(&client, address, version, token).await.1,
                    wire::REJECTED
                );
            }
            let (health, status) = authenticate(&client, address, wire::VERSION, 'a').await;
            assert_eq!(status, wire::OK);
            drop(health);
            for authority in ["127.0.0.1:80", "[::1]:80", "[::ffff:127.0.0.1]:443"] {
                let (mut stream, status) = authenticate(&client, address, wire::VERSION, 'a').await;
                assert_eq!(status, wire::OK);
                assert_eq!(target(&mut stream, authority).await, wire::REJECTED);
                assert_closed(&mut stream).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        server.task.abort();
    }

    #[tokio::test]
    async fn xray_limits_pending_streams_per_user_and_revokes_only_the_logged_out_token() {
        let (server, listener, acceptor, client) = setup().await;
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(tunnel::serve_xray(
            listener,
            acceptor,
            server.app.clone(),
            None,
        ));
        timeout(Duration::from_secs(8), async {
            let (mut same_user, status) = authenticate(&client, address, wire::VERSION, 'b').await;
            assert_eq!(status, wire::OK);
            let mut pending = Vec::new();
            for _ in 0..127 {
                let (stream, status) = authenticate(&client, address, wire::VERSION, 'a').await;
                assert_eq!(status, wire::OK);
                pending.push(stream);
            }
            assert_eq!(
                authenticate(&client, address, wire::VERSION, 'b').await.1,
                wire::UNAVAILABLE
            );
            let (mut other_user, status) = authenticate(&client, address, wire::VERSION, 'd').await;
            assert_eq!(status, wire::OK);
            // Leave one connection mid-target while the others wait for the target length.
            pending[0].write_all(b"\0\x0c12").await.unwrap();
            pending[0].flush().await.unwrap();
            logout(&server, 'a').await;
            for stream in &mut pending {
                assert_closed(stream).await;
            }
            assert_eq!(
                authenticate(&client, address, wire::VERSION, 'a').await.1,
                wire::REJECTED
            );
            assert_eq!(
                authenticate(&client, address, wire::VERSION, 'b').await.1,
                wire::OK
            );
            for stream in [&mut other_user, &mut same_user] {
                assert_eq!(target(stream, "127.0.0.1:80").await, wire::REJECTED);
            }
        })
        .await
        .unwrap();
        task.abort();
        server.task.abort();
    }

    #[tokio::test]
    async fn xray_relays_one_stream_with_he_source_and_cancels_it_at_logout() {
        let (server, listener, acceptor, client) = setup().await;
        let address = listener.local_addr().unwrap();
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_address = upstream.local_addr().unwrap();
        let config = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            config.path(),
            "ipv6_prefix = '2001:470:abcd::1/128'\n[server]\nauth-token = 'test-secret'",
        )
        .unwrap();
        let pool = Arc::new(tunnel::SourcePool::load(config.path()).unwrap());
        let app = server.app.clone();
        let task = tokio::spawn(async move {
            for _ in 0..4 {
                let (socket, peer) = listener.accept().await.unwrap();
                let mut stream = acceptor.accept(socket).await.unwrap();
                tunnel::xray_session(
                    &mut stream,
                    peer,
                    &app,
                    Some(pool.clone()),
                    async |addresses, source| {
                        assert_eq!(addresses, &["[2606:4700::1111]:443".parse().unwrap()]);
                        assert_eq!(source, Some("2001:470:abcd::1".parse().unwrap()));
                        TcpStream::connect(upstream_address).await
                    },
                )
                .await
                .unwrap();
            }
        });
        timeout(Duration::from_secs(5), async {
            let (health, status) = authenticate(&client, address, wire::VERSION, 'a').await;
            assert_eq!(status, wire::OK);
            drop(health);
            for authority in ["[2001:470:abcd::1]:443", "[2606:4700::1111]:22"] {
                let (mut stream, status) = authenticate(&client, address, wire::VERSION, 'a').await;
                assert_eq!(status, wire::OK);
                assert_eq!(target(&mut stream, authority).await, wire::REJECTED);
            }
            let (mut stream, status) = authenticate(&client, address, wire::VERSION, 'a').await;
            assert_eq!(status, wire::OK);
            assert_eq!(target(&mut stream, "[2606:4700::1111]:443").await, wire::OK);
            let (mut upstream, _) = upstream.accept().await.unwrap();
            stream.write_all(b"ping").await.unwrap();
            stream.flush().await.unwrap();
            let mut data = [0; 4];
            upstream.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"ping");
            upstream.write_all(b"pong").await.unwrap();
            stream.read_exact(&mut data).await.unwrap();
            assert_eq!(&data, b"pong");
            logout(&server, 'a').await;
            assert_closed(&mut stream).await;
            assert_eq!(upstream.read(&mut data).await.unwrap(), 0);
            task.await.unwrap();
        })
        .await
        .unwrap();
        server.task.abort();
    }

    #[tokio::test]
    async fn xray_closes_authenticated_stream_at_expiry() {
        let (server, listener, acceptor, client) = setup().await;
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(tunnel::serve_xray(
            listener,
            acceptor,
            server.app.clone(),
            None,
        ));
        server
            .app
            .db
            .lock()
            .await
            .execute(
                "UPDATE sessions SET expires_at = ?1 WHERE token_hash = ?2",
                params![now() + 2, digest(&token('a'))],
            )
            .await
            .unwrap();
        timeout(Duration::from_secs(4), async {
            let (mut stream, status) = authenticate(&client, address, wire::VERSION, 'a').await;
            assert_eq!(status, wire::OK);
            assert!(matches!(stream.read(&mut [0]).await, Ok(0) | Err(_)));
            assert_eq!(
                authenticate(&client, address, wire::VERSION, 'a').await.1,
                wire::REJECTED
            );
        })
        .await
        .unwrap();
        task.abort();
        server.task.abort();
    }
}

#[test]
fn public_origin_requires_https_except_on_loopback() {
    assert!(public_origin("http://127.0.0.1:8080").is_ok());
    assert!(public_origin("https://workspace.example.org").is_ok());
    for invalid in [
        "http://workspace.example.org",
        "https://workspace.example.org/path",
        "https://user@workspace.example.org",
    ] {
        assert!(public_origin(invalid).is_err());
    }
}
