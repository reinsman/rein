use agent_client_protocol::v1::{ConnectionTo, schema::*};
use agent_client_protocol::{AcpAgent, Agent, Client, schema::ProtocolVersion};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let prompt = args.next().ok_or("usage: probe PROMPT COMMAND [ARGS...]")?;
    let command = args.collect::<Vec<_>>();
    let agent = AcpAgent::from_args(command)?;
    let cwd = std::env::current_dir()?;
    let restore = std::env::var("REIN_ACP_PROBE_RESTORE")
        .ok()
        .map(|value| {
            value
                .split_once(':')
                .map(|(method, id)| (method.to_owned(), id.to_owned()))
                .ok_or("restore must be load:ID or resume:ID")
        })
        .transpose()?;
    let selections = std::env::var("REIN_ACP_PROBE_CONFIG")
        .unwrap_or_default()
        .split(',')
        .filter(|item| !item.is_empty())
        .map(|item| {
            item.split_once('=')
                .map(|(id, value)| (id.to_owned(), value.to_owned()))
                .ok_or("invalid config selection")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let follow_up = std::env::var("REIN_ACP_PROBE_FOLLOW_UP").ok();
    let cancel_after = std::env::var("REIN_ACP_PROBE_CANCEL_MS")
        .ok()
        .map(|value| value.parse::<u64>())
        .transpose()?;
    let timeout_ms = std::env::var("REIN_ACP_PROBE_TIMEOUT_MS")
        .ok()
        .map(|value| value.parse::<u64>())
        .transpose()?
        .unwrap_or(120_000);
    tokio::time::timeout(
        Duration::from_millis(timeout_ms),
        Client
            .v1()
            .on_receive_notification(
                async move |notification: SessionNotification, _| {
                    println!(
                        "update {}",
                        serde_json::to_string(&notification).expect("serializable ACP update")
                    );
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, _| {
                    println!(
                        "permission {}",
                        serde_json::to_string(&request).expect("serializable permission request")
                    );
                    let rejection = request
                        .options
                        .iter()
                        .find(|option| option.kind == PermissionOptionKind::RejectOnce);
                    let outcome = match rejection {
                        Some(option) => RequestPermissionOutcome::Selected(
                            SelectedPermissionOutcome::new(option.option_id.clone()),
                        ),
                        None => RequestPermissionOutcome::Cancelled,
                    };
                    responder.respond(RequestPermissionResponse::new(outcome))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(agent, move |connection: ConnectionTo<Agent>| async move {
                let initialized = connection
                    .send_request(InitializeRequest::new(ProtocolVersion::V1))
                    .block_task()
                    .await?;
                println!(
                    "initialize {}",
                    serde_json::to_string(&initialized).expect("serializable ACP response")
                );
                let session_id = match restore {
                    Some((method, id))
                        if method == "load" && initialized.agent_capabilities.load_session =>
                    {
                        let id = SessionId::new(id);
                        let response = connection
                            .send_request(LoadSessionRequest::new(id.clone(), cwd))
                            .block_task()
                            .await?;
                        println!(
                            "load {}",
                            serde_json::to_string(&response).expect("serializable load response")
                        );
                        id
                    }
                    Some((method, id))
                        if method == "resume"
                            && initialized
                                .agent_capabilities
                                .session_capabilities
                                .resume
                                .is_some() =>
                    {
                        let id = SessionId::new(id);
                        let response = connection
                            .send_request(ResumeSessionRequest::new(id.clone(), cwd))
                            .block_task()
                            .await?;
                        println!(
                            "resume {}",
                            serde_json::to_string(&response).expect("serializable resume response")
                        );
                        id
                    }
                    Some(_) => return Err(agent_client_protocol::Error::invalid_params()),
                    None => {
                        let session = connection
                            .send_request(NewSessionRequest::new(cwd))
                            .block_task()
                            .await?;
                        println!(
                            "session {}",
                            serde_json::to_string(&session).expect("serializable ACP response")
                        );
                        session.session_id
                    }
                };
                for (id, value) in selections {
                    let updated = connection
                        .send_request(SetSessionConfigOptionRequest::new(
                            session_id.clone(),
                            SessionConfigId::new(id),
                            SessionConfigOptionValue::value_id(value),
                        ))
                        .block_task()
                        .await?;
                    println!(
                        "config {}",
                        serde_json::to_string(&updated).expect("serializable ACP config")
                    );
                }
                let response = connection
                    .send_request(PromptRequest::new(
                        session_id.clone(),
                        vec![ContentBlock::Text(TextContent::new(prompt))],
                    ))
                    .block_task();
                tokio::pin!(response);
                let response = if let Some(milliseconds) = cancel_after {
                    tokio::select! {
                        result = &mut response => result?,
                        _ = tokio::time::sleep(Duration::from_millis(milliseconds)) => {
                            connection.send_notification(CancelNotification::new(session_id.clone()))?;
                            response.await?
                        }
                    }
                } else {
                    response.await?
                };
                println!(
                    "prompt {}",
                    serde_json::to_string(&response).expect("serializable ACP response")
                );
                if let Some(follow_up) = follow_up {
                    let response = connection.send_request(PromptRequest::new(session_id.clone(), vec![ContentBlock::Text(TextContent::new(follow_up))])).block_task().await?;
                    println!("follow_up {}", serde_json::to_string(&response).expect("serializable ACP response"));
                }
                if initialized.agent_capabilities.session_capabilities.close.is_some() {
                    connection.send_request(CloseSessionRequest::new(session_id)).block_task().await?;
                    println!("close null");
                }
                Ok(())
            }),
    )
    .await??;
    Ok(())
}
