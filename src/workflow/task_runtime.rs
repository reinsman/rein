use super::*;
use crate::local::terminal;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const BROWSER_TEST_GUIDANCE: &str = "Run browser tests headlessly by default, including screenshot and visual checks. Use the project's headless test command or launch a separate headless browser process. Do not open or focus a desktop browser, connect to the user's running browser (for example via an extension or CDP), or use headed/debug test modes unless the user explicitly asks for a visible browser. If a check cannot run headlessly, report the limitation instead of switching to a visible browser.";

fn pickup_agent<'a>(
    state: &Snapshot,
    task: &QueueTask,
    agents: &'a [crate::agents::AgentConfig],
    busy: &HashSet<String>,
) -> std::result::Result<&'a crate::agents::AgentConfig, &'static str> {
    if task.superseded {
        return Err("SUPERSEDED");
    }
    if task.status != TaskStatus::Todo {
        return Err("NOT_PENDING");
    }
    if task.error.is_some() {
        return Err("EXECUTION_ERROR");
    }
    if task.paused {
        return Err("TASK_PAUSED");
    }
    if let Some(spec_id) = &task.spec_id {
        if state.tasks.iter().any(|other| {
            other.spec_id.as_ref() == Some(spec_id)
                && other.superseded
                && other.status == TaskStatus::Running
        }) {
            return Err("PREVIOUS_PLAN_RUNNING");
        }
        if !task.manual
            && let Some(spec) = state.specs.iter().find(|spec| &spec.id == spec_id)
        {
            if spec.paused {
                return Err("SPEC_PAUSED");
            }
            if spec.phase == Phase::Building
                && let Some(id) = &task.plan_id
            {
                for item in spec.plan.tasks.iter().take_while(|item| &item.id != id) {
                    if !state.tasks.iter().any(|other| {
                        other.spec_id.as_ref() == Some(spec_id)
                            && !other.superseded
                            && other.plan_id.as_ref() == Some(&item.id)
                            && other.status == TaskStatus::Done
                    }) {
                        return Err("PREDECESSOR_PENDING");
                    }
                }
            }
        }
    }
    if !task.manual && !state.settings.automatic {
        return Err("AUTOMATIC_DISABLED");
    }
    let roles = match task.role {
        Role::Coding => &state.settings.coding_agents,
        Role::Review => &state.settings.review_agents,
    };
    if roles.is_empty() {
        return Err("ROLE_UNASSIGNED");
    }
    let mut reason = "AGENTS_OFFLINE";
    for name in roles {
        if task
            .preferred_agent
            .as_ref()
            .is_some_and(|preferred| preferred != name)
        {
            continue;
        }
        if let Some(agent) = agents
            .iter()
            .find(|agent| &agent.name == name && agent.enabled)
        {
            if !busy.contains(name)
                && !state.tasks.iter().any(|other| {
                    other.status == TaskStatus::Running && other.agent_id.as_ref() == Some(name)
                })
            {
                return Ok(agent);
            }
            reason = "AGENTS_BUSY";
        }
    }
    Err(reason)
}

impl Workflow {
    pub(crate) async fn busy_agents(&self) -> Result<HashSet<String>> {
        let names: Vec<String> = sqlx::query_scalar("SELECT DISTINCT agent_id FROM local_runs WHERE json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')").fetch_all(&self.local.store.pool).await?;

        Ok(names.into_iter().collect())
    }

    pub(crate) async fn task_status(
        &self,
        state: &Snapshot,
        tasks: Vec<&QueueTask>,
    ) -> Result<Vec<serde_json::Value>> {
        let agents = self.local.agents.list()?;
        let busy = self.busy_agents().await?;
        let projects = self.local.projects()?;
        let mut results = Vec::with_capacity(tasks.len());
        for task in tasks {
            let blocker = match pickup_agent(state, task, &agents, &busy) {
                Err("NOT_PENDING") => None,
                Err(code) => Some(code),
                Ok(_) => {
                    let project = projects
                        .iter()
                        .find(|p| p.requirements.iter().any(|r| r.id == task.requirement_id));
                    match project {
                        Some(project) => self.directory_blocker(project),
                        None => Some("REQUIREMENT_UNAVAILABLE"),
                    }
                }
            };
            results.push(serde_json::json!({
                "task_id":task.id, "requirement_id":task.requirement_id,"spec_id":task.spec_id,
                "title":task.title, "agent_id":task.agent_id, "status":task.status,
                "execution_state":task.execution_state, "role":task.role,
                "error":task.error, "blocked_reason":blocker,
            }));
        }
        Ok(results)
    }

    fn directory_blocker(
        &self,
        project: &crate::local::Project,
    ) -> Option<&'static str> {
        let Some(_) = project
            .preferred_directory
            .as_ref()
            .or(project.directories.first())
        else {
            let managed = self.local.project_managed_workspace(&project.id);
            if !managed.exists() {
                return None;
            }
            let Ok(canonical) = managed.canonicalize() else {
                return Some("DIRECTORY_UNAVAILABLE");
            };
            if !canonical.is_dir() {
                return Some("DIRECTORY_UNAVAILABLE");
            }
            let mode = crate::execution::LOCAL_LOCK_MODE;
            return self.local.execution.pickup_blocker(&[canonical], mode);
        };
        let mut paths = Vec::new();
        for path in &project.directories {
            let Ok(canonical) = path.canonicalize() else {
                return Some("DIRECTORY_UNAVAILABLE");
            };
            if !canonical.is_dir() {
                return Some("DIRECTORY_UNAVAILABLE");
            }
            paths.push(canonical);
        }
        let mode = crate::execution::LOCAL_LOCK_MODE;
        self.local.execution.pickup_blocker(&paths, mode)
    }

    pub async fn task_chat(
        &self,
        id: &str,
        run_id: &str,
        prompt: String,
        request_id: String,
    ) -> Result<crate::execution::LocalRun> {
        self.task_chat_with_config(
            id,
            run_id,
            prompt,
            request_id,
            None,
            Default::default(),
        )
        .await
    }

    pub(super) async fn task_chat_with_config(
        &self,
        id: &str,
        run_id: &str,
        prompt: String,
        request_id: String,
        group: Option<(&str, &str)>,
        config: crate::acp::config::ConfigOverrides,
    ) -> Result<crate::execution::LocalRun> {
        let expected_session = group.map(|(session, _)| session);
        let source_message_id = group.map(|(_, message)| message.to_owned());
        let state = self.state.lock().await;
        let task = state
            .tasks
            .iter()
            .find(|task| task.id == id)
            .context("task not found")?;
        ensure!(
            task.status != TaskStatus::Running && task.last_run_id.as_deref() == Some(run_id),
            "task session changed or is still executing"
        );
        let record = self.local.get(run_id, 0).await?;
        ensure!(
            expected_session.is_none_or(|session| session == record.run.session_id),
            "task execution session changed"
        );
        ensure!(
            terminal(&record.run.state),
            "task execution has not stopped"
        );
        let (directory, project) = match record.run.working_directory {
            Some(directory) => (
                directory,
                self.requirement(&task.requirement_id)
                    .ok()
                    .map(|(project, _)| project),
            ),
            None => {
                let (project, _) = self.requirement(&task.requirement_id)?;
                let directory = self.local.ensure_project_workspace(&project)?;
                (directory, Some(project))
            }
        };
        let memory_prompt = Some(prompt.clone());
        let mut context = self.task_run_context(task);
        context.config.overlay(config);
        self.local
            .start_with_context(
                record.agent_id,
                Some(record.run.session_id),
                prompt,
                request_id,
                RunContext {
                    directory: Some(directory),
                    project,
                    memory_prompt,
                    source_message_id,
                    ..context
                },
            )
            .await
    }

    pub fn spawn_tasks(&self, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
        let runtime = self.clone();
        let mut local_rx = self.local.subscribe();
        let mut workflow_rx = self.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_millis(1500));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tick.tick() => {}
                    Ok(()) = local_rx.changed() => {}
                    Ok(()) = workflow_rx.changed() => {}
                }
                if let Err(error) = runtime.task_tick().await {
                    eprintln!("reind: task runtime: {error:#}");
                }
            }
        })
    }
    async fn task_tick(&self) -> Result<()> {
        let mut guard = self.state.lock().await;
        if guard.tasks.is_empty() {
            return Ok(());
        }
        let mut next = guard.clone();
        let mut messages = Vec::new();
        for task in &mut next.tasks {
            if task.status != TaskStatus::Running {
                continue;
            }
            let Some(id) = &task.run_id else {
                continue;
            };
            // A follow-up Run and Delivery commit before the workflow snapshot.
            // Recover the newest link for this attempt if that second write was interrupted.
            let attempt_key = format!("{}:a{}", task.id, task.attempt);
            let snapshot: String = sqlx::query_scalar(
                "SELECT r.snapshot FROM local_runs r
                 WHERE r.session_id=(SELECT session_id FROM local_runs WHERE id=?)
                   AND (r.id=? OR EXISTS(
                       SELECT 1 FROM acp_message_deliveries d
                       JOIN acp_inbox_messages m ON m.id=d.message_id
                       WHERE d.run_id=r.id AND d.delivery_mode='queue'
                         AND m.task_id=? AND m.attempt_id=?))
                 ORDER BY r.rowid DESC LIMIT 1",
            )
            .bind(id)
            .bind(id)
            .bind(&task.id)
            .bind(&attempt_key)
            .fetch_one(&self.local.store.pool)
            .await?;
            let run: crate::execution::LocalRun = serde_json::from_str(&snapshot)?;
            if run.run_id != *id {
                task.run_id = Some(run.run_id.clone());
                task.last_run_id = Some(run.run_id.clone());
            }
            let id = &run.run_id;
            task.execution_state = Some(run.state.clone());
            if task.paused {
                self.cancel_run(
                    &run,
                    task.request_id
                        .clone()
                        .unwrap_or_else(|| Uuid::new_v4().to_string()),
                )
                .await?;
            }
            if matches!(run.state.as_str(), "waiting_input" | "waiting_approval") {
                let record = self.local.get(id, 0).await?;
                if let Some(event) = record
                    .events
                    .iter()
                    .rev()
                    .find(|event| event.event["type"] == "interaction")
                {
                    let params = &event.event["parameters"];
                    let request = params["reason"]
                        .as_str()
                        .or_else(|| params["message"].as_str())
                        .or_else(|| params["title"].as_str())
                        .unwrap_or("请查看任务 Agent 会话中的交互请求");
                    messages.push(TaskMessage::new(
                        task,
                        "waiting",
                        event.event["interaction_id"].as_str().unwrap_or(""),
                        format!(
                            "@用户，执行「{}」需要{}：{}",
                            task.title,
                            if run.state == "waiting_approval" {
                                "审批"
                            } else {
                                "回复"
                            },
                            request
                        ),
                    ));
                }
            }
            if !terminal(&run.state) || self.local.has_active_session(&run.session_id).await {
                continue;
            }
            let stopped = task.paused || task.superseded || run.state != "completed";
            let has_receipt = self.task_has_receipt(task).await?;
            let receipt_result = self.read_task_result(task).await;
            if has_receipt && let Err(error) = &receipt_result {
                let reason = format!(
                    "result receipt persisted but handoff materialization failed: {error:#}"
                );
                crate::acp::inbox::pause_session(&self.local.store.pool, &run.session_id, &reason)
                    .await?;
                task.error = Some(reason);
                // Keep the closed run linked so the next tick can retry artifact materialization
                // without starting a replacement execution or consuming queued messages.
                continue;
            }
            let settlement = crate::acp::inbox::evaluate_task_settlement(
                &self.local.store.pool,
                &run.session_id,
                &attempt_key,
                has_receipt,
                stopped,
            )
            .await?;
            match settlement {
                crate::acp::inbox::TaskSettlementAction::WaitPendingOrUncertain { .. } => {
                    // Pending or uncertain delivery: defer missing-receipt judgment!
                    continue;
                }
                crate::acp::inbox::TaskSettlementAction::DispatchNext(msg) => {
                    let result: Result<crate::execution::LocalRun> = async {
                        let agent = task.agent_id.clone().context("task has no agent")?;
                        let cfg = self.local.queued_config(&msg, &agent).await?;
                        let (project, _) = self.requirement(&task.requirement_id)?;
                        let cwd = self.local.ensure_project_workspace(&project)?;
                        let mut ctx = self.task_run_context(task);
                        ctx.directory = Some(cwd);
                        ctx.project = Some(project);
                        ctx.config = cfg;
                        ctx.spec_revision = task
                            .spec_id
                            .as_ref()
                            .and_then(|id| next.specs.iter().find(|spec| &spec.id == id))
                            .and_then(|spec| {
                                spec.execution_revision
                                    .clone()
                                    .or(spec.document_revision.clone())
                            });
                        ctx.inbox_message_id = Some(msg.id.clone());
                        // A follow-up already belongs to an active attempt. Wait for capacity.
                        ctx.fail_fast_if_busy = false;
                        self.local
                            .start_with_context(
                                agent,
                                Some(run.session_id.clone()),
                                msg.body.clone(),
                                Uuid::new_v4().to_string(),
                                ctx,
                            )
                            .await
                    }
                    .await;
                    match result {
                        Ok(next_run) => {
                            task.run_id = Some(next_run.run_id.clone());
                            task.last_run_id = Some(next_run.run_id);
                            continue;
                        }
                        Err(err) => {
                            let reason = format!("failed to dispatch queued follow-up: {err:#}");
                            crate::acp::inbox::requeue_message_with_pause(
                                &self.local.store.pool,
                                &msg.id,
                                Some(&reason),
                            )
                            .await?;
                            task.status = TaskStatus::Todo;
                            task.paused = true;
                            task.manual = false;
                            task.error = Some(reason);
                        }
                    }
                }
                crate::acp::inbox::TaskSettlementAction::SettleWithReceipt { .. } => {
                    let (result, file) = receipt_result.unwrap();
                    if task.role == Role::Coding && result.outcome != "passed" {
                        task.status = TaskStatus::Todo;
                        task.paused = true;
                        task.error = Some(result.summary.clone());
                    } else {
                        task.status = TaskStatus::Done;
                        task.error = None;
                    }
                    task.handoffs.push(Handoff {
                        kind: if task.role == Role::Coding {
                            "coding"
                        } else {
                            "review"
                        }
                        .into(),
                        file,
                        agent_id: task.agent_id.clone().unwrap_or_default(),
                        run_id: task.run_id.clone(),
                    });
                    task.result = Some(result);
                    task.manual = false;
                }
                crate::acp::inbox::TaskSettlementAction::PauseStoppedOrFailed { .. } => {
                    let error = if task.paused {
                        None
                    } else {
                        Some(run.error.unwrap_or_else(|| {
                            format!("Execution {}. Start explicitly to retry.", run.state)
                        }))
                    };
                    task.status = TaskStatus::Todo;
                    task.paused = true;
                    task.manual = false;
                    task.error = error;
                }
                crate::acp::inbox::TaskSettlementAction::SettleMissingReceipt => {
                    let error = receipt_result.err().unwrap_or_else(|| {
                        anyhow::anyhow!("missing CLI result/review submission receipt")
                    });
                    task.status = TaskStatus::Todo;
                    task.paused = true;
                    task.manual = false;
                    task.error = Some(format!(
                        "Execution ended but artifacts are invalid: {error:#}"
                    ));
                }
            }
            let report = if let Some(result) = &task.result {
                format!(
                    "{}{}「{}」：{}\n验证证据：{}",
                    if task.role == Role::Coding && result.outcome != "passed" {
                        "@用户，"
                    } else {
                        ""
                    },
                    if result.outcome == "passed" {
                        "已完成"
                    } else {
                        "未通过"
                    },
                    task.title,
                    result.summary,
                    result.evidence.chars().take(1000).collect::<String>()
                )
            } else {
                format!(
                    "@用户，「{}」{}：{}",
                    task.title,
                    if stopped {
                        "已停止"
                    } else {
                        "未通过结果校验"
                    },
                    task.error
                        .as_deref()
                        .unwrap_or("执行已停止，可在 Todo 中手动重试")
                )
            };
            messages.push(TaskMessage::new(
                task,
                if stopped { "stopped" } else { "completed" },
                "",
                report,
            ));
            task.request_id = None;
            task.run_id = None;
        }
        for message in messages {
            Self::publish_task_message(&mut next, message);
        }
        if *guard != next {
            self.commit(&guard, &next).await?;
            *guard = next.clone();
        }
        let agents = self.local.agents.list()?;
        let busy = self.busy_agents().await?;
        for index in 0..next.tasks.len() {
            let t = &next.tasks[index];
            let recovering =
                t.status == TaskStatus::Running && t.run_id.is_none() && t.request_id.is_some();
            let candidate = if recovering {
                t.agent_id.clone()
            } else {
                pickup_agent(&next, t, &agents, &busy)
                    .ok()
                    .map(|agent| agent.name.clone())
            };
            let Some(agent) = candidate else {
                continue;
            };
            if !recovering {
                let t = &mut next.tasks[index];
                t.attempt += 1;
                t.status = TaskStatus::Running;
                t.agent_id = Some(agent.clone());
                t.request_id = Some(Uuid::new_v4().to_string());
                t.result = None;
                // Persist the dispatch identity before starting; restart reuses this request ID.
                self.commit(&guard, &next).await?;
                *guard = next.clone();
            }
            let t = &next.tasks[index];
            let existing: Option<String> =
                sqlx::query_scalar("SELECT id FROM local_runs WHERE request_id=?")
                    .bind(&t.request_id)
                    .fetch_optional(&self.local.store.pool)
                    .await?;
            let result = if let Some(id) = existing {
                let run = self.local.get(&id, 0).await?.run;
                if t.paused {
                    self.cancel_run(&run, t.request_id.clone().unwrap()).await?;
                }
                Ok(run)
            } else if t.paused {
                next.tasks[index].status = TaskStatus::Todo;
                next.tasks[index].request_id = None;
                self.commit(&guard, &next).await?;
                *guard = next.clone();
                continue;
            } else {
                async {
                    let (project, requirement) = self.requirement(&t.requirement_id)?;
                    let cwd = self.local.ensure_project_workspace(&project)?;
                    let instructions = self.task_prompt(t, &next, &cwd)?;
                    self.local
                        .start_with_context(
                            agent,
                            None,
                            "Rein: start the assigned task. Follow the task instructions and submit the result.".into(),
                            t.request_id.clone().unwrap(),
                            RunContext {
                                directory: Some(cwd),
                                requirement_title: Some(requirement.title),
                                task_instructions: Some(format!("Attempt: {}\n{instructions}", t.attempt)),
                                project: Some(project),
                                spec_revision: t
                                    .spec_id
                                    .as_ref()
                                    .and_then(|id| next.specs.iter().find(|spec| &spec.id == id))
                                    .and_then(|spec| {
                                        spec.execution_revision
                                            .clone()
                                            .or(spec.document_revision.clone())
                                    }),
                                fail_fast_if_busy: true,
                                ..self.task_run_context(t)
                            },
                        )
                        .await
                }
                .await
            };
            let t = &mut next.tasks[index];
            match result {
                Ok(run) => {
                    t.last_run_id = Some(run.run_id.clone());
                    t.execution_state = Some(run.state);
                    t.run_id = Some(run.run_id);
                    let message = TaskMessage::new(
                        t,
                        "started",
                        "",
                        format!(
                            "开始{}「{}」。",
                            if t.role == Role::Coding {
                                "执行"
                            } else {
                                "验证"
                            },
                            t.title
                        ),
                    );
                    Self::publish_task_message(&mut next, message);
                }
                Err(error) => {
                    let message = format!("{error:#}");
                    t.status = TaskStatus::Todo;
                    t.request_id = None;
                    if !(message.contains("agent is running")
                        || message.contains("active execution")
                        || message.contains("capacity reached"))
                    {
                        t.paused = true;
                        t.manual = false;
                        t.error = Some(message);
                        let report = TaskMessage::new(
                            t,
                            "dispatch_failed",
                            "",
                            format!(
                                "@用户，无法开始「{}」：{}",
                                t.title,
                                t.error.as_deref().unwrap_or("执行失败")
                            ),
                        );
                        Self::publish_task_message(&mut next, report);
                    } else {
                        t.attempt = t.attempt.saturating_sub(1);
                        t.agent_id = None;
                    }
                }
            }
            self.commit(&guard, &next).await?;
            *guard = next.clone();
        }
        Ok(())
    }
    fn artifact_names(task: &QueueTask) -> (String, String) {
        let role = if task.role == Role::Coding {
            "coding"
        } else {
            "review"
        };
        let stem = format!("task-{}-a{}-{role}", task.id, task.attempt);
        (format!("{stem}-handoff.md"), format!("{stem}-result.json"))
    }
    fn task_run_context(&self, task: &QueueTask) -> RunContext {
        RunContext {
            role: match task.role {
                Role::Coding => crate::agent_access::RunRole::Coding,
                Role::Review => crate::agent_access::RunRole::Review,
            },
            requirement_id: Some(task.requirement_id.clone()),
            spec_id: task.spec_id.clone(),
            task_id: Some(task.id.clone()),
            config: task.config.clone(),
            ..Default::default()
        }
    }
    async fn task_has_receipt(&self, task: &QueueTask) -> Result<bool> {
        let Some(run) = task.run_id.as_deref() else {
            return Ok(false);
        };
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM acp_task_reports WHERE run_id=? AND task_id=?)",
        )
        .bind(run)
        .bind(&task.id)
        .fetch_one(&self.local.store.pool)
        .await?)
    }

    async fn read_task_result(&self, task: &QueueTask) -> Result<(TaskResult, String)> {
        let run = task.run_id.as_deref().context("task attempt has no run")?;
        let (receipt, body): (String, String) = sqlx::query_as(
            "SELECT result,handoff_body FROM acp_task_reports WHERE run_id=? AND task_id=?",
        )
        .bind(run)
        .bind(&task.id)
        .fetch_optional(&self.local.store.pool)
        .await?
        .context("No CLI result receipt was submitted for this attempt")?;
        let result: TaskResult = serde_json::from_str(&receipt)?;
        Self::validate_result(&result)?;
        bounded(&body, 12000)?;
        let (handoff, result_file) = Self::artifact_names(task);
        let dir = self.task_dir(task);
        // The daemon owns artifact files. The database receipt is authoritative.
        write_text(&dir.join(&handoff), &body)?;
        write_text(&dir.join(result_file), &receipt)?;
        Ok((result, handoff))
    }
    fn validate_result(result: &TaskResult) -> Result<()> {
        ensure!(
            matches!(result.outcome.as_str(), "passed" | "failed"),
            "outcome must be passed or failed"
        );
        bounded(&result.summary, 3000)?;
        bounded(&result.evidence, 12000)?;
        if let Some(id) = &result.responsible_task_id {
            ensure!(id.len() <= 64, "responsible task ID too long");
        }
        Ok(())
    }
    pub(crate) async fn submit_report(
        &self,
        id: &str,
        role: Role,
        agent: &str,
        run: &str,
        body: &str,
        report: TaskResult,
    ) -> Result<()> {
        bounded(body, 12000)?;
        Self::validate_result(&report)?;
        let state = self.state.lock().await;
        let task = state
            .tasks
            .iter()
            .find(|t| t.id == id)
            .context("task not found")?;
        ensure!(
            task.role == role
                && task.status == TaskStatus::Running
                && !task.paused
                && task.run_id.as_deref() == Some(run)
                && task.agent_id.as_deref() == Some(agent),
            "task attempt is not active"
        );
        if let Some(owner) = &report.responsible_task_id {
            ensure!(
                role == Role::Review
                    && report.outcome == "failed"
                    && task.spec_id.is_some()
                    && state.tasks.iter().any(|t| t.spec_id == task.spec_id
                        && t.role == Role::Coding
                        && !t.superseded
                        && (&t.id == owner || t.plan_id.as_ref() == Some(owner))),
                "invalid responsible task"
            );
        }
        let (handoff, result) = Self::artifact_names(task);
        let dir = self.task_dir(task);
        let encoded = serde_json::to_string(&report)?;
        if let Some((previous, previous_body)) = sqlx::query_as::<_, (String, String)>(
            "SELECT result,handoff_body FROM acp_task_reports WHERE run_id=? AND task_id=?",
        )
        .bind(run)
        .bind(id)
        .fetch_optional(&self.local.store.pool)
        .await?
        {
            ensure!(
                serde_json::from_str::<serde_json::Value>(&previous)?
                    == serde_json::to_value(&report)?
                    && previous_body == body,
                "a different result is already recorded"
            );
            return Ok(());
        }
        write_text(&dir.join(handoff), body)?;
        write_text(&dir.join(result), &encoded)?;
        sqlx::query(
            "INSERT INTO acp_task_reports(run_id,task_id,result,handoff_body) VALUES(?,?,?,?)",
        )
        .bind(run)
        .bind(id)
        .bind(encoded)
        .bind(body)
        .execute(&self.local.store.pool)
        .await?;
        self.touch();
        Ok(())
    }
    fn task_prompt(
        &self,
        task: &QueueTask,
        state: &Snapshot,
        working_dir: &std::path::Path,
    ) -> Result<String> {
        let spec = task
            .spec_id
            .as_ref()
            .and_then(|id| state.specs.iter().find(|s| &s.id == id));
        let source = if let Some(spec) = spec {
            if let Some(expected) = &spec.document_revision {
                ensure!(
                    self.document_revision(spec)? == *expected,
                    "Spec documents differ from the approved execution snapshot; review the changed definitions before running"
                );
            }
            self.verified_execution_document_dir(spec)?;
            let item = spec
                .plan
                .tasks
                .iter()
                .position(|item| Some(&item.id) == task.plan_id.as_ref())
                .map(|index| format!("This is checklist item {}, counting non-empty checklist items from top to bottom and skipping fenced code blocks.", index + 1))
                .unwrap_or_else(|| format!("This is only acceptance criterion or repair task {}.", task.criterion_id.as_deref().unwrap_or(&task.id)));
            format!(
                "SINGLE TASK from spec '{}' (ID {}). Work ONLY on this task.\n{} Exact task/criterion: {}.\nUse rein spec document get {} requirements.md/design.md/tasks.md for approved definitions and rein todo list --full for coding task UUIDs and handoffs. The saved TITLE and DESCRIPTION plus this execution snapshot define this job's scope.\nEXECUTION_SNAPSHOT: {}",
                spec.title,
                spec.id,
                item,
                task.title,
                spec.id,
                serde_json::json!({"spec_revision":spec.execution_revision.as_ref().or(spec.document_revision.as_ref()),"task":{"plan_id":task.plan_id,"criterion_id":task.criterion_id,"title":task.title,"description":task.description},"criteria":if task.role == Role::Review { vec![Criterion {id:task.criterion_id.clone().unwrap_or_default(),text:task.description.clone()}] } else { spec.plan.criteria.iter().filter(|criterion| task.criterion_id.as_ref() == Some(&criterion.id) || spec.plan.tasks.iter().any(|item| Some(&item.id) == task.plan_id.as_ref() && item.acceptance_ids.contains(&criterion.id))).cloned().collect() }})
            )
        } else {
            "Direct requirement task, not attached to a Spec.".into()
        };
        let repairs: Vec<_> = task
            .handoffs
            .iter()
            .filter(|h| h.kind == "repair")
            .map(|h| &h.file)
            .collect();
        let role = if task.role == Role::Coding {
            "CODING: implement only this task. Run relevant checks; do not mark unrelated tasks complete."
        } else {
            "REVIEW: validate only this acceptance criterion against the requirements and actual implementation. You may run builds, tests, temporary verification scripts, or generate reports and screenshots as permitted by your Agent policy. Preserve the business code under review and hand any fixes back to Coding. If your environment restricts commands or writes, report the verification gap without attempting to escalate privileges. If it fails, analyze which coding task is responsible; use its UUID as responsible_task_id when evidence supports the association. If no task can be associated, return null and describe the required fix. Do not invent a passing result."
        };
        Ok(format!(
            "REIN TASK RUNTIME\nTASK_ID: {}\nROLE: {:?}\nTITLE: {}\nDESCRIPTION: {}\n{}\n{}\nRead repair handoffs with rein todo handoff <task-id> <file>: {:?}\nOperate inside {} (your shell already starts there). Task runtime owns ordering and status. Preserve unrelated changes. Do not start other tasks or agents or change task checkboxes.\n{BROWSER_TEST_GUIDANCE}\nRun rein context --json, then use rein context checkpoint save --file PATH (or --file - for stdin) to record progress where useful. Submit your result through rein todo result submit (Coding) or rein todo review submit (Review) with --outcome passed|failed --summary TEXT --evidence TEXT --handoff LOCAL_MARKDOWN_FILE and optional --responsible-task ID for failed Spec review. Submit your handoff as a Markdown file (--handoff PATH), stdin (--handoff -), or inline Markdown (--handoff-text TEXT) according to your Agent policy. A successful CLI receipt is required for task completion. If submission fails, report the problem and stop. Never write internal Rein result or handoff files or task state. Stop after submitting.",
            task.id,
            task.role,
            task.title,
            task.description,
            role,
            source,
            repairs,
            working_dir.display()
        ))
    }

    /// Unified, serialized Session Inbox send enforcing TaskRun attempt status + receipt guards
    /// and Agent-to-Agent sender/scope authorization.
    pub(crate) async fn send_session_inbox(
        &self,
        session_id: &str,
        agent_ctx: Option<&crate::agent_access::AgentContext>,
        mut input: crate::acp::inbox::EnqueueInput,
    ) -> Result<serde_json::Value> {
        let state = self.state.lock().await;
        // Identify the TaskRun from the target session, independent of caller-supplied IDs.
        let run_ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM local_runs WHERE session_id=?")
                .bind(session_id)
                .fetch_all(&self.local.store.pool)
                .await?;
        let bound_task = state.tasks.iter().find(|t| {
            t.run_id
                .as_deref()
                .is_some_and(|rid| run_ids.iter().any(|r| r == rid))
                || t.last_run_id
                    .as_deref()
                    .is_some_and(|rid| run_ids.iter().any(|r| r == rid))
        });

        // After retry, last_run_id points to the new session. Never downgrade a
        // historical task session to ordinary chat, even for legacy databases.
        let owner: Option<String> = sqlx::query_scalar(
            "SELECT COALESCE(task_id,
                (SELECT task_id FROM acp_inbox_messages WHERE session_id=local_sessions.id AND task_id IS NOT NULL LIMIT 1),
                (SELECT task_id FROM acp_turn_usage WHERE session_id=local_sessions.id AND task_id IS NOT NULL LIMIT 1),
                (SELECT report.task_id FROM acp_task_reports report JOIN local_runs r ON r.id=report.run_id WHERE r.session_id=local_sessions.id LIMIT 1))
             FROM local_sessions WHERE id=?",
        ).bind(session_id).fetch_optional(&self.local.store.pool).await?.flatten();
        if let Some(owner) = owner {
            ensure!(
                bound_task.is_some_and(|task| task.id == owner
                    && task.run_id.as_ref().is_some_and(|id| run_ids.contains(id))),
                "task attempt is already closed or settled"
            );
        }

        if let Some(requested) = input.task_id.as_deref() {
            ensure!(
                bound_task.is_some_and(|task| task.id == requested),
                "task_id does not belong to target session"
            );
        }
        ensure!(
            input.attempt_id.is_none() || bound_task.is_some(),
            "attempt_id requires a task session"
        );

        let target_spec = state
            .specs
            .iter()
            .find(|spec| spec.session_id == session_id);
        if bound_task.is_none() && target_spec.is_none() {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_sessions WHERE id=?)")
                    .bind(session_id)
                    .fetch_one(&self.local.store.pool)
                    .await?;
            ensure!(exists, "session not found");
        }

        // Agent-to-agent sender & scope authorization.
        if let Some(ctx) = agent_ctx {
            if !input.sender_id.is_empty() && input.sender_id != ctx.agent_id {
                return Err(crate::agent_access::error(
                    "ACCESS_DENIED",
                    "sender_id must match authenticated agent identity",
                ));
            }
            input.sender_kind = crate::acp::inbox::SenderKind::Agent;
            input.sender_id = ctx.agent_id.clone();

            let target_req: Option<String> = if let Some(task) = bound_task {
                Some(task.requirement_id.clone())
            } else if let Some(spec) = target_spec {
                Some(spec.requirement_id.clone())
            } else {
                let chat_ctx: Option<String> =
                    sqlx::query_scalar("SELECT chat_context FROM local_sessions WHERE id=?")
                        .bind(session_id)
                        .fetch_optional(&self.local.store.pool)
                        .await?
                        .flatten();
                chat_ctx
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw).ok())
                    .and_then(|v| v["requirement_id"].as_str().map(str::to_owned))
            };
            let authorized = match (&ctx.requirement_id, &target_req) {
                (Some(caller_req), Some(target_req)) => caller_req == target_req,
                _ => false,
            };
            if !authorized {
                return Err(crate::agent_access::error(
                    "ACCESS_DENIED",
                    "agent cannot deliver inbox messages outside its authorized requirement scope",
                ));
            }
        }

        if agent_ctx.is_none() {
            ensure!(input.sender_kind == crate::acp::inbox::SenderKind::User && input.sender_id.is_empty(),
                "sender identity must come from the authenticated connection");
        }
        if let Some(spec) = target_spec {
            ensure!(spec.agent_id.as_ref() == state.settings.main_agent.as_ref() && spec.agent_id.is_some(),
                "Spec 主 Agent 已变化，请重新选择会话");
            if input.delivery_mode == crate::acp::inbox::DeliveryMode::Queue {
                bounded(&input.body, 32 * 1024)?;
                let options = input.planning.clone().unwrap_or_default();
                input.spec_binding = Some(self.spec_inbox_binding(spec, &options, input.idempotency_key.as_deref())?);
            }
        } else {
            ensure!(input.planning.is_none(), "planning options require an active Spec session");
            let historical: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_sessions WHERE id=? AND json_extract(chat_context,'$.spec_id') IS NOT NULL)")
                .bind(session_id).fetch_one(&self.local.store.pool).await?;
            ensure!(!historical, "Spec 会话已切换或删除，请重新选择会话");
        }

        if let Some(task) = bound_task {
            let expected_attempt = format!("{}:a{}", task.id, task.attempt);
            if task.status != TaskStatus::Running || task.superseded || task.result.is_some() {
                anyhow::bail!("task attempt is already closed or settled");
            }
            if self.task_has_receipt(task).await? {
                anyhow::bail!("task attempt already has a final receipt and is settling");
            }
            if let Some(req_attempt) = &input.attempt_id {
                ensure!(
                    req_attempt == &expected_attempt,
                    "stale task attempt_id '{req_attempt}'; active attempt is '{expected_attempt}'"
                );
            }
            input.task_id = Some(task.id.clone());
            input.attempt_id = Some(expected_attempt);
        }

        self.local
            .inbox_send_authorized(session_id, input, move || drop(state))
            .await
    }
}
