//! Durable Spec state and a shared Todo queue. Agent execution remains in LocalRuntime.
mod chat_sessions;
mod coordination;
pub(crate) use coordination::CoordinationOrigin;
mod group_chat;
pub(crate) use group_chat::GroupPost;
mod markdown;
mod plan_changes;
mod spec_chat;
pub use spec_chat::PlanningOptions;
pub(crate) use spec_chat::SpecTurn;
mod spec_runtime;
mod task_messages;
mod task_runtime;

use crate::local::{ChatContext, LocalRuntime, RunContext, TaskStatus};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::Mutex;
use uuid::Uuid;

pub const DEFAULT_MAX_REPAIR_ROUNDS: u32 = 3;
fn default_max_repair_rounds() -> u32 {
    DEFAULT_MAX_REPAIR_ROUNDS
}
fn is_default_max_repair_rounds(value: &u32) -> bool {
    *value == DEFAULT_MAX_REPAIR_ROUNDS
}
fn is_zero_u32(value: &u32) -> bool {
    *value == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub main_agent: Option<String>,
    pub coding_agents: Vec<String>,
    pub review_agents: Vec<String>,
    pub automatic: bool,
    #[serde(
        default = "default_max_repair_rounds",
        skip_serializing_if = "is_default_max_repair_rounds"
    )]
    pub max_repair_rounds: u32,
    /// Zero allows every enabled member.
    #[serde(skip_serializing_if = "is_zero_u32")]
    pub max_discussion_members: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            main_agent: None,
            coding_agents: Vec::new(),
            review_agents: Vec::new(),
            automatic: false,
            max_repair_rounds: DEFAULT_MAX_REPAIR_ROUNDS,
            max_discussion_members: 0,
        }
    }
}
// Only persisted snapshots may contain the former independent assignment.
fn restore_settings<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Settings, D::Error> {
    let mut fields = serde_json::Map::deserialize(deserializer)?;
    fields.remove("manage_system");
    let legacy = fields.remove("system_agent");
    let mut settings: Settings =
        serde_json::from_value(fields.into()).map_err(serde::de::Error::custom)?;
    if let Some(serde_json::Value::String(manager)) = legacy {
        settings.main_agent.get_or_insert(manager);
    }
    Ok(settings)
}

#[test]
fn migrate_main_agent() {
    for (planner, manager, expected) in [
        (Some("a"), None, "a"),
        (None, Some("b"), "b"),
        (Some("a"), Some("a"), "a"),
        (Some("a"), Some("b"), "a"),
    ] {
        let mut snapshot = serde_json::to_value(Snapshot::default()).unwrap();
        snapshot["settings"] = serde_json::json!({"main_agent": planner, "system_agent": manager, "manage_system": false});
        let restored: Snapshot = serde_json::from_value(snapshot).unwrap();
        assert_eq!(restored.settings.main_agent.as_deref(), Some(expected));
        let saved = serde_json::to_value(restored).unwrap();
        assert!(saved["settings"].get("system_agent").is_none());
        assert!(saved["settings"].get("manage_system").is_none());
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SettingsPatch {
    pub main_agent: Option<String>,
    pub clear_main_agent: bool,
    pub coding_agents: Option<Vec<String>>,
    pub review_agents: Option<Vec<String>>,
    pub automatic: Option<bool>,
    pub max_repair_rounds: Option<u32>,
    pub max_discussion_members: Option<u32>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Coding,
    Review,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Requirements,
    Design,
    Tasks,
    Building,
    ReadyVerification,
    Verifying,
    Repairing,
    ReadyComplete,
    Complete,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum SpecKind {
    #[default]
    Feature,
    Bugfix,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub id: String,
    pub text: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanTask {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub acceptance_ids: Vec<String>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Plan {
    pub criteria: Vec<Criterion>,
    pub tasks: Vec<PlanTask>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub document: String,
    pub revision: String,
    pub source: String,
    pub run_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spec {
    pub id: String,
    pub project_id: String,
    pub requirement_id: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub kind: SpecKind,
    pub directory: String,
    pub phase: Phase,
    pub paused: bool,
    pub round: u32,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub auto_repair_count: u32,
    pub session_id: String,
    pub agent_id: Option<String>,
    pub plan: Plan,
    #[serde(default)]
    pub document_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_revision: Option<String>,
    #[serde(default)]
    pub document_approvals: Option<HashMap<String, String>>,
    #[serde(default)]
    pub document_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub approvals: Vec<Approval>,
    pub error: Option<String>,
}
impl Spec {
    fn clear_chat_execution_error(&mut self) {
        if self.error.as_deref().is_some_and(|error| {
            error.starts_with("主 Agent 执行") || error.starts_with("开始 Spec 对话失败：")
        }) {
            self.error = None;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handoff {
    pub kind: String,
    pub file: String,
    pub agent_id: String,
    pub run_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskResult {
    pub outcome: String,
    pub summary: String,
    pub evidence: String,
    #[serde(default)]
    pub responsible_task_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueTask {
    pub id: String,
    pub requirement_id: String,
    pub spec_id: Option<String>,
    pub title: String,
    pub description: String,
    pub role: Role,
    pub status: TaskStatus,
    #[serde(default)]
    pub superseded: bool,
    pub plan_id: Option<String>,
    pub criterion_id: Option<String>,
    pub round: u32,
    pub paused: bool,
    pub manual: bool,
    pub agent_id: Option<String>,
    #[serde(default)]
    pub preferred_agent: Option<String>,
    #[serde(default)]
    pub config: crate::acp::config::ConfigOverrides,
    pub request_id: Option<String>,
    pub run_id: Option<String>,
    #[serde(default)]
    pub last_run_id: Option<String>,
    #[serde(default)]
    pub execution_state: Option<String>,
    pub attempt: u32,
    pub error: Option<String>,
    pub result: Option<TaskResult>,
    pub handoffs: Vec<Handoff>,
    pub directory: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) delegation: Option<CoordinationOrigin>,
}
impl QueueTask {
    pub fn new(
        requirement_id: String,
        spec: Option<&Spec>,
        title: String,
        description: String,
        role: Role,
        directory: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            requirement_id,
            spec_id: spec.map(|s| s.id.clone()),
            title,
            description,
            role,
            status: TaskStatus::Todo,
            superseded: false,
            plan_id: None,
            criterion_id: None,
            round: spec.map_or(0, |s| s.round),
            paused: false,
            manual: false,
            agent_id: None,
            preferred_agent: None,
            config: Default::default(),
            request_id: None,
            run_id: None,
            last_run_id: None,
            execution_state: None,
            attempt: 0,
            error: None,
            result: None,
            handoffs: vec![],
            directory,
            started_at: None,
            completed_at: None,
            duration_ms: None,
            delegation: None,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(deserialize_with = "restore_settings")]
    pub settings: Settings,
    pub specs: Vec<Spec>,
    pub tasks: Vec<QueueTask>,
    #[serde(default)]
    pub conversations: Vec<Conversation>,
    #[serde(default)]
    pub messages: Vec<TaskMessage>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMessage {
    pub id: String,
    pub event_key: String,
    pub requirement_id: String,
    pub spec_id: Option<String>,
    pub task_id: String,
    pub run_id: Option<String>,
    pub agent_id: String,
    pub kind: String,
    pub content: String,
    pub created_at: u64,
    pub update_request_id: Option<String>,
    pub handoff: Option<String>,
    pub update_done: bool,
    pub update_error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub requirement_id: String,
    pub agent_id: String,
    pub session_id: String,
}
#[derive(Clone)]
pub struct Workflow {
    pub local: LocalRuntime,
    state: Arc<Mutex<Snapshot>>,
    notify: tokio::sync::watch::Sender<u64>,
}
pub fn bounded(text: &str, max: usize) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= max,
        "content must contain 1–{max} bytes"
    );
    Ok(())
}
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
}
impl Plan {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.criteria.len() <= 100 && self.tasks.len() <= 256,
            "too many plan items"
        );
        let mut ids = HashSet::new();
        for c in &self.criteria {
            ensure!(
                valid_key(&c.id) && ids.insert(&c.id),
                "invalid or duplicate acceptance ID"
            );
            bounded(&c.text, 3000)?;
        }
        let mut tasks = HashSet::new();
        for t in &self.tasks {
            ensure!(
                valid_key(&t.id) && tasks.insert(&t.id),
                "invalid or duplicate task ID"
            );
            bounded(&t.title, 240)?;
            ensure!(t.description.len() <= 12000, "task description too long");
            ensure!(
                t.acceptance_ids.len() <= 100 && t.acceptance_ids.iter().all(|id| ids.contains(id)),
                "task references unknown acceptance criterion"
            );
        }
        Ok(())
    }
}
impl Workflow {
    pub async fn new(local: LocalRuntime) -> Result<Self> {
        sqlx::query("CREATE TABLE IF NOT EXISTS workflow_state (id INTEGER PRIMARY KEY CHECK(id=1), snapshot TEXT NOT NULL)")
            .execute(&local.store.pool)
            .await?;
        let normalized_settings: Option<String> =
            sqlx::query_scalar("SELECT data FROM workflow_settings WHERE id=1")
                .fetch_optional(&local.store.pool)
                .await?;
        let (state, needs_migration) = if let Some(settings_json) = normalized_settings {
            let settings: Settings = serde_json::from_str(&settings_json)?;
            let specs = sqlx::query_scalar::<_, String>(
                "SELECT data FROM workflow_specs ORDER BY position",
            )
            .fetch_all(&local.store.pool)
            .await?
            .into_iter()
            .map(|row| serde_json::from_str(&row))
            .collect::<std::result::Result<Vec<Spec>, _>>()?;
            let tasks = sqlx::query_scalar::<_, String>(
                "SELECT data FROM workflow_tasks ORDER BY position",
            )
            .fetch_all(&local.store.pool)
            .await?
            .into_iter()
            .map(|row| serde_json::from_str(&row))
            .collect::<std::result::Result<Vec<QueueTask>, _>>()?;
            let conversations = sqlx::query_scalar::<_, String>(
                "SELECT data FROM workflow_conversations ORDER BY position",
            )
            .fetch_all(&local.store.pool)
            .await?
            .into_iter()
            .map(|row| serde_json::from_str(&row))
            .collect::<std::result::Result<Vec<Conversation>, _>>()?;
            let messages = sqlx::query_scalar::<_, String>(
                "SELECT data FROM workflow_messages ORDER BY position",
            )
            .fetch_all(&local.store.pool)
            .await?
            .into_iter()
            .map(|row| serde_json::from_str(&row))
            .collect::<std::result::Result<Vec<TaskMessage>, _>>()?;
            (
                Snapshot {
                    settings,
                    specs,
                    tasks,
                    conversations,
                    messages,
                },
                false,
            )
        } else {
            let saved: Option<String> =
                sqlx::query_scalar("SELECT snapshot FROM workflow_state WHERE id=1")
                    .fetch_optional(&local.store.pool)
                    .await?;
            let state = saved
                .map(|v| serde_json::from_str(&v))
                .transpose()?
                .unwrap_or(Snapshot {
                    settings: Settings {
                        automatic: true,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            (state, true)
        };
        for child in ["specs", "tasks"] {
            let dir = local.directory.join(child);
            fs::create_dir_all(&dir)?;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        local.set_main_agent(state.settings.main_agent.clone());
        let workflow = Self {
            local,
            state: Arc::new(Mutex::new(state)),
            notify: tokio::sync::watch::channel(0).0,
        };
        workflow.backfill_chat_contexts().await?;
        workflow.migrate_group_history().await?;
        if needs_migration {
            let initial = workflow.snapshot().await;
            let mut tx = workflow.local.store.pool.begin().await?;
            Self::write_diff(&mut tx, None, &initial).await?;
            sqlx::query("DELETE FROM workflow_state")
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
        }
        workflow
            .edit(|state| {
                for spec in &mut state.specs {
                    workflow.initialize_spec_state(spec)?;
                    if spec.document_approvals.is_none() {
                        spec.document_approvals = Some(HashMap::new());
                        let confirmed = match spec.phase {
                            Phase::Requirements => 0,
                            Phase::Design => 1,
                            Phase::Tasks => 2,
                            _ => 3,
                        };
                        for name in ["requirements.md", "design.md", "tasks.md"]
                            .into_iter()
                            .take(confirmed)
                        {
                            if let Ok(content) = read_text(&workflow.spec_dir(spec).join(name))
                                && !content.trim().is_empty()
                            {
                                workflow.approve_document(spec, name, &content);
                            }
                        }
                    }
                }
                Ok(())
            })
            .await?;
        Ok(workflow)
    }
    pub(crate) fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.notify.subscribe()
    }
    pub(crate) fn touch(&self) {
        self.notify.send_modify(|v| *v = v.wrapping_add(1));
    }
    async fn commit(&self, prev: &Snapshot, state: &Snapshot) -> Result<()> {
        let mut tx = self.local.store.pool.begin().await?;
        Self::write_diff(&mut tx, Some(prev), state).await?;
        tx.commit().await?;
        self.touch();
        Ok(())
    }
    async fn write_diff(
        db: &mut sqlx::SqliteConnection,
        prev: Option<&Snapshot>,
        state: &Snapshot,
    ) -> Result<()> {
        if prev.is_none_or(|p| p.settings != state.settings) {
            sqlx::query(
                "INSERT INTO workflow_settings(id,data) VALUES(1,?)
                 ON CONFLICT(id) DO UPDATE SET data=excluded.data",
            )
            .bind(serde_json::to_string(&state.settings)?)
            .execute(&mut *db)
            .await?;
        }

        if let Some(p) = prev {
            let next_ids: HashSet<&str> = state.specs.iter().map(|s| s.id.as_str()).collect();
            for old in &p.specs {
                if !next_ids.contains(old.id.as_str()) {
                    sqlx::query("DELETE FROM workflow_specs WHERE id=?")
                        .bind(&old.id)
                        .execute(&mut *db)
                        .await?;
                }
            }
        }
        for (pos, spec) in state.specs.iter().enumerate() {
            let old_pos = prev.and_then(|p| p.specs.iter().position(|s| s.id == spec.id));
            match old_pos {
                Some(i) if i == pos && &prev.unwrap().specs[i] == spec => {}
                Some(_) => {
                    sqlx::query(
                        "UPDATE workflow_specs SET position=?,requirement_id=?,data=? WHERE id=?",
                    )
                    .bind(pos as i64)
                    .bind(&spec.requirement_id)
                    .bind(serde_json::to_string(spec)?)
                    .bind(&spec.id)
                    .execute(&mut *db)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "INSERT INTO workflow_specs(position,id,requirement_id,data) VALUES(?,?,?,?)
                         ON CONFLICT(id) DO UPDATE SET position=excluded.position,requirement_id=excluded.requirement_id,data=excluded.data",
                    )
                    .bind(pos as i64)
                    .bind(&spec.id)
                    .bind(&spec.requirement_id)
                    .bind(serde_json::to_string(spec)?)
                    .execute(&mut *db)
                    .await?;
                }
            }
        }

        if let Some(p) = prev {
            let next_ids: HashSet<&str> = state.tasks.iter().map(|t| t.id.as_str()).collect();
            for old in &p.tasks {
                if !next_ids.contains(old.id.as_str()) {
                    sqlx::query("DELETE FROM workflow_tasks WHERE id=?")
                        .bind(&old.id)
                        .execute(&mut *db)
                        .await?;
                }
            }
        }
        for (pos, task) in state.tasks.iter().enumerate() {
            let old_pos = prev.and_then(|p| p.tasks.iter().position(|t| t.id == task.id));
            match old_pos {
                Some(i) if i == pos && &prev.unwrap().tasks[i] == task => {}
                Some(_) => {
                    sqlx::query(
                        "UPDATE workflow_tasks
                         SET position=?,requirement_id=?,spec_id=?,superseded=?,run_id=?,data=?
                         WHERE id=?",
                    )
                    .bind(pos as i64)
                    .bind(&task.requirement_id)
                    .bind(&task.spec_id)
                    .bind(task.superseded)
                    .bind(&task.run_id)
                    .bind(serde_json::to_string(task)?)
                    .bind(&task.id)
                    .execute(&mut *db)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "INSERT INTO workflow_tasks(position,id,requirement_id,spec_id,superseded,run_id,data)
                         VALUES(?,?,?,?,?,?,?)
                         ON CONFLICT(id) DO UPDATE SET position=excluded.position,requirement_id=excluded.requirement_id,
                             spec_id=excluded.spec_id,superseded=excluded.superseded,run_id=excluded.run_id,data=excluded.data",
                    )
                    .bind(pos as i64)
                    .bind(&task.id)
                    .bind(&task.requirement_id)
                    .bind(&task.spec_id)
                    .bind(task.superseded)
                    .bind(&task.run_id)
                    .bind(serde_json::to_string(task)?)
                    .execute(&mut *db)
                    .await?;
                }
            }
        }

        if let Some(p) = prev {
            let next_ids: HashSet<&str> =
                state.conversations.iter().map(|c| c.id.as_str()).collect();
            for old in &p.conversations {
                if !next_ids.contains(old.id.as_str()) {
                    sqlx::query("DELETE FROM workflow_conversations WHERE id=?")
                        .bind(&old.id)
                        .execute(&mut *db)
                        .await?;
                }
            }
        }
        for (pos, conv) in state.conversations.iter().enumerate() {
            let old_pos = prev.and_then(|p| p.conversations.iter().position(|c| c.id == conv.id));
            match old_pos {
                Some(i) if i == pos && &prev.unwrap().conversations[i] == conv => {}
                Some(_) => {
                    sqlx::query(
                        "UPDATE workflow_conversations SET position=?,requirement_id=?,data=? WHERE id=?",
                    )
                    .bind(pos as i64)
                    .bind(&conv.requirement_id)
                    .bind(serde_json::to_string(conv)?)
                    .bind(&conv.id)
                    .execute(&mut *db)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "INSERT INTO workflow_conversations(position,id,requirement_id,data) VALUES(?,?,?,?)
                         ON CONFLICT(id) DO UPDATE SET position=excluded.position,requirement_id=excluded.requirement_id,data=excluded.data",
                    )
                    .bind(pos as i64)
                    .bind(&conv.id)
                    .bind(&conv.requirement_id)
                    .bind(serde_json::to_string(conv)?)
                    .execute(&mut *db)
                    .await?;
                }
            }
        }

        if let Some(p) = prev {
            let next_ids: HashSet<&str> = state.messages.iter().map(|m| m.id.as_str()).collect();
            for old in &p.messages {
                if !next_ids.contains(old.id.as_str()) {
                    sqlx::query("DELETE FROM workflow_messages WHERE id=?")
                        .bind(&old.id)
                        .execute(&mut *db)
                        .await?;
                }
            }
        }
        for (pos, msg) in state.messages.iter().enumerate() {
            let old_pos = prev.and_then(|p| p.messages.iter().position(|m| m.id == msg.id));
            match old_pos {
                Some(i) if i == pos && &prev.unwrap().messages[i] == msg => {}
                Some(_) => {
                    sqlx::query(
                        "UPDATE workflow_messages
                         SET position=?,requirement_id=?,spec_id=?,task_id=?,created_at=?,data=?
                         WHERE id=?",
                    )
                    .bind(pos as i64)
                    .bind(&msg.requirement_id)
                    .bind(&msg.spec_id)
                    .bind(&msg.task_id)
                    .bind(msg.created_at as i64)
                    .bind(serde_json::to_string(msg)?)
                    .bind(&msg.id)
                    .execute(&mut *db)
                    .await?;
                }
                None => {
                    sqlx::query(
                        "INSERT INTO workflow_messages(position,id,requirement_id,spec_id,task_id,created_at,data)
                         VALUES(?,?,?,?,?,?,?)
                         ON CONFLICT(id) DO UPDATE SET position=excluded.position,data=excluded.data",
                    )
                    .bind(pos as i64)
                    .bind(&msg.id)
                    .bind(&msg.requirement_id)
                    .bind(&msg.spec_id)
                    .bind(&msg.task_id)
                    .bind(msg.created_at as i64)
                    .bind(serde_json::to_string(msg)?)
                    .execute(&mut *db)
                    .await?;
                    sqlx::query(
                        "INSERT OR IGNORE INTO group_messages(id,requirement_id,kind,agent_id,peer_id,content,created_at)
                         VALUES(?,?,'system',?,'rein-system',?,?)",
                    )
                    .bind(&msg.id)
                    .bind(&msg.requirement_id)
                    .bind(&msg.agent_id)
                    .bind(&msg.content)
                    .bind(msg.created_at as i64)
                    .execute(&mut *db)
                    .await?;
                }
            }
        }
        Ok(())
    }
    async fn edit<T>(&self, apply: impl FnOnce(&mut Snapshot) -> Result<T>) -> Result<T> {
        let mut guard = self.state.lock().await;
        let mut next = guard.clone();
        let result = apply(&mut next)?;
        if *guard != next {
            self.commit(&guard, &next).await?;
            *guard = next;
        }
        Ok(result)
    }
    pub(crate) async fn owns_chat_session(&self, session: &str) -> bool {
        let state = self.state.lock().await;
        state.specs.iter().any(|spec| spec.session_id == session)
            || state
                .conversations
                .iter()
                .any(|chat| chat.session_id == session)
    }

    pub(crate) async fn read<T>(&self, select: impl FnOnce(&Snapshot) -> T) -> T {
        let state = self.state.lock().await;
        select(&state)
    }

    pub async fn snapshot(&self) -> Snapshot {
        self.state.lock().await.clone()
    }
    pub async fn settings(&self, settings: Settings) -> Result<()> {
        let mut state = self.state.lock().await;
        let _run_guard = self
            .local
            .lock_main_agent_change(&state.settings, &settings)
            .await?;
        self.validate_settings(&settings)?;
        let mut next = state.clone();
        next.settings = settings;
        self.commit(&state, &next).await?;
        self.local.set_main_agent(next.settings.main_agent.clone());
        *state = next;
        Ok(())
    }
    fn validate_settings(&self, settings: &Settings) -> Result<()> {
        let agents = self.local.agents.list()?;
        let names: HashSet<_> = agents.iter().map(|a| a.name.as_str()).collect();
        ensure!(
            settings.coding_agents.len() <= 64 && settings.review_agents.len() <= 64,
            "too many role assignments"
        );
        for role in [&settings.coding_agents, &settings.review_agents] {
            let mut assigned = HashSet::new();
            for name in role {
                ensure!(
                    names.contains(name.as_str()) && assigned.insert(name),
                    "unknown or duplicate agent in role"
                );
            }
        }
        ensure!(
            settings
                .main_agent
                .as_ref()
                .is_none_or(|name| names.contains(name.as_str())),
            "unknown main agent"
        );
        ensure!(settings.max_discussion_members != 1, "讨论人数上限至少为 2，0 表示所有可用成员");
        ensure!(
            (1..=20).contains(&settings.max_repair_rounds),
            "max_repair_rounds must be between 1 and 20"
        );
        if let Some(name) = &settings.main_agent {
            self.local.agents.get(name)?.validate()?;
        }
        Ok(())
    }
    pub async fn update_settings(
        &self,
        changes: SettingsPatch,
        main_agent: Option<&str>,
    ) -> Result<Settings> {
        let mut guard = self.state.lock().await;
        let mut next = guard.clone();
        if let Some(name) = main_agent {
            if guard.settings.main_agent.as_deref() != Some(name) {
                return Err(crate::agent_access::error(
                    "ACCESS_DENIED",
                    "main Agent assignment changed",
                ));
            }
            if changes.main_agent.is_some() || changes.clear_main_agent {
                return Err(crate::agent_access::error(
                    "ACCESS_DENIED",
                    "only the local user may change the main Agent",
                ));
            }
        }
        ensure!(
            !(changes.main_agent.is_some() && changes.clear_main_agent),
            "conflicting main Agent options"
        );
        if changes.clear_main_agent {
            next.settings.main_agent = None;
        }
        if let Some(name) = changes.main_agent {
            next.settings.main_agent = Some(name);
        }
        if let Some(agents) = changes.coding_agents {
            next.settings.coding_agents = agents;
        }
        if let Some(agents) = changes.review_agents {
            next.settings.review_agents = agents;
        }
        if let Some(automatic) = changes.automatic {
            next.settings.automatic = automatic;
        }
        if let Some(limit) = changes.max_discussion_members {
            next.settings.max_discussion_members = limit;
        }
        if let Some(rounds) = changes.max_repair_rounds {
            next.settings.max_repair_rounds = rounds;
        }
        let _run_guard = self
            .local
            .lock_main_agent_change(&guard.settings, &next.settings)
            .await?;
        self.validate_settings(&next.settings)?;
        self.commit(&guard, &next).await?;
        self.local.set_main_agent(next.settings.main_agent.clone());
        *guard = next;
        Ok(guard.settings.clone())
    }

    pub fn requirement(
        &self,
        id: &str,
    ) -> Result<(crate::local::Project, crate::local::Requirement)> {
        self.local.requirement(id)
    }
    pub async fn create_spec(
        &self,
        requirement_id: String,
        title: String,
        description: String,
        kind: SpecKind,
    ) -> Result<Spec> {
        bounded(&title, 240)?;
        ensure!(description.len() <= 12000, "description too long");
        let (project, _) = self.requirement(&requirement_id)?;
        let stamp: String = sqlx::query_scalar("SELECT strftime('%Y%m%d%H%M','now','localtime')")
            .fetch_one(&self.local.store.pool)
            .await?;
        let id = Uuid::new_v4().to_string();
        let directory = format!("{stamp}-{id}");
        let spec = Spec {
            id,
            project_id: project.id,
            requirement_id,
            title: title.trim().into(),
            description,
            kind,
            directory,
            phase: Phase::Requirements,
            paused: false,
            round: 0,
            auto_repair_count: 0,
            session_id: Uuid::new_v4().to_string(),
            agent_id: None,
            plan: Plan::default(),
            document_revision: None,
            execution_revision: None,
            document_approvals: Some(HashMap::new()),
            document_run_id: None,
            approvals: vec![],
            error: None,
        };
        self.edit(|state| {
            ensure!(
                !state
                    .specs
                    .iter()
                    .any(|s| s.requirement_id == spec.requirement_id && s.title == spec.title),
                "Spec name already exists in this requirement"
            );
            let dir = self.spec_dir(&spec);
            fs::create_dir(&dir)?;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
            for file in ["requirements.md", "design.md", "tasks.md"] {
                write_text(&dir.join(file), "")?;
            }
            self.initialize_spec_state(&spec)?;
            state.specs.push(spec.clone());
            Ok(spec)
        })
        .await
    }
    pub(crate) fn spec_dir(&self, spec: &Spec) -> PathBuf {
        self.local.directory.join("specs").join(&spec.directory)
    }
    fn task_dir(&self, task: &QueueTask) -> PathBuf {
        if task.spec_id.is_some() {
            self.local.directory.join("specs").join(&task.directory)
        } else {
            self.local.directory.join("tasks").join(&task.directory)
        }
    }
    pub async fn file(&self, id: &str, name: &str) -> Result<String> {
        let state = self.state.lock().await;
        if let Some(spec) = state.specs.iter().find(|s| s.id == id) {
            let content = read_text(&self.spec_dir(spec).join(allowed_file(name)?))?;
            return Ok(content);
        }
        let task = state
            .tasks
            .iter()
            .find(|t| t.id == id)
            .context("Spec or task not found")?;
        ensure!(
            task.handoffs.iter().any(|h| h.file == name),
            "handoff not found"
        );
        read_text(&self.task_dir(task).join(allowed_file(name)?))
    }
    pub async fn save_file(
        &self,
        id: &str,
        name: &str,
        content: &str,
        previous: Option<&str>,
    ) -> Result<()> {
        ensure!(
            matches!(name, "requirements.md" | "design.md" | "tasks.md"),
            "file is read-only"
        );
        ensure!(content.len() <= 128 * 1024, "document too large");
        self.edit(|state| {
            let spec = state
                .specs
                .iter_mut()
                .find(|s| s.id == id)
                .context("Spec not found")?;
            let path = self.spec_dir(spec).join(name);
            if let Some(previous) = previous {
                let current = read_text(&path)?;
                ensure!(
                    current == previous || current == content,
                    "file changed by another editor or Agent; reload before saving"
                );
            }
            write_text(&path, content)?;
            if spec.document_revision.is_some() {
                spec.document_revision = Some(self.document_revision(spec)?);
            }
            Ok(())
        })
        .await?;
        self.touch();
        Ok(())
    }
    fn approve_document(&self, spec: &mut Spec, name: &str, content: &str) {
        spec.document_approvals
            .get_or_insert_with(HashMap::new)
            .insert(name.into(), markdown::artifact_revision(name, content));
    }
    pub async fn document_confirmed(&self, id: &str, name: &str, content: &str) -> bool {
        let spec = self
            .state
            .lock()
            .await
            .specs
            .iter()
            .find(|spec| spec.id == id)
            .cloned();
        let Some(mut spec) = spec else { return false };
        // Planning approvals can be published before the Agent finishes drafting the next document.
        if let Ok(chat_sessions::SpecChatHead::Run { run, prompt }) =
            self.latest_spec_chat(&spec).await
            && !crate::local::terminal(&run.state)
        {
            let _ = self.record_turn_approval(&mut spec, &prompt, &run);
        }
        spec.document_approvals
            .as_ref()
            .and_then(|approvals| approvals.get(name))
            .is_some_and(|approved| {
                !content.trim().is_empty()
                    && *approved == markdown::artifact_revision(name, content)
            })
    }
    fn load_plan(&self, spec: &Spec) -> Result<Plan> {
        Ok(self.load_documents(spec)?.0)
    }
    fn load_documents(&self, spec: &Spec) -> Result<(Plan, String)> {
        let requirements = read_text(&self.spec_dir(spec).join("requirements.md"))?;
        let tasks = read_text(&self.spec_dir(spec).join("tasks.md"))?;
        Ok((
            markdown::plan(&requirements, &tasks)?,
            markdown::revision(&requirements, &tasks),
        ))
    }
    fn document_revision(&self, spec: &Spec) -> Result<String> {
        Ok(markdown::revision(
            &read_text(&self.spec_dir(spec).join("requirements.md"))?,
            &read_text(&self.spec_dir(spec).join("tasks.md"))?,
        ))
    }
    pub async fn document_plan(&self, id: &str) -> Result<Plan> {
        let state = self.state.lock().await;
        let spec = state
            .specs
            .iter()
            .find(|spec| spec.id == id)
            .context("Spec not found")?;
        if matches!(
            spec.phase,
            Phase::Requirements | Phase::Design | Phase::Tasks
        ) {
            self.load_plan(spec)
        } else {
            Ok(spec.plan.clone())
        }
    }
    fn enqueue_spec_task(state: &mut Snapshot, spec: &Spec, plan_id: &str) -> Result<QueueTask> {
        if let Some(task) = state.tasks.iter().find(|task| {
            task.spec_id.as_deref() == Some(&spec.id)
                && !task.superseded
                && task.role == Role::Coding
                && task.plan_id.as_deref() == Some(plan_id)
        }) {
            return Ok(task.clone());
        }
        let item = spec
            .plan
            .tasks
            .iter()
            .find(|task| task.id == plan_id)
            .context("Spec checklist item not found")?;
        let mut task = QueueTask::new(
            spec.requirement_id.clone(),
            Some(spec),
            item.title.clone(),
            item.description.clone(),
            Role::Coding,
            spec.directory.clone(),
        );
        task.plan_id = Some(item.id.clone());
        state.tasks.push(task.clone());
        Ok(task)
    }
    pub async fn submit_spec_task(&self, id: &str, plan_id: &str) -> Result<QueueTask> {
        self.edit(|state| {
            let spec = state
                .specs
                .iter()
                .find(|spec| spec.id == id)
                .context("Spec not found")?
                .clone();
            ensure!(
                matches!(
                    spec.phase,
                    Phase::Building | Phase::Repairing | Phase::ReadyVerification
                ),
                "confirm the complete task plan before submitting a checklist item"
            );
            Self::enqueue_spec_task(state, &spec, plan_id)
        })
        .await
    }
    fn transition_spec(&self, state: &mut Snapshot, id: &str, action: &str) -> Result<()> {
        let index = state
            .specs
            .iter()
            .position(|s| s.id == id)
            .context("Spec not found")?;
        let spec = &mut state.specs[index];
        match action {
            "approve_requirements" => {
                ensure!(
                    spec.phase == Phase::Requirements,
                    "not in requirements stage"
                );
                let requirements = read_text(&self.spec_dir(spec).join("requirements.md"))?;
                bounded(&requirements, 128 * 1024)?;
                let plan = Plan {
                    criteria: markdown::requirements(&requirements)?,
                    tasks: vec![],
                };
                plan.validate()?;
                ensure!(
                    !plan.criteria.is_empty(),
                    "add Acceptance Criteria to requirements.md first"
                );
                spec.plan = plan;
                self.approve_document(spec, "requirements.md", &requirements);
                spec.phase = Phase::Design;
            }
            "approve_design" => {
                ensure!(spec.phase == Phase::Design, "not in design stage");
                let design = read_text(&self.spec_dir(spec).join("design.md"))?;
                bounded(&design, 128 * 1024)?;
                self.approve_document(spec, "design.md", &design);
                spec.phase = Phase::Tasks;
            }
            "build" => {
                ensure!(
                    spec.phase == Phase::Tasks,
                    "construction already started; use resume"
                );
                self.capture_initial_plan(spec)?;
                spec.phase = Phase::Building;
                spec.paused = false;
            }
            "submit_verification" => {
                ensure!(
                    spec.phase == Phase::ReadyVerification,
                    "finish all coding tasks first"
                );
                spec.round += 1;
                spec.auto_repair_count = 0;
                spec.phase = Phase::Verifying;
                spec.paused = false;
            }
            "complete" => {
                ensure!(
                    spec.phase == Phase::ReadyComplete,
                    "complete all acceptance checks first"
                );
                spec.phase = Phase::Complete;
            }
            "pause" => {
                spec.paused = true;
                for t in state
                    .tasks
                    .iter_mut()
                    .filter(|t| t.spec_id.as_deref() == Some(id) && t.status != TaskStatus::Done)
                {
                    t.paused = true;
                }
            }
            "resume" => {
                spec.paused = false;
                spec.error = None;
                spec.auto_repair_count = 0;
                for t in state.tasks.iter_mut().filter(|t| {
                    t.spec_id.as_deref() == Some(id)
                        && !t.superseded
                        && t.status != TaskStatus::Done
                        && t.error.is_none()
                }) {
                    t.paused = false;
                }
            }
            "reopen" => {
                ensure!(
                    !state.tasks.iter().any(|t| t.spec_id.as_deref() == Some(id)),
                    "submitted Specs use the repair flow; only unsubmitted documents can reopen"
                );
                spec.phase = Phase::Requirements;
                spec.paused = true;
            }
            _ => bail!("unknown Spec action"),
        }
        Ok(())
    }
    pub async fn spec_action(&self, id: &str, action: &str) -> Result<()> {
        if action == "reopen" {
            self.chat(
                id,
                "请重新打开需求，修订后等待我重新审阅。".into(),
                Uuid::new_v4().to_string(),
            )
            .await?;
            return Ok(());
        }
        let planning = match action {
            "approve_requirements" => Some((Phase::Requirements, "确认需求，继续设计")),
            "approve_design" => Some((Phase::Design, "确认设计，拆分任务")),
            "build" => Some((Phase::Tasks, "确认任务，开始构建")),
            _ => None,
        };
        if let Some((phase, message)) = planning {
            let state = self.snapshot().await;
            ensure!(
                state
                    .specs
                    .iter()
                    .any(|spec| spec.id == id && spec.phase == phase),
                "not in the requested planning phase"
            );
            self.chat(id, message.into(), Uuid::new_v4().to_string())
                .await?;
            return Ok(());
        }
        self.edit(|state| self.transition_spec(state, id, action))
            .await?;
        if action == "pause" {
            self.cancel_matching(Some(id), None).await?;
        }
        Ok(())
    }
    pub async fn create_task(
        &self,
        requirement_id: String,
        title: String,
        description: String,
        role: Role,
    ) -> Result<QueueTask> {
        self.create_task_with_receipt(requirement_id, title, description, role, None, None)
            .await
    }
    pub(crate) async fn create_task_with_receipt(
        &self,
        requirement_id: String,
        title: String,
        description: String,
        role: Role,
        receipt_key: Option<String>,
        preferred: Option<String>,
    ) -> Result<QueueTask> {
        self.create_task_with_origin(
            requirement_id,
            title,
            description,
            role,
            (receipt_key, None),
            preferred,
        )
        .await
    }
    pub(crate) async fn create_task_with_origin(
        &self,
        requirement_id: String,
        title: String,
        description: String,
        role: Role,
        origin: (Option<String>, Option<CoordinationOrigin>),
        preferred: Option<String>,
    ) -> Result<QueueTask> {
        let (receipt_key, delegation) = origin;
        self.requirement(&requirement_id)?;
        bounded(&title, 240)?;
        ensure!(description.len() <= 12000, "description too long");
        let mut guard = self.state.lock().await;
        // Reserve the writer before reading a receipt so a concurrent commit
        // cannot invalidate the snapshot when this request inserts its task.
        let mut tx = self.local.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        let payload = if preferred.is_some() {
            serde_json::to_string(&(&requirement_id, &title, &description, role, &preferred))?
        } else {
            serde_json::to_string(&(&requirement_id, &title, &description, role))?
        };
        if let Some(key) = &receipt_key
            && let Some((before, response)) = sqlx::query_as::<_, (String, String)>(
                "SELECT payload, response FROM task_creation_receipts WHERE key=?",
            )
            .bind(key)
            .fetch_optional(&mut *tx)
            .await?
        {
            if before != payload {
                return Err(crate::agent_access::error(
                    "REQUEST_CONFLICT",
                    "request ID was used with different task content",
                ));
            }
            return Ok(serde_json::from_str(&response)?);
        }
        if let Some(origin) = &delegation {
            ensure!(
                guard.settings.main_agent.as_deref() == Some(&origin.agent),
                "main Agent assignment changed"
            );
        }
        let mut task = QueueTask::new(
            requirement_id,
            None,
            title,
            description,
            role,
            Uuid::new_v4().to_string(),
        );
        if let Some(name) = &preferred {
            self.local.agents.get(name)?.validate()?;
            let pool = match role {
                Role::Coding => &guard.settings.coding_agents,
                Role::Review => &guard.settings.review_agents,
            };
            ensure!(
                pool.contains(name),
                "Agent is not assigned to the task role"
            );
        }
        task.preferred_agent = preferred;
        task.delegation = delegation;
        let dir = self.task_dir(&task);
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        let mut next = guard.clone();
        next.tasks.push(task.clone());
        Self::write_diff(&mut tx, Some(&guard), &next).await?;
        if let Some(key) = receipt_key {
            sqlx::query(
                "INSERT INTO task_creation_receipts(key, payload, response) VALUES(?, ?, ?)",
            )
            .bind(key)
            .bind(payload)
            .bind(serde_json::to_string(&task)?)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        *guard = next;
        self.touch();
        Ok(task)
    }
    pub async fn update_spec(
        &self,
        id: &str,
        title: String,
        description: Option<String>,
    ) -> Result<Spec> {
        bounded(&title, 240)?;
        if let Some(desc) = &description {
            ensure!(desc.len() <= 12000, "description too long");
        }
        let title = title.trim().to_owned();
        self.edit(|state| {
            let index = state
                .specs
                .iter()
                .position(|spec| spec.id == id)
                .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "Spec not found"))?;
            let requirement_id = state.specs[index].requirement_id.clone();
            ensure!(
                !state
                    .specs
                    .iter()
                    .any(|s| s.id != id && s.requirement_id == requirement_id && s.title == title),
                "Spec name already exists in this requirement"
            );
            state.specs[index].title = title;
            if let Some(desc) = description {
                state.specs[index].description = desc;
            }
            Ok(state.specs[index].clone())
        })
        .await
    }
    pub async fn delete_spec(&self, id: &str) -> Result<()> {
        let mut guard = self.state.lock().await;
        ensure!(
            !self.active_coordination("object_id", id).await?,
            "Spec has an active coordinator continuation"
        );
        let mut next = guard.clone();
        let index = next
            .specs
            .iter()
            .position(|spec| spec.id == id)
            .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "Spec not found"))?;
        let spec = &next.specs[index];
        let active: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM local_runs r LEFT JOIN local_sessions s ON s.id=r.session_id
                 WHERE json_extract(r.snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                   AND (r.session_id=? OR json_extract(s.chat_context,'$.spec_id')=?)
             )",
        )
        .bind(&spec.session_id)
        .bind(id)
        .fetch_one(&self.local.store.pool)
        .await?;
        ensure!(!active, "Spec 规划对话仍在运行，请停止后再删除。");
        for task in next
            .tasks
            .iter()
            .filter(|task| task.spec_id.as_deref() == Some(id))
        {
            let task_active: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM local_runs
                     WHERE (id IN (?,?) OR request_id=?)
                       AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                 )",
            )
            .bind(&task.run_id)
            .bind(&task.last_run_id)
            .bind(&task.request_id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(!task_active, "Spec 关联的任务仍在运行，请停止后再删除。");
        }
        let removed = next.specs.remove(index);
        next.tasks
            .retain(|task| task.spec_id.as_deref() != Some(id));
        next.messages
            .retain(|message| message.spec_id.as_deref() != Some(id));
        self.commit(&guard, &next).await?;
        *guard = next;
        let _ = fs::remove_dir_all(self.spec_dir(&removed));
        Ok(())
    }

    pub(crate) async fn deletion_preview(&self, kind: &str, id: &str) -> Result<serde_json::Value> {
        let state = self.state.lock().await;
        let requirements: Vec<String> = if kind == "project" {
            self.local
                .projects()?
                .into_iter()
                .find(|project| project.id == id)
                .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "project not found"))?
                .requirements
                .into_iter()
                .map(|req| req.id)
                .collect()
        } else {
            self.requirement(id)?;
            vec![id.into()]
        };
        let specs: Vec<_> = state
            .specs
            .iter()
            .filter(|spec| requirements.contains(&spec.requirement_id))
            .map(|spec| &spec.id)
            .collect();
        let tasks: Vec<_> = state
            .tasks
            .iter()
            .filter(|task| requirements.contains(&task.requirement_id))
            .map(|task| &task.id)
            .collect();
        Ok(
            serde_json::json!({"dry_run":true,"kind":kind,"id":id,"requirements":requirements,"specs":specs,"tasks":tasks}),
        )
    }

    pub async fn delete_requirement(&self, id: &str) -> Result<()> {
        let mut guard = self.state.lock().await;
        let _project_guard = self.local.operations.lock().await;
        self.requirement(id)?;
        ensure!(
            !self.active_coordination("requirement_id", id).await?,
            "requirement has an active coordinator continuation"
        );
        let mut next = guard.clone();
        let active_group: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM group_dispatches d
                 JOIN group_messages m ON m.id=d.message_id
                 WHERE m.requirement_id=? AND d.done=0
             )",
        )
        .bind(id)
        .fetch_one(&self.local.store.pool)
        .await?;
        ensure!(
            !active_group,
            "需求群聊中仍有进行中的回复，请停止后再删除。"
        );
        for spec in next.specs.iter().filter(|s| s.requirement_id == id) {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM local_runs r LEFT JOIN local_sessions s ON s.id=r.session_id
                     WHERE json_extract(r.snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                       AND (r.session_id=? OR json_extract(s.chat_context,'$.spec_id')=?)
                 )",
            )
            .bind(&spec.session_id)
            .bind(&spec.id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(!active, "需求下仍有运行中的 Spec，请停止后再删除。");
        }
        for task in next.tasks.iter().filter(|t| t.requirement_id == id) {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM local_runs
                     WHERE (id IN (?,?) OR request_id=?)
                       AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                 )",
            )
            .bind(&task.run_id)
            .bind(&task.last_run_id)
            .bind(&task.request_id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(!active, "需求下仍有运行中的任务，请停止后再删除。");
        }

        let removed_specs: Vec<_> = next
            .specs
            .iter()
            .filter(|s| s.requirement_id == id)
            .cloned()
            .collect();
        let removed_tasks: Vec<_> = next
            .tasks
            .iter()
            .filter(|t| t.requirement_id == id && t.spec_id.is_none())
            .cloned()
            .collect();
        next.specs.retain(|s| s.requirement_id != id);
        next.tasks.retain(|t| t.requirement_id != id);
        next.conversations.retain(|c| c.requirement_id != id);
        next.messages.retain(|m| m.requirement_id != id);
        let mut tx = self.local.store.pool.begin().await?;
        Self::write_diff(&mut tx, Some(&guard), &next).await?;
        sqlx::query("INSERT INTO pending_project_deletions(kind, id) VALUES(?, ?)")
            .bind("requirement")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        *guard = next;
        if let Err(error) = self.local.finish_project_deletion("requirement", id).await {
            eprintln!("reind: deletion committed; filesystem cleanup pending: {error:#}");
        }
        self.touch();
        for spec in removed_specs {
            let _ = fs::remove_dir_all(self.spec_dir(&spec));
        }
        for task in removed_tasks {
            let _ = fs::remove_dir_all(self.task_dir(&task));
        }
        Ok(())
    }

    pub async fn delete_project(&self, id: &str) -> Result<()> {
        let mut guard = self.state.lock().await;
        let _project_guard = self.local.operations.lock().await;
        let project = self
            .local
            .projects()?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or_else(|| crate::agent_access::error("NOT_FOUND", "project not found"))?;
        let req_ids: HashSet<String> = project.requirements.iter().map(|r| r.id.clone()).collect();
        let mut next = guard.clone();
        for req_id in &req_ids {
            ensure!(
                !self.active_coordination("requirement_id", req_id).await?,
                "project has an active coordinator continuation"
            );
            let active_group: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM group_dispatches d
                     JOIN group_messages m ON m.id=d.message_id
                     WHERE m.requirement_id=? AND d.done=0
                 )",
            )
            .bind(req_id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(
                !active_group,
                "项目需求群聊中仍有进行中的回复，请停止后再删除。"
            );
        }
        for spec in next
            .specs
            .iter()
            .filter(|s| s.project_id == id || req_ids.contains(&s.requirement_id))
        {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM local_runs r LEFT JOIN local_sessions s ON s.id=r.session_id
                     WHERE json_extract(r.snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                       AND (r.session_id=? OR json_extract(s.chat_context,'$.spec_id')=?)
                 )",
            )
            .bind(&spec.session_id)
            .bind(&spec.id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(!active, "项目下仍有运行中的 Spec，请停止后再删除。");
        }
        for task in next
            .tasks
            .iter()
            .filter(|t| req_ids.contains(&t.requirement_id))
        {
            let active: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                     SELECT 1 FROM local_runs
                     WHERE (id IN (?,?) OR request_id=?)
                       AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')
                 )",
            )
            .bind(&task.run_id)
            .bind(&task.last_run_id)
            .bind(&task.request_id)
            .fetch_one(&self.local.store.pool)
            .await?;
            ensure!(!active, "项目下仍有运行中的任务，请停止后再删除。");
        }

        let removed_specs: Vec<_> = next
            .specs
            .iter()
            .filter(|s| s.project_id == id || req_ids.contains(&s.requirement_id))
            .cloned()
            .collect();
        let removed_tasks: Vec<_> = next
            .tasks
            .iter()
            .filter(|t| req_ids.contains(&t.requirement_id) && t.spec_id.is_none())
            .cloned()
            .collect();
        next.specs
            .retain(|s| s.project_id != id && !req_ids.contains(&s.requirement_id));
        next.tasks.retain(|t| !req_ids.contains(&t.requirement_id));
        next.conversations
            .retain(|c| !req_ids.contains(&c.requirement_id));
        next.messages
            .retain(|m| !req_ids.contains(&m.requirement_id));
        let mut tx = self.local.store.pool.begin().await?;
        Self::write_diff(&mut tx, Some(&guard), &next).await?;
        sqlx::query("INSERT INTO pending_project_deletions(kind, id) VALUES(?, ?)")
            .bind("project")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        *guard = next;
        if let Err(error) = self.local.finish_project_deletion("project", id).await {
            eprintln!("reind: deletion committed; filesystem cleanup pending: {error:#}");
        }
        self.touch();
        for spec in removed_specs {
            let _ = fs::remove_dir_all(self.spec_dir(&spec));
        }
        for task in removed_tasks {
            let _ = fs::remove_dir_all(self.task_dir(&task));
        }
        Ok(())
    }

    pub async fn delete_task(&self, id: &str) -> Result<()> {
        // Hold the dispatch lock until deletion is durable, so an idle task cannot start midway.
        let mut guard = self.state.lock().await;
        ensure!(
            !self.active_coordination("object_id", id).await?,
            "task has an active coordinator continuation"
        );
        let mut next = guard.clone();
        let index = next
            .tasks
            .iter()
            .position(|task| task.id == id)
            .context("task not found")?;
        let task = &next.tasks[index];
        let runs: Vec<String> =
            sqlx::query_scalar("SELECT snapshot FROM local_runs WHERE id IN (?,?) OR request_id=? OR (session_id=(SELECT session_id FROM local_runs WHERE id=?) AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled'))")
                .bind(&task.run_id)
                .bind(&task.last_run_id)
                .bind(&task.request_id)
                .bind(&task.last_run_id)
                .fetch_all(&self.local.store.pool)
                .await?;
        for snapshot in runs {
            let run: crate::execution::LocalRun = serde_json::from_str(&snapshot)?;
            ensure!(
                crate::local::terminal(&run.state),
                "任务或会话仍在运行，请停止后再删除。"
            );
        }
        let task = next.tasks.remove(index);
        if let Some(spec) = next
            .specs
            .iter_mut()
            .find(|spec| Some(&spec.id) == task.spec_id.as_ref())
        {
            spec.paused = true;
            spec.error = Some(
                "Todo 任务已删除，自动推进已暂停；可从任务计划重新提交，或继续流程重新入队。"
                    .into(),
            );
        }
        self.commit(&guard, &next).await?;
        *guard = next;
        Ok(())
    }

    pub async fn prune_history(&self, days: u32) -> Result<serde_json::Value> {
        let mut summary = self.local.prune_history(days).await?;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        let cutoff_ms = now_ms.saturating_sub(u64::from(days) * 86_400_000);
        let (deleted_messages, deleted_superseded_tasks) = self
            .edit(|state| {
                let before_msgs = state.messages.len();
                state.messages.retain(|m| {
                    let pending_sync = m.update_request_id.is_some() && !m.update_done;
                    pending_sync || m.created_at >= cutoff_ms
                });
                let remaining_task_refs: HashSet<&str> =
                    state.messages.iter().map(|m| m.task_id.as_str()).collect();
                let before_tasks = state.tasks.len();
                let mut removed_dirs = Vec::new();
                state.tasks.retain(|t| {
                    let can_prune = t.superseded
                        && t.status != TaskStatus::Running
                        && !remaining_task_refs.contains(t.id.as_str());
                    if can_prune && t.spec_id.is_none() {
                        removed_dirs.push(self.task_dir(t));
                    }
                    !can_prune
                });
                for dir in removed_dirs {
                    let _ = fs::remove_dir_all(dir);
                }
                Ok((
                    before_msgs - state.messages.len(),
                    before_tasks - state.tasks.len(),
                ))
            })
            .await?;
        summary["deleted_workflow_messages"] = serde_json::json!(deleted_messages);
        summary["deleted_superseded_tasks"] = serde_json::json!(deleted_superseded_tasks);
        Ok(summary)
    }
    pub async fn configure_task(
        &self,
        id: &str,
        agent: Option<String>,
        config: crate::acp::config::ConfigOverrides,
    ) -> Result<()> {
        if let Some(name) = &agent {
            self.local.agents.get(name)?.validate()?;
        }
        self.edit(|state| {
            let task = state
                .tasks
                .iter_mut()
                .find(|task| task.id == id)
                .context("task not found")?;
            ensure!(
                task.status == TaskStatus::Todo && !task.superseded,
                "configure only pending tasks"
            );
            if let Some(name) = &agent {
                let pool = match task.role {
                    Role::Coding => &state.settings.coding_agents,
                    Role::Review => &state.settings.review_agents,
                };
                ensure!(
                    pool.contains(name),
                    "Agent is not assigned to the task role"
                );
            } else {
                ensure!(
                    config == Default::default(),
                    "configuration requires a selected Agent"
                );
            }
            task.preferred_agent = agent;
            task.config = config;
            Ok(())
        })
        .await
    }

    pub async fn task_action(
        &self,
        id: &str,
        action: &str,
        description: Option<String>,
        agent_id: Option<String>,
    ) -> Result<()> {
        self.edit(|state| {
            let t = state
                .tasks
                .iter_mut()
                .find(|t| t.id == id)
                .context("task not found")?;
            match action {
                "start" | "retry" => {
                    if action == "retry" {
                        ensure!(
                            t.status == TaskStatus::Todo
                                && (t.error.is_some() || t.attempt > 0 && t.paused),
                            "task is not awaiting retry"
                        );
                    }
                    ensure!(!t.superseded, "task was superseded by a newer Spec plan");
                    ensure!(
                        !t.delegation.as_ref().is_some_and(|origin| origin.cancelled),
                        "delegation was cancelled; create a new delegation"
                    );

                    ensure!(t.status != TaskStatus::Done, "task already completed");
                    t.paused = false;
                    t.manual = true;
                    t.error = None;
                }
                "stop" => {
                    t.paused = true;
                    t.manual = false;
                }
                "save" | "update" => {
                    if action == "update" {
                        ensure!(
                            !t.superseded && t.status == TaskStatus::Todo && t.spec_id.is_none(),
                            "edit only pending standalone tasks; revise Spec tasks through the plan"
                        );
                    }
                    ensure!(t.status != TaskStatus::Running, "task is executing");
                    if let Some(text) = description {
                        ensure!(text.len() <= 12000, "description too long");
                        t.description = text;
                    }
                    if let Some(agent) = agent_id {
                        ensure!(
                            agent == t.agent_id.as_deref().unwrap_or(""),
                            "task assignee is allocated from the configured role pool"
                        );
                    }
                }
                _ => bail!("task status is managed by execution; use start or stop"),
            }
            Ok(())
        })
        .await?;
        if action == "stop" {
            self.cancel_matching(None, Some(id)).await?;
        }
        Ok(())
    }
    async fn cancel_matching(&self, spec: Option<&str>, task: Option<&str>) -> Result<()> {
        let snapshot = self.snapshot().await;
        for t in snapshot.tasks.iter().filter(|t| {
            spec.is_some_and(|id| t.spec_id.as_deref() == Some(id)) || task == Some(t.id.as_str())
        }) {
            let id = if t.run_id.is_some() {
                t.run_id.clone()
            } else if let Some(request) = &t.request_id {
                sqlx::query_scalar("SELECT id FROM local_runs WHERE request_id=?")
                    .bind(request)
                    .fetch_optional(&self.local.store.pool)
                    .await?
            } else {
                None
            };
            if let Some(id) = id
                && let Ok(record) = self.local.get(&id, 0).await
            {
                self.cancel_run(
                    &record.run,
                    t.request_id
                        .clone()
                        .unwrap_or_else(|| Uuid::new_v4().to_string()),
                )
                .await?;
            }
        }
        Ok(())
    }
    async fn cancel_run(&self, run: &crate::execution::LocalRun, command_id: String) -> Result<()> {
        if !crate::local::terminal(&run.state) && !run.cancel_requested {
            let result = self
                .local
                .command(
                    &run.run_id,
                    run.attempt_id.clone(),
                    command_id,
                    crate::execution::events::control_command::Payload::Cancel(
                        crate::execution::events::CancelCommand {
                            reason: "Task paused".into(),
                        },
                    ),
                )
                .await;
            if let Err(error) = result {
                // The active handle may have been removed after the snapshot read.
                let current = self.local.get(&run.run_id, 0).await?.run;
                if current.attempt_id != run.attempt_id || !crate::local::terminal(&current.state) {
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}
fn allowed_file(name: &str) -> Result<&str> {
    ensure!(
        name.len() <= 160
            && (!name.starts_with('.') || name == ".spec-state.json")
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)),
        "invalid file name"
    );
    Ok(name)
}
fn read_text(path: &std::path::Path) -> Result<String> {
    artifact_parent(path)?;
    let metadata =
        fs::symlink_metadata(path).with_context(|| format!("read {}", path.display()))?;
    ensure!(
        metadata.is_file() && !metadata.file_type().is_symlink() && metadata.len() <= 128 * 1024,
        "artifact must be a regular file under 128 KiB"
    );
    Ok(fs::read_to_string(path)?)
}
fn write_text(path: &std::path::Path, text: &str) -> Result<()> {
    artifact_parent(path)?;
    use std::io::Write;
    let temp = path.with_extension(format!("{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        fs::File::open(path.parent().context("missing artifact directory")?)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
fn artifact_parent(path: &std::path::Path) -> Result<()> {
    let parent = path.parent().context("missing artifact directory")?;
    for dir in [parent, parent.parent().context("missing artifact root")?] {
        let metadata = fs::symlink_metadata(dir)?;
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "artifact directories must not be symlinks"
        );
    }
    Ok(())
}

#[cfg(test)]
mod deletion_tests {
    use super::*;

    #[tokio::test]
    async fn deletion_checks_actual_run_even_with_stale_task_status() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::store::LocalStore::open(directory.path().join("test.sqlite"))
            .await
            .unwrap();
        let local = LocalRuntime::new(directory.path().to_path_buf(), store)
            .await
            .unwrap();
        let workflow = Workflow::new(local).await.unwrap();
        for state in [
            "running",
            "waiting_input",
            "waiting_approval",
            "failed",
            "cancelled",
            "completed",
        ] {
            let mut task = QueueTask::new(
                "requirement".into(),
                None,
                "test".into(),
                "".into(),
                Role::Coding,
                "test".into(),
            );
            // A paused flag or stale board column does not prove the process stopped.
            task.status = TaskStatus::Running;
            task.paused = true;
            task.request_id = Some(Uuid::new_v4().to_string());
            let run = crate::execution::LocalRun {
                run_id: Uuid::new_v4().to_string(),
                attempt_id: "attempt".into(),
                session_id: "session".into(),
                provider: "pi".into(),
                state: state.into(),
                cancel_requested: true,
                acp_session_id: None,
                requested_config: serde_json::Value::Null,
                execution_plan: serde_json::Value::Null,
                effective_config: serde_json::Value::Null,
                spec_revision: None,
                spec_turn: None,
                workspace_baseline: serde_json::Value::Null,
                fork: false,
                working_directory: None,
                mentions: Default::default(),
                last_sequence: 0,
                wait_reason: None,
                finished_at: None,
                error: None,
                usage: None,
            };
            sqlx::query("INSERT INTO local_runs(id,request_id,agent_id,session_id,prompt,snapshot) VALUES(?,?,'agent','session','',?)")
                .bind(&run.run_id).bind(&task.request_id).bind(serde_json::to_string(&run).unwrap())
                .execute(&workflow.local.store.pool).await.unwrap();
            workflow
                .edit(|snapshot| {
                    snapshot.tasks.push(task.clone());
                    if crate::local::terminal(state) {
                        let mut message =
                            TaskMessage::new(&task, "completed", "test", "历史记录".into());
                        message.update_request_id = Some(Uuid::new_v4().to_string());
                        snapshot.messages.push(message);
                    }
                    Ok(())
                })
                .await
                .unwrap();
            let result = workflow.delete_task(&task.id).await;
            assert_eq!(result.is_ok(), crate::local::terminal(state), "{state}");
            assert_eq!(
                workflow
                    .snapshot()
                    .await
                    .tasks
                    .iter()
                    .any(|item| item.id == task.id),
                !crate::local::terminal(state)
            );
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM local_runs WHERE id=?")
                .bind(&run.run_id)
                .fetch_one(&workflow.local.store.pool)
                .await
                .unwrap();
            assert_eq!(count, 1, "deletion must preserve execution history");
            if crate::local::terminal(state) {
                workflow.update_task_documents().await.unwrap();
                assert!(
                    workflow
                        .snapshot()
                        .await
                        .messages
                        .iter()
                        .any(|message| message.task_id == task.id)
                );
            }
        }
        assert!(workflow.delete_task("missing").await.is_err());
    }

    #[tokio::test]
    async fn migrates_legacy_workflow_state_and_prunes_normalized_rows() {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join("test.sqlite");
        let store = crate::store::LocalStore::open(db_path.clone())
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS workflow_state (
                 id INTEGER PRIMARY KEY CHECK(id=1),
                 snapshot TEXT NOT NULL
             )",
        )
        .execute(&store.pool)
        .await
        .unwrap();

        let active_task = QueueTask::new(
            "req-1".into(),
            None,
            "active".into(),
            "".into(),
            Role::Coding,
            "task-active".into(),
        );
        let mut old_superseded = QueueTask::new(
            "req-1".into(),
            None,
            "superseded".into(),
            "".into(),
            Role::Coding,
            "task-superseded".into(),
        );
        old_superseded.superseded = true;

        let mut done_msg =
            TaskMessage::new(&old_superseded, "completed", "done-1", "旧历史通知".into());
        done_msg.created_at = 1_000;
        done_msg.update_done = true;

        let mut pending_msg =
            TaskMessage::new(&active_task, "completed", "pending-1", "待同步通知".into());
        pending_msg.created_at = 1_000;
        pending_msg.update_request_id = Some(Uuid::new_v4().to_string());
        pending_msg.update_done = false;

        let legacy = Snapshot {
            settings: Settings {
                main_agent: Some("planner".into()),
                coding_agents: vec!["coder".into()],
                review_agents: vec!["reviewer".into()],
                automatic: false,
                max_repair_rounds: 2,
                max_discussion_members: 0,
            },
            specs: Vec::new(),
            tasks: vec![active_task.clone(), old_superseded],
            conversations: Vec::new(),
            messages: vec![done_msg, pending_msg.clone()],
        };
        sqlx::query("INSERT INTO workflow_state(id, snapshot) VALUES(1, ?)")
            .bind(serde_json::to_string(&legacy).unwrap())
            .execute(&store.pool)
            .await
            .unwrap();

        let local = LocalRuntime::new(directory.path().to_path_buf(), store)
            .await
            .unwrap();
        let workflow = Workflow::new(local).await.unwrap();

        let legacy_rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workflow_state")
            .fetch_one(&workflow.local.store.pool)
            .await
            .unwrap();
        assert_eq!(legacy_rows, 0);

        let summary = workflow.prune_history(30).await.unwrap();
        assert_eq!(summary["deleted_workflow_messages"], 1);
        assert_eq!(summary["deleted_superseded_tasks"], 1);

        let reloaded = Workflow::new(workflow.local.clone()).await.unwrap();
        let state = reloaded.snapshot().await;
        assert_eq!(state.settings.max_repair_rounds, 2);
        assert_eq!(state.tasks.len(), 1);
        assert_eq!(state.tasks[0].id, active_task.id);
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].id, pending_msg.id);
    }

    #[tokio::test]
    async fn auto_repair_circuit_breaker_pauses_after_limit_and_resets_on_resume() {
        let directory = tempfile::tempdir().unwrap();
        let store = crate::store::LocalStore::open(directory.path().join("test.sqlite"))
            .await
            .unwrap();
        let local = LocalRuntime::new(directory.path().to_path_buf(), store)
            .await
            .unwrap();
        let workflow = Workflow::new(local).await.unwrap();

        let spec_dir_name = "202612180000-spec";
        let spec_dir = directory.path().join("specs").join(spec_dir_name);
        fs::create_dir_all(&spec_dir).unwrap();

        let spec = Spec {
            id: Uuid::new_v4().to_string(),
            project_id: "proj-1".into(),
            requirement_id: "req-1".into(),
            title: "测试返修熔断".into(),
            description: "验证上限暂停".into(),
            kind: SpecKind::Feature,
            directory: spec_dir_name.into(),
            phase: Phase::Verifying,
            paused: false,
            round: 1,
            auto_repair_count: 0,
            session_id: Uuid::new_v4().to_string(),
            agent_id: None,
            plan: Plan {
                criteria: vec![Criterion {
                    id: "AC-01".into(),
                    text: "必须通过".into(),
                }],
                tasks: vec![PlanTask {
                    id: "T-01".into(),
                    title: "实现功能".into(),
                    description: String::new(),
                    acceptance_ids: vec!["AC-01".into()],
                }],
            },
            document_revision: None,
            execution_revision: None,
            document_approvals: Some(HashMap::new()),
            document_run_id: None,
            approvals: Vec::new(),
            error: None,
        };
        let spec_id = spec.id.clone();

        let mut coding = QueueTask::new(
            "req-1".into(),
            Some(&spec),
            "实现功能".into(),
            String::new(),
            Role::Coding,
            spec.directory.clone(),
        );
        coding.plan_id = Some("T-01".into());
        coding.status = TaskStatus::Done;
        let coding_id = coding.id.clone();

        workflow
            .edit(|state| {
                state.settings.max_repair_rounds = 2;
                state.specs.push(spec);
                state.tasks.push(coding);
                Ok(())
            })
            .await
            .unwrap();

        for round in 1..=3 {
            workflow.spec_tick().await.unwrap();
            workflow
                .edit(|state| {
                    let review = state
                        .tasks
                        .iter_mut()
                        .find(|t| t.role == Role::Review && t.round == round)
                        .expect("review task created for round");
                    review.status = TaskStatus::Done;
                    review.agent_id = Some("reviewer".into());
                    review.result = Some(TaskResult {
                        outcome: "failed".into(),
                        summary: format!("第 {round} 轮失败"),
                        evidence: "断言未满足".into(),
                        responsible_task_id: Some("T-01".into()),
                    });
                    Ok(())
                })
                .await
                .unwrap();
            workflow.spec_tick().await.unwrap();

            let state = workflow.snapshot().await;
            let current_spec = state.specs.iter().find(|s| s.id == spec_id).unwrap();
            let current_coding = state.tasks.iter().find(|t| t.id == coding_id).unwrap();
            assert_eq!(current_spec.phase, Phase::Repairing);
            assert_eq!(current_spec.auto_repair_count, round);

            if round <= 2 {
                assert!(!current_spec.paused);
                assert!(!current_coding.paused);
                workflow
                    .edit(|state| {
                        state
                            .tasks
                            .iter_mut()
                            .find(|t| t.id == coding_id)
                            .unwrap()
                            .status = TaskStatus::Done;
                        Ok(())
                    })
                    .await
                    .unwrap();
                workflow.spec_tick().await.unwrap();
                let next_state = workflow.snapshot().await;
                let next_spec = next_state.specs.iter().find(|s| s.id == spec_id).unwrap();
                assert_eq!(next_spec.phase, Phase::Verifying);
                assert_eq!(next_spec.round, round + 1);
            } else {
                assert!(current_spec.paused);
                assert!(current_coding.paused);
                assert!(
                    current_spec
                        .error
                        .as_deref()
                        .is_some_and(|e| e.contains("连续未通过 2 轮"))
                );
                assert!(
                    state
                        .messages
                        .iter()
                        .any(|m| m.kind == "repair_paused" && m.content.contains("@用户"))
                );
            }
        }

        workflow.spec_action(&spec_id, "resume").await.unwrap();
        let resumed = workflow.snapshot().await;
        let resumed_spec = resumed.specs.iter().find(|s| s.id == spec_id).unwrap();
        let resumed_coding = resumed.tasks.iter().find(|t| t.id == coding_id).unwrap();
        assert!(!resumed_spec.paused);
        assert_eq!(resumed_spec.auto_repair_count, 0);
        assert!(resumed_spec.error.is_none());
        assert!(!resumed_coding.paused);
    }
}
