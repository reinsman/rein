//! Dual-version ACP (v2 + v1) normalization and process-group-safe transport slot.
use super::{client::Launch, process::Process};
use agent_client_protocol::{Agent, Client, ConnectTo, v1, v2};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, Notify};

pub const CLIENT_NAME: &str = "rein";
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Normalized `initialize` handshake outcome shared across v1 and v2.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NegotiatedInit {
    pub protocol_version: u16,
    pub raw: Value,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub supports_load: bool,
    pub supports_resume: bool,
    pub supports_close: bool,
    pub supports_options: bool,
    pub supports_system_prompt: bool,
    pub supports_additional_dirs: bool,
    pub supports_mcp_http: bool,
    pub supports_mcp_sse: bool,
    pub supports_quota: bool,
}

/// A capability snapshot is also stored in run history. Authentication payloads
/// can contain signed URLs, and vendor extensions can include private data.
fn public_initialize(mut response: Value) -> Value {
    if let Some(fields) = response.as_object_mut() {
        for name in ["authMethods", "authentication", "auth", "_meta"] {
            fields.remove(name);
        }
        if let Some(info) = fields.get_mut("agentInfo").and_then(Value::as_object_mut) {
            info.remove("_meta");
        }
        if let Some(info) = fields.get_mut("info").and_then(Value::as_object_mut) {
            info.remove("_meta");
        }
    }
    response
}

impl NegotiatedInit {
    pub fn from_v1(response: &v1::schema::InitializeResponse) -> Result<Self> {
        let caps = &response.agent_capabilities;
        let sc = &caps.session_capabilities;
        let raw = public_initialize(serde_json::to_value(response)?);
        Ok(Self {
            protocol_version: 1,
            raw,
            agent_name: response.agent_info.as_ref().map(|i| i.name.clone()),
            agent_version: response.agent_info.as_ref().map(|i| i.version.clone()),
            supports_load: caps.load_session,
            supports_resume: sc.resume.is_some(),
            supports_close: sc.close.is_some(),
            supports_options: sc.options.is_some(),
            supports_system_prompt: sc.system_prompt.is_some(),
            supports_additional_dirs: sc.additional_directories.is_some(),
            supports_mcp_http: caps.mcp_capabilities.http,
            supports_mcp_sse: caps.mcp_capabilities.sse,
            supports_quota: caps.quota.is_some(),
        })
    }

    pub fn from_v2(response: &v2::schema::InitializeResponse) -> Result<Self> {
        let caps = &response.capabilities;
        let sc = caps.session.as_ref();
        let mcp = sc.and_then(|s| s.mcp.as_ref());
        let mut raw = public_initialize(serde_json::to_value(response)?);
        if let Some(obj) = raw.as_object_mut() {
            obj.entry("protocolVersion".to_string())
                .or_insert_with(|| json!(2));
        }
        Ok(Self {
            protocol_version: 2,
            raw,
            agent_name: Some(response.info.name.clone()),
            agent_version: Some(response.info.version.clone()),
            supports_load: false,
            supports_resume: true,
            supports_close: true,
            supports_options: sc.and_then(|s| s.options.as_ref()).is_some(),
            supports_system_prompt: sc.and_then(|s| s.system_prompt.as_ref()).is_some(),
            supports_additional_dirs: sc.and_then(|s| s.additional_directories.as_ref()).is_some(),
            supports_mcp_http: mcp.and_then(|m| m.http.as_ref()).is_some(),
            supports_mcp_sse: false,
            supports_quota: caps.quota.is_some(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForegroundState {
    Running,
    RequiresAction,
    Idle,
    Unknown,
}

impl ForegroundState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::RequiresAction => "requires_action",
            Self::Idle => "idle",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum BackgroundStatus {
    #[default]
    Unreported,
    Empty,
    Active {
        items: Vec<Value>,
    },
    Anomalous {
        last_known: Vec<Value>,
        reason: String,
    },
}

impl BackgroundStatus {
    pub fn state_name(&self) -> &'static str {
        match self {
            Self::Unreported => "unreported",
            Self::Empty => "empty",
            Self::Active { .. } => "active",
            Self::Anomalous { .. } => "anomalous",
        }
    }

    pub fn blocks_idle_eviction(&self) -> bool {
        matches!(self, Self::Active { .. } | Self::Anomalous { .. })
    }

    pub fn items_json(&self) -> Option<String> {
        match self {
            Self::Active { items } => serde_json::to_string(items).ok(),
            Self::Anomalous { last_known, .. } => serde_json::to_string(last_known).ok(),
            Self::Empty => Some("[]".into()),
            Self::Unreported => None,
        }
    }

    /// Apply a v2 `state_update` background snapshot according to the Roadmap rules:
    /// - omitted/null while unreported -> Unreported
    /// - omitted/null while previously active -> Anomalous (preserves last_known)
    /// - explicit `[]` -> Empty
    /// - non-empty list -> Active
    pub fn apply_v2_snapshot(&mut self, snapshot: Option<&[v2::schema::BackgroundWork]>) {
        match snapshot {
            None => match self {
                Self::Active { items } => {
                    let last_known = std::mem::take(items);
                    *self = Self::Anomalous {
                        last_known,
                        reason: "background snapshot omitted after active background work".into(),
                    };
                }
                Self::Anomalous { .. } => {}
                Self::Unreported | Self::Empty => {}
            },
            Some([]) => {
                *self = Self::Empty;
            }
            Some(list) => {
                let items = list
                    .iter()
                    .filter_map(|item| serde_json::to_value(item).ok())
                    .collect();
                *self = Self::Active { items };
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NormalizedUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub thought_tokens: Option<u64>,
    pub cached_read_tokens: Option<u64>,
    pub cached_write_tokens: Option<u64>,
}

impl NormalizedUsage {
    pub fn from_v1(usage: &v1::schema::Usage) -> Self {
        Self {
            input_tokens: Some(usage.input_tokens),
            output_tokens: Some(usage.output_tokens),
            total_tokens: Some(usage.total_tokens),
            thought_tokens: usage.thought_tokens,
            cached_read_tokens: usage.cached_read_tokens,
            cached_write_tokens: usage.cached_write_tokens,
        }
    }

    pub fn from_v2(usage: &v2::schema::Usage) -> Self {
        Self {
            input_tokens: Some(usage.input_tokens),
            output_tokens: Some(usage.output_tokens),
            total_tokens: Some(usage.total_tokens),
            thought_tokens: usage.thought_tokens,
            cached_read_tokens: usage.cached_read_tokens,
            cached_write_tokens: usage.cached_write_tokens,
        }
    }
}

pub fn v2_config_to_v1(option: &v2::schema::SessionConfigOption) -> Option<v1::schema::SessionConfigOption> {
    let mut mapped = match &option.kind {
        v2::schema::SessionConfigKind::Select(select) => {
            let options = match &select.options {
                v2::schema::SessionConfigSelectOptions::Ungrouped(items) => {
                    v1::schema::SessionConfigSelectOptions::Ungrouped(
                        items
                            .iter()
                            .map(|item| {
                                v1::schema::SessionConfigSelectOption::new(
                                    item.value.to_string(),
                                    item.name.clone(),
                                )
                                .description(item.description.clone())
                            })
                            .collect(),
                    )
                }
                v2::schema::SessionConfigSelectOptions::Grouped(groups) => {
                    v1::schema::SessionConfigSelectOptions::Grouped(
                        groups
                            .iter()
                            .map(|group| {
                                v1::schema::SessionConfigSelectGroup::new(
                                    group.group_id.to_string(),
                                    group.name.clone(),
                                    group
                                        .options
                                        .iter()
                                        .map(|item| {
                                            v1::schema::SessionConfigSelectOption::new(
                                                item.value.to_string(),
                                                item.name.clone(),
                                            )
                                            .description(item.description.clone())
                                        })
                                        .collect(),
                                )
                            })
                            .collect(),
                    )
                }
                _ => return None,
            };
            v1::schema::SessionConfigOption::new(
                option.config_id.to_string(),
                option.name.clone(),
                v1::schema::SessionConfigKind::Select(v1::schema::SessionConfigSelect::new(
                    select.current_value.to_string(),
                    options,
                )),
            )
        }
        v2::schema::SessionConfigKind::Boolean(boolean) => v1::schema::SessionConfigOption::boolean(
            option.config_id.to_string(),
            option.name.clone(),
            boolean.current_value,
        ),
        _ => return None,
    };
    mapped = mapped.description(option.description.clone());
    if let Some(category) = &option.category {
        mapped = mapped.category(match category {
            v2::schema::SessionConfigOptionCategory::Model => {
                v1::schema::SessionConfigOptionCategory::Model
            }
            v2::schema::SessionConfigOptionCategory::ThoughtLevel => {
                v1::schema::SessionConfigOptionCategory::ThoughtLevel
            }
            v2::schema::SessionConfigOptionCategory::Mode => {
                v1::schema::SessionConfigOptionCategory::Mode
            }
            v2::schema::SessionConfigOptionCategory::Other(other) => {
                v1::schema::SessionConfigOptionCategory::Other(other.clone())
            }
            _ => v1::schema::SessionConfigOptionCategory::Other("other".into()),
        });
    }
    Some(mapped)
}

pub fn v2_configs_to_v1(options: &[v2::schema::SessionConfigOption]) -> Vec<v1::schema::SessionConfigOption> {
    options.iter().filter_map(v2_config_to_v1).collect()
}

pub fn v1_value_to_v2(
    value: &v1::schema::SessionConfigOptionValue,
) -> Option<v2::schema::SessionConfigOptionValue> {
    if let Some(id) = value.as_value_id() {
        return Some(v2::schema::SessionConfigOptionValue::Id {
            value: v2::schema::SessionConfigValueId::new(id.to_string()),
        });
    }
    if let Some(flag) = value.as_bool() {
        return Some(v2::schema::SessionConfigOptionValue::Boolean { value: flag });
    }
    None
}

pub fn v1_mcp_to_v2(server: &v1::schema::McpServer) -> Option<v2::schema::McpServer> {
    match server {
        v1::schema::McpServer::Stdio(s) => Some(v2::schema::McpServer::Stdio(
            v2::schema::McpServerStdio::new(s.name.clone(), s.command.clone())
                .args(s.args.clone())
                .env(
                    s.env
                        .iter()
                        .map(|e| v2::schema::EnvVariable::new(e.name.clone(), e.value.clone()))
                        .collect::<Vec<_>>(),
                ),
        )),
        v1::schema::McpServer::Http(h) => Some(v2::schema::McpServer::Http(
            v2::schema::McpServerHttp::new(h.name.clone(), h.url.clone()).headers(
                h.headers
                    .iter()
                    .map(|hdr| v2::schema::HttpHeader::new(hdr.name.clone(), hdr.value.clone()))
                    .collect::<Vec<_>>(),
            ),
        )),
        _ => None,
    }
}

pub fn v1_content_to_v2(block: &v1::schema::ContentBlock) -> Option<v2::schema::ContentBlock> {
    match block {
        v1::schema::ContentBlock::Text(text) => Some(v2::schema::ContentBlock::Text(
            v2::schema::TextContent::new(text.text.clone()),
        )),
        _ => serde_json::to_value(block)
            .ok()
            .and_then(|v| serde_json::from_value(v).ok()),
    }
}

pub fn v2_content_to_v1(block: &v2::schema::ContentBlock) -> Option<v1::schema::ContentBlock> {
    match block {
        v2::schema::ContentBlock::Text(text) => Some(v1::schema::ContentBlock::Text(
            v1::schema::TextContent::new(text.text.clone()),
        )),
        _ => serde_json::to_value(block)
            .ok()
            .and_then(|v| serde_json::from_value(v).ok()),
    }
}

pub fn v2_permission_to_v1(
    request: &v2::schema::RequestPermissionRequest,
) -> v1::schema::RequestPermissionRequest {
    let mut fields = v1::schema::ToolCallUpdateFields::new().title(request.title.clone());
    let mut call_id = String::from("v2-permission");
    if let Some(subject) = &request.subject {
        match subject {
            v2::schema::RequestPermissionSubject::ToolCall(tc) => {
                call_id = tc.tool_call.tool_call_id.to_string();
                if let agent_client_protocol::schema::MaybeUndefined::Value(raw) =
                    &tc.tool_call.raw_input
                {
                    fields = fields.raw_input(raw.clone());
                }
                if let agent_client_protocol::schema::MaybeUndefined::Value(kind) =
                    &tc.tool_call.kind
                    && let Ok(mapped_kind) = serde_json::to_value(kind)
                        .and_then(serde_json::from_value::<v1::schema::ToolKind>)
                {
                    fields = fields.kind(mapped_kind);
                }
                if let agent_client_protocol::schema::MaybeUndefined::Value(locs) =
                    &tc.tool_call.locations
                {
                    let mapped: Vec<_> = locs
                        .iter()
                        .filter_map(|l| {
                            serde_json::to_value(l)
                                .ok()
                                .and_then(|v| serde_json::from_value(v).ok())
                        })
                        .collect();
                    if !mapped.is_empty() {
                        fields = fields.locations(mapped);
                    }
                }
            }
            v2::schema::RequestPermissionSubject::Command(cmd) => {
                fields = fields.raw_input(json!({ "command": cmd.command }));
            }
            _ => {
                if let Ok(raw) = serde_json::to_value(subject) {
                    fields = fields.raw_input(raw);
                }
            }
        }
    }
    let options = request
        .options
        .iter()
        .map(|opt| {
            let kind = match opt.kind {
                v2::schema::PermissionOptionKind::AllowOnce => {
                    v1::schema::PermissionOptionKind::AllowOnce
                }
                v2::schema::PermissionOptionKind::AllowAlways => {
                    v1::schema::PermissionOptionKind::AllowAlways
                }
                v2::schema::PermissionOptionKind::RejectOnce => {
                    v1::schema::PermissionOptionKind::RejectOnce
                }
                v2::schema::PermissionOptionKind::RejectAlways => {
                    v1::schema::PermissionOptionKind::RejectAlways
                }
                _ => v1::schema::PermissionOptionKind::RejectOnce,
            };
            v1::schema::PermissionOption::new(
                opt.option_id.to_string(),
                opt.name.clone(),
                kind,
            )
        })
        .collect();
    let mut mapped = v1::schema::RequestPermissionRequest::new(
        request.session_id.to_string(),
        v1::schema::ToolCallUpdate::new(call_id, fields),
        options,
    );
    mapped.meta = request.meta.clone();
    mapped
}

pub fn v1_outcome_to_v2(
    outcome: v1::schema::RequestPermissionOutcome,
) -> v2::schema::RequestPermissionOutcome {
    match outcome {
        v1::schema::RequestPermissionOutcome::Selected(selected) => {
            v2::schema::RequestPermissionOutcome::Selected(
                v2::schema::SelectedPermissionOutcome::new(selected.option_id.to_string()),
            )
        }
        _ => v2::schema::RequestPermissionOutcome::Cancelled(
            v2::schema::CancelledPermissionOutcome::new(),
        ),
    }
}

pub fn v2_stop_reason_to_v1(reason: Option<&v2::schema::StopReason>) -> v1::schema::StopReason {
    match reason {
        Some(v2::schema::StopReason::EndTurn) | None => v1::schema::StopReason::EndTurn,
        Some(v2::schema::StopReason::MaxTokens) => v1::schema::StopReason::MaxTokens,
        Some(v2::schema::StopReason::MaxTurnRequests) => v1::schema::StopReason::MaxTurnRequests,
        Some(v2::schema::StopReason::Refusal) => v1::schema::StopReason::Refusal,
        Some(v2::schema::StopReason::Cancelled) => v1::schema::StopReason::Cancelled,
        Some(_) => v1::schema::StopReason::EndTurn,
    }
}

pub fn v2_stop_reason_label(reason: Option<&v2::schema::StopReason>) -> Option<String> {
    let reason = reason?;
    Some(match reason {
        v2::schema::StopReason::EndTurn => "end_turn".into(),
        v2::schema::StopReason::MaxTokens => "max_tokens".into(),
        v2::schema::StopReason::MaxTurnRequests => "max_turn_requests".into(),
        v2::schema::StopReason::Refusal => "refusal".into(),
        v2::schema::StopReason::Cancelled => "cancelled".into(),
        v2::schema::StopReason::Error(err) => {
            if let Some(inner) = &err.error {
                format!("error:{}", inner.message)
            } else {
                "error".into()
            }
        }
        other => serde_json::to_value(other)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "other".into()),
    })
}

pub fn v1_stop_reason_label(reason: v1::schema::StopReason) -> String {
    match reason {
        v1::schema::StopReason::EndTurn => "end_turn".into(),
        v1::schema::StopReason::MaxTokens => "max_tokens".into(),
        v1::schema::StopReason::MaxTurnRequests => "max_turn_requests".into(),
        v1::schema::StopReason::Refusal => "refusal".into(),
        v1::schema::StopReason::Cancelled => "cancelled".into(),
        _ => "other".into(),
    }
}

/// Map streaming content/tool/config/usage v2 `SessionUpdate` notifications into
/// the common `v1::schema::SessionNotification` wire shape used by Rein's event stream.
pub fn v2_update_to_v1(
    session_id: &v2::schema::SessionId,
    update: &v2::schema::SessionUpdate,
) -> Option<v1::schema::SessionNotification> {
    let sid = v1::schema::SessionId::new(session_id.to_string());
    let mapped = match update {
        v2::schema::SessionUpdate::AgentMessageChunk(chunk) => {
            let block = v2_content_to_v1(&chunk.content)?;
            v1::schema::SessionUpdate::AgentMessageChunk(v1::schema::ContentChunk::new(block).message_id(v1::schema::MessageId::new(chunk.message_id.to_string())))
        }
        v2::schema::SessionUpdate::AgentThoughtChunk(chunk) => {
            let block = v2_content_to_v1(&chunk.content)?;
            v1::schema::SessionUpdate::AgentThoughtChunk(v1::schema::ContentChunk::new(block).message_id(v1::schema::MessageId::new(chunk.message_id.to_string())))
        }
        v2::schema::SessionUpdate::ToolCallUpdate(tc) => {
            let v = serde_json::to_value(tc).ok()?;
            let mapped: v1::schema::ToolCallUpdate = serde_json::from_value(v).ok()?;
            v1::schema::SessionUpdate::ToolCallUpdate(mapped)
        }
        v2::schema::SessionUpdate::ToolCallContentChunk(chunk) => {
            let content_val = serde_json::to_value(&chunk.content).ok()?;
            let v1_content: v1::schema::ToolCallContent = serde_json::from_value(content_val).ok()?;
            let fields = v1::schema::ToolCallUpdateFields::new().content(vec![v1_content]);
            v1::schema::SessionUpdate::ToolCallUpdate(v1::schema::ToolCallUpdate::new(
                chunk.tool_call_id.to_string(),
                fields,
            ))
        }
        v2::schema::SessionUpdate::TerminalUpdate(tu) => {
            use base64::Engine as _;
            let tid = tu.terminal_id.to_string();
            let mut meta = v1::schema::Meta::new();
            let cwd = match &tu.cwd {
                agent_client_protocol::schema::MaybeUndefined::Value(p) => {
                    Some(AsRef::<std::path::Path>::as_ref(p).to_string_lossy().into_owned())
                }
                _ => None,
            };
            meta.insert(
                "terminal_info".into(),
                serde_json::json!({ "terminal_id": tid, "cwd": cwd }),
            );
            if let agent_client_protocol::schema::MaybeUndefined::Value(out) = &tu.output {
                let text = base64::engine::general_purpose::STANDARD
                    .decode(out.data.trim())
                    .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                    .unwrap_or_else(|_| out.data.clone());
                meta.insert(
                    "terminal_output_replace".into(),
                    serde_json::json!({ "terminal_id": tid, "data": text }),
                );
            }
            if let agent_client_protocol::schema::MaybeUndefined::Value(exit) = &tu.exit_status {
                meta.insert(
                    "terminal_exit".into(),
                    serde_json::json!({
                        "terminal_id": tid,
                        "exit_code": exit.exit_code,
                        "signal": exit.signal,
                    }),
                );
            }
            let mut fields = v1::schema::ToolCallUpdateFields::new();
            if let agent_client_protocol::schema::MaybeUndefined::Value(cmd) = &tu.command {
                fields = fields.title(cmd.clone());
            }
            v1::schema::SessionUpdate::ToolCallUpdate(
                v1::schema::ToolCallUpdate::new(tid, fields).meta(meta),
            )
        }
        v2::schema::SessionUpdate::TerminalOutputChunk(chunk) => {
            use base64::Engine as _;
            let tid = chunk.terminal_id.to_string();
            let text = base64::engine::general_purpose::STANDARD
                .decode(chunk.data.trim())
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_else(|_| chunk.data.clone());
            let mut meta = v1::schema::Meta::new();
            meta.insert(
                "terminal_output_delta".into(),
                serde_json::json!({ "terminal_id": tid, "data": text }),
            );
            v1::schema::SessionUpdate::ToolCallUpdate(
                v1::schema::ToolCallUpdate::new(tid, v1::schema::ToolCallUpdateFields::new())
                    .meta(meta),
            )
        }
        v2::schema::SessionUpdate::ConfigOptionUpdate(cfg) => {
            v1::schema::SessionUpdate::ConfigOptionUpdate(v1::schema::ConfigOptionUpdate::new(
                v2_configs_to_v1(&cfg.config_options),
            ))
        }
        v2::schema::SessionUpdate::UsageUpdate(usage) => {
            let used = match usage.used {
                agent_client_protocol::schema::MaybeUndefined::Value(v) => v,
                _ => return None,
            };
            let size = match usage.size {
                agent_client_protocol::schema::MaybeUndefined::Value(v) => v,
                _ => return None,
            };
            let mut u = v1::schema::UsageUpdate::new(used, size);
            if let agent_client_protocol::schema::MaybeUndefined::Value(cost) = &usage.cost {
                u = u.cost(v1::schema::Cost::new(cost.amount, cost.currency.clone()));
            }
            v1::schema::SessionUpdate::UsageUpdate(u)
        }
        _ => return None,
    };
    Some(v1::schema::SessionNotification::new(sid, mapped))
}

/// Owns a single ACP process slot for `Client.protocol_connector()`.
///
/// If the SDK re-invokes the transport factory when falling back from v2 to v1,
/// `spawn_replacing` synchronously shuts down and reaps the previous process
/// group BEFORE spawning the replacement process, preserving the single
/// capacity slot and preventing orphaned processes.
#[derive(Clone, Default)]
pub struct ManagedSlot {
    process: Arc<Mutex<Option<Process>>>,
    spawn_count: Arc<AtomicUsize>,
    probe_protocol: Arc<AtomicUsize>,
    replaced: Arc<Notify>,
}

impl ManagedSlot {
    pub(crate) fn initialized(&self, protocol: u16) {
        self.probe_protocol.store(protocol.into(), Ordering::Release);
    }

    pub(crate) fn probe_stage(&self) -> &'static str {
        match self.probe_protocol.load(Ordering::Acquire) {
            1 => "session_new:v1",
            2 => "session_new:v2",
            _ if self.spawn_count() > 0 => "initialize",
            _ => "command",
        }
    }

    pub fn spawn_count(&self) -> usize {
        self.spawn_count.load(Ordering::Acquire)
    }

    pub async fn spawn_replacing(
        &self,
        launch: &Launch,
    ) -> agent_client_protocol::Result<super::process::Transport> {
        let mut guard = self.process.lock().await;
        if let Some(mut previous) = guard.take() {
            previous.force_shutdown().await.map_err(|error| {
                agent_client_protocol::Error::internal_error()
                    .data(json!({ "message": format!("{error:#}") }))
            })?;
        }
        let (process, transport) =
            Process::spawn(&launch.command, &launch.args, &launch.cwd, &launch.env).map_err(
                |error| {
                    agent_client_protocol::Error::internal_error()
                        .data(json!({ "message": format!("{error:#}") }))
                },
            )?;
        *guard = Some(process);
        self.spawn_count.fetch_add(1, Ordering::AcqRel);
        self.replaced.notify_waiters();
        Ok(transport)
    }

    pub async fn wait_exit(&self) -> std::io::Result<std::process::ExitStatus> {
        loop {
            let status = {
                let mut guard = self.process.lock().await;
                if let Some(process) = guard.as_mut() {
                    process.try_wait()?
                } else {
                    None
                }
            };
            if let Some(status) = status {
                return Ok(status);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    pub async fn shutdown(&self, grace: Duration) -> Result<()> {
        let process = self.process.lock().await.take();
        if let Some(mut process) = process {
            process.shutdown(grace).await?;
        }
        Ok(())
    }

    pub async fn force_shutdown(&self) -> Result<()> {
        let process = self.process.lock().await.take();
        if let Some(mut process) = process {
            process.force_shutdown().await?;
        }
        Ok(())
    }
}

pub struct ManagedTransport {
    pub slot: ManagedSlot,
    pub launch: Launch,
}

impl ConnectTo<Client> for ManagedTransport {
    async fn connect_to(
        self,
        client: impl ConnectTo<Agent>,
    ) -> agent_client_protocol::Result<()> {
        let transport = self.slot.spawn_replacing(&self.launch).await?;
        ConnectTo::<Client>::connect_to(transport, client).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_snapshot_excludes_auth_urls_and_private_metadata() {
        let raw = public_initialize(json!({
            "protocolVersion":1,"agentCapabilities":{"loadSession":true},
            "authMethods":[{"url":"https://example.invalid/?token=fixture-secret"}],
            "_meta":{"secret":"fixture-secret"},"agentInfo":{"name":"fixture","_meta":{"token":"fixture-secret"}}
        }));
        assert_eq!(raw["agentCapabilities"]["loadSession"], true);
        assert_eq!(raw["agentInfo"]["name"], "fixture");
        assert!(!raw.to_string().contains("fixture-secret"));
    }

    #[test]
    fn v2_text_updates_preserve_protocol_message_ids() {
        use v2::schema::{ContentBlock, ContentChunk, MessageId, SessionUpdate, TextContent};
        let session = v2::schema::SessionId::new("session");
        let content = || ContentBlock::Text(TextContent::new("text"));
        let answer = SessionUpdate::AgentMessageChunk(ContentChunk::new(content(), MessageId::new("answer-id")));
        let thought = SessionUpdate::AgentThoughtChunk(ContentChunk::new(content(), MessageId::new("thought-id")));
        for (update, expected) in [(answer, "answer-id"), (thought, "thought-id")] {
            let mapped = v2_update_to_v1(&session, &update).unwrap();
            match mapped.update {
                v1::schema::SessionUpdate::AgentMessageChunk(chunk)
                | v1::schema::SessionUpdate::AgentThoughtChunk(chunk) => {
                    assert_eq!(chunk.message_id.unwrap().to_string(), expected);
                }
                _ => panic!("expected mapped text chunk"),
            }
        }
    }

    #[test]
    fn background_status_state_machine_handles_unreported_empty_active_and_omitted() {
        let mut bg = BackgroundStatus::Unreported;
        assert!(!bg.blocks_idle_eviction());
        bg.apply_v2_snapshot(None);
        assert_eq!(bg, BackgroundStatus::Unreported);

        bg.apply_v2_snapshot(Some(&[]));
        assert_eq!(bg, BackgroundStatus::Empty);
        assert!(!bg.blocks_idle_eviction());

        let work = vec![v2::schema::BackgroundWork::Terminal(
            v2::schema::BackgroundTerminal::new("term-1"),
        )];
        bg.apply_v2_snapshot(Some(&work));
        assert!(bg.blocks_idle_eviction());
        assert_eq!(bg.state_name(), "active");

        // Omitting background after active work must preserve last_known and mark anomalous
        bg.apply_v2_snapshot(None);
        assert!(bg.blocks_idle_eviction());
        assert_eq!(bg.state_name(), "anomalous");
        if let BackgroundStatus::Anomalous { last_known, .. } = &bg {
            assert_eq!(last_known.len(), 1);
        } else {
            panic!("expected anomalous");
        }

        // Explicit empty list clears anomaly
        bg.apply_v2_snapshot(Some(&[]));
        assert_eq!(bg, BackgroundStatus::Empty);
        assert!(!bg.blocks_idle_eviction());
    }

    #[test]
    fn v2_terminal_updates_decode_base64_output_and_exit_status() {
        use base64::Engine as _;
        let session = v2::schema::SessionId::new("session");
        let encoded = base64::engine::general_purpose::STANDARD.encode("hello world\n");

        let chunk = v2::schema::SessionUpdate::TerminalOutputChunk(
            v2::schema::TerminalOutputChunk::new("exec-1", encoded.clone()),
        );
        let mapped_chunk = v2_update_to_v1(&session, &chunk).expect("mapped chunk");
        match mapped_chunk.update {
            v1::schema::SessionUpdate::ToolCallUpdate(tc) => {
                assert_eq!(tc.tool_call_id.to_string(), "exec-1");
                let meta = tc.meta.expect("meta");
                assert_eq!(meta["terminal_output_delta"]["terminal_id"], "exec-1");
                assert_eq!(meta["terminal_output_delta"]["data"], "hello world\n");
            }
            _ => panic!("expected ToolCallUpdate"),
        }

        let update = v2::schema::SessionUpdate::TerminalUpdate(
            v2::schema::TerminalUpdate::new("exec-1")
                .output(v2::schema::TerminalOutput::new(encoded))
                .exit_status(v2::schema::TerminalExitStatus::new().exit_code(0)),
        );
        let mapped_update = v2_update_to_v1(&session, &update).expect("mapped update");
        match mapped_update.update {
            v1::schema::SessionUpdate::ToolCallUpdate(tc) => {
                assert_eq!(tc.tool_call_id.to_string(), "exec-1");
                let meta = tc.meta.expect("meta");
                assert_eq!(meta["terminal_output_replace"]["data"], "hello world\n");
                assert_eq!(meta["terminal_exit"]["exit_code"], 0);
            }
            _ => panic!("expected ToolCallUpdate"),
        }
    }
}
