use super::*;

impl Workflow {
    /// Read the persisted dispatches, including later discussion turns whose
    /// message_id points at the previous speaker rather than the user's post.
    pub(crate) async fn group_delivery(&self, id: &str, message: &str) -> Result<Value> {
        self.requirement(id)?;
        let mut tx = self.local.store.pool.begin().await?;
        let row = sqlx::query(
            "SELECT r.status,r.action,json_extract(r.decision,'$.fallback') AS fallback,
                    g.members,g.state,m.reply_to_message_id,
                    EXISTS(SELECT 1 FROM json_each(m.parts) WHERE value->>'$.type'='mention') AS mentioned
             FROM group_messages m LEFT JOIN group_message_routes r ON r.message_id=m.id
             LEFT JOIN group_discussions g ON g.id=m.id
             WHERE m.id=? AND m.requirement_id=? AND m.kind='user'",
        )
        .bind(message).bind(id).fetch_optional(&mut *tx).await?.context("群消息不存在")?;
        let status = row.get::<Option<String>, _>("status").unwrap_or_else(|| "dispatched".into());
        let action = row.get::<Option<String>, _>("action")
            .map(|a| serde_json::from_str::<Value>(&a)).transpose()?.unwrap_or_default();
        let members = row.get::<Option<String>, _>("members")
            .map(|m| serde_json::from_str::<Vec<String>>(&m)).transpose()?.unwrap_or_default();
        let mut deliveries = Vec::new();
        let mut main = false;
        let mut task = false;
        // Proposed recipients are not deliveries until routing is settled.
        if !matches!(status.as_str(), "pending" | "awaiting_confirmation" | "cancelled") {
            let rows = sqlx::query(
                "SELECT d.agent_id,d.coordinator,d.target_task_id,t.is_summary,
                    CASE WHEN reply.kind='assistant' THEN 'replied'
                         WHEN d.done THEN 'failed'
                         WHEN l.id IS NOT NULL OR d.task_followup THEN 'running'
                         ELSE 'queued' END AS progress
                 FROM group_dispatches d
                 LEFT JOIN group_discussion_turns t ON t.dispatch_id=d.request_id
                 LEFT JOIN group_messages reply ON reply.id=d.request_id
                 LEFT JOIN local_runs l ON l.request_id=d.request_id
                 WHERE d.message_id=? OR d.request_id IN
                     (SELECT dispatch_id FROM group_discussion_turns WHERE discussion_id=?)
                 ORDER BY d.rowid",
            )
            .bind(message).bind(message).fetch_all(&mut *tx).await?;
            for item in rows {
                main |= item.get::<bool, _>("coordinator");
                task |= item.get::<Option<String>, _>("target_task_id").is_some();
                deliveries.push(json!({
                    "agent_id": item.get::<String, _>("agent_id"),
                    "state": item.get::<String, _>("progress"),
                    "summary": item.get::<Option<bool>, _>("is_summary").unwrap_or(false),
                }));
            }
        }
        tx.commit().await?;
        let rule = action["rule"].as_str().unwrap_or_else(|| {
            if task { "task" }
            else if row.get::<bool,_>("mentioned") { "mention" }
            else if row.get::<Option<String>,_>("reply_to_message_id").is_some() { "reply" }
            else if main { "main" }
            else { "direct" }
        });
        Ok(json!({
            "rule":rule, "status":status, "action":action["kind"],
            "fallback":row.get::<Option<String>,_>("fallback"),
            "discussion":row.get::<Option<String>,_>("state"),
            "members":members, "deliveries":deliveries
        }))
    }

    pub(crate) async fn group_route_status(&self, id: &str) -> Result<Vec<Value>> {
        let rows = sqlx::query("SELECT r.message_id,r.status,r.action,r.updated_at, CASE WHEN json_extract(r.decision,'$.fallback') IS NOT NULL THEN 1 ELSE 0 END AS fallback,(SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=m.id) AS recipients FROM group_message_routes r JOIN group_messages m ON m.id=r.message_id WHERE m.requirement_id=? AND (r.status IN ('pending','awaiting_confirmation','stopping') OR r.message_id IN (SELECT recent.message_id FROM group_message_routes recent JOIN group_messages message ON message.id=recent.message_id WHERE message.requirement_id=m.requirement_id ORDER BY message.sequence DESC LIMIT 100)) ORDER BY m.sequence DESC")
            .bind(id).fetch_all(&self.local.store.pool).await?;
        rows.into_iter().map(|row| Ok(json!({
            "message_id":row.get::<String,_>("message_id"),
            "status":row.get::<String,_>("status"),
            "action":row.get::<Option<String>,_>("action").map(|value|serde_json::from_str::<Value>(&value)).transpose()?,
            "updated_at":row.get::<i64,_>("updated_at"),"fallback":row.get::<bool,_>("fallback"),"recipients":serde_json::from_str::<Value>(&row.get::<String,_>("recipients"))?
        }))).collect()
    }

    pub(crate) async fn group_decision_audit(&self, id: &str) -> Result<Value> {
        self.requirement(id)?;
        let rows=sqlx::query("SELECT r.message_id,r.status,r.decision,r.action,r.updated_at,(SELECT json_group_array(agent_id) FROM group_dispatches WHERE message_id=m.id) AS recipients FROM group_message_routes r JOIN group_messages m ON m.id=r.message_id WHERE m.requirement_id=? ORDER BY m.sequence DESC LIMIT 500").bind(id).fetch_all(&self.local.store.pool).await?;
        let mut entries = Vec::new();
        let mut elapsed = Vec::new();
        let mut fallback = 0;
        for row in rows {
            let decision = row
                .get::<Option<String>, _>("decision")
                .map(|v| serde_json::from_str::<Value>(&v))
                .transpose()?;
            if let Some(value) = &decision {
                if let Some(ms) = value["elapsed_ms"].as_u64() {
                    elapsed.push(ms)
                }
                if value["fallback"].is_string() {
                    fallback += 1
                }
            }
            let mut action = row
                .get::<Option<String>, _>("action")
                .map(|value| serde_json::from_str::<Value>(&value))
                .transpose()?;
            if let Some(value) = action.as_mut().and_then(Value::as_object_mut) {
                value.remove("title");
            }
            entries.push(json!({"message_id":row.get::<String,_>("message_id"),"status":row.get::<String,_>("status"),"decision":decision,"action":action,"recipients":serde_json::from_str::<Value>(&row.get::<String,_>("recipients"))?,"updated_at":row.get::<i64,_>("updated_at")}));
        }
        elapsed.sort_unstable();
        let percentile = |p: usize| {
            elapsed
                .get((elapsed.len() * p).div_ceil(100).saturating_sub(1))
                .copied()
        };
        let turns:Vec<(String,String,String)>=sqlx::query_as("SELECT t.discussion_id,t.dispatch_id,t.decision FROM group_discussion_turns t JOIN group_discussions g ON g.id=t.discussion_id WHERE g.requirement_id=? AND t.decision IS NOT NULL ORDER BY t.rowid DESC LIMIT 500").bind(id).fetch_all(&self.local.store.pool).await?;
        let discussion_decisions=turns.into_iter().map(|(discussion,dispatch,decision)|Ok(json!({"discussion_id":discussion,"dispatch_id":dispatch,"decision":serde_json::from_str::<Value>(&decision)?}))).collect::<Result<Vec<_>>>()?;
        Ok(
            json!({"entries":entries,"discussion_decisions":discussion_decisions,"fallback_count":fallback,"p50_ms":percentile(50),"p95_ms":percentile(95)}),
        )
    }

    async fn insert_route_notice(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        text: &str,
    ) -> Result<()> {
        sqlx::query("INSERT INTO group_messages(id,requirement_id,kind,content,created_at,sync_to_ov) VALUES(?,?,'notice',?,?,0)")
            .bind(Uuid::new_v4().to_string()).bind(id).bind(text).bind(now_ms() as i64)
            .execute(&mut **tx).await?;
        Ok(())
    }

    pub(super) async fn route_pending_group_messages(&self) -> Result<()> {
        // Pending is the recoverable queue state. Workers do not claim external effects until
        // a transaction checks the current status; restart simply retries unfinished evaluations.
        self.finish_pending_route_stops().await?;
        let pending: Vec<String> = sqlx::query_scalar("SELECT m.id FROM group_message_routes r JOIN group_messages m ON m.id=r.message_id WHERE r.status='pending' AND m.sequence=(SELECT MIN(earlier.sequence) FROM group_message_routes queued JOIN group_messages earlier ON earlier.id=queued.message_id WHERE earlier.requirement_id=m.requirement_id AND queued.status='pending') ORDER BY m.sequence LIMIT 4").fetch_all(&self.local.store.pool).await?;
        let mut workers = tokio::task::JoinSet::new();
        for request in pending {
            let workflow = self.clone();
            workers.spawn(async move {
                let result = workflow.route_one_group_message(&request).await;
                (request, result)
            });
        }
        while let Some(result) = workers.join_next().await {
            let (request, result) = result?;
            if let Err(error) = result {
                eprintln!("reind: route {request}: {error:#}");
                sqlx::query("UPDATE group_message_routes SET status='dispatched',decision=?,updated_at=? WHERE message_id=? AND status='pending'").bind(json!({"fallback":"route_failed"}).to_string()).bind(now_ms() as i64).bind(request).execute(&self.local.store.pool).await?;
                self.touch();
            }
        }
        Ok(())
    }

    async fn finish_pending_route_stops(&self) -> Result<()> {
        let stops: Vec<(String, String)> = sqlx::query_as(
            "SELECT message_id,action FROM group_message_routes WHERE status='stopping'",
        )
        .fetch_all(&self.local.store.pool)
        .await?;
        for (message, action) in stops {
            let action: Value = serde_json::from_str(&action)?;
            let run = if let Some(run) = action["run_id"].as_str() {
                Some(run.to_owned())
            } else if let Some(request) = action["stop_request_id"].as_str() {
                sqlx::query_scalar("SELECT id FROM local_runs WHERE request_id=?")
                    .bind(request)
                    .fetch_optional(&self.local.store.pool)
                    .await?
            } else {
                None
            };
            if let Some(run) = run && let Ok(record) = self.local.get(&run, 0).await {
                self.cancel_run(&record.run, message.clone()).await?;
            }
            sqlx::query("UPDATE group_message_routes SET status='dispatched',updated_at=? WHERE message_id=? AND status='stopping'").bind(now_ms() as i64).bind(message).execute(&self.local.store.pool).await?;
            self.touch();
        }
        Ok(())
    }

    async fn route_one_group_message(&self, request_id: &str) -> Result<()> {
        let Some(row) = sqlx::query("SELECT m.id,m.requirement_id,m.content,m.parts,m.sequence,r.status FROM group_message_routes r JOIN group_messages m ON m.id=r.message_id WHERE m.id=? AND r.status='pending'").bind(request_id)
            .fetch_optional(&self.local.store.pool).await? else { return Ok(()) };
        let initial_status: String = row.get("status");
        let request: String = row.get("id");
        let id: String = row.get("requirement_id");
        let original: String = row.get("content");
        let parts: Vec<GroupPart> = serde_json::from_str(&row.get::<String, _>("parts"))?;
        let seq: i64 = row.get("sequence");
        let mut mentioned: Vec<String> = parts
            .iter()
            .filter_map(|part| match part {
                GroupPart::Mention { agent_id, .. } => Some(agent_id.clone()),
                _ => None,
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        mentioned.retain(|id| seen.insert(id.clone()));
        let referenced_tasks: Vec<String> = parts
            .iter()
            .filter_map(|part| match part {
                GroupPart::Reference {
                    kind: ReferenceKind::Task,
                    id,
                    ..
                } => Some(id.clone()),
                _ => None,
            })
            .collect();
        let available: Vec<String> = self
            .local
            .agents
            .list()?
            .into_iter()
            .filter(|a| a.enabled)
            .map(|a| a.name)
            .collect();
        let snapshot = self.snapshot().await;
        let main = snapshot.settings.main_agent.clone();
        let recent: Vec<(String, Option<String>, String)> = sqlx::query_as(
            "SELECT kind,agent_id,substr(content,1,1200) FROM group_messages
             WHERE requirement_id=?1 AND sequence<?2 AND (kind IN ('user','assistant')
                OR id IN (SELECT id FROM workflow_messages WHERE requirement_id=?1))
             ORDER BY sequence DESC LIMIT 6",
        )
        .bind(&id)
        .bind(seq)
        .fetch_all(&self.local.store.pool)
        .await?;
        let mut candidates = serde_json::Map::new();
        for (index, agent) in available.iter().enumerate() {
            candidates.insert(format!("a{index}"), json!(agent));
        }
        candidates.insert("none".into(), json!("不明确或无对应成员"));
        let retry_candidates: Vec<_> = snapshot
            .tasks
            .iter()
            .filter(|task| {
                task.requirement_id == id
                    && !task.superseded
                    && task.status == TaskStatus::Todo
                    && (task.error.is_some() || task.attempt > 0 && task.paused)
                    && mentioned.len() == 1
                    && task.agent_id.as_ref().or(task.preferred_agent.as_ref()) == mentioned.first()
                    && task
                        .delegation
                        .as_ref()
                        .is_none_or(|origin| !origin.cancelled)
            })
            .collect();
        let candidates_for_request = if referenced_tasks.is_empty() {
            retry_candidates.clone()
        } else {
            snapshot.tasks.iter().filter(|task| {
                task.requirement_id == id && !task.superseded && referenced_tasks.contains(&task.id)
            }).collect()
        };
        let tasks: Vec<_> = candidates_for_request.iter().enumerate().map(|(index,task)| {
            let error = task.error.as_ref().map(|err| err.chars().take(180).collect::<String>());
            json!({"key":format!("t{index}"),"title":task.title,"status":task.status,"paused":task.paused,"error":error})
        }).collect();
        let pending_discussion:Option<(String,String,i64,String)>=sqlx::query_as("SELECT g.id,root.content,g.version,g.members FROM group_discussions g JOIN group_discussion_inputs i ON i.discussion_id=g.id JOIN group_messages root ON root.id=g.id WHERE i.message_id=? AND g.state='paused' AND i.applied=0").bind(&request).fetch_optional(&self.local.store.pool).await?;
        let mut questions = json!({
            "intent":crate::decision::choice("选择本条用户消息的主要意图。只根据当前消息判断。估时、假设、可行性问题归咨询。否定未来工作且未指定已有任务时归咨询或无法判断。多个执行人分别承担工作、存在顺序依赖或需要拆解时归规划。",json!({
                "consult":"询问意见或分析","create_task":"明确要求执行单一独立工作目标，不涉及多项工作拆分、多人分工或依赖规划","task_status":"查询任务状态","task_reply":"明确补充现有任务的执行要求","stop_task":"明确要求停止证据中已有的特定任务","retry_task":"重试现有任务","reassign_task":"改派现有任务","plan":"安排多项工作、多人分工、顺序依赖、任务拆解或复杂规划","discuss":"明确要求多人相互讨论","none":"无法判断"
            })),
            "recipient":crate::decision::choice("判断唯一明确的回答者或执行人，可结合最近答复判断续聊。无法唯一确定选 none。", Value::Object(candidates)),
            "atomic":crate::decision::choice("只判断用户是否明确要求一个可作为独立任务执行的目标或一个现有任务操作。技术细节由执行者补充，不要求完整的实现说明。多个任务、多人分工、有依赖顺序、咨询均不属于单项操作。",json!({"yes":"明确的单个工作目标或现有任务的单个操作，实施细节可由执行者决定","no":"多个任务、多人分工、先后依赖、咨询或未要求执行","none":"不确定"})),
            "interaction":crate::decision::choice("判断用户希望的互动形式。单个成员点名或承接单人话题使用单人。多个成员各自给意见时分别回答。明确要求成员相互交换和评价观点时才是讨论。",json!({"parallel":"分别回答","discussion":"互相讨论","single":"单人","none":"不确定"})),
            "continuity":crate::decision::choice("判断当前话语与最近答复的话题是否相同。诸如“那 WAL 呢？”、“那性能呢？”、“还有什么风险？”等省略式追问，前一句答复能够补全所指内容时属于延续。要求新任务或引入不同主题属于转换话题。",json!({"continue":"明确延续","new":"新问题或改换对象","none":"不确定"}))
        });
        let specs: Vec<_> = parts
            .iter()
            .filter_map(|part| match part {
                GroupPart::Reference {
                    kind: ReferenceKind::Spec,
                    label,
                    ..
                } => Some(label),
                _ => None,
            })
            .collect();
        if pending_discussion.is_some() {
            questions["discussion_context"] = crate::decision::choice(
                "判断用户消息是否针对暂停的讨论：补充约束、指定下一位成员、要求总结，或开启新的话题。",
                json!({"continue":"补充讨论约束或指定下一位发言者","summary":"要求总结讨论","finish":"采纳讨论结论并明确要求实施","new":"新话题","none":"不确定"}),
            );
        }
        let state = json!({"message":original,"mentions":mentioned,"main_agent":main,"members":available,"coding_agents":snapshot.settings.coding_agents,"review_agents":snapshot.settings.review_agents,"tasks":tasks,"specs":specs,"recent_newest_first":recent,"discussion_topic":pending_discussion.as_ref().map(|(_,topic,_,_)|topic)});
        let evaluated = crate::decision::evaluate(&self.local.directory, state, questions).await;
        let mut decision =
            evaluated.unwrap_or_else(|_| json!({"fallback":"unavailable_or_invalid"}));
        decision["policy_version"] = json!("group-v2");
        decision["mode"] = json!("enhanced");
        let apply = initial_status == "pending" && crate::decision::enabled(&self.local.directory);
        let guard = self.state.lock().await;
        let mut tx = self.local.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        let status: Option<String> =
            sqlx::query_scalar("SELECT status FROM group_message_routes WHERE message_id=?")
                .bind(&request)
                .fetch_optional(&mut *tx)
                .await?;
        if status.as_deref() != Some(initial_status.as_str()) {
            return Ok(());
        }
        let mut action = None;
        let mut result_status = "dispatched";
        let raw_intent = crate::decision::accepted(&decision, "intent");
        let atomic_choice = crate::decision::accepted(&decision, "atomic");
        let planning_probability = decision["answers"]["intent"]["probabilities"]["create_task"]
            .as_f64()
            .unwrap_or(0.0)
            + decision["answers"]["intent"]["probabilities"]["plan"]
                .as_f64()
                .unwrap_or(0.0);
        // These outcomes refer to the same work request, separated by complexity. A split
        // distribution plus a clear non-atomic judgment can still safely request planning.
        let intent = if atomic_choice == Some("no") && planning_probability >= 0.85 {
            Some("plan")
        } else if raw_intent.is_none()
            && atomic_choice == Some("no")
            && decision["answers"]["intent"]["choice"] == "consult"
            && decision["answers"]["intent"]["probabilities"]["consult"]
                .as_f64()
                .is_some_and(|p| p >= 0.8)
            && crate::decision::accepted(&decision, "continuity") == Some("continue")
            && crate::decision::accepted(&decision, "recipient").is_some()
        {
            // A clear continuation and recipient together can justify a read-only discussion
            // even when the broad intent confidence is just below its independent threshold.
            Some("consult")
        } else {
            raw_intent
        };
        let atomic = atomic_choice == Some("yes");
        let recipient = crate::decision::accepted(&decision, "recipient")
            .and_then(|key| key.strip_prefix('a'))
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| available.get(index));
        let available_now = |agent: &str| {
            self.local
                .agents
                .get(agent)
                .is_ok_and(|agent| agent.enabled)
        };
        let selected_task = if referenced_tasks.is_empty()
            && intent == Some("retry_task")
            && retry_candidates.len() == 1
        {
            let candidate = retry_candidates[0];
            guard.tasks.iter().find(|task| {
                task.id == candidate.id
                    && task.requirement_id == id
                    && !task.superseded
                    && task.attempt == candidate.attempt
                    && task.status == candidate.status
                    && task.agent_id == candidate.agent_id
                    && task.preferred_agent == candidate.preferred_agent
            })
        } else if referenced_tasks.len() == 1 {
            guard.tasks.iter().find(|task| {
                task.id == referenced_tasks[0] && task.requirement_id == id && !task.superseded
            })
        } else {
            None
        };
        if apply {
            if let Some((discussion, _, version, members)) = &pending_discussion {
                let members: Vec<String> = serde_json::from_str(members)?;
                let context = crate::decision::accepted(&decision, "discussion_context");
                let latest:bool=sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM group_messages WHERE requirement_id=? AND kind='user' AND sequence>?)").bind(&id).bind(seq).fetch_one(&mut *tx).await?;
                let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM group_discussions WHERE id=? AND state='paused' AND version=?)").bind(discussion).bind(version).fetch_one(&mut *tx).await?;
                if latest && valid {
                    match context {
                        Some("continue")
                            if matches!(intent, Some("consult" | "discuss"))
                                && mentioned.iter().all(|a| members.contains(a)) =>
                        {
                            let next_speaker = if mentioned.len() == 1 {
                                mentioned.first()
                            } else {
                                None
                            };
                            sqlx::query("UPDATE group_discussion_inputs SET applied=1 WHERE discussion_id=? AND message_id=?").bind(discussion).bind(&request).execute(&mut *tx).await?;
                            sqlx::query("UPDATE group_discussions SET state='active',next_speaker=?,version=version+1 WHERE id=?").bind(next_speaker).bind(discussion).execute(&mut *tx).await?;
                            action =
                                Some(json!({"kind":"discussion_continue","agent_id":next_speaker}));
                        }
                        Some("summary") => {
                            sqlx::query("UPDATE group_discussions SET state='active',budget=turns,version=version+1 WHERE id=?").bind(discussion).execute(&mut *tx).await?;
                            action = Some(json!({"kind":"discussion_summary"}));
                        }
                        Some("finish") if matches!(intent, Some("plan" | "create_task")) => {
                            sqlx::query("UPDATE group_discussions SET state='done',version=version+1 WHERE id=?").bind(discussion).execute(&mut *tx).await?;
                        }
                        _ => {}
                    }
                }
            }
            if action.is_none() {
                match intent {
                    Some("create_task")
                        if (atomic || (atomic_choice.is_none() && mentioned.len() == 1))
                            && original.len() <= 12000 =>
                    {
                        let target = if mentioned.len() == 1 {
                            mentioned.first()
                        } else if mentioned.is_empty() {
                            recipient
                        } else {
                            None
                        };
                        if let Some(agent) = target.filter(|a| {
                            available_now(a)
                                && (guard.settings.coding_agents.contains(a)
                                    || guard.settings.review_agents.contains(a))
                        }) {
                            action = Some(
                                json!({"kind":"create_task","agent_id":agent,"title":original.chars().take(80).collect::<String>()}),
                            );
                            result_status = "awaiting_confirmation";
                        }
                    }
                    Some("task_status") if selected_task.is_some() => {
                        let task = selected_task.unwrap();
                        let status = match task.status {
                            TaskStatus::Todo if task.error.is_some() => "执行失败",
                            TaskStatus::Todo if task.paused => "已暂停",
                            TaskStatus::Todo => "待执行",
                            TaskStatus::Running => "执行中",
                            TaskStatus::Done => "已完成",
                        };
                        let text = format!(
                            "{} · {} · {}{}",
                            task.title,
                            status,
                            task.agent_id
                                .as_deref()
                                .or(task.preferred_agent.as_deref())
                                .unwrap_or("未指派"),
                            task.error
                                .as_ref()
                                .map(|err| format!(" · {err}"))
                                .unwrap_or_default()
                        );
                        Self::insert_route_notice(&mut tx, &id, &text).await?;
                        action = Some(
                            json!({"kind":"task_status","task_id":task.id,"title":task.title}),
                        );
                    }
                    Some("retry_task")
                        if referenced_tasks.is_empty() && retry_candidates.len() > 1 =>
                    {
                        action = Some(
                            json!({"kind":"choose_task","title":"有多个可重试任务，请引用具体任务"}),
                        );
                    }
                    Some("task_reply") if selected_task.is_some() => {
                        let task = selected_task.unwrap();
                        action =
                            Some(json!({"kind":"open_task","task_id":task.id,"title":task.title}));
                    }
                    Some("stop_task" | "retry_task" | "reassign_task")
                        if atomic && selected_task.is_some() =>
                    {
                        let task = selected_task.unwrap();
                        let kind = intent.unwrap();
                        let assignee = if kind == "reassign_task" && mentioned.len() == 1 {
                            mentioned.first()
                        } else {
                            None
                        };
                        if kind != "reassign_task" || assignee.is_some() {
                            action = Some(
                                json!({"kind":kind,"task_id":task.id,"title":task.title,"agent_id":assignee,"attempt":task.attempt,"run_id":task.run_id,"last_run_id":task.last_run_id,"status":task.status}),
                            );
                            result_status = "awaiting_confirmation";
                        }
                    }
                    Some("plan")
                        if mentioned.is_empty()
                            || (mentioned.len() == 1
                                && mentioned.first() == guard.settings.main_agent.as_ref()) =>
                    {
                        if let Some(agent) = guard
                            .settings
                            .main_agent
                            .as_ref()
                            .filter(|agent| available_now(agent))
                        {
                            sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
                                .bind(&request)
                                .execute(&mut *tx)
                                .await?;
                            self.insert_routed_dispatch(
                                &mut tx, &request, agent, &original, true, None,
                            )
                            .await?;
                            action = Some(json!({"kind":"plan","agent_id":agent}));
                        }
                    }
                    Some("consult") if mentioned.is_empty() => {
                        // Only prior ordinary replies are eligible, never infer TaskRun authority.
                        if let Some(agent) = recipient.filter(|a| available_now(a)) {
                            let prior: bool=sqlx::query_scalar("SELECT COALESCE((SELECT m.agent_id=? AND d.target_task_id IS NULL FROM group_messages m JOIN group_dispatches d ON d.request_id=m.id WHERE m.requirement_id=? AND m.sequence<? AND m.kind='assistant' ORDER BY m.sequence DESC LIMIT 1),0)").bind(agent).bind(&id).bind(seq).fetch_one(&mut *tx).await?;
                            let continuing = crate::decision::accepted(&decision, "continuity")
                                == Some("continue");
                            if (continuing && prior)
                                || (!continuing && guard.settings.main_agent.is_none())
                            {
                                sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
                                    .bind(&request)
                                    .execute(&mut *tx)
                                    .await?;
                                self.insert_routed_dispatch(
                                    &mut tx, &request, agent, &original, false, None,
                                )
                                .await?;
                                action = Some(
                                    json!({"kind":if continuing {"continue"} else {"direct"},"agent_id":agent}),
                                );
                            }
                        }
                    }
                    Some("discuss")
                        if mentioned.len() >= 2
                            && (guard.settings.max_discussion_members == 0
                                || mentioned.len() <= guard.settings.max_discussion_members as usize)
                            && crate::decision::accepted(&decision, "interaction")
                                == Some("discussion") =>
                    {
                        let members: Vec<_> = mentioned
                            .iter()
                            .filter(|a| available_now(a))
                            .cloned()
                            .collect();
                        if members.len() == mentioned.len()
                            && self
                                .start_group_discussion_tx(
                                    &mut tx, &id, &request, &members, &original, 4.max(members.len() as i64),
                                )
                                .await?
                        {
                            action = Some(json!({"kind":"discussion","members":members}));
                        }
                    }
                    _ => {}
                }
            }
        }
        if result_status == "awaiting_confirmation"
            || action.as_ref().is_some_and(|a| {
                matches!(
                    a["kind"].as_str(),
                    Some(
                        "choose_task"
                            | "open_task"
                            | "task_status"
                            | "discussion_continue"
                            | "discussion_summary"
                    )
                )
            })
        {
            sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
                .bind(&request)
                .execute(&mut *tx)
                .await?;
        } else if action.is_none() {
            if decision["fallback"].is_null() && (!apply || intent != Some("consult")) {
                decision["fallback"] = json!(if !apply {
                    "configuration_changed"
                } else {
                    "insufficient_evidence_or_parameters"
                });
            }
            let available_now: Vec<_> = self
                .local
                .agents
                .list()?
                .into_iter()
                .filter(|a| a.enabled)
                .map(|a| a.name)
                .collect();
            let fallback = basic_group_route(
                mentioned.clone(),
                guard.settings.main_agent.as_deref(),
                &available_now,
            );
            let current:Vec<(String,bool)>=sqlx::query_as("SELECT agent_id,coordinator FROM group_dispatches WHERE message_id=? ORDER BY rowid").bind(&request).fetch_all(&mut *tx).await?;
            let desired: Vec<(String, bool)> = fallback
                .unwrap_or_default()
                .0
                .into_iter()
                .map(|agent| {
                    let coordinator = mentioned.len() <= 1
                        && guard.settings.main_agent.as_deref() == Some(agent.as_str());
                    (agent, coordinator)
                })
                .collect();
            if desired != current {
                sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
                    .bind(&request)
                    .execute(&mut *tx)
                    .await?;
                for (agent, coordinator) in &desired {
                    self.insert_routed_dispatch(
                        &mut tx,
                        &request, agent, &original,
                        *coordinator,
                        None,
                    )
                    .await?;
                }
            }
            if desired.is_empty() {
                Self::insert_route_notice(&mut tx, &id, "请用 @ 选择成员，或使用 + 创建任务。")
                    .await?;
            }
        }
        let auto_confirm = if result_status == "awaiting_confirmation"
            && !crate::decision::require_confirmation(&self.local.directory)
        {
            action.as_ref().and_then(|value| value["kind"].as_str()).map(|kind| {
                if kind == "create_task" {
                    "confirm_start"
                } else {
                    "confirm"
                }
            })
        } else {
            None
        };
        sqlx::query("UPDATE group_message_routes SET status=?, decision=?, action=?, updated_at=? WHERE message_id=? AND status='pending'")
            .bind(result_status).bind(decision.to_string()).bind(action.map(|value|value.to_string())).bind(now_ms() as i64).bind(&request).execute(&mut *tx).await?;
        tx.commit().await?;
        drop(guard);
        if let Some(command) = auto_confirm {
            self.control_group_route(&id, &request, command).await?;
            return Ok(());
        }
        self.touch();
        Ok(())
    }

    pub(super) async fn insert_routed_dispatch(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        message: &str,
        agent: &str,
        text: &str,
        coordinator: bool,
        task: Option<(&str, &str)>,
    ) -> Result<String> {
        let request = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO group_dispatches(request_id,message_id,agent_id,prompt,coordinator,target_task_id,target_session_id) VALUES(?,?,?,?,?,?,?)")
            .bind(&request).bind(message).bind(agent).bind(text).bind(coordinator).bind(task.map(|t|t.0)).bind(task.map(|t|t.1)).execute(&mut **tx).await?;
        Ok(request)
    }
}

impl Workflow {
    pub(crate) async fn control_group_route(
        &self,
        id: &str,
        message: &str,
        command: &str,
    ) -> Result<Value> {
        self.requirement(id)?;
        let mut guard = self.state.lock().await;
        let mut tx = self.local.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (status,action,original,parts):(String,Option<String>,String,String)=sqlx::query_as("SELECT r.status,r.action,m.content,m.parts FROM group_message_routes r JOIN group_messages m ON m.id=r.message_id WHERE m.requirement_id=? AND m.id=?")
            .bind(id).bind(message).fetch_one(&mut *tx).await?;
        if command == "cancel" {
            ensure!(
                matches!(
                    status.as_str(),
                    "pending" | "awaiting_confirmation" | "cancelled"
                ),
                "路由已执行"
            );
            sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
                .bind(message)
                .execute(&mut *tx)
                .await?;
            sqlx::query("UPDATE group_message_routes SET status='cancelled',decision=json_set(COALESCE(decision,'{}'),'$.user_override','cancel'),updated_at=? WHERE message_id=?").bind(now_ms() as i64).bind(message).execute(&mut *tx).await?;
            tx.commit().await?;
            self.touch();
            return Ok(json!({"status":"cancelled"}));
        }
        if command == "fallback" {
            ensure!(
                matches!(status.as_str(), "pending" | "awaiting_confirmation"),
                "路由已执行"
            );
            let parts: Vec<GroupPart> = serde_json::from_str(&parts)?;
            let mut mentioned = Vec::new();
            for part in &parts {
                if let GroupPart::Mention { agent_id, .. } = part && !mentioned.contains(agent_id) {
                    mentioned.push(agent_id.clone())
                }
            }
            let available: Vec<_> = self
                .local
                .agents
                .list()?
                .into_iter()
                .filter(|a| a.enabled)
                .map(|a| a.name)
                .collect();
            let (recipients, coordinator) =
                basic_group_route(mentioned, guard.settings.main_agent.as_deref(), &available)?;
            sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
                .bind(message)
                .execute(&mut *tx)
                .await?;
            for agent in recipients {
                self.insert_routed_dispatch(
                    &mut tx,
                    message, &agent, &original,
                    coordinator,
                    None,
                )
                .await?;
            }
            sqlx::query("UPDATE group_message_routes SET status='dispatched',action=NULL,decision=json_set(COALESCE(decision,'{}'),'$.user_override','fallback'),updated_at=? WHERE message_id=?").bind(now_ms() as i64).bind(message).execute(&mut *tx).await?;
            tx.commit().await?;
            self.touch();
            return Ok(json!({"status":"dispatched"}));
        }
        ensure!(
            matches!(command, "confirm" | "confirm_start"),
            "不支持的操作"
        );
        if matches!(status.as_str(), "dispatched" | "stopping") {
            return Ok(
                json!({"status":status,"action":action.and_then(|value|serde_json::from_str::<Value>(&value).ok())}),
            );
        }
        ensure!(status == "awaiting_confirmation", "操作已失效");
        let mut action: Value = serde_json::from_str(&action.context("missing action")?)?;
        let kind = action["kind"]
            .as_str()
            .context("invalid action")?
            .to_owned();
        let mut next = guard.clone();
        let mut stop_task = None;
        match kind.as_str() {
            "create_task" => {
                let agent = action["agent_id"]
                    .as_str()
                    .context("missing assignee")?
                    .to_owned();
                ensure!(self.local.agents.get(&agent)?.enabled, "执行人不可用");
                let role = if next.settings.coding_agents.iter().any(|a| a == &agent) {
                    Role::Coding
                } else {
                    ensure!(
                        next.settings.review_agents.iter().any(|a| a == &agent),
                        "执行人不在角色池"
                    );
                    Role::Review
                };
                let mut task = QueueTask::new(
                    id.to_owned(),
                    None,
                    original.chars().take(80).collect(),
                    original.clone(),
                    role,
                    message.to_owned(),
                );
                task.id = message.to_owned();
                task.preferred_agent = Some(agent.to_owned());
                task.manual = command == "confirm_start";
                task.paused = command != "confirm_start";
                ensure!(!next.tasks.iter().any(|t| t.id == message), "任务已存在");
                let directory = self.task_dir(&task);
                fs::create_dir_all(&directory)?;
                fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
                action["task_id"] = json!(task.id);
                next.tasks.push(task);
                Self::write_diff(&mut tx, Some(&guard), &next).await?;
                Self::insert_route_notice(&mut tx, id, &format!("已创建任务，首选执行人 {agent}"))
                    .await?;
            }
            kind => {
                let task_id = action["task_id"]
                    .as_str()
                    .context("missing task")?
                    .to_owned();
                let task = next
                    .tasks
                    .iter_mut()
                    .find(|task| {
                        task.id == task_id && task.requirement_id == id && !task.superseded
                    })
                    .context("任务已失效")?;
                ensure!(
                    json!(task.attempt) == action["attempt"]
                        && json!(task.status) == action["status"]
                        && json!(task.run_id) == action["run_id"]
                        && json!(task.last_run_id) == action["last_run_id"],
                    "任务状态已变化，请重新操作"
                );
                match kind {
                    "task_reply" => {
                        let run = task
                            .run_id
                            .as_ref()
                            .or(task.last_run_id.as_ref())
                            .context("任务尚无执行会话")?;
                        let (agent, session): (String, String) =
                            sqlx::query_as("SELECT agent_id,session_id FROM local_runs WHERE id=?")
                                .bind(run)
                                .fetch_one(&mut *tx)
                                .await?;
                        self.insert_routed_dispatch(
                            &mut tx,
                            message, &agent, &original,
                            false,
                            Some((&task_id, &session)),
                        )
                        .await?;
                    }
                    "retry_task" => {
                        ensure!(
                            task.status == TaskStatus::Todo
                                && (task.error.is_some() || task.attempt > 0 && task.paused)
                                && !task
                                    .delegation
                                    .as_ref()
                                    .is_some_and(|origin| origin.cancelled),
                            "任务不可重试"
                        );
                        task.paused = false;
                        task.manual = true;
                        task.error = None;
                    }
                    "stop_task" => {
                        task.paused = true;
                        task.manual = false;
                        action["stop_request_id"] = json!(task.request_id);
                        stop_task = Some(task_id.to_owned());
                    }
                    "reassign_task" => {
                        ensure!(task.status == TaskStatus::Todo, "仅可改派待执行任务");
                        let agent = action["agent_id"].as_str().context("请选择执行人")?;
                        let pool = match task.role {
                            Role::Coding => &next.settings.coding_agents,
                            Role::Review => &next.settings.review_agents,
                        };
                        ensure!(
                            self.local.agents.get(agent)?.enabled
                                && pool.iter().any(|a| a == agent),
                            "执行人不可用"
                        );
                        task.preferred_agent = Some(agent.to_owned());
                        task.config = Default::default();
                    }
                    _ => bail!("unsupported action"),
                }
                Self::write_diff(&mut tx, Some(&guard), &next).await?;
                if kind != "task_reply" {
                    Self::insert_route_notice(&mut tx, id, &format!("已处理任务操作：{}", task_id))
                        .await?;
                }
            }
        }
        let final_status = if stop_task.is_some() {
            "stopping"
        } else {
            "dispatched"
        };
        sqlx::query("UPDATE group_message_routes SET status=?,action=?,updated_at=? WHERE message_id=? AND status='awaiting_confirmation'")
            .bind(final_status).bind(action.to_string()).bind(now_ms() as i64).bind(message).execute(&mut *tx).await?;
        tx.commit().await?;
        *guard = next;
        drop(guard);
        self.touch();
        Ok(json!({"status":final_status,"action":action}))
    }
}
