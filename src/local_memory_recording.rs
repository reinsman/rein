use super::{ChatContext, LocalRun, LocalRuntime, MemoryConfig, memory};
use anyhow::Result;
use tokio::sync::oneshot;

impl LocalRuntime {
    pub(super) async fn schedule_memory_turn(
        &self,
        run: &LocalRun,
        base_path: String,
        prompt: String,
        peer_id: String,
    ) -> oneshot::Sender<()> {
        let (completed, ready) = oneshot::channel();
        let runtime = self.clone();
        let session_id = run.session_id.clone();
        let run_id = run.run_id.clone();
        let mut uploads = self.memory_uploads.lock().await;
        uploads.retain(|_, task| !task.is_finished());
        let previous = uploads.remove(&session_id);
        uploads.insert(
            session_id.clone(),
            tokio::spawn(async move {
                if let Some(previous) = previous {
                    let _ = previous.await;
                }
                if let Err(error) = runtime
                    .upload_memory_turn(&session_id, &run_id, &base_path, &prompt, &peer_id, ready)
                    .await
                {
                    eprintln!("reind: OpenViking memory upload for run {run_id} failed: {error:#}");
                }
            }),
        );
        completed
    }

    async fn upload_memory_turn(
        &self,
        session_id: &str,
        run_id: &str,
        base_path: &str,
        prompt: &str,
        peer_id: &str,
        ready: oneshot::Receiver<()>,
    ) -> Result<()> {
        let recording = self.open_memory_recording(base_path, session_id).await?;
        if ready.await.is_err() {
            return Ok(());
        }
        let answer = self.final_answer(run_id).await?;
        recording
            .append_turn(run_id, prompt, answer.as_deref(), peer_id)
            .await
    }

    pub(crate) async fn final_answer(&self, run_id: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar(
            "SELECT json_extract(payload,'$.event.text') FROM local_events WHERE run_id=?
             AND json_extract(payload,'$.event.type')='text'
             AND json_extract(payload,'$.event.complete')=1
             AND COALESCE(json_extract(payload,'$.event.reasoning'),0)=0
             AND length(trim(json_extract(payload,'$.event.text')))>0
             ORDER BY sequence DESC LIMIT 1",
        )
        .bind(run_id)
        .fetch_optional(&self.store.pool)
        .await?)
    }

    pub(super) async fn memory_recording(
        &self,
        base_path: &str,
        session_id: &str,
    ) -> Result<memory::Recording> {
        let mut recording = memory::Recording::new(&self.directory, base_path, session_id)?;
        let (context, saved_ids): (Option<String>, String) = sqlx::query_as(
            "SELECT chat_context,(SELECT json_group_array(ov_session_id) FROM local_ov_sessions WHERE session_id=?)
             FROM local_sessions WHERE id=?",
        )
        .bind(session_id)
        .bind(session_id)
        .fetch_one(&self.store.pool)
        .await?;
        let saved_ids: Vec<String> = serde_json::from_str(&saved_ids)?;
        if !saved_ids.contains(&recording.id)
            && let Some(context) = context
        {
            let context: ChatContext = serde_json::from_str(&context)?;
            let legacy = recording.scoped_session_id(&context, true);
            recording.id = if saved_ids.contains(&legacy) {
                legacy
            } else {
                recording.scoped_session_id(&context, false)
            };
        }
        Ok(recording)
    }

    async fn open_memory_recording(
        &self,
        base_path: &str,
        session_id: &str,
    ) -> Result<memory::Recording> {
        let recording = self.memory_recording(base_path, session_id).await?;
        let created: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM local_ov_sessions WHERE session_id=? AND ov_session_id=?)",
        )
        .bind(session_id)
        .bind(&recording.id)
        .fetch_one(&self.store.pool)
        .await?;
        if !created {
            recording.create().await?;
            sqlx::query("INSERT INTO local_ov_sessions(session_id,ov_session_id) VALUES(?,?)")
                .bind(session_id)
                .bind(&recording.id)
                .execute(&self.store.pool)
                .await?;
        }
        Ok(recording)
    }

    pub(crate) async fn upload_system_message(
        &self,
        session_id: String,
        agent: &str,
        message_id: String,
        content: String,
    ) -> Result<()> {
        let Some(MemoryConfig::Openviking { base_path, .. }) = self.agents.get(agent)?.memory
        else {
            return Ok(());
        };
        let runtime = self.clone();
        let (finish, result) = oneshot::channel();
        {
            let mut uploads = self.memory_uploads.lock().await;
            uploads.retain(|_, task| !task.is_finished());
            if uploads.contains_key(&session_id) {
                return Ok(());
            }
            uploads.insert(session_id.clone(), tokio::spawn(async move {
                let sent = async {
                    if runtime.session_was_deleted(&session_id).await? {
                        return Ok(());
                    }
                    let recording = runtime.open_memory_recording(&base_path, &session_id).await?;
                    recording.append_system(&message_id, &content).await?;
                    sqlx::query("INSERT INTO local_ov_system_messages(session_id,message_id) VALUES(?,?)")
                        .bind(&session_id)
                        .bind(&message_id)
                        .execute(&runtime.store.pool)
                        .await?;
                    Ok(())
                }.await;
                let _ = finish.send(sent);
            }));
        }
        result.await?
    }
}
