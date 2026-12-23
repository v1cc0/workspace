use aimem_core::{AimemDb, Drawer, Searcher};
use tokio::{sync::Semaphore, time::Instant};

use super::{App, Connection, params, search_phrase};

// shortcut: rebuild at most two account indexes at once, each from up to 128 notes and
// 2 MiB of title/body text. Reject larger snapshots; revisit when recall needs a larger corpus.
const MAX_NOTES: usize = 128;
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
const MAX_MATCHES: usize = 6;
const ROOM: &str = "saved-notes";
static RECALL_SLOTS: Semaphore = Semaphore::const_new(2);

#[derive(Debug)]
pub(crate) struct Unavailable;

#[derive(serde::Serialize)]
pub(crate) struct SearchMatch {
    title: String,
    excerpt: String,
}

type Snapshot = Vec<(String, String)>;

pub(crate) async fn recall(
    app: &App,
    user: i64,
    query: &str,
    deadline: Instant,
) -> Result<Vec<SearchMatch>, Unavailable> {
    let slot = RECALL_SLOTS.try_acquire().map_err(|_| Unavailable)?;
    let articles = {
        let db = app.db.lock().await;
        snapshot(&db, user).await?
    };
    if articles.is_empty() || !query.chars().any(char::is_alphanumeric) {
        return Ok(Vec::new());
    }
    let query = query.to_owned();
    let runtime = tokio::runtime::Handle::current();
    // Turso can do synchronous index work. Keep the slot even if the request times out.
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        runtime.block_on(search(articles, user, &query, deadline))
    })
    .await
    .map_err(|_| Unavailable)?
}

async fn snapshot(db: &Connection, user: i64) -> Result<Snapshot, Unavailable> {
    let mut articles = Vec::new();
    let mut bytes = 0;
    let mut rows = db
        .query(
            "SELECT title, markdown FROM notes WHERE github_user_id = ?1
             AND format IN ('markdown', 'mdx') LIMIT ?2",
            params![user, (MAX_NOTES + 1) as i64],
        )
        .await
        .map_err(|_| Unavailable)?;
    while let Some(row) = rows.next().await.map_err(|_| Unavailable)? {
        if articles.len() == MAX_NOTES {
            return Err(Unavailable);
        }
        let title: String = row.get(0).map_err(|_| Unavailable)?;
        let markdown: String = row.get(1).map_err(|_| Unavailable)?;
        bytes += title.len() + markdown.len();
        if bytes > MAX_TEXT_BYTES {
            return Err(Unavailable);
        }
        articles.push((title, markdown));
    }
    Ok(articles)
}

async fn search(
    articles: Snapshot,
    user: i64,
    query: &str,
    deadline: Instant,
) -> Result<Vec<SearchMatch>, Unavailable> {
    let db = AimemDb::memory().await.map_err(|_| Unavailable)?;
    let wing = format!("workspace-account-{user}");
    for (index, (title, markdown)) in articles.iter().enumerate() {
        if Instant::now() >= deadline {
            return Err(Unavailable);
        }
        let drawer = Drawer::new(
            index.to_string(),
            &wing,
            ROOM,
            format!("{title}\n{markdown}"),
            &wing,
        );
        if !db
            .insert_drawer(&drawer, None)
            .await
            .map_err(|_| Unavailable)?
        {
            return Err(Unavailable);
        }
    }
    if Instant::now() >= deadline {
        return Err(Unavailable);
    }
    let hits = Searcher::keyword_only(db)
        .keyword_search(
            &search_phrase(query),
            Some(&wing),
            Some(ROOM),
            articles.len(),
        )
        .await
        .map_err(|_| Unavailable)?;
    let literal = query.to_ascii_lowercase();
    let mut matches = Vec::new();
    for hit in hits {
        if hit.wing != wing || hit.room != ROOM || hit.added_by != wing {
            return Err(Unavailable);
        }
        let index = hit.id.parse::<usize>().map_err(|_| Unavailable)?;
        let (title, markdown) = articles.get(index).ok_or(Unavailable)?;
        // AiMem selects candidates; keep the tool's literal phrase semantics and center the excerpt.
        let offset = match markdown.to_ascii_lowercase().find(&literal) {
            Some(found) => markdown[..found]
                .char_indices()
                .rev()
                .nth(119)
                .map_or(0, |(i, _)| i),
            None if title.to_ascii_lowercase().contains(&literal) => 0,
            None => continue,
        };
        matches.push(SearchMatch {
            title: title.clone(),
            excerpt: markdown[offset..].chars().take(480).collect(),
        });
        if matches.len() == MAX_MATCHES {
            break;
        }
    }
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn snapshot_rejects_count_and_byte_overflow_without_affecting_other_accounts()
    -> turso::Result<()> {
        let db = turso::Builder::new_local(":memory:")
            .build()
            .await?
            .connect()?;
        db.execute_batch(
            "CREATE TABLE notes (github_user_id INTEGER, title TEXT, markdown TEXT, format TEXT);
             INSERT INTO notes VALUES (1, 'eligible', 'body', 'markdown'), (1, 'excluded', 'body', 'html');",
        )
        .await?;
        for _ in 0..=MAX_NOTES {
            db.execute("INSERT INTO notes VALUES (2, 'title', 'body', 'mdx')", ())
                .await?;
        }
        let body = "a".repeat(workspace_protocol::NOTE_MARKDOWN_LIMIT);
        for _ in 0..2 {
            db.execute(
                "INSERT INTO notes VALUES (3, 'title', ?1, 'markdown')",
                [body.as_str()],
            )
            .await?;
        }
        assert_eq!(
            snapshot(&db, 1).await.unwrap(),
            [("eligible".into(), "body".into())]
        );
        assert!(snapshot(&db, 2).await.is_err());
        assert!(snapshot(&db, 3).await.is_err());
        Ok(())
    }

    #[test]
    fn recall_dependency_messages_are_not_logged_even_at_trace() -> std::io::Result<()> {
        use std::io::{Read, Seek};

        let mut output = tempfile::tempfile()?;
        let logger = crate::server_logger()
            .parse_filters("trace,aimem_core::search=trace,turso_core::vdbe=trace,tantivy=trace")
            .target(env_logger::Target::Pipe(Box::new(output.try_clone()?)))
            .build();
        for (target, message) in [
            ("aimem_core::search", "private query"),
            ("aimem::db", "private db error"),
            ("turso_core::vdbe", "private row data"),
            ("tantivy::indexer", "private index data"),
            ("workspace_server::notes::memory", "workspace diagnostic"),
        ] {
            log::Log::log(
                &logger,
                &log::Record::builder()
                    .target(target)
                    .level(log::Level::Trace)
                    .args(format_args!("{message}"))
                    .build(),
            );
        }
        output.rewind()?;
        let mut text = String::new();
        output.read_to_string(&mut text)?;
        assert!(text.contains("workspace diagnostic"));
        assert!(!text.contains("private"));
        Ok(())
    }
}
