//! Small, editable agent configurations. Execution history belongs in SQLite.
pub mod memory;
pub(crate) mod permissions;
pub mod skills;
pub mod type_defaults;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permissions {
    FullAccess,
    #[default]
    #[serde(rename = "workspace_write", alias = "ask_for_approval")]
    AskForApproval,
    ApproveForMe,
    ReadOnly,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub name: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub command: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub env_passthrough: Vec<String>,
    #[serde(default)]
    pub secret_refs: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub read_only_mode: Option<String>,
    #[serde(default)]
    pub mcp_servers: Vec<agent_client_protocol::v1::schema::McpServer>,
    #[serde(default)]
    pub config_options: std::collections::BTreeMap<
        String,
        agent_client_protocol::v1::schema::SessionConfigOptionValue,
    >,
    #[serde(default)]
    pub personalization: Option<String>,
    #[serde(default)]
    pub memory: Option<memory::MemoryConfig>,
    #[serde(default)]
    pub permissions: Option<Permissions>,
    #[serde(default)]
    pub timeouts: Timeouts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timeouts {
    pub startup_seconds: u64,
    pub turn_seconds: u64,
    pub cancel_grace_seconds: u64,
    pub idle_ttl_seconds: u64,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            startup_seconds: 30,
            turn_seconds: 1800,
            cancel_grace_seconds: 10,
            idle_ttl_seconds: 1800,
        }
    }
}

impl std::fmt::Debug for AgentConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AgentConfig")
            .field("name", &self.name)
            .field("provider", &self.provider)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl AgentConfig {
    pub(crate) fn memory_enabled(&self) -> bool {
        matches!(self.memory, Some(memory::MemoryConfig::Openviking { .. }))
    }

    pub fn redacted(mut self) -> Self {
        for value in self.env.values_mut() {
            *value = "[redacted]".into();
        }
        for server in &mut self.mcp_servers {
            use agent_client_protocol::v1::schema::McpServer;
            match server {
                McpServer::Http(server) => {
                    for header in &mut server.headers {
                        header.value = "[redacted]".into();
                    }
                }
                McpServer::Sse(server) => {
                    for header in &mut server.headers {
                        header.value = "[redacted]".into();
                    }
                }
                McpServer::Stdio(server) => {
                    for variable in &mut server.env {
                        variable.value = "[redacted]".into();
                    }
                }
                _ => {}
            }
        }
        self
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_config()?;
        ensure!(self.directory.as_ref().is_none_or(|path| path.is_dir()),
            "directory must be an existing absolute directory");
        Ok(())
    }

    fn validate_config(&self) -> Result<()> {
        ensure!(
            !self.name.is_empty()
                && self.name.chars().count() <= 64
                && self
                    .name
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_'),
            "agent name must contain 1–64 letters, digits, '-' or '_'"
        );
        if self.command.as_os_str().is_empty() {
            ensure!(
                !self.provider.trim().is_empty(),
                "command must be a command name or absolute executable path"
            );
        } else {
            ensure!(
                self.command.components().count() == 1 || self.command.is_absolute(),
                "command must be a command name or absolute executable path"
            );
        }
        ensure!(
            self.directory
                .as_ref()
                .is_none_or(|path| path.is_absolute()),
            "directory must be an existing absolute directory"
        );
        for key in self
            .env
            .keys()
            .chain(self.env_passthrough.iter())
            .chain(self.secret_refs.keys())
            .chain(self.secret_refs.values())
        {
            ensure!(
                !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "invalid environment variable name"
            );
            ensure!(
                !matches!(
                    key.as_str(),
                    crate::AGENT_TOKEN
                        | crate::acp::pool::TOKEN_FILE_ENV
                        | crate::acp::ledger::MARKER_ENV
                        | "REIN_AGENT_NAME"
                        | "REIN_AGENT_RUN"
                        | "REIND_HOME"
                        | "REIN_HOME"
                ),
                "Rein-managed environment variable {key} cannot be configured"
            );
        }
        ensure!(
            self.timeouts.startup_seconds > 0
                && self.timeouts.turn_seconds > 0
                && self.timeouts.cancel_grace_seconds > 0,
            "timeouts must be positive"
        );
        if let Some(memory::MemoryConfig::Openviking { base_path, .. }) = &self.memory {
            memory::validate_base_path(base_path)?;
        }
        Ok(())
    }

    pub(crate) fn environment(
        &self,
    ) -> Result<std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>> {
        let mut environment = std::collections::BTreeMap::new();
        for key in ["HOME", "PATH", "LANG", "LC_ALL", "TMPDIR"]
            .into_iter()
            .chain(self.env_passthrough.iter().map(String::as_str))
        {
            if let Some(value) = std::env::var_os(key) {
                environment.insert(key.into(), value);
            }
        }
        for (key, value) in &self.env {
            environment.insert(key.into(), value.into());
        }
        for (key, source) in &self.secret_refs {
            let value = std::env::var_os(source)
                .with_context(|| format!("credential reference {source} is missing"))?;
            environment.insert(key.into(), value);
        }
        Ok(environment)
    }
}

#[derive(Clone)]
pub struct AgentFiles(pub PathBuf);
impl AgentFiles {
    pub fn list(&self) -> Result<Vec<AgentConfig>> {
        let mut configs = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") {
                let config: AgentConfig = read_json(&path)?;
                config
                    .validate_config()
                    .with_context(|| format!("invalid agent config {}", path.display()))?;
                ensure!(
                    path.file_stem().and_then(|s| s.to_str()) == Some(&config.name),
                    "config filename must match agent name: {}",
                    path.display()
                );
                configs.push(config);
            }
        }
        configs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(configs)
    }
    pub fn get(&self, name: &str) -> Result<AgentConfig> {
        self.list()?
            .into_iter()
            .find(|a| a.name == name)
            .context("agent not found")
    }
    pub fn add(&self, config: &AgentConfig) -> Result<()> {
        config.validate()?;
        let path = self.0.join(format!("{}.json", config.name));
        let temp = self.0.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        write_json(&temp, config)?;
        // An exclusive hard link publishes the whole file without replacing a saved agent.
        let result = fs::hard_link(&temp, &path)
            .with_context(|| format!("create {}; agent may already exist", path.display()));
        fs::remove_file(&temp)?;
        result?;
        fs::File::open(&self.0)?.sync_all()?;
        Ok(())
    }
    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<AgentConfig> {
        let mut config = self.get(name)?;
        config.enabled = enabled;
        self.write(&config)?;
        Ok(config)
    }
    pub fn update(&self, name: &str, mut config: AgentConfig) -> Result<AgentConfig> {
        let previous = self.get(name)?;
        ensure!(
            config.name == name,
            "agent name cannot change; history uses this identity"
        );
        config.enabled = previous.enabled;
        config.memory = memory::configure(&config.name, config.memory, previous.memory.as_ref());
        for (key, value) in &mut config.env {
            if value == "[redacted]" {
                *value = previous
                    .env
                    .get(key)
                    .cloned()
                    .context("redacted environment variable has no saved value")?;
            }
        }
        for server in &mut config.mcp_servers {
            use agent_client_protocol::v1::schema::McpServer;
            match server {
                McpServer::Http(server) => {
                    if let Some(McpServer::Http(old)) = previous.mcp_servers.iter().find(
                        |old| matches!(old,McpServer::Http(value) if value.name == server.name),
                    ) {
                        for header in &mut server.headers {
                            if header.value == "[redacted]" {
                                header.value = old
                                    .headers
                                    .iter()
                                    .find(|value| value.name == header.name)
                                    .context("missing matching MCP header")?
                                    .value
                                    .clone();
                            }
                        }
                    }
                }
                McpServer::Sse(server) => {
                    if let Some(McpServer::Sse(old)) = previous.mcp_servers.iter().find(
                        |old| matches!(old,McpServer::Sse(value) if value.name == server.name),
                    ) {
                        for header in &mut server.headers {
                            if header.value == "[redacted]" {
                                header.value = old
                                    .headers
                                    .iter()
                                    .find(|value| value.name == header.name)
                                    .context("missing matching MCP header")?
                                    .value
                                    .clone();
                            }
                        }
                    }
                }
                McpServer::Stdio(server) => {
                    if let Some(McpServer::Stdio(old)) = previous.mcp_servers.iter().find(
                        |old| matches!(old,McpServer::Stdio(value) if value.name == server.name),
                    ) {
                        for variable in &mut server.env {
                            if variable.value == "[redacted]" {
                                variable.value = old
                                    .env
                                    .iter()
                                    .find(|value| value.name == variable.name)
                                    .context("missing matching MCP env")?
                                    .value
                                    .clone();
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if config.personalization.is_none() {
            config.personalization = previous.personalization;
        }
        config.validate()?;
        self.write(&config)?;
        if memory::synced_at(previous.memory.as_ref()) != memory::synced_at(config.memory.as_ref())
        {
            self.remove_memory_snapshot(name, previous.memory.as_ref());
        }
        Ok(config)
    }
    fn write(&self, config: &AgentConfig) -> Result<()> {
        write_json(&self.0.join(format!("{}.json", config.name)), config)
    }
    pub fn remove(&self, name: &str) -> Result<()> {
        let config = self.get(name)?;
        fs::remove_file(self.0.join(format!("{}.json", name)))?;
        self.remove_memory_snapshot(name, config.memory.as_ref());
        Ok(())
    }
}
pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path).with_context(|| format!("read {}", path.display()))?)
        .with_context(|| format!("parse {}", path.display()))
}
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut contents = serde_json::to_vec_pretty(value)?;
    contents.push(b'\n');
    write_file(path, &contents, true)
}

fn write_file(path: &Path, contents: &[u8], replace: bool) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        if replace {
            fs::rename(&tmp, path)?;
        } else if let Err(error) = fs::hard_link(&tmp, path)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        fs::File::open(path.parent().context("missing parent")?)?.sync_all()?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}

impl AgentConfig {
    pub(crate) fn probe_launch(
        &self,
        runtime_directory: &Path,
    ) -> Result<crate::acp::client::Launch> {
        let cwd = self
            .directory
            .clone()
            .unwrap_or_else(|| runtime_directory.join("workspaces").join(&self.name));
        if self.directory.is_some() {
            ensure!(cwd.is_dir(), "directory unavailable");
        } else {
            fs::create_dir_all(&cwd).context("directory unavailable")?;
        }
        let mut env = self.environment()?;
        for name in [
            crate::AGENT_TOKEN,
            "REIN_AGENT_NAME",
            "REIN_AGENT_RUN",
            "REIND_HOME",
            "REIN_HOME",
        ] {
            env.remove(std::ffi::OsStr::new(name));
        }
        env.insert("REIN_AGENT_NAME".into(), self.name.clone().into());
        env.insert(
            "REIND_HOME".into(),
            runtime_directory.as_os_str().to_owned(),
        );
        Ok(crate::acp::client::Launch {
            command: self.command.clone(),
            args: self.args.clone(),
            mcp_servers: self.mcp_servers.clone(),
            cwd: cwd.canonicalize()?,
            env,
            startup_timeout: std::time::Duration::from_secs(self.timeouts.startup_seconds),
            cancel_grace: std::time::Duration::from_secs(self.timeouts.cancel_grace_seconds),
            turn_timeout: std::time::Duration::from_secs(self.timeouts.turn_seconds),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Permissions;

    #[test]
    fn default_permissions_require_approval() {
        assert_eq!(Permissions::default(), Permissions::AskForApproval);
    }
}
