//! Unified SQLite Session Inbox, message delivery records, and serialized TaskRun settlement.
use super::config::ConfigOverrides;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    Queue,
    Steer,
    Notify,
}

impl DeliveryMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Steer => "steer",
            Self::Notify => "notify",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "queue" => Ok(Self::Queue),
            "steer" => Ok(Self::Steer),
            "notify" => Ok(Self::Notify),
            other => bail!("unsupported delivery_mode '{other}'; expected queue, steer, or notify"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SenderKind {
    User,
    Agent,
    Workflow,
    System,
}

impl SenderKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
            Self::Workflow => "workflow",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboxMessage {
    pub id: String,
    pub session_id: String,
    pub seq: i64,
    pub revision: i64,
    pub idempotency_key: Option<String>,
    pub sender_kind: String,
    pub sender_id: String,
    pub delivery_mode: String,
    pub body: String,
    pub config_snapshot: Value,
    pub task_id: Option<String>,
    pub attempt_id: Option<String>,
    pub reply_to_message_id: Option<String>,
    pub state: String,
    pub protocol_message_id: Option<String>,
    pub turn_id: Option<String>,
    pub error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub delivered_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageDelivery {
    pub id: String,
    pub message_id: String,
    pub session_id: String,
    pub run_id: Option<String>,
    pub attempt_id: Option<String>,
    pub turn_id: Option<String>,
    pub delivery_mode: String,
    pub protocol_version: i64,
    pub protocol_message_id: Option<String>,
    pub state: String,
    pub error: Option<String>,
    pub created_at: String,
    pub acked_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EnqueueInput {
    pub delivery_mode: DeliveryMode,
    pub body: String,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub config_snapshot: Option<ConfigOverrides>,
    #[serde(default = "default_sender_kind")]
    pub sender_kind: SenderKind,
    #[serde(default)]
    pub sender_id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub attempt_id: Option<String>,
    #[serde(default)]
    pub reply_to_message_id: Option<String>,
    #[serde(default)]
    pub planning: Option<crate::workflow::PlanningOptions>,
    #[serde(skip)]
    pub(crate) spec_binding: Option<Value>,
    #[serde(skip)]
    pub(crate) agent_fingerprint: Option<String>,
}

impl EnqueueInput {
    fn digest(&self) -> Result<String> {
        let original = json!({
            "body": self.body, "config": self.config_snapshot, "planning":self.planning,
            "mode":self.delivery_mode, "sender":self.sender_kind, "sender_id":self.sender_id,
            "reply":self.reply_to_message_id, "task":self.task_id, "attempt":self.attempt_id
        });
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(&original)?)))
    }
}

fn default_sender_kind() -> SenderKind {
    SenderKind::User
}

#[derive(Debug, Clone)]
pub enum TaskSettlementAction {
    /// Valid receipt already exists: stop claiming new messages, preserve unsent messages.
    SettleWithReceipt { preserved_queued: usize },
    /// No receipt, user stopped or run failed/cancelled: pause auto-dispatch and preserve messages.
    PauseStoppedOrFailed { preserved_queued: usize },
    /// Pending/uncertain delivery exists: defer missing-receipt judgment.
    WaitPendingOrUncertain { pending_count: usize },
    /// Normal idle, no receipt, next deliverable Queue message claimed for same attempt.
    DispatchNext(Box<InboxMessage>),
    /// Normal idle, no receipt, Queue empty (Notify does not block).
    SettleMissingReceipt,
}

fn row_to_message(row: &sqlx::sqlite::SqliteRow) -> InboxMessage {
    let cfg_raw: String = row.get("config_snapshot");
    let config_snapshot = serde_json::from_str(&cfg_raw).unwrap_or_else(|_| json!({}));
    InboxMessage {
        id: row.get("id"),
        session_id: row.get("session_id"),
        seq: row.get("seq"),
        revision: row.get("revision"),
        idempotency_key: row.get("idempotency_key"),
        sender_kind: row.get("sender_kind"),
        sender_id: row.get("sender_id"),
        delivery_mode: row.get("delivery_mode"),
        body: row.get("body"),
        config_snapshot,
        task_id: row.get("task_id"),
        attempt_id: row.get("attempt_id"),
        reply_to_message_id: row.get("reply_to_message_id"),
        state: row.get("state"),
        protocol_message_id: row.get("protocol_message_id"),
        turn_id: row.get("turn_id"),
        error: row.get("error"),
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
        delivered_at: row.get("delivered_at"),
    }
}

fn row_to_delivery(row: &sqlx::sqlite::SqliteRow) -> MessageDelivery {
    MessageDelivery {
        id: row.get("id"),
        message_id: row.get("message_id"),
        session_id: row.get("session_id"),
        run_id: row.get("run_id"),
        attempt_id: row.get("attempt_id"),
        turn_id: row.get("turn_id"),
        delivery_mode: row.get("delivery_mode"),
        protocol_version: row.get("protocol_version"),
        protocol_message_id: row.get("protocol_message_id"),
        state: row.get("state"),
        error: row.get("error"),
        created_at: row.get("created_at"),
        acked_at: row.get("acked_at"),
    }
}

/// On daemon restart: mark in-flight deliveries as `uncertain` (never blindly resend)
/// and protect pending deliveries while clearing obsolete empty queue pauses.
pub async fn recover_on_startup(pool: &SqlitePool) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("UPDATE acp_session_state SET auto_dispatch_paused=1,pause_reason=COALESCE(pause_reason,'execution_interrupted_after_restart'),foreground_state='idle',replaying=0,active_turn_id=NULL,background_state='stopped',background_snapshot=NULL WHERE foreground_state!='idle' OR replaying!=0 OR background_state IN ('active','anomalous')")
        .execute(&mut *tx).await?;
    // Ledger recovery already confirmed shutdown. Clear stale cleanup blocks
    // and invalidate those protocol sessions before any explicit resume.
    sqlx::query("UPDATE local_sessions SET acp_id=NULL,blocked=0 WHERE blocked!=0")
        .execute(&mut *tx).await?;
    sqlx::query("UPDATE acp_turns SET state='interrupted',finished_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE state='running' AND origin='autonomous'")
        .execute(&mut *tx).await?;
    let waiting: Vec<String> = sqlx::query_scalar(
        "SELECT d.message_id FROM acp_message_deliveries d
         JOIN local_runs r ON r.id=d.run_id JOIN acp_attempts a ON a.id=d.attempt_id AND a.run_id=r.id
         WHERE d.delivery_mode='queue' AND d.state='sending' AND a.state='queued'
           AND json_extract(r.snapshot,'$.state')='queued'",
    ).fetch_all(&mut *tx).await?;
    for id in waiting {
        requeue_in_transaction(&mut tx, &id).await?;
    }
    reconcile_terminal_runs(&mut tx).await?;
    // A claim without a delivery is still local. No protocol send can have occurred.
    sqlx::query("UPDATE acp_inbox_messages SET state='queued' WHERE state='delivering' AND delivery_mode='queue' AND NOT EXISTS(SELECT 1 FROM acp_message_deliveries d WHERE d.message_id=acp_inbox_messages.id AND d.state IN ('sending','acked','uncertain')) AND EXISTS(SELECT 1 FROM acp_inbox_intents i WHERE i.message_id=acp_inbox_messages.id)")
        .execute(&mut *tx).await?;
    let affected_sessions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT session_id FROM acp_inbox_messages WHERE state='delivering'",
    )
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE acp_inbox_messages SET state='uncertain', error=COALESCE(error,'daemon restarted while delivery was in flight; confirm before resending'), updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE state='delivering'",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE acp_message_deliveries SET state='uncertain', error=COALESCE(error,'daemon restarted while delivery was in flight') WHERE state='sending'",
    )
    .execute(&mut *tx)
    .await?;
    for sid in affected_sessions {
        sqlx::query(
            "INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason,updated_at) VALUES(?,1,'delivery_uncertain_after_restart',strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason='delivery_uncertain_after_restart',updated_at=excluded.updated_at",
        )
        .bind(&sid)
        .execute(&mut *tx)
        .await?;
    }
    // Reconcile legacy pauses only after reconstructing in-flight deliveries.
    release_empty_queue(&mut tx, None).await?;
    tx.commit().await?;
    Ok(())
}

/// Repair pre-existing terminal runs and reservations whose owner disappeared.
async fn reconcile_terminal_runs(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<()> {
    let runs: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT DISTINCT r.id,m.session_id,json_extract(r.snapshot,'$.state'),json_extract(r.snapshot,'$.error') FROM acp_inbox_messages m JOIN acp_message_deliveries d ON d.message_id=m.id JOIN local_runs r ON r.id=d.run_id WHERE m.state IN ('delivering','accepted') AND d.delivery_mode='queue' AND d.state IN ('sending','acked') AND json_extract(r.snapshot,'$.state') IN ('completed','failed','cancelled')"
    ).fetch_all(&mut **tx).await?;
    for (run, session, state, error) in runs {
        settle_run_delivery(tx, &run, &session, &state, error.as_deref()).await?;
    }
    Ok(())
}

pub(crate) async fn reconcile_stale_deliveries(pool: &SqlitePool) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    reconcile_terminal_runs(&mut tx).await?;
    // A claim has one minute to acquire a Run. Expired claims require explicit
    // resolution, and the Run creation transaction rejects revoked claims.
    let expired: Vec<(String, String)> = sqlx::query_as(
        "SELECT m.id,m.session_id FROM acp_inbox_messages m WHERE m.state='delivering' AND julianday(m.updated_at)<julianday('now','-60 seconds') AND (NOT EXISTS(SELECT 1 FROM acp_message_deliveries d WHERE d.message_id=m.id AND d.state='sending') OR EXISTS(SELECT 1 FROM acp_message_deliveries d JOIN local_runs r ON r.id=d.run_id WHERE d.message_id=m.id AND d.delivery_mode='steer' AND d.state='sending' AND json_extract(r.snapshot,'$.state') IN ('completed','failed','cancelled')))"
    ).fetch_all(&mut *tx).await?;
    for (id, session) in &expired {
        sqlx::query("UPDATE acp_inbox_messages SET state='uncertain',error='delivery reservation expired',updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?")
            .bind(id).execute(&mut *tx).await?;
        sqlx::query("UPDATE acp_message_deliveries SET state='uncertain',error='delivery reservation expired' WHERE message_id=? AND state='sending'")
            .bind(id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason) VALUES(?,1,'delivery_reservation_expired') ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason=excluded.pause_reason")
            .bind(session).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(!expired.is_empty())
}

pub async fn list_messages(pool: &SqlitePool, session_id: &str) -> Result<Vec<InboxMessage>> {
    let rows = sqlx::query(
        "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE session_id=? ORDER BY seq ASC",
    )
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(row_to_message).collect())
}

pub async fn list_deliveries(pool: &SqlitePool, session_id: &str) -> Result<Vec<MessageDelivery>> {
    let rows = sqlx::query(
        "SELECT id,message_id,session_id,run_id,attempt_id,turn_id,delivery_mode,protocol_version,protocol_message_id,state,error,created_at,acked_at FROM acp_message_deliveries WHERE session_id=? ORDER BY created_at ASC",
    )
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    Ok(rows.iter().map(row_to_delivery).collect())
}

pub async fn get_message(
    pool: &SqlitePool,
    session_id: &str,
    msg_id: &str,
) -> Result<InboxMessage> {
    let row = sqlx::query(
        "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE session_id=? AND id=?",
    )
    .bind(session_id)
    .bind(msg_id)
    .fetch_optional(pool)
    .await?
    .context("inbox message not found")?;
    Ok(row_to_message(&row))
}

/// Insert a Queue, Notify, or initial Delivering Steer message into `acp_inbox_messages`.
/// Returns `(message, created_new)` where `created_new == false` indicates an idempotent replay.
#[allow(clippy::too_many_arguments)]
pub async fn insert_message(
    pool: &SqlitePool,
    session_id: &str,
    input: &EnqueueInput,
    config_snapshot: &ConfigOverrides,
    initial_state: &str,
    task_id: Option<&str>,
    attempt_id: Option<&str>,
) -> Result<(InboxMessage, bool)> {
    insert_message_with_delivery(
        pool,
        session_id,
        input,
        config_snapshot,
        initial_state,
        (task_id, attempt_id),
        None,
    )
    .await
}

pub(crate) async fn insert_message_with_delivery(
    pool: &SqlitePool,
    session_id: &str,
    input: &EnqueueInput,
    config_snapshot: &ConfigOverrides,
    initial_state: &str,
    task_scope: (Option<&str>, Option<&str>),
    steer: Option<(&str, &str, &str)>,
) -> Result<(InboxMessage, bool)> {
    let (task_id, attempt_id) = task_scope;
    let body = if input.spec_binding.is_some() { input.body.as_str() } else { input.body.trim() };
    let digest = input.digest()?;
    ensure!(
        !body.is_empty() && body.len() <= 48 * 1024,
        "message body must contain 1-48 KiB"
    );
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if input.sender_kind == SenderKind::User && input.sender_id.is_empty()
        && let Some(key) = &input.idempotency_key
    {
        let discarded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM acp_discarded_user_intents WHERE session_id=? AND idempotency_key=?)",
        ).bind(session_id).bind(key).fetch_one(&mut *tx).await?;
        ensure!(!discarded, "消息已放弃，请勿重复投递");
    }
    if let Some(key) = input.idempotency_key.as_deref().filter(|k| !k.is_empty())
        && let Some(existing) = sqlx::query(
            "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE session_id=? AND idempotency_key=?",
        )
        .bind(session_id)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?
    {
        let msg = row_to_message(&existing);
        let original: Option<String> = sqlx::query_scalar("SELECT digest FROM acp_inbox_intents WHERE message_id=?")
            .bind(&msg.id).fetch_optional(&mut *tx).await?;
        let same = match original {
            Some(saved) => saved == digest,
            None => msg.body == body
                && msg.delivery_mode == input.delivery_mode.as_str()
                && msg.sender_kind == input.sender_kind.as_str()
                && msg.sender_id == input.sender_id
                && msg.task_id.as_deref() == task_id.or(input.task_id.as_deref())
                && msg.attempt_id.as_deref() == attempt_id.or(input.attempt_id.as_deref())
                && msg.reply_to_message_id == input.reply_to_message_id
                && input.planning.is_none()
                && input.config_snapshot.as_ref().is_none_or(|cfg| json!(cfg) == msg.config_snapshot),
        };
        ensure!(same, "idempotency_key reused with different message identity, configuration or content");
        tx.commit().await?;
        return Ok((msg, false));
    }
    let next_seq: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM acp_inbox_messages WHERE session_id=?",
    )
    .bind(session_id)
    .fetch_one(&mut *tx)
    .await?;
    let id = Uuid::new_v4().to_string();
    let cfg_json = serde_json::to_string(config_snapshot)?;
    sqlx::query(
        "INSERT INTO acp_inbox_messages(id,session_id,seq,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(&id)
    .bind(session_id)
    .bind(next_seq)
    .bind(input.idempotency_key.as_deref().filter(|k| !k.is_empty()))
    .bind(input.sender_kind.as_str())
    .bind(&input.sender_id)
    .bind(input.delivery_mode.as_str())
    .bind(body)
    .bind(&cfg_json)
    .bind(task_id.or(input.task_id.as_deref()))
    .bind(attempt_id.or(input.attempt_id.as_deref()))
    .bind(input.reply_to_message_id.as_deref())
    .bind(initial_state)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO acp_inbox_intents(message_id,digest,spec_binding,agent_fingerprint) VALUES(?,?,?,?)")
        .bind(&id).bind(digest).bind(input.spec_binding.as_ref().map(Value::to_string))
        .bind(&input.agent_fingerprint).execute(&mut *tx).await?;
    if let Some((run_id, run_attempt, turn_id)) = steer {
        let result = sqlx::query("INSERT INTO acp_message_deliveries(id,message_id,session_id,run_id,attempt_id,turn_id,delivery_mode,protocol_version,state) SELECT ?,?,?,?,?,?,'steer',2,'sending' WHERE EXISTS(SELECT 1 FROM acp_session_state WHERE session_id=? AND active_turn_id=? AND foreground_state IN ('running','requires_action') AND replaying=0) AND EXISTS(SELECT 1 FROM acp_turns t JOIN acp_attempts a ON a.id=t.attempt_id WHERE t.id=? AND t.attempt_id=? AND t.state='running' AND a.run_id=?)")
            .bind(Uuid::new_v4().to_string()).bind(&id).bind(session_id).bind(run_id).bind(run_attempt).bind(turn_id).bind(session_id).bind(turn_id).bind(turn_id).bind(run_attempt).bind(run_id).execute(&mut *tx).await?;
        ensure!(
            result.rows_affected() == 1,
            "ACP turn ended before Steer reservation"
        );
    }
    let row = sqlx::query(
        "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE id=?",
    )
    .bind(&id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((row_to_message(&row), true))
}

/// Edit a queued message body before delivery; preserves its original `config_snapshot`
/// unless `new_config` is explicitly provided.
pub async fn edit_queued_message(
    pool: &SqlitePool,
    session_id: &str,
    msg_id: &str,
    revision: i64,
    new_body: &str,
    new_config: Option<&ConfigOverrides>,
) -> Result<InboxMessage> {
    let body = new_body.trim();
    ensure!(
        !body.is_empty() && body.len() <= 48 * 1024,
        "message body must contain 1-48 KiB"
    );
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let current = sqlx::query(
        "SELECT state, revision, delivery_mode, config_snapshot FROM acp_inbox_messages WHERE session_id=? AND id=?",
    )
    .bind(session_id)
    .bind(msg_id)
    .fetch_optional(&mut *tx)
    .await?
    .context("inbox message not found")?;
    let state: String = current.get("state");
    let mode: String = current.get("delivery_mode");
    if mode != "queue" || state != "queued" || revision != current.get::<i64, _>("revision") {
        return Err(queue_conflict());
    }
    let is_spec: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM acp_inbox_intents WHERE message_id=? AND spec_binding IS NOT NULL)")
        .bind(msg_id).fetch_one(&mut *tx).await?;
    if is_spec {
        ensure!(body.len() <= 32 * 1024, "Spec message exceeds 32 KiB");
        ensure!(new_config.is_none(), "withdraw and confirm a new Spec message to change configuration");
    }
    let cfg_json = match new_config {
        Some(cfg) => serde_json::to_string(cfg)?,
        None => current.get("config_snapshot"),
    };
    sqlx::query(
        "UPDATE acp_inbox_messages SET body=?, config_snapshot=?, revision=revision+1, updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE session_id=? AND id=? AND state='queued'",
    )
    .bind(body)
    .bind(&cfg_json)
    .bind(session_id)
    .bind(msg_id)
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query(
        "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE id=?",
    )
    .bind(msg_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(row_to_message(&row))
}

fn queue_conflict() -> anyhow::Error {
    crate::CommandError {
        code: "CONFLICT".into(),
        message: "队列消息已变化，请重新读取正文和版本后再操作".into(),
    }
    .into()
}

pub async fn withdraw_queued_message(
    pool: &SqlitePool,
    session_id: &str,
    msg_id: &str,
    revision: i64,
) -> Result<InboxMessage> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let updated = sqlx::query(
        "UPDATE acp_inbox_messages SET state='withdrawn', revision=revision+1, updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE session_id=? AND id=? AND state='queued' AND revision=?",
    )
    .bind(session_id)
    .bind(msg_id)
    .bind(revision)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated != 1 {
        return Err(queue_conflict());
    }
    // A dispatch failure only blocks the rejected queue head.
    sqlx::query(
        "UPDATE acp_session_state SET auto_dispatch_paused=0,pause_reason=NULL
         WHERE session_id=? AND pause_reason=(SELECT error FROM acp_inbox_messages WHERE id=?)
         AND NOT EXISTS(SELECT 1 FROM acp_inbox_messages WHERE session_id=? AND state IN ('queued','delivering','uncertain'))",
    )
    .bind(session_id)
    .bind(msg_id)
    .bind(session_id)
    .execute(&mut *tx)
    .await?;
    let row = sqlx::query(
        "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE id=?",
    )
    .bind(msg_id)
    .fetch_one(&mut *tx)
    .await?;
    release_empty_queue(&mut tx, Some(session_id)).await?;
    tx.commit().await?;
    Ok(row_to_message(&row))
}

pub async fn mark_notify_read(
    pool: &SqlitePool,
    session_id: &str,
    msg_id: &str,
) -> Result<InboxMessage> {
    let updated = sqlx::query(
        "UPDATE acp_inbox_messages SET state='read', updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE session_id=? AND id=? AND delivery_mode='notify'",
    )
    .bind(session_id)
    .bind(msg_id)
    .execute(pool)
    .await?
    .rows_affected();
    ensure!(updated == 1, "notify message not found");
    get_message(pool, session_id, msg_id).await
}

pub async fn resolve_uncertain_message(
    pool: &SqlitePool,
    session_id: &str,
    msg_id: &str,
    action: &str,
) -> Result<InboxMessage> {
    let next_state = match action {
        "confirmed" => "delivered",
        "discard" => "withdrawn",
        other => bail!("invalid resolve action '{other}'; expected 'confirmed' or 'discard'"),
    };
    let delivery_state = if action == "confirmed" {
        "acked"
    } else {
        "discarded"
    };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let updated = sqlx::query(
        "UPDATE acp_inbox_messages SET state=?, error=NULL, updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'), delivered_at=CASE WHEN ?='delivered' THEN strftime('%Y-%m-%dT%H:%M:%fZ','now') ELSE delivered_at END WHERE session_id=? AND id=? AND state='uncertain'",
    )
    .bind(next_state)
    .bind(next_state)
    .bind(session_id)
    .bind(msg_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    ensure!(updated == 1, "uncertain message not found");
    sqlx::query(
        "UPDATE acp_message_deliveries SET state=?, error=NULL, acked_at=CASE WHEN ?='acked' THEN strftime('%Y-%m-%dT%H:%M:%fZ','now') ELSE acked_at END WHERE message_id=? AND state='uncertain'",
    )
    .bind(delivery_state)
    .bind(delivery_state)
    .bind(msg_id)
    .execute(&mut *tx)
    .await?;
    release_empty_queue(&mut tx, Some(session_id)).await?;
    tx.commit().await?;
    get_message(pool, session_id, msg_id).await
}

/// Only release queue guards. Workflow holds (e.g. a failed handoff) are independent.
/// Run in the same write transaction as the state change so a concurrent enqueue
/// cannot be mistaken for a message that was waiting before the stop.
async fn release_empty_queue(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "UPDATE acp_session_state SET auto_dispatch_paused=0,pause_reason=NULL,
             updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now')
         WHERE (?1 IS NULL OR session_id=?1) AND auto_dispatch_paused=1
           AND pause_reason IN ('execution_failed','stopped_by_user','task_stopped_or_failed',
               'execution_interrupted_after_restart','delivery_uncertain','delivery_uncertain_after_restart',
               'delivery_reservation_expired','task_receipt_settled','缺少任务尝试绑定，请撤回并重新确认')
           AND NOT EXISTS (SELECT 1 FROM acp_inbox_messages m
               WHERE m.session_id=acp_session_state.session_id
               AND m.state IN ('queued','delivering','uncertain'))",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn pause_session(pool: &SqlitePool, session_id: &str, reason: &str) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason,updated_at) VALUES(?,1,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason=excluded.pause_reason,updated_at=excluded.updated_at",
    )
    .bind(session_id)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    release_empty_queue(&mut tx, Some(session_id)).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn resume_session(pool: &SqlitePool, session_id: &str) -> Result<()> {
    resume_session_checked(pool, session_id, false).await
}

pub(crate) async fn resume_session_checked(pool: &SqlitePool, session_id: &str, disconnected: bool) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let uncertain: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM acp_inbox_messages WHERE session_id=? AND state='uncertain'",
    )
    .bind(session_id)
    .fetch_one(&mut *tx)
    .await?;
    ensure!(
        uncertain == 0,
        "cannot resume auto-dispatch while {uncertain} uncertain delivery message(s) remain unconfirmed"
    );
    if disconnected {
        sqlx::query("UPDATE acp_session_state SET foreground_state='idle',replaying=0,active_turn_id=NULL WHERE session_id=? AND foreground_state='unknown'")
            .bind(session_id).execute(&mut *tx).await?;
    }
    sqlx::query(
        "INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason,updated_at) VALUES(?,0,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=0,pause_reason=NULL,updated_at=excluded.updated_at",
    )
    .bind(session_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn record_delivery(
    pool: &SqlitePool,
    message_id: &str,
    session_id: &str,
    run_id: Option<&str>,
    attempt_id: Option<&str>,
    turn_id: Option<&str>,
    delivery_mode: DeliveryMode,
    protocol_version: u16,
    state: &str,
    protocol_message_id: Option<&str>,
) -> Result<String> {
    let id = Uuid::new_v4().to_string();
    let eff_attempt = attempt_id.unwrap_or(&id);
    sqlx::query(
        "INSERT INTO acp_message_deliveries(id,message_id,session_id,run_id,attempt_id,turn_id,delivery_mode,protocol_version,protocol_message_id,state,acked_at) VALUES(?,?,?,?,?,?,?,?,?,?,CASE WHEN ?='acked' THEN strftime('%Y-%m-%dT%H:%M:%fZ','now') ELSE NULL END) ON CONFLICT(message_id, attempt_id) DO UPDATE SET run_id=COALESCE(excluded.run_id,acp_message_deliveries.run_id), turn_id=COALESCE(excluded.turn_id,acp_message_deliveries.turn_id), protocol_version=excluded.protocol_version, protocol_message_id=COALESCE(excluded.protocol_message_id,acp_message_deliveries.protocol_message_id), state=excluded.state, acked_at=COALESCE(excluded.acked_at,acp_message_deliveries.acked_at)",
    )
    .bind(&id)
    .bind(message_id)
    .bind(session_id)
    .bind(run_id)
    .bind(eff_attempt)
    .bind(turn_id)
    .bind(delivery_mode.as_str())
    .bind(i64::from(protocol_version))
    .bind(protocol_message_id)
    .bind(state)
    .bind(state)
    .execute(pool)
    .await?;
    Ok(id)
}

async fn release_after_delivery(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    message_id: &str,
) -> Result<()> {
    let session_id: Option<String> = sqlx::query_scalar(
        "SELECT m.session_id FROM acp_inbox_messages m JOIN acp_session_state s
         ON s.session_id=m.session_id WHERE m.id=? AND s.auto_dispatch_paused=1",
    )
    .bind(message_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some(id) = session_id {
        release_empty_queue(tx, Some(&id)).await?;
    }
    Ok(())
}

pub async fn mark_message_accepted(
    pool: &SqlitePool,
    message_id: &str,
    protocol_message_id: &str,
    turn_id: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE acp_inbox_messages SET state='accepted', protocol_message_id=?, turn_id=COALESCE(?,turn_id), delivered_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'), updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND state IN ('delivering','uncertain')",
    )
    .bind(protocol_message_id)
    .bind(turn_id)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE acp_message_deliveries SET state='acked', protocol_message_id=?, turn_id=COALESCE(?,turn_id), acked_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE message_id=? AND state IN ('sending','uncertain') AND EXISTS(SELECT 1 FROM acp_inbox_messages WHERE id=acp_message_deliveries.message_id AND state='accepted')",
    )
    .bind(protocol_message_id)
    .bind(turn_id)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    release_after_delivery(&mut tx, message_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Persist queue settlement in the same transaction as the terminal Run snapshot.
pub(crate) async fn settle_run_delivery(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    run_id: &str,
    session_id: &str,
    state: &str,
    error: Option<&str>,
) -> Result<()> {
    let completed = state == "completed";
    sqlx::query("UPDATE acp_inbox_messages SET state=CASE WHEN ? OR state='accepted' THEN 'delivered' ELSE 'uncertain' END,error=CASE WHEN ? OR state='accepted' THEN NULL ELSE ? END,updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now'),delivered_at=CASE WHEN ? OR state='accepted' THEN COALESCE(delivered_at,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ELSE delivered_at END WHERE state IN ('delivering','accepted') AND id IN (SELECT message_id FROM acp_message_deliveries WHERE run_id=? AND delivery_mode='queue' AND state IN ('sending','acked'))")
        .bind(completed).bind(completed).bind(error).bind(completed).bind(run_id).execute(&mut **tx).await?;
    sqlx::query("UPDATE acp_message_deliveries SET state=CASE WHEN ? THEN 'acked' ELSE 'uncertain' END,error=CASE WHEN ? THEN NULL ELSE ? END,acked_at=CASE WHEN ? THEN strftime('%Y-%m-%dT%H:%M:%fZ','now') ELSE acked_at END WHERE run_id=? AND delivery_mode='queue' AND state='sending'")
        .bind(completed).bind(completed).bind(error).bind(completed).bind(run_id).execute(&mut **tx).await?;
    if !completed {
        sqlx::query("INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason) VALUES(?,1,?) ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason=excluded.pause_reason")
            .bind(session_id).bind(if state == "cancelled" { "stopped_by_user" } else { "execution_failed" }).execute(&mut **tx).await?;
    }
    release_empty_queue(tx, Some(session_id)).await?;
    Ok(())
}

pub async fn mark_message_delivered(
    pool: &SqlitePool,
    message_id: &str,
    protocol_message_id: Option<&str>,
    turn_id: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE acp_inbox_messages SET state='delivered', protocol_message_id=COALESCE(?,protocol_message_id), turn_id=COALESCE(?,turn_id), delivered_at=COALESCE(delivered_at,strftime('%Y-%m-%dT%H:%M:%fZ','now')), updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=?",
    )
    .bind(protocol_message_id)
    .bind(turn_id)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE acp_message_deliveries SET state='acked', protocol_message_id=COALESCE(?,protocol_message_id), turn_id=COALESCE(?,turn_id), acked_at=COALESCE(acked_at,strftime('%Y-%m-%dT%H:%M:%fZ','now')) WHERE message_id=? AND state IN ('sending','acked')",
    )
    .bind(protocol_message_id)
    .bind(turn_id)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    release_after_delivery(&mut tx, message_id).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn mark_message_failed(
    pool: &SqlitePool,
    message_id: &str,
    error: &str,
    uncertain: bool,
) -> Result<()> {
    let state = if uncertain { "uncertain" } else { "failed" };
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE acp_inbox_messages SET state=?, error=?, updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND state IN ('delivering','uncertain')",
    )
    .bind(state)
    .bind(error)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE acp_message_deliveries SET state=?, error=? WHERE message_id=? AND state='sending'",
    )
    .bind(state)
    .bind(error)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    if uncertain {
        sqlx::query("INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason) SELECT session_id,1,'delivery_uncertain' FROM acp_inbox_messages WHERE id=? AND state='uncertain' ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason=excluded.pause_reason")
            .bind(message_id).execute(&mut *tx).await?;
    }
    release_after_delivery(&mut tx, message_id).await?;
    tx.commit().await?;
    Ok(())
}

pub async fn requeue_message(pool: &SqlitePool, message_id: &str) -> Result<()> {
    requeue_message_with_pause(pool, message_id, None).await
}

pub(crate) async fn requeue_message_with_pause(
    pool: &SqlitePool,
    message_id: &str,
    reason: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    requeue_in_transaction(&mut tx, message_id).await?;
    if let Some(reason) = reason {
        sqlx::query("UPDATE acp_inbox_messages SET error=? WHERE id=? AND state='queued'")
            .bind(reason).bind(message_id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason) SELECT session_id,1,? FROM acp_inbox_messages WHERE id=? ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason=excluded.pause_reason")
            .bind(reason).bind(message_id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn requeue_in_transaction(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    message_id: &str,
) -> Result<()> {
    let result = sqlx::query(
        "UPDATE acp_inbox_messages SET state='queued', updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND state='delivering'",
    )
    .bind(message_id)
    .execute(&mut **tx)
    .await?;
    if result.rows_affected() != 0 {
        sqlx::query("UPDATE acp_message_deliveries SET state='cancelled' WHERE message_id=? AND state='sending'")
            .bind(message_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// Atomically check session readiness and claim the next FIFO `queue` message (non-TaskRun general sessions).
/// Never claims when `foreground_state != 'idle'`, `replaying == 1`, `auto_dispatch_paused == 1`,
/// or any `delivering`/`uncertain` message exists.
pub async fn claim_next_queued(
    pool: &SqlitePool,
    session_id: &str,
    attempt_filter: Option<&str>,
) -> Result<Option<InboxMessage>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if !dispatch_ready(&mut tx, session_id).await? {
        tx.commit().await?;
        return Ok(None);
    }
    let message = claim_ready_message(&mut tx, session_id, attempt_filter, false).await?;
    tx.commit().await?;
    Ok(message)
}

pub(crate) async fn claim_spec_queue(pool: &SqlitePool, session_id: &str) -> Result<Option<InboxMessage>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let message = if dispatch_ready(&mut tx, session_id).await? {
        claim_ready_message(&mut tx, session_id, None, true).await?
    } else { None };
    tx.commit().await?;
    Ok(message)
}

/// Resolve retries before checking transient conditions such as an active Steer turn.
pub(crate) async fn replay_intent(
    pool: &SqlitePool,
    session_id: &str,
    input: &EnqueueInput,
) -> Result<Option<InboxMessage>> {
    let Some(key) = input
        .idempotency_key
        .as_deref()
        .filter(|key| !key.is_empty())
    else {
        return Ok(None);
    };
    let row = sqlx::query(
        "SELECT m.*, i.digest FROM acp_inbox_messages m JOIN acp_inbox_intents i ON i.message_id=m.id
         WHERE m.session_id=? AND m.idempotency_key=?",
    )
    .bind(session_id)
    .bind(key)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    ensure!(
        row.get::<String, _>("digest") == input.digest()?,
        "idempotency_key reused with different message identity, configuration or content"
    );
    Ok(Some(row_to_message(&row)))
}

/// Serialize cancellation with insertion, including a POST still in transit.
/// Once accepted, return the authoritative record rather than claiming cancellation.
pub(crate) async fn discard_user_intent(
    pool: &SqlitePool,
    session: &str,
    key: &str,
) -> Result<Option<InboxMessage>> {
    Uuid::parse_str(key).context("expected a Console request UUID")?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = sqlx::query(
        "SELECT * FROM acp_inbox_messages WHERE session_id=? AND idempotency_key=?",
    )
    .bind(session)
    .bind(key)
    .fetch_optional(&mut *tx)
    .await?;
    let message = existing.as_ref().map(row_to_message);
    if let Some(ref msg) = message {
        ensure!(msg.sender_kind == "user" && msg.sender_id.is_empty(), "不同的发送者");
    } else {
        let found: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM local_sessions WHERE id=?)")
            .bind(session).fetch_one(&mut *tx).await?;
        ensure!(found, "session not found");
        sqlx::query("INSERT OR IGNORE INTO acp_discarded_user_intents VALUES(?,?)")
            .bind(session).bind(key).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(message)
}

pub(crate) async fn lookup_intent(
    pool: &SqlitePool,
    session: &str,
    key: &str,
) -> Result<Option<InboxMessage>> {
    let row =
        sqlx::query("SELECT * FROM acp_inbox_messages WHERE session_id=? AND idempotency_key=?")
            .bind(session)
            .bind(key)
            .fetch_optional(pool)
            .await?;
    Ok(row.as_ref().map(row_to_message))
}

async fn dispatch_ready(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
) -> Result<bool> {
    let ready: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS(SELECT 1 FROM acp_session_state WHERE session_id=? AND (foreground_state!='idle' OR replaying!=0 OR auto_dispatch_paused!=0)) AND NOT EXISTS(SELECT 1 FROM acp_inbox_messages WHERE session_id=? AND state IN ('delivering','uncertain'))"
    ).bind(session_id).bind(session_id).fetch_one(&mut **tx).await?;
    Ok(ready)
}

async fn claim_ready_message(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    attempt_filter: Option<&str>,
    spec: bool,
) -> Result<Option<InboxMessage>> {
    let next_row = if let Some(attempt_id) = attempt_filter {
        sqlx::query(
            "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE session_id=? AND delivery_mode='queue' AND state='queued' AND attempt_id=? AND task_id IS NOT NULL ORDER BY seq ASC LIMIT 1",
        )
        .bind(session_id)
        .bind(attempt_id)
        .fetch_optional(&mut **tx)
        .await?
    } else {
        sqlx::query(
            "SELECT id,session_id,seq,revision,idempotency_key,sender_kind,sender_id,delivery_mode,body,config_snapshot,task_id,attempt_id,reply_to_message_id,state,protocol_message_id,turn_id,error,created_at,updated_at,delivered_at FROM acp_inbox_messages WHERE session_id=? AND delivery_mode='queue' AND state='queued' AND task_id IS NULL ORDER BY seq ASC LIMIT 1",
        )
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await?
    };
    let Some(row) = next_row else {
        return Ok(None);
    };
    let mut msg = row_to_message(&row);
    if attempt_filter.is_none() {
        let scoped: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM acp_inbox_intents WHERE message_id=? AND spec_binding IS NOT NULL) OR EXISTS(SELECT 1 FROM local_sessions WHERE id=? AND json_extract(chat_context,'$.spec_id') IS NOT NULL)")
            .bind(&msg.id).bind(session_id).fetch_one(&mut **tx).await?;
        if scoped != spec { return Ok(None); }
    }
    sqlx::query(
        "UPDATE acp_inbox_messages SET state='delivering', updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND state='queued'",
    )
    .bind(&msg.id)
    .execute(&mut **tx)
    .await?;
    msg.state = "delivering".into();
    Ok(Some(msg))
}

/// Serialized SQLite TaskRun settlement implementing the exact Roadmap settlement matrix:
/// 1. Valid receipt exists -> stop claiming, preserve remaining queued messages (never cross attempts).
/// 2. No receipt + user Stop or execution failed/cancelled -> pause session, preserve remaining messages.
/// 3. Pending/uncertain delivery exists -> wait, do NOT prematurely judge missing receipt.
/// 4. Normal idle + no receipt + deliverable Queue for this attempt -> claim & dispatch next FIFO message.
/// 5. Normal idle + no receipt + Queue empty (Notify never blocks) -> settle as missing receipt.
pub async fn evaluate_task_settlement(
    pool: &SqlitePool,
    session_id: &str,
    attempt_id: &str,
    has_valid_receipt: bool,
    stopped_or_failed: bool,
) -> Result<TaskSettlementAction> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let queued_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM acp_inbox_messages WHERE session_id=? AND delivery_mode='queue' AND state='queued' AND (attempt_id=? OR attempt_id IS NULL)",
    )
    .bind(session_id)
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await?;

    if has_valid_receipt {
        if queued_count > 0 {
            sqlx::query(
                "INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason,updated_at) VALUES(?,1,'task_receipt_settled',strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason='task_receipt_settled',updated_at=excluded.updated_at",
            )
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        return Ok(TaskSettlementAction::SettleWithReceipt {
            preserved_queued: queued_count as usize,
        });
    }

    if stopped_or_failed {
        sqlx::query(
            "INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason,updated_at) VALUES(?,1,'task_stopped_or_failed',strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason='task_stopped_or_failed',updated_at=excluded.updated_at",
        )
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
        release_empty_queue(&mut tx, Some(session_id)).await?;
        tx.commit().await?;
        return Ok(TaskSettlementAction::PauseStoppedOrFailed {
            preserved_queued: queued_count as usize,
        });
    }

    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM acp_inbox_messages WHERE session_id=? AND state IN ('delivering','uncertain') AND (attempt_id=? OR attempt_id IS NULL)",
    )
    .bind(session_id)
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending > 0 {
        tx.commit().await?;
        return Ok(TaskSettlementAction::WaitPendingOrUncertain {
            pending_count: pending as usize,
        });
    }

    let paused = sqlx::query_scalar::<_, i64>(
        "SELECT auto_dispatch_paused FROM acp_session_state WHERE session_id=?",
    )
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await?
    .unwrap_or(0)
        != 0;
    if paused {
        tx.commit().await?;
        return Ok(TaskSettlementAction::PauseStoppedOrFailed {
            preserved_queued: queued_count as usize,
        });
    }

    if !dispatch_ready(&mut tx, session_id).await? {
        tx.commit().await?;
        return Ok(TaskSettlementAction::WaitPendingOrUncertain {
            pending_count: pending as usize,
        });
    }
    let unbound: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM acp_inbox_messages WHERE session_id=? AND state='queued'
         AND delivery_mode='queue' AND (attempt_id IS NULL OR (attempt_id=? AND task_id IS NULL)))",
    )
    .bind(session_id)
    .bind(attempt_id)
    .fetch_one(&mut *tx)
    .await?;
    if unbound {
        sqlx::query("INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason)
            VALUES(?,1,'缺少任务尝试绑定，请撤回并重新确认')
            ON CONFLICT(session_id) DO UPDATE SET auto_dispatch_paused=1,pause_reason=excluded.pause_reason")
            .bind(session_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Ok(TaskSettlementAction::PauseStoppedOrFailed {
            preserved_queued: queued_count as usize,
        });
    }
    if let Some(msg) = claim_ready_message(&mut tx, session_id, Some(attempt_id), false).await? {
        tx.commit().await?;
        return Ok(TaskSettlementAction::DispatchNext(Box::new(msg)));
    }

    tx.commit().await?;
    Ok(TaskSettlementAction::SettleMissingReceipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::LocalStore;

    #[tokio::test]
    async fn empty_queue_pauses_clear_on_stop_failure_resolution_and_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = LocalStore::open(dir.path().join("queue.sqlite")).await?;
        let pool = &store.pool;
        let paused = |id: &'static str| async move {
            sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM acp_session_state WHERE session_id=? AND auto_dispatch_paused=1)",
            )
            .bind(id)
            .fetch_one(pool)
            .await
        };
        sqlx::raw_sql(
            "INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,delivery_mode,body,state)
             VALUES ('q','group',1,'user','queue','pending','queued'),
                    ('n','pi',1,'user','notify','notice','unread'),
                    ('u','unknown',1,'user','steer','check','uncertain'),
                    ('d','sending',1,'user','steer','sending','delivering')",
        )
        .execute(pool)
        .await?;
        for state in ["failed", "cancelled"] {
            let mut tx = pool.begin().await?;
            for sid in ["pi", "group", "unknown", "sending"] {
                settle_run_delivery(&mut tx, "run", sid, state, None).await?;
            }
            tx.commit().await?;
            assert!(!paused("pi").await?);
            for sid in ["group", "unknown", "sending"] {
                assert!(paused(sid).await?);
            }
        }
        pause_session(pool, "pi", "stopped_by_user").await?;
        assert!(!paused("pi").await?);
        mark_message_accepted(pool, "d", "ack", None).await?;
        assert!(!paused("sending").await?);
        evaluate_task_settlement(pool, "task", "attempt", false, true).await?;
        assert!(!paused("task").await?);

        sqlx::raw_sql(
            "UPDATE acp_session_state SET auto_dispatch_paused=1,pause_reason='execution_failed' WHERE session_id='pi';
             UPDATE acp_session_state SET auto_dispatch_paused=1,pause_reason='task_stopped_or_failed' WHERE session_id='task';
             INSERT INTO acp_session_state(session_id,auto_dispatch_paused,pause_reason)
             VALUES ('old',1,'stopped_by_user'),('restart',1,'execution_interrupted_after_restart'),
                    ('workflow',1,'handoff failed')",
        )
        .execute(pool)
        .await?;
        for _ in 0..2 {
            recover_on_startup(pool).await?;
            for sid in ["pi", "task", "old", "restart"] {
                assert!(!paused(sid).await?);
            }
            for sid in ["unknown", "group", "workflow"] {
                assert!(paused(sid).await?);
            }
        }
        assert!(resume_session(pool, "unknown").await.is_err());
        resolve_uncertain_message(pool, "unknown", "u", "confirmed").await?;
        assert!(!paused("unknown").await?);
        assert!(paused("group").await?);
        withdraw_queued_message(pool, "group", "q", 1).await?;
        assert!(!paused("group").await?);
        assert_eq!(get_message(pool, "pi", "n").await?.state, "unread");
        Ok(())
    }

    #[tokio::test]
    async fn migration_keeps_old_terminal_messages_and_pauses_unbound_spec_queue() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("previous.sqlite");
        let store = crate::store::LocalStore::open(db.clone()).await?;
        sqlx::raw_sql(r#"DROP TABLE acp_inbox_intents; DROP TABLE local_instance;
            ALTER TABLE acp_inbox_messages DROP COLUMN revision;
            INSERT INTO local_sessions(id,agent_id,config_hash,chat_context) VALUES('s','a','x','{"spec_id":"spec"}');
            INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,delivery_mode,body,state)
            VALUES('one','s',1,'user','queue','pending','queued'),('two','s',2,'user','queue','withdrawn','withdrawn'),
            ('three','s',3,'user','queue','unknown','delivering');"#)
            .execute(&store.pool).await?;
        store.pool.close().await;
        for _ in 0..2 {
            let store = crate::store::LocalStore::open(db.clone()).await?;
            recover_on_startup(&store.pool).await?;
            let messages = list_messages(&store.pool, "s").await?;
            assert_eq!(messages.len(), 3);
            assert!(messages.iter().all(|message| message.revision == 1));
            assert_eq!(messages[0].state, "queued");
            assert_eq!(messages[1].state, "withdrawn");
            assert_eq!(messages[2].state, "uncertain");
            assert!(claim_next_queued(&store.pool, "s", None).await?.is_none());
            assert!(list_deliveries(&store.pool, "s").await?.is_empty());
            assert!(
                claim_next_queued(&store.pool, "s", Some("new-attempt"))
                    .await?
                    .is_none()
            );
            store.pool.close().await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn queue_mutations_serialize_with_claim_and_keep_revision_after_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("race.sqlite");
        let store = LocalStore::open(db.clone()).await?;
        let pool = &store.pool;
        sqlx::raw_sql(
            "INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,delivery_mode,body,state)
             VALUES('a','first',1,'user','queue','old','queued'),
                   ('b','second',1,'user','queue','old','queued'),
                   ('c','third',1,'user','queue','old','queued')",
        )
        .execute(pool)
        .await?;
        let (edit, claim) = tokio::join!(
            edit_queued_message(pool, "first", "a", 1, "new", None),
            claim_next_queued(pool, "first", None),
        );
        let claimed = claim?.unwrap();
        if edit.is_ok() {
            assert_eq!((claimed.body.as_str(), claimed.revision), ("new", 2));
        } else {
            assert_eq!((claimed.body.as_str(), claimed.revision), ("old", 1));
        }
        assert!(
            withdraw_queued_message(pool, "first", "a", claimed.revision)
                .await
                .is_err()
        );
        assert!(
            edit_queued_message(pool, "first", "a", claimed.revision, "late", None)
                .await
                .is_err()
        );
        let (withdraw, claim) = tokio::join!(
            withdraw_queued_message(pool, "second", "b", 1),
            claim_next_queued(pool, "second", None),
        );
        assert_eq!(withdraw.is_ok(), claim?.is_none());
        let (edit, withdraw) = tokio::join!(
            edit_queued_message(pool, "third", "c", 1, "new", None),
            withdraw_queued_message(pool, "third", "c", 1),
        );
        assert_ne!(edit.is_ok(), withdraw.is_ok());
        pool.close().await;
        let reopened = LocalStore::open(db).await?;
        let saved = list_messages(&reopened.pool, "third").await?.remove(0);
        assert_eq!(saved.revision, 2);
        assert_eq!(
            saved.state,
            if edit.is_ok() { "queued" } else { "withdrawn" }
        );
        Ok(())
    }

    #[tokio::test]
    async fn recovery_distinguishes_capacity_waiters_from_started_deliveries() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = LocalStore::open(dir.path().join("waiters.sqlite")).await?;
        let pool = &store.pool;
        for state in ["queued", "dispatched"] {
            sqlx::query(
                "INSERT INTO local_runs(id,request_id,agent_id,session_id,prompt,snapshot)
                         VALUES(?,?,'agent',?,'test',json_object('state',?))",
            )
            .bind(state)
            .bind(state)
            .bind(state)
            .bind(state)
            .execute(pool)
            .await?;
            sqlx::query(
                "INSERT INTO acp_attempts(id,run_id,session_id,requested_config,state)
                         VALUES(?,?,?,'{}',?)",
            )
            .bind(state)
            .bind(state)
            .bind(state)
            .bind(state)
            .execute(pool)
            .await?;
            sqlx::query(
                "INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,delivery_mode,body,state)
                         VALUES(?,?,1,'user','queue','test','delivering')",
            )
            .bind(state)
            .bind(state)
            .execute(pool)
            .await?;
            record_delivery(
                pool,
                state,
                state,
                Some(state),
                Some(state),
                None,
                DeliveryMode::Queue,
                1,
                "sending",
                None,
            )
            .await?;
        }
        recover_on_startup(pool).await?;
        recover_on_startup(pool).await?;
        assert_eq!(get_message(pool, "queued", "queued").await?.state, "queued");
        assert_eq!(list_deliveries(pool, "queued").await?[0].state, "cancelled");
        assert_eq!(
            get_message(pool, "dispatched", "dispatched").await?.state,
            "uncertain"
        );
        assert!(resume_session(pool, "dispatched").await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn shared_dispatch_gate_recovery_and_transactional_settlement() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::open(dir.path().join("recovery.sqlite"))
            .await
            .unwrap();
        let pool = &store.pool;
        let input = EnqueueInput {
            delivery_mode: DeliveryMode::Queue,
            body: "queued".into(),
            idempotency_key: None,
            config_snapshot: None,
            sender_kind: SenderKind::User,
            sender_id: "user".into(),
            task_id: Some("task".into()),
            attempt_id: Some("attempt".into()),
            reply_to_message_id: None,
            planning: None,
            spec_binding: None,
            agent_fingerprint: None,
        };
        let (msg, _) = insert_message(
            pool,
            "session",
            &input,
            &ConfigOverrides::default(),
            "queued",
            Some("task"),
            Some("attempt"),
        )
        .await
        .unwrap();
        for (foreground, replaying) in [
            ("running", 0),
            ("unknown", 0),
            ("requires_action", 0),
            ("idle", 1),
        ] {
            sqlx::query("INSERT INTO acp_session_state(session_id,foreground_state,replaying) VALUES('session',?,?) ON CONFLICT(session_id) DO UPDATE SET foreground_state=excluded.foreground_state,replaying=excluded.replaying")
                .bind(foreground).bind(replaying).execute(pool).await.unwrap();
            assert!(
                claim_next_queued(pool, "session", Some("attempt"))
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(matches!(
                evaluate_task_settlement(pool, "session", "attempt", false, false)
                    .await
                    .unwrap(),
                TaskSettlementAction::WaitPendingOrUncertain { .. }
            ));
        }
        recover_on_startup(pool).await.unwrap();
        assert!(
            claim_next_queued(pool, "session", Some("attempt"))
                .await
                .unwrap()
                .is_none()
        );
        resume_session(pool, "session").await.unwrap();
        assert!(matches!(
            evaluate_task_settlement(pool, "session", "attempt", false, false)
                .await
                .unwrap(),
            TaskSettlementAction::DispatchNext(_)
        ));
        record_delivery(
            pool,
            &msg.id,
            "session",
            Some("run"),
            Some("run-attempt"),
            None,
            DeliveryMode::Queue,
            1,
            "sending",
            None,
        )
        .await
        .unwrap();

        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        settle_run_delivery(&mut tx, "run", "session", "completed", None)
            .await
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(
            get_message(pool, "session", &msg.id).await.unwrap().state,
            "delivering"
        );

        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
        settle_run_delivery(&mut tx, "run", "session", "completed", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        recover_on_startup(pool).await.unwrap();
        assert_eq!(
            get_message(pool, "session", &msg.id).await.unwrap().state,
            "delivered"
        );
        assert_eq!(
            list_deliveries(pool, "session").await.unwrap()[0].state,
            "acked"
        );
        let (orphan, _) = insert_message(pool, "session", &input, &ConfigOverrides::default(), "queued", Some("task"), Some("attempt")).await.unwrap();
        assert!(claim_next_queued(pool, "session", Some("attempt")).await.unwrap().is_some());
        sqlx::query("UPDATE acp_inbox_messages SET updated_at='2000-01-01T00:00:00Z' WHERE id=?")
            .bind(&orphan.id).execute(pool).await.unwrap();
        assert!(reconcile_stale_deliveries(pool).await.unwrap());
        assert_eq!(get_message(pool, "session", &orphan.id).await.unwrap().state, "uncertain");
        assert!(resume_session(pool, "session").await.is_err());
    }

    #[tokio::test]
    async fn discard_serializes_with_late_submission_and_survives_restart() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("discard.sqlite");
        let store = LocalStore::open(path.clone()).await?;
        for session in ["a", "b"] {
            sqlx::query("INSERT INTO local_sessions(id,agent_id,config_hash) VALUES(?, 'test', 'hash')")
                .bind(session).execute(&store.pool).await?;
        }
        let key = Uuid::new_v4().to_string();
        let input: EnqueueInput = serde_json::from_value(json!({
            "delivery_mode":"queue", "body":"example", "idempotency_key":key
        }))?;
        for _ in 0..2 {
            assert!(discard_user_intent(&store.pool, "a", &key).await?.is_none());
        }
        store.pool.close().await;
        let pool = LocalStore::open(path).await?.pool;
        let config = ConfigOverrides::default();
        assert!(insert_message(&pool, "a", &input, &config, "queued", None, None).await.is_err());
        assert!(list_messages(&pool, "a").await?.is_empty());
        let accepted = insert_message(&pool, "b", &input, &config, "queued", None, None).await?.0;
        assert_eq!(discard_user_intent(&pool, "b", &key).await?.unwrap().id, accepted.id);
        for _ in 0..8 {
            let mut next = input.clone();
            let id = Uuid::new_v4().to_string();
            next.idempotency_key = Some(id.clone());
            let (cancel, send) = tokio::join!(
                discard_user_intent(&pool, "a", &id),
                insert_message(&pool, "a", &next, &config, "queued", None, None)
            );
            match cancel? {
                Some(m) => assert_eq!(m.id, send?.0.id),
                None => assert!(send.unwrap_err().to_string().contains("已放弃")),
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn concurrent_inbox_writers_serialize_sequence_and_idempotency() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::open(dir.path().join("concurrent.sqlite"))
            .await
            .unwrap();
        let mut writers = tokio::task::JoinSet::new();
        for i in 0..48 {
            let pool = store.pool.clone();
            writers.spawn(async move {
                let input = EnqueueInput {
                    delivery_mode: DeliveryMode::Notify,
                    body: format!("message {}", i % 12),
                    idempotency_key: Some(format!("key-{}", i % 12)),
                    config_snapshot: None,
                    sender_kind: SenderKind::User,
                    sender_id: "user".into(),
                    task_id: None,
                    attempt_id: None,
                    reply_to_message_id: None,
                    planning: None,
                    spec_binding: None,
                    agent_fingerprint: None,
                };
                insert_message(
                    &pool,
                    "concurrent",
                    &input,
                    &ConfigOverrides::default(),
                    "unread",
                    None,
                    None,
                )
                .await
            });
        }
        let mut created = 0;
        while let Some(result) = writers.join_next().await {
            created += usize::from(result.unwrap().unwrap().1);
        }
        assert_eq!(created, 12);
        let messages = list_messages(&store.pool, "concurrent").await.unwrap();
        assert_eq!(messages.len(), 12);
        assert_eq!(
            messages.iter().map(|message| message.seq).collect::<Vec<_>>(),
            (1..=12).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn inbox_queue_edit_withdraw_dedup_restart_recovery_and_task_settlement_matrix() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::open(dir.path().join("inbox.sqlite"))
            .await
            .unwrap();
        let pool = &store.pool;

        // 1. Enqueue with config snapshot, idempotency dedup, edit preserves snapshot, withdraw
        let snap1 = ConfigOverrides {
            model: Some("small".into()),
            thought_level: Some("low".into()),
            ..Default::default()
        };
        let input1 = EnqueueInput {
            delivery_mode: DeliveryMode::Queue,
            body: "first queued".into(),
            idempotency_key: Some("idem-1".into()),
            config_snapshot: Some(snap1.clone()),
            sender_kind: SenderKind::User,
            sender_id: "u1".into(),
            task_id: None,
            attempt_id: None,
            reply_to_message_id: None,
            planning: None,
            spec_binding: None,
            agent_fingerprint: None,
        };
        let (m1, created) = insert_message(pool, "s1", &input1, &snap1, "queued", None, None)
            .await
            .unwrap();
        assert!(created);
        assert_eq!(m1.seq, 1);
        assert_eq!(m1.config_snapshot["model"], "small");

        // Idempotent retry returns same message
        let (m1_dup, created_dup) =
            insert_message(pool, "s1", &input1, &snap1, "queued", None, None)
                .await
                .unwrap();
        assert!(!created_dup);
        assert_eq!(m1_dup.id, m1.id);

        // Editing body preserves original config_snapshot!
        let edited = edit_queued_message(pool, "s1", &m1.id, m1.revision, "first edited", None)
            .await
            .unwrap();
        assert_eq!(edited.body, "first edited");
        assert_eq!(edited.config_snapshot["model"], "small");
        assert_eq!(edited.config_snapshot["thought_level"], "low");

        // Second message withdrawn before send
        let (m2, _) = insert_message(
            pool,
            "s1",
            &EnqueueInput {
                delivery_mode: DeliveryMode::Queue,
                body: "to withdraw".into(),
                idempotency_key: None,
                config_snapshot: None,
                sender_kind: SenderKind::User,
                sender_id: "u1".into(),
                task_id: None,
                attempt_id: None,
                reply_to_message_id: None,
                planning: None,
                spec_binding: None,
                agent_fingerprint: None,
            },
            &ConfigOverrides::default(),
            "queued",
            None,
            None,
        )
        .await
        .unwrap();
        let w = withdraw_queued_message(pool, "s1", &m2.id, m2.revision)
            .await
            .unwrap();
        assert_eq!(w.state, "withdrawn");

        // 2. Claim -> simulate crash/restart -> becomes uncertain & pauses session!
        let claimed = claim_next_queued(pool, "s1", None).await.unwrap().unwrap();
        assert_eq!(claimed.id, m1.id);
        record_delivery(
            pool,
            &claimed.id,
            "s1",
            Some("run-1"),
            Some("att-1"),
            None,
            DeliveryMode::Queue,
            2,
            "sending",
            None,
        )
        .await
        .unwrap();
        recover_on_startup(pool).await.unwrap();
        let after_restart = get_message(pool, "s1", &claimed.id).await.unwrap();
        assert_eq!(after_restart.state, "uncertain");
        assert!(resume_session(pool, "s1").await.is_err());

        // Resolve uncertain -> now resume succeeds
        let resolved = resolve_uncertain_message(pool, "s1", &claimed.id, "confirmed")
            .await
            .unwrap();
        assert_eq!(resolved.state, "delivered");
        resume_session(pool, "s1").await.unwrap();

        // 3. TaskRun settlement matrix across all 5 cases
        // Notify alone never blocks missing-receipt settlement
        let _ = insert_message(
            pool,
            "task-s1",
            &EnqueueInput {
                delivery_mode: DeliveryMode::Notify,
                body: "fyi only".into(),
                idempotency_key: None,
                config_snapshot: None,
                sender_kind: SenderKind::Agent,
                sender_id: "helper".into(),
                task_id: Some("t1".into()),
                attempt_id: Some("a1".into()),
                reply_to_message_id: None,
                planning: None,
                spec_binding: None,
                agent_fingerprint: None,
            },
            &ConfigOverrides::default(),
            "unread",
            Some("t1"),
            Some("a1"),
        )
        .await
        .unwrap();
        assert!(matches!(
            evaluate_task_settlement(pool, "task-s1", "a1", false, false)
                .await
                .unwrap(),
            TaskSettlementAction::SettleMissingReceipt
        ));

        // Enqueue a Queue message for attempt a1
        let (tq1, _) = insert_message(
            pool,
            "task-s1",
            &EnqueueInput {
                delivery_mode: DeliveryMode::Queue,
                body: "please submit receipt".into(),
                idempotency_key: None,
                config_snapshot: None,
                sender_kind: SenderKind::User,
                sender_id: "u1".into(),
                task_id: Some("t1".into()),
                attempt_id: Some("a1".into()),
                reply_to_message_id: None,
                planning: None,
                spec_binding: None,
                agent_fingerprint: None,
            },
            &ConfigOverrides::default(),
            "queued",
            Some("t1"),
            Some("a1"),
        )
        .await
        .unwrap();

        // Case: receipt already arrived -> settle immediately & preserve queued message (never claim!)
        let receipt_decision = evaluate_task_settlement(pool, "task-s1", "a1", true, false)
            .await
            .unwrap();
        assert!(matches!(
            receipt_decision,
            TaskSettlementAction::SettleWithReceipt {
                preserved_queued: 1
            }
        ));
        assert_eq!(
            get_message(pool, "task-s1", &tq1.id).await.unwrap().state,
            "queued"
        );
        // Attempt a2 MUST NOT pick up a1's preserved message!
        assert!(
            claim_next_queued(pool, "task-s1", Some("a2"))
                .await
                .unwrap()
                .is_none()
        );

        // Case: normal idle, no receipt, unpaused -> claims next queued message!
        resume_session(pool, "task-s1").await.unwrap();
        let next = evaluate_task_settlement(pool, "task-s1", "a1", false, false)
            .await
            .unwrap();
        assert!(matches!(next, TaskSettlementAction::DispatchNext(_)));

        // Case: while that message is still `delivering` (pending), defer missing-receipt!
        let pending = evaluate_task_settlement(pool, "task-s1", "a1", false, false)
            .await
            .unwrap();
        assert!(matches!(
            pending,
            TaskSettlementAction::WaitPendingOrUncertain { pending_count: 1 }
        ));
    }
}
