use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use rein::platform::*;
use rein::{Request, Response, agents::AgentConfig, daemon_pid, runtime_dir, send_request};
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::{fs::OpenOptionsExt, process::CommandExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(version, about = "Local agents and Console, powered by reind")]
struct Cli {
    #[arg(long, global = true)]
    json: bool,
    /// Return compact records (default for lists and mutation receipts)
    #[arg(long, global = true, conflicts_with = "full")]
    brief: bool,
    /// Include all permitted details (default for get)
    #[arg(long, global = true)]
    full: bool,
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
    /// Initialize the local runtime and start the daemon
    Init,
    /// Delegate work and receive coordinated follow-up
    #[command(subcommand)]
    Delegation(DelegationOps),
    /// Recover a failed coordination event
    Coordination {
        #[command(subcommand)]
        command: CoordinationCommand,
    },
    /// Inspect Agent platform activity
    #[command(subcommand)]
    Audit(AuditOps),
    /// Inspect the local platform or diagnose a subsystem
    Doctor {
        #[command(subcommand)]
        target: Option<Diagnostic>,
    },
    /// Inspect conversations, post messages or fork a conversation
    #[command(subcommand)]
    Chat(ChatOps),
    /// Inspect and control individual runs
    #[command(subcommand)]
    Run(RunOps),
    #[command(subcommand)]
    Session(SessionOps),
    /// Manage named local agents
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// Manage the local daemon and its Console
    Daemon {
        #[command(subcommand)]
        command: DaemonCommand,
    },
    /// Manage an Agent's OpenViking memory
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
    },
    /// Show the active Rein execution and its permitted actions
    Context {
        #[command(subcommand)]
        command: Option<ContextCommand>,
    },
    /// Manage Rein projects
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Manage requirements within projects
    Requirement {
        #[command(subcommand)]
        command: RequirementCommand,
    },
    /// Manage Spec documents, approvals, plans and execution
    Spec {
        #[command(subcommand)]
        command: SpecCommand,
    },
    /// Manage Todo tasks within a requirement
    Todo {
        #[command(subcommand)]
        command: TodoCommand,
    },
}
#[derive(Subcommand)]
enum CoordinationCommand {
    /// Retry a failed continuation with the original scope.
    Retry { event: String },
}
#[derive(Subcommand)]
enum ProjectCommand {
    /// Create a project. Working directories are optional (local users only); when omitted, Rein lazily creates a shared managed workspace at <REIND_HOME>/workspaces/projects/<project-id>/
    Create {
        /// Project name
        #[arg(long)]
        name: String,
        /// Optional project description
        #[arg(long, default_value = "")]
        description: String,
        /// Local working directory (repeatable, absolute path, local users only; first is preferred; omit to use the managed project workspace)
        #[arg(long)]
        directory: Vec<PathBuf>,
    },
    /// Update a project's name or description. Configure external working directories in Console; projects without external directories use <REIND_HOME>/workspaces/projects/<project-id>/
    Update {
        /// Project ID
        id: String,
        /// New project name
        #[arg(long)]
        name: Option<String>,
        /// New project description
        #[arg(long)]
        description: Option<String>,
    },
    /// List visible projects
    List,
    /// Show project details and visible requirements
    Get { id: String },
    /// Delete an idle project, its requirements/Specs, and its managed workspace (external working directories are never deleted)
    Delete {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Subcommand)]
enum RequirementCommand {
    /// Add a requirement to a project
    Create {
        #[arg(long)]
        project: String,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Change the requirement title or description
    Update {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    /// List visible requirements, optionally by project
    List {
        /// Filter by project ID
        #[arg(long)]
        project: Option<String>,
    },
    /// Show requirement details and its project
    Get { id: String },
    /// Delete an idle requirement and its Specs/tasks
    Delete {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
}
#[derive(Subcommand)]
enum SpecDocumentCommand {
    /// Save a draft from a local Markdown file using the revision returned by get
    Update {
        id: String,
        name: String,
        #[arg(long)]
        file: PathBuf,
        #[arg(long)]
        revision: String,
    },
    /// Read the current requirements.md, design.md or tasks.md
    Get { id: String, name: String },
}
#[derive(Subcommand)]
enum SpecPlanCommand {
    /// Apply a reviewed diff using the token returned by plan diff
    Apply {
        id: String,
        #[arg(long)]
        token: String,
        #[arg(long)]
        stop_running: bool,
    },
    /// Read the draft before build or the active plan after build
    Get { id: String },
    /// Preview pending changes against the committed plan
    Diff { id: String },
}
#[derive(Subcommand)]
enum SpecCommand {
    #[command(flatten)]
    Operations(SpecOps),
    /// Create a Spec without starting a conversation
    Create {
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: String,
        #[arg(long, value_enum, default_value = "feature")]
        kind: rein::workflow::SpecKind,
    },
    /// Start or retry the initial planning conversation
    Start { id: String },
    /// Read or update a versioned planning document
    #[command(subcommand)]
    Document(SpecDocumentCommand),
    /// Inspect the plan, preview changes or apply a reviewed diff
    #[command(subcommand)]
    Plan(SpecPlanCommand),
    /// List visible Specs, optionally by requirement
    List {
        /// Filter by requirement ID
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Show a Spec's phase, status and recorded plan
    Get { id: String },
    /// Delete an idle Spec and its associated tasks
    Delete { id: String },
}
#[derive(Subcommand)]
enum TodoCommand {
    #[command(flatten)]
    Operations(TodoOps),
    /// Summarize running and pending tasks across the visible scope
    Status {
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Edit a pending standalone task
    Update {
        id: String,
        #[arg(long)]
        description: String,
    },
    /// Select an ACP Agent and execution settings for a pending task
    Configure {
        id: String,
        #[arg(long, required_unless_present = "reset", conflicts_with = "reset")]
        agent: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        thought_level: Option<String>,
        #[arg(long)]
        mode: Option<String>,
        #[arg(long)]
        reset: bool,
    },
    /// Request manual pickup
    Start { id: String },
    /// Pause pickup and cancel active execution
    Stop { id: String },
    /// Request another attempt after failure or interruption
    Retry { id: String },
    /// Show current pickup blockers
    Explain { id: String },
    /// Read a handoff file listed by todo get
    Handoff { id: String, file: String },
    /// List tasks in the specified or current requirement
    List {
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Show a Todo task and its execution result
    Get { id: String },
    /// Add a standalone task to a requirement's Todo
    Create {
        #[arg(long)]
        requirement: Option<String>,
        #[arg(long)]
        title: String,
        #[arg(long, conflicts_with = "description_stdin")]
        description: Option<String>,
        #[arg(long)]
        description_stdin: bool,
        #[arg(long, value_enum, default_value = "coding")]
        role: rein::workflow::Role,
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        request_id: Option<String>,
    },
}
#[derive(Subcommand)]
enum AgentRoleCommand {
    /// Show role assignments and automatic Todo pickup
    Get,
    /// Replace the specified role pools or change automatic Todo pickup
    Set {
        #[arg(long, conflicts_with = "clear_coding_agents")]
        coding_agent: Vec<String>,
        #[arg(long, conflicts_with = "clear_main_agent")]
        main_agent: Option<String>,
        #[arg(long)]
        clear_main_agent: bool,
        #[arg(long, conflicts_with = "clear_review_agents")]
        review_agent: Vec<String>,
        #[arg(long)]
        clear_coding_agents: bool,
        #[arg(long)]
        clear_review_agents: bool,
        #[arg(long, action = clap::ArgAction::Set)]
        automatic: Option<bool>,
        /// Pause automatic repair after this many consecutive failed verification rounds (1-20)
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..=20))]
        max_repair_rounds: Option<u32>,
        #[arg(long)]
        max_discussion_members: Option<u32>,
    },
}
#[derive(Subcommand)]
enum ContextCommand {
    #[command(subcommand)]
    Checkpoint(CheckpointOps),
}

#[derive(Subcommand)]
enum MemoryCommand {
    #[command(flatten)]
    Operations(MemoryOps),
    /// Find relevant memory summaries
    Search {
        #[arg(long)]
        agent: String,
        #[arg(long)]
        query: String,
    },
}
#[derive(Subcommand)]
enum AgentCommand {
    #[command(flatten)]
    Operations(AgentOps),
    /// Manage Coding and Review role pools and automatic Todo pickup
    Role {
        #[command(subcommand)]
        command: AgentRoleCommand,
    },
    /// Save an agent configuration without bringing it online
    Add(AddAgent),
    /// Bring a saved agent online to accept tasks; processes start on demand
    Up { name: String },
    /// Take an idle agent offline, keeping configuration and history
    Down { name: String },
    /// Remove an idle agent configuration, keeping chat history
    Rm { name: String },
    /// List configured agents and their availability
    Ls,
    /// Show the current on-disk configuration
    Inspect { name: String },
}
#[derive(Args)]
struct AddAgent {
    name: String,
    #[arg(long, default_value = "")]
    provider: String,
    #[arg(long)]
    command: PathBuf,
    #[arg(long = "arg", allow_hyphen_values = true)]
    args: Vec<String>,
    #[arg(long, visible_alias = "workspace")]
    directory: Option<PathBuf>,
    #[arg(long)]
    model: Option<String>,
    #[arg(long)]
    thought_level: Option<String>,
    #[arg(long)]
    mode: Option<String>,
    /// Set an environment variable for the Agent process (repeatable)
    #[arg(long, value_name = "KEY=VALUE")]
    env: Vec<String>,
    #[arg(long = "env-passthrough")]
    env_passthrough: Vec<String>,
}
#[derive(Subcommand)]
enum DaemonCommand {
    Start,
    Status,
    Stop,
    Restart,
    /// Prune completed runs, events and audit logs older than the specified number of days
    Prune {
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..=3650))]
        days: u32,
    },
}
fn list_kind(path: &str) -> Option<rein::output::List> {
    use rein::output::List::*;
    Some(match path.trim() {
        "project list" => Projects,
        "requirement list" => Requirements,
        "spec list" => Specs,
        "todo list" => Tasks,
        "todo status" | "doctor todo" => Status,
        "agent ls" => Agents,
        "agent model list" => Models,
        "agent skill list" => Skills,
        "memory list" => Memories,
        "memory search" => Search,
        "chat list" => Sessions,
        "chat history" => Messages,
        "run list" => Runs,
        _ => return None,
    })
}

// List controls are local to the command. Output mode is inherited at every level.
fn with_list_options(cmd: clap::Command, parent: String) -> clap::Command {
    use clap::{Arg, ArgAction};
    use rein::output::List::Search;
    let path = format!("{parent} {}", cmd.get_name());
    let Some(kind) = list_kind(&path) else {
        return cmd.mut_subcommands(|sub| with_list_options(sub, path.clone()));
    };
    let mut cmd = cmd;
    if kind.paged() || kind == Search {
        let (maximum, help) = if kind == Search {
            (10, "Maximum hits (1–10, default 3)")
        } else {
            (100, "Page size (1–100, default 20)")
        };
        cmd = cmd.arg(
            Arg::new("limit")
                .long("limit")
                .value_parser(clap::value_parser!(u32).range(1..=maximum))
                .help(help),
        );
    }
    if kind.paged() {
        cmd = cmd.arg(
            Arg::new("cursor")
                .long("cursor")
                .allow_hyphen_values(true)
                .help("Continue with pagination.next_cursor from the same query"),
        );
    }
    if kind != Search {
        let mut count = Arg::new("count")
            .long("count")
            .action(ArgAction::SetTrue)
            .help("Count all matching records instead of listing them");
        if kind.paged() {
            count = count.conflicts_with_all(["limit", "cursor"]);
        }
        cmd = cmd.arg(count);
        if !kind.groups().is_empty() {
            cmd = cmd.arg(
                Arg::new("group-by")
                    .long("group-by")
                    .requires("count")
                    .value_parser(clap::builder::PossibleValuesParser::new(
                        kind.groups().iter().copied(),
                    )),
            );
        }
    }
    for &name in kind.filters() {
        cmd = cmd.arg(Arg::new(name).long(name).help("Filter by exact value"));
    }
    cmd
}

fn cli_parse_error(error: clap::Error, json: bool) -> ! {
    if json && error.use_stderr() {
        eprintln!(
            "{}",
            serde_json::json!({"error":{"code":"INVALID_ARGUMENT","message":error.to_string()}})
        );
        std::process::exit(2);
    }
    error.exit()
}

fn parse_cli() -> (Cli, rein::output::Options) {
    use clap::{CommandFactory, FromArgMatches};
    let json = std::env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json");
    let matches = Cli::command()
        .mut_subcommands(|sub| with_list_options(sub, String::new()))
        .try_get_matches()
        .unwrap_or_else(|err| cli_parse_error(err, json));
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|err| cli_parse_error(err, json));
    if cli.brief && cli.full {
        cli_parse_error(
            Cli::command().error(
                clap::error::ErrorKind::ArgumentConflict,
                "--brief and --full are mutually exclusive",
            ),
            json,
        );
    }
    let mut leaf = &matches;
    let mut path = String::new();
    while let Some((name, sub)) = leaf.subcommand() {
        path.push(' ');
        path.push_str(name);
        leaf = sub;
    }
    let value = |id: &str| leaf.try_get_one::<String>(id).ok().flatten().cloned();
    let mut options = rein::output::Options {
        brief: if cli.brief {
            Some(true)
        } else if cli.full {
            Some(false)
        } else {
            None
        },
        limit: list_kind(&path).and_then(|_| {
            leaf.try_get_one::<u32>("limit")
                .ok()
                .flatten()
                .map(|n| *n as usize)
        }),
        cursor: value("cursor"),
        count: leaf
            .try_get_one::<bool>("count")
            .ok()
            .flatten()
            .copied()
            .unwrap_or(false),
        group_by: value("group-by"),
        ..Default::default()
    };
    if let Some(kind) = list_kind(&path) {
        for &key in kind.filters() {
            if let Some(v) = value(key) {
                options.filters.insert(key.into(), v);
            }
        }
    }
    (cli, options)
}

fn main() -> std::process::ExitCode {
    let (cli, output) = parse_cli();
    let json = cli.json;
    if let Err(error) = execute(cli, output) {
        let code = error
            .downcast_ref::<rein::CommandError>()
            .map(|error| error.code.as_str())
            .unwrap_or_else(|| {
                if error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|err| err.is_connect())
                {
                    "DAEMON_UNAVAILABLE"
                } else if error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|err| err.is_timeout())
                {
                    "TIMEOUT"
                } else {
                    "COMMAND_FAILED"
                }
            });
        if json {
            eprintln!(
                "{}",
                serde_json::json!({"error":{"code":code,"message":format!("{error:#}")}})
            );
        } else {
            eprintln!("Error: {error:#}");
        }
        return std::process::ExitCode::from(match code {
            "INVALID_ARGUMENT" => 2,
            "NOT_FOUND" => 3,
            "ACCESS_DENIED" => 4,
            "CONFLICT" | "REQUEST_CONFLICT" => 5,
            "TIMEOUT" => 6,
            "DAEMON_UNAVAILABLE" => 7,
            _ => 1,
        });
    }
    std::process::ExitCode::SUCCESS
}

fn execute(cli: Cli, output: rein::output::Options) -> Result<()> {
    let json = cli.json;
    let platform = |operation| Request::Platform { operation };
    let request = match cli.command {
        Commands::Init => return manage_daemon(DaemonCommand::Start, json, true),
        Commands::Delegation(op) => platform(Operation::Delegation(op)),
        Commands::Coordination {
            command: CoordinationCommand::Retry { event },
        } => platform(Operation::CoordinationRetry { event }),
        Commands::Audit(op) => platform(Operation::Audit(op)),
        Commands::Chat(op) => platform(Operation::Chat(op)),
        Commands::Run(op) => platform(Operation::Run(op)),
        Commands::Session(op) => platform(Operation::Session(op)),
        Commands::Doctor { target } => platform(Operation::Doctor(target)),
        Commands::Memory {
            command: MemoryCommand::Operations(op),
        } => platform(Operation::Memory(op)),
        Commands::Context { command: None } => Request::Context,
        Commands::Context {
            command: Some(ContextCommand::Checkpoint(mut op)),
        } => {
            if let CheckpointOps::Save(input) = &mut op {
                input.content = read_markdown_source(&input.file, "checkpoint")?;
            }
            platform(Operation::Checkpoint(op))
        }
        Commands::Project { command } => match command {
            ProjectCommand::Create {
                name,
                description,
                directory,
            } => Request::ProjectCreate {
                name,
                description,
                directories: directory,
            },
            ProjectCommand::Update {
                id,
                name,
                description,
            } => Request::ProjectUpdate {
                id,
                name,
                description,
            },
            ProjectCommand::List => Request::ProjectList,
            ProjectCommand::Get { id } => Request::ProjectGet { id },
            ProjectCommand::Delete { id, dry_run } => Request::ProjectDelete { id, dry_run },
        },
        Commands::Requirement { command } => match command {
            RequirementCommand::Create {
                project,
                title,
                description,
            } => Request::RequirementCreate {
                project_id: project,
                title,
                description,
            },
            RequirementCommand::Update {
                id,
                title,
                description,
            } => Request::RequirementUpdate {
                id,
                title,
                description,
            },
            RequirementCommand::List { project } => Request::RequirementList {
                project_id: project,
            },
            RequirementCommand::Get { id } => Request::RequirementGet { id },
            RequirementCommand::Delete { id, dry_run } => {
                Request::RequirementDelete { id, dry_run }
            }
        },
        Commands::Spec { command } => match command {
            SpecCommand::Operations(op) => platform(Operation::Spec(op)),
            SpecCommand::Plan(SpecPlanCommand::Apply {
                id,
                token,
                stop_running,
            }) => platform(Operation::Apply {
                id,
                token,
                stop_running,
            }),
            SpecCommand::Document(SpecDocumentCommand::Update {
                id,
                name,
                file,
                revision,
            }) => {
                let content = std::fs::read_to_string(&file).context("read Markdown draft")?;
                platform(Operation::UpdateDocument {
                    id,
                    name,
                    content,
                    revision,
                })
            }
            SpecCommand::Create {
                requirement,
                title,
                description,
                kind,
            } => Request::SpecCreate {
                requirement_id: requirement,
                title,
                description,
                kind,
            },
            SpecCommand::Start { id } => Request::SpecStart { id },
            SpecCommand::Document(SpecDocumentCommand::Get { id, name }) => {
                Request::SpecDocument { id, name }
            }
            SpecCommand::Plan(SpecPlanCommand::Get { id }) => Request::SpecPlan { id },
            SpecCommand::Plan(SpecPlanCommand::Diff { id }) => Request::SpecPlanDiff { id },
            SpecCommand::List { requirement } => Request::SpecList {
                requirement_id: requirement,
            },
            SpecCommand::Get { id } => Request::SpecGet { id },
            SpecCommand::Delete { id } => Request::SpecDelete { id },
        },
        Commands::Todo { command } => match command {
            TodoCommand::Update { id, description } => Request::TaskAction {
                id,
                action: rein::TodoAction::Update { description },
            },
            TodoCommand::Configure {
                id,
                agent,
                model,
                thought_level,
                mode,
                reset,
            } => Request::TaskConfigure {
                id,
                agent,
                config: if reset {
                    Default::default()
                } else {
                    rein::acp::config::ConfigOverrides {
                        model,
                        thought_level,
                        mode,
                        ..Default::default()
                    }
                },
            },
            TodoCommand::Start { id } => Request::TaskAction {
                id,
                action: rein::TodoAction::Start,
            },
            TodoCommand::Stop { id } => Request::TaskAction {
                id,
                action: rein::TodoAction::Stop,
            },
            TodoCommand::Retry { id } => Request::TaskAction {
                id,
                action: rein::TodoAction::Retry,
            },
            TodoCommand::Operations(mut op) => {
                if let TodoOps::Result(Submission::Submit(report))
                | TodoOps::Review(Submission::Submit(report)) = &mut op
                {
                    report.handoff = if let Some(text) = report.handoff_text.take() {
                        text
                    } else {
                        read_markdown_source(&report.handoff, "handoff")?
                    };
                }
                platform(Operation::Todo(op))
            }
            TodoCommand::Status { requirement } => Request::TaskStatus {
                requirement_id: requirement,
            },
            TodoCommand::Explain { id } => Request::TaskExplain { id },
            TodoCommand::Handoff { id, file } => Request::TaskHandoff { id, file },
            TodoCommand::List { requirement } => Request::TaskList {
                requirement_id: requirement,
            },
            TodoCommand::Get { id } => Request::TaskGet { id },
            TodoCommand::Create {
                requirement,
                title,
                description,
                description_stdin,
                role,
                agent,
                request_id,
            } => {
                let mut description = description.unwrap_or_default();
                if description_stdin {
                    std::io::stdin()
                        .take(12_001)
                        .read_to_string(&mut description)?;
                    if description.len() > 12_000 {
                        bail!("description too long");
                    }
                }
                Request::TaskCreate {
                    requirement_id: requirement,
                    title,
                    description,
                    role,
                    agent,
                    request_id,
                }
            }
        },
        Commands::Daemon {
            command: DaemonCommand::Prune { days },
        } => Request::PruneHistory { days },
        Commands::Daemon {
            command: DaemonCommand::Restart,
        } => {
            manage_daemon(DaemonCommand::Stop, json, false)?;
            return manage_daemon(DaemonCommand::Start, json, true);
        }
        Commands::Daemon { command } => return manage_daemon(command, json, true),
        Commands::Memory {
            command: MemoryCommand::Search { agent, query },
        } => {
            let response = rein::send_with_output(
                &Request::SearchAgentMemory { name: agent, query },
                &output,
            )?;
            let Response::AgentMemoryMatches { result } = response else {
                bail!("unexpected memory search response");
            };
            if json {
                println!("{}", serde_json::to_string(&result)?);
            } else {
                if result.hits.is_empty() {
                    println!("暂无相关记忆");
                }
                for hit in result.hits {
                    println!("{} ({:.3})\n{}\n", hit.path, hit.score, hit.text);
                }
                if result.partial {
                    eprintln!("OpenViking 返回部分结果");
                }
            }
            return Ok(());
        }
        Commands::Agent { command } => match command {
            AgentCommand::Operations(op) => platform(Operation::Agent(op)),
            AgentCommand::Role { command } => match command {
                AgentRoleCommand::Get => Request::WorkflowSettings,
                AgentRoleCommand::Set {
                    coding_agent,
                    main_agent,
                    clear_main_agent,
                    review_agent,
                    clear_coding_agents,
                    clear_review_agents,
                    automatic,
                    max_repair_rounds,
                    max_discussion_members,
                } => {
                    let changes = rein::workflow::SettingsPatch {
                        main_agent,
                        clear_main_agent,
                        coding_agents: (!coding_agent.is_empty() || clear_coding_agents)
                            .then_some(coding_agent),
                        review_agents: (!review_agent.is_empty() || clear_review_agents)
                            .then_some(review_agent),
                        automatic,
                        max_repair_rounds,
                        max_discussion_members,
                    };
                    Request::SetWorkflowSettings { changes }
                }
            },
            AgentCommand::Ls => Request::AgentsList,
            AgentCommand::Inspect { name } => Request::InspectAgent { name },
            AgentCommand::Up { name } => Request::SetAgentEnabled {
                name,
                enabled: true,
            },
            AgentCommand::Down { name } => Request::SetAgentEnabled {
                name,
                enabled: false,
            },
            AgentCommand::Rm { name } => Request::RemoveAgent { name },
            AgentCommand::Add(options) => {
                let env = options
                    .env
                    .into_iter()
                    .map(|item| {
                        let (key, value) =
                            item.split_once('=').context("--env must be KEY=VALUE")?;
                        Ok((key.to_owned(), value.to_owned()))
                    })
                    .collect::<Result<_>>()?;
                let command = if options.command.components().count() > 1 {
                    std::fs::canonicalize(options.command)?
                } else {
                    options.command
                };
                Request::AddAgent {
                    config: AgentConfig {
                        provider: options.provider,
                        name: options.name,
                        enabled: false,
                        command,
                        args: options.args,
                        directory: options
                            .directory
                            .map(std::fs::canonicalize)
                            .transpose()
                            .context("resolve directory")?,
                        env,
                        env_passthrough: options.env_passthrough,
                        secret_refs: Default::default(),
                        model: options.model,
                        reasoning_effort: options.thought_level,
                        mode: options.mode,
                        read_only_mode: None,
                        config_options: Default::default(),
                        mcp_servers: Vec::new(),
                        personalization: None,
                        memory: None,
                        permissions: Default::default(),
                        timeouts: Default::default(),
                    },
                }
            }
        },
    };
    let response = rein::send_with_output(&request, &output)?;
    let output = match response {
        Response::Data { data } => data,
        Response::LocalAgent { agent } => serde_json::to_value(agent)?,
        Response::LocalAgents { agents } => serde_json::to_value(agents)?,
        Response::AgentRemoved { name } => serde_json::json!({"removed":name}),
        _ => bail!("unexpected daemon response"),
    };
    println!(
        "{}",
        if json {
            serde_json::to_string(&output)?
        } else {
            serde_json::to_string_pretty(&output)?
        }
    );
    Ok(())
}
fn print_console() -> Result<()> {
    if let Response::Status { console_url, .. } = send_request(&Request::Status)? {
        println!("Console: {console_url}");
    }
    Ok(())
}

fn manage_daemon(command: DaemonCommand, json: bool, emit: bool) -> Result<()> {
    anyhow::ensure!(
        rein::validate_agent_environment()?.is_none(),
        "daemon lifecycle requires a local user"
    );
    let pid = daemon_pid()?;
    let report = |state: &str, message: &str, pid: Option<u32>| -> Result<()> {
        if !emit && json {
            return Ok(());
        }
        if json {
            let console_url = if pid.is_some() {
                match send_request(&Request::Status)? {
                    Response::Status { console_url, .. } => Some(console_url),
                    _ => None,
                }
            } else {
                None
            };
            println!(
                "{}",
                serde_json::json!({"state":state,"pid":pid,"console_url":console_url,"message":message})
            );
        } else {
            println!("{message}");
            if pid.is_some() {
                print_console()?;
            }
        }
        Ok(())
    };
    match command {
        DaemonCommand::Status => match pid {
            Some(pid) => {
                report(
                    "running",
                    &format!("reind is running (pid {pid})"),
                    Some(pid),
                )?;
            }
            None if rein::daemon_lock_held()? => {
                if rein::legacy_socket_exists()? {
                    report(
                        "legacy_running",
                        "reind is running (legacy Unix socket instance; stop it before starting the HTTP daemon)",
                        None,
                    )?;
                } else {
                    report(
                        "unreachable",
                        "reind lock is held, but HTTP endpoint is unavailable; check daemon.log",
                        None,
                    )?;
                }
            }
            None => report("stopped", "reind is stopped", None)?,
        },
        DaemonCommand::Start => {
            if let Some(pid) = pid {
                report(
                    "running",
                    &format!("reind is already running (pid {pid})"),
                    Some(pid),
                )?;
                return Ok(());
            }
            // On macOS current_exe can be the /usr/local/bin/rein symlink.
            let executable = std::env::current_exe()?
                .canonicalize()?
                .with_file_name("reind");
            let dir = runtime_dir()?;
            let _ = rein::rotate_daemon_log(&dir);
            let log_path = dir.join("daemon.log");
            let log = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o600)
                .open(&log_path)?;
            let mut child = Command::new(&executable)
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .process_group(0)
                .spawn()
                .with_context(|| {
                    format!(
                        "start {}; build/install both binaries",
                        executable.display()
                    )
                })?;
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(pid) = daemon_pid()? {
                    report("running", &format!("reind started (pid {pid})"), Some(pid))?;
                    break;
                }
                if let Some(status) = child.try_wait()? {
                    bail!("reind exited with {status}; see {}", log_path.display());
                }
                if Instant::now() >= deadline {
                    child.kill()?;
                    child.wait()?;
                    bail!("reind startup timed out; see {}", log_path.display());
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
        DaemonCommand::Restart | DaemonCommand::Prune { .. } => unreachable!(),
        DaemonCommand::Stop => {
            if pid.is_none() {
                if rein::daemon_lock_held()? {
                    if rein::legacy_socket_exists()? {
                        bail!(
                            "legacy reind is still holding daemon.lock (reind.sock exists); stop the old process before starting HTTP reind"
                        );
                    }
                    bail!(
                        "reind is holding daemon.lock, but daemon-http.json is missing or unreachable; stop the process manually"
                    );
                }
                report("stopped", "reind is already stopped", None)?;
                return Ok(());
            }
            if !matches!(send_request(&Request::Stop)?, Response::Stopping) {
                bail!("unexpected daemon stop response");
            }
            let deadline = Instant::now() + Duration::from_secs(30);
            let lock = OpenOptions::new()
                .read(true)
                .write(true)
                .open(runtime_dir()?.join("daemon.lock"))?;
            loop {
                match lock.try_lock() {
                    Ok(()) => break,
                    Err(std::fs::TryLockError::WouldBlock) => {}
                    Err(std::fs::TryLockError::Error(err)) => return Err(err.into()),
                }
                anyhow::ensure!(Instant::now() < deadline, "reind shutdown timed out");
                thread::sleep(Duration::from_millis(50));
            }
            report("stopped", "reind stopped", None)?;
        }
    }
    Ok(())
}

fn read_markdown_source(path: &str, label: &str) -> Result<String> {
    if path == "-" {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .with_context(|| format!("read {label} stdin"))?;
        Ok(text)
    } else {
        std::fs::read_to_string(path).with_context(|| format!("read {label}"))
    }
}
