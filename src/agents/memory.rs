use super::{AgentConfig, AgentFiles, read_json, write_json};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    env, fs,
    io::ErrorKind,
    path::PathBuf,
    process::{Output, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{process::Command, task::JoinSet, time::timeout};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryConfig {
    Disabled,
    Openviking {
        #[serde(default)]
        base_path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_synced_at: Option<u64>,
    },
}

pub(super) fn validate_base_path(path: &str) -> Result<()> {
    ensure!(
        path.strip_prefix("viking://")
            .is_some_and(|relative| !relative.is_empty() && relative.split('/').all(valid_segment)),
        "OpenViking 基础路径必须是有效的 viking:// 目录"
    );
    Ok(())
}

fn valid_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && !segment
            .chars()
            .any(|c| c.is_control() || matches!(c, '\\' | '?' | '#' | '%'))
}

pub(super) fn synced_at(config: Option<&MemoryConfig>) -> Option<u64> {
    match config {
        Some(MemoryConfig::Openviking { last_synced_at, .. }) => *last_synced_at,
        _ => None,
    }
}

pub(crate) fn configure(
    name: &str,
    next: Option<MemoryConfig>,
    previous: Option<&MemoryConfig>,
) -> Option<MemoryConfig> {
    match next {
        Some(MemoryConfig::Openviking { base_path, .. }) => {
            let base_path = if base_path.trim().is_empty() {
                format!("viking://user/default/peers/{name}")
            } else {
                base_path.trim().trim_end_matches('/').to_owned()
            };
            let last_synced_at = match previous {
                Some(MemoryConfig::Openviking {
                    base_path: saved,
                    last_synced_at,
                }) if saved == &base_path => *last_synced_at,
                _ => None,
            };
            Some(MemoryConfig::Openviking {
                base_path,
                last_synced_at,
            })
        }
        Some(MemoryConfig::Disabled) => Some(MemoryConfig::Disabled),
        None => previous.cloned(),
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct MemoryEntry {
    path: String,
    content: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct MemorySnapshot {
    base_path: String,
    entries: Vec<MemoryEntry>,
}

impl AgentFiles {
    fn memory_snapshot_path(&self, name: &str, timestamp: u64) -> PathBuf {
        self.0
            .join(".memory")
            .join(format!("{name}-{timestamp}.json"))
    }

    pub(crate) fn memory_snapshot(&self, config: &AgentConfig) -> Result<Option<Vec<MemoryEntry>>> {
        let Some(MemoryConfig::Openviking {
            base_path,
            last_synced_at,
        }) = &config.memory
        else {
            return Ok(None);
        };
        let Some(timestamp) = last_synced_at else {
            return Ok(Some(Vec::new()));
        };
        let snapshot: MemorySnapshot =
            read_json(&self.memory_snapshot_path(&config.name, *timestamp))?;
        ensure!(
            &snapshot.base_path == base_path,
            "OpenViking 记忆路径已变更，请重新同步"
        );
        Ok(Some(snapshot.entries))
    }

    pub(super) fn remove_memory_snapshot(&self, name: &str, config: Option<&MemoryConfig>) {
        if let Some(timestamp) = synced_at(config) {
            let _ = fs::remove_file(self.memory_snapshot_path(name, timestamp));
        }
    }

    pub(crate) fn publish_memory_snapshot(
        &self,
        mut config: AgentConfig,
        entries: Vec<MemoryEntry>,
    ) -> Result<AgentConfig> {
        let previous = config.memory.clone();
        let Some(MemoryConfig::Openviking {
            base_path,
            last_synced_at,
        }) = &mut config.memory
        else {
            anyhow::bail!("此 Agent 未配置 OpenViking");
        };
        let mut timestamp = (SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64)
            .max(last_synced_at.unwrap_or_default().saturating_add(1));
        let mut path = self.memory_snapshot_path(&config.name, timestamp);
        fs::create_dir_all(self.0.join(".memory"))?;
        while path.exists() {
            timestamp = timestamp
                .checked_add(1)
                .context("invalid memory sync timestamp")?;
            path = self.memory_snapshot_path(&config.name, timestamp);
        }
        // The config points to the new snapshot only after its contents are durable.
        write_json(
            &path,
            &MemorySnapshot {
                base_path: base_path.clone(),
                entries,
            },
        )?;
        *last_synced_at = Some(timestamp);
        self.write(&config)?;
        self.remove_memory_snapshot(&config.name, previous.as_ref());
        Ok(config)
    }
}

async fn run_ov(args: &[&str]) -> Result<Output> {
    timeout(
        Duration::from_secs(8),
        Command::new("ov")
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .context("OpenViking CLI 响应超时")?
    .map_err(|error| match error.kind() {
        ErrorKind::NotFound => anyhow!("reind 的 PATH 中找不到 OpenViking CLI（ov）"),
        _ => anyhow!("无法运行 OpenViking CLI：{error}"),
    })
}

async fn ov_json(args: &[&str]) -> Result<Value> {
    let output = run_ov(args).await?;
    let stdout = std::str::from_utf8(&output.stdout).context("OpenViking 返回了无效字符")?;
    let json = stdout
        .trim_start()
        .strip_prefix("cmd: ")
        .and_then(|echo| echo.split_once('\n').map(|(_, body)| body))
        .unwrap_or(stdout);
    let value: Value = serde_json::from_str(json).context("OpenViking 未返回有效 JSON")?;
    if !output.status.success() || value["ok"] == false || value["status"] == "error" {
        match value["error"]["code"].as_str() {
            Some("NOT_FOUND") => anyhow::bail!("OpenViking 目录或记录不存在"),
            Some("PERMISSION_DENIED" | "UNAUTHENTICATED") => {
                anyhow::bail!("OpenViking 配置的账户无法访问该目录或记录")
            }
            _ => anyhow::bail!("OpenViking 命令失败，请检查服务及客户端配置"),
        }
    }
    Ok(value)
}

pub(crate) async fn health() -> Result<()> {
    ensure!(
        run_ov(&["--version"]).await?.status.success(),
        "OpenViking CLI 无法运行"
    );
    let config = env::var_os("OPENVIKING_CLI_CONFIG_FILE")
        .map(PathBuf::from)
        .or_else(|| {
            env::var_os("HOME").map(|home| PathBuf::from(home).join(".openviking/ovcli.conf"))
        });
    ensure!(
        config.is_some_and(|path| path.is_file()),
        "找不到 OpenViking 客户端配置（~/.openviking/ovcli.conf 或 OPENVIKING_CLI_CONFIG_FILE）"
    );
    let response = ov_json(&["health", "-o", "json"])
        .await
        .context("ov health 检查失败")?;
    ensure!(
        response.get("result").unwrap_or(&response)["healthy"] == true,
        "OpenViking 服务未通过健康检查"
    );
    Ok(())
}

#[derive(Deserialize)]
struct Listing {
    uri: String,
    rel_path: Option<String>,
    #[serde(rename = "isDir")]
    is_dir: bool,
}

pub(crate) async fn sync(base_path: &str) -> Result<Vec<MemoryEntry>> {
    health().await?;
    let directory = if base_path.ends_with("/memories") {
        base_path.to_owned()
    } else {
        format!("{base_path}/memories")
    };
    let prefix = format!("{directory}/");
    timeout(Duration::from_secs(110), async {
        const PAGE_SIZE: &str = "200";
        let mut offset = 0;
        let mut entries = Vec::new();
        loop {
            let mut response = ov_json(&[
                "ls",
                &directory,
                "--recursive",
                "--include-abstract=false",
                "--limit",
                PAGE_SIZE,
                "--node-limit",
                PAGE_SIZE,
                "--offset",
                &offset.to_string(),
                "-o",
                "json",
            ])
            .await
            .with_context(|| format!("读取记忆目录 {directory} 失败"))?;
            let listing: Vec<Listing> = serde_json::from_value(response["result"].take())
                .context("OpenViking 返回了无效目录列表")?;
            if listing.is_empty() {
                break;
            }
            offset += listing.len();
            for batch in listing.chunks(8) {
                let mut reads = JoinSet::new();
                for entry in batch {
                    let path = entry
                        .rel_path
                        .as_deref()
                        .or_else(|| entry.uri.strip_prefix(&prefix))
                        .map(|path| path.trim_end_matches('/'))
                        .filter(|path| path.split('/').all(valid_segment))
                        .context("OpenViking 返回了记忆目录以外的记录")?
                        .to_owned();
                    if entry.is_dir {
                        entries.push(MemoryEntry {
                            path,
                            content: None,
                        });
                    } else {
                        let uri = format!("{prefix}{path}");
                        reads.spawn(async move {
                            let response = ov_json(&["read", &uri, "-o", "json"])
                                .await
                                .with_context(|| format!("读取记忆 {uri} 失败"))?;
                            let content = response["result"]
                                .as_str()
                                .context("OpenViking 未返回记忆正文")?;
                            Ok::<_, anyhow::Error>(MemoryEntry {
                                path,
                                content: Some(content.into()),
                            })
                        });
                    }
                }
                while let Some(entry) = reads.join_next().await {
                    entries.push(entry??);
                }
            }
            if !response["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        entries.dedup_by(|a, b| a.path == b.path);
        Ok(entries)
    })
    .await
    .context("同步 OpenViking 记忆超时")?
}
