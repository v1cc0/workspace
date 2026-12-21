-- Turso cannot alter a table with a dependent materialized view.
DROP VIEW note_counts;
ALTER TABLE notes ADD COLUMN format TEXT NOT NULL DEFAULT 'markdown'
    CHECK (format IN ('markdown', 'mdx'));
CREATE MATERIALIZED VIEW note_counts AS
    SELECT github_user_id, COUNT(*) AS total FROM notes GROUP BY github_user_id;

PRAGMA user_version = 4;
