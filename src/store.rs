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
        sqlx::raw_sql(include_str!("../migrations/0004_local.sql"))
            .execute(&pool)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0005_acp.sql"))
            .execute(&pool)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0007_v2_inbox.sql"))
            .execute(&pool)
            .await?;
        sqlx::raw_sql(include_str!("../migrations/0008_quota_usage.sql"))
            .execute(&pool)
            .await?;
        for (table, column, definition) in [
            ("local_sessions", "task_id", "TEXT"),
            ("acp_turns", "session_id", "TEXT"),
            ("acp_turns", "protocol_version", "INTEGER"),
            ("acp_turns", "origin", "TEXT NOT NULL DEFAULT 'message'"),
            ("acp_turns", "stop_reason", "TEXT"),
            ("acp_turns", "started_at", "TEXT"),
            ("acp_turns", "finished_at", "TEXT"),
            ("acp_attempts", "protocol_version", "INTEGER"),
            ("acp_attempts", "stop_reason", "TEXT"),
        ] {
            let exists: bool = sqlx::query_scalar(&format!(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name='{column}')"
            ))
            .fetch_one(&pool)
            .await?;
            if !exists {
                sqlx::query(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"))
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
        let has_instructions: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('local_sessions') WHERE name='instructions')",
        )
        .fetch_one(&pool)
        .await?;
        if !has_instructions {
            sqlx::query("ALTER TABLE local_sessions ADD COLUMN instructions TEXT")
                .execute(&pool)
                .await?;
        }
        let has_chat_context: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM pragma_table_info('local_sessions') WHERE name='chat_context')",
        )
        .fetch_one(&pool)
        .await?;
        if !has_chat_context {
            sqlx::query("ALTER TABLE local_sessions ADD COLUMN chat_context TEXT")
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
        Ok(Self { pool })
    }
}
