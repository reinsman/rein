use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use rein::{
    Request, Response,
    agents::{AgentConfig, AgentType},
    daemon_pid, runtime_dir, send_request,
};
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
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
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
    /// Search an Agent's OpenViking memory
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
    },
    /// Show the active Rein execution and its permitted actions
    Context,
    /// Find or inspect Rein projects
    Project {
        #[command(subcommand)]
        command: ProjectCommand,
    },
    /// Find or inspect requirements within projects
    Requirement {
        #[command(subcommand)]
        command: RequirementCommand,
    },
    /// List and inspect Specs
    Spec {
        #[command(subcommand)]
        command: SpecCommand,
    },
    /// List, create, or inspect tasks
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },
    /// Read or update workflow settings
    Workflow {
        #[command(subcommand)]
        command: WorkflowCommand,
    },
}
#[derive(Subcommand)]
enum ProjectCommand {
    /// List visible projects
    List,
    /// Show project details and visible requirements
    Get { id: String },
}
#[derive(Subcommand)]
enum RequirementCommand {
    /// List visible requirements, optionally by project
    List {
        /// Filter by project ID
        #[arg(long)]
        project: Option<String>,
    },
    /// Show requirement details and its project
    Get { id: String },
}
#[derive(Subcommand)]
enum SpecCommand {
    /// List visible Specs, optionally by requirement
    List {
        /// Filter by requirement ID
        #[arg(long)]
        requirement: Option<String>,
    },
    /// Show a Spec's phase, status and recorded plan
    Get { id: String },
}
#[derive(Subcommand)]
enum TaskCommand {
    List {
        #[arg(long)]
        requirement: Option<String>,
    },
    Get {
        id: String,
    },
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
        request_id: Option<String>,
    },
}
#[derive(Subcommand)]
enum WorkflowCommand {
    Settings {
        #[command(subcommand)]
        command: SettingsCommand,
    },
}
#[derive(Subcommand)]
enum SettingsCommand {
    Get,
    Set {
        #[arg(long, conflicts_with = "clear_coding_agents")]
        coding_agent: Vec<String>,
        #[arg(long, conflicts_with = "clear_review_agents")]
        review_agent: Vec<String>,
        #[arg(long)]
        clear_coding_agents: bool,
        #[arg(long)]
        clear_review_agents: bool,
        #[arg(long, action = clap::ArgAction::Set)]
        automatic: Option<bool>,
    },
}
#[derive(Subcommand)]
enum MemoryCommand {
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
    #[arg(value_enum)]
    provider: AgentType,
    name: String,
    /// Standalone working directory (defaults to the Agent type directory)
    #[arg(long, visible_alias = "workspace")]
    directory: Option<PathBuf>,
    #[arg(long)]
    executable: Option<PathBuf>,
    /// Import from this native directory or file when the shared type config is first created
    #[arg(long)]
    native_config: Option<PathBuf>,
    #[arg(long)]
    model: Option<String>,
    /// Run Bash environment setup before starting the native agent
    #[arg(long)]
    prepare: Option<String>,
}
#[derive(Subcommand)]
enum DaemonCommand {
    Start,
    Status,
    Stop,
    Restart,
}
fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    if let Err(error) = execute(cli) {
        if json {
            let code = error
                .downcast_ref::<rein::CommandError>()
                .map_or("COMMAND_FAILED", |error| error.code.as_str());
            eprintln!(
                "{}",
                serde_json::json!({"error":{"code":code,"message":format!("{error:#}")}})
            );
        } else {
            eprintln!("Error: {error:#}");
        }
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

fn execute(cli: Cli) -> Result<()> {
    let json = cli.json;
    let request = match cli.command {
        Commands::Context => Request::Context,
        Commands::Project { command } => match command {
            ProjectCommand::List => Request::ProjectList,
            ProjectCommand::Get { id } => Request::ProjectGet { id },
        },
        Commands::Requirement { command } => match command {
            RequirementCommand::List { project } => Request::RequirementList {
                project_id: project,
            },
            RequirementCommand::Get { id } => Request::RequirementGet { id },
        },
        Commands::Spec { command } => match command {
            SpecCommand::List { requirement } => Request::SpecList {
                requirement_id: requirement,
            },
            SpecCommand::Get { id } => Request::SpecGet { id },
        },
        Commands::Task { command } => match command {
            TaskCommand::List { requirement } => Request::TaskList {
                requirement_id: requirement,
            },
            TaskCommand::Get { id } => Request::TaskGet { id },
            TaskCommand::Create {
                requirement,
                title,
                description,
                description_stdin,
                role,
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
                    request_id,
                }
            }
        },
        Commands::Workflow {
            command: WorkflowCommand::Settings { command },
        } => match command {
            SettingsCommand::Get => Request::WorkflowSettings,
            SettingsCommand::Set {
                coding_agent,
                review_agent,
                clear_coding_agents,
                clear_review_agents,
                automatic,
            } => {
                let changes = rein::workflow::SettingsPatch {
                    coding_agents: (!coding_agent.is_empty() || clear_coding_agents)
                        .then_some(coding_agent),
                    review_agents: (!review_agent.is_empty() || clear_review_agents)
                        .then_some(review_agent),
                    automatic,
                };
                Request::SetWorkflowSettings { changes }
            }
        },
        Commands::Daemon {
            command: DaemonCommand::Restart,
        } => {
            manage_daemon(DaemonCommand::Stop)?;
            return manage_daemon(DaemonCommand::Start);
        }
        Commands::Daemon { command } => return manage_daemon(command),
        Commands::Memory {
            command: MemoryCommand::Search { agent, query },
        } => {
            let response = send_request(&Request::SearchAgentMemory { name: agent, query })?;
            let Response::AgentMemoryMatches { result } = response else {
                bail!("unexpected memory search response");
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&result)?);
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
                let executable = options
                    .executable
                    .map(|p| {
                        if p.components().count() > 1 {
                            std::fs::canonicalize(p)
                        } else {
                            Ok(p)
                        }
                    })
                    .transpose()
                    .context("resolve executable")?;
                Request::AddAgent {
                    config: AgentConfig {
                        provider: options.provider,
                        name: options.name,
                        enabled: false,
                        retired_remote: false,
                        directory: options
                            .directory
                            .map(std::fs::canonicalize)
                            .transpose()
                            .context("resolve directory")?,
                        executable,
                        native_config: options
                            .native_config
                            .map(std::fs::canonicalize)
                            .transpose()
                            .context("resolve native config")?,
                        model: options.model,
                        prepare: options.prepare,
                        personalization: None,
                        memory: None,
                        permissions: Default::default(),
                        reasoning_effort: None,
                        skill_directories: vec![],
                        skill_source: Default::default(),
                        disabled_skills: vec![],
                    },
                }
            }
        },
    };
    let response = send_request(&request)?;
    let output = match response {
        Response::Data { data } => data,
        Response::LocalAgent { agent } => serde_json::to_value(agent)?,
        Response::LocalAgents { agents } => serde_json::to_value(agents)?,
        Response::AgentRemoved { name } => serde_json::json!({"removed":name}),
        _ => bail!("unexpected daemon response"),
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
fn print_console() -> Result<()> {
    if let Response::Status { console_url, .. } = send_request(&Request::Status)? {
        println!("Console: {console_url}");
    }
    Ok(())
}

fn manage_daemon(command: DaemonCommand) -> Result<()> {
    let pid = daemon_pid()?;
    match command {
        DaemonCommand::Status => match pid {
            Some(pid) => {
                println!("reind is running (pid {pid})");
                print_console()?;
            }
            None => println!("reind is stopped"),
        },
        DaemonCommand::Start => {
            if let Some(pid) = pid {
                println!("reind is already running (pid {pid})");
                print_console()?;
                return Ok(());
            }
            let executable = std::env::current_exe()?.with_file_name("reind");
            let log_path = runtime_dir()?.join("daemon.log");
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
                    println!("reind started (pid {pid})");
                    print_console()?;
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
        DaemonCommand::Restart => unreachable!(),
        DaemonCommand::Stop => {
            if pid.is_none() {
                println!("reind is already stopped");
                return Ok(());
            }
            if !matches!(send_request(&Request::Stop)?, Response::Stopping) {
                bail!("unexpected daemon stop response");
            }
            println!("reind stopped");
        }
    }
    Ok(())
}
