//! Shared local protocol for `rein` and `reind` (Unix only).

mod agent_access;
mod agent_isolation;
pub mod agents;
mod chat;
pub mod daemon;
pub mod execution;
pub mod local;
mod openviking;
pub mod output;
pub mod platform;
pub mod store;
pub mod web;
pub mod workflow;

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

// Allow a 128 KiB Spec document even after JSON escaping and the Agent envelope.
const MAX_MESSAGE_BYTES: u64 = 1024 * 1024;
const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const AGENT_SOCKET: &str = "agent.sock";
const AGENT_TOKEN: &str = "REIN_RUN_ACCESS";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoAction {
    Start,
    Stop,
    Retry,
    Update { description: String },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Request {
    Platform {
        operation: platform::Operation,
    },
    Status,
    Stop,
    AgentsList,
    AddAgent {
        config: agents::AgentConfig,
    },
    SetAgentEnabled {
        name: String,
        enabled: bool,
    },
    RemoveAgent {
        name: String,
    },
    InspectAgent {
        name: String,
    },
    SearchAgentMemory {
        name: String,
        query: String,
    },
    Context,
    ProjectCreate {
        name: String,
        description: String,
        directories: Vec<PathBuf>,
    },
    ProjectUpdate {
        id: String,
        name: Option<String>,
        description: Option<String>,
    },
    RequirementCreate {
        project_id: String,
        title: String,
        description: String,
    },
    RequirementUpdate {
        id: String,
        title: Option<String>,
        description: Option<String>,
    },
    SpecCreate {
        requirement_id: Option<String>,
        title: String,
        description: String,
        kind: workflow::SpecKind,
    },
    SpecStart {
        id: String,
    },
    SpecDocument {
        id: String,
        name: String,
    },
    SpecPlan {
        id: String,
    },
    SpecPlanDiff {
        id: String,
    },
    TaskAction {
        id: String,
        action: TodoAction,
    },
    TaskStatus {
        requirement_id: Option<String>,
    },
    TaskExplain {
        id: String,
    },
    TaskHandoff {
        id: String,
        file: String,
    },
    ProjectList,
    ProjectGet {
        id: String,
    },
    RequirementList {
        project_id: Option<String>,
    },
    RequirementGet {
        id: String,
    },
    SpecList {
        requirement_id: Option<String>,
    },
    SpecGet {
        id: String,
    },
    TaskList {
        requirement_id: Option<String>,
    },
    TaskGet {
        id: String,
    },
    TaskCreate {
        requirement_id: Option<String>,
        title: String,
        description: String,
        role: workflow::Role,
        request_id: Option<String>,
    },
    WorkflowSettings,
    SetWorkflowSettings {
        changes: workflow::SettingsPatch,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Status {
        pid: u32,
        console_url: String,
    },
    Stopping,
    LocalAgents {
        agents: Vec<agents::AgentConfig>,
    },
    LocalAgent {
        agent: agents::AgentConfig,
    },
    AgentRemoved {
        name: String,
    },
    AgentMemoryMatches {
        result: agents::memory::MemoryMatches,
    },
    Error {
        message: String,
    },
    Data {
        data: serde_json::Value,
    },
    Denied {
        code: String,
        message: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRequest {
    token: String,
    request: WireRequest,
}

#[derive(Serialize, Deserialize)]
struct WireRequest {
    #[serde(flatten)]
    request: Request,
    #[serde(default)]
    output: output::Options,
}

#[derive(Debug)]
pub struct CommandError {
    pub code: String,
    pub message: String,
}
impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CommandError {}

fn runtime_path() -> Result<PathBuf> {
    Ok(
        if let Some(path) = env::var_os("REIND_HOME").or_else(|| env::var_os("REIN_HOME")) {
            PathBuf::from(path)
        } else {
            PathBuf::from(env::var_os("HOME").context("HOME is not set; set REIND_HOME")?)
                .join(".reind")
        },
    )
}

pub fn runtime_dir() -> Result<PathBuf> {
    let path = runtime_path()?;
    fs::create_dir_all(&path).with_context(|| format!("create {}", path.display()))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
    Ok(path)
}

pub fn send_request(request: &Request) -> Result<Response> {
    send_with_output(request, &output::Options::default())
}

pub fn send_with_output(request: &Request, output: &output::Options) -> Result<Response> {
    let token = env::var(AGENT_TOKEN).ok();
    let path = runtime_path()?.join(if token.is_some() {
        AGENT_SOCKET
    } else {
        "reind.sock"
    });
    let mut stream = UnixStream::connect(&path)
        .with_context(|| format!("connect to {}; run `rein daemon start`", path.display()))?;
    stream.set_read_timeout(Some(match request {
        Request::Platform { .. } => Duration::from_secs(130),
        Request::Stop => Duration::from_secs(30),
        Request::SearchAgentMemory { .. } => Duration::from_secs(20),
        _ => IO_TIMEOUT,
    }))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let request = WireRef { request, output };
    if let Some(token) = token {
        write_message(&mut stream, &AgentRequestRef { token, request })?;
    } else {
        write_message(&mut stream, &request)?;
    }
    let response = read_message(&stream, MAX_RESPONSE_BYTES)?;
    match response {
        Response::Error { message } => bail!("{message}"),
        Response::Denied { code, message } => Err(CommandError { code, message }.into()),
        response => Ok(response),
    }
}

#[derive(Serialize)]
struct AgentRequestRef<'a> {
    token: String,
    request: WireRef<'a>,
}
#[derive(Serialize)]
struct WireRef<'a> {
    #[serde(flatten)]
    request: &'a Request,
    output: &'a output::Options,
}

pub fn daemon_pid() -> Result<Option<u32>> {
    match send_request(&Request::Status) {
        Ok(Response::Status { pid, .. }) => Ok(Some(pid)),
        Ok(_) => bail!("unexpected daemon status response"),
        Err(error) => {
            if error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                )
            }) {
                Ok(None)
            } else {
                Err(error)
            }
        }
    }
}

fn read_message<T: DeserializeOwned>(stream: &UnixStream, limit: u64) -> Result<T> {
    use std::io::Read;

    let mut bytes = Vec::new();
    BufReader::new(stream.take(limit + 1)).read_until(b'\n', &mut bytes)?;
    if bytes.len() as u64 > limit {
        bail!("message exceeds {limit} bytes");
    }
    if bytes.last() != Some(&b'\n') {
        bail!("incomplete message");
    }
    serde_json::from_slice(&bytes).context("invalid protocol message")
}

fn write_message(stream: &mut UnixStream, message: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(message)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_MESSAGE_BYTES {
        bail!("message exceeds {MAX_MESSAGE_BYTES} bytes");
    }
    stream.write_all(&bytes).context("write protocol message")
}
