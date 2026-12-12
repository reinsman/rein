use super::{LocalRun, LocalRuntime, memory};
use anyhow::Result;
use tokio::sync::oneshot;

impl LocalRuntime {
    pub(super) async fn schedule_memory_turn(
        &self,
        run: &LocalRun,
        base_path: String,
        prompt: String,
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
                    .upload_memory_turn(&session_id, &run_id, &base_path, &prompt, ready)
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
        ready: oneshot::Receiver<()>,
    ) -> Result<()> {
        let recording = memory::Recording::new(&self.directory, base_path, session_id)?;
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
        if ready.await.is_err() {
            return Ok(());
        }
        let answer: Option<String> = sqlx::query_scalar(
            "SELECT json_extract(payload,'$.event.text') FROM local_events WHERE run_id=?
             AND json_extract(payload,'$.event.type')='text'
             AND json_extract(payload,'$.event.complete')=1
             AND COALESCE(json_extract(payload,'$.event.reasoning'),0)=0
             AND length(trim(json_extract(payload,'$.event.text')))>0
             ORDER BY sequence DESC LIMIT 1",
        )
        .bind(run_id)
        .fetch_optional(&self.store.pool)
        .await?;
        recording
            .append_turn(run_id, prompt, answer.as_deref())
            .await
    }
}
