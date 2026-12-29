//! Dual-version ACP client helpers (preferring v2 via official SDK, supporting v1).
use super::{
    config::ConfigOverrides,
    protocol::{
        BackgroundStatus, CLIENT_NAME, CLIENT_VERSION, ForegroundState, ManagedSlot,
        ManagedTransport, NegotiatedInit, NormalizedUsage, v1_content_to_v2, v1_mcp_to_v2,
        v1_stop_reason_label, v1_value_to_v2, v2_configs_to_v1, v2_stop_reason_label,
        v2_stop_reason_to_v1,
    },
};
use agent_client_protocol::{
    Agent, Client, Error,
    schema::ProtocolVersion,
    v1::{ConnectionTo as V1Connection, schema::*},
    v2::{ConnectionTo as V2Connection, InitializeOutcome, schema as v2s},
};
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

/// Deliberately contains no derived Debug implementation: env may include
/// API credentials and the scoped Rein execution token.
#[derive(Clone)]
pub struct Launch {
    pub command: PathBuf,
    pub args: Vec<String>,
    pub mcp_servers: Vec<McpServer>,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
    pub startup_timeout: Duration,
    pub cancel_grace: Duration,
    pub turn_timeout: Duration,
}

impl Launch {
    pub(crate) fn v2_initialize_request(&self) -> v2s::InitializeRequest {
        let mut req = v2s::InitializeRequest::new(
            ProtocolVersion::V2,
            v2s::Implementation::new(CLIENT_NAME, CLIENT_VERSION),
        );
        // Test hook to exercise the SDK's non-reusable fallback path (2nd transport factory call).
        if self.env.contains_key(std::ffi::OsStr::new("REIN_TEST_FORCE_V2_FALLBACK")) {
            let mut meta = v2s::Meta::new();
            meta.insert("reinFallbackTest".into(), serde_json::json!(true));
            let term = v2s::TerminalAuthCapabilities::new().meta(meta);
            let auth = v2s::ClientAuthCapabilities::new().terminal(term);
            req = req.capabilities(v2s::ClientCapabilities::new().auth(auth));
        }
        req
    }

    pub(crate) fn v1_initialize_request(&self) -> InitializeRequest {
        InitializeRequest::new(ProtocolVersion::V1)
            .client_info(Implementation::new(CLIENT_NAME, CLIENT_VERSION))
            .client_capabilities(ClientCapabilities::new().session(
                ClientSessionCapabilities::new().config_options(
                    SessionConfigOptionsCapabilities::new()
                        .boolean(BooleanConfigOptionCapabilities::new()),
                ),
            ))
    }
}

pub struct RunRequest {
    pub session: Option<SessionId>,
    pub prompt: Vec<ContentBlock>,
    pub additional_directories: Vec<PathBuf>,
    pub config: ConfigOverrides,
    pub required_mode: Option<String>,
    pub system_instructions: String,
    pub refresh_instructions: bool,
    pub rebuild_on_writer_conflict: bool,
    pub rebuild_context: Option<String>,
    pub baseline: Vec<SessionConfigOption>,
}

#[derive(Debug, Clone)]
pub struct TurnResult {
    pub protocol_version: u16,
    pub stop_reason: StopReason,
    pub stop_reason_label: String,
    pub message_id: Option<String>,
    pub usage: Option<NormalizedUsage>,
}

pub struct SteerRequest {
    pub generation: u64,
    pub prompt: Vec<ContentBlock>,
    pub reply: oneshot::Sender<Result<String>>,
}

#[derive(Clone)]
pub struct ProbeResult {
    pub initialized: NegotiatedInit,
    pub options: Vec<SessionConfigOption>,
    pub quota: Option<serde_json::Value>,
    pub quota_error: Option<String>,
    pub spawn_count: usize,
}

#[allow(clippy::large_enum_variant)]
pub enum Event {
    Initialized(NegotiatedInit),
    Session(SessionId),
    Config(Vec<SessionConfigOption>),
    Baseline(Vec<SessionConfigOption>),
    Recovery(String),
    PromptAccepted {
        message_id: String,
        steer: bool,
    },
    StateUpdate {
        foreground: ForegroundState,
        stop_reason: Option<String>,
        background: BackgroundStatus,
        usage: Option<NormalizedUsage>,
    },
    ReplayBoundary {
        replaying: bool,
    },
    AutonomousTurnStarted,
    QuotaSnapshot(serde_json::Value),
    Update(SessionNotification),
    ModeDrift,
    Permission {
        request: RequestPermissionRequest,
        reply: oneshot::Sender<RequestPermissionOutcome>,
    },
}

pub(crate) async fn emit(
    events: &mpsc::Sender<Event>,
    event: Event,
) -> agent_client_protocol::Result<()> {
    events.send(event).await.map_err(Error::into_internal_error)
}

/// One-shot entry point used by the transport contract tests.
pub async fn run(
    launch: Launch,
    request: RunRequest,
    events: mpsc::Sender<Event>,
    cancel: CancellationToken,
) -> Result<TurnResult> {
    let pool = super::pool::SessionPool::default();
    let result = pool
        .run(
            "standalone",
            "",
            launch,
            request,
            events,
            cancel,
            Duration::ZERO,
        )
        .await;
    pool.shutdown().await;
    result
}

#[derive(Clone)]
pub(crate) struct TurnCallbacks {
    pub events: mpsc::Sender<Event>,
    pub cancel: CancellationToken,
    pub session: SessionId,
    pub options: Arc<std::sync::Mutex<Vec<SessionConfigOption>>>,
    pub required_mode: Option<String>,
}

pub(crate) type CurrentTurn = Arc<std::sync::Mutex<Option<TurnCallbacks>>>;

#[derive(Clone, Debug)]
pub(crate) struct V2IdleSignal {
    pub stop_reason: StopReason,
    pub stop_reason_label: String,
    pub usage: Option<NormalizedUsage>,
}

#[derive(Clone)]
pub(crate) struct V2SessionShared {
    pub turn: CurrentTurn,
    pub session: Arc<std::sync::Mutex<Option<String>>>,
    pub replaying: Arc<AtomicBool>,
    pub replay_done: Arc<tokio::sync::Notify>,
    pub foreground: Arc<std::sync::Mutex<ForegroundState>>,
    pub background: Arc<std::sync::Mutex<BackgroundStatus>>,
    pub background_changed: Arc<tokio::sync::Notify>,
    pub idle_tx: watch::Sender<Option<V2IdleSignal>>,
    pub idle_rx: watch::Receiver<Option<V2IdleSignal>>,
    pub turn_active: Arc<AtomicBool>,
}

impl Default for V2SessionShared {
    fn default() -> Self {
        let (idle_tx, idle_rx) = watch::channel(None);
        Self {
            turn: CurrentTurn::default(),
            session: Default::default(),
            replaying: Arc::new(AtomicBool::new(false)),
            replay_done: Arc::new(tokio::sync::Notify::new()),
            foreground: Arc::new(std::sync::Mutex::new(ForegroundState::Idle)),
            background: Arc::new(std::sync::Mutex::new(BackgroundStatus::Unreported)),
            background_changed: Arc::new(tokio::sync::Notify::new()),
            idle_tx,
            idle_rx,
            turn_active: Arc::new(AtomicBool::new(false)),
        }
    }
}

pub(crate) struct LiveSession {
    pub id: SessionId,
    pub options: Arc<std::sync::Mutex<Vec<SessionConfigOption>>>,
    pub baseline: Vec<SessionConfigOption>,
    pub recovery: String,
    initial_context: Vec<ContentBlock>,
}

fn current_value(option: &SessionConfigOption) -> Option<SessionConfigOptionValue> {
    match &option.kind {
        SessionConfigKind::Select(select) => Some(SessionConfigOptionValue::value_id(
            select.current_value.clone(),
        )),
        SessionConfigKind::Boolean(boolean) => {
            Some(SessionConfigOptionValue::boolean(boolean.current_value))
        }
        _ => None,
    }
}

pub(crate) async fn open_session(
    connection: &V1Connection<Agent>,
    launch: &Launch,
    initialized: &InitializeResponse,
    request: &RunRequest,
) -> agent_client_protocol::Result<LiveSession> {
    let capabilities = &initialized.agent_capabilities;
    for server in &launch.mcp_servers {
        if matches!(server, McpServer::Http(_)) && !capabilities.mcp_capabilities.http
            || matches!(server, McpServer::Sse(_)) && !capabilities.mcp_capabilities.sse
        {
            return Err(Error::invalid_params()
                .data(serde_json::json!({"reason":"unsupported_mcp_transport"})));
        }
    }
    let roots = if capabilities
        .session_capabilities
        .additional_directories
        .is_some()
    {
        request.additional_directories.clone()
    } else {
        vec![]
    };
    let system_prompt = (capabilities.session_capabilities.system_prompt.is_some()
        && !request.system_instructions.is_empty())
    .then(|| {
        SystemPrompt::new(vec![ContentBlock::Text(TextContent::new(
            request.system_instructions.clone(),
        ))])
    });
    let mut recovery = String::from("new");
    let mut restored = None;
    if let Some(id) = &request.session {
        if capabilities.session_capabilities.resume.is_some() {
            let result = connection
                .send_request(
                    ResumeSessionRequest::new(id.clone(), launch.cwd.clone())
                        .additional_directories(roots.clone())
                        .mcp_servers(launch.mcp_servers.clone())
                        .system_prompt(system_prompt.clone()),
                )
                .block_task()
                .await;
            match result {
                Ok(response) => {
                    recovery = "resume".into();
                    restored = Some((
                        id.clone(),
                        response.config_options.unwrap_or_default(),
                    ));
                }
                Err(error)
                    if error.code
                        == agent_client_protocol::v1::schema::ErrorCode::ResourceNotFound => {}
                Err(error)
                    if error.code
                        == agent_client_protocol::v1::schema::ErrorCode::MethodNotFound
                        && capabilities.load_session => {}
                Err(error) => return Err(error),
            }
        }
        if restored.is_none() && capabilities.load_session {
            let result = connection
                .send_request(
                    LoadSessionRequest::new(id.clone(), launch.cwd.clone())
                        .additional_directories(roots.clone())
                        .mcp_servers(launch.mcp_servers.clone())
                        .system_prompt(system_prompt.clone()),
                )
                .block_task()
                .await;
            match result {
                Ok(response) => {
                    recovery = "load".into();
                    restored = Some((
                        id.clone(),
                        response.config_options.unwrap_or_default(),
                    ));
                }
                Err(error)
                    if error.code
                        == agent_client_protocol::v1::schema::ErrorCode::ResourceNotFound => {}
                Err(error) => return Err(error),
            }
        }
        if restored.is_none() {
            recovery = "rebuild".into();
        }
    }
    let existing = restored.is_some();
    let (id, options) = if let Some(restored) = restored {
        restored
    } else {
        if request.session.is_some() && request.rebuild_context.is_none() {
            return Err(Error::invalid_params()
                .data(serde_json::json!({"reason":"session_restore_unsupported"})));
        }
        let response = connection
            .send_request(
                NewSessionRequest::new(launch.cwd.clone())
                    .additional_directories(roots)
                    .mcp_servers(launch.mcp_servers.clone())
                    .system_prompt(system_prompt.clone()),
            )
            .block_task()
            .await?;
        (
            response.session_id,
            response.config_options.unwrap_or_default(),
        )
    };
    let mut initial_context = Vec::new();
    if (!existing || request.refresh_instructions)
        && system_prompt.is_none()
        && !request.system_instructions.is_empty()
    {
        initial_context.push(ContentBlock::Text(TextContent::new(
            request.system_instructions.clone(),
        )));
    }
    if !existing && let Some(context) = &request.rebuild_context {
        initial_context.push(ContentBlock::Text(TextContent::new(context.clone())));
        if recovery == "new" {
            recovery = "context_rebuild".into();
        }
    }
    let baseline = if existing && !request.baseline.is_empty() {
        request.baseline.clone()
    } else {
        options.clone()
    };
    Ok(LiveSession {
        id,
        baseline,
        options: Arc::new(std::sync::Mutex::new(options)),
        recovery,
        initial_context,
    })
}

// Only an explicit resume rejection permits recovery before the first prompt.
// A failed prompt may already have reached the Agent and must never be replayed.
fn is_writer_conflict(error: &Error, id: &SessionId, request: &RunRequest) -> bool {
    request.rebuild_on_writer_conflict
        && request.rebuild_context.is_some()
        && error.code == ErrorCode::InvalidRequest
        && error.data.as_ref().is_some_and(|data| {
            data["reason"] == "thread_active_writer" && data["threadId"].as_str() == Some(&id.0)
        })
}

pub(crate) async fn open_session_v2(
    connection: &V2Connection<Agent>,
    launch: &Launch,
    init: &NegotiatedInit,
    request: &RunRequest,
    shared: &V2SessionShared,
    events: &mpsc::Sender<Event>,
) -> agent_client_protocol::Result<LiveSession> {
    let mut mcp_servers = Vec::new();
    for server in &launch.mcp_servers {
        match server {
            McpServer::Http(_) if !init.supports_mcp_http => {
                return Err(Error::invalid_params()
                    .data(serde_json::json!({"reason":"unsupported_mcp_transport"})));
            }
            McpServer::Sse(_) => {
                return Err(Error::invalid_params()
                    .data(serde_json::json!({"reason":"unsupported_mcp_transport"})));
            }
            _ => {
                if let Some(mapped) = v1_mcp_to_v2(server) {
                    mcp_servers.push(mapped);
                }
            }
        }
    }
    let roots: Vec<v2s::AbsolutePath> = if init.supports_additional_dirs {
        request
            .additional_directories
            .iter()
            .cloned()
            .map(v2s::AbsolutePath::new)
            .collect()
    } else {
        vec![]
    };
    let system_prompt = (init.supports_system_prompt && !request.system_instructions.is_empty())
        .then(|| {
            v2s::SystemPrompt::new(vec![v2s::ContentBlock::Text(v2s::TextContent::new(
                request.system_instructions.clone(),
            ))])
        });
    let mut recovery = String::from("new");
    let mut restored = None;
    if let Some(id) = &request.session {
        *shared.session.lock().unwrap() = Some(id.to_string());
        let wants_replay = launch
            .env
            .contains_key(std::ffi::OsStr::new("REIN_TEST_V2_REPLAY_FROM_START"));
        let mut resume_req = v2s::ResumeSessionRequest::new(
            v2s::SessionId::new(id.to_string()),
            v2s::AbsolutePath::new(launch.cwd.clone()),
        )
        .additional_directories(roots.clone())
        .mcp_servers(mcp_servers.clone())
        .system_prompt(system_prompt.clone());
        if wants_replay {
            resume_req = resume_req.replay_from(v2s::ReplayFrom::Start(v2s::ReplayFromStart::new()));
            shared.replaying.store(true, Ordering::Release);
            let _ = emit(events, Event::ReplayBoundary { replaying: true }).await;
        }
        let result = connection.send_request(resume_req).block_task().await;
        match result {
            Ok(response) => {
                if wants_replay {
                    if shared.replaying.load(Ordering::Acquire) {
                        tokio::time::timeout(launch.startup_timeout, shared.replay_done.notified())
                            .await
                            .map_err(|_| Error::internal_error().data(serde_json::json!({"reason":"replay_complete_timeout"})))?;
                    }
                    let _ = emit(events, Event::ReplayBoundary { replaying: false }).await;
                }
                recovery = "resume".into();
                restored = Some((
                    id.clone(),
                    v2_configs_to_v1(&response.config_options),
                ));
            }
            Err(error)
                if error.code == ErrorCode::ResourceNotFound
                    || error.code == ErrorCode::MethodNotFound
                    || is_writer_conflict(&error, id, request) =>
            {
                shared.replaying.store(false, Ordering::Release);
                *shared.session.lock().unwrap() = None;
                recovery = "rebuild".into();
            }
            Err(error) => {
                shared.replaying.store(false, Ordering::Release);
                return Err(error);
            }
        }
    }
    let existing = restored.is_some();
    let (id, options) = if let Some(restored) = restored {
        restored
    } else {
        if request.session.is_some() && request.rebuild_context.is_none() {
            return Err(Error::invalid_params()
                .data(serde_json::json!({"reason":"session_restore_unsupported"})));
        }
        let response = connection
            .send_request(
                v2s::NewSessionRequest::new(v2s::AbsolutePath::new(launch.cwd.clone()))
                    .additional_directories(roots)
                    .mcp_servers(mcp_servers)
                    .system_prompt(system_prompt.clone()),
            )
            .block_task()
            .await?;
        (
            SessionId::new(response.session_id.to_string()),
            v2_configs_to_v1(&response.config_options),
        )
    };
    *shared.session.lock().unwrap() = Some(id.to_string());
    let mut initial_context = Vec::new();
    if (!existing || request.refresh_instructions)
        && system_prompt.is_none()
        && !request.system_instructions.is_empty()
    {
        initial_context.push(ContentBlock::Text(TextContent::new(
            request.system_instructions.clone(),
        )));
    }
    if !existing && let Some(context) = &request.rebuild_context {
        initial_context.push(ContentBlock::Text(TextContent::new(context.clone())));
        if recovery == "new" {
            recovery = "context_rebuild".into();
        }
    }
    let baseline = if existing && !request.baseline.is_empty() {
        request.baseline.clone()
    } else {
        options.clone()
    };
    Ok(LiveSession {
        id,
        baseline,
        options: Arc::new(std::sync::Mutex::new(options)),
        recovery,
        initial_context,
    })
}

fn baseline_value(
    baseline: &[SessionConfigOption],
    category: SessionConfigOptionCategory,
) -> Option<String> {
    baseline
        .iter()
        .find(|option| option.category.as_ref() == Some(&category))
        .and_then(current_value)
        .and_then(|value| value.as_value_id().map(ToString::to_string))
}

fn prepare_requested_config(
    options: &[SessionConfigOption],
    baseline: &[SessionConfigOption],
    mut requested: ConfigOverrides,
    required_mode: Option<&str>,
) -> agent_client_protocol::Result<ConfigOverrides> {
    if let Some(required) = required_mode {
        if requested
            .mode
            .as_ref()
            .is_some_and(|value| value != required)
        {
            return Err(Error::invalid_params()
                .data(serde_json::json!({"reason":"required_mode_conflict"})));
        }
        if let Some(option) = options
            .iter()
            .find(|option| option.category == Some(SessionConfigOptionCategory::Mode))
            && requested
                .options
                .get(&option.id.to_string())
                .is_some_and(|value| {
                    value != &SessionConfigOptionValue::value_id(required.to_owned())
                })
        {
            return Err(Error::invalid_params()
                .data(serde_json::json!({"reason":"required_mode_conflict"})));
        }
        requested.mode = Some(required.to_owned());
    }
    let baseline_model = baseline_value(baseline, SessionConfigOptionCategory::Model);
    if requested.model.is_none() {
        requested.model = baseline_model.clone();
    }
    if requested.thought_level.is_none() && requested.model == baseline_model {
        requested.thought_level =
            baseline_value(baseline, SessionConfigOptionCategory::ThoughtLevel);
    }
    if requested.mode.is_none() {
        if let Some(policy) = requested.permissions {
            requested.mode =
                crate::agents::permissions::native_mode_for_session_options(options, policy);
        }
        if requested.mode.is_none() {
            requested.mode = baseline_value(baseline, SessionConfigOptionCategory::Mode);
        }
    }
    if requested.permissions.is_some_and(|p| p != crate::agents::Permissions::FullAccess) {
        for option in options.iter().filter(|option| option.category == Some(SessionConfigOptionCategory::Mode)) {
            let value = requested.value_for(option).or_else(|| current_value(option));
            if value.as_ref().and_then(|v| v.as_value_id()).is_some_and(|id| crate::agents::permissions::bypass_mode(&id.to_string())) {
                return Err(Error::invalid_params().data(serde_json::json!({"reason":"unsafe_native_mode"})));
            }
        }
    }
    if required_mode.is_some() && !options.iter().any(|o| o.category == Some(SessionConfigOptionCategory::Mode)) {
        return Err(Error::invalid_params().data(serde_json::json!({"reason":"required_mode_unavailable"})));
    }
    Ok(requested)
}

fn verify_applied_config(
    options: &[SessionConfigOption],
    requested: &ConfigOverrides,
) -> agent_client_protocol::Result<()> {
    requested.validate_available(options).map_err(|error| {
        Error::invalid_params().data(serde_json::json!({"message":error.to_string()}))
    })?;
    for option in options {
        if let Some(wanted) = requested.value_for(option)
            && current_value(option).as_ref() != Some(&wanted)
        {
            return Err(Error::invalid_params().data(
                serde_json::json!({"reason":"configuration_not_applied","config_id":option.id}),
            ));
        }
    }
    Ok(())
}

pub(crate) async fn configure(
    connection: &V1Connection<Agent>,
    session: &mut LiveSession,
    requested: ConfigOverrides,
    required_mode: Option<&str>,
) -> agent_client_protocol::Result<Vec<SessionConfigOption>> {
    let mut options = session.options.lock().unwrap().clone();
    let requested = prepare_requested_config(&options, &session.baseline, requested, required_mode)?;
    let mut applied = std::collections::HashSet::new();
    loop {
        let Some((id, value)) = options
            .iter()
            .filter(|option| !applied.contains(&option.id.to_string()))
            .find_map(|option| {
                requested
                    .value_for(option)
                    .map(|value| (option.id.clone(), value))
            })
        else {
            break;
        };
        applied.insert(id.to_string());
        let current = options
            .iter()
            .find(|option| option.id == id)
            .and_then(current_value);
        if current.as_ref() == Some(&value) {
            continue;
        }
        let response = connection
            .send_request(SetSessionConfigOptionRequest::new(
                session.id.clone(),
                id,
                value,
            ))
            .block_task()
            .await?;
        options = response.config_options;
    }
    verify_applied_config(&options, &requested)?;
    *session.options.lock().unwrap() = options.clone();
    Ok(options)
}

pub(crate) async fn configure_v2(
    connection: &V2Connection<Agent>,
    session: &mut LiveSession,
    requested: ConfigOverrides,
    required_mode: Option<&str>,
) -> agent_client_protocol::Result<Vec<SessionConfigOption>> {
    let mut options = session.options.lock().unwrap().clone();
    let requested = prepare_requested_config(&options, &session.baseline, requested, required_mode)?;
    let mut applied = std::collections::HashSet::new();
    loop {
        let Some((id, value)) = options
            .iter()
            .filter(|option| !applied.contains(&option.id.to_string()))
            .find_map(|option| {
                requested
                    .value_for(option)
                    .map(|value| (option.id.clone(), value))
            })
        else {
            break;
        };
        applied.insert(id.to_string());
        let current = options
            .iter()
            .find(|option| option.id == id)
            .and_then(current_value);
        if current.as_ref() == Some(&value) {
            continue;
        }
        let v2_val = v1_value_to_v2(&value).ok_or_else(Error::invalid_params)?;
        let response = connection
            .send_request(v2s::SetSessionConfigOptionRequest::new(
                v2s::SessionId::new(session.id.to_string()),
                v2s::SessionConfigId::new(id.to_string()),
                v2_val,
            ))
            .block_task()
            .await?;
        options = v2_configs_to_v1(&response.config_options);
    }
    verify_applied_config(&options, &requested)?;
    *session.options.lock().unwrap() = options.clone();
    Ok(options)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_turn(
    connection: &V1Connection<Agent>,
    launch: &Launch,
    session: &mut LiveSession,
    request: RunRequest,
    events: &mpsc::Sender<Event>,
    cancel: CancellationToken,
    current: &CurrentTurn,
    shutdown: &CancellationToken,
) -> agent_client_protocol::Result<TurnResult> {
    let options = tokio::time::timeout(
        launch.startup_timeout,
        configure(
            connection,
            session,
            request.config,
            request.required_mode.as_deref(),
        ),
    )
    .await
    .map_err(Error::into_internal_error)??;
    emit(events, Event::Config(options.clone())).await?;
    if cancel.is_cancelled() {
        return Ok(TurnResult {
            protocol_version: 1,
            stop_reason: StopReason::Cancelled,
            stop_reason_label: "cancelled".into(),
            message_id: None,
            usage: None,
        });
    }
    *current.lock().unwrap() = Some(TurnCallbacks {
        events: events.clone(),
        cancel: cancel.clone(),
        session: session.id.clone(),
        options: session.options.clone(),
        required_mode: baseline_value(&options, SessionConfigOptionCategory::Mode),
    });
    let mut content = std::mem::take(&mut session.initial_context);
    content.extend(request.prompt);
    let prompt = connection
        .send_request(PromptRequest::new(session.id.clone(), content))
        .block_task();
    tokio::pin!(prompt);
    let result = tokio::select! {
        result = &mut prompt => result,
        _ = cancel.cancelled() => {
            connection.send_notification(CancelNotification::new(session.id.clone()))?;
            tokio::time::timeout(launch.cancel_grace,&mut prompt).await.map_err(Error::into_internal_error)?
        }
        _ = shutdown.cancelled() => {
            cancel.cancel();
            connection.send_notification(CancelNotification::new(session.id.clone()))?;
            tokio::time::timeout(launch.cancel_grace,&mut prompt).await.map_err(Error::into_internal_error)?
        }
        _ = tokio::time::sleep(launch.turn_timeout) => {
            cancel.cancel();
            connection.send_notification(CancelNotification::new(session.id.clone()))?;
            let _ = tokio::time::timeout(launch.cancel_grace,&mut prompt).await;
            Err(Error::internal_error().data(serde_json::json!({"reason":"turn_timeout"})))
        }
    };
    *current.lock().unwrap() = None;
    let response = result?;
    let usage = response.usage.as_ref().map(NormalizedUsage::from_v1);
    let label = v1_stop_reason_label(response.stop_reason);
    Ok(TurnResult {
        protocol_version: 1,
        stop_reason: response.stop_reason,
        stop_reason_label: label,
        message_id: None,
        usage,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_turn_v2(
    connection: &V2Connection<Agent>,
    launch: &Launch,
    session: &mut LiveSession,
    request: RunRequest,
    events: &mpsc::Sender<Event>,
    cancel: CancellationToken,
    shared: &V2SessionShared,
    steer_rx: &mut mpsc::Receiver<SteerRequest>,
    generation: u64,
    shutdown: &CancellationToken,
) -> agent_client_protocol::Result<TurnResult> {
    let options = tokio::time::timeout(
        launch.startup_timeout,
        configure_v2(
            connection,
            session,
            request.config,
            request.required_mode.as_deref(),
        ),
    )
    .await
    .map_err(Error::into_internal_error)??;
    emit(events, Event::Config(options.clone())).await?;
    if cancel.is_cancelled() {
        return Ok(TurnResult {
            protocol_version: 2,
            stop_reason: StopReason::Cancelled,
            stop_reason_label: "cancelled".into(),
            message_id: None,
            usage: None,
        });
    }
    // A resumed session or a state notification during configuration can
    // invalidate the admission decision made before the RPC.
    {
        let mut foreground = shared.foreground.lock().unwrap();
        if *foreground != ForegroundState::Idle || shared.replaying.load(Ordering::Acquire) {
            return Err(Error::internal_error().data(serde_json::json!({"reason":"foreground_not_idle"})));
        }
        let _ = shared.idle_tx.send(None);
        shared.turn_active.store(true, Ordering::Release);
        *foreground = ForegroundState::Running;
    }
    let mut idle_rx = shared.idle_rx.clone();
    let _ = idle_rx.borrow_and_update();
    *shared.turn.lock().unwrap() = Some(TurnCallbacks {
        events: events.clone(),
        cancel: cancel.clone(),
        session: session.id.clone(),
        options: session.options.clone(),
        required_mode: baseline_value(&options, SessionConfigOptionCategory::Mode),
    });

    let mut content = std::mem::take(&mut session.initial_context);
    content.extend(request.prompt);
    let v2_content: Vec<v2s::ContentBlock> =
        content.iter().filter_map(v1_content_to_v2).collect();
    let v2_sid = v2s::SessionId::new(session.id.to_string());

    let prompt_rpc = connection
        .send_request(v2s::PromptRequest::new(v2_sid.clone(), v2_content))
        .block_task();
    tokio::pin!(prompt_rpc);

    let turn_deadline = tokio::time::sleep(launch.turn_timeout);
    tokio::pin!(turn_deadline);

    let mut message_id: Option<String> = None;
    let mut prompt_done = false;
    let mut idle_signal: Option<V2IdleSignal> = None;
    let mut cancel_sent = false;
    let mut timed_out = false;
    let (steer_done_tx, mut steer_done_rx) =
        mpsc::unbounded_channel::<(agent_client_protocol::Result<String>, oneshot::Sender<Result<String>>)>();
    let mut in_flight_steers: usize = 0;

    loop {
        if prompt_done && idle_signal.is_some() && in_flight_steers == 0 {
            break;
        }
        // Check if idle already arrived before we parked
        if idle_signal.is_none()
            && let Some(sig) = idle_rx.borrow().clone()
        {
            idle_signal = Some(sig);
            if prompt_done && in_flight_steers == 0 {
                break;
            }
        }
        tokio::select! {
            biased;
            res = &mut prompt_rpc, if !prompt_done => {
                prompt_done = true;
                match res {
                    Ok(resp) => {
                        let mid = resp.message_id.to_string();
                        message_id = Some(mid.clone());
                        let _ = emit(events, Event::PromptAccepted { message_id: mid, steer: false }).await;
                    }
                    Err(err) => {
                        shared.turn_active.store(false, Ordering::Release);
                        *shared.turn.lock().unwrap() = None;
                        return Err(err);
                    }
                }
            }
            Some((steer_res, reply)) = steer_done_rx.recv(), if in_flight_steers > 0 => {
                in_flight_steers -= 1;
                match steer_res {
                    Ok(mid) => {
                        let _ = emit(events, Event::PromptAccepted { message_id: mid.clone(), steer: true }).await;
                        let _ = reply.send(Ok(mid));
                    }
                    Err(err) => {
                        let _ = reply.send(Err(anyhow::anyhow!("{err}")));
                    }
                }
            }
            changed = idle_rx.changed(), if idle_signal.is_none() => {
                if changed.is_err() {
                    break;
                }
                if let Some(sig) = idle_rx.borrow_and_update().clone() {
                    idle_signal = Some(sig);
                }
            }
            Some(steer) = steer_rx.recv() => {
                if steer.generation != generation || cancel_sent || idle_signal.is_some() || *shared.foreground.lock().unwrap() == ForegroundState::Idle {
                    let _ = steer.reply.send(Err(anyhow::anyhow!("foreground turn ended before Steer could be sent")));
                    continue;
                }
                let blocks: Vec<v2s::ContentBlock> =
                    steer.prompt.iter().filter_map(v1_content_to_v2).collect();
                let conn = connection.clone();
                let sid = v2_sid.clone();
                let done_tx = steer_done_tx.clone();
                in_flight_steers += 1;
                tokio::spawn(async move {
                    let res = conn
                        .send_request(v2s::PromptRequest::new(sid, blocks))
                        .block_task()
                        .await
                        .map(|resp| resp.message_id.to_string());
                    let _ = done_tx.send((res, steer.reply));
                });
            }
            _ = cancel.cancelled(), if !cancel_sent => {
                cancel_sent = true;
                let _ = connection.send_notification(v2s::CancelSessionNotification::new(v2_sid.clone()));
                turn_deadline.as_mut().reset(tokio::time::Instant::now() + launch.cancel_grace);
            }
            _ = shutdown.cancelled(), if !cancel_sent => {
                cancel_sent = true;
                cancel.cancel();
                let _ = connection.send_notification(v2s::CancelSessionNotification::new(v2_sid.clone()));
                turn_deadline.as_mut().reset(tokio::time::Instant::now() + launch.cancel_grace);
            }
            _ = &mut turn_deadline => {
                if !cancel_sent {
                    cancel_sent = true;
                    timed_out = true;
                    cancel.cancel();
                    let _ = connection.send_notification(v2s::CancelSessionNotification::new(v2_sid.clone()));
                    turn_deadline.as_mut().reset(tokio::time::Instant::now() + launch.cancel_grace);
                } else {
                    shared.turn_active.store(false, Ordering::Release);
                    *shared.turn.lock().unwrap() = None;
                    return Err(Error::internal_error().data(serde_json::json!({
                        "reason": if timed_out { "turn_timeout" } else { "cancel_timeout" }
                    })));
                }
            }
        }
    }

    shared.turn_active.store(false, Ordering::Release);
    *shared.turn.lock().unwrap() = None;
    if timed_out {
        return Err(Error::internal_error().data(serde_json::json!({"reason":"turn_timeout"})));
    }
    let sig = idle_signal.unwrap_or(V2IdleSignal {
        stop_reason: StopReason::EndTurn,
        stop_reason_label: "end_turn".into(),
        usage: None,
    });
    Ok(TurnResult {
        protocol_version: 2,
        stop_reason: sig.stop_reason,
        stop_reason_label: sig.stop_reason_label,
        message_id,
        usage: sig.usage,
    })
}

pub(crate) fn mode_valid(turn: &TurnCallbacks, options: &[SessionConfigOption]) -> bool {
    turn.required_mode.as_ref().is_none_or(|required| {
        options
            .iter()
            .find(|option| option.category == Some(SessionConfigOptionCategory::Mode))
            .and_then(current_value)
            == Some(SessionConfigOptionValue::value_id(required.clone()))
    })
}

pub(crate) fn v2_idle_from_update(idle: &v2s::IdleStateUpdate) -> V2IdleSignal {
    let stop_reason = v2_stop_reason_to_v1(idle.stop_reason.as_ref());
    let stop_reason_label =
        v2_stop_reason_label(idle.stop_reason.as_ref()).unwrap_or_else(|| "end_turn".into());
    let usage = idle
        .usage
        .as_deref()
        .map(NormalizedUsage::from_v2);
    V2IdleSignal {
        stop_reason,
        stop_reason_label,
        usage,
    }
}

struct V2ProbeClient {
    launch: Launch,
    slot: ManagedSlot,
    out: Arc<std::sync::Mutex<Option<ProbeResult>>>,
}

impl agent_client_protocol::ConnectTo<Agent> for V2ProbeClient {
    async fn connect_to(
        self,
        agent: impl agent_client_protocol::ConnectTo<Client>,
    ) -> agent_client_protocol::Result<()> {
        let Self { launch, slot, out } = self;
        Client
            .v2()
            .on_receive_request(
                async move |_: v2s::RequestPermissionRequest, responder, _| {
                    responder.respond(v2s::RequestPermissionResponse::new(
                        v2s::RequestPermissionOutcome::Cancelled(
                            v2s::CancelledPermissionOutcome::new(),
                        ),
                    ))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(agent, move |connection: V2Connection<Agent>| async move {
                let outcome = connection
                    .send_initialize(launch.v2_initialize_request())
                    .block_task()
                    .await?;
                let InitializeOutcome::Initialized(initialized) = outcome else {
                    return Err(Error::invalid_params()
                        .data(serde_json::json!({"reason":"unsupported_protocol_version"})));
                };
                let init = NegotiatedInit::from_v2(&initialized).map_err(|e| {
                    Error::internal_error().data(serde_json::json!({"message": format!("{e:#}")}))
                })?;
                slot.initialized(init.protocol_version);
                let (quota, quota_error) = if init.supports_quota {
                    match connection
                        .send_request(v2s::QuotaStatusRequest::new())
                        .block_task()
                        .await
                    {
                        Ok(q) => (serde_json::to_value(q).ok(), None),
                        Err(err) => (None, Some(err.to_string())),
                    }
                } else {
                    (None, None)
                };
                let mcp = launch.mcp_servers.iter().filter_map(v1_mcp_to_v2).collect::<Vec<_>>();
                let session = connection.send_request(
                    v2s::NewSessionRequest::new(v2s::AbsolutePath::new(launch.cwd.clone())).mcp_servers(mcp)
                ).block_task().await?;
                let options = v2_configs_to_v1(&session.config_options);
                if init.supports_close {
                    let _ = connection.send_request(v2s::CloseSessionRequest::new(session.session_id)).block_task().await;
                }
                *out.lock().unwrap() = Some(ProbeResult {
                    initialized: init,
                    options,
                    quota,
                    quota_error,
                    spawn_count: slot.spawn_count(),
                });
                Ok(())
            })
            .await
    }
}

struct V1ProbeClient {
    launch: Launch,
    slot: ManagedSlot,
    out: Arc<std::sync::Mutex<Option<ProbeResult>>>,
}

impl agent_client_protocol::ConnectTo<Agent> for V1ProbeClient {
    async fn connect_to(
        self,
        agent: impl agent_client_protocol::ConnectTo<Client>,
    ) -> agent_client_protocol::Result<()> {
        let Self { launch, slot, out } = self;
        Client
            .v1()
            .on_receive_request(
                async move |_: RequestPermissionRequest, responder, _| {
                    responder.respond(RequestPermissionResponse::new(
                        RequestPermissionOutcome::Cancelled,
                    ))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(agent, move |connection: V1Connection<Agent>| async move {
                let initialized = connection
                    .send_request(launch.v1_initialize_request())
                    .block_task()
                    .await?;
                if initialized.protocol_version != ProtocolVersion::V1 {
                    return Err(Error::invalid_params()
                        .data(serde_json::json!({"reason":"unsupported_protocol_version"})));
                }
                let init = NegotiatedInit::from_v1(&initialized).map_err(|e| {
                    Error::internal_error().data(serde_json::json!({"message": format!("{e:#}")}))
                })?;
                slot.initialized(init.protocol_version);
                let (quota, quota_error) = if init.supports_quota {
                    match connection
                        .send_request(QuotaStatusRequest::new())
                        .block_task()
                        .await
                    {
                        Ok(q) => (serde_json::to_value(q).ok(), None),
                        Err(err) => (None, Some(err.to_string())),
                    }
                } else {
                    (None, None)
                };
                let session = connection.send_request(
                    NewSessionRequest::new(launch.cwd.clone()).mcp_servers(launch.mcp_servers.clone())
                ).block_task().await?;
                let options = session.config_options.unwrap_or_default();
                if init.supports_close {
                    let _ = connection.send_request(CloseSessionRequest::new(session.session_id)).block_task().await;
                }
                *out.lock().unwrap() = Some(ProbeResult {
                    initialized: init,
                    options,
                    quota,
                    quota_error,
                    spawn_count: slot.spawn_count(),
                });
                Ok(())
            })
            .await
    }
}

/// Negotiate capabilities and session configuration without submitting a prompt.
/// Prefers ACP v2 via the official SDK dual-version connector and reuses the
/// connection when falling back to v1.
pub async fn probe(launch: Launch) -> Result<ProbeResult> {
    let slot = ManagedSlot::default();
    let result_box: Arc<std::sync::Mutex<Option<ProbeResult>>> =
        Arc::new(std::sync::Mutex::new(None));

    let v2_launch = launch.clone();
    let v2_slot = slot.clone();
    let v2_out = result_box.clone();

    let v1_launch = launch.clone();
    let v1_slot = slot.clone();
    let v1_out = result_box.clone();

    let transport_slot = slot.clone();
    let transport_launch = launch.clone();

    let connect_result = tokio::time::timeout(
        launch.startup_timeout,
        Client
            .protocol_connector()
            .with_v2(move || V2ProbeClient {
                launch: v2_launch.clone(),
                slot: v2_slot.clone(),
                out: v2_out.clone(),
            })
            .with_v1(move || V1ProbeClient {
                launch: v1_launch.clone(),
                slot: v1_slot.clone(),
                out: v1_out.clone(),
            })
            .connect_to(move || ManagedTransport {
                slot: transport_slot.clone(),
                launch: transport_launch.clone(),
            }),
    )
    .await;

    let shutdown = if matches!(connect_result, Ok(Ok(()))) {
        slot.shutdown(Duration::from_secs(5)).await
    } else {
        slot.force_shutdown().await
    };
    let stage = slot.probe_stage();
    connect_result.context("ACP capability probe timed out").and_then(|result| result.map_err(anyhow::Error::from))
        .with_context(|| stage)?;
    shutdown?;
    result_box
        .lock()
        .unwrap()
        .take()
        .context("ACP capability probe returned no result")
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        SessionConfigKind, SessionConfigSelect, SessionConfigSelectOption,
    };

    fn mode_option(current: &str, values: &[&str]) -> SessionConfigOption {
        SessionConfigOption::new(
            "mode",
            "Mode",
            SessionConfigKind::Select(SessionConfigSelect::new(
                current.to_owned(),
                values
                    .iter()
                    .map(|value| SessionConfigSelectOption::new((*value).to_owned(), *value))
                    .collect::<Vec<_>>(),
            )),
        )
        .category(SessionConfigOptionCategory::Mode)
    }

    #[test]
    fn prepare_requested_config_resolves_safe_mode_when_baseline_is_bypass() {
        let options = vec![mode_option(
            "agent-full-access",
            &["read-only", "workspace-write", "agent", "agent-full-access"],
        )];
        let requested = ConfigOverrides {
            permissions: Some(crate::agents::Permissions::AskForApproval),
            ..Default::default()
        };
        let prepared = prepare_requested_config(&options, &options, requested, None)
            .expect("should pick workspace-write instead of failing on unsafe baseline");
        assert_eq!(prepared.mode.as_deref(), Some("workspace-write"));
    }

    #[test]
    fn prepare_requested_config_still_rejects_when_only_bypass_mode_exists() {
        let options = vec![mode_option("agent-full-access", &["agent-full-access"])];
        let requested = ConfigOverrides {
            permissions: Some(crate::agents::Permissions::AskForApproval),
            ..Default::default()
        };
        let err = prepare_requested_config(&options, &options, requested, None).unwrap_err();
        assert_eq!(
            err.data.as_ref().and_then(|d| d["reason"].as_str()),
            Some("unsafe_native_mode")
        );
    }
}
