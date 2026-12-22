use super::{
    ApiError, ApiResult, App, DefaultBodyLimit, HeaderMap, INVALID, Json, Query, RoutePath, Router,
    State, StatusCode, UNAUTHORIZED, bearer_hash, first, get, now, params, session_identity,
    valid_token,
};
use std::sync::Arc;
use turso::Connection;
use workspace_protocol::{
    NOTE_JSON_LIMIT, NOTE_PAGE_SIZE, NOTE_SEARCH_LIMIT, Note, NoteFormat, NoteHead, NotePage,
    NoteText,
};

const MISSING: ApiError = ApiError(StatusCode::NOT_FOUND, "note_not_found");
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "note_changed");

pub(super) fn valid_search_term(term: &str) -> bool {
    term.chars().count() <= NOTE_SEARCH_LIMIT as usize && !term.chars().any(char::is_control)
}

fn search_phrase(term: &str) -> String {
    // Search for a literal phrase, not index query operators.
    format!("\"{}\"", term.replace(['\"', '\\'], " "))
}

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/v1/notes", get(list))
        .route("/v1/notes/{id}", get(read).put(save).delete(remove))
        .layer(DefaultBodyLimit::max(NOTE_JSON_LIMIT))
        .merge(
            Router::new()
                .route(
                    "/v1/notes/{id}/embedding",
                    axum::routing::put(save_embedding),
                )
                .route(
                    "/v1/notes/search/vector",
                    axum::routing::post(search_vectors),
                )
                .layer(DefaultBodyLimit::max(128 * 1024)),
        )
}

async fn owner(db: &Connection, headers: &HeaderMap) -> ApiResult<i64> {
    let hash = bearer_hash(headers)?;
    let (user, _) = session_identity(db, &hash).await?.ok_or(UNAUTHORIZED)?;
    Ok(user)
}

#[derive(serde::Deserialize)]
struct Page {
    #[serde(default)]
    page: u32,
    #[serde(default)]
    q: String,
}

async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> ApiResult<Json<NotePage>> {
    let term = page.q.trim();
    if !valid_search_term(term) {
        return Err(INVALID);
    }
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    let limit = i64::from(NOTE_PAGE_SIZE + 1);
    let offset = i64::from(page.page) * i64::from(NOTE_PAGE_SIZE);
    let total = if term.is_empty() {
        Some(
            first(
                &db,
                "SELECT total FROM note_counts WHERE github_user_id = ?1",
                [user],
            )
            .await?
            .map_or(Ok(0_i64), |row| row.get(0))? as u64,
        )
    } else {
        None
    };
    let mut rows = if term.is_empty() {
        db.query(
            "SELECT id, title FROM notes WHERE github_user_id = ?1
             ORDER BY updated_at DESC, id LIMIT ?2 OFFSET ?3",
            params![user, limit, offset],
        )
        .await?
    } else {
        let phrase = search_phrase(term);
        db.query("SELECT id, title FROM notes WHERE github_user_id = ?1 AND fts_match(title, markdown, ?2)
             ORDER BY updated_at DESC, id LIMIT ?3 OFFSET ?4", params![user, phrase, limit, offset]).await?
    };
    let mut notes = Vec::new();
    while let Some(row) = rows.next().await? {
        notes.push(NoteHead {
            id: row.get(0)?,
            title: row.get(1)?,
        });
    }
    let more = notes.len() > NOTE_PAGE_SIZE as usize;
    notes.truncate(NOTE_PAGE_SIZE as usize);
    Ok(Json(NotePage { notes, more, total }))
}

#[derive(serde::Serialize)]
pub(super) struct SearchMatch {
    title: String,
    excerpt: String,
}

pub(super) async fn search_notes(
    db: &Connection,
    user: i64,
    term: &str,
) -> ApiResult<Vec<SearchMatch>> {
    // SQLite positions are in characters. Look up the literal anywhere, not just in the excerpt.
    let sql = "SELECT title, substr(markdown, max(1, instr(lower(markdown), lower(?2)) - 120), 480)
               FROM notes WHERE github_user_id = ?1 AND format IN ('markdown', 'mdx')
               AND (instr(lower(title), lower(?2)) > 0 OR instr(lower(markdown), lower(?2)) > 0)";
    let order = "ORDER BY updated_at DESC, id LIMIT 6";
    let mut matches = Vec::new();
    if term.chars().nth(1).is_some() && !term.contains(['"', '\\']) {
        let mut indexed = db
            .query(
                format!("{sql} AND fts_match(title, markdown, ?3) {order}"),
                params![user, term, search_phrase(term)],
            )
            .await?;
        while let Some(row) = indexed.next().await? {
            matches.push(SearchMatch {
                title: row.get(0)?,
                excerpt: row.get(1)?,
            });
        }
    }
    // N-grams can miss short or punctuation-heavy literals.
    if matches.is_empty() {
        let mut literal = db
            .query(format!("{sql} {order}"), params![user, term])
            .await?;
        while let Some(row) = literal.next().await? {
            matches.push(SearchMatch {
                title: row.get(0)?,
                excerpt: row.get(1)?,
            });
        }
    }
    Ok(matches)
}

#[derive(serde::Deserialize)]
struct Embedding {
    model: String,
    vector: Vec<f32>,
}

impl Embedding {
    fn normalized(&self) -> ApiResult<String> {
        if self.model.is_empty()
            || self.model.len() > 100
            || !self
                .model
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:/".contains(&byte))
            || !(1..=4096).contains(&self.vector.len())
        {
            return Err(INVALID);
        }
        let length = self
            .vector
            .iter()
            .map(|&value| f64::from(value).powi(2))
            .sum::<f64>()
            .sqrt();
        if !length.is_finite() || length == 0.0 {
            return Err(INVALID);
        }
        let normalized = self
            .vector
            .iter()
            .map(|&value| (f64::from(value) / length) as f32)
            .collect::<Vec<_>>();
        serde_json::to_string(&normalized).map_err(|_| INVALID)
    }
}

#[derive(serde::Deserialize)]
struct NoteEmbedding {
    revision: i64,
    #[serde(flatten)]
    embedding: Embedding,
}

async fn save_embedding(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
    Json(request): Json<NoteEmbedding>,
) -> ApiResult<StatusCode> {
    if !valid_token(&id) || request.revision < 1 {
        return Err(INVALID);
    }
    let embedding = request.embedding.normalized()?;
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    let saved = db.execute(
        "INSERT INTO note_embeddings
         SELECT github_user_id, id, revision, ?4, ?5, vector32(?6) FROM notes
         WHERE github_user_id = ?1 AND id = ?2 AND revision = ?3
         ON CONFLICT (github_user_id, id) DO UPDATE SET revision = excluded.revision,
             model = excluded.model, dimensions = excluded.dimensions, embedding = excluded.embedding",
        params![user, id, request.revision, request.embedding.model,
            request.embedding.vector.len() as i64, embedding],
    ).await?;
    if saved == 0 {
        return Err(CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Serialize)]
struct VectorMatch {
    id: String,
    title: String,
    distance: f64,
}

async fn search_vectors(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Json(query): Json<Embedding>,
) -> ApiResult<Json<Vec<VectorMatch>>> {
    let embedding = query.normalized()?;
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    // shortcut: exact distance scans matching vectors for one account. Revisit if large accounts need ANN.
    let mut rows = db
        .query(
            "SELECT n.id, n.title, vector_distance_cos(e.embedding, vector32(?4)) AS distance
         FROM note_embeddings e JOIN notes n USING (github_user_id, id, revision)
         WHERE e.github_user_id = ?1 AND e.model = ?2 AND e.dimensions = ?3
         ORDER BY distance, n.id LIMIT 20",
            params![user, query.model, query.vector.len() as i64, embedding],
        )
        .await?;
    let mut matches = Vec::new();
    while let Some(row) = rows.next().await? {
        matches.push(VectorMatch {
            id: row.get(0)?,
            title: row.get(1)?,
            distance: row.get(2)?,
        });
    }
    Ok(Json(matches))
}

async fn stored_note(db: &Connection, user: i64, id: &str) -> ApiResult<Option<Note>> {
    let row = first(
        db,
        "SELECT revision, title, markdown, format FROM notes WHERE github_user_id = ?1 AND id = ?2",
        params![user, id],
    )
    .await?;
    row.map(|row| {
        Ok(Note {
            revision: row.get(0)?,
            text: NoteText {
                title: row.get(1)?,
                markdown: row.get(2)?,
                format: match row.get::<String>(3)?.as_str() {
                    "markdown" => NoteFormat::Markdown,
                    "mdx" => NoteFormat::Mdx,
                    _ => {
                        return Err(ApiError(
                            StatusCode::SERVICE_UNAVAILABLE,
                            "database_unavailable",
                        ));
                    }
                },
            },
        })
    })
    .transpose()
}

async fn read(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
) -> ApiResult<Json<Note>> {
    if !valid_token(&id) {
        return Err(INVALID);
    }
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    Ok(Json(stored_note(&db, user, &id).await?.ok_or(MISSING)?))
}

#[derive(serde::Deserialize)]
struct NoteRevision {
    revision: i64,
}

async fn remove(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
    Query(expected): Query<NoteRevision>,
) -> ApiResult<StatusCode> {
    if !valid_token(&id) || expected.revision <= 0 {
        return Err(INVALID);
    }
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    let deleted = db
        .execute(
            "DELETE FROM notes WHERE github_user_id = ?1 AND id = ?2 AND revision = ?3",
            params![user, id.as_str(), expected.revision],
        )
        .await?;
    if deleted == 0
        && first(
            &db,
            "SELECT 1 FROM notes WHERE github_user_id = ?1 AND id = ?2",
            params![user, id],
        )
        .await?
        .is_some()
    {
        return Err(CONFLICT);
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize)]
struct NoteWrite {
    revision: i64,
    title: String,
    markdown: String,
    format: Option<NoteFormat>,
}

async fn save(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
    Json(note): Json<NoteWrite>,
) -> ApiResult<Json<i64>> {
    let next = note
        .revision
        .checked_add(1)
        .filter(|next| *next > 0)
        .ok_or(INVALID)?;
    let text = NoteText {
        title: note.title,
        markdown: note.markdown,
        format: note.format.unwrap_or_default(),
    };
    if !valid_token(&id) || !text.valid() {
        return Err(INVALID);
    }
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    let format = note.format.map(|format| match format {
        NoteFormat::Markdown => "markdown",
        NoteFormat::Mdx => "mdx",
    });
    let title = text.title.as_str();
    let markdown = text.markdown.as_str();
    let changed = if note.revision == 0 {
        db.execute(
            "INSERT INTO notes (github_user_id, id, title, markdown, revision, updated_at, format)
             VALUES (?1, ?2, ?3, ?4, 1, ?5, COALESCE(?6, 'markdown'))
             ON CONFLICT (github_user_id, id) DO NOTHING",
            params![user, id.as_str(), title, markdown, now(), format],
        )
        .await?
    } else {
        db.execute(
            "UPDATE notes SET title = ?3, markdown = ?4, revision = ?5, updated_at = ?6,
             format = COALESCE(?8, format)
             WHERE github_user_id = ?1 AND id = ?2 AND revision = ?7",
            params![
                user,
                id.as_str(),
                title,
                markdown,
                next,
                now(),
                note.revision,
                format
            ],
        )
        .await?
    };
    // A legacy retry compares the format it would have written: the stored format on update.
    if changed == 1
        || stored_note(&db, user, &id).await?.is_some_and(|saved| {
            saved.revision == next
                && saved.text.title == text.title
                && saved.text.markdown == text.markdown
                && ((note.revision != 0 && note.format.is_none())
                    || saved.text.format == text.format)
        })
    {
        return Ok(Json(next));
    }
    Err(CONFLICT)
}
