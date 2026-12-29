use super::*;
use serde_json::{json, Value};

pub(super) const USER_MESSAGE: &str = "\nREIN_SPEC_USER_MESSAGE:\n";

#[derive(Serialize, Deserialize)]
struct PlanningState {
    phase: Phase,
    decisions: Vec<serde_json::Value>,
    blocking: Option<String>,
    context: PlanningContext,
}

#[derive(Serialize, Deserialize)]
struct PlanningContext {
    template: SpecKind,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlanningOptions {
    pub edited_document: Option<String>,
    pub next_document: Option<NextDocument>,
    pub session_config: Option<crate::acp::config::ConfigOverrides>,
    pub config: Option<crate::acp::config::ConfigOverrides>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NextDocument {
    Modify,
    Keep,
}

/// Captured at submission, alongside the original user text in local_runs.prompt.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct SpecTurn {
    spec_id: String,
    title: String,
    description: String,
    kind: SpecKind,
    phase: Option<Phase>,
    spec_dir: PathBuf,
    blocking: Option<String>,
    validation_error: Option<String>,
    prior_decisions: usize,
    document_revisions: HashMap<String, String>,
    edited_document: Option<String>,
    next_document: Option<NextDocument>,
    initial: bool,
    pub keep_document: Option<String>,
    pub keep_revision: Option<String>,
}

impl SpecTurn {
    pub(crate) fn read<'a>(
        run: &'a crate::execution::LocalRun,
        prompt: &'a str,
    ) -> Result<Option<(std::borrow::Cow<'a, Self>, std::borrow::Cow<'a, str>)>> {
        use std::borrow::Cow;
        if let Some(turn) = &run.spec_turn {
            return Ok(Some((Cow::Borrowed(turn), Cow::Borrowed(prompt))));
        }
        // Only old Spec records used a generated header and a JSON suffix.
        if !prompt.starts_with("Use the installed rein-spec skill.") {
            return Ok(None);
        }
        let Some((header, body)) = prompt.rsplit_once(USER_MESSAGE) else {
            return Ok(None);
        };
        let mut message: serde_json::Value = serde_json::from_str(body)?;
        let text: String = serde_json::from_value(message["text"].take())?;
        let mut turn: Self = serde_json::from_value(message)?;
        if let Some((_, revisions)) = header.rsplit_once("\nDOCUMENT_REVISIONS: ") {
            turn.document_revisions =
                serde_json::from_str(revisions.lines().next().unwrap_or_default())?;
        }
        if let Some((_, before)) = header.rsplit_once("\nPRIOR_DECISIONS: ") {
            turn.prior_decisions = before.lines().next().unwrap_or_default().parse()?;
        }
        Ok(Some((Cow::Owned(turn), Cow::Owned(text))))
    }
}

impl Workflow {
    pub(crate) fn document_digest(&self, name: &str, content: &str) -> Result<String> {
        ensure!(
            matches!(name, "requirements.md" | "design.md" | "tasks.md"),
            "invalid Spec document"
        );
        use sha2::{Digest, Sha256};
        Ok(format!(
            "{:x}",
            Sha256::digest(format!("{name}\0{content}"))
        ))
    }
    async fn ensure_planning_idle(&self, id: &str) -> Result<()> {
        let busy: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_runs r JOIN local_sessions s ON s.id=r.session_id
             WHERE json_extract(s.chat_context,'$.spec_id')=?
             AND json_extract(r.snapshot,'$.state') NOT IN ('completed','failed','cancelled'))",
        )
        .bind(id)
        .fetch_one(&self.local.store.pool)
        .await?;
        ensure!(!busy, "planning conversation is active");
        Ok(())
    }

    pub(crate) async fn reopen_planning(&self, id: &str) -> Result<()> {
        let mut guard = self.state.lock().await;
        self.ensure_planning_idle(id).await?;
        let mut next = guard.clone();
        self.transition_spec(&mut next, id, "reopen")?;
        let spec = next
            .specs
            .iter_mut()
            .find(|s| s.id == id)
            .context("Spec not found")?;
        ensure!(
            spec.execution_revision.is_none(),
            "use plan diff and apply for a submitted Spec"
        );
        spec.document_approvals = None;
        spec.error = None;
        let path = self.spec_dir(spec).join(".spec-state.json");
        let old = read_text(&path)?;
        let mut progress: PlanningState = serde_json::from_str(&old)?;
        progress.phase = Phase::Requirements;
        progress.blocking = None;
        crate::agents::write_json(&path, &progress)?;
        if let Err(error) = self.commit(&guard, &next).await {
            write_text(&path, &old)?;
            return Err(error);
        }
        *guard = next;
        Ok(())
    }

    pub(crate) async fn confirm_document(
        &self,
        id: &str,
        revision: &str,
        build: bool,
    ) -> Result<serde_json::Value> {
        let mut guard = self.state.lock().await;
        let mut state = guard.clone();
        let index = state
            .specs
            .iter()
            .position(|s| s.id == id)
            .context("Spec not found")?;
        let spec = &state.specs[index];
        let (name, action) = match (spec.phase, build) {
            (Phase::Requirements, false) => ("requirements.md", "approve_requirements"),
            (Phase::Design, false) => ("design.md", "approve_design"),
            (Phase::Tasks, true) => ("tasks.md", "build"),
            _ => bail!("invalid phase for confirmation"),
        };
        self.ensure_planning_idle(id).await?;
        let dir = self.spec_dir(spec);
        let document = read_text(&dir.join(name))?;
        ensure!(
            self.document_digest(name, &document)? == revision,
            "stale document revision"
        );
        let path = dir.join(".spec-state.json");
        let old = read_text(&path)?;
        let mut progress: PlanningState = serde_json::from_str(&old)?;
        ensure!(
            progress.phase == spec.phase && progress.context.template == spec.kind,
            "planning stage changed"
        );
        for upstream in ["requirements.md", "design.md", "tasks.md"]
            .into_iter()
            .take_while(|file| *file != name)
        {
            let digest = markdown::artifact_revision(upstream, &read_text(&dir.join(upstream))?);
            ensure!(
                spec.document_approvals
                    .as_ref()
                    .and_then(|a| a.get(upstream))
                    == Some(&digest),
                "upstream document changed; review it first"
            );
        }
        self.transition_spec(&mut state, id, action)?;
        let spec = &mut state.specs[index];
        spec.error = None;
        spec.approvals.push(Approval {
            document: name.into(),
            revision: markdown::artifact_revision(name, &document),
            source: "local_user".into(),
            run_id: None,
        });
        let next = match spec.phase {
            Phase::Design => Some("design.md"),
            Phase::Tasks => Some("tasks.md"),
            _ => None,
        };
        progress.phase = spec.phase;
        progress.blocking = None;
        if let Some(file) = next
            && !read_text(&dir.join(file))?.trim().is_empty()
        {
            progress.blocking = Some(format!("User review of {file}"));
        }
        progress.decisions.push(json!({"document":name,"decision":"approved","revision":markdown::artifact_revision(name,&document),"source":"local_user","message":"CLI confirmation"}));
        ensure!(
            read_text(&dir.join(name))? == document,
            "document changed during confirmation"
        );
        crate::agents::write_json(&path, &progress)?;
        if let Err(error) = self.commit(&guard, &state).await {
            write_text(&path, &old)?;
            return Err(error);
        }
        let response = json!({"spec_id":id,"phase":state.specs[index].phase,"confirmed":name,"revision":revision});
        *guard = state;
        Ok(response)
    }

    pub(super) fn record_plan_application(&self, spec: &Spec) -> Result<()> {
        let path = self.spec_dir(spec).join(".spec-state.json");
        let mut progress: PlanningState = serde_json::from_str(&read_text(&path)?)?;
        if let Some(approvals) = &spec.document_approvals {
            for (name, revision) in approvals {
                progress.decisions.push(json!({
                    "document":name, "revision":revision,"decision":"approved",
                    "message":"用户确认应用计划变更"
                }));
            }
        }
        progress.phase = Phase::Building;
        progress.blocking = None;
        crate::agents::write_json(&path, &progress)
    }
    pub(crate) fn ready_for_next_phase(&self, spec: &Spec) -> bool {
        let document = match spec.phase {
            Phase::Requirements => "requirements.md",
            Phase::Design => "design.md",
            Phase::Tasks => "tasks.md",
            Phase::ReadyVerification | Phase::ReadyComplete => return true,
            _ => return false,
        };
        let Ok(state) = read_text(&self.spec_dir(spec).join(".spec-state.json")) else {
            return false;
        };
        let Ok(state) = serde_json::from_str::<PlanningState>(&state) else {
            return false;
        };
        state.phase == spec.phase
            && state.blocking.as_deref() == Some(format!("User review of {document}").as_str())
            && read_text(&self.spec_dir(spec).join(document))
                .is_ok_and(|text| !text.trim().is_empty())
    }
    pub(super) fn initialize_spec_state(&self, spec: &Spec) -> Result<()> {
        let dir = self.spec_dir(spec);
        let path = dir.join(".spec-state.json");
        if path.try_exists()? {
            return Ok(());
        }
        let legacy = dir.join("spec-state.json");
        let old: serde_json::Value = if legacy.try_exists()? {
            serde_json::from_str(&read_text(&legacy)?).unwrap_or_else(|_| json!({}))
        } else {
            json!({})
        };
        let document = match spec.phase {
            Phase::Requirements => "requirements.md",
            Phase::Design => "design.md",
            _ => "tasks.md",
        };
        let blocking = if old["awaiting_approval"] == true {
            Some(format!("User review of {document}"))
        } else {
            old["blocking"].as_str().map(str::to_owned)
        };
        crate::agents::write_json(
            &path,
            &PlanningState {
                phase: spec.phase,
                decisions: vec![],
                blocking,
                context: PlanningContext {
                    template: spec.kind,
                },
            },
        )
    }

    pub(super) fn sync_spec_state(
        &self,
        state: &mut Snapshot,
        id: &str,
        turn: Option<(&str, &crate::execution::LocalRun)>,
    ) -> Result<()> {
        let spec = state
            .specs
            .iter()
            .find(|spec| spec.id == id)
            .context("Spec not found")?;
        let progress: PlanningState =
            serde_json::from_str(&read_text(&self.spec_dir(spec).join(".spec-state.json"))?)?;
        ensure!(
            progress.context.template == spec.kind,
            "Spec template does not match its type"
        );
        let approved = if let Some((prompt, run)) = turn {
            let current = state.specs.iter_mut().find(|s| s.id == id).unwrap();
            self.record_turn_approval(current, prompt, run)?
        } else {
            None
        };
        let spec = state.specs.iter().find(|s| s.id == id).unwrap();
        if progress.phase == spec.phase {
            return Ok(());
        }
        if !matches!(
            spec.phase,
            Phase::Requirements | Phase::Design | Phase::Tasks
        ) {
            ensure!(
                matches!(
                    progress.phase,
                    Phase::Requirements | Phase::Design | Phase::Tasks | Phase::Building
                ),
                "planning state cannot declare execution results"
            );
            return Ok(());
        }
        ensure!(turn.is_some(), "阶段变更需要已完成的 Spec 对话或用户确认");
        if matches!(
            (spec.phase, progress.phase),
            (Phase::Design | Phase::Tasks, Phase::Requirements) | (Phase::Tasks, Phase::Design)
        ) {
            let spec = state.specs.iter_mut().find(|spec| spec.id == id).unwrap();
            spec.phase = progress.phase;
            spec.error = None;
            return Ok(());
        }
        let action = match (spec.phase, progress.phase) {
            (Phase::Requirements, Phase::Design) => "approve_requirements",
            (Phase::Design, Phase::Tasks) => "approve_design",
            (Phase::Tasks, Phase::Building) => {
                ensure!(
                    progress.blocking.is_none(),
                    "task approval is still blocked"
                );
                "build"
            }
            _ => bail!(
                "invalid planning phase transition: {:?} -> {:?}",
                spec.phase,
                progress.phase
            ),
        };
        let expected = match spec.phase {
            Phase::Requirements => "requirements.md",
            Phase::Design => "design.md",
            _ => "tasks.md",
        };
        ensure!(
            approved.as_deref() == Some(expected),
            "本轮缺少与当前文档版本对应的确认"
        );
        if action == "build" {
            for name in ["requirements.md", "design.md"] {
                let digest =
                    markdown::artifact_revision(name, &read_text(&self.spec_dir(spec).join(name))?);
                ensure!(
                    spec.document_approvals.as_ref().and_then(|a| a.get(name)) == Some(&digest),
                    "上游文档已变更，请重新确认"
                );
            }
        }
        self.transition_spec(state, id, action)
    }

    pub(super) fn record_turn_approval(
        &self,
        spec: &mut Spec,
        prompt: &str,
        run: &crate::execution::LocalRun,
    ) -> Result<Option<String>> {
        let Some((turn, text)) = SpecTurn::read(run, prompt)? else {
            return Ok(None);
        };
        if turn.edited_document.is_some() || turn.spec_id != spec.id {
            return Ok(None);
        }
        let progress: PlanningState =
            serde_json::from_str(&read_text(&self.spec_dir(spec).join(".spec-state.json"))?)?;
        if progress.decisions.len() <= turn.prior_decisions {
            return Ok(None);
        }
        let run_id = &run.run_id;
        let Some(decision) = progress.decisions.last() else {
            return Ok(None);
        };
        let Some(name) = decision["document"]
            .as_str()
            .filter(|name| matches!(*name, "requirements.md" | "design.md" | "tasks.md"))
        else {
            return Ok(None);
        };
        if decision["decision"] != "approved" || decision["message"] != text.as_ref() {
            return Ok(None);
        }
        let content = read_text(&self.spec_dir(spec).join(name))?;
        let revision = markdown::artifact_revision(name, &content);
        if decision["revision"] != revision || turn.document_revisions.get(name) != Some(&revision)
        {
            return Ok(None);
        }
        self.approve_document(spec, name, &content);
        if !spec
            .approvals
            .iter()
            .any(|a| a.run_id.as_deref() == Some(run_id.as_str()))
        {
            spec.approvals.push(Approval {
                document: name.into(),
                revision,
                source: "spec_chat".into(),
                run_id: Some(run_id.clone()),
            });
        }
        Ok(Some(name.into()))
    }

    pub(super) fn spec_inbox_binding(
        &self,
        spec: &Spec,
        options: &PlanningOptions,
        key: Option<&str>,
    ) -> Result<Value> {
        let progress: PlanningState =
            serde_json::from_str(&read_text(&self.spec_dir(spec).join(".spec-state.json"))?)?;
        let mut revisions = std::collections::BTreeMap::new();
        for name in ["requirements.md", "design.md", "tasks.md"] {
            let path = self.spec_dir(spec).join(name);
            let content = if path.try_exists()? {
                read_text(&path)?
            } else {
                String::new()
            };
            revisions.insert(name, markdown::artifact_revision(name, &content));
        }
        Ok(json!({
            "spec_id":spec.id, "session_id":spec.session_id, "agent_id":spec.agent_id,
            "phase":progress.phase, "revision":spec.document_revision, "revisions":revisions,
            "options":options, "request_id":key
        }))
    }

    pub(super) async fn dispatch_spec_inbox(&self) -> Result<()> {
        use crate::acp::inbox;
        let pool = &self.local.store.pool;
        let sessions: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT m.session_id FROM acp_inbox_messages m
             LEFT JOIN local_sessions l ON l.id=m.session_id
             LEFT JOIN acp_inbox_intents i ON i.message_id=m.id
             LEFT JOIN acp_session_state s ON s.session_id=m.session_id
             WHERE m.state='queued' AND m.delivery_mode='queue' AND m.task_id IS NULL
             AND (i.spec_binding IS NOT NULL OR json_extract(l.chat_context,'$.spec_id') IS NOT NULL)
             AND COALESCE(s.auto_dispatch_paused,0)=0 AND COALESCE(s.foreground_state,'idle')='idle'
             AND COALESCE(s.replaying,0)=0",
        )
        .fetch_all(pool)
        .await?;
        for session in sessions {
            if self.local.has_active_session(&session).await {
                continue;
            }
            let Some(msg) = inbox::claim_spec_queue(pool, &session).await? else {
                continue;
            };
            let result: Result<()> = async {
                let raw: Option<String> =
                    sqlx::query_scalar("SELECT spec_binding FROM acp_inbox_intents WHERE message_id=?")
                        .bind(&msg.id)
                        .fetch_optional(pool)
                        .await?
                        .flatten();
                let saved: Value =
                    serde_json::from_str(&raw.context("缺少 Spec 投递绑定，请撤回并重新确认")?)?;
                let id = saved["spec_id"].as_str().context("缺少 Spec ID")?;
                let main = saved["agent_id"].as_str().context("缺少主 Agent")?;
                let mut options: PlanningOptions = serde_json::from_value(saved["options"].clone())?;
                let config = self.local.queued_config(&msg, main).await?;
                // Compare the original planning options before applying the frozen execution config.
                let state = self.state.lock().await;
                let spec = state
                    .specs
                    .iter()
                    .find(|s| s.id == id)
                    .context("Spec 已删除，请撤回消息")?;
                ensure!(
                    spec.session_id == session
                        && spec.agent_id.as_deref() == Some(main)
                        && state.settings.main_agent.as_deref() == Some(main),
                    "Spec 会话或主 Agent 已变化，请撤回并重新确认"
                );
                drop(state);
                options.config = Some(config);
                self.chat_with_options_for(
                    id,
                    msg.body.clone(),
                    msg.id.clone(),
                    options,
                    Some(&session),
                    Some(main),
                    Some(&msg),
                    None,
                )
                .await?;
                Ok(())
            }
            .await;
            if let Err(error) = result {
                inbox::requeue_message_with_pause(pool, &msg.id, Some(&format!("{error:#}"))).await?;
                self.local.touch();
            }
        }
        Ok(())
    }

    pub async fn begin_spec(&self, id: &str) -> Result<crate::execution::LocalRun> {
        self.begin_spec_for(id, None).await
    }

    pub(super) async fn begin_spec_for(
        &self,
        id: &str,
        expected_main: Option<&str>,
    ) -> Result<crate::execution::LocalRun> {
        let spec = self
            .snapshot()
            .await
            .specs
            .into_iter()
            .find(|s| s.id == id)
            .context("Spec not found")?;
        let prompt = if spec.description.trim().is_empty() {
            spec.title.clone()
        } else {
            spec.description.clone()
        };
        // The Spec UUID is also the initial request ID, so retries never start a second conversation.
        let started_session = spec.session_id;
        let result = self
            .chat_with_options_for(
                id,
                prompt,
                spec.id,
                PlanningOptions::default(),
                None,
                expected_main,
                None,
                None,
            )
            .await;
        if let Err(error) = &result {
            self.edit(|state| {
                if expected_main.is_some_and(|name| state.settings.main_agent.as_deref() != Some(name))
                {
                    return Ok(());
                }
                let spec = state
                    .specs
                    .iter_mut()
                    .find(|s| s.id == id)
                    .context("Spec not found")?;
                if spec.session_id == started_session {
                    spec.error = Some(format!("开始 Spec 对话失败：{error:#}"));
                }
                Ok(())
            })
            .await?;
        }
        result
    }

    pub async fn chat(
        &self,
        id: &str,
        prompt: String,
        request_id: String,
    ) -> Result<crate::execution::LocalRun> {
        self.chat_with_options(id, prompt, request_id, PlanningOptions::default(), None)
            .await
    }

    fn direct_revision(&self, spec: &Spec, main: Option<&str>) -> Result<String> {
        let binding = self.spec_inbox_binding(spec, &PlanningOptions::default(), None)?;
        Ok(markdown::artifact_revision(
            "chat",
            &json!([binding, main]).to_string(),
        ))
    }

    pub(crate) async fn chat_revision(&self, id: &str) -> Result<String> {
        let state = self.state.lock().await;
        let spec = state
            .specs
            .iter()
            .find(|s| s.id == id)
            .context("Spec not found")?;
        self.direct_revision(spec, state.settings.main_agent.as_deref())
    }

    pub(crate) async fn checked_chat(
        &self,
        id: &str,
        prompt: String,
        request_id: String,
        options: PlanningOptions,
        session_id: Option<&str>,
        revision: Option<&str>,
    ) -> Result<crate::execution::LocalRun> {
        self.chat_with_options_for(
            id, prompt, request_id, options, session_id, None, None, revision,
        )
        .await
    }

    pub async fn chat_with_options(
        &self,
        id: &str,
        prompt: String,
        request_id: String,
        options: PlanningOptions,
        session_id: Option<&str>,
    ) -> Result<crate::execution::LocalRun> {
        self.chat_with_options_for(id, prompt, request_id, options, session_id, None, None, None)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn chat_with_options_for(
        &self,
        id: &str,
        prompt: String,
        request_id: String,
        options: PlanningOptions,
        session_id: Option<&str>,
        expected_main: Option<&str>,
        inbox: Option<&crate::acp::inbox::InboxMessage>,
        expected_revision: Option<&str>,
    ) -> Result<crate::execution::LocalRun> {
        bounded(&prompt, 32 * 1024)?;
        ensure!(
            Uuid::parse_str(&request_id).is_ok(),
            "request_id must be a UUID"
        );
        let mut guard = self.state.lock().await;
        ensure!(
            expected_main.is_none_or(|name| guard.settings.main_agent.as_deref() == Some(name)),
            "main Agent assignment changed"
        );
        let mut next = guard.clone();
        let index = next
            .specs
            .iter()
            .position(|s| s.id == id)
            .context("Spec not found")?;
        let spec = &next.specs[index];
        ensure!(
            session_id.is_none_or(|session| {
                session == spec.session_id
                    && (spec.agent_id.is_none() || spec.agent_id == next.settings.main_agent)
            }),
            "Spec 会话已切换，请检查排队消息"
        );
        if let Some(expected) = expected_revision {
            ensure!(
                self.direct_revision(spec, next.settings.main_agent.as_deref())? == expected,
                "Spec 阶段、文档或主 Agent 已变化，请核对后重新发送"
            );
        }
        if let Some(msg) = inbox {
            let raw: Option<String> = sqlx::query_scalar("SELECT spec_binding FROM acp_inbox_intents WHERE message_id=?")
                .bind(&msg.id).fetch_optional(&self.local.store.pool).await?.flatten();
            let saved: Value = serde_json::from_str(&raw.context("缺少 Spec 投递绑定，请撤回并重新确认")?)?;
            let original: PlanningOptions = serde_json::from_value(saved["options"].clone())?;
            let actual = self.spec_inbox_binding(spec, &original, msg.idempotency_key.as_deref())?;
            for (key, name) in [("session_id", "会话"), ("agent_id", "主 Agent"), ("phase", "阶段"), ("revisions", "文档版本"), ("revision", "Spec 版本"), ("request_id", "请求"), ("options", "规划选项")] {
                ensure!(saved[key] == actual[key], "Spec {name}已变化，请撤回并重新确认");
            }
            ensure!(!spec.paused, "Spec 已暂停，请恢复后重新确认");
        }
        if let Some(name) = &options.edited_document {
            ensure!(
                matches!(name.as_str(), "requirements.md" | "design.md" | "tasks.md"),
                "invalid planning document"
            );
        }
        let mut turn = SpecTurn {
            spec_id: id.into(),
            initial: request_id == id,
            edited_document: options.edited_document,
            next_document: options.next_document,
            ..Default::default()
        };
        if let Some(row) = sqlx::query("SELECT prompt,snapshot FROM local_runs WHERE request_id=?")
            .bind(&request_id)
            .fetch_optional(&self.local.store.pool)
            .await?
        {
            use sqlx::Row;
            let stored: String = row.get("prompt");
            let run: crate::execution::LocalRun = serde_json::from_str(row.get("snapshot"))?;
            let original = SpecTurn::read(&run, &stored)?;
            ensure!(
                original.is_some_and(|(saved, text)| {
                    saved.spec_id == id
                        && (text == prompt || (turn.initial && run.spec_turn.is_none()))
                        && saved.edited_document == turn.edited_document
                        && saved.next_document == turn.next_document
                }),
                "request_id reused with different Spec message"
            );
            return Ok(run);
        }
        if let Some(choice) = options.next_document {
            let spec = &next.specs[index];
            let progress: PlanningState =
                serde_json::from_str(&read_text(&self.spec_dir(spec).join(".spec-state.json"))?)?;
            let name = match progress.phase {
                Phase::Requirements => "design.md",
                Phase::Design => "tasks.md",
                _ => bail!("no next planning document"),
            };
            if matches!(choice, NextDocument::Keep) {
                let content = read_text(&self.spec_dir(spec).join(name))?;
                ensure!(
                    !content.trim().is_empty(),
                    "next document has not been generated"
                );
                turn.keep_document = Some(name.into());
                turn.keep_revision = Some(markdown::artifact_revision(name, &content));
            }
        }
        let spec = &next.specs[index];
        let busy: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_runs WHERE session_id=? AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')")
            .bind(&spec.session_id).fetch_one(&self.local.store.pool).await?;
        ensure!(
            busy == 0,
            "主 Agent 正在处理此 Spec，请等待完成后再确认或发送消息"
        );
        let previous = self.latest_spec_chat(spec).await?;
        self.reconcile_spec_chat(&mut next, index, &previous)?;
        let agent = next
            .settings
            .main_agent
            .clone()
            .context("configure a main Agent in system settings first")?;
        let spec = &mut next.specs[index];
        if spec.agent_id.as_ref() != Some(&agent) {
            if spec.agent_id.is_some() {
                spec.session_id = Uuid::new_v4().to_string();
            }
            spec.agent_id = Some(agent.clone());
        }
        let validation_error = spec.error.take();
        let (project, requirement) = self.requirement(&spec.requirement_id)?;
        let chat_context = ChatContext::new(&project, &requirement, Some(spec));
        let directory = self.local.ensure_project_workspace(&project)?;
        let dir = self.spec_dir(spec);
        let progress: PlanningState =
            serde_json::from_str(&read_text(&dir.join(".spec-state.json"))?)?;
        turn.spec_dir = dir.clone();
        turn.title = spec.title.clone();
        turn.description = spec.description.clone();
        turn.kind = spec.kind;
        turn.phase = Some(progress.phase);
        turn.blocking = progress.blocking;
        turn.prior_decisions = progress.decisions.len();
        turn.validation_error = validation_error;
        for name in ["requirements.md", "design.md", "tasks.md"] {
            let path = dir.join(name);
            let content = if path.try_exists()? {
                read_text(&path)?
            } else {
                String::new()
            };
            turn.document_revisions
                .insert(name.into(), markdown::artifact_revision(name, &content));
        }
        let run = self
            .local
            .start_with_context(
                agent,
                Some(spec.session_id.clone()),
                prompt.clone(),
                request_id,
                RunContext {
                    directory: Some(directory),
                    project: Some(project),
                    memory_prompt: Some(prompt),
                    chat_context: Some(chat_context),
                    role: crate::agent_access::RunRole::Spec,
                    spec_turn: Some(turn),
                    inbox_message_id: inbox.map(|msg| msg.id.clone()),
                    spec_revision: spec.document_revision.clone(),
                    session_config: options.session_config,
                    config: options.config.unwrap_or_default(),
                    ..Default::default()
                },
            )
            .await?;
        self.commit(&guard, &next).await?;
        *guard = next;
        Ok(run)
    }
}
