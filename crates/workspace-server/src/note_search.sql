CREATE INDEX notes_fts ON notes USING fts (title, markdown) WITH (tokenizer = 'ngram');
CREATE MATERIALIZED VIEW note_counts AS
    SELECT github_user_id, COUNT(*) AS total FROM notes GROUP BY github_user_id;
CREATE TABLE note_embeddings (
    github_user_id INTEGER NOT NULL,
    id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    model TEXT NOT NULL,
    dimensions INTEGER NOT NULL,
    embedding BLOB NOT NULL,
    PRIMARY KEY (github_user_id, id),
    FOREIGN KEY (github_user_id, id) REFERENCES notes (github_user_id, id) ON DELETE CASCADE
);
CREATE INDEX note_embedding_lookup ON note_embeddings (github_user_id, model, dimensions);
PRAGMA user_version = 3;
