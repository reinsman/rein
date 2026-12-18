use super::*;
use crate::{
    execution::LocalRun,
    local::{Project, Requirement, SessionOwner, terminal},
};
use serde_json::Value;

pub(super) enum SpecChatHead {
    Empty,
    Deleted,
    Run { run: Box<LocalRun>, prompt: String },
}

impl ChatContext {
    pub(super) fn new(project: &Project, requirement: &Requirement, spec: Option<&Spec>) -> Self {
        Self {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            requirement_id: requirement.id.clone(),
            requirement_title: requirement.title.clone(),
            spec_id: spec.map(|spec| spec.id.clone()),
            spec_title: spec.map(|spec| spec.title.clone()),
        }
    }
}

impl Workflow {
    fn chat_context(&self, state: &Snapshot, id: &str, is_spec: bool) -> Result<ChatContext> {
        let spec = if is_spec {
            Some(
                state
                    .specs
                    .iter()
                    .find(|spec| spec.id == id)
                    .context("Spec not found")?,
            )
        } else {
            None
        };
        let (project, requirement) =
            self.requirement(spec.map_or(id, |spec| spec.requirement_id.as_str()))?;
        Ok(ChatContext::new(&project, &requirement, spec))
    }

    pub(crate) async fn spec_history(
        &self,
        id: &str,
        session: &str,
        before: &str,
    ) -> Result<Value> {
        let state = self.state.lock().await;
        let context = self.chat_context(&state, id, true)?;
        let session = if session.is_empty() || self.local.session_was_deleted(session).await? {
            &state
                .specs
                .iter()
                .find(|spec| spec.id == id)
                .unwrap()
                .session_id
        } else {
            session
        };
        self.local
            .chat_history("", session, before, Some(&context))
            .await
    }

    pub(crate) async fn switch_spec_session(
        &self,
        id: &str,
        session: Option<String>,
    ) -> Result<(String, ChatContext)> {
        let mut guard = self.state.lock().await;
        let mut next = guard.clone();
        let context = self.chat_context(&next, id, true)?;
        let agent = next
            .settings
            .main_agent
            .clone()
            .context("configure the main Agent first")?;
        let spec = next.specs.iter_mut().find(|spec| spec.id == id).unwrap();
        let session = match session {
            Some(session) => {
                let owner = self
                    .local
                    .scoped_session_agent(&context, &session)
                    .await?
                    .context("此会话不属于当前讨论")?;
                ensure!(owner == agent, "此会话由此前的主 Agent 创建，只能查看历史");
                session
            }
            None => Uuid::new_v4().to_string(),
        };
        if session != spec.session_id {
            let busy: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM local_runs WHERE session_id=?
                 AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled'))",
            )
            .bind(&spec.session_id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(!busy, "请等待当前会话执行结束后再切换");
        }
        if spec.session_id != session {
            spec.clear_chat_execution_error();
        }
        spec.session_id.clone_from(&session);
        spec.agent_id = Some(agent);
        self.commit(&guard, &next).await?;
        *guard = next;
        Ok((session, context))
    }

    pub(crate) async fn delete_spec_session(
        &self,
        id: &str,
        session: &str,
        viewed: &str,
        delete_remote: bool,
    ) -> Result<()> {
        let mut guard = self.state.lock().await;
        let context = self.chat_context(&guard, id, true)?;
        let index = guard.specs.iter().position(|spec| spec.id == id).unwrap();
        ensure!(
            guard.specs[index].session_id != session,
            "请先切换到其他会话，再删除当前会话"
        );
        let mut next = guard.clone();
        let head = self.latest_spec_chat(&next.specs[index]).await?;
        let spec_head = if let SpecChatHead::Run { run, .. } = &head
            && run.session_id == session
        {
            ensure!(terminal(&run.state), "请先结束此会话中的执行，再删除");
            if let Err(error) = self.reconcile_spec_chat(&mut next, index, &head) {
                next.specs[index].error = Some(format!("Spec 文档同步失败：{error:#}"));
            }
            Some(run.run_id.clone())
        } else {
            None
        };
        let changed = spec_head.is_some();

        self.local
            .delete_chat_session(
                SessionOwner::Workflow(&context),
                session,
                viewed,
                delete_remote,
                async |connection| {
                    if let Some(run_id) = spec_head {
                        // The last planning run's outcome is projected above. Keep its identity so
                        // an earlier run cannot be replayed after its transcript has been removed.
                        sqlx::query(
                            "INSERT INTO local_spec_chat_heads(spec_id,run_id) VALUES(?,?)
                                 ON CONFLICT(spec_id) DO NOTHING",
                        )
                        .bind(id)
                        .bind(run_id)
                        .execute(&mut *connection)
                        .await?;
                    }
                    if changed {
                        Self::write_diff(connection, Some(&guard), &next).await?;
                    }
                    Ok(())
                },
            )
            .await?;
        if changed {
            *guard = next;
        }
        Ok(())
    }

    pub(super) async fn latest_spec_chat(&self, spec: &Spec) -> Result<SpecChatHead> {
        let head: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT r.snapshot,r.prompt FROM local_spec_chat_heads h
             LEFT JOIN local_runs r ON r.id=h.run_id WHERE h.spec_id=?",
        )
        .bind(&spec.id)
        .fetch_optional(&self.local.store.pool)
        .await?;
        let record: Option<(String, String)> = match head {
            Some((Some(snapshot), Some(prompt))) => Some((snapshot, prompt)),
            Some(_) => return Ok(SpecChatHead::Deleted),
            None => sqlx::query_as(
                "SELECT snapshot,prompt FROM local_runs WHERE rowid=(
                    SELECT MAX((SELECT MAX(rowid) FROM local_runs WHERE session_id=s.id))
                    FROM local_sessions s WHERE s.id=?1 OR (
                        s.chat_context IS NOT NULL
                        AND COALESCE(json_extract(s.chat_context,'$.spec_id'),json_extract(s.chat_context,'$.requirement_id'))=?2
                        AND json_extract(s.chat_context,'$.spec_id')=?2
                    )
                 )",
            ).bind(&spec.session_id).bind(&spec.id)
             .fetch_optional(&self.local.store.pool).await?,
        };
        match record {
            Some((snapshot, prompt)) => Ok(SpecChatHead::Run {
                run: Box::new(serde_json::from_str(&snapshot)?),
                prompt,
            }),
            None => Ok(SpecChatHead::Empty),
        }
    }

    pub(super) async fn backfill_chat_contexts(&self) -> Result<()> {
        let state = self.state.lock().await;
        let mut contexts = HashMap::new();
        for chat in &state.conversations {
            if let Ok(context) = self.chat_context(&state, &chat.requirement_id, false) {
                contexts.insert(chat.session_id.clone(), context);
            }
        }
        let specs: HashMap<_, _> = state
            .specs
            .iter()
            .filter_map(|spec| {
                Some((
                    spec.id.as_str(),
                    self.chat_context(&state, &spec.id, true).ok()?,
                ))
            })
            .collect();
        if !specs.is_empty() {
            // A former main Agent's session may predate the current Spec pointer.
            let runs: Vec<(String, String)> = sqlx::query_as(
                "SELECT s.id,r.prompt FROM local_sessions s JOIN local_runs r ON r.rowid=(
                    SELECT MIN(rowid) FROM local_runs WHERE session_id=s.id
                 ) WHERE s.chat_context IS NULL AND r.prompt LIKE 'Use the installed rein-spec skill. You are the main Spec Agent.%'",
            ).fetch_all(&self.local.store.pool).await?;
            for (session, prompt) in runs {
                let message: Option<Value> = prompt
                    .rsplit_once(spec_chat::USER_MESSAGE)
                    .and_then(|(_, message)| serde_json::from_str(message).ok());
                let context = message
                    .as_ref()
                    .and_then(|message| message["spec_id"].as_str())
                    .and_then(|id| specs.get(id));
                if let Some(context) = context {
                    contexts.insert(session, context.clone());
                }
            }
            for spec in &state.specs {
                if let Some(context) = specs.get(spec.id.as_str()) {
                    contexts.insert(spec.session_id.clone(), context.clone());
                }
            }
        }
        let mut tx = self.local.store.pool.begin().await?;
        for (session, context) in contexts {
            sqlx::query(
                "UPDATE local_sessions SET chat_context=? WHERE id=? AND chat_context IS NULL",
            )
            .bind(serde_json::to_string(&context)?)
            .bind(session)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}
