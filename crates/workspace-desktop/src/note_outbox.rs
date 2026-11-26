use std::{
    fs::{self, File, OpenOptions},
    path::Path,
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use turso::{Builder, Connection, EncryptionOpts, params, transaction::TransactionBehavior};
use workspace_protocol::NoteText;

use crate::session::{Api, Error};

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Draft {
    pub id: String,
    pub revision: i64,
    pub pending: Option<NoteText>,
    pub latest: NoteText,
}

#[derive(Clone)]
pub(crate) struct Outbox(Arc<Database>);

struct Database {
    connection: Mutex<Connection>,
    _lock: File,
}

impl Outbox {
    pub async fn open(api: &Api, user: i64) -> Result<Self, Error> {
        let root = std::env::var_os("XDG_DATA_HOME")
            .map(std::path::PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
            .ok_or(Error::LocalNotes)?;
        let scope = api.notes_scope(user);
        let directory = root.join("workspace").join("drafts");
        fs::create_dir_all(&directory).map_err(|_| Error::LocalNotes)?;
        let db = directory.join(format!("{scope}.db"));
        let lock = Self::lock(&db)?;
        let key = api.notes_key(scope, !db.exists()).await?;
        Self::open_locked(&db, key, lock).await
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

    pub async fn latest(&self, except: String) -> Result<Option<Draft>, Error> {
        self.read(
            "SELECT draft FROM drafts WHERE id != ?1 ORDER BY rowid DESC LIMIT 1",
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
        let draft: Draft =
            serde_json::from_str(&row.get::<String>(0).map_err(|_| Error::LocalNotes)?)
                .map_err(|_| Error::LocalNotes)?;
        if !crate::session::valid_token(&draft.id) || draft.revision < 0 {
            return Err(Error::LocalNotes);
        }
        Ok(Some(draft))
    }

    pub async fn remove(&self, id: String) -> Result<(), Error> {
        self.0
            .connection
            .lock()
            .await
            .execute("DELETE FROM drafts WHERE id = ?1", [id])
            .await
            .map_err(|_| Error::LocalNotes)?;
        Ok(())
    }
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
    outbox.remove(id).await.unwrap();
    assert!(outbox.latest(String::new()).await.unwrap().is_none());
}
