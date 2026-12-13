//! Rein permissions for a single active native turn.
use crate::{
    CommandError, Request, Response,
    local::Project,
    workflow::{Spec, Workflow},
};
use anyhow::{Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};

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
            actions.push("memory.search");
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
                actions.extend(["spec.list", "spec.get"]);
            }
        }
        match self.role {
            RunRole::System => actions.extend([
                "agent.list",
                "agent.inspect",
                "agent.up",
                "agent.down",
                "workflow.settings.get",
                "workflow.settings.set",
                "task.list",
                "task.create",
                "task.get",
            ]),
            RunRole::GroupCoordinator => actions.extend(["task.list", "task.create", "task.get"]),
            RunRole::Group | RunRole::Spec | RunRole::Coding | RunRole::Review => {
                actions.extend(["task.list", "task.get"]);
            }
            RunRole::Chat => {}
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
            Context => "context",
            SearchAgentMemory { name, .. } if name == &self.agent_id => "memory.search",
            AgentsList => "agent.list",
            InspectAgent { .. } => "agent.inspect",
            SetAgentEnabled { enabled: true, .. } => "agent.up",
            SetAgentEnabled { enabled: false, .. } => "agent.down",
            ProjectList => "project.list",
            ProjectGet { .. } => "project.get",
            RequirementList { .. } => "requirement.list",
            RequirementGet { .. } => "requirement.get",
            SpecList { .. } => "spec.list",
            SpecGet { .. } => "spec.get",
            TaskList { .. } => "task.list",
            TaskGet { .. } => "task.get",
            TaskCreate { .. } => "task.create",
            WorkflowSettings => "workflow.settings.get",
            SetWorkflowSettings { .. } => "workflow.settings.set",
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

fn requirement_id<'a>(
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

pub(crate) async fn workflow_command(
    workflow: &Workflow,
    agent: Option<&AgentContext>,
    request: Request,
) -> Result<Value> {
    Ok(match request {
        Request::Context => agent.map_or_else(
            || json!({"role":"local_user","agent_id":null,"run_id":null,"project_id":null,"requirement_id":null,"spec_id":null,"task_id":null,"source_message_id":null}),
            |agent| {
                let mut view = json!(agent);
                view["allowed_actions"] = json!(agent.allowed_actions());
                view
            },
        ),
        Request::ProjectList => {
            let projects: Vec<_> = visible_projects(workflow, agent)?.into_iter()
                .map(|project| json!({"id":project.id,"name":project.name}))
                .collect();
            json!({"projects":projects})
        }
        Request::ProjectGet { id } => {
            let project = visible_projects(workflow, agent)?.into_iter().find(|project| project.id == id)
                .ok_or_else(|| error("NOT_FOUND", "project is unavailable in this execution"))?;
            json!({"project":project})
        }
        Request::RequirementList { project_id } => {
            let mut projects = visible_projects(workflow, agent)?;
            if let Some(id) = project_id {
                projects.retain(|project| project.id == id);
                if projects.is_empty() {
                    return Err(error("NOT_FOUND", "project is unavailable in this execution"));
                }
            }
            let requirements: Vec<_> = projects.iter().flat_map(|project| {
                project.requirements.iter().map(|requirement| json!({
                    "id":requirement.id,"title":requirement.title,
                    "project_id":project.id,"project_name":project.name,
                }))
            }).collect();
            json!({"requirements":requirements})
        }
        Request::RequirementGet { id } => {
            if agent.and_then(|agent| agent.requirement_id.as_ref()).is_some_and(|bound| bound != &id) {
                return Err(error("NOT_FOUND", "requirement is unavailable in this execution"));
            }
            let (project, requirement) = workflow.requirement(&id)?;
            if agent.and_then(|agent| agent.project_id.as_ref()).is_some_and(|bound| bound != &project.id) {
                return Err(error("NOT_FOUND", "requirement is unavailable in this execution"));
            }
            json!({"requirement":requirement,"project":{"id":project.id,"name":project.name}})
        }
        Request::SpecList { requirement_id: explicit } => {
            if let Some(id) = explicit.as_deref() {
                workflow.requirement(requirement_id(agent, Some(id))?)?;
            }
            let snapshot = workflow.snapshot().await;
            let specs: Vec<_> = snapshot.specs.iter().filter(|spec| {
                explicit.as_ref().is_none_or(|id| id == &spec.requirement_id)
                    && agent.is_none_or(|agent| agent.sees_spec(spec))
            }).map(|spec| json!({
                "id":spec.id,"project_id":spec.project_id,"requirement_id":spec.requirement_id,
                "title":spec.title,"kind":spec.kind,"phase":spec.phase,"paused":spec.paused
            })).collect();
            json!({"specs":specs})
        }
        Request::SpecGet { id } => {
            let snapshot = workflow.snapshot().await;
            let spec = snapshot.specs.iter().find(|spec| {
                spec.id == id && agent.is_none_or(|agent| agent.sees_spec(spec))
            }).ok_or_else(|| error("NOT_FOUND", "Spec is unavailable in this execution"))?;
            json!({"spec":{
                "id":spec.id,"project_id":spec.project_id,"requirement_id":spec.requirement_id,
                "title":spec.title,"description":spec.description,"kind":spec.kind,
                "phase":spec.phase,"paused":spec.paused,"round":spec.round,"error":spec.error,
                "ready_for_next_phase":workflow.ready_for_next_phase(spec),
                "pending_plan_changes":workflow.has_plan_changes(spec),"plan":spec.plan,
            }})
        }
        Request::TaskList { requirement_id: explicit } => {
            let requirement = requirement_id(agent, explicit.as_deref())?;
            workflow.requirement(requirement)?;
            let state = workflow.snapshot().await;
            let tasks: Vec<_> = state.tasks.iter().filter(|task| {
                task.requirement_id == requirement
                    && (!task.superseded || task.status == crate::local::TaskStatus::Running)
                    && agent.is_none_or(|agent| {
                    agent.task_id.as_ref().is_none_or(|id| id == &task.id)
                        && agent.spec_id.as_ref().is_none_or(|id| task.spec_id.as_ref() == Some(id))
                })
            }).collect();
            json!({"requirement_id":requirement,"tasks":tasks})
        }
        Request::TaskGet { id } => {
            let state = workflow.snapshot().await;
            let task = state.tasks.iter().find(|task| {
                task.id == id && agent.is_none_or(|agent| {
                    agent.requirement_id.as_ref().is_none_or(|id| id == &task.requirement_id)
                        && agent.task_id.as_ref().is_none_or(|id| id == &task.id)
                        && agent.spec_id.as_ref().is_none_or(|id| task.spec_id.as_ref() == Some(id))
                })
            }).ok_or_else(|| error("NOT_FOUND", "task is unavailable in this execution"))?;
            json!({"task":task})
        }
        Request::TaskCreate { requirement_id: explicit, title, description, role, request_id } => {
            let requirement = requirement_id(agent, explicit.as_deref())?;
            if agent.is_some() && request_id.is_none() {
                return Err(error("REQUEST_ID_REQUIRED", "Agent task creation requires a stable --request-id"));
            }
            let receipt = request_id.map(|id| {
                ensure!(!id.is_empty() && id.len() <= 128 && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte)), "invalid task request ID");
                let source = agent.and_then(|agent| agent.source_message_id.as_deref()).unwrap_or("direct");
                Ok::<_, anyhow::Error>(serde_json::to_string(&(requirement, source, id))?)
            }).transpose()?;
            let task = workflow.create_task_with_receipt(requirement.into(), title, description, role, receipt).await?;
            json!({"task":task})
        }
        Request::WorkflowSettings => json!(workflow.snapshot().await.settings),
        Request::SetWorkflowSettings { changes } => {
            json!(workflow.update_settings(changes, agent.map(|agent| agent.agent_id.as_str())).await?)
        }
        _ => anyhow::bail!("unsupported workflow command"),
    })
}
