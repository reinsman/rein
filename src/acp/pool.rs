//! Owns live ACP sessions and their per-turn authorization leases.
use super::{
    client::{self, CurrentTurn, Event, Launch, LiveSession, RunRequest},
    process::Process,
};
use agent_client_protocol::{
    Agent, Client,
    schema::ProtocolVersion,
    v1::{ConnectionTo, schema::*},
};
use anyhow::{Context, Result, ensure};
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
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    sync::{Mutex, mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

pub const TOKEN_FILE_ENV: &str = "REIN_RUN_ACCESS_FILE";
const MAX_PROCESSES: usize = 4;

struct Job {
    request: RunRequest,
    events: mpsc::Sender<Event>,
    cancel: CancellationToken,
    token: Option<String>,
    response: oneshot::Sender<Result<PromptResponse>>,
}

struct Worker {
    signature: [u8; 32],
    jobs: mpsc::Sender<Job>,
    stop: CancellationToken,
    active: Arc<AtomicBool>,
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

#[derive(Clone, Default)]
pub struct SessionPool {
    workers: Arc<Mutex<HashMap<String, Worker>>>,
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
    ) -> Result<PromptResponse> {
        if cancel.is_cancelled() {
            return Ok(PromptResponse::new(StopReason::Cancelled));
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
        let signature: [u8; 32] = Sha256::digest(serde_json::to_vec(&(
            scope,
            &launch.command,
            &launch.args,
            &launch.mcp_servers,
            &launch.cwd,
            environment,
            &request.additional_directories,
            &request.required_mode,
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
            if workers.len() >= MAX_PROCESSES {
                let idle = workers
                    .iter()
                    .find_map(|(id, worker)| {
                        (!worker.active.load(Ordering::Acquire)).then(|| id.clone())
                    })
                    .context("ACP process capacity reached")?;
                workers.remove(&idle).unwrap().shutdown().await?;
            }
            let lease = LeaseFile::new(&mut launch, token.is_some())?;
            let (jobs, receiver) = mpsc::channel(1);
            let stop = CancellationToken::new();
            let active = Arc::new(AtomicBool::new(false));
            let task = tokio::spawn(worker(
                launch,
                lease,
                receiver,
                stop.clone(),
                active.clone(),
                idle_ttl,
            ));
            workers.insert(
                session_key.to_owned(),
                Worker {
                    signature,
                    jobs,
                    stop,
                    active,
                    task,
                },
            );
        }
        let entry = workers.get(session_key).unwrap();
        let active = entry.active.clone();
        let (response, receiver) = oneshot::channel();
        entry.active.store(true, Ordering::Release);
        let send = entry
            .jobs
            .send(Job {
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
            anyhow::bail!("ACP session process exited");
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
        let removed = self.workers.lock().await.remove(session);
        if let Some(worker) = removed {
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
        let tasks: Vec<_> = keys
            .into_iter()
            .filter_map(|key| workers.remove(&key))
            .collect();
        drop(workers);
        for worker in tasks {
            worker.shutdown().await?;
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

async fn worker(
    launch: Launch,
    lease: LeaseFile,
    mut jobs: mpsc::Receiver<Job>,
    shutdown: CancellationToken,
    active: Arc<AtomicBool>,
    ttl: Duration,
) -> Result<()> {
    let Some(first) = jobs.recv().await else {
        return Ok(());
    };
    let (mut process, transport) =
        match Process::spawn(&launch.command, &launch.args, &launch.cwd, &launch.env) {
            Ok(process) => process,
            Err(error) => {
                active.store(false, Ordering::Release);
                let _ = first.response.send(Err(error));
                return Ok(());
            }
        };
    let current = CurrentTurn::default();
    let updates = current.clone();
    let permissions = current.clone();
    let forced = Arc::new(AtomicBool::new(false));
    let force_on_error = forced.clone();
    let cleanup_current = current.clone();
    let cleanup_active = active.clone();
    let cleanup_lease = lease.0.clone();
    let result = {
        let connection = Client.v1()
        .on_receive_notification(
            async move |notification: SessionNotification, _| {
                let turn = updates.lock().unwrap().clone();
                if let Some(turn) = turn.filter(|turn| turn.session == notification.session_id) {
                    // During session setup no TurnCallbacks are installed, so load replay
                    // never enters the new run's business events.
                    match &notification.update {
                        SessionUpdate::ConfigOptionUpdate(update) => {
                            if !client::mode_valid(&turn,&update.config_options) { turn.cancel.cancel(); }
                            *turn.options.lock().unwrap() = update.config_options.clone();
                        }
                        SessionUpdate::CurrentModeUpdate(update) => {
                            if turn.required_mode.as_ref().is_some_and(|required| update.current_mode_id.to_string() != *required) { turn.cancel.cancel(); }
                        }
                        _ => {}
                    }
                    client::emit(&turn.events,Event::Update(notification)).await?;
                }
                Ok(())
            },agent_client_protocol::on_receive_notification!()
        )
        .on_receive_request(
            async move |request:RequestPermissionRequest,responder,connection| {
                let turn = permissions.lock().unwrap().clone().filter(|turn| turn.session == request.session_id);
                let Some(turn) = turn else { return responder.respond(RequestPermissionResponse::new(RequestPermissionOutcome::Cancelled)); };
                connection.spawn(async move {
                    let (reply, response) = oneshot::channel();
                    let outcome = tokio::select! {
                        _ = turn.cancel.cancelled() => RequestPermissionOutcome::Cancelled,
                        result = client::emit(&turn.events,Event::Permission { request,reply }) => {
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
            },agent_client_protocol::on_receive_request!()
        )
        .connect_with(transport,move |connection:ConnectionTo<Agent>| async move {
            let init = tokio::time::timeout(launch.startup_timeout,connection.send_request(InitializeRequest::new(ProtocolVersion::V1)).block_task()).await;
            let initialized = match init {
                Ok(Ok(initialized)) => initialized,
                Ok(Err(error)) => { active.store(false,Ordering::Release); let _ = first.response.send(Err(error.into())); return Ok(()); }
                Err(error) => { active.store(false,Ordering::Release); let _ = first.response.send(Err(error.into())); return Ok(()); }
            };
            let mut session: Option<LiveSession> = None;
            let mut next = Some(first);
            while let Some(job) = next {
                let result = async {
                    lease.assign(job.token.as_deref())?;
                    client::emit(&job.events,Event::Initialized(initialized.clone())).await?;
                    if let Some(current_session) = &session {
                        ensure!(job.request.session.as_ref().is_none_or(|requested| requested == &current_session.id), "live ACP session does not match stored session ID");
                        client::emit(&job.events,Event::Recovery("live".into())).await?;
                    } else {
                        let opened=tokio::time::timeout(launch.startup_timeout,client::open_session(&connection,&launch,&initialized,&job.request)).await??;
                        client::emit(&job.events,Event::Baseline(opened.baseline.clone())).await?;
                        client::emit(&job.events,Event::Recovery(opened.recovery.clone())).await?;
                        session=Some(opened);
                    }
                    let session = session.as_mut().unwrap();
                    client::emit(&job.events,Event::Session(session.id.clone())).await?;
                    let response = client::run_turn(&connection,&launch,session,job.request,&job.events,job.cancel,&current,&shutdown).await?;
                    Ok::<_,anyhow::Error>(response)
                }.await;
                *current.lock().unwrap() = None;
                lease.revoke();
                active.store(false,Ordering::Release);
                let success = result.is_ok();
                if !success { force_on_error.store(true,Ordering::Release); }
                if !success || ttl.is_zero() { jobs.close(); }
                drop(job.events);
                let _ = job.response.send(result);
                if !success || ttl.is_zero() { break; }
                next = tokio::select! {
                    _ = shutdown.cancelled() => None,
                    job = tokio::time::timeout(ttl,jobs.recv()) => job.ok().flatten().or_else(||jobs.try_recv().ok()),
                };
            }
            jobs.close();
            if let Some(session) = session
                && !force_on_error.load(Ordering::Acquire)
                && initialized.agent_capabilities.session_capabilities.close.is_some()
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
        });
        tokio::pin!(connection);
        tokio::select! {
            biased;
            result = &mut connection => result.map_err(anyhow::Error::from),
            status = process.wait() => {
                forced.store(true,Ordering::Release);
                Err(anyhow::anyhow!("ACP process exited before connection finished: {}",status?))
            }
        }
    };
    // These run even when the SDK transport fails before its callback returns.
    *cleanup_current.lock().unwrap() = None;
    cleanup_active.store(false, Ordering::Release);
    if let Some(path) = cleanup_lease {
        let _ = fs::remove_file(path);
    }
    if result.is_err() || forced.load(Ordering::Acquire) {
        process.force_shutdown().await
    } else {
        process.shutdown(Duration::from_secs(5)).await
    }
}
