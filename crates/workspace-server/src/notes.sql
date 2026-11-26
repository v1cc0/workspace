CREATE TABLE notes (
    github_user_id INTEGER NOT NULL REFERENCES users(github_user_id),
    id TEXT NOT NULL,
    title TEXT NOT NULL,
    markdown TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (github_user_id, id)
);
CREATE INDEX notes_recent ON notes (github_user_id, updated_at DESC, id);

PRAGMA user_version = 2;
