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
    #[arg(long)]
    pub completed: String,
    #[arg(long, default_value = "")]
    pub remaining: String,
    #[arg(long, default_value = "")]
    pub decisions: String,
    #[arg(long, default_value = "")]
    pub changes: String,
    #[arg(long, default_value = "")]
    pub validation: String,
    #[arg(long, default_value = "")]
    pub risks: String,
    #[arg(long, default_value = "")]
    pub next_action: String,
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
            for value in [
                &input.completed,
                &input.remaining,
                &input.decisions,
                &input.changes,
                &input.validation,
                &input.risks,
                &input.next_action,
            ] {
                ensure!(value.len() <= 8192, "checkpoint field exceeds 8 KiB");
            }
            ensure!(
                !input.completed.trim().is_empty(),
                "checkpoint must describe work completed"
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
                spec.execution_revision.or(spec.document_revision)
            } else {
                None
            };
            let id = Uuid::new_v4().to_string();
            let created_at = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_millis() as i64;
            let value = json!({
                "id":id,"agent_id":record.agent_id,"session_id":record.run.session_id,"run_id":run_id,
                "attempt_id":record.run.attempt_id,"project_id":scope.0,"requirement_id":scope.1,
                "spec_id":scope.2,"spec_revision":revision,"task_id":scope.3,
                "working_directory":workspace,
                "completed_work":input.completed,"remaining_work":input.remaining,"decisions":input.decisions,
                "changed_files":input.changes,"validation_results":input.validation,"risks":input.risks,"next_action":input.next_action,
                "created_at":created_at,"effective_config":record.run.effective_config,
            });
            sqlx::query("INSERT INTO acp_checkpoints(id,session_id,run_id,agent_id,task_id,spec_id,requirement_id,snapshot,created_at) VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(&id).bind(value["session_id"].as_str()).bind(&run_id).bind(value["agent_id"].as_str()).bind(scope.3).bind(scope.2).bind(scope.1).bind(value.to_string()).bind(created_at).execute(&local.store.pool).await?;
            local.touch();
            Ok(json!({"checkpoint":value}))
        }
        CheckpointOps::Get { id } => {
            let stored: Option<String> =
                sqlx::query_scalar("SELECT snapshot FROM acp_checkpoints WHERE id=?")
                    .bind(id)
                    .fetch_optional(&local.store.pool)
                    .await?;
            let checkpoint: Value = serde_json::from_str(&stored.context("checkpoint not found")?)?;
            ensure!(
                visible(&checkpoint, ctx),
                "checkpoint is outside the execution scope"
            );
            Ok(json!({"checkpoint":checkpoint}))
        }
        CheckpointOps::List { session, task } => {
            let rows=sqlx::query("SELECT snapshot FROM acp_checkpoints WHERE (? IS NULL OR session_id=?) AND (? IS NULL OR task_id=?) ORDER BY created_at DESC LIMIT 100")
                .bind(&session).bind(&session).bind(&task).bind(&task).fetch_all(&local.store.pool).await?;
            let checkpoints = rows
                .into_iter()
                .map(|row| serde_json::from_str::<Value>(row.get::<&str, _>("snapshot")))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            Ok(
                json!({"checkpoints":checkpoints.into_iter().filter(|value|visible(value,ctx)).collect::<Vec<_>>()}),
            )
        }
    }
}

pub(crate) async fn latest(
    pool: &SqlitePool,
    session: &str,
    task: Option<&str>,
    spec: Option<&str>,
    requirement: Option<&str>,
) -> Result<Vec<Value>> {
    let rows:Vec<String>=sqlx::query_scalar("SELECT snapshot FROM acp_checkpoints WHERE session_id=? OR (? IS NOT NULL AND task_id=?) OR (? IS NOT NULL AND spec_id=? AND requirement_id=?) ORDER BY created_at DESC LIMIT 1")
        .bind(session).bind(task).bind(task).bind(spec).bind(spec).bind(requirement).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| serde_json::from_str(&row))
        .collect::<std::result::Result<Vec<_>, _>>()?)
}
