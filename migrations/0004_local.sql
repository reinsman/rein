CREATE TABLE IF NOT EXISTS local_sessions (
    id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL,
    config_hash TEXT NOT NULL,
    native_id TEXT,
    context_id TEXT,
    blocked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS local_runs (
    id TEXT PRIMARY KEY,
    request_id TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    prompt TEXT NOT NULL,
    snapshot TEXT NOT NULL,
    version INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE INDEX IF NOT EXISTS local_runs_agent ON local_runs(agent_id, created_at);
CREATE INDEX IF NOT EXISTS local_runs_session ON local_runs(session_id);
CREATE INDEX IF NOT EXISTS local_runs_active
    ON local_runs(agent_id, session_id)
    WHERE json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled');
CREATE TABLE IF NOT EXISTS local_session_deletions (
    session_id TEXT PRIMARY KEY NOT NULL,
    agent_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS local_spec_chat_heads (
    spec_id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS local_ov_sessions (
    session_id TEXT NOT NULL REFERENCES local_sessions(id) ON DELETE CASCADE,
    ov_session_id TEXT NOT NULL,
    PRIMARY KEY (session_id, ov_session_id)
);
CREATE TABLE IF NOT EXISTS local_events (
    run_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (run_id, sequence)
);
CREATE TABLE IF NOT EXISTS local_commands (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    payload TEXT NOT NULL,
    ack TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_mention_reads (
    message_key TEXT PRIMARY KEY NOT NULL
);
CREATE TABLE IF NOT EXISTS local_chat_forks (
    id TEXT PRIMARY KEY NOT NULL,
    source_session_id TEXT NOT NULL,
    source_run_id TEXT NOT NULL,
    working_directory TEXT NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS local_chat_forks_source
    ON local_chat_forks(source_session_id, source_run_id) WHERE deleted=0;
CREATE TABLE IF NOT EXISTS local_ov_system_messages (
    session_id TEXT NOT NULL REFERENCES local_sessions(id) ON DELETE CASCADE,
    message_id TEXT NOT NULL,
    PRIMARY KEY (session_id, message_id)
);
CREATE TABLE IF NOT EXISTS group_messages (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    id TEXT NOT NULL UNIQUE,
    requirement_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    agent_id TEXT,
    peer_id TEXT,
    content TEXT NOT NULL,
    parts TEXT,
    run_id TEXT,
    created_at INTEGER NOT NULL,
    sync_to_ov INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS group_messages_scope ON group_messages(requirement_id, sequence);
CREATE TABLE IF NOT EXISTS group_dispatches (
    request_id TEXT PRIMARY KEY NOT NULL,
    message_id TEXT NOT NULL REFERENCES group_messages(id),
    agent_id TEXT NOT NULL,
    prompt TEXT NOT NULL,
    done INTEGER NOT NULL DEFAULT 0,
    UNIQUE (message_id, agent_id)
);
CREATE INDEX IF NOT EXISTS group_dispatches_pending ON group_dispatches(done, message_id);
CREATE TABLE IF NOT EXISTS group_agent_sessions (
    requirement_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    session_id TEXT NOT NULL UNIQUE,
    PRIMARY KEY (requirement_id, agent_id)
);
CREATE TABLE IF NOT EXISTS group_ov_sessions (
    requirement_id TEXT NOT NULL,
    connection_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    last_sequence INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (requirement_id, connection_id)
);
CREATE TABLE IF NOT EXISTS group_migrations (
    name TEXT PRIMARY KEY NOT NULL
);

CREATE TABLE IF NOT EXISTS task_creation_receipts (
    key TEXT PRIMARY KEY NOT NULL,
    payload TEXT NOT NULL,
    response TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS agent_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    agent_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    role TEXT NOT NULL,
    requirement_id TEXT,
    spec_id TEXT,
    task_id TEXT,
    action TEXT NOT NULL,
    method TEXT NOT NULL,
    resource TEXT NOT NULL,
    outcome TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS agent_audit_agent_idx ON agent_audit(agent_id,id);

CREATE TABLE IF NOT EXISTS workflow_settings (
    id INTEGER PRIMARY KEY CHECK(id=1),
    data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS workflow_specs (
    position INTEGER NOT NULL,
    id TEXT PRIMARY KEY NOT NULL,
    requirement_id TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_specs_pos ON workflow_specs(position);
CREATE INDEX IF NOT EXISTS workflow_specs_req ON workflow_specs(requirement_id);

CREATE TABLE IF NOT EXISTS workflow_tasks (
    position INTEGER NOT NULL,
    id TEXT PRIMARY KEY NOT NULL,
    requirement_id TEXT NOT NULL,
    spec_id TEXT,
    superseded INTEGER NOT NULL DEFAULT 0,
    run_id TEXT,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_tasks_pos ON workflow_tasks(position);
CREATE INDEX IF NOT EXISTS workflow_tasks_req ON workflow_tasks(requirement_id);

CREATE TABLE IF NOT EXISTS workflow_conversations (
    position INTEGER NOT NULL,
    id TEXT PRIMARY KEY NOT NULL,
    requirement_id TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_conversations_pos ON workflow_conversations(position);

CREATE TABLE IF NOT EXISTS workflow_messages (
    position INTEGER NOT NULL,
    id TEXT PRIMARY KEY NOT NULL,
    requirement_id TEXT NOT NULL,
    spec_id TEXT,
    task_id TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    data TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS workflow_messages_pos ON workflow_messages(position);
CREATE INDEX IF NOT EXISTS workflow_messages_req ON workflow_messages(requirement_id);

CREATE TABLE IF NOT EXISTS pending_project_deletions (
    kind TEXT NOT NULL,
    id TEXT NOT NULL,
    PRIMARY KEY(kind, id)
);

-- Agent-originated deferred Spec starts and durable continuation notifications.
CREATE TABLE IF NOT EXISTS coordination_spec_starts (
    spec_id TEXT PRIMARY KEY,
    origin TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    error TEXT
);
CREATE TABLE IF NOT EXISTS coordination_events (
    event_key TEXT PRIMARY KEY,
    object_id TEXT NOT NULL,
    requirement_id TEXT NOT NULL,
    origin TEXT NOT NULL,
    request_id TEXT NOT NULL UNIQUE,
    payload TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    error TEXT
);
CREATE INDEX IF NOT EXISTS coordination_events_queue ON coordination_events(state);
CREATE INDEX IF NOT EXISTS coordination_events_object ON coordination_events(object_id);
