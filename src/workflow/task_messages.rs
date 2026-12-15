use super::*;

impl TaskMessage {
    pub(super) fn new(task: &QueueTask, kind: &str, key: &str, content: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            event_key: format!("{}:{}:{kind}:{key}", task.id, task.attempt),
            requirement_id: task.requirement_id.clone(),
            spec_id: task.spec_id.clone(),
            session_id: None,
            task_id: task.id.clone(),
            run_id: task.run_id.clone().or(task.last_run_id.clone()),
            agent_id: task.agent_id.clone().unwrap_or_default(),
            kind: kind.into(),
            content,
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            handoff: task.handoffs.last().map(|handoff| handoff.file.clone()),
            update_request_id: (kind == "completed" && task.spec_id.is_some() && !task.superseded)
                .then(|| Uuid::new_v4().to_string()),
            update_done: false,
            update_error: None,
            memory_sessions: Vec::new(),
        }
    }
}

impl Workflow {
    pub(super) fn publish_task_message(state: &mut Snapshot, mut message: TaskMessage) {
        if !state
            .messages
            .iter()
            .any(|existing| existing.event_key == message.event_key)
        {
            if let Some(spec) = state
                .specs
                .iter()
                .find(|spec| Some(&spec.id) == message.spec_id.as_ref())
            {
                message.session_id = Some(spec.session_id.clone());
                if let Some(agent) = &state.settings.main_agent
                    && spec.agent_id.as_ref().is_none_or(|owner| owner == agent)
                {
                    message.memory_sessions.push(spec.session_id.clone());
                }
            }
            state.messages.push(message);
        }
    }

    pub(super) async fn backfill_task_message_sessions(&self) -> Result<()> {
        // Older notices lack a session ID. Use the memory target when available, or the
        // latest conversation that had already started when the notice was published.
        let sessions: Vec<(String, String, i64)> = sqlx::query_as(
            "SELECT json_extract(s.chat_context,'$.spec_id'),s.id,
                    CAST(ROUND(unixepoch(MIN(r.created_at),'subsec') * 1000) AS INTEGER)
             FROM local_sessions s JOIN local_runs r ON r.session_id=s.id
             WHERE json_extract(s.chat_context,'$.spec_id') IS NOT NULL
             GROUP BY s.id ORDER BY MIN(r.created_at) DESC, MIN(r.rowid) DESC",
        )
        .fetch_all(&self.local.store.pool)
        .await?;
        self.edit(|state| {
            for message in &mut state.messages {
                let Some(spec_id) = message.spec_id.as_ref() else {
                    continue;
                };
                if message.session_id.is_none() {
                    message.session_id = message.memory_sessions.first().cloned().or_else(|| {
                        sessions
                            .iter()
                            .find(|(spec, _, started)| {
                                spec == spec_id && *started <= message.created_at as i64
                            })
                            .map(|(_, session, _)| session.clone())
                    });
                }
            }
            Ok(())
        })
        .await
    }

    pub(super) async fn upload_task_messages(&self) -> Result<()> {
        let agents: Vec<String> = self
            .local
            .agents
            .list()?
            .into_iter()
            .filter(|agent| agent.memory_enabled())
            .map(|agent| agent.name)
            .collect();
        if agents.is_empty() {
            return Ok(());
        }
        let pending: Vec<(String, String, String, String)> = sqlx::query_as(
            "SELECT s.id,s.agent_id,json_extract(message.value,'$.id'),json_extract(message.value,'$.content')
             FROM workflow_state w, json_each(w.snapshot,'$.messages') message,
                  json_each(message.value,'$.memory_sessions') target
             JOIN local_sessions s ON s.id=target.value AND json_extract(s.chat_context,'$.spec_id') IS NOT NULL
             WHERE s.agent_id IN (SELECT value FROM json_each(?))
               AND NOT EXISTS (SELECT 1 FROM local_ov_system_messages sent
                   WHERE sent.session_id=s.id AND sent.message_id=json_extract(message.value,'$.id'))
             ORDER BY message.key LIMIT 32",
        ).bind(serde_json::to_string(&agents)?).fetch_all(&self.local.store.pool).await?;
        for (session, agent, message, content) in pending {
            if let Err(error) = self
                .local
                .upload_system_message(session, &agent, message.clone(), content)
                .await
            {
                eprintln!("reind: OpenViking system message {message} upload failed: {error:#}");
            }
        }
        Ok(())
    }

    pub async fn retry_task_update(&self, id: &str) -> Result<()> {
        self.edit(|state| {
            let message = state
                .messages
                .iter_mut()
                .find(|message| message.id == id)
                .context("Task message not found")?;
            ensure!(
                message.update_error.is_some() && message.update_request_id.is_some(),
                "document update has not failed"
            );
            message.update_request_id = Some(Uuid::new_v4().to_string());
            message.update_error = None;
            Ok(())
        })
        .await
    }

    pub(super) async fn update_task_documents(&self) -> Result<()> {
        let mut guard = self.state.lock().await;
        let waiting = |m: &TaskMessage| {
            m.update_request_id.is_some() && !m.update_done && m.update_error.is_none()
        };
        if !guard.messages.iter().any(waiting) {
            return Ok(());
        }
        let active:Vec<(Option<String>,String)>=sqlx::query_as(
            "SELECT json_extract(s.chat_context,'$.spec_id'),r.request_id FROM local_runs r JOIN local_sessions s ON s.id=r.session_id
             WHERE json_extract(r.snapshot,'$.state') NOT IN ('completed','failed','cancelled')"
        ).fetch_all(&self.local.store.pool).await?;
        let Some(index) = guard.messages.iter().position(|message| {
            waiting(message)
                && !active.iter().any(|(id, request)| {
                    id == &message.spec_id || Some(request) == message.update_request_id.as_ref()
                })
                && guard
                    .tasks
                    .iter()
                    .any(|task| task.id == message.task_id && !task.superseded)
                && guard.specs.iter().any(|spec| {
                    Some(&spec.id) == message.spec_id.as_ref() && !self.has_plan_changes(spec)
                })
        }) else {
            return Ok(());
        };
        let mut state = guard.clone();
        let message = state.messages[index].clone();
        let request_id = message.update_request_id.clone().unwrap();
        let spec = state
            .specs
            .iter()
            .find(|spec| Some(&spec.id) == message.spec_id.as_ref())
            .context("Spec not found")?
            .clone();
        let task = state
            .tasks
            .iter()
            .find(|t| t.id == message.task_id)
            .context("task not found")?;
        let mut report = match self.project_progress(&state, &spec) {
            Ok(()) => {
                state.messages[index].update_done = true;
                TaskMessage::new(
                    task,
                    "document_updated",
                    &request_id,
                    "Rein 已同步 tasks.md 的任务和验收进度。".into(),
                )
            }
            Err(error) => {
                state.messages[index].update_error = Some(format!("{error:#}"));
                TaskMessage::new(
                    task,
                    "update_failed",
                    &request_id,
                    format!("tasks.md 同步失败，可重试。{error:#}"),
                )
            }
        };
        report.agent_id = "rein-system".into();
        report.run_id = None;
        report.handoff = None;
        Self::publish_task_message(&mut state, report);
        self.commit(&state).await?;
        *guard = state;
        Ok(())
    }

    fn project_progress(&self, state: &Snapshot, spec: &Spec) -> Result<()> {
        let path = self.spec_dir(spec).join("tasks.md");
        let original = read_text(&path)?;
        let requirements = read_text(&self.spec_dir(spec).join("requirements.md"))?;
        ensure!(
            markdown::plan(&requirements, &original)? == spec.plan,
            "任务定义已变更，请先应用计划"
        );
        let tasks: Vec<_> = state
            .tasks
            .iter()
            .filter(|t| {
                t.spec_id.as_ref() == Some(&spec.id)
                    && !t.superseded
                    && t.status == TaskStatus::Done
            })
            .collect();
        let done = tasks
            .iter()
            .filter(|t| {
                t.role == Role::Coding && t.result.as_ref().is_some_and(|r| r.outcome == "passed")
            })
            .filter_map(|t| t.plan_id.clone())
            .collect();
        let mut projected = markdown::project_plan_progress(&original, &done);
        if spec.round > 0 {
            let mut rows = String::new();
            for criterion in &spec.plan.criteria {
                let result = tasks
                    .iter()
                    .find(|task| {
                        task.role == Role::Review
                            && task.round == spec.round
                            && task.criterion_id.as_ref() == Some(&criterion.id)
                    })
                    .and_then(|task| task.result.as_ref());
                let outcome = result.map_or("pending", |r| r.outcome.as_str());
                rows.push_str(&format!("- {}: {}", criterion.id, outcome));
                if let Some(result) = result {
                    let evidence: String = result
                        .evidence
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .chars()
                        .take(300)
                        .collect();
                    rows.push_str(&format!(" — {evidence}"));
                }
                rows.push('\n');
            }
            markdown::insert_verification(&mut projected, &rows);
        }
        ensure!(
            markdown::revision(&requirements, &projected)
                == markdown::revision(&requirements, &original),
            "同步会改变计划定义"
        );
        ensure!(projected.len() <= 128 * 1024, "进度文档超过 128 KiB");
        if projected != original {
            ensure!(read_text(&path)? == original, "任务文档已变化，请重试");
            write_text(&path, &projected)?;
        }
        Ok(())
    }
}
