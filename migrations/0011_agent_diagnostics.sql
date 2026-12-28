CREATE TABLE IF NOT EXISTS acp_agent_diagnostics (
    agent_id TEXT PRIMARY KEY,
    fingerprint TEXT NOT NULL,
    working_directory TEXT NOT NULL,
    diagnostic TEXT NOT NULL,
    sampled_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ','now'))
);

CREATE INDEX IF NOT EXISTS local_runs_pending_interactions ON local_runs(id)
WHERE json_extract(snapshot,'$.state') IN ('waiting_input','waiting_approval');
