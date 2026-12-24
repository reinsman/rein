CREATE TABLE IF NOT EXISTS group_message_routes (
    message_id TEXT PRIMARY KEY REFERENCES group_messages(id) ON DELETE CASCADE,
    status TEXT NOT NULL,
    decision TEXT,
    action TEXT,
    updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS group_discussions (
    id TEXT PRIMARY KEY REFERENCES group_messages(id) ON DELETE CASCADE,
    requirement_id TEXT NOT NULL,
    members TEXT NOT NULL,
    state TEXT NOT NULL,
    budget INTEGER NOT NULL,
    turns INTEGER NOT NULL DEFAULT 0,
    current_dispatch TEXT,
    version INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS group_active_discussion
ON group_discussions(requirement_id) WHERE state IN ('active','summarizing','paused');
CREATE TABLE IF NOT EXISTS group_discussion_turns (
    discussion_id TEXT NOT NULL REFERENCES group_discussions(id) ON DELETE CASCADE,
    dispatch_id TEXT PRIMARY KEY REFERENCES group_dispatches(request_id) ON DELETE CASCADE,
    is_summary INTEGER NOT NULL DEFAULT 0,
    decision TEXT
);
CREATE TABLE IF NOT EXISTS group_discussion_inputs (
    discussion_id TEXT NOT NULL REFERENCES group_discussions(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL REFERENCES group_messages(id) ON DELETE CASCADE,
    applied INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (discussion_id, message_id)
);
