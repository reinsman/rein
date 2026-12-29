use super::*;
#[path = "group_address.rs"]
mod group_address;
use crate::{agents::memory, local::terminal};
use serde_json::{Value, json};
use sqlx::Row;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum GroupPart {
    All,
    Text {
        text: String,
    },
    Mention {
        agent_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
    Reference {
        kind: ReferenceKind,
        id: String,
        label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReferenceKind {
    Task,
    Spec,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum GroupTarget {
    Coordinator,
    Discussion,
    Agent { agent_id: String },
    Task { task_id: String, run_id: String },
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum GroupRouting {
    Auto,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GroupPost {
    request_id: String,
    parts: Vec<GroupPart>,
    config: Option<crate::acp::config::ConfigOverrides>,
    target: Option<GroupTarget>,
    routing: Option<GroupRouting>,
    reply_to_message_id: Option<String>,
}

fn basic_group_route(
    mut recipients: Vec<String>,
    main: Option<&str>,
    available: &[String],
) -> Result<(Vec<String>, bool)> {
    if recipients.is_empty() {
        if let Some(agent) = main {
            recipients.push(agent.to_owned());
        } else {
            ensure!(available.len() == 1, "请用 @ 选择可用成员");
            recipients.push(available[0].clone());
        }
    }
    for agent in &recipients {
        ensure!(
            available.contains(agent),
            "Agent {agent} 不可用，请重新选择"
        );
    }
    let coordinator = recipients.len() == 1 && main == recipients.first().map(String::as_str);
    Ok((recipients, coordinator))
}

#[cfg(test)]
mod routing_tests {
    use super::basic_group_route;

    #[test]
    fn basic_route_without_decision_model() {
        let cases = [
            (
                vec![],
                Some("Chris"),
                vec!["Chris", "Peter"],
                Some((vec!["Chris"], true)),
            ),
            (
                vec!["Peter"],
                Some("Chris"),
                vec!["Chris", "Peter"],
                Some((vec!["Peter"], false)),
            ),
            (
                vec!["Chris", "Peter"],
                Some("Chris"),
                vec!["Chris", "Peter"],
                Some((vec!["Chris", "Peter"], false)),
            ),
            (
                vec!["Chris"],
                Some("Chris"),
                vec!["Chris"],
                Some((vec!["Chris"], true)),
            ),
            (vec![], None, vec!["Peter"], Some((vec!["Peter"], false))),
            (vec![], None, vec!["Peter", "Alice"], None),
            (vec![], None, vec![], None),
            (vec!["Peter"], None, vec!["Alice"], None),
            (vec![], Some("Chris"), vec!["Peter"], None),
        ];
        for (mentioned, main, available, expected) in cases {
            let available = available.into_iter().map(str::to_owned).collect::<Vec<_>>();
            let actual = basic_group_route(
                mentioned.into_iter().map(str::to_owned).collect(),
                main,
                &available,
            )
            .ok();
            assert_eq!(
                actual,
                expected.map(|(ids, coordinator)| (
                    ids.into_iter().map(str::to_owned).collect(),
                    coordinator
                ))
            );
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Workflow {
    pub(crate) async fn group_history(
        &self,
        id: &str,
        before: Option<i64>,
        after: Option<i64>,
    ) -> Result<Value> {
        let (project, requirement) = self.requirement(id)?;
        let mut rows = if let Some(after) = after {
            sqlx::query(
                "SELECT sequence,id,kind,group_messages.agent_id,content,parts,run_id,created_at,
                        (SELECT substr(q.content,1,120) FROM group_messages q WHERE q.id=group_messages.reply_to_message_id) AS quote_text,
                        (SELECT q.agent_id FROM group_messages q WHERE q.id=group_messages.reply_to_message_id) AS quote_author,
                        COALESCE(group_messages.reply_to_message_id,(SELECT message_id FROM group_dispatches WHERE request_id=group_messages.id)) AS reply_to,
                        g.agent_id AS target_agent_id,g.target_task_id,g.target_session_id,g.coordinator,
                        (SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=group_messages.id) AS recipients,
                        (SELECT json_object('message_id',r.message_id,'status',r.status,'action',json(r.action),'fallback',CASE WHEN json_extract(r.decision,'$.fallback') IS NOT NULL THEN 1 ELSE 0 END,'recipients',json((SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=group_messages.id))) FROM group_message_routes r WHERE r.message_id=group_messages.id) AS route_metadata
                 FROM group_messages
                 LEFT JOIN group_dispatches g ON g.request_id=(SELECT request_id FROM group_dispatches WHERE request_id=group_messages.id OR (message_id=group_messages.id AND (coordinator=1 OR (group_messages.target IS NOT NULL AND (SELECT COUNT(*) FROM group_dispatches WHERE message_id=group_messages.id)=1))) ORDER BY rowid LIMIT 1)
                 WHERE requirement_id=? AND sequence>? ORDER BY sequence LIMIT 50",
            ).bind(id).bind(after).fetch_all(&self.local.store.pool).await?
        } else {
            sqlx::query(
                "SELECT sequence,id,kind,group_messages.agent_id,content,parts,run_id,created_at,
                        (SELECT substr(q.content,1,120) FROM group_messages q WHERE q.id=group_messages.reply_to_message_id) AS quote_text,
                        (SELECT q.agent_id FROM group_messages q WHERE q.id=group_messages.reply_to_message_id) AS quote_author,
                        COALESCE(group_messages.reply_to_message_id,(SELECT message_id FROM group_dispatches WHERE request_id=group_messages.id)) AS reply_to,
                        g.agent_id AS target_agent_id,g.target_task_id,g.target_session_id,g.coordinator,
                        (SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=group_messages.id) AS recipients,
                        (SELECT json_object('message_id',r.message_id,'status',r.status,'action',json(r.action),'fallback',CASE WHEN json_extract(r.decision,'$.fallback') IS NOT NULL THEN 1 ELSE 0 END,'recipients',json((SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=group_messages.id))) FROM group_message_routes r WHERE r.message_id=group_messages.id) AS route_metadata
                 FROM group_messages
                 LEFT JOIN group_dispatches g ON g.request_id=(SELECT request_id FROM group_dispatches WHERE request_id=group_messages.id OR (message_id=group_messages.id AND (coordinator=1 OR (group_messages.target IS NOT NULL AND (SELECT COUNT(*) FROM group_dispatches WHERE message_id=group_messages.id)=1))) ORDER BY rowid LIMIT 1)
                 WHERE requirement_id=? AND sequence<? ORDER BY sequence DESC LIMIT 51",
            ).bind(id).bind(before.unwrap_or(i64::MAX)).fetch_all(&self.local.store.pool).await?
        };
        let next = (after.is_none() && rows.len() > 50).then(|| rows[49].get::<i64, _>("sequence"));
        if after.is_none() {
            rows.truncate(50);
            rows.reverse();
        }
        let mut messages = Vec::with_capacity(rows.len());
        for row in rows {
            let parts = row
                .get::<Option<String>, _>("parts")
                .map(|text| serde_json::from_str::<Value>(&text))
                .transpose()?;
            let run_id: Option<String> = row.get("run_id");
            let mut record = None;
            if let Some(run_id) = &run_id
                && let Ok(mut run) = self.local.get(run_id, 0).await
            {
                run.prompt.clear();
                record = Some(run);
            }
            messages.push(json!({
                "id":row.get::<String,_>("id"), "sequence":row.get::<i64,_>("sequence"),
                "kind":row.get::<String,_>("kind"), "agent_id":row.get::<Option<String>,_>("agent_id"),
                "content":row.get::<String,_>("content"), "parts":parts,
                "record":record,"created_at":row.get::<i64,_>("created_at"),
                "reply_to":row.get::<Option<String>,_>("reply_to"),
                "quote_text":row.get::<Option<String>,_>("quote_text"), "quote_author":row.get::<Option<String>,_>("quote_author"),
                "target_agent_id":row.get::<Option<String>,_>("target_agent_id"),
                "recipients": serde_json::from_str::<Value>(&row.get::<String,_>("recipients"))?,
                "route":row.get::<Option<String>,_>("route_metadata").map(|value|serde_json::from_str::<Value>(&value)).transpose()?,
                "target_task_id":row.get::<Option<String>,_>("target_task_id"),
                "target_session_id":row.get::<Option<String>,_>("target_session_id"),
                "coordinator":row.get::<Option<bool>,_>("coordinator").unwrap_or(false),
            }));
        }
        type PendingDispatch = (String, String, Option<String>, Option<String>, Option<String>);
        let pending: Vec<PendingDispatch> = sqlx::query_as(
            "SELECT d.request_id,d.agent_id,r.id,d.target_task_id,d.target_session_id FROM group_dispatches d
             JOIN group_messages m ON m.id=d.message_id
             LEFT JOIN local_runs r ON r.id=COALESCE((SELECT id FROM local_runs WHERE request_id=d.request_id),(SELECT delivery.run_id FROM acp_inbox_messages inbox JOIN acp_message_deliveries delivery ON delivery.message_id=inbox.id WHERE inbox.session_id=d.target_session_id AND inbox.idempotency_key=d.request_id AND delivery.state IN ('sending','acked') ORDER BY delivery.rowid DESC LIMIT 1))
             WHERE m.requirement_id=? AND d.done=0 AND NOT EXISTS(SELECT 1 FROM group_message_routes route WHERE route.message_id=m.id AND route.status IN ('pending','awaiting_confirmation','cancelled')) ORDER BY m.sequence,d.rowid LIMIT 50",
        )
        .bind(id)
        .fetch_all(&self.local.store.pool)
        .await?;
        let mut executions = Vec::with_capacity(pending.len());
        for (request_id, agent_id, run_id, task_id, session_id) in pending {
            let run = if let Some(run_id) = run_id {
                let mut record = self.local.get(&run_id, 0).await?;
                record.prompt.clear();
                Some(record)
            } else {
                None
            };
            executions.push(json!({"id":request_id, "agent_id":agent_id, "record":run,"target_task_id":task_id,"target_session_id":session_id}));
        }
        let targets = self.group_task_targets(id).await?;
        let routing = self.group_route_status(id).await?;
        let discussion = self.group_discussion_status(id).await?;
        Ok(
            json!({"messages":messages,"next_cursor":next,"executions":executions,
                  "context":ChatContext::new(&project,&requirement,None),"main_agent":self.local.main_agent(),"task_targets":targets,"routes":routing,"discussion":discussion,"decision_enabled":crate::decision::enabled(&self.local.directory)}),
        )
    }

    pub(crate) async fn group_task_targets(&self, id: &str) -> Result<Vec<Value>> {
        let targets = sqlx::query("SELECT t.id AS task_id,json_extract(t.data,'$.title') AS title,json_extract(t.data,'$.status') AS status,r.id AS run_id,r.session_id,r.agent_id FROM workflow_tasks t JOIN local_runs r ON r.id=COALESCE(t.run_id,json_extract(t.data,'$.last_run_id')) WHERE t.requirement_id=? AND t.superseded=0 ORDER BY t.position")
            .bind(id).fetch_all(&self.local.store.pool).await?;
        Ok(targets.into_iter().map(|row| json!({"task_id":row.get::<String,_>("task_id"),"title":row.get::<String,_>("title"),"status":row.get::<String,_>("status"),"run_id":row.get::<String,_>("run_id"),"session_id":row.get::<String,_>("session_id"),"agent_id":row.get::<String,_>("agent_id")})).collect())
    }

    pub(crate) async fn post_group_chat(&self, id: &str, body: GroupPost) -> Result<Value> {
        self.post_as(id, body, None, false).await
    }

    pub(crate) async fn send_group_message(
        &self,
        id: &str,
        sender: Option<&str>,
        recipients: Vec<String>,
        text: String,
        request_id: String,
    ) -> Result<Value> {
        bounded(&text, 32000)?;
        let explicit_mention = !recipients.is_empty();
        let mut parts: Vec<_> = recipients
            .into_iter()
            .map(|agent_id| GroupPart::Mention {
                agent_id,
                label: None,
            })
            .collect();
        parts.push(GroupPart::Text { text });
        self.post_as(
            id,
            GroupPost {
                request_id,
                parts,
                config: None,
                target: None,
                routing: None,
                reply_to_message_id: None,
            },
            sender,
            explicit_mention,
        )
        .await
    }
    async fn post_as(
        &self,
        id: &str,
        body: GroupPost,
        sender: Option<&str>,
        explicit_mention: bool,
    ) -> Result<Value> {
        self.requirement(id)?;
        let request = Uuid::parse_str(&body.request_id)
            .context("无效的消息 ID")?
            .to_string();
        ensure!(body.parts.len() <= 128, "消息片段过多");
        let mut content = String::new();
        let mut recipients = Vec::new();
        for part in &body.parts {
            match part {
                GroupPart::All => content.push_str("@所有人"),
                GroupPart::Text { text } => content.push_str(text),
                GroupPart::Mention { agent_id, label } => {
                    ensure!(
                        !agent_id.is_empty() && agent_id.chars().count() <= 64,
                        "无效的 Agent 名称"
                    );
                    content.push('@');
                    content.push_str(label.as_deref().unwrap_or(agent_id));
                    if !recipients.contains(agent_id) {
                        recipients.push(agent_id.clone());
                    }
                }
                GroupPart::Reference { id, label, .. } => {
                    Uuid::parse_str(id).context("无效的引用 ID")?;
                    bounded(label, 240)?;
                    content.push('@');
                    content.push_str(label);
                }
            }
        }
        bounded(&content, 32 * 1024)?;
        ensure!(
            sender.is_none() || body.target.is_none(),
            "only users select a conversation target"
        );
        let configuration = body
            .config
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let encoded = serde_json::to_string(&body.parts)?;
        let target = body
            .target
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?
            .or_else(|| {
                (body.routing == Some(GroupRouting::Auto)).then(|| "{\"type\":\"auto\"}".to_owned())
            });
        let mut guard = self.state.lock().await;
        let mut tx = self.local.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        if sender.is_none() {
            let discarded: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM group_user_discards WHERE request_id=?)",
            )
            .bind(&request)
            .fetch_one(&mut *tx)
            .await?;
            ensure!(!discarded, "群聊消息已放弃");
        }
        if let Some((saved_id, saved_parts, author, saved_target, saved_config, saved_reply)) =
            sqlx::query_as::<_, (String, Option<String>, Option<String>, Option<String>, Option<String>, Option<String>)>(
                "SELECT requirement_id,parts,agent_id,target,request_config,reply_to_message_id FROM group_messages WHERE id=?",
            )
            .bind(&request)
            .fetch_optional(&mut *tx)
            .await?
        {
            ensure!(
                saved_id == id
                    && author.as_deref() == sender
                    && saved_parts.as_deref() == Some(&encoded)
                    && saved_target == target
                    && saved_reply == body.reply_to_message_id
                    && saved_config.as_deref().unwrap_or("null") == configuration.as_deref().unwrap_or("null"),
                "消息 ID 已用于其他内容"
            );
            return Ok(json!({"message_id":request}));
        }
        let agents = self.local.agents.list()?;
        let validate = |agent: &String| -> Result<()> {
            agents.iter().find(|a| &a.name == agent).context("agent not found")?.validate()
        };
        for agent in &recipients {
            validate(agent)?;
        }
        for part in &body.parts {
            if let GroupPart::Reference {
                kind, id: object, ..
            } = part
            {
                let visible = match kind {
                    ReferenceKind::Task => guard.tasks.iter().any(|task| {
                        task.id == *object && task.requirement_id == id && !task.superseded
                    }),
                    ReferenceKind::Spec => guard
                        .specs
                        .iter()
                        .any(|spec| spec.id == *object && spec.requirement_id == id),
                };
                ensure!(visible, "引用对象不属于当前需求或已失效");
            }
        }
        let auto =
            sender.is_none() && body.routing == Some(GroupRouting::Auto) && body.target.is_none();
        let manual = matches!(body.target, Some(GroupTarget::Discussion));
        let all = body.parts.contains(&GroupPart::All);
        ensure!(!all || auto || manual, "@所有人只支持群聊消息或讨论");
        let mut rule = None;
        let mut discussion = manual;
        let available = agents.iter().filter(|a| a.enabled).map(|a| a.name.clone()).collect::<Vec<_>>();
        if auto || manual {
            let names = agents.iter().map(|a| a.name.clone()).collect::<Vec<_>>();
            let plain = body.parts.iter().filter_map(|p| match p {
                GroupPart::Text { text } => Some(text.as_str()),
                _ => None,
            }).collect::<String>();
            let text = plain.trim();
            let broadcast = all || text.starts_with("@所有人");
            let mut topic = text.trim_start_matches("@所有人");
            let unquoted = body.reply_to_message_id.is_none()
                && !body.parts.iter().any(|part| matches!(part, GroupPart::Reference { .. }));
            if unquoted && recipients.is_empty() && !broadcast {
                let (named, rest) = group_address::named_members(text, &names);
                if !named.is_empty() {
                    recipients = named;
                    topic = rest;
                    rule = Some("named");
                }
            }
            let collective = ["大家", "所有人", "全员", "各位"].iter().any(|word|
                text.trim_start_matches(['请','让']).trim_start().starts_with(word));
            if unquoted && (broadcast || recipients.len() >= 2 || (recipients.is_empty() && collective))
                && group_address::asks_for_discussion(topic) {
                discussion = true;
            }
            if broadcast || (discussion && recipients.is_empty() && collective) {
                ensure!(!available.is_empty(), "没有可用成员");
                recipients.clone_from(&available);
                rule = Some("all");
            }
        }
        if let Some(reply) = &body.reply_to_message_id {
            let quoted = sqlx::query("SELECT m.agent_id, m.kind, d.target_task_id FROM group_messages m LEFT JOIN group_dispatches d ON d.request_id=m.id WHERE m.requirement_id=? AND m.id=?")
                .bind(id).bind(reply).fetch_optional(&mut *tx).await?.context("引用消息不属于当前需求或已失效")?;
            if recipients.is_empty()
                && body.target.is_none()
                && quoted.get::<String, _>("kind") == "assistant"
                && quoted.get::<Option<String>, _>("target_task_id").is_none()
                && let Some(agent) = quoted.get::<Option<String>, _>("agent_id")
            {
                recipients.push(agent);
            }
        }
        let discussion_members = if discussion {
            ensure!(
                recipients.len() >= 2,
                "讨论至少需要 2 位可用成员"
            );
            let limit = guard.settings.max_discussion_members as usize;
            ensure!(limit == 0 || recipients.len() <= limit, "讨论最多允许 {limit} 人，请选择成员或调整讨论人数上限");
            for agent in &recipients {
                ensure!(available.contains(agent), "讨论成员 {agent} 不可用");
                validate(agent)?;
            }
            recipients.clone()
        } else {
            Vec::new()
        };
        let mut next = None;
        if sender.is_none()
            && body.reply_to_message_id.is_none()
            && recipients.is_empty()
            && matches!(body.target, None | Some(GroupTarget::Coordinator))
            && let Some(title) = ["添加任务：", "添加任务:", "新建任务：", "新建任务:"]
                .iter()
                .find_map(|prefix| content.trim().strip_prefix(prefix))
                .map(str::trim)
                .filter(|title| !title.is_empty())
        {
            bounded(&content, 12000)?;
            let mut state = guard.clone();
            ensure!(
                !state.tasks.iter().any(|task| task.id == request),
                "消息 ID 已用于任务"
            );
            let mut task = QueueTask::new(
                id.into(),
                None,
                title.chars().take(80).collect(),
                content.clone(),
                Role::Coding,
                request.clone(),
            );
            task.id.clone_from(&request);
            let dir = self.task_dir(&task);
            fs::create_dir_all(&dir)?;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            state.tasks.push(task);
            Self::write_diff(&mut tx, Some(&guard), &state).await?;
            next = Some(state);
        }
        let classify = auto && rule.is_none() && !discussion
            && body.reply_to_message_id.is_none()
            && next.is_none()
            && crate::decision::enabled(&self.local.directory)
            && body.config.as_ref().is_none_or(|config| config.is_empty());
        let mut task_target: Option<(String, String)> = None;
        let mut coordinator = false;
        if next.is_some() || discussion {
            recipients.clear();
        } else if auto {
            match basic_group_route(recipients, guard.settings.main_agent.as_deref(), &available) {
                Ok(route) => (recipients, coordinator) = route,
                Err(_) if classify => {
                    recipients = Vec::new()
                }
                Err(error) => return Err(error),
            }
        } else if sender.is_none() && !explicit_mention {
            match &body.target {
                Some(GroupTarget::Task { task_id, run_id }) => {
                    let task = guard
                        .tasks
                        .iter()
                        .find(|task| {
                            task.id == *task_id && task.requirement_id == id && !task.superseded
                        })
                        .context("任务不属于当前需求或已失效")?;
                    let current_run = task
                        .run_id
                        .as_ref()
                        .or(task.last_run_id.as_ref())
                        .context("任务尚无执行会话")?;
                    let (agent, session): (String, String) =
                        sqlx::query_as("SELECT agent_id,session_id FROM local_runs WHERE id=?")
                            .bind(current_run)
                            .fetch_one(&mut *tx)
                            .await?;
                    let selected_session: Option<String> =
                        sqlx::query_scalar("SELECT session_id FROM local_runs WHERE id=?")
                            .bind(run_id)
                            .fetch_optional(&mut *tx)
                            .await?;
                    ensure!(
                        selected_session.as_deref() == Some(&session),
                        "任务执行会话已变化，请重新选择"
                    );
                    recipients = vec![agent];
                    task_target = Some((task_id.clone(), session));
                }
                Some(GroupTarget::Discussion) => recipients.clear(),
                Some(GroupTarget::Agent { agent_id }) => recipients = vec![agent_id.clone()],
                Some(GroupTarget::Coordinator) | None => {
                    if let Some(agent) = &guard.settings.main_agent {
                        recipients = vec![agent.clone()];
                        coordinator = true;
                    } else {
                        ensure!(body.target.is_none(), "请先配置主 Agent 或选择具体 Agent");
                    }
                }
            }
        }
        for agent in &recipients {
            validate(agent)?;
        }
        ensure!(
            body.config.is_none() || (sender.is_none() && recipients.len() == 1) || next.is_some(),
            "group configuration requires one conversation target"
        );
        let request_config = configuration.clone().unwrap_or_else(|| "null".into());
        let configuration = if next.is_some() { None } else { configuration };
        let peer = sender
            .map(|name| {
                self.local
                    .agents
                    .get(name)
                    .map(|config| config.openviking_peer_id())
            })
            .transpose()?;
        sqlx::query("INSERT INTO group_messages(id,requirement_id,kind,agent_id,peer_id,content,parts,created_at,target,request_config,reply_to_message_id) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&request).bind(id).bind(if sender.is_some(){"assistant"}else{"user"}).bind(sender).bind(peer).bind(&content).bind(&encoded).bind(now_ms() as i64).bind(&target).bind(&request_config).bind(&body.reply_to_message_id).execute(&mut *tx).await?;
        for agent in &recipients {
            sqlx::query("INSERT INTO group_dispatches(request_id,message_id,agent_id,prompt,config,target_task_id,target_session_id,coordinator) VALUES(?,?,?,?,?,?,?,?)")
                .bind(Uuid::new_v4().to_string()).bind(&request).bind(agent).bind(&content).bind(&configuration).bind(task_target.as_ref().map(|t| &t.0)).bind(task_target.as_ref().map(|t| &t.1)).bind(coordinator).execute(&mut *tx).await?;
        }
        if discussion {
            ensure!(
                self.start_group_discussion_tx(
                    &mut tx,
                    id,
                    &request,
                    &discussion_members,
                    &content,
                    discussion_members.len() as i64
                )
                .await?,
                "已有讨论，请先结束"
            );
        } else if sender.is_none() && task_target.is_none() {
            sqlx::query("INSERT OR IGNORE INTO group_discussion_inputs(discussion_id,message_id)
                SELECT id,? FROM group_discussions WHERE requirement_id=? AND state='active'
                AND (? IS NULL OR id=? OR EXISTS(SELECT 1 FROM group_discussion_turns t WHERE t.discussion_id=group_discussions.id AND t.dispatch_id=?))")
                .bind(&request).bind(id).bind(&body.reply_to_message_id).bind(&body.reply_to_message_id).bind(&body.reply_to_message_id).execute(&mut *tx).await?;
            sqlx::query("UPDATE group_discussions SET state='paused',version=version+1 WHERE requirement_id=? AND state='active' AND id IN (SELECT discussion_id FROM group_discussion_inputs WHERE message_id=?)").bind(id).bind(&request).execute(&mut *tx).await?;
        }
        if discussion || rule.is_some() {
            let action = json!({
                "kind": if discussion { "discussion" } else { "address" },
                "rule": rule.unwrap_or("mention"),
                "manual": manual,
            });
            sqlx::query("INSERT INTO group_message_routes(message_id,status,action,updated_at) VALUES(?,'dispatched',?,?)")
                .bind(&request).bind(action.to_string()).bind(now_ms() as i64)
                .execute(&mut *tx).await?;
        }
        if classify {
            sqlx::query(
                "INSERT INTO group_message_routes(message_id,status,updated_at) VALUES(?,?,?)",
            )
            .bind(&request)
            .bind("pending")
            .bind(now_ms() as i64)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        if let Some(next) = next {
            *guard = next;
        }
        self.touch();
        Ok(json!({"message_id":request}))
    }

    pub(crate) fn spawn_group_chats(&self, stop: CancellationToken) -> tokio::task::JoinHandle<()> {
        let workflow = self.clone();
        let memory_workflow = self.clone();
        let memory_stop = stop.clone();
        let memory = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(2));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = memory_stop.cancelled() => break,
                    _ = interval.tick() => {}
                }
                tokio::select! {
                    _ = memory_stop.cancelled() => break,
                    result = memory_workflow.sync_group_memory() => {
                        if let Err(error) = result { eprintln!("reind: group OpenViking sync: {error:#}"); }
                    }
                }
            }
        });
        let routing_workflow = self.clone();
        let routing_stop = stop.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(250));
            loop {
                tokio::select! {
                    _ = routing_stop.cancelled() => break,
                    _ = interval.tick() => {}
                }
                tokio::select! {
                    _ = routing_stop.cancelled() => break,
                    result = routing_workflow.route_pending_group_messages() => {
                        if let Err(error) = result { eprintln!("reind: group routing: {error:#}"); }
                    }
                }
                if let Err(error) = routing_workflow.advance_group_discussion().await {
                    eprintln!("reind: group discussion: {error:#}");
                }
            }
        });
        let mut local_rx = self.local.subscribe();
        let mut workflow_rx = self.subscribe();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(1500));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = stop.cancelled() => break,
                    _ = interval.tick() => {}
                    Ok(()) = local_rx.changed() => {}
                    Ok(()) = workflow_rx.changed() => {}
                }
                if let Err(error) = workflow.dispatch_group_chats().await {
                    eprintln!("reind: group dispatch: {error:#}");
                }
            }
            let _ = memory.await;
        })
    }

    async fn dispatch_group_chats(&self) -> Result<()> {
        let rows = sqlx::query(
            "SELECT d.request_id,d.agent_id,d.prompt,d.config,d.target_task_id,d.target_session_id,d.coordinator,d.task_followup,m.id AS message_id,m.requirement_id,r.snapshot
             FROM group_dispatches d JOIN group_messages m ON m.id=d.message_id
             LEFT JOIN local_runs r ON r.id=COALESCE((SELECT id FROM local_runs WHERE request_id=d.request_id),(SELECT delivery.run_id FROM acp_inbox_messages inbox JOIN acp_message_deliveries delivery ON delivery.message_id=inbox.id WHERE inbox.session_id=d.target_session_id AND inbox.idempotency_key=d.request_id AND delivery.state IN ('sending','acked') ORDER BY delivery.rowid DESC LIMIT 1))
             WHERE d.done=0 AND NOT EXISTS(SELECT 1 FROM group_message_routes route WHERE route.message_id=m.id AND route.status IN ('pending','awaiting_confirmation','cancelled')) AND NOT EXISTS(SELECT 1 FROM group_message_routes route JOIN group_messages earlier ON earlier.id=route.message_id WHERE route.status='pending' AND earlier.requirement_id=m.requirement_id AND earlier.sequence<m.sequence) AND d.rowid IN (
                SELECT MIN(rowid) FROM group_dispatches WHERE done=0 GROUP BY agent_id,COALESCE(target_session_id,'')
             ) ORDER BY m.sequence,d.rowid LIMIT 256",
        )
        .fetch_all(&self.local.store.pool)
        .await?;
        for row in rows {
            let request: String = row.get("request_id");
            let agent: String = row.get("agent_id");
            let id: String = row.get("requirement_id");
            let prompt: String = row.get("prompt");
            let message_id: String = row.get("message_id");
            if let Some(snapshot) = row.get::<Option<String>, _>("snapshot") {
                let run: crate::execution::LocalRun = serde_json::from_str(&snapshot)?;
                if !terminal(&run.state) {
                    continue;
                }
                let peer = self
                    .local
                    .agents
                    .get(&agent)
                    .ok()
                    .map(|config| config.openviking_peer_id())
                    .unwrap_or_else(|| agent.clone());
                let answer = self.local.final_answer(&run.run_id).await?;
                match (run.state.as_str(), answer) {
                    ("completed", Some(text)) => {
                        self.finish_group_dispatch(
                            &id,
                            &request,
                            &agent,
                            "assistant",
                            Some(&peer),
                            &text,
                            Some(&run.run_id),
                        )
                        .await?
                    }
                    ("completed", None) => {
                        self.finish_group_dispatch(
                            &id,
                            &request,
                            &agent,
                            "notice",
                            None,
                            "Agent 已完成，未返回消息。",
                            Some(&run.run_id),
                        )
                        .await?
                    }
                    _ => {
                        self.finish_group_dispatch(
                            &id,
                            &request,
                            &agent,
                            "notice",
                            None,
                            run.error.as_deref().unwrap_or("Agent 执行已停止。"),
                            Some(&run.run_id),
                        )
                        .await?
                    }
                };
                continue;
            }
            let result = async {
                let done: bool = sqlx::query_scalar("SELECT done FROM group_dispatches WHERE request_id=?").bind(&request).fetch_one(&self.local.store.pool).await?;
                if done { return Ok(()) }
                if let Some(task_id) = row.get::<Option<String>,_>("target_task_id") {
                    let session: String = row.get::<Option<String>,_>("target_session_id").context("missing task session")?;
                    let cfg = row.get::<Option<String>,_>("config").map(|value| serde_json::from_str(&value)).transpose()?.unwrap_or_default();
                    return self.dispatch_group_task(&id,(&task_id,&session),(&request,&message_id),&prompt,cfg,row.get("task_followup")).await;
                }
                let (project, requirement) = self.requirement(&id)?;
                let directory = Some(self.local.ensure_project_workspace(&project)?);
                let config = self.local.agents.get(&agent)?;
                ensure!(config.enabled, "Agent 已下线");
                let session: String = sqlx::query_scalar(
                    "INSERT INTO group_agent_sessions(requirement_id,agent_id,role,session_id) VALUES(?,?,?,?)
                     ON CONFLICT(requirement_id,agent_id,role) DO UPDATE SET session_id=session_id RETURNING session_id",
                ).bind(&id).bind(&agent).bind(if row.get::<bool,_>("coordinator") {"coordinator"} else {"group"}).bind(Uuid::new_v4().to_string())
                 .fetch_one(&self.local.store.pool).await?;
                self.local.start_with_context(agent.clone(), Some(session.clone()), prompt, request.clone(), RunContext {
                    directory, requirement_title: Some(requirement.title), project: Some(project), group_requirement_id: Some(id.clone()),
                    source_message_id: Some(message_id), role: if row.get::<bool,_>("coordinator") { crate::agent_access::RunRole::GroupCoordinator } else { crate::agent_access::RunRole::Group },
                    config: row.get::<Option<String>,_>("config").map(|value| serde_json::from_str(&value)).transpose()?.unwrap_or_default(),
                    fail_fast_if_busy: true,
                    ..Default::default()
                }).await?;
                let stopped:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM group_discussions g JOIN group_discussion_turns t ON t.discussion_id=g.id WHERE t.dispatch_id=? AND (g.state='stopped' OR (g.state='summarizing' AND g.current_dispatch<>t.dispatch_id)))").bind(&request).fetch_one(&self.local.store.pool).await?;
                if stopped { let run:Option<String>=sqlx::query_scalar("SELECT id FROM local_runs WHERE request_id=?").bind(&request).fetch_optional(&self.local.store.pool).await?;
                    if let Some(run)=run && let Ok(record)=self.local.get(&run,0).await { let _=self.cancel_run(&record.run,Uuid::new_v4().to_string()).await; } }
                Ok(())
            }.await;
            if let Err(error) = result {
                let retry = error.to_string();
                if ![
                    "active execution",
                    "capacity reached",
                    "agent is running",
                    "session is already running",
                    "task session changed or is still executing",
                    "task attempt is already closed or settled",
                    "task attempt already has a final receipt",
                ]
                .iter()
                .any(|reason| retry.contains(reason))
                {
                    self.finish_group_dispatch(
                        &id,
                        &request,
                        &agent,
                        "notice",
                        None,
                        &format!("{error:#}"),
                        None,
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }

    /// Route a group question to the exact execution session. An active task uses its
    /// existing Inbox; a settled task continues through the same TaskRun conversation.
    async fn dispatch_group_task(
        &self,
        requirement: &str,
        target: (&str, &str),
        ids: (&str, &str),
        prompt: &str,
        config: crate::acp::config::ConfigOverrides,
        followup: bool,
    ) -> Result<()> {
        let (task_id, session) = target;
        let (request, message_id) = ids;
        use crate::acp::inbox::{DeliveryMode, EnqueueInput, SenderKind};
        let state = self.snapshot().await;
        let task = state
            .tasks
            .iter()
            .find(|task| {
                task.id == task_id && task.requirement_id == requirement && !task.superseded
            })
            .context("任务已失效")?;
        let run_id = task
            .run_id
            .as_ref()
            .or(task.last_run_id.as_ref())
            .context("任务尚无执行会话")?;
        let record = self.local.get(run_id, 0).await?;
        ensure!(
            record.run.session_id == session,
            "任务执行会话已变化，请重新选择"
        );
        let message: Option<(String, String, Option<String>)> = sqlx::query_as("SELECT id,state,error FROM acp_inbox_messages WHERE session_id=? AND idempotency_key=?")
            .bind(session).bind(request).fetch_optional(&self.local.store.pool).await?;
        if task.status == TaskStatus::Running {
            if let Some((_, state, error)) = message {
                ensure!(
                    !matches!(
                        state.as_str(),
                        "failed" | "withdrawn" | "uncertain" | "cancelled"
                    ),
                    "任务消息未能送达：{}",
                    error.as_deref().unwrap_or(&state)
                );
                return Ok(());
            }
            self.send_session_inbox(
                session,
                None,
                EnqueueInput {
                    delivery_mode: DeliveryMode::Queue,
                    body: prompt.to_owned(),
                    idempotency_key: Some(request.to_owned()),
                    config_snapshot: Some(config),
                    sender_kind: SenderKind::User,
                    sender_id: String::new(),
                    task_id: Some(task_id.to_owned()),
                    attempt_id: Some(format!("{}:a{}", task.id, task.attempt)),
                    reply_to_message_id: None,
                    planning: None,
                    spec_binding: None,
                    agent_fingerprint: None,
                },
            )
            .await?;
            return Ok(());
        }
        if let Some((id, state, error)) = message {
            if state == "queued" {
                ensure!(
                    task.status == TaskStatus::Done,
                    "任务已停止或失败，未发送的问题保留在任务收件箱中"
                );
                // The task settled before claiming this question. Move it to the settled
                // conversation only after atomically withdrawing the unclaimed Inbox entry.
                let mut tx = self.local.store.pool.begin().await?;
                let withdrawn = sqlx::query("UPDATE acp_inbox_messages SET state='withdrawn',updated_at=strftime('%Y-%m-%dT%H:%M:%fZ','now') WHERE id=? AND state='queued'").bind(id).execute(&mut *tx).await?;
                if withdrawn.rows_affected() == 0 {
                    return Ok(());
                }
                sqlx::query("UPDATE group_dispatches SET task_followup=1 WHERE request_id=?")
                    .bind(request)
                    .execute(&mut *tx)
                    .await?;
                tx.commit().await?;
            } else if state == "withdrawn" && followup {
                // A previous dispatch withdrew it and has not yet started the follow-up.
            } else if matches!(state.as_str(), "delivering" | "accepted" | "delivered") {
                return Ok(());
            } else {
                bail!("任务消息未能送达：{}", error.as_deref().unwrap_or(&state));
            }
        }
        self.task_chat_with_config(
            task_id,
            run_id,
            prompt.to_owned(),
            request.to_owned(),
            Some((session, message_id)),
            config,
        )
        .await?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_group_dispatch(
        &self,
        id: &str,
        request: &str,
        agent: &str,
        kind: &str,
        peer: Option<&str>,
        text: &str,
        run: Option<&str>,
    ) -> Result<()> {
        let mut tx = self.local.store.pool.begin().await?;
        sqlx::query("INSERT OR IGNORE INTO group_messages(id,requirement_id,kind,agent_id,peer_id,content,run_id,created_at,sync_to_ov)
                     VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(request).bind(id).bind(kind).bind(agent).bind(peer).bind(text).bind(run).bind(now_ms() as i64)
            .bind(kind == "assistant").execute(&mut *tx).await?;
        if kind == "assistant"
            && let Some(run_id) = run
        {
            sqlx::query(
                "UPDATE local_sessions
                 SET group_read_sequence=MAX(
                     group_read_sequence,
                     COALESCE(
                         (SELECT sequence FROM group_messages WHERE requirement_id=? AND id=?),
                         (SELECT m.sequence FROM group_dispatches d JOIN group_messages m ON m.id=d.message_id WHERE d.request_id=?),
                         0
                     )
                 )
                 WHERE id=(SELECT session_id FROM local_runs WHERE id=?)",
            )
            .bind(id)
            .bind(request)
            .bind(request)
            .bind(run_id)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query("UPDATE group_dispatches SET done=1,prompt='' WHERE request_id=?")
            .bind(request)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        self.touch();
        Ok(())
    }

    async fn sync_group_memory(&self) -> Result<()> {
        let Some(connection_id) = memory::group_connection_id(&self.local.directory)? else {
            return Ok(());
        };
        let groups: Vec<String> = sqlx::query_scalar(
            "SELECT m.requirement_id FROM group_messages m LEFT JOIN group_ov_sessions ov
             ON ov.requirement_id=m.requirement_id AND ov.connection_id=?
             WHERE m.sync_to_ov=1 AND m.sequence>COALESCE(ov.last_sequence,0)
             GROUP BY m.requirement_id ORDER BY MIN(m.sequence)",
        )
        .bind(&connection_id)
        .fetch_all(&self.local.store.pool)
        .await?;
        for group in groups {
            if let Err(error) = self.upload_group(&group, &connection_id).await {
                eprintln!("reind: OpenViking group {group}: {error:#}");
            }
        }
        Ok(())
    }

    async fn upload_group(&self, id: &str, connection_id: &str) -> Result<()> {
        let Some((project, requirement)) = self.requirement(id).ok() else {
            return Ok(());
        };
        let saved: Option<(String,i64)> = sqlx::query_as(
            "SELECT session_id,last_sequence FROM group_ov_sessions WHERE requirement_id=? AND connection_id=?",
        ).bind(id).bind(connection_id).fetch_optional(&self.local.store.pool).await?;
        let Some(mut recording) = memory::Recording::group(
            &self.local.directory,
            connection_id,
            &ChatContext::new(&project, &requirement, None),
        )?
        else {
            return Ok(());
        };
        let mut exists = false;
        let cursor = if let Some((session, cursor)) = saved {
            if cursor > 0 || session.is_ascii() {
                recording.id = session;
            } else if recording.legacy_session_exists(&session).await? {
                recording.id = session;
                exists = true;
            } else {
                // An older daemon persisted the name before OV accepted it.
                sqlx::query("UPDATE group_ov_sessions SET session_id=? WHERE requirement_id=? AND connection_id=?")
                    .bind(&recording.id).bind(id).bind(connection_id).execute(&self.local.store.pool).await?;
            }
            cursor
        } else {
            // Store the chosen ID before contacting OV so retries also survive a rename.
            sqlx::query("INSERT INTO group_ov_sessions(requirement_id,connection_id,session_id) VALUES(?,?,?)")
                .bind(id).bind(connection_id).bind(&recording.id).execute(&self.local.store.pool).await?;
            0
        };
        if cursor == 0 && !exists {
            recording.create().await?;
        }
        let rows = sqlx::query(
            "SELECT sequence,id,kind,peer_id,content,
                    strftime('%Y-%m-%dT%H:%M:%fZ',created_at/1000.0,'unixepoch') AS created_at
             FROM group_messages
             WHERE requirement_id=? AND sync_to_ov=1 AND sequence>? ORDER BY sequence LIMIT 50",
        )
        .bind(id)
        .bind(cursor)
        .fetch_all(&self.local.store.pool)
        .await?;
        if let Some(last) = rows.last() {
            let messages = rows.iter().map(|row| {
                let kind: String = row.get("kind");
                json!({"role": if kind == "user" { "user" } else { "assistant" },
                    "content":row.get::<String,_>("content"),"peer_id":row.get::<Option<String>,_>("peer_id"),
                    "turn_id":row.get::<String,_>("id"),"created_at":row.get::<String,_>("created_at")})
            }).collect();
            recording.append_messages(messages).await?;
            sqlx::query("UPDATE group_ov_sessions SET last_sequence=? WHERE requirement_id=? AND connection_id=?")
                .bind(last.get::<i64,_>("sequence")).bind(id).bind(connection_id).execute(&self.local.store.pool).await?;
        }
        Ok(())
    }

    pub(super) async fn migrate_group_history(&self) -> Result<()> {
        let mut tx = self.local.store.pool.begin().await?;
        let migrated: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM group_migrations WHERE name='public_timeline')",
        )
        .fetch_one(&mut *tx)
        .await?;
        if !migrated {
            // Import visible legacy turns alongside task notices in chronological order.
            sqlx::query(
                "INSERT OR IGNORE INTO group_messages(id,requirement_id,kind,agent_id,content,run_id,created_at,sync_to_ov,peer_id)
                 SELECT id,requirement_id,kind,agent_id,content,run_id,created_at,upload,peer_id FROM (
                   SELECT r.id||'-user' AS id,s.chat_context->>'$.requirement_id' AS requirement_id,
                          'user' AS kind,NULL AS agent_id,substr(r.prompt,instr(r.prompt,char(10)||'USER MESSAGE:'||char(10))+15) AS content,
                          NULL AS run_id,CAST(unixepoch(r.created_at,'subsec')*1000 AS INTEGER) AS created_at,0 AS upload,NULL AS peer_id
                   FROM local_runs r JOIN local_sessions s ON s.id=r.session_id
                   WHERE s.chat_context->>'$.requirement_id' IS NOT NULL AND s.chat_context->>'$.spec_id' IS NULL
                     AND instr(r.prompt,char(10)||'USER MESSAGE:'||char(10))>0
                   UNION ALL
                   SELECT r.id||'-assistant',s.chat_context->>'$.requirement_id','assistant',r.agent_id,
                          (SELECT e.payload->>'$.event.text' FROM local_events e WHERE e.run_id=r.id
                           AND e.payload->>'$.event.type'='text' AND e.payload->>'$.event.complete'=1
                           AND COALESCE(e.payload->>'$.event.reasoning',0)=0 ORDER BY sequence DESC LIMIT 1),
                          r.id,COALESCE(r.snapshot->>'$.finished_at', CAST(unixepoch(r.created_at,'subsec')*1000 AS INTEGER)),0,NULL
                   FROM local_runs r JOIN local_sessions s ON s.id=r.session_id
                   WHERE s.chat_context->>'$.requirement_id' IS NOT NULL AND s.chat_context->>'$.spec_id' IS NULL
                     AND r.snapshot->>'$.state'='completed'
                   UNION ALL
                   SELECT value->>'$.id',value->>'$.requirement_id','system',value->>'$.agent_id',
                          value->>'$.content',NULL,value->>'$.created_at',0,'rein-system'
                   FROM workflow_state, json_each(snapshot,'$.messages')
                 ) WHERE content IS NOT NULL AND trim(content)!=''
                 ORDER BY created_at, CASE WHEN kind='user' THEN 0 ELSE 1 END, id",
            ).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO group_migrations(name) VALUES('public_timeline')")
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        self.touch();
        Ok(())
    }
}

#[path = "group_discussion.rs"]
mod group_discussion;
#[path = "group_routing.rs"]
mod group_routing;
