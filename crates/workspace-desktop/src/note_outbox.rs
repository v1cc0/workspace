use std::{
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use turso::{Builder, Connection, EncryptionOpts, params, transaction::TransactionBehavior};
use workspace_protocol::{NOTE_PAGE_SIZE, Note, NoteHead, NotePage, NoteText};

use crate::{
    config, note_file,
    session::{Api, Error},
};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
pub(crate) enum State {
    #[default]
    Draft,
    Import,
    Synced,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Draft {
    pub id: String,
    pub revision: i64,
    pub pending: Option<NoteText>,
    pub latest: NoteText,
    #[serde(default)]
    pub state: State,
}

impl Draft {
    pub fn synced(id: String, revision: i64, latest: NoteText) -> Self {
        Self {
            id,
            revision,
            pending: None,
            latest,
            state: State::Synced,
        }
    }
}

#[derive(Clone)]
pub(crate) struct Outbox(Arc<Database>);

struct Database {
    connection: Mutex<Connection>,
    _lock: File,
}

impl Outbox {
    pub async fn open(api: &Api, user: i64) -> Result<Self, Error> {
        let scope = api.notes_scope(user);
        let name = format!("{scope}.db");
        let directory = config::config_dir().ok_or(Error::LocalNotes)?.join("notes");
        let legacy = legacy_dir().map(|directory| directory.join(&name));
        fs::create_dir_all(&directory).map_err(|_| Error::LocalNotes)?;
        let db = directory.join(name);
        let lock = Self::lock(&db)?;
        let exists = |path: &Path| path.try_exists().map_err(|_| Error::LocalNotes);
        let legacy = match legacy {
            Some(path) if exists(&path)? => Some(path),
            _ => None,
        };
        let key = api
            .notes_key(scope, !exists(&db)? && legacy.is_none())
            .await?;
        let store = Self::open_locked(&db, key, lock).await?;
        store.migrate(legacy.as_deref(), key).await?;
        Ok(store)
    }

    async fn migrate(&self, legacy: Option<&Path>, key: [u8; 32]) -> Result<(), Error> {
        let mut conn = self.0.connection.lock().await;
        let mut rows = conn
            .query("PRAGMA user_version", ())
            .await
            .map_err(|_| Error::LocalNotes)?;
        let version: i64 = rows
            .next()
            .await
            .map_err(|_| Error::LocalNotes)?
            .ok_or(Error::LocalNotes)?
            .get(0)
            .map_err(|_| Error::LocalNotes)?;
        drop(rows);
        if version >= 1 {
            return Ok(());
        }
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Concurrent)
            .await
            .map_err(|_| Error::LocalNotes)?;
        if let Some(path) = legacy {
            let old = Self::open_locked(path, key, Self::lock(path)?).await?;
            let old = old.0.connection.lock().await;
            let mut drafts = old
                .query("SELECT draft FROM drafts ORDER BY rowid", ())
                .await
                .map_err(|_| Error::LocalNotes)?;
            while let Some(row) = drafts.next().await.map_err(|_| Error::LocalNotes)? {
                let json: String = row.get(0).map_err(|_| Error::LocalNotes)?;
                let draft = decode(&json)?;
                tx.execute(
                    "INSERT OR IGNORE INTO drafts (id, draft) VALUES (?1, ?2)",
                    params![draft.id, json],
                )
                .await
                .map_err(|_| Error::LocalNotes)?;
            }
        }
        tx.execute("PRAGMA user_version = 1", ())
            .await
            .map_err(|_| Error::LocalNotes)?;
        tx.commit().await.map_err(|_| Error::LocalNotes)
    }

    fn lock(path: &Path) -> Result<File, Error> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options
            .open(path.with_extension("lock"))
            .map_err(|_| Error::LocalNotes)?;
        // Use the same owner for key creation and database writes.
        lock.try_lock().map_err(|_| Error::LocalNotes)?;
        Ok(lock)
    }

    async fn open_locked(path: &Path, key: [u8; 32], lock: File) -> Result<Self, Error> {
        let conn = Builder::new_local(path.to_str().ok_or(Error::LocalNotes)?)
            .experimental_encryption(true)
            .with_encryption(EncryptionOpts {
                cipher: "aegis256".into(),
                hexkey: key.iter().map(|byte| format!("{byte:02x}")).collect(),
            })
            .build()
            .await
            .and_then(|db| db.connect())
            .map_err(|_| Error::LocalNotes)?;
        conn.execute("PRAGMA synchronous = FULL", ())
            .await
            .map_err(|_| Error::LocalNotes)?;
        let mut mode = conn
            .query("PRAGMA journal_mode = mvcc", ())
            .await
            .map_err(|_| Error::LocalNotes)?;
        let row = mode
            .next()
            .await
            .map_err(|_| Error::LocalNotes)?
            .ok_or(Error::LocalNotes)?;
        if row.get::<String>(0).map_err(|_| Error::LocalNotes)? != "mvcc" {
            return Err(Error::LocalNotes);
        }
        drop(mode);
        conn.execute(
            "CREATE TABLE IF NOT EXISTS drafts (id TEXT PRIMARY KEY NOT NULL, draft TEXT NOT NULL)",
            (),
        )
        .await
        .map_err(|_| Error::LocalNotes)?;
        Ok(Self(Arc::new(Database {
            connection: Mutex::new(conn),
            _lock: lock,
        })))
    }

    pub async fn save(&self, draft: Draft) -> Result<(), Error> {
        let json = serde_json::to_string(&draft).map_err(|_| Error::LocalNotes)?;
        let mut conn = self.0.connection.lock().await;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Concurrent)
            .await
            .map_err(|_| Error::LocalNotes)?;
        tx.execute(
            "INSERT OR REPLACE INTO drafts (id, draft) VALUES (?1, ?2)",
            params![draft.id, json],
        )
        .await
        .map_err(|_| Error::LocalNotes)?;
        tx.commit().await.map_err(|_| Error::LocalNotes)
    }

    pub async fn delete(&self, id: String) -> Result<(), Error> {
        self.0
            .connection
            .lock()
            .await
            .execute("DELETE FROM drafts WHERE id = ?1", [id])
            .await
            .map_err(|_| Error::LocalNotes)?;
        Ok(())
    }

    pub async fn latest(&self, except: String) -> Result<Option<Draft>, Error> {
        self.read(
            "SELECT draft FROM drafts WHERE id != ?1 AND json_extract(draft, '$.state') IS NOT 'Synced' ORDER BY rowid DESC LIMIT 1",
            except,
        )
        .await
    }

    pub async fn find(&self, id: String) -> Result<Option<Draft>, Error> {
        self.read("SELECT draft FROM drafts WHERE id = ?1", id)
            .await
    }

    async fn read(&self, sql: &str, id: String) -> Result<Option<Draft>, Error> {
        let conn = self.0.connection.lock().await;
        let mut rows = conn.query(sql, [id]).await.map_err(|_| Error::LocalNotes)?;
        let Some(row) = rows.next().await.map_err(|_| Error::LocalNotes)? else {
            return Ok(None);
        };
        decode(&row.get::<String>(0).map_err(|_| Error::LocalNotes)?).map(Some)
    }

    pub async fn sync_import(&self, api: &Api, token: &str, except: String) -> Result<bool, Error> {
        let Some(mut draft) = self.next_import(except).await? else {
            return Ok(false);
        };
        let note = Note {
            revision: draft.revision,
            text: draft
                .pending
                .clone()
                .unwrap_or_else(|| draft.latest.clone()),
        };
        match api.save_note(token, &draft.id, &note).await {
            Ok(revision) => {
                draft.revision = revision;
                draft.pending = None;
                if draft.latest == note.text {
                    draft.state = State::Synced;
                }
                self.save(draft).await?;
            }
            Err(Error::NoteConflict) => {
                // Keep the local note available for manual conflict resolution.
                draft.state = State::Draft;
                self.save(draft).await?;
                return Err(Error::NoteConflict);
            }
            Err(error) => return Err(error),
        }
        Ok(true)
    }

    async fn next_import(&self, except: String) -> Result<Option<Draft>, Error> {
        self.read(
            "SELECT draft FROM drafts WHERE id != ?1 AND json_extract(draft, '$.state') = 'Import' ORDER BY rowid LIMIT 1",
            except,
        ).await
    }

    pub async fn notes(&self, page: u32, search: &str) -> Result<NotePage, Error> {
        let conn = self.0.connection.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, json_extract(draft, '$.latest.title') AS title FROM drafts
             WHERE instr(lower(title), lower(?1)) > 0
                OR instr(lower(json_extract(draft, '$.latest.markdown')), lower(?1)) > 0
             ORDER BY rowid DESC LIMIT ?2 OFFSET ?3",
                params![
                    search.trim(),
                    i64::from(NOTE_PAGE_SIZE + 1),
                    i64::from(page) * i64::from(NOTE_PAGE_SIZE)
                ],
            )
            .await
            .map_err(|_| Error::LocalNotes)?;
        let mut notes = Vec::new();
        while let Some(row) = rows.next().await.map_err(|_| Error::LocalNotes)? {
            notes.push(NoteHead {
                id: row.get(0).map_err(|_| Error::LocalNotes)?,
                title: row.get(1).map_err(|_| Error::LocalNotes)?,
            });
        }
        let more = notes.len() > NOTE_PAGE_SIZE as usize;
        notes.truncate(NOTE_PAGE_SIZE as usize);
        Ok(NotePage {
            notes,
            more,
            total: None,
        })
    }

    pub async fn import(&self, path: PathBuf) -> Result<ImportSummary, Error> {
        let paths = tokio::task::spawn_blocking(move || note_file::import_paths(&path))
            .await
            .map_err(|_| Error::LocalNotes)?
            .map_err(|_| Error::NoteDirectory)?;
        let mut summary = ImportSummary::default();
        let mut conn = self.0.connection.lock().await;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Concurrent)
            .await
            .map_err(|_| Error::LocalNotes)?;
        for path in paths {
            let imported = tokio::task::spawn_blocking(move || note_file::import_text(&path))
                .await
                .map_err(|_| Error::LocalNotes)?;
            let (id, text) = match imported {
                Ok(note) => note,
                Err(_) => {
                    summary.skipped += 1;
                    continue;
                }
            };
            let draft = Draft {
                id,
                revision: 0,
                pending: Some(text.clone()),
                latest: text,
                state: State::Import,
            };
            let json = serde_json::to_string(&draft).map_err(|_| Error::LocalNotes)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO drafts (id, draft) VALUES (?1, ?2)",
                    params![draft.id, json],
                )
                .await
                .map_err(|_| Error::LocalNotes)?;
            if changed > 0 {
                summary.added += 1;
            } else {
                summary.duplicates += 1;
            }
        }
        tx.commit().await.map_err(|_| Error::LocalNotes)?;
        Ok(summary)
    }
}

#[derive(Default)]
pub(crate) struct ImportSummary {
    pub added: usize,
    pub duplicates: usize,
    pub skipped: usize,
}

fn legacy_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
        .map(|root| root.join("workspace/drafts"))
}

fn decode(json: &str) -> Result<Draft, Error> {
    let draft: Draft = serde_json::from_str(json).map_err(|_| Error::LocalNotes)?;
    if !crate::session::valid_token(&draft.id) || draft.revision < 0 {
        return Err(Error::LocalNotes);
    }
    Ok(draft)
}

#[cfg(test)]
#[tokio::test]
async fn encrypted_outbox_recovers_latest_draft_and_exact_unacknowledged_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("drafts.db");
    let key = [0x15; 32];
    let title = "独立的草稿验收标题";
    let id = "a".repeat(43);
    let draft = Draft {
        id: id.clone(),
        revision: 0,
        pending: Some(NoteText {
            title: "Initial request".into(),
            markdown: "sent before disconnect".into(),
        }),
        state: State::Draft,
        latest: NoteText {
            title: title.into(),
            markdown: "edited while offline".into(),
        },
    };
    let outbox = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    assert!(Outbox::lock(&path).is_err());
    outbox.save(draft).await.unwrap();
    for entry in fs::read_dir(dir.path()).unwrap() {
        let bytes = fs::read(entry.unwrap().path()).unwrap();
        assert!(
            !bytes
                .windows(title.len())
                .any(|window| window == title.as_bytes())
        );
    }
    drop(outbox);
    assert!(
        Outbox::open_locked(&path, [0x16; 32], Outbox::lock(&path).unwrap())
            .await
            .is_err()
    );
    let outbox = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    let restored = outbox.latest(String::new()).await.unwrap().unwrap();
    assert_eq!(restored.id, id);
    assert_eq!(restored.latest.title, title);
    assert_eq!(restored.pending.unwrap().title, "Initial request");
    outbox
        .save(Draft::synced(id.clone(), 1, restored.latest))
        .await
        .unwrap();
    assert!(outbox.latest(String::new()).await.unwrap().is_none());
    assert_eq!(
        outbox.find(id.clone()).await.unwrap().unwrap().latest.title,
        title
    );
    outbox.delete(id.clone()).await.unwrap();
    drop(outbox);
    let outbox = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    assert!(outbox.find(id).await.unwrap().is_none());
    assert!(outbox.notes(0, "").await.unwrap().notes.is_empty());
}

#[cfg(test)]
#[tokio::test]
async fn imports_markdown_before_sending_and_retains_the_local_copy() {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        routing::put,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("chosen");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("工作.md"), "# 笔记\n正文关键词").unwrap();
    fs::write(source.join("Plan.MARKDOWN"), "plan").unwrap();
    fs::write(source.join("broken.md"), [0xff]).unwrap();
    fs::write(
        source.join("big.md"),
        vec![b'x'; workspace_protocol::NOTE_MARKDOWN_LIMIT + 1],
    )
    .unwrap();
    fs::write(source.join("skip.txt"), "not Markdown").unwrap();
    fs::create_dir(source.join("subfolder")).unwrap();
    fs::write(source.join("subfolder/nested.md"), "not a direct child").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(source.join("工作.md"), source.join("link.md")).unwrap();

    let path = dir.path().join("notes.db");
    let key = [0x24; 32];
    let store = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    let summary = store.import(source.clone()).await.unwrap();
    assert_eq!(
        (summary.added, summary.duplicates, summary.skipped),
        (2, 0, 2)
    );
    let summary = store.import(source.clone()).await.unwrap();
    assert_eq!((summary.added, summary.duplicates), (0, 2));
    let matches = store.notes(0, "关键词").await.unwrap().notes;
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].title, "工作");
    let id = matches[0].id.clone();
    let mut edited = store.find(id.clone()).await.unwrap().unwrap();
    let original = edited.latest.clone();
    edited.latest.markdown.push_str("\n断线时修改");
    let latest = edited.latest.clone();
    store.save(edited).await.unwrap();
    let other = dir.path().join("other.db");
    let other = Outbox::open_locked(&other, [0x25; 32], Outbox::lock(&other).unwrap())
        .await
        .unwrap();
    assert!(other.find(id.clone()).await.unwrap().is_none());
    drop(store);

    let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sent = requests.clone();
    let offline = Arc::new(AtomicBool::new(true));
    let server_offline = offline.clone();
    let token = "b".repeat(43);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api = Api::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    let header = format!("Bearer {token}");
    let server = tokio::spawn(async move {
        let app = Router::new().route(
            "/v1/notes/{id}",
            put(move |headers: HeaderMap, Json(note): Json<Note>| {
                let (header, sent, offline) =
                    (header.clone(), sent.clone(), server_offline.clone());
                async move {
                    assert_eq!(headers["authorization"], header);
                    if offline.load(Ordering::Relaxed) {
                        return Err(StatusCode::SERVICE_UNAVAILABLE);
                    }
                    if note.text.title == "Conflict" {
                        return Err(StatusCode::CONFLICT);
                    }
                    let revision = note.revision + 1;
                    sent.lock().unwrap().push(note);
                    Ok(Json(revision))
                }
            }),
        );
        axum::serve(listener, app).await.unwrap();
    });
    let store = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    assert_eq!(
        store.sync_import(&api, &token, String::new()).await,
        Err(Error::Unavailable)
    );
    assert_eq!(store.find(id.clone()).await.unwrap().unwrap().revision, 0);
    offline.store(false, Ordering::Relaxed);
    assert!(
        store
            .sync_import(&api, &token, String::new())
            .await
            .unwrap()
    );
    assert!(
        store
            .sync_import(&api, &token, String::new())
            .await
            .unwrap()
    );
    assert!(
        store
            .sync_import(&api, &token, String::new())
            .await
            .unwrap()
    );
    assert!(
        !store
            .sync_import(&api, &token, String::new())
            .await
            .unwrap()
    );
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert!(
            requests
                .iter()
                .any(|note| note.revision == 0 && note.text == original)
        );
        assert!(
            requests
                .iter()
                .any(|note| note.revision == 1 && note.text == latest)
        );
    }
    let local = store.find(id).await.unwrap().unwrap();
    assert_eq!(local.revision, 2);
    assert!(local.latest == latest);
    assert!(store.latest(String::new()).await.unwrap().is_none());
    assert_eq!(
        fs::read_to_string(source.join("工作.md")).unwrap(),
        "# 笔记\n正文关键词"
    );
    fs::write(source.join("Conflict.md"), "Keep my local copy").unwrap();
    assert_eq!(store.import(source).await.unwrap().added, 1);
    assert_eq!(
        store.sync_import(&api, &token, String::new()).await,
        Err(Error::NoteConflict)
    );
    let conflict = store.latest(String::new()).await.unwrap().unwrap();
    assert_eq!(conflict.latest.markdown, "Keep my local copy");
    assert!(
        !store
            .sync_import(&api, &token, String::new())
            .await
            .unwrap()
    );
    server.abort();
}

#[cfg(test)]
#[tokio::test]
async fn migrates_legacy_drafts_once_without_removing_the_old_database() {
    let directory = tempfile::tempdir().unwrap();
    let old_path = directory.path().join("legacy.db");
    let new_path = directory.path().join("notes.db");
    let key = [0x31; 32];
    let id = "x".repeat(43);
    let old = Outbox::open_locked(&old_path, key, Outbox::lock(&old_path).unwrap())
        .await
        .unwrap();
    {
        // Databases from older releases have no state field.
        let conn = old.0.connection.lock().await;
        let json = serde_json::json!({"id": id, "revision": 1, "pending": null,
            "latest": {"title": "Earlier draft", "markdown": "pending"}})
        .to_string();
        conn.execute(
            "INSERT INTO drafts VALUES (?1, ?2)",
            params![id.as_str(), json],
        )
        .await
        .unwrap();
    }
    drop(old);
    let store = Outbox::open_locked(&new_path, key, Outbox::lock(&new_path).unwrap())
        .await
        .unwrap();
    store.migrate(Some(&old_path), key).await.unwrap();
    assert_eq!(store.latest(String::new()).await.unwrap().unwrap().id, id);
    store
        .save(Draft::synced(id.clone(), 2, NoteText::default()))
        .await
        .unwrap();
    drop(store);
    let store = Outbox::open_locked(&new_path, key, Outbox::lock(&new_path).unwrap())
        .await
        .unwrap();
    let old_lock = Outbox::lock(&old_path).unwrap();
    store.migrate(Some(&old_path), key).await.unwrap();
    drop(old_lock);
    assert!(old_path.exists());
    assert!(store.latest(String::new()).await.unwrap().is_none());
    assert_eq!(store.find(id).await.unwrap().unwrap().revision, 2);
}
