use super::*;
use sha2::{Digest, Sha256};
use std::path::Path;

const DOCUMENTS: [&str; 3] = ["requirements.md", "design.md", "tasks.md"];

#[derive(Debug, Serialize)]
pub struct PlanChange {
    token: String,
    documents: Vec<&'static str>,
    tasks: Vec<TaskChange>,
    running: Vec<String>,
    order_changed: bool,
    criteria: Vec<CriterionChange>,
    #[serde(skip)]
    scope_changed: bool,
}

#[derive(Debug, Serialize)]
struct CriterionChange {
    id: String,
    before: Option<String>,
    after: Option<String>,
}

#[derive(Debug, Serialize)]
struct TaskChange {
    id: String,
    title: String,
    kind: &'static str,
    status: Option<TaskStatus>,
    followup: bool,
    before: Option<PlanTask>,
    after: Option<PlanTask>,
}

struct Draft {
    files: [String; 3],
    plan: Plan,
    execution_revision: String,
    document_revision: String,
}

fn read_documents(directory: &Path) -> Result<[String; 3]> {
    Ok([
        read_text(&directory.join(DOCUMENTS[0]))?,
        read_text(&directory.join(DOCUMENTS[1]))?,
        read_text(&directory.join(DOCUMENTS[2]))?,
    ])
}

fn document_digests(files: &[String; 3]) -> [String; 3] {
    std::array::from_fn(|index| markdown::artifact_revision(DOCUMENTS[index], &files[index]))
}

fn revision(digests: &[String; 3]) -> String {
    format!("{:x}", Sha256::digest(digests.concat()))
}

impl Draft {
    fn read(directory: &Path) -> Result<Self> {
        let files = read_documents(directory)?;
        let plan = markdown::plan(&files[0], &files[2])?;
        ensure!(
            !plan.criteria.is_empty(),
            "plan requires acceptance criteria"
        );
        Ok(Self {
            execution_revision: revision(&document_digests(&files)),
            document_revision: markdown::revision(&files[0], &files[2]),
            plan,
            files,
        })
    }
}

fn spec_task(spec: &Spec, task: &QueueTask) -> bool {
    !task.superseded && task.spec_id.as_ref() == Some(&spec.id)
}

impl Workflow {
    pub(super) fn execution_document_dir(&self, spec: &Spec) -> PathBuf {
        let root = self.spec_dir(spec);
        match &spec.execution_revision {
            Some(id) => root.join("revisions").join(id),
            None => root,
        }
    }

    pub(super) fn verified_execution_document_dir(&self, spec: &Spec) -> Result<PathBuf> {
        let directory = self.execution_document_dir(spec);
        if let Some(expected) = &spec.execution_revision {
            let files = read_documents(&directory)?;
            ensure!(
                revision(&document_digests(&files)) == *expected,
                "已确认的 Spec 文档版本发生变化"
            );
        }
        Ok(directory)
    }

    fn record_execution_plan(&self, spec: &mut Spec, draft: Draft) -> Result<()> {
        let root = self.spec_dir(spec).join("revisions");
        let directory = root.join(&draft.execution_revision);
        for path in [&root, &directory] {
            if let Err(error) = fs::create_dir(path)
                && error.kind() != std::io::ErrorKind::AlreadyExists
            {
                return Err(error.into());
            }
            ensure!(
                fs::symlink_metadata(path)?.is_dir(),
                "Spec revision directory must be a directory"
            );
        }
        for (name, content) in DOCUMENTS.into_iter().zip(&draft.files) {
            let path = directory.join(name);
            if !path.try_exists()? {
                write_text(&path, content)?;
            }
            self.approve_document(spec, name, content);
        }
        spec.plan = draft.plan;
        spec.document_revision = Some(draft.document_revision);
        spec.execution_revision = Some(draft.execution_revision);
        Ok(())
    }

    pub(super) fn capture_initial_plan(&self, spec: &mut Spec) -> Result<()> {
        let draft = Draft::read(&self.spec_dir(spec))?;
        ensure!(
            !draft.plan.tasks.is_empty(),
            "plan requires tasks and acceptance criteria"
        );
        self.record_execution_plan(spec, draft)
    }

    pub(crate) fn has_plan_changes(&self, spec: &Spec) -> bool {
        if spec.document_revision.is_none() {
            return false;
        }
        let Ok(files) = read_documents(&self.spec_dir(spec)) else {
            return true;
        };
        let digests = document_digests(&files);
        if let Some(approved) = &spec.execution_revision {
            return approved != &revision(&digests);
        }
        DOCUMENTS.into_iter().zip(&digests).any(|(name, digest)| {
            spec.document_approvals
                .as_ref()
                .and_then(|approvals| approvals.get(name))
                .is_some_and(|approved| approved != digest)
        }) || markdown::plan(&files[0], &files[2]).is_ok_and(|plan| plan != spec.plan)
    }

    fn preview_plan(
        state: &Snapshot,
        spec: &Spec,
        draft: &Draft,
        documents: Vec<&'static str>,
        scope_changed: bool,
    ) -> Result<PlanChange> {
        let mut tasks = Vec::new();
        let mut running = Vec::new();
        for item in &draft.plan.tasks {
            let old = spec.plan.tasks.iter().find(|old| old.id == item.id);
            if old == Some(item) && !scope_changed {
                continue;
            }
            let queued = state
                .tasks
                .iter()
                .find(|task| spec_task(spec, task) && task.plan_id.as_ref() == Some(&item.id));
            tasks.push(TaskChange {
                id: item.id.clone(),
                title: item.title.clone(),
                kind: if old.is_none() { "added" } else { "updated" },
                status: queued.map(|task| task.status.clone()),
                followup: queued.is_some_and(|task| task.attempt > 0),
                before: old.cloned(),
                after: Some(item.clone()),
            });
        }
        for old in &spec.plan.tasks {
            if !draft.plan.tasks.iter().any(|item| item.id == old.id) {
                let queued = state
                    .tasks
                    .iter()
                    .find(|task| spec_task(spec, task) && task.plan_id.as_ref() == Some(&old.id));
                tasks.push(TaskChange {
                    id: old.id.clone(),
                    title: old.title.clone(),
                    kind: "removed",
                    status: queued.map(|task| task.status.clone()),
                    followup: false,
                    before: Some(old.clone()),
                    after: None,
                });
            }
        }
        let affected = |task: &QueueTask| {
            task.role == Role::Review
                || task.plan_id.as_ref().map_or(
                    scope_changed || spec.plan.criteria != draft.plan.criteria,
                    |id| tasks.iter().any(|item| &item.id == id),
                )
        };
        let queue: Vec<_> = state
            .tasks
            .iter()
            .filter(|task| spec_task(spec, task) && affected(task))
            .map(|task| {
                if task.status == TaskStatus::Running {
                    running.push(task.title.clone());
                }
                (
                    &task.id,
                    &task.status,
                    task.attempt,
                    &task.run_id,
                    task.paused,
                )
            })
            .collect();
        let previous_order: Vec<_> = spec
            .plan
            .tasks
            .iter()
            .filter(|old| draft.plan.tasks.iter().any(|new| new.id == old.id))
            .map(|old| &old.id)
            .collect();
        let order_changed = !previous_order.into_iter().eq(draft
            .plan
            .tasks
            .iter()
            .filter(|new| spec.plan.tasks.iter().any(|old| old.id == new.id))
            .map(|new| &new.id));
        let token = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(
                &spec.execution_revision,
                &spec.plan,
                spec.phase,
                spec.round,
                &draft.execution_revision,
                queue,
            ))?)
        );
        let criteria = spec
            .plan
            .criteria
            .iter()
            .chain(
                draft
                    .plan
                    .criteria
                    .iter()
                    .filter(|new| !spec.plan.criteria.iter().any(|old| old.id == new.id)),
            )
            .filter_map(|item| {
                let before = spec
                    .plan
                    .criteria
                    .iter()
                    .find(|old| old.id == item.id)
                    .map(|old| old.text.clone());
                let after = draft
                    .plan
                    .criteria
                    .iter()
                    .find(|new| new.id == item.id)
                    .map(|new| new.text.clone());
                (before != after).then(|| CriterionChange {
                    id: item.id.clone(),
                    before,
                    after,
                })
            })
            .collect();
        Ok(PlanChange {
            token,
            documents,
            tasks,
            running,
            order_changed,
            criteria,
            scope_changed,
        })
    }

    fn preview_draft(&self, state: &Snapshot, spec: &Spec) -> Result<Option<(PlanChange, Draft)>> {
        if !self.has_plan_changes(spec) {
            return Ok(None);
        }
        let draft = Draft::read(&self.spec_dir(spec))?;
        let digests = document_digests(&draft.files);
        let baseline = spec
            .execution_revision
            .as_ref()
            .map(|_| read_documents(&self.execution_document_dir(spec)))
            .transpose()?;
        let baseline_digests = baseline.as_ref().map(document_digests);
        let documents: Vec<_> = DOCUMENTS
            .into_iter()
            .enumerate()
            .filter_map(|(index, name)| {
                let before = baseline_digests
                    .as_ref()
                    .map(|baseline| &baseline[index])
                    .or_else(|| spec.document_approvals.as_ref()?.get(name));
                (before != Some(&digests[index])).then_some(name)
            })
            .collect();
        let scope_changed = documents.contains(&"design.md")
            || documents.contains(&"requirements.md")
                && baseline.as_ref().is_none_or(|old| {
                    markdown::requirement_scope(&old[0])
                        != markdown::requirement_scope(&draft.files[0])
                });
        Ok(Some((
            Self::preview_plan(state, spec, &draft, documents, scope_changed)?,
            draft,
        )))
    }

    pub async fn plan_changes(&self, id: &str) -> Result<Option<PlanChange>> {
        let state = self.state.lock().await;
        let spec = state
            .specs
            .iter()
            .find(|spec| spec.id == id)
            .context("Spec not found")?;
        Ok(self
            .preview_draft(&state, spec)?
            .map(|(preview, _)| preview))
    }

    pub async fn apply_plan_changes(
        &self,
        id: &str,
        token: &str,
        stop_running: bool,
    ) -> Result<()> {
        let mut guard = self.state.lock().await;
        let mut state = guard.clone();
        {
            let index = state
                .specs
                .iter()
                .position(|spec| spec.id == id)
                .context("Spec not found")?;
            let spec = &state.specs[index];
            let (preview, mut draft) = self
                .preview_draft(&state, spec)?
                .context("没有待应用的计划变更")?;
            ensure!(preview.token == token, "文档或任务状态已变化，请重新预览");
            let update_ids: Vec<_> = state
                .messages
                .iter()
                .filter(|message| message.spec_id.as_deref() == Some(id))
                .filter_map(|message| message.update_request_id.as_deref())
                .collect();
            let editing: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM local_runs r JOIN local_sessions s ON s.id=r.session_id
                 WHERE json_extract(r.snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                 AND (json_extract(s.chat_context,'$.spec_id')=? OR r.request_id IN (SELECT value FROM json_each(?))))",
            ).bind(id).bind(serde_json::to_string(&update_ids)?).fetch_one(&self.local.store.pool).await?;
            ensure!(
                !editing,
                "主 Agent 正在更新 Spec 文档，请等本轮结束后重新预览"
            );
            ensure!(
                !state.tasks.iter().any(|task| spec_task(spec, task)
                    && task.status == TaskStatus::Running
                    && task.run_id.is_none()),
                "任务正在启动，请稍后重新预览"
            );
            let mut superseded = HashSet::new();
            for task in state.tasks.iter_mut().filter(|task| spec_task(spec, task)) {
                if task.role == Role::Coding {
                    match &task.plan_id {
                        Some(id) if !preview.tasks.iter().any(|change| &change.id == id) => {
                            continue;
                        }
                        None if !preview.scope_changed && preview.criteria.is_empty() => continue,
                        _ => {}
                    }
                    if task.attempt == 0
                        && task.status == TaskStatus::Todo
                        && let Some(item) = draft
                            .plan
                            .tasks
                            .iter()
                            .find(|item| Some(&item.id) == task.plan_id.as_ref())
                    {
                        task.title.clone_from(&item.title);
                        task.description.clone_from(&item.description);
                        continue;
                    }
                }
                task.superseded = true;
                superseded.insert(task.id.clone());
                if stop_running && task.status == TaskStatus::Running {
                    task.paused = true;
                }
            }
            for notice in &mut state.messages {
                if superseded.contains(&notice.task_id) {
                    notice.update_done = true;
                    notice.update_error = None;
                }
            }
            let done = state
                .tasks
                .iter()
                .filter(|task| {
                    spec_task(spec, task)
                        && task.role == Role::Coding
                        && task.status == TaskStatus::Done
                })
                .filter_map(|task| task.plan_id.clone())
                .collect();
            let path = self.spec_dir(spec).join("tasks.md");
            ensure!(
                read_text(&path)? == draft.files[2],
                "任务文档已变化，请重新预览"
            );
            let projected = markdown::project_plan_progress(&draft.files[2], &done);
            if projected != draft.files[2] {
                write_text(&path, &projected)?;
                draft.files[2] = projected;
            }
            let spec = &mut state.specs[index];
            self.record_execution_plan(spec, draft)?;
            spec.phase = Phase::Building;
            spec.auto_repair_count = 0;
            spec.error = None;
            if let Some(approvals) = &spec.document_approvals {
                for (document, revision) in approvals {
                    spec.approvals.push(Approval {
                        document: document.clone(),
                        revision: revision.clone(),
                        source: "plan_apply".into(),
                        run_id: None,
                    });
                }
            }
            self.record_plan_application(spec)?;
        }
        self.commit(&guard, &state).await?;
        *guard = state;
        Ok(())
    }
}
