//! Only local user submissions. The admission lock spans workflow-specific setup
//! (including fork creation); SQLite keeps the decision after a restart.
use super::*;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::{Mutex as Gate, OwnedMutexGuard};

#[derive(Clone, Default)]
pub(super) struct Requests(Arc<Mutex<HashMap<String, Weak<Gate<()>>>>>);

impl Requests {
    async fn lock(&self, id: &str) -> OwnedMutexGuard<()> {
        let gate = {
            let mut gates = self.0.lock().unwrap();
            gates.retain(|_, entry| entry.strong_count() != 0);
            gates.get(id).and_then(Weak::upgrade).unwrap_or_else(|| {
                let gate = Arc::new(Gate::new(()));
                gates.insert(id.to_owned(), Arc::downgrade(&gate));
                gate
            })
        };
        gate.lock_owned().await
    }
}

fn conflict(message: &str) -> anyhow::Error {
    crate::CommandError {
        code: "CONFLICT".into(),
        message: message.into(),
    }
    .into()
}

fn validate(id: &str) -> Result<()> {
    ensure!(
        uuid::Uuid::parse_str(id).is_ok(),
        "request_id must be a UUID"
    );
    Ok(())
}

pub(super) async fn submit(
    s: WebState,
    id: String,
    scope: String,
    payload: Value,
    work: impl Future<Output = ApiResult> + Send + 'static,
) -> ApiResult {
    validate(&id)?;
    // An HTTP disconnect must not cancel a half-created fork or Spec transition.
    tokio::spawn(async move {
        let _guard = s.requests.lock(&id).await;
        let pool = &s.local.store.pool;
        let mut intent = json!([scope, payload]);
        // serde_json preserves insertion order, including inside option maps.
        intent.sort_all_objects();
        let digest = format!("{:x}", Sha256::digest(intent.to_string()));
        let mut tx = pool
            .begin_with("BEGIN IMMEDIATE")
            .await
            .map_err(anyhow::Error::from)?;
        let binding: Option<(Option<String>, String)> =
            sqlx::query_as("SELECT digest,state FROM direct_requests WHERE request_id=?")
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(anyhow::Error::from)?;
        let snapshot: Option<String> =
            sqlx::query_scalar("SELECT snapshot FROM local_runs WHERE request_id=?")
                .bind(&id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(anyhow::Error::from)?;
        if let Some((saved, state)) = binding {
            if state == "discarded" {
                return Err(conflict("原请求已放弃，请新建消息").into());
            }
            if saved.as_deref() != Some(&digest) {
                return Err(conflict("同一请求的目标、正文或配置已变化").into());
            }
            if let Some(snapshot) = snapshot {
                tx.commit().await.map_err(anyhow::Error::from)?;
                let run: Value = serde_json::from_str(&snapshot).map_err(anyhow::Error::from)?;
                if scope.starts_with("fork/") {
                    let parent: String = sqlx::query_scalar(
                        "SELECT source_session_id FROM local_chat_forks WHERE id=? AND deleted=0",
                    )
                    .bind(run["session_id"].as_str())
                    .fetch_optional(pool)
                    .await
                    .map_err(anyhow::Error::from)?
                    .context("侧边对话已删除")?;
                    let fork = s
                        .local
                        .chat_forks(&parent)
                        .await?
                        .into_iter()
                        .find(|f| run["session_id"] == f.id)
                        .context("原分支不可用")?;
                    return Ok(Json(json!({"run":run,"fork":fork})));
                }
                return Ok(Json(json!({"run":run})));
            }
            if state == "accepted" {
                return Err(conflict("原会话已删除，不能重新执行").into());
            }
        } else {
            if snapshot.is_some() {
                return Err(conflict("旧请求缺少配置摘要，请查看原执行结果").into());
            }
            sqlx::query("INSERT INTO direct_requests VALUES(?,?,'bound')")
                .bind(&id)
                .bind(digest)
                .execute(&mut *tx)
                .await
                .map_err(anyhow::Error::from)?;
        }
        tx.commit().await.map_err(anyhow::Error::from)?;
        let result = work.await;
        // Validation failures did not admit a run. Preserve the legacy ability
        // to correct an invalid request. A committed receipt is never released.
        if result.is_err() {
            sqlx::query("DELETE FROM direct_requests WHERE request_id=? AND state='bound'")
                .bind(&id).execute(pool).await.map_err(anyhow::Error::from)?;
        }
        result
    })
    .await
    .map_err(anyhow::Error::from)?
}

pub(super) async fn direct(
    State(s): State<WebState>,
    Path(id): Path<String>,
    method: axum::http::Method,
) -> ApiResult {
    validate(&id)?;
    let discard = method == axum::http::Method::DELETE;
    let _guard = if discard {
        Some(s.requests.lock(&id).await)
    } else {
        None
    };
    let mut tx = s
        .local
        .store
        .pool
        .begin_with(if discard { "BEGIN IMMEDIATE" } else { "BEGIN" })
        .await
        .map_err(anyhow::Error::from)?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT id,session_id FROM local_runs WHERE request_id=?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
    if discard && row.is_none() {
        sqlx::query("INSERT INTO direct_requests VALUES(?,NULL,'discarded') ON CONFLICT(request_id) DO UPDATE SET state='discarded' WHERE state='bound'")
            .bind(&id).execute(&mut *tx).await.map_err(anyhow::Error::from)?;
    }
    let state: Option<String> =
        sqlx::query_scalar("SELECT state FROM direct_requests WHERE request_id=?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    let status = match (row.is_some(), state.as_deref()) {
        (true, None) => "legacy",
        (true, _) => "accepted",
        (false, Some("accepted")) => "deleted",
        (false, Some("discarded")) => "discarded",
        _ => "missing",
    };
    Ok(Json(
        json!({"state":status,"run":row.map(|(id,session)|json!({"id":id,"session":session}))}),
    ))
}

pub(super) async fn group(
    State(s): State<WebState>,
    Path((req, id)): Path<(String, String)>,
    method: axum::http::Method,
) -> ApiResult {
    let id = uuid::Uuid::parse_str(&id)
        .context("无效的消息 ID")?
        .to_string();
    let discard = method == axum::http::Method::DELETE;
    let mut tx = s
        .local
        .store
        .pool
        .begin_with(if discard { "BEGIN IMMEDIATE" } else { "BEGIN" })
        .await
        .map_err(anyhow::Error::from)?;
    let saved: Option<(String, Option<String>)> =
        sqlx::query_as("SELECT requirement_id,agent_id FROM group_messages WHERE id=?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
    if let Some((owner, author)) = saved {
        if owner != req || author.is_some() {
            return Err(conflict("该消息不属于当前需求的用户").into());
        }
        return Ok(Json(json!({"state":"accepted","message_id":id})));
    }
    if discard {
        sqlx::query("INSERT OR IGNORE INTO group_user_discards VALUES(?,?)")
            .bind(&id)
            .bind(&req)
            .execute(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
    }
    let owner: Option<String> =
        sqlx::query_scalar("SELECT requirement_id FROM group_user_discards WHERE request_id=?")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    if owner.as_ref().is_some_and(|v| v != &req) {
        return Err(conflict("请求不属于当前需求").into());
    }
    Ok(Json(
        json!({"state":if owner.is_some(){"discarded"}else{"missing"}}),
    ))
}
