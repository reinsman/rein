-- Original intent is immutable even if the queued body or configuration is edited.
CREATE TABLE IF NOT EXISTS acp_inbox_intents (
    message_id TEXT PRIMARY KEY REFERENCES acp_inbox_messages(id) ON DELETE CASCADE,
    digest TEXT NOT NULL,
    spec_binding TEXT,
    agent_fingerprint TEXT
);

CREATE TABLE IF NOT EXISTS local_instance (
    id INTEGER PRIMARY KEY CHECK(id = 1),
    instance_id TEXT NOT NULL
);
INSERT OR IGNORE INTO local_instance(id, instance_id) VALUES(1, lower(hex(randomblob(16))));

CREATE INDEX IF NOT EXISTS group_routes_pending ON group_message_routes(status) WHERE status = 'awaiting_confirmation';
