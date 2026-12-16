use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
    sync::Arc,
};

use tokio::sync::{Mutex, OnceCell};
use turso::{Builder, Connection, EncryptionOpts, params};

use crate::{
    config,
    session::{Api, DatabaseKeyMode, Error},
};

pub(crate) struct Database {
    pub connection: Mutex<Connection>,
    _lock: File,
}

pub(crate) struct Conversation {
    pub text: String,
    pub prompt_png: Option<Vec<u8>>,
    pub reply_png: Option<Vec<u8>>,
}

static LOCAL: OnceCell<Arc<Database>> = OnceCell::const_new();

pub(crate) async fn open() -> Result<&'static Arc<Database>, Error> {
    LOCAL
        .get_or_try_init(|| async {
            let dir = config::config_dir().ok_or(Error::LocalNotes)?;
            fs::create_dir_all(&dir).map_err(|_| Error::LocalNotes)?;
            let path = dir.join("workspace.db");
            let lock = Database::lock(&path).map_err(|_| Error::LocalNotes)?;
            let mode = if path.try_exists().map_err(|_| Error::LocalNotes)? {
                DatabaseKeyMode::ExistingOnly
            } else {
                DatabaseKeyMode::CreateIfMissing
            };
            let key = Api::store_key("workspace.db".into(), mode).await?;
            Database::open(&path, key, lock)
                .await
                .map_err(|_| Error::LocalNotes)
        })
        .await
}

impl Database {
    pub fn lock(path: &Path) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = options.open(path.with_extension("lock"))?;
        lock.try_lock()?;
        Ok(lock)
    }

    pub async fn connect(path: &Path, key: [u8; 32]) -> anyhow::Result<Connection> {
        let path = path
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Invalid database path"))?;
        let conn = Builder::new_local(path)
            .experimental_encryption(true)
            .with_encryption(EncryptionOpts {
                cipher: "aegis256".into(),
                hexkey: key.iter().map(|byte| format!("{byte:02x}")).collect(),
            })
            .build()
            .await?
            .connect()?;
        conn.execute("PRAGMA synchronous = FULL", ()).await?;
        let mut mode = conn.query("PRAGMA journal_mode = mvcc", ()).await?;
        anyhow::ensure!(
            mode.next()
                .await?
                .ok_or_else(|| anyhow::anyhow!("No journal mode"))?
                .get::<String>(0)?
                == "mvcc"
        );
        drop(mode);
        Ok(conn)
    }

    pub async fn open(path: &Path, key: [u8; 32], lock: File) -> anyhow::Result<Arc<Self>> {
        let conn = Self::connect(path, key).await?;
        for sql in [
            "CREATE TABLE IF NOT EXISTS notes (scope TEXT NOT NULL, id TEXT NOT NULL, draft TEXT NOT NULL, PRIMARY KEY(scope, id))",
            "CREATE TABLE IF NOT EXISTS imported_notes (scope TEXT PRIMARY KEY NOT NULL)",
            "CREATE TABLE IF NOT EXISTS account_state (kind TEXT NOT NULL, scope TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(kind, scope))",
            "CREATE TABLE IF NOT EXISTS conversations (scope TEXT NOT NULL, text TEXT NOT NULL, prompt_png BLOB, reply_png BLOB)",
            "CREATE INDEX IF NOT EXISTS conversations_scope ON conversations (scope)",
        ] {
            conn.execute(sql, ()).await?;
        }
        Ok(Arc::new(Self {
            connection: Mutex::new(conn),
            _lock: lock,
        }))
    }

    pub async fn save(&self, kind: &str, scope: &str, data: Option<String>) -> anyhow::Result<()> {
        let conn = self.connection.lock().await;
        if let Some(data) = data {
            conn.execute("INSERT INTO account_state VALUES (?1, ?2, ?3) ON CONFLICT(kind, scope) DO UPDATE SET data = excluded.data WHERE account_state.data <> excluded.data", params![kind, scope, data]).await?;
        } else {
            conn.execute(
                "DELETE FROM account_state WHERE kind = ?1 AND scope = ?2",
                params![kind, scope],
            )
            .await?;
        }
        Ok(())
    }

    pub async fn state(&self, kind: &str, scope: &str) -> anyhow::Result<Option<String>> {
        let conn = self.connection.lock().await;
        let mut rows = conn
            .query(
                "SELECT data FROM account_state WHERE kind = ?1 AND scope = ?2",
                params![kind, scope],
            )
            .await?;
        Ok(rows
            .next()
            .await?
            .map(|row| row.get::<String>(0))
            .transpose()?)
    }

    pub async fn append_turn(&self, scope: &str, turn: Conversation) -> anyhow::Result<()> {
        self.connection
            .lock()
            .await
            .execute(
                "INSERT INTO conversations VALUES (?1, ?2, ?3, ?4)",
                params![scope, turn.text, turn.prompt_png, turn.reply_png],
            )
            .await?;
        Ok(())
    }

    // shortcut: restore the full thread, page it if long image-heavy histories slow startup.
    pub async fn turns(&self, scope: &str) -> anyhow::Result<Vec<Conversation>> {
        let conn = self.connection.lock().await;
        let mut rows = conn.query("SELECT text, prompt_png, reply_png FROM conversations WHERE scope = ?1 ORDER BY rowid", [scope]).await?;
        let mut turns = Vec::new();
        while let Some(row) = rows.next().await? {
            turns.push(Conversation {
                text: row.get(0)?,
                prompt_png: row.get(1)?,
                reply_png: row.get(2)?,
            });
        }
        Ok(turns)
    }
}

#[tokio::test]
async fn encrypted_workspace_database_reopens_with_account_scoped_data() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("workspace.db");
    let key = [42; 32];
    let db = Database::open(&path, key, Database::lock(&path)?).await?;
    db.save("auth", "origin", Some("profile".into())).await?;
    db.save("tunnel", "account-a", Some("transport".into()))
        .await?;
    db.save("tunnel", "account-a", Some("updated".into()))
        .await?;
    db.append_turn(
        "account-a",
        Conversation {
            text: "hello".into(),
            prompt_png: None,
            reply_png: Some(vec![19; 8192]),
        },
    )
    .await?;
    db.append_turn(
        "account-b",
        Conversation {
            text: "private".into(),
            prompt_png: None,
            reply_png: None,
        },
    )
    .await?;
    drop(db);
    let db = Database::open(&path, key, Database::lock(&path)?).await?;
    assert_eq!(
        db.state("auth", "origin").await?.as_deref(),
        Some("profile")
    );
    assert_eq!(
        db.state("tunnel", "account-a").await?.as_deref(),
        Some("updated")
    );
    assert_eq!(db.state("tunnel", "account-b").await?, None);
    let turns = db.turns("account-a").await?;
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].text, "hello");
    assert_eq!(turns[0].reply_png, Some(vec![19; 8192]));
    db.save("auth", "origin", None).await?;
    assert_eq!(db.state("auth", "origin").await?, None);
    Ok(())
}
