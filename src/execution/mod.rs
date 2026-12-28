//! Rein execution events and directory concurrency control.
pub mod events;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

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
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub execution_plan: Value,
    #[serde(default)]
    pub effective_config: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) spec_turn: Option<crate::workflow::SpecTurn>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Value::is_null")]
    pub workspace_baseline: Value,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fork: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_directory: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_reason: Option<String>,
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

/// A native mode or an approval rule cannot prove filesystem isolation.
pub const LOCAL_LOCK_MODE: DirectoryLockMode = DirectoryLockMode::Exclusive;

#[derive(Clone)]
struct ActiveExecution {
    directories: Vec<PathBuf>,
    mode: DirectoryLockMode,
    session_key: String,
}

struct QueuedWaiter {
    id: String,
    session_key: String,
    directories: Vec<PathBuf>,
    mode: DirectoryLockMode,
    cancel: CancellationToken,
    granted: oneshot::Sender<ExecutionPermit>,
}

struct SchedulerState {
    max_processes: usize,
    active: HashMap<String, ActiveExecution>,
    sessions: HashMap<String, ActiveExecution>,
    background: HashMap<String, ActiveExecution>,
    waiters: VecDeque<QueuedWaiter>,
}

impl SchedulerState {
    fn new(max_processes: usize) -> Self {
        Self {
            max_processes: max_processes.max(1),
            active: HashMap::new(),
            sessions: HashMap::new(),
            background: HashMap::new(),
            waiters: VecDeque::new(),
        }
    }

    fn capacity_used(&self) -> usize {
        self.active.len() + self.background.keys().filter(|session| {
            !self.active.values().any(|entry| &entry.session_key == *session)
        }).count()
    }

    fn directory_conflicts(&self, directories: &[PathBuf], mode: DirectoryLockMode, session_key: &str) -> bool {
        self.active.values().chain(self.background.iter().filter_map(|(key, entry)| (key != session_key).then_some(entry))).any(|entry| {
            if mode == DirectoryLockMode::Shared && entry.mode == DirectoryLockMode::Shared {
                return false;
            }
            entry.directories.iter().any(|locked| {
                directories
                    .iter()
                    .any(|path| path.starts_with(locked) || locked.starts_with(path))
            })
        })
    }

    fn blocker(&self, directories: &[PathBuf], mode: DirectoryLockMode, session_key: &str) -> Option<&'static str> {
        if self.capacity_used() >= self.max_processes && !self.background.contains_key(session_key) {
            return Some("CAPACITY_REACHED");
        }
        if self.directory_conflicts(directories, mode, session_key) {
            return Some("DIRECTORY_BUSY");
        }
        None
    }

    fn record_active(&mut self, id: String, entry: ActiveExecution) {
        if !entry.session_key.is_empty() {
            self.sessions.insert(entry.session_key.clone(), entry.clone());
        }
        self.active.insert(id, entry);
    }

    fn prune_cancelled(&mut self) {
        self.waiters
            .retain(|waiter| !waiter.cancel.is_cancelled() && !waiter.granted.is_closed());
    }

    fn drain_runnable(&mut self, manager: &ExecutionManager) {
        self.prune_cancelled();
        loop {
            let next_index = self.waiters.iter().position(|waiter| {
                !waiter.cancel.is_cancelled()
                    && !waiter.granted.is_closed()
                    && self.blocker(&waiter.directories, waiter.mode, &waiter.session_key).is_none()
            });
            let Some(index) = next_index else {
                break;
            };
            let waiter = self.waiters.remove(index).unwrap();
            let id = waiter.id.clone();
            self.record_active(
                id.clone(),
                ActiveExecution {
                    directories: waiter.directories,
                    mode: waiter.mode,
                    session_key: waiter.session_key,
                },
            );
            let permit = ExecutionPermit {
                manager: manager.clone(),
                id: Some(id.clone()),
            };
            if let Err(mut permit) = waiter.granted.send(permit) {
                // The receiver can close between pruning and sending. Release the
                // reservation here while holding the scheduler lock, then disarm Drop.
                permit.id = None;
                self.active.remove(&id);
            }
        }
    }
}

pub enum ReserveOutcome {
    Granted(ExecutionPermit),
    Queued(oneshot::Receiver<ExecutionPermit>),
}

#[derive(Clone)]
pub struct ExecutionManager(Arc<Mutex<SchedulerState>>);

impl Default for ExecutionManager {
    fn default() -> Self {
        Self::new(crate::DEFAULT_MAX_PROCESSES)
    }
}

pub struct ExecutionPermit {
    manager: ExecutionManager,
    id: Option<String>,
}

impl Drop for ExecutionPermit {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else { return };
        let mut state = self.manager.0.lock().unwrap();
        state.active.remove(&id);
        state.drain_runnable(&self.manager);
    }
}

impl ExecutionManager {
    pub fn new(max_processes: usize) -> Self {
        Self(Arc::new(Mutex::new(SchedulerState::new(max_processes))))
    }

    pub fn max_processes(&self) -> usize {
        self.0.lock().unwrap().max_processes
    }

    pub fn active_count(&self) -> usize {
        self.0.lock().unwrap().active.len()
    }

    pub fn queued_count(&self) -> usize {
        let mut state = self.0.lock().unwrap();
        state.prune_cancelled();
        state.waiters.len()
    }

    pub(crate) fn pickup_blocker(
        &self,
        directories: &[PathBuf],
        mode: DirectoryLockMode,
    ) -> Option<&'static str> {
        let mut state = self.0.lock().unwrap();
        state.prune_cancelled();
        state.blocker(directories, mode, "")
    }

    pub fn reserve(
        &self,
        directories: Vec<PathBuf>,
        mode: DirectoryLockMode,
    ) -> Result<ExecutionPermit> {
        self.try_reserve(Uuid::new_v4().to_string(), String::new(), directories, mode)
    }

    pub fn try_reserve(
        &self,
        id: String,
        session_key: String,
        directories: Vec<PathBuf>,
        mode: DirectoryLockMode,
    ) -> Result<ExecutionPermit> {
        let mut state = self.0.lock().unwrap();
        state.prune_cancelled();
        match state.blocker(&directories, mode, &session_key) {
            Some("CAPACITY_REACHED") => anyhow::bail!("execution capacity reached"),
            Some(_) => anyhow::bail!("directory already has an active execution"),
            None => {}
        }
        state.record_active(
            id.clone(),
            ActiveExecution {
                directories,
                mode,
                session_key,
            },
        );
        Ok(ExecutionPermit {
            manager: self.clone(),
            id: Some(id),
        })
    }

    pub fn reserve_or_queue(
        &self,
        id: String,
        session_key: String,
        directories: Vec<PathBuf>,
        mode: DirectoryLockMode,
        cancel: CancellationToken,
    ) -> ReserveOutcome {
        let (tx, mut rx) = oneshot::channel();
        {
            let mut state = self.0.lock().unwrap();
            state.prune_cancelled();
            state.waiters.push_back(QueuedWaiter {
                id,
                session_key,
                directories,
                mode,
                cancel,
                granted: tx,
            });
            state.drain_runnable(self);
        }
        match rx.try_recv() {
            Ok(permit) => ReserveOutcome::Granted(permit),
            Err(_) => ReserveOutcome::Queued(rx),
        }
    }

    pub(crate) fn wait_reason(&self, id: &str) -> Option<&'static str> {
        let state = self.0.lock().unwrap();
        let waiter = state.waiters.iter().find(|waiter| waiter.id == id)?;
        state.blocker(&waiter.directories, waiter.mode, &waiter.session_key)
    }

    pub fn cancel_queued(&self, id: &str) -> bool {
        let mut state = self.0.lock().unwrap();
        let before = state.waiters.len();
        state.waiters.retain(|waiter| waiter.id != id);
        let removed = state.waiters.len() < before;
        if removed {
            state.drain_runnable(self);
        }
        removed
    }

    pub(crate) fn update_background(&self, session_key: &str, busy: bool) {
        let mut state = self.0.lock().unwrap();
        if busy {
            if let Some(entry) = state.sessions.get(session_key).cloned() {
                // A rejected replacement must not release the original worker's directories.
                state.background.entry(session_key.to_owned()).or_insert(entry);
            }
        } else if state.background.remove(session_key).is_some() {
            state.drain_runnable(self);
        }
    }

    pub(crate) fn forget_session(&self, session_key: &str) {
        let mut state = self.0.lock().unwrap();
        if !state.active.values().any(|entry| entry.session_key == session_key) {
            state.sessions.remove(session_key);
        }
        if state.background.remove(session_key).is_some() {
            state.drain_runnable(self);
        }
    }

    pub fn active_session_keys(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .active
            .values()
            .map(|entry| entry.session_key.clone())
            .collect()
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
            json!({"type":"interaction","created_at":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis(),"interaction_id":v.interaction_id,"approval_required":v.approval_required,"method":v.method,"parameters":parse_json(&v.parameters_json)})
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
        execution_event::Payload::PromptAccepted(v) => json!({"type":"prompt_accepted","receipt":v}),
        execution_event::Payload::SessionState(v) => json!({"type":"session_state","session_state":v}),
        execution_event::Payload::Quota(v) => json!({"type":"quota","quota":v}),
        execution_event::Payload::ContextUsage(v) => json!({"type":"context_usage","context":v}),
        execution_event::Payload::TurnUsage(v) => json!({"type":"turn_usage","usage":v}),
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
        let manager = ExecutionManager::new(4);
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

    #[test]
    fn background_retains_directory_and_capacity_but_same_session_can_reuse() {
        let manager = ExecutionManager::new(2);
        let workspace = PathBuf::from("/tmp/bg-workspace");
        let first = manager.try_reserve("first".into(), "bg".into(), vec![workspace.clone()], DirectoryLockMode::Exclusive).unwrap();
        manager.update_background("bg", true);
        drop(first);
        assert_eq!(manager.pickup_blocker(std::slice::from_ref(&workspace), DirectoryLockMode::Exclusive), Some("DIRECTORY_BUSY"));
        let second = manager.try_reserve("second".into(), "other".into(), vec![PathBuf::from("/tmp/other-workspace")], DirectoryLockMode::Exclusive).unwrap();
        assert_eq!(manager.pickup_blocker(&[PathBuf::from("/tmp/third-workspace")], DirectoryLockMode::Exclusive), Some("CAPACITY_REACHED"));
        let reused = manager.try_reserve("reused".into(), "bg".into(), vec![workspace.clone()], DirectoryLockMode::Exclusive).unwrap();
        drop(reused);
        drop(second);
        let replacement = manager.try_reserve("replacement".into(), "bg".into(),
            vec![PathBuf::from("/tmp/replacement")], DirectoryLockMode::Exclusive).unwrap();
        drop(replacement);
        assert_eq!(manager.pickup_blocker(std::slice::from_ref(&workspace), DirectoryLockMode::Exclusive), Some("DIRECTORY_BUSY"));
        manager.forget_session("bg");
        assert_eq!(manager.pickup_blocker(&[workspace], DirectoryLockMode::Exclusive), None);
    }

    #[tokio::test]
    async fn unified_scheduler_queues_fifo_skips_dir_conflict_without_starvation_and_cancels() {
        let manager = ExecutionManager::new(2);
        let dir_a = PathBuf::from("/tmp/sched-a");
        let dir_b = PathBuf::from("/tmp/sched-b");
        let dir_c = PathBuf::from("/tmp/sched-c");

        let ReserveOutcome::Granted(p1) = manager.reserve_or_queue(
            "r1".into(),
            "s1".into(),
            vec![dir_a.clone()],
            DirectoryLockMode::Exclusive,
            CancellationToken::new(),
        ) else {
            panic!("expected immediate grant for r1");
        };
        let ReserveOutcome::Granted(p2) = manager.reserve_or_queue(
            "r2".into(),
            "s2".into(),
            vec![dir_b.clone()],
            DirectoryLockMode::Exclusive,
            CancellationToken::new(),
        ) else {
            panic!("expected immediate grant for r2");
        };

        let c4 = CancellationToken::new();
        let ReserveOutcome::Queued(mut rx3) = manager.reserve_or_queue(
            "r3".into(),
            "s3".into(),
            vec![dir_a.clone()],
            DirectoryLockMode::Exclusive,
            CancellationToken::new(),
        ) else {
            panic!("expected queued r3");
        };
        let ReserveOutcome::Queued(mut rx4) = manager.reserve_or_queue(
            "r4".into(),
            "s4".into(),
            vec![dir_c.clone()],
            DirectoryLockMode::Exclusive,
            c4.clone(),
        ) else {
            panic!("expected queued r4");
        };
        let ReserveOutcome::Queued(mut rx5) = manager.reserve_or_queue(
            "r5".into(),
            "s5".into(),
            vec![dir_c.clone()],
            DirectoryLockMode::Exclusive,
            CancellationToken::new(),
        ) else {
            panic!("expected queued r5");
        };
        assert_eq!(manager.active_count(), 2);
        assert_eq!(manager.queued_count(), 3);

        c4.cancel();
        assert!(manager.cancel_queued("r4"));
        assert!(rx4.try_recv().is_err());
        assert_eq!(manager.queued_count(), 2);

        drop(p2);
        assert!(rx3.try_recv().is_err(), "r3 still blocked by dir_a");
        let p5 = rx5
            .try_recv()
            .expect("unrelated r5 must advance past dir_a conflict");
        assert_eq!(manager.active_count(), 2);
        assert_eq!(manager.queued_count(), 1);

        drop(p1);
        let p3 = rx3
            .try_recv()
            .expect("r3 must acquire once dir_a frees");
        assert_eq!(manager.active_count(), 2);
        assert_eq!(manager.queued_count(), 0);
        drop((p3, p5));
        assert_eq!(manager.active_count(), 0);
    }
}
