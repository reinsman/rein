use crate::{Request, Response, WireRequest, agent_access, platform::*};
use anyhow::{Result, ensure};
use reqwest::Method;
pub(crate) const REPRESENTATION: &str = "x-rein-cli";

pub(crate) async fn respond(
    local: &crate::local::LocalRuntime,
    workflow: &crate::workflow::Workflow,
    origin: &str,
    stop: &tokio_util::sync::CancellationToken,
    wire: WireRequest,
    agent: Option<&agent_access::AgentContext>,
) -> Response {
    let audit = agent.map(|agent| {
        let resource = route(&wire.request).ok();
        let action = match &wire.request {
            Request::Platform { operation } => operation
                .permission(agent)
                .unwrap_or("restricted_operation"),
            other => request_action(other),
        };
        (agent, resource, action)
    });
    let wait = matches!(
        &wire.request,
        Request::Platform {
            operation: Operation::Run(RunOps::Wait { .. }) | Operation::Todo(TodoOps::Wait { .. })
        }
    );
    let operation = async {
        let crate::WireRequest { request, output } = wire;
        if let Some(agent) = agent {
            agent.authorize(&request, local.main_agent().as_deref())?;
        }
        let show_permission_details = output.brief == Some(false);
        let view = crate::output::View::new(output, &request, agent)?;
        let agent_view = |agent: crate::agents::AgentConfig| serde_json::json!({"name":agent.name,"provider":agent.provider,"enabled":agent.enabled});
        let response = match request {
            Request::Platform { operation } => Response::Data {
                data: crate::platform::execute(workflow, agent, operation, &view).await?,
            },
            Request::Context => {
                let mut data =
                    agent_access::workflow_command(workflow, agent, Request::Context, &view)
                        .await?;
                if show_permission_details {
                    data["transport"] = serde_json::json!("loopback_http");
                    data["authorization"] = serde_json::json!(if agent.is_some() {
                        "run_token"
                    } else {
                        "local_user"
                    });
                    data["process_isolation"] = serde_json::json!("provider");
                    if let Some(agent) = agent {
                        data["permission_policy"] = serde_json::json!(agent.permission_policy);
                        data["permission_source"] = serde_json::json!(match agent.role {
                            agent_access::RunRole::System
                            | agent_access::RunRole::GroupCoordinator => "main_agent_assignment",
                            _ => "run_context",
                        });
                    }
                }
                Response::Data { data }
            }
            Request::Status => Response::Status {
                pid: std::process::id(),
                console_url: origin.to_owned(),
            },
            Request::Stop => {
                stop.cancel();
                Response::Stopping
            }
            Request::AgentsList => {
                let busy = workflow.busy_agents().await?;
                let agents = local
                    .agents
                    .list()?
                    .into_iter()
                    .map(|config| {
                        let active = busy.contains(&config.name);
                        let mut item = if agent.is_some() || view.brief || view.counting() {
                            agent_view(config)
                        } else {
                            serde_json::json!(config.redacted())
                        };
                        item["busy"] = serde_json::json!(active);
                        item
                    })
                    .collect();
                Response::Data {
                    data: serde_json::Value::Array(agents),
                }
            }
            Request::InspectAgent { name } if agent.is_some() => Response::Data {
                data: agent_view(local.agents.get(&name)?),
            },
            Request::InspectAgent { name } => Response::LocalAgent {
                agent: local.agents.get(&name)?.redacted(),
            },
            Request::SearchAgentMemory { name, query } => Response::AgentMemoryMatches {
                result: local
                    .recall_agent_memory(&name, &query, view.limit())
                    .await?,
            },
            Request::AddAgent { config } => Response::LocalAgent {
                agent: local.add_agent(config).await?.redacted(),
            },
            Request::SetAgentEnabled { name, enabled } => {
                let config = local
                    .set_enabled_for(&name, enabled, agent.map(|agent| agent.agent_id.as_str()))
                    .await?;
                if agent.is_some() {
                    Response::Data {
                        data: agent_view(config),
                    }
                } else {
                    Response::LocalAgent {
                        agent: config.redacted(),
                    }
                }
            }
            Request::RemoveAgent { name } => {
                local.remove_agent(&name).await?;
                Response::AgentRemoved { name }
            }
            Request::ProjectDelete { id, dry_run } => {
                if dry_run {
                    return Ok(Response::Data {
                        data: workflow.deletion_preview("project", &id).await?,
                    });
                }
                workflow.delete_project(&id).await?;
                Response::Data {
                    data: serde_json::json!({"deleted": id}),
                }
            }
            Request::RequirementDelete { id, dry_run } => {
                if dry_run {
                    return Ok(Response::Data {
                        data: workflow.deletion_preview("requirement", &id).await?,
                    });
                }
                workflow.delete_requirement(&id).await?;
                Response::Data {
                    data: serde_json::json!({"deleted": id}),
                }
            }
            Request::SpecDelete { id } => {
                workflow.delete_spec(&id).await?;
                Response::Data {
                    data: serde_json::json!({"deleted": id}),
                }
            }
            Request::PruneHistory { days } => Response::Data {
                data: workflow.prune_history(days).await?,
            },
            request => Response::Data {
                data: agent_access::workflow_command(workflow, agent, request, &view).await?,
            },
        };
        view.render(response)
    };
    let result: Result<Response> = if wait {
        tokio::select! {
            result=operation=>result,
            _=stop.cancelled()=>Err(anyhow::anyhow!("reind is stopping")),
        }
    } else {
        operation.await
    };
    if let Some((agent, Some(route), action)) = audit {
        let outcome = match &result {
            Ok(_) => "ok",
            Err(err) => err
                .downcast_ref::<crate::CommandError>()
                .map_or("COMMAND_FAILED", |e| e.code.as_str()),
        };
        if let Err(error) = crate::audit::record(local, agent, action, &route, outcome).await {
            eprintln!("reind: failed to persist Agent operation receipt: {error:#}");
        }
    }
    result.unwrap_or_else(agent_access::failure)
}

pub(crate) struct Route {
    pub method: Method,
    pub path: String,
}

pub(crate) fn route(request: &Request) -> Result<Route> {
    const GET: Method = Method::GET;
    const POST: Method = Method::POST;
    const PATCH: Method = Method::PATCH;
    const PUT: Method = Method::PUT;
    const DELETE: Method = Method::DELETE;
    use Request::*;
    let segment = |value: &str| -> Result<String> {
        ensure!(
            !value.is_empty() && value != "." && value != ".." && !value.contains('/'),
            "invalid resource identifier"
        );
        let mut url = reqwest::Url::parse("http://localhost/")?;
        url.path_segments_mut().unwrap().pop_if_empty().push(value);
        Ok(url.path()[1..].to_owned())
    };
    let agent = |id: &str| -> Result<String> { Ok(format!("/api/agents/{}", segment(id)?)) };
    let spec = |id: &str| -> Result<String> { Ok(format!("/api/specs/{}", segment(id)?)) };
    let task = |id: &str| -> Result<String> { Ok(format!("/api/tasks/{}", segment(id)?)) };
    let run = |id: &str| -> Result<String> { Ok(format!("/api/runs/{}", segment(id)?)) };
    let artifact = |id: &str, name: &str| -> Result<String> {
        Ok(format!(
            "/api/artifacts/{}/{}",
            segment(id)?,
            segment(name)?
        ))
    };
    let group = |id: &Option<String>| -> Result<String> {
        Ok(match id {
            Some(id) => format!("/api/requirements/{}/chat", segment(id)?),
            None => "/api/context/chat".into(),
        })
    };
    let (method, path) = match request {
        Status => (GET, "/api/daemon".into()),
        Stop => (POST, "/api/daemon/stop".into()),
        Context => (GET, "/api/context".into()),
        AgentsList => (GET, "/api/agents".into()),
        AddAgent { .. } => (POST, "/api/agents".into()),
        InspectAgent { name } => (GET, agent(name)?),
        SetAgentEnabled { name, .. } => (POST, format!("{}/availability", agent(name)?)),
        RemoveAgent { name } => (DELETE, agent(name)?),
        SearchAgentMemory { name, .. } => (POST, format!("{}/memory/search", agent(name)?)),
        ProjectList => (GET, "/api/projects".into()),
        ProjectGet { id } => (GET, format!("/api/projects/{}", segment(id)?)),
        ProjectDelete { id, .. } => (DELETE, format!("/api/projects/{}", segment(id)?)),
        ProjectCreate { .. } | ProjectUpdate { .. } => (POST, "/api/projects".into()),
        RequirementList { .. } => (GET, "/api/requirements".into()),
        RequirementCreate { .. } => (POST, "/api/requirements".into()),
        RequirementGet { id } => (GET, format!("/api/requirements/{}", segment(id)?)),
        RequirementDelete { id, .. } => (DELETE, format!("/api/requirements/{}", segment(id)?)),
        RequirementUpdate { id, .. } => (PATCH, format!("/api/requirements/{}", segment(id)?)),
        SpecList { .. } => (GET, "/api/specs".into()),
        SpecCreate { .. } => (POST, "/api/specs".into()),
        SpecGet { id } => (GET, spec(id)?),
        SpecDelete { id } => (DELETE, spec(id)?),
        PruneHistory { .. } => (POST, "/api/maintenance/prune".into()),
        SpecStart { id } => (POST, format!("{}/start", spec(id)?)),
        SpecDocument { id, name } | TaskHandoff { id, file: name } => (GET, artifact(id, name)?),
        SpecPlan { id } => (GET, format!("{}/plan", spec(id)?)),
        SpecPlanDiff { id } => (GET, format!("{}/plan-changes", spec(id)?)),
        TaskList { .. } | TaskStatus { .. } => (GET, "/api/tasks".into()),
        TaskCreate { .. } => (POST, "/api/tasks".into()),
        TaskGet { id } => (GET, task(id)?),
        TaskExplain { id } => (GET, format!("{}/status", task(id)?)),
        TaskAction { id, .. } => (POST, format!("{}/action", task(id)?)),
        TaskConfigure { id, .. } => (PUT, format!("{}/config", task(id)?)),
        WorkflowSettings => (GET, "/api/agents/roles".into()),
        SetWorkflowSettings { .. } => (POST, "/api/agents/roles".into()),
        Platform { operation } => match operation {
            Operation::Audit(AuditOps::List { .. }) => (GET, "/api/audit".into()),
            Operation::Audit(AuditOps::Get { id }) => (GET, format!("/api/audit/{id}")),

            Operation::Agent(op) => match op {
                AgentOps::Probe { name } => (POST, format!("{}/probe", agent(name)?)),
                AgentOps::Capabilities { name } | AgentOps::Models { name } => {
                    (GET, format!("{}/capabilities", agent(name)?))
                }
                AgentOps::Quota { name, refresh } => {
                    if *refresh {
                        (POST, format!("{}/quota/refresh", agent(name)?))
                    } else {
                        (GET, format!("{}/quota", agent(name)?))
                    }
                }

                AgentOps::Permission(PermissionOps::Get { name }) => {
                    (GET, format!("{}/permissions", agent(name)?))
                }
                AgentOps::Update { name, .. }
                | AgentOps::Model(ModelOps::Set { name, .. })
                | AgentOps::Skill(SkillOps::Enable { name, .. } | SkillOps::Disable { name, .. }) => {
                    (PUT, agent(name)?)
                }
                AgentOps::Skill(SkillOps::Install { name, .. }) => {
                    (POST, format!("{}/skills", agent(name)?))
                }
                AgentOps::Skill(SkillOps::List { name }) => {
                    (GET, format!("{}/skills", agent(name)?))
                }
                AgentOps::Model(ModelOps::List { .. }) => (GET, "/api/agents/models".into()),
            },
            Operation::Memory(op) => match op {
                MemoryOps::Status => (GET, "/api/openviking/health".into()),
                MemoryOps::List { agent: name } => (GET, format!("{}/memory", agent(name)?)),
                MemoryOps::Sync { agent: name } => (POST, format!("{}/memory/sync", agent(name)?)),
                MemoryOps::Read { agent: name, .. } => {
                    (POST, format!("{}/memory/read", agent(name)?))
                }
                MemoryOps::Save { agent: name, .. } | MemoryOps::Update { agent: name, .. } => {
                    (PUT, format!("{}/memory/file", agent(name)?))
                }
                MemoryOps::Delete { agent: name, .. } => {
                    (DELETE, format!("{}/memory/file", agent(name)?))
                }
            },
            Operation::Chat(op) => match op {
                ChatOps::Forks { session } => {
                    (GET, format!("/api/sessions/{}/forks", segment(session)?))
                }
                ChatOps::Mentions { requirement } => {
                    (GET, format!("{}/mentions", group(requirement)?))
                }
                ChatOps::List { agent: name } | ChatOps::Get { agent: name, .. } => {
                    (GET, format!("{}/history", agent(name)?))
                }
                ChatOps::History { requirement, .. }
                | ChatOps::Members { requirement }
                | ChatOps::Message { requirement, .. } => (GET, group(requirement)?),
                ChatOps::Send { agent: Some(_), .. } => (POST, "/api/runs".into()),
                ChatOps::Send { requirement, .. } | ChatOps::Mention { requirement, .. } => {
                    (POST, group(requirement)?)
                }
                ChatOps::Fork { run: id, .. } => (POST, format!("{}/fork", run(id)?)),
            },
            Operation::Checkpoint(CheckpointOps::Save(_)) => {
                (POST, "/api/context/checkpoints".into())
            }
            Operation::Checkpoint(CheckpointOps::List { .. }) => {
                (GET, "/api/context/checkpoints".into())
            }
            Operation::Checkpoint(CheckpointOps::Get { id }) => {
                (GET, format!("/api/context/checkpoints/{}", segment(id)?))
            }
            Operation::Session(SessionOps::Config(SessionConfigOps::Get { id })) => {
                (GET, format!("/api/sessions/{}/config", segment(id)?))
            }
            Operation::Session(SessionOps::Config(
                SessionConfigOps::Set { id, .. } | SessionConfigOps::Reset { id, .. },
            )) => (PUT, format!("/api/sessions/{}/config", segment(id)?)),
            Operation::Session(SessionOps::State { id }) => {
                (GET, format!("/api/sessions/{}/state", segment(id)?))
            }
            Operation::Session(SessionOps::Usage { id }) => {
                (GET, format!("/api/sessions/{}/usage", segment(id)?))
            }
            Operation::Session(SessionOps::Stop { id }) => {
                (POST, format!("/api/sessions/{}/stop", segment(id)?))
            }
            Operation::Session(SessionOps::Inbox(op)) => match op {
                SessionInboxOps::List { id } => {
                    (GET, format!("/api/sessions/{}/inbox", segment(id)?))
                }
                SessionInboxOps::Send { id, .. } => {
                    (POST, format!("/api/sessions/{}/inbox", segment(id)?))
                }
                SessionInboxOps::Edit { id, message_id, .. } => (
                    PATCH,
                    format!(
                        "/api/sessions/{}/inbox/{}",
                        segment(id)?,
                        segment(message_id)?
                    ),
                ),
                SessionInboxOps::Withdraw { id, message_id, .. } => (
                    DELETE,
                    format!(
                        "/api/sessions/{}/inbox/{}",
                        segment(id)?,
                        segment(message_id)?
                    ),
                ),
                SessionInboxOps::Read { id, message_id } => (
                    POST,
                    format!(
                        "/api/sessions/{}/inbox/{}/read",
                        segment(id)?,
                        segment(message_id)?
                    ),
                ),
                SessionInboxOps::Resolve { id, message_id, .. } => (
                    POST,
                    format!(
                        "/api/sessions/{}/inbox/{}/resolve",
                        segment(id)?,
                        segment(message_id)?
                    ),
                ),
                SessionInboxOps::Resume { id } => {
                    (POST, format!("/api/sessions/{}/inbox/resume", segment(id)?))
                }
            },
            Operation::Run(op) => match op {
                RunOps::Start { .. } => (POST, "/api/runs".into()),

                RunOps::Wait { id, .. } => (GET, format!("{}/wait", run(id)?)),
                RunOps::List { .. } => (GET, "/api/runs".into()),
                RunOps::Get { id } => (GET, run(id)?),
                RunOps::Reply { id, .. } => (POST, format!("{}/reply", run(id)?)),
                RunOps::Stop { id, .. } => (POST, format!("{}/cancel", run(id)?)),
                RunOps::Instruct { id, .. } => (POST, format!("{}/instruction", run(id)?)),
            },
            Operation::Spec(op) => match op {
                SpecOps::Chat { id, .. } => (POST, format!("{}/chat", spec(id)?)),
                SpecOps::Session(SpecSessionOps::List { id } | SpecSessionOps::Get { id, .. }) => {
                    (GET, format!("{}/sessions", spec(id)?))
                }
                SpecOps::Task(PlanTaskOps::Submit { id, .. }) => {
                    (POST, format!("{}/tasks", spec(id)?))
                }
                SpecOps::Approve { id, .. }
                | SpecOps::Build { id, .. }
                | SpecOps::Pause { id }
                | SpecOps::Resume { id }
                | SpecOps::Verify { id }
                | SpecOps::Complete { id }
                | SpecOps::Reopen { id } => (POST, format!("{}/action", spec(id)?)),
            },
            Operation::Apply { id, .. } => (POST, format!("{}/plan-changes", spec(id)?)),
            Operation::UpdateDocument { id, name, .. } => (POST, artifact(id, name)?),
            Operation::Todo(op) => match op {
                TodoOps::Wait { id, .. } => (GET, format!("{}/wait", task(id)?)),
                TodoOps::Chat { id, .. } => (POST, format!("{}/chat", task(id)?)),
                TodoOps::Sync(SyncOps::Retry { message }) => (
                    POST,
                    format!("/api/task-messages/{}/retry", segment(message)?),
                ),
                TodoOps::Delete { id } => (DELETE, task(id)?),
                TodoOps::Artifacts { id } => (GET, format!("{}/artifacts", task(id)?)),
                TodoOps::Usage { id } => (GET, format!("{}/usage", task(id)?)),
                TodoOps::Instruct { id, .. } => (POST, format!("{}/instruction", task(id)?)),
                TodoOps::Result(_) => (POST, "/api/context/task/result".into()),
                TodoOps::Review(_) => (POST, "/api/context/task/review".into()),
            },
            Operation::Delegation(op) => match op {
                DelegationOps::Create { .. } => (POST, "/api/delegations".into()),
                DelegationOps::List { .. } => (GET, "/api/delegations".into()),
                DelegationOps::Get { id } => (GET, format!("/api/delegations/{}", segment(id)?)),
                DelegationOps::Cancel { id } => {
                    (POST, format!("/api/delegations/{}/cancel", segment(id)?))
                }
            },
            Operation::CoordinationRetry { .. } => (POST, "/api/coordination/retry".into()),
            Operation::Doctor(_) => (GET, "/api/diagnostics".into()),
        },
    };
    Ok(Route { method, path })
}

fn request_action(request: &Request) -> &'static str {
    use Request::*;
    match request {
        Context => "context",
        ProjectCreate { .. } => "project.create",
        ProjectUpdate { .. } => "project.update",
        RequirementCreate { .. } => "requirement.create",
        RequirementUpdate { .. } => "requirement.update",
        SpecCreate { .. } => "spec.create",
        SpecStart { .. } => "spec.start",
        TaskAction { action, .. } => match action {
            crate::TodoAction::Start => "todo.start",
            crate::TodoAction::Stop => "todo.stop",
            crate::TodoAction::Retry => "todo.retry",
            crate::TodoAction::Update { .. } => "todo.update",
        },
        TaskCreate { .. } => "todo.create",
        TaskConfigure { .. } => "todo.configure",
        SetWorkflowSettings { .. } => "agent.role.set",
        SetAgentEnabled { enabled: true, .. } => "agent.up",
        SetAgentEnabled { enabled: false, .. } => "agent.down",
        SearchAgentMemory { .. } => "memory.search",
        _ => "resource",
    }
}
