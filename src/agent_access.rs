//! Rein permissions for a single active native turn.
use crate::{
    CommandError, Request, Response,
    local::Project,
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
    #[serde(skip)]
    pub permission_policy: crate::agents::Permissions,
}

impl AgentContext {
    pub fn allowed_actions(&self) -> Vec<&'static str> {
        let mut actions = vec!["context", "checkpoint.save", "checkpoint.read"];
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
                "spec.session.read",
                "chat.mentions",
                "todo.wait",
                "delegation.create",
                "delegation.read",
                "delegation.cancel",
                "coordination.retry",
                "todo.sync.retry",
                "todo.instruct",
                "chat.send",
                "chat.mention",
                "chat.history",
                "requirement.update",
                "spec.create",
                "spec.start",
                "todo.create",
                "todo.configure",
                "todo.update",
                "todo.start",
                "todo.stop",
                "todo.retry",
            ]);
        }
        match self.role {
            RunRole::Coding => actions.push("todo.result.submit"),
            RunRole::Review => actions.push("todo.review.submit"),
            RunRole::Group => actions.extend(["chat.history", "chat.mentions"]),
            RunRole::Spec => actions.extend([
                "spec.document.update",
                "chat.history",
                "spec.session.read",
                "chat.mentions",
            ]),
            _ => {}
        }
        if matches!(self.role, RunRole::Coding | RunRole::Review) && self.requirement_id.is_some() {
            actions.push("chat.history");
        }
        if actions.contains(&"chat.history") {
            actions.push("chat.members");
        }
        if self.role != RunRole::Chat || self.requirement_id.is_some() {
            actions.extend(["todo.artifacts", "doctor.todo", "doctor.blockers"]);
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
                "doctor.permissions",
                "agent.permission.get",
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

    pub fn authorize(&self, request: &Request, main_agent: Option<&str>) -> Result<()> {
        use Request::*;
        if matches!(self.role, RunRole::System | RunRole::GroupCoordinator)
            && main_agent != Some(self.agent_id.as_str())
        {
            return Err(error("ACCESS_DENIED", "main Agent assignment changed"));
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
            TaskConfigure { .. } => "todo.configure",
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
        .read(|state| {
            state
                .specs
                .iter()
                .find(|spec| spec.id == id && agent.is_none_or(|agent| agent.sees_spec(spec)))
                .cloned()
        })
        .await
        .ok_or_else(|| error("NOT_FOUND", "Spec is unavailable in this execution"))
}

pub(crate) async fn visible_task(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    id: &str,
) -> Result<crate::workflow::QueueTask> {
    workflow
        .read(|state| {
            state
                .tasks
                .iter()
                .find(|task| task.id == id && agent.is_none_or(|agent| agent.sees_task(task)))
                .cloned()
        })
        .await
        .ok_or_else(|| error("NOT_FOUND", "task is unavailable in this execution"))
}

pub(crate) fn scoped_specs<'a>(
    state: &'a crate::workflow::Snapshot,
    agent: Option<&AgentContext>,
    requirement: Option<&str>,
) -> impl Iterator<Item = &'a Spec> {
    state.specs.iter().filter(move |spec| {
        requirement.is_none_or(|id| id == spec.requirement_id)
            && agent.is_none_or(|a| a.sees_spec(spec))
    })
}

pub(crate) fn scoped_tasks<'a>(
    state: &'a crate::workflow::Snapshot,
    agent: Option<&AgentContext>,
    requirement: Option<&str>,
    include_superseded: bool,
) -> impl Iterator<Item = &'a crate::workflow::QueueTask> {
    state.tasks.iter().filter(move |task| {
        requirement.is_none_or(|id| id == task.requirement_id)
            && (include_superseded
                || !task.superseded
                || task.status == crate::local::TaskStatus::Running)
            && agent.is_none_or(|a| a.sees_task(task))
    })
}

pub(crate) fn spec_detail(workflow: &Workflow, spec: &Spec) -> Value {
    json!({
        "id":spec.id,"project_id":spec.project_id,"requirement_id":spec.requirement_id,
        "title":spec.title,"description":spec.description,"kind":spec.kind,
        "phase":spec.phase,"paused":spec.paused,"round":spec.round,"error":spec.error,
        "ready_for_next_phase":workflow.ready_for_next_phase(spec),
        "pending_plan_changes":workflow.has_plan_changes(spec),"plan":spec.plan,"approvals":spec.approvals,
    })
}

pub(crate) fn list_requirements(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    project_id: Option<String>,
    brief: bool,
) -> Result<Value> {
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
                if !brief {
                    row["description"] = json!(requirement.description);
                }
                row
            })
        })
        .collect();
    Ok(json!({"requirements":requirements}))
}

pub(crate) fn get_requirement(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    id: String,
) -> Result<Value> {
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
    Ok(json!({"requirement":requirement,"project":{"id":project.id,"name":project.name}}))
}

pub(crate) async fn workflow_command(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    request: Request,
    view: &crate::output::View,
) -> Result<Value> {
    let response = match request {
        Request::Context => {
            let mut result = agent.map_or_else(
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
            );
            if let Some(agent) = agent {
                let pool = &workflow.local.store.pool;
                if agent.role == RunRole::Spec {
                    let turn: Option<String> = sqlx::query_scalar(
                        "SELECT json_extract(snapshot,'$.spec_turn') FROM local_runs WHERE id=?",
                    )
                    .bind(&agent.run_id)
                    .fetch_one(pool)
                    .await?;
                    if let Some(turn) = turn {
                        result["planning"] = serde_json::from_str(&turn)?;
                    }
                }
                result["session_id"] =
                    sqlx::query_scalar::<_, String>("SELECT session_id FROM local_runs WHERE id=?")
                        .bind(&agent.run_id)
                        .fetch_optional(pool)
                        .await?
                        .into();
                if let (Some(requirement), Some(source)) =
                    (&agent.requirement_id, &agent.source_message_id)
                {
                    let message: Option<String> = sqlx::query_scalar(
                        "SELECT json_object('id',m.id,'sequence',m.sequence,'sender',m.kind,'agent_id',m.agent_id,
                            'reply_to',m.reply_to_message_id,'quoted_author',q.agent_id,
                            'quoted_task_id',COALESCE(w.task_id,d.target_task_id),
                            'recipients',json((SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=m.id)),
                            'references',json((SELECT json_group_array(json(value)) FROM json_each(m.parts) WHERE value->>'$.type'!='text')))
                         FROM group_messages m
                         LEFT JOIN group_messages q ON q.id=m.reply_to_message_id AND q.requirement_id=m.requirement_id
                         LEFT JOIN workflow_messages w ON w.id=q.id AND w.requirement_id=m.requirement_id
                         LEFT JOIN group_dispatches d ON d.request_id=q.id
                         WHERE m.requirement_id=? AND m.id=?")
                        .bind(requirement).bind(source).fetch_optional(pool).await?;
                    if let Some(message) = message {
                        result["message"] = serde_json::from_str(&message)?;
                    }
                    let discussion: Option<String> = sqlx::query_scalar("SELECT t.discussion_id FROM group_discussion_turns t JOIN group_dispatches d ON d.request_id=t.dispatch_id JOIN local_runs r ON r.request_id=d.request_id WHERE r.id=?").bind(&agent.run_id).fetch_optional(pool).await?;
                    if let Some(id) = discussion {
                        result["discussion_id"] = json!(id);
                        if result["message"]["id"] != id {
                            result["message"]["sender"] = json!("rein");
                        }
                    }
                }
            }
            result
        }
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
            workflow
                .local
                .create_requirement(project_id, title, description)
                .await?
        }
        Request::RequirementUpdate {
            id,
            title,
            description,
        } => {
            workflow
                .local
                .update_requirement(
                    requirement_id(agent, Some(&id))?,
                    agent.and_then(|a| a.project_id.as_deref()),
                    title,
                    description,
                )
                .await?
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
            list_requirements(workflow, agent, project_id, view.brief)?
        }
        Request::RequirementGet { id } => get_requirement(workflow, agent, id)?,
        Request::SpecList {
            requirement_id: explicit,
        } => {
            if let Some(id) = explicit.as_deref() {
                workflow.requirement(requirement_id(agent, Some(id))?)?;
            }
            let snapshot = workflow.snapshot().await;
            let specs: Vec<_> = scoped_specs(&snapshot, agent, explicit.as_deref()).map(|spec| if !view.brief && !view.counting(){spec_detail(workflow,spec)}else{json!({
                "id":spec.id,"project_id":spec.project_id,"requirement_id":spec.requirement_id,
                "title":spec.title,"kind":spec.kind,"phase":spec.phase,"paused":spec.paused
            })}).collect();
            json!({"specs":specs})
        }
        Request::SpecStart { id } => {
            visible_spec(workflow, agent, &id).await?;
            if let Some(agent) = agent {
                workflow.queue_spec_start(&id, agent).await?
            } else {
                let run = workflow.begin_spec(&id).await?;
                json!({"spec_id":id,"run_id":run.run_id,"state":run.state})
            }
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
            let mut detail = spec_detail(workflow, &spec);
            if agent.is_none_or(|agent| {
                matches!(agent.role, RunRole::System | RunRole::GroupCoordinator)
            }) && let Some(coordination) = workflow.spec_coordination(&id).await?
            {
                detail["coordination"] = coordination;
            }
            json!({"spec":detail})
        }
        Request::TaskList {
            requirement_id: explicit,
        } => {
            let requirement = requirement_id(agent, explicit.as_deref())?;
            workflow.requirement(requirement)?;
            let state = workflow.snapshot().await;
            let tasks: Vec<_> = view.task_window(scoped_tasks(&state, agent, Some(requirement), false)).into_iter()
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
        Request::TaskConfigure {
            id,
            agent: preferred,
            config,
        } => {
            visible_task(workflow, agent, &id).await?;
            ensure!(
                agent.is_none() || config.is_empty(),
                "Agent coordination may change task assignment only"
            );
            workflow.configure_task(&id, preferred, config).await?;
            json!({"task":visible_task(workflow, agent, &id).await?})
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
            agent: preferred,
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
                .create_task_with_receipt(
                    requirement.into(),
                    title,
                    description,
                    role,
                    receipt,
                    preferred,
                )
                .await?;
            json!({"task":task})
        }
        Request::WorkflowSettings => json!(workflow.read(|state| state.settings.clone()).await),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::TaskStatus;
    use crate::workflow::{QueueTask, Role};

    fn sample_task(id: &str, requirement_id: &str, spec_id: Option<&str>) -> QueueTask {
        QueueTask {
            id: id.into(),
            requirement_id: requirement_id.into(),
            spec_id: spec_id.map(Into::into),
            title: id.into(),
            description: String::new(),
            role: Role::Coding,
            status: TaskStatus::Todo,
            superseded: false,
            plan_id: None,
            criterion_id: None,
            round: 0,
            paused: false,
            manual: true,
            agent_id: None,
            preferred_agent: None,
            config: Default::default(),
            request_id: None,
            run_id: None,
            last_run_id: None,
            execution_state: None,
            attempt: 0,
            error: None,
            result: None,
            handoffs: vec![],
            directory: String::new(),
            started_at: None,
            completed_at: None,
            duration_ms: None,
            delegation: None,
        }
    }

    #[test]
    fn same_requirement_agents_can_read_all_tasks_in_requirement() {
        let own = sample_task("task-1", "req-a", None);
        let sibling = sample_task("task-2", "req-a", None);
        let spec_task = sample_task("task-3", "req-a", Some("spec-1"));
        let other_req = sample_task("task-4", "req-b", None);

        for role in [
            RunRole::Coding,
            RunRole::Review,
            RunRole::Group,
            RunRole::GroupCoordinator,
            RunRole::Spec,
            RunRole::Chat,
        ] {
            let ctx = AgentContext {
                role,
                agent_id: "Annie".into(),
                run_id: "run-1".into(),
                project_id: Some("proj-1".into()),
                requirement_id: Some("req-a".into()),
                spec_id: (role == RunRole::Spec).then(|| "spec-1".into()),
                task_id: matches!(role, RunRole::Coding | RunRole::Review).then(|| "task-1".into()),
                ..Default::default()
            };
            let actions = ctx.allowed_actions();
            assert!(actions.contains(&"todo.list"), "{role:?} should allow todo.list");
            assert!(actions.contains(&"todo.get"), "{role:?} should allow todo.get");
            assert!(actions.contains(&"todo.handoff"), "{role:?} should allow todo.handoff");
            assert!(actions.contains(&"todo.artifacts"), "{role:?} should allow todo.artifacts");
            assert!(ctx.sees_task(&own), "{role:?} should see own task");
            assert!(ctx.sees_task(&sibling), "{role:?} should see sibling task in same requirement");
            assert!(ctx.sees_task(&spec_task), "{role:?} should see spec task in same requirement");
            assert!(!ctx.sees_task(&other_req), "{role:?} must not see task in other requirement");
            if !matches!(role, RunRole::GroupCoordinator) {
                assert!(
                    !actions.contains(&"todo.create") && !actions.contains(&"todo.start"),
                    "{role:?} must not gain task write permissions"
                );
            }
        }

        let plain_chat = AgentContext {
            role: RunRole::Chat,
            agent_id: "Annie".into(),
            run_id: "run-2".into(),
            ..Default::default()
        };
        assert!(!plain_chat.allowed_actions().contains(&"todo.get"));
    }
}
