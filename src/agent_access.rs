//! Rein permissions for a single active native turn.
use crate::{
    CommandError, Request, Response,
    local::{Project, Requirement},
    workflow::{Spec, Workflow},
};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunRole {
    #[default]
    Chat,
    System,
    Group,
    GroupCoordinator,
    Spec,
    Coding,
    Review,
}

#[derive(Clone, Debug, Default, Serialize)]
pub(crate) struct AgentContext {
    pub role: RunRole,
    pub agent_id: String,
    pub run_id: String,
    pub project_id: Option<String>,
    pub requirement_id: Option<String>,
    pub spec_id: Option<String>,
    pub task_id: Option<String>,
    pub source_message_id: Option<String>,
    #[serde(skip)]
    pub memory_enabled: bool,
}

impl AgentContext {
    pub fn allowed_actions(&self) -> Vec<&'static str> {
        let mut actions = vec!["context"];
        if self.memory_enabled {
            actions.extend([
                "memory.search",
                "memory.list",
                "memory.read",
                "memory.status",
                "memory.sync",
                "memory.save",
                "memory.update",
            ]);
        }
        if self.role == RunRole::System
            || (self.project_id.is_some() && self.requirement_id.is_some())
        {
            actions.extend([
                "project.list",
                "project.get",
                "requirement.list",
                "requirement.get",
            ]);
            if self.task_id.is_none() || self.spec_id.is_some() {
                actions.extend([
                    "spec.list",
                    "spec.get",
                    "spec.document.get",
                    "spec.plan.get",
                    "spec.plan.diff",
                ]);
            }
        }
        if matches!(self.role, RunRole::System | RunRole::GroupCoordinator) {
            actions.extend([
                "spec.pause",
                "spec.resume",
                "spec.verify",
                "spec.task.submit",
                "todo.instruct",
                "chat.send",
                "chat.mention",
                "chat.history",
                "requirement.update",
                "spec.create",
                "spec.start",
                "todo.create",
                "todo.update",
                "todo.start",
                "todo.stop",
                "todo.retry",
            ]);
        }
        match self.role {
            RunRole::Coding => actions.push("todo.result.submit"),
            RunRole::Review => actions.push("todo.review.submit"),
            RunRole::Group => actions.push("chat.history"),
            RunRole::Spec => actions.extend(["spec.document.update", "chat.history"]),
            _ => {}
        }
        if self.role != RunRole::Chat {
            actions.extend(["todo.artifacts", "doctor.todo"]);
            actions.extend([
                "todo.list",
                "todo.get",
                "todo.status",
                "todo.explain",
                "todo.handoff",
            ]);
        }
        if self.role == RunRole::System {
            actions.extend([
                "project.create",
                "project.update",
                "requirement.create",
                "doctor",
                "doctor.agent",
                "doctor.memory",
                "agent.update",
                "agent.skill.list",
                "agent.skill.enable",
                "agent.skill.disable",
                "agent.model.list",
                "agent.model.set",
                "agent.list",
                "agent.inspect",
                "agent.up",
                "agent.down",
                "agent.role.get",
                "agent.role.set",
            ]);
        }
        actions
    }

    pub fn authorize(&self, request: &Request, system_agent: Option<&str>) -> Result<()> {
        use Request::*;
        if matches!(self.role, RunRole::System | RunRole::GroupCoordinator)
            && system_agent != Some(self.agent_id.as_str())
        {
            return Err(error("ACCESS_DENIED", "system Agent assignment changed"));
        }
        let action = match request {
            Platform { operation } => operation
                .permission(self)
                .ok_or_else(|| error("ACCESS_DENIED", "operation requires a local user"))?,
            Context => "context",
            SearchAgentMemory { name, .. } if name == &self.agent_id => "memory.search",
            AgentsList => "agent.list",
            InspectAgent { .. } => "agent.inspect",
            SetAgentEnabled { enabled: true, .. } => "agent.up",
            SetAgentEnabled { enabled: false, .. } => "agent.down",
            ProjectCreate { directories, .. } if directories.is_empty() => "project.create",
            ProjectUpdate { .. } => "project.update",
            RequirementCreate { .. } => "requirement.create",
            RequirementUpdate { .. } => "requirement.update",
            SpecCreate { .. } => "spec.create",
            SpecStart { .. } => "spec.start",
            SpecDocument { .. } => "spec.document.get",
            SpecPlan { .. } => "spec.plan.get",
            SpecPlanDiff { .. } => "spec.plan.diff",
            TaskStatus { .. } => "todo.status",
            TaskExplain { .. } => "todo.explain",
            TaskHandoff { .. } => "todo.handoff",
            TaskAction { action, .. } => match action {
                crate::TodoAction::Start => "todo.start",
                crate::TodoAction::Stop => "todo.stop",
                crate::TodoAction::Retry => "todo.retry",
                crate::TodoAction::Update { .. } => "todo.update",
            },
            ProjectList => "project.list",
            ProjectGet { .. } => "project.get",
            RequirementList { .. } => "requirement.list",
            RequirementGet { .. } => "requirement.get",
            SpecList { .. } => "spec.list",
            SpecGet { .. } => "spec.get",
            TaskList { .. } => "todo.list",
            TaskGet { .. } => "todo.get",
            TaskCreate { .. } => "todo.create",
            WorkflowSettings => "agent.role.get",
            SetWorkflowSettings { .. } => "agent.role.set",
            _ => {
                return Err(error(
                    "ACCESS_DENIED",
                    "operation is unavailable to this Agent turn",
                ));
            }
        };
        if self.allowed_actions().contains(&action) {
            Ok(())
        } else {
            Err(error(
                "ACCESS_DENIED",
                "operation is unavailable to this Agent role",
            ))
        }
    }

    fn sees_task(&self, task: &crate::workflow::QueueTask) -> bool {
        self.requirement_id
            .as_ref()
            .is_none_or(|id| id == &task.requirement_id)
            && self.task_id.as_ref().is_none_or(|id| id == &task.id)
            && self
                .spec_id
                .as_ref()
                .is_none_or(|id| task.spec_id.as_ref() == Some(id))
    }
    fn sees_spec(&self, spec: &Spec) -> bool {
        self.project_id
            .as_ref()
            .is_none_or(|id| id == &spec.project_id)
            && self
                .requirement_id
                .as_ref()
                .is_none_or(|id| id == &spec.requirement_id)
            && self
                .spec_id
                .as_ref()
                .map_or_else(|| self.task_id.is_none(), |id| id == &spec.id)
    }
}

pub(crate) fn error(code: &str, message: &str) -> anyhow::Error {
    CommandError {
        code: code.into(),
        message: message.into(),
    }
    .into()
}

pub(crate) fn failure(error: anyhow::Error) -> Response {
    if let Some(command) = error.downcast_ref::<CommandError>() {
        Response::Denied {
            code: command.code.clone(),
            message: command.message.clone(),
        }
    } else {
        Response::Error {
            message: format!("{error:#}"),
        }
    }
}

pub(crate) fn requirement_id<'a>(
    agent: Option<&'a AgentContext>,
    explicit: Option<&'a str>,
) -> Result<&'a str> {
    if let Some(bound) = agent.and_then(|agent| agent.requirement_id.as_deref()) {
        if explicit.is_some_and(|id| id != bound) {
            return Err(error(
                "ACCESS_DENIED",
                "requirement is outside the current execution",
            ));
        }
        return Ok(bound);
    }
    explicit.ok_or_else(|| {
        error(
            "REQUIREMENT_REQUIRED",
            "specify a requirement with --requirement",
        )
    })
}

fn visible_projects(workflow: &Workflow, agent: Option<&AgentContext>) -> Result<Vec<Project>> {
    let mut projects = workflow.local.projects()?;
    if let Some(agent) = agent {
        projects.retain(|project| match &agent.project_id {
            Some(id) => id == &project.id,
            None => agent.role == RunRole::System,
        });
        if let Some(id) = &agent.requirement_id {
            for project in &mut projects {
                project
                    .requirements
                    .retain(|requirement| &requirement.id == id);
            }
        }
    }
    Ok(projects)
}

pub(crate) async fn visible_spec(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    id: &str,
) -> Result<Spec> {
    workflow
        .snapshot()
        .await
        .specs
        .into_iter()
        .find(|spec| spec.id == id && agent.is_none_or(|agent| agent.sees_spec(spec)))
        .ok_or_else(|| error("NOT_FOUND", "Spec is unavailable in this execution"))
}

pub(crate) async fn visible_task(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    id: &str,
) -> Result<crate::workflow::QueueTask> {
    workflow
        .snapshot()
        .await
        .tasks
        .into_iter()
        .find(|task| task.id == id && agent.is_none_or(|agent| agent.sees_task(task)))
        .ok_or_else(|| error("NOT_FOUND", "task is unavailable in this execution"))
}

fn spec_detail(workflow: &Workflow, spec: &Spec) -> Value {
    json!({
        "id":spec.id,"project_id":spec.project_id,"requirement_id":spec.requirement_id,
        "title":spec.title,"description":spec.description,"kind":spec.kind,
        "phase":spec.phase,"paused":spec.paused,"round":spec.round,"error":spec.error,
        "ready_for_next_phase":workflow.ready_for_next_phase(spec),
        "pending_plan_changes":workflow.has_plan_changes(spec),"plan":spec.plan,"approvals":spec.approvals,
    })
}

pub(crate) async fn workflow_command(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    request: Request,
    view: &crate::output::View,
) -> Result<Value> {
    let response = match request {
        Request::Context => agent.map_or_else(
            || {
                json!({
                    "role":"local_user","agent_id":null,"run_id":null,"project_id":null,
                    "requirement_id":null,"spec_id":null,"task_id":null,"source_message_id":null
                })
            },
            |agent| {
                let mut view = json!(agent);
                view["allowed_actions"] = json!(agent.allowed_actions());
                view
            },
        ),
        Request::ProjectCreate {
            name,
            description,
            directories,
        } => {
            let project = Project {
                id: Uuid::new_v4().to_string(),
                name: name.trim().into(),
                description,
                custom_instructions: String::new(),
                directories,
                preferred_directory: None,
                requirements: vec![],
            };
            json!({"project":workflow.local.save_project(project,None).await?})
        }
        Request::ProjectUpdate {
            id,
            name,
            description,
        } => {
            ensure!(
                name.is_some() || description.is_some(),
                "provide --name or --description"
            );
            let previous = workflow
                .local
                .projects()?
                .into_iter()
                .find(|p| p.id == id)
                .context("project not found")?;
            let mut project = previous.clone();
            if let Some(name) = name {
                project.name = name.trim().into();
            }
            if let Some(text) = description {
                project.description = text;
            }
            json!({"project":workflow.local.save_project(project,Some(previous)).await?})
        }
        Request::RequirementCreate {
            project_id,
            title,
            description,
        } => {
            let previous = workflow
                .local
                .projects()?
                .into_iter()
                .find(|p| p.id == project_id)
                .context("project not found")?;
            let mut project = previous.clone();
            let requirement = Requirement {
                id: Uuid::new_v4().to_string(),
                title: title.trim().into(),
                description,
            };
            project.requirements.push(requirement.clone());
            workflow.local.save_project(project, Some(previous)).await?;
            json!({"project_id":project_id,"requirement":requirement})
        }
        Request::RequirementUpdate {
            id,
            title,
            description,
        } => {
            ensure!(
                title.is_some() || description.is_some(),
                "provide --title or --description"
            );
            let (previous, mut requirement) =
                workflow.requirement(requirement_id(agent, Some(&id))?)?;
            let mut project = previous.clone();
            if let Some(title) = title {
                requirement.title = title.trim().into();
            }
            if let Some(text) = description {
                requirement.description = text;
            }
            *project
                .requirements
                .iter_mut()
                .find(|r| r.id == id)
                .context("requirement not found")? = requirement.clone();
            let saved = workflow.local.save_project(project, Some(previous)).await?;
            json!({"project_id":saved.id,"requirement":requirement})
        }
        Request::SpecCreate {
            requirement_id: explicit,
            title,
            description,
            kind,
        } => {
            let requirement = requirement_id(agent, explicit.as_deref())?;
            crate::workflow::bounded(&description, 12000)?;
            let spec = workflow
                .create_spec(requirement.into(), title, description, kind)
                .await?;
            json!({"spec":spec})
        }
        Request::ProjectList => {
            let projects: Vec<_> = visible_projects(workflow, agent)?
                .into_iter()
                .map(|project| {
                    if view.brief {
                        json!({"id":project.id,"name":project.name})
                    } else {
                        json!(project)
                    }
                })
                .collect();
            json!({"projects":projects})
        }
        Request::ProjectGet { id } => {
            let project = visible_projects(workflow, agent)?
                .into_iter()
                .find(|project| project.id == id)
                .ok_or_else(|| error("NOT_FOUND", "project is unavailable in this execution"))?;
            json!({"project":project})
        }
        Request::RequirementList { project_id } => {
            let mut projects = visible_projects(workflow, agent)?;
            if let Some(id) = project_id {
                projects.retain(|project| project.id == id);
                if projects.is_empty() {
                    return Err(error(
                        "NOT_FOUND",
                        "project is unavailable in this execution",
                    ));
                }
            }
            let requirements: Vec<_> = projects
                .iter()
                .flat_map(|project| {
                    project.requirements.iter().map(|requirement| {
                        let mut row = json!({
                            "id":requirement.id,"title":requirement.title,
                            "project_id":project.id,"project_name":project.name,
                        });
                        if !view.brief {
                            row["description"] = json!(requirement.description);
                        }
                        row
                    })
                })
                .collect();
            json!({"requirements":requirements})
        }
        Request::RequirementGet { id } => {
            if agent
                .and_then(|agent| agent.requirement_id.as_ref())
                .is_some_and(|bound| bound != &id)
            {
                return Err(error(
                    "NOT_FOUND",
                    "requirement is unavailable in this execution",
                ));
            }
            let (project, requirement) = workflow.requirement(&id)?;
            if agent
                .and_then(|agent| agent.project_id.as_ref())
                .is_some_and(|bound| bound != &project.id)
            {
                return Err(error(
                    "NOT_FOUND",
                    "requirement is unavailable in this execution",
                ));
            }
            json!({"requirement":requirement,"project":{"id":project.id,"name":project.name}})
        }
        Request::SpecList {
            requirement_id: explicit,
        } => {
            if let Some(id) = explicit.as_deref() {
                workflow.requirement(requirement_id(agent, Some(id))?)?;
            }
            let snapshot = workflow.snapshot().await;
            let specs: Vec<_> = snapshot.specs.iter().filter(|spec| {
                explicit.as_ref().is_none_or(|id| id == &spec.requirement_id)
                    && agent.is_none_or(|agent| agent.sees_spec(spec))
            }).map(|spec| if !view.brief && !view.counting(){spec_detail(workflow,spec)}else{json!({
                "id":spec.id,"project_id":spec.project_id,"requirement_id":spec.requirement_id,
                "title":spec.title,"kind":spec.kind,"phase":spec.phase,"paused":spec.paused
            })}).collect();
            json!({"specs":specs})
        }
        Request::SpecStart { id } => {
            visible_spec(workflow, agent, &id).await?;
            let run = workflow.begin_spec(&id).await?;
            json!({"spec_id":id,"run_id":run.run_id,"state":run.state})
        }
        Request::SpecDocument { id, name } => {
            visible_spec(workflow, agent, &id).await?;
            ensure!(
                matches!(name.as_str(), "requirements.md" | "design.md" | "tasks.md"),
                "invalid Spec document"
            );
            let content = workflow.file(&id, &name).await?;
            json!({"spec_id":id,"name":name,"revision":workflow.document_digest(&name,&content)?,"content":content})
        }
        Request::SpecPlan { id } => {
            visible_spec(workflow, agent, &id).await?;
            json!({"spec_id":id,"plan":workflow.document_plan(&id).await?})
        }
        Request::SpecPlanDiff { id } => {
            visible_spec(workflow, agent, &id).await?;
            json!({"spec_id":id,"changes":workflow.plan_changes(&id).await?})
        }
        Request::SpecGet { id } => {
            let spec = visible_spec(workflow, agent, &id).await?;
            json!({"spec":spec_detail(workflow,&spec)})
        }
        Request::TaskList {
            requirement_id: explicit,
        } => {
            let requirement = requirement_id(agent, explicit.as_deref())?;
            workflow.requirement(requirement)?;
            let state = workflow.snapshot().await;
            let tasks: Vec<_> = view.task_window(state
                .tasks
                .iter()
                .filter(|task| {
                    task.requirement_id == requirement
                        && (!task.superseded || task.status == crate::local::TaskStatus::Running)
                        && agent.is_none_or(|agent| agent.sees_task(task))
                })).into_iter()
                .map(|t|if view.brief || view.counting() { json!({
                    "id":t.id,"requirement_id":t.requirement_id,"spec_id":t.spec_id,"title":t.title,
                    "agent_id":t.agent_id,"role":t.role,"status":t.status,"paused":t.paused,
                    "plan_id":t.plan_id,"execution_state":t.execution_state,"superseded":t.superseded,
                    "outcome":t.result.as_ref().map(|r|&r.outcome),"has_error":t.error.is_some()
                })}else{json!(t)})
                .collect();
            json!({"requirement_id":requirement,"tasks":tasks})
        }
        Request::TaskGet { id } => {
            let task = visible_task(workflow, agent, &id).await?;
            json!({"task":task})
        }
        Request::TaskHandoff { id, file } => {
            let task = visible_task(workflow, agent, &id).await?;
            ensure!(
                task.handoffs.iter().any(|h| h.file == file),
                "handoff not found"
            );
            json!({"task_id":id,"file":file,"content":workflow.file(&id,&file).await?})
        }
        Request::TaskStatus {
            requirement_id: explicit,
        } => {
            if let Some(id) = explicit.as_deref() {
                workflow.requirement(requirement_id(agent, Some(id))?)?;
            }
            let state = workflow.snapshot().await;
            let active = view.task_window(state.tasks.iter().filter(|task| {
                explicit
                    .as_ref()
                    .is_none_or(|id| id == &task.requirement_id)
                    && agent.is_none_or(|agent| agent.sees_task(task))
                    && (task.status == crate::local::TaskStatus::Running
                        || (!task.superseded && task.status == crate::local::TaskStatus::Todo))
            }));
            let tasks = if view.counting() {
                active.iter().map(|t|json!({"role":t.role,"status":t.status,"agent_id":t.agent_id,"spec_id":t.spec_id,"requirement_id":t.requirement_id})).collect()
            } else {
                workflow.task_status(&state, active).await?
            };
            json!({"tasks":tasks})
        }
        Request::TaskExplain { id } => {
            let state = workflow.snapshot().await;
            let task = state
                .tasks
                .iter()
                .find(|task| task.id == id && agent.is_none_or(|agent| agent.sees_task(task)))
                .ok_or_else(|| error("NOT_FOUND", "task is unavailable in this execution"))?;
            workflow
                .task_status(&state, vec![task])
                .await?
                .pop()
                .context("missing task status")?
        }
        Request::TaskAction { id, action } => {
            visible_task(workflow, agent, &id).await?;
            let (verb, text) = match action {
                crate::TodoAction::Start => ("start", None),
                crate::TodoAction::Stop => ("stop", None),
                crate::TodoAction::Retry => ("retry", None),
                crate::TodoAction::Update { description } => ("update", Some(description)),
            };
            workflow.task_action(&id, verb, text, None).await?;
            json!({"task":visible_task(workflow,agent,&id).await?})
        }
        Request::TaskCreate {
            requirement_id: explicit,
            title,
            description,
            role,
            request_id,
        } => {
            let requirement = requirement_id(agent, explicit.as_deref())?;
            if agent.is_some() && request_id.is_none() {
                return Err(error(
                    "REQUEST_ID_REQUIRED",
                    "Agent task creation requires a stable --request-id",
                ));
            }
            let receipt = request_id
                .map(|id| {
                    ensure!(
                        !id.is_empty()
                            && id.len() <= 128
                            && id
                                .bytes()
                                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)),
                        "invalid task request ID"
                    );
                    let source = agent
                        .and_then(|agent| agent.source_message_id.as_deref())
                        .unwrap_or("direct");
                    Ok::<_, anyhow::Error>(serde_json::to_string(&(requirement, source, id))?)
                })
                .transpose()?;
            let task = workflow
                .create_task_with_receipt(requirement.into(), title, description, role, receipt)
                .await?;
            json!({"task":task})
        }
        Request::WorkflowSettings => json!(workflow.snapshot().await.settings),
        Request::SetWorkflowSettings { changes } => {
            json!(
                workflow
                    .update_settings(changes, agent.map(|agent| agent.agent_id.as_str()))
                    .await?
            )
        }
        _ => anyhow::bail!("unsupported workflow command"),
    };
    Ok(response)
}
