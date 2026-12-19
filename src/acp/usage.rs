//! Account Quota, Session Context Occupancy/Cost, and Idempotent Turn Token Usage (Phase 8.6.1).
use super::protocol::NormalizedUsage;
use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};
use std::collections::BTreeMap;

/// Persist a full-snapshot replacement for an Agent's ACP quota status.
/// Distinguishes unsupported, unreported (empty pools), ok, exhausted, and query_failed.
pub async fn save_quota_snapshot(
    pool: &SqlitePool,
    agent_id: &str,
    auth_scope: &str,
    supported: bool,
    outcome: std::result::Result<Option<Value>, String>,
) -> Result<()> {
    if !supported {
        sqlx::query(
            "INSERT INTO acp_agent_quota(agent_id,auth_scope,status,pools_json,last_error,updated_at) VALUES(?,?,'unsupported',NULL,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(agent_id) DO UPDATE SET auth_scope=excluded.auth_scope,status='unsupported',pools_json=NULL,last_error=NULL,updated_at=excluded.updated_at",
        )
        .bind(agent_id)
        .bind(auth_scope)
        .execute(pool)
        .await?;
        return Ok(());
    }
    match outcome {
        Err(err) => {
            // Preserve previous snapshot (if same auth_scope) so stale info remains visible with error!
            sqlx::query(
                "INSERT INTO acp_agent_quota(agent_id,auth_scope,status,pools_json,last_error,updated_at) VALUES(?,?,'query_failed',NULL,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(agent_id) DO UPDATE SET status='query_failed',last_error=excluded.last_error,pools_json=CASE WHEN acp_agent_quota.auth_scope=excluded.auth_scope THEN acp_agent_quota.pools_json ELSE NULL END,auth_scope=excluded.auth_scope,updated_at=excluded.updated_at",
            )
            .bind(agent_id)
            .bind(auth_scope)
            .bind(&err)
            .execute(pool)
            .await?;
        }
        Ok(None) => {
            sqlx::query(
                "INSERT INTO acp_agent_quota(agent_id,auth_scope,status,pools_json,last_error,updated_at) VALUES(?,?,'unreported','[]',NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(agent_id) DO UPDATE SET auth_scope=excluded.auth_scope,status='unreported',pools_json='[]',last_error=NULL,updated_at=excluded.updated_at",
            )
            .bind(agent_id)
            .bind(auth_scope)
            .execute(pool)
            .await?;
        }
        Ok(Some(raw)) => {
            let pools = raw
                .get("pools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let status = if pools.is_empty() {
                "unreported"
            } else if pools.iter().all(pool_is_exhausted) {
                "exhausted"
            } else {
                "ok"
            };
            let pools_json = serde_json::to_string(&pools)?;
            sqlx::query(
                "INSERT INTO acp_agent_quota(agent_id,auth_scope,status,pools_json,last_error,updated_at) VALUES(?,?,?,?,NULL,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(agent_id) DO UPDATE SET auth_scope=excluded.auth_scope,status=excluded.status,pools_json=excluded.pools_json,last_error=NULL,updated_at=excluded.updated_at",
            )
            .bind(agent_id)
            .bind(auth_scope)
            .bind(status)
            .bind(&pools_json)
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}

fn pool_is_exhausted(pool: &Value) -> bool {
    if pool.get("state").and_then(Value::as_str) == Some("exhausted") {
        return true;
    }
    pool.get("meters")
        .and_then(Value::as_array)
        .is_some_and(|meters| {
            meters.iter().any(|m| {
                m.get("usedPercent")
                    .and_then(Value::as_f64)
                    .is_some_and(|p| p >= 100.0)
                    || (m
                        .get("limit")
                        .and_then(Value::as_f64)
                        .is_some_and(|l| l > 0.0)
                        && m.get("remaining")
                            .and_then(Value::as_f64)
                            .is_some_and(|r| r <= 0.0))
            })
        })
}

pub async fn get_agent_quota(
    pool: &SqlitePool,
    agent_id: &str,
    current_auth_scope: &str,
) -> Result<Value> {
    let row = sqlx::query(
        "SELECT auth_scope,status,pools_json,last_error,updated_at FROM acp_agent_quota WHERE agent_id=?",
    )
    .bind(agent_id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok(json!({
            "agent_id": agent_id,
            "auth_scope": current_auth_scope,
            "status": "unknown",
            "pools": [],
            "last_error": Value::Null,
            "updated_at": Value::Null,
            "stale": true,
        }));
    };
    let saved_scope: String = row.get("auth_scope");
    let stale = saved_scope != current_auth_scope;
    let status: String = row.get("status");
    let pools_raw: Option<String> = row.get("pools_json");
    let pools: Value = if stale {
        // Auth scope changed: do not expose another credential scope's quota!
        json!([])
    } else {
        pools_raw
            .as_deref()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or_else(|| json!([]))
    };
    Ok(json!({
        "agent_id": agent_id,
        "auth_scope": current_auth_scope,
        "status": if stale { "stale" } else { status.as_str() },
        "pools": pools,
        "last_error": if stale { None } else { row.get::<Option<String>, _>("last_error") },
        "updated_at": row.get::<String, _>("updated_at"),
        "stale": stale,
    }))
}

pub async fn quota_reset_hint(pool: &SqlitePool, agent_id: &str, auth_scope: &str) -> Option<String> {
    let raw: String = sqlx::query_scalar(
        "SELECT pools_json FROM acp_agent_quota WHERE agent_id=? AND auth_scope=? AND pools_json IS NOT NULL",
    )
    .bind(agent_id)
    .bind(auth_scope)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()?;
    let pools: Vec<Value> = serde_json::from_str(&raw).ok()?;
    let mut resets: Vec<String> = Vec::new();
    for p in &pools {
        if let Some(meters) = p.get("meters").and_then(Value::as_array) {
            for m in meters {
                if let Some(r) = m.get("resetsAt").and_then(Value::as_str) {
                    resets.push(r.to_owned());
                }
            }
        }
    }
    resets.sort();
    resets.into_iter().next()
}

/// Record `usage_update` context occupancy and optional session cumulative cost.
/// Context occupancy is NEVER added to cumulative turn tokens.
/// Per-turn cost delta is derived ONLY when same session, same currency, clear attribution,
/// and monotonically non-decreasing cumulative baseline (never extrapolated after reset).
pub async fn record_context_usage(
    pool: &SqlitePool,
    session_id: &str,
    used: Option<u64>,
    size: Option<u64>,
    cost: Option<(f64, &str)>,
    active_turn_id: Option<&str>,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let prev = sqlx::query(
        "SELECT cost_amount, cost_currency FROM acp_session_context WHERE session_id=?",
    )
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await?;

    let prev_amount: Option<f64> = prev.as_ref().and_then(|r| r.get("cost_amount"));
    let prev_currency: Option<String> = prev.as_ref().and_then(|r| r.get("cost_currency"));

    let (next_amount, next_currency, derived_delta) = match cost {
        Some((amount, currency)) if amount.is_finite() && amount >= 0.0 && !currency.is_empty() => {
            let delta = match (prev_amount, prev_currency.as_deref()) {
                (Some(prev_a), Some(prev_c)) if prev_c == currency && amount >= prev_a => {
                    Some((amount - prev_a, currency.to_owned()))
                }
                // Cumulative value reset (amount < prev_a) or currency changed: do NOT extrapolate!
                _ => None,
            };
            (Some(amount), Some(currency.to_owned()), delta)
        }
        _ => (prev_amount, prev_currency.clone(), None),
    };

    sqlx::query(
        "INSERT INTO acp_session_context(session_id,context_used,context_size,cost_amount,cost_currency,updated_at) VALUES(?,?,?,?,?,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(session_id) DO UPDATE SET context_used=COALESCE(excluded.context_used,acp_session_context.context_used),context_size=COALESCE(excluded.context_size,acp_session_context.context_size),cost_amount=COALESCE(excluded.cost_amount,acp_session_context.cost_amount),cost_currency=COALESCE(excluded.cost_currency,acp_session_context.cost_currency),updated_at=excluded.updated_at",
    )
    .bind(session_id)
    .bind(used.map(|v| v as i64))
    .bind(size.map(|v| v as i64))
    .bind(next_amount)
    .bind(next_currency.as_deref())
    .execute(&mut *tx)
    .await?;

    let attribution_lost = cost.is_some_and(|(amount, currency)| {
        amount.is_finite() && amount >= 0.0 && !currency.is_empty()
            && match (prev_amount, prev_currency.as_deref()) {
                (Some(previous), Some(previous_currency)) => amount < previous || currency != previous_currency,
                _ => amount != 0.0,
            }
    });
    if let Some(tid) = active_turn_id.filter(|_| attribution_lost) {
        sqlx::query("INSERT INTO acp_turn_usage(turn_id,session_id,cost_source) VALUES(?,?,'unattributed') ON CONFLICT(turn_id) DO UPDATE SET cost_delta=NULL,cost_currency=NULL,cost_source='unattributed'")
            .bind(tid)
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
    } else if let (Some(tid), Some((delta, currency))) = (active_turn_id, derived_delta) {
        sqlx::query(
            "INSERT INTO acp_turn_usage(turn_id,session_id,cost_delta,cost_currency,cost_source) VALUES(?,?,?,?,'session_delta') ON CONFLICT(turn_id) DO UPDATE SET cost_delta=COALESCE(acp_turn_usage.cost_delta,0.0)+excluded.cost_delta,cost_currency=CASE WHEN acp_turn_usage.cost_currency IS NULL OR acp_turn_usage.cost_currency=excluded.cost_currency THEN excluded.cost_currency ELSE acp_turn_usage.cost_currency END,cost_source=COALESCE(acp_turn_usage.cost_source,'session_delta') WHERE acp_turn_usage.cost_source IS NOT 'unattributed'",
        )
        .bind(tid)
        .bind(session_id)
        .bind(delta)
        .bind(&currency)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

/// Idempotently record per-turn token usage keyed by `turn_id`.
/// Prefers reported `total_tokens` without double-counting thought/cache tokens.
/// Duplicate deliveries/replays for the same `turn_id` never double-count!
#[allow(clippy::too_many_arguments)]
pub async fn record_turn_usage(
    pool: &SqlitePool,
    turn_id: &str,
    session_id: &str,
    run_id: Option<&str>,
    attempt_id: Option<&str>,
    task_id: Option<&str>,
    model: Option<&str>,
    protocol_version: Option<u16>,
    source: &str,
    usage: Option<&NormalizedUsage>,
) -> Result<()> {
    let input = usage.and_then(|u| u.input_tokens).map(|v| v as i64);
    let output = usage.and_then(|u| u.output_tokens).map(|v| v as i64);
    // Prefer reported total_tokens; never double-count thought or cache tokens onto total.
    let total = usage
        .and_then(|u| u.total_tokens)
        .map(|v| v as i64)
        .or_else(|| match (input, output) {
            (Some(i), Some(o)) => Some(i + o),
            _ => None,
        });
    let thought = usage.and_then(|u| u.thought_tokens).map(|v| v as i64);
    let cached_read = usage.and_then(|u| u.cached_read_tokens).map(|v| v as i64);
    let cached_write = usage.and_then(|u| u.cached_write_tokens).map(|v| v as i64);

    sqlx::query(
        "INSERT INTO acp_turn_usage(turn_id,session_id,run_id,attempt_id,task_id,model,protocol_version,source,input_tokens,output_tokens,total_tokens,thought_tokens,cached_read_tokens,cached_write_tokens) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(turn_id) DO UPDATE SET run_id=COALESCE(acp_turn_usage.run_id,excluded.run_id),attempt_id=COALESCE(acp_turn_usage.attempt_id,excluded.attempt_id),task_id=COALESCE(acp_turn_usage.task_id,excluded.task_id),model=COALESCE(acp_turn_usage.model,excluded.model),protocol_version=COALESCE(acp_turn_usage.protocol_version,excluded.protocol_version),source=CASE WHEN acp_turn_usage.total_tokens IS NULL THEN excluded.source ELSE acp_turn_usage.source END,input_tokens=COALESCE(acp_turn_usage.input_tokens,excluded.input_tokens),output_tokens=COALESCE(acp_turn_usage.output_tokens,excluded.output_tokens),total_tokens=COALESCE(acp_turn_usage.total_tokens,excluded.total_tokens),thought_tokens=COALESCE(acp_turn_usage.thought_tokens,excluded.thought_tokens),cached_read_tokens=COALESCE(acp_turn_usage.cached_read_tokens,excluded.cached_read_tokens),cached_write_tokens=COALESCE(acp_turn_usage.cached_write_tokens,excluded.cached_write_tokens)",
    )
    .bind(turn_id)
    .bind(session_id)
    .bind(run_id)
    .bind(attempt_id)
    .bind(task_id)
    .bind(model)
    .bind(protocol_version.map(i64::from))
    .bind(source)
    .bind(input)
    .bind(output)
    .bind(total)
    .bind(thought)
    .bind(cached_read)
    .bind(cached_write)
    .execute(pool)
    .await?;
    Ok(())
}

fn summarize_turns(
    rows: &[sqlx::sqlite::SqliteRow],
) -> (Value, bool, BTreeMap<String, f64>, Vec<Value>) {
    let mut input_sum: i64 = 0;
    let mut output_sum: i64 = 0;
    let mut total_sum: i64 = 0;
    let mut thought_sum: i64 = 0;
    let mut cache_read_sum: i64 = 0;
    let mut cache_write_sum: i64 = 0;
    let mut any_input = false;
    let mut any_output = false;
    let mut any_total = false;
    let mut any_thought = false;
    let mut any_cache_read = false;
    let mut any_cache_write = false;
    let mut incomplete = false;
    let mut cost_by_currency: BTreeMap<String, f64> = BTreeMap::new();
    let mut turns = Vec::with_capacity(rows.len());

    for row in rows {
        let input: Option<i64> = row.get("input_tokens");
        let output: Option<i64> = row.get("output_tokens");
        let total: Option<i64> = row.get("total_tokens");
        let thought: Option<i64> = row.get("thought_tokens");
        let cache_read: Option<i64> = row.get("cached_read_tokens");
        let cache_write: Option<i64> = row.get("cached_write_tokens");
        let cost_delta: Option<f64> = row.get("cost_delta");
        let cost_currency: Option<String> = row.get("cost_currency");

        if let Some(v) = input {
            input_sum += v;
            any_input = true;
        }
        if let Some(v) = output {
            output_sum += v;
            any_output = true;
        }
        if let Some(v) = total {
            total_sum += v;
            any_total = true;
        } else {
            incomplete = true;
        }
        if let Some(v) = thought {
            thought_sum += v;
            any_thought = true;
        }
        if let Some(v) = cache_read {
            cache_read_sum += v;
            any_cache_read = true;
        }
        if let Some(v) = cache_write {
            cache_write_sum += v;
            any_cache_write = true;
        }
        if let (Some(delta), Some(curr)) = (cost_delta, cost_currency.as_deref()) {
            *cost_by_currency.entry(curr.to_owned()).or_insert(0.0) += delta;
        }

        turns.push(json!({
            "turn_id": row.get::<String, _>("turn_id"),
            "session_id": row.get::<String, _>("session_id"),
            "run_id": row.get::<Option<String>, _>("run_id"),
            "attempt_id": row.get::<Option<String>, _>("attempt_id"),
            "task_id": row.get::<Option<String>, _>("task_id"),
            "model": row.get::<Option<String>, _>("model"),
            "protocol_version": row.get::<Option<i64>, _>("protocol_version"),
            "source": row.get::<String, _>("source"),
            "input_tokens": input,
            "output_tokens": output,
            "total_tokens": total,
            "thought_tokens": thought,
            "cached_read_tokens": cache_read,
            "cached_write_tokens": cache_write,
            "cost_delta": cost_delta,
            "cost_currency": cost_currency,
            "cost_source": row.get::<Option<String>, _>("cost_source"),
            "recorded_at": row.get::<String, _>("recorded_at"),
        }));
    }

    let totals = json!({
        "input_tokens": any_input.then_some(input_sum),
        "output_tokens": any_output.then_some(output_sum),
        "total_tokens": any_total.then_some(total_sum),
        "thought_tokens": any_thought.then_some(thought_sum),
        "cached_read_tokens": any_cache_read.then_some(cache_read_sum),
        "cached_write_tokens": any_cache_write.then_some(cache_write_sum),
    });
    (totals, incomplete, cost_by_currency, turns)
}

pub async fn session_usage(pool: &SqlitePool, session_id: &str) -> Result<Value> {
    let ctx = sqlx::query(
        "SELECT context_used,context_size,cost_amount,cost_currency,updated_at FROM acp_session_context WHERE session_id=?",
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await?;
    let context = ctx.as_ref().map(|r| {
        json!({
            "used": r.get::<Option<i64>, _>("context_used"),
            "size": r.get::<Option<i64>, _>("context_size"),
            "updated_at": r.get::<String, _>("updated_at"),
        })
    });
    let session_cost = ctx.as_ref().and_then(|r| {
        let amt: Option<f64> = r.get("cost_amount");
        let cur: Option<String> = r.get("cost_currency");
        amt.zip(cur).map(|(amount, currency)| {
            json!({
                "amount": amount,
                "currency": currency,
                "source": "usage_update_cumulative",
            })
        })
    });
    let rows = sqlx::query(
        "SELECT turn_id,session_id,run_id,attempt_id,task_id,model,protocol_version,source,input_tokens,output_tokens,total_tokens,thought_tokens,cached_read_tokens,cached_write_tokens,cost_delta,cost_currency,cost_source,recorded_at FROM acp_turn_usage WHERE session_id=? ORDER BY recorded_at ASC",
    )
    .bind(session_id)
    .fetch_all(pool)
    .await?;
    let (totals, incomplete, cost_by_currency, turns) = summarize_turns(&rows);
    let reported_turn_count = turns
        .iter()
        .filter(|t| !t["total_tokens"].is_null())
        .count();
    Ok(json!({
        "session_id": session_id,
        "context": context,
        "session_cost": session_cost,
        "totals": totals,
        "incomplete": incomplete,
        "turn_count": turns.len(),
        "reported_turn_count": reported_turn_count,
        "cost_by_currency": cost_by_currency,
        "turns": turns,
    }))
}

pub async fn task_usage(pool: &SqlitePool, task_id: &str) -> Result<Value> {
    let rows = sqlx::query(
        "SELECT turn_id,session_id,run_id,attempt_id,task_id,model,protocol_version,source,input_tokens,output_tokens,total_tokens,thought_tokens,cached_read_tokens,cached_write_tokens,cost_delta,cost_currency,cost_source,recorded_at FROM acp_turn_usage WHERE task_id=? ORDER BY recorded_at ASC",
    )
    .bind(task_id)
    .fetch_all(pool)
    .await?;
    let (totals, incomplete, cost_by_currency, turns) = summarize_turns(&rows);
    let reported_turn_count = turns
        .iter()
        .filter(|t| !t["total_tokens"].is_null())
        .count();
    Ok(json!({
        "task_id": task_id,
        "totals": totals,
        "incomplete": incomplete,
        "turn_count": turns.len(),
        "reported_turn_count": reported_turn_count,
        "cost_by_currency": cost_by_currency,
        "turns": turns,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::LocalStore;

    #[tokio::test]
    async fn cumulative_cost_requires_baseline_and_never_mixes_currencies_within_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::open(dir.path().join("cost.sqlite")).await.unwrap();
        let pool = &store.pool;
        record_context_usage(pool, "s", None, None, Some((10.0, "USD")), Some("t1")).await.unwrap();
        record_context_usage(pool, "s", None, None, Some((11.0, "USD")), Some("t1")).await.unwrap();
        let usage = session_usage(pool, "s").await.unwrap();
        assert_eq!(usage["session_cost"]["amount"], 11.0);
        assert_eq!(usage["turns"][0]["cost_delta"], Value::Null);
        record_context_usage(pool, "s", None, None, Some((12.0, "USD")), Some("t2")).await.unwrap();
        record_context_usage(pool, "s", None, None, Some((2.0, "EUR")), Some("t2")).await.unwrap();
        record_context_usage(pool, "s", None, None, Some((3.0, "EUR")), Some("t2")).await.unwrap();
        let usage = session_usage(pool, "s").await.unwrap();
        assert_eq!(usage["session_cost"]["currency"], "EUR");
        assert_eq!(usage["session_cost"]["amount"], 3.0);
        assert_eq!(usage["cost_by_currency"], json!({}));
        assert!(usage["turns"].as_array().unwrap().iter().all(|turn| turn["cost_delta"].is_null()));
        record_context_usage(pool, "s", None, None, Some((4.0, "EUR")), Some("t3")).await.unwrap();
        assert_eq!(session_usage(pool, "s").await.unwrap()["cost_by_currency"], json!({"EUR": 1.0}));
    }

    #[tokio::test]
    async fn quota_status_preserves_independent_pools_and_meter_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::open(dir.path().join("quota.sqlite"))
            .await
            .unwrap();
        let pool = &store.pool;
        let available = json!({"poolId": "main", "state": "available", "meters": [
            {"meterId": "5h", "usedPercent": 5, "resetsAt": "2026-12-20T00:00:00Z"},
            {"meterId": "7d", "usedPercent": 50, "resetsAt": "2026-12-26T00:00:00Z"}
        ]});
        let exhausted = json!({"poolId": "credits", "state": "exhausted", "meters": [
            {"meterId": "balance", "remaining": 0}
        ]});
        let unknown = json!({"poolId": "unknown", "state": "unknown"});
        let mut cycle_exhausted = available.clone();
        cycle_exhausted["meters"][1]["usedPercent"] = json!(100);
        for (pools, expected) in [
            (vec![available.clone(), exhausted.clone()], "ok"),
            (
                vec![cycle_exhausted.clone(), exhausted.clone()],
                "exhausted",
            ),
            (vec![exhausted.clone(), unknown.clone()], "ok"),
            (vec![unknown], "ok"),
            (vec![cycle_exhausted], "exhausted"),
            (vec![available.clone()], "ok"),
            (vec![], "unreported"),
        ] {
            save_quota_snapshot(
                pool,
                "agent",
                "scope",
                true,
                Ok(Some(json!({"pools": pools}))),
            )
            .await
            .unwrap();
            let actual = get_agent_quota(pool, "agent", "scope").await.unwrap();
            assert_eq!(actual["status"], expected, "pools: {pools:?}");
            assert_eq!(actual["pools"], json!(pools));
            let reset = quota_reset_hint(pool, "agent", "scope").await;
            if pools.iter().any(|p| p["poolId"] == "main") {
                assert_eq!(reset.as_deref(), Some("2026-12-20T00:00:00Z"));
            } else {
                assert_eq!(reset, None);
            }
        }
    }

    #[tokio::test]
    async fn quota_isolation_empty_vs_zero_turn_dedup_cost_reset_and_multi_currency() {
        let dir = tempfile::tempdir().unwrap();
        let store = LocalStore::open(dir.path().join("quota.sqlite"))
            .await
            .unwrap();
        let pool = &store.pool;

        // 1. Quota: empty snapshot -> unreported; real zero -> ok; auth_scope change -> stale & empty
        save_quota_snapshot(pool, "a1", "scope-1", true, Ok(Some(json!({"pools": []}))))
            .await
            .unwrap();
        let q_empty = get_agent_quota(pool, "a1", "scope-1").await.unwrap();
        assert_eq!(q_empty["status"], "unreported");

        save_quota_snapshot(
            pool,
            "a1",
            "scope-1",
            true,
            Ok(Some(json!({
                "pools": [{
                    "poolId": "main",
                    "label": "Plan",
                    "state": "available",
                    "meters": [{
                        "meterId": "5h",
                        "used": 0,
                        "limit": 100,
                        "remaining": 100,
                        "usedPercent": 0,
                        "window": "PT5H",
                        "resetsAt": "2026-12-20T00:00:00Z"
                    }]
                }]
            }))),
        )
        .await
        .unwrap();
        let q_zero = get_agent_quota(pool, "a1", "scope-1").await.unwrap();
        assert_eq!(q_zero["status"], "ok");
        assert_eq!(q_zero["pools"][0]["meters"][0]["used"], 0);
        assert_eq!(
            quota_reset_hint(pool, "a1", "scope-1").await.as_deref(),
            Some("2026-12-20T00:00:00Z")
        );

        // Auth scope isolation: different scope sees stale + empty pools
        let q_other_scope = get_agent_quota(pool, "a1", "scope-2").await.unwrap();
        assert_eq!(q_other_scope["stale"], true);
        assert_eq!(q_other_scope["pools"].as_array().unwrap().len(), 0);
        assert_eq!(quota_reset_hint(pool, "a1", "scope-2").await, None);

        // Refresh failure preserves previous pools on same scope with query_failed
        save_quota_snapshot(pool, "a1", "scope-1", true, Err("timeout".into()))
            .await
            .unwrap();
        let q_err = get_agent_quota(pool, "a1", "scope-1").await.unwrap();
        assert_eq!(q_err["status"], "query_failed");
        assert_eq!(q_err["last_error"], "timeout");
        assert_eq!(q_err["pools"].as_array().unwrap().len(), 1);

        // 2. Idempotent Turn usage + no double-counting thought/cache + partial incomplete flag
        let u1 = NormalizedUsage {
            input_tokens: Some(100),
            output_tokens: Some(50),
            total_tokens: Some(150),
            thought_tokens: Some(30),
            cached_read_tokens: Some(40),
            cached_write_tokens: Some(10),
        };
        record_turn_usage(
            pool,
            "turn-1",
            "s1",
            Some("r1"),
            Some("att-1"),
            Some("task-1"),
            Some("large"),
            Some(2),
            "v2_state_update",
            Some(&u1),
        )
        .await
        .unwrap();
        // Duplicate replay for same turn-1 MUST NOT double-count!
        record_turn_usage(
            pool,
            "turn-1",
            "s1",
            Some("r1"),
            Some("att-1"),
            Some("task-1"),
            Some("large"),
            Some(2),
            "v2_state_update",
            Some(&u1),
        )
        .await
        .unwrap();
        // Second turn with unreported usage -> marks incomplete = true!
        record_turn_usage(
            pool,
            "turn-2",
            "s1",
            Some("r2"),
            Some("att-2"),
            Some("task-1"),
            Some("small"),
            Some(1),
            "unknown",
            None,
        )
        .await
        .unwrap();

        // 3. Context occupancy (never summed into turn tokens) + cumulative cost delta + reset + multi-currency
        record_context_usage(pool, "s1", None, None, Some((0.0, "USD")), None).await.unwrap();
        record_context_usage(pool, "s2", None, None, Some((0.0, "EUR")), None).await.unwrap();
        record_context_usage(
            pool,
            "s1",
            Some(4096),
            Some(128000),
            Some((0.05, "USD")),
            Some("turn-1"),
        )
        .await
        .unwrap();
        // Reset (0.01 < 0.05): MUST NOT extrapolate negative or bogus delta!
        record_context_usage(
            pool,
            "s1",
            Some(5000),
            Some(128000),
            Some((0.01, "USD")),
            Some("turn-2"),
        )
        .await
        .unwrap();
        // Another turn in EUR on same task -> currencies stay separate!
        record_turn_usage(
            pool,
            "turn-3",
            "s2",
            Some("r3"),
            Some("att-3"),
            Some("task-1"),
            Some("large"),
            Some(1),
            "v1_prompt_response",
            Some(&NormalizedUsage {
                input_tokens: Some(20),
                output_tokens: Some(10),
                total_tokens: Some(30),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
        record_context_usage(
            pool,
            "s2",
            Some(1024),
            Some(64000),
            Some((0.02, "EUR")),
            Some("turn-3"),
        )
        .await
        .unwrap();

        let s1_usage = session_usage(pool, "s1").await.unwrap();
        assert_eq!(s1_usage["context"]["used"], 5000);
        assert_eq!(s1_usage["context"]["size"], 128000);
        assert_eq!(s1_usage["totals"]["total_tokens"], 150);
        assert_eq!(s1_usage["incomplete"], true);
        assert!((s1_usage["cost_by_currency"]["USD"].as_f64().unwrap() - 0.05).abs() < 1e-9);
        assert!(s1_usage["turns"][1]["cost_delta"].is_null());

        let t1_usage = task_usage(pool, "task-1").await.unwrap();
        assert_eq!(t1_usage["totals"]["total_tokens"], 180);
        assert_eq!(t1_usage["incomplete"], true);
        assert_eq!(t1_usage["cost_by_currency"].as_object().unwrap().len(), 2);
        assert!((t1_usage["cost_by_currency"]["USD"].as_f64().unwrap() - 0.05).abs() < 1e-9);
        assert!((t1_usage["cost_by_currency"]["EUR"].as_f64().unwrap() - 0.02).abs() < 1e-9);
    }
}
