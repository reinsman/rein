use super::{chat_sessions::SpecChatHead, *};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

impl Workflow {
    pub fn spawn_specs(&self, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
        let runtime = self.clone();
        let memory_runtime = self.clone();
        let memory_stop = stop.clone();
        let memory = tokio::spawn(async move {
            let upload = async {
                let mut tick = tokio::time::interval(Duration::from_secs(5));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    tick.tick().await;
                    if let Err(error) = memory_runtime.upload_task_messages().await {
                        eprintln!("reind: OpenViking system messages: {error:#}");
                    }
                }
            };
            tokio::select! {
                _ = memory_stop.cancelled() => {}
                _ = upload => {}
            }
        });
        let mut local_rx = self.local.subscribe();
        let mut workflow_rx = self.subscribe();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = tick.tick() => {}
                    Ok(()) = local_rx.changed() => {}
                    Ok(()) = workflow_rx.changed() => {}
                }
                if let Err(error) = runtime.spec_tick().await {
                    eprintln!("reind: spec runtime: {error:#}");
                }
                if let Err(error) = runtime.dispatch_spec_inbox().await {
                    eprintln!("reind: Spec inbox: {error:#}");
                }
                if let Err(error) = runtime.coordination_tick().await {
                    eprintln!("reind: coordination: {error:#}");
                }
                if let Err(error) = runtime.update_task_documents().await {
                    eprintln!("reind: task document update: {error:#}");
                }
            }
            let _ = memory.await;
        })
    }
    pub(super) async fn spec_tick(&self) -> Result<()> {
        let mut guard = self.state.lock().await;
        if guard.specs.is_empty() {
            return Ok(());
        }
        let mut state = guard.clone();
        for index in 0..state.specs.len() {
            // A short planning turn can finish between ticks. Even completed Specs need
            // to reconcile a new chat head before being skipped.
            let head = self.latest_spec_chat(&state.specs[index]).await?;
            if state.specs[index].phase == Phase::Complete
                && state.specs[index].error.is_none()
                && matches!(&head, SpecChatHead::Run { run, .. } if state.specs[index].document_run_id.as_deref() == Some(&run.run_id))
            {
                continue;
            }
            if !self.reconcile_spec_chat(&mut state, index, &head)? {
                continue;
            }
            let spec = state.specs[index].clone();
            if spec.paused {
                continue;
            }
            if let Err(error) = self.advance_spec(&mut state, &spec) {
                state.specs[index].paused = true;
                state.specs[index].error = Some(format!("{error:#}"));
            }
        }
        if *guard != state {
            self.commit(&guard, &state).await?;
            *guard = state;
        }
        Ok(())
    }
    pub(super) fn reconcile_spec_chat(
        &self,
        state: &mut Snapshot,
        index: usize,
        head: &SpecChatHead,
    ) -> Result<bool> {
        let spec = state.specs[index].clone();
        let (run, prompt) = match head {
            SpecChatHead::Empty => (None, None),
            SpecChatHead::Deleted => return Ok(true),
            SpecChatHead::Run { run, prompt } => (Some(run.as_ref()), Some(prompt.as_str())),
        };
        let failed = run.filter(|run| matches!(run.state.as_str(), "failed" | "cancelled"));
        let current_failure = failed.filter(|run| run.session_id == spec.session_id);
        if failed.is_some()
            && current_failure.is_none()
            && spec
                .error
                .as_deref()
                .is_some_and(|error| error.starts_with("主 Agent 执行"))
        {
            state.specs[index].error = None;
        }
        let completed = run.is_some_and(|run| run.state == "completed");
        if completed
            && state.specs[index].document_run_id.as_deref() != run.map(|run| run.run_id.as_str())
        {
            if let Some((run, prompt)) = run.zip(prompt)
                && let Some((turn, _)) = SpecTurn::read(run, prompt)?
                && let Some(name) = turn.keep_document.as_deref()
            {
                let content = read_text(&self.spec_dir(&spec).join(name))?;
                if turn.keep_revision.as_deref()
                    != Some(markdown::artifact_revision(name, &content).as_str())
                {
                    state.specs[index].error = Some(format!(
                        "{name} 未按保留要求保持原样，请让主 Agent 修正后继续。"
                    ));
                    return Ok(false);
                }
            }
            if state.specs[index].document_revision.is_some() {
                state.specs[index].document_revision = Some(self.document_revision(&spec)?);
            }
        }
        let turn = run
            .zip(prompt)
            .filter(|(run, _)| {
                completed && spec.document_run_id.as_deref() != Some(run.run_id.as_str())
            })
            .map(|(run, prompt)| (prompt, run));
        if let Some((_, run)) = turn {
            let previous = state.specs[index].clone();
            if let Err(error) = self.sync_spec_state(state, &spec.id, turn) {
                state.specs[index] = previous;
                state.specs[index].document_run_id = Some(run.run_id.clone());
                state.specs[index].error = Some(format!(".spec-state.json: {error:#}"));
                return Ok(false);
            }
            state.specs[index].document_run_id = Some(run.run_id.clone());
        }
        if matches!(
            spec.phase,
            Phase::Requirements | Phase::Design | Phase::Tasks
        ) {
            if let Some(run) = current_failure {
                state.specs[index].error = Some(if run.state == "cancelled" {
                    "主 Agent 执行已取消，当前阶段文档可能尚未保存。可继续当前阶段，重新生成后再审阅。".into()
                } else {
                    format!(
                        "主 Agent 执行失败：{}。可继续当前阶段。",
                        run.error.as_deref().unwrap_or("执行异常结束")
                    )
                });
            }
            if failed.is_some() {
                return Ok(false);
            }
            if run.is_some_and(|run| run.session_id == spec.session_id) {
                state.specs[index].clear_chat_execution_error();
            }
            if turn.is_none() && run.is_none_or(|run| run.state == "completed") {
                if let Err(error) = self.sync_spec_state(state, &spec.id, None) {
                    state.specs[index].error = Some(format!(".spec-state.json: {error:#}"));
                    return Ok(false);
                }
                if state.specs[index]
                    .error
                    .as_deref()
                    .is_some_and(|error| error.starts_with(".spec-state.json:"))
                {
                    state.specs[index].error = None;
                }
            }
        } else if let Some(run) = current_failure {
            state.specs[index].error = Some(format!(
                "主 Agent 执行未完成：{}。请重试文档审阅。",
                run.error.as_deref().unwrap_or(&run.state)
            ));
        }
        Ok(true)
    }

    fn advance_spec(&self, state: &mut Snapshot, spec: &Spec) -> Result<()> {
        let spec_index = state.specs.iter().position(|s| s.id == spec.id).unwrap();
        if state.tasks.iter().any(|task| {
            task.spec_id.as_ref() == Some(&spec.id)
                && task.superseded
                && task.status == TaskStatus::Running
        }) {
            return Ok(());
        }
        let coding: Vec<_> = state
            .tasks
            .iter()
            .filter(|t| {
                !t.superseded && t.spec_id.as_ref() == Some(&spec.id) && t.role == Role::Coding
            })
            .collect();
        match spec.phase {
            Phase::Building => {
                if coding.iter().any(|t| {
                    t.status == TaskStatus::Running
                        || (t.plan_id.is_none() && t.status != TaskStatus::Done)
                }) {
                    return Ok(());
                }
                if let Some(plan) = spec.plan.tasks.iter().find(|p| {
                    !coding
                        .iter()
                        .any(|t| t.plan_id.as_ref() == Some(&p.id) && t.status == TaskStatus::Done)
                }) {
                    let plan_id = plan.id.clone();
                    Self::enqueue_spec_task(state, spec, &plan_id)?;
                } else {
                    state.specs[spec_index].phase = Phase::ReadyVerification;
                }
            }
            Phase::Repairing => {
                if !coding.is_empty() && coding.iter().all(|t| t.status == TaskStatus::Done) {
                    state.specs[spec_index].round += 1;
                    state.specs[spec_index].phase = Phase::Verifying;
                }
            }
            Phase::Verifying => {
                let reviews: Vec<_> = state
                    .tasks
                    .iter()
                    .filter(|t| {
                        t.spec_id.as_ref() == Some(&spec.id)
                            && !t.superseded
                            && t.role == Role::Review
                            && t.round == spec.round
                    })
                    .collect();
                if let Some(failed) = reviews.iter().find(|t| {
                    t.status == TaskStatus::Done
                        && t.result.as_ref().is_some_and(|r| r.outcome == "failed")
                }) {
                    let failed = (*failed).clone();
                    let result = failed.result.as_ref().unwrap();
                    let mut responsible = if let Some(id) = &result.responsible_task_id {
                        coding
                            .iter()
                            .find(|t| &t.id == id || t.plan_id.as_ref() == Some(id))
                            .map(|task| task.id.clone())
                    } else {
                        None
                    };
                    if responsible.is_none() {
                        let linked: Vec<_> = coding
                            .iter()
                            .filter(|task| {
                                task.criterion_id.is_some()
                                    && task.criterion_id == failed.criterion_id
                                    || task.plan_id.as_ref().is_some_and(|id| {
                                        spec.plan.tasks.iter().any(|plan| {
                                            &plan.id == id
                                                && failed.criterion_id.as_ref().is_some_and(
                                                    |criterion| {
                                                        plan.acceptance_ids.contains(criterion)
                                                    },
                                                )
                                        })
                                    })
                            })
                            .collect();
                        if linked.len() == 1 {
                            responsible = Some(linked[0].id.clone());
                        }
                    }
                    let mut repair = if let Some(id) = responsible {
                        state.tasks.iter().find(|t| t.id == id).unwrap().clone()
                    } else {
                        QueueTask::new(
                            spec.requirement_id.clone(),
                            Some(spec),
                            format!("修复验收 {}", failed.criterion_id.as_deref().unwrap_or("")),
                            result.summary.clone(),
                            Role::Coding,
                            spec.directory.clone(),
                        )
                    };
                    let filename =
                        format!("task-{}-repair-r{}-{}.md", repair.id, spec.round, failed.id);
                    let content = format!(
                        "# 验收返修交接\n\n验收条目：{}\n责任任务：{}\n\n## 问题\n{}\n\n## 验证证据\n{}\n\n## 修改要求\n修复上述问题，覆盖对应验收行为，并补充回归验证。阅读 requirements.md、design.md 和相关 coding / review handoff。完成后写新的 Task Handoff 与结果文件。\n\n原 Review Handoff：{}\n",
                        failed.criterion_id.as_deref().unwrap_or(""),
                        repair.id,
                        result.summary,
                        result.evidence,
                        failed.handoffs.last().map_or("", |h| h.file.as_str())
                    );
                    let next_repair_count = state.specs[spec_index].auto_repair_count + 1;
                    let limit = state.settings.max_repair_rounds.max(1);
                    let circuit_broken = next_repair_count > limit;
                    write_text(&self.spec_dir(spec).join(&filename), &content)?;
                    repair.status = TaskStatus::Todo;
                    repair.paused = circuit_broken;
                    repair.manual = false;
                    repair.error = None;
                    repair.result = None;
                    repair.run_id = None;
                    repair.request_id = None;
                    repair.agent_id = None;
                    if repair.plan_id.is_none() {
                        repair.criterion_id = failed.criterion_id.clone();
                    }
                    repair.handoffs.push(Handoff {
                        kind: "repair".into(),
                        file: filename,
                        agent_id: failed.agent_id.clone().unwrap_or_default(),
                        run_id: failed.handoffs.last().and_then(|h| h.run_id.clone()),
                    });
                    if let Some(existing) = state.tasks.iter_mut().find(|t| t.id == repair.id) {
                        *existing = repair;
                    } else {
                        state.tasks.push(repair);
                    }
                    state.specs[spec_index].auto_repair_count = next_repair_count;
                    state.specs[spec_index].phase = Phase::Repairing;
                    if circuit_broken {
                        let reason = format!(
                            "自动返修已连续未通过 {limit} 轮，流程已自动暂停；请检查问题后点击继续流程或修订计划。"
                        );
                        state.specs[spec_index].paused = true;
                        state.specs[spec_index].error = Some(reason.clone());
                        let mut notice = TaskMessage::new(
                            &failed,
                            "repair_paused",
                            &format!("r{}", spec.round),
                            format!("@用户，Spec「{}」{reason}", spec.title),
                        );
                        notice.agent_id = "rein-system".into();
                        notice.run_id = None;
                        notice.handoff = None;
                        Self::publish_task_message(state, notice);
                    }
                } else if reviews.iter().any(|t| t.status != TaskStatus::Done) {
                    return Ok(());
                } else if let Some(criterion) = spec.plan.criteria.iter().find(|c| {
                    !reviews
                        .iter()
                        .any(|t| t.criterion_id.as_ref() == Some(&c.id))
                }) {
                    let mut task = QueueTask::new(
                        spec.requirement_id.clone(),
                        Some(spec),
                        format!("验收 {}", criterion.id),
                        criterion.text.clone(),
                        Role::Review,
                        spec.directory.clone(),
                    );
                    task.criterion_id = Some(criterion.id.clone());
                    state.tasks.push(task);
                } else {
                    state.specs[spec_index].phase = Phase::ReadyComplete;
                }
            }
            _ => {}
        }
        Ok(())
    }
}
