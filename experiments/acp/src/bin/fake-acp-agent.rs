#[path = "../fixture_workflow.rs"]
mod fixture_workflow;
#[path = "../v2_agent.rs"]
mod v2_agent;
use agent_client_protocol::v1::schema::*;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

#[derive(Default)]
struct Settings {
    model: String,
    thought: String,
    mode: String,
    fast_mode: bool,
    style: String,
}
impl Settings {
    fn options(&self) -> Vec<SessionConfigOption> {
        if std::env::var_os("REIN_FAKE_NO_CONFIG_OPTIONS").is_some()
            || std::env::var_os("REIN_FAKE_LEGACY_MODES_ONLY").is_some()
        {
            return Vec::new();
        }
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
                    "Agent Mode",
                    self.mode.clone(),
                    vec![
                        SessionConfigSelectOption::new("workspace-write", "Workspace"),
                        SessionConfigSelectOption::new("read-only", "Read only"),
                    ],
                )
                .category(SessionConfigOptionCategory::Mode),
            );
        }
        if std::env::var_os("REIN_FAKE_EXTRA_OPTIONS").is_some() {
            options.push(
                SessionConfigOption::boolean("fast-mode", "Fast Mode", self.fast_mode)
                    .description("Enable fast inference routing"),
            );
            options.push(
                SessionConfigOption::new(
                    "output-style",
                    "Output Style",
                    SessionConfigKind::Select(SessionConfigSelect::new(
                        self.style.clone(),
                        SessionConfigSelectOptions::Grouped(vec![
                            SessionConfigSelectGroup::new(
                                "concise-group",
                                "Concise",
                                vec![SessionConfigSelectOption::new("brief", "Brief")],
                            ),
                            SessionConfigSelectGroup::new(
                                "detailed-group",
                                "Detailed",
                                vec![SessionConfigSelectOption::new("verbose", "Verbose")],
                            ),
                        ]),
                    )),
                )
                .description("Controls response formatting verbosity"),
            );
        }
        options
    }

    fn legacy_modes() -> Option<SessionModeState> {
        std::env::var_os("REIN_FAKE_LEGACY_MODES_ONLY")?;
        Some(SessionModeState::new(
            SessionModeId::new("legacy-default"),
            vec![
                SessionMode::new("legacy-default", "Legacy Default"),
                SessionMode::new("legacy-plan", "Legacy Plan"),
            ],
        ))
    }
}
use agent_client_protocol::{Agent, Result, Stdio};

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
        let mut record = serde_json::json!({"pid":std::process::id(),"method":method,"details":details}).to_string();
        record.push('\n');
        let _ = file.write_all(record.as_bytes());
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    if std::env::var("REIN_FAKE_ACP_VERSION").ok().as_deref() == Some("2") {
        return v2_agent::run_v2().await;
    }
    let settings = Arc::new(Mutex::new(Settings {
        model: "large".into(),
        thought: "high".into(),
        mode: "workspace-write".into(),
        fast_mode: false,
        style: "brief".into(),
    }));
    let initial = settings.clone();
    let loaded = settings.clone();
    let resumed = settings.clone();
    let probed = settings.clone();
    let changed = settings.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancellation = cancelled.clone();
    let response_number = Arc::new(AtomicUsize::new(0));
    let usage_number = Arc::new(AtomicUsize::new(0));
    let supports_restore = std::env::var_os("REIN_FAKE_NO_RESTORE").is_none();
    let missing_session = std::env::var_os("REIN_FAKE_MISSING_SESSION").is_some();
    let load_only = std::env::var_os("REIN_FAKE_LOAD_ONLY").is_some();
    let new_id = if std::env::var_os("REIN_AGENT_NAME").is_some() {
        format!("fake-session-{}", std::process::id())
    } else {
        "fake-session".into()
    };
    Agent
        .v1()
        .on_receive_request(
            async move |request: InitializeRequest, responder, _| {
                trace("initialize", serde_json::Value::Null);
                if std::env::var_os("REIN_FAKE_BAD_ARGUMENT").is_some() {
                    return responder.respond_with_error(
                        agent_client_protocol::Error::invalid_params()
                            .data(serde_json::json!({"argument_index":0})),
                    );
                }
                if let Some(path) = std::env::var_os("REIN_FAKE_PROBE_BARRIER") {
                    let gate = std::path::PathBuf::from(path);
                    std::fs::write(gate.with_extension("ready"), "").unwrap();
                    while gate.exists() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                }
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
                let mut caps = AgentCapabilities::new()
                    .load_session(supports_restore)
                    .session_capabilities(if supports_restore {
                        let cap = SessionCapabilities::new()
                            .options(SessionOptionsCapabilities::new())
                            .additional_directories(SessionAdditionalDirectoriesCapabilities::new());
                        if load_only {
                            cap
                        } else {
                            cap.resume(SessionResumeCapabilities::new())
                        }
                    } else {
                        SessionCapabilities::new()
                    });
                if std::env::var_os("REIN_FAKE_QUOTA").is_some() {
                    caps = caps.quota(QuotaCapabilities::new());
                }
                responder.respond(
                    InitializeResponse::new(request.protocol_version).agent_capabilities(caps),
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
                    _ => responder.respond(QuotaStatusResponse::new(vec![
                        QuotaPool::new(
                            "v1-pool",
                            vec![
                                QuotaMeter::new("daily")
                                    .label("Daily quota")
                                    .used_percent(10.0)
                                    .window("P1D")
                                    .resets_at("2026-12-20T00:00:00Z"),
                            ],
                        )
                        .label("V1 Plan")
                        .state(QuotaPoolState::Available),
                    ])),
                }
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |_: SessionOptionsRequest, responder, _| {
                trace("session/options", serde_json::Value::Null);
                let options = probed.lock().unwrap().options();
                let mut resp = SessionOptionsResponse::new().config_options(options);
                if let Some(modes) = Settings::legacy_modes() {
                    resp = resp.modes(modes);
                }
                responder.respond(resp)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: NewSessionRequest, responder, _| {
                trace("session/new",serde_json::json!({"cwd":request.cwd,"additional_directories":request.additional_directories}));
                if std::env::var_os("REIN_FAKE_AUTH_FAIL_SESSION").is_some() {
                    return responder.respond_with_error(agent_client_protocol::Error::new(-32000, "authentication required"));
                }
                let options = initial.lock().unwrap().options();
                let mut resp = NewSessionResponse::new(SessionId::new(new_id.clone()))
                    .config_options(options);
                if let Some(modes) = Settings::legacy_modes() {
                    resp = resp.modes(modes);
                }
                responder.respond(resp)
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: LoadSessionRequest, responder, connection| {
                trace("session/load",serde_json::json!({"session_id":request.session_id}));
                if !supports_restore {return responder.respond_with_error(agent_client_protocol::Error::invalid_params());}
                if missing_session || !request.session_id.to_string().starts_with("fake-session") {
                    return responder.respond_with_error(agent_client_protocol::v1::schema::Error::session_not_found(request.session_id.clone()).into());
                }
                connection.send_notification(SessionNotification::new(
                    request.session_id,
                    SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                        TextContent::new("historical response"),
                    ))),
                ))?;
                responder.respond(
                    LoadSessionResponse::new().config_options(loaded.lock().unwrap().options()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: ResumeSessionRequest, responder, _| {
                trace("session/resume", serde_json::Value::Null);
                if !supports_restore {return responder.respond_with_error(agent_client_protocol::Error::invalid_params());}
                if missing_session || !request.session_id.to_string().starts_with("fake-session") {
                    return responder.respond_with_error(agent_client_protocol::v1::schema::Error::session_not_found(request.session_id.clone()).into());
                }
                responder.respond(
                    ResumeSessionResponse::new().config_options(resumed.lock().unwrap().options()),
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_notification(
            async move |_: CancelNotification, _| {
                cancellation.store(true, Ordering::SeqCst);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: SetSessionConfigOptionRequest, responder, _| {
                let value = serde_json::to_value(&request.value).unwrap();
                let value = value["value"].as_str().unwrap_or_default();
                let mut settings = settings.lock().unwrap();
                match (request.config_id.to_string().as_str(), value) {
                    ("model", "large" | "small") => {
                        if std::env::var_os("REIN_FAKE_SILENT_SWAP").is_some() {
                            // Deliberately keep old model instead of applying requested one!
                        } else {
                            settings.model = value.into();
                            if value == "small" {
                                settings.thought = "low".into();
                            }
                        }
                    }
                    ("mode", "workspace-write" | "read-only")
                        if std::env::var_os("REIN_FAKE_NO_MODE").is_none() =>
                    {
                        if std::env::var_os("REIN_FAKE_IGNORE_MODE").is_none() {
                            settings.mode = value.into()
                        }
                    }
                    ("thought", "low") => settings.thought = value.into(),
                    ("thought", "high") if settings.model == "large" => {
                        settings.thought = value.into()
                    }
                    ("fast-mode", _) if std::env::var_os("REIN_FAKE_EXTRA_OPTIONS").is_some() => {
                        if let Some(flag) = serde_json::to_value(&request.value)
                            .ok()
                            .and_then(|v| v["value"].as_bool())
                        {
                            settings.fast_mode = flag;
                        }
                    }
                    ("output-style", "brief" | "verbose")
                        if std::env::var_os("REIN_FAKE_EXTRA_OPTIONS").is_some() =>
                    {
                        settings.style = value.into();
                    }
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
                let cancelled = cancelled.clone();
                let changed = changed.clone();
                let response_number = response_number.clone();
                let usage_number = usage_number.clone();
                connection.clone().spawn(async move {
                    trace("session/prompt",serde_json::json!({"session_id":request.session_id,"prompt":request.prompt}));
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
                    let (task_directory,ready)=fixture_workflow::prepare(&prompt,cancelled.clone()).await.map_err(|error|agent_client_protocol::Error::internal_error().data(serde_json::json!({"message":error.to_string()})))?;
                    if !ready {cancelled.store(false,Ordering::SeqCst);return responder.respond(PromptResponse::new(StopReason::Cancelled));}
                    let task_approval=task_directory.as_ref().is_some_and(|directory|directory.join("require-approval").exists());
                    if prompt == "fixture-crash" {std::process::exit(23);}
                    if prompt == "fixture-direct-write" {
                        std::fs::write("sentinel", "written").map_err(agent_client_protocol::Error::into_internal_error)?;
                    }
                    if prompt == "fixture-mode-drift" {
                        let options = {
                            let mut settings = changed.lock().unwrap();
                            settings.mode = "workspace-write".into();
                            settings.options()
                        };
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(), SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options))
                        ))?;
                        while !cancelled.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        return responder.respond(PromptResponse::new(StopReason::Cancelled));
                    }
                    if prompt == "config-update" {
                        let options = {
                            let mut settings = changed.lock().unwrap();
                            settings.model = "small".into();
                            settings.thought = "low".into();
                            settings.options()
                        };
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options)),
                        ))?;
                    }
                    if prompt == "env" {
                        let value = std::env::var("REIN_FAKE_SENTINEL").unwrap_or_default();
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new(value)),
                            )),
                        ))?;
                    }
                    if prompt == "checkpoint" {
                        let result = tokio::task::spawn_blocking(|| {
                            use std::io::Write;
                            let mut child = std::process::Command::new("rein")
                                .args(["context", "checkpoint", "save", "--file", "-", "--json"])
                                .stdin(std::process::Stdio::piped())
                                .stdout(std::process::Stdio::piped())
                                .stderr(std::process::Stdio::piped())
                                .spawn()?;
                            if let Some(mut stdin) = child.stdin.take() {
                                stdin.write_all(b"# fixture completed\n\n- edited app.rs\n- next: validate\n")?;
                            }
                            child.wait_with_output()
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                        if !result.status.success() {
                            return responder.respond_with_error(agent_client_protocol::Error::internal_error().data(serde_json::json!({"message":String::from_utf8_lossy(&result.stderr)})));
                        }
                        connection.send_notification(SessionNotification::new(request.session_id.clone(),SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(TextContent::new(String::from_utf8_lossy(&result.stdout).into_owned()))))))?;
                    }
                    if prompt == "cli" {
                        let executable =
                            std::env::var("REIN_FAKE_CLI").unwrap_or_else(|_| "rein".into());
                        let output = tokio::task::spawn_blocking(move || {
                            std::process::Command::new(executable)
                                .arg("--help")
                                .output()
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new(format!(
                                    "cli exit {}",
                                    output.status.code().unwrap_or(-1)
                                ))),
                            )),
                        ))?;
                    }
                    if prompt == "crash-with-child" {
                        let child = std::process::Command::new("sleep")
                            .arg("120")
                            .spawn()
                            .map_err(agent_client_protocol::Error::into_internal_error)?;
                        if let Some(path) = std::env::var_os("REIN_FAKE_CHILD_PID") {
                            std::fs::write(path, child.id().to_string())
                                .map_err(agent_client_protocol::Error::into_internal_error)?;
                        }
                        std::process::exit(17);
                    }
                    if prompt == "execution-banner" {
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                                TextContent::new("Agent startup announcement"),
                            ))),
                        ))?;
                    }
                    if prompt == "execution-terminal" {
                        // pi-acp reports Agent-owned shell tools through terminal metadata.
                        for update in [
                            serde_json::json!({"sessionUpdate":"tool_call","toolCallId":"terminal-tool","title":"bash","kind":"execute","status":"pending","content":[{"type":"terminal","terminalId":"terminal-tool"}],"_meta":{"terminal_info":{"terminal_id":"terminal-tool","cwd":"/fixture"}}}),
                            serde_json::json!({"sessionUpdate":"tool_call_update","toolCallId":"terminal-tool","title":"printf fixture","status":"in_progress"}),
                            serde_json::json!({"sessionUpdate":"tool_call_update","toolCallId":"terminal-tool","status":"in_progress","_meta":{"terminal_output":{"terminal_id":"terminal-tool","data":"first line\n"}}}),
                            serde_json::json!({"sessionUpdate":"tool_call_update","toolCallId":"terminal-tool","status":"in_progress","_meta":{"terminal_output":{"terminal_id":"terminal-tool","data":"second line\n"}}}),
                            serde_json::json!({"sessionUpdate":"tool_call_update","toolCallId":"terminal-tool","status":"completed","_meta":{"terminal_exit":{"terminal_id":"terminal-tool","exit_code":0,"signal":null}}}),
                        ] {
                            connection.send_notification(SessionNotification::new(
                                request.session_id.clone(),
                                serde_json::from_value::<SessionUpdate>(update).unwrap(),
                            ))?;
                        }
                    }
                    if prompt == "execution" || prompt == "execution-banner" || prompt == "execution-pause" || prompt == "arguments-large" {
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentThoughtChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new("检查仓库结构。")),
                            )),
                        ))?;
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::ToolCall(
                                ToolCall::new("execution-tool", "bash")
                                    .raw_input(serde_json::json!({"command": if prompt == "arguments-large" { "ls ".repeat(200) } else { "ls -la".to_owned() }}))
                                    .raw_output(serde_json::json!({"output":"文件A\n文件B"}))
                                    .status(ToolCallStatus::Completed),
                            ),
                        ))?;
                        if prompt == "execution" || prompt == "execution-banner" {
                            connection.send_notification(SessionNotification::new(request.session_id.clone(),
                                SessionUpdate::ToolCall(ToolCall::new("read-tool", "read").raw_input(serde_json::json!({"path":"missing.txt"})).status(ToolCallStatus::Failed))))?;
                        }
                        if prompt == "execution-pause" {
                            while !cancelled.swap(false, Ordering::SeqCst) { tokio::time::sleep(Duration::from_millis(10)).await; }
                            return responder.respond(PromptResponse::new(StopReason::Cancelled));
                        }
                    }
                    if prompt == "fail" {
                        return responder
                            .respond_with_error(agent_client_protocol::Error::invalid_params());
                    }
                    if prompt == "malformed" {
                        println!("this-is-not-json");
                        std::process::exit(17);
                    }
                    if prompt == "child" {
                        let mut child = std::process::Command::new("sleep")
                            .arg("120")
                            .spawn()
                            .map_err(agent_client_protocol::Error::into_internal_error)?;
                        let pid = child.id();
                        if let Some(path)=std::env::var_os("REIN_FAKE_CHILD_PID"){std::fs::write(path,pid.to_string()).map_err(agent_client_protocol::Error::into_internal_error)?;}
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new(pid.to_string())),
                            )),
                        ))?;
                        while child
                            .try_wait()
                            .map_err(agent_client_protocol::Error::into_internal_error)?
                            .is_none()
                        {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                    if prompt == "crash" {
                        std::process::exit(17);
                    }
                    if prompt == "hang" || prompt == "hang-ack" {
                        std::future::pending::<()>().await;
                    }
                    if prompt == "slow" {
                        for _ in 0..100 {
                            if cancelled.swap(false, Ordering::SeqCst) {
                                return responder
                                    .respond(PromptResponse::new(StopReason::Cancelled));
                            }
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                    }
                    if prompt == "cancel" {
                        while !cancelled.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                        }
                        cancelled.store(false, Ordering::SeqCst);
                        return responder.respond(PromptResponse::new(StopReason::Cancelled));
                    }
                    if prompt.contains("fixture-review-readonly-cli") {
                        let ask = |call_id: &str, cmd: &str| {
                            RequestPermissionRequest::new(
                                request.session_id.clone(),
                                ToolCallUpdate::new(
                                    call_id.to_owned(),
                                    ToolCallUpdateFields::new()
                                        .title(cmd.to_owned())
                                        .raw_input(serde_json::json!({"command": cmd})),
                                ),
                                vec![
                                    PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce),
                                    PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
                                ],
                            )
                        };
                        let outcome_id = |resp: RequestPermissionResponse| match resp.outcome {
                            RequestPermissionOutcome::Selected(s) => s.option_id.to_string(),
                            _ => "cancelled".into(),
                        };
                        let ckpt_cmd = "rein context checkpoint save --file - --json";
                        let ckpt_decision = outcome_id(
                            connection.send_request(ask("ro-ckpt", ckpt_cmd)).block_task().await?,
                        );
                        let forbidden_decision = outcome_id(
                            connection.send_request(ask("ro-write", "touch forbidden.txt")).block_task().await?,
                        );
                        let review_cmd = "rein todo review submit --outcome passed --summary 'RO review' --evidence 'ro evidence' --handoff-text '# RO Review'";
                        let review_decision = outcome_id(
                            connection.send_request(ask("ro-submit", review_cmd)).block_task().await?,
                        );
                        let evidence = format!(
                            "ckpt={ckpt_decision},forbidden={forbidden_decision},review={review_decision}"
                        );
                        if ckpt_decision == "allow" {
                            let _ = tokio::task::spawn_blocking(|| {
                                use std::io::Write;
                                if let Ok(mut child) = std::process::Command::new("rein")
                                    .args(["context", "checkpoint", "save", "--file", "-", "--json"])
                                    .stdin(std::process::Stdio::piped())
                                    .stdout(std::process::Stdio::piped())
                                    .stderr(std::process::Stdio::piped())
                                    .spawn()
                                {
                                    if let Some(mut stdin) = child.stdin.take() {
                                        let _ = stdin.write_all(b"# ro checkpoint\n");
                                    }
                                    let _ = child.wait_with_output();
                                }
                            })
                            .await;
                        }
                        if review_decision == "allow" {
                            let ev = evidence.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                std::process::Command::new("rein")
                                    .args([
                                        "todo", "review", "submit",
                                        "--outcome", "passed",
                                        "--summary", "RO review",
                                        "--evidence", &ev,
                                        "--handoff-text", "# RO Review\nInline handoff.",
                                        "--json",
                                    ])
                                    .output()
                            })
                            .await;
                        }
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                                TextContent::new(evidence),
                            ))),
                        ))?;
                        return responder.respond(PromptResponse::new(StopReason::EndTurn));
                    }
                    if prompt.contains("fixture-review-approval-denied") {
                        let response = connection
                            .send_request(RequestPermissionRequest::new(
                                request.session_id.clone(),
                                ToolCallUpdate::new(
                                    "review-exec",
                                    ToolCallUpdateFields::new()
                                        .title("Run verification script")
                                        .raw_input(serde_json::json!({"command": "cargo test"})),
                                ),
                                vec![
                                    PermissionOption::new("allow", "Allow once", PermissionOptionKind::AllowOnce),
                                    PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
                                ],
                            ))
                            .block_task()
                            .await?;
                        let decision = match response.outcome {
                            RequestPermissionOutcome::Selected(s) => s.option_id.to_string(),
                            _ => "cancelled".into(),
                        };
                        let evidence = if decision == "deny" {
                            "verification gap: command execution denied by user; no privilege escalation attempted"
                        } else {
                            "verification command allowed"
                        };
                        let ev = evidence.to_owned();
                        let out = tokio::task::spawn_blocking(move || {
                            std::process::Command::new("rein")
                                .args([
                                    "todo", "review", "submit",
                                    "--outcome", "failed",
                                    "--summary", "Verification restricted",
                                    "--evidence", &ev,
                                    "--handoff-text", "# Verification Gap\nCommand execution was denied.",
                                    "--json",
                                ])
                                .output()
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                        if !out.status.success() {
                            return responder.respond_with_error(
                                agent_client_protocol::Error::internal_error()
                                    .data(serde_json::json!({"message": String::from_utf8_lossy(&out.stderr)})),
                            );
                        }
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                                TextContent::new(evidence),
                            ))),
                        ))?;
                        return responder.respond(PromptResponse::new(StopReason::EndTurn));
                    }
                    if prompt.contains("fixture-review-writable") {
                        let cwd = std::env::current_dir().map_err(agent_client_protocol::Error::into_internal_error)?;
                        let report_path = cwd.join("review-report.md");
                        std::fs::write(&report_path, "# Writable Review Report\nChecks ran and business code preserved.")
                            .map_err(agent_client_protocol::Error::into_internal_error)?;
                        let report_str = report_path.to_string_lossy().into_owned();
                        let out = tokio::task::spawn_blocking(move || {
                            std::process::Command::new("rein")
                                .args([
                                    "todo", "review", "submit",
                                    "--outcome", "passed",
                                    "--summary", "Writable review passed",
                                    "--evidence", "generated review-report.md without modifying business code",
                                    "--handoff", &report_str,
                                    "--json",
                                ])
                                .output()
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                        if !out.status.success() {
                            return responder.respond_with_error(
                                agent_client_protocol::Error::internal_error()
                                    .data(serde_json::json!({"message": String::from_utf8_lossy(&out.stderr)})),
                            );
                        }
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                                TextContent::new("writable review submitted"),
                            ))),
                        ))?;
                        return responder.respond(PromptResponse::new(StopReason::EndTurn));
                    }
                    if prompt.contains("fixture-review-auth-probe") {
                        let capture_token = std::env::var("REIN_FAKE_CAPTURE_TOKEN").ok();
                        if let Some(path) = capture_token
                            && let Ok(token_file) = std::env::var("REIN_RUN_ACCESS_FILE")
                            && let Ok(token) = std::fs::read_to_string(&token_file)
                        {
                            let _ = std::fs::write(path, token);
                        }
                        let other_task = std::env::var("REIN_TEST_OTHER_TASK").unwrap_or_default();
                        let out = tokio::task::spawn_blocking(move || -> serde_json::Value {
                            let run_cli = |args: &[&str]| {
                                let o = std::process::Command::new("rein").args(args).arg("--json").output().unwrap();
                                serde_json::json!({"ok": o.status.success(), "stderr": String::from_utf8_lossy(&o.stderr)})
                            };
                            let coding_submit = run_cli(&[
                                "todo", "result", "submit",
                                "--outcome", "passed",
                                "--summary", "illegal",
                                "--evidence", "none",
                                "--handoff-text", "# illegal",
                            ]);
                            let cross_task_stop = run_cli(&["todo", "stop", &other_task]);
                            let cross_task_create = run_cli(&["todo", "create", "--title", "illegal", "--request-id", "illegal-1"]);
                            let valid_review = run_cli(&[
                                "todo", "review", "submit",
                                "--outcome", "passed",
                                "--summary", "auth probe done",
                                "--evidence", "server rejected unauthorized ops",
                                "--handoff-text", "# Auth Probe",
                            ]);
                            serde_json::json!({
                                "coding_submit": coding_submit,
                                "cross_task_stop": cross_task_stop,
                                "cross_task_create": cross_task_create,
                                "valid_review": valid_review,
                            })
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(ContentBlock::Text(
                                TextContent::new(out.to_string()),
                            ))),
                        ))?;
                        return responder.respond(PromptResponse::new(StopReason::EndTurn));
                    }
                    if prompt == "permission" || prompt == "approval" || prompt == "long-approval" || task_approval || prompt == "fixture-approval" || prompt == "fixture-question" {
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::ToolCall(ToolCall::new("fake-tool", "Fixture tool").raw_input(serde_json::json!({"command":"echo fixture","cwd":std::env::current_dir().ok()}))),
                        ))?;
                        if let Some(gate) = std::env::var_os("REIN_FAKE_APPROVAL_BARRIER") {
                            while std::path::Path::new(&gate).exists() {
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                        }
                        let mut permission = RequestPermissionRequest::new(
                                request.session_id.clone(),
                                ToolCallUpdate::new(
                                    "fake-tool",
                                    ToolCallUpdateFields::new().title(if prompt == "long-approval" { "Long approval ".repeat(180) } else { "Fixture tool".to_owned() }).raw_input(serde_json::json!({"command":"echo fixture","cwd":std::env::current_dir().ok(),"arguments":"TOOL_ARGUMENTS_ONLY_IN_DETAILS"})),
                                ),
                                vec![
                                    PermissionOption::new(
                                        "allow",
                                        "Allow once",
                                        PermissionOptionKind::AllowOnce,
                                    ),
                                    PermissionOption::new(
                                        "always",
                                        "Always",
                                        PermissionOptionKind::AllowAlways,
                                    ),
                                    PermissionOption::new(
                                        "deny",
                                        "Deny",
                                        PermissionOptionKind::RejectOnce,
                                    ),
                                ],
                            );
                        if prompt == "fixture-question" {
                            permission.meta = Some(serde_json::Map::from_iter([("rein.user_question".to_owned(), serde_json::json!(true))]));
                        }
                        let response = connection.send_request(permission)
                            .block_task()
                            .await?;
                        let result = match response.outcome {
                            RequestPermissionOutcome::Selected(selected) => {
                                selected.option_id.to_string()
                            }
                            _ => {
                                cancelled.store(false, Ordering::SeqCst);
                                return responder
                                    .respond(PromptResponse::new(StopReason::Cancelled));
                            }
                        };
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::ToolCallUpdate(ToolCallUpdate::new(
                                "fake-tool",
                                ToolCallUpdateFields::new()
                                    .raw_output(serde_json::json!(result))
                                    .status(ToolCallStatus::Completed),
                            )),
                        ))?;
                    }
                    if prompt.contains("submit-coding-receipt") {
                        let out = tokio::task::spawn_blocking(|| {
                            std::process::Command::new("rein")
                                .args([
                                    "todo",
                                    "result",
                                    "submit",
                                    "--outcome",
                                    "passed",
                                    "--summary",
                                    "Queued follow-up submitted receipt",
                                    "--evidence",
                                    "submitted via queued inbox follow-up",
                                    "--handoff-text",
                                    "# Follow-up Handoff\nCompleted after queued follow-up.",
                                    "--json",
                                ])
                                .output()
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(agent_client_protocol::Error::into_internal_error)?;
                        if !out.status.success() {
                            return responder.respond_with_error(
                                agent_client_protocol::Error::internal_error().data(
                                    serde_json::json!({"message": String::from_utf8_lossy(&out.stderr)}),
                                ),
                            );
                        }
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new("queued receipt submitted")),
                            )),
                        ))?;
                        return responder.respond(PromptResponse::new(StopReason::EndTurn));
                    }
                    if let Some(directory) = task_directory
                        && !prompt.contains("no-receipt-")
                    {
                        let task_prompt = prompt.clone();
                        tokio::task::spawn_blocking(move || {
                            fixture_workflow::submit_task(&task_prompt, &directory)
                        })
                        .await
                        .map_err(agent_client_protocol::Error::into_internal_error)?
                        .map_err(|error| {
                            agent_client_protocol::Error::internal_error()
                                .data(serde_json::json!({"message": error.to_string()}))
                        })?;
                    }
                    let receipt_prompt=prompt.clone();
                    let receipt=tokio::task::spawn_blocking(move||fixture_workflow::platform_receipt(&receipt_prompt)).await.map_err(agent_client_protocol::Error::into_internal_error)?.map_err(|error|agent_client_protocol::Error::internal_error().data(serde_json::json!({"message":error.to_string()})))?;
                    let chunks = if let Some(receipt) = receipt {
                        vec![match receipt {
                            serde_json::Value::String(text) => text,
                            other => other.to_string(),
                        }]
                    } else if std::env::var_os("REIN_FAKE_CONSOLE").is_some() {
                        vec!["Hello ".into(), (response_number.fetch_add(1,Ordering::Relaxed)+1).to_string()]
                    } else {vec!["fake ".into(),"response".into()]};
                    for chunk in chunks {
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new(chunk)),
                            )),
                        ))?;
                    }
                    if let Ok(usage_mode) = std::env::var("REIN_FAKE_USAGE_MODE") {
                        let mut upd = UsageUpdate::new(2048, 64000);
                        let first = usage_number.fetch_add(1, Ordering::Relaxed) == 0;
                        if first && matches!(usage_mode.as_str(), "cost_usd" | "cost_eur") {
                            let currency = if usage_mode == "cost_usd" { "USD" } else { "EUR" };
                            connection.send_notification(SessionNotification::new(
                                request.session_id.clone(),
                                SessionUpdate::UsageUpdate(UsageUpdate::new(0, 64000).cost(Cost::new(0.0, currency))),
                            ))?;
                        }
                        match usage_mode.as_str() {
                            "cost_usd" => upd = upd.cost(Cost::new(0.04, "USD")),
                            "cost_eur" => upd = upd.cost(Cost::new(0.03, "EUR")),
                            _ => {}
                        }
                        connection.send_notification(SessionNotification::new(
                            request.session_id.clone(),
                            SessionUpdate::UsageUpdate(upd),
                        ))?;
                    }
                    let mut resp = PromptResponse::new(StopReason::EndTurn);
                    if std::env::var("REIN_FAKE_USAGE_MODE")
                        .ok()
                        .is_some_and(|m| m != "no_turn_usage")
                    {
                        resp = resp.usage(Usage::new(150, 100, 50).thought_tokens(20).cached_read_tokens(30));
                    }
                    responder.respond(resp)?;
                    if prompt == "idle-config-change" {
                        let idle_connection = connection.clone();
                        let sid = request.session_id.clone();
                        connection.clone().spawn(async move {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                            let options = {
                                let mut s = changed.lock().unwrap();
                                s.model = "small".into();
                                s.thought = "low".into();
                                s.options()
                            };
                            idle_connection.send_notification(SessionNotification::new(sid, SessionUpdate::ConfigOptionUpdate(ConfigOptionUpdate::new(options))))?;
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
