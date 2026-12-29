//! Typed CLI operations shared by the local client and daemon.
pub use crate::context::checkpoint::CheckpointOps;
use crate::{
    agent_access::{AgentContext, RunRole, requirement_id, visible_spec, visible_task},
    agents::{memory, skills},
    workflow::{Role, TaskResult, Workflow},
};
use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Audit(AuditOps),
    Agent(AgentOps),
    Memory(MemoryOps),
    Chat(ChatOps),
    Run(RunOps),
    Session(SessionOps),
    Checkpoint(CheckpointOps),
    Spec(SpecOps),
    Apply {
        id: String,
        token: String,
        stop_running: bool,
    },
    UpdateDocument {
        id: String,
        name: String,
        content: String,
        revision: String,
    },
    Todo(TodoOps),
    Delegation(DelegationOps),
    CoordinationRetry {
        event: String,
    },
    Doctor(Option<Diagnostic>),
}

#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum AuditOps {
    /// List recent Agent operations
    List {
        #[arg(long)]
        agent: Option<String>,
        #[arg(long, default_value_t=20,value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Inspect an Agent operation receipt
    Get { id: i64 },
}

#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum AgentOps {
    /// Negotiate ACP capabilities and cache the Agent's configuration options
    Probe { name: String },
    /// Read the most recent ACP capability snapshot
    Capabilities { name: String },
    /// List the Agent's advertised model options
    Models { name: String },
    /// Inspect or refresh the Agent's ACP account quota snapshot
    Quota {
        name: String,
        #[arg(long)]
        refresh: bool,
    },
    /// Inspect effective execution permissions
    #[command(subcommand)]
    Permission(PermissionOps),
    /// Update model or reasoning effort. Use "default" to clear an override
    Update {
        name: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long, visible_alias = "thought-level")]
        effort: Option<String>,
    },
    /// Manage discovered skills
    #[command(subcommand)]
    Skill(SkillOps),
    /// Inspect configured models or change one Agent
    #[command(subcommand)]
    Model(ModelOps),
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum PermissionOps {
    /// Show configured and effective native permissions
    Get { name: String },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum SkillOps {
    /// Install native Rein skills; preserve user edits unless force is specified.
    Install {
        name: String,
        #[arg(long)]
        force: bool,
    },

    /// List discovered skills and their enabled state
    List { name: String },
    /// Enable a skill by unique name or manifest path
    Enable { name: String, skill: String },
    /// Disable a skill by unique name or manifest path
    Disable { name: String, skill: String },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum ModelOps {
    /// List per-Agent model overrides and provider defaults
    List { name: Option<String> },
    /// Set a model override or use default to clear it
    Set { name: String, model: String },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum MemoryOps {
    /// Inspect OpenViking health
    Status,
    /// List the synced memory entries
    List {
        #[arg(long)]
        agent: String,
    },
    /// Read content and the revision of editable Markdown
    Read {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        path: String,
    },
    /// Create a Markdown memory
    Save {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        path: String,
        #[arg(long)]
        content: String,
    },
    /// Replace a Markdown memory using the revision from read
    Update {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        path: String,
        #[arg(long)]
        content: String,
        #[arg(long)]
        revision: String,
    },
    /// Delete a Markdown memory as the local user
    Delete {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        path: String,
    },
    /// Refresh the local memory snapshot
    Sync {
        #[arg(long)]
        agent: String,
    },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum ChatOps {
    /// List branches attached to a private session
    Forks { session: String },
    /// List mentions in a requirement
    Mentions {
        #[arg(long)]
        requirement: Option<String>,
    },
    /// List private sessions for an Agent
    List {
        #[arg(long)]
        agent: String,
    },
    /// Read a page of private session history
    Get {
        session: String,
        #[arg(long)]
        agent: String,
        #[arg(long, default_value = "")]
        before: String,
    },
    /// List members of the current requirement group
    Members {
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Read one group message by ID
    Message {
        id: String,
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Read a requirement's group timeline
    History {
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long)]
        before: Option<i64>,
        #[arg(long, conflicts_with_all=["before","before_id"])]
        after: Option<String>,
        #[arg(long, conflicts_with = "before")]
        before_id: Option<String>,
        #[arg(long)]
        discussion: Option<String>,
        #[arg(long, conflicts_with_all=["before","before_id","after","discussion","task"])]
        unseen: bool,
        #[arg(long)]
        task: Option<String>,
    },
    /// Post to a requirement or send a private message
    Send {
        #[arg(long, conflicts_with = "requirement")]
        agent: Option<String>,
        #[arg(long, requires = "agent")]
        session: Option<String>,
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long)]
        text: String,
        #[arg(long)]
        request_id: String,
    },
    /// Address Agents in a requirement group
    Mention {
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long, required = true)]
        agent: Vec<String>,
        #[arg(long)]
        text: String,
        #[arg(long)]
        request_id: String,
    },
    /// Start a branch from a private chat run
    Fork {
        run: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        request_id: String,
    },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum SessionOps {
    #[command(subcommand)]
    Config(SessionConfigOps),
    /// Inspect session protocol, foreground, background and inbox pause state
    State { id: String },
    /// Inspect session context occupancy, cumulative turn token usage and cost
    Usage { id: String },
    /// Explicitly stop active execution and pause Inbox auto-dispatch (preserves queued messages)
    Stop { id: String },
    #[command(subcommand)]
    Inbox(SessionInboxOps),
}

#[derive(Debug, Serialize, Deserialize, Subcommand)]
#[allow(clippy::large_enum_variant)]
pub enum SessionInboxOps {
    /// List Inbox messages and delivery records for a session
    List { id: String },
    /// Send a Queue, Steer, or Notify message to a session Inbox
    Send {
        id: String,
        body: String,
        #[arg(long, default_value = "queue")]
        mode: String,
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        thought_level: Option<String>,
        #[arg(long = "mode-option")]
        mode_option: Option<String>,
        #[arg(long = "option")]
        options: Vec<String>,
        #[arg(long)]
        task_id: Option<String>,
        #[arg(long)]
        attempt_id: Option<String>,
        #[arg(long)]
        reply_to: Option<String>,
        #[arg(long)]
        sender_id: Option<String>,
    },
    /// Edit an unsent queued message body (retains original config snapshot)
    Edit {
        id: String,
        message_id: String,
        body: String,
        #[arg(long)]
        revision: i64,
    },
    /// Withdraw an unsent queued message
    Withdraw {
        id: String,
        message_id: String,
        #[arg(long)]
        revision: i64,
    },
    /// Mark a Notify message as read
    Read { id: String, message_id: String },
    /// Resolve an uncertain delivery after restart (confirmed or discard)
    Resolve {
        id: String,
        message_id: String,
        #[arg(long)]
        action: String,
    },
    /// Resume paused Inbox auto-dispatch for a session
    Resume { id: String },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum SessionConfigOps {
    Get {
        id: String,
    },
    Set {
        id: String,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        thought_level: Option<String>,
        #[arg(long)]
        mode: Option<String>,
        #[arg(long = "option")]
        options: Vec<String>,
        #[arg(long)]
        revision: Option<i64>,
    },
    Reset {
        id: String,
        #[arg(long)]
        revision: Option<i64>,
    },
}

fn config_selection(
    model: Option<String>,
    thought_level: Option<String>,
    mode: Option<String>,
    options: Vec<String>,
) -> Result<crate::acp::config::ConfigOverrides> {
    let options = options
        .into_iter()
        .map(|item| {
            let (id, value) = item
                .split_once('=')
                .context("configuration option must be ID=VALUE")?;
            ensure!(
                !id.is_empty() && !value.is_empty(),
                "configuration option cannot be empty"
            );
            Ok((
                id.to_owned(),
                agent_client_protocol::v1::schema::SessionConfigOptionValue::value_id(
                    value.to_owned(),
                ),
            ))
        })
        .collect::<Result<_>>()?;
    Ok(crate::acp::config::ConfigOverrides {
        model,
        thought_level,
        mode,
        permissions: None,
        require_file_isolation: None,
        options,
    })
}

#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum RunOps {
    /// Start a prompt with optional one-run execution settings
    Start {
        agent: String,
        prompt: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        thought_level: Option<String>,
        #[arg(long)]
        mode: Option<String>,
        #[arg(long = "option")]
        options: Vec<String>,
        #[arg(long)]
        request_id: Option<String>,
    },
    /// Wait for a run to stop or need user input
    Wait {
        id: String,
        #[arg(long, default_value_t=30,value_parser=clap::value_parser!(u32).range(1..=120))]
        timeout: u32,
    },
    /// List up to 100 recent runs
    List {
        #[arg(long)]
        agent: Option<String>,
    },
    /// Inspect a run and its events
    Get { id: String },
    /// Reply to an approval or input interaction using its provider-specific JSON response.
    Reply {
        id: String,
        #[arg(long)]
        attempt_id: String,
        #[arg(long)]
        interaction_id: String,
        #[arg(long)]
        command_id: String,
        #[arg(long)]
        response: String,
    },
    /// Request cancellation of the current attempt
    Stop {
        id: String,
        #[arg(long)]
        command_id: String,
    },
    /// Send guidance to the current attempt
    Instruct {
        id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        command_id: String,
        #[arg(long)]
        interrupt: bool,
    },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum SpecOps {
    /// Send a user message to an existing Spec planning session
    Chat {
        id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        request_id: String,
        #[arg(long)]
        session: Option<String>,
    },
    /// Read Spec planning sessions
    #[command(subcommand)]
    Session(SpecSessionOps),
    /// Confirm the reviewed requirements or design revision
    Approve {
        id: String,
        #[arg(long)]
        revision: String,
    },
    /// Confirm the reviewed tasks revision and start execution
    Build {
        id: String,
        #[arg(long)]
        revision: String,
    },
    /// Pause automatic pickup for this Spec
    Pause { id: String },
    /// Resume eligible tasks in this Spec
    Resume { id: String },
    /// Submit the active plan for acceptance after coding passes
    Verify { id: String },
    /// Close the Spec after all acceptance checks pass
    Complete { id: String },
    /// Return an unbuilt Spec to requirements review
    Reopen { id: String },
    /// Submit a task from the approved plan
    #[command(subcommand)]
    Task(PlanTaskOps),
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum SpecSessionOps {
    List {
        id: String,
    },
    Get {
        id: String,
        session: String,
        #[arg(long, default_value = "")]
        before: String,
    },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum PlanTaskOps {
    /// Queue a plan item by its checklist ID
    Submit {
        id: String,
        #[arg(long)]
        item: String,
    },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum DelegationOps {
    /// Queue a role-scoped Todo and return its outcome to the coordinator
    Create {
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: String,
        #[arg(long, value_enum, default_value = "coding")]
        role: Role,
        #[arg(long)]
        request_id: String,
    },
    List {
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long, default_value_t=20, value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
        #[arg(long)]
        cursor: Option<String>,
    },
    Get {
        id: String,
    },
    Cancel {
        id: String,
    },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum TodoOps {
    /// Continue a stopped Todo conversation
    Chat {
        id: String,
        #[arg(long)]
        run: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        request_id: String,
    },
    /// Wait for a Todo attempt to finish or need user input
    Wait {
        id: String,
        #[arg(long, default_value_t=30,value_parser=clap::value_parser!(u32).range(1..=120))]
        timeout: u32,
    },
    /// Recover a failed progress document update
    #[command(subcommand)]
    Sync(SyncOps),
    /// Delete a stopped Todo subject to plan rules
    Delete { id: String },
    /// Read the task handoff index
    Artifacts { id: String },
    /// Send a live instruction to the active attempt
    Instruct {
        id: String,
        #[arg(long)]
        text: String,
        #[arg(long)]
        command_id: String,
        #[arg(long)]
        interrupt: bool,
    },
    /// Report Coding results from the bound task
    #[command(subcommand)]
    Result(Submission),
    /// Report acceptance results from the bound Review task
    #[command(subcommand)]
    Review(Submission),
    /// Inspect aggregated token usage and cost for a task
    Usage { id: String },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum SyncOps {
    Retry { message: String },
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum Submission {
    /// Submit evidence and handoff for the current attempt
    Submit(Report),
}
#[derive(Debug, Serialize, Deserialize, Args)]
pub struct Report {
    #[arg(long)]
    pub outcome: String,
    #[arg(long)]
    pub summary: String,
    #[arg(long)]
    pub evidence: String,
    #[arg(long)]
    pub responsible_task: Option<String>,
    /// Path to a Markdown handoff, read locally by the CLI
    #[arg(long, default_value = "", conflicts_with = "handoff_text")]
    pub handoff: String,
    /// Inline Markdown handoff (alternative to --handoff file or stdin)
    #[arg(long, required_unless_present = "handoff")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_text: Option<String>,
}
#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum Diagnostic {
    /// List actionable obstacles to progress within the current scope
    Blockers {
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Show the local trust model and native permissions
    Permissions,
    /// Check configuration, executable and skills
    Agent { name: String },
    /// Check the OpenViking connection
    Memory,
    /// Explain active and pending tasks in scope
    Todo {
        #[arg(long)]
        requirement: Option<String>,
    },
}

impl Operation {
    pub(crate) fn permission(&self, ctx: &AgentContext) -> Option<&'static str> {
        use Operation::*;
        Some(match self {
            Checkpoint(CheckpointOps::Save(_)) => "checkpoint.save",
            Checkpoint(CheckpointOps::Get { .. } | CheckpointOps::List { .. }) => "checkpoint.read",
            Agent(AgentOps::Probe { .. }) => "agent.probe",
            Agent(
                AgentOps::Capabilities { .. } | AgentOps::Models { .. } | AgentOps::Quota { .. },
            ) => "agent.capabilities",
            Agent(AgentOps::Permission(_)) => "agent.permission.get",
            Doctor(Some(Diagnostic::Permissions)) => "doctor.permissions",
            Doctor(Some(Diagnostic::Blockers { .. })) => "doctor.blockers",
            Delegation(DelegationOps::Create { .. }) => "delegation.create",
            Delegation(DelegationOps::List { .. } | DelegationOps::Get { .. }) => "delegation.read",
            Delegation(DelegationOps::Cancel { .. }) => "delegation.cancel",
            CoordinationRetry { .. } => "coordination.retry",
            Spec(SpecOps::Session(_)) => "spec.session.read",
            Chat(ChatOps::Mentions { .. }) => "chat.mentions",
            Todo(TodoOps::Wait { .. }) => "todo.wait",
            Todo(TodoOps::Sync(_)) => "todo.sync.retry",
            Agent(AgentOps::Update { .. }) => "agent.update",
            Agent(AgentOps::Skill(SkillOps::List { .. })) => "agent.skill.list",
            Agent(AgentOps::Skill(SkillOps::Enable { .. })) => "agent.skill.enable",
            Agent(AgentOps::Skill(SkillOps::Disable { .. })) => "agent.skill.disable",
            Agent(AgentOps::Model(ModelOps::List { .. })) => "agent.model.list",
            Agent(AgentOps::Model(ModelOps::Set { .. })) => "agent.model.set",
            Memory(MemoryOps::Status) => "memory.status",
            Memory(op) => {
                let (name, permission) = match op {
                    MemoryOps::List { agent } => (agent, "memory.list"),
                    MemoryOps::Read { agent, .. } => (agent, "memory.read"),
                    MemoryOps::Save { agent, .. } => (agent, "memory.save"),
                    MemoryOps::Update { agent, .. } => (agent, "memory.update"),
                    MemoryOps::Sync { agent } => (agent, "memory.sync"),
                    _ => return None,
                };
                if name != &ctx.agent_id {
                    return None;
                }
                permission
            }
            Spec(SpecOps::Pause { .. }) => "spec.pause",
            Spec(SpecOps::Resume { .. }) => "spec.resume",
            Spec(SpecOps::Verify { .. }) => "spec.verify",
            Spec(SpecOps::Task(_)) => "spec.task.submit",
            UpdateDocument { .. } => "spec.document.update",
            Todo(TodoOps::Result(_)) => "todo.result.submit",
            Todo(TodoOps::Review(_)) => "todo.review.submit",
            Todo(TodoOps::Artifacts { .. } | TodoOps::Usage { .. }) => "todo.artifacts",
            Todo(TodoOps::Instruct { .. }) => "todo.instruct",
            Chat(ChatOps::History { .. } | ChatOps::Message { .. }) => "chat.history",
            Chat(ChatOps::Members { .. }) => "chat.members",
            Chat(ChatOps::Send {
                agent: None,
                session: None,
                ..
            }) => "chat.send",
            Chat(ChatOps::Mention { .. }) => "chat.mention",
            Doctor(Some(Diagnostic::Todo { .. })) => "doctor.todo",
            Doctor(Some(Diagnostic::Agent { .. })) => "doctor.agent",
            Doctor(Some(Diagnostic::Memory)) => "doctor.memory",
            Doctor(None) => "doctor",
            _ => return None,
        })
    }
}

pub(crate) async fn execute(
    workflow: &Workflow,
    ctx: Option<&AgentContext>,
    op: Operation,
    view: &crate::output::View,
) -> Result<Value> {
    use Operation::*;
    let local = &workflow.local;
    match op {
        Audit(op) => crate::audit::read(local, op).await,
        Agent(AgentOps::Permission(PermissionOps::Get { name })) => {
            permission_view(local, &name).await
        }
        Doctor(Some(Diagnostic::Permissions)) => {
            let mut agents = Vec::new();
            for config in local.agents.list()? {
                agents.push(permission_view(local, &config.name).await?);
            }
            Ok(
                json!({"agents":agents,"transport":"loopback_http","agent_authorization":"run_token","process_isolation":"provider","main_agent":local.main_agent()}),
            )
        }
        Agent(op) => agent_operation(local, op, view.brief).await,
        Memory(MemoryOps::List { agent }) if view.brief || view.counting() => {
            let entries = local
                .openviking_memory(&agent)
                .await?
                .context("memory disabled")?;
            Ok(
                json!({"entries":entries.into_iter().map(|e|json!({"path":e.path})).collect::<Vec<_>>()}),
            )
        }
        Memory(op) => memory_operation(local, op).await,
        Spec(op) => spec_operation(workflow, ctx, op).await,
        Todo(op) => todo_operation(workflow, ctx, op).await,
        Delegation(op) => workflow.delegation_command(ctx, op).await,
        CoordinationRetry { event } => workflow.retry_coordination(ctx, &event).await,
        Doctor(Some(Diagnostic::Blockers { requirement })) => {
            workflow.blockers(ctx, requirement.as_deref()).await
        }
        Run(RunOps::List { agent }) => {
            if view.counting() {
                let counts=sqlx::query_as(
                    "SELECT CASE ?1 WHEN 'state' THEN json_extract(snapshot,'$.state')
                       WHEN 'provider' THEN json_extract(snapshot,'$.provider') WHEN 'agent' THEN agent_id ELSE '' END, COUNT(*)
                     FROM local_runs WHERE (?2 IS NULL OR agent_id=?2) AND (?3 IS NULL OR json_extract(snapshot,'$.state')=?3) GROUP BY 1")
                    .bind(view.grouping()).bind(agent).bind(view.filter("state"))
                    .fetch_all(&local.store.pool).await?;
                return Ok(view.counts(counts));
            }
            let rows:Vec<(i64,String,String,String)>=sqlx::query_as(
                "SELECT rowid,agent_id,created_at,snapshot FROM local_runs
                 WHERE (?1 IS NULL OR agent_id=?1) AND (?2 IS NULL OR json_extract(snapshot,'$.state')=?2)
                 AND rowid<?3 ORDER BY rowid DESC LIMIT ?4")
                .bind(agent).bind(view.filter("state")).bind(view.before()?).bind(view.fetch_limit())
                .fetch_all(&local.store.pool).await?;
            let mut runs = Vec::new();
            for (position, name, created, snapshot) in rows {
                let mut run: Value = serde_json::from_str(&snapshot)?;
                run["_position"] = json!(position);
                run["agent_id"] = json!(name);
                run["created_at"] = json!(created);
                runs.push(run);
            }
            Ok(json!({"runs":runs}))
        }
        Run(RunOps::Get { id }) if view.brief => {
            let (snapshot, agent, created): (String, String, String) =
                sqlx::query_as("SELECT snapshot,agent_id,created_at FROM local_runs WHERE id=?")
                    .bind(id)
                    .fetch_optional(&local.store.pool)
                    .await?
                    .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "run not found"))?;
            let mut run: Value = serde_json::from_str(&snapshot)?;
            run["agent_id"] = json!(agent);
            run["created_at"] = json!(created);
            Ok(json!({"run":run}))
        }
        Run(op) => run_operation(local, op).await,
        Checkpoint(op) => crate::context::checkpoint::execute(workflow, ctx, op).await,
        Session(SessionOps::State { id }) => local.session_state(&id).await,
        Session(SessionOps::Usage { id }) => local.session_usage(&id).await,
        Session(SessionOps::Stop { id }) => {
            ensure!(
                ctx.is_none(),
                crate::agent_access::error(
                    "ACCESS_DENIED",
                    "only user may explicitly stop sessions"
                )
            );
            local.stop_session(&id).await
        }
        Session(SessionOps::Inbox(op)) => match op {
            SessionInboxOps::List { id } => local.inbox_list(&id).await,
            SessionInboxOps::Send {
                id,
                body,
                mode,
                idempotency_key,
                model,
                thought_level,
                mode_option,
                options,
                task_id,
                attempt_id,
                reply_to,
                sender_id,
            } => {
                let delivery_mode = crate::acp::inbox::DeliveryMode::parse(&mode)?;
                let cfg = config_selection(model, thought_level, mode_option, options)?;
                let input = crate::acp::inbox::EnqueueInput {
                    delivery_mode,
                    body,
                    idempotency_key,
                    config_snapshot: (!cfg.is_empty()).then_some(cfg),
                    sender_kind: if ctx.is_some() {
                        crate::acp::inbox::SenderKind::Agent
                    } else {
                        crate::acp::inbox::SenderKind::User
                    },
                    sender_id: sender_id.unwrap_or_default(),
                    task_id,
                    attempt_id,
                    reply_to_message_id: reply_to,
                    planning: None,
                    spec_binding: None,
                    agent_fingerprint: None,
                };
                workflow.send_session_inbox(&id, ctx, input).await
            }
            SessionInboxOps::Edit {
                id,
                message_id,
                body,
                revision,
            } => {
                local
                    .inbox_edit(&id, &message_id, revision, &body, None)
                    .await
            }
            SessionInboxOps::Withdraw {
                id,
                message_id,
                revision,
            } => local.inbox_withdraw(&id, &message_id, revision).await,
            SessionInboxOps::Read { id, message_id } => {
                local.inbox_mark_read(&id, &message_id).await
            }
            SessionInboxOps::Resolve {
                id,
                message_id,
                action,
            } => local.inbox_resolve(&id, &message_id, &action).await,
            SessionInboxOps::Resume { id } => local.inbox_resume(&id).await,
        },
        Session(SessionOps::Config(op)) => match op {
            SessionConfigOps::Get { id } => local.session_config(&id).await,
            SessionConfigOps::Set {
                id,
                model,
                thought_level,
                mode,
                options,
                revision,
            } => {
                local
                    .update_session_config(
                        &id,
                        config_selection(model, thought_level, mode, options)?,
                        false,
                        revision,
                    )
                    .await
            }
            SessionConfigOps::Reset { id, revision } => {
                local
                    .update_session_config(&id, Default::default(), true, revision)
                    .await
            }
        },
        Chat(op) => chat_operation(workflow, ctx, op, view).await,
        Apply {
            id,
            token,
            stop_running,
        } => {
            workflow
                .apply_plan_changes(&id, &token, stop_running)
                .await?;
            Ok(json!({"spec_id":id,"applied":true}))
        }
        UpdateDocument {
            id,
            name,
            content,
            revision,
        } => {
            visible_spec(workflow, ctx, &id).await?;
            let previous = workflow.file(&id, &name).await?;
            ensure!(
                workflow.document_digest(&name, &previous)? == revision,
                "document changed; reload"
            );
            workflow
                .save_file(&id, &name, &content, Some(&previous))
                .await?;
            Ok(
                json!({"spec_id":id,"name":name,"revision":workflow.document_digest(&name,&content)?}),
            )
        }
        Doctor(Some(Diagnostic::Todo { requirement })) => {
            crate::agent_access::workflow_command(
                workflow,
                ctx,
                crate::Request::TaskStatus {
                    requirement_id: requirement,
                },
                view,
            )
            .await
        }
        Doctor(Some(Diagnostic::Memory)) => health(local).await,
        Doctor(Some(Diagnostic::Agent { name })) => agent_health(local, &name),
        Doctor(None) => {
            let state = workflow.snapshot().await;
            let agents = local
                .agents
                .list()?
                .iter()
                .map(|a| agent_health(local, &a.name))
                .collect::<Result<Vec<_>>>()?;
            let projects = local.projects()?;
            let unavailable: Vec<_> = projects
                .iter()
                .filter(|p| p.directories.iter().any(|d| !d.is_dir()))
                .map(|p| &p.id)
                .collect();
            Ok(
                json!({"daemon":"running","agents":agents,"roles":state.settings,"projects_missing_directory":unavailable,"memory":health(local).await?}),
            )
        }
    }
}

use crate::local::LocalRuntime;

fn agent_health(local: &LocalRuntime, name: &str) -> Result<Value> {
    let config = local.agents.get(name)?;
    let status = skills::status(&config, &local.directory);
    let mut issues = Vec::new();
    if let Err(e) = config.validate() {
        issues.push(e.to_string());
    }
    if let Some(error) = status.error {
        issues.push(error);
    }
    let executable = config.command.clone();
    let found = if executable.is_absolute() {
        executable.is_file()
    } else {
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .any(|dir| dir.join(&executable).is_file())
    };
    if !found {
        issues.push("Executable missing from daemon PATH".into());
    }
    Ok(
        json!({"name":name,"enabled":config.enabled,"provider":config.provider,"issues":issues,"rein_spec":status.rein_spec_installed}),
    )
}

async fn health(local: &LocalRuntime) -> Result<Value> {
    Ok(match memory::health(&local.directory).await {
        Ok(()) => json!({"healthy":true}),
        Err(e) => json!({"healthy":false,"error":e.to_string()}),
    })
}

pub(crate) async fn permission_view(local: &LocalRuntime, name: &str) -> Result<Value> {
    let config = local.agents.get(name)?;
    let caps = local.agent_capabilities(name).await?;
    Ok(
        json!({"agent":name,"provider":config.provider,"configured_permissions":config.permissions,
        "effective_permissions":caps["permissions"],"execution_plan":caps["execution_plan"],"permission_choices":caps["permission_choices"],"diagnostic":caps["diagnostic"],"main_agent":local.main_agent().as_deref()==Some(name)}),
    )
}

async fn agent_operation(local: &LocalRuntime, op: AgentOps, _brief: bool) -> Result<Value> {
    match op {
        AgentOps::Probe { name } => local.probe_agent(&name).await,
        AgentOps::Capabilities { name } => local.agent_capabilities(&name).await,
        AgentOps::Models { name } => {
            let caps = local.agent_capabilities(&name).await?;
            Ok(
                json!({"agent":name,"options":caps["config_options"].as_array().into_iter().flatten().filter(|option| option["category"] == "model").collect::<Vec<_>>()}),
            )
        }
        AgentOps::Quota { name, refresh } => {
            if refresh {
                local.refresh_agent_quota(&name).await
            } else {
                local.agent_quota(&name).await
            }
        }
        AgentOps::Skill(SkillOps::Install { name, force }) => {
            let _guard = local.operations.lock().await;
            Ok(json!(skills::install(
                &local.agents.get(&name)?,
                &local.directory,
                force
            )?))
        }
        AgentOps::Skill(SkillOps::List { name }) => Ok(json!(skills::status(
            &local.agents.get(&name)?,
            &local.directory
        ))),
        AgentOps::Skill(_) => bail!(
            "Rein bundled skills are always available; external agent skills are configured externally"
        ),
        AgentOps::Model(ModelOps::List { name }) => {
            let configs = match name {
                Some(name) => vec![local.agents.get(&name)?],
                None => local.agents.list()?,
            };
            let mut rows = Vec::new();
            for config in configs {
                rows.push(json!({"name":config.name,"provider":config.provider,"model":config.model,"effort":config.reasoning_effort}));
            }
            Ok(json!({"agents":rows}))
        }
        op => {
            let (name, model, effort) = match op {
                AgentOps::Model(ModelOps::Set { name, model }) => (name, Some(model), None),
                AgentOps::Update {
                    name,
                    model,
                    effort,
                } => (name, model, effort),
                _ => unreachable!(),
            };
            ensure!(
                model.is_some() || effort.is_some(),
                "provide --model or --effort"
            );
            let config = local
                .edit_agent(&name, |config| {
                    if let Some(value) = model {
                        ensure!(
                            !value.starts_with('-')
                                && !value.chars().any(char::is_whitespace)
                                && !value.is_empty()
                                && value.len() <= 256,
                            "invalid model"
                        );
                        config.model = (value != "default").then_some(value);
                    }
                    if let Some(value) = effort {
                        config.reasoning_effort = (value != "default").then_some(value);
                    }
                    Ok(())
                })
                .await?;
            Ok(json!({"name":name,"model":config.model,"effort":config.reasoning_effort}))
        }
    }
}

async fn memory_operation(local: &LocalRuntime, op: MemoryOps) -> Result<Value> {
    use MemoryOps::*;
    match op {
        Status => health(local).await,
        List { agent } => Ok(
            json!({"entries":local.openviking_memory(&agent).await?.context("memory disabled")?}),
        ),
        Read { agent, path } => {
            let target = memory::MemoryTarget::relative(path);
            let view = local.read_agent_memory(&agent, &target).await?;
            if view.editable {
                Ok(json!(local.read_agent_memory_file(&agent, &target).await?))
            } else {
                Ok(json!(view))
            }
        }
        Sync { agent } => Ok(json!({"memory":local.sync_agent_memory(&agent).await?.memory})),
        Delete { agent, path } => Ok(json!(
            local
                .delete_agent_memory(&agent, &memory::MemoryTarget::relative(path))
                .await?
        )),
        Save {
            agent,
            path,
            content,
        } => Ok(json!(
            local.save_markdown(&agent, path, content, None).await?
        )),
        Update {
            agent,
            path,
            content,
            revision,
        } => Ok(json!(
            local
                .save_markdown(&agent, path, content, Some(revision))
                .await?
        )),
    }
}

async fn spec_operation(
    workflow: &Workflow,
    ctx: Option<&AgentContext>,
    op: SpecOps,
) -> Result<Value> {
    use SpecOps::*;
    let (id, action) = match op {
        Approve { id, revision } => return workflow.confirm_document(&id, &revision, false).await,
        Build { id, revision } => return workflow.confirm_document(&id, &revision, true).await,
        Chat {
            id,
            text,
            request_id,
            session,
        } => {
            return Ok(
                json!({"run":workflow.chat_with_options(&id,text,request_id,Default::default(),session.as_deref()).await?}),
            );
        }
        Session(op) => {
            let (id, session, before, list) = match op {
                SpecSessionOps::List { id } => (id, String::new(), String::new(), true),
                SpecSessionOps::Get {
                    id,
                    session,
                    before,
                } => (id, session, before, false),
            };
            visible_spec(workflow, ctx, &id).await?;
            let history = workflow.spec_history(&id, &session, &before).await?;
            return if list {
                Ok(json!({"sessions":history["sessions"]}))
            } else {
                Ok(history)
            };
        }
        Task(PlanTaskOps::Submit { id, item }) => {
            visible_spec(workflow, ctx, &id).await?;
            return Ok(json!({"task":workflow.submit_spec_task(&id,&item).await?}));
        }
        Pause { id } => (id, "pause"),
        Resume { id } => (id, "resume"),
        Verify { id } => (id, "submit_verification"),
        Complete { id } => (id, "complete"),
        Reopen { id } => (id, "reopen"),
    };
    visible_spec(workflow, ctx, &id).await?;
    if action == "reopen" {
        workflow.reopen_planning(&id).await?;
    } else {
        workflow.spec_action(&id, action).await?;
    }
    Ok(json!({"spec":visible_spec(workflow,ctx,&id).await?}))
}

async fn todo_operation(
    workflow: &Workflow,
    ctx: Option<&AgentContext>,
    op: TodoOps,
) -> Result<Value> {
    use TodoOps::*;
    match op {
        Chat {
            id,
            run,
            text,
            request_id,
        } => Ok(json!({"run":workflow.task_chat(&id,&run,text,request_id).await?})),
        Sync(SyncOps::Retry { message }) => {
            let task_id = workflow
                .read(|state| {
                    state
                        .messages
                        .iter()
                        .find(|m| m.id == message)
                        .map(|m| m.task_id.clone())
                })
                .await
                .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "task message not found"))?;
            visible_task(workflow, ctx, &task_id).await?;
            workflow.retry_task_update(&message).await?;
            Ok(json!({"retried":message}))
        }
        Wait { id, timeout } => {
            let deadline = wait_deadline(timeout)?;
            let mut local_rx = workflow.local.subscribe();
            let mut workflow_rx = workflow.subscribe();
            loop {
                let task = visible_task(workflow, ctx, &id).await?;
                let state = task.execution_state.as_deref().unwrap_or_default();
                let ready = task.status == crate::local::TaskStatus::Done
                    || task.error.is_some()
                    || task.paused
                    || wait_state(state);
                if ready || tokio::time::Instant::now() >= deadline {
                    return Ok(json!({"task":task,"timed_out":!ready}));
                }
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => {}
                    Ok(()) = local_rx.changed() => {}
                    Ok(()) = workflow_rx.changed() => {}
                }
            }
        }
        Delete { id } => {
            workflow.delete_task(&id).await?;
            Ok(json!({"deleted":id}))
        }
        Artifacts { id } => {
            let task = visible_task(workflow, ctx, &id).await?;
            Ok(json!({"handoffs":task.handoffs,"result":task.result}))
        }
        Usage { id } => {
            let _ = visible_task(workflow, ctx, &id).await?;
            workflow.local.task_usage(&id).await
        }
        Instruct {
            id,
            text,
            command_id,
            interrupt,
        } => {
            let task = visible_task(workflow, ctx, &id).await?;
            let run = task.run_id.context("task is not running")?;
            run_operation(
                &workflow.local,
                RunOps::Instruct {
                    id: run,
                    text,
                    command_id,
                    interrupt,
                },
            )
            .await
        }
        Result(Submission::Submit(report)) => {
            let ctx = ctx.context("requires an active task turn")?;
            ensure!(
                ctx.role == RunRole::Coding,
                "coding result submission requires a coding role"
            );
            let id = ctx.task_id.as_deref().context("no bound task")?;
            let result = TaskResult {
                summary: report.summary,
                evidence: report.evidence,
                outcome: report.outcome,
                responsible_task_id: report.responsible_task,
            };
            workflow
                .submit_report(
                    id,
                    Role::Coding,
                    &ctx.agent_id,
                    &ctx.run_id,
                    &report.handoff,
                    result,
                )
                .await?;
            Ok(json!({"submitted":true,"task_id":id,"run_id":ctx.run_id}))
        }
        Review(Submission::Submit(report)) => {
            let ctx = ctx.context("requires an active task turn")?;
            ensure!(
                ctx.role == RunRole::Review,
                "review submission requires a review role"
            );
            let id = ctx.task_id.as_deref().context("no bound task")?;
            let result = TaskResult {
                summary: report.summary,
                evidence: report.evidence,
                outcome: report.outcome,
                responsible_task_id: report.responsible_task,
            };
            workflow
                .submit_report(
                    id,
                    Role::Review,
                    &ctx.agent_id,
                    &ctx.run_id,
                    &report.handoff,
                    result,
                )
                .await?;
            Ok(json!({"submitted":true,"task_id":id,"run_id":ctx.run_id}))
        }
    }
}

fn wait_deadline(timeout: u32) -> Result<tokio::time::Instant> {
    ensure!(
        (1..=120).contains(&timeout),
        "timeout must be between 1 and 120 seconds"
    );
    Ok(tokio::time::Instant::now() + std::time::Duration::from_secs(timeout.into()))
}
fn wait_state(state: &str) -> bool {
    matches!(
        state,
        "completed" | "failed" | "cancelled" | "waiting_input" | "waiting_approval"
    )
}

async fn run_operation(local: &LocalRuntime, op: RunOps) -> Result<Value> {
    use crate::execution::events::{self as pb, control_command::Payload};
    let (id, key, payload) = match op {
        RunOps::Start {
            agent,
            prompt,
            session,
            model,
            thought_level,
            mode,
            options,
            request_id,
        } => {
            let run = local
                .start_with_context(
                    agent,
                    session,
                    prompt.clone(),
                    request_id.unwrap_or_else(|| Uuid::new_v4().to_string()),
                    crate::local::RunContext {
                        config: config_selection(model, thought_level, mode, options)?,
                        user_chat: true,
                        memory_prompt: Some(prompt),
                        ..Default::default()
                    },
                )
                .await?;
            return Ok(json!({"run":run}));
        }
        RunOps::Wait { id, timeout } => {
            let deadline = wait_deadline(timeout)?;
            let mut local_rx = local.subscribe();
            loop {
                let snapshot: String =
                    sqlx::query_scalar("SELECT snapshot FROM local_runs WHERE id=?")
                        .bind(&id)
                        .fetch_optional(&local.store.pool)
                        .await?
                        .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "run not found"))?;
                let run: Value = serde_json::from_str(&snapshot)?;
                let ready = wait_state(run["state"].as_str().unwrap_or_default());
                if ready || tokio::time::Instant::now() >= deadline {
                    return Ok(json!({"run":run,"timed_out":!ready}));
                }
                tokio::select! {
                    _ = tokio::time::sleep_until(deadline) => {}
                    Ok(()) = local_rx.changed() => {}
                }
            }
        }
        RunOps::List { .. } => unreachable!("list handled by query path"),
        RunOps::Get { id } => return Ok(json!(local.get(&id, 0).await?)),
        RunOps::Reply {
            id,
            attempt_id,
            interaction_id,
            command_id,
            response,
        } => {
            let response: Value = serde_json::from_str(&response).map_err(|error| {
                crate::agent_access::error(
                    "INVALID_ARGUMENT",
                    &format!("invalid interaction JSON: {error}"),
                )
            })?;
            return local
                .command(
                    &id,
                    attempt_id,
                    command_id,
                    Payload::InteractionReply(pb::InteractionReplyCommand {
                        interaction_id,
                        response_json: serde_json::to_vec(&response)?,
                    }),
                )
                .await;
        }
        RunOps::Stop { id, command_id } => (
            id,
            command_id,
            Payload::Cancel(pb::CancelCommand {
                reason: "CLI".into(),
            }),
        ),
        RunOps::Instruct {
            id,
            text,
            command_id,
            interrupt,
        } => (
            id,
            command_id,
            Payload::Instruction(pb::InstructionCommand {
                instruction: text,
                interrupt,
            }),
        ),
    };
    let run = local.get(&id, 0).await?.run;
    local.command(&id, run.attempt_id, key, payload).await
}

async fn chat_operation(
    workflow: &Workflow,
    ctx: Option<&AgentContext>,
    op: ChatOps,
    view: &crate::output::View,
) -> Result<Value> {
    let local = &workflow.local;
    let (explicit, recipients, text, request_id) = match op {
        ChatOps::Forks { session } => {
            return Ok(json!({"forks":local.chat_forks(&session).await?}));
        }
        ChatOps::Mentions { requirement } => {
            let id = requirement_id(ctx, requirement.as_deref())?;
            return crate::web::mention_view(local, workflow, id, ctx.map(|c| c.agent_id.as_str()))
                .await;
        }
        ChatOps::List { agent } => {
            return local.session_list(&agent, view).await;
        }
        ChatOps::Get {
            session,
            agent,
            before,
        } => return local.history(&agent, &session, &before).await,
        ChatOps::Members { requirement } => {
            let id = requirement_id(ctx, requirement.as_deref())?;
            workflow.requirement(id)?;
            let settings = workflow.snapshot().await.settings;
            let members = local
                .agents
                .list()?
                .into_iter()
                .map(|agent| {
                    let mut roles = Vec::new();
                    if settings.main_agent.as_ref() == Some(&agent.name) {
                        roles.push("coordinator");
                    }
                    if settings.coding_agents.contains(&agent.name) {
                        roles.push("coding");
                    }
                    if settings.review_agents.contains(&agent.name) {
                        roles.push("review");
                    }
                    json!({"id":agent.name,"roles":roles,"enabled":agent.enabled})
                })
                .collect::<Vec<_>>();
            return Ok(
                json!({"requirement_id":id,"self":ctx.map(|a|&a.agent_id),"members":members}),
            );
        }
        ChatOps::Message { id, requirement } => {
            let scope = requirement_id(ctx, requirement.as_deref())?;
            workflow.requirement(scope)?;
            let text: String = sqlx::query_scalar("SELECT json_object('id',id,'sequence',sequence,'kind',kind,'agent_id',agent_id,'content',content,'reply_to',COALESCE(reply_to_message_id,(SELECT message_id FROM group_dispatches WHERE request_id=group_messages.id))) FROM group_messages WHERE requirement_id=? AND id=?").bind(scope).bind(id).fetch_optional(&local.store.pool).await?.context("message not found")?;
            return Ok(json!({"message":serde_json::from_str::<Value>(&text)?}));
        }
        ChatOps::History {
            requirement,
            before,
            after,
            before_id,
            discussion,
            unseen,
            task,
        } => {
            let id = requirement_id(ctx, requirement.as_deref())?;
            workflow.requirement(id)?;
            let forward = after.is_some() || unseen;
            let mut upper = i64::MAX;
            if !unseen
                && discussion.is_none()
                && let Some(source) = ctx.and_then(|agent| agent.source_message_id.as_ref())
            {
                upper = sqlx::query_scalar::<_, i64>(
                    "SELECT sequence FROM group_messages WHERE requirement_id=? AND id=?",
                )
                .bind(id)
                .bind(source)
                .fetch_optional(&local.store.pool)
                .await?
                .unwrap_or(i64::MAX);
            }
            let mut session = None;
            let mut progress = 0;
            if unseen {
                ensure!(
                    !view.counting() && !view.brief,
                    "--unseen requires full messages"
                );
                let agent = ctx.context("--unseen requires an Agent session")?;
                let (sid, read, bound): (String,i64,i64) = sqlx::query_as(
                    "SELECT s.id,s.group_read_sequence,COALESCE((SELECT sequence FROM group_messages WHERE requirement_id=? AND id=?), (SELECT COALESCE(MAX(sequence),0)+1 FROM group_messages WHERE requirement_id=?))
                     FROM local_runs r JOIN local_sessions s ON s.id=r.session_id WHERE r.id=?")
                    .bind(id).bind(&agent.source_message_id).bind(id).bind(&agent.run_id).fetch_one(&local.store.pool).await?;
                upper = bound;
                progress = read;
                session = Some(sid);
            }
            let anchor = if let Some(anchor) = after.or(before_id) {
                Some(
                    sqlx::query_scalar::<_, i64>(
                        "SELECT sequence FROM group_messages WHERE requirement_id=? AND id=?",
                    )
                    .bind(id)
                    .bind(anchor)
                    .fetch_optional(&local.store.pool)
                    .await?
                    .context("message not found")?,
                )
            } else {
                before
            };
            let position = if forward {
                view.after_position()?
                    .max(anchor.unwrap_or_default())
                    .max(progress)
            } else {
                view.before()?.min(anchor.unwrap_or(i64::MAX))
            };
            let boundary = if forward {
                "sequence>?3"
            } else {
                "sequence<?3"
            };
            // A coordinator can verify a message it just posted without reading later turns.
            let own_posts = if unseen { None } else { ctx.map(|agent| &agent.agent_id) };
            let filter = format!("WHERE requirement_id=?2 AND {boundary}
                AND (?5 IS NULL OR id=?5 OR id IN (SELECT dispatch_id FROM group_discussion_turns WHERE discussion_id=?5) OR id IN (SELECT message_id FROM group_discussion_inputs WHERE discussion_id=?5 AND applied=1))
                AND (?6 IS NULL OR id IN (SELECT id FROM workflow_messages WHERE task_id=?6) OR id IN (SELECT message_id FROM group_dispatches WHERE target_task_id=?6) OR id IN (SELECT request_id FROM group_dispatches WHERE target_task_id=?6) OR EXISTS(SELECT 1 FROM json_each(parts) WHERE value->>'$.kind'='task' AND value->>'$.id'=?6))
                AND (sequence<?7 OR (kind='assistant' AND agent_id=?9 AND run_id IS NULL))
                AND (?8 IS NULL OR NOT EXISTS(SELECT 1 FROM group_dispatches d JOIN local_runs r ON r.request_id=d.request_id WHERE r.session_id=?8 AND (d.message_id=group_messages.id OR d.request_id=group_messages.id)))");
            if view.counting() {
                let sql = format!(
                    "SELECT CASE ?1 WHEN 'agent' THEN COALESCE(agent_id,'(none)') WHEN 'kind' THEN kind ELSE '' END, COUNT(*) FROM group_messages {filter} GROUP BY 1"
                );
                let counts = sqlx::query_as(&sql)
                    .bind(view.grouping())
                    .bind(id)
                    .bind(position)
                    .bind(0)
                    .bind(&discussion)
                    .bind(&task)
                    .bind(upper)
                    .bind(&session)
                    .bind(own_posts)
                    .fetch_all(&local.store.pool)
                    .await?;
                return Ok(view.counts(counts));
            }
            let detailed = !view.brief;
            let initial_unseen_tail =
                unseen && progress == 0 && anchor.is_none() && view.after_position()? == 0;
            let order = if forward && !initial_unseen_tail {
                "ASC"
            } else {
                "DESC"
            };
            let query_limit = if initial_unseen_tail {
                view.limit() as i64
            } else {
                view.fetch_limit()
            };
            let sql = format!("SELECT sequence,id,kind,agent_id,created_at,run_id,
                 CASE WHEN ?1 THEN content ELSE substr(content,1,121) END AS text,
                 CASE WHEN ?1 THEN parts END AS parts,
                 COALESCE(reply_to_message_id,(SELECT message_id FROM group_dispatches WHERE request_id=group_messages.id)) AS reply_to
                 FROM group_messages {filter} ORDER BY sequence {order} LIMIT ?4");
            let rows = sqlx::query(&sql)
                .bind(detailed)
                .bind(id)
                .bind(position)
                .bind(query_limit)
                .bind(&discussion)
                .bind(&task)
                .bind(upper)
                .bind(&session)
                .bind(own_posts)
                .fetch_all(&local.store.pool)
                .await?;
            let mut messages = Vec::new();
            for row in rows {
                use sqlx::Row;
                let run_id: Option<String> = row.get("run_id");
                let seq: i64 = row.get("sequence");
                let mut item = json!({"_position":seq,"sequence":seq,"id":row.get::<String,_>("id"),
                    "kind":row.get::<String,_>("kind"),"agent_id":row.get::<Option<String>,_>("agent_id"),
                    "content":row.get::<String,_>("text"),"created_at":row.get::<i64,_>("created_at"),
                    "run_id":run_id,"reply_to":row.get::<Option<String>,_>("reply_to")});
                if detailed {
                    if let Some(parts) = row.get::<Option<String>, _>("parts") {
                        let mut parts: Vec<Value> = serde_json::from_str(&parts)?;
                        if ctx.is_some() {
                            parts.retain(|part| part["type"] != "text");
                        }
                        item["parts"] = json!(parts);
                    }
                    if ctx.is_none()
                        && let Some(run) = run_id
                        && let Ok(mut record) = local.get(&run, 0).await
                    {
                        record.prompt.clear();
                        item["record"] = json!(record);
                    }
                }
                messages.push(item);
            }
            if initial_unseen_tail {
                messages.reverse();
            }
            if let Some(session) = session {
                let through = if messages.len() > view.limit() {
                    messages[view.limit() - 1]["sequence"].as_i64().unwrap()
                } else {
                    upper - 1
                };
                sqlx::query("UPDATE local_sessions SET group_read_sequence=MAX(group_read_sequence,?) WHERE id=?").bind(through).bind(session).execute(&local.store.pool).await?;
            }
            return Ok(json!({"requirement_id":id,"messages":messages}));
        }
        ChatOps::Fork {
            run,
            text,
            request_id,
        } => {
            let (fork, run) = local.submit_chat_fork(&run, text, request_id, None).await?;
            return Ok(json!({"fork":fork,"run":run}));
        }
        ChatOps::Send {
            agent: Some(agent),
            session,
            text,
            request_id,
            ..
        } => return Ok(json!({"run":local.start(agent,session,text,request_id).await?})),
        ChatOps::Send {
            requirement,
            text,
            request_id,
            ..
        } => (requirement, vec![], text, request_id),
        ChatOps::Mention {
            requirement,
            agent,
            text,
            request_id,
        } => (requirement, agent, text, request_id),
    };
    let id = requirement_id(ctx, explicit.as_deref())?;
    let sender = ctx.map(|c| c.agent_id.as_str());
    let key = if let Some(ctx) = ctx {
        ensure!(
            !recipients.contains(&ctx.agent_id),
            "cannot mention yourself"
        );
        let source = ctx.source_message_id.as_deref().unwrap_or(&ctx.run_id);
        use sha2::{Digest, Sha256};
        let hash = Sha256::digest(serde_json::to_vec(&(
            id,
            source,
            &ctx.agent_id,
            &request_id,
        ))?);
        Uuid::from_slice(&hash[..16])?.to_string()
    } else {
        Uuid::parse_str(&request_id)?.to_string()
    };
    workflow
        .send_group_message(id, sender, recipients, text, key)
        .await
}
