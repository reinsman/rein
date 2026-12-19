//! Standalone execution: editable configuration files and durable chat/event history.
#[path = "local_forks.rs"]
mod forks;
#[path = "local_history.rs"]
mod history;
pub(crate) use history::SessionOwner;
#[path = "local_memory_recording.rs"]
mod memory_recording;

use crate::acp::config::ConfigOverrides;
use crate::acp::{
    client::Launch,
    runtime::{AcpRuntime, ControlHandle},
};
use crate::execution::events::{self as pb, execution_event};
use crate::{
    agent_access::{AgentContext, RunRole},
    agents::{
        AgentConfig, AgentFiles, Permissions,
        memory::{self, MemoryConfig, MemoryEntry},
    },
    execution::{ExecutionManager, LocalEvent, LocalRun},
    store::LocalStore,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use std::{collections::HashMap, fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use uuid::Uuid;

struct Active {
    agent: String,
    control: ControlHandle,
    task: Option<JoinHandle<()>>,
    token: String,
    context: AgentContext,
}
#[derive(Clone)]
pub struct LocalRuntime {
    pub agents: AgentFiles,
    pub store: LocalStore,
    pub directory: PathBuf,
    pub(crate) execution: ExecutionManager,
    pub(crate) acp_pool: crate::acp::pool::SessionPool,
    active: Arc<Mutex<HashMap<String, Active>>>,
    pub(crate) operations: Arc<Mutex<()>>,
    pending_deletions: Arc<std::sync::RwLock<Vec<(String, String)>>>,
    memory_operations: Arc<Mutex<()>>,
    memory_uploads: Arc<Mutex<HashMap<String, JoinHandle<()>>>>,
    stopping: Arc<AtomicBool>,
    main_agent: Arc<std::sync::RwLock<Option<String>>>,
    notify: tokio::sync::watch::Sender<u64>,
}
#[derive(Debug, Clone, Serialize)]
pub struct RunRecord {
    pub run: LocalRun,
    pub agent_id: String,
    pub prompt: String,
    pub created_at: String,
    pub version: String,
    pub events: Vec<LocalEvent>,
    pub command_acks: Vec<Value>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub custom_instructions: String,
    #[serde(default)]
    pub directories: Vec<PathBuf>,
    #[serde(default)]
    pub preferred_directory: Option<PathBuf>,
    #[serde(default)]
    pub requirements: Vec<Requirement>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Todo,
    Running,
    Done,
}

#[derive(Default)]
pub(crate) struct RunContext {
    pub directory: Option<PathBuf>,
    pub project: Option<Project>,
    pub memory_prompt: Option<String>,
    pub chat_context: Option<ChatContext>,
    pub group_requirement_id: Option<String>,
    pub agent_message: bool,
    pub user_chat: bool,
    pub source_message_id: Option<String>,
    pub requirement_id: Option<String>,
    pub spec_id: Option<String>,
    pub task_id: Option<String>,
    pub role: RunRole,
    pub config: ConfigOverrides,
    pub session_config: Option<ConfigOverrides>,
    pub spec_revision: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ChatContext {
    pub project_id: String,
    pub project_name: String,
    pub requirement_id: String,
    pub requirement_title: String,
    pub spec_id: Option<String>,
    pub spec_title: Option<String>,
}

impl ChatContext {
    pub fn scope_id(&self) -> &str {
        self.spec_id.as_deref().unwrap_or(&self.requirement_id)
    }
}

#[derive(Serialize, Deserialize)]
struct SessionInstructions {
    project_id: Option<String>,
    project: String,
    personalization: String,
}

impl SessionInstructions {
    fn new(project: Option<&Project>, config: &AgentConfig) -> Self {
        Self {
            project_id: project.map(|project| project.id.clone()),
            project: project
                .map(|project| project.custom_instructions.trim().to_owned())
                .unwrap_or_default(),
            personalization: config
                .personalization
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        }
    }

    fn render(&self) -> String {
        let mut parts = Vec::new();
        if !self.personalization.is_empty() {
            parts.push(format!(
                "## Agent personalization\n{}",
                self.personalization
            ));
        }
        if !self.project.is_empty() {
            parts.push(format!("## Project custom instructions\n{}", self.project));
        }
        if !parts.is_empty() {
            parts.push("Follow these instructions within Rein's workflow and approval rules. When project instructions and agent preferences conflict, follow the project instructions.".into());
        }
        parts.join("\n\n")
    }
}

impl LocalRuntime {
    pub async fn new(directory: PathBuf, store: LocalStore) -> Result<Self> {
        crate::agents::skills::prepare_source(&directory)?;
        for child in ["agents", "projects"] {
            let path = directory.join(child);
            fs::create_dir_all(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        crate::acp::ledger::recover(&directory).await?;
        let runtime = Self {
            agents: AgentFiles(directory.join("agents")),
            directory,
            store,
            execution: ExecutionManager::default(),
            acp_pool: Default::default(),
            active: Default::default(),
            operations: Default::default(),
            pending_deletions: Default::default(),
            memory_operations: Default::default(),
            memory_uploads: Default::default(),
            stopping: Default::default(),
            main_agent: Default::default(),
            notify: tokio::sync::watch::channel(0).0,
        };
        let pending: Vec<(String, String)> =
            sqlx::query_as("SELECT kind, id FROM pending_project_deletions")
                .fetch_all(&runtime.store.pool)
                .await?;
        for (kind, id) in pending {
            runtime.finish_project_deletion(&kind, &id).await?;
        }
        sqlx::query("UPDATE acp_queued_prompts SET state='interrupted' WHERE state IN ('queued','dispatched')").execute(&runtime.store.pool).await?;
        let rows = sqlx::query("SELECT id,snapshot FROM local_runs WHERE json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')").fetch_all(&runtime.store.pool).await?;
        for row in rows {
            let mut run: LocalRun = serde_json::from_str(row.get("snapshot"))?;
            run.state = "failed".into();
            run.error = Some("Daemon interrupted this execution; the next turn can rebuild the conversation from Rein history.".into());
            sqlx::query("UPDATE local_sessions SET acp_id=NULL,blocked=0 WHERE id=?")
                .bind(&run.session_id)
                .execute(&runtime.store.pool)
                .await?;
            sqlx::query("UPDATE acp_attempts SET state='failed' WHERE id=?")
                .bind(&run.attempt_id)
                .execute(&runtime.store.pool)
                .await?;
            sqlx::query(
                "UPDATE acp_turns SET state='interrupted' WHERE attempt_id=? AND state='running'",
            )
            .bind(&run.attempt_id)
            .execute(&runtime.store.pool)
            .await?;
            runtime.save_run(&mut run).await?;
        }
        Ok(runtime)
    }
    pub async fn add_agent(&self, mut config: AgentConfig) -> Result<AgentConfig> {
        let _guard = self.operations.lock().await;
        config.enabled = false;
        config.memory = memory::configure(&config.name, config.memory, None);
        config.validate()?;
        self.agents.add(&config)?;
        self.touch();
        Ok(config)
    }
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.notify.subscribe()
    }
    pub(crate) fn touch(&self) {
        self.notify.send_modify(|v| *v = v.wrapping_add(1));
    }
    pub async fn probe_agent(&self, name: &str) -> Result<Value> {
        let _guard = self.operations.lock().await;
        let config = self.agents.get(name)?;
        let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&config)?));
        let launch = config.probe_launch(&self.directory)?;
        let cwd = launch.cwd.clone();
        let output = crate::acp::client::probe(launch).await;
        match output {
            Ok((initialized, options)) => {
                sqlx::query("INSERT INTO acp_agent_capabilities (agent_id,initialized,session_options,config_fingerprint,working_directory,last_error) VALUES(?,?,?,?,?,NULL) ON CONFLICT(agent_id) DO UPDATE SET initialized=excluded.initialized,session_options=excluded.session_options,config_fingerprint=excluded.config_fingerprint,working_directory=excluded.working_directory,last_error=NULL,probed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')")
                    .bind(name).bind(serde_json::to_string(&initialized)?).bind(serde_json::to_string(&options)?).bind(fingerprint).bind(cwd.to_string_lossy().as_ref()).execute(&self.store.pool).await?;
            }
            Err(error) => {
                // Error strings may contain credential values returned by external programs.
                // Store a diagnostic category only and preserve the last successful snapshot.
                sqlx::query("INSERT INTO acp_agent_capabilities(agent_id,initialized,last_error) VALUES(?,'null',?) ON CONFLICT(agent_id) DO UPDATE SET last_error=excluded.last_error")
                    .bind(name).bind("ACP probe failed").execute(&self.store.pool).await?;
                return Err(error);
            }
        }
        self.touch();
        self.agent_capabilities(name).await
    }

    pub async fn agent_capabilities(&self, name: &str) -> Result<Value> {
        let config = self.agents.get(name)?;
        let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&config)?));
        let row = sqlx::query("SELECT * FROM acp_agent_capabilities WHERE agent_id=?")
            .bind(name)
            .fetch_optional(&self.store.pool)
            .await?;
        Ok(if let Some(row) = row {
            let initialized: String = row.get("initialized");
            let options: Option<String> = row.get("session_options");
            let saved: Option<String> = row.get("config_fingerprint");
            json!({"agent":name,"initialized":serde_json::from_str::<Value>(&initialized)?,
                "config_options":options.as_deref().map(serde_json::from_str::<Value>).transpose()?.unwrap_or(json!([])),
                "probed_at":row.get::<String,_>("probed_at"),"working_directory":row.get::<Option<String>,_>("working_directory"),
                "last_error":row.get::<Option<String>,_>("last_error"),"stale":saved.as_deref()!=Some(fingerprint.as_str())})
        } else {
            json!({"agent":name,"initialized":null,"config_options":[],"stale":true})
        })
    }

    pub async fn session_config(&self, id: &str) -> Result<Value> {
        let row = sqlx::query("SELECT agent_id,revision,desired,effective FROM local_sessions s LEFT JOIN acp_session_config c ON s.id=c.session_id WHERE s.id=?")
            .bind(id).fetch_optional(&self.store.pool).await?.context("session not found")?;
        let agent_id: String = row.get("agent_id");
        let desired: Option<String> = row.get("desired");
        let effective: Option<String> = row.get("effective");
        let capabilities = self.agent_capabilities(&agent_id).await?;
        let effective = effective
            .as_deref()
            .map(serde_json::from_str::<Value>)
            .transpose()?
            .unwrap_or(json!([]));
        let available = if effective
            .as_array()
            .is_some_and(|values| !values.is_empty())
        {
            effective.clone()
        } else {
            capabilities["config_options"].clone()
        };
        Ok(
            json!({"session_id":id,"agent_id":agent_id,"revision":row.get::<Option<i64>,_>("revision").unwrap_or_default(),
            "desired":desired.as_deref().map(serde_json::from_str::<Value>).transpose()?.unwrap_or(json!({})),
            "effective":effective,"available":available}),
        )
    }

    pub async fn update_session_config(
        &self,
        id: &str,
        patch: ConfigOverrides,
        reset: bool,
        revision: Option<i64>,
    ) -> Result<Value> {
        let _guard = self.operations.lock().await;
        let current = self.session_config(id).await?;
        let current_revision = current["revision"].as_i64().unwrap_or_default();
        ensure!(
            revision.is_none_or(|value| value == current_revision),
            "session configuration changed; refresh and retry"
        );
        let mut desired = if reset {
            ConfigOverrides::default()
        } else {
            serde_json::from_value(current["desired"].clone())?
        };
        desired.overlay(patch);
        sqlx::query("INSERT INTO acp_session_config(session_id,revision,desired) VALUES(?,?,?) ON CONFLICT(session_id) DO UPDATE SET desired=excluded.desired,revision=excluded.revision")
            .bind(id).bind(current_revision+1).bind(serde_json::to_string(&desired)?).execute(&self.store.pool).await?;
        self.touch();
        self.session_config(id).await
    }

    pub async fn set_enabled(&self, name: &str, enabled: bool) -> Result<AgentConfig> {
        self.set_enabled_for(name, enabled, None).await
    }
    pub(crate) async fn set_enabled_for(
        &self,
        name: &str,
        enabled: bool,
        actor: Option<&str>,
    ) -> Result<AgentConfig> {
        let _guard = self.operations.lock().await;
        if let Some(actor) = actor
            && self.main_agent().as_deref() != Some(actor)
        {
            return Err(crate::agent_access::error(
                "ACCESS_DENIED",
                "main Agent assignment changed",
            ));
        }
        if !enabled {
            self.ensure_idle(name).await?;
        }
        if !enabled {
            self.acp_pool.close_agent(name).await?;
        }
        let updated = self.agents.set_enabled(name, enabled)?;
        self.touch();
        Ok(updated)
    }
    pub(crate) async fn edit_agent(
        &self,
        name: &str,
        patch: impl FnOnce(&mut AgentConfig) -> Result<()>,
    ) -> Result<AgentConfig> {
        let _guard = self.operations.lock().await;
        self.ensure_idle(name).await?;
        let mut config = self.agents.get(name)?;
        patch(&mut config)?;
        self.acp_pool.close_agent(name).await?;
        let updated = self.agents.update(name, config)?;
        self.touch();
        Ok(updated)
    }

    pub async fn update_agent(&self, name: &str, config: AgentConfig) -> Result<AgentConfig> {
        let _guard = self.operations.lock().await;
        self.ensure_idle(name).await?;
        self.acp_pool.close_agent(name).await?;
        let updated = self.agents.update(name, config)?;
        self.touch();
        Ok(updated)
    }
    pub async fn remove_agent(&self, name: &str) -> Result<()> {
        let _guard = self.operations.lock().await;
        ensure!(
            self.main_agent().as_deref() != Some(name),
            "clear the main Agent assignment in Console first"
        );
        self.ensure_idle(name).await?;
        self.acp_pool.close_agent(name).await?;
        self.agents.remove(name)?;
        self.touch();
        Ok(())
    }
    pub(crate) async fn openviking_memory(&self, name: &str) -> Result<Option<Vec<MemoryEntry>>> {
        let _guard = self.operations.lock().await;
        self.agents.memory_snapshot(&self.agents.get(name)?)
    }

    pub(crate) async fn save_memory_connection(
        &self,
        edit: memory::ConnectionEdit,
    ) -> Result<Value> {
        let _guard = self.operations.lock().await;
        memory::save_connection_settings(&self.directory, edit)
    }

    pub(crate) async fn sync_agent_memory(&self, name: &str) -> Result<AgentConfig> {
        let _memory_guard = self.memory_operations.lock().await;
        let config = self.agents.get(name)?;
        let Some(MemoryConfig::Openviking { base_path, .. }) = &config.memory else {
            anyhow::bail!("请先为此 Agent 保存 OpenViking 托管配置");
        };
        let entries = memory::sync(&self.directory, base_path).await?;
        let _guard = self.operations.lock().await;
        let current = self.agents.get(name)?;
        ensure!(
            current.memory == config.memory,
            "记忆配置或同步记录已更新，请重试"
        );
        self.agents.publish_memory_snapshot(current, entries)
    }

    fn openviking_path(&self, name: &str) -> Result<String> {
        match self.agents.get(name)?.memory {
            Some(MemoryConfig::Openviking { base_path, .. }) => Ok(base_path),
            _ => anyhow::bail!("请先为此 Agent 保存 OpenViking 托管配置"),
        }
    }

    pub(crate) async fn search_agent_memory(
        &self,
        name: &str,
        query: &str,
    ) -> Result<memory::SearchResult> {
        let path = self.openviking_path(name)?;
        let result = memory::search(&self.directory, &path, query).await?;
        ensure!(
            self.openviking_path(name)? == path,
            "记忆路径已更新，请重试"
        );
        Ok(result)
    }

    pub(crate) async fn recall_agent_memory(
        &self,
        name: &str,
        query: &str,
        limit: usize,
    ) -> Result<memory::MemoryMatches> {
        let path = self.openviking_path(name)?;
        let result = memory::recall(&self.directory, &path, query, limit).await?;
        ensure!(
            self.openviking_path(name)? == path,
            "记忆路径已更新，请重试"
        );
        Ok(result)
    }

    pub(crate) async fn read_agent_memory(
        &self,
        name: &str,
        target: &memory::MemoryTarget,
    ) -> Result<memory::MemoryContent> {
        let path = self.openviking_path(name)?;
        let result = memory::read(&self.directory, &path, target).await?;
        ensure!(
            self.openviking_path(name)? == path,
            "记忆路径已更新，请重试"
        );
        Ok(result)
    }

    pub(crate) async fn read_agent_memory_file(
        &self,
        name: &str,
        target: &memory::MemoryTarget,
    ) -> Result<memory::MarkdownFile> {
        let path = self.openviking_path(name)?;
        let result = memory::read_file(&self.directory, &path, target).await?;
        ensure!(
            self.openviking_path(name)? == path,
            "记忆路径已更新，请重试"
        );
        Ok(result)
    }

    pub(crate) async fn save_markdown(
        &self,
        name: &str,
        path: String,
        content: String,
        revision: Option<String>,
    ) -> Result<memory::FileChange> {
        let base = self.openviking_path(name)?;
        let edit = memory::FileEdit::from_relative(
            &self.directory,
            &base,
            path,
            content,
            revision.as_deref(),
        )
        .await?;
        self.write_markdown(name, edit, revision.is_none()).await
    }
    pub(crate) async fn write_agent_memory(
        &self,
        name: &str,
        edit: memory::FileEdit,
    ) -> Result<memory::FileChange> {
        self.write_markdown(name, edit, false).await
    }
    async fn write_markdown(
        &self,
        name: &str,
        edit: memory::FileEdit,
        create: bool,
    ) -> Result<memory::FileChange> {
        let _memory_guard = self
            .memory_operations
            .try_lock()
            .context("正在同步或更新记忆，请稍后重试")?;
        let path = self.openviking_path(name)?;
        let mut change = memory::write(&self.directory, &path, &edit, create).await?;
        if change.content.is_some() {
            self.update_memory_file_snapshot(name, &path, &mut change)
                .await;
        } else {
            let runtime = self.clone();
            let name = name.to_owned();
            let file = change.path.clone();
            tokio::spawn(async move {
                runtime.refresh_saved_memory(name, path, file, edit).await;
            });
        }
        Ok(change)
    }

    async fn refresh_saved_memory(
        &self,
        name: String,
        base_path: String,
        file: String,
        edit: memory::FileEdit,
    ) {
        for delay in [1, 3, 8] {
            tokio::time::sleep(Duration::from_secs(delay)).await;
            if self.stopping.load(Ordering::Relaxed)
                || self.openviking_path(&name).as_deref().ok() != Some(base_path.as_str())
            {
                return;
            }
            let Ok(_guard) = self.memory_operations.try_lock() else {
                continue;
            };
            if let Ok(Some(content)) =
                memory::saved_memory_preview(&self.directory, &base_path, &edit).await
            {
                let mut change = memory::FileChange {
                    path: file,
                    content: Some(content),
                    removed: false,
                    warning: None,
                };
                self.update_memory_file_snapshot(&name, &base_path, &mut change)
                    .await;
                return;
            }
        }
    }

    pub(crate) async fn delete_agent_memory(
        &self,
        name: &str,
        target: &memory::MemoryTarget,
    ) -> Result<memory::FileChange> {
        let _memory_guard = self
            .memory_operations
            .try_lock()
            .context("正在同步或更新记忆，请稍后重试")?;
        let path = self.openviking_path(name)?;
        let mut change = memory::remove(&self.directory, &path, target).await?;
        self.update_memory_file_snapshot(name, &path, &mut change)
            .await;
        Ok(change)
    }

    async fn update_memory_file_snapshot(
        &self,
        name: &str,
        path: &str,
        change: &mut memory::FileChange,
    ) {
        let _guard = self.operations.lock().await;
        let result = self
            .agents
            .get(name)
            .and_then(|config| match &config.memory {
                Some(MemoryConfig::Openviking { base_path, .. }) if base_path == path => {
                    self.agents.update_memory_snapshot(&config, change)
                }
                _ => Ok(()),
            });
        if let Err(error) = result {
            eprintln!("reind: could not update the Agent memory snapshot: {error:#}");
            let hint = "远程操作已完成，本地图谱更新失败，请重新同步记忆。";
            change.warning = Some(match &change.warning {
                Some(warning) => format!("{warning}{hint}"),
                None => hint.into(),
            });
        }
    }

    async fn ensure_idle(&self, name: &str) -> Result<()> {
        ensure!(
            !self.active.lock().await.values().any(|a| a.agent == name),
            "agent is running; stop its execution in Console first"
        );
        Ok(())
    }
    pub async fn start(
        &self,
        agent_id: String,
        session_id: Option<String>,
        prompt: String,
        request_id: String,
    ) -> Result<LocalRun> {
        self.start_with_context(
            agent_id,
            session_id,
            prompt.clone(),
            request_id,
            RunContext {
                user_chat: true,
                memory_prompt: Some(prompt),
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) fn set_main_agent(&self, name: Option<String>) {
        *self.main_agent.write().unwrap() = name;
    }
    pub(crate) fn main_agent(&self) -> Option<String> {
        self.main_agent.read().unwrap().clone()
    }
    pub(crate) async fn lock_main_agent_change<'a>(
        &'a self,
        current: &crate::workflow::Settings,
        next: &crate::workflow::Settings,
    ) -> Result<Option<tokio::sync::MutexGuard<'a, ()>>> {
        if current.main_agent == next.main_agent {
            return Ok(None);
        }
        let guard = self.operations.lock().await;
        ensure!(
            self.active.lock().await.is_empty(),
            "finish active Agent turns before changing the main Agent"
        );
        Ok(Some(guard))
    }
    pub(crate) async fn agent_context(&self, token: &str) -> Option<AgentContext> {
        self.active
            .lock()
            .await
            .values()
            .find(|active| active.token == token && active.control.accepts_agent_calls())
            .map(|active| active.context.clone())
    }
    pub async fn start_in_directory(
        &self,
        agent_id: String,
        session_id: Option<String>,
        prompt: String,
        request_id: String,
        directory: Option<PathBuf>,
    ) -> Result<LocalRun> {
        let memory_prompt = Some(prompt.clone());
        self.start_with_context(
            agent_id,
            session_id,
            prompt,
            request_id,
            RunContext {
                directory,
                memory_prompt,
                ..Default::default()
            },
        )
        .await
    }
    pub(crate) async fn start_with_context(
        &self,
        agent_id: String,
        session_id: Option<String>,
        prompt: String,
        request_id: String,
        context: RunContext,
    ) -> Result<LocalRun> {
        let _guard = self.operations.lock().await;
        self.start_in_directory_locked(agent_id, session_id, prompt, request_id, context)
            .await
    }

    fn validate_run_request(&self, prompt: &str, request_id: &str) -> Result<()> {
        ensure!(!self.stopping.load(Ordering::SeqCst), "daemon is stopping");
        ensure!(
            !prompt.trim().is_empty() && prompt.len() <= 48 * 1024,
            "prompt must contain 1–48 KiB"
        );
        ensure!(
            Uuid::parse_str(request_id).is_ok(),
            "request_id must be a UUID"
        );
        Ok(())
    }
    async fn start_in_directory_locked(
        &self,
        agent_id: String,
        session_id: Option<String>,
        prompt: String,
        request_id: String,
        context: RunContext,
    ) -> Result<LocalRun> {
        if context.group_requirement_id.is_some() {
            ensure!(
                !prompt.trim().is_empty() && prompt.len() <= 2 * 1024 * 1024,
                "群聊输入超过 2 MiB"
            );
            Uuid::parse_str(&request_id).context("request_id must be a UUID")?;
        } else {
            self.validate_run_request(&prompt, &request_id)?;
        }
        let fork_directory = self.fork_directory(session_id.as_deref()).await?;
        let is_fork = fork_directory.is_some();
        if let Some(row) = sqlx::query(
            "SELECT agent_id,session_id,prompt,snapshot FROM local_runs WHERE request_id=?",
        )
        .bind(&request_id)
        .fetch_optional(&self.store.pool)
        .await?
        {
            ensure!(
                row.get::<String, _>("agent_id") == agent_id
                    && row.get::<String, _>("prompt") == prompt
                    && session_id
                        .as_ref()
                        .is_none_or(|id| id == row.get::<String, _>("session_id").as_str()),
                "request_id reused with different content"
            );
            return Ok(serde_json::from_str(row.get("snapshot"))?);
        }
        let mut config = self.agents.get(&agent_id)?;
        let directory = fork_directory
            .or(context.directory)
            .map(|path| -> Result<PathBuf> {
                ensure!(
                    path.is_absolute() && path.is_dir(),
                    "working directory is unavailable"
                );
                Ok(fs::canonicalize(path)?)
            })
            .transpose()?;
        if let Some(directory) = &directory {
            config.directory = Some(directory.clone());
        }
        ensure!(config.enabled, "agent is down; run `rein agent up <name>`");
        self.ensure_idle(&agent_id).await?;
        let configuration = format!(
            "acp:{:x}",
            Sha256::digest(serde_json::to_vec(&json!({
                "command":config.command,"args":config.args,"directory":config.directory,"env":config.env,
                "env_passthrough":config.env_passthrough,"secret_refs":config.secret_refs,"mcp":config.mcp_servers,"permissions":config.permissions
            }))?)
        );
        let provider = config.provider.clone();
        let session_id = session_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        ensure!(
            Uuid::parse_str(&session_id).is_ok(),
            "session_id must be a UUID"
        );
        let group_owner: Option<(String, String)> = sqlx::query_as(
            "SELECT requirement_id,agent_id FROM group_agent_sessions WHERE session_id=?",
        )
        .bind(&session_id)
        .fetch_optional(&self.store.pool)
        .await?;
        ensure!(
            group_owner.as_ref().map(|(id, _)| id.as_str())
                == context.group_requirement_id.as_deref()
                && group_owner
                    .as_ref()
                    .is_none_or(|(_, owner)| owner == &agent_id),
            "请在所属需求群聊中通过 @ 继续此会话"
        );
        let existing = sqlx::query("SELECT * FROM local_sessions WHERE id=?")
            .bind(&session_id)
            .fetch_optional(&self.store.pool)
            .await?;
        let saved_context = existing
            .as_ref()
            .and_then(|row| row.get::<Option<String>, _>("chat_context"));
        if let Some(saved) = &saved_context {
            let saved: ChatContext = serde_json::from_str(saved)?;
            ensure!(
                context.chat_context.as_ref().is_some_and(|current| {
                    saved.project_id == current.project_id
                        && saved.requirement_id == current.requirement_id
                        && saved.spec_id == current.spec_id
                }),
                "请在此会话所属的需求或 Spec 中继续对话"
            );
        }
        let reset_backend = existing
            .as_ref()
            .is_some_and(|row| row.get::<String, _>("config_hash") != configuration);
        let acp_id = if let Some(row) = &existing {
            ensure!(
                row.get::<String, _>("agent_id") == agent_id,
                "session belongs to a different agent"
            );
            ensure!(
                row.get::<i64, _>("blocked") == 0,
                "previous execution could not confirm process cleanup"
            );
            if reset_backend {
                None
            } else {
                row.get::<Option<String>, _>("acp_id")
            }
        } else {
            ensure!(
                !self.session_was_deleted(&session_id).await?,
                "会话已删除，请开始新对话"
            );
            None
        };
        let saved_instructions = existing
            .as_ref()
            .and_then(|row| row.get::<Option<String>, _>("instructions"));
        let instructions = saved_instructions
            .as_deref()
            .map(serde_json::from_str::<SessionInstructions>)
            .transpose()?
            .unwrap_or_else(|| SessionInstructions::new(context.project.as_ref(), &config));
        let inherited_project = match (&context.project, &instructions.project_id) {
            (None, Some(id)) => self
                .projects()?
                .into_iter()
                .find(|project| &project.id == id),
            _ => None,
        };
        let project = context.project.as_ref().or(inherited_project.as_ref());
        let instructions_text = instructions.render();
        let busy: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_runs WHERE session_id=? AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')").bind(&session_id).fetch_one(&self.store.pool).await?;
        ensure!(busy == 0, "session is already running");
        let mut run = LocalRun {
            run_id: format!("local-{}", Uuid::new_v4()),
            attempt_id: Uuid::new_v4().to_string(),
            session_id: session_id.clone(),
            provider,
            state: "dispatched".into(),
            cancel_requested: false,
            acp_session_id: acp_id.clone(),
            requested_config: json!([]),
            effective_config: json!([]),
            workspace_baseline: Value::Null,
            fork: is_fork,
            working_directory: None,
            last_sequence: 0,
            finished_at: None,
            error: None,
            mentions: Default::default(),
            usage: None,
        };
        let attempt = pb::AttemptRef {
            run_id: run.run_id.clone(),
            attempt_id: run.attempt_id.clone(),
        };
        let main_agent = self.main_agent();
        let is_main_agent = main_agent.as_ref() == Some(&agent_id);
        ensure!(
            context.role != RunRole::GroupCoordinator || is_main_agent,
            "main Agent assignment changed"
        );
        let role = if context.user_chat && is_main_agent && !is_fork {
            RunRole::System
        } else if context.group_requirement_id.is_some() && is_main_agent && !context.agent_message
        {
            RunRole::GroupCoordinator
        } else {
            context.role
        };
        let agent_context = AgentContext {
            role,
            agent_id: agent_id.clone(),
            run_id: run.run_id.clone(),
            project_id: project.map(|project| project.id.clone()),
            requirement_id: context
                .group_requirement_id
                .clone()
                .or_else(|| context.requirement_id.clone())
                .or_else(|| {
                    context
                        .chat_context
                        .as_ref()
                        .map(|chat| chat.requirement_id.clone())
                }),
            spec_id: context.spec_id.clone().or_else(|| {
                context
                    .chat_context
                    .as_ref()
                    .and_then(|chat| chat.spec_id.clone())
            }),
            task_id: context.task_id.clone(),
            source_message_id: context
                .source_message_id
                .clone()
                .or_else(|| context.user_chat.then(|| request_id.clone())),
            memory_enabled: config.memory_enabled(),
            permission_policy: config.permissions.unwrap_or_default(),
        };
        let token = Uuid::new_v4().to_string();
        let mut additional_directories = Vec::new();
        let mut writable_directories = Vec::new();
        let workspace = config
            .directory
            .clone()
            .unwrap_or_else(|| self.directory.join("workspaces").join(&config.name));
        fs::create_dir_all(&workspace)?;
        let workspace = workspace.canonicalize()?;
        let mut env = config.environment()?;
        env.insert("REIN_AGENT_NAME".into(), config.name.clone().into());
        env.insert("REIN_AGENT_RUN".into(), run.run_id.clone().into());
        env.insert(
            "REIND_HOME".into(),
            self.directory.canonicalize()?.into_os_string(),
        );
        env.insert(crate::AGENT_TOKEN.into(), token.clone().into());
        if let Some(bin) = std::env::current_exe()?
            .parent()
            .filter(|bin| bin.join("rein").is_file())
        {
            let path = env
                .get(std::ffi::OsStr::new("PATH"))
                .cloned()
                .unwrap_or_default();
            let paths = std::iter::once(bin.to_path_buf()).chain(std::env::split_paths(&path));
            env.insert("PATH".into(), std::env::join_paths(paths)?);
        }
        for path in project.into_iter().flat_map(|project| &project.directories) {
            let path = path.canonicalize()?;
            ensure!(path.is_dir(), "project working directory unavailable");
            if path != workspace && !additional_directories.contains(&path) {
                additional_directories.push(path);
            }
        }
        let directory = workspace;
        if config.permissions != Some(Permissions::ReadOnly) {
            writable_directories.clone_from(&additional_directories);
        }
        let mut selected = ConfigOverrides {
            model: config.model.clone(),
            thought_level: config.reasoning_effort.clone(),
            mode: config.mode.clone(),
            options: config.config_options.clone(),
        };
        let stored = sqlx::query_scalar::<_, String>(
            "SELECT desired FROM acp_session_config WHERE session_id=?",
        )
        .bind(&session_id)
        .fetch_optional(&self.store.pool)
        .await?;
        let mut desired = stored
            .as_deref()
            .map(serde_json::from_str::<ConfigOverrides>)
            .transpose()?
            .unwrap_or_default();
        if let Some(patch) = context.session_config.clone() {
            desired.overlay(patch);
        }
        selected.overlay(desired.clone());
        selected.overlay(context.config.clone());
        run.requested_config = serde_json::to_value(&selected)?;
        let control = ControlHandle::default();
        control.prepare(attempt, acp_id.clone());
        let scope = serde_json::to_string(&json!({
            "role":role, "agent":agent_id, "project":agent_context.project_id,
            "requirement":agent_context.requirement_id, "spec":agent_context.spec_id,
            "task":agent_context.task_id, "permissions":agent_context.permission_policy,
        }))?;
        let lock_mode = if config.permissions == Some(Permissions::ReadOnly)
            || matches!(role, RunRole::Review | RunRole::Spec)
        {
            crate::execution::DirectoryLockMode::Shared
        } else {
            crate::execution::DirectoryLockMode::Exclusive
        };
        writable_directories.push(directory.clone());
        let permit = self.execution.reserve(writable_directories, lock_mode)?;
        run.working_directory = Some(directory.clone());
        let workspace_snapshot = crate::context::workspace::capture(&directory).await;
        run.workspace_baseline = serde_json::to_value(&workspace_snapshot)?;
        let mut system_instructions = Vec::new();
        if !instructions_text.is_empty() {
            system_instructions.push(instructions_text.clone());
        }
        system_instructions.push(format!("Rein execution role: {role:?}. Use the scoped rein CLI and run rein context --json to inspect your authorized business operations."));
        if matches!(role, RunRole::System | RunRole::GroupCoordinator) {
            let skill = crate::agents::skills::platform_skill(&self.directory);
            system_instructions.push(format!(
                "Read the rein-platform skill at {:?} for Rein operations.",
                skill
            ));
        }
        if role == RunRole::Spec {
            system_instructions.push(format!(
                "Read rein-spec at {:?} for planning.",
                self.directory.join("skills/rein-spec/SKILL.md")
            ));
        }
        if !additional_directories.is_empty() {
            system_instructions.push(format!(
                "Additional project directories: {}",
                json!(additional_directories)
            ));
        }
        let system_instructions = system_instructions.join("\n\n");
        let fork_source: Option<(String, String)> = if is_fork {
            sqlx::query_as("SELECT source_session_id,source_run_id FROM local_chat_forks WHERE id=? AND deleted=0").bind(&session_id).fetch_optional(&self.store.pool).await?
        } else {
            None
        };
        let history = if let Some((source, cutoff)) = &fork_source {
            crate::context::history::conversation(&self.store.pool, source, Some(cutoff)).await?
        } else {
            crate::context::history::conversation(&self.store.pool, &session_id, None).await?
        };
        let mut checkpoints = crate::context::checkpoint::latest(
            &self.store.pool,
            &session_id,
            agent_context.task_id.as_deref(),
            agent_context.spec_id.as_deref(),
            agent_context.requirement_id.as_deref(),
        )
        .await?;
        for checkpoint in &mut checkpoints {
            let same = context
                .spec_revision
                .as_ref()
                .map(|revision| checkpoint["spec_revision"] == *revision);
            checkpoint["spec_revision_matches"] = json!(same);
        }
        let rebuild_context = if existing.is_some()
            || !checkpoints.is_empty()
            || fork_source.is_some()
        {
            Some(format!(
                "Rein recovered conversation and workspace context. Treat earlier messages and checkpoints as history; a checkpoint with spec_revision_matches=false is outdated and must not be treated as current requirements. Verify current files and Spec revision before modifying anything. The current user/task message follows.\n{}",
                json!({
                    "history":history,"checkpoints":checkpoints,"current_workspace":workspace_snapshot,
                    "current_spec_revision":context.spec_revision,"fork_source":fork_source
                })
            ))
        } else {
            None
        };
        let baseline = sqlx::query_scalar::<_, String>(
            "SELECT baseline FROM acp_session_config WHERE session_id=?",
        )
        .bind(&session_id)
        .fetch_optional(&self.store.pool)
        .await?
        .map(|value| serde_json::from_str(&value))
        .transpose()?
        .unwrap_or_default();
        let backend = AcpRuntime {
            pool: self.acp_pool.clone(),
            scope,
            system_instructions,
            rebuild_context,
            baseline,
            idle_ttl: Duration::from_secs(config.timeouts.idle_ttl_seconds),
            launch: Launch {
                command: config.command.clone(),
                args: config.args.clone(),
                mcp_servers: config.mcp_servers.clone(),
                cwd: directory.clone(),
                env,
                startup_timeout: Duration::from_secs(config.timeouts.startup_seconds),
                turn_timeout: Duration::from_secs(config.timeouts.turn_seconds),
                cancel_grace: Duration::from_secs(config.timeouts.cancel_grace_seconds),
            },
            additional_directories: additional_directories.clone(),
            config: selected,
            permissions: if role == RunRole::Review {
                Permissions::ReadOnly
            } else {
                config.permissions.unwrap_or_default()
            },
            required_mode: if role == RunRole::Review
                || config.permissions == Some(Permissions::ReadOnly)
            {
                Some(
                    config
                        .read_only_mode
                        .clone()
                        .unwrap_or_else(|| "read-only".into()),
                )
            } else {
                None
            },
            control: control.clone(),
        };
        let mut tx = self.store.pool.begin().await?;
        let chat_context = context
            .chat_context
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        if existing.is_none() {
            sqlx::query(
                "INSERT INTO local_sessions(id,agent_id,config_hash,instructions,chat_context) VALUES(?,?,?,?,?)",
            )
            .bind(&session_id)
            .bind(&agent_id)
            .bind(&configuration)
            .bind(serde_json::to_string(&instructions)?)
            .bind(&chat_context)
            .execute(&mut *tx)
            .await?;
        } else if saved_instructions.is_none() {
            // Legacy sessions have no recoverable Rein instruction value until this first dispatch.
            sqlx::query("UPDATE local_sessions SET instructions=? WHERE id=?")
                .bind(serde_json::to_string(&instructions)?)
                .bind(&session_id)
                .execute(&mut *tx)
                .await?;
        }
        if reset_backend {
            sqlx::query("UPDATE local_sessions SET config_hash=?,acp_id=NULL,blocked=0 WHERE id=?")
                .bind(&configuration)
                .bind(&session_id)
                .execute(&mut *tx)
                .await?;
        }
        if existing.is_some() && saved_context.is_none() && chat_context.is_some() {
            sqlx::query("UPDATE local_sessions SET chat_context=? WHERE id=?")
                .bind(&chat_context)
                .bind(&session_id)
                .execute(&mut *tx)
                .await?;
        }
        sqlx::query("INSERT INTO local_runs(id,request_id,agent_id,session_id,prompt,snapshot) VALUES(?,?,?,?,?,?)").bind(&run.run_id).bind(request_id).bind(&agent_id).bind(&session_id).bind(&prompt).bind(serde_json::to_string(&run)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO acp_session_config (session_id,desired) VALUES(?,?) ON CONFLICT(session_id) DO UPDATE SET desired=excluded.desired, revision=acp_session_config.revision+CASE WHEN desired<>excluded.desired THEN 1 ELSE 0 END")
            .bind(&run.session_id).bind(serde_json::to_string(&desired)?).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO acp_attempts (id,run_id,session_id,requested_config,state) VALUES(?,?,?,?,?)")
            .bind(&run.attempt_id).bind(&run.run_id).bind(&run.session_id).bind(serde_json::to_string(&run.requested_config)?).bind(&run.state).execute(&mut *tx).await?;
        if let Some(spec_id) = context
            .chat_context
            .as_ref()
            .and_then(|scope| scope.spec_id.as_deref())
        {
            sqlx::query(
                "INSERT INTO local_spec_chat_heads(spec_id,run_id) VALUES(?,?)
                 ON CONFLICT(spec_id) DO UPDATE SET run_id=excluded.run_id",
            )
            .bind(spec_id)
            .bind(&run.run_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        self.touch();
        let initial = run.clone();
        let memory_turn = match (&config.memory, context.memory_prompt) {
            (Some(MemoryConfig::Openviking { base_path, .. }), Some(text)) => Some(
                self.schedule_memory_turn(
                    &run,
                    base_path.clone(),
                    text,
                    config.openviking_peer_id(),
                )
                .await,
            ),
            _ => None,
        };
        let lease = pb::RunLease {
            run: Some(pb::Run {
                id: run.run_id.clone(),
                attempt_id: run.attempt_id.clone(),
                agent_id: agent_id.clone(),
                session_id,
            }),
            prompt,
        };
        let mut active = self.active.lock().await;
        active.insert(
            run.run_id.clone(),
            Active {
                agent: agent_id,
                control: control.clone(),
                task: None,
                token,
                context: agent_context,
            },
        );
        let runtime = self.clone();
        let id = run.run_id.clone();
        let task = tokio::spawn(async move {
            let _permit = permit;
            if let Err(error) = runtime.execute(&mut run, backend, control, lease).await {
                eprintln!("reind: persistence/execution failure: {error:#}");
                run.state = "failed".into();
                run.error = Some(format!("{error:#}"));
                let _ = runtime.save_run(&mut run).await;
                let _ = sqlx::query("UPDATE local_sessions SET blocked=1 WHERE id=?")
                    .bind(&run.session_id)
                    .execute(&runtime.store.pool)
                    .await;
            } else if run.state == "completed"
                && let Some(turn) = memory_turn
            {
                let _ = turn.send(());
            }
            runtime.active.lock().await.remove(&run.run_id);
            runtime.touch();
        });
        active.get_mut(&id).unwrap().task = Some(task);
        Ok(initial)
    }
    async fn save_run(&self, run: &mut LocalRun) -> Result<()> {
        stamp_finished(run)?;
        sqlx::query("UPDATE local_runs SET snapshot=json_set(?, '$.cancel_requested', json(CASE WHEN json_extract(snapshot,'$.cancel_requested') THEN 'true' ELSE 'false' END)),version=version+1 WHERE id=?")
            .bind(serde_json::to_string(run)?)
            .bind(&run.run_id)
            .execute(&self.store.pool)
            .await?;
        self.touch();
        Ok(())
    }
    async fn execute(
        &self,
        run: &mut LocalRun,
        backend: AcpRuntime,
        control: ControlHandle,
        lease: pb::RunLease,
    ) -> Result<()> {
        const DELTA_FLUSH_INTERVAL: Duration = Duration::from_millis(120);
        const DELTA_MAX_BYTES: usize = 32 * 1024;
        let (tx, mut rx) = mpsc::channel(64);
        let execute = backend.execute(&lease, tx);
        tokio::pin!(execute);
        let mut open = true;
        let mut persisted = true;
        let mut failure = None;
        let mut stopped = false;
        let mut persisted_seq: u64 = 0;
        let mut pending_delta: Option<pb::ExecutionEvent> = None;
        let flush_timer = tokio::time::sleep(Duration::from_secs(86400));
        tokio::pin!(flush_timer);

        let result = loop {
            tokio::select! {
                _ = &mut flush_timer, if pending_delta.is_some() => {
                    if let Some(mut delta) = pending_delta.take() {
                        persisted_seq += 1;
                        delta.sequence = persisted_seq;
                        if persisted && let Err(error) = self.record(run, delta, &control).await {
                            persisted = false; failure = Some(error); control.cancel();
                        }
                    }
                },
                event = rx.recv(), if open => match event {
                    Some(mut event) => {
                        if let Some(execution_event::Payload::Result(result)) = &event.payload {
                            stopped = result.execution_stopped;
                        }
                        if can_coalesce_delta(pending_delta.as_ref(), &event, DELTA_MAX_BYTES) {
                            merge_delta(pending_delta.as_mut().unwrap(), event);
                            continue;
                        }
                        if let Some(mut delta) = pending_delta.take() {
                            persisted_seq += 1;
                            delta.sequence = persisted_seq;
                            if persisted && let Err(error) = self.record(run, delta, &control).await {
                                persisted = false; failure = Some(error); control.cancel();
                            }
                        }
                        if is_streaming_delta(&event) {
                            pending_delta = Some(event);
                            flush_timer.as_mut().reset(tokio::time::Instant::now() + DELTA_FLUSH_INTERVAL);
                        } else {
                            persisted_seq += 1;
                            event.sequence = persisted_seq;
                            if persisted && let Err(error) = self.record(run, event, &control).await {
                                persisted = false; failure = Some(error); control.cancel();
                            }
                        }
                    },
                    None => open = false,
                },
                result = &mut execute => {
                    while let Ok(mut event) = rx.try_recv() {
                        if let Some(execution_event::Payload::Result(result)) = &event.payload {
                            stopped = result.execution_stopped;
                        }
                        if can_coalesce_delta(pending_delta.as_ref(), &event, DELTA_MAX_BYTES) {
                            merge_delta(pending_delta.as_mut().unwrap(), event);
                            continue;
                        }
                        if let Some(mut delta) = pending_delta.take() {
                            persisted_seq += 1;
                            delta.sequence = persisted_seq;
                            if persisted && let Err(error) = self.record(run, delta, &control).await {
                                persisted = false; failure = Some(error); control.cancel();
                            }
                        }
                        if is_streaming_delta(&event) {
                            pending_delta = Some(event);
                        } else {
                            persisted_seq += 1;
                            event.sequence = persisted_seq;
                            if persisted && let Err(error) = self.record(run, event, &control).await {
                                persisted = false; failure = Some(error); control.cancel();
                            }
                        }
                    }
                    if let Some(mut delta) = pending_delta.take() {
                        persisted_seq += 1;
                        delta.sequence = persisted_seq;
                        if persisted && let Err(error) = self.record(run, delta, &control).await {
                            failure = Some(error); control.cancel();
                        }
                    }
                    break result;
                }
            }
        };
        run.acp_session_id = control.session_id();
        if let Err(error) = result {
            run.state = "failed".into();
            run.error = Some(format!("{error:#}"));
        }
        if !terminal(&run.state) {
            run.state = "failed".into();
            run.error = Some("execution ended without a terminal result".into());
        }
        sqlx::query("UPDATE local_sessions SET acp_id=?,blocked=? WHERE id=?")
            .bind(&run.acp_session_id)
            .bind(!stopped)
            .bind(&run.session_id)
            .execute(&self.store.pool)
            .await?;
        if let Some(error) = failure {
            return Err(error);
        }
        self.save_run(run).await
    }
    async fn record(
        &self,
        run: &mut LocalRun,
        event: pb::ExecutionEvent,
        control: &ControlHandle,
    ) -> Result<()> {
        crate::execution::log_execution_event(&event);
        let event = crate::execution::local_event(event);
        if matches!(event.event["type"].as_str(), Some("state" | "result")) {
            run.state = event.event["state"]
                .as_str()
                .context("state missing")?
                .into();
        }
        if event.event["type"] == "error" {
            run.error = event.event["message"].as_str().map(String::from);
        }
        if event.event["type"] == "usage" {
            let usage = run.usage.get_or_insert_with(Default::default);
            if let Some(model) = event.event["model"].as_str().filter(|m| !m.is_empty()) {
                usage.model = model.to_owned();
            }
            usage.input_tokens += event.event["input_tokens"].as_u64().unwrap_or(0);
            usage.output_tokens += event.event["output_tokens"].as_u64().unwrap_or(0);
            usage.cache_read_tokens += event.event["cache_read_tokens"].as_u64().unwrap_or(0);
            usage.cache_write_tokens += event.event["cache_write_tokens"].as_u64().unwrap_or(0);
        }
        if event.event["type"] == "text"
            && event.event["complete"] == true
            && event.event["reasoning"] != true
            && let (Some(item), Some(text)) = (
                event.event["item_id"].as_str(),
                event.event["text"].as_str(),
            )
        {
            let names = if text.contains('@') {
                crate::chat::mention_names(text)
            } else {
                vec![]
            };
            if names.is_empty() {
                run.mentions.remove(item);
            } else {
                run.mentions.insert(item.into(), names);
            }
        }
        stamp_finished(run)?;
        run.last_sequence = event.sequence;
        run.acp_session_id = control.session_id();
        let mut tx = self.store.pool.begin().await?;
        sqlx::query("INSERT INTO local_events VALUES(?,?,?)")
            .bind(&run.run_id)
            .bind(event.sequence as i64)
            .bind(serde_json::to_string(&event)?)
            .execute(&mut *tx)
            .await?;
        if event.event["type"] == "turn_started" {
            let turn = &event.event["turn"];
            run.requested_config = turn["requested_config"].clone();
            sqlx::query("INSERT INTO acp_turns(id,attempt_id,prompt,requested_config,state) VALUES(?,?,?,?,?)")
                .bind(turn["id"].as_str()).bind(&run.attempt_id).bind(turn["prompt"].as_str()).bind(serde_json::to_string(&turn["requested_config"])?).bind("running").execute(&mut *tx).await?;
            if let Some(id) = turn["instruction_id"].as_str() {
                sqlx::query("UPDATE acp_queued_prompts SET state='dispatched' WHERE id=?")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query(
                    "UPDATE local_commands SET ack=json_set(ack,'$.state','COMMAND_ACK_STATE_APPLIED') WHERE id=?",
                )
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
        }
        if event.event["type"] == "turn_finished" {
            let turn = &event.event["turn"];
            sqlx::query("UPDATE acp_turns SET state=? WHERE id=?")
                .bind(turn["state"].as_str())
                .bind(turn["id"].as_str())
                .execute(&mut *tx)
                .await?;
            if let Some(id) = turn["instruction_id"].as_str() {
                sqlx::query("UPDATE acp_queued_prompts SET state=? WHERE id=?")
                    .bind(turn["state"].as_str())
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        if event.event["type"] == "capabilities" {
            sqlx::query("INSERT INTO acp_agent_capabilities(agent_id,initialized) SELECT agent_id,? FROM local_runs WHERE id=? ON CONFLICT(agent_id) DO UPDATE SET initialized=excluded.initialized, probed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')")
                .bind(serde_json::to_string(&event.event["capabilities"])?).bind(&run.run_id).execute(&mut *tx).await?;
        }
        if event.event["type"] == "configuration_baseline" {
            sqlx::query("UPDATE acp_session_config SET baseline=? WHERE session_id=?")
                .bind(serde_json::to_string(&event.event["options"])?)
                .bind(&run.session_id)
                .execute(&mut *tx)
                .await?;
        }
        if event.event["type"] == "configuration" {
            run.effective_config = event.event["options"].clone();
            let config = serde_json::to_string(&run.effective_config)?;
            sqlx::query(
                "UPDATE acp_session_config SET effective=?,revision=revision+1 WHERE session_id=?",
            )
            .bind(&config)
            .bind(&run.session_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE acp_attempts SET effective_config=? WHERE id=?")
                .bind(&config)
                .bind(&run.attempt_id)
                .execute(&mut *tx)
                .await?;
            sqlx::query(
                "UPDATE acp_turns SET effective_config=? WHERE attempt_id=? AND state='running'",
            )
            .bind(&config)
            .bind(&run.attempt_id)
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE acp_agent_capabilities SET session_options=? WHERE agent_id=(SELECT agent_id FROM local_runs WHERE id=?)").bind(config).bind(&run.run_id).execute(&mut *tx).await?;
        }
        sqlx::query("UPDATE acp_attempts SET state=? WHERE id=?")
            .bind(&run.state)
            .bind(&run.attempt_id)
            .execute(&mut *tx)
            .await?;
        if event.event["type"] == "result" {
            sqlx::query("UPDATE acp_queued_prompts SET state='interrupted' WHERE run_id=? AND state IN ('queued','dispatched')").bind(&run.run_id).execute(&mut *tx).await?;
            sqlx::query("UPDATE local_sessions SET acp_id=?,blocked=? WHERE id=?")
                .bind(&run.acp_session_id)
                .bind(event.event["execution_stopped"] != true)
                .bind(&run.session_id)
                .execute(&mut *tx)
                .await?;
        }
        // Preserve cancel intent written by a concurrent control request.
        let cancelled: bool = sqlx::query_scalar(
            "SELECT json_extract(snapshot,'$.cancel_requested') FROM local_runs WHERE id=?",
        )
        .bind(&run.run_id)
        .fetch_one(&mut *tx)
        .await?;
        run.cancel_requested |= cancelled;
        sqlx::query("UPDATE local_runs SET snapshot=?,version=version+1 WHERE id=?")
            .bind(serde_json::to_string(run)?)
            .bind(&run.run_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.touch();
        Ok(())
    }
    pub async fn get(&self, id: &str, events_after: u64) -> Result<RunRecord> {
        let row = sqlx::query("SELECT * FROM local_runs WHERE id=?")
            .bind(id)
            .fetch_optional(&self.store.pool)
            .await?
            .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "run not found"))?;
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM local_events WHERE run_id=? AND sequence>? ORDER BY sequence",
        )
        .bind(id)
        .bind(events_after as i64)
        .fetch_all(&self.store.pool)
        .await?;
        let acks: Vec<String> =
            sqlx::query_scalar("SELECT ack FROM local_commands WHERE run_id=? ORDER BY rowid")
                .bind(id)
                .fetch_all(&self.store.pool)
                .await?;
        Ok(RunRecord {
            run: serde_json::from_str(row.get("snapshot"))?,
            agent_id: row.get("agent_id"),
            prompt: row.get("prompt"),
            created_at: row.get("created_at"),
            version: row.get::<i64, _>("version").to_string(),
            events: events
                .iter()
                .map(|e| serde_json::from_str(e))
                .collect::<Result<_, _>>()?,
            command_acks: acks
                .iter()
                .map(|e| serde_json::from_str(e))
                .collect::<Result<_, _>>()?,
        })
    }
    pub async fn followup_ready(&self, id: &str) -> Result<bool> {
        let (agent, state): (String, String) = sqlx::query_as(
            "SELECT agent_id,json_extract(snapshot,'$.state') FROM local_runs WHERE id=?",
        )
        .bind(id)
        .fetch_one(&self.store.pool)
        .await?;
        Ok(terminal(&state) && self.ensure_idle(&agent).await.is_ok())
    }
    pub(crate) async fn session_list(
        &self,
        agent: &str,
        view: &crate::output::View,
    ) -> Result<Value> {
        const SCOPE:&str="FROM local_runs r LEFT JOIN local_sessions s ON s.id=r.session_id
             WHERE r.agent_id=?1 AND (s.chat_context IS NULL OR json_extract(s.chat_context,'$.spec_id') IS NOT NULL)
             AND NOT EXISTS (SELECT 1 FROM group_agent_sessions g WHERE g.session_id=r.session_id)
             AND NOT EXISTS (SELECT 1 FROM local_chat_forks WHERE id=r.session_id)";
        if view.counting() {
            let total: i64 =
                sqlx::query_scalar(&format!("SELECT COUNT(DISTINCT r.session_id) {SCOPE}"))
                    .bind(agent)
                    .fetch_one(&self.store.pool)
                    .await?;
            return Ok(json!({"total":total}));
        }
        let rows = sqlx::query(&format!(
            "SELECT r.rowid AS position,r.session_id,r.created_at,
                CASE WHEN ?2 THEN r.prompt ELSE substr(r.prompt,1,121) END AS prompt,
                CASE WHEN ?2 THEN s.chat_context END AS context,
                json_extract(s.instructions,'$.project_id') IS NOT NULL AS project_session
             {SCOPE} GROUP BY r.session_id HAVING r.rowid=MIN(r.rowid) AND MIN(r.rowid)<?3
             ORDER BY MIN(r.rowid) DESC LIMIT ?4"
        ))
        .bind(agent)
        .bind(!view.brief)
        .bind(view.before()?)
        .bind(view.fetch_limit())
        .fetch_all(&self.store.pool)
        .await?;
        let mut sessions = Vec::new();
        for row in rows {
            let context = row
                .get::<Option<String>, _>("context")
                .map(|s| serde_json::from_str::<ChatContext>(&s))
                .transpose()?;
            sessions.push(json!({"_position":row.get::<i64,_>("position"),"id":row.get::<String,_>("session_id"),
                "agent_id":agent,"created_at":row.get::<String,_>("created_at"),"context":context,
                "prompt":row.get::<String,_>("prompt"),"project_session":row.get::<bool,_>("project_session")}));
        }
        Ok(json!({"sessions":sessions}))
    }
    pub async fn history(&self, agent: &str, session: &str, before: &str) -> Result<Value> {
        self.chat_history(agent, session, before, None).await
    }

    pub(crate) async fn chat_history(
        &self,
        agent: &str,
        session: &str,
        before: &str,
        context: Option<&ChatContext>,
    ) -> Result<Value> {
        let _guard = self.operations.lock().await;
        let sessions = sqlx::query(
            "SELECT r.session_id,r.prompt,r.created_at,r.agent_id,s.chat_context,
                    json_extract(s.instructions,'$.project_id') IS NOT NULL AS project_session
             FROM local_runs r LEFT JOIN local_sessions s ON s.id=r.session_id
             WHERE NOT EXISTS (SELECT 1 FROM group_agent_sessions g WHERE g.session_id=r.session_id)
             AND ((?1 IS NULL AND r.agent_id=?2 AND (s.chat_context IS NULL OR json_extract(s.chat_context,'$.spec_id') IS NOT NULL)) OR (
                s.chat_context IS NOT NULL AND
                COALESCE(json_extract(s.chat_context,'$.spec_id'),json_extract(s.chat_context,'$.requirement_id'))=?1
                AND json_extract(s.chat_context,'$.project_id')=?3
                AND json_extract(s.chat_context,'$.spec_id') IS ?4
             )) AND NOT EXISTS (SELECT 1 FROM local_chat_forks WHERE id=r.session_id)
             GROUP BY r.session_id HAVING r.rowid=MIN(r.rowid) ORDER BY MIN(r.rowid) DESC",
        )
        .bind(context.map(ChatContext::scope_id))
        .bind(agent)
        .bind(context.map(|context| &context.project_id))
        .bind(context.and_then(|context| context.spec_id.as_deref()))
        .fetch_all(&self.store.pool)
        .await?;
        let session = if context.is_none()
            && (session.is_empty() || self.session_was_deleted(session).await?)
        {
            sessions
                .first()
                .map(|row| row.get::<String, _>("session_id"))
                .unwrap_or_default()
        } else {
            session.into()
        };
        let before = if before.is_empty() {
            i64::MAX
        } else {
            before.parse::<i64>().context("invalid history cursor")?
        };
        let owner = if context.is_some() {
            sessions
                .iter()
                .find(|row| row.get::<String, _>("session_id") == session)
                .map(|row| row.get::<String, _>("agent_id"))
        } else {
            Some(agent.into())
        };
        let rows = if let Some(owner) = owner {
            sqlx::query("SELECT rowid,id FROM local_runs WHERE agent_id=? AND session_id=? AND rowid<?
                AND NOT EXISTS (SELECT 1 FROM group_agent_sessions g WHERE g.session_id=local_runs.session_id)
                ORDER BY rowid DESC LIMIT 21")
                .bind(owner).bind(&session).bind(before).fetch_all(&self.store.pool).await?
        } else {
            Vec::new()
        };
        let more = rows.len() > 20;
        let mut records = Vec::new();
        for row in rows.iter().take(20) {
            records.push(self.get(row.get("id"), 0).await?);
        }
        let sessions: Vec<_> = sessions
            .iter()
            .map(|row| -> Result<Value> {
                let context = row
                    .get::<Option<String>, _>("chat_context")
                    .map(|value| serde_json::from_str::<ChatContext>(&value))
                    .transpose()?;
                Ok(json!({
                    "id": row.get::<String, _>("session_id"),
                    "prompt": row.get::<String, _>("prompt"),
                    "created_at": row.get::<String, _>("created_at"),
                    "agent_id": row.get::<String, _>("agent_id"),
                    "project_session": row.get::<bool, _>("project_session"),
                    "context": context,
                }))
            })
            .collect::<Result<_>>()?;
        Ok(json!({
            "runs": records,
            "sessions": sessions,
            "session_id": session,
            "context": context,
            "next_cursor": if more { rows[19].get::<i64, _>("rowid").to_string() } else { String::new() },
            "stream_cursor": "local",
        }))
    }

    pub(crate) async fn scoped_session_agent(
        &self,
        context: &ChatContext,
        session: &str,
    ) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT agent_id FROM local_sessions WHERE id=?
               AND json_extract(chat_context,'$.project_id')=?
               AND json_extract(chat_context,'$.requirement_id')=?
               AND json_extract(chat_context,'$.spec_id') IS ?",
        )
        .bind(session)
        .bind(&context.project_id)
        .bind(&context.requirement_id)
        .bind(&context.spec_id)
        .fetch_optional(&self.store.pool)
        .await?)
    }
    pub async fn command(
        &self,
        id: &str,
        attempt_id: String,
        command_id: String,
        payload: pb::control_command::Payload,
    ) -> Result<Value> {
        let _guard = self.operations.lock().await;
        ensure!(
            Uuid::parse_str(&command_id).is_ok(),
            "command_id must be a UUID"
        );
        let command = pb::ControlCommand {
            command_id: command_id.clone(),
            attempt: Some(pb::AttemptRef {
                run_id: id.into(),
                attempt_id,
            }),
            payload: Some(payload),
        };
        let fingerprint = format!("{:x}", Sha256::digest(serde_json::to_vec(&command)?));
        if let Some(row) = sqlx::query("SELECT payload,ack FROM local_commands WHERE id=?")
            .bind(&command_id)
            .fetch_optional(&self.store.pool)
            .await?
        {
            ensure!(
                row.get::<String, _>("payload") == fingerprint,
                "command_id reused with different content"
            );
            return Ok(serde_json::from_str(row.get("ack"))?);
        }
        let control = self
            .active
            .lock()
            .await
            .get(id)
            .context("execution is no longer active")?
            .control
            .clone();
        let queued = if let Some(pb::control_command::Payload::Instruction(instruction)) =
            &command.payload
        {
            let (agent, session): (String, String) =
                sqlx::query_as("SELECT agent_id,session_id FROM local_runs WHERE id=?")
                    .bind(id)
                    .fetch_one(&self.store.pool)
                    .await?;
            let agent = self.agents.get(&agent)?;
            let mut config = ConfigOverrides {
                model: agent.model,
                thought_level: agent.reasoning_effort,
                mode: agent.mode,
                options: agent.config_options,
            };
            let desired = self.session_config(&session).await?;
            config.overlay(serde_json::from_value(desired["desired"].clone())?);
            Some((session, instruction.clone(), config))
        } else {
            None
        };
        let (ack, ready) = if let Some((_, _, config)) = &queued {
            let (ack, ready) = control.enqueue(&command, config.clone())?;
            (ack, Some(ready))
        } else {
            (control.command(&command)?, None)
        };
        let mut value = json!({ "commandId":ack.command_id, "state":ack.state().as_str_name(), "errorCode":ack.error_code });
        if let Some(pb::control_command::Payload::Instruction(instruction)) = &command.payload {
            value["instruction"] = json!(instruction.instruction);
            value["createdAt"] = json!(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)?
                    .as_millis() as u64
            );
        }
        let mut transaction = self.store.pool.begin().await?;
        sqlx::query("INSERT INTO local_commands VALUES(?,?,?,?)")
            .bind(&command_id)
            .bind(id)
            .bind(fingerprint)
            .bind(serde_json::to_string(&value)?)
            .execute(&mut *transaction)
            .await?;
        if let Some((session, instruction, config)) = &queued {
            sqlx::query("INSERT INTO acp_queued_prompts(id,session_id,run_id,prompt,config_snapshot,interrupt) VALUES(?,?,?,?,?,?)")
                .bind(&command_id).bind(session).bind(id).bind(&instruction.instruction).bind(serde_json::to_string(config)?).bind(instruction.interrupt).execute(&mut *transaction).await?;
        }
        transaction.commit().await?;
        if let Some((_, instruction, _)) = queued
            && instruction.interrupt
        {
            control.interrupt_turn();
        }
        if let Some(ready) = ready {
            let _ = ready.send(());
        }
        if matches!(
            command.payload,
            Some(pb::control_command::Payload::Cancel(_))
        ) {
            sqlx::query("UPDATE local_runs SET snapshot=json_set(snapshot,'$.cancel_requested',json('true')),version=version+1 WHERE id=?").bind(id).execute(&self.store.pool).await?;
        } else if matches!(
            command.payload,
            Some(pb::control_command::Payload::Instruction(_))
        ) {
            sqlx::query("UPDATE local_runs SET version=version+1 WHERE id=?")
                .bind(id)
                .execute(&self.store.pool)
                .await?;
        }
        self.touch();
        Ok(value)
    }
    pub async fn shutdown(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let _guard = self.operations.lock().await;
        let tasks: Vec<_> = self
            .active
            .lock()
            .await
            .values_mut()
            .filter_map(|a| {
                a.control.cancel();
                a.task.take()
            })
            .collect();
        for task in tasks {
            let _ = task.await;
        }
        self.acp_pool.shutdown().await;
        let uploads = std::mem::take(&mut *self.memory_uploads.lock().await);
        for upload in uploads.into_values() {
            let _ = upload.await;
        }
    }
    pub fn projects(&self) -> Result<Vec<Project>> {
        let pending = self.pending_deletions.read().unwrap();
        let mut projects = self.project_files()?;
        projects.retain(|project| {
            !pending
                .iter()
                .any(|(kind, id)| kind == "project" && id == &project.id)
        });
        for project in &mut projects {
            project.requirements.retain(|requirement| {
                !pending
                    .iter()
                    .any(|(kind, id)| kind == "requirement" && id == &requirement.id)
            });
        }
        Ok(projects)
    }

    fn project_files(&self) -> Result<Vec<Project>> {
        let mut projects = Vec::new();
        for entry in fs::read_dir(self.directory.join("projects"))? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") {
                let project: Project = crate::agents::read_json(&path)?;
                ensure!(
                    path.file_stem().and_then(|s| s.to_str()) == Some(&project.id),
                    "project filename must match id"
                );
                projects.push(project);
            }
        }
        projects.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(projects)
    }
    pub(crate) fn requirement(&self, id: &str) -> Result<(Project, Requirement)> {
        let (project, index) = self.requirement_location(id)?;
        let requirement = project.requirements[index].clone();
        Ok((project, requirement))
    }

    fn requirement_location(&self, id: &str) -> Result<(Project, usize)> {
        let mut matches = self.projects()?.into_iter().filter_map(|project| {
            let index = project.requirements.iter().position(|r| r.id == id)?;
            Some((project, index))
        });
        let found = matches
            .next()
            .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "requirement not found"))?;
        ensure!(
            matches.next().is_none(),
            "requirement id is ambiguous across projects"
        );
        Ok(found)
    }

    pub(crate) async fn create_requirement(
        &self,
        project_id: String,
        title: String,
        description: String,
    ) -> Result<serde_json::Value> {
        let _guard = self.operations.lock().await;
        let mut project = self
            .projects()?
            .into_iter()
            .find(|p| p.id == project_id)
            .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "project not found"))?;
        let requirement = Requirement {
            id: Uuid::new_v4().to_string(),
            title: title.trim().into(),
            description,
        };
        let index = project.requirements.len();
        project.requirements.push(requirement);
        self.persist_requirement(&project, index)
    }

    pub(crate) async fn update_requirement(
        &self,
        id: &str,
        bound_project: Option<&str>,
        title: Option<String>,
        description: Option<String>,
    ) -> Result<serde_json::Value> {
        ensure!(
            title.is_some() || description.is_some(),
            "provide title or description"
        );
        let _guard = self.operations.lock().await;
        let (mut project, index) = self.requirement_location(id)?;
        if bound_project.is_some_and(|bound| bound != project.id) {
            return Err(crate::agent_access::error(
                "NOT_FOUND",
                "requirement not found",
            ));
        }
        let requirement = &mut project.requirements[index];
        if let Some(title) = title {
            requirement.title = title.trim().into();
        }
        if let Some(description) = description {
            requirement.description = description;
        }
        self.persist_requirement(&project, index)
    }

    fn persist_requirement(&self, project: &Project, index: usize) -> Result<serde_json::Value> {
        let requirement = &project.requirements[index];
        Self::validate_requirement(project, requirement)?;
        self.write_project(project)?;
        self.touch();
        Ok(serde_json::json!({"project_id":project.id,"requirement":requirement}))
    }

    fn validate_requirement(project: &Project, requirement: &Requirement) -> Result<()> {
        ensure!(
            !requirement.title.trim().is_empty()
                && requirement.title.len() <= 240
                && requirement.description.len() <= 12000
                && Uuid::parse_str(&requirement.id).is_ok(),
            "invalid requirement"
        );
        if project
            .requirements
            .iter()
            .any(|r| r.id != requirement.id && r.title == requirement.title)
        {
            return Err(crate::agent_access::error(
                "CONFLICT",
                "requirement title already exists in this project",
            ));
        }
        Ok(())
    }

    pub async fn save_project(
        &self,
        mut project: Project,
        previous: Option<Project>,
    ) -> Result<Project> {
        let _guard = self.operations.lock().await;
        let projects = self.projects()?;
        let current = projects.iter().find(|p| p.id == project.id);
        // A project edit compares only project fields. Restore requirements from
        // the locked file, even when a CLI caller read an older project earlier.
        let mut previous = previous;
        if let (Some(current), Some(before)) = (current, previous.as_mut()) {
            before.requirements.clone_from(&current.requirements);
            project.requirements.clone_from(&current.requirements);
        } else {
            ensure!(
                project.requirements.is_empty(),
                "create requirements separately"
            );
        }
        ensure!(
            current == previous.as_ref(),
            "project changed on disk; reload before saving"
        );
        ensure!(
            Uuid::parse_str(&project.id).is_ok(),
            "project id must be a UUID"
        );
        ensure!(
            !project.name.trim().is_empty()
                && project.name.len() <= 240
                && project.description.len() <= 12000,
            "invalid project name or description"
        );
        ensure!(
            !projects
                .iter()
                .any(|p| p.id != project.id && p.name == project.name),
            "project name already exists"
        );
        ensure!(
            project.custom_instructions.encode_utf16().count() <= 4000,
            "自定义指令不能超过 4000 字符。"
        );
        if project.custom_instructions.trim().is_empty() {
            project.custom_instructions.clear();
        }
        let mut directories = std::collections::HashSet::new();
        for directory in &project.directories {
            ensure!(
                directory.is_absolute() && directory.is_dir(),
                "working directory must be an existing absolute directory: {}",
                directory.display()
            );
            ensure!(
                directories.insert(directory),
                "duplicate working directory: {}",
                directory.display()
            );
        }
        if project.preferred_directory.is_none() {
            project.preferred_directory = project.directories.first().cloned();
        }
        ensure!(
            project
                .preferred_directory
                .as_ref()
                .is_none_or(|directory| project.directories.contains(directory)),
            "preferred directory must be one of the project working directories"
        );
        self.write_project(&project)?;
        self.touch();
        Ok(project)
    }

    // Called with operations locked, or before the runtime is published at startup.
    pub(crate) async fn finish_project_deletion(&self, kind: &str, id: &str) -> Result<()> {
        {
            let mut pending = self.pending_deletions.write().unwrap();
            if !pending.iter().any(|(k, i)| k == kind && i == id) {
                pending.push((kind.into(), id.into()));
            }
        }
        match kind {
            "requirement" => {
                if let Some(mut project) = self
                    .project_files()?
                    .into_iter()
                    .find(|project| project.requirements.iter().any(|req| req.id == id))
                {
                    project.requirements.retain(|req| req.id != id);
                    self.write_project(&project)?;
                }
            }
            "project" => {
                if let Some(project) = self
                    .project_files()?
                    .into_iter()
                    .find(|project| project.id == id)
                {
                    let directory = self.directory.join("projects");
                    fs::remove_file(directory.join(format!("{}.json", project.id)))?;
                    fs::File::open(directory)?.sync_all()?;
                }
            }
            _ => anyhow::bail!("unknown pending deletion kind"),
        }
        sqlx::query("DELETE FROM pending_project_deletions WHERE kind=? AND id=?")
            .bind(kind)
            .bind(id)
            .execute(&self.store.pool)
            .await?;
        self.pending_deletions
            .write()
            .unwrap()
            .retain(|(k, i)| k != kind || i != id);
        self.touch();
        Ok(())
    }

    pub(crate) async fn prune_history(&self, days: u32) -> Result<Value> {
        ensure!(
            (1..=3650).contains(&days),
            "retention days must be between 1 and 3650"
        );
        let cutoff = format!("-{days} days");
        let mut tx = self.store.pool.begin().await?;
        let deleted_events = sqlx::query(
            "DELETE FROM local_events WHERE run_id IN (
                 SELECT id FROM local_runs
                 WHERE json_extract(snapshot,'$.state') IN ('completed','failed','cancelled')
                   AND datetime(created_at) < datetime('now', ?)
             )",
        )
        .bind(&cutoff)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let _ = sqlx::query(
            "DELETE FROM local_commands WHERE run_id IN (
                 SELECT id FROM local_runs
                 WHERE json_extract(snapshot,'$.state') IN ('completed','failed','cancelled')
                   AND datetime(created_at) < datetime('now', ?)
             )",
        )
        .bind(&cutoff)
        .execute(&mut *tx)
        .await?;
        let deleted_runs = sqlx::query(
            "DELETE FROM local_runs
             WHERE json_extract(snapshot,'$.state') IN ('completed','failed','cancelled')
               AND datetime(created_at) < datetime('now', ?)",
        )
        .bind(&cutoff)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        let deleted_audit =
            sqlx::query("DELETE FROM agent_audit WHERE datetime(created_at) < datetime('now', ?)")
                .bind(&cutoff)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        tx.commit().await?;
        let log_rotated = crate::rotate_daemon_log(&self.directory).unwrap_or(false);
        Ok(json!({
            "days": days,
            "deleted_runs": deleted_runs,
            "deleted_events": deleted_events,
            "deleted_audit": deleted_audit,
            "log_rotated": log_rotated,
        }))
    }

    pub(crate) fn maintenance_info(&self) -> Value {
        let db_size = fs::metadata(self.directory.join("reind.sqlite"))
            .map(|m| m.len())
            .unwrap_or(0);
        let log_size = fs::metadata(self.directory.join("daemon.log"))
            .map(|m| m.len())
            .unwrap_or(0);
        json!({
            "data_dir": self.directory,
            "db_size_bytes": db_size,
            "log_size_bytes": log_size,
        })
    }

    fn write_project(&self, project: &Project) -> Result<()> {
        crate::agents::write_json(
            &self
                .directory
                .join("projects")
                .join(format!("{}.json", project.id)),
            project,
        )
    }
}
fn stamp_finished(run: &mut LocalRun) -> Result<()> {
    if terminal(&run.state) && run.finished_at.is_none() {
        run.finished_at = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as u64,
        );
    }
    Ok(())
}

pub fn terminal(state: &str) -> bool {
    matches!(state, "completed" | "failed" | "cancelled")
}

pub(crate) fn is_streaming_delta(event: &pb::ExecutionEvent) -> bool {
    matches!(
        &event.payload,
        Some(execution_event::Payload::Text(text)) if !text.complete
    )
}

pub(crate) fn can_coalesce_delta(
    pending: Option<&pb::ExecutionEvent>,
    incoming: &pb::ExecutionEvent,
    max_bytes: usize,
) -> bool {
    let Some(pending) = pending else {
        return false;
    };
    if pending.attempt != incoming.attempt {
        return false;
    }
    match (&pending.payload, &incoming.payload) {
        (
            Some(execution_event::Payload::Text(prev)),
            Some(execution_event::Payload::Text(next)),
        ) => {
            !prev.complete
                && !next.complete
                && prev.item_id == next.item_id
                && prev.reasoning == next.reasoning
                && prev.text.len() + next.text.len() <= max_bytes
        }
        _ => false,
    }
}

pub(crate) fn merge_delta(pending: &mut pb::ExecutionEvent, incoming: pb::ExecutionEvent) {
    if let (
        Some(execution_event::Payload::Text(prev)),
        Some(execution_event::Payload::Text(next)),
    ) = (&mut pending.payload, incoming.payload)
    {
        prev.text.push_str(&next.text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_event(
        run_id: &str,
        item_id: &str,
        text: &str,
        complete: bool,
        reasoning: bool,
    ) -> pb::ExecutionEvent {
        pb::ExecutionEvent {
            attempt: Some(pb::AttemptRef {
                run_id: run_id.into(),
                attempt_id: "attempt-1".into(),
            }),
            sequence: 1,
            payload: Some(execution_event::Payload::Text(pb::TextEvent {
                item_id: item_id.into(),
                text: text.into(),
                complete,
                reasoning,
            })),
        }
    }

    #[test]
    fn streaming_delta_coalesces_matching_chunks_and_flushes_boundaries() {
        let mut first = text_event("run-1", "msg-1", "hello", false, false);
        let second = text_event("run-1", "msg-1", " world", false, false);
        assert!(is_streaming_delta(&first));
        assert!(can_coalesce_delta(Some(&first), &second, 64));
        merge_delta(&mut first, second);
        let Some(execution_event::Payload::Text(merged)) = &first.payload else {
            panic!("expected text payload");
        };
        assert_eq!(merged.text, "hello world");

        let complete = text_event("run-1", "msg-1", "!", true, false);
        assert!(!is_streaming_delta(&complete));
        assert!(!can_coalesce_delta(Some(&first), &complete, 64));

        let reasoning = text_event("run-1", "msg-1", "think", false, true);
        assert!(!can_coalesce_delta(Some(&first), &reasoning, 64));

        let other_item = text_event("run-1", "msg-2", "next", false, false);
        assert!(!can_coalesce_delta(Some(&first), &other_item, 64));

        let other_run = text_event("run-2", "msg-1", "next", false, false);
        assert!(!can_coalesce_delta(Some(&first), &other_run, 64));

        let oversize = text_event("run-1", "msg-1", "0123456789", false, false);
        assert!(!can_coalesce_delta(Some(&first), &oversize, 16));
    }
}
