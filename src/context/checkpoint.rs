use crate::{
    agent_access::{AgentContext, visible_spec},
    workflow::Workflow,
};
use anyhow::{Context, Result, ensure};
use clap::{Args, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use uuid::Uuid;

pub const MAX_CHECKPOINT_BYTES: usize = 64 * 1024;

#[derive(Debug, Serialize, Deserialize, Subcommand)]
pub enum CheckpointOps {
    Save(CheckpointInput),
    Get {
        id: String,
    },
    List {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        task: Option<String>,
    },
}

#[derive(Debug, Serialize, Deserialize, Args)]
pub struct CheckpointInput {
    #[arg(long)]
    pub run: Option<String>,
    /// Local Markdown file path, or '-' to read Markdown from stdin
    #[arg(long)]
    #[serde(default)]
    pub file: String,
    /// Markdown content populated from --file by CLI or supplied directly via HTTP
    #[arg(skip)]
    #[serde(default)]
    pub content: String,
}

fn visible(checkpoint: &Value, ctx: Option<&AgentContext>) -> bool {
    let Some(ctx) = ctx else { return true };
    checkpoint["run_id"] == ctx.run_id
        || (ctx
            .task_id
            .as_ref()
            .is_some_and(|id| checkpoint["task_id"] == *id))
        || (ctx
            .spec_id
            .as_ref()
            .is_some_and(|id| checkpoint["spec_id"] == *id)
            && ctx
                .requirement_id
                .as_ref()
                .is_some_and(|id| checkpoint["requirement_id"] == *id))
}

fn summarize_markdown(content: &str) -> String {
    let line = content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .trim_start_matches('#')
        .trim();
    let mut out = String::new();
    for ch in line.chars().take(200) {
        out.push(ch);
    }
    if line.chars().count() > 200 {
        out.push('…');
    }
    out
}

fn legacy_markdown(checkpoint: &Value) -> Option<String> {
    let sections = [
        ("Completed", "completed_work"),
        ("Remaining", "remaining_work"),
        ("Decisions", "decisions"),
        ("Changed Files", "changed_files"),
        ("Validation", "validation_results"),
        ("Risks", "risks"),
        ("Next Action", "next_action"),
    ];
    let mut parts = Vec::new();
    for (heading, key) in sections {
        if let Some(text) = checkpoint.get(key).and_then(Value::as_str)
            && !text.trim().is_empty()
        {
            parts.push(format!("## {heading}\n\n{}", text.trim()));
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn normalize_checkpoint(mut value: Value, include_content: bool) -> Value {
    if value.get("content").and_then(Value::as_str).is_none()
        && let Some(md) = legacy_markdown(&value)
    {
        value["content"] = json!(md);
    }
    if value.get("summary").and_then(Value::as_str).is_none()
        && let Some(content) = value.get("content").and_then(Value::as_str)
    {
        value["summary"] = json!(summarize_markdown(content));
    }
    if !include_content && let Some(obj) = value.as_object_mut() {
        obj.remove("content");
    }
    value
}

pub(crate) async fn execute(
    workflow: &Workflow,
    ctx: Option<&AgentContext>,
    op: CheckpointOps,
) -> Result<Value> {
    let local = &workflow.local;
    match op {
        CheckpointOps::Save(input) => {
            let run_id = match ctx {
                Some(ctx) => {
                    ensure!(
                        input.run.as_deref().is_none_or(|run| run == ctx.run_id),
                        "checkpoint must belong to the active run"
                    );
                    ctx.run_id.clone()
                }
                None => input
                    .run
                    .clone()
                    .context("--run is required outside an agent execution")?,
            };
            ensure!(
                !input.content.trim().is_empty(),
                "checkpoint content must not be empty"
            );
            ensure!(
                input.content.len() <= MAX_CHECKPOINT_BYTES,
                "checkpoint content exceeds 64 KiB"
            );
            let record = local.get(&run_id, 0).await?;
            let workspace = record
                .run
                .working_directory
                .as_deref()
                .context("run has no workspace")?;
            let mut scope = ctx
                .map(|ctx| {
                    (
                        ctx.project_id.clone(),
                        ctx.requirement_id.clone(),
                        ctx.spec_id.clone(),
                        ctx.task_id.clone(),
                    )
                })
                .unwrap_or_default();
            if ctx.is_none() {
                let task = workflow
                    .read(|state| {
                        state
                            .tasks
                            .iter()
                            .find(|task| {
                                task.run_id.as_deref() == Some(&run_id)
                                    || task.last_run_id.as_deref() == Some(&run_id)
                            })
                            .cloned()
                    })
                    .await;
                if let Some(task) = task {
                    scope.1 = Some(task.requirement_id);
                    scope.2 = task.spec_id;
                    scope.3 = Some(task.id);
                }
            }
            let revision = if let Some(spec_id) = scope.2.as_deref() {
                let spec = visible_spec(workflow, ctx, spec_id).await?;
                if scope.0.is_none() {
                    scope.0 = Some(spec.project_id);
                }
                record.run.spec_revision.clone()
            } else {
                None
            };
            let id = Uuid::new_v4().to_string();
            let created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as i64;
            let summary = summarize_markdown(&input.content);
            let value = json!({
                "id": id,
                "agent_id": record.agent_id,
                "session_id": record.run.session_id,
                "run_id": run_id,
                "attempt_id": record.run.attempt_id,
                "project_id": scope.0,
                "requirement_id": scope.1,
                "spec_id": scope.2,
                "spec_revision": revision,
                "task_id": scope.3,
                "working_directory": workspace,
                "summary": summary,
                "content": input.content,
                "created_at": created_at,
                "effective_config": record.run.effective_config,
            });
            sqlx::query("INSERT INTO acp_checkpoints(id,session_id,run_id,agent_id,task_id,spec_id,requirement_id,snapshot,created_at) VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(&id)
                .bind(value["session_id"].as_str())
                .bind(&run_id)
                .bind(value["agent_id"].as_str())
                .bind(scope.3)
                .bind(scope.2)
                .bind(scope.1)
                .bind(value.to_string())
                .bind(created_at)
                .execute(&local.store.pool)
                .await?;
            local.touch();
            Ok(json!({"checkpoint": value}))
        }
        CheckpointOps::Get { id } => {
            let stored: Option<String> =
                sqlx::query_scalar("SELECT snapshot FROM acp_checkpoints WHERE id=?")
                    .bind(&id)
                    .fetch_optional(&local.store.pool)
                    .await?;
            let checkpoint: Value = serde_json::from_str(&stored.context("checkpoint not found")?)?;
            ensure!(
                visible(&checkpoint, ctx),
                "checkpoint is outside the execution scope"
            );
            Ok(json!({"checkpoint": normalize_checkpoint(checkpoint, true)}))
        }
        CheckpointOps::List { session, task } => {
            let rows = sqlx::query(
                "SELECT snapshot FROM acp_checkpoints WHERE (? IS NULL OR session_id=?) AND (? IS NULL OR task_id=?) ORDER BY created_at DESC LIMIT 100",
            )
            .bind(&session)
            .bind(&session)
            .bind(&task)
            .bind(&task)
            .fetch_all(&local.store.pool)
            .await?;
            let checkpoints = rows
                .into_iter()
                .map(|row| serde_json::from_str::<Value>(&row.get::<String, _>(0)))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(json!({
                "checkpoints": checkpoints
                    .into_iter()
                    .filter(|value| visible(value, ctx))
                    .map(|value| normalize_checkpoint(value, false))
                    .collect::<Vec<_>>()
            }))
        }
    }
}

pub(crate) async fn latest(
    pool: &SqlitePool,
    session_id: &str,
    task_id: Option<&str>,
    spec_id: Option<&str>,
    requirement_id: Option<&str>,
) -> Result<Vec<Value>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT snapshot FROM acp_checkpoints WHERE session_id=? OR (? IS NOT NULL AND task_id=?) OR (? IS NOT NULL AND spec_id=? AND requirement_id=?) ORDER BY created_at DESC LIMIT 1",
    )
    .bind(session_id)
    .bind(task_id)
    .bind(task_id)
    .bind(spec_id)
    .bind(spec_id)
    .bind(requirement_id)
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|row| {
            let value: Value = serde_json::from_str(&row)?;
            Ok(normalize_checkpoint(value, true))
        })
        .collect()
}
