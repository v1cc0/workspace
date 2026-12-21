use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(test)]
use std::fs;

use serde::{Deserialize, Serialize};
use turso::{params, transaction::TransactionBehavior};
use workspace_protocol::{NOTE_PAGE_SIZE, NoteHead, NotePage, NoteText};

#[cfg(test)]
use workspace_protocol::Note;

use crate::{
    config,
    local_db::{self, Database},
    note_file,
    session::{Api, DatabaseKeyMode, Error},
};

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
pub(crate) enum State {
    #[default]
    Draft,
    Import,
    Synced,
}

#[derive(Deserialize, Serialize)]
pub(crate) struct Draft<T = NoteText> {
    pub id: String,
    pub revision: i64,
    pub pending: Option<T>,
    pub latest: T,
    #[serde(default)]
    pub state: State,
}

impl<T> Draft<T> {
    pub fn synced(id: String, revision: i64, latest: T) -> Self {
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
pub(crate) struct Outbox(Arc<Database>, Arc<str>);

impl Outbox {
    pub async fn open(api: &Api, user: i64) -> Result<Self, Error> {
        let scope = api.notes_scope(user);
        let name = format!("{scope}.db");
        let dir = config::config_dir().ok_or(Error::LocalNotes)?;
        let store = Self(local_db::open().await?.clone(), scope.into());
        let old = dir.join("notes").join(&name);
        // Prefer the newer notes database to avoid restoring drafts deleted after its import.
        let source = if old.try_exists().map_err(|_| Error::LocalNotes)? {
            Some(old)
        } else {
            legacy_dir().map(|directory| directory.join(name))
        };
        if let Some(path) = source
            && path.try_exists().map_err(|_| Error::LocalNotes)?
        {
            store
                .migrate(
                    &path,
                    Api::store_key(store.1.to_string(), DatabaseKeyMode::ExistingOnly),
                )
                .await
                .map_err(|_| Error::LocalNotes)?;
        }
        Ok(store)
    }

    async fn migrate(
        &self,
        path: &Path,
        key: impl Future<Output = Result<[u8; 32], Error>> + Send,
    ) -> anyhow::Result<()> {
        let mut conn = self.0.connection.lock().await;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Concurrent)
            .await?;
        if tx
            .execute(
                "INSERT OR IGNORE INTO imported_notes VALUES (?1)",
                [self.1.as_ref()],
            )
            .await?
            == 0
        {
            tx.rollback().await?;
            return Ok(());
        }
        let _lock =
            Database::lock(path).map_err(|_| anyhow::anyhow!("Legacy note database is in use"))?;
        let key = key
            .await
            .map_err(|_| anyhow::anyhow!("Legacy note database key is not available"))?;
        let old = Database::connect(path, key).await?;
        let mut drafts = old
            .query("SELECT draft FROM drafts ORDER BY rowid", ())
            .await?;
        while let Some(row) = drafts.next().await? {
            let json: String = row.get(0)?;
            let draft = decode(&json).map_err(|_| anyhow::anyhow!("Invalid legacy draft"))?;
            tx.execute(
                "INSERT OR IGNORE INTO notes VALUES (?1, ?2, ?3)",
                params![self.1.as_ref(), draft.id, json],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    #[cfg(test)]
    fn lock(path: &Path) -> std::io::Result<std::fs::File> {
        Database::lock(path)
    }

    #[cfg(test)]
    async fn open_locked(path: &Path, key: [u8; 32], lock: std::fs::File) -> anyhow::Result<Self> {
        Ok(Self(
            Database::open(path, key, lock).await?,
            "test-account".into(),
        ))
    }

    pub async fn save(&self, draft: &Draft<impl Serialize + Sync>) -> Result<(), Error> {
        let json = serde_json::to_string(draft).map_err(|_| Error::LocalNotes)?;
        let mut conn = self.0.connection.lock().await;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Concurrent)
            .await
            .map_err(|_| Error::LocalNotes)?;
        tx.execute(
            "INSERT OR REPLACE INTO notes VALUES (?1, ?2, ?3)",
            params![self.1.as_ref(), draft.id.as_str(), json],
        )
        .await
        .map_err(|_| Error::LocalNotes)?;
        tx.commit().await.map_err(|_| Error::LocalNotes)
    }

    pub async fn delete(&self, id: &str) -> Result<(), Error> {
        self.0
            .connection
            .lock()
            .await
            .execute(
                "DELETE FROM notes WHERE scope = ?1 AND id = ?2",
                params![self.1.as_ref(), id],
            )
            .await
            .map_err(|_| Error::LocalNotes)?;
        Ok(())
    }

    pub async fn latest(&self, except: &str) -> Result<Option<Draft>, Error> {
        self.read(
            "SELECT draft FROM notes WHERE scope = ?1 AND id != ?2 AND json_extract(draft, '$.state') IS NOT 'Synced' ORDER BY rowid DESC LIMIT 1",
            except,
        )
        .await
    }

    pub async fn find(&self, id: &str) -> Result<Option<Draft>, Error> {
        self.read("SELECT draft FROM notes WHERE scope = ?1 AND id = ?2", id)
            .await
    }

    async fn read(&self, sql: &str, id: &str) -> Result<Option<Draft>, Error> {
        let conn = self.0.connection.lock().await;
        let mut rows = conn
            .query(sql, params![self.1.as_ref(), id])
            .await
            .map_err(|_| Error::LocalNotes)?;
        let Some(row) = rows.next().await.map_err(|_| Error::LocalNotes)? else {
            return Ok(None);
        };
        decode(&row.get::<String>(0).map_err(|_| Error::LocalNotes)?).map(Some)
    }

    pub async fn sync_import(&self, api: &Api, token: &str, except: &str) -> Result<bool, Error> {
        let Some(mut draft) = self.next_import(except).await? else {
            return Ok(false);
        };
        let text = draft.pending.as_ref().unwrap_or(&draft.latest);
        match api.save_note(token, &draft.id, draft.revision, text).await {
            Ok(revision) => {
                if draft.latest == *text {
                    draft.state = State::Synced;
                }
                draft.revision = revision;
                draft.pending = None;
                self.save(&draft).await?;
            }
            Err(Error::NoteConflict) => {
                // Keep the local note available for manual conflict resolution.
                draft.state = State::Draft;
                self.save(&draft).await?;
                return Err(Error::NoteConflict);
            }
            Err(error) => return Err(error),
        }
        Ok(true)
    }

    async fn next_import(&self, except: &str) -> Result<Option<Draft>, Error> {
        self.read(
            "SELECT draft FROM notes WHERE scope = ?1 AND id != ?2 AND json_extract(draft, '$.state') = 'Import' ORDER BY rowid LIMIT 1",
            except,
        ).await
    }

    pub async fn notes(&self, page: u32, search: &str) -> Result<NotePage, Error> {
        let conn = self.0.connection.lock().await;
        let mut rows = conn
            .query(
                "SELECT id, json_extract(draft, '$.latest.title') AS title FROM notes
             WHERE scope = ?1 AND (instr(lower(title), lower(?2)) > 0
                OR instr(lower(json_extract(draft, '$.latest.markdown')), lower(?2)) > 0)
             ORDER BY rowid DESC LIMIT ?3 OFFSET ?4",
                params![
                    self.1.as_ref(),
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
                pending: Some(&text),
                latest: &text,
                state: State::Import,
            };
            let json = serde_json::to_string(&draft).map_err(|_| Error::LocalNotes)?;
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO notes VALUES (?1, ?2, ?3)",
                    params![self.1.as_ref(), draft.id, json],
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
#[test]
fn legacy_outbox_draft_without_format_defaults_to_markdown() {
    let json = serde_json::json!({
        "id": "a".repeat(43),
        "revision": 0,
        "pending": {"title": "原请求", "markdown": "正在同步"},
        "latest": {"title": "草稿", "markdown": "原文🙂"},
    });
    let draft = decode(&json.to_string()).unwrap();
    assert_eq!(
        draft.latest.format,
        workspace_protocol::NoteFormat::Markdown
    );
    assert_eq!(
        draft.pending.unwrap().format,
        workspace_protocol::NoteFormat::Markdown
    );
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
            format: workspace_protocol::NoteFormat::Mdx,
            title: "Initial request".into(),
            markdown: "sent before disconnect".into(),
        }),
        state: State::Draft,
        latest: NoteText {
            format: workspace_protocol::NoteFormat::Mdx,
            title: title.into(),
            markdown: "<卡片>edited while offline 🙂</卡片>".into(),
        },
    };
    let outbox = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    assert!(Outbox::lock(&path).is_err());
    outbox.save(&draft).await.unwrap();
    let lock_path = path.with_extension("lock");
    for entry in fs::read_dir(dir.path()).unwrap() {
        let entry_path = entry.unwrap().path();
        // Windows denies reads of the lock file through a second handle.
        if entry_path == lock_path {
            continue;
        }
        let bytes = fs::read(entry_path).unwrap();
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
    let restored = outbox.latest("").await.unwrap().unwrap();
    assert_eq!(restored.id, id);
    assert!(restored.latest == draft.latest);
    assert!(restored.pending == draft.pending);
    outbox
        .save(&Draft::synced(id.clone(), 1, restored.latest))
        .await
        .unwrap();
    assert!(outbox.latest("").await.unwrap().is_none());
    assert_eq!(outbox.find(&id).await.unwrap().unwrap().latest.title, title);
    outbox.delete(&id).await.unwrap();
    drop(outbox);
    let outbox = Outbox::open_locked(&path, key, Outbox::lock(&path).unwrap())
        .await
        .unwrap();
    assert!(outbox.find(&id).await.unwrap().is_none());
    assert!(outbox.notes(0, "").await.unwrap().notes.is_empty());
}

#[cfg(test)]
#[tokio::test]
async fn imports_note_sources_before_sending_and_retains_the_local_copy() {
    use axum::{
        Json, Router,
        http::{HeaderMap, StatusCode},
        routing::put,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("chosen");
    fs::create_dir(&source).unwrap();
    fs::write(
        source.join("工作.MDX"),
        "# 笔记\n正文关键词\n\n<Card count={1}>你好🙂</Card>",
    )
    .unwrap();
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
    std::os::unix::fs::symlink(source.join("工作.MDX"), source.join("link.md")).unwrap();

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
    let id = matches.into_iter().next().unwrap().id;
    let mut edited = store.find(&id).await.unwrap().unwrap();
    let original = edited.pending.as_ref().unwrap();
    assert_eq!(original.title, "工作");
    assert_eq!(original.format, workspace_protocol::NoteFormat::Mdx);
    assert_eq!(
        original.markdown,
        "# 笔记\n正文关键词\n\n<Card count={1}>你好🙂</Card>"
    );
    edited.latest.markdown.push_str("\n断线时修改");
    store.save(&edited).await.unwrap();
    let other = Outbox(store.0.clone(), "other-account".into());
    assert!(other.find(&id).await.unwrap().is_none());
    assert!(other.notes(0, "").await.unwrap().notes.is_empty());
    other.delete(&id).await.unwrap();
    assert!(store.find(&id).await.unwrap().is_some());
    drop(other);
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
        store.sync_import(&api, &token, "").await,
        Err(Error::Unavailable)
    );
    let queued = store.find(&id).await.unwrap().unwrap();
    assert_eq!(queued.revision, 0);
    assert!(queued.pending == edited.pending);
    assert!(queued.latest == edited.latest);
    offline.store(false, Ordering::Relaxed);
    assert!(store.sync_import(&api, &token, "").await.unwrap());
    assert!(!store.sync_import(&api, &token, &id).await.unwrap());
    assert!(store.sync_import(&api, &token, "").await.unwrap());
    assert!(store.sync_import(&api, &token, "").await.unwrap());
    assert!(!store.sync_import(&api, &token, "").await.unwrap());
    {
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].text.title, "Plan");
        assert_eq!(requests[1].revision, 0);
        assert!(Some(&requests[1].text) == edited.pending.as_ref());
        assert_eq!(requests[2].revision, 1);
        assert!(requests[2].text == edited.latest);
    }
    let local = store.find(&id).await.unwrap().unwrap();
    assert_eq!(local.revision, 2);
    assert!(local.latest == edited.latest);
    assert!(store.latest("").await.unwrap().is_none());
    assert_eq!(
        fs::read_to_string(source.join("工作.MDX")).unwrap(),
        "# 笔记\n正文关键词\n\n<Card count={1}>你好🙂</Card>"
    );
    fs::write(source.join("Conflict.md"), "Keep my local copy").unwrap();
    assert_eq!(store.import(source).await.unwrap().added, 1);
    assert_eq!(
        store.sync_import(&api, &token, "").await,
        Err(Error::NoteConflict)
    );
    let conflict = store.latest("").await.unwrap().unwrap();
    assert_eq!(conflict.latest.markdown, "Keep my local copy");
    assert!(conflict.pending.as_ref() == Some(&conflict.latest));
    assert!(!store.sync_import(&api, &token, "").await.unwrap());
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
    let old = Database::connect(&old_path, key).await.unwrap();
    {
        // Databases from older releases have no state field.
        old.execute(
            "CREATE TABLE drafts (id TEXT PRIMARY KEY NOT NULL, draft TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        let conn = &old;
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
    assert!(
        store
            .migrate(&old_path, async { Err(Error::LocalNotes) })
            .await
            .is_err()
    );
    assert!(store.find(&id).await.unwrap().is_none());
    store.migrate(&old_path, async { Ok(key) }).await.unwrap();
    assert_eq!(store.latest("").await.unwrap().unwrap().id, id);
    store
        .save(&Draft::synced(id.clone(), 2, NoteText::default()))
        .await
        .unwrap();
    drop(store);
    let store = Outbox::open_locked(&new_path, key, Outbox::lock(&new_path).unwrap())
        .await
        .unwrap();
    let old_lock = Outbox::lock(&old_path).unwrap();
    store
        .migrate(&old_path, async { panic!("Migration already completed") })
        .await
        .unwrap();
    drop(old_lock);
    assert!(old_path.exists());
    assert!(store.latest("").await.unwrap().is_none());
    assert_eq!(store.find(&id).await.unwrap().unwrap().revision, 2);
}
