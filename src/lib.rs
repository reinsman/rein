//! Local HTTP client and shared resource operations.

pub mod acp;
mod agent_access;
pub mod agents;
mod audit;
mod chat;
pub mod daemon;
mod decision;
pub mod execution;
mod http_cli;
pub mod local;
mod openviking;
pub mod output;
pub mod platform;
pub mod store;
pub mod web;
pub mod workflow;

use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const ENDPOINT_FILE: &str = "daemon-http.json";
pub const CONFIG_FILE: &str = "config.toml";
pub const DEFAULT_MAX_PROCESSES: usize = 100;
pub const DEFAULT_MAX_PROBE_PROCESSES: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RuntimeConfig {
    pub max_processes: usize,
    pub max_probe_processes: usize,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_processes: DEFAULT_MAX_PROCESSES,
            max_probe_processes: DEFAULT_MAX_PROBE_PROCESSES,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalConfig {
    pub runtime: RuntimeConfig,
}

impl GlobalConfig {
    pub fn load(directory: &std::path::Path) -> Result<Self> {
        let path = directory.join(CONFIG_FILE);
        let config: Self = match fs::read_to_string(&path) {
            Ok(raw) => toml::from_str(&raw)
                .with_context(|| format!("invalid configuration in {}", path.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => {
                return Err(error).with_context(|| format!("read {}", path.display()));
            }
        };
        anyhow::ensure!(
            config.runtime.max_processes >= 1,
            "[runtime].max_processes must be a positive integer (>= 1)"
        );
        anyhow::ensure!(
            config.runtime.max_probe_processes >= 1,
            "[runtime].max_probe_processes must be a positive integer (>= 1)"
        );
        Ok(config)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Endpoint {
    pub pid: u32,
    pub address: std::net::SocketAddr,
}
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
#[allow(clippy::large_enum_variant)]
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
    TaskConfigure {
        id: String,
        agent: Option<String>,
        config: acp::config::ConfigOverrides,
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
    ProjectDelete {
        id: String,
        #[serde(default)]
        dry_run: bool,
    },
    RequirementList {
        project_id: Option<String>,
    },
    RequirementGet {
        id: String,
    },
    RequirementDelete {
        id: String,
        #[serde(default)]
        dry_run: bool,
    },
    SpecList {
        requirement_id: Option<String>,
    },
    SpecGet {
        id: String,
    },
    SpecDelete {
        id: String,
    },
    PruneHistory {
        days: u32,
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
        #[serde(default)]
        agent: Option<String>,
        request_id: Option<String>,
    },
    WorkflowSettings,
    SetWorkflowSettings {
        changes: workflow::SettingsPatch,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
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
                .join(".reind-acp")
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

pub fn validate_agent_environment() -> Result<Option<String>> {
    let file = env::var_os(acp::pool::TOKEN_FILE_ENV);
    let token = if let Some(path) = &file {
        fs::read_to_string(path).ok().map(std::ffi::OsString::from)
    } else {
        env::var_os(AGENT_TOKEN)
    };
    if token.is_none()
        && file.is_none()
        && env::var_os("REIN_AGENT_NAME").is_none()
        && env::var_os("REIN_AGENT_RUN").is_none()
    {
        return Ok(None);
    }
    let token = token
        .and_then(|value| value.into_string().ok())
        .filter(|value| uuid::Uuid::parse_str(value).is_ok())
        .ok_or_else(|| {
            agent_access::error(
                "ACCESS_DENIED",
                "Agent execution token is missing or invalid",
            )
        })?;
    Ok(Some(token))
}

pub fn send_with_output(request: &Request, output: &output::Options) -> Result<Response> {
    let token = validate_agent_environment()?;
    let endpoint_bytes = fs::read(runtime_path()?.join(ENDPOINT_FILE)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound && !matches!(request, Request::Status) {
            agent_access::error(
                "DAEMON_UNAVAILABLE",
                "find reind HTTP endpoint; run rein daemon start",
            )
        } else {
            anyhow::Error::from(error).context("find reind HTTP endpoint; run rein daemon start")
        }
    })?;
    let endpoint: Endpoint = serde_json::from_slice(&endpoint_bytes)?;
    anyhow::ensure!(
        endpoint.address.ip().is_loopback(),
        "reind HTTP endpoint must be loopback"
    );
    let url = format!("http://{}", endpoint.address);
    let route = http_cli::route(request)?;
    let wire = WireRef { request, output };
    let response = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let client = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(2))
                .timeout(Duration::from_secs(130))
                .build()?;
            let mut target = reqwest::Url::parse(&format!("{url}{}", route.path))?;
            if route.method == reqwest::Method::GET {
                target
                    .query_pairs_mut()
                    .append_pair("request", &serde_json::to_string(&wire)?);
            }
            let mut call = client
                .request(route.method.clone(), target)
                .header(http_cli::REPRESENTATION, "1");
            if let Some(token) = token {
                call = call.bearer_auth(token);
            }
            if route.method != reqwest::Method::GET {
                call = call.json(&wire);
            }
            let reply = call.send().await?;
            let status = reply.status();
            let bytes = reply.bytes().await?;
            serde_json::from_slice::<Response>(&bytes)
                .with_context(|| format!("invalid reind HTTP response ({status})"))
        })?;
    match response {
        Response::Error { message } => bail!("{message}"),
        Response::Denied { code, message } => Err(CommandError { code, message }.into()),
        response => Ok(response),
    }
}

#[derive(Serialize)]
struct WireRef<'a> {
    #[serde(flatten)]
    request: &'a Request,
    output: &'a output::Options,
}

pub const DAEMON_LOG_MAX_BYTES: u64 = 10 * 1024 * 1024;

pub fn rotate_daemon_log(dir: &std::path::Path) -> Result<bool> {
    let log_path = dir.join("daemon.log");
    let Ok(meta) = fs::metadata(&log_path) else {
        return Ok(false);
    };
    if meta.len() <= DAEMON_LOG_MAX_BYTES {
        return Ok(false);
    }
    fs::rename(&log_path, dir.join("daemon.log.1"))?;
    Ok(true)
}

pub fn daemon_lock_held() -> Result<bool> {
    let path = runtime_path()?.join("daemon.lock");
    let file = match fs::OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

pub fn legacy_socket_exists() -> Result<bool> {
    Ok(runtime_path()?.join("reind.sock").exists())
}

pub fn daemon_pid() -> Result<Option<u32>> {
    match send_request(&Request::Status) {
        Ok(Response::Status { pid, .. }) => Ok(Some(pid)),
        Ok(_) => bail!("unexpected daemon status response"),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                || error
                    .downcast_ref::<reqwest::Error>()
                    .is_some_and(|e| e.is_connect()) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_runtime_config_defaults_custom_and_rejects_invalid_values() {
        let dir = tempfile::tempdir().unwrap();
        let default = GlobalConfig::load(dir.path()).unwrap();
        assert_eq!(default.runtime.max_processes, 100);
        assert_eq!(default.runtime.max_probe_processes, 2);

        fs::write(
            dir.path().join(CONFIG_FILE),
            "[runtime]\nmax_processes = 2\nmax_probe_processes = 3\n",
        )
        .unwrap();
        let custom = GlobalConfig::load(dir.path()).unwrap();
        assert_eq!(custom.runtime.max_processes, 2);
        assert_eq!(custom.runtime.max_probe_processes, 3);

        for invalid in [
            "[runtime]\nmax_processes = 0\n",
            "[runtime]\nmax_probe_processes = 0\n",
            "[runtime]\nmax_processes = -1\n",
            "[runtime]\nmax_processes = \"two\"\n",
        ] {
            fs::write(dir.path().join(CONFIG_FILE), invalid).unwrap();
            assert!(GlobalConfig::load(dir.path()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rotate_daemon_log_rotates_only_above_threshold() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!rotate_daemon_log(temp.path()).unwrap());

        let log = temp.path().join("daemon.log");
        let rotated = temp.path().join("daemon.log.1");
        let file = fs::File::create(&log).unwrap();
        file.set_len(DAEMON_LOG_MAX_BYTES).unwrap();
        assert!(!rotate_daemon_log(temp.path()).unwrap());
        assert!(log.exists());
        assert!(!rotated.exists());

        file.set_len(DAEMON_LOG_MAX_BYTES + 1).unwrap();
        drop(file);
        assert!(rotate_daemon_log(temp.path()).unwrap());
        assert!(!log.exists());
        assert_eq!(
            fs::metadata(&rotated).unwrap().len(),
            DAEMON_LOG_MAX_BYTES + 1
        );
    }
}

mod context;
