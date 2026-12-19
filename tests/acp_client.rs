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
        command: PathBuf::from(env!("CARGO_BIN_EXE_fake-acp-agent")),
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
        rebuild_context: None,
        baseline: vec![],
        config: rein::acp::config::ConfigOverrides {
            model: Some("small".into()),
            ..Default::default()
        },
    }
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
    let mut content = String::new();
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
                updated = true;
            }
            Event::Update(notification) => {
                if let SessionUpdate::AgentMessageChunk(chunk) = notification.update
                    && let ContentBlock::Text(text) = chunk.content
                {
                    content.push_str(&text.text);
                }
            }
            _ => {}
        }
    }
    assert!(updated);
    assert_eq!(content, "fake response");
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
