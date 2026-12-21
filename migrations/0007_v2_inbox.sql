-- Unified SQLite schema for Phase 8.5.1 (ACP v2 lifecycle) and Phase 8.5.2 (Session Inbox & Message Delivery).

CREATE TABLE IF NOT EXISTS acp_session_state (
    session_id TEXT PRIMARY KEY,
    protocol_version INTEGER,
    foreground_state TEXT NOT NULL DEFAULT 'idle',
    stop_reason TEXT,
    background_state TEXT NOT NULL DEFAULT 'unreported',
    background_snapshot TEXT,
    replaying INTEGER NOT NULL DEFAULT 0,
    auto_dispatch_paused INTEGER NOT NULL DEFAULT 0,
    pause_reason TEXT,
    active_turn_id TEXT,
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE TABLE IF NOT EXISTS acp_inbox_messages (
    id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    idempotency_key TEXT,
    sender_kind TEXT NOT NULL,
    sender_id TEXT NOT NULL DEFAULT '',
    delivery_mode TEXT NOT NULL,
    body TEXT NOT NULL,
    config_snapshot TEXT NOT NULL DEFAULT '{}',
    task_id TEXT,
    attempt_id TEXT,
    reply_to_message_id TEXT,
    state TEXT NOT NULL DEFAULT 'queued',
    protocol_message_id TEXT,
    turn_id TEXT,
    error TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    updated_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    delivered_at TEXT,
    UNIQUE(session_id, seq),
    UNIQUE(session_id, idempotency_key)
);

CREATE INDEX IF NOT EXISTS acp_inbox_session_state
    ON acp_inbox_messages(session_id, state, seq);
CREATE INDEX IF NOT EXISTS acp_inbox_attempt
    ON acp_inbox_messages(attempt_id, state);
CREATE INDEX IF NOT EXISTS acp_inbox_task
    ON acp_inbox_messages(task_id, state);

CREATE TABLE IF NOT EXISTS acp_message_deliveries (
    id TEXT PRIMARY KEY,
    message_id TEXT NOT NULL,
    session_id TEXT NOT NULL,
    run_id TEXT,
    attempt_id TEXT,
    turn_id TEXT,
    delivery_mode TEXT NOT NULL,
    protocol_version INTEGER NOT NULL,
    protocol_message_id TEXT,
    state TEXT NOT NULL DEFAULT 'sending',
    error TEXT,
    created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now')),
    acked_at TEXT,
    UNIQUE(message_id, attempt_id)
);

CREATE INDEX IF NOT EXISTS acp_deliveries_turn
    ON acp_message_deliveries(turn_id);
CREATE INDEX IF NOT EXISTS acp_deliveries_protocol_msg
    ON acp_message_deliveries(session_id, protocol_message_id);

CREATE INDEX IF NOT EXISTS acp_deliveries_run ON acp_message_deliveries(run_id);
CREATE INDEX IF NOT EXISTS acp_inbox_pending ON acp_inbox_messages(state,session_id)
    WHERE state IN ('queued','delivering','accepted');
