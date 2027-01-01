use anyhow::{Result, bail};
use std::{
    fs::{self, OpenOptions, TryLockError},
    os::unix::fs::OpenOptionsExt,
    path::PathBuf,
};

struct EndpointGuard(PathBuf);
impl Drop for EndpointGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn run() -> Result<()> {
    let dir = crate::runtime_dir()?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("daemon.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => bail!("reind is already running"),
        Err(TryLockError::Error(error)) => return Err(error.into()),
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(serve(dir, lock))
}

async fn serve(dir: PathBuf, lock: std::fs::File) -> Result<()> {
    let store = crate::store::LocalStore::open(dir.join("reind.sqlite")).await?;
    let local = crate::local::LocalRuntime::new(dir.clone(), store).await?;
    let workflow = crate::workflow::Workflow::new(local.clone()).await?;
    let mut preferred = crate::web::listen_address()?;
    let http = match tokio::net::TcpListener::bind(preferred).await {
        Err(error) if preferred.port() != 0 && error.kind() == std::io::ErrorKind::AddrInUse => {
            eprintln!("reind: {preferred} is in use, requesting an available port");
            preferred.set_port(0);
            tokio::net::TcpListener::bind(preferred).await?
        }
        result => result?,
    };
    let address = http.local_addr()?;
    let console_url = format!("http://{address}");
    let http_stop = tokio_util::sync::CancellationToken::new();
    let stop_signal = http_stop.clone();
    let tasks = workflow.spawn_tasks(http_stop.clone());
    let specs = workflow.spawn_specs(http_stop.clone());
    let groups = workflow.spawn_group_chats(http_stop.clone());
    let router = crate::web::router(
        local.clone(),
        workflow,
        console_url.clone(),
        http_stop.clone(),
    );
    let web = tokio::spawn(async move {
        axum::serve(http, router)
            .with_graceful_shutdown(stop_signal.cancelled_owned())
            .await
    });
    let endpoint = dir.join(crate::ENDPOINT_FILE);
    let _endpoint_guard = EndpointGuard(endpoint.clone());
    crate::agents::write_json(
        &endpoint,
        &crate::Endpoint {
            pid: std::process::id(),
            address,
        },
    )?;
    let inbox = local.start_inbox_dispatcher(http_stop.clone());
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interrupt = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;
    eprintln!(
        "reind: daemon started pid={} console={console_url}",
        std::process::id()
    );
    tokio::select! {
        _ = http_stop.cancelled() => {},
        _ = terminate.recv() => {},
        _ = interrupt.recv() => {},
    }
    http_stop.cancel();
    inbox.await?;
    tasks.await?;
    specs.await?;
    groups.await?;
    local.shutdown().await;
    web.await??;
    drop(_endpoint_guard);
    drop(lock);
    eprintln!("reind: daemon stopped");
    Ok(())
}
