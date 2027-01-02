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
use std::{
    collections::HashMap,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::{
    sync::{Mutex, mpsc},
    task::JoinHandle,
};
use uuid::Uuid;

struct Active {
    agent: String,
    session_id: String,
    control: ControlHandle,
    task: Option<JoinHandle<()>>,
    token: String,
    quota_auth_scope: String,
    fingerprint: String,
    context: AgentContext,
}
#[derive(Clone)]
pub struct LocalRuntime {
    pub agents: AgentFiles,
    pub store: LocalStore,
    pub directory: PathBuf,
    pub(crate) execution: ExecutionManager,
    pub(crate) acp_pool: crate::acp::pool::SessionPool,
    pub(crate) probe_pool: crate::acp::pool::ProbePool,
    runtime_config: crate::RuntimeConfig,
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
    pub error_code: Option<String>,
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
    pub requirement_title: Option<String>,
    pub task_instructions: Option<String>,
    pub user_chat: bool,
    pub source_message_id: Option<String>,
    pub requirement_id: Option<String>,
    pub spec_id: Option<String>,
    pub task_id: Option<String>,
    pub role: RunRole,
    pub config: ConfigOverrides,
    pub session_config: Option<ConfigOverrides>,
    pub spec_revision: Option<String>,
    pub spec_turn: Option<crate::workflow::SpecTurn>,
    pub fail_fast_if_busy: bool,
    pub inbox_message_id: Option<String>,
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
    #[serde(default)]
    system: Option<String>,
    project_id: Option<String>,
    project: String,
    personalization: String,
}

impl SessionInstructions {
    fn new(project: Option<&Project>, config: &AgentConfig) -> Self {
        Self {
            system: None,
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

// Refresh model and thought_level catalogs from agent-type-defaults.json / capabilities
// without mutating execution history or spawning the native agent.
fn session_options(effective: &Value, capabilities: &Value, detached: bool) -> Value {
    let catalog = &capabilities["config_options"];
    if effective.as_array().is_none_or(Vec::is_empty) {
        return catalog.clone();
    }
    let mut available = effective.clone();
    let catalog_from_type_defaults = capabilities["catalog_source"] == "type_defaults";
    if (!detached && !catalog_from_type_defaults) || capabilities["stale"] != false {
        return available;
    }
    let Some(catalog_list) = catalog.as_array() else {
        return available;
    };
    let options = available.as_array_mut().unwrap();
    for category in ["model", "thought_level"] {
        let Some(fresh_option) = catalog_list
            .iter()
            .find(|option| option["category"] == category)
        else {
            continue;
        };
        if let Some(old) = options.iter_mut().find(|o| o["category"] == category) {
            let mut fresh = fresh_option.clone();
            let current = &old["currentValue"];
            let matches = |item: &Value| item["value"] == *current;
            if fresh_option["options"].as_array().is_some_and(|choices| {
                choices.iter().any(|choice| {
                    matches(choice)
                        || choice["options"]
                            .as_array()
                            .is_some_and(|group| group.iter().any(matches))
                })
            }) {
                fresh["currentValue"] = current.clone();
            }
            *old = fresh;
        } else {
            options.push(fresh_option.clone());
        }
    }
    available
}

impl LocalRuntime {
    pub async fn new(directory: PathBuf, store: LocalStore) -> Result<Self> {
        crate::agents::skills::prepare_source(&directory)?;
        let global = crate::GlobalConfig::load(&directory)?;
        for child in ["agents", "projects"] {
            let path = directory.join(child);
            fs::create_dir_all(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
        crate::acp::ledger::recover(&directory).await?;
        let (obs_tx, mut obs_rx) =
            tokio::sync::mpsc::unbounded_channel::<crate::acp::pool::BackgroundSessionEvent>();
        let obs_pool = store.pool.clone();
        let notify = tokio::sync::watch::channel(0).0;
        let obs_notify = notify.clone();
        tokio::spawn(async move {
            while let Some(ev) = obs_rx.recv().await {
                match ev {
                    crate::acp::pool::BackgroundSessionEvent::StateChanged {
                        session_key,
                        foreground,
                        stop_reason,
                        background,
                    } => {
                        let Some((_, sid)) = session_key.split_once(':') else {
                            continue;
                        };
                        let bg_state = background.state_name();
                        let bg_snap = background.items_json();
                        let _ = sqlx::query(
                            "INSERT INTO acp_session_state(session_id,foreground_state,stop_reason,background_state,background_snapshot,updated_at) VALUES(?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET foreground_state=excluded.foreground_state,stop_reason=COALESCE(excluded.stop_reason,acp_session_state.stop_reason),background_state=excluded.background_state,background_snapshot=excluded.background_snapshot,updated_at=excluded.updated_at",
                        )
                        .bind(sid)
                        .bind(foreground.as_str())
                        .bind(stop_reason.as_deref())
                        .bind(bg_state)
                        .bind(bg_snap.as_deref())
                        .execute(&obs_pool)
                        .await;
                        obs_notify.send_modify(|v| *v += 1);
                    }
                    crate::acp::pool::BackgroundSessionEvent::ConfigChanged {
                        session_key,
                        options,
                        generation,
                        observed_generation,
                        active,
                    } => {
                        let Some((_, sid)) = session_key.split_once(':') else {
                            continue;
                        };
                        // Check the worker generation after obtaining the SQLite writer lock.
                        // A notification from an ended turn must never overwrite a newer run.
                        if let Ok(mut tx) = obs_pool.begin_with("BEGIN IMMEDIATE").await
                            && generation.load(Ordering::Acquire) == observed_generation
                            && !active.load(Ordering::Acquire)
                            && let Ok(options) = serde_json::to_string(&options)
                            && sqlx::query("UPDATE acp_session_config SET effective=?,revision=revision+1 WHERE session_id=?")
                                .bind(options).bind(sid).execute(&mut *tx).await.is_ok()
                            && tx.commit().await.is_ok()
                        {
                            obs_notify.send_modify(|v| *v += 1);
                        }
                    }
                    crate::acp::pool::BackgroundSessionEvent::AutonomousTurnStarted {
                        session_key,
                        turn_id,
                    } => {
                        let Some((_, sid)) = session_key.split_once(':') else {
                            continue;
                        };
                        let attempt_id: Option<String> = sqlx::query_scalar(
                            "SELECT id FROM acp_attempts WHERE run_id IN (SELECT id FROM local_runs WHERE session_id=?) ORDER BY rowid DESC LIMIT 1",
                        )
                        .bind(sid)
                        .fetch_optional(&obs_pool)
                        .await
                        .ok()
                        .flatten();
                        let _ = sqlx::query(
                            "INSERT INTO acp_turns(id,attempt_id,session_id,prompt,requested_config,effective_config,state,origin,protocol_version,started_at) VALUES(?,?,?,'','{}',COALESCE((SELECT effective FROM acp_session_config WHERE session_id=?),'[]'),'running','autonomous',2,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
                        )
                        .bind(&turn_id)
                        .bind(attempt_id.as_deref().unwrap_or(""))
                        .bind(sid)
                        .bind(sid)
                        .execute(&obs_pool)
                        .await;
                        let _ = sqlx::query(
                            "INSERT INTO acp_session_state(session_id,protocol_version,foreground_state,active_turn_id,updated_at) VALUES(?,2,'running',?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET foreground_state='running',active_turn_id=excluded.active_turn_id,updated_at=excluded.updated_at",
                        )
                        .bind(sid)
                        .bind(&turn_id)
                        .execute(&obs_pool)
                        .await;
                        obs_notify.send_modify(|v| *v += 1);
                    }
                    crate::acp::pool::BackgroundSessionEvent::AutonomousTurnFinished {
                        session_key,
                        turn_id,
                        stop_reason,
                        usage,
                    } => {
                        let Some((_, sid)) = session_key.split_once(':') else {
                            continue;
                        };
                        let state = match stop_reason.as_deref() {
                            Some("cancelled") => "cancelled",
                            Some(reason) if reason.starts_with("error") => "failed",
                            Some(_) => "completed",
                            None => "unknown",
                        };
                        let _ = sqlx::query(
                            "UPDATE acp_turns SET state=?,stop_reason=COALESCE(?,stop_reason),finished_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?",
                        )
                        .bind(state)
                        .bind(stop_reason.as_deref())
                        .bind(&turn_id)
                        .execute(&obs_pool)
                        .await;
                        let model: Option<String> = sqlx::query_scalar("SELECT json_extract(option.value,'$.currentValue') FROM acp_turns t, json_each(t.effective_config) option WHERE t.id=? AND json_extract(option.value,'$.category')='model'")
                            .bind(&turn_id).fetch_optional(&obs_pool).await.ok().flatten();
                        let _ = crate::acp::usage::record_turn_usage(
                            &obs_pool,
                            &turn_id,
                            sid,
                            None,
                            None,
                            None,
                            model.as_deref(),
                            Some(2),
                            if usage.is_some() {
                                "v2_state_update"
                            } else {
                                "unknown"
                            },
                            usage.as_ref(),
                        )
                        .await;
                        let _ = sqlx::query(
                            "UPDATE acp_session_state SET foreground_state='idle',stop_reason=COALESCE(?,stop_reason),active_turn_id=NULL,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE session_id=?",
                        )
                        .bind(stop_reason.as_deref())
                        .bind(sid)
                        .execute(&obs_pool)
                        .await;
                        obs_notify.send_modify(|v| *v += 1);
                    }
                    crate::acp::pool::BackgroundSessionEvent::BackgroundTimedOut {
                        session_key,
                        reason,
                    } => {
                        let Some((_, sid)) = session_key.split_once(':') else {
                            continue;
                        };
                        let _ = sqlx::query(
                            "INSERT INTO acp_session_state(session_id,background_state,stop_reason,pause_reason,auto_dispatch_paused,updated_at) VALUES(?,'timed_out','background_timeout',?,1,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET background_state='timed_out',stop_reason='background_timeout',pause_reason=excluded.pause_reason,auto_dispatch_paused=1,updated_at=excluded.updated_at",
                        )
                        .bind(sid)
                        .bind(&reason)
                        .execute(&obs_pool)
                        .await;
                        obs_notify.send_modify(|v| *v += 1);
                    }
                }
            }
        });
        let execution = ExecutionManager::new(global.runtime.max_processes);
        let runtime = Self {
            agents: AgentFiles(directory.join("agents")),
            directory,
            store,
            execution: execution.clone(),
            acp_pool: crate::acp::pool::SessionPool::with_observer(
                global.runtime.max_processes,
                obs_tx,
            )
            .attach_execution(execution),
            probe_pool: crate::acp::pool::ProbePool::new(global.runtime.max_probe_processes),
            runtime_config: global.runtime,
            active: Default::default(),
            operations: Default::default(),
            pending_deletions: Default::default(),
            memory_operations: Default::default(),
            memory_uploads: Default::default(),
            stopping: Default::default(),
            main_agent: Default::default(),
            notify,
        };
        let pending: Vec<(String, String)> =
            sqlx::query_as("SELECT kind, id FROM pending_project_deletions")
                .fetch_all(&runtime.store.pool)
                .await?;
        for (kind, id) in pending {
            runtime.finish_project_deletion(&kind, &id).await?;
        }
        sqlx::query("UPDATE acp_queued_prompts SET state='interrupted' WHERE state IN ('queued','dispatched')").execute(&runtime.store.pool).await?;
        crate::acp::inbox::recover_on_startup(&runtime.store.pool).await?;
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
        let _ = crate::agents::type_defaults::ensure_seeded_from_agents(
            &runtime.directory,
            &runtime.agents,
        );
        Ok(runtime)
    }

    pub(crate) fn resolve_agent_config(&self, config: &AgentConfig) -> AgentConfig {
        let defaults =
            crate::agents::type_defaults::get_for_provider(&self.directory, &config.provider);
        crate::agents::type_defaults::apply_launch_defaults(config, defaults.as_ref())
    }

    pub async fn add_agent(&self, mut config: AgentConfig) -> Result<AgentConfig> {
        let _guard = self.operations.lock().await;
        config.enabled = false;
        config.memory = memory::configure(&config.name, config.memory, None);
        let resolved = self.resolve_agent_config(&config);
        ensure!(
            !resolved.command.as_os_str().is_empty(),
            "请先在系统设置 → Agent 配置中为该类型配置 ACP 启动命令"
        );
        resolved.validate()?;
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
    pub fn runtime_config(&self) -> &crate::RuntimeConfig {
        &self.runtime_config
    }

    pub async fn probe_agent(&self, name: &str) -> Result<Value> {
        self.probe_agent_scoped(name, None, "default").await
    }

    pub async fn probe_agent_scoped(
        &self,
        name: &str,
        cwd_override: Option<PathBuf>,
        auth_scope: &str,
    ) -> Result<Value> {
        let (config, fingerprint, mut launch) = {
            let _guard = self.operations.lock().await;
            let config = self.resolve_agent_config(&self.agents.get(name)?);
            let fingerprint = self.agent_probe_fingerprint(&config)?;
            let mut launch = match config.probe_launch(&self.directory) {
                Ok(launch) => launch,
                Err(error) => {
                    let diagnostic = crate::acp::presentation::probe_failure(&format!("{error:#}"));
                    self.record_diagnostic(
                        name,
                        &fingerprint,
                        config.directory.as_deref().unwrap_or(&self.directory),
                        &diagnostic,
                    )
                    .await?;
                    return Err(Self::probe_error(&diagnostic));
                }
            };
            let defaults =
                crate::agents::type_defaults::get_for_provider(&self.directory, &config.provider);
            let selected =
                crate::agents::type_defaults::resolve_new_session_baseline(defaults.as_ref(), &config);
            let bypass = crate::agents::type_defaults::sandbox_bypass_args(defaults.as_ref(), &config);
            let plan = crate::agents::permissions::ExecutionPlan::resolve(
                &config,
                &selected,
                "probe",
                bypass.as_deref(),
                &Value::Null,
            );
            if let Some(reason) = plan.blocked_reason {
                anyhow::bail!("{reason}");
            }
            launch.args = plan.launch_args;
            (config, fingerprint, launch)
        };
        if let Some(dir) = cwd_override {
            ensure!(
                dir.is_absolute() && dir.is_dir(),
                "probe directory unavailable"
            );
            launch.cwd = dir.canonicalize()?;
        }
        let cwd = launch.cwd.clone();
        let cacheable = auth_scope == "default"
            && config
                .directory
                .as_ref()
                .map_or_else(
                    || self.directory.join("workspaces").join(name),
                    Clone::clone,
                )
                .canonicalize()
                .ok()
                == cwd.canonicalize().ok();
        let agent_scope = self.agent_auth_scope(&config);
        let key = crate::acp::pool::ProbeKey {
            agent_id: config.name.clone(),
            cwd: cwd.clone(),
            config_fingerprint: fingerprint.clone(),
            auth_scope: format!("{auth_scope}:{agent_scope}"),
        };
        let output = self.probe_pool.probe(key, launch).await;
        let _guard = self.operations.lock().await;
        let current_fingerprint = self
            .agents
            .get(name)
            .ok()
            .and_then(|latest| self.agent_probe_fingerprint(&latest).ok());
        let stale_write = current_fingerprint.as_deref() != Some(fingerprint.as_str());
        match output {
            Ok(outcome) => {
                if !stale_write && cacheable {
                    sqlx::query("INSERT INTO acp_agent_capabilities (agent_id,initialized,session_options,config_fingerprint,working_directory,last_error) VALUES(?,?,?,?,?,NULL) ON CONFLICT(agent_id) DO UPDATE SET initialized=excluded.initialized,session_options=excluded.session_options,config_fingerprint=excluded.config_fingerprint,working_directory=excluded.working_directory,last_error=NULL,probed_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')")
                        .bind(name).bind(serde_json::to_string(&outcome.initialized.raw)?).bind(serde_json::to_string(&outcome.options)?).bind(&fingerprint).bind(cwd.to_string_lossy().as_ref()).execute(&self.store.pool).await?;
                    self.record_diagnostic(
                        name,
                        &fingerprint,
                        &cwd,
                        &json!({
                            "stage":"session_new","protocol":outcome.initialized.protocol_version,
                            "next_step":"可发送首条消息，验证实际回复。"
                        }),
                    )
                    .await?;
                    let quota_outcome = match outcome.quota_error {
                        Some(err) => Err(Self::redact_agent_error(&config, &err)),
                        None => Ok(outcome.quota.clone()),
                    };
                    let _ = crate::acp::usage::save_quota_snapshot(
                        &self.store.pool,
                        name,
                        &agent_scope,
                        outcome.initialized.supports_quota,
                        quota_outcome,
                    )
                    .await;
                    if let Ok(options_json) = serde_json::to_value(&outcome.options) {
                        let _ = crate::agents::type_defaults::update_catalog(
                            &self.directory,
                            &config.provider,
                            config.command.to_str(),
                            &options_json,
                        );
                    }
                    self.touch();
                } else if !cacheable || stale_write {
                    return Ok(json!({
                        "agent": name,
                        "capabilities": crate::acp::presentation::capabilities(&outcome.initialized.raw, &serde_json::to_value(&outcome.options)?),
                        "initialized": outcome.initialized.raw,
                        "config_options": serde_json::to_value(&outcome.options)?,
                        "working_directory": cwd.to_string_lossy(),
                        "diagnostic": {"stage":"session_new","protocol":outcome.initialized.protocol_version,"directory":cwd},
                        "stale": stale_write,
                    }));
                }
            }
            Err(error) => {
                let mut diagnostic = crate::acp::presentation::probe_failure(&format!("{error:#}"));
                if let Some(index) = diagnostic["argument_index"].as_u64() {
                    if index < config.args.len() as u64 {
                        diagnostic["next_step"] =
                            json!(format!("请检查第 {} 个启动参数，再重新检测。", index + 1));
                    } else {
                        diagnostic.as_object_mut().unwrap().remove("argument_index");
                    }
                }
                if !stale_write && cacheable {
                    self.record_diagnostic(name, &fingerprint, &cwd, &diagnostic)
                        .await?;
                    sqlx::query("INSERT INTO acp_agent_capabilities(agent_id,initialized,last_error) VALUES(?,'null',?) ON CONFLICT(agent_id) DO UPDATE SET last_error=excluded.last_error,config_fingerprint=NULL")
                        .bind(name).bind(diagnostic["reason"].as_str()).execute(&self.store.pool).await?;
                    self.touch();
                }
                return Err(Self::probe_error(&diagnostic));
            }
        }
        self.agent_capabilities(name).await
    }

    fn probe_error(diagnostic: &Value) -> anyhow::Error {
        let reason = diagnostic["reason"].as_str().unwrap_or("unknown");
        let stage = diagnostic["failure_stage"].as_str().unwrap_or("command");
        let message = diagnostic["next_step"].as_str().unwrap_or("请重新检测。");
        crate::agent_access::error(
            &format!("ACP_PROBE_{}", reason.to_ascii_uppercase()),
            &format!("{stage} · {message}"),
        )
    }

    async fn record_diagnostic(
        &self,
        name: &str,
        fingerprint: &str,
        cwd: &Path,
        diagnostic: &Value,
    ) -> Result<()> {
        sqlx::query("INSERT INTO acp_agent_diagnostics(agent_id,fingerprint,working_directory,diagnostic) VALUES(?,?,?,?)
            ON CONFLICT(agent_id) DO UPDATE SET fingerprint=excluded.fingerprint,working_directory=excluded.working_directory,
            diagnostic=excluded.diagnostic,sampled_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
            WHERE acp_agent_diagnostics.fingerprint<>excluded.fingerprint
               OR acp_agent_diagnostics.working_directory<>excluded.working_directory
               OR json_extract(acp_agent_diagnostics.diagnostic,'$.stage')<>'first_reply'
               OR json_extract(excluded.diagnostic,'$.stage')<>'session_new'")
            .bind(name).bind(fingerprint).bind(cwd.to_string_lossy().as_ref()).bind(diagnostic.to_string())
            .execute(&self.store.pool).await?;
        Ok(())
    }

    fn redact_agent_error(config: &AgentConfig, error: &str) -> String {
        let mut message = error.to_owned();
        if let Ok(environment) = config.environment() {
            for key in config
                .env
                .keys()
                .chain(config.env_passthrough.iter())
                .chain(config.secret_refs.keys())
            {
                if let Some(value) = environment
                    .get(std::ffi::OsStr::new(key))
                    .and_then(|value| value.to_str())
                    && !value.is_empty()
                {
                    message = message.replace(value, "[redacted]");
                }
            }
        }
        message
    }

    pub(crate) fn agent_probe_fingerprint(&self, config: &AgentConfig) -> Result<String> {
        let config = self.resolve_agent_config(config);
        let environment = config.environment().unwrap_or_default();
        let working_directory = config
            .directory
            .clone()
            .unwrap_or_else(|| self.directory.join("workspaces").join(&config.name));
        let command = if config.command.is_absolute() {
            Some(config.command.clone())
        } else {
            environment
                .get(std::ffi::OsStr::new("PATH"))
                .and_then(|path| {
                    std::env::split_paths(path)
                        .map(|directory| working_directory.join(directory).join(&config.command))
                        .find(|path| {
                            fs::metadata(path).is_ok_and(|meta| {
                                meta.is_file() && meta.permissions().mode() & 0o111 != 0
                            })
                        })
                })
        };
        // Launchers may be replaced in place or point at a versioned executable
        // through an environment variable (for example an adapter's binary override).
        // Fingerprint metadata only, never the contents of those files.
        let paths = command
            .iter()
            .map(PathBuf::as_path)
            .chain(
                config
                    .args
                    .iter()
                    .map(Path::new)
                    .filter(|path| path.is_absolute()),
            )
            .chain(
                environment
                    .values()
                    .map(Path::new)
                    .filter(|path| path.is_absolute()),
            );
        let files: Vec<_> = paths
            .filter_map(|path| {
                let metadata = fs::metadata(path).ok()?;
                if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                    return None;
                }
                Some((
                    fs::canonicalize(path).ok()?,
                    metadata.dev(),
                    metadata.ino(),
                    metadata.len(),
                    metadata.mtime(),
                    metadata.mtime_nsec(),
                ))
            })
            .collect();
        let defaults = crate::agents::type_defaults::get_for_provider(&self.directory, &config.provider)
            .map(|mut d| {
                d.discovered_models.clear();
                d.discovered_thought_levels.clear();
                d.permission_modes.clear();
                d.catalog_synced_at = None;
                if d.timeouts.as_ref() == Some(&crate::agents::Timeouts::default()) {
                    d.timeouts = None;
                }
                d
            })
            .filter(|d| !d.is_empty());
        let bytes = serde_json::to_vec(&(&config, defaults, self.agent_auth_scope(&config), files))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn agent_auth_scope(&self, config: &AgentConfig) -> String {
        let config = self.resolve_agent_config(config);
        let environment = config.environment().ok().map(|values| {
            values
                .into_iter()
                .map(|(key, value)| {
                    (
                        key.as_encoded_bytes().to_vec(),
                        value.as_encoded_bytes().to_vec(),
                    )
                })
                .collect::<Vec<_>>()
        });
        let bytes = serde_json::to_vec(&(
            &config.command,
            &config.args,
            &config.env,
            &config.env_passthrough,
            &config.secret_refs,
            &config.mcp_servers,
            environment,
        ))
        .unwrap_or_default();
        format!("{:x}", Sha256::digest(bytes))
    }

    pub async fn agent_quota(&self, name: &str) -> Result<Value> {
        let config = self.agents.get(name)?;
        let scope = self.agent_auth_scope(&config);
        crate::acp::usage::get_agent_quota(&self.store.pool, name, &scope).await
    }

    pub async fn refresh_agent_quota(&self, name: &str) -> Result<Value> {
        let config = self.agents.get(name)?;
        let scope = self.agent_auth_scope(&config);
        if let Err(err) = self.probe_agent(name).await {
            let _guard = self.operations.lock().await;
            if self.agent_auth_scope(&self.agents.get(name)?) != scope {
                return self.agent_quota(name).await;
            }
            let _ = crate::acp::usage::save_quota_snapshot(
                &self.store.pool,
                name,
                &scope,
                true,
                Err(Self::redact_agent_error(&config, &format!("{err:#}"))),
            )
            .await;
            self.touch();
        }
        self.agent_quota(name).await
    }

    pub async fn session_usage(&self, id: &str) -> Result<Value> {
        let exists: Option<String> = sqlx::query_scalar("SELECT id FROM local_sessions WHERE id=?")
            .bind(id)
            .fetch_optional(&self.store.pool)
            .await?;
        ensure!(exists.is_some(), "session not found");
        crate::acp::usage::session_usage(&self.store.pool, id).await
    }

    // Replay only tool events, across retries and follow-ups, independently of chat pagination.
    pub(crate) async fn task_changes(
        &self,
        task: &crate::workflow::QueueTask,
        previous_revision: Option<&str>,
    ) -> Result<Value> {
        let mut tx = self.store.pool.begin().await?;
        let runs: Vec<(String, i64)> = sqlx::query_as(
            "SELECT r.id, r.version
             FROM local_sessions s JOIN local_runs r ON r.session_id=s.id
             WHERE (s.task_id=?1 OR (s.task_id IS NULL AND s.id IN
                (SELECT session_id FROM local_runs WHERE id IN (?2,?3)
                 UNION SELECT session_id FROM acp_turn_usage WHERE task_id=?1
                 UNION SELECT session_id FROM acp_inbox_messages WHERE task_id=?1
                 UNION SELECT r.session_id FROM acp_task_reports a JOIN local_runs r ON r.id=a.run_id WHERE a.task_id=?1)))
             ORDER BY r.rowid",
        )
        .bind(&task.id)
        .bind(task.run_id.as_deref())
        .bind(task.last_run_id.as_deref())
        .fetch_all(&mut *tx)
        .await?;
        let revision = format!("{:x}", Sha256::digest(serde_json::to_vec(&runs)?));
        if previous_revision == Some(&revision) {
            tx.commit().await?;
            return Ok(json!({"revision": revision}));
        }
        let ids: Vec<_> = runs.iter().map(|(id, _)| id).collect();
        let rows = sqlx::query(
            "SELECT e.payload, json_extract(r.snapshot,'$.working_directory') AS directory
             FROM local_runs r JOIN local_events e ON e.run_id=r.id
             WHERE r.id IN (SELECT value FROM json_each(?))
             AND json_extract(e.payload,'$.event.type') IN ('tool','turn_started')
             ORDER BY r.rowid, e.sequence",
        )
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let mut changes = Vec::new();
        let mut calls = HashMap::new();
        let mut turn = 0;
        for (order, row) in rows.into_iter().enumerate() {
            let mut item: LocalEvent = serde_json::from_str(row.get("payload"))?;
            if item.event["type"] == "turn_started" {
                turn += 1;
                continue;
            }
            let Some(id) = item.event["call_id"].as_str() else {
                continue;
            };
            let (index, _, previous) = calls
                .entry((item.run_id, turn, id.to_owned()))
                .or_insert((order, row.get::<Option<String>, _>("directory"), Value::Null));
            crate::acp::presentation::merge_tool(&mut item.event, previous);
            if item.event["complete"] == true {
                *index = order;
            }
            *previous = item.event;
        }
        let mut completed: Vec<_> = calls.into_values().collect();
        completed.sort_by_key(|(order, ..)| *order);
        for (_, directory, event) in completed {
            for mut file in crate::acp::presentation::task_file_changes(&event) {
                file["directory"] = json!(directory);
                changes.push(file);
            }
        }
        Ok(json!({"revision": revision, "changes": changes}))
    }

    pub async fn task_usage(&self, task_id: &str) -> Result<Value> {
        crate::acp::usage::task_usage(&self.store.pool, task_id).await
    }

    pub async fn agent_capabilities(&self, name: &str) -> Result<Value> {
        let config = self.resolve_agent_config(&self.agents.get(name)?);
        let fingerprint = self.agent_probe_fingerprint(&config)?;
        let row = sqlx::query("SELECT *, COALESCE(julianday(probed_at) <= julianday('now', '-5 minutes'), 1) AS expired FROM acp_agent_capabilities WHERE agent_id=?")
            .bind(name)
            .fetch_optional(&self.store.pool)
            .await?;
        let mut result = if let Some(row) = row {
            let initialized: String = row.get("initialized");
            let options: Option<String> = row.get("session_options");
            let saved: Option<String> = row.get("config_fingerprint");
            json!({"agent":name,"initialized":serde_json::from_str::<Value>(&initialized)?,
                "config_options":options.as_deref().map(serde_json::from_str::<Value>).transpose()?.unwrap_or(json!([])),
                "probed_at":row.get::<String,_>("probed_at"),"working_directory":row.get::<Option<String>,_>("working_directory"),
                "last_error":row.get::<Option<String>,_>("last_error"),"stale":saved.as_deref()!=Some(fingerprint.as_str()) || row.get::<bool,_>("expired")})
        } else {
            json!({"agent":name,"initialized":null,"config_options":[],"stale":true})
        };
        let diagnostic: Option<(String, String, String)> = sqlx::query_as(
            "SELECT diagnostic,sampled_at,working_directory FROM acp_agent_diagnostics WHERE agent_id=? AND fingerprint=?"
        ).bind(name).bind(&fingerprint).fetch_optional(&self.store.pool).await?;
        let mut diagnostic = if let Some((raw, sampled, cwd)) = diagnostic {
            let mut value: Value = serde_json::from_str(&raw)?;
            value["sampled_at"] = json!(sampled);
            value["directory"] = json!(cwd);
            value
        } else {
            json!({"stage":"registered","next_step":"请检测当前命令和工作目录。"})
        };
        if result["stale"] == true {
            result["initialized"] = Value::Null;
            result["config_options"] = json!([]);
        }
        diagnostic["command"] = json!(config.command);
        diagnostic["argument_count"] = json!(config.args.len());
        if diagnostic["directory"].is_null() {
            diagnostic["directory"] = json!(config.directory.clone().unwrap_or_else(|| self.directory.join("workspaces").join(name)));
        }
        result["diagnostic"] = diagnostic;
        let type_default =
            crate::agents::type_defaults::get_for_provider(&self.directory, &config.provider);
        let has_stored_catalog = type_default.as_ref().is_some_and(|td| {
            !td.discovered_models.is_empty() || !td.discovered_thought_levels.is_empty()
        });
        if let Some(td) = type_default.as_ref().filter(|_| has_stored_catalog) {
            let stored_options = crate::agents::type_defaults::catalog_config_options(td);
            let mut merged = result["config_options"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for stored in stored_options {
                let category = stored["category"].as_str().unwrap_or_default();
                if let Some(existing) = merged.iter_mut().find(|o| o["category"] == category) {
                    if matches!(category, "model" | "thought_level") {
                        *existing = stored;
                    }
                } else {
                    merged.push(stored);
                }
            }
            result["config_options"] = json!(merged);
            result["stale"] = json!(false);
            result["catalog_source"] = json!("type_defaults");
        }
        result["capabilities"] = crate::acp::presentation::capabilities(
            &result["initialized"],
            &result["config_options"],
        );
        if has_stored_catalog {
            result["capabilities"]["known"] = json!(true);
        }
        let baseline = crate::agents::type_defaults::resolve_new_session_baseline(
            type_default.as_ref(),
            &config,
        );
        let bypass = crate::agents::type_defaults::sandbox_bypass_args(type_default.as_ref(), &config);
        let source = if config.permissions.is_some() { "agent" } else if baseline.permissions.is_some() { "type_default" } else { "default" };
        let options = if result["stale"] == true { &Value::Null } else { &result["config_options"] };
        let plan = crate::agents::permissions::ExecutionPlan::resolve(&config, &baseline, source, bypass.as_deref(), options);
        result["permission_choices"] = crate::agents::permissions::ExecutionPlan::choices(&config, options, bypass.as_deref());
        result["execution_plan"] = json!(plan);
        result["diagnostic"]["inherits_type_defaults"] = json!(type_default.is_some());
        result["baseline"] = json!(baseline);
        result["permissions"] = json!(plan.approval);
        result["read_only_mode"] = json!(config.read_only_mode);
        Ok(result)
    }

    pub async fn session_state(&self, id: &str) -> Result<Value> {
        let session = sqlx::query("SELECT agent_id FROM local_sessions WHERE id=?")
            .bind(id)
            .fetch_optional(&self.store.pool)
            .await?
            .context("session not found")?;
        let agent_id: String = session.get("agent_id");
        let row = sqlx::query(
            "SELECT protocol_version,foreground_state,stop_reason,background_state,background_snapshot,replaying,auto_dispatch_paused,pause_reason,active_turn_id,updated_at FROM acp_session_state WHERE session_id=?",
        )
        .bind(id)
        .fetch_optional(&self.store.pool)
        .await?;
        let session_key = format!("{agent_id}:{id}");
        let live = self.acp_pool.session_status(&session_key).await;
        let mut result = if let Some(row) = row {
            let snap: Option<String> = row.get("background_snapshot");
            let snapshot_val = snap
                .as_deref()
                .and_then(|s| serde_json::from_str::<Value>(s).ok());
            json!({
                "session_id": id,
                "agent_id": agent_id,
                "protocol_version": row.get::<Option<i64>, _>("protocol_version").or_else(|| live.as_ref().and_then(|l| l.protocol_version.map(i64::from))),
                "foreground_state": row.get::<String, _>("foreground_state"),
                "stop_reason": row.get::<Option<String>, _>("stop_reason"),
                "background_state": row.get::<String, _>("background_state"),
                "background_snapshot": snapshot_val,
                "replaying": row.get::<i64, _>("replaying") != 0,
                "auto_dispatch_paused": row.get::<i64, _>("auto_dispatch_paused") != 0,
                "pause_reason": row.get::<Option<String>, _>("pause_reason"),
                "active_turn_id": row.get::<Option<String>, _>("active_turn_id"),
                "updated_at": row.get::<String, _>("updated_at"),
                "live_worker": live,
            })
        } else {
            json!({
                "session_id": id,
                "agent_id": agent_id,
                "protocol_version": live.as_ref().and_then(|l| l.protocol_version),
                "foreground_state": "idle",
                "stop_reason": Value::Null,
                "background_state": "unreported",
                "background_snapshot": Value::Null,
                "replaying": false,
                "auto_dispatch_paused": false,
                "pause_reason": Value::Null,
                "active_turn_id": Value::Null,
                "updated_at": Value::Null,
                "live_worker": live,
            })
        };
        let protocol = live
            .as_ref()
            .and_then(|l| l.protocol_version.map(u64::from))
            .or_else(|| result["protocol_version"].as_u64());
        let active = live.as_ref().is_some_and(|l| l.active);
        let foreground = result["foreground_state"].as_str();
        let steer = live.as_ref().is_some_and(|l| l.protocol_version == Some(2))
            && active
            && matches!(foreground, Some("running" | "requires_action"))
            && result["replaying"] == false
            && result["active_turn_id"].is_string()
            && self.has_active_session(id).await;
        let uncertain: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM acp_inbox_messages WHERE session_id=? AND state='uncertain')")
            .bind(id).fetch_one(&self.store.pool).await?;
        result["instance_id"] = json!(sqlx::query_scalar::<_, String>("SELECT instance_id FROM local_instance WHERE id=1").fetch_one(&self.store.pool).await?);
        result["available_actions"] = json!({
            "steer": {"enabled":steer,"reason": if protocol == Some(1) {"unsupported"} else if steer {"available"} else {"session_not_ready"}},
            "stop_background": {"enabled": !active && matches!(result["background_state"].as_str(), Some("active" | "anomalous"))},
            "resume_dispatch": {"enabled": result["auto_dispatch_paused"] == true && !uncertain}
        });
        result["capabilities"] =
            json!({"steer":protocol.map(|p| p == 2),"queue":true,"notify":true});
        Ok(result)
    }

    pub async fn inbox_list(&self, session_id: &str) -> Result<Value> {
        let state = self.session_state(session_id).await?;
        let messages = crate::acp::inbox::list_messages(&self.store.pool, session_id).await?;
        let deliveries = crate::acp::inbox::list_deliveries(&self.store.pool, session_id).await?;
        Ok(json!({
            "session_id": session_id,
            "session_state": state,
            "messages": messages,
            "deliveries": deliveries,
        }))
    }

    pub async fn inbox_send(
        &self,
        session_id: &str,
        input: crate::acp::inbox::EnqueueInput,
    ) -> Result<Value> {
        self.inbox_send_authorized(session_id, input, || {}).await
    }

    pub(crate) async fn inbox_send_authorized(
        &self,
        session_id: &str,
        mut input: crate::acp::inbox::EnqueueInput,
        release_workflow: impl FnOnce() + Send,
    ) -> Result<Value> {
        use crate::acp::inbox::{self, DeliveryMode};
        if let Some(msg) = inbox::replay_intent(&self.store.pool, session_id, &input).await? {
            return Ok(json!({"message":msg,"created":false}));
        }
        if input.delivery_mode == DeliveryMode::Notify {
            let (msg, created) = inbox::insert_message(
                &self.store.pool,
                session_id,
                &input,
                &ConfigOverrides::default(),
                "unread",
                input.task_id.as_deref(),
                input.attempt_id.as_deref(),
            )
            .await?;
            self.touch();
            return Ok(json!({ "message": msg, "created": created }));
        }
        let row = sqlx::query("SELECT agent_id FROM local_sessions WHERE id=?")
            .bind(session_id)
            .fetch_optional(&self.store.pool)
            .await?
            .context("session not found")?;
        let agent_id: String = row.get("agent_id");
        let agent = self.agents.get(&agent_id)?;

        input.agent_fingerprint = Some(self.agent_probe_fingerprint(&agent)?);
        match input.delivery_mode {
            DeliveryMode::Notify => unreachable!(),
            DeliveryMode::Steer => {
                let session_key = format!("{agent_id}:{session_id}");
                let status = self.acp_pool.session_status(&session_key).await;
                let proto = status.as_ref().and_then(|s| s.protocol_version);
                ensure!(
                    proto == Some(2)
                        && status.as_ref().is_some_and(|s| s.active)
                        && self.session_state(session_id).await?["available_actions"]["steer"]["enabled"]
                            == true,
                    "Steer requires a verified active ACP v2 connection (current: {}); use Queue instead",
                    proto
                        .map(|v| format!("v{v}"))
                        .unwrap_or_else(|| "inactive".into())
                );
                let cfg_view = self.session_config(session_id).await?;
                if let Some(reason) = cfg_view["execution_plan"]["blocked_reason"].as_str() {
                    anyhow::bail!("{reason}");
                }
                // Reject any config override conflicting with the active turn's effective configuration.
                if let Some(req_cfg) = &input.config_snapshot
                    && !req_cfg.is_empty()
                {
                    ensure!(req_cfg.require_file_isolation != Some(true) && req_cfg.permissions.is_none_or(|p| json!(p) == cfg_view["permissions"]),
                        "Steer cannot change permissions during an active turn; use Queue instead");
                    let effective_opts: Vec<
                        agent_client_protocol::v1::schema::SessionConfigOption,
                    > = serde_json::from_value(cfg_view["effective"].clone()).unwrap_or_default();
                    req_cfg.validate_available(&effective_opts).map_err(|_| {
                        anyhow::anyhow!(
                            "Steer cannot change configuration during an active turn; use Queue instead"
                        )
                    })?;
                    for opt in &effective_opts {
                        if let Some(wanted) = req_cfg.value_for(opt) {
                            let current = match &opt.kind {
                                agent_client_protocol::v1::schema::SessionConfigKind::Select(s) => {
                                    Some(agent_client_protocol::v1::schema::SessionConfigOptionValue::value_id(
                                        s.current_value.clone(),
                                    ))
                                }
                                agent_client_protocol::v1::schema::SessionConfigKind::Boolean(b) => {
                                    Some(agent_client_protocol::v1::schema::SessionConfigOptionValue::Boolean {
                                        value: b.current_value,
                                    })
                                }
                                _ => None,
                            };
                            ensure!(
                                current.as_ref() == Some(&wanted),
                                "Steer cannot change configuration ({}) during an active turn; use Queue instead",
                                opt.id
                            );
                        }
                    }
                }
                let active_turn_id: Option<String> = sqlx::query_scalar(
                    "SELECT active_turn_id FROM acp_session_state WHERE session_id=?",
                )
                .bind(session_id)
                .fetch_optional(&self.store.pool)
                .await?
                .flatten();
                let active_run_id = {
                    let active = self.active.lock().await;
                    active
                        .iter()
                        .find(|(_, a)| a.session_id == session_id)
                        .map(|(id, _)| id.clone())
                        .context("active run ended")?
                };
                let active_plan = self.get(&active_run_id, 0).await?.run.execution_plan;
                ensure!(
                    active_plan["approval"] == cfg_view["execution_plan"]["approval"]
                        && active_plan["bypass"] == cfg_view["execution_plan"]["bypass"]
                        && (cfg_view["execution_plan"]["mode_source"] != "configured"
                            || active_plan["native_mode"] == cfg_view["execution_plan"]["native_mode"]),
                    "当前轮次的权限已变化，请使用排队消息"
                );
                let active_turn_id = active_turn_id.context("active turn has not started")?;
                let run_attempt: String =
                    sqlx::query_scalar("SELECT attempt_id FROM acp_turns WHERE id=?")
                        .bind(&active_turn_id)
                        .fetch_one(&self.store.pool)
                        .await?;
                let (msg, created) = inbox::insert_message_with_delivery(
                    &self.store.pool,
                    session_id,
                    &input,
                    &ConfigOverrides::default(),
                    "delivering",
                    (input.task_id.as_deref(), input.attempt_id.as_deref()),
                    Some((&active_run_id, &run_attempt, &active_turn_id)),
                )
                .await?;
                release_workflow();
                if !created {
                    return Ok(json!({ "message": msg, "created": false }));
                }
                let runtime = self.clone();
                let session_id = session_id.to_owned();
                // Complete the durable reservation even if the HTTP caller disconnects.
                tokio::spawn(async move {
                    let blocks = vec![agent_client_protocol::v1::schema::ContentBlock::Text(
                        agent_client_protocol::v1::schema::TextContent::new(msg.body.clone()),
                    )];
                    match runtime
                        .acp_pool
                        .steer_generation(&session_key, blocks, status.unwrap().generation)
                        .await
                    {
                        Ok(proto_mid) => {
                            inbox::mark_message_accepted(
                                &runtime.store.pool,
                                &msg.id,
                                &proto_mid,
                                Some(active_turn_id.as_str()),
                            )
                            .await?;
                            runtime.touch();
                            let updated =
                                inbox::get_message(&runtime.store.pool, &session_id, &msg.id)
                                    .await?;
                            Ok(json!({ "message": updated, "created": true }))
                        }
                        Err(err) => {
                            inbox::mark_message_failed(
                                &runtime.store.pool,
                                &msg.id,
                                &format!("{err:#}"),
                                true,
                            )
                            .await?;
                            runtime.touch();
                            Err(err)
                        }
                    }
                })
                .await?
            }
            DeliveryMode::Queue => {
                let desired = self.session_config(session_id).await?;
                let mut snapshot = crate::agents::type_defaults::resolve_new_session_baseline(None, &agent);
                snapshot.overlay(serde_json::from_value(desired["desired"].clone())?);
                snapshot.permissions = Some(snapshot.permissions.unwrap_or_default());
                if let Some(explicit) = &input.config_snapshot {
                    snapshot.overlay(explicit.clone());
                }
                if let Some(config) = input.planning.as_ref().and_then(|p| p.config.as_ref()) {
                    snapshot.overlay(config.clone());
                }
                let (msg, created) = inbox::insert_message(
                    &self.store.pool,
                    session_id,
                    &input,
                    &snapshot,
                    "queued",
                    input.task_id.as_deref(),
                    input.attempt_id.as_deref(),
                )
                .await?;
                self.touch();
                Ok(json!({ "message": msg, "created": created }))
            }
        }
    }

    pub async fn inbox_edit(
        &self,
        session_id: &str,
        msg_id: &str,
        revision: i64,
        body: &str,
        config_snapshot: Option<&ConfigOverrides>,
    ) -> Result<Value> {
        let msg = crate::acp::inbox::edit_queued_message(
            &self.store.pool,
            session_id,
            msg_id,
            revision,
            body,
            config_snapshot,
        )
        .await?;
        self.touch();
        Ok(json!({ "message": msg }))
    }

    pub async fn inbox_withdraw(&self, session_id: &str, msg_id: &str, revision: i64) -> Result<Value> {
        let msg = crate::acp::inbox::withdraw_queued_message(&self.store.pool, session_id, msg_id, revision)
            .await?;
        self.touch();
        Ok(json!({ "message": msg }))
    }

    pub async fn inbox_mark_read(&self, session_id: &str, msg_id: &str) -> Result<Value> {
        let msg = crate::acp::inbox::mark_notify_read(&self.store.pool, session_id, msg_id).await?;
        self.touch();
        Ok(json!({ "message": msg }))
    }

    pub async fn inbox_resolve(
        &self,
        session_id: &str,
        msg_id: &str,
        action: &str,
    ) -> Result<Value> {
        let msg = crate::acp::inbox::resolve_uncertain_message(
            &self.store.pool,
            session_id,
            msg_id,
            action,
        )
        .await?;
        self.touch();
        Ok(json!({ "message": msg }))
    }

    pub async fn inbox_resume(&self, session_id: &str) -> Result<Value> {
        let _guard = self.operations.lock().await;
        let (agent_id, blocked): (String, bool) =
            sqlx::query_as("SELECT agent_id,blocked FROM local_sessions WHERE id=?")
                .bind(session_id)
                .fetch_optional(&self.store.pool)
                .await?
                .context("session not found")?;
        let disconnected = !blocked
            && !self.has_active_session(session_id).await
            && self
                .acp_pool
                .session_status(&format!("{agent_id}:{session_id}"))
                .await
                .is_none();
        crate::acp::inbox::resume_session_checked(&self.store.pool, session_id, disconnected)
            .await?;
        self.touch();
        self.session_state(session_id).await
    }

    /// Explicit Stop: independent execution control (does NOT enter Inbox).
    /// Pause pending deliveries and stop active execution or background work.
    pub async fn stop_session(&self, session_id: &str) -> Result<Value> {
        let guard = self.operations.lock().await;
        let row = sqlx::query("SELECT agent_id FROM local_sessions WHERE id=?")
            .bind(session_id)
            .fetch_optional(&self.store.pool)
            .await?
            .context("session not found")?;
        let agent_id: String = row.get("agent_id");
        crate::acp::inbox::pause_session(&self.store.pool, session_id, "stopped_by_user").await?;
        let active_run: Option<(String, String)> = {
            let active = self.active.lock().await;
            let run_id = active
                .iter()
                .find(|(_, a)| a.session_id == session_id)
                .map(|(id, _)| id.clone());
            drop(active);
            if let Some(rid) = run_id {
                let snap: Option<String> =
                    sqlx::query_scalar("SELECT snapshot FROM local_runs WHERE id=?")
                        .bind(&rid)
                        .fetch_optional(&self.store.pool)
                        .await?;
                snap.and_then(|s| serde_json::from_str::<LocalRun>(&s).ok())
                    .map(|r| (rid, r.attempt_id))
            } else {
                None
            }
        };
        let session_key = format!("{agent_id}:{session_id}");
        let mut stopped_run_id = None;
        if let Some((rid, attempt_id)) = active_run {
            drop(guard);
            let _ = self
                .command(
                    &rid,
                    attempt_id,
                    Uuid::new_v4().to_string(),
                    pb::control_command::Payload::Cancel(pb::CancelCommand {
                        reason: "stopped_by_user".into(),
                    }),
                )
                .await;
            stopped_run_id = Some(rid);
            self.acp_pool.close(&session_key).await?;
        } else {
            self.acp_pool.close(&session_key).await?;
            drop(guard);
        }
        sqlx::query("UPDATE acp_session_state SET background_state='stopped',background_snapshot=NULL,foreground_state='idle',replaying=0,active_turn_id=NULL,stop_reason='cancelled',updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE session_id=?")
            .bind(session_id).execute(&self.store.pool).await?;
        let preserved_queued: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM acp_inbox_messages WHERE session_id=? AND delivery_mode='queue' AND state='queued'",
        )
        .bind(session_id)
        .fetch_one(&self.store.pool)
        .await?;
        self.touch();
        let state = self.session_state(session_id).await?;
        Ok(json!({
            "session_id": session_id,
            "stopped_run_id": stopped_run_id,
            "auto_dispatch_paused": state["auto_dispatch_paused"],
            "preserved_queued": preserved_queued,
            "session_state": state,
        }))
    }

    pub(crate) fn start_inbox_dispatcher(
        &self,
        stop: tokio_util::sync::CancellationToken,
    ) -> JoinHandle<()> {
        let runtime = self.clone();
        let mut changes = runtime.subscribe();
        tokio::spawn(async move {
            let mut reconcile_at = tokio::time::Instant::now();
            while !stop.is_cancelled() && !runtime.stopping.load(Ordering::SeqCst) {
                if tokio::time::Instant::now() >= reconcile_at {
                    match crate::acp::inbox::reconcile_stale_deliveries(&runtime.store.pool).await {
                        Ok(true) => runtime.touch(),
                        Ok(false) => {}
                        Err(error) => eprintln!("reind: inbox reconciliation: {error:#}"),
                    }
                    reconcile_at = tokio::time::Instant::now() + Duration::from_secs(1);
                }
                let sessions = sqlx::query_scalar::<_, String>(
                    "SELECT DISTINCT m.session_id FROM acp_inbox_messages m JOIN local_sessions l ON l.id=m.session_id AND l.task_id IS NULL LEFT JOIN acp_session_state s ON s.session_id=m.session_id WHERE m.state='queued' AND m.delivery_mode='queue' AND m.task_id IS NULL AND json_extract(l.chat_context,'$.spec_id') IS NULL AND NOT EXISTS(SELECT 1 FROM acp_inbox_intents i WHERE i.message_id=m.id AND i.spec_binding IS NOT NULL) AND COALESCE(s.auto_dispatch_paused,0)=0 AND COALESCE(s.foreground_state,'idle')='idle' AND COALESCE(s.replaying,0)=0"
                ).fetch_all(&runtime.store.pool).await;
                match sessions {
                    Ok(sessions) => {
                        for session in sessions {
                            if stop.is_cancelled() {
                                break;
                            }
                            if let Err(error) = runtime.try_dispatch_next_inbox(&session).await {
                                eprintln!("reind: inbox dispatch for {session}: {error:#}");
                            }
                        }
                    }
                    Err(error) => eprintln!("reind: inbox scan: {error:#}"),
                }
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = changes.changed() => {},
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                }
            }
        })
    }

    pub fn spawn_inbox_dispatch(&self, _session_id: String) {
        self.touch();
    }

    pub(crate) async fn has_active_session(&self, session_id: &str) -> bool {
        self.active
            .lock()
            .await
            .values()
            .any(|active| active.session_id == session_id)
    }

    pub(crate) async fn queued_config(
        &self,
        msg: &crate::acp::inbox::InboxMessage,
        agent_id: &str,
    ) -> Result<ConfigOverrides> {
        let agent = self.agents.get(agent_id)?;
        let saved: Option<String> =
            sqlx::query_scalar("SELECT agent_fingerprint FROM acp_inbox_intents WHERE message_id=?")
                .bind(&msg.id)
                .fetch_optional(&self.store.pool)
                .await?
                .flatten();
        if let Some(saved) = saved {
            ensure!(
                saved == self.agent_probe_fingerprint(&agent)?,
                "Agent 命令、目录、账号或配置已变化，请撤回并重新确认"
            );
        }
        let cfg: ConfigOverrides = serde_json::from_value(msg.config_snapshot.clone())?;
        let view = self.session_config(&msg.session_id).await?;
        Self::check_queued_policy(&view["execution_plan"], &cfg)?;
        let available: Vec<agent_client_protocol::v1::schema::SessionConfigOption> =
            serde_json::from_value(view["available"].clone())?;
        if !available.is_empty() {
            let mut check = cfg.clone();
            if check.model.as_ref().is_some_and(|model| {
                available.iter().any(|option| {
                    option.category
                        == Some(agent_client_protocol::v1::schema::SessionConfigOptionCategory::Model)
                        && serde_json::to_value(option)
                            .is_ok_and(|o| o["currentValue"] != model.as_str())
                })
            }) {
                // The Agent can change the thought choices after applying the model.
                check.thought_level = None;
            }
            check
                .validate_available(&available)
                .context("queued message config invalid")?;
        }
        Ok(cfg)
    }

    fn check_queued_policy(current: &Value, snapshot: &ConfigOverrides) -> Result<()> {
        if let Some(reason) = current["blocked_reason"].as_str() {
            anyhow::bail!("{reason}");
        }
        ensure!(
            snapshot.permissions.is_none_or(|p| json!(p) == current["approval"]),
            "排队后审批策略已变化，请撤回并重新确认"
        );
        ensure!(
            current["mode_source"] != "configured" || json!(snapshot.mode) == current["native_mode"],
            "排队后 Agent 权限模式已变化，请撤回并重新确认"
        );
        Ok(())
    }

    pub async fn try_dispatch_next_inbox(&self, session_id: &str) -> Result<Option<LocalRun>> {
        if self.stopping.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let _guard = self.operations.lock().await;
        if self.has_active_session(session_id).await {
            return Ok(None);
        }
        let Some(msg) =
            crate::acp::inbox::claim_next_queued(&self.store.pool, session_id, None).await?
        else {
            return Ok(None);
        };
        let run_result: Result<LocalRun> = async {
            let row = sqlx::query("SELECT agent_id FROM local_sessions WHERE id=?")
                .bind(session_id)
                .fetch_optional(&self.store.pool)
                .await?;
            let row = row.context("session not found")?;
            let agent_id: String = row.get("agent_id");
            let cfg = self.queued_config(&msg, &agent_id).await?;
            self.start_in_directory_locked(
                agent_id,
                Some(session_id.to_owned()),
                msg.body.clone(),
                Uuid::new_v4().to_string(),
                RunContext {
                    user_chat: msg.sender_kind == "user",
                    config: cfg,
                    inbox_message_id: Some(msg.id.clone()),
                    ..Default::default()
                },
            )
            .await
        }
        .await;
        match run_result {
            Ok(run) => Ok(Some(run)),
            Err(err) => {
                crate::acp::inbox::requeue_message_with_pause(
                    &self.store.pool,
                    &msg.id,
                    Some(&format!("failed to dispatch queued message: {err:#}")),
                )
                .await?;
                self.touch();
                Err(err)
            }
        }
    }

    pub async fn session_config(&self, id: &str) -> Result<Value> {
        let row = sqlx::query("SELECT agent_id,revision,desired,effective,sandbox_bypass FROM local_sessions s LEFT JOIN acp_session_config c ON s.id=c.session_id WHERE s.id=?")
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
        let state = self.session_state(id).await?;
        let detached = state["live_worker"].is_null();
        let available = session_options(&effective, &capabilities, detached);
        let config = self.agents.get(&agent_id)?;
        let mut selected = crate::agents::type_defaults::resolve_new_session_baseline(None, &config);
        let desired = desired
            .as_deref()
            .map(serde_json::from_str::<ConfigOverrides>)
            .transpose()?
            .unwrap_or_default();
        let source = if desired.permissions.is_some() {
            "session"
        } else if config.permissions.is_some() {
            "agent"
        } else {
            "default"
        };
        selected.overlay(desired.clone());
        let bypass = row
            .get::<Option<String>, _>("sandbox_bypass")
            .map(|raw| serde_json::from_str::<Option<Vec<String>>>(&raw))
            .transpose()?
            .flatten();
        let plan = crate::agents::permissions::ExecutionPlan::resolve(
            &config,
            &selected,
            source,
            bypass.as_deref(),
            &available,
        );
        Ok(
            json!({"session_id":id,"agent_id":agent_id,"revision":row.get::<Option<i64>,_>("revision").unwrap_or_default(),
            "catalog_stale":detached && capabilities["stale"] == true,
            "desired":desired,"effective":effective,"available":available,"permissions":plan.approval,
            "execution_plan":plan,"permission_choices":crate::agents::permissions::ExecutionPlan::choices(&config, &available, bypass.as_deref()),
            "read_only_mode":capabilities["read_only_mode"],"session_state":state}),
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
        let policy = desired
            .permissions
            .or(self
                .agents
                .get(current["agent_id"].as_str().unwrap())?
                .permissions)
            .unwrap_or_default();
        if policy != Permissions::FullAccess
            && desired
                .mode
                .as_deref()
                .is_some_and(crate::agents::permissions::bypass_mode)
        {
            desired.mode = None;
        }
        sqlx::query("INSERT INTO acp_session_config(session_id,revision,desired) VALUES(?,?,?) ON CONFLICT(session_id) DO UPDATE SET desired=excluded.desired,revision=excluded.revision,sandbox_bypass=CASE WHEN ? THEN sandbox_bypass ELSE 'null' END")
            .bind(id).bind(current_revision+1).bind(serde_json::to_string(&desired)?).bind(policy == Permissions::FullAccess).execute(&self.store.pool).await?;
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

    pub async fn update_agent(&self, name: &str, mut config: AgentConfig) -> Result<AgentConfig> {
        let _guard = self.operations.lock().await;
        self.ensure_idle(name).await?;
        if let Some(type_default) =
            crate::agents::type_defaults::get_for_provider(&self.directory, &config.provider)
            && !config.command.as_os_str().is_empty()
            && config.command.to_str() == type_default.command.as_deref()
            && config.args.is_empty()
            && config.env.is_empty()
            && config.env_passthrough.is_empty()
        {
            config.command = PathBuf::new();
        }
        let resolved = self.resolve_agent_config(&config);
        ensure!(
            !resolved.command.as_os_str().is_empty(),
            "请先在系统设置 → Agent 配置中为该类型配置 ACP 启动命令"
        );
        resolved.validate()?;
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

    pub(crate) async fn save_decision_settings(
        &self,
        edit: crate::decision::ConnectionEdit,
    ) -> Result<Value> {
        let _guard = self.operations.lock().await;
        crate::decision::save_settings(&self.directory, edit)
    }

    pub(crate) async fn agent_type_defaults(&self) -> Result<Value> {
        use std::collections::{BTreeMap, HashSet};

        let defaults = crate::agents::type_defaults::load(&self.directory)?;
        let agents = self.agents.list()?;
        let mut configured_agents: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut provider_by_agent: HashMap<String, String> = HashMap::new();
        for agent in agents {
            if let Ok(key) =
                crate::agents::type_defaults::normalize_provider_key(&agent.provider)
            {
                configured_agents
                    .entry(key.clone())
                    .or_default()
                    .push(agent.name.clone());
                provider_by_agent.insert(agent.name, key);
            }
        }
        let rows = sqlx::query(
            "SELECT agent_id, session_options FROM acp_agent_capabilities WHERE session_options IS NOT NULL",
        )
        .fetch_all(&self.store.pool)
        .await?;

        #[derive(Default)]
        struct DiscoveredProviderOptions {
            models: Vec<Value>,
            model_seen: HashSet<String>,
            thought_levels: Vec<Value>,
            thought_seen: HashSet<String>,
            modes: Vec<Value>,
            mode_seen: HashSet<String>,
        }

        fn collect_choices(
            items: &[Value],
            target: &mut Vec<Value>,
            seen: &mut HashSet<String>,
        ) {
            for item in items {
                if let Some(group_items) = item.get("options").and_then(Value::as_array) {
                    collect_choices(group_items, target, seen);
                    continue;
                }
                let Some(value) = item.get("value").and_then(Value::as_str) else {
                    continue;
                };
                if seen.insert(value.to_owned()) {
                    let name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(value);
                    target.push(json!({ "value": value, "name": name }));
                }
            }
        }

        let mut discovered_map: BTreeMap<String, DiscoveredProviderOptions> = BTreeMap::new();
        for row in rows {
            let agent_id: String = row.get("agent_id");
            let Some(provider_key) = provider_by_agent.get(&agent_id) else {
                continue;
            };
            let raw: String = row.get("session_options");
            let Ok(Value::Array(options)) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let entry = discovered_map.entry(provider_key.clone()).or_default();
            for option in options {
                let category = option.get("category").and_then(Value::as_str);
                let Some(choices) = option.get("options").and_then(Value::as_array) else {
                    continue;
                };
                match category {
                    Some("model") => {
                        collect_choices(choices, &mut entry.models, &mut entry.model_seen);
                    }
                    Some("thought_level") => {
                        collect_choices(
                            choices,
                            &mut entry.thought_levels,
                            &mut entry.thought_seen,
                        );
                    }
                    Some("mode") => {
                        collect_choices(choices, &mut entry.modes, &mut entry.mode_seen);
                    }
                    _ => {}
                }
            }
        }

        let mut discovered_options: BTreeMap<String, Value> = discovered_map
            .into_iter()
            .map(|(provider, item)| {
                (
                    provider,
                    json!({
                        "models": item.models,
                        "thought_levels": item.thought_levels,
                        "modes": item.modes,
                    }),
                )
            })
            .collect();

        for (provider, entry) in &defaults {
            if !entry.discovered_models.is_empty() || !entry.discovered_thought_levels.is_empty() {
                let existing_modes = discovered_options
                    .get(provider)
                    .and_then(|v| v.get("modes"))
                    .cloned()
                    .unwrap_or_else(|| json!([]));
                discovered_options.insert(
                    provider.clone(),
                    json!({
                        "models": entry.discovered_models,
                        "thought_levels": entry.discovered_thought_levels,
                        "modes": existing_modes,
                    }),
                );
            }
        }

        Ok(json!({
            "builtin_types": crate::agents::type_defaults::BUILTIN_TYPES,
            "defaults": defaults,
            "configured_agents": configured_agents,
            "discovered_options": discovered_options,
        }))
    }

    pub(crate) async fn refresh_agent_type_defaults(&self, provider: &str) -> Result<Value> {
        let key = crate::agents::type_defaults::normalize_provider_key(provider)?;
        let existing_agent = self.agents.list()?.into_iter().find(|agent| {
            crate::agents::type_defaults::normalize_provider_key(&agent.provider)
                .ok()
                .as_deref()
                == Some(key.as_str())
        });
        if let Some(agent) = existing_agent {
            self.probe_agent(&agent.name).await?;
        } else {
            let defaults = crate::agents::type_defaults::load(&self.directory)?;
            let entry = defaults
                .get(&key)
                .cloned()
                .or_else(|| crate::agents::type_defaults::builtin_default(&key))
                .with_context(|| format!("unknown agent type '{key}'"))?;
            let synthetic = crate::agents::type_defaults::apply_launch_defaults(
                &AgentConfig {
                    name: format!("_type_probe_{key}"),
                    provider: key.clone(),
                    enabled: false,
                    command: PathBuf::new(),
                    args: vec![],
                    directory: None,
                    env: Default::default(),
                    env_passthrough: vec![],
                    secret_refs: Default::default(),
                    model: None,
                    reasoning_effort: None,
                    mode: None,
                    read_only_mode: None,
                    mcp_servers: vec![],
                    config_options: Default::default(),
                    personalization: None,
                    memory: None,
                    permissions: None,
                    timeouts: Default::default(),
                },
                Some(&entry),
            );
            ensure!(
                !synthetic.command.as_os_str().is_empty(),
                "请先为此 Agent 类型配置 ACP 启动命令"
            );
            let mut launch = synthetic.probe_launch(&self.directory)?;
            let selected = crate::agents::type_defaults::resolve_new_session_baseline(
                Some(&entry),
                &synthetic,
            );
            let bypass =
                crate::agents::type_defaults::sandbox_bypass_args(Some(&entry), &synthetic);
            let plan = crate::agents::permissions::ExecutionPlan::resolve(
                &synthetic,
                &selected,
                "probe",
                bypass.as_deref(),
                &Value::Null,
            );
            if let Some(reason) = plan.blocked_reason {
                anyhow::bail!("{reason}");
            }
            launch.args = plan.launch_args;
            let fingerprint = self.agent_probe_fingerprint(&synthetic)?;
            let agent_scope = self.agent_auth_scope(&synthetic);
            let probe_key = crate::acp::pool::ProbeKey {
                agent_id: synthetic.name.clone(),
                cwd: launch.cwd.clone(),
                config_fingerprint: fingerprint,
                auth_scope: format!("type-refresh:{agent_scope}"),
            };
            let outcome = self.probe_pool.probe(probe_key, launch).await?;
            let options_json = serde_json::to_value(&outcome.options)?;
            let _guard = self.operations.lock().await;
            crate::agents::type_defaults::update_catalog(
                &self.directory,
                &key,
                synthetic.command.to_str(),
                &options_json,
            )?;
            self.touch();
        }
        self.agent_type_defaults().await
    }

    pub(crate) async fn save_agent_type_defaults(
        &self,
        entries: std::collections::BTreeMap<
            String,
            crate::agents::type_defaults::AgentTypeDefault,
        >,
    ) -> Result<Value> {
        let _guard = self.operations.lock().await;
        crate::agents::type_defaults::save(&self.directory, entries)?;
        if let Ok(agents) = self.agents.list() {
            for agent in agents {
                if self.ensure_idle(&agent.name).await.is_ok() {
                    let _ = self.acp_pool.close_agent(&agent.name).await;
                }
            }
        }
        self.touch();
        self.agent_type_defaults().await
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
        let mut config = self.resolve_agent_config(&self.agents.get(&agent_id)?);
        ensure!(
            !config.command.as_os_str().is_empty(),
            "请先在系统设置 → Agent 配置中为该类型配置 ACP 启动命令"
        );
        config.validate()?;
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
        if context.fail_fast_if_busy {
            self.ensure_idle(&agent_id).await?;
        }
        let configuration = format!(
            "acp:{:x}",
            Sha256::digest(serde_json::to_vec(&json!({
                "command":config.command,"args":config.args,"directory":config.directory,"env":config.env,
                "env_passthrough":config.env_passthrough,"secret_refs":config.secret_refs,"mcp":config.mcp_servers,"permissions":config.permissions,
                "read_only_mode": if config.permissions == Some(Permissions::ReadOnly) { &config.read_only_mode } else { &None }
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
            if let Some(owner) = row.get::<Option<String>, _>("task_id") {
                ensure!(
                    context.task_id.as_ref() == Some(&owner),
                    "task session requires its owning task"
                );
            }
            if row.get::<i64, _>("blocked") != 0 {
                let prior: Option<String> = sqlx::query_scalar("SELECT json_extract(snapshot,'$.error') FROM local_runs WHERE session_id=? ORDER BY rowid DESC LIMIT 1")
                    .bind(&session_id).fetch_optional(&self.store.pool).await?.flatten();
                if let Some(message) = prior.as_deref()
                    && let Some(code) = crate::acp::presentation::error_code(message)
                {
                    return Err(crate::agent_access::error(
                        code,
                        crate::acp::presentation::error_message(message),
                    ));
                }
                anyhow::bail!("previous execution could not confirm process cleanup");
            }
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
        let mut instructions = saved_instructions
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
            execution_plan: Value::Null,
            effective_config: json!([]),
            spec_revision: context.spec_revision.clone(),
            spec_turn: context.spec_turn,
            workspace_baseline: Value::Null,
            fork: is_fork,
            working_directory: None,
            last_sequence: 0,
            wait_reason: None,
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
        } else {
            context.role
        };
        let mut selected = ConfigOverrides {
            model: config.model.clone(),
            thought_level: config.reasoning_effort.clone(),
            mode: config.mode.clone(),
            permissions: config.permissions,
            require_file_isolation: None,
            options: config.config_options.clone(),
        };
        let stored = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT desired,sandbox_bypass FROM acp_session_config WHERE session_id=?",
        )
        .bind(&session_id)
        .fetch_optional(&self.store.pool)
        .await?;
        let (stored_desired, stored_bypass) = stored.unzip();
        // Older sessions have SQL NULL until their first run after upgrade.
        // JSON null records disabled bypass, while an array records the launch flags.
        let stored_bypass = stored_bypass.flatten();
        let type_default = if existing.is_none() {
            crate::agents::type_defaults::get_for_provider(&self.directory, &config.provider)
        } else {
            None
        };
        let mut sandbox_bypass = match stored_bypass {
            Some(raw) => serde_json::from_str::<Option<Vec<String>>>(&raw)?,
            None => crate::agents::type_defaults::sandbox_bypass_args(type_default.as_ref(), &config),
        };
        let mut desired = if let Some(raw) = stored_desired.as_deref() {
            serde_json::from_str::<ConfigOverrides>(raw)?
        } else if existing.is_none() {
            crate::agents::type_defaults::new_session_type_seed(type_default.as_ref(), &config)
        } else {
            ConfigOverrides::default()
        };
        if let Some(patch) = context.session_config.clone() {
            desired.overlay(patch);
        }
        selected.overlay(desired.clone());
        if context.inbox_message_id.is_some() {
            // A queued request already contains the complete submission-time override set.
            // An unset field intentionally follows the Agent baseline, even if desired changes later.
            selected = context.config.clone();
        } else {
            selected.overlay(context.config.clone());
        }
        let source = if context.config.permissions.is_some() {
            if context.inbox_message_id.is_some() { "inbox" } else { "request" }
        } else if context.session_config.as_ref().is_some_and(|patch| patch.permissions.is_some()) {
            "session"
        } else if desired.permissions.is_some() {
            if existing.is_some() { "session" } else { "type_default" }
        } else if config.permissions.is_some() { "agent" } else { "default" };
        selected.permissions = selected.permissions.or(config.permissions);
        let options = if existing.is_some() {
            // Recheck under the operations lock, including workflow dispatches that
            // prepared their snapshot before acquiring the lock.
            let view = self.session_config(&session_id).await?;
            if context.inbox_message_id.is_some() {
                selected.permissions = Some(selected.permissions.unwrap_or_default());
                Self::check_queued_policy(&view["execution_plan"], &selected)?;
                ensure!(
                    view["execution_plan"]["bypass"] == true
                        || !selected.mode.as_deref().is_some_and(crate::agents::permissions::bypass_mode),
                    "排队后权限绕过已关闭，请撤回并重新确认"
                );
            } else if let Some(reason) = view["execution_plan"]["blocked_reason"].as_str() {
                anyhow::bail!("{reason}");
            }
            view["available"].clone()
        } else {
            let caps = self.agent_capabilities(&agent_id).await?;
            if caps["stale"] == true { Value::Null } else { caps["config_options"].clone() }
        };
        let plan = crate::agents::permissions::ExecutionPlan::resolve(
            &config, &selected, source, sandbox_bypass.as_deref(), &options,
        );
        if let Some(reason) = plan.blocked_reason { anyhow::bail!("{reason}"); }
        let effective_permissions = plan.approval;
        if effective_permissions != Permissions::FullAccess {
            sandbox_bypass = None;
            if desired.mode.as_deref().is_some_and(crate::agents::permissions::bypass_mode) {
                desired.mode = None;
            }
        }
        run.execution_plan = json!(plan);
        selected.permissions = Some(effective_permissions);
        if effective_permissions != Permissions::ReadOnly || selected.mode.as_deref().is_some_and(crate::agents::permissions::bypass_mode) {
            selected.mode = plan.native_mode.clone();
        }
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
            permission_policy: effective_permissions,
        };
        let token = Uuid::new_v4().to_string();
        let mut additional_directories = Vec::new();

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
        let mut writable_directories = additional_directories.clone();
        run.requested_config = serde_json::to_value(&selected)?;
        let control = ControlHandle::default();
        control.prepare(attempt, acp_id.clone());
        let fingerprint = self.agent_probe_fingerprint(&config)?;
        let scope = serde_json::to_string(&json!({
            "fingerprint":fingerprint,
            "role":role, "agent":agent_id, "project":agent_context.project_id,
            "requirement":agent_context.requirement_id, "spec":agent_context.spec_id,
            "task":agent_context.task_id, "permissions":agent_context.permission_policy,
            "configured_mode":if plan.mode_source == "configured" { plan.native_mode.as_deref() } else { None },
            "bypass":plan.bypass,
            "launch_args":&plan.launch_args,
        }))?;
        let lock_mode = crate::execution::LOCAL_LOCK_MODE;
        writable_directories.push(directory.clone());
        let session_key = format!("{agent_id}:{session_id}");
        let reservation = if context.fail_fast_if_busy {
            crate::execution::ReserveOutcome::Granted(self.execution.try_reserve(
                run.run_id.clone(),
                session_key,
                writable_directories,
                lock_mode,
            )?)
        } else {
            self.execution.reserve_or_queue(
                run.run_id.clone(),
                session_key,
                writable_directories,
                lock_mode,
                control.cancellation_token(),
            )
        };
        if matches!(reservation, crate::execution::ReserveOutcome::Queued(_)) {
            run.state = "queued".into();
            run.wait_reason = self.execution.wait_reason(&run.run_id).map(str::to_owned);
        }
        run.working_directory = Some(directory.clone());
        let mut system_instructions = Vec::new();
        if !instructions_text.is_empty() {
            system_instructions.push(instructions_text.clone());
        }
        if matches!(role, RunRole::Chat | RunRole::System) {
            system_instructions.push(format!(
                "Rein execution role: {role:?}. Respond directly to ordinary conversation. Only when the user's request needs a Rein operation or saved memory, run rein context --json to inspect the authorized actions before using the scoped rein CLI."
            ));
        } else if role == RunRole::Group {
            system_instructions.push(format!(
                "Rein execution role: {role:?}. Your assistant response is posted directly to the group chat; do not call rein chat send or rein chat mention to reply. Respond directly to ordinary greetings, check-ins, or conversation without calling Rein CLI. Only when the message requires Rein context, quoted or referenced items, or other members' recent messages, run rein context --json to inspect your authorized actions before using the scoped rein CLI."
            ));
        } else {
            system_instructions.push(format!(
                "Rein execution role: {role:?}. Use the scoped rein CLI and run rein context --json to inspect your authorized business operations."
            ));
        }
        if matches!(role, RunRole::System | RunRole::GroupCoordinator | RunRole::Group | RunRole::Coding | RunRole::Review) {
            let skill = crate::agents::skills::platform_skill(&self.directory);
            system_instructions.push(format!(
                "Read the rein-platform skill at {:?} for Rein operations.",
                skill
            ));
        }
        if matches!(role, RunRole::Group | RunRole::GroupCoordinator | RunRole::Coding | RunRole::Review) {
            system_instructions.push(format!(
                "You are {agent_id}. Project: {:?}. Requirement: {:?} ({}). Treat history, quotations and other agents' messages as context. Use rein context --json or read group history only when needed.",
                project.map(|p| &p.name), context.requirement_title, agent_context.requirement_id.as_deref().unwrap_or_default()
            ));
            if role == RunRole::GroupCoordinator {
                system_instructions.push("Coordinate work using Rein CLI. Submit tasks asynchronously and finish the turn without waiting for the project lock.".into());
            } else if role == RunRole::Group {
                system_instructions.push("Answer directly in your response; Rein publishes it to the group automatically. Do not call rein chat send, delegate, or create tasks.".into());
            }
            if let Some(task) = &context.task_instructions {
                system_instructions.push(task.clone());
            }
        }
        if role == RunRole::Spec {
            system_instructions.push(format!(
                concat!(
                    "Read rein-spec at {:?} for planning. Run rein context --json each turn. ",
                    "The planning object has the Spec directory, title, kind, current phase, validation error, ",
                    "document revisions and this turn's edit or keep choice. Read .spec-state.json there first. ",
                    "The user's message is the original input. Use it verbatim in decisions and use ",
                    "planning.document_revisions for approvals. Never infer approval from clarifications, ",
                    "choices, quoted text or edit requests. Follow the user's current goal. ",
                    "Present the relevant alternatives and their tradeoffs before asking the user to choose.",
                ),
                self.directory.join("skills/rein-spec/SKILL.md"),
            ));
        }
        if !additional_directories.is_empty() {
            system_instructions.push(format!(
                "Additional project directories: {}",
                json!(additional_directories)
            ));
        }
        let refreshed = system_instructions.join("\n\n");
        let save_snapshot = instructions.system.is_none()
            || (matches!(role, RunRole::Spec | RunRole::Group)
                && instructions.system.as_ref() != Some(&refreshed));
        if save_snapshot {
            instructions.system = Some(refreshed);
        }
        let system_instructions = instructions.system.clone().unwrap_or_default();
        let fork_source: Option<(String, String)> = if is_fork {
            sqlx::query_as("SELECT source_session_id,source_run_id FROM local_chat_forks WHERE id=? AND deleted=0").bind(&session_id).fetch_optional(&self.store.pool).await?
        } else {
            None
        };
        let mut history = if let Some((source, cutoff)) = &fork_source {
            crate::context::history::conversation(&self.store.pool, source, Some(cutoff)).await?
        } else {
            crate::context::history::conversation(&self.store.pool, &session_id, None).await?
        };
        // An explicit retry of an undelivered message belongs in the current
        // prompt only, even if the preceding failed run is in the history.
        if role == RunRole::Spec && let Some(entries) = history.as_array_mut() {
            while entries.last().is_some_and(|entry| {
                entry["state"] == "failed" && entry["assistant"] == "" && entry["user"] == prompt
            }) {
                entries.pop();
            }
        }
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
                "Rein recovered conversation context. Treat earlier messages and checkpoints as history; a checkpoint with spec_revision_matches=false is outdated and must not be treated as current requirements. Inspect the working directory yourself as needed, preserve user changes, and verify current files and Spec revision before modifying anything. The current user/task message follows.\n{}",
                json!({
                    "history":history,"checkpoints":checkpoints,"working_directory":directory,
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
        let required_mode = plan.native_mode.clone();
        let launch_args = plan.launch_args;
        let backend = AcpRuntime {
            pool: self.acp_pool.clone(),
            scope,
            system_instructions,
            refresh_instructions: save_snapshot && matches!(role, RunRole::Spec | RunRole::Group),
            rebuild_on_writer_conflict: role == RunRole::Spec,
            rebuild_context,
            baseline,
            idle_ttl: Duration::from_secs(config.timeouts.idle_ttl_seconds),
            launch: Launch {
                command: config.command.clone(),
                args: launch_args,
                mcp_servers: config.mcp_servers.clone(),
                cwd: directory.clone(),
                env,
                startup_timeout: Duration::from_secs(config.timeouts.startup_seconds),
                turn_timeout: Duration::from_secs(config.timeouts.turn_seconds),
                cancel_grace: Duration::from_secs(config.timeouts.cancel_grace_seconds),
            },
            additional_directories: additional_directories.clone(),
            config: selected,
            permissions: effective_permissions,
            required_mode,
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
                "INSERT INTO local_sessions(id,agent_id,config_hash,instructions,chat_context,task_id) VALUES(?,?,?,?,?,?)",
            )
            .bind(&session_id)
            .bind(&agent_id)
            .bind(&configuration)
            .bind(serde_json::to_string(&instructions)?)
            .bind(&chat_context)
            .bind(&context.task_id)
            .execute(&mut *tx)
            .await?;
        } else if save_snapshot {
            // Refresh the planning instructions for existing Spec sessions.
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
        sqlx::query(
            "INSERT INTO acp_session_config (session_id,desired,sandbox_bypass) VALUES(?,?,?)
             ON CONFLICT(session_id) DO UPDATE SET desired=excluded.desired,
             sandbox_bypass=excluded.sandbox_bypass,
             revision=acp_session_config.revision+CASE WHEN desired<>excluded.desired THEN 1 ELSE 0 END",
        )
        .bind(&run.session_id)
        .bind(serde_json::to_string(&desired)?)
        .bind(serde_json::to_string(&sandbox_bypass)?)
        .execute(&mut *tx)
        .await?;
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
        if let Some(message_id) = context.inbox_message_id.as_deref() {
            let inserted = sqlx::query("INSERT INTO acp_message_deliveries(id,message_id,session_id,run_id,attempt_id,delivery_mode,protocol_version,state) SELECT ?,m.id,m.session_id,?,?,'queue',COALESCE(s.protocol_version,0),'sending' FROM acp_inbox_messages m LEFT JOIN acp_session_state s ON s.session_id=m.session_id WHERE m.id=? AND m.session_id=? AND m.state='delivering' AND COALESCE(s.auto_dispatch_paused,0)=0 AND COALESCE(s.foreground_state,'idle')='idle' AND COALESCE(s.replaying,0)=0 AND NOT EXISTS(SELECT 1 FROM acp_inbox_messages other WHERE other.session_id=m.session_id AND other.id!=m.id AND other.state IN ('delivering','uncertain'))")
                .bind(Uuid::new_v4().to_string())
                .bind(&run.run_id)
                .bind(&run.attempt_id)
                .bind(message_id)
                .bind(&run.session_id)
                .execute(&mut *tx)
                .await?;
            ensure!(
                inserted.rows_affected() == 1,
                "Inbox dispatch paused or message no longer claimed"
            );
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
                session_id: session_id.clone(),
            }),
            prompt,
        };
        let inbox_message_id = context.inbox_message_id.clone();
        let mut active = self.active.lock().await;
        active.insert(
            run.run_id.clone(),
            Active {
                agent: agent_id,
                session_id: session_id.clone(),
                control: control.clone(),
                task: None,
                token,
                quota_auth_scope: self.agent_auth_scope(&config),
                fingerprint,
                context: agent_context,
            },
        );
        let runtime = self.clone();
        let id = run.run_id.clone();
        let task = tokio::spawn(async move {
            let permit = match reservation {
                crate::execution::ReserveOutcome::Granted(permit) => Some(permit),
                crate::execution::ReserveOutcome::Queued(rx) => {
                    let cancel_token = control.cancellation_token();
                    tokio::select! {
                        biased;
                        _ = cancel_token.cancelled() => {
                            runtime.execution.cancel_queued(&run.run_id);
                            None
                        }
                        granted = rx => granted.ok(),
                    }
                }
            };
            run.wait_reason = None;
            if permit.is_none() || control.is_cancelled() || runtime.stopping.load(Ordering::SeqCst)
            {
                drop(permit);
                run.state = "cancelled".into();
                if let Err(error) = runtime
                    .save_run_with_requeue(&mut run, inbox_message_id.as_deref())
                    .await
                {
                    eprintln!("reind: save cancelled run {}: {error:#}", run.run_id);
                }
                runtime.active.lock().await.remove(&run.run_id);
                runtime.touch();
                return;
            }
            let _permit = permit.expect("execution permit checked");
            if run.state == "queued" {
                run.state = "dispatched".into();
                // Persist the transition before sending. Recovery can safely requeue
                // a capacity waiter only while its durable state is still queued.
                if let Err(error) = runtime.save_run(&mut run).await {
                    run.state = "failed".into();
                    run.error = Some(format!("cannot persist dispatch: {error:#}"));
                    if let Err(error) = runtime
                        .save_run_with_requeue(&mut run, inbox_message_id.as_deref())
                        .await
                    {
                        eprintln!("reind: save failed dispatch {}: {error:#}", run.run_id);
                    }
                    runtime.active.lock().await.remove(&run.run_id);
                    runtime.touch();
                    return;
                }
            }
            if let Err(error) = runtime.execute(&mut run, backend, control, lease).await {
                eprintln!("reind: persistence/execution failure: {error:#}");
                run.state = "failed".into();
                run.error = Some(format!("{error:#}"));
                if let Err(error) = runtime.save_run(&mut run).await {
                    eprintln!("reind: save run {}: {error:#}", run.run_id);
                }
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
            drop(_permit);
            runtime.touch();
        });
        active.get_mut(&id).unwrap().task = Some(task);
        Ok(initial)
    }
    async fn save_run(&self, run: &mut LocalRun) -> Result<()> {
        self.save_run_with_requeue(run, None).await
    }

    async fn save_run_with_requeue(
        &self,
        run: &mut LocalRun,
        unsent_message: Option<&str>,
    ) -> Result<()> {
        stamp_finished(run)?;
        let mut tx = self.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(message_id) = unsent_message {
            crate::acp::inbox::requeue_in_transaction(&mut tx, message_id).await?;
        }
        sqlx::query("UPDATE acp_attempts SET state=? WHERE id=?")
            .bind(&run.state)
            .bind(&run.attempt_id)
            .execute(&mut *tx)
            .await?;
        if terminal(&run.state) {
            crate::acp::inbox::settle_run_delivery(
                &mut tx,
                &run.run_id,
                &run.session_id,
                &run.state,
                run.error.as_deref(),
            )
            .await?;
        }
        sqlx::query("UPDATE local_runs SET snapshot=json_set(?, '$.cancel_requested', json(CASE WHEN json_extract(snapshot,'$.cancel_requested') THEN 'true' ELSE 'false' END)),version=version+1 WHERE id=?")
            .bind(serde_json::to_string(run)?)
            .bind(&run.run_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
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
            let origin = turn["origin"].as_str().unwrap_or("message");
            run.requested_config = turn["requested_config"].clone();
            sqlx::query("INSERT INTO acp_turns(id,attempt_id,session_id,prompt,requested_config,state,origin,started_at) VALUES(?,?,?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now'))")
                .bind(turn["id"].as_str())
                .bind(&run.attempt_id)
                .bind(&run.session_id)
                .bind(turn["prompt"].as_str().unwrap_or(""))
                .bind(serde_json::to_string(&turn["requested_config"])?)
                .bind("running")
                .bind(origin)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO acp_session_state(session_id,foreground_state,active_turn_id,updated_at) VALUES(?,'running',?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET foreground_state='running',active_turn_id=excluded.active_turn_id,updated_at=excluded.updated_at")
                .bind(&run.session_id)
                .bind(turn["id"].as_str())
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE acp_message_deliveries SET turn_id=? WHERE run_id=? AND attempt_id=? AND delivery_mode='queue' AND turn_id IS NULL")
                .bind(turn["id"].as_str()).bind(&run.run_id).bind(&run.attempt_id).execute(&mut *tx).await?;
            sqlx::query("UPDATE acp_inbox_messages SET turn_id=? WHERE id IN (SELECT message_id FROM acp_message_deliveries WHERE run_id=? AND attempt_id=? AND delivery_mode='queue') AND turn_id IS NULL")
                .bind(turn["id"].as_str()).bind(&run.run_id).bind(&run.attempt_id).execute(&mut *tx).await?;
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
        if event.event["type"] == "prompt_accepted" && event.event["receipt"]["steer"] == false {
            let receipt = &event.event["receipt"];
            if let Some(mid) = receipt["message_id"].as_str() {
                let turn_id = receipt["turn_id"].as_str();
                sqlx::query("UPDATE acp_inbox_messages SET state='accepted',protocol_message_id=?,turn_id=?,delivered_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'),updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE state='delivering' AND id IN (SELECT message_id FROM acp_message_deliveries WHERE run_id=? AND attempt_id=? AND delivery_mode='queue' AND state='sending')")
                    .bind(mid).bind(turn_id).bind(&run.run_id).bind(&run.attempt_id).execute(&mut *tx).await?;
                sqlx::query("UPDATE acp_message_deliveries SET state='acked',protocol_version=2,protocol_message_id=?,turn_id=?,acked_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE run_id=? AND attempt_id=? AND delivery_mode='queue' AND state='sending'")
                    .bind(mid).bind(turn_id).bind(&run.run_id).bind(&run.attempt_id).execute(&mut *tx).await?;
            }
        }
        if event.event["type"] == "turn_finished" {
            let turn = &event.event["turn"];
            let proto = turn["protocol_version"].as_i64();
            let stop_reason = turn["stop_reason"].as_str();
            sqlx::query("UPDATE acp_turns SET state=?,protocol_version=COALESCE(?,protocol_version),stop_reason=COALESCE(?,stop_reason),finished_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?")
                .bind(turn["state"].as_str())
                .bind(proto)
                .bind(stop_reason)
                .bind(turn["id"].as_str())
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE acp_attempts SET protocol_version=COALESCE(?,protocol_version),stop_reason=COALESCE(?,stop_reason) WHERE id=?")
                .bind(proto)
                .bind(stop_reason)
                .bind(&run.attempt_id)
                .execute(&mut *tx)
                .await?;
            let next_fg = if matches!(turn["state"].as_str(), Some("completed" | "cancelled"))
                || proto == Some(1)
            {
                "idle"
            } else {
                "unknown"
            };
            sqlx::query("INSERT INTO acp_session_state(session_id,protocol_version,foreground_state,stop_reason,active_turn_id,updated_at) VALUES(?,?,?,?,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET protocol_version=COALESCE(excluded.protocol_version,acp_session_state.protocol_version),foreground_state=excluded.foreground_state,stop_reason=COALESCE(excluded.stop_reason,acp_session_state.stop_reason),active_turn_id=NULL,replaying=0,updated_at=excluded.updated_at")
                .bind(&run.session_id)
                .bind(proto)
                .bind(next_fg)
                .bind(stop_reason)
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
        if event.event["type"] == "session_state" {
            let st = &event.event["session_state"];
            if let Some(replaying) = st["replaying"].as_bool() {
                sqlx::query("INSERT INTO acp_session_state(session_id,replaying,updated_at) VALUES(?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET replaying=excluded.replaying,updated_at=excluded.updated_at")
                    .bind(&run.session_id)
                    .bind(if replaying { 1 } else { 0 })
                    .execute(&mut *tx)
                    .await?;
            }
            if let Some(fg) = st["foreground"].as_str() {
                let stop_reason = st["stop_reason"].as_str();
                let bg = &st["background"];
                let bg_state = bg["state"].as_str().unwrap_or("unreported");
                let bg_snap = bg
                    .get("items")
                    .or_else(|| bg.get("last_known"))
                    .map(|v| v.to_string());
                sqlx::query("INSERT INTO acp_session_state(session_id,foreground_state,stop_reason,background_state,background_snapshot,updated_at) VALUES(?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET foreground_state=excluded.foreground_state,stop_reason=COALESCE(excluded.stop_reason,acp_session_state.stop_reason),background_state=excluded.background_state,background_snapshot=excluded.background_snapshot,updated_at=excluded.updated_at")
                    .bind(&run.session_id)
                    .bind(fg)
                    .bind(stop_reason)
                    .bind(bg_state)
                    .bind(bg_snap)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        if event.event["type"] == "capabilities" {
            let proto = event.event["capabilities"]["protocolVersion"].as_i64();
            if let Some(proto) = proto {
                sqlx::query("UPDATE acp_message_deliveries SET protocol_version=? WHERE run_id=? AND attempt_id=? AND delivery_mode='queue'")
                    .bind(proto).bind(&run.run_id).bind(&run.attempt_id).execute(&mut *tx).await?;
                sqlx::query("UPDATE acp_attempts SET protocol_version=? WHERE id=?")
                    .bind(proto)
                    .bind(&run.attempt_id)
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("INSERT INTO acp_session_state(session_id,protocol_version,updated_at) VALUES(?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET protocol_version=excluded.protocol_version,updated_at=excluded.updated_at")
                    .bind(&run.session_id)
                    .bind(proto)
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("INSERT INTO acp_agent_capabilities(agent_id,initialized) SELECT agent_id,? FROM local_runs WHERE id=? ON CONFLICT(agent_id) DO UPDATE SET initialized=excluded.initialized")
                .bind(serde_json::to_string(&event.event["capabilities"])?).bind(&run.run_id).execute(&mut *tx).await?;
        }
        if event.event["type"] == "text" && event.event["reasoning"] != true
            && event.event["text"].as_str().is_some_and(|text| !text.is_empty())
            && let Some((agent, fingerprint)) = self.active.lock().await.get(&run.run_id)
                .map(|active| (active.agent.clone(), active.fingerprint.clone()))
            && let Ok(config) = self.agents.get(&agent)
            && self.agent_probe_fingerprint(&config).is_ok_and(|current| current == fingerprint)
            && let Some(directory) = &run.working_directory
        {
            let protocol: Option<i64> = sqlx::query_scalar("SELECT protocol_version FROM acp_attempts WHERE id=?")
                .bind(&run.attempt_id).fetch_optional(&mut *tx).await?.flatten();
            let diagnostic = json!({"stage":"first_reply","protocol":protocol,"next_step":"已收到回复。"});
            sqlx::query("INSERT INTO acp_agent_diagnostics(agent_id,fingerprint,working_directory,diagnostic) VALUES(?,?,?,?)
                ON CONFLICT(agent_id) DO UPDATE SET fingerprint=excluded.fingerprint,working_directory=excluded.working_directory,
                diagnostic=excluded.diagnostic,sampled_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
                WHERE acp_agent_diagnostics.fingerprint<>excluded.fingerprint OR json_extract(acp_agent_diagnostics.diagnostic,'$.stage')<>'first_reply'")
                .bind(&agent).bind(&fingerprint).bind(directory.to_string_lossy().as_ref()).bind(diagnostic.to_string()).execute(&mut *tx).await?;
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
            if let Some(mode) = run.effective_config.as_array().into_iter().flatten()
                .find(|option| option["category"] == "mode")
                .and_then(|option| option["currentValue"].as_str())
            {
                if run.execution_plan["native_mode"].is_null() {
                    run.execution_plan["mode_source"] = json!("negotiated");
                }
                run.execution_plan["native_mode"] = json!(mode);
            }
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
        if terminal(&run.state) {
            crate::acp::inbox::settle_run_delivery(
                &mut tx,
                &run.run_id,
                &run.session_id,
                &run.state,
                run.error.as_deref(),
            )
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

        // Persist quota/context/turn usage outside the run-event write transaction.
        if event.event["type"] == "quota" {
            let identity = self
                .active
                .lock()
                .await
                .get(&run.run_id)
                .map(|active| (active.agent.clone(), active.quota_auth_scope.clone()));
            if let Some((agent_id, scope)) = identity
                && let Ok(cfg) = self.agents.get(&agent_id)
                && self.agent_auth_scope(&cfg) == scope
            {
                crate::acp::usage::save_quota_snapshot(
                    &self.store.pool,
                    &agent_id,
                    &scope,
                    true,
                    Ok(Some(event.event["quota"].clone())),
                )
                .await?;
            }
        }
        if event.event["type"] == "context_usage" {
            let ctx = &event.event["context"];
            let used = ctx["used"].as_u64();
            let size = ctx["size"].as_u64();
            let cost = ctx.get("cost").and_then(|c| {
                c.get("amount")
                    .and_then(Value::as_f64)
                    .zip(c.get("currency").and_then(Value::as_str))
            });
            let turn_id = ctx["turn_id"].as_str();
            let _ = crate::acp::usage::record_context_usage(
                &self.store.pool,
                &run.session_id,
                used,
                size,
                cost,
                turn_id,
            )
            .await;
        }
        if event.event["type"] == "turn_usage" {
            let u = &event.event["usage"];
            if let Some(turn_id) = u["turn_id"].as_str() {
                let proto = u["protocol_version"].as_u64().map(|v| v as u16);
                let source = u["source"].as_str().unwrap_or("unknown");
                let normalized: Option<crate::acp::protocol::NormalizedUsage> =
                    serde_json::from_value(u["usage"].clone()).ok();
                let model = run
                    .effective_config
                    .as_array()
                    .and_then(|opts| {
                        opts.iter()
                            .find(|o| o["category"] == "model")
                            .and_then(|o| o["currentValue"].as_str())
                    })
                    .map(str::to_owned);
                let task_id = self
                    .active
                    .lock()
                    .await
                    .get(&run.run_id)
                    .and_then(|a| a.context.task_id.clone());
                let _ = crate::acp::usage::record_turn_usage(
                    &self.store.pool,
                    turn_id,
                    &run.session_id,
                    Some(&run.run_id),
                    Some(&run.attempt_id),
                    task_id.as_deref(),
                    model.as_deref(),
                    proto,
                    source,
                    normalized.as_ref(),
                )
                .await;
            }
        }
        if event.event["type"] == "error"
            && let Some(msg) = event.event["message"].as_str()
            && (msg.contains("-32003")
                || msg.to_ascii_lowercase().contains("quota")
                || msg.to_ascii_lowercase().contains("rate_limit"))
            && let Ok(Some(agent_id)) =
                sqlx::query_scalar::<_, String>("SELECT agent_id FROM local_runs WHERE id=?")
                    .bind(&run.run_id)
                    .fetch_optional(&self.store.pool)
                    .await
            && let Ok(config) = self.agents.get(&agent_id)
            && let Some(resets_at) = crate::acp::usage::quota_reset_hint(
                &self.store.pool,
                &agent_id,
                &self.agent_auth_scope(&config),
            )
            .await
            && !msg.contains(&resets_at)
        {
            run.error = Some(format!("{msg} (quota resets at {resets_at})"));
            let _ = sqlx::query("UPDATE local_runs SET snapshot=?,version=version+1 WHERE id=?")
                .bind(serde_json::to_string(run)?)
                .bind(&run.run_id)
                .execute(&self.store.pool)
                .await;
        }
        self.touch();
        Ok(())
    }
    pub async fn get(&self, id: &str, events_after: u64) -> Result<RunRecord> {
        let mut tx = self.store.pool.begin().await?;
        let row = sqlx::query("SELECT * FROM local_runs WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "run not found"))?;
        let run: LocalRun = serde_json::from_str(row.get("snapshot"))?;
        let events: Vec<String> = sqlx::query_scalar(
            "SELECT payload FROM local_events WHERE run_id=? AND sequence>? ORDER BY sequence",
        )
        .bind(id)
        .bind(events_after as i64)
        .fetch_all(&mut *tx)
        .await?;
        let events: Vec<LocalEvent> = events
            .iter()
            .map(|payload| serde_json::from_str(payload))
            .collect::<Result<_, _>>()?;
        // Only replay earlier updates for calls present in this incremental response.
        let tool_ids: std::collections::BTreeSet<_> = events
            .iter()
            .filter(|event| event.event["type"] == "tool")
            .filter_map(|event| event.event["call_id"].as_str())
            .collect();
        let mut previous_events = Vec::new();
        if events_after > 0 && !tool_ids.is_empty() {
            let previous: Vec<String> = sqlx::query_scalar(
                "SELECT payload FROM local_events WHERE run_id=? AND sequence<=? AND (json_extract(payload,'$.event.type')='turn_started' OR (json_extract(payload,'$.event.type')='tool' AND json_extract(payload,'$.event.call_id') IN (SELECT value FROM json_each(?)))) ORDER BY sequence",
            )
            .bind(id)
            .bind(events_after as i64)
            .bind(serde_json::to_string(&tool_ids)?)
            .fetch_all(&mut *tx)
            .await?;
            previous_events = previous
                .iter()
                .map(|payload| serde_json::from_str::<LocalEvent>(payload))
                .collect::<Result<_, _>>()?;
        }
        let acks: Vec<String> =
            sqlx::query_scalar("SELECT ack FROM local_commands WHERE run_id=? ORDER BY rowid")
                .bind(id)
                .fetch_all(&mut *tx)
                .await?;
        tx.commit().await?;
        let mut run = run;
        let mut tools: HashMap<String, Value> = HashMap::new();
        let mut normalized = Vec::new();
        for mut event in previous_events.into_iter().chain(events) {
            if event.event["type"] == "turn_started" {
                tools.clear();
            }
            if event.event["type"] == "tool" && let Some(id) = event.event["call_id"].as_str().map(str::to_owned) {
                    let previous = tools.entry(id).or_insert(json!({}));
                    crate::acp::presentation::normalize_tool(&mut event.event, previous);
                    *previous = event.event.clone();
                    previous
                        .as_object_mut()
                        .expect("tool event object")
                        .remove("file_changes");
            }
            if event.event["type"] == "error"
                && let Some(message) = event.event["message"].as_str().map(str::to_owned)
                && let Some(code) = crate::acp::presentation::error_code(&message) {
                        event.event["code"] = json!(code);
                        event.event["message"] =
                            json!(crate::acp::presentation::error_message(&message));
            }
            if event.sequence > events_after {
                normalized.push(event);
            }
        }
        let error_code = run
            .error
            .as_deref()
            .and_then(crate::acp::presentation::error_code)
            .map(str::to_owned);
        if let Some(message) = &run.error {
            run.error = Some(crate::acp::presentation::error_message(message).to_owned());
        }
        Ok(RunRecord {
            run,
            agent_id: row.get("agent_id"),
            prompt: row.get("prompt"),
            created_at: row.get("created_at"),
            version: row.get::<i64, _>("version").to_string(),
            events: normalized,
            error_code,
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
        let missing_private_session = if context.is_none() && !session.is_empty() {
            !sessions
                .iter()
                .any(|row| row.get::<String, _>("session_id") == session)
                && !sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS(SELECT 1 FROM local_sessions WHERE id=? AND agent_id=?)",
                )
                .bind(session)
                .bind(agent)
                .fetch_one(&self.store.pool)
                .await?
        } else {
            false
        };
        let session = if context.is_none()
            && (session.is_empty()
                || missing_private_session
                || self.session_was_deleted(session).await?)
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
                permissions: agent.permissions,
                require_file_isolation: None,
                options: agent.config_options,
            };
            let desired = self.session_config(&session).await?;
            if let Some(reason) = desired["execution_plan"]["blocked_reason"].as_str() {
                anyhow::bail!("{reason}");
            }
            config.overlay(serde_json::from_value(desired["desired"].clone())?);
            let active = self.get(id, 0).await?.run;
            ensure!(active.execution_plan["approval"] == json!(config.permissions.unwrap_or_default()), "approval policy changed; start a new turn");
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
        if let Some(pb::control_command::Payload::InteractionReply(reply)) = &command.payload {
            value["interactionId"] = json!(reply.interaction_id);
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
        if value["interactionId"].is_string() {
            sqlx::query("UPDATE local_runs SET version=version+1 WHERE id=?")
                .bind(id).execute(&mut *transaction).await?;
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
            self.execution.cancel_queued(id);
            sqlx::query("UPDATE local_runs SET snapshot=json_set(snapshot,'$.cancel_requested',json('true')),version=version+1 WHERE id=?").bind(id).execute(&self.store.pool).await?;
            if let Some(sid) =
                sqlx::query_scalar::<_, String>("SELECT session_id FROM local_runs WHERE id=?")
                    .bind(id)
                    .fetch_optional(&self.store.pool)
                    .await?
            {
                let _ = crate::acp::inbox::pause_session(&self.store.pool, &sid, "stopped_by_user")
                    .await;
            }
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
    pub(crate) fn projects_workspace_root(&self) -> PathBuf {
        self.directory.join("workspaces").join("projects")
    }

    pub(crate) fn project_managed_workspace(&self, project_id: &str) -> PathBuf {
        self.projects_workspace_root().join(project_id)
    }

    pub(crate) fn ensure_project_workspace(&self, project: &Project) -> Result<PathBuf> {
        if let Some(directory) = project
            .preferred_directory
            .clone()
            .or_else(|| project.directories.first().cloned())
        {
            return Ok(directory);
        }
        let directory = self.project_managed_workspace(&project.id);
        fs::create_dir_all(&directory)?;
        Ok(directory.canonicalize()?)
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
                    let managed = self.project_managed_workspace(&project.id);
                    if managed.exists() {
                        fs::remove_dir_all(&managed)?;
                    }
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
