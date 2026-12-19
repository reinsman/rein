use super::{config::ConfigOverrides, process::Process};
use agent_client_protocol::{
    Agent, Client, Error,
    schema::ProtocolVersion,
    v1::{ConnectionTo, schema::*},
};
use anyhow::{Context, Result};
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{mpsc, oneshot};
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

pub struct RunRequest {
    pub session: Option<SessionId>,
    pub prompt: Vec<ContentBlock>,
    pub additional_directories: Vec<PathBuf>,
    pub config: ConfigOverrides,
    pub required_mode: Option<String>,
    pub system_instructions: String,
    pub rebuild_context: Option<String>,
    pub baseline: Vec<SessionConfigOption>,
}

#[allow(clippy::large_enum_variant)]
pub enum Event {
    Initialized(InitializeResponse),
    Session(SessionId),
    Config(Vec<SessionConfigOption>),
    Baseline(Vec<SessionConfigOption>),
    Recovery(String),
    Update(SessionNotification),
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
) -> Result<PromptResponse> {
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

pub(crate) struct LiveSession {
    pub id: SessionId,
    pub options: Arc<std::sync::Mutex<Vec<SessionConfigOption>>>,
    pub baseline: Vec<SessionConfigOption>,
    pub legacy_mode: Option<SessionConfigOption>,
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

fn legacy_mode_option(
    modes: Option<SessionModeState>,
    options: &[SessionConfigOption],
) -> Option<SessionConfigOption> {
    if options
        .iter()
        .any(|option| option.category == Some(SessionConfigOptionCategory::Mode))
    {
        return None;
    }
    let modes = modes?;
    Some(
        SessionConfigOption::select(
            "mode",
            "Mode",
            modes.current_mode_id.to_string(),
            modes
                .available_modes
                .into_iter()
                .map(|mode| {
                    SessionConfigSelectOption::new(mode.id.to_string(), mode.name)
                        .description(mode.description)
                })
                .collect::<Vec<_>>(),
        )
        .category(SessionConfigOptionCategory::Mode),
    )
}

pub(crate) async fn open_session(
    connection: &ConnectionTo<Agent>,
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
                        response.modes,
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
                        response.modes,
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
    let (id, mut options, modes) = if let Some(restored) = restored {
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
            response.modes,
        )
    };
    let legacy_mode = legacy_mode_option(modes, &options);
    if let Some(option) = &legacy_mode {
        options.push(option.clone());
    }
    let mut initial_context = Vec::new();
    if !existing {
        if system_prompt.is_none() && !request.system_instructions.is_empty() {
            initial_context.push(ContentBlock::Text(TextContent::new(
                request.system_instructions.clone(),
            )));
        }
        if let Some(context) = &request.rebuild_context {
            initial_context.push(ContentBlock::Text(TextContent::new(context.clone())));
            if recovery == "new" {
                recovery = "context_rebuild".into();
            }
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
        legacy_mode,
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

pub(crate) async fn configure(
    connection: &ConnectionTo<Agent>,
    session: &mut LiveSession,
    mut requested: ConfigOverrides,
    required_mode: Option<&str>,
) -> agent_client_protocol::Result<Vec<SessionConfigOption>> {
    let mut options = session.options.lock().unwrap().clone();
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
    let baseline_model = baseline_value(&session.baseline, SessionConfigOptionCategory::Model);
    if requested.model.is_none() {
        requested.model = baseline_model.clone();
    }
    if requested.thought_level.is_none() && requested.model == baseline_model {
        requested.thought_level =
            baseline_value(&session.baseline, SessionConfigOptionCategory::ThoughtLevel);
    }
    if requested.mode.is_none() {
        requested.mode = baseline_value(&session.baseline, SessionConfigOptionCategory::Mode);
    }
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
        if let Some(legacy) = &mut session.legacy_mode
            && legacy.id == id
        {
            let mode = value
                .as_value_id()
                .context("mode requires a select value")
                .map_err(|_| Error::invalid_params())?;
            connection
                .send_request(SetSessionModeRequest::new(
                    session.id.clone(),
                    mode.to_string(),
                ))
                .block_task()
                .await?;
            if let SessionConfigKind::Select(select) = &mut legacy.kind {
                select.current_value = mode.clone();
            }
            if let Some(option) = options.iter_mut().find(|option| option.id == id) {
                *option = legacy.clone();
            }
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
        if let Some(legacy) = &session.legacy_mode
            && !options
                .iter()
                .any(|option| option.category == Some(SessionConfigOptionCategory::Mode))
        {
            options.push(legacy.clone());
        }
    }
    requested.validate_available(&options).map_err(|error| {
        Error::invalid_params().data(serde_json::json!({"message":error.to_string()}))
    })?;
    for option in &options {
        if let Some(wanted) = requested.value_for(option)
            && current_value(option).as_ref() != Some(&wanted)
        {
            return Err(Error::invalid_params().data(
                serde_json::json!({"reason":"configuration_not_applied","config_id":option.id}),
            ));
        }
    }
    *session.options.lock().unwrap() = options.clone();
    Ok(options)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_turn(
    connection: &ConnectionTo<Agent>,
    launch: &Launch,
    session: &mut LiveSession,
    request: RunRequest,
    events: &mpsc::Sender<Event>,
    cancel: CancellationToken,
    current: &CurrentTurn,
    shutdown: &CancellationToken,
) -> agent_client_protocol::Result<PromptResponse> {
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
    emit(events, Event::Config(options)).await?;
    if cancel.is_cancelled() {
        return Ok(PromptResponse::new(StopReason::Cancelled));
    }
    *current.lock().unwrap() = Some(TurnCallbacks {
        events: events.clone(),
        cancel: cancel.clone(),
        session: session.id.clone(),
        options: session.options.clone(),
        required_mode: request.required_mode,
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
    result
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
/// Negotiate capabilities and session configuration without submitting a prompt.
pub async fn probe(launch: Launch) -> Result<(InitializeResponse, Vec<SessionConfigOption>)> {
    let (mut process, transport) =
        Process::spawn(&launch.command, &launch.args, &launch.cwd, &launch.env)?;
    let result = tokio::time::timeout(
        launch.startup_timeout,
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
            .connect_with(
                transport,
                move |connection: ConnectionTo<Agent>| async move {
                    let initialized = connection
                        .send_request(InitializeRequest::new(ProtocolVersion::V1))
                        .block_task()
                        .await?;
                    if initialized
                        .agent_capabilities
                        .session_capabilities
                        .options
                        .is_some()
                        && launch.mcp_servers.is_empty()
                    {
                        let response = connection
                            .send_request(SessionOptionsRequest::new(launch.cwd))
                            .block_task()
                            .await?;
                        let mut options = response.config_options.unwrap_or_default();
                        if let Some(mode) = legacy_mode_option(response.modes, &options) {
                            options.push(mode);
                        }
                        return Ok((initialized, options));
                    }
                    let session = connection
                        .send_request(
                            NewSessionRequest::new(launch.cwd).mcp_servers(launch.mcp_servers),
                        )
                        .block_task()
                        .await?;
                    if initialized
                        .agent_capabilities
                        .session_capabilities
                        .close
                        .is_some()
                    {
                        connection
                            .send_request(CloseSessionRequest::new(session.session_id))
                            .block_task()
                            .await?;
                    }
                    let mut options = session.config_options.unwrap_or_default();
                    if let Some(mode) = legacy_mode_option(session.modes, &options) {
                        options.push(mode);
                    }
                    Ok((initialized, options))
                },
            ),
    )
    .await;
    let shutdown = process.shutdown(Duration::from_secs(5)).await;
    let result = result.context("ACP capability probe timed out")??;
    shutdown?;
    Ok(result)
}
