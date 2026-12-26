use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{Row, SqlitePool};

/// Rebuild only from Rein's own history, bounded to the most recent turns.
pub async fn conversation(pool: &SqlitePool, session: &str, cutoff: Option<&str>) -> Result<Value> {
    let cutoff: i64 = if let Some(run) = cutoff {
        sqlx::query_scalar("SELECT rowid FROM local_runs WHERE id=? AND session_id=?")
            .bind(run)
            .bind(session)
            .fetch_one(pool)
            .await?
    } else {
        i64::MAX
    };
    let rows = sqlx::query("SELECT id,prompt,snapshot FROM local_runs WHERE session_id=? AND rowid<=? ORDER BY rowid DESC LIMIT 20")
        .bind(session).bind(cutoff).fetch_all(pool).await?;
    let mut messages = Vec::new();
    let mut remaining = 32_000usize;
    for row in rows {
        let id: String = row.get("id");
        let prompt: String = row.get("prompt");
        let snapshot: Value = serde_json::from_str(row.get::<&str, _>("snapshot"))?;
        let prompt = if prompt.starts_with("Use the installed rein-spec skill.") {
            let run = serde_json::from_value(snapshot.clone())?;
            crate::workflow::SpecTurn::read(&run, &prompt)?
                .map(|(_, text)| text.into_owned())
                .unwrap_or(prompt)
        } else {
            prompt
        };
        let replies:Vec<String>=sqlx::query_scalar("SELECT json_extract(payload,'$.event.text') FROM local_events WHERE run_id=? AND json_extract(payload,'$.event.type')='text' AND json_extract(payload,'$.event.complete')=1 AND COALESCE(json_extract(payload,'$.event.reasoning'),0)=0 ORDER BY sequence")
            .bind(&id).fetch_all(pool).await?;
        if remaining == 0 {
            break;
        }
        let mut entry =
            json!({"user":prompt,"assistant":replies.join("\n"),"state":snapshot["state"]});
        for key in ["user", "assistant"] {
            let text = entry[key].as_str().unwrap_or_default();
            let budget = remaining.min(8000);
            let end = if text.len() <= budget {
                text.len()
            } else {
                let mut end = budget;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                end
            };
            let clipped = text[..end].to_owned();
            remaining = remaining.saturating_sub(clipped.len());
            entry[key] = Value::String(clipped);
        }
        messages.push(entry);
    }
    messages.reverse();
    Ok(json!(messages))
}
