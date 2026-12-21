use super::{ChatContext, LocalRuntime, MemoryConfig};
use anyhow::{Context, Result, ensure};
use sqlx::{Sqlite, SqliteConnection, Transaction};
use uuid::Uuid;

pub(crate) enum SessionOwner<'a> {
    Agent {
        name: &'a str,
        project_session: bool,
    },
    Workflow(&'a ChatContext),
}

impl LocalRuntime {
    pub(crate) async fn session_was_deleted(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_session_deletions WHERE session_id=?)",
        )
        .bind(id)
        .fetch_one(&self.store.pool)
        .await?)
    }

    pub(crate) async fn delete_chat_session(
        &self,
        owner: SessionOwner<'_>,
        id: &str,
        current: &str,
        delete_remote: bool,
        persist: impl AsyncFnOnce(&mut SqliteConnection) -> Result<()>,
    ) -> Result<()> {
        Uuid::parse_str(id).context("会话 ID 无效")?;
        ensure!(id != current, "请先切换到其他会话，再删除当前会话");
        let _guard = self.operations.lock().await;
        let agent = match owner {
            SessionOwner::Agent {
                name,
                project_session,
            } => {
                let removed: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM local_session_deletions WHERE agent_id=? AND session_id=?)",
                ).bind(name).bind(id).fetch_one(&self.store.pool).await?;
                if removed {
                    return Ok(());
                }
                let project_link: bool = sqlx::query_scalar(
                    "SELECT chat_context IS NOT NULL OR json_extract(instructions,'$.project_id') IS NOT NULL
                     FROM local_sessions WHERE id=? AND agent_id=?
                     AND NOT EXISTS(SELECT 1 FROM local_chat_forks WHERE id=local_sessions.id)",
                )
                .bind(id)
                .bind(name)
                .fetch_optional(&self.store.pool)
                .await?
                .context("会话不存在")?;
                ensure!(
                    !project_session && !project_link,
                    "项目会话关联了需求、Spec 或任务"
                );
                name.to_owned()
            }
            SessionOwner::Workflow(context) => {
                if self.session_was_deleted(id).await? {
                    return Ok(());
                }
                self.scoped_session_agent(context, id)
                    .await?
                    .context("此会话不属于当前讨论")?
            }
        };
        let forks: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM local_chat_forks WHERE source_session_id=? AND deleted=0",
        )
        .bind(id)
        .fetch_all(&self.store.pool)
        .await?;
        let sessions: Vec<&str> = std::iter::once(id)
            .chain(forks.iter().map(String::as_str))
            .collect();
        let session_ids = serde_json::to_string(&sessions)?;
        let runs: Vec<(String, bool)> = sqlx::query_as(
            "SELECT id,json_extract(snapshot,'$.state') IN ('completed','cancelled','failed')
             FROM local_runs WHERE session_id IN (SELECT value FROM json_each(?))",
        )
        .bind(&session_ids)
        .fetch_all(&self.store.pool)
        .await?;
        {
            let active = self.active.lock().await;
            ensure!(
                runs.iter()
                    .all(|(run, ended)| *ended && !active.contains_key(run)),
                "请先结束此会话及其侧边对话中的执行，再删除"
            );
        }
        for session in &sessions {
            self.acp_pool.close(&format!("{agent}:{session}")).await?;
        }
        // System notifications can schedule uploads independently of execution.
        // Keep the upload lock through the purge so a removed OV session cannot be recreated.
        let mut uploads = self.memory_uploads.lock().await;
        for session in &sessions {
            if let Some(upload) = uploads.remove(*session) {
                let _ = upload.await;
            }
        }
        if delete_remote {
            let Some(MemoryConfig::Openviking { base_path, .. }) = self.agents.get(&agent)?.memory
            else {
                anyhow::bail!("此 Agent 当前未接入 OpenViking");
            };
            let saved: Vec<(String, String)> = sqlx::query_as(
                "SELECT session_id,ov_session_id FROM local_ov_sessions
                 WHERE session_id IN (SELECT value FROM json_each(?))",
            )
            .bind(&session_ids)
            .fetch_all(&self.store.pool)
            .await?;
            let mut recordings = Vec::with_capacity(saved.len());
            for (session, ov_id) in saved {
                let recording = self.memory_recording(&base_path, &session).await?;
                ensure!(
                    recording.id == ov_id,
                    "此会话的 OpenViking 连接或记忆路径已变更，请切回原配置后重试，或仅删除本地会话"
                );
                recordings.push(recording);
            }
            for recording in recordings {
                recording
                    .delete()
                    .await
                    .context("删除 OpenViking 会话失败")?;
            }
        }

        let mut transaction = self.store.pool.begin().await?;
        for session in sessions {
            purge_session(&mut transaction, session).await?;
            sqlx::query("INSERT INTO local_session_deletions(session_id,agent_id) VALUES(?,?)")
                .bind(session)
                .bind(&agent)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query("UPDATE local_chat_forks SET deleted=1 WHERE source_session_id=?")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        persist(&mut transaction).await?;
        transaction.commit().await?;
        self.touch();
        drop(uploads);
        Ok(())
    }
}

pub(super) async fn purge_session(
    transaction: &mut Transaction<'_, Sqlite>,
    id: &str,
) -> Result<()> {
    for statement in [
        "DELETE FROM acp_turns WHERE attempt_id IN (SELECT id FROM acp_attempts WHERE session_id=?)",
        "DELETE FROM acp_attempts WHERE session_id=?",
        "DELETE FROM acp_session_config WHERE session_id=?",
        "DELETE FROM acp_queued_prompts WHERE session_id=?",
        "DELETE FROM acp_message_deliveries WHERE session_id=?",
        "DELETE FROM acp_inbox_messages WHERE session_id=?",
        "DELETE FROM acp_session_state WHERE session_id=?",
        "DELETE FROM acp_checkpoints WHERE session_id=?",
        "DELETE FROM local_commands WHERE run_id IN (SELECT id FROM local_runs WHERE session_id=?)",
        "DELETE FROM local_events WHERE run_id IN (SELECT id FROM local_runs WHERE session_id=?)",
        "DELETE FROM local_runs WHERE session_id=?",
        "DELETE FROM local_sessions WHERE id=?",
    ] {
        sqlx::query(statement)
            .bind(id)
            .execute(&mut **transaction)
            .await?;
    }
    Ok(())
}
