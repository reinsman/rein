use agent_client_protocol::ByteStreams;
use anyhow::{Context, Result};
use std::{collections::BTreeMap, ffi::OsString, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::AsyncReadExt,
    process::{Child, ChildStdin, ChildStdout, Command},
    task::JoinHandle,
};
use tokio_util::compat::{Compat, TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

pub type Transport = ByteStreams<Compat<ChildStdin>, Compat<ChildStdout>>;

/// Owns the direct ACP process and its Unix process group. The SDK receives
/// stdio through its standard ByteStreams transport.
pub struct Process {
    child: Child,
    sentinel: Option<Child>,
    group: Option<rustix::process::Pid>,
    stderr: JoinHandle<()>,
    ledger: Option<std::path::PathBuf>,
}

impl Process {
    pub fn spawn(
        command: &Path,
        args: &[String],
        cwd: &Path,
        environment: &BTreeMap<OsString, OsString>,
    ) -> Result<(Self, Transport)> {
        let runtime = environment
            .get(std::ffi::OsStr::new("REIND_HOME"))
            .map(std::path::PathBuf::from);
        let marker = uuid::Uuid::new_v4().to_string();
        // A managed group has a tiny pipe-watching leader. If the daemon
        // dies by SIGKILL, EOF on the inherited pipe terminates its group
        // even when the ACP process has grandchildren holding stdio open.
        let sentinel = if runtime.is_some() {
            Some(
                Command::new("/bin/sh")
                    .args([
                        "-c",
                        "IFS= read -r ignored; kill -KILL -- \"-$$\"",
                        "rein-acp-supervisor",
                        &marker,
                    ])
                    .env_clear()
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0)
                    .kill_on_drop(true)
                    .spawn()
                    .context("start ACP ownership supervisor")?,
            )
        } else {
            None
        };
        let group_id = sentinel.as_ref().and_then(Child::id).map(|id| id as i32);
        let ledger = if let (Some(runtime), Some(group_id)) = (runtime.as_ref(), group_id) {
            Some(super::ledger::record(runtime, group_id, marker.clone())?)
        } else {
            None
        };
        let mut builder = Command::new(command);
        builder
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(environment)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(group_id.unwrap_or(0))
            .kill_on_drop(true);
        if runtime.is_some() {
            builder.env(super::ledger::MARKER_ENV, &marker);
        }
        let mut child = match builder.spawn() {
            Ok(child) => child,
            Err(error) => {
                if let Some(group) = group_id.and_then(rustix::process::Pid::from_raw) {
                    let _ =
                        rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
                }
                return Err(error)
                    .with_context(|| format!("start ACP executable {}", command.display()));
            }
        };
        let group = group_id
            .or_else(|| child.id().map(|id| id as i32))
            .and_then(rustix::process::Pid::from_raw);
        let input = child.stdin.take().context("ACP stdin unavailable")?;
        let output = child.stdout.take().context("ACP stdout unavailable")?;
        let mut error = child.stderr.take().context("ACP stderr unavailable")?;
        // Drain stderr without allowing an arbitrary agent to inject secret
        // values into the daemon's persistent logs.
        let stderr = tokio::spawn(async move {
            let mut buffer = [0; 8192];
            while let Ok(count) = error.read(&mut buffer).await {
                if count == 0 {
                    break;
                }
            }
        });
        Ok((
            Self {
                child,
                sentinel,
                group,
                stderr,
                ledger,
            },
            ByteStreams::new(input.compat_write(), output.compat()),
        ))
    }

    fn signal_group(&self, signal: rustix::process::Signal) {
        if let Some(group) = self.group {
            let _ = rustix::process::kill_process_group(group, signal);
        }
    }

    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait().await
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    /// Terminate an unresponsive process immediately after the ACP cancellation grace.
    pub async fn force_shutdown(&mut self) -> Result<()> {
        self.signal_group(rustix::process::Signal::KILL);
        let _ = self.child.start_kill();
        self.child.wait().await.context("reap killed ACP process")?;
        if let Some(mut sentinel) = self.sentinel.take() {
            sentinel
                .wait()
                .await
                .context("reap ACP ownership supervisor")?;
        }
        self.group = None;
        self.stderr.abort();
        if let Some(path) = self.ledger.take() {
            std::fs::remove_file(path).context("remove ACP process ledger")?;
        }
        Ok(())
    }

    /// Wait for stdio EOF to stop the child, then terminate the process group
    /// and always reap the direct child.
    pub async fn shutdown(&mut self, grace: Duration) -> Result<()> {
        match tokio::time::timeout(grace, self.child.wait()).await {
            Ok(result) => {
                result.context("wait for ACP process")?;
            }
            Err(_) => {
                self.signal_group(rustix::process::Signal::TERM);
                match tokio::time::timeout(grace, self.child.wait()).await {
                    Ok(result) => {
                        result.context("wait for ACP process")?;
                    }
                    Err(_) => {
                        self.signal_group(rustix::process::Signal::KILL);
                        self.child.wait().await.context("reap ACP process")?;
                    }
                }
            }
        }
        // A wrapper can exit while a descendant still holds its process group.
        self.signal_group(rustix::process::Signal::KILL);
        if let Some(mut sentinel) = self.sentinel.take() {
            sentinel
                .wait()
                .await
                .context("reap ACP ownership supervisor")?;
        }
        self.group = None;
        self.stderr.abort();
        if let Some(path) = self.ledger.take() {
            std::fs::remove_file(path).context("remove ACP process ledger")?;
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.signal_group(rustix::process::Signal::KILL);
        self.stderr.abort();
    }
}
