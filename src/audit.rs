use crate::{agent_access::AgentContext, http_cli::Route, local::LocalRuntime, platform::AuditOps};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Row, sqlite::SqliteRow};

pub(crate) async fn record(
    local: &LocalRuntime,
    agent: &AgentContext,
    action: &str,
    route: &Route,
    outcome: &str,
) -> Result<()> {
    sqlx::query("INSERT INTO agent_audit (agent_id,run_id,role,requirement_id,spec_id,task_id,action,method,resource,outcome) VALUES (?,?,?,?,?,?,?,?,?,?)")
        .bind(&agent.agent_id).bind(&agent.run_id).bind(serde_json::to_value(agent.role)?.as_str().unwrap())
        .bind(&agent.requirement_id).bind(&agent.spec_id).bind(&agent.task_id)
        .bind(action).bind(route.method.as_str()).bind(&route.path).bind(outcome)
        .execute(&local.store.pool).await?;
    Ok(())
}
fn entry(row: &SqliteRow) -> Value {
    json!({"id":row.get::<i64,_>("id"),"created_at":row.get::<String,_>("created_at"),
        "agent_id":row.get::<String,_>("agent_id"),"run_id":row.get::<String,_>("run_id"),"role":row.get::<String,_>("role"),
        "requirement_id":row.get::<Option<String>,_>("requirement_id"),"spec_id":row.get::<Option<String>,_>("spec_id"),
        "task_id":row.get::<Option<String>,_>("task_id"),"action":row.get::<String,_>("action"),
        "method":row.get::<String,_>("method"),"resource":row.get::<String,_>("resource"),"outcome":row.get::<String,_>("outcome")})
}
pub(crate) async fn read(local: &LocalRuntime, operation: AuditOps) -> Result<Value> {
    match operation {
        AuditOps::List { agent, limit } => {
            ensure!(
                (1..=100).contains(&limit),
                "limit must be between 1 and 100"
            );
            let rows=sqlx::query("SELECT * FROM agent_audit WHERE (?1 IS NULL OR agent_id=?1) ORDER BY id DESC LIMIT ?2")
                .bind(agent).bind(i64::from(limit)).fetch_all(&local.store.pool).await?;
            Ok(json!({"entries":rows.iter().map(entry).collect::<Vec<_>>()}))
        }
        AuditOps::Get { id } => {
            let row = sqlx::query("SELECT * FROM agent_audit WHERE id=?")
                .bind(id)
                .fetch_optional(&local.store.pool)
                .await?
                .context("audit entry not found")?;
            Ok(json!({"entry":entry(&row)}))
        }
    }
}
