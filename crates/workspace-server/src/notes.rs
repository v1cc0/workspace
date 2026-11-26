use super::{
    ApiError, ApiResult, App, DefaultBodyLimit, HeaderMap, INVALID, Json, Query, RoutePath, Router,
    State, StatusCode, UNAUTHORIZED, bearer_hash, first, get, now, params, session_identity,
    valid_token,
};
use std::sync::Arc;
use turso::Connection;
use workspace_protocol::{NOTE_JSON_LIMIT, NOTE_PAGE_SIZE, Note, NoteHead, NotePage, NoteText};

const MISSING: ApiError = ApiError(StatusCode::NOT_FOUND, "note_not_found");
const CONFLICT: ApiError = ApiError(StatusCode::CONFLICT, "note_changed");

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/v1/notes", get(list))
        .route("/v1/notes/{id}", get(read).put(save))
        .layer(DefaultBodyLimit::max(NOTE_JSON_LIMIT))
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
}

async fn list(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> ApiResult<Json<NotePage>> {
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    let mut rows = db
        .query(
            "SELECT id, title FROM notes WHERE github_user_id = ?1
         ORDER BY updated_at DESC, id LIMIT ?2 OFFSET ?3",
            params![
                user,
                i64::from(NOTE_PAGE_SIZE + 1),
                i64::from(page.page) * i64::from(NOTE_PAGE_SIZE)
            ],
        )
        .await?;
    let mut notes = Vec::new();
    while let Some(row) = rows.next().await? {
        notes.push(NoteHead {
            id: row.get(0)?,
            title: row.get(1)?,
        });
    }
    let more = notes.len() > NOTE_PAGE_SIZE as usize;
    notes.truncate(NOTE_PAGE_SIZE as usize);
    Ok(Json(NotePage { notes, more }))
}

async fn stored_note(db: &Connection, user: i64, id: &str) -> ApiResult<Option<Note>> {
    let row = first(
        db,
        "SELECT revision, title, markdown FROM notes WHERE github_user_id = ?1 AND id = ?2",
        params![user, id],
    )
    .await?;
    row.map(|row| {
        Ok(Note {
            revision: row.get(0)?,
            text: NoteText {
                title: row.get(1)?,
                markdown: row.get(2)?,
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

async fn save(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    RoutePath(id): RoutePath<String>,
    Json(note): Json<Note>,
) -> ApiResult<Json<i64>> {
    let next = note
        .revision
        .checked_add(1)
        .filter(|next| *next > 0)
        .ok_or(INVALID)?;
    if !valid_token(&id) || !note.text.valid() {
        return Err(INVALID);
    }
    let db = app.db.lock().await;
    let user = owner(&db, &headers).await?;
    let NoteText { title, markdown } = &note.text;
    let changed = if note.revision == 0 {
        db.execute(
            "INSERT INTO notes VALUES (?1, ?2, ?3, ?4, 1, ?5)
             ON CONFLICT (github_user_id, id) DO NOTHING",
            params![user, id.as_str(), title.as_str(), markdown.as_str(), now()],
        )
        .await?
    } else {
        db.execute(
            "UPDATE notes SET title = ?3, markdown = ?4, revision = ?5, updated_at = ?6
             WHERE github_user_id = ?1 AND id = ?2 AND revision = ?7",
            params![
                user,
                id.as_str(),
                title.as_str(),
                markdown.as_str(),
                next,
                now(),
                note.revision
            ],
        )
        .await?
    };
    // A retry can arrive after the database committed but the response was lost.
    if changed == 1
        || stored_note(&db, user, &id)
            .await?
            .is_some_and(|saved| saved.revision == next && saved.text == note.text)
    {
        return Ok(Json(next));
    }
    Err(CONFLICT)
}
