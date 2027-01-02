//! Loopback-only Console and same-origin JSON API, served by reind itself.

mod requests;
mod themes;
use crate::{
    agents::{AgentConfig, memory},
    decision,
    local::{LocalRuntime, Project},
};
use anyhow::{Context, Result, ensure};
use axum::{
    Json, Router,
    body::Body,
    extract::FromRequest,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, convert::Infallible, net::SocketAddr, time::Duration};
use tokio_stream::wrappers::ReceiverStream;
use tokio_util::sync::CancellationToken;

include!(concat!(env!("OUT_DIR"), "/console_assets.rs"));

#[derive(Clone, Default, PartialEq, Eq, Deserialize)]
struct SseSubscription {
    #[serde(default)]
    agents: std::collections::BTreeSet<String>,
    #[serde(default)]
    sessions: std::collections::BTreeSet<String>,
    #[serde(default)]
    specs: std::collections::BTreeSet<String>,
    #[serde(default)]
    groups: std::collections::BTreeSet<String>,
}

#[derive(Default, Clone)]
struct SseHub {
    clients: std::sync::Arc<
        std::sync::Mutex<HashMap<String, tokio::sync::watch::Sender<SseSubscription>>>,
    >,
}

impl SseHub {
    fn subscribe_client(&self, client_id: &str) -> tokio::sync::watch::Receiver<SseSubscription> {
        let mut clients = self.clients.lock().unwrap();
        let initial = clients.get(client_id).map(|tx| tx.borrow().clone()).unwrap_or_default();
        let (tx, rx) = tokio::sync::watch::channel(initial);
        clients.insert(client_id.to_owned(), tx);
        rx
    }

    fn update_client(&self, client_id: &str, next: SseSubscription) {
        let mut clients = self.clients.lock().unwrap();
        if let Some(tx) = clients.get(client_id) {
            tx.send_if_modified(|current| {
                if *current == next {
                    false
                } else {
                    *current = next;
                    true
                }
            });
        } else {
            let (tx, _) = tokio::sync::watch::channel(next);
            clients.insert(client_id.to_owned(), tx);
        }
    }

    fn remove_client(&self, client_id: &str, stream: &tokio::sync::watch::Receiver<SseSubscription>) {
        let mut clients = self.clients.lock().unwrap();
        if clients.get(client_id).is_some_and(|tx| tx.subscribe().same_channel(stream)) {
            clients.remove(client_id);
        }
    }
}

#[derive(Deserialize)]
struct EventsQuery {
    client_id: Option<String>,
}

#[derive(Deserialize)]
struct UpdateSubscriptionsRequest {
    client_id: String,
    #[serde(default)]
    agents: std::collections::BTreeSet<String>,
    #[serde(default)]
    sessions: std::collections::BTreeSet<String>,
    #[serde(default)]
    specs: std::collections::BTreeSet<String>,
    #[serde(default)]
    groups: std::collections::BTreeSet<String>,
}

#[derive(Clone)]
struct WebState {
    local: LocalRuntime,
    workflow: crate::workflow::Workflow,
    origin: String,
    stop: CancellationToken,
    requests: requests::Requests,
    sse_hub: SseHub,
}
type ApiResult = std::result::Result<Json<Value>, ApiError>;
struct ApiError(anyhow::Error);
impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        Self(error)
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self
            .0
            .downcast_ref::<crate::CommandError>()
            .map(|err| err.code.as_str())
        {
            Some("NOT_FOUND") => StatusCode::NOT_FOUND,
            Some("CONFLICT") => StatusCode::CONFLICT,
            _ => StatusCode::BAD_REQUEST,
        };
        let message = format!("{:#}", self.0);
        (status, Json(json!({
            "error": crate::acp::presentation::error_message(&message),
            "code": crate::acp::presentation::error_code(&message).or_else(|| self.0.downcast_ref::<crate::CommandError>().map(|err| err.code.as_str())).unwrap_or("request_failed")
        }))).into_response()
    }
}
pub fn listen_address() -> Result<SocketAddr> {
    let address: SocketAddr = std::env::var("REIND_HTTP_ADDR")
        .unwrap_or_else(|_| "127.0.0.1:8920".into())
        .parse()
        .context("invalid REIND_HTTP_ADDR")?;
    ensure!(
        address.ip().is_loopback(),
        "REIND_HTTP_ADDR must be a loopback address"
    );
    Ok(address)
}
pub fn router(
    local: LocalRuntime,
    workflow: crate::workflow::Workflow,
    origin: String,
    stop: CancellationToken,
) -> Router {
    let state = WebState {
        local,
        workflow,
        origin,
        stop,
        requests: requests::Requests::default(),
        sse_hub: SseHub::default(),
    };
    Router::new()
        .route("/api/agents", get(agents).post(add_agent))
        .route("/api/agents/{name}/probe", post(probe_agent))
        .route("/api/agents/{name}/capabilities", get(agent_capabilities))
        .route(
            "/api/agents/{name}/skills",
            get(agent_skills).post(install_agent_skill),
        )
        .route("/api/agents/{name}/availability", post(availability))
        .route(
            "/api/agents/{name}",
            axum::routing::delete(remove_agent).put(update_agent),
        )
        .route("/api/agents/{name}/history", get(history))
        .route(
            "/api/agents/{name}/sessions/{id}",
            axum::routing::delete(delete_agent_session),
        )
        .route("/api/agents/{name}/memory", get(agent_memory))
        .route("/api/agents/{name}/memory/sync", post(sync_agent_memory))
        .route(
            "/api/agents/{name}/memory/search",
            post(search_agent_memory),
        )
        .route("/api/agents/{name}/memory/read", post(read_agent_memory))
        .route(
            "/api/agents/{name}/memory/file",
            get(read_agent_memory_file)
                .put(write_agent_memory)
                .delete(delete_agent_memory),
        )
        .route(
            "/api/openviking/settings",
            get(openviking_settings).put(save_openviking_settings),
        )
        .route(
            "/api/openviking/health",
            get(openviking_health).post(test_openviking_connection),
        )
        .route(
            "/api/decision/settings",
            get(decision_settings).put(save_decision_settings),
        )
        .route("/api/decision/test", post(test_decision_connection))
        .route(
            "/api/agent-type-defaults",
            get(agent_type_defaults).put(save_agent_type_defaults),
        )
        .route(
            "/api/agent-type-defaults/{provider}/refresh",
            post(refresh_agent_type_defaults),
        )
        .route("/api/agents/{name}/events", get(events))
        .route("/api/agents/{name}/quota", get(agent_quota))
        .route(
            "/api/agents/{name}/quota/refresh",
            post(refresh_agent_quota),
        )
        .route("/api/events", get(state_events))
        .route(
            "/api/events/subscriptions",
            post(update_event_subscriptions),
        )
        .route("/api/instance", get(instance_id))
        .route("/api/themes", get(themes::list))
        .route("/api/themes/{id}", put(themes::save).delete(themes::remove))
        .route(
            "/api/run-requests/{id}",
            get(requests::direct).delete(requests::direct),
        )
        .route("/api/runs", post(create_run))
        .route("/api/runs/{id}", get(run))
        .route("/api/runs/{id}/fork", post(create_chat_fork))
        .route("/api/sessions/{id}/forks", get(chat_forks))
        .route(
            "/api/sessions/{id}/config",
            get(session_config).put(update_session_config),
        )
        .route("/api/sessions/{id}/state", get(session_state))
        .route("/api/sessions/{id}/usage", get(session_usage))
        .route("/api/sessions/{id}/stop", post(stop_session))
        .route(
            "/api/sessions/{id}/inbox",
            get(session_inbox).post(send_session_inbox),
        )
        .route("/api/sessions/{id}/inbox/events", get(session_inbox_events))
        .route("/api/sessions/{id}/inbox/intent/{key}", get(session_inbox_intent).delete(discard_session_intent))
        .route(
            "/api/sessions/{id}/inbox/resume",
            post(resume_session_inbox),
        )
        .route(
            "/api/sessions/{id}/inbox/{msg_id}",
            axum::routing::patch(edit_session_inbox).delete(withdraw_session_inbox),
        )
        .route(
            "/api/sessions/{id}/inbox/{msg_id}/read",
            post(read_session_inbox),
        )
        .route(
            "/api/sessions/{id}/inbox/{msg_id}/resolve",
            post(resolve_session_inbox),
        )
        .route("/api/runs/{id}/fork-context", get(chat_fork_context))
        .route(
            "/api/chat-forks/{id}",
            axum::routing::delete(delete_chat_fork),
        )
        .route("/api/runs/{id}/file", post(run_file))
        .route("/api/runs/{id}/followup-ready", get(followup_ready))
        .route("/api/runs/{id}/cancel", post(cancel))
        .route("/api/runs/{id}/reply", post(reply))
        .route("/api/runs/{id}/instruction", post(instruction))
        .route("/api/projects", get(projects).post(save_project))
        .route("/api/projects/{id}", axum::routing::delete(delete_project))
        .route(
            "/api/requirements",
            get(requirements).post(create_requirement),
        )
        .route(
            "/api/requirements/{id}",
            get(get_requirement)
                .patch(update_requirement)
                .delete(delete_requirement),
        )
        // The static path also matches an existing Agent named "roles".
        .route(
            "/api/agents/roles",
            get(roles)
                .post(save_roles)
                .put(|s, body| update_agent(s, Path("roles".into()), body))
                .delete(|s| remove_agent(s, Path("roles".into()))),
        )
        .route(
            "/api/requirements/{id}/chat/mentions/read",
            post(read_chat_mentions),
        )
        .route(
            "/api/requirements/{id}/chat/mentions",
            get(requirement_mentions),
        )
        .route("/api/specs", get(specs).post(create_spec))
        .route(
            "/api/specs/{id}",
            get(get_spec).patch(update_spec).delete(delete_spec),
        )
        .route("/api/specs/{id}/events", get(spec_events))
        .route("/api/specs/{id}/action", post(spec_action))
        .route(
            "/api/specs/{id}/chat",
            get(spec_chat_revision).post(spec_chat),
        )
        .route(
            "/api/specs/{id}/sessions",
            get(specs_history).post(specs_session),
        )
        .route(
            "/api/specs/{id}/sessions/{session}",
            axum::routing::delete(delete_specs_session),
        )
        .route("/api/specs/{id}/start", post(start_spec))
        .route("/api/specs/{id}/plan", get(spec_plan))
        .route(
            "/api/specs/{id}/plan-changes",
            get(spec_plan_changes).post(apply_spec_plan_changes),
        )
        .route("/api/specs/{id}/tasks", post(submit_spec_task))
        .route(
            "/api/artifacts/{id}/{name}",
            get(workflow_file).post(save_workflow_file),
        )
        .route("/api/tasks", get(tasks).post(create_task))
        .route("/api/tasks/{id}/changes", get(task_changes))
        .route("/api/tasks/{id}/usage", get(task_usage))
        .route(
            "/api/requirements/{id}/chat",
            get(group_history).post(post_group_chat),
        )
        .route(
            "/api/requirements/{id}/chat/requests/{key}",
            get(requests::group).delete(requests::group),
        )
        .route("/api/requirements/{id}/chat/events", get(group_events))
        .route(
            "/api/requirements/{id}/chat/delivery/{message}",
            get(group_delivery),
        )
        .route(
            "/api/requirements/{id}/chat/decision-audit",
            get(group_decision_audit),
        )
        .route(
            "/api/requirements/{id}/chat/routes/{message}",
            post(control_group_route),
        )
        .route(
            "/api/requirements/{id}/chat/discussions/{discussion}",
            post(control_group_discussion),
        )
        .route("/api/tasks/{id}", get(get_task).delete(delete_task))
        .route("/api/tasks/{id}/action", post(task_action))
        .route("/api/tasks/{id}/config", put(task_config))
        .route("/api/tasks/{id}/chat", post(task_chat))
        .route("/api/task-messages/{id}/retry", post(retry_task_update))
        .route("/api/maintenance/info", get(maintenance_info))
        .route("/api/maintenance/prune", post(prune_history))
        .fallback(asset)
        .layer(DefaultBodyLimit::max(1024 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), same_origin))
        .with_state(state)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResourceQuery {
    requirement_id: Option<String>,
    agent_id: Option<String>,
    #[serde(default)]
    include_superseded: bool,
}

fn web_spec(s: &WebState, spec: &crate::workflow::Spec) -> Value {
    let mut detail = crate::agent_access::spec_detail(&s.workflow, spec);
    detail["directory"] = json!(spec.directory);
    detail["session_id"] = json!(spec.session_id);
    detail["agent_id"] = json!(spec.agent_id);
    detail["document_run_id"] = json!(spec.document_run_id);
    detail["document_revision"] = json!(spec.document_revision);
    detail["execution_revision"] = json!(spec.execution_revision);
    detail
}

async fn specs(State(s): State<WebState>, Query(query): Query<ResourceQuery>) -> ApiResult {
    if let Some(id) = &query.requirement_id {
        s.workflow.requirement(id)?;
    }
    let state = s
        .workflow
        .read(|state| {
            let mut selected = crate::workflow::Snapshot::default();
            let mut related = std::collections::HashSet::new();
            if let Some(agent) = &query.agent_id {
                related.extend(
                    state
                        .tasks
                        .iter()
                        .filter(|t| t.agent_id.as_ref() == Some(agent))
                        .filter_map(|t| t.spec_id.as_ref()),
                );
                related.extend(
                    state
                        .messages
                        .iter()
                        .filter(|m| &m.agent_id == agent)
                        .filter_map(|m| m.spec_id.as_ref()),
                );
            }
            selected.specs =
                crate::agent_access::scoped_specs(state, None, query.requirement_id.as_deref())
                    .filter(|spec| {
                        query.agent_id.as_ref().is_none_or(|agent| {
                            spec.agent_id.as_ref() == Some(agent) || related.contains(&spec.id)
                        })
                    })
                    .cloned()
                    .collect();
            let ids: std::collections::HashSet<_> = selected.specs.iter().map(|s| &s.id).collect();
            selected.messages = state
                .messages
                .iter()
                .filter(|m| !m.update_done && m.spec_id.as_ref().is_some_and(|id| ids.contains(id)))
                .cloned()
                .collect();
            selected
        })
        .await;
    let runs = execution_runs(&s, &state).await?;
    let specs: Vec<_> = state.specs.iter().map(|spec| web_spec(&s, spec)).collect();
    Ok(Json(json!({"specs":specs,"execution_runs":runs})))
}
async fn get_spec(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    let spec = crate::agent_access::visible_spec(&s.workflow, None, &id).await?;
    Ok(Json(json!({"spec":web_spec(&s,&spec)})))
}
async fn enrich_task_timings(
    pool: &sqlx::SqlitePool,
    tasks: &mut [crate::workflow::QueueTask],
) {
    let run_ids: Vec<String> = tasks
        .iter()
        .filter_map(|task| task.run_id.as_ref().or(task.last_run_id.as_ref()))
        .cloned()
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    if run_ids.is_empty() {
        return;
    }
    let placeholders = vec!["?"; run_ids.len()].join(",");
    let sql = format!(
        "SELECT id,
                CAST(unixepoch(created_at, 'subsec') * 1000 AS INTEGER) AS started_ms,
                CAST(json_extract(snapshot, '$.finished_at') AS INTEGER) AS finished_ms
         FROM local_runs
         WHERE id IN ({placeholders})"
    );
    let mut query = sqlx::query_as::<_, (String, Option<i64>, Option<i64>)>(&sql);
    for id in &run_ids {
        query = query.bind(id);
    }
    let Ok(rows) = query.fetch_all(pool).await else {
        return;
    };
    let timings: HashMap<String, (Option<i64>, Option<i64>)> = rows
        .into_iter()
        .map(|(id, started, finished)| (id, (started, finished)))
        .collect();
    for task in tasks {
        let Some(run_id) = task.run_id.as_ref().or(task.last_run_id.as_ref()) else {
            continue;
        };
        if let Some((started, finished)) = timings.get(run_id) {
            task.started_at = *started;
            task.completed_at = *finished;
            task.duration_ms = match (*started, *finished) {
                (Some(start), Some(end)) => Some((end - start).max(0)),
                _ => None,
            };
        }
    }
}

async fn tasks(State(s): State<WebState>, Query(query): Query<ResourceQuery>) -> ApiResult {
    if let Some(id) = &query.requirement_id {
        s.workflow.requirement(id)?;
    }
    let (mut tasks, messages, conversations) = s
        .workflow
        .read(|state| {
            let matches = |req: &str, agent: &str| {
                query.requirement_id.as_deref().is_none_or(|id| id == req)
                    && query.agent_id.as_deref().is_none_or(|id| id == agent)
            };
            let messages: Vec<_> = state
                .messages
                .iter()
                .filter(|m| matches(&m.requirement_id, &m.agent_id))
                .cloned()
                .collect();
            let conversations: Vec<_> = state
                .conversations
                .iter()
                .filter(|c| matches(&c.requirement_id, &c.agent_id))
                .cloned()
                .collect();
            let worked: std::collections::HashSet<_> =
                messages.iter().map(|m| &m.task_id).collect();
            let tasks: Vec<_> = crate::agent_access::scoped_tasks(
                state,
                None,
                query.requirement_id.as_deref(),
                query.include_superseded,
            )
            .filter(|t| {
                query.agent_id.as_ref().is_none_or(|agent| {
                    t.agent_id.as_ref() == Some(agent) || worked.contains(&t.id)
                })
            })
            .cloned()
            .collect();
            (tasks, messages, conversations)
        })
        .await;
    enrich_task_timings(&s.local.store.pool, &mut tasks).await;
    Ok(Json(
        json!({"tasks":tasks,"messages":messages,"conversations":conversations}),
    ))
}
async fn get_task(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    let mut task = crate::agent_access::visible_task(&s.workflow, None, &id).await?;
    enrich_task_timings(&s.local.store.pool, std::slice::from_mut(&mut task)).await;
    Ok(Json(json!({"task": task})))
}
async fn roles(State(s): State<WebState>) -> ApiResult {
    Ok(Json(
        json!({"settings":s.workflow.read(|state| state.settings.clone()).await}),
    ))
}

fn session_scopes(snapshot: &crate::workflow::Snapshot) -> HashMap<&String, &String> {
    snapshot
        .specs
        .iter()
        .map(|spec| (&spec.session_id, &spec.id))
        .chain(
            snapshot
                .conversations
                .iter()
                .map(|conversation| (&conversation.session_id, &conversation.requirement_id)),
        )
        .collect()
}
async fn execution_runs(s: &WebState, snapshot: &crate::workflow::Snapshot) -> Result<Value> {
    let sessions = session_scopes(snapshot);
    let updates: HashMap<_, _> = snapshot
        .messages
        .iter()
        .filter(|message| !message.update_done)
        .filter_map(|message| {
            Some((
                message.update_request_id.as_ref()?,
                message.spec_id.as_ref()?,
            ))
        })
        .collect();

    let mut executions: HashMap<&String, Vec<Value>> = HashMap::new();
    if !sessions.is_empty() || !updates.is_empty() {
        // Read only the latest runs linked to visible scopes; never send prompts or tool data.
        let runs: Vec<(String, String, String, String, Option<String>)> = sqlx::query_as(
            "SELECT id,session_id,request_id,json_extract(snapshot,'$.state'),
                CASE WHEN json_extract(snapshot,'$.state') IN ('waiting_input','waiting_approval')
                THEN (SELECT json_extract(payload,'$.event.interaction_id') FROM local_events
                      WHERE run_id=local_runs.id AND json_extract(payload,'$.event.type')='interaction'
                      ORDER BY sequence DESC LIMIT 1) END
             FROM local_runs WHERE rowid IN (SELECT MAX(rowid) FROM local_runs
                 WHERE session_id IN (SELECT value FROM json_each(?)) OR request_id IN (SELECT value FROM json_each(?))
                 GROUP BY session_id) ORDER BY rowid",
        ).bind(serde_json::to_string(&sessions.keys().collect::<Vec<_>>())?)
            .bind(serde_json::to_string(&updates.keys().collect::<Vec<_>>())?)
            .fetch_all(&s.local.store.pool).await?;
        for (id, session, request, state, interaction_id) in runs {
            if let Some(scope) = sessions.get(&session).or_else(|| updates.get(&request)) {
                executions.entry(scope).or_default().push(json!({
                    "id": id, "state": state, "interaction_id": interaction_id,
                }));
            }
        }
    }
    Ok(json!(executions))
}

async fn mention_index(s: &WebState, snapshot: &crate::workflow::Snapshot) -> Result<Value> {
    let scopes = chat_mentions(s, snapshot, &session_scopes(snapshot)).await?;
    let mut owners = std::collections::BTreeMap::new();
    for (scope, entries) in &scopes {
        let requirement = snapshot
            .specs
            .iter()
            .find(|spec| spec.id == *scope)
            .map_or(scope, |spec| &spec.requirement_id);
        for entry in entries {
            owners.insert(
                format!(
                    "mention:{}",
                    json!(["run", entry["run_id"], entry["item_id"]])
                ),
                requirement,
            );
        }
    }
    let mut notices = vec![];
    for m in &snapshot.messages {
        if !m.content.contains('@') {
            continue;
        }
        let key = format!("mention:{}", json!(["task-message", m.id]));
        owners.insert(key.clone(), &m.requirement_id);
        let text = if m.kind == "completed" && m.handoff.is_some() {
            m.content
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(180)
                .collect::<String>()
        } else {
            m.content.clone()
        };
        notices.push(json!({"key":key,"requirement_id":m.requirement_id,"spec_id":m.spec_id,"names":crate::chat::mention_names(&text)}));
    }
    let read_mentions: Vec<String> =
        sqlx::query_scalar("SELECT message_key FROM chat_mention_reads ORDER BY message_key")
            .fetch_all(&s.local.store.pool)
            .await?;
    Ok(
        json!({"chat_mentions":scopes,"mention_requirements":owners,"task_mentions":notices,"read_chat_mentions":read_mentions}),
    )
}

pub(crate) async fn mention_view(
    local: &LocalRuntime,
    workflow: &crate::workflow::Workflow,
    id: &str,
    agent: Option<&str>,
) -> Result<Value> {
    workflow.requirement(id)?;
    let rows: Vec<(String, i64, Option<String>)> = sqlx::query_as(
        "SELECT id,sequence,agent_id FROM group_messages AS m
         WHERE requirement_id=?1 AND EXISTS(SELECT 1 FROM json_each(m.parts) p
             WHERE json_extract(p.value,'$.type')='mention'
               AND (?2 IS NULL OR json_extract(p.value,'$.agent_id')=?2))
         ORDER BY sequence DESC LIMIT 100",
    )
    .bind(id)
    .bind(agent)
    .fetch_all(&local.store.pool)
    .await?;
    Ok(
        json!({"mentions":rows.into_iter().map(|(id,sequence,agent_id)|json!({"message_id":id,"sequence":sequence,"sender":agent_id})).collect::<Vec<_>>()}),
    )
}

async fn requirement_mentions(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.workflow.requirement(&id)?;
    let state = s.workflow.snapshot().await;
    let view = mention_index(&s, &state).await?;
    let reads: Vec<_> = view["read_chat_mentions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|key| view["mention_requirements"][key.as_str().unwrap()] == id)
        .collect();
    Ok(Json(
        json!({"read_chat_mentions":reads,"mentions":view["chat_mentions"][&id]}),
    ))
}

async fn read_chat_mentions(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(keys): Json<Vec<String>>,
) -> ApiResult {
    s.workflow.requirement(&id)?;
    if keys.len() > 128 {
        return Err(anyhow::anyhow!("每次最多标记 128 条消息").into());
    }
    let index = mention_index(&s, &s.workflow.snapshot().await).await?;
    if keys
        .iter()
        .any(|key| index["mention_requirements"][key] != id)
    {
        return Err(anyhow::anyhow!("mention does not belong to this requirement").into());
    }
    sqlx::query(
        "INSERT OR IGNORE INTO chat_mention_reads (message_key) SELECT value FROM json_each(?)",
    )
    .bind(serde_json::to_string(&keys).map_err(anyhow::Error::from)?)
    .execute(&s.local.store.pool)
    .await
    .map_err(anyhow::Error::from)?;
    s.workflow.touch();
    Ok(Json(json!({"keys":keys})))
}

async fn chat_mentions(
    s: &WebState,
    snapshot: &crate::workflow::Snapshot,
    conversations: &HashMap<&String, &String>,
) -> Result<std::collections::BTreeMap<String, Vec<Value>>> {
    let mut scopes: HashMap<String, Vec<&str>> = conversations
        .iter()
        .map(|(session, scope)| ((*session).clone(), vec![scope.as_str()]))
        .collect();
    let tasks: HashMap<_, _> = snapshot
        .tasks
        .iter()
        .filter_map(|task| Some((task.run_id.as_ref().or(task.last_run_id.as_ref())?, task)))
        .collect();
    if !tasks.is_empty() {
        let task_sessions: Vec<(String, String)> = sqlx::query_as(
            "SELECT id,session_id FROM local_runs WHERE id IN (SELECT value FROM json_each(?))",
        )
        .bind(serde_json::to_string(&tasks.keys().collect::<Vec<_>>())?)
        .fetch_all(&s.local.store.pool)
        .await?;
        for (id, session) in task_sessions {
            if let Some(task) = tasks.get(&id) {
                let recipients = scopes.entry(session).or_default();
                recipients.push(&task.requirement_id);
                recipients.extend(task.spec_id.as_deref());
            }
        }
    }
    let mut output = std::collections::BTreeMap::<_, Vec<_>>::new();
    let runs: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT r.id,r.session_id,json_extract(r.snapshot,'$.mentions'),
                COALESCE(json_extract(s.chat_context,'$.spec_id'),json_extract(s.chat_context,'$.requirement_id'), g.requirement_id)
         FROM local_runs r LEFT JOIN local_sessions s ON s.id=r.session_id
         LEFT JOIN group_agent_sessions g ON g.session_id=r.session_id
         WHERE json_type(r.snapshot,'$.mentions')='object'
           AND (g.requirement_id IS NOT NULL OR s.chat_context IS NOT NULL OR r.session_id IN (SELECT value FROM json_each(?)))
         ORDER BY r.rowid",
    )
    .bind(serde_json::to_string(&scopes.keys().collect::<Vec<_>>())?)
    .fetch_all(&s.local.store.pool)
    .await?;
    for (run_id, session, mentions, scope) in runs {
        let mentions: std::collections::BTreeMap<String, Vec<String>> =
            serde_json::from_str(&mentions)?;
        let recipients = scopes.get(&session).map(Vec::as_slice).unwrap_or_default();
        for (item_id, names) in mentions {
            let entry = json!({"run_id":run_id,"item_id":item_id,"names":names});
            for scope in recipients
                .iter()
                .copied()
                .chain(scope.as_deref().filter(|scope| !recipients.contains(scope)))
            {
                output.entry(scope.into()).or_default().push(entry.clone());
            }
        }
    }
    Ok(output)
}
#[derive(Deserialize)]
struct GroupHistoryQuery {
    before: Option<i64>,
    after: Option<i64>,
}

async fn group_history(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Query(query): Query<GroupHistoryQuery>,
) -> ApiResult {
    Ok(Json(
        s.workflow
            .group_history(&id, query.before, query.after)
            .await?,
    ))
}

async fn post_group_chat(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<crate::workflow::GroupPost>,
) -> ApiResult {
    Ok(Json(s.workflow.post_group_chat(&id, body).await?))
}

async fn group_delivery(
    State(s): State<WebState>,
    Path((id, message)): Path<(String, String)>,
) -> ApiResult {
    Ok(Json(s.workflow.group_delivery(&id, &message).await?))
}

async fn group_decision_audit(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.workflow.group_decision_audit(&id).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupControl {
    command: String,
}
async fn control_group_route(
    State(s): State<WebState>,
    Path((id, message)): Path<(String, String)>,
    Json(body): Json<GroupControl>,
) -> ApiResult {
    Ok(Json(
        s.workflow
            .control_group_route(&id, &message, &body.command)
            .await?,
    ))
}
async fn control_group_discussion(
    State(s): State<WebState>,
    Path((id, discussion)): Path<(String, String)>,
    Json(body): Json<GroupControl>,
) -> ApiResult {
    Ok(Json(
        s.workflow
            .control_group_discussion(&id, &discussion, &body.command)
            .await?,
    ))
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct TaskChat {
    run_id: String,
    prompt: String,
    request_id: String,
}
async fn task_chat(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<TaskChat>,
) -> ApiResult {
    requests::submit(
        s.clone(),
        body.request_id.clone(),
        format!("task/{id}"),
        json!(&body),
        async move {
            let run = s
                .workflow
                .task_chat(&id, &body.run_id, body.prompt, body.request_id)
                .await?;
            Ok(Json(json!({"run":run})))
        },
    )
    .await
}
async fn save_roles(State(s): State<WebState>, Json(settings): Json<Value>) -> ApiResult {
    s.workflow
        .settings(serde_json::from_value(settings).map_err(anyhow::Error::from)?)
        .await?;
    roles(State(s)).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateSpec {
    requirement_id: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    kind: crate::workflow::SpecKind,
    #[serde(default)]
    start: bool,
}
async fn create_spec(State(s): State<WebState>, Json(body): Json<CreateSpec>) -> ApiResult {
    if body.start {
        crate::workflow::bounded(&body.description, 12000)?;
    }
    let mut spec = s
        .workflow
        .create_spec(body.requirement_id, body.title, body.description, body.kind)
        .await?;
    if body.start {
        let _ = s.workflow.begin_spec(&spec.id).await;
        spec = s
            .workflow
            .snapshot()
            .await
            .specs
            .into_iter()
            .find(|s| s.id == spec.id)
            .context("Spec not found")?;
    }
    Ok(Json(json!({"spec":spec})))
}
async fn start_spec(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!({"run":s.workflow.begin_spec(&id).await?})))
}
async fn spec_plan(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!(s.workflow.document_plan(&id).await?)))
}
async fn spec_plan_changes(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!(s.workflow.plan_changes(&id).await?)))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplySpecPlanChanges {
    token: String,
    #[serde(default)]
    stop_running: bool,
}
async fn apply_spec_plan_changes(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<ApplySpecPlanChanges>,
) -> ApiResult {
    s.workflow
        .apply_plan_changes(&id, &body.token, body.stop_running)
        .await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitSpecTask {
    plan_id: String,
}
async fn submit_spec_task(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<SubmitSpecTask>,
) -> ApiResult {
    Ok(Json(
        json!({"task": s.workflow.submit_spec_task(&id, &body.plan_id).await?}),
    ))
}
async fn retry_task_update(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.workflow.retry_task_update(&id).await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SpecAction {
    action: String,
}
async fn spec_action(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<SpecAction>,
) -> ApiResult {
    s.workflow.spec_action(&id, &body.action).await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SpecChat {
    revision: Option<String>,
    prompt: String,
    request_id: String,
    session_id: Option<String>,
    #[serde(default)]
    options: crate::workflow::PlanningOptions,
}
async fn spec_chat_revision(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(
        json!({"revision":s.workflow.chat_revision(&id).await?}),
    ))
}
async fn spec_chat(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<SpecChat>,
) -> ApiResult {
    requests::submit(s.clone(), body.request_id.clone(), format!("spec/{id}"), json!(&body), async move {
    Ok(Json(
        json!({"run":s.workflow.checked_chat(&id,body.prompt,body.request_id,body.options,body.session_id.as_deref(),body.revision.as_deref()).await?}),
    ))
    }).await
}
async fn workflow_file(
    State(s): State<WebState>,
    Path((id, name)): Path<(String, String)>,
) -> ApiResult {
    let content = s.workflow.file(&id, &name).await?;
    let confirmed = s.workflow.document_confirmed(&id, &name, &content).await;
    Ok(Json(json!({"content":content,"confirmed":confirmed})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileContent {
    content: String,
    previous: Option<String>,
}
async fn save_workflow_file(
    State(s): State<WebState>,
    Path((id, name)): Path<(String, String)>,
    Json(body): Json<FileContent>,
) -> ApiResult {
    s.workflow
        .save_file(&id, &name, &body.content, body.previous.as_deref())
        .await?;
    Ok(Json(json!({"saved":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateTask {
    requirement_id: String,
    title: String,
    #[serde(default)]
    description: String,
    role: crate::workflow::Role,
    agent: Option<String>,
}
async fn create_task(State(s): State<WebState>, Json(body): Json<CreateTask>) -> ApiResult {
    Ok(Json(
        json!({"task":s.workflow.create_task_with_receipt(body.requirement_id,body.title,body.description,body.role,None,body.agent).await?}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskAction {
    action: String,
    description: Option<String>,
    agent_id: Option<String>,
}
async fn delete_task(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.workflow.delete_task(&id).await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateSpecRequest {
    title: String,
    #[serde(default)]
    description: Option<String>,
}
async fn update_spec(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateSpecRequest>,
) -> ApiResult {
    let spec = s
        .workflow
        .update_spec(&id, body.title, body.description)
        .await?;
    Ok(Json(json!({"spec":spec})))
}
async fn delete_spec(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.workflow.delete_spec(&id).await?;
    Ok(Json(json!({"deleted":id})))
}
async fn delete_requirement(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.workflow.delete_requirement(&id).await?;
    Ok(Json(json!({"deleted":id})))
}
async fn delete_project(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.workflow.delete_project(&id).await?;
    Ok(Json(json!({"deleted":id})))
}
async fn maintenance_info(State(s): State<WebState>) -> ApiResult {
    Ok(Json(s.local.maintenance_info()))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PruneRequest {
    days: u32,
}
async fn prune_history(State(s): State<WebState>, Json(body): Json<PruneRequest>) -> ApiResult {
    Ok(Json(s.workflow.prune_history(body.days).await?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskConfiguration {
    agent: Option<String>,
    #[serde(default)]
    config: crate::acp::config::ConfigOverrides,
}
async fn task_config(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<TaskConfiguration>,
) -> ApiResult {
    s.workflow
        .configure_task(&id, body.agent, body.config)
        .await?;
    Ok(Json(json!({"ok": true})))
}

async fn task_action(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<TaskAction>,
) -> ApiResult {
    s.workflow
        .task_action(&id, &body.action, body.description, body.agent_id)
        .await?;
    Ok(Json(json!({"ok":true})))
}
async fn same_origin(State(state): State<WebState>, request: Request, next: Next) -> Response {
    let expected_host = state.origin.strip_prefix("http://").unwrap_or_default();
    let headers = request.headers();
    let host_ok = headers.get(header::HOST).and_then(|v| v.to_str().ok()) == Some(expected_host);
    let origin_ok = headers
        .get(header::ORIGIN)
        .is_none_or(|v| v.to_str().ok() == Some(state.origin.as_str()));
    let site_ok = headers
        .get("sec-fetch-site")
        .is_none_or(|v| v != "cross-site");
    if !host_ok || !origin_ok || !site_ok {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Console only accepts same-origin loopback requests"})),
        )
            .into_response();
    }
    let agent = match request
        .headers()
        .get_all(header::AUTHORIZATION)
        .iter()
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => None,
        [value] => {
            let token = value
                .to_str()
                .ok()
                .and_then(|value| value.split_once(' '))
                .and_then(|(scheme, token)| scheme.eq_ignore_ascii_case("bearer").then_some(token))
                .filter(|value| uuid::Uuid::parse_str(value).is_ok());
            match token {
                Some(token) => match state.local.agent_context(token).await {
                    Some(agent) => Some(agent),
                    None => return invalid_agent(),
                },
                None => return invalid_agent(),
            }
        }
        _ => return invalid_agent(),
    };
    let representation = request.headers().get(crate::http_cli::REPRESENTATION);
    let mut response = if representation.is_some_and(|v| v == "1") {
        cli_resource(&state, request, agent.as_ref()).await
    } else if agent.is_some() || request.uri().path().starts_with("/api/context") {
        resource_operation(&state, request, agent.as_ref()).await
    } else {
        if request.uri().path() == "/api/daemon" && request.method() == axum::http::Method::GET {
            return Json(
                json!({"type":"status","pid":std::process::id(),"console_url":state.origin}),
            )
            .into_response();
        }
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert("x-content-type-options", "nosniff".parse().unwrap());
    headers.insert("referrer-policy", "no-referrer".parse().unwrap());
    headers.insert("content-security-policy", "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'".parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    response
}
fn invalid_agent() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(crate::Response::Denied {
            code: "ACCESS_DENIED".into(),
            message: "Agent execution token is missing, invalid or expired".into(),
        }),
    )
        .into_response()
}

async fn resource_operation(
    state: &WebState,
    request: Request,
    agent: Option<&crate::agent_access::AgentContext>,
) -> Response {
    use crate::Request as Op;
    #[derive(Deserialize)]
    struct Scope {
        project_id: Option<String>,
        requirement_id: Option<String>,
        session: Option<String>,
        task: Option<String>,
    }
    let Query(scope) = match Query::<Scope>::try_from_uri(request.uri()) {
        Ok(scope) => scope,
        Err(err) => return err.into_response(),
    };
    let uri = request.uri().clone();
    let path: Vec<_> = uri.path().trim_start_matches('/').split('/').collect();
    async fn body<T: serde::de::DeserializeOwned>(
        request: Request,
    ) -> std::result::Result<T, Response> {
        Json::<T>::from_request(request, &())
            .await
            .map(|Json(body)| body)
            .map_err(IntoResponse::into_response)
    }

    let operation = match (request.method().as_str(), path.as_slice()) {
        ("GET", ["api", "context"]) => Op::Context,
        ("GET", ["api", "context", "checkpoints"]) => Op::Platform {
            operation: crate::platform::Operation::Checkpoint(
                crate::platform::CheckpointOps::List {
                    session: scope.session,
                    task: scope.task,
                },
            ),
        },
        ("GET", ["api", "context", "checkpoints", id]) => Op::Platform {
            operation: crate::platform::Operation::Checkpoint(
                crate::platform::CheckpointOps::Get { id: (*id).into() },
            ),
        },
        ("POST", ["api", "context", "checkpoints"]) => {
            let input = match body::<crate::context::checkpoint::CheckpointInput>(request).await {
                Ok(input) => input,
                Err(response) => return response,
            };
            Op::Platform {
                operation: crate::platform::Operation::Checkpoint(
                    crate::platform::CheckpointOps::Save(input),
                ),
            }
        }
        ("GET", ["api", "projects"]) => Op::ProjectList,
        ("GET", ["api", "projects", id]) => Op::ProjectGet { id: (*id).into() },
        ("GET", ["api", "requirements"]) => Op::RequirementList {
            project_id: scope.project_id,
        },
        ("GET", ["api", "requirements", id]) => Op::RequirementGet { id: (*id).into() },
        ("GET", ["api", "specs"]) => Op::SpecList {
            requirement_id: scope.requirement_id,
        },
        ("GET", ["api", "specs", id]) => Op::SpecGet { id: (*id).into() },
        ("GET", ["api", "specs", id, "plan"]) => Op::SpecPlan { id: (*id).into() },
        ("GET", ["api", "tasks"]) => Op::TaskList {
            requirement_id: scope.requirement_id,
        },
        ("GET", ["api", "tasks", id]) => Op::TaskGet { id: (*id).into() },
        ("GET", ["api", "agents"]) => Op::AgentsList,
        ("GET", ["api", "agents", "roles"]) => Op::WorkflowSettings,
        ("POST", ["api", "requirements"]) => {
            let entry = match body::<CreateRequirement>(request).await {
                Ok(entry) => entry,
                Err(response) => return response,
            };
            Op::RequirementCreate {
                project_id: entry.project_id,
                title: entry.title,
                description: entry.description,
            }
        }
        ("PATCH", ["api", "requirements", id]) => {
            let entry = match body::<UpdateRequirement>(request).await {
                Ok(entry) => entry,
                Err(response) => return response,
            };
            Op::RequirementUpdate {
                id: (*id).into(),
                title: entry.title,
                description: entry.description,
            }
        }
        ("POST", ["api", "specs"]) => {
            let entry = match body::<CreateSpec>(request).await {
                Ok(entry) => entry,
                Err(response) => return response,
            };
            Op::SpecCreate {
                requirement_id: Some(entry.requirement_id),
                title: entry.title,
                description: entry.description,
                kind: entry.kind,
            }
        }
        ("POST", ["api", "specs", id, "start"]) => Op::SpecStart { id: (*id).into() },
        ("POST", ["api", "context", "task", kind @ ("result" | "review")]) => {
            let report = match body::<crate::platform::Report>(request).await {
                Ok(report) => report,
                Err(response) => return response,
            };
            let submit = crate::platform::Submission::Submit(report);
            let op = if *kind == "result" {
                crate::platform::TodoOps::Result(submit)
            } else {
                crate::platform::TodoOps::Review(submit)
            };
            Op::Platform {
                operation: crate::platform::Operation::Todo(op),
            }
        }
        ("GET", ["api", "sessions", id, "inbox"]) => Op::Platform {
            operation: crate::platform::Operation::Session(crate::platform::SessionOps::Inbox(
                crate::platform::SessionInboxOps::List { id: (*id).into() },
            )),
        },
        ("POST", ["api", "sessions", id, "inbox"]) => {
            let input = match body::<crate::acp::inbox::EnqueueInput>(request).await {
                Ok(v) => v,
                Err(response) => return response,
            };
            let reply = state.workflow.send_session_inbox(id, agent, input).await;
            return match reply {
                Ok(data) => Json(data).into_response(),
                Err(err) => ApiError::from(err).into_response(),
            };
        }
        ("POST", ["api", "sessions", id, "inbox", msg_id, "read"]) => Op::Platform {
            operation: crate::platform::Operation::Session(crate::platform::SessionOps::Inbox(
                crate::platform::SessionInboxOps::Read {
                    id: (*id).into(),
                    message_id: (*msg_id).into(),
                },
            )),
        },
        _ => {
            return (
                StatusCode::FORBIDDEN,
                Json(crate::Response::Denied {
                    code: "ACCESS_DENIED".into(),
                    message: "resource requires a supported Agent operation".into(),
                }),
            )
                .into_response();
        }
    };
    let wire = crate::WireRequest {
        request: operation,
        output: Default::default(),
    };
    let reply = crate::http_cli::respond(
        &state.local,
        &state.workflow,
        &state.origin,
        &state.stop,
        wire,
        agent,
    )
    .await;
    match reply {
        crate::Response::Data { data } => Json(data).into_response(),
        error => command_reply(error),
    }
}

async fn cli_resource(
    state: &WebState,
    request: Request,
    agent: Option<&crate::agent_access::AgentContext>,
) -> Response {
    let invalid = |status, message: &str| {
        (
            status,
            Json(crate::Response::Error {
                message: message.into(),
            }),
        )
            .into_response()
    };
    if !request.uri().path().starts_with("/api/") {
        return invalid(StatusCode::NOT_FOUND, "resource not found");
    }
    let method = request.method().clone();
    let uri = request.uri().clone();
    let decoded = if method == axum::http::Method::GET {
        #[derive(Deserialize)]
        struct QueryWire {
            request: String,
        }
        Query::<QueryWire>::try_from_uri(&uri)
            .ok()
            .and_then(|Query(wire)| serde_json::from_str::<crate::WireRequest>(&wire.request).ok())
    } else {
        if request
            .headers()
            .get(header::CONTENT_TYPE)
            .is_none_or(|v| v != "application/json")
        {
            return invalid(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "expected application/json",
            );
        }
        match axum::body::to_bytes(request.into_body(), 1024 * 1024).await {
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(_) => return invalid(StatusCode::PAYLOAD_TOO_LARGE, "request exceeds 1 MiB"),
        }
    };
    let Some(wire) = decoded else {
        return invalid(StatusCode::BAD_REQUEST, "invalid resource request");
    };
    if !crate::http_cli::route(&wire.request)
        .is_ok_and(|route| route.path == uri.path() && route.method == method)
    {
        return invalid(
            StatusCode::BAD_REQUEST,
            "request does not match the resource",
        );
    }
    let response = crate::http_cli::respond(
        &state.local,
        &state.workflow,
        &state.origin,
        &state.stop,
        wire,
        agent,
    )
    .await;
    command_reply(response)
}

fn command_reply(response: crate::Response) -> Response {
    let status = match &response {
        crate::Response::Denied { code, .. } => match code.as_str() {
            "ACCESS_DENIED" => StatusCode::FORBIDDEN,
            "NOT_FOUND" => StatusCode::NOT_FOUND,
            "CONFLICT" | "REQUEST_CONFLICT" => StatusCode::CONFLICT,
            _ => StatusCode::BAD_REQUEST,
        },
        crate::Response::Error { .. } => StatusCode::BAD_REQUEST,
        _ => StatusCode::OK,
    };
    (status, Json(response)).into_response()
}

async fn agents(State(s): State<WebState>) -> ApiResult {
    Ok(Json(json!({"agents":agent_views(&s.local)?})))
}
fn agent_views(local: &LocalRuntime) -> Result<Vec<Value>> {
    local
        .agents
        .list()?
        .into_iter()
        .map(|agent| {
            let resolved = local.resolve_agent_config(&agent);
            let mut value = serde_json::to_value(agent.clone().redacted())?;
            value["command"] = json!(resolved.command);
            value["skills"] = json!(crate::agents::skills::status(&resolved, &local.directory));
            Ok(value)
        })
        .collect()
}
async fn probe_agent(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    Ok(Json(s.local.probe_agent(&name).await?))
}
async fn agent_capabilities(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    Ok(Json(s.local.agent_capabilities(&name).await?))
}
async fn agent_skills(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    Ok(Json(json!(crate::agents::skills::status(
        &s.local.agents.get(&name)?,
        &s.local.directory
    ))))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallSkill {
    confirmed: bool,
    #[serde(default)]
    force: bool,
}
async fn install_agent_skill(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(body): Json<InstallSkill>,
) -> ApiResult {
    let _guard = s.local.operations.lock().await;
    body.confirmed
        .then_some(())
        .context("安装 rein-spec 需要用户明确确认")?;
    Ok(Json(json!(crate::agents::skills::install(
        &s.local.agents.get(&name)?,
        &s.local.directory,
        body.force,
    )?)))
}
async fn add_agent(State(s): State<WebState>, Json(config): Json<AgentConfig>) -> ApiResult {
    Ok(Json(
        json!({"agent":s.local.add_agent(config).await?.redacted()}),
    ))
}
async fn update_agent(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(config): Json<AgentConfig>,
) -> ApiResult {
    Ok(Json(
        json!({"agent":s.local.update_agent(&name, config).await?.redacted()}),
    ))
}
#[derive(Deserialize)]
struct Availability {
    enabled: bool,
}
async fn availability(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(body): Json<Availability>,
) -> ApiResult {
    Ok(Json(
        json!({"agent":s.local.set_enabled(&name, body.enabled).await?.redacted()}),
    ))
}
async fn remove_agent(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    s.local.remove_agent(&name).await?;
    Ok(Json(json!({"removed":name})))
}
#[derive(Default, Deserialize)]
struct HistoryQuery {
    #[serde(default)]
    session_id: String,
    #[serde(default)]
    before: String,
}
async fn history(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult {
    Ok(Json(
        s.local.history(&name, &q.session_id, &q.before).await?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SwitchChatSession {
    session_id: Option<String>,
}

async fn specs_history(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult {
    Ok(Json(
        s.workflow
            .spec_history(&id, &q.session_id, &q.before)
            .await?,
    ))
}

async fn specs_session(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<SwitchChatSession>,
) -> ApiResult {
    let (session_id, context) = s.workflow.switch_spec_session(&id, body.session_id).await?;
    Ok(Json(json!({"session_id":session_id,"context":context})))
}

#[derive(Deserialize)]
struct DeleteChatSession {
    #[serde(default)]
    current_session_id: String,
    #[serde(default)]
    delete_remote: bool,
}
async fn delete_agent_session(
    State(s): State<WebState>,
    Path((name, id)): Path<(String, String)>,
    Json(body): Json<DeleteChatSession>,
) -> ApiResult {
    let project_session = s.workflow.owns_chat_session(&id).await;
    s.local
        .delete_chat_session(
            crate::local::SessionOwner::Agent {
                name: &name,
                project_session,
            },
            &id,
            &body.current_session_id,
            body.delete_remote,
            async |_| Ok(()),
        )
        .await?;
    Ok(Json(json!({"deleted": true})))
}
async fn delete_specs_session(
    State(s): State<WebState>,
    Path((id, session)): Path<(String, String)>,
    Json(body): Json<DeleteChatSession>,
) -> ApiResult {
    s.workflow
        .delete_spec_session(&id, &session, &body.current_session_id, body.delete_remote)
        .await?;
    Ok(Json(json!({"deleted": true})))
}
async fn agent_memory(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    if let Some(entries) = s.local.openviking_memory(&name).await? {
        return Ok(Json(json!({"provider":"openviking","entries":entries})));
    }
    let sessions: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT run.session_id,run.id,substr(run.prompt,1,160),fork.source_session_id
         FROM local_runs AS run LEFT JOIN local_chat_forks AS fork ON fork.id=run.session_id
         WHERE run.agent_id=? AND COALESCE(fork.deleted,0)=0
         AND NOT EXISTS (SELECT 1 FROM group_agent_sessions g WHERE g.session_id=run.session_id)
         GROUP BY run.session_id HAVING run.rowid=MIN(run.rowid) ORDER BY MIN(run.rowid) DESC",
    )
    .bind(&name)
    .fetch_all(&s.local.store.pool)
    .await
    .context("read Agent memory sessions")?;
    Ok(Json(json!({
        "provider": "disabled",
        "sessions": sessions.iter().map(|(id, run_id, title, source_session_id)| {
            json!({"id":id, "run_id":run_id, "title":title, "source_session_id":source_session_id})
        }).collect::<Vec<_>>(),
    })))
}
async fn openviking_settings(State(s): State<WebState>) -> ApiResult {
    Ok(Json(memory::connection_settings(&s.local.directory)?))
}
async fn save_openviking_settings(
    State(s): State<WebState>,
    Json(edit): Json<memory::ConnectionEdit>,
) -> ApiResult {
    Ok(Json(s.local.save_memory_connection(edit).await?))
}
async fn openviking_health(State(s): State<WebState>) -> ApiResult {
    memory::health(&s.local.directory).await?;
    Ok(Json(json!({"healthy":true})))
}
async fn test_openviking_connection(
    State(s): State<WebState>,
    Json(edit): Json<memory::ConnectionEdit>,
) -> Result<(StatusCode, Json<memory::ConnectionTest>), ApiError> {
    let result = memory::test_connection(&s.local.directory, Some(edit)).await?;
    let status = if result.error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    Ok((status, Json(result)))
}
async fn decision_settings(State(s): State<WebState>) -> ApiResult {
    Ok(Json(decision::settings(&s.local.directory)?))
}
async fn save_decision_settings(
    State(s): State<WebState>,
    Json(edit): Json<decision::ConnectionEdit>,
) -> ApiResult {
    Ok(Json(s.local.save_decision_settings(edit).await?))
}
async fn agent_type_defaults(State(s): State<WebState>) -> ApiResult {
    Ok(Json(s.local.agent_type_defaults().await?))
}
async fn save_agent_type_defaults(
    State(s): State<WebState>,
    Json(body): Json<crate::agents::type_defaults::StoredDefaults>,
) -> ApiResult {
    Ok(Json(s.local.save_agent_type_defaults(body.defaults).await?))
}
async fn refresh_agent_type_defaults(
    State(s): State<WebState>,
    Path(provider): Path<String>,
) -> ApiResult {
    Ok(Json(
        s.local.refresh_agent_type_defaults(&provider).await?,
    ))
}
async fn test_decision_connection(
    State(s): State<WebState>,
    Json(edit): Json<decision::ConnectionEdit>,
) -> Result<(StatusCode, Json<decision::ConnectionTest>), ApiError> {
    let result = decision::test_connection(&s.local.directory, Some(edit)).await?;
    let status = if result.error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    Ok((status, Json(result)))
}
async fn sync_agent_memory(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    let config = s.local.sync_agent_memory(&name).await?;
    Ok(Json(json!({"memory":config.memory})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MemorySearch {
    query: String,
}
async fn search_agent_memory(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(body): Json<MemorySearch>,
) -> Result<Json<memory::SearchResult>, ApiError> {
    Ok(Json(s.local.search_agent_memory(&name, &body.query).await?))
}
async fn read_agent_memory(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(target): Json<memory::MemoryTarget>,
) -> Result<Json<memory::MemoryContent>, ApiError> {
    Ok(Json(s.local.read_agent_memory(&name, &target).await?))
}
async fn read_agent_memory_file(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Query(target): Query<memory::MemoryTarget>,
) -> Result<impl IntoResponse, ApiError> {
    let file = s.local.read_agent_memory_file(&name, &target).await?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(file)))
}
async fn write_agent_memory(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(edit): Json<memory::FileEdit>,
) -> Result<Json<memory::FileChange>, ApiError> {
    Ok(Json(s.local.write_agent_memory(&name, edit).await?))
}
async fn delete_agent_memory(
    State(s): State<WebState>,
    Path(name): Path<String>,
    Json(target): Json<memory::MemoryTarget>,
) -> Result<Json<memory::FileChange>, ApiError> {
    Ok(Json(s.local.delete_agent_memory(&name, &target).await?))
}
async fn session_config(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.session_config(&id).await?))
}
async fn session_state(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.session_state(&id).await?))
}
async fn agent_quota(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    Ok(Json(s.local.agent_quota(&name).await?))
}
async fn refresh_agent_quota(State(s): State<WebState>, Path(name): Path<String>) -> ApiResult {
    Ok(Json(s.local.refresh_agent_quota(&name).await?))
}
async fn session_usage(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.session_usage(&id).await?))
}
#[derive(Deserialize)]
struct ChangeQuery {
    revision: Option<String>,
}

async fn task_changes(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Query(query): Query<ChangeQuery>,
) -> ApiResult {
    let task = crate::agent_access::visible_task(&s.workflow, None, &id).await?;
    Ok(Json(
        s.local.task_changes(&task, query.revision.as_deref()).await?,
    ))
}
async fn task_usage(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.task_usage(&id).await?))
}
async fn stop_session(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.stop_session(&id).await?))
}
async fn session_inbox(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.inbox_list(&id).await?))
}
async fn session_inbox_events(
    State(s): State<WebState>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    resource_events(
        s.stop.clone(),
        s.local.subscribe(),
        s.workflow.subscribe(),
        Duration::from_secs(5),
        move || {
            let (s, id) = (s.clone(), id.clone());
            async move { s.local.inbox_list(&id).await }
        },
    )
}
async fn discard_session_intent(
    State(s): State<WebState>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let message = crate::acp::inbox::discard_user_intent(&s.local.store.pool, &id, &key).await?;
    Ok(Json(json!({"message":message})))
}
async fn session_inbox_intent(
    State(s): State<WebState>,
    Path((id, key)): Path<(String, String)>,
) -> ApiResult {
    let message = crate::acp::inbox::lookup_intent(&s.local.store.pool, &id, &key).await?
        .filter(|message| message.sender_kind == "user" && message.sender_id.is_empty());
    Ok(Json(json!({"message":message})))
}
async fn send_session_inbox(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(input): Json<crate::acp::inbox::EnqueueInput>,
) -> ApiResult {
    Ok(Json(s.workflow.send_session_inbox(&id, None, input).await?))
}
#[derive(Deserialize)]
struct InboxEditBody {
    revision: i64,
    body: String,
    #[serde(default)]
    config_snapshot: Option<crate::acp::config::ConfigOverrides>,
}
async fn edit_session_inbox(
    State(s): State<WebState>,
    Path((id, msg_id)): Path<(String, String)>,
    Json(edit): Json<InboxEditBody>,
) -> ApiResult {
    Ok(Json(
        s.local
            .inbox_edit(
                &id,
                &msg_id,
                edit.revision,
                &edit.body,
                edit.config_snapshot.as_ref(),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
struct InboxVersion {
    revision: i64,
}
async fn withdraw_session_inbox(
    State(s): State<WebState>,
    Path((id, msg_id)): Path<(String, String)>,
    Query(version): Query<InboxVersion>,
) -> ApiResult {
    Ok(Json(
        s.local
            .inbox_withdraw(&id, &msg_id, version.revision)
            .await?,
    ))
}
async fn read_session_inbox(
    State(s): State<WebState>,
    Path((id, msg_id)): Path<(String, String)>,
) -> ApiResult {
    Ok(Json(s.local.inbox_mark_read(&id, &msg_id).await?))
}
#[derive(Deserialize)]
struct InboxResolveBody {
    action: String,
}
async fn resolve_session_inbox(
    State(s): State<WebState>,
    Path((id, msg_id)): Path<(String, String)>,
    Json(body): Json<InboxResolveBody>,
) -> ApiResult {
    Ok(Json(
        s.local.inbox_resolve(&id, &msg_id, &body.action).await?,
    ))
}
async fn resume_session_inbox(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(s.local.inbox_resume(&id).await?))
}
#[derive(Deserialize)]
struct SessionConfigEdit {
    #[serde(default)]
    config: crate::acp::config::ConfigOverrides,
    #[serde(default)]
    reset: bool,
    revision: Option<i64>,
}
async fn update_session_config(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(edit): Json<SessionConfigEdit>,
) -> ApiResult {
    Ok(Json(
        s.local
            .update_session_config(&id, edit.config, edit.reset, edit.revision)
            .await?,
    ))
}
#[derive(Deserialize, serde::Serialize)]
struct CreateRun {
    agent_id: String,
    session_id: Option<String>,
    prompt: String,
    request_id: String,
    #[serde(default)]
    config: crate::acp::config::ConfigOverrides,
    #[serde(default)]
    session_config: Option<crate::acp::config::ConfigOverrides>,
}
async fn instance_id(State(s): State<WebState>) -> ApiResult {
    let id: String = sqlx::query_scalar("SELECT instance_id FROM local_instance WHERE id=1")
        .fetch_one(&s.local.store.pool).await.map_err(anyhow::Error::from)?;
    Ok(Json(json!({"id": id})))
}

async fn create_run(State(s): State<WebState>, Json(body): Json<CreateRun>) -> ApiResult {
    requests::submit(
        s.clone(),
        body.request_id.clone(),
        "chat".to_owned(),
        json!(&body),
        async move {
            let run = s
                .local
                .start_with_context(
                    body.agent_id,
                    body.session_id.filter(|v| !v.is_empty()),
                    body.prompt.clone(),
                    body.request_id,
                    crate::local::RunContext {
                        config: body.config,
                        session_config: body.session_config,
                        user_chat: true,
                        memory_prompt: Some(body.prompt),
                        ..Default::default()
                    },
                )
                .await?;
            Ok(Json(json!({"run":run})))
        },
    )
    .await
}
async fn run(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(
        serde_json::to_value(s.local.get(&id, 0).await?).map_err(anyhow::Error::from)?,
    ))
}

async fn chat_forks(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!(s.local.chat_forks(&id).await?)))
}

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SubmitChatFork {
    prompt: String,
    request_id: String,
    session_config: Option<crate::acp::config::ConfigOverrides>,
}

async fn create_chat_fork(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<SubmitChatFork>,
) -> ApiResult {
    requests::submit(
        s.clone(),
        body.request_id.clone(),
        format!("fork/{id}"),
        json!(&body),
        async move {
            let (fork, run) = s
                .local
                .submit_chat_fork(&id, body.prompt, body.request_id, body.session_config)
                .await?;
            Ok(Json(json!({"fork":fork,"run":run})))
        },
    )
    .await
}

#[derive(Deserialize)]
struct ForkContextQuery {
    before: Option<i64>,
}

async fn chat_fork_context(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Query(query): Query<ForkContextQuery>,
) -> ApiResult {
    let (runs, next) = s.local.fork_context(&id, query.before).await?;
    Ok(Json(json!({"runs":runs,"next":next})))
}

async fn delete_chat_fork(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    s.local.delete_chat_fork(&id).await?;
    Ok(Json(json!({"deleted": true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunFile {
    path: std::path::PathBuf,
}

async fn run_file(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(file): Json<RunFile>,
) -> ApiResult {
    let snapshot: String = sqlx::query_scalar("SELECT snapshot FROM local_runs WHERE id=?")
        .bind(id)
        .fetch_optional(&s.local.store.pool)
        .await
        .map_err(anyhow::Error::from)?
        .context("执行记录不存在")?;
    let run: crate::execution::LocalRun =
        serde_json::from_str(&snapshot).map_err(anyhow::Error::from)?;
    let directory = run.working_directory.context("该执行记录没有工作目录")?;
    let content =
        tokio::task::spawn_blocking(move || crate::chat::preview_file(&directory, &file.path))
            .await
            .map_err(anyhow::Error::from)??;
    Ok(Json(json!({"content":content})))
}
async fn followup_ready(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(json!({"ready":s.local.followup_ready(&id).await?})))
}
#[derive(Deserialize)]
struct Cancel {
    attempt_id: String,
    command_id: String,
}
async fn cancel(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<Cancel>,
) -> ApiResult {
    Ok(Json(
        s.local
            .command(
                &id,
                body.attempt_id,
                body.command_id,
                crate::execution::events::control_command::Payload::Cancel(
                    crate::execution::events::CancelCommand {
                        reason: "Console".into(),
                    },
                ),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
struct Reply {
    attempt_id: String,
    command_id: String,
    interaction_id: String,
    response: Value,
}
#[derive(Deserialize)]
struct Instruction {
    attempt_id: String,
    command_id: String,
    instruction: String,
    #[serde(default)]
    interrupt: bool,
}
async fn instruction(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<Instruction>,
) -> ApiResult {
    Ok(Json(
        s.local
            .command(
                &id,
                body.attempt_id,
                body.command_id,
                crate::execution::events::control_command::Payload::Instruction(
                    crate::execution::events::InstructionCommand {
                        instruction: body.instruction,
                        interrupt: body.interrupt,
                    },
                ),
            )
            .await?,
    ))
}
async fn reply(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<Reply>,
) -> ApiResult {
    let bytes = serde_json::to_vec(&body.response).map_err(anyhow::Error::from)?;
    Ok(Json(
        s.local
            .command(
                &id,
                body.attempt_id,
                body.command_id,
                crate::execution::events::control_command::Payload::InteractionReply(
                    crate::execution::events::InteractionReplyCommand {
                        interaction_id: body.interaction_id,
                        response_json: bytes,
                    },
                ),
            )
            .await?,
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequirementQuery {
    project_id: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateRequirement {
    project_id: String,
    title: String,
    #[serde(default)]
    description: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateRequirement {
    title: Option<String>,
    description: Option<String>,
}

async fn requirements(
    State(s): State<WebState>,
    Query(query): Query<RequirementQuery>,
) -> ApiResult {
    Ok(Json(crate::agent_access::list_requirements(
        &s.workflow,
        None,
        query.project_id,
        false,
    )?))
}
async fn get_requirement(State(s): State<WebState>, Path(id): Path<String>) -> ApiResult {
    Ok(Json(crate::agent_access::get_requirement(
        &s.workflow,
        None,
        id,
    )?))
}
async fn create_requirement(
    State(s): State<WebState>,
    Json(body): Json<CreateRequirement>,
) -> ApiResult {
    Ok(Json(
        s.local
            .create_requirement(body.project_id, body.title, body.description)
            .await?,
    ))
}
async fn update_requirement(
    State(s): State<WebState>,
    Path(id): Path<String>,
    Json(body): Json<UpdateRequirement>,
) -> ApiResult {
    Ok(Json(
        s.local
            .update_requirement(&id, None, body.title, body.description)
            .await?,
    ))
}

async fn projects(State(s): State<WebState>) -> ApiResult {
    Ok(Json(json!({
        "projects": s.local.projects()?,
        "managed_workspace_root": s.local.projects_workspace_root()
    })))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveProject {
    project: Value,
    previous: Option<Value>,
}
async fn save_project(State(s): State<WebState>, Json(body): Json<SaveProject>) -> ApiResult {
    let fields = |value: Value| -> Result<Project> {
        ensure!(
            value.get("requirements").is_none(),
            "use /api/requirements for requirements"
        );
        Ok(serde_json::from_value(value)?)
    };
    let project = s
        .local
        .save_project(
            fields(body.project)?,
            body.previous.map(fields).transpose()?,
        )
        .await?;
    Ok(Json(json!({"project":project})))
}
// Only send navigation/status data. Revisions invalidate the open resource, including
// edits to fields that do not appear in the sidebar (plans, handoffs and sync errors).
fn revision(value: impl serde::Serialize) -> String {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    hasher.write(&serde_json::to_vec(&value).expect("serializable resource"));
    format!("{:x}", hasher.finish())
}
async fn spec_index(s: &WebState, state: &crate::workflow::Snapshot) -> Result<Value> {
    let specs: Vec<_> = state.specs.iter().map(|v|json!({
        "id":v.id,"requirement_id":v.requirement_id,"project_id":v.project_id,"title":v.title,
        "phase":v.phase,"paused":v.paused,"round":v.round,"document_run_id":v.document_run_id,
        "error":v.error,"revision":revision(v),"ready_for_next_phase":s.workflow.ready_for_next_phase(v),
        "pending_plan_changes":s.workflow.has_plan_changes(v)
    })).collect();
    Ok(json!({"spec_index":specs,"execution_runs":execution_runs(s,state).await?}))
}
fn task_index(state: &crate::workflow::Snapshot) -> Value {
    let tasks: Vec<_> = crate::agent_access::scoped_tasks(state, None, None, false).map(|t|json!({
        "id":t.id,"requirement_id":t.requirement_id,"spec_id":t.spec_id,"status":t.status,
        "round":t.round,"paused":t.paused,"attempt":t.attempt,"error":t.error,"execution_state":t.execution_state,
        "run_id":t.run_id,"request_id":t.request_id,"result":t.result.as_ref().filter(|r|r.outcome=="failed").map(|r|json!({"outcome":r.outcome,"summary":r.summary})),
        "revision":revision(t)
    })).collect();
    let mut changes = std::collections::BTreeMap::new();
    let mut waiting = std::collections::BTreeMap::new();
    for m in &state.messages {
        changes
            .entry(&m.requirement_id)
            .or_insert_with(Vec::new)
            .push(revision(m));
        if m.kind == "waiting"
            && let Some(run) = &m.run_id
        {
            waiting.insert(run, &m.id);
        }
    }
    for c in &state.conversations {
        changes
            .entry(&c.requirement_id)
            .or_default()
            .push(revision(c));
    }
    let revisions: std::collections::BTreeMap<_, _> = changes
        .into_iter()
        .map(|(id, values)| (id, revision(values)))
        .collect();
    json!({"task_index":tasks,"message_revisions":revisions,"waiting_messages":waiting})
}
// Send an initial revision and then only changes. Scoped streams avoid checking
// closed Specs or copying conversation history into the global SSE index.
fn resource_events<F, Fut>(
    stop: CancellationToken,
    mut local_rx: tokio::sync::watch::Receiver<u64>,
    mut workflow_rx: tokio::sync::watch::Receiver<u64>,
    interval: Duration,
    mut load: F,
) -> impl IntoResponse
where
    F: FnMut() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<Value>> + Send + 'static,
{
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::spawn(async move {
        let mut previous = None;
        let mut timer = tokio::time::interval(interval);
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = stop.cancelled() => break,
                _ = tx.closed() => break,
                _ = timer.tick() => {}
                Ok(()) = local_rx.changed() => {}
                Ok(()) = workflow_rx.changed() => {}
            }
            let (name, value) = match load().await {
                Ok(value) => ("revision", value),
                Err(error) => ("resource-error", json!({"error":error.to_string()})),
            };
            let event = (name, value.to_string());
            if previous.as_ref() == Some(&event) {
                continue;
            }
            let message = Event::default().event(event.0).data(event.1.clone());
            tokio::select! {
                _=stop.cancelled()=>break,
                result=tx.send(Ok::<_,Infallible>(message))=>if result.is_err(){break},
            }
            previous = Some(event);
        }
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
}

async fn spec_events(
    State(s): State<WebState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    crate::agent_access::visible_spec(&s.workflow, None, &id).await?;
    Ok(resource_events(
        s.stop.clone(),
        s.local.subscribe(),
        s.workflow.subscribe(),
        Duration::from_secs(1),
        move || {
            let (s, id) = (s.clone(), id.clone());
            async move {
                use std::os::unix::fs::MetadataExt;
                let spec = crate::agent_access::visible_spec(&s.workflow, None, &id).await?;
                let directory = s.workflow.spec_dir(&spec);
                // Agents also edit files directly. File identity and timestamps detect
                // both atomic replacements and in-place edits without loading the body.
                let mut files = Vec::new();
                for name in [
                    "requirements.md",
                    "design.md",
                    "tasks.md",
                    ".spec-state.json",
                ] {
                    files.push(match std::fs::metadata(directory.join(name)) {
                        Ok(meta) => Some((
                            meta.ino(),
                            meta.len(),
                            meta.mtime(),
                            meta.mtime_nsec(),
                            meta.ctime(),
                            meta.ctime_nsec(),
                        )),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                        Err(error) => return Err(error.into()),
                    });
                }
                let run:Option<(String,String)>=sqlx::query_as(
                "SELECT id,json_extract(snapshot,'$.state') FROM local_runs WHERE session_id=? ORDER BY rowid DESC LIMIT 1"
            ).bind(&spec.session_id).fetch_optional(&s.local.store.pool).await?;
                Ok(json!({"revision":revision((&spec,files,run))}))
            }
        },
    ))
}

async fn group_events(
    State(s): State<WebState>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    s.workflow.requirement(&id)?;
    Ok(resource_events(
        s.stop.clone(),
        s.local.subscribe(),
        s.workflow.subscribe(),
        Duration::from_secs(3),
        move || {
            let (s, id) = (s.clone(), id.clone());
            async move { group_revision_value(&s, &id).await }
        },
    ))
}

async fn spec_revision_value(s: &WebState, id: &str) -> Result<Value> {
    use std::os::unix::fs::MetadataExt;
    let spec = crate::agent_access::visible_spec(&s.workflow, None, id).await?;
    let directory = s.workflow.spec_dir(&spec);
    let mut files = Vec::new();
    for name in [
        "requirements.md",
        "design.md",
        "tasks.md",
        ".spec-state.json",
    ] {
        files.push(match std::fs::metadata(directory.join(name)) {
            Ok(meta) => Some((
                meta.ino(),
                meta.len(),
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec(),
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        });
    }
    let run: Option<(String, String)> = sqlx::query_as(
        "SELECT id,json_extract(snapshot,'$.state') FROM local_runs WHERE session_id=? ORDER BY rowid DESC LIMIT 1",
    )
    .bind(&spec.session_id)
    .fetch_optional(&s.local.store.pool)
    .await?;
    Ok(json!({"revision": revision((&spec, files, run))}))
}

async fn group_revision_value(s: &WebState, id: &str) -> Result<Value> {
    let latest: i64 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(sequence),0) FROM group_messages WHERE requirement_id=?",
    )
    .bind(id)
    .fetch_one(&s.local.store.pool)
    .await?;
    type ActiveDispatch = (String, Option<String>, Option<String>, Option<i64>);
    let active: Vec<ActiveDispatch> = sqlx::query_as(
        "SELECT d.request_id,r.id,json_extract(r.snapshot,'$.state'),json_extract(r.snapshot,'$.last_sequence')
         FROM group_dispatches d JOIN group_messages m ON m.id=d.message_id
         LEFT JOIN local_runs r ON r.id=COALESCE((SELECT id FROM local_runs WHERE request_id=d.request_id),(SELECT delivery.run_id FROM acp_inbox_messages inbox JOIN acp_message_deliveries delivery ON delivery.message_id=inbox.id WHERE inbox.session_id=d.target_session_id AND inbox.idempotency_key=d.request_id AND delivery.state IN ('sending','acked') ORDER BY delivery.rowid DESC LIMIT 1)) WHERE m.requirement_id=? AND d.done=0
         ORDER BY m.sequence,d.rowid LIMIT 50",
    )
    .bind(id)
    .fetch_all(&s.local.store.pool)
    .await?;
    let (project, requirement) = s.workflow.requirement(id)?;
    let targets = s.workflow.group_task_targets(id).await?;
    Ok(
        json!({"revision": revision((latest, active, project.name, requirement.title, s.local.main_agent(), targets, s.workflow.group_route_status(id).await?, s.workflow.group_discussion_status(id).await?, crate::decision::enabled(&s.local.directory), crate::decision::require_confirmation(&s.local.directory)))}),
    )
}

async fn update_event_subscriptions(
    State(s): State<WebState>,
    Json(body): Json<UpdateSubscriptionsRequest>,
) -> ApiResult {
    if body.client_id.trim().is_empty() {
        return Err(anyhow::anyhow!("client_id is required").into());
    }
    if body.sessions.len() > 128 || body.sessions.iter().any(|id| uuid::Uuid::parse_str(id).is_err()) {
        return Err(anyhow::anyhow!("invalid session subscription").into());
    }
    s.sse_hub.update_client(
        &body.client_id,
        SseSubscription {
            agents: body.agents,
            sessions: body.sessions,
            specs: body.specs,
            groups: body.groups,
        },
    );
    Ok(Json(json!({"ok": true})))
}

async fn send_sse_event(
    stop: &CancellationToken,
    tx: &tokio::sync::mpsc::Sender<std::result::Result<Event, Infallible>>,
    event: Event,
) -> bool {
    tokio::select! {
        _ = stop.cancelled() => false,
        result = tx.send(Ok(event)) => result.is_ok(),
    }
}

// Recent history is bounded independently from active runs and the selected sessions.
// Include previously active runs once more to deliver a terminal update after eviction.
async fn stream_runs(
    pool: &sqlx::SqlitePool,
    agent: &str,
    sessions: &str,
    versions: &mut HashMap<String, (i64, u64)>,
) -> Result<Vec<(String, i64)>> {
    let rows: Vec<(String, i64, bool)> = sqlx::query_as(
        "WITH recent AS (
            SELECT rowid FROM local_runs r WHERE agent_id=?1
            AND NOT EXISTS (SELECT 1 FROM group_agent_sessions g WHERE g.session_id=r.session_id)
            ORDER BY rowid DESC LIMIT 20
        ), selected AS (
            SELECT rowid FROM recent
            UNION SELECT rowid FROM local_runs WHERE agent_id=?1 AND json_extract(snapshot,'$.state') NOT IN ('completed','failed','cancelled')
            UNION SELECT max(rowid) FROM local_runs WHERE agent_id=?1 AND session_id IN (SELECT value FROM json_each(?2)) GROUP BY session_id
        )
        SELECT id,version,rowid IN (SELECT rowid FROM selected) FROM local_runs r
        WHERE agent_id=?1 AND (rowid IN (SELECT rowid FROM selected) OR id IN (SELECT value FROM json_each(?3)))
        AND NOT EXISTS (SELECT 1 FROM group_agent_sessions g WHERE g.session_id=r.session_id)
        ORDER BY rowid"
    ).bind(agent).bind(sessions).bind(serde_json::to_string(&versions.keys().collect::<Vec<_>>())?)
        .fetch_all(pool).await?;
    let mut keep = std::collections::HashSet::new();
    let mut changes = Vec::new();
    for (id, version, selected) in rows {
        if selected {
            keep.insert(id.clone());
        }
        if versions
            .get(&id)
            .is_none_or(|previous| previous.0 != version)
        {
            changes.push((id, version));
        }
    }
    versions.retain(|id, _| keep.contains(id));
    Ok(changes)
}

async fn pending_actions(s: &WebState, state: &crate::workflow::Snapshot) -> Result<Value> {
    let pool = &s.local.store.pool;
    let projects = s.local.projects()?;
    let mut items = Vec::new();
    type PendingRun = (
        String,
        String,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
    );
    let runs: Vec<PendingRun> = sqlx::query_as(
        "SELECT r.id,r.session_id,r.agent_id,CASE WHEN json_extract(e.payload,'$.event.approval_required')=0
                THEN 'waiting_input' ELSE 'waiting_approval' END,
            COALESCE(json_extract(r.snapshot,'$.working_directory'),''),
            json_extract(l.chat_context,'$.spec_id'),l.task_id,
            json_extract(e.payload,'$.event.interaction_id'),json_extract(e.payload,'$.event.created_at'),
            json_extract(l.instructions,'$.project_id')
         FROM local_runs r JOIN local_sessions l ON l.id=r.session_id
         JOIN local_events e ON e.run_id=r.id AND json_extract(e.payload,'$.event.type')='interaction'
         WHERE json_extract(r.snapshot,'$.state') IN ('waiting_input','waiting_approval')
         AND COALESCE(json_extract(r.snapshot,'$.cancel_requested'),0)=0
         AND e.sequence>COALESCE((SELECT max(sequence) FROM local_events
             WHERE run_id=r.id AND json_extract(payload,'$.event.type')='state'
             AND json_extract(payload,'$.event.state')='running'),0)
         AND NOT EXISTS(SELECT 1 FROM local_commands c WHERE c.run_id=r.id
             AND json_extract(c.ack,'$.interactionId')=json_extract(e.payload,'$.event.interaction_id'))
         ORDER BY r.rowid,e.sequence"
    ).fetch_all(pool).await?;
    for (run, session, agent, status, directory, spec, task, interaction, since, project) in runs {
        let Some(interaction) = interaction else {
            continue;
        };
        let project = projects.iter().find(|p| Some(&p.id) == project.as_ref());
        items.push(json!({"id":interaction,"kind":status,"run_id":run,"session_id":session,"agent":agent,
            "directory":directory,"project":project.map(|p| &p.name),"spec_id":spec,"task_id":task,"since":since}));
    }
    let routes: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT r.message_id,m.requirement_id,json_extract(r.action,'$.agent_id'),r.updated_at
         FROM group_message_routes r JOIN group_messages m ON m.id=r.message_id
         WHERE r.status='awaiting_confirmation'",
    )
    .fetch_all(pool)
    .await?;
    for (id, requirement, agent, since) in routes {
        let Some(project) = projects
            .iter()
            .find(|p| p.requirements.iter().any(|r| r.id == requirement))
        else {
            continue;
        };
        items.push(json!({"id":id,"kind":"group_confirmation","agent":agent,"requirement_id":requirement,
            "project":project.name,"directory":project.preferred_directory.as_ref().or(project.directories.first()),"since":since}));
    }
    for spec in &state.specs {
        if spec.paused || !s.workflow.ready_for_next_phase(spec) {
            continue;
        }
        let project = projects.iter().find(|p| p.id == spec.project_id);
        let since = std::fs::metadata(s.workflow.spec_dir(spec).join(".spec-state.json"))
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis());
        items.push(json!({"id":spec.id,"kind":"spec_review","agent":spec.agent_id,"spec_id":spec.id,
            "requirement_id":spec.requirement_id,"title":spec.title,"project":project.map(|p| &p.name),
            "directory":project.and_then(|p| p.preferred_directory.as_ref().or(p.directories.first())),"since":since}));
    }
    Ok(json!(items))
}

async fn state_events(
    State(s): State<WebState>,
    Query(query): Query<EventsQuery>,
) -> impl IntoResponse {
    let (tx, rx) = tokio::sync::mpsc::channel::<std::result::Result<Event, Infallible>>(64);

    let shared = query.client_id.is_some();
    // 1. Global state stream (agents, roles, projects, spec-index, task-index, chat-mentions)
    {
        let s = s.clone();
        let tx = tx.clone();
        let mut local_rx = s.local.subscribe();
        let mut workflow_rx = s.workflow.subscribe();
        tokio::spawn(async move {
            let mut previous = HashMap::new();
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = s.stop.cancelled() => break,
                    _ = tx.closed() => break,
                    _ = interval.tick() => {}
                    Ok(()) = local_rx.changed() => {}
                    Ok(()) = workflow_rx.changed() => {}
                }
                let agents = match agent_views(&s.local) {
                    Ok(agents) => json!({"agents": agents}),
                    Err(error) => json!({"error": format!("{error:#}")}),
                };
                let state = s.workflow.snapshot().await;
                let event_error = |error: anyhow::Error| json!({"error":format!("{error:#}")});
                let specs = spec_index(&s, &state).await.unwrap_or_else(event_error);
                let mentions = mention_index(&s, &state).await.unwrap_or_else(event_error);
                let managed_workspace_root = s.local.projects_workspace_root();
                let projects = match s.local.projects() {
                    Ok(projects) => json!({
                        "projects": projects,
                        "managed_workspace_root": managed_workspace_root
                    }),
                    Err(error) => json!({"error": format!("{error:#}")}),
                };
                if shared {
                    let value = pending_actions(&s, &state).await.unwrap_or_else(event_error).to_string();
                    if previous.get("pending-actions") != Some(&value) {
                        let event = Event::default().event("pending-actions").data(value.clone());
                        if !send_sse_event(&s.stop, &tx, event).await { return; }
                        previous.insert("pending-actions", value);
                    }
                }
                for (name, value) in [
                    ("agents", agents),
                    ("roles", json!({"settings":state.settings})),
                    ("projects", projects),
                    ("spec-index", specs),
                    ("task-index", task_index(&state)),
                    ("chat-mentions", mentions),
                ] {
                    let value = value.to_string();
                    if previous.get(name) == Some(&value) {
                        continue;
                    }
                    let event = Event::default().event(name).data(value.clone());
                    if !send_sse_event(&s.stop, &tx, event).await {
                        return;
                    }
                    previous.insert(name, value);
                }
            }
        });
    }

    if let Some(client_id) = query.client_id.filter(|id| !id.trim().is_empty()) {
        let sub_rx = s.sse_hub.subscribe_client(&client_id);

        // Cleanup client registration when SSE stream closes
        {
            let hub = s.sse_hub.clone();
            let stop = s.stop.clone();
            let tx_watch = tx.clone();
            let cid = client_id.clone();
            let stream = sub_rx.clone();
            tokio::spawn(async move {
                tokio::select! {
                    _ = stop.cancelled() => {}
                    _ = tx_watch.closed() => {}
                }
                hub.remove_client(&cid, &stream);
            });
        }

        // 2. Subscribed Agents stream (high-frequency run deltas & session deletions)
        {
            let s = s.clone();
            let tx = tx.clone();
            let mut local_rx = s.local.subscribe();
            let mut sub = sub_rx.clone();
            tokio::spawn(async move {
                let mut versions = HashMap::<String, HashMap<String, (i64, u64)>>::new();
                let mut deleted_cursors = HashMap::<String, i64>::new();
                let mut interval = tokio::time::interval(Duration::from_secs(5));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    let subscription = sub.borrow().clone();
                    let agents = subscription.agents;
                    let sessions = serde_json::to_string(&subscription.sessions).unwrap_or_default();
                    versions.retain(|agent, _| agents.contains(agent));
                    deleted_cursors.retain(|agent, _| agents.contains(agent));
                    for name in &agents {
                        let deleted_cursor = deleted_cursors.entry(name.clone()).or_insert(0);
                        let agent_versions = versions.entry(name.clone()).or_default();
                        let res: Result<()> = async {
                            let deleted: Vec<(i64, String)> = sqlx::query_as(
                                "SELECT rowid,session_id FROM local_session_deletions
                                 WHERE agent_id=? AND rowid>? ORDER BY rowid LIMIT 128",
                            )
                            .bind(name)
                            .bind(*deleted_cursor)
                            .fetch_all(&s.local.store.pool)
                            .await?;
                            if let Some((last, _)) = deleted.last() {
                                *deleted_cursor = *last;
                                let ids: Vec<_> = deleted.iter().map(|(_, id)| id).collect();
                                let event = Event::default()
                                    .event("agent_sessions_deleted")
                                    .json_data(json!({ "agent": name, "ids": ids }))?;
                                if !send_sse_event(&s.stop, &tx, event).await {
                                    return Ok(());
                                }
                            }
                            let rows = stream_runs(&s.local.store.pool, name, &sessions, agent_versions).await?;
                            for (id, version) in rows {
                                let previous = agent_versions.get(&id).copied();
                                if previous.is_some_and(|v| v.0 == version) {
                                    continue;
                                }
                                let record = match s.local.get(&id, previous.map_or(0, |v| v.1)).await {
                                    Ok(record) => record,
                                    Err(error) if error.to_string() == "run not found" => continue,
                                    Err(error) => return Err(error),
                                };
                                let event = Event::default()
                                    .event("agent_update")
                                    .json_data(json!({ "agent": name, "record": record }))?;
                                if !send_sse_event(&s.stop, &tx, event).await {
                                    return Ok(());
                                }
                                agent_versions.insert(
                                    id,
                                    (record.version.parse()?, record.run.last_sequence),
                                );
                            }
                            Ok(())
                        }
                        .await;
                        if let Err(error) = res {
                            let event = Event::default().event("agent_stream_error").data(
                                json!({ "agent": name, "error": format!("{error:#}") }).to_string(),
                            );
                            if !send_sse_event(&s.stop, &tx, event).await {
                                return;
                            }
                        }
                    }
                    tokio::select! {
                        _ = s.stop.cancelled() => break,
                        _ = tx.closed() => break,
                        _ = interval.tick() => {}
                        Ok(()) = local_rx.changed() => {}
                        Ok(()) = sub.changed() => {}
                    }
                }
            });
        }

        // 3. Subscribed Session Inboxes stream
        {
            let s = s.clone();
            let tx = tx.clone();
            let mut local_rx = s.local.subscribe();
            let mut workflow_rx = s.workflow.subscribe();
            let mut sub = sub_rx.clone();
            tokio::spawn(async move {
                let mut previous = HashMap::<String, String>::new();
                let mut interval = tokio::time::interval(Duration::from_secs(5));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    let sessions = sub.borrow().sessions.clone();
                    previous.retain(|sid, _| sessions.contains(sid));
                    for sid in &sessions {
                        let (event_name, payload) = match s.local.inbox_list(sid).await {
                            Ok(snapshot) => (
                                "session_inbox",
                                json!({ "session_id": sid, "snapshot": snapshot }).to_string(),
                            ),
                            Err(error) => (
                                "session_inbox_error",
                                json!({ "session_id": sid, "error": error.to_string() })
                                    .to_string(),
                            ),
                        };
                        let key = format!("{event_name}:{payload}");
                        if previous.get(sid) == Some(&key) {
                            continue;
                        }
                        let event = Event::default().event(event_name).data(payload);
                        if !send_sse_event(&s.stop, &tx, event).await {
                            return;
                        }
                        previous.insert(sid.clone(), key);
                    }
                    tokio::select! {
                        _ = s.stop.cancelled() => break,
                        _ = tx.closed() => break,
                        _ = interval.tick() => {}
                        Ok(()) = local_rx.changed() => {}
                        Ok(()) = workflow_rx.changed() => {}
                        Ok(()) = sub.changed() => {}
                    }
                }
            });
        }

        // 4. Subscribed Specs & Group Chats stream
        {
            let s = s.clone();
            let tx = tx.clone();
            let mut local_rx = s.local.subscribe();
            let mut workflow_rx = s.workflow.subscribe();
            let mut sub = sub_rx;
            tokio::spawn(async move {
                let mut prev_specs = HashMap::<String, String>::new();
                let mut prev_groups = HashMap::<String, String>::new();
                let mut interval = tokio::time::interval(Duration::from_secs(1));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    let (specs, groups) = {
                        let current = sub.borrow();
                        (current.specs.clone(), current.groups.clone())
                    };
                    prev_specs.retain(|id, _| specs.contains(id));
                    prev_groups.retain(|id, _| groups.contains(id));

                    for spec_id in &specs {
                        let (event_name, payload) = match spec_revision_value(&s, spec_id).await {
                            Ok(value) => (
                                "spec_revision",
                                json!({ "spec_id": spec_id, "revision": value["revision"] })
                                    .to_string(),
                            ),
                            Err(error) => (
                                "spec_error",
                                json!({ "spec_id": spec_id, "error": error.to_string() })
                                    .to_string(),
                            ),
                        };
                        let key = format!("{event_name}:{payload}");
                        if prev_specs.get(spec_id) != Some(&key) {
                            let event = Event::default().event(event_name).data(payload);
                            if !send_sse_event(&s.stop, &tx, event).await {
                                return;
                            }
                            prev_specs.insert(spec_id.clone(), key);
                        }
                    }

                    for req_id in &groups {
                        let (event_name, payload) = match group_revision_value(&s, req_id).await {
                            Ok(value) => (
                                "group_revision",
                                json!({ "requirement_id": req_id, "revision": value["revision"] })
                                    .to_string(),
                            ),
                            Err(error) => (
                                "group_error",
                                json!({ "requirement_id": req_id, "error": error.to_string() })
                                    .to_string(),
                            ),
                        };
                        let key = format!("{event_name}:{payload}");
                        if prev_groups.get(req_id) != Some(&key) {
                            let event = Event::default().event(event_name).data(payload);
                            if !send_sse_event(&s.stop, &tx, event).await {
                                return;
                            }
                            prev_groups.insert(req_id.clone(), key);
                        }
                    }

                    tokio::select! {
                        _ = s.stop.cancelled() => break,
                        _ = tx.closed() => break,
                        _ = interval.tick() => {}
                        Ok(()) = local_rx.changed() => {}
                        Ok(()) = workflow_rx.changed() => {}
                        Ok(()) = sub.changed() => {}
                    }
                }
            });
        }
    }

    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
}
async fn events(State(s): State<WebState>, Path(name): Path<String>) -> impl IntoResponse {
    let (tx, rx) = tokio::sync::mpsc::channel::<std::result::Result<Event, Infallible>>(8);
    let mut local_rx = s.local.subscribe();
    tokio::spawn(async move {
        let mut versions = HashMap::<String, (i64, u64)>::new();
        let mut deleted_cursor = 0i64;
        let mut interval = tokio::time::interval(Duration::from_secs(5));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = s.stop.cancelled() => break,
                _ = tx.closed() => break,
                _ = interval.tick() => {}
                Ok(()) = local_rx.changed() => {}
            }
            let result: Result<()> = async {
                let deleted: Vec<(i64, String)> = sqlx::query_as(
                    "SELECT rowid,session_id FROM local_session_deletions
                     WHERE agent_id=? AND rowid>? ORDER BY rowid LIMIT 128",
                ).bind(&name).bind(deleted_cursor).fetch_all(&s.local.store.pool).await?;
                if let Some((last, _)) = deleted.last() {
                    deleted_cursor = *last;
                    let ids: Vec<_> = deleted.iter().map(|(_, id)| id).collect();
                    let event = Event::default().event("sessions_deleted").json_data(ids)?;
                    tokio::select! { _ = s.stop.cancelled() => return Ok(()), result = tx.send(Ok(event)) => { result?; } }
                }
                let rows = stream_runs(&s.local.store.pool, &name, "[]", &mut versions).await?;
                for (id, version) in rows {
                    let previous = versions.get(&id).copied();
                    if previous.is_some_and(|v| v.0 == version) { continue; }
                    let record = match s.local.get(&id, previous.map_or(0,|v| v.1)).await {
                        Ok(record) => record,
                        Err(error) if error.to_string() == "run not found" => continue,
                        Err(error) => return Err(error),
                    };
                    let event = Event::default().event("update").json_data(&record)?;
                    tokio::select! { _ = s.stop.cancelled() => return Ok(()), result = tx.send(Ok(event)) => { result?; } }
                    versions.insert(id, (record.version.parse()?, record.run.last_sequence));
                }
                Ok(())
            }.await;
            if let Err(error) = result {
                let _ = tx.try_send(Ok(Event::default()
                    .event("stream_error")
                    .data(format!("{error:#}"))));
                break;
            }
        }
    });
    Sse::new(ReceiverStream::new(rx)).keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
}
async fn asset(request: Request) -> Response {
    if request.uri().path().starts_with("/api/") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({"error":"API route not found"})),
        )
            .into_response();
    }
    if request.method() != axum::http::Method::GET && request.method() != axum::http::Method::HEAD {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let path = if request.uri().path() == "/" {
        "/index.html"
    } else {
        request.uri().path()
    };
    match CONSOLE_ASSETS.iter().find(|(name, _, _)| *name == path) {
        Some((_, mime, bytes)) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, mime.parse().unwrap());
            (headers, Body::from(*bytes)).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
