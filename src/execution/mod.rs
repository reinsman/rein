//! Rein execution events and directory concurrency control.
pub mod events;

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::Result;
use events::{self as pb, execution_event};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunUsage {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub cache_write_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalRun {
    pub run_id: String,
    pub attempt_id: String,
    pub session_id: String,
    pub provider: String,
    pub state: String,
    pub cancel_requested: bool,
    pub acp_session_id: Option<String>,
    #[serde(default)]
    pub requested_config: Value,
    #[serde(default)]
    pub effective_config: Value,
    #[serde(default)]
    pub workspace_baseline: Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fork: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<std::path::PathBuf>,
    pub last_sequence: u64,
    #[serde(default)]
    pub finished_at: Option<u64>,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub mentions: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<RunUsage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalEvent {
    pub run_id: String,
    pub attempt_id: String,
    pub sequence: u64,
    pub event: Value,
}

// Project directories can overlap even when the two primary directories differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectoryLockMode {
    Shared,
    Exclusive,
}

type ActiveLocks = HashMap<String, (Vec<PathBuf>, DirectoryLockMode)>;

#[derive(Clone, Default)]
pub struct ExecutionManager(Arc<Mutex<ActiveLocks>>);
pub struct ExecutionPermit {
    manager: ExecutionManager,
    id: String,
}
impl Drop for ExecutionPermit {
    fn drop(&mut self) {
        self.manager.0.lock().unwrap().remove(&self.id);
    }
}
impl ExecutionManager {
    fn blocker(
        active: &HashMap<String, (Vec<PathBuf>, DirectoryLockMode)>,
        directories: &[PathBuf],
        mode: DirectoryLockMode,
    ) -> Option<&'static str> {
        if active.len() >= 4 {
            return Some("CAPACITY_REACHED");
        }
        if active.values().any(|(locked_dirs, locked_mode)| {
            if mode == DirectoryLockMode::Shared && *locked_mode == DirectoryLockMode::Shared {
                return false;
            }
            locked_dirs.iter().any(|locked| {
                directories
                    .iter()
                    .any(|path| path.starts_with(locked) || locked.starts_with(path))
            })
        }) {
            return Some("DIRECTORY_BUSY");
        }
        None
    }

    pub(crate) fn pickup_blocker(
        &self,
        directories: &[PathBuf],
        mode: DirectoryLockMode,
    ) -> Option<&'static str> {
        Self::blocker(&self.0.lock().unwrap(), directories, mode)
    }

    pub fn reserve(
        &self,
        directories: Vec<PathBuf>,
        mode: DirectoryLockMode,
    ) -> Result<ExecutionPermit> {
        let mut active = self.0.lock().unwrap();
        match Self::blocker(&active, &directories, mode) {
            Some("CAPACITY_REACHED") => anyhow::bail!("execution capacity reached"),
            Some(_) => anyhow::bail!("directory already has an active execution"),
            None => {}
        }
        let id = Uuid::new_v4().to_string();
        active.insert(id.clone(), (directories, mode));
        Ok(ExecutionPermit {
            manager: self.clone(),
            id,
        })
    }
}

fn state_name(state: i32) -> &'static str {
    match pb::RunState::try_from(state).unwrap_or_default() {
        pb::RunState::Queued => "queued",
        pb::RunState::Dispatched => "dispatched",
        pb::RunState::Running => "running",
        pb::RunState::WaitingInput => "waiting_input",
        pb::RunState::WaitingApproval => "waiting_approval",
        pb::RunState::Completed => "completed",
        pb::RunState::Failed => "failed",
        pb::RunState::Cancelled => "cancelled",
        _ => "unspecified",
    }
}

fn parse_json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

pub(crate) fn log_execution_event(event: &pb::ExecutionEvent) {
    let Some(attempt) = &event.attempt else {
        return;
    };
    let run = &attempt.run_id;
    let id = &attempt.attempt_id;
    match &event.payload {
        Some(execution_event::Payload::State(value)) => eprintln!(
            "reind: run state run_id={run} attempt_id={id} state={}",
            value.state().as_str_name()
        ),
        Some(execution_event::Payload::Error(value)) => eprintln!(
            "reind: run error run_id={run} attempt_id={id} code={} message={:?}",
            value.code, value.message
        ),
        Some(execution_event::Payload::Result(value)) => eprintln!(
            "reind: run finished run_id={run} attempt_id={id} state={} execution_stopped={}",
            value.state().as_str_name(),
            value.execution_stopped
        ),
        _ => {}
    }
}

pub(crate) fn local_event(event: pb::ExecutionEvent) -> LocalEvent {
    let payload = match event.payload.unwrap() {
        execution_event::Payload::State(v) => json!({"type":"state","state":state_name(v.state)}),
        execution_event::Payload::Text(v) => {
            json!({"type":"text","item_id":v.item_id,"text":v.text,"complete":v.complete,"reasoning":v.reasoning})
        }
        execution_event::Payload::Tool(v) => {
            json!({"type":"tool","call_id":v.call_id,"name":v.name,"input":parse_json(&v.input_json),"output":parse_json(&v.output_json),"complete":v.complete,"is_error":v.is_error})
        }
        execution_event::Payload::Interaction(v) => {
            json!({"type":"interaction","interaction_id":v.interaction_id,"approval_required":v.approval_required,"method":v.method,"parameters":parse_json(&v.parameters_json)})
        }
        execution_event::Payload::Error(v) => {
            json!({"type":"error","code":v.code,"message":v.message})
        }
        execution_event::Payload::Usage(v) => {
            json!({"type":"usage","model":v.model,"input_tokens":v.input_tokens,"output_tokens":v.output_tokens,"cache_read_tokens":v.cache_read_tokens,"cache_write_tokens":v.cache_write_tokens})
        }
        execution_event::Payload::Capabilities(v) => {
            json!({"type":"capabilities","capabilities":v})
        }
        execution_event::Payload::Configuration(v) => json!({"type":"configuration","options":v}),
        execution_event::Payload::Baseline(v) => {
            json!({"type":"configuration_baseline","options":v})
        }
        execution_event::Payload::Recovery(v) => json!({"type":"session_recovery","method":v}),
        execution_event::Payload::TurnStarted(v) => json!({"type":"turn_started","turn":v}),
        execution_event::Payload::TurnFinished(v) => json!({"type":"turn_finished","turn":v}),
        execution_event::Payload::Result(v) => {
            json!({"type":"result","state":state_name(v.state),"output":v.output,"execution_stopped":v.execution_stopped})
        }
    };
    let attempt = event.attempt.unwrap();
    LocalEvent {
        run_id: attempt.run_id,
        attempt_id: attempt.attempt_id,
        sequence: event.sequence,
        event: payload,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_locks_allow_shared_concurrency_and_block_exclusive_overlaps() {
        let manager = ExecutionManager::default();
        let repo = PathBuf::from("/workspace/repo");
        let sub = PathBuf::from("/workspace/repo/sub");
        let other = PathBuf::from("/workspace/other");

        let shared_a = manager
            .reserve(vec![repo.clone()], DirectoryLockMode::Shared)
            .unwrap();
        let shared_b = manager
            .reserve(vec![sub.clone()], DirectoryLockMode::Shared)
            .unwrap();

        assert_eq!(
            manager.pickup_blocker(std::slice::from_ref(&repo), DirectoryLockMode::Exclusive),
            Some("DIRECTORY_BUSY")
        );
        assert!(
            manager
                .reserve(vec![repo.clone()], DirectoryLockMode::Exclusive)
                .is_err()
        );

        let exclusive_other = manager
            .reserve(vec![other], DirectoryLockMode::Exclusive)
            .unwrap();
        let shared_c = manager
            .reserve(vec![repo.clone()], DirectoryLockMode::Shared)
            .unwrap();
        assert_eq!(
            manager.pickup_blocker(
                &[PathBuf::from("/workspace/fourth")],
                DirectoryLockMode::Shared
            ),
            Some("CAPACITY_REACHED")
        );

        drop((shared_a, shared_b, shared_c, exclusive_other));

        let exclusive_repo = manager
            .reserve(vec![repo], DirectoryLockMode::Exclusive)
            .unwrap();
        assert_eq!(
            manager.pickup_blocker(&[sub], DirectoryLockMode::Shared),
            Some("DIRECTORY_BUSY")
        );
        drop(exclusive_repo);
    }
}
