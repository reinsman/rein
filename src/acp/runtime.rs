//! Rein's execution events and control state around an ACP connection.
use super::client::{Event, Launch, RunRequest};
use crate::{
    agents::Permissions,
    execution::events::{self as event, control_command, execution_event::Payload},
};
use agent_client_protocol::v1::schema::*;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Mutex},
};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

fn redact_details(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                let normalized = key.to_ascii_lowercase().replace(['-', '_'], "");
                if matches!(
                    normalized.as_str(),
                    "authorization"
                        | "apikey"
                        | "accesstoken"
                        | "refreshtoken"
                        | "token"
                        | "password"
                        | "secret"
                        | "credential"
                        | "cookie"
                        | "setcookie"
                        | "xapikey"
                ) {
                    *value = Value::String("[redacted]".into());
                } else {
                    redact_details(value);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                redact_details(item);
            }
        }
        _ => {}
    }
}

/// A read-only Agent may need permission to reach the local Rein daemon.
/// Accept only a single literal Rein command, without shell expansions,
/// redirects, pipelines or command chaining. The scoped CLI token provides
/// the business authorization independently of the Agent's file sandbox.
fn scoped_review_cli(input: Option<&Value>) -> bool {
    let Some(command) = input
        .and_then(|value| value.get("command").or_else(|| value.get("CommandLine")))
        .and_then(Value::as_str)
    else {
        return false;
    };
    if command.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '$' | '`'
                    | ';'
                    | '|'
                    | '&'
                    | '<'
                    | '>'
                    | '*'
                    | '?'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '~'
                    | '\\'
            )
    }) {
        return false;
    }
    let Some(mut words) = shlex::split(command) else {
        return false;
    };
    if let [shell, flag, inner] = words.as_slice()
        && matches!(shell.as_str(), "/bin/sh" | "/bin/bash" | "/bin/zsh")
        && matches!(flag.as_str(), "-c" | "-lc")
    {
        let Some(parsed) = shlex::split(inner) else {
            return false;
        };
        words = parsed;
    }
    let arguments: Vec<_> = words.iter().map(String::as_str).collect();
    matches!(
        arguments.as_slice(),
        ["rein", "context", "--json"]
            | ["rein", "context", "checkpoint", "save" | "get" | "list", ..]
            | [
                "rein",
                "todo",
                "get" | "handoff" | "list" | "status" | "explain",
                ..
            ]
            | ["rein", "todo", "review", "submit", ..]
            | ["rein", "spec", "get" | "document" | "plan", ..]
    )
}

struct PendingApproval {
    options: Vec<PermissionOption>,
    reply: oneshot::Sender<RequestPermissionOutcome>,
}

struct QueuedInstruction {
    id: String,
    prompt: String,
    config: super::config::ConfigOverrides,
    ready: oneshot::Receiver<()>,
}

#[derive(Default)]
struct ControlState {
    turn_cancel: Option<CancellationToken>,
    instructions: VecDeque<QueuedInstruction>,
    attempt: Option<event::AttemptRef>,
    cancelled: CancellationToken,
    session_id: Option<String>,
    pending: HashMap<String, PendingApproval>,
    acknowledged: HashMap<String, (event::ControlCommand, event::CommandAck)>,
    finished: bool,
}

#[derive(Clone, Default)]
pub struct ControlHandle(Arc<Mutex<ControlState>>);

impl ControlHandle {
    pub(crate) fn accepts_agent_calls(&self) -> bool {
        let state = self.0.lock().unwrap();
        !state.finished && !state.cancelled.is_cancelled()
    }

    pub fn cancel(&self) {
        self.0.lock().unwrap().cancelled.cancel();
    }

    pub fn cancellation_token(&self) -> CancellationToken {
        self.0.lock().unwrap().cancelled.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.lock().unwrap().cancelled.is_cancelled()
    }

    pub fn session_id(&self) -> Option<String> {
        self.0.lock().unwrap().session_id.clone()
    }

    pub fn prepare(&self, attempt: event::AttemptRef, session_id: Option<String>) {
        *self.0.lock().unwrap() = ControlState {
            attempt: Some(attempt),
            session_id,
            ..Default::default()
        };
    }

    pub fn enqueue(
        &self,
        command: &event::ControlCommand,
        config: super::config::ConfigOverrides,
    ) -> Result<(event::CommandAck, oneshot::Sender<()>)> {
        let mut state = self.0.lock().unwrap();
        ensure!(
            command.attempt.is_some() && command.attempt == state.attempt,
            "stale or mismatched attempt"
        );
        ensure!(
            !state.finished && !state.cancelled.is_cancelled(),
            "execution no longer accepts instructions"
        );
        let Some(control_command::Payload::Instruction(instruction)) = command.payload.as_ref()
        else {
            bail!("expected guidance")
        };
        ensure!(
            !instruction.instruction.trim().is_empty()
                && instruction.instruction.len() <= 48 * 1024,
            "instruction must contain 1–48 KiB"
        );
        ensure!(state.instructions.len() < 128, "instruction queue is full");
        let (ready, receiver) = oneshot::channel();
        state.instructions.push_back(QueuedInstruction {
            id: command.command_id.clone(),
            prompt: instruction.instruction.clone(),
            config,
            ready: receiver,
        });
        Ok((
            event::CommandAck {
                command_id: command.command_id.clone(),
                attempt: command.attempt.clone(),
                state: event::CommandAckState::Received as i32,
                error_code: String::new(),
            },
            ready,
        ))
    }

    pub fn interrupt_turn(&self) {
        if let Some(cancel) = &self.0.lock().unwrap().turn_cancel {
            cancel.cancel();
        }
    }
    pub fn command(&self, command: &event::ControlCommand) -> Result<event::CommandAck> {
        let mut state = self.0.lock().unwrap();
        ensure!(!command.command_id.is_empty(), "command_id is required");
        ensure!(
            command.attempt.is_some() && command.attempt == state.attempt,
            "stale or mismatched attempt"
        );
        if let Some((previous, ack)) = state.acknowledged.get(&command.command_id) {
            ensure!(
                previous == command,
                "command_id reused with different content"
            );
            return Ok(ack.clone());
        }
        // The worker can finish before its Result is visible in SQLite. A
        // matching Stop has already achieved its goal during that interval.
        ensure!(
            !state.finished || matches!(command.payload, Some(control_command::Payload::Cancel(_))),
            "execution already finished"
        );
        ensure!(state.acknowledged.len() < 1024, "too many control commands");
        match command
            .payload
            .as_ref()
            .context("missing control payload")?
        {
            control_command::Payload::Cancel(_) => {
                if !state.finished {
                    state.cancelled.cancel();
                }
            }
            control_command::Payload::InteractionReply(answer) => {
                ensure!(!state.cancelled.is_cancelled(), "execution cancelling");
                let pending = state
                    .pending
                    .get(&answer.interaction_id)
                    .context("unknown or answered approval")?;
                let response: Value = serde_json::from_slice(&answer.response_json)?;
                let option_id = response
                    .get("option_id")
                    .or_else(|| response.get("optionId"))
                    .and_then(Value::as_str)
                    .or_else(|| response.as_str())
                    .context("an ACP permission option_id is required")?;
                let choice = pending
                    .options
                    .iter()
                    .find(|option| option.option_id.to_string() == option_id)
                    .context("invalid ACP permission option")?
                    .option_id
                    .clone();
                let pending = state.pending.remove(&answer.interaction_id).unwrap();
                pending
                    .reply
                    .send(RequestPermissionOutcome::Selected(
                        SelectedPermissionOutcome::new(choice),
                    ))
                    .map_err(|_| anyhow::anyhow!("approval expired"))?;
            }
            control_command::Payload::Instruction(_) => {
                bail!("guidance must be queued for the next ACP turn")
            }
        }
        let ack = event::CommandAck {
            command_id: command.command_id.clone(),
            attempt: command.attempt.clone(),
            state: event::CommandAckState::Received as i32,
            error_code: String::new(),
        };
        state
            .acknowledged
            .insert(command.command_id.clone(), (command.clone(), ack.clone()));
        Ok(ack)
    }
}

pub struct AcpRuntime {
    pub launch: Launch,
    pub pool: super::pool::SessionPool,
    pub scope: String,
    pub idle_ttl: std::time::Duration,
    pub config: super::config::ConfigOverrides,
    pub additional_directories: Vec<std::path::PathBuf>,
    pub permissions: Permissions,
    pub required_mode: Option<String>,
    pub system_instructions: String,
    pub refresh_instructions: bool,
    pub rebuild_on_writer_conflict: bool,
    pub rebuild_context: Option<String>,
    pub baseline: Vec<SessionConfigOption>,
    pub control: ControlHandle,
}

struct EventStream {
    attempt: event::AttemptRef,
    events: mpsc::Sender<event::ExecutionEvent>,
    sequence: u64,
    text: BTreeMap<(String, bool), String>,
    text_order: Vec<(String, bool)>,
    anonymous_text: Option<(bool, String)>,
    tool_names: HashMap<String, String>,
    tool_inputs: HashMap<String, Value>,
    terminal_tools: HashMap<String, TerminalTool>,
    turn_id: String,
    current_state: event::RunState,
}

struct TerminalTool {
    id: String,
    cwd: Option<String>,
    command: Option<String>,
    output: String,
    exit: Option<Value>,
}

fn is_terminal_stub(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        !items.is_empty() && items.iter().all(|item| item["type"] == "terminal")
    })
}

fn is_empty_tool_output(value: &Value) -> bool {
    value.is_null()
        || value.as_object().is_some_and(serde_json::Map::is_empty)
        || value.as_array().is_some_and(Vec::is_empty)
}

fn has_diff_content(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().any(|item| item["type"] == "diff"))
}

fn tool_display_values<'a>(
    value: &'a Value,
    terminal: Option<&'a (Value, Value)>,
) -> (&'a Value, &'a Value) {
    let input = value.get("rawInput").filter(|value| !value.is_null());
    let content = value.get("content").filter(|c| !is_terminal_stub(c));
    let output = value
        .get("rawOutput")
        .filter(|value| !is_empty_tool_output(value));
    if let Some((terminal_input, terminal_output)) = terminal {
        (
            input.unwrap_or(terminal_input),
            output.unwrap_or(terminal_output),
        )
    } else {
        let chosen_output = match (output, content) {
            (_, Some(c)) if has_diff_content(c) => c,
            (Some(o), _) => o,
            (None, Some(c)) => c,
            (None, None) => value.get("rawOutput").unwrap_or(&Value::Null),
        };
        (input.unwrap_or(&Value::Null), chosen_output)
    }
}

impl EventStream {
    async fn send(&mut self, payload: Payload) -> Result<()> {
        self.sequence += 1;
        self.events
            .send(event::ExecutionEvent {
                attempt: Some(self.attempt.clone()),
                sequence: self.sequence,
                payload: Some(payload),
            })
            .await
            .context("execution event receiver closed")
    }

    async fn state(&mut self, next: event::RunState) -> Result<()> {
        if self.current_state == next {
            return Ok(());
        }
        self.current_state = next;
        self.send(Payload::State(event::StateEvent { state: next as i32 }))
            .await
    }

    async fn text(&mut self, message_id: Option<MessageId>, text: String, reasoning: bool) -> Result<()> {
        let id = if let Some(message_id) = message_id {
            self.anonymous_text = None;
            format!("{}:message:{message_id}", self.turn_id)
        } else if let Some((kind, id)) = &self.anonymous_text {
            if *kind == reasoning {
                id.clone()
            } else {
                self.start_anonymous_text(reasoning)
            }
        } else {
            self.start_anonymous_text(reasoning)
        };
        let key = (id.clone(), reasoning);
        if !self.text.contains_key(&key) {
            self.text_order.push(key.clone());
        }
        self.text.entry(key).or_default().push_str(&text);
        self.send(Payload::Text(event::TextEvent {
            item_id: id,
            text,
            complete: false,
            reasoning,
        }))
        .await
    }

    fn start_anonymous_text(&mut self, reasoning: bool) -> String {
        let id = format!("{}:chunk:{}", self.turn_id, self.sequence + 1);
        self.anonymous_text = Some((reasoning, id.clone()));
        id
    }

    async fn finish_text(&mut self) -> Result<()> {
        self.anonymous_text = None;
        for (id, reasoning) in std::mem::take(&mut self.text_order) {
            let text = self
                .text
                .remove(&(id.clone(), reasoning))
                .unwrap_or_default();
            self.send(Payload::Text(event::TextEvent {
                item_id: id,
                text,
                complete: true,
                reasoning,
            }))
            .await?;
        }
        Ok(())
    }

    // Some ACP adapters (pi-acp via terminal_output, codex-acp via terminal_output_delta)
    // expose Agent-owned terminal output through metadata updates instead of rawInput/rawOutput.
    fn terminal_tool_details(&mut self, call_id: &str, value: &Value) -> Option<(Value, Value)> {
        let meta = &value["_meta"];
        let terminal_id_from_meta = meta
            .get("terminal_info")
            .and_then(|v| v["terminal_id"].as_str())
            .or_else(|| {
                meta.get("terminal_output_replace")
                    .or_else(|| meta.get("terminal_output_delta"))
                    .or_else(|| meta.get("terminal_output"))
                    .and_then(|v| v["terminal_id"].as_str())
            })
            .or_else(|| meta.get("terminal_exit").and_then(|v| v["terminal_id"].as_str()));
        if let Some(id) = terminal_id_from_meta
            && (id == call_id
                || self.terminal_tools.contains_key(call_id)
                || value["content"].as_array().is_some_and(|content| {
                    content.iter().any(|item| {
                        item["type"] == "terminal" && item["terminalId"] == id
                    })
                }))
        {
            let prior_input = self.tool_inputs.get(call_id);
            let entry = self
                .terminal_tools
                .entry(call_id.to_owned())
                .or_insert_with(|| TerminalTool {
                    id: id.to_owned(),
                    cwd: prior_input
                        .and_then(|v| v.get("cwd"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    command: prior_input
                        .and_then(|v| v.get("command"))
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    output: String::new(),
                    exit: None,
                });
            if let Some(cwd) = meta.get("terminal_info").and_then(|info| info["cwd"].as_str()) {
                entry.cwd = Some(cwd.to_owned());
            }
        }
        let terminal = self.terminal_tools.get_mut(call_id)?;
        if let Some(title) = value["title"]
            .as_str()
            .filter(|title| !title.is_empty() && *title != "bash")
        {
            terminal.command = Some(title.to_owned());
        }
        let mut output_changed = false;
        if let Some(output) = meta.get("terminal_output_replace")
            && output["terminal_id"] == terminal.id
            && let Some(data) = output["data"].as_str()
        {
            terminal.output = data.to_owned();
            output_changed = true;
        } else if let Some(output) = meta
            .get("terminal_output_delta")
            .or_else(|| meta.get("terminal_output"))
            && output["terminal_id"] == terminal.id
            && let Some(data) = output["data"].as_str()
        {
            terminal.output.push_str(data);
            output_changed = true;
        }
        if let Some(exit) = meta.get("terminal_exit")
            && exit["terminal_id"] == terminal.id
        {
            terminal.exit = Some(json!({
                "exit_code": exit["exit_code"],
                "signal": exit["signal"]
            }));
            output_changed = true;
        }
        let is_terminal_status = matches!(
            value["status"].as_str(),
            Some("completed" | "failed")
        );
        let input = if terminal.command.is_some() || terminal.cwd.is_some() {
            json!({"command": terminal.command, "cwd": terminal.cwd})
        } else {
            Value::Null
        };
        let output = if output_changed
            || (is_terminal_status && (!terminal.output.is_empty() || terminal.exit.is_some()))
        {
            json!({
                "terminal_output": terminal.output,
                "exit_code": terminal.exit.as_ref().and_then(|exit| exit.get("exit_code")),
                "signal": terminal.exit.as_ref().and_then(|exit| exit.get("signal"))
            })
        } else {
            Value::Null
        };
        Some((input, output))
    }

    async fn notification(&mut self, update: SessionUpdate) -> Result<()> {
        // Typed ACP update is the execution source; persist only the domain
        // fields used by chat and workflow.
        match update {
            SessionUpdate::AgentMessageChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.text(chunk.message_id, text.text, false).await?;
                }
            }
            SessionUpdate::AgentThoughtChunk(chunk) => {
                if let ContentBlock::Text(text) = chunk.content {
                    self.text(chunk.message_id, text.text, true).await?;
                }
            }
            SessionUpdate::ToolCall(call) => {
                self.anonymous_text = None;
                let id = call.tool_call_id.to_string();
                self.tool_names.insert(id.clone(), call.title.clone());
                if let Some(input) = &call.raw_input {
                    self.tool_inputs.insert(id.clone(), input.clone());
                }
                let mut value = serde_json::to_value(&call)?;
                redact_details(&mut value);
                let terminal = self.terminal_tool_details(&id, &value);
                let (input, output) = tool_display_values(&value, terminal.as_ref());
                self.send(Payload::Tool(event::ToolEvent {
                    call_id: id,
                    name: call.title,
                    input_json: serde_json::to_vec(input)?,
                    output_json: serde_json::to_vec(output)?,
                    complete: matches!(
                        call.status,
                        ToolCallStatus::Completed | ToolCallStatus::Failed
                    ),
                    is_error: call.status == ToolCallStatus::Failed,
                }))
                .await?;
            }
            SessionUpdate::ToolCallUpdate(call) => {
                self.anonymous_text = None;
                let id = call.tool_call_id.to_string();
                if let Some(input) = &call.fields.raw_input {
                    self.tool_inputs.insert(id.clone(), input.clone());
                }
                let mut value = serde_json::to_value(&call)?;
                redact_details(&mut value);
                let terminal = self.terminal_tool_details(&id, &value);
                if terminal.is_none()
                    && let Some(title) = value["title"].as_str()
                {
                    self.tool_names.insert(id.clone(), title.to_owned());
                }
                let name = self.tool_names.get(&id).cloned().unwrap_or_default();
                let (input, output) = tool_display_values(&value, terminal.as_ref());
                self.send(Payload::Tool(event::ToolEvent {
                    call_id: id,
                    name,
                    input_json: serde_json::to_vec(input)?,
                    output_json: serde_json::to_vec(output)?,
                    complete: matches!(
                        call.fields.status,
                        Some(ToolCallStatus::Completed | ToolCallStatus::Failed)
                    ),
                    is_error: call.fields.status == Some(ToolCallStatus::Failed),
                }))
                .await?;
            }
            SessionUpdate::ConfigOptionUpdate(update) => {
                self.send(Payload::Configuration(serde_json::to_value(
                    update.config_options,
                )?))
                .await?
            }
            SessionUpdate::UsageUpdate(usage) => {
                self.send(Payload::ContextUsage(json!({
                    "turn_id": self.turn_id,
                    "used": usage.used,
                    "size": usage.size,
                    "cost": usage.cost.map(|c| json!({
                        "amount": c.amount,
                        "currency": c.currency,
                    })),
                })))
                .await?
            }
            _ => {}
        }
        Ok(())
    }
}

impl AcpRuntime {
    pub async fn execute(
        self,
        lease: &event::RunLease,
        events: mpsc::Sender<event::ExecutionEvent>,
    ) -> Result<()> {
        let run = lease.run.as_ref().context("missing Rein run")?;
        let attempt = event::AttemptRef {
            run_id: run.id.clone(),
            attempt_id: run.attempt_id.clone(),
        };
        let control = self.control;
        let mut stream = EventStream {
            attempt,
            events,
            sequence: 0,
            text: Default::default(),
            text_order: vec![],
            anonymous_text: None,
            tool_names: Default::default(),
            tool_inputs: Default::default(),
            terminal_tools: Default::default(),
            turn_id: String::new(),
            current_state: event::RunState::Unspecified,
        };
        let mut prompt = lease.prompt.clone();
        let mut config = self.config;
        let mut instruction_id = None;
        let result = loop {
            let turn_cancel = {
                let mut state = control.0.lock().unwrap();
                let token = state.cancelled.child_token();
                state.turn_cancel = Some(token.clone());
                token
            };
            stream.turn_id = Uuid::new_v4().to_string();
            stream.send(Payload::TurnStarted(json!({"id":stream.turn_id,"prompt":prompt,"requested_config":config,"instruction_id":instruction_id}))).await?;
            let request = RunRequest {
                session: control.session_id().map(SessionId::new),
                prompt: vec![ContentBlock::Text(TextContent::new(prompt))],
                additional_directories: self.additional_directories.clone(),
                config: config.clone(),
                required_mode: self.required_mode.clone(),
                system_instructions: self.system_instructions.clone(),
                refresh_instructions: self.refresh_instructions,
                rebuild_on_writer_conflict: self.rebuild_on_writer_conflict,
                rebuild_context: self.rebuild_context.clone(),
                baseline: self.baseline.clone(),
            };
            let (sender, mut receiver) = mpsc::channel(64);
            let session_key = format!("{}:{}", run.agent_id, run.session_id);
            let execution = self.pool.run(
                &session_key,
                &self.scope,
                self.launch.clone(),
                request,
                sender,
                turn_cancel,
                self.idle_ttl,
            );
            tokio::pin!(execution);
            let mut result = None;
            let mut mode_drift = false;
            let mut open = true;
            loop {
                let next = if result.is_some() {
                    receiver.recv().await
                } else {
                    tokio::select! {
                        update = receiver.recv(), if open => update,
                        completed = &mut execution => { result = Some(completed); continue; }
                    }
                };
                let Some(next) = next else {
                    if result.is_some() {
                        break;
                    }
                    open = false;
                    continue;
                };
                match next {
                    Event::Initialized(init) => {
                        stream.send(Payload::Capabilities(init.raw)).await?
                    }
                    Event::Config(options) => {
                        stream
                            .send(Payload::Configuration(serde_json::to_value(options)?))
                            .await?
                    }
                    Event::Baseline(options) => {
                        stream
                            .send(Payload::Baseline(serde_json::to_value(options)?))
                            .await?
                    }
                    Event::Recovery(method) => stream.send(Payload::Recovery(method)).await?,
                    Event::PromptAccepted { message_id, steer } => {
                        stream
                            .send(Payload::PromptAccepted(json!({
                                "message_id": message_id,
                                "steer": steer,
                                "turn_id": stream.turn_id,
                            })))
                            .await?
                    }
                    Event::StateUpdate {
                        foreground,
                        stop_reason,
                        background,
                        usage,
                    } => {
                        stream
                            .send(Payload::SessionState(json!({
                                "foreground": foreground.as_str(),
                                "stop_reason": stop_reason,
                                "background": background,
                            })))
                            .await?;
                        if foreground == super::protocol::ForegroundState::RequiresAction
                            && stream.current_state != event::RunState::WaitingApproval
                        {
                            stream.state(event::RunState::WaitingInput).await?;
                        }
                        if let Some(usage) = usage {
                            stream
                                .send(Payload::TurnUsage(json!({
                                    "turn_id": stream.turn_id,
                                    "protocol_version": 2,
                                    "source": "v2_state_update",
                                    "usage": usage,
                                })))
                                .await?;
                            stream
                                .send(Payload::Usage(event::UsageEvent {
                                    model: String::new(),
                                    input_tokens: usage.input_tokens.unwrap_or(0),
                                    output_tokens: usage.output_tokens.unwrap_or(0),
                                    cache_read_tokens: usage.cached_read_tokens.unwrap_or(0),
                                    cache_write_tokens: usage.cached_write_tokens.unwrap_or(0),
                                }))
                                .await?;
                        }
                    }
                    Event::ReplayBoundary { replaying } => {
                        stream
                            .send(Payload::SessionState(json!({ "replaying": replaying })))
                            .await?
                    }
                    Event::AutonomousTurnStarted => {
                        let auto_id = Uuid::new_v4().to_string();
                        stream
                            .send(Payload::TurnStarted(json!({
                                "id": auto_id,
                                "prompt": "",
                                "origin": "autonomous",
                                "requested_config": config,
                                "instruction_id": Value::Null,
                            })))
                            .await?
                    }
                    Event::QuotaSnapshot(quota) => stream.send(Payload::Quota(quota)).await?,
                    Event::Session(id) => {
                        control.0.lock().unwrap().session_id = Some(id.to_string());
                        stream.state(event::RunState::Running).await?;
                    }
                    Event::Update(notification) => {
                        if matches!(stream.current_state, event::RunState::WaitingApproval | event::RunState::WaitingInput)
                            && control.0.lock().unwrap().pending.is_empty()
                        {
                            stream.state(event::RunState::Running).await?;
                        }
                        stream.notification(notification.update).await?
                    }
                    Event::ModeDrift => {
                        mode_drift = true;
                        control.0.lock().unwrap().instructions.clear();
                    }
                    Event::Permission { request, reply } => {
                        stream.anonymous_text = None;
                        let question = request.meta.as_ref().is_some_and(|meta| meta.get("rein.user_question") == Some(&Value::Bool(true)));
                        let automatic = match self.permissions {
                            _ if question => None,
                            Permissions::ReadOnly
                                if scoped_review_cli(
                                    request.tool_call.fields.raw_input.as_ref().or_else(|| {
                                        stream
                                            .tool_inputs
                                            .get(&request.tool_call.tool_call_id.to_string())
                                    }),
                                ) =>
                            {
                                Some(PermissionOptionKind::AllowOnce)
                            }
                            Permissions::ReadOnly => Some(PermissionOptionKind::RejectOnce),
                            Permissions::FullAccess => Some(PermissionOptionKind::AllowOnce),
                            Permissions::ApproveForMe
                                if matches!(
                                    request.tool_call.fields.kind,
                                    Some(ToolKind::Read | ToolKind::Search)
                                ) && request
                                    .tool_call
                                    .fields
                                    .locations
                                    .as_ref()
                                    .is_some_and(|locations| {
                                        !locations.is_empty()
                                            && locations.iter().all(|location| {
                                                location.path.canonicalize().is_ok_and(|path| {
                                                    path.starts_with(&self.launch.cwd)
                                                        || self
                                                            .additional_directories
                                                            .iter()
                                                            .any(|root| path.starts_with(root))
                                                })
                                            })
                                    }) =>
                            {
                                Some(PermissionOptionKind::AllowOnce)
                            }
                            _ => None,
                        };
                        if let Some(kind) = automatic {
                            let outcome = request
                                .options
                                .iter()
                                .find(|option| option.kind == kind)
                                .map(|option| {
                                    RequestPermissionOutcome::Selected(
                                        SelectedPermissionOutcome::new(option.option_id.clone()),
                                    )
                                })
                                .unwrap_or(RequestPermissionOutcome::Cancelled);
                            let _ = reply.send(outcome);
                        } else {
                            let id = Uuid::new_v4().to_string();
                            let mut details = serde_json::to_value(&request)?;
                            redact_details(&mut details);
                            let parameters = serde_json::to_vec(&details)?;
                            control.0.lock().unwrap().pending.insert(
                                id.clone(),
                                PendingApproval {
                                    options: request.options,
                                    reply,
                                },
                            );
                            stream
                                .send(Payload::Interaction(event::InteractionEvent {
                                    interaction_id: id,
                                    approval_required: !question,
                                    method: "session/request_permission".into(),
                                    parameters_json: parameters,
                                }))
                                .await?;
                            stream.state(if question { event::RunState::WaitingInput } else { event::RunState::WaitingApproval }).await?;
                        }
                    }
                }
            }
            stream.finish_text().await?;
            let mut result = result.context("ACP execution did not return")?;
            if mode_drift {
                result = Err(anyhow::anyhow!("Agent 原生模式已变化，已停止本轮执行，请检查权限后重新发送"));
            }
            let (turn_state, proto_ver, stop_label, msg_id) = match &result {
                Ok(response) if response.stop_reason_label.starts_with("error") => (
                    "failed",
                    Some(response.protocol_version),
                    Some(response.stop_reason_label.clone()),
                    response.message_id.clone(),
                ),
                Ok(response) if response.stop_reason == StopReason::EndTurn => (
                    "completed",
                    Some(response.protocol_version),
                    Some(response.stop_reason_label.clone()),
                    response.message_id.clone(),
                ),
                Ok(response) if response.stop_reason == StopReason::Cancelled => (
                    "cancelled",
                    Some(response.protocol_version),
                    Some(response.stop_reason_label.clone()),
                    response.message_id.clone(),
                ),
                Ok(response) => (
                    "failed",
                    Some(response.protocol_version),
                    Some(response.stop_reason_label.clone()),
                    response.message_id.clone(),
                ),
                Err(_) => ("failed", None, None, None),
            };
            if let Ok(response) = &result {
                if response.protocol_version == 1 {
                    let source = if response.usage.is_some() {
                        "v1_prompt_response"
                    } else {
                        "unknown"
                    };
                    stream
                        .send(Payload::TurnUsage(json!({
                            "turn_id": stream.turn_id,
                            "protocol_version": 1,
                            "source": source,
                            "usage": response.usage,
                        })))
                        .await?;
                    if let Some(usage) = &response.usage {
                        stream
                            .send(Payload::Usage(event::UsageEvent {
                                model: String::new(),
                                input_tokens: usage.input_tokens.unwrap_or(0),
                                output_tokens: usage.output_tokens.unwrap_or(0),
                                cache_read_tokens: usage.cached_read_tokens.unwrap_or(0),
                                cache_write_tokens: usage.cached_write_tokens.unwrap_or(0),
                            }))
                            .await?;
                    }
                } else if response.usage.is_none() {
                    stream
                        .send(Payload::TurnUsage(json!({
                            "turn_id": stream.turn_id,
                            "protocol_version": 2,
                            "source": "unknown",
                            "usage": Value::Null,
                        })))
                        .await?;
                }
            }
            stream
                .send(Payload::TurnFinished(json!({
                    "id": stream.turn_id,
                    "state": turn_state,
                    "instruction_id": instruction_id,
                    "protocol_version": proto_ver,
                    "stop_reason": stop_label,
                    "message_id": msg_id,
                })))
                .await?;
            let next = loop {
                let queued = {
                    let mut state = control.0.lock().unwrap();
                    state.pending.clear();
                    state.turn_cancel = None;
                    if state.cancelled.is_cancelled() || result.is_err() {
                        state.finished = true;
                        state.instructions.clear();
                        None
                    } else if let Some(queued) = state.instructions.pop_front() {
                        Some(queued)
                    } else {
                        state.finished = true;
                        None
                    }
                };
                match queued {
                    Some(queued) => {
                        let QueuedInstruction {
                            id,
                            prompt,
                            config,
                            ready,
                        } = queued;
                        if ready.await.is_ok() {
                            break Some((id, prompt, config));
                        }
                    }
                    None => break None,
                }
            };
            if let Some((id, next_prompt, settings)) = next {
                instruction_id = Some(id);
                prompt = next_prompt;
                config = settings;
            } else {
                break result;
            }
        };
        let (state, stopped, failure) = match result {
            Ok(response) if response.stop_reason_label.starts_with("error") => (
                event::RunState::Failed,
                true,
                Some(response.stop_reason_label),
            ),
            Ok(response) if response.stop_reason == StopReason::Cancelled => {
                (event::RunState::Cancelled, true, None)
            }
            Ok(response) if response.stop_reason == StopReason::EndTurn => {
                (event::RunState::Completed, true, None)
            }
            Ok(response) => (
                event::RunState::Failed,
                true,
                Some(format!("ACP stopped: {:?}", response.stop_reason)),
            ),
            Err(error) => {
                let cleaned = error
                    .downcast_ref::<super::pool::RunFailure>()
                    .is_some_and(|failure| failure.cleanup_confirmed);
                let state = if control.0.lock().unwrap().cancelled.is_cancelled() {
                    event::RunState::Cancelled
                } else {
                    event::RunState::Failed
                };
                (state, cleaned, Some(format!("{error:#}")))
            }
        };
        if let Some(message) = failure {
            stream
                .send(Payload::Error(event::ErrorEvent {
                    code: "acp_execution".into(),
                    message,
                }))
                .await?;
        }
        stream
            .send(Payload::Result(event::ResultEvent {
                state: state as i32,
                execution_stopped: stopped,
                ..Default::default()
            }))
            .await
    }
}

#[cfg(test)]
mod review_cli_tests {
    use super::*;
    #[test]
    fn late_stop_is_idempotent_only_for_the_finished_attempt() {
        let control = ControlHandle::default();
        let attempt = event::AttemptRef { run_id: "r".into(), attempt_id: "a".into() };
        control.prepare(attempt.clone(), None);
        control.0.lock().unwrap().finished = true;
        let mut stop = event::ControlCommand {
            command_id: "stop".into(),
            attempt: Some(attempt),
            payload: Some(control_command::Payload::Cancel(event::CancelCommand {
                reason: "task stopped".into(),
            })),
        };
        let ack = control.command(&stop).unwrap();
        assert_eq!(control.command(&stop).unwrap(), ack);
        assert!(!control.is_cancelled());
        stop.attempt.as_mut().unwrap().attempt_id = "other".into();
        assert!(control.command(&stop).is_err());
    }

    #[test]
    fn review_permission_allows_only_literal_scoped_rein_commands() {
        for command in [
            "rein context --json",
            "/bin/zsh -lc 'rein context --json'",
            "rein context checkpoint save --file checkpoint.md",
            "rein context checkpoint list --task t1",
            "rein todo review submit --outcome passed --handoff-text 'review evidence'",
        ] {
            assert!(
                scoped_review_cli(Some(&json!({"command": command}))),
                "{command}"
            );
            assert!(
                scoped_review_cli(Some(&json!({"CommandLine": command}))),
                "{command}"
            );
        }
        for command in [
            "rein daemon stop",
            "rein todo result submit --outcome passed --handoff-text 'unauthorized'",
            "touch marker",
            "cargo test",
            "rein context --json; touch marker",
            "rein todo get `touch marker`",
            "rein todo get $(touch marker)",
            "rein todo get x > marker",
            "rein todo get x | sh",
            "rein todo get x\nsh",
        ] {
            assert!(
                !scoped_review_cli(Some(&json!({"command": command}))),
                "{command}"
            );
            assert!(
                !scoped_review_cli(Some(&json!({"CommandLine": command}))),
                "{command}"
            );
        }
    }

    #[test]
    fn tool_display_values_prefers_acp_diff_content_over_empty_raw_output() {
        let value = json!({
            "rawInput": {"Path": "/tmp/a.txt", "Target": "old", "Replacement": "new"},
            "rawOutput": {},
            "content": [{
                "type": "diff",
                "path": "/tmp/a.txt",
                "oldText": "a\nold\nb\n",
                "newText": "a\nnew\nb\n"
            }]
        });
        let (input, output) = tool_display_values(&value, None);
        assert_eq!(input["Path"], "/tmp/a.txt");
        assert_eq!(output[0]["type"], "diff");
        assert_eq!(output[0]["path"], "/tmp/a.txt");
    }
}
