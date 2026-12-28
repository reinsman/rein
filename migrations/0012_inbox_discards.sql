-- Only the local user's namespace. Preserve a decision across retries and restarts.
CREATE TABLE IF NOT EXISTS acp_discarded_user_intents (
    session_id TEXT NOT NULL REFERENCES local_sessions(id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL,
    PRIMARY KEY (session_id, idempotency_key)
);
