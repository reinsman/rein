//! Owns live ACP sessions (dual-version v2/v1), independent probe pool, and per-turn authorization leases.
use super::{
    client::{
        self, CurrentTurn, Event, Launch, LiveSession, ProbeResult, RunRequest, SteerRequest,
        TurnResult, V2SessionShared,
    },
    protocol::{
        ForegroundState, ManagedSlot, ManagedTransport, NegotiatedInit, v1_outcome_to_v2,
        v2_configs_to_v1, v2_permission_to_v1, v2_stop_reason_label, v2_update_to_v1,
    },
};
use agent_client_protocol::{
    Agent, Client,
    schema::ProtocolVersion,
    v1::{ConnectionTo as V1Connection, schema::*},
    v2::{ConnectionTo as V2Connection, InitializeOutcome, schema as v2s},
};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::os::unix::ffi::OsStrExt;
use std::{
    collections::HashMap,
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub const TOKEN_FILE_ENV: &str = "REIN_RUN_ACCESS_FILE";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ProbeKey {
    pub agent_id: String,
    pub cwd: PathBuf,
    pub config_fingerprint: String,
    pub auth_scope: String,
}

#[derive(Clone)]
pub struct ProbeOutcome {
    pub initialized: NegotiatedInit,
    pub options: Vec<SessionConfigOption>,
    pub quota: Option<serde_json::Value>,
    pub quota_error: Option<String>,
    pub spawn_count: usize,
}

impl From<ProbeResult> for ProbeOutcome {
    fn from(value: ProbeResult) -> Self {
        Self {
            initialized: value.initialized,
            options: value.options,
            quota: value.quota,
            quota_error: value.quota_error,
            spawn_count: value.spawn_count,
        }
    }
}

type ProbeChannel = tokio::sync::watch::Receiver<Option<Result<ProbeOutcome, String>>>;

#[derive(Clone)]
pub struct ProbePool {
    semaphore: Arc<tokio::sync::Semaphore>,
    in_flight: Arc<Mutex<HashMap<ProbeKey, ProbeChannel>>>,
    max_probe_processes: usize,
}

impl Default for ProbePool {
    fn default() -> Self {
        Self::new(crate::DEFAULT_MAX_PROBE_PROCESSES)
    }
}

impl ProbePool {
    pub fn new(max_probe_processes: usize) -> Self {
        let limit = max_probe_processes.max(1);
        Self {
            semaphore: Arc::new(tokio::sync::Semaphore::new(limit)),
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            max_probe_processes: limit,
        }
    }

    pub fn max_probe_processes(&self) -> usize {
        self.max_probe_processes
    }

    pub async fn probe(&self, key: ProbeKey, mut launch: Launch) -> Result<ProbeOutcome> {
        let (mut rx, leader) = {
            let mut map = self.in_flight.lock().await;
            if let Some(existing) = map.get(&key) {
                (existing.clone(), None)
            } else {
                let (tx, rx) = tokio::sync::watch::channel(None);
                map.insert(key.clone(), rx.clone());
                (rx, Some(tx))
            }
        };
        if let Some(tx) = leader {
            launch.startup_timeout = launch.startup_timeout.min(Duration::from_secs(30));
            let pool = self.clone();
            // HTTP request cancellation must not abandon the coalesced entry or release
            // process capacity before the probe finishes terminating its child.
            tokio::spawn(async move {
                let result = async {
                    let _permit = pool.semaphore.acquire().await.context("probe pool closed")?;
                    client::probe(launch).await.map(ProbeOutcome::from)
                }
                .await
                .map_err(|error| format!("{error:#}"));
                let mut map = pool.in_flight.lock().await;
                let _ = tx.send(Some(result));
                map.remove(&key);
            });
        }
        loop {
            if let Some(outcome) = rx.borrow().clone() {
                return outcome.map_err(anyhow::Error::msg);
            }
            if rx.changed().await.is_err() {
                anyhow::bail!("coalesced ACP probe terminated unexpectedly");
            }
        }
    }
}

struct Job {
    generation: u64,
    request: RunRequest,
    events: mpsc::Sender<Event>,
    cancel: CancellationToken,
    token: Option<String>,
    response: oneshot::Sender<Result<TurnResult>>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LiveSessionStatus {
    #[serde(skip)]
    pub generation: u64,
    pub protocol_version: Option<u16>,
    pub active: bool,
    pub background_busy: bool,
    pub spawn_count: usize,
}

struct Worker {
    generation: Arc<AtomicU64>,
    signature: [u8; 32],
    jobs: mpsc::Sender<Job>,
    steer: mpsc::Sender<SteerRequest>,
    stop: CancellationToken,
    active: Arc<AtomicBool>,
    protocol_version: Arc<AtomicU16>,
    background_busy: Arc<AtomicBool>,
    last_used: Arc<std::sync::Mutex<std::time::Instant>>,
    slot: ManagedSlot,
    task: JoinHandle<Result<()>>,
}

impl Worker {
    async fn shutdown(self) -> Result<()> {
        self.stop.cancel();
        self.task.await.context("join ACP process supervisor")?
    }
}

#[derive(Debug)]
pub struct RunFailure {
    pub cleanup_confirmed: bool,
    pub cause: anyhow::Error,
}
impl std::fmt::Display for RunFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{:#}", self.cause)
    }
}
impl std::error::Error for RunFailure {}

#[derive(Debug, Clone)]
pub enum BackgroundSessionEvent {
    StateChanged {
        session_key: String,
        foreground: ForegroundState,
        stop_reason: Option<String>,
        background: super::protocol::BackgroundStatus,
    },
    ConfigChanged {
        session_key: String,
        options: Vec<SessionConfigOption>,
        generation: Arc<AtomicU64>,
        observed_generation: u64,
        active: Arc<AtomicBool>,
    },
    AutonomousTurnStarted {
        session_key: String,
        turn_id: String,
    },
    AutonomousTurnFinished {
        session_key: String,
        turn_id: String,
        stop_reason: Option<String>,
        usage: Option<super::protocol::NormalizedUsage>,
    },
    BackgroundTimedOut {
        session_key: String,
        reason: String,
    },
}

#[derive(Clone)]
pub struct SessionPool {
    workers: Arc<Mutex<HashMap<String, Worker>>>,
    max_processes: usize,
    observer: Option<mpsc::UnboundedSender<BackgroundSessionEvent>>,
    execution: Option<crate::execution::ExecutionManager>,
}

impl Default for SessionPool {
    fn default() -> Self {
        Self::new(crate::DEFAULT_MAX_PROCESSES)
    }
}

struct LeaseFile(Option<PathBuf>);

impl LeaseFile {
    fn new(launch: &mut Launch, scoped: bool) -> Result<Self> {
        launch.env.remove(std::ffi::OsStr::new(TOKEN_FILE_ENV));
        if !scoped {
            return Ok(Self(None));
        }
        let root = launch
            .env
            .get(std::ffi::OsStr::new("REIND_HOME"))
            .context("scoped ACP process needs REIND_HOME")?;
        let directory = PathBuf::from(root).join("acp-leases");
        fs::create_dir_all(&directory)?;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
        let path = directory.join(format!("{}.token", uuid::Uuid::new_v4()));
        launch
            .env
            .insert(TOKEN_FILE_ENV.into(), path.clone().into_os_string());
        Ok(Self(Some(path)))
    }

    fn assign(&self, token: Option<&str>) -> Result<()> {
        if let Some(path) = &self.0 {
            let token = token.context("missing scoped run token")?;
            let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
            let result = (|| -> Result<()> {
                let mut file = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&temporary)?;
                file.write_all(token.as_bytes())?;
                fs::rename(&temporary, path)?;
                Ok(())
            })();
            let _ = fs::remove_file(temporary);
            result?;
        }
        Ok(())
    }

    fn revoke(&self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for LeaseFile {
    fn drop(&mut self) {
        self.revoke();
    }
}

impl SessionPool {
    pub fn new(max_processes: usize) -> Self {
        Self {
            workers: Arc::new(Mutex::new(HashMap::new())),
            max_processes: max_processes.max(1),
            observer: None,
            execution: None,
        }
    }

    pub fn with_observer(
        max_processes: usize,
        observer: mpsc::UnboundedSender<BackgroundSessionEvent>,
    ) -> Self {
        Self {
            workers: Arc::new(Mutex::new(HashMap::new())),
            max_processes: max_processes.max(1),
            observer: Some(observer),
            execution: None,
        }
    }

    pub(crate) fn attach_execution(mut self, execution: crate::execution::ExecutionManager) -> Self {
        self.execution = Some(execution);
        self
    }

    pub fn max_processes(&self) -> usize {
        self.max_processes
    }

    pub async fn live_worker_count(&self) -> usize {
        let workers = self.workers.lock().await;
        workers
            .values()
            .filter(|worker| !worker.jobs.is_closed())
            .count()
    }

    pub async fn protocol_version(&self, session_key: &str) -> Option<u16> {
        let workers = self.workers.lock().await;
        let version = workers
            .get(session_key)
            .map(|w| w.protocol_version.load(Ordering::Acquire))?;
        (version > 0).then_some(version)
    }

    pub async fn session_status(&self, session_key: &str) -> Option<LiveSessionStatus> {
        let workers = self.workers.lock().await;
        let worker = workers.get(session_key)?;
        if worker.jobs.is_closed() {
            return None;
        }
        let version = worker.protocol_version.load(Ordering::Acquire);
        Some(LiveSessionStatus {
            protocol_version: (version > 0).then_some(version),
            active: worker.active.load(Ordering::Acquire),
            background_busy: worker.background_busy.load(Ordering::Acquire),
            spawn_count: worker.slot.spawn_count(),
            generation: worker.generation.load(Ordering::Acquire),
        })
    }

    /// Send a mid-turn Steer prompt directly on a verified active ACP v2 session.
    /// Never cancels or simulates Steer on v1 connections.
    pub async fn steer(&self, session_key: &str, prompt: Vec<ContentBlock>) -> Result<String> {
        let generation = self
            .session_status(session_key)
            .await
            .context("no active ACP session")?
            .generation;
        self.steer_generation(session_key, prompt, generation).await
    }

    pub(crate) async fn steer_generation(
        &self,
        session_key: &str,
        prompt: Vec<ContentBlock>,
        expected_generation: u64,
    ) -> Result<String> {
        let (steer_tx, generation) = {
            let workers = self.workers.lock().await;
            let worker = workers
                .get(session_key)
                .context("no active ACP session for Steer; use Queue instead")?;
            let version = worker.protocol_version.load(Ordering::Acquire);
            ensure!(
                version == 2,
                "Steer requires a verified ACP v2 connection (current protocol: v{version}); use Queue instead"
            );
            ensure!(
                worker.active.load(Ordering::Acquire),
                "session is not currently running a foreground turn; use Queue instead"
            );
            ensure!(
                worker.generation.load(Ordering::Acquire) == expected_generation,
                "ACP turn changed before Steer"
            );
            (worker.steer.clone(), expected_generation)
        };
        let (reply_tx, reply_rx) = oneshot::channel();
        steer_tx
            .send(SteerRequest {
                generation,
                prompt,
                reply: reply_tx,
            })
            .await
            .map_err(|_| anyhow::anyhow!("ACP v2 session closed before accepting Steer"))?;
        reply_rx
            .await
            .context("ACP v2 session did not acknowledge Steer")?
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn run(
        &self,
        session_key: &str,
        scope: &str,
        mut launch: Launch,
        request: RunRequest,
        events: mpsc::Sender<Event>,
        cancel: CancellationToken,
        idle_ttl: Duration,
    ) -> Result<TurnResult> {
        if cancel.is_cancelled() {
            return Ok(TurnResult {
                protocol_version: self.protocol_version(session_key).await.unwrap_or(1),
                stop_reason: StopReason::Cancelled,
                stop_reason_label: "cancelled".into(),
                message_id: None,
                usage: None,
            });
        }
        let token = launch
            .env
            .remove(std::ffi::OsStr::new(crate::AGENT_TOKEN))
            .map(|token| token.to_string_lossy().into_owned());
        launch.env.remove(std::ffi::OsStr::new("REIN_AGENT_RUN"));
        launch.env.remove(std::ffi::OsStr::new(TOKEN_FILE_ENV));
        let environment: Vec<_> = launch
            .env
            .iter()
            .map(|(key, value)| (key.as_os_str().as_bytes(), value.as_os_str().as_bytes()))
            .collect();
        let executable = std::fs::metadata(&launch.command).ok().map(|m| {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec())
        });
        let signature: [u8; 32] = Sha256::digest(serde_json::to_vec(&(
            executable,
            scope,
            &launch.command,
            &launch.args,
            &launch.mcp_servers,
            &launch.cwd,
            environment,
            &request.additional_directories,
            &request.config.permissions,
            &request.system_instructions,
            token.is_some(),
            launch.startup_timeout.as_millis(),
            launch.turn_timeout.as_millis(),
            launch.cancel_grace.as_millis(),
            idle_ttl.as_millis(),
        ))?)
        .into();
        let mut workers = self.workers.lock().await;
        if let Some(existing) = workers.get(session_key) {
            ensure!(
                !existing.active.load(Ordering::Acquire),
                "ACP session is active"
            );
            if request.session.is_none()
                || existing.signature != signature
                || existing.jobs.is_closed()
            {
                ensure!(!existing.background_busy.load(Ordering::Acquire),
                    "stop active background work before changing execution permissions");
                workers.remove(session_key).unwrap().shutdown().await?;
            }
        }
        let closed: Vec<_> = workers
            .iter()
            .filter(|(_, worker)| worker.jobs.is_closed())
            .map(|(key, _)| key.clone())
            .collect();
        for key in closed {
            workers.remove(&key).unwrap().shutdown().await?;
        }
        if !workers.contains_key(session_key) {
            if workers.len() >= self.max_processes {
                // Prefer evicting an idle worker with NO active background work first.
                let idle = workers
                    .iter()
                    .filter(|(_, worker)| {
                        !worker.active.load(Ordering::Acquire)
                            && !worker.background_busy.load(Ordering::Acquire)
                    })
                    .min_by_key(|(_, worker)| *worker.last_used.lock().unwrap())
                    .map(|(id, _)| id.clone())
                    .context("ACP process capacity reached")?;
                workers.remove(&idle).unwrap().shutdown().await?;
            }
            let lease = LeaseFile::new(&mut launch, token.is_some())?;
            let (jobs, receiver) = mpsc::channel(1);
            let (steer_tx, steer_rx) = mpsc::channel(16);
            let stop = CancellationToken::new();
            let active = Arc::new(AtomicBool::new(false));
            let generation = Arc::new(AtomicU64::new(0));
            let protocol_version = Arc::new(AtomicU16::new(0));
            let background_busy = Arc::new(AtomicBool::new(false));
            let last_used = Arc::new(std::sync::Mutex::new(std::time::Instant::now()));
            let slot = ManagedSlot::default();
            let task = tokio::spawn(worker(
                session_key.to_owned(),
                launch,
                lease,
                receiver,
                steer_rx,
                stop.clone(),
                active.clone(),
                generation.clone(),
                protocol_version.clone(),
                background_busy.clone(),
                last_used.clone(),
                slot.clone(),
                self.observer.clone(),
                self.execution.clone(),
                idle_ttl,
            ));
            workers.insert(
                session_key.to_owned(),
                Worker {
                    generation,
                    signature,
                    jobs,
                    steer: steer_tx,
                    stop,
                    active,
                    protocol_version,
                    background_busy,
                    last_used,
                    slot,
                    task,
                },
            );
        }
        let entry = workers.get(session_key).unwrap();
        let active = entry.active.clone();
        let (response, receiver) = oneshot::channel();
        entry.active.store(true, Ordering::Release);
        static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
        let generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
        entry.generation.store(generation, Ordering::Release);
        let send = entry
            .jobs
            .send(Job {
                generation,
                request,
                events,
                cancel,
                token,
                response,
            })
            .await;
        drop(workers);
        if send.is_err() {
            active.store(false, Ordering::Release);
            bail!("ACP session process exited");
        }
        let result = receiver
            .await
            .context("ACP session worker stopped unexpectedly")
            .and_then(|result| result);
        match result {
            Ok(response) => Ok(response),
            Err(cause) => {
                let cleanup_confirmed = self.close(session_key).await.is_ok();
                Err(RunFailure {
                    cleanup_confirmed,
                    cause,
                }
                .into())
            }
        }
    }

    pub async fn close(&self, session: &str) -> Result<()> {
        let mut workers = self.workers.lock().await;
        if let Some(worker) = workers.remove(session) {
            worker.shutdown().await?;
        }
        Ok(())
    }

    pub async fn close_agent(&self, agent: &str) -> Result<()> {
        let prefix = format!("{agent}:");
        let mut workers = self.workers.lock().await;
        let keys: Vec<_> = workers
            .keys()
            .filter(|key| key.starts_with(&prefix))
            .cloned()
            .collect();
        for key in keys {
            if let Some(worker) = workers.remove(&key) {
                worker.shutdown().await?;
            }
        }
        Ok(())
    }

    pub async fn shutdown(&self) {
        let tasks = std::mem::take(&mut *self.workers.lock().await);
        for worker in tasks.values() {
            worker.stop.cancel();
        }
        for (_, worker) in tasks {
            let _ = worker.shutdown().await;
        }
    }
}

struct WorkerState {
    first: Option<Job>,
    jobs: mpsc::Receiver<Job>,
    steer_rx: mpsc::Receiver<SteerRequest>,
    lease: LeaseFile,
}

#[derive(Clone)]
struct LiveOptions {
    session: SessionId,
    options: Arc<std::sync::Mutex<Vec<SessionConfigOption>>>,
}

impl From<&LiveSession> for LiveOptions {
    fn from(session: &LiveSession) -> Self {
        Self {
            session: session.id.clone(),
            options: session.options.clone(),
        }
    }
}

#[derive(Clone)]
struct IdleConfigObserver {
    session_key: String,
    generation: Arc<AtomicU64>,
    active: Arc<AtomicBool>,
    events: Option<mpsc::UnboundedSender<BackgroundSessionEvent>>,
    live: Arc<std::sync::Mutex<Option<LiveOptions>>>,
}

impl IdleConfigObserver {
    fn record(&self, session: &SessionId, options: Vec<SessionConfigOption>) {
        let live = self.live.lock().unwrap().clone();
        if let Some(live) = live.filter(|live| &live.session == session) {
            *live.options.lock().unwrap() = options.clone();
            let observed_generation = self.generation.load(Ordering::Acquire);
            if !self.active.load(Ordering::Acquire)
                && self.generation.load(Ordering::Acquire) == observed_generation
                && let Some(events) = &self.events
            {
                let _ = events.send(BackgroundSessionEvent::ConfigChanged {
                    session_key: self.session_key.clone(),
                    options,
                    generation: self.generation.clone(),
                    observed_generation,
                    active: self.active.clone(),
                });
            }
        }
    }
}

struct V2WorkerClient {
    session_key: String,
    launch: Launch,
    state: Arc<Mutex<Option<WorkerState>>>,
    shutdown: CancellationToken,
    active: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    proto: Arc<AtomicU16>,
    bg_busy: Arc<AtomicBool>,
    last_used: Arc<std::sync::Mutex<std::time::Instant>>,
    forced: Arc<AtomicBool>,
    observer: Option<mpsc::UnboundedSender<BackgroundSessionEvent>>,
    execution: Option<crate::execution::ExecutionManager>,
    ttl: Duration,
}

impl agent_client_protocol::ConnectTo<Agent> for V2WorkerClient {
    async fn connect_to(
        self,
        agent: impl agent_client_protocol::ConnectTo<Client>,
    ) -> agent_client_protocol::Result<()> {
        let Self {
            session_key,
            launch,
            state,
            shutdown,
            active,
            generation,
            proto,
            bg_busy,
            last_used,
            forced,
            observer,
            execution,
            ttl,
        } = self;

        let idle_config = IdleConfigObserver {
            session_key: session_key.clone(),
            generation,
            active: active.clone(),
            events: observer.clone(),
            live: Default::default(),
        };
        let notif_idle_config = idle_config.clone();
        let shared = V2SessionShared::default();
        let notif_shared = shared.clone();
        let notif_bg = bg_busy.clone();
        let notif_observer = observer.clone();
        let notif_execution = execution.clone();
        let notif_key = session_key.clone();
        let autonomous_turn_id: Arc<std::sync::Mutex<Option<String>>> = Default::default();
        let notif_auto = autonomous_turn_id.clone();
        let perm_shared = shared.clone();
        let quota_shared = shared.clone();

        Client
            .v2()
            .on_receive_notification(
                async move |notification: v2s::UpdateSessionNotification, _| {
                    let sid_str = notification.session_id.to_string();
                    if notif_shared.session.lock().unwrap().as_ref().is_some_and(|id| id != &sid_str) {
                        return Ok(());
                    }
                    match &notification.update {
                        v2s::SessionUpdate::ReplayComplete(_) => {
                            notif_shared.replaying.store(false, Ordering::Release);
                            notif_shared.replay_done.notify_one();
                            let turn = notif_shared.turn.lock().unwrap().clone();
                            if let Some(turn) = turn {
                                let _ = client::emit(
                                    &turn.events,
                                    Event::ReplayBoundary { replaying: false },
                                )
                                .await;
                            }
                            return Ok(());
                        }
                        v2s::SessionUpdate::StateUpdate(state_upd) => {
                            let prev_fg = *notif_shared.foreground.lock().unwrap();
                            let (fg, stop_reason, usage, idle_sig) = match state_upd {
                                v2s::StateUpdate::Running(_) => {
                                    (ForegroundState::Running, None, None, None)
                                }
                                v2s::StateUpdate::RequiresAction(_) => {
                                    (ForegroundState::RequiresAction, None, None, None)
                                }
                                v2s::StateUpdate::Idle(idle) => {
                                    let sig = client::v2_idle_from_update(idle);
                                    let label = v2_stop_reason_label(idle.stop_reason.as_ref());
                                    (ForegroundState::Idle, label, sig.usage.clone(), Some(sig))
                                }
                                v2s::StateUpdate::Unknown(_) | v2s::StateUpdate::Other(_) => {
                                    (ForegroundState::Unknown, None, None, None)
                                }
                                _ => (ForegroundState::Unknown, None, None, None),
                            };
                            *notif_shared.foreground.lock().unwrap() = fg;
                            let bg_snapshot = {
                                let mut bg = notif_shared.background.lock().unwrap();
                                bg.apply_v2_snapshot(state_upd.background());
                                notif_bg.store(bg.blocks_idle_eviction() || fg != ForegroundState::Idle, Ordering::Release);
                                bg.clone()
                            };
                            if let Some(execution) = &notif_execution {
                                execution.update_background(&notif_key, bg_snapshot.blocks_idle_eviction()
                                    || (fg != ForegroundState::Idle && !notif_shared.turn_active.load(Ordering::Acquire)));
                            }
                            notif_shared.background_changed.notify_one();
                            if !notif_shared.replaying.load(Ordering::Acquire) {
                                let turn = notif_shared.turn.lock().unwrap().clone();
                                if let Some(turn) =
                                    turn.filter(|t| t.session.to_string() == sid_str)
                                {
                                    if prev_fg == ForegroundState::Idle
                                        && fg == ForegroundState::Running
                                        && !notif_shared.turn_active.load(Ordering::Acquire)
                                    {
                                        let _ = client::emit(
                                            &turn.events,
                                            Event::AutonomousTurnStarted,
                                        )
                                        .await;
                                    }
                                    let _ = client::emit(
                                        &turn.events,
                                        Event::StateUpdate {
                                            foreground: fg,
                                            stop_reason,
                                            background: bg_snapshot,
                                            usage,
                                        },
                                    )
                                    .await;
                                } else if let Some(obs) = &notif_observer {
                                    // Between foreground runs: persist state & detect autonomous turns
                                    let is_auto_start = prev_fg == ForegroundState::Idle
                                        && fg == ForegroundState::Running
                                        && !notif_shared.turn_active.load(Ordering::Acquire);
                                    if is_auto_start {
                                        let tid = uuid::Uuid::new_v4().to_string();
                                        *notif_auto.lock().unwrap() = Some(tid.clone());
                                        notif_bg.store(true, Ordering::Release);
                                        let _ = obs.send(
                                            BackgroundSessionEvent::AutonomousTurnStarted {
                                                session_key: notif_key.clone(),
                                                turn_id: tid,
                                            },
                                        );
                                    } else if fg == ForegroundState::Idle
                                        && let Some(tid) = notif_auto.lock().unwrap().take()
                                    {
                                        notif_bg.store(
                                            bg_snapshot.blocks_idle_eviction(),
                                            Ordering::Release,
                                        );
                                        let _ = obs.send(
                                            BackgroundSessionEvent::AutonomousTurnFinished {
                                                session_key: notif_key.clone(),
                                                turn_id: tid,
                                                stop_reason: stop_reason.clone(),
                                                usage: usage.clone(),
                                            },
                                        );
                                    }
                                    let _ = obs.send(BackgroundSessionEvent::StateChanged {
                                        session_key: notif_key.clone(),
                                        foreground: fg,
                                        stop_reason,
                                        background: bg_snapshot,
                                    });
                                }
                                if let Some(sig) = idle_sig {
                                    let _ = notif_shared.idle_tx.send(Some(sig));
                                }
                            }
                            return Ok(());
                        }
                        _ => {}
                    }
                    if notif_shared.replaying.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    let turn = notif_shared.turn.lock().unwrap().clone();
                    if let Some(turn) = turn.filter(|t| t.session.to_string() == sid_str) {
                        if let v2s::SessionUpdate::ConfigOptionUpdate(cfg) = &notification.update {
                            let mapped = v2_configs_to_v1(&cfg.config_options);
                            if !client::mode_valid(&turn, &mapped) {
                                turn.cancel.cancel();
                                client::emit(&turn.events, Event::ModeDrift).await?;
                            }
                            *turn.options.lock().unwrap() = mapped;
                        }
                        if let Some(mapped) =
                            v2_update_to_v1(&notification.session_id, &notification.update)
                        {
                            client::emit(&turn.events, Event::Update(mapped)).await?;
                        }
                    } else if let v2s::SessionUpdate::ConfigOptionUpdate(cfg) = &notification.update {
                        notif_idle_config.record(&SessionId::new(sid_str), v2_configs_to_v1(&cfg.config_options));
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_notification(
                async move |quota: v2s::QuotaStatusUpdateNotification, _| {
                    let turn = quota_shared.turn.lock().unwrap().clone();
                    if let Some(turn) = turn
                        && let Ok(value) = serde_json::to_value(&quota)
                    {
                        let _ = client::emit(&turn.events, Event::QuotaSnapshot(value)).await;
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: v2s::RequestPermissionRequest, responder, connection| {
                    if perm_shared.replaying.load(Ordering::Acquire) {
                        return responder.respond(v2s::RequestPermissionResponse::new(
                            v2s::RequestPermissionOutcome::Cancelled(
                                v2s::CancelledPermissionOutcome::new(),
                            ),
                        ));
                    }
                    let turn = perm_shared
                        .turn
                        .lock()
                        .unwrap()
                        .clone()
                        .filter(|t| t.session.to_string() == request.session_id.to_string());
                    let Some(turn) = turn else {
                        return responder.respond(v2s::RequestPermissionResponse::new(
                            v2s::RequestPermissionOutcome::Cancelled(
                                v2s::CancelledPermissionOutcome::new(),
                            ),
                        ));
                    };
                    let mapped = v2_permission_to_v1(&request);
                    connection.spawn(async move {
                        let (reply, response) = oneshot::channel();
                        let outcome = tokio::select! {
                            _ = turn.cancel.cancelled() => RequestPermissionOutcome::Cancelled,
                            result = client::emit(&turn.events, Event::Permission { request: mapped, reply }) => {
                                result?;
                                tokio::select! {
                                    _ = turn.cancel.cancelled() => RequestPermissionOutcome::Cancelled,
                                    response = response => response.unwrap_or(RequestPermissionOutcome::Cancelled),
                                }
                            }
                        };
                        responder.respond(v2s::RequestPermissionResponse::new(
                            v1_outcome_to_v2(outcome),
                        ))
                    })?;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(agent, move |connection: V2Connection<Agent>| async move {
                let init = tokio::time::timeout(
                    launch.startup_timeout,
                    connection
                        .send_initialize(launch.v2_initialize_request())
                        .block_task(),
                )
                .await;
                let initialized = match init {
                    Ok(Ok(InitializeOutcome::Initialized(resp))) => *resp,
                    Ok(Ok(InitializeOutcome::LowerVersion(_))) | Ok(Ok(_)) => {
                        return Err(agent_client_protocol::Error::invalid_params()
                            .data(serde_json::json!({"reason":"unsupported_protocol_version"})));
                    }
                    Ok(Err(error)) => {
                        if let Some(mut st) = state.lock().await.take()
                            && let Some(first) = st.first.take()
                        {
                            active.store(false, Ordering::Release);
                            let _ = first.response.send(Err(error.into()));
                        }
                        return Ok(());
                    }
                    Err(error) => {
                        if let Some(mut st) = state.lock().await.take()
                            && let Some(first) = st.first.take()
                        {
                            active.store(false, Ordering::Release);
                            let _ = first.response.send(Err(error.into()));
                        }
                        return Ok(());
                    }
                };
                let Some(mut st) = state.lock().await.take() else {
                    return Ok(());
                };
                proto.store(2, Ordering::Release);
                let negotiated = match NegotiatedInit::from_v2(&initialized) {
                    Ok(v) => v,
                    Err(e) => {
                        if let Some(first) = st.first.take() {
                            active.store(false, Ordering::Release);
                            let _ = first.response.send(Err(e));
                        }
                        return Ok(());
                    }
                };
                let mut session: Option<LiveSession> = None;
                let mut next = st.first.take();
                let bg_timeout = launch
                    .env
                    .get(std::ffi::OsStr::new("REIN_BACKGROUND_TIMEOUT_MS"))
                    .and_then(|v| v.to_str())
                    .and_then(|v| v.parse::<u64>().ok())
                    .map(Duration::from_millis)
                    .unwrap_or(launch.turn_timeout);

                while let Some(job) = next {
                    let result = async {
                        // SQLite may still show idle while the observer persists an
                        // autonomous turn. Keep the next Run's token out of that turn.
                        let deadline = tokio::time::Instant::now() + bg_timeout;
                        while *shared.foreground.lock().unwrap() != ForegroundState::Idle {
                            tokio::select! {
                                _ = shared.background_changed.notified() => {}
                                _ = shutdown.cancelled() => bail!("session closed before foreground idle"),
                                _ = job.cancel.cancelled() => bail!("cancelled before foreground idle"),
                                _ = tokio::time::sleep_until(deadline) => bail!("timed out waiting for foreground idle"),
                            }
                        }
                        st.lease.assign(job.token.as_deref())?;
                        client::emit(&job.events, Event::Initialized(negotiated.clone())).await?;
                        if let Some(current_session) = &session {
                            ensure!(
                                job.request
                                    .session
                                    .as_ref()
                                    .is_none_or(|req| req == &current_session.id),
                                "live ACP session does not match stored session ID"
                            );
                            client::emit(&job.events, Event::Recovery("live".into())).await?;
                        } else {
                            let opened = tokio::time::timeout(
                                launch.startup_timeout,
                                client::open_session_v2(
                                    &connection,
                                    &launch,
                                    &negotiated,
                                    &job.request,
                                    &shared,
                                    &job.events,
                                ),
                            )
                            .await??;
                            client::emit(&job.events, Event::Baseline(opened.baseline.clone()))
                                .await?;
                            client::emit(&job.events, Event::Recovery(opened.recovery.clone()))
                                .await?;
                            *idle_config.live.lock().unwrap() = Some(LiveOptions::from(&opened));
                            session = Some(opened);
                        }
                        let session = session.as_mut().unwrap();
                        client::emit(&job.events, Event::Session(session.id.clone())).await?;
                        let response = client::run_turn_v2(
                            &connection,
                            &launch,
                            session,
                            job.request,
                            &job.events,
                            job.cancel,
                            &shared,
                            &mut st.steer_rx,
                            job.generation,
                            &shutdown,
                        )
                        .await?;
                        Ok::<_, anyhow::Error>(response)
                    }
                    .await;
                    *shared.turn.lock().unwrap() = None;
                    shared.turn_active.store(false, Ordering::Release);
                    st.lease.revoke();
                    *last_used.lock().unwrap() = std::time::Instant::now();
                    active.store(false, Ordering::Release);
                    let success = result.is_ok();
                    if !success {
                        forced.store(true, Ordering::Release);
                    }
                    if !success {
                        st.jobs.close();
                    }
                    drop(job.events);
                    let _ = job.response.send(result);
                    if !success {
                        break;
                    }
                    let mut bg_deadline: Option<tokio::time::Instant> = None;
                    next = loop {
                        let blocks = shared.background.lock().unwrap().blocks_idle_eviction()
                            || *shared.foreground.lock().unwrap() != ForegroundState::Idle;
                        bg_busy.store(blocks, Ordering::Release);
                        if blocks {
                            let deadline = *bg_deadline
                                .get_or_insert_with(|| tokio::time::Instant::now() + bg_timeout);
                            tokio::select! {
                                _ = shutdown.cancelled() => {
                                    if let Some(s) = &session {
                                        let _ = connection.send_notification(v2s::CancelSessionNotification::new(v2s::SessionId::new(s.id.to_string())));
                                    }
                                    forced.store(true, Ordering::Release);
                                    break None;
                                }
                                job = st.jobs.recv() => break job,
                                Some(steer) = st.steer_rx.recv() => {
                                    let _ = steer.reply.send(Err(anyhow::anyhow!("foreground turn ended before Steer could be sent")));
                                }
                                _ = shared.background_changed.notified() => continue,
                                _ = tokio::time::sleep_until(deadline) => {
                                    if let Some(obs) = &observer {
                                        let _ = obs.send(BackgroundSessionEvent::BackgroundTimedOut {
                                            session_key: session_key.clone(),
                                            reason: format!("background work exceeded timeout ({}ms)", bg_timeout.as_millis()),
                                        });
                                    }
                                    if let Some(s) = &session {
                                        let _ = connection.send_notification(v2s::CancelSessionNotification::new(v2s::SessionId::new(s.id.to_string())));
                                    }
                                    forced.store(true, Ordering::Release);
                                    break None;
                                }
                            }
                        } else {
                            bg_deadline = None;
                            if ttl.is_zero() {
                                break None;
                            }
                            tokio::select! {
                                _ = shutdown.cancelled() => break None,
                                Some(steer) = st.steer_rx.recv() => {
                                    let _ = steer.reply.send(Err(anyhow::anyhow!("foreground turn ended before Steer could be sent")));
                                }
                                _ = shared.background_changed.notified() => continue,
                                job = tokio::time::timeout(ttl, st.jobs.recv()) => {
                                    break job.ok().flatten().or_else(|| st.jobs.try_recv().ok());
                                }
                            }
                        }
                    };
                }
                st.jobs.close();
                if let Some(session) = session
                    && !forced.load(Ordering::Acquire)
                    && negotiated.supports_close
                {
                    let _ = tokio::time::timeout(
                        launch.cancel_grace,
                        connection
                            .send_request(v2s::CloseSessionRequest::new(v2s::SessionId::new(
                                session.id.to_string(),
                            )))
                            .block_task(),
                    )
                    .await;
                }
                Ok(())
            })
            .await
    }
}

struct V1WorkerClient {
    session_key: String,
    launch: Launch,
    state: Arc<Mutex<Option<WorkerState>>>,
    shutdown: CancellationToken,
    active: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    observer: Option<mpsc::UnboundedSender<BackgroundSessionEvent>>,
    proto: Arc<AtomicU16>,
    last_used: Arc<std::sync::Mutex<std::time::Instant>>,
    forced: Arc<AtomicBool>,
    ttl: Duration,
}

impl agent_client_protocol::ConnectTo<Agent> for V1WorkerClient {
    async fn connect_to(
        self,
        agent: impl agent_client_protocol::ConnectTo<Client>,
    ) -> agent_client_protocol::Result<()> {
        let Self {
            session_key,
            launch,
            state,
            shutdown,
            active,
            generation,
            observer,
            proto,
            last_used,
            forced,
            ttl,
        } = self;

        let idle_config = IdleConfigObserver {
            session_key,
            generation,
            active: active.clone(),
            events: observer,
            live: Default::default(),
        };
        let notif_idle_config = idle_config.clone();
        let current = CurrentTurn::default();
        let updates = current.clone();
        let permissions = current.clone();
        let quota_turn = current.clone();

        Client
            .v1()
            .on_receive_notification(
                async move |notification: SessionNotification, _| {
                    let turn = updates.lock().unwrap().clone();
                    if let Some(turn) =
                        turn.filter(|turn| turn.session == notification.session_id)
                    {
                        match &notification.update {
                            SessionUpdate::ConfigOptionUpdate(update) => {
                                if !client::mode_valid(&turn, &update.config_options) {
                                    turn.cancel.cancel();
                                    client::emit(&turn.events, Event::ModeDrift).await?;
                                }
                                *turn.options.lock().unwrap() = update.config_options.clone();
                            }
                            SessionUpdate::CurrentModeUpdate(update) => {
                                if turn.required_mode.as_ref().is_some_and(|required| {
                                    update.current_mode_id.to_string() != *required
                                }) {
                                    turn.cancel.cancel();
                                    client::emit(&turn.events, Event::ModeDrift).await?;
                                }
                            }
                            _ => {}
                        }
                        client::emit(&turn.events, Event::Update(notification)).await?;
                    } else if let SessionUpdate::ConfigOptionUpdate(update) = &notification.update {
                        notif_idle_config.record(&notification.session_id, update.config_options.clone());
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_notification(
                async move |quota: QuotaStatusUpdateNotification, _| {
                    let turn = quota_turn.lock().unwrap().clone();
                    if let Some(turn) = turn
                        && let Ok(value) = serde_json::to_value(&quota)
                    {
                        let _ = client::emit(&turn.events, Event::QuotaSnapshot(value)).await;
                    }
                    Ok(())
                },
                agent_client_protocol::on_receive_notification!(),
            )
            .on_receive_request(
                async move |request: RequestPermissionRequest, responder, connection| {
                    let turn = permissions
                        .lock()
                        .unwrap()
                        .clone()
                        .filter(|turn| turn.session == request.session_id);
                    let Some(turn) = turn else {
                        return responder.respond(RequestPermissionResponse::new(
                            RequestPermissionOutcome::Cancelled,
                        ));
                    };
                    connection.spawn(async move {
                        let (reply, response) = oneshot::channel();
                        let outcome = tokio::select! {
                            _ = turn.cancel.cancelled() => RequestPermissionOutcome::Cancelled,
                            result = client::emit(&turn.events, Event::Permission { request, reply }) => {
                                result?;
                                tokio::select! {
                                    _ = turn.cancel.cancelled() => RequestPermissionOutcome::Cancelled,
                                    response = response => response.unwrap_or(RequestPermissionOutcome::Cancelled),
                                }
                            }
                        };
                        responder.respond(RequestPermissionResponse::new(outcome))
                    })?;
                    Ok(())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .connect_with(agent, move |connection: V1Connection<Agent>| async move {
                let init = tokio::time::timeout(
                    launch.startup_timeout,
                    connection
                        .send_request(launch.v1_initialize_request())
                        .block_task(),
                )
                .await;
                let initialized = match init {
                    Ok(Ok(initialized)) => initialized,
                    Ok(Err(error)) => {
                        if let Some(mut st) = state.lock().await.take()
                            && let Some(first) = st.first.take()
                        {
                            active.store(false, Ordering::Release);
                            let _ = first.response.send(Err(error.into()));
                        }
                        return Ok(());
                    }
                    Err(error) => {
                        if let Some(mut st) = state.lock().await.take()
                            && let Some(first) = st.first.take()
                        {
                            active.store(false, Ordering::Release);
                            let _ = first.response.send(Err(error.into()));
                        }
                        return Ok(());
                    }
                };
                let Some(mut st) = state.lock().await.take() else {
                    return Ok(());
                };
                if initialized.protocol_version != ProtocolVersion::V1 {
                    if let Some(first) = st.first.take() {
                        active.store(false, Ordering::Release);
                        let _ = first.response.send(Err(anyhow::anyhow!(
                            "unsupported ACP protocol version: {:?}",
                            initialized.protocol_version
                        )));
                    }
                    return Ok(());
                }
                proto.store(1, Ordering::Release);
                let negotiated = match NegotiatedInit::from_v1(&initialized) {
                    Ok(v) => v,
                    Err(e) => {
                        if let Some(first) = st.first.take() {
                            active.store(false, Ordering::Release);
                            let _ = first.response.send(Err(e));
                        }
                        return Ok(());
                    }
                };
                let mut session: Option<LiveSession> = None;
                let mut next = st.first.take();
                while let Some(job) = next {
                    let result = async {
                        st.lease.assign(job.token.as_deref())?;
                        client::emit(&job.events, Event::Initialized(negotiated.clone())).await?;
                        if let Some(current_session) = &session {
                            ensure!(
                                job.request
                                    .session
                                    .as_ref()
                                    .is_none_or(|requested| requested == &current_session.id),
                                "live ACP session does not match stored session ID"
                            );
                            client::emit(&job.events, Event::Recovery("live".into())).await?;
                        } else {
                            let opened = tokio::time::timeout(
                                launch.startup_timeout,
                                client::open_session(
                                    &connection,
                                    &launch,
                                    &initialized,
                                    &job.request,
                                ),
                            )
                            .await??;
                            client::emit(&job.events, Event::Baseline(opened.baseline.clone()))
                                .await?;
                            client::emit(&job.events, Event::Recovery(opened.recovery.clone()))
                                .await?;
                            *idle_config.live.lock().unwrap() = Some(LiveOptions::from(&opened));
                            session = Some(opened);
                        }
                        let session = session.as_mut().unwrap();
                        client::emit(&job.events, Event::Session(session.id.clone())).await?;
                        let response = client::run_turn(
                            &connection,
                            &launch,
                            session,
                            job.request,
                            &job.events,
                            job.cancel,
                            &current,
                            &shutdown,
                        )
                        .await?;
                        Ok::<_, anyhow::Error>(response)
                    }
                    .await;
                    *current.lock().unwrap() = None;
                    st.lease.revoke();
                    *last_used.lock().unwrap() = std::time::Instant::now();
                    active.store(false, Ordering::Release);
                    let success = result.is_ok();
                    if !success {
                        forced.store(true, Ordering::Release);
                    }
                    if !success || ttl.is_zero() {
                        st.jobs.close();
                    }
                    drop(job.events);
                    let _ = job.response.send(result);
                    if !success || ttl.is_zero() {
                        break;
                    }
                    next = tokio::select! {
                        _ = shutdown.cancelled() => None,
                        job = tokio::time::timeout(ttl, st.jobs.recv()) => {
                            job.ok().flatten().or_else(|| st.jobs.try_recv().ok())
                        }
                    };
                }
                st.jobs.close();
                if let Some(session) = session
                    && !forced.load(Ordering::Acquire)
                    && initialized
                        .agent_capabilities
                        .session_capabilities
                        .close
                        .is_some()
                {
                    let _ = tokio::time::timeout(
                        launch.cancel_grace,
                        connection
                            .send_request(CloseSessionRequest::new(session.id))
                            .block_task(),
                    )
                    .await;
                }
                Ok(())
            })
            .await
    }
}

#[allow(clippy::too_many_arguments)]
async fn worker(
    session_key: String,
    launch: Launch,
    lease: LeaseFile,
    mut jobs: mpsc::Receiver<Job>,
    steer_rx: mpsc::Receiver<SteerRequest>,
    shutdown: CancellationToken,
    active: Arc<AtomicBool>,
    generation: Arc<AtomicU64>,
    protocol_version: Arc<AtomicU16>,
    background_busy: Arc<AtomicBool>,
    last_used: Arc<std::sync::Mutex<std::time::Instant>>,
    slot: ManagedSlot,
    observer: Option<mpsc::UnboundedSender<BackgroundSessionEvent>>,
    execution: Option<crate::execution::ExecutionManager>,
    ttl: Duration,
) -> Result<()> {
    let Some(first) = jobs.recv().await else {
        return Ok(());
    };
    let lease_path = lease.0.clone();
    let shared_state = Arc::new(Mutex::new(Some(WorkerState {
        first: Some(first),
        jobs,
        steer_rx,
        lease,
    })));
    let forced = Arc::new(AtomicBool::new(false));

    let v2_launch = launch.clone();
    let v2_execution = execution.clone();
    let worker_key = session_key.clone();
    let v2_state = shared_state.clone();
    let v2_shutdown = shutdown.clone();
    let v2_active = active.clone();
    let v2_generation = generation.clone();
    let generation_on_close = generation.clone();
    let v2_observer = observer.clone();
    let v2_proto = protocol_version.clone();
    let v2_bg_busy = background_busy.clone();
    let v2_last_used = last_used.clone();
    let v2_forced = forced.clone();

    let v1_launch = launch.clone();
    let v1_state = shared_state.clone();
    let v1_shutdown = shutdown.clone();
    let v1_active = active.clone();
    let v1_observer = observer.clone();
    let v1_session_key = session_key.clone();
    let v1_proto = protocol_version.clone();
    let v1_last_used = last_used.clone();
    let v1_forced = forced.clone();

    let transport_slot = slot.clone();
    let transport_launch = launch.clone();
    let wait_slot = slot.clone();

    let result = {
        let connection = Client
            .protocol_connector()
            .with_v2(move || V2WorkerClient {
                session_key: session_key.clone(),
                launch: v2_launch.clone(),
                state: v2_state.clone(),
                shutdown: v2_shutdown.clone(),
                active: v2_active.clone(),
                generation: v2_generation.clone(),
                proto: v2_proto.clone(),
                bg_busy: v2_bg_busy.clone(),
                last_used: v2_last_used.clone(),
                forced: v2_forced.clone(),
                observer: v2_observer.clone(),
                execution: v2_execution.clone(),
                ttl,
            })
            .with_v1(move || V1WorkerClient {
                session_key: v1_session_key.clone(),
                launch: v1_launch.clone(),
                state: v1_state.clone(),
                shutdown: v1_shutdown.clone(),
                active: v1_active.clone(),
                generation: generation.clone(),
                observer: v1_observer.clone(),
                proto: v1_proto.clone(),
                last_used: v1_last_used.clone(),
                forced: v1_forced.clone(),
                ttl,
            })
            .connect_to(move || ManagedTransport {
                slot: transport_slot.clone(),
                launch: transport_launch.clone(),
            });
        tokio::pin!(connection);
        tokio::select! {
            biased;
            result = &mut connection => result.map_err(anyhow::Error::from),
            status = wait_slot.wait_exit() => {
                forced.store(true, Ordering::Release);
                Err(anyhow::anyhow!("ACP process exited before connection finished: {}", status?))
            }
        }
    };
    generation_on_close.fetch_add(1, Ordering::AcqRel);
    active.store(false, Ordering::Release);
    background_busy.store(false, Ordering::Release);
    if let Some(path) = lease_path {
        let _ = fs::remove_file(path);
    }
    if let Some(mut st) = shared_state.lock().await.take()
        && let Some(first) = st.first.take()
    {
        let msg = match &result {
            Err(error) => format!("{error:#}"),
            Ok(()) => "ACP connection closed before executing prompt".into(),
        };
        let _ = first.response.send(Err(anyhow::anyhow!(msg)));
    }
    let cleanup = if result.is_err() || forced.load(Ordering::Acquire) {
        slot.force_shutdown().await
    } else {
        slot.shutdown(Duration::from_secs(5)).await
    };
    if cleanup.is_ok() && let Some(execution) = execution {
        execution.forget_session(&worker_key);
    }
    cleanup
}
