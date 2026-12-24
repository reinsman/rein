use super::*;

impl Workflow {
    pub(crate) async fn group_discussion_status(&self, id: &str) -> Result<Option<Value>> {
        let row=sqlx::query("SELECT id,members,state,budget,turns,current_dispatch,version FROM group_discussions WHERE requirement_id=? AND state IN ('active','paused','summarizing') ORDER BY rowid DESC LIMIT 1").bind(id).fetch_optional(&self.local.store.pool).await?;
        row.map(|row|Ok(json!({"id":row.get::<String,_>("id"),"members":serde_json::from_str::<Value>(&row.get::<String,_>("members"))?,"state":row.get::<String,_>("state"),"budget":row.get::<i64,_>("budget"),"turns":row.get::<i64,_>("turns"),"current_dispatch":row.get::<Option<String>,_>("current_dispatch"),"version":row.get::<i64,_>("version")}))).transpose()
    }
    async fn insert_discussion_dispatch(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        discussion: &str,
        message: &str,
        agent: &str,
        topic: &str,
        summary: bool,
    ) -> Result<String> {
        let prompt = if message == discussion && !summary {
            topic.to_owned()
        } else if summary {
            "Rein: summarize the discussion, including agreements, disagreements and open questions. Get discussion_id from rein context --json and read rein chat history --discussion ID --full --json.".to_owned()
        } else {
            "Rein: respond to previous viewpoints and add a distinct contribution. Get discussion_id from rein context --json and read rein chat history --discussion ID --full --json.".to_owned()
        };
        let dispatch = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO group_dispatches(request_id,message_id,agent_id,prompt,coordinator) VALUES(?,?,?,?,0)").bind(&dispatch).bind(message).bind(agent).bind(prompt).execute(&mut **tx).await?;
        sqlx::query("INSERT INTO group_discussion_turns(discussion_id,dispatch_id,is_summary) VALUES(?,?,?)").bind(discussion).bind(&dispatch).bind(summary).execute(&mut **tx).await?;
        Ok(dispatch)
    }

    pub(super) async fn start_group_discussion_tx(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        message: &str,
        members: &[String],
        text: &str,
        _parts: &[GroupPart],
        budget: i64,
    ) -> Result<bool> {
        let active:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM group_discussions WHERE requirement_id=? AND state IN ('active','paused','summarizing'))").bind(id).fetch_one(&mut **tx).await?;
        if active {
            return Ok(false);
        }
        ensure!((2..=3).contains(&members.len()), "请选择 2～3 位成员");
        sqlx::query("DELETE FROM group_dispatches WHERE message_id=?")
            .bind(message)
            .execute(&mut **tx)
            .await?;
        sqlx::query("INSERT INTO group_discussions(id,requirement_id,members,state,budget,turns) VALUES(?,?,?,'active',?,1)").bind(message).bind(id).bind(serde_json::to_string(members)?).bind(budget).execute(&mut **tx).await?;
        let dispatch = self
            .insert_discussion_dispatch(tx, message, message, &members[0], text, false)
            .await?;
        sqlx::query("UPDATE group_discussions SET current_dispatch=? WHERE id=?")
            .bind(dispatch)
            .bind(message)
            .execute(&mut **tx)
            .await?;
        Ok(true)
    }

    pub(super) async fn advance_group_discussion(&self) -> Result<()> {
        let Some(row)=sqlx::query("SELECT g.*,d.done,d.agent_id,reply.content AS answer,reply.kind AS answer_kind,root.content AS topic FROM group_discussions g JOIN group_messages root ON root.id=g.id JOIN group_dispatches d ON d.request_id=g.current_dispatch LEFT JOIN group_messages reply ON reply.id=d.request_id WHERE g.state IN ('active','summarizing') AND d.done=1 ORDER BY g.rowid LIMIT 1").fetch_optional(&self.local.store.pool).await? else {return Ok(())};
        let discussion: String = row.get("id");
        let state: String = row.get("state");
        let version: i64 = row.get("version");
        let current: String = row.get("current_dispatch");
        let previous: String = row.get("agent_id");
        let preferred: Option<String> = row.get("next_speaker");
        let turns: i64 = row.get("turns");
        let budget: i64 = row.get("budget");
        let members: Vec<String> = serde_json::from_str(&row.get::<String, _>("members"))?;
        let topic: String = row.get("topic");
        let answer: Option<String> = row.get("answer");
        let available: Vec<_> = members
            .iter()
            .filter(|a| self.local.agents.get(a).is_ok_and(|a| a.enabled))
            .cloned()
            .collect();
        let mut evaluation = None;
        let mut summarize = turns >= budget;
        let mut pause = available.len() < 2
            || answer.is_none()
            || row.get::<Option<String>, _>("answer_kind").as_deref() != Some("assistant");
        let mut next = available
            .iter()
            .position(|a| a == &previous)
            .and_then(|i| available.get((i + 1) % available.len()))
            .cloned();
        if next.is_none() {
            next = available.first().cloned();
        }
        if !summarize
            && !pause
            && budget > members.len() as i64
            && preferred.is_none()
            && state == "active"
            && crate::decision::enabled(&self.local.directory)
        {
            let candidates: serde_json::Map<String, Value> = available
                .iter()
                .enumerate()
                .map(|(i, a)| (format!("a{i}"), json!(a)))
                .chain(std::iter::once(("none".into(), json!("不明确"))))
                .collect();
            let transcript:Vec<(String,String)>=sqlx::query_as("SELECT author,content FROM (SELECT m.sequence,COALESCE(m.agent_id,'用户') AS author,substr(m.content,1,1800) AS content FROM group_discussion_turns t JOIN group_messages m ON m.id=t.dispatch_id WHERE t.discussion_id=? AND m.kind='assistant' UNION ALL SELECT m.sequence,'用户',substr(m.content,1,1800) FROM group_discussion_inputs i JOIN group_messages m ON m.id=i.message_id WHERE i.discussion_id=? AND i.applied=1) ORDER BY sequence").bind(&discussion).bind(&discussion).fetch_all(&self.local.store.pool).await?;
            let result=crate::decision::evaluate(&self.local.directory,json!({"topic":topic.chars().take(2500).collect::<String>(),"last_speaker":previous,"last_answer":answer.as_deref().unwrap_or("").chars().take(2500).collect::<String>(),"members":available,"turns":turns,"transcript":transcript}),json!({
                "next":crate::decision::choice("选择能补充不同观点的下一位成员，不能选择上一位发言者。",Value::Object(candidates)),
                "state":crate::decision::choice("讨论是否收敛或需要用户决定？",json!({"continue":"需要其他成员提出新观点","summary":"已收敛或观点重复","pause":"需用户拍板或明显偏题","none":"不确定"}))
            })).await;
            evaluation = Some(
                result
                    .as_ref()
                    .cloned()
                    .unwrap_or_else(|_| json!({"fallback":"unavailable_or_invalid"})),
            );
            match result {
                Ok(result) => match crate::decision::accepted(&result, "state") {
                    Some("summary") => summarize = true,
                    Some("continue") => {
                        next = crate::decision::accepted(&result, "next")
                            .and_then(|key| key.strip_prefix('a'))
                            .and_then(|i| i.parse::<usize>().ok())
                            .and_then(|i| available.get(i))
                            .filter(|a| *a != &previous)
                            .cloned();
                        pause = next.is_none();
                    }
                    _ => pause = true,
                },
                Err(_) => {}
            }
        }
        if let Some(preferred) = preferred {
            if available.contains(&preferred) {
                next = Some(preferred)
            } else {
                pause = true
            }
        }
        let _guard = self.state.lock().await;
        let mut tx = self.local.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        let valid:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM group_discussions WHERE id=? AND version=? AND state=? AND current_dispatch=?)").bind(&discussion).bind(version).bind(&state).bind(&current).fetch_one(&mut *tx).await?;
        if !valid {
            return Ok(());
        }
        if let Some(evaluation) = evaluation {
            sqlx::query("UPDATE group_discussion_turns SET decision=? WHERE dispatch_id=?")
                .bind(evaluation.to_string())
                .bind(&current)
                .execute(&mut *tx)
                .await?;
        }
        if state == "summarizing" {
            sqlx::query("UPDATE group_discussions SET state='done',version=version+1 WHERE id=?")
                .bind(&discussion)
                .execute(&mut *tx)
                .await?;
        } else if pause && !summarize {
            sqlx::query("UPDATE group_discussions SET state='paused',version=version+1 WHERE id=?")
                .bind(&discussion)
                .execute(&mut *tx)
                .await?;
        } else {
            let speaker = if summarize {
                self.local
                    .main_agent()
                    .filter(|a| self.local.agents.get(a).is_ok_and(|a| a.enabled))
                    .or_else(|| available.first().cloned())
            } else {
                next
            };
            if let Some(agent) = speaker {
                let dispatch = self
                    .insert_discussion_dispatch(
                        &mut tx,
                        &discussion,
                        &current,
                        &agent,
                        &topic,
                        summarize,
                    )
                    .await?;
                sqlx::query("UPDATE group_discussions SET state=?,turns=turns+?,current_dispatch=?,next_speaker=NULL,version=version+1 WHERE id=?").bind(if summarize{"summarizing"}else{"active"}).bind(if summarize{0}else{1}).bind(dispatch).bind(&discussion).execute(&mut *tx).await?;
            } else {
                sqlx::query(
                    "UPDATE group_discussions SET state='done',version=version+1 WHERE id=?",
                )
                .bind(&discussion)
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        self.touch();
        Ok(())
    }

    pub(crate) async fn control_group_discussion(
        &self,
        id: &str,
        discussion: &str,
        command: &str,
    ) -> Result<Value> {
        self.requirement(id)?;
        let guard = self.state.lock().await;
        let mut tx = self.local.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        let (state,_current,members,topic):(String,Option<String>,String,String)=sqlx::query_as("SELECT g.state,g.current_dispatch,g.members,m.content FROM group_discussions g JOIN group_messages m ON m.id=g.id WHERE g.id=? AND g.requirement_id=?").bind(discussion).bind(id).fetch_one(&mut *tx).await?;
        if matches!(state.as_str(), "done" | "stopped") {
            return Ok(json!({"state":state}));
        }
        let mut stop_runs: Vec<String> = Vec::new();
        match command {
            "stop" => {
                sqlx::query(
                    "UPDATE group_discussions SET state='stopped',version=version+1 WHERE id=?",
                )
                .bind(discussion)
                .execute(&mut *tx)
                .await?;
                stop_runs=sqlx::query_scalar("SELECT r.id FROM group_discussion_turns t JOIN local_runs r ON r.request_id=t.dispatch_id WHERE t.discussion_id=?").bind(discussion).fetch_all(&mut *tx).await?;
                sqlx::query("UPDATE group_dispatches SET done=1,prompt='' WHERE request_id IN (SELECT dispatch_id FROM group_discussion_turns WHERE discussion_id=?) AND NOT EXISTS(SELECT 1 FROM local_runs WHERE request_id=group_dispatches.request_id)").bind(discussion).execute(&mut *tx).await?;
            }
            "continue" | "continue_with_input" => {
                ensure!(state == "paused", "讨论未暂停");
                if command == "continue_with_input" {
                    sqlx::query("UPDATE group_discussion_inputs SET applied=1 WHERE discussion_id=? AND applied=0").bind(discussion).execute(&mut *tx).await?;
                }
                sqlx::query(
                    "UPDATE group_discussions SET state='active',version=version+1 WHERE id=?",
                )
                .bind(discussion)
                .execute(&mut *tx)
                .await?;
            }
            "summarize" => {
                if state == "summarizing" {
                    return Ok(json!({"state":state}));
                }
                let members: Vec<String> = serde_json::from_str(&members)?;
                let agent = self
                    .local
                    .main_agent()
                    .filter(|a| self.local.agents.get(a).is_ok_and(|a| a.enabled))
                    .or_else(|| {
                        members
                            .into_iter()
                            .find(|a| self.local.agents.get(a).is_ok_and(|a| a.enabled))
                    })
                    .context("没有可用总结成员")?;
                stop_runs=sqlx::query_scalar("SELECT r.id FROM group_discussion_turns t JOIN local_runs r ON r.request_id=t.dispatch_id WHERE t.discussion_id=? AND t.is_summary=0").bind(discussion).fetch_all(&mut *tx).await?;
                sqlx::query("UPDATE group_dispatches SET done=1,prompt='' WHERE request_id IN (SELECT dispatch_id FROM group_discussion_turns WHERE discussion_id=?) AND NOT EXISTS(SELECT 1 FROM local_runs WHERE request_id=group_dispatches.request_id)").bind(discussion).execute(&mut *tx).await?;
                // Use a separate visible summary request message for a unique dispatch key even if the current speaker is still running.
                let summary = Uuid::new_v4().to_string();
                sqlx::query("INSERT INTO group_messages(id,requirement_id,kind,content,created_at,sync_to_ov) VALUES(?,?,'system','立即总结讨论',?,0)").bind(&summary).bind(id).bind(now_ms() as i64).execute(&mut *tx).await?;
                let dispatch = self
                    .insert_discussion_dispatch(&mut tx, discussion, &summary, &agent, &topic, true)
                    .await?;
                sqlx::query("UPDATE group_discussions SET state='summarizing',current_dispatch=?,version=version+1 WHERE id=?").bind(dispatch).bind(discussion).execute(&mut *tx).await?;
            }
            _ => bail!("unsupported discussion command"),
        }
        tx.commit().await?;
        drop(guard);
        for run in stop_runs {
            if let Ok(record) = self.local.get(&run, 0).await {
                self.cancel_run(&record.run, Uuid::new_v4().to_string())
                    .await?;
            }
        }
        self.touch();
        Ok(json!({"ok":true}))
    }
}
