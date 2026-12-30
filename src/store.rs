//! Large, append-only chat and execution data. Configuration lives in JSON files.
use anyhow::Result;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous},
};
use std::path::PathBuf;

#[derive(Clone)]
pub struct LocalStore {
    pub pool: SqlitePool,
}
impl LocalStore {
    pub async fn open(path: PathBuf) -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(std::time::Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await?;
        for migration in [
            include_str!("../migrations/0004_local.sql"),
            include_str!("../migrations/0005_acp.sql"),
            include_str!("../migrations/0007_v2_inbox.sql"),
            include_str!("../migrations/0008_quota_usage.sql"),
            include_str!("../migrations/0009_group_decision.sql"),
            include_str!("../migrations/0010_inbox_intents.sql"),
            include_str!("../migrations/0011_agent_diagnostics.sql"),
            include_str!("../migrations/0012_inbox_discards.sql"),
            include_str!("../migrations/0013_chat_requests.sql"),
        ] {
            sqlx::raw_sql(migration).execute(&pool).await?;
        }
        for (table, column, definition) in [
            ("acp_inbox_messages", "revision", "INTEGER NOT NULL DEFAULT 1"),
            ("group_messages", "target", "TEXT"),
            ("group_messages", "reply_to_message_id", "TEXT"),
            ("group_messages", "request_config", "TEXT"),
            ("group_discussions", "next_speaker", "TEXT"),
            ("group_dispatches", "target_task_id", "TEXT"),
            ("group_dispatches", "target_session_id", "TEXT"),
            (
                "group_dispatches",
                "coordinator",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            (
                "group_dispatches",
                "task_followup",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("local_sessions", "task_id", "TEXT"),
            ("local_sessions", "instructions", "TEXT"),
            ("local_sessions", "chat_context", "TEXT"),
            (
                "local_sessions",
                "group_read_sequence",
                "INTEGER NOT NULL DEFAULT 0",
            ),
            ("acp_turns", "session_id", "TEXT"),
            ("acp_turns", "protocol_version", "INTEGER"),
            ("acp_turns", "origin", "TEXT NOT NULL DEFAULT 'message'"),
            ("acp_turns", "stop_reason", "TEXT"),
            ("acp_turns", "started_at", "TEXT"),
            ("acp_turns", "finished_at", "TEXT"),
            ("acp_attempts", "protocol_version", "INTEGER"),
            ("acp_attempts", "stop_reason", "TEXT"),
            ("acp_session_config", "sandbox_bypass", "TEXT"),
        ] {
            let exists: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name='{column}')"
            ))
            .fetch_one(&pool)
            .await?;
            if !exists {
                sqlx::query(&format!(
                    "ALTER TABLE {table} ADD COLUMN {column} {definition}"
                ))
                .execute(&pool)
                .await?;
            }
        }
        let has_group_config: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('group_dispatches') WHERE name='config')",
        ).fetch_one(&pool).await?;
        if !has_group_config {
            sqlx::raw_sql(include_str!("../migrations/0006_group_config.sql"))
                .execute(&pool)
                .await?;
        }
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS local_sessions_chat_scope ON local_sessions (
                COALESCE(json_extract(chat_context,'$.spec_id'),json_extract(chat_context,'$.requirement_id'))
             ) WHERE chat_context IS NOT NULL",
        )
        .execute(&pool)
        .await?;
        let mut tx = pool.begin().await?;
        let has_role: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pragma_table_info('group_agent_sessions') WHERE name='role')").fetch_one(&mut *tx).await?;
        if !has_role {
            // Keep legacy sessions discoverable, but never resume a mixed-role session.
            sqlx::raw_sql("ALTER TABLE group_agent_sessions RENAME TO legacy_group_sessions;
                CREATE TABLE group_agent_sessions (
                    requirement_id TEXT NOT NULL, agent_id TEXT NOT NULL,
                    role TEXT NOT NULL, session_id TEXT NOT NULL UNIQUE,
                    PRIMARY KEY(requirement_id, agent_id, role)
                );
                INSERT INTO group_agent_sessions SELECT requirement_id, agent_id, 'legacy', session_id FROM legacy_group_sessions;
                DROP TABLE legacy_group_sessions;").execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(Self { pool })
    }
}
