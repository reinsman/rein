CREATE TABLE IF NOT EXISTS knowledge (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL,
    requirement_id TEXT NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    source TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 1,
    indexed_revision INTEGER NOT NULL DEFAULT 0,
    deleted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS knowledge_scope ON knowledge(project_id, requirement_id, deleted);
