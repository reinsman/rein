use super::{LocalRuntime, MemoryConfig, memory};
use anyhow::{Context, Result, ensure};
use sqlx::{Sqlite, Transaction};
use uuid::Uuid;

impl LocalRuntime {
    pub(super) async fn session_was_deleted(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_session_deletions WHERE session_id=?)",
        )
        .bind(id)
        .fetch_one(&self.store.pool)
        .await?)
    }

    pub(crate) async fn delete_agent_session(
        &self,
        agent: &str,
        id: &str,
        current: &str,
        delete_remote: bool,
        project_session: bool,
    ) -> Result<()> {
        Uuid::parse_str(id).context("会话 ID 无效")?;
        ensure!(id != current, "请先切换到其他会话，再删除当前会话");
        let _guard = self.operations.lock().await;
        let removed: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_session_deletions WHERE agent_id=? AND session_id=?)",
        ).bind(agent).bind(id).fetch_one(&self.store.pool).await?;
        if removed {
            return Ok(());
        }
        let project_link: bool = sqlx::query_scalar(
            "SELECT json_extract(instructions,'$.project_id') IS NOT NULL
             FROM local_sessions WHERE id=? AND agent_id=?
             AND NOT EXISTS(SELECT 1 FROM local_chat_forks WHERE id=local_sessions.id)",
        )
        .bind(id)
        .bind(agent)
        .fetch_optional(&self.store.pool)
        .await?
        .context("会话不存在")?;
        ensure!(
            !project_session && !project_link,
            "项目会话关联了需求、Spec 或任务"
        );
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
        {
            let mut uploads = self.memory_uploads.lock().await;
            for session in &sessions {
                if let Some(upload) = uploads.get_mut(*session) {
                    let _ = upload.await;
                    uploads.remove(*session);
                }
            }
        }
        if delete_remote {
            let Some(MemoryConfig::Openviking { base_path, .. }) = self.agents.get(agent)?.memory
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
            let recordings = saved.iter().map(|(session, ov_id)| {
                let recording = memory::Recording::new(&self.directory, &base_path, session)?;
                ensure!(&recording.id == ov_id,
                    "此会话的 OpenViking 连接或记忆路径已变更，请切回原配置后重试，或仅删除本地会话");
                Ok(recording)
            }).collect::<Result<Vec<_>>>()?;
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
                .bind(agent)
                .execute(&mut *transaction)
                .await?;
        }
        sqlx::query("UPDATE local_chat_forks SET deleted=1 WHERE source_session_id=?")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        for fork in forks {
            self.remove_fork_file(&fork);
        }
        Ok(())
    }
}

pub(super) async fn purge_session(
    transaction: &mut Transaction<'_, Sqlite>,
    id: &str,
) -> Result<()> {
    for statement in [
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
