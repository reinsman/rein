CREATE TABLE IF NOT EXISTS acp_agent_capabilities (
    agent_id TEXT PRIMARY KEY,
    initialized TEXT NOT NULL,
    session_options TEXT,
    config_fingerprint TEXT,
    working_directory TEXT,
    last_error TEXT,
    probed_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE TABLE IF NOT EXISTS acp_session_config (
    session_id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL DEFAULT 0,
    desired TEXT NOT NULL DEFAULT '{}',
    effective TEXT NOT NULL DEFAULT '[]',
    baseline TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS acp_attempts (
    id TEXT PRIMARY KEY,
    run_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    requested_config TEXT NOT NULL,
    effective_config TEXT NOT NULL DEFAULT '[]',
    state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS acp_turns (
    id TEXT PRIMARY KEY,
    attempt_id TEXT NOT NULL,
    prompt TEXT NOT NULL,
    requested_config TEXT NOT NULL,
    effective_config TEXT NOT NULL DEFAULT '[]',
    state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS acp_queued_prompts (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    run_id TEXT,
    prompt TEXT NOT NULL,
    config_snapshot TEXT NOT NULL,
    interrupt INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL DEFAULT 'queued',
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
CREATE TABLE IF NOT EXISTS acp_checkpoints (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    run_id TEXT NOT NULL,
    agent_id TEXT NOT NULL,
    task_id TEXT,
    spec_id TEXT,
    requirement_id TEXT,
    snapshot TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS acp_checkpoints_session ON acp_checkpoints(session_id,created_at);
CREATE INDEX IF NOT EXISTS acp_checkpoints_task ON acp_checkpoints(task_id,created_at);
CREATE TABLE IF NOT EXISTS acp_task_reports (
    run_id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    result TEXT NOT NULL,
    handoff_body TEXT NOT NULL,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);
