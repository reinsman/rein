-- Phase 8.6.1: Account Quota, Session Context Occupancy / Cost, and Idempotent Turn Token Usage.

CREATE TABLE IF NOT EXISTS acp_agent_quota (
    agent_id TEXT PRIMARY KEY,
    auth_scope TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'unsupported',
    pools_json TEXT,
    last_error TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE TABLE IF NOT EXISTS acp_session_context (
    session_id TEXT PRIMARY KEY,
    context_used INTEGER,
    context_size INTEGER,
    cost_amount REAL,
    cost_currency TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE TABLE IF NOT EXISTS acp_turn_usage (
    turn_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    run_id TEXT,
    attempt_id TEXT,
    task_id TEXT,
    model TEXT,
    protocol_version INTEGER,
    source TEXT NOT NULL DEFAULT 'unknown',
    input_tokens INTEGER,
    output_tokens INTEGER,
    total_tokens INTEGER,
    thought_tokens INTEGER,
    cached_read_tokens INTEGER,
    cached_write_tokens INTEGER,
    cost_delta REAL,
    cost_currency TEXT,
    cost_source TEXT,
    recorded_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE INDEX IF NOT EXISTS acp_turn_usage_session ON acp_turn_usage(session_id, recorded_at);
CREATE INDEX IF NOT EXISTS acp_turn_usage_task ON acp_turn_usage(task_id, recorded_at);
CREATE INDEX IF NOT EXISTS acp_turn_usage_run ON acp_turn_usage(run_id);
