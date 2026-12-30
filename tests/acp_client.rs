mod support;

use agent_client_protocol::v1::schema::{
    ContentBlock, PermissionOptionKind, RequestPermissionOutcome, SelectedPermissionOutcome,
    SessionConfigOptionCategory, SessionUpdate, StopReason, TextContent,
};
use rein::acp::client::{self, Event, Launch, RunRequest};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

fn launch(directory: PathBuf) -> Launch {
    Launch {
        command: PathBuf::from(support::fake_agent()),
        args: vec![],
        mcp_servers: vec![],
        cwd: directory,
        env: BTreeMap::new(),
        startup_timeout: Duration::from_secs(5),
        cancel_grace: Duration::from_secs(2),
        turn_timeout: Duration::from_secs(5),
    }
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        session: None,
        prompt: vec![ContentBlock::Text(TextContent::new(prompt))],
        additional_directories: vec![],
        required_mode: None,
        system_instructions: String::new(),
        refresh_instructions: false,
        rebuild_on_writer_conflict: false,
        rebuild_context: None,
        baseline: vec![],
        config: rein::acp::config::ConfigOverrides {
            model: Some("small".into()),
            ..Default::default()
        },
    }
}

#[tokio::test]
async fn cancelled_probe_caller_does_not_abandon_coalesced_probe() {
    use rein::acp::pool::{ProbeKey, ProbePool};
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("trace.jsonl");
    let mut agent = launch(dir.path().into());
    agent.env.insert("REIN_FAKE_TRACE".into(), trace.as_os_str().to_owned());
    agent.env.insert("REIN_FAKE_PROBE_DELAY_MS".into(), "300".into());
    let pool = ProbePool::new(1);
    let key = ProbeKey {
        agent_id: "test".into(),
        cwd: dir.path().into(),
        config_fingerprint: "config".into(),
        auth_scope: "scope".into(),
    };
    let leader = tokio::spawn({
        let pool = pool.clone();
        let key = key.clone();
        let agent = agent.clone();
        async move { pool.probe(key, agent).await }
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while !trace.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    leader.abort();
    assert!(matches!(leader.await, Err(error) if error.is_cancelled()));
    let result = pool.probe(key.clone(), agent.clone()).await.unwrap();
    assert_eq!(result.initialized.protocol_version, 1);
    assert_eq!(std::fs::read_to_string(&trace).unwrap().matches("initialize").count(), 1);
    // A completed coalesced request must also leave the key reusable.
    pool.probe(key, agent).await.unwrap();
    assert_eq!(std::fs::read_to_string(&trace).unwrap().matches("initialize").count(), 2);
}

#[tokio::test]
async fn receives_stream_and_dynamic_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let (sender, mut receiver) = mpsc::channel(32);
    let result = client::run(
        launch(directory.path().into()),
        request("hello"),
        sender,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(result.stop_reason, StopReason::EndTurn);
    let mut chunks = Vec::new();
    let mut updated = false;
    while let Some(event) = receiver.recv().await {
        match event {
            Event::Config(options) => {
                let thought = options
                    .iter()
                    .find(|option| {
                        option.category == Some(SessionConfigOptionCategory::ThoughtLevel)
                    })
                    .unwrap();
                let value = serde_json::to_value(thought).unwrap();
                assert_eq!(value["currentValue"], "low");
                assert_eq!(value["options"].as_array().unwrap().len(), 1);
                updated = true;
            }
            Event::Update(notification) => {
                if let SessionUpdate::AgentMessageChunk(chunk) = notification.update
                    && let ContentBlock::Text(text) = chunk.content
                {
                    chunks.push(text.text);
                }
            }
            _ => {}
        }
    }
    assert!(updated);
    assert_eq!(chunks, ["fake ", "response"]);
}

#[tokio::test]
async fn invalid_configuration_or_unrecoverable_session_never_sends_prompt() {
    for case in ["invalid thought", "no restore", "missing session"] {
        let dir = tempfile::tempdir().unwrap();
        let trace = dir.path().join("trace.jsonl");
        let mut agent = launch(dir.path().into());
        agent.env.insert("REIN_FAKE_TRACE".into(), trace.as_os_str().into());
        let mut input = request("hello");
        let expected = match case {
            "invalid thought" => {
                input.config.thought_level = Some("high".into());
                "session/new"
            }
            "no restore" => {
                agent.env.insert("REIN_FAKE_NO_RESTORE".into(), "1".into());
                input.session = Some("fake-session".into());
                "initialize"
            }
            _ => {
                input.session = Some("missing-session".into());
                "session/load"
            }
        };
        let (tx, _rx) = mpsc::channel(32);
        assert!(client::run(agent, input, tx, CancellationToken::new()).await.is_err());
        let trace = std::fs::read_to_string(trace).unwrap();
        assert!(trace.contains(expected), "{case}: {trace}");
        assert!(!trace.contains("session/prompt"), "{case}: {trace}");
    }
}

#[tokio::test]
async fn malformed_stdio_fails_even_when_agent_exits_successfully() {
    let dir = tempfile::tempdir().unwrap();
    let mut agent = launch(dir.path().into());
    agent.command = "/bin/sh".into();
    agent.args = vec!["-c".into(), "printf 'not-json\\n'".into()];
    let (tx, _rx) = mpsc::channel(32);
    assert!(client::run(agent, request("hello"), tx, CancellationToken::new()).await.is_err());
}

#[tokio::test]
async fn permission_runs_without_blocking_transport() {
    let directory = tempfile::tempdir().unwrap();
    let (sender, mut receiver) = mpsc::channel(32);
    let execution = tokio::spawn(client::run(
        launch(directory.path().into()),
        request("permission"),
        sender,
        CancellationToken::new(),
    ));
    let mut received_permission = false;
    while let Some(event) = receiver.recv().await {
        if let Event::Permission { request, reply } = event {
            received_permission = true;
            let option = request
                .options
                .iter()
                .find(|option| option.kind == PermissionOptionKind::RejectOnce)
                .unwrap();
            reply
                .send(RequestPermissionOutcome::Selected(
                    SelectedPermissionOutcome::new(option.option_id.clone()),
                ))
                .unwrap();
        }
    }
    assert!(received_permission);
    assert_eq!(
        execution.await.unwrap().unwrap().stop_reason,
        StopReason::EndTurn
    );
}

#[tokio::test]
async fn dual_version_prefers_v2_falls_back_to_v1_reuses_connection_and_handles_2nd_factory_spawn() {
    let dir = tempfile::tempdir().unwrap();

    // 1. v2 Fake Agent -> negotiates v2, single process spawn
    let mut v2_launch = launch(dir.path().into());
    v2_launch
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    let trace = dir.path().join("system-prompt.jsonl");
    v2_launch.env.insert("REIN_FAKE_TRACE".into(), trace.as_os_str().into());
    v2_launch.env.insert("REIN_FAKE_SYSTEM_PROMPT".into(), "1".into());
    let probed_v2 = client::probe(v2_launch.clone()).await.unwrap();
    assert_eq!(probed_v2.initialized.protocol_version, 2);
    assert_eq!(probed_v2.spawn_count, 1);

    let (tx, mut rx) = mpsc::channel(32);
    let mut input = request("我是要你做出个demo html。独立的todo list里的卡片。");
    input.system_instructions = "Read rein context --json for planning.".into();
    let turn_v2 = client::run(v2_launch, input, tx, CancellationToken::new())
        .await
        .unwrap();
    let events: Vec<serde_json::Value> = std::fs::read_to_string(trace)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let session = events.iter().rev().find(|e| e["method"] == "session/new").unwrap();
    assert!(session["details"]["system_prompt"].to_string().contains("rein context --json"));
    let sent = events.iter().find(|e| e["method"] == "session/prompt").unwrap();
    assert_eq!(sent["details"]["blocks"], serde_json::json!([
        {"type":"text","text":"我是要你做出个demo html。独立的todo list里的卡片。"}
    ]));
    assert_eq!(turn_v2.protocol_version, 2);
    assert_eq!(turn_v2.stop_reason, StopReason::EndTurn);
    assert!(turn_v2.message_id.is_some());
    assert!(turn_v2.usage.is_some());
    let mut saw_accepted = false;
    let mut saw_idle = false;
    let mut text = String::new();
    while let Some(ev) = rx.recv().await {
        match ev {
            Event::PromptAccepted { message_id, .. } => {
                assert!(message_id.starts_with("v2-msg-"));
                saw_accepted = true;
            }
            Event::StateUpdate { foreground, .. } => {
                if foreground == rein::acp::protocol::ForegroundState::Idle {
                    saw_idle = true;
                }
            }
            Event::Update(n) => {
                if let SessionUpdate::AgentMessageChunk(chunk) = n.update
                    && let ContentBlock::Text(t) = chunk.content
                {
                    text.push_str(&t.text);
                }
            }
            _ => {}
        }
    }
    assert!(saw_accepted, "v2 must emit PromptAccepted");
    assert!(saw_idle, "v2 must emit StateUpdate(Idle)");
    assert_eq!(text, "fake v2 response");

    // 2. v1 Fake Agent (normal lossless init) -> falls back to v1 reusing SAME process (spawn_count == 1)
    let v1_launch = launch(dir.path().into());
    let probed_v1 = client::probe(v1_launch).await.unwrap();
    assert_eq!(probed_v1.initialized.protocol_version, 1);
    assert_eq!(
        probed_v1.spawn_count, 1,
        "lossless v2->v1 negotiation must reuse original connection"
    );

    // 3. v1 Fake Agent with forced 2nd factory call -> spawn_count == 2, old process reaped before new spawns
    let trace_path = dir.path().join("fallback.trace");
    let mut fallback_launch = launch(dir.path().into());
    fallback_launch
        .env
        .insert("REIN_TEST_FORCE_V2_FALLBACK".into(), "1".into());
    fallback_launch
        .env
        .insert("REIN_FAKE_TRACE".into(), trace_path.as_os_str().to_owned());
    let probed_fb = client::probe(fallback_launch).await.unwrap();
    assert_eq!(probed_fb.initialized.protocol_version, 1);
    assert_eq!(
        probed_fb.spawn_count, 2,
        "non-reusable v2 init must invoke transport factory twice"
    );
    let trace_lines: Vec<serde_json::Value> = std::fs::read_to_string(&trace_path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let pids: std::collections::BTreeSet<u64> = trace_lines
        .iter()
        .filter_map(|v| v["pid"].as_u64())
        .collect();
    assert!(
        !pids.is_empty(),
        "trace should record replacement process PID"
    );

    // 4. Unsupported version -> explicit error
    let mut unsup_v2 = launch(dir.path().into());
    unsup_v2
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    unsup_v2
        .env
        .insert("REIN_FAKE_UNSUPPORTED_VERSION".into(), "1".into());
    assert!(client::probe(unsup_v2).await.is_err());

    let mut unsup_v1 = launch(dir.path().into());
    unsup_v1
        .env
        .insert("REIN_FAKE_UNSUPPORTED_VERSION".into(), "1".into());
    assert!(client::probe(unsup_v1).await.is_err());

    // 5. Auth failure on v2 -> fails with auth error and does NOT downgrade to v1
    let auth_trace = dir.path().join("auth.trace");
    let mut auth_v2 = launch(dir.path().into());
    auth_v2
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    auth_v2.env.insert("REIN_FAKE_AUTH_FAIL".into(), "1".into());
    auth_v2
        .env
        .insert("REIN_FAKE_TRACE".into(), auth_trace.as_os_str().to_owned());
    let err = client::probe(auth_v2).await.err().expect("must fail auth");
    assert!(
        format!("{err:#}").contains("authentication required")
            || format!("{err:#}").contains("-32000"),
        "unexpected auth error: {err:#}"
    );
    let init_calls = std::fs::read_to_string(&auth_trace)
        .unwrap()
        .lines()
        .filter(|l| l.contains("\"initialize\""))
        .count();
    assert_eq!(
        init_calls, 1,
        "auth failure must NOT retry/downgrade protocol"
    );
}

#[tokio::test]
async fn v2_lifecycle_out_of_order_mid_turn_steer_requires_action_unknown_permission_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let trace_path = dir.path().join("v2.trace");
    let mut v2_launch = launch(dir.path().into());
    v2_launch
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    v2_launch
        .env
        .insert("REIN_FAKE_TRACE".into(), trace_path.as_os_str().to_owned());

    // 1. Out-of-order: StateUpdate(Idle) arrives BEFORE PromptResponse(message_id)
    let (tx, _rx) = mpsc::channel(32);
    let ooo = client::run(
        v2_launch.clone(),
        request("out-of-order"),
        tx,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(ooo.protocol_version, 2);
    assert_eq!(ooo.stop_reason, StopReason::EndTurn);
    assert!(
        ooo.message_id.as_deref().is_some_and(|m| m.starts_with("v2-msg-")),
        "must still capture delayed messageId: {ooo:?}"
    );

    // 2. Mid-turn Steer on verified v2 session: NO session/cancel, absorbed into SAME turn!
    let pool = rein::acp::pool::SessionPool::new(2);
    let (tx, mut rx) = mpsc::channel(64);
    let pool_run = pool.clone();
    let launch_run = v2_launch.clone();
    let handle = tokio::spawn(async move {
        pool_run
            .run(
                "v2:steer-test",
                "scope",
                launch_run,
                request("steer-window"),
                tx,
                CancellationToken::new(),
                Duration::from_secs(30),
            )
            .await
    });
    // Wait until PromptAccepted arrives so we know Turn is actively running on v2
    let mut accepted_ids = Vec::new();
    let mut output = String::new();
    let mut steer_sent = false;
    while let Some(ev) = rx.recv().await {
        match ev {
            Event::PromptAccepted { message_id, .. } => {
                accepted_ids.push(message_id);
                if !steer_sent {
                    steer_sent = true;
                    let mid = pool
                        .steer(
                            "v2:steer-test",
                            vec![ContentBlock::Text(TextContent::new("mid-turn-steer"))],
                        )
                        .await
                        .unwrap();
                    assert!(mid.starts_with("v2-steer-"), "unexpected steer id: {mid}");
                }
            }
            Event::Update(n) => {
                if let SessionUpdate::AgentMessageChunk(c) = n.update
                    && let ContentBlock::Text(t) = c.content
                {
                    output.push_str(&t.text);
                }
            }
            _ => {}
        }
    }
    let res = handle.await.unwrap().unwrap();
    assert_eq!(res.stop_reason, StopReason::EndTurn);
    assert_eq!(accepted_ids.len(), 2, "initial prompt + steer must both be accepted in same turn");
    assert_eq!(output, "v2 base;steered=mid-turn-steer");
    let trace_body = std::fs::read_to_string(&trace_path).unwrap();
    assert!(
        !trace_body.contains("\"session/cancel\""),
        "Steer MUST NOT send session/cancel: {trace_body}"
    );

    // 3. requires_action and unknown states
    for (prompt, expected_fg) in [
        ("requires-action", rein::acp::protocol::ForegroundState::RequiresAction),
        ("unknown-state", rein::acp::protocol::ForegroundState::Unknown),
    ] {
        let (tx, mut rx) = mpsc::channel(32);
        let run = client::run(
            v2_launch.clone(),
            request(prompt),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(run.stop_reason, StopReason::EndTurn);
        let mut saw_fg = false;
        while let Some(ev) = rx.recv().await {
            if let Event::StateUpdate { foreground, .. } = ev
                && foreground == expected_fg
            {
                saw_fg = true;
            }
        }
        assert!(saw_fg, "must observe {expected_fg:?} for {prompt}");
    }

    // 4. v2 permission callback + cancel
    let (tx, mut rx) = mpsc::channel(32);
    let perm_task = tokio::spawn(client::run(
        v2_launch.clone(),
        request("permission"),
        tx,
        CancellationToken::new(),
    ));
    let mut perm_out = String::new();
    while let Some(ev) = rx.recv().await {
        match ev {
            Event::Permission { request, reply } => {
                let opt = request
                    .options
                    .iter()
                    .find(|o| o.kind == PermissionOptionKind::AllowOnce)
                    .unwrap();
                reply
                    .send(RequestPermissionOutcome::Selected(
                        SelectedPermissionOutcome::new(opt.option_id.clone()),
                    ))
                    .unwrap();
            }
            Event::Update(n) => {
                if let SessionUpdate::AgentMessageChunk(c) = n.update
                    && let ContentBlock::Text(t) = c.content
                {
                    perm_out.push_str(&t.text);
                }
            }
            _ => {}
        }
    }
    assert_eq!(perm_task.await.unwrap().unwrap().stop_reason, StopReason::EndTurn);
    assert_eq!(perm_out, "v2 permission:allow");

    // 5. v2 explicit cancel
    let cancel_tok = CancellationToken::new();
    let cancel_trigger = cancel_tok.clone();
    let (tx, mut rx) = mpsc::channel(32);
    let cancel_task = tokio::spawn(client::run(v2_launch, request("cancel"), tx, cancel_tok));
    while let Some(ev) = rx.recv().await {
        if matches!(ev, Event::PromptAccepted { .. }) {
            cancel_trigger.cancel();
            break;
        }
    }
    let cancelled_res = cancel_task.await.unwrap().unwrap();
    assert_eq!(cancelled_res.stop_reason, StopReason::Cancelled);
    pool.shutdown().await;
}

#[tokio::test]
async fn steer_after_idle_before_prompt_ack_is_rejected_without_leaking_to_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut agent = launch(dir.path().into());
    agent.env.insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    let trace = dir.path().join("trace.jsonl");
    agent.env.insert("REIN_FAKE_TRACE".into(), trace.as_os_str().to_owned());
    let pool = rein::acp::pool::SessionPool::new(1);
    let (tx, mut rx) = mpsc::channel(32);
    let first = tokio::spawn({
        let pool = pool.clone();
        let agent = agent.clone();
        async move { pool.run("agent:session", "scope", agent, request("out-of-order"), tx, CancellationToken::new(), Duration::from_secs(30)).await }
    });
    let mut session = None;
    while let Some(event) = rx.recv().await {
        match event {
            Event::Session(id) => session = Some(id),
            Event::StateUpdate { foreground: rein::acp::protocol::ForegroundState::Idle, .. } => break,
            _ => {}
        }
    }
    let steer = tokio::time::timeout(Duration::from_secs(2), pool.steer("agent:session", vec![ContentBlock::Text(TextContent::new("must-not-cross-turn"))])).await.unwrap();
    assert!(steer.is_err());
    assert_eq!(first.await.unwrap().unwrap().stop_reason, StopReason::EndTurn);
    let mut next = request("hello");
    next.session = session;
    let (tx, _rx) = mpsc::channel(32);
    assert_eq!(pool.run("agent:session", "scope", agent, next, tx, CancellationToken::new(), Duration::from_secs(30)).await.unwrap().stop_reason, StopReason::EndTurn);
    assert!(!std::fs::read_to_string(trace).unwrap().contains("must-not-cross-turn"));
    pool.shutdown().await;
}

#[tokio::test]
async fn v2_background_work_blocks_eviction_handles_anomaly_timeout_stop_and_replay_gate() {
    let dir = tempfile::tempdir().unwrap();
    let (obs_tx, mut obs_rx) = tokio::sync::mpsc::unbounded_channel();
    let pool = rein::acp::pool::SessionPool::with_observer(1, obs_tx);

    // 1. bg-active blocks idle eviction when capacity = 1, and explicit close reaps background child
    let child_pid_path = dir.path().join("bg-stop.pid");
    let mut v2_launch = launch(dir.path().into());
    v2_launch
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    v2_launch.env.insert(
        "REIN_FAKE_CHILD_PID".into(),
        child_pid_path.as_os_str().to_owned(),
    );
    let (tx, _rx) = mpsc::channel(32);
    let res = pool
        .run(
            "v2:bg-1",
            "scope",
            v2_launch.clone(),
            request("bg-active"),
            tx,
            CancellationToken::new(),
            Duration::from_secs(30),
        )
        .await
        .unwrap();
    assert_eq!(res.stop_reason, StopReason::EndTurn);
    let status = pool.session_status("v2:bg-1").await.unwrap();
    assert!(status.background_busy, "active background work must block idle eviction");

    // A second session cannot evict bg-1 while its background work is active
    let (tx2, _rx2) = mpsc::channel(32);
    let evicted = pool
        .run(
            "v2:bg-2",
            "scope",
            v2_launch.clone(),
            request("hello"),
            tx2,
            CancellationToken::new(),
            Duration::from_secs(30),
        )
        .await;
    assert!(evicted.is_err(), "active background session must not be evicted as idle");

    // Explicit stop/close cancels and reaps the spawned background process group
    let bg_pid = std::fs::read_to_string(&child_pid_path)
        .unwrap()
        .trim()
        .to_owned();
    pool.close("v2:bg-1").await.unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let alive = std::process::Command::new("kill")
        .args(["-0", &bg_pid])
        .status()
        .unwrap()
        .success();
    assert!(!alive, "explicit stop must reap background child process group");

    // 2. bg-active with short background timeout -> emits BackgroundTimedOut and reaps child
    let timeout_pid_path = dir.path().join("bg-timeout.pid");
    let mut timeout_launch = launch(dir.path().into());
    timeout_launch
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    timeout_launch
        .env
        .insert("REIN_BACKGROUND_TIMEOUT_MS".into(), "150".into());
    timeout_launch.env.insert(
        "REIN_FAKE_CHILD_PID".into(),
        timeout_pid_path.as_os_str().to_owned(),
    );
    let (tx, _rx) = mpsc::channel(32);
    pool.run(
        "v2:bg-timeout",
        "scope",
        timeout_launch,
        request("bg-active"),
        tx,
        CancellationToken::new(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();
    let timed_out_ev = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(ev) = obs_rx.recv().await {
            if matches!(
                ev,
                rein::acp::pool::BackgroundSessionEvent::BackgroundTimedOut { .. }
            ) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(timed_out_ev, "background timeout must emit BackgroundTimedOut");
    tokio::time::sleep(Duration::from_millis(120)).await;
    let tpid = std::fs::read_to_string(&timeout_pid_path)
        .unwrap()
        .trim()
        .to_owned();
    assert!(
        !std::process::Command::new("kill")
            .args(["-0", &tpid])
            .status()
            .unwrap()
            .success(),
        "timed-out background child must be reaped"
    );

    // 3. bg-omit-after-active -> anomalous state preserves last_known and blocks eviction
    let mut plain_v2 = launch(dir.path().into());
    plain_v2
        .env
        .insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    let (tx, mut rx) = mpsc::channel(32);
    pool.run(
        "v2:bg-anom",
        "scope",
        plain_v2.clone(),
        request("bg-omit-after-active"),
        tx,
        CancellationToken::new(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();
    let mut saw_anomalous = false;
    while let Some(ev) = rx.recv().await {
        if let Event::StateUpdate {
            background: rein::acp::protocol::BackgroundStatus::Anomalous { last_known, .. },
            ..
        } = ev
        {
            assert_eq!(last_known.len(), 1);
            saw_anomalous = true;
        }
    }
    assert!(saw_anomalous, "omitting background after active must record Anomalous");
    assert!(pool.session_status("v2:bg-anom").await.unwrap().background_busy);
    pool.close("v2:bg-anom").await.unwrap();

    // 4. bg-empty -> NOT blocking eviction
    let (tx, _rx) = mpsc::channel(32);
    pool.run(
        "v2:bg-empty",
        "scope",
        plain_v2.clone(),
        request("bg-empty"),
        tx,
        CancellationToken::new(),
        Duration::from_secs(30),
    )
    .await
    .unwrap();
    assert!(!pool.session_status("v2:bg-empty").await.unwrap().background_busy);
    pool.close("v2:bg-empty").await.unwrap();

    // A missing replay boundary fails recovery instead of sending a fresh prompt into replay.
    let mut missing_boundary = plain_v2.clone();
    let replay_trace = dir.path().join("missing-replay.trace");
    missing_boundary.env.insert("REIN_FAKE_TRACE".into(), replay_trace.as_os_str().to_owned());
    missing_boundary.env.insert("REIN_TEST_V2_REPLAY_FROM_START".into(), "1".into());
    missing_boundary.env.insert("REIN_FAKE_MISSING_REPLAY_COMPLETE".into(), "1".into());
    missing_boundary.startup_timeout = Duration::from_millis(500);
    let mut missing_req = request("must-not-send-during-replay");
    missing_req.session = Some(agent_client_protocol::v1::schema::SessionId::new("fake-v2-session"));
    let (tx, _rx) = mpsc::channel(32);
    assert!(client::run(missing_boundary, missing_req, tx, CancellationToken::new()).await.is_err());
    assert!(!std::fs::read_to_string(replay_trace).unwrap().contains("session/prompt"));

    // 5. v2 session/resume with replayFrom -> gates output on ReplayComplete and does NOT leak replayed chunks
    let mut replay_v2 = plain_v2;
    replay_v2
        .env
        .insert("REIN_TEST_V2_REPLAY_FROM_START".into(), "1".into());
    let mut req = request("hello");
    req.session = Some(agent_client_protocol::v1::schema::SessionId::new(
        "fake-v2-session",
    ));
    let (tx, mut rx) = mpsc::channel(32);
    let r = client::run(replay_v2, req, tx, CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r.stop_reason, StopReason::EndTurn);
    let mut boundaries = Vec::new();
    let mut output = String::new();
    while let Some(ev) = rx.recv().await {
        match ev {
            Event::ReplayBoundary { replaying } => boundaries.push(replaying),
            Event::Update(n) => {
                if let SessionUpdate::AgentMessageChunk(c) = n.update
                    && let ContentBlock::Text(t) = c.content
                {
                    output.push_str(&t.text);
                }
            }
            _ => {}
        }
    }
    assert_eq!(boundaries, vec![true, false], "must gate on ReplayComplete");
    assert_eq!(
        output, "fake v2 response",
        "replayed chunks must be suppressed before ReplayComplete"
    );

    pool.shutdown().await;
}

#[tokio::test]
async fn live_autonomous_turn_gates_next_prompt_before_observer_persistence() {
    use rein::acp::pool::{BackgroundSessionEvent, SessionPool};
    let dir = tempfile::tempdir().unwrap();
    let (observer, mut updates) = mpsc::unbounded_channel();
    let pool = SessionPool::with_observer(1, observer);
    let mut agent = launch(dir.path().into());
    agent.env.insert("REIN_FAKE_ACP_VERSION".into(), "2".into());
    agent.env.insert("REIN_FAKE_AUTONOMOUS_MS".into(), "800".into());
    let (tx, mut events) = mpsc::channel(32);
    let ttl = Duration::from_secs(10);
    pool.run("auto", "scope", agent.clone(), request("autonomous-after-idle"),
        tx, CancellationToken::new(), ttl).await.unwrap();
    let mut next = request("next");
    while let Some(event) = events.recv().await {
        if let Event::Session(id) = event {
            next.session = Some(id);
            break;
        }
    }
    assert!(next.session.is_some());
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(update) = updates.recv().await {
            if matches!(update, BackgroundSessionEvent::AutonomousTurnStarted { .. }) {
                return;
            }
        }
        panic!("observer closed");
    }).await.unwrap();
    let (tx, _events) = mpsc::channel(32);
    let run = pool.run("auto", "scope", agent, next, tx, CancellationToken::new(), ttl);
    tokio::pin!(run);
    assert!(tokio::time::timeout(Duration::from_millis(150), &mut run).await.is_err());
    assert_eq!(run.await.unwrap().stop_reason, StopReason::EndTurn);
    pool.shutdown().await;
}
