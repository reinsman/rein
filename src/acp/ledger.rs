//! Process-group ownership records for daemon crash recovery.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

pub const MARKER_ENV: &str = "REIN_ACP_PROCESS_MARKER";

#[derive(Serialize, Deserialize)]
struct Ownership {
    group: i32,
    marker: String,
}

pub fn record(runtime: &Path, group: i32, marker: String) -> Result<PathBuf> {
    let directory = runtime.join("acp-processes");
    fs::create_dir_all(&directory)?;
    ensure!(
        fs::symlink_metadata(&directory)?.is_dir(),
        "ACP process ledger is not a directory"
    );
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700))?;
    let path = directory.join(format!("{marker}.json"));
    let temporary = path.with_extension("tmp");
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        serde_json::to_writer(&mut file, &Ownership { group, marker })?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        Ok(())
    })();
    let _ = fs::remove_file(&temporary);
    result?;
    Ok(path)
}

fn members(group: i32) -> Result<Vec<i32>> {
    let output = std::process::Command::new("ps")
        .args(["-Ao", "pid=,pgid=,stat="])
        .output()?;
    ensure!(output.status.success(), "cannot inspect ACP process group");
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let pgid = fields.next()?.parse::<i32>().ok()?;
            let stat = fields.next()?;
            (pgid == group && !stat.starts_with('Z')).then_some(pid)
        })
        .collect())
}

fn has_marker(pid: i32, marker: &str) -> bool {
    if std::process::Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("rein-acp-supervisor")
                && String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|part| part == marker)
        })
    {
        return true;
    }
    let expected = format!("{MARKER_ENV}={marker}");
    #[cfg(target_os = "linux")]
    {
        fs::read(format!("/proc/{pid}/environ")).is_ok_and(|environment| {
            environment
                .split(|byte| *byte == 0)
                .any(|entry| entry == expected.as_bytes())
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        // Only inspect the group's members and discard every other
        // environment value; no process environment is persisted or logged.
        std::process::Command::new("ps")
            .args(["eww", "-p", &pid.to_string(), "-o", "command="])
            .output()
            .is_ok_and(|output| {
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .split_whitespace()
                        .any(|entry| entry == expected)
            })
    }
}

pub async fn recover(runtime: &Path) -> Result<()> {
    let runtime = runtime.to_owned();
    tokio::task::spawn_blocking(move || recover_blocking(&runtime))
        .await
        .context("join ACP process recovery")?
}

fn recover_blocking(runtime: &Path) -> Result<()> {
    let directory = runtime.join("acp-processes");
    if directory.is_dir() {
        for file in fs::read_dir(directory)? {
            let file = file?;
            if file
                .path()
                .extension()
                .is_none_or(|extension| extension != "json")
            {
                continue;
            }
            ensure!(file.file_type()?.is_file(), "invalid ACP process ledger");
            let ownership: Ownership = serde_json::from_slice(&fs::read(file.path())?)?;
            uuid::Uuid::parse_str(&ownership.marker)
                .context("invalid ACP process ownership marker")?;
            let processes = members(ownership.group)?;
            if !processes.is_empty() {
                // A numeric process group ID may have been reused. Require
                // positive proof of ownership before signalling the group.
                ensure!(
                    processes
                        .iter()
                        .any(|pid| has_marker(*pid, &ownership.marker)),
                    "cannot verify ownership of stale ACP process group {}",
                    ownership.group
                );
                let group = rustix::process::Pid::from_raw(ownership.group)
                    .context("invalid ACP process group")?;
                rustix::process::kill_process_group(group, rustix::process::Signal::KILL)?;
                for _ in 0..50 {
                    if members(ownership.group)?.is_empty() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                ensure!(
                    members(ownership.group)?.is_empty(),
                    "stale ACP process group {} did not stop",
                    ownership.group
                );
            }
            fs::remove_file(file.path())?;
        }
    }
    let leases = runtime.join("acp-leases");
    if leases.is_dir() {
        for entry in fs::read_dir(leases)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension == "token" || extension == "tmp")
            {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(())
}
