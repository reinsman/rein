use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v2::schema::*;
use agent_client_protocol::{Agent, Result, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

#[derive(Default)]
struct V2Settings {
    model: String,
    thought: String,
    mode: String,
}

impl V2Settings {
    fn options(&self) -> Vec<SessionConfigOption> {
        let thought_values = if self.model == "small" {
            vec!["low"]
        } else {
            vec!["low", "high"]
        };
        let mut options = vec![
            SessionConfigOption::select(
                "model",
                "Model",
                self.model.clone(),
                vec![
                    SessionConfigSelectOption::new("large", "Large"),
                    SessionConfigSelectOption::new("small", "Small"),
                ],
            )
            .category(SessionConfigOptionCategory::Model),
            SessionConfigOption::select(
                "thought",
                "Thought",
                self.thought.clone(),
                thought_values
                    .into_iter()
                    .map(|v| SessionConfigSelectOption::new(v, v))
                    .collect::<Vec<_>>(),
            )
            .category(SessionConfigOptionCategory::ThoughtLevel),
        ];
        if std::env::var_os("REIN_FAKE_NO_MODE").is_none() {
            options.push(
                SessionConfigOption::select(
                    "mode",
                    "Mode",
                    self.mode.clone(),
                    vec![
                        SessionConfigSelectOption::new("workspace-write", "Workspace"),
                        SessionConfigSelectOption::new("read-only", "Read only"),
                    ],
                )
                .category(SessionConfigOptionCategory::Mode),
            );
        }
        options
    }
}

fn text_chunk(text: impl Into<String>, msg_id: impl Into<String>) -> SessionUpdate {
    SessionUpdate::AgentMessageChunk(ContentChunk::new(
        ContentBlock::Text(TextContent::new(text.into())),
        MessageId::new(msg_id.into()),
    ))
}

fn trace(method: &str, details: serde_json::Value) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("REIN_FAKE_TRACE")
        && let Ok(mut file) = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
    {
        // The trace may be shared by several Agent processes. Serialize the whole
        // record before appending so concurrent writes cannot split JSON fields.
        let mut record = serde_json::json!({"pid":std::process::id(),"version":2,"method":method,"details":details}).to_string();
        record.push('\n');
        let _ = file.write_all(record.as_bytes());
    }
}

pub async fn run_v2() -> Result<()> {
    let settings = Arc::new(Mutex::new(V2Settings {
        model: "large".into(),
        thought: "high".into(),
        mode: "workspace-write".into(),
    }));
    let initial = settings.clone();
    let resumed = settings.clone();
    let probed = settings.clone();
    let changed = settings.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancellation = cancelled.clone();
    let turn_running = Arc::new(AtomicBool::new(false));
    let steers: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let msg_seq = Arc::new(AtomicUsize::new(0));
    let response_number = Arc::new(AtomicUsize::new(0));
    let supports_restore = std::env::var_os("REIN_FAKE_NO_RESTORE").is_none();
    let missing_session = std::env::var_os("REIN_FAKE_MISSING_SESSION").is_some();
    let new_id = if std::env::var_os("REIN_AGENT_NAME").is_some() {
        format!("fake-v2-session-{}", std::process::id())
    } else {
        "fake-v2-session".into()
    };

    Agent
        .v2()
        .on_receive_request(
            async move |_request: InitializeRequest, responder, _| {
                trace("initialize", serde_json::json!({"version": 2}));
                if std::env::var_os("REIN_FAKE_PROBE_HANG").is_some() {
                    std::future::pending::<()>().await;
                }
                if let Some(ms) = std::env::var("REIN_FAKE_PROBE_DELAY_MS")
                    .ok()
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
                if std::env::var_os("REIN_FAKE_UNSUPPORTED_VERSION").is_some() {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::new(-32022, "unsupported protocol version"),
                    );
                }
                if std::env::var_os("REIN_FAKE_AUTH_FAIL").is_some() {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::new(-32000, "authentication required"),
                    );
                }
                let mut session_caps = SessionCapabilities::new()
                    .options(SessionOptionsCapabilities::new())
                    .additional_directories(SessionAdditionalDirectoriesCapabilities::new());
                if std::env::var_os("REIN_FAKE_SYSTEM_PROMPT").is_some() {
                    session_caps = session_caps.system_prompt(SessionSystemPromptCapabilities::new());
                }
                let mut caps = AgentCapabilities::new().session(session_caps);
                if std::env::var_os("REIN_FAKE_QUOTA").is_some() {
                    caps = caps.quota(QuotaCapabilities::new());
                }
                responder.respond(
                    InitializeResponse::new(
                        ProtocolVersion::V2,
                        Implementation::new("fake-acp-v2", "0.1.0"),
                    )
                    .capabilities(caps),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |_: QuotaStatusRequest, responder, _| {
                trace("quota/status", serde_json::Value::Null);
                let mode = std::env::var("REIN_FAKE_QUOTA").unwrap_or_default();
                match mode.as_str() {
                    "fail" => responder.respond_with_error(agent_client_protocol::Error::new(
                        -32001,
                        "quota backend unavailable",
                    )),
                    "empty" => responder.respond(QuotaStatusResponse::new(vec![])),
                    "zero" => responder.respond(QuotaStatusResponse::new(vec![
                        QuotaPool::new(
                            "main",
                            vec![
                                QuotaMeter::new("5h")
                                    .label("5-hour limit")
                                    .used_percent(0.0)
                                    .used(0.0)
                                    .limit(100.0)
                                    .remaining(100.0)
                                    .unit("requests")
                                    .window("PT5H")
                                    .resets_at("2026-12-20T00:00:00Z"),
                            ],
                        )
                        .label("Plan usage")
                        .state(QuotaPoolState::Available),
                    ])),
                    "exhausted" => responder.respond(QuotaStatusResponse::new(vec![
                        QuotaPool::new(
                            "main",
                            vec![
                                QuotaMeter::new("5h")
                                    .label("5-hour limit")
                                    .used_percent(100.0)
                                    .remaining(0.0)
                                    .window("PT5H")
                                    .resets_at("2026-12-20T05:00:00Z"),
                            ],
                        )
                        .label("Plan usage")
                        .state(QuotaPoolState::Exhausted),
                    ])),
                    _ => responder.respond(QuotaStatusResponse::new(vec![
                        QuotaPool::new(
                            "codex",
                            vec![
                                QuotaMeter::new("5h")
                                    .label("5-hour window")
                                    .used_percent(25.0)
                                    .window("PT5H")
                                    .resets_at("2026-12-20T01:00:00Z"),
                                QuotaMeter::new("7d")
                                    .label("Weekly window")
                                    .used_percent(42.0)
                                    .window("P7D")
                                    .resets_at("2026-12-26T00:00:00Z"),
                            ],
                        )
                        .label("Plan usage")
                        .state(QuotaPoolState::Available),
                        QuotaPool::new(
                            "credits",
                            vec![
                                QuotaMeter::new("balance")
                                    .label("Extra credits")
                                    .remaining(12.5)
                                    .unit("USD"),
                            ],
                        )
                        .label("Credits")
                        .state(QuotaPoolState::Available),
                    ])),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |_: SessionOptionsRequest, responder, _| {
                trace("session/options", serde_json::Value::Null);
                responder.respond(
                    SessionOptionsResponse::new().config_options(probed.lock().unwrap().options()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: NewSessionRequest, responder, _| {
                trace(
                    "session/new",
                    serde_json::json!({"cwd": request.cwd, "additional_directories": request.additional_directories, "system_prompt": request.system_prompt}),
                );
                if std::env::var_os("REIN_FAKE_AUTH_FAIL_SESSION").is_some() {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::new(-32000, "authentication required"),
                    );
                }
                let options = initial.lock().unwrap().options();
                responder.respond(
                    NewSessionResponse::new(SessionId::new(new_id.clone())).config_options(options),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: ResumeSessionRequest, responder, connection| {
                trace(
                    "session/resume",
                    serde_json::json!({"session_id": request.session_id, "replay_from": request.replay_from}),
                );
                if !supports_restore {
                    return responder
                        .respond_with_error(agent_client_protocol::Error::method_not_found());
                }
                if std::env::var_os("REIN_FAKE_ACTIVE_WRITER").is_some() {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::invalid_request().data(serde_json::json!({
                            "reason": "thread_active_writer",
                            "threadId": request.session_id,
                        })),
                    );
                }
                if missing_session || !request.session_id.to_string().starts_with("fake-v2-session") {
                    return responder.respond_with_error(agent_client_protocol::Error::new(
                        -32002,
                        format!("session not found: {}", request.session_id),
                    ));
                }
                let wants_replay = request.replay_from.is_some()
                    || std::env::var_os("REIN_FAKE_REPLAY_ON_RESUME").is_some();
                if wants_replay {
                    connection.send_notification(UpdateSessionNotification::new(
                        request.session_id.clone(),
                        text_chunk("replayed v2 history", "replay-msg-1"),
                    ))?;
                    connection.send_notification(UpdateSessionNotification::new(
                        request.session_id.clone(),
                        SessionUpdate::StateUpdate(StateUpdate::Idle(
                            IdleStateUpdate::new().stop_reason(StopReason::EndTurn),
                        )),
                    ))?;
                    if std::env::var_os("REIN_FAKE_MISSING_REPLAY_COMPLETE").is_none() {
                        connection.send_notification(UpdateSessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::ReplayComplete(ReplayComplete::new()),
                        ))?;
                    }
                }
                responder.respond(
                    ResumeSessionResponse::new().config_options(resumed.lock().unwrap().options()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: CloseSessionRequest, responder, _| {
                trace(
                    "session/close",
                    serde_json::json!({"session_id": request.session_id}),
                );
                responder.respond(CloseSessionResponse::new())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |_: CancelSessionNotification, _| {
                trace("session/cancel", serde_json::Value::Null);
                cancellation.store(true, Ordering::SeqCst);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: SetSessionConfigOptionRequest, responder, _| {
                let value = match &request.value {
                    SessionConfigOptionValue::Id { value } => value.to_string(),
                    SessionConfigOptionValue::Boolean { value } => value.to_string(),
                    _ => String::new(),
                };
                let mut settings = settings.lock().unwrap();
                match (request.config_id.to_string().as_str(), value.as_str()) {
                    ("model", "large" | "small") => {
                        settings.model = value.clone();
                        if value == "small" {
                            settings.thought = "low".into();
                        }
                    }
                    ("mode", "workspace-write" | "read-only")
                        if std::env::var_os("REIN_FAKE_NO_MODE").is_none() =>
                    {
                        settings.mode = value;
                    }
                    ("thought", "low") => settings.thought = value,
                    ("thought", "high") if settings.model == "large" => settings.thought = value,
                    _ => {
                        return responder
                            .respond_with_error(agent_client_protocol::Error::invalid_params());
                    }
                }
                responder.respond(SetSessionConfigOptionResponse::new(settings.options()))
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: PromptRequest, responder, connection| {
                let prompt = request
                    .prompt
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text(text) => Some(text.text.as_str()),
                        _ => None,
                    })
                    .next_back()
                    .unwrap_or_default()
                    .to_owned();
                let prompt = if prompt.starts_with("Rein: start the assigned task.") {
                    request.prompt.iter().find_map(|block| match block {
                        ContentBlock::Text(text) => text.text.split_once("REIN TASK RUNTIME").map(|(_, body)| format!("REIN TASK RUNTIME{body}")),
                        _ => None,
                    }).unwrap_or(prompt)
                } else {prompt};
                let seq = msg_seq.fetch_add(1, Ordering::SeqCst) + 1;

                // Mid-turn Steer: if a foreground turn is already active, accept without cancelling!
                if turn_running.load(Ordering::Acquire) {
                    trace(
                        "session/prompt",
                        serde_json::json!({"session_id": request.session_id, "steer": true, "prompt": prompt}),
                    );
                    let steers = steers.clone();
                    let mid = format!("v2-steer-{seq}");
                    connection.clone().spawn(async move {
                        if let Some(gate) = std::env::var_os("REIN_FAKE_STEER_BARRIER") {
                            while std::path::Path::new(&gate).exists() {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                        }
                        if let Some(ms) = std::env::var("REIN_FAKE_STEER_DELAY_MS")
                            .ok()
                            .and_then(|v| v.parse::<u64>().ok())
                        {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                        steers.lock().unwrap().push(prompt);
                        responder.respond(PromptResponse::new(MessageId::new(mid)))
                    })?;
                    return Ok(());
                }

                trace(
                    "session/prompt",
                    serde_json::json!({"session_id": request.session_id, "steer": false, "prompt": prompt, "blocks": request.prompt}),
                );
                turn_running.store(true, Ordering::Release);
                steers.lock().unwrap().clear();

                let cancelled = cancelled.clone();
                let changed = changed.clone();
                let turn_running = turn_running.clone();
                let steers = steers.clone();
                let response_number = response_number.clone();
                let mid = format!("v2-msg-{seq}");

                connection.clone().spawn(async move {
                    let sid = request.session_id.clone();

                    // Out-of-order scenario: emit state_update(idle) BEFORE responding with PromptResponse(messageId)
                    if prompt == "out-of-order" {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Running(
                                RunningStateUpdate::new(),
                            )),
                        ))?;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("v2 out-of-order ok", &mid),
                        ))?;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new()
                                    .stop_reason(StopReason::EndTurn)
                                    .usage(Usage::new(15, 10, 5)),
                            )),
                        ))?;
                        tokio::time::sleep(Duration::from_millis(80)).await;
                        turn_running.store(false, Ordering::Release);
                        return responder.respond(PromptResponse::new(MessageId::new(mid)));
                    }

                    // Normal v2 flow: acknowledge messageId immediately, then drive foreground lifecycle via StateUpdate
                    responder.respond(PromptResponse::new(MessageId::new(mid.clone())))?;
                    connection.send_notification(UpdateSessionNotification::new(
                        sid.clone(),
                        SessionUpdate::StateUpdate(StateUpdate::Running(RunningStateUpdate::new())),
                    ))?;

                    let (task_directory, ready) =
                        crate::fixture_workflow::prepare(&prompt, cancelled.clone())
                            .await
                            .map_err(|error| {
                                agent_client_protocol::Error::internal_error()
                                    .data(serde_json::json!({"message": error.to_string()}))
                            })?;
                    if !ready {
                        cancelled.store(false, Ordering::SeqCst);
                        turn_running.store(false, Ordering::Release);
                        connection.send_notification(UpdateSessionNotification::new(
                            sid,
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new().stop_reason(StopReason::Cancelled),
                            )),
                        ))?;
                        return Ok(());
                    }

                    if prompt == "quota-exhausted" {
                        turn_running.store(false, Ordering::Release);
                        let err = agent_client_protocol::v2::schema::Error::new(
                            -32003,
                            "quota exhausted for current plan",
                        );
                        connection.send_notification(UpdateSessionNotification::new(
                            sid,
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new()
                                    .stop_reason(StopReason::Error(ErrorStopReason::new().error(err))),
                            )),
                        ))?;
                        return Ok(());
                    }
                    if prompt == "quota-push" {
                        connection.send_notification(QuotaStatusUpdateNotification::new(vec![
                            QuotaPool::new(
                                "codex",
                                vec![
                                    QuotaMeter::new("5h")
                                        .label("5-hour window")
                                        .used_percent(80.0)
                                        .window("PT5H")
                                        .resets_at("2026-12-20T02:00:00Z"),
                                ],
                            )
                            .label("Plan usage")
                            .state(QuotaPoolState::Available),
                        ]))?;
                    }
                    if let Ok(usage_mode) = std::env::var("REIN_FAKE_USAGE_MODE") {
                        let used = 4096u64;
                        let size = 128000u64;
                        let mut upd = UsageUpdate::new().used(used).size(size);
                        if seq == 1 && matches!(usage_mode.as_str(), "cost_usd" | "cost_eur" | "cost_reset") {
                            let currency = if usage_mode == "cost_eur" { "EUR" } else { "USD" };
                            connection.send_notification(UpdateSessionNotification::new(
                                sid.clone(),
                                SessionUpdate::UsageUpdate(UsageUpdate::new().used(0).size(size).cost(Cost::new(0.0, currency))),
                            ))?;
                        }
                        match usage_mode.as_str() {
                            "cost_usd" => {
                                let seq_f = seq as f64 * 0.05;
                                upd = upd.cost(Cost::new(seq_f, "USD"));
                            }
                            "cost_eur" => {
                                let seq_f = seq as f64 * 0.02;
                                upd = upd.cost(Cost::new(seq_f, "EUR"));
                            }
                            "cost_reset" => {
                                let amt = if seq % 2 == 1 { 0.10 } else { 0.03 };
                                upd = upd.cost(Cost::new(amt, "USD"));
                            }
                            _ => {}
                        }
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::UsageUpdate(upd),
                        ))?;
                    }
                    if prompt == "crash" {
                        std::process::exit(17);
                    }
                    if prompt == "config-update" {
                        let options = {
                            let mut s = changed.lock().unwrap();
                            s.model = "small".into();
                            s.thought = "low".into();
                            s.options()
                        };
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options)),
                        ))?;
                    }
                    if prompt == "requires-action" {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::RequiresAction(
                                RequiresActionStateUpdate::new(),
                            )),
                        ))?;
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Running(
                                RunningStateUpdate::new(),
                            )),
                        ))?;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("resumed after requires_action", &mid),
                        ))?;
                    } else if prompt == "unknown-state" {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Unknown(
                                UnknownStateUpdate::new(),
                            )),
                        ))?;
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("recovered from unknown", &mid),
                        ))?;
                    } else if prompt == "permission" || prompt == "approval" {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::RequiresAction(
                                RequiresActionStateUpdate::new(),
                            )),
                        ))?;
                        let response = connection
                            .send_request(
                                RequestPermissionRequest::new(
                                    sid.clone(),
                                    "Fixture v2 tool",
                                    vec![
                                        PermissionOption::new(
                                            "allow",
                                            "Allow once",
                                            PermissionOptionKind::AllowOnce,
                                        ),
                                        PermissionOption::new(
                                            "deny",
                                            "Deny",
                                            PermissionOptionKind::RejectOnce,
                                        ),
                                    ],
                                )
                                .subject(RequestPermissionSubject::Command(
                                    CommandPermissionSubject::new(
                                        "echo v2-fixture",
                                        AbsolutePath::new(
                                            std::env::current_dir()
                                                .unwrap_or_else(|_| std::path::PathBuf::from("/")),
                                        ),
                                    ),
                                )),
                            )
                            .block_task()
                            .await?;
                        let decision = match response.outcome {
                            RequestPermissionOutcome::Selected(s) => s.option_id.to_string(),
                            _ => {
                                cancelled.store(false, Ordering::SeqCst);
                                turn_running.store(false, Ordering::Release);
                                connection.send_notification(UpdateSessionNotification::new(
                                    sid,
                                    SessionUpdate::StateUpdate(StateUpdate::Idle(
                                        IdleStateUpdate::new().stop_reason(StopReason::Cancelled),
                                    )),
                                ))?;
                                return Ok(());
                            }
                        };
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Running(
                                RunningStateUpdate::new(),
                            )),
                        ))?;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk(format!("v2 permission:{decision}"), &mid),
                        ))?;
                    } else if prompt == "slow" {
                        for _ in 0..100 {
                            if cancelled.swap(false, Ordering::SeqCst) {
                                turn_running.store(false, Ordering::Release);
                                connection.send_notification(UpdateSessionNotification::new(
                                    sid,
                                    SessionUpdate::StateUpdate(StateUpdate::Idle(
                                        IdleStateUpdate::new().stop_reason(StopReason::Cancelled),
                                    )),
                                ))?;
                                return Ok(());
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        let absorbed = steers.lock().unwrap().join("|");
                        let text = if absorbed.is_empty() {
                            if std::env::var_os("REIN_FAKE_CONSOLE").is_some() {
                                format!(
                                    "Hello {}",
                                    response_number.fetch_add(1, Ordering::Relaxed) + 1
                                )
                            } else {
                                "fake v2 slow done".into()
                            }
                        } else {
                            format!("v2 slow;steered={absorbed}")
                        };
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk(text, &mid),
                        ))?;
                    } else if prompt == "cancel" {
                        while !cancelled.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        cancelled.store(false, Ordering::SeqCst);
                        turn_running.store(false, Ordering::Release);
                        connection.send_notification(UpdateSessionNotification::new(
                            sid,
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new().stop_reason(StopReason::Cancelled),
                            )),
                        ))?;
                        return Ok(());
                    } else if prompt == "steer-window" {
                        let max_ms = std::env::var("REIN_FAKE_STEER_WINDOW_MS")
                            .ok()
                            .and_then(|v| v.parse::<u64>().ok())
                            .unwrap_or(2000);
                        let ticks = (max_ms / 20).max(10);
                        for _ in 0..ticks {
                            if cancelled.swap(false, Ordering::SeqCst) {
                                turn_running.store(false, Ordering::Release);
                                connection.send_notification(UpdateSessionNotification::new(
                                    sid,
                                    SessionUpdate::StateUpdate(StateUpdate::Idle(
                                        IdleStateUpdate::new().stop_reason(StopReason::Cancelled),
                                    )),
                                ))?;
                                return Ok(());
                            }
                            if !steers.lock().unwrap().is_empty() {
                                tokio::time::sleep(Duration::from_millis(60)).await;
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(20)).await;
                        }
                        let absorbed = steers.lock().unwrap().join("|");
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk(format!("v2 base;steered={absorbed}"), &mid),
                        ))?;
                    } else if prompt == "bg-empty" {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("bg empty ok", &mid),
                        ))?;
                        turn_running.store(false, Ordering::Release);
                        connection.send_notification(UpdateSessionNotification::new(
                            sid,
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new()
                                    .stop_reason(StopReason::EndTurn)
                                    .background(vec![]),
                            )),
                        ))?;
                        return Ok(());
                    } else if prompt == "bg-active" || prompt == "bg-active-then-clear" {
                        if let Ok(child) = std::process::Command::new("sleep").arg("120").spawn()
                            && let Some(path) = std::env::var_os("REIN_FAKE_CHILD_PID")
                        {
                            let _ = std::fs::write(path, child.id().to_string());
                        }
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("bg active ok", &mid),
                        ))?;
                        turn_running.store(false, Ordering::Release);
                        let work = vec![BackgroundWork::Terminal(BackgroundTerminal::new(
                            "bg-term-1",
                        ))];
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new()
                                    .stop_reason(StopReason::EndTurn)
                                    .background(work),
                            )),
                        ))?;
                        if prompt == "bg-active-then-clear" {
                            tokio::time::sleep(Duration::from_millis(250)).await;
                            connection.send_notification(UpdateSessionNotification::new(
                                sid,
                                SessionUpdate::StateUpdate(StateUpdate::Idle(
                                    IdleStateUpdate::new()
                                        .stop_reason(StopReason::EndTurn)
                                        .background(vec![]),
                                )),
                            ))?;
                        }
                        return Ok(());
                    } else if prompt == "bg-omit-after-active" {
                        let work = vec![BackgroundWork::Terminal(BackgroundTerminal::new(
                            "bg-term-omit",
                        ))];
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Running(
                                RunningStateUpdate::new().background(work),
                            )),
                        ))?;
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("bg omitted after active", &mid),
                        ))?;
                        turn_running.store(false, Ordering::Release);
                        // Deliberately omit background snapshot after active work -> anomalous!
                        connection.send_notification(UpdateSessionNotification::new(
                            sid,
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new().stop_reason(StopReason::EndTurn),
                            )),
                        ))?;
                        return Ok(());
                    } else if prompt == "autonomous-after-idle" {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("v2 initial turn", &mid),
                        ))?;
                        turn_running.store(false, Ordering::Release);
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            SessionUpdate::StateUpdate(StateUpdate::Idle(
                                IdleStateUpdate::new()
                                    .stop_reason(StopReason::EndTurn)
                                    .usage(Usage::new(14, 10, 4)),
                            )),
                        ))?;
                        // After foreground idle, autonomously initiate a new turn without any user prompt!
                        let conn2 = connection.clone();
                        let sid2 = sid.clone();
                        connection.clone().spawn(async move {
                            tokio::time::sleep(Duration::from_millis(80)).await;
                            conn2.send_notification(UpdateSessionNotification::new(
                                sid2.clone(),
                                SessionUpdate::StateUpdate(StateUpdate::Running(
                                    RunningStateUpdate::new(),
                                )),
                            ))?;
                            conn2.send_notification(UpdateSessionNotification::new(
                                sid2.clone(),
                                text_chunk("autonomous follow-up", "auto-msg-1"),
                            ))?;
                            let delay = std::env::var("REIN_FAKE_AUTONOMOUS_MS").ok()
                                .and_then(|value| value.parse::<u64>().ok()).unwrap_or(50);
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                            conn2.send_notification(UpdateSessionNotification::new(
                                sid2,
                                SessionUpdate::StateUpdate(StateUpdate::Idle(
                                    IdleStateUpdate::new()
                                        .stop_reason(StopReason::EndTurn)
                                        .usage(Usage::new(9, 6, 3)),
                                )),
                            ))?;
                            Ok(())
                        })?;
                        return Ok(());
                    } else if prompt.contains("no-receipt-task") {
                        connection.send_notification(UpdateSessionNotification::new(
                            sid.clone(),
                            text_chunk("v2 finished foreground without CLI receipt", &mid),
                        ))?;
                    } else {
                        if let Some(directory) = task_directory {
                            let task_prompt = prompt.clone();
                            tokio::task::spawn_blocking(move || {
                                crate::fixture_workflow::submit_task(&task_prompt, &directory)
                            })
                            .await
                            .map_err(agent_client_protocol::Error::into_internal_error)?
                            .map_err(|error| {
                                agent_client_protocol::Error::internal_error()
                                    .data(serde_json::json!({"message": error.to_string()}))
                            })?;
                        }
                        let receipt_prompt = prompt.clone();
                        let receipt = tokio::task::spawn_blocking(move || {
                            crate::fixture_workflow::platform_receipt(&receipt_prompt)
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(|error| {
                            agent_client_protocol::Error::internal_error()
                                .data(serde_json::json!({"message": error.to_string()}))
                        })?;
                        let chunks = if let Some(receipt) = receipt {
                            vec![match receipt {
                                serde_json::Value::String(text) => text,
                                other => other.to_string(),
                            }]
                        } else if std::env::var_os("REIN_FAKE_CONSOLE").is_some() {
                            vec![
                                "Hello ".into(),
                                (response_number.fetch_add(1, Ordering::Relaxed) + 1).to_string(),
                            ]
                        } else {
                            vec!["fake v2 ".into(), "response".into()]
                        };
                        for chunk in chunks {
                            connection.send_notification(UpdateSessionNotification::new(
                                sid.clone(),
                                text_chunk(chunk, &mid),
                            ))?;
                        }
                    }

                    turn_running.store(false, Ordering::Release);
                    connection.send_notification(UpdateSessionNotification::new(
                        sid.clone(),
                        SessionUpdate::StateUpdate(StateUpdate::Idle(
                            IdleStateUpdate::new()
                                .stop_reason(StopReason::EndTurn)
                                .usage(Usage::new(20, 12, 8)),
                        )),
                    ))?;
                    if prompt == "idle-config-change" {
                        let idle_connection = connection.clone();
                        connection.clone().spawn(async move {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            let options = {
                                let mut s = changed.lock().unwrap();
                                s.model = "small".into();
                                s.thought = "low".into();
                                s.options()
                            };
                            idle_connection.send_notification(UpdateSessionNotification::new(sid, SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options))))?;
                            Ok(())
                        })?;
                    }
                    Ok(())
                })?;
                Ok(())
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_to(Stdio::new())
        .await
}
