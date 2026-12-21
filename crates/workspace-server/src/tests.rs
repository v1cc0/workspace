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
        "INSERT INTO notes (github_user_id, id, title, markdown, revision, updated_at) VALUES (42, 'id', ?1, 'private', 1, 0)",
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
async fn mdx_format_survives_migration_legacy_put_retry_and_restart() {
    use workspace_protocol::{Note, NoteFormat, NotePage};

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.db");
    let mut db = open(path.to_str().unwrap()).await.unwrap();
    for sql in [
        include_str!("schema.sql"),
        include_str!("notes.sql"),
        include_str!("note_search.sql"),
    ] {
        db.execute_batch(sql).await.unwrap();
    }
    db.execute("INSERT INTO users VALUES (42, 'octocat')", ())
        .await
        .unwrap();
    let token = random_token().unwrap();
    db.execute(
        "INSERT INTO sessions VALUES (?1, 42, ?2)",
        params![digest(&token), now() + 300],
    )
    .await
    .unwrap();
    let old_id = random_token().unwrap();
    db.execute(
        "INSERT INTO notes VALUES (42, ?1, 'old', '# Existing', 1, 0)",
        [old_id.as_str()],
    )
    .await
    .unwrap();
    migrate(&mut db).await.unwrap();
    let id = random_token().unwrap();
    let markdown_id = random_token().unwrap();
    let source = "# 你好🙂\n\n<Badge text={\"你好\"} />";
    let server = TestServer::start(db, Url::parse(GATEWAY).unwrap()).await;
    let get = |id| {
        server
            .http
            .get(server.url(&format!("/v1/notes/{id}")))
            .bearer_auth(&token)
    };
    let put = |id, payload: Value| {
        server
            .http
            .put(server.url(&format!("/v1/notes/{id}")))
            .bearer_auth(&token)
            .json(&payload)
    };
    let old = get(&old_id)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Note>()
        .await
        .unwrap();
    assert_eq!(old.text.format, NoteFormat::Markdown);
    for (suffix, total) in [("", Some(1)), ("?q=Existing", None)] {
        let page = server
            .http
            .get(server.url(&format!("/v1/notes{suffix}")))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<NotePage>()
            .await
            .unwrap();
        assert_eq!(page.total, total);
        assert_eq!(page.notes.len(), 1);
        assert_eq!(page.notes[0].id, old_id);
    }
    let legacy_edit = format!("{source}\n\n旧客户端更新");
    for (target, payload, revision) in [
        (
            &markdown_id,
            json!({"revision": 0, "title": "Legacy", "markdown": "# New"}),
            1,
        ),
        (
            &id,
            json!({"revision": 0, "title": "MDX", "markdown": source, "format": "mdx"}),
            1,
        ),
        (
            &id,
            json!({"revision": 1, "title": "旧客户端更新 🙂", "markdown": legacy_edit}),
            2,
        ),
    ] {
        for _ in 0..2 {
            assert_eq!(
                put(target, payload.clone())
                    .send()
                    .await
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json::<i64>()
                    .await
                    .unwrap(),
                revision
            );
        }
    }
    assert_eq!(
        get(&markdown_id)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json::<Note>()
            .await
            .unwrap()
            .text
            .format,
        NoteFormat::Markdown
    );
    let wrong_format = json!({
        "revision": 1, "title": "旧客户端更新 🙂", "markdown": legacy_edit, "format": "markdown",
    });
    assert_eq!(
        put(&id, wrong_format).send().await.unwrap().status(),
        StatusCode::CONFLICT
    );
    drop(server);
    let db = open(path.to_str().unwrap()).await.unwrap();
    let server = TestServer::start(db, Url::parse(GATEWAY).unwrap()).await;
    let note = server
        .http
        .get(server.url(&format!("/v1/notes/{id}")))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json::<Note>()
        .await
        .unwrap();
    assert_eq!(note.revision, 2);
    assert_eq!(note.text.title, "旧客户端更新 🙂");
    assert_eq!(note.text.markdown, legacy_edit);
    assert_eq!(note.text.format, NoteFormat::Mdx);
}

#[tokio::test]
async fn notes_upgrade_and_persist_per_account_without_overwriting_newer_edits() {
    use workspace_protocol::{Note, NoteFormat, NotePage, NoteText};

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
            format: NoteFormat::Markdown,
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
            format: NoteFormat::Markdown,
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

mod xray {
    use super::*;
    use rustls::{
        RootCertStore,
        pki_types::{CertificateDer, ServerName, pem::PemObject},
    };
    use std::net::SocketAddr;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpStream,
        time::timeout,
    };
    use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};
    use workspace_protocol as wire;

    fn settings(listen: &str, endpoint: &str) -> String {
        format!(
            r#"
            listen = {listen:?}
            endpoint = {endpoint:?}
            server_name = "localhost"
            certificate = "cert.pem"
            private_key = "key.pem"
            trust_certificate = "cert.pem"
            [accounts."42"]
            hysteria_address = "2001:470:c:eba::11"
            hysteria_port = 65443
            hysteria_auth = "fixture-account-a"
            xhttp_port = 443
            xhttp_path = "/workspace/"
            vless_id = "27848739-7e62-4138-9fd3-098a63964b6b"
            [accounts."43"]
            hysteria_address = "2001:470:c:eba::11"
            hysteria_port = 65443
            hysteria_auth = "fixture-account-b"
            xhttp_port = 443
            xhttp_path = "/workspace/"
            vless_id = "27848739-7e62-4138-9fd3-098a63964b6c"
            "#
        )
    }

    async fn setup() -> (TestServer, TcpListener, TlsAcceptor, TlsConnector) {
        let mut db = open(":memory:").await.unwrap();
        migrate(&mut db).await.unwrap();
        db.execute(
            "INSERT INTO users VALUES (42, 'octocat'), (43, 'another'), (44, 'unassigned')",
            (),
        )
        .await
        .unwrap();
        for (char, user, expires) in [
            ('a', 42, now() + 300),
            ('b', 42, now() + 300),
            ('c', 42, now() - 1),
            ('d', 43, now() + 300),
            ('f', 44, now() + 300),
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
        let port = TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut settings: tunnel::Settings = toml::from_str(&settings(
            &format!("127.0.0.1:{port}"),
            "cloud.ws.studiov.top",
        ))
        .unwrap();
        let accounts = settings.take_accounts().unwrap();
        let (listener, acceptor, info) = settings.bind(dir.path()).await.unwrap();
        let mut roots = RootCertStore::empty();
        let trusted =
            CertificateDer::from_pem_slice(info.trust_pem.as_ref().unwrap().as_bytes()).unwrap();
        assert_eq!(&trusted, cert.cert.der());
        roots.add(trusted).unwrap();
        let client = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = Url::parse(&format!("http://{}/", http.local_addr().unwrap())).unwrap();
        let mut app = App::new(db, origin, Url::parse(GATEWAY).unwrap()).unwrap();
        app.tunnel_config = Some(info);
        app.tunnel_accounts = accounts;
        let app = Arc::new(app);
        let server = TestServer {
            task: serve(http, app.clone().routes()).await,
            http: app.http.clone(),
            app,
        };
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
    async fn tunnel_settings_require_ipv4_localhost_and_a_nonzero_port() {
        for listen in [
            "0.0.0.0:9443",
            "127.0.0.2:9443",
            "[::1]:9443",
            "127.0.0.1:0",
        ] {
            let settings: tunnel::Settings =
                toml::from_str(&settings(listen, "cloud.ws.studiov.top")).unwrap();
            assert_eq!(
                settings
                    .bind(Path::new(""))
                    .await
                    .err()
                    .unwrap()
                    .to_string(),
                "tunnel.listen must use 127.0.0.1 with a nonzero TCP port",
                "{listen}"
            );
        }
        let legacy =
            settings("127.0.0.1:9443", "cloud.ws.studiov.top") + "\nxray_listen = '127.0.0.1:9444'";
        assert!(toml::from_str::<tunnel::Settings>(&legacy).is_err());
    }

    #[tokio::test]
    async fn tunnel_settings_require_a_dns_hostname_without_a_port() {
        for endpoint in [
            "",
            "cloud.ws.studiov.top:443",
            "https://cloud.ws.studiov.top",
            "cloud.ws.studiov.top/path",
            "cloud..studiov.top",
            "cloud.ws.studiov.top.",
            "cloud_ws.studiov.top",
            "-cloud.ws.studiov.top",
            "cloud-.ws.studiov.top",
            "127.0.0.1",
            "0x7f000001",
            "[::1]",
            "clöud.ws.studiov.top",
            &format!("{}.example.org", "a".repeat(64)),
            &["a".repeat(63).as_str(); 4].join("."),
        ] {
            let settings: tunnel::Settings =
                toml::from_str(&settings("127.0.0.1:9443", endpoint)).unwrap();
            assert_eq!(
                settings
                    .bind(Path::new(""))
                    .await
                    .err()
                    .unwrap()
                    .to_string(),
                "tunnel.endpoint must be a DNS hostname without a port",
                "{endpoint}"
            );
        }
    }

    #[test]
    fn account_grants_reject_shared_credentials_and_invalid_addresses() {
        let config = settings("127.0.0.1:9443", "cloud.ws.studiov.top");
        for (from, to) in [
            ("fixture-account-b", "fixture-account-a"),
            ("098a63964b6c", "098a63964b6b"),
            ("2001:470:c:eba::11", "::1"),
        ] {
            let mut parsed: tunnel::Settings = toml::from_str(&config.replace(from, to)).unwrap();
            assert!(parsed.take_accounts().is_err());
        }
    }

    #[tokio::test]
    async fn tunnel_config_requires_a_session_and_advertises_the_bound_gateway() {
        let (server, listener, _, _) = setup().await;
        let url = server.url("/v1/tunnel/config");
        for request in [
            server.http.get(url.clone()),
            server.http.get(url.clone()).bearer_auth(token('c')),
        ] {
            assert_eq!(
                request.send().await.unwrap().status(),
                StatusCode::UNAUTHORIZED
            );
        }
        for (char, expected) in [('a', "fixture-account-a"), ('d', "fixture-account-b")] {
            let response = server
                .http
                .get(url.clone())
                .bearer_auth(token(char))
                .send()
                .await
                .unwrap();
            assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
            let profile: wire::CloudProfile =
                response.error_for_status().unwrap().json().await.unwrap();
            assert!(profile.valid());
            assert_eq!(profile.hysteria_auth, expected);
        }
        assert_eq!(
            server
                .http
                .get(url.clone())
                .bearer_auth(token('f'))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let disabled: Value = server
            .http
            .get(server.url("/v1/me"))
            .bearer_auth(token('f'))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(disabled["id"], 44);
        assert!(disabled.get("tunnel").is_none());
        let profile: Value = server
            .http
            .get(server.url("/v1/me"))
            .bearer_auth(token('a'))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(profile["id"], 42);
        assert_eq!(
            profile["tunnel"],
            json!({
                "version":wire::VERSION,"endpoint":"cloud.ws.studiov.top", "server_name":"localhost",
                "trust_pem":server.app.tunnel_config.as_ref().unwrap().trust_pem,
                "gateway_port":listener.local_addr().unwrap().port(),
            })
        );
        logout(&server, 'a').await;
        assert_eq!(
            server
                .http
                .get(url)
                .bearer_auth(token('a'))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        server.task.abort();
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
                (1, 'a'),
                (wire::VERSION, '!'),
                (wire::VERSION, 'c'),
                (wire::VERSION, 'e'),
                (wire::VERSION, 'f'),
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
