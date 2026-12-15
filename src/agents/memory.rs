use super::{AgentConfig, AgentFiles, read_json, write_json};
use crate::openviking::base_url;
use anyhow::{Context, Result, ensure};
use reqwest::{Client, RequestBuilder, Response, StatusCode, Url, header, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    task::JoinSet,
    time::{sleep, timeout},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryConfig {
    Disabled,
    Openviking {
        #[serde(default)]
        base_path: String,
        #[serde(default, rename = "inject_on_new_chat", skip_serializing)]
        _legacy_inject_on_new_chat: bool,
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
                    ..
                }) if saved == &base_path => *last_synced_at,
                _ => None,
            };
            Some(MemoryConfig::Openviking {
                base_path,
                _legacy_inject_on_new_chat: false,
                last_synced_at,
            })
        }
        Some(MemoryConfig::Disabled) => Some(MemoryConfig::Disabled),
        None => previous.cloned(),
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct MemoryEntry {
    pub(crate) path: String,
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
            ..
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
        Ok(Some(
            snapshot
                .entries
                .into_iter()
                .filter(|entry| entry.content.is_some() && markdown_file(&entry.path))
                .collect(),
        ))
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
            ..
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

    pub(crate) fn update_memory_snapshot(
        &self,
        config: &AgentConfig,
        change: &FileChange,
    ) -> Result<()> {
        let Some(MemoryConfig::Openviking {
            base_path,
            last_synced_at: Some(timestamp),
            ..
        }) = &config.memory
        else {
            return Ok(());
        };
        let Some(mut entries) = self.memory_snapshot(config)? else {
            return Ok(());
        };
        let Some(index) = entries
            .iter()
            .position(|entry| entry.path == change.path && entry.content.is_some())
        else {
            return Ok(());
        };
        if change.removed {
            entries.remove(index);
        } else if let Some(content) = &change.content {
            entries[index].content = Some(content.clone());
        } else {
            return Ok(());
        }
        write_json(
            &self.memory_snapshot_path(&config.name, *timestamp),
            &MemorySnapshot {
                base_path: base_path.clone(),
                entries,
            },
        )
    }
}

#[derive(Deserialize, Serialize, Default)]
struct ApiConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score_threshold: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    root_api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(alias = "agent_id", skip_serializing_if = "Option::is_none")]
    actor_peer_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectionEdit {
    url: String,
    api_key: Option<String>,
    score_threshold: Option<f64>,
}

const SETTINGS: &str = "memory.json";
const DEFAULT_SCORE_THRESHOLD: f64 = 0.60;

fn connection(directory: &Path) -> Result<ApiConfig> {
    let path = directory.join(SETTINGS);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("无法读取 OpenViking 连接配置 {}", path.display())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(ApiConfig::default()),
        Err(error) => Err(error).with_context(|| format!("无法读取 {}", path.display())),
    }
}

impl ApiConfig {
    fn url(&self) -> &str {
        self.url
            .as_deref()
            .unwrap_or_default()
            .trim_end_matches('/')
    }

    fn public_value(&self) -> Value {
        let key_hint = self
            .api_key
            .as_ref()
            .or(self.root_api_key.as_ref())
            .filter(|key| !key.is_empty())
            .map(|key| {
                let count = (key.chars().count() / 2).min(4);
                let suffix = key
                    .char_indices()
                    .rev()
                    .nth(count)
                    .map_or("", |(index, ch)| &key[index + ch.len_utf8()..]);
                format!("••••{suffix}")
            });
        json!({
            "url": self.url(),
            "api_key_hint": key_hint,
            "score_threshold": self.score_threshold.unwrap_or(DEFAULT_SCORE_THRESHOLD)
        })
    }
}

fn edited_connection(directory: &Path, edit: ConnectionEdit) -> Result<ApiConfig> {
    let url = edit.url.trim().trim_end_matches('/');
    base_url(url)?;
    let mut config = connection(directory)?;
    let score_threshold = edit.score_threshold.or(config.score_threshold);
    ensure!(
        score_threshold.is_none_or(|score| (0.0..=1.0).contains(&score)),
        "相关性阈值必须在 0 到 1 之间"
    );
    if url != config.url() {
        config = ApiConfig::default();
    }
    config.url = Some(url.into());
    config.score_threshold = score_threshold;
    if let Some(key) = edit.api_key {
        let key = key.trim();
        if !key.is_empty() {
            header::HeaderValue::from_str(key).context("OpenViking API Key 格式无效")?;
        }
        config.api_key = (!key.is_empty()).then(|| key.to_owned());
        config.root_api_key = None;
    }
    Ok(config)
}

pub(crate) fn connection_settings(directory: &Path) -> Result<Value> {
    let config = connection(directory)?;
    if !config.url().is_empty() {
        base_url(config.url())?;
    }
    Ok(config.public_value())
}

pub(crate) fn save_connection_settings(directory: &Path, edit: ConnectionEdit) -> Result<Value> {
    let config = edited_connection(directory, edit)?;
    write_json(&directory.join(SETTINGS), &config)?;
    Ok(config.public_value())
}

#[derive(Clone)]
struct Api {
    http: Client,
    url: Url,
    score_threshold: f64,
}

impl Api {
    fn open(config: ApiConfig) -> Result<Self> {
        ensure!(
            !config.url().is_empty(),
            "请先在系统设置 → 记忆中配置 OpenViking API URL"
        );
        let url = base_url(config.url())?;
        let score_threshold = config.score_threshold.unwrap_or(DEFAULT_SCORE_THRESHOLD);
        ensure!(
            (0.0..=1.0).contains(&score_threshold),
            "相关性阈值必须在 0 到 1 之间"
        );
        let mut headers = header::HeaderMap::new();
        for (name, value) in [
            ("x-api-key", config.api_key.or(config.root_api_key)),
            ("x-openviking-account", config.account),
            ("x-openviking-user", config.user),
            ("x-openviking-actor-peer", config.actor_peer_id),
        ] {
            if let Some(value) = value.filter(|value| !value.is_empty()) {
                let mut value = header::HeaderValue::from_str(&value)
                    .with_context(|| format!("OpenViking 连接配置中的 {name} 格式无效"))?;
                value.set_sensitive(true);
                headers.insert(name, value);
            }
        }
        let http = Client::builder()
            .redirect(redirect::Policy::none())
            .default_headers(headers)
            .timeout(Duration::from_secs(8))
            .build()?;
        Ok(Self {
            http,
            url,
            score_threshold,
        })
    }

    fn request_url(&self, path: &str, query: &[(&str, &str)]) -> Result<Url> {
        let mut url = self.url.join(path)?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query.iter().copied());
        }
        Ok(url)
    }

    async fn request(request: RequestBuilder) -> Result<Response> {
        request
            .send()
            .await
            .map_err(|error| error.without_url())
            .context("无法连接 OpenViking API")
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let response = Self::request(self.http.get(self.request_url(path, query)?)).await?;
        Self::decode(response).await
    }

    async fn decode(response: Response) -> Result<Value> {
        check_http_status(response.status())?;
        let value: Value = response
            .json()
            .await
            .map_err(|error| error.without_url())
            .context("OpenViking API 未返回有效 JSON")?;
        ensure!(value["status"] == "ok", "OpenViking API 返回错误");
        Ok(value)
    }

    async fn probe(
        &self,
        path: &str,
        query: &[(&str, &str)],
        verify: impl FnOnce(&Value) -> Result<()>,
        api_key: Option<&str>,
    ) -> Result<ConnectionCheck> {
        let url = self.request_url(path, query)?;
        let mut check = ConnectionCheck {
            request: format!("GET {url}"),
            http_status: None,
            output: String::new(),
            error: None,
        };
        let result = async {
            let mut response = Self::request(self.http.get(url)).await?;
            let status = response.status();
            check.http_status = Some(status.as_u16());
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.context("无法读取 OpenViking 响应")?
            {
                ensure!(
                    body.len() + chunk.len() <= 16 * 1024,
                    "OpenViking 响应正文超过 16 KB"
                );
                body.extend_from_slice(&chunk);
            }
            let json = serde_json::from_slice::<Value>(&body);
            check.output = match &json {
                Ok(value) => serde_json::to_string_pretty(value)?,
                Err(_) => String::from_utf8_lossy(&body).into_owned(),
            };
            if let Some(key) = api_key.filter(|key| !key.is_empty()) {
                let escaped = serde_json::to_string(key)?;
                check.output = check
                    .output
                    .replace(&escaped[1..escaped.len() - 1], "[已隐藏]")
                    .replace(key, "[已隐藏]");
            }
            check_http_status(status)?;
            let value = json.context("OpenViking API 未返回有效 JSON")?;
            ensure!(value["status"] == "ok", "OpenViking API 返回错误");
            verify(&value)
        }
        .await;
        check.error = result.err().map(|error| format!("{error:#}"));
        Ok(check)
    }
}

fn check_http_status(status: StatusCode) -> Result<()> {
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        anyhow::bail!("OpenViking API 拒绝访问，请检查 API Key 和目录权限");
    }
    if status == StatusCode::NOT_FOUND {
        anyhow::bail!("OpenViking API 路径或记忆记录不存在");
    }
    ensure!(
        status.is_success(),
        "OpenViking API 请求失败（HTTP {status}）"
    );
    Ok(())
}

#[derive(Serialize)]
struct ConnectionCheck {
    request: String,
    http_status: Option<u16>,
    output: String,
    error: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct ConnectionTest {
    healthy: bool,
    checks: Vec<ConnectionCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

pub(crate) async fn test_connection(
    directory: &Path,
    edit: Option<ConnectionEdit>,
) -> Result<ConnectionTest> {
    let config = match edit {
        Some(edit) => edited_connection(directory, edit)?,
        None => connection(directory)?,
    };
    let api_key = config
        .api_key
        .clone()
        .or_else(|| config.root_api_key.clone());
    let api = Api::open(config)?;
    let health = api
        .probe(
            "health",
            &[],
            |value| {
                ensure!(value["healthy"] == true, "OpenViking 服务未通过健康检查");
                Ok(())
            },
            api_key.as_deref(),
        )
        .await?;
    let reachable = health.error.is_none();
    let mut checks = vec![health];
    if reachable {
        // /health can succeed without authenticating the caller.
        checks.push(
            api.probe(
                "api/v1/fs/ls",
                &[("uri", "viking://"), ("limit", "1"), ("node_limit", "1")],
                |value| {
                    ensure!(
                        value["result"].is_array(),
                        "OpenViking API 未返回有效目录列表"
                    );
                    Ok(())
                },
                api_key.as_deref(),
            )
            .await?,
        );
    }
    let error = checks.iter().find_map(|check| check.error.clone());
    Ok(ConnectionTest {
        healthy: error.is_none(),
        checks,
        error,
    })
}

pub(crate) async fn health(directory: &Path) -> Result<()> {
    let result = test_connection(directory, None).await?;
    if let Some(error) = result.error {
        anyhow::bail!("{error}");
    }
    Ok(())
}

#[derive(Deserialize)]
struct Listing {
    uri: String,
    rel_path: Option<String>,
    #[serde(rename = "isDir")]
    is_dir: bool,
}

fn memory_directory(base_path: &str) -> String {
    if base_path.ends_with("/memories") {
        base_path.to_owned()
    } else {
        format!("{base_path}/memories")
    }
}

fn peer_in_directory(directory: &str) -> Option<&str> {
    let segments: Vec<_> = directory.strip_prefix("viking://")?.split('/').collect();
    match segments.as_slice() {
        ["user", _, "peers", peer, _, ..] | ["~", "peers", peer, _, ..] => Some(peer),
        _ => None,
    }
}

impl super::AgentConfig {
    pub(crate) fn openviking_peer_id(&self) -> String {
        if let Some(MemoryConfig::Openviking { base_path, .. }) = &self.memory
            && let Some(peer) = peer_in_directory(&memory_directory(base_path))
        {
            return peer.to_owned();
        }
        self.name.clone()
    }
}

pub(crate) fn group_connection_id(runtime: &Path) -> Result<Option<String>> {
    let config = connection(runtime)?;
    if config.url().is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&json!([
            config.url(),
            config.account,
            config.user,
            config.api_key.as_ref().or(config.root_api_key.as_ref())
        ]))?)
    )))
}

const RECORDING_IDLE_SECONDS: u64 = 30 * 60;

pub(crate) struct Recording {
    api: Api,
    pub(crate) id: String,
    directory: String,
    peer: Option<String>,
    group: bool,
}

impl Recording {
    pub(crate) fn new(runtime: &Path, base_path: &str, session_id: &str) -> Result<Self> {
        let directory = memory_directory(base_path);
        validate_base_path(&directory)?;
        let segments: Vec<_> = directory["viking://".len()..].split('/').collect();
        ensure!(
            matches!(
                segments.as_slice(),
                ["~", "memories"]
                    | ["user", _, "memories"]
                    | ["~", "peers", _, "memories"]
                    | ["user", _, "peers", _, "memories"]
            ),
            "OpenViking 会话写入需要用户或 Peer 的记忆根目录"
        );
        let mut config = connection(runtime)?;
        let peer = peer_in_directory(&directory).map(str::to_owned);
        config.actor_peer_id.clone_from(&peer);
        let scope = json!([
            session_id,
            directory,
            config.url(),
            config.account,
            config.user,
            config.api_key.as_ref().or(config.root_api_key.as_ref())
        ]);
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&scope)?));
        Ok(Self {
            api: Api::open(config)?,
            id: format!("rein-{}", &digest[..32]),
            directory,
            peer,
            group: false,
        })
    }

    pub(crate) fn group(
        runtime: &Path,
        connection_id: &str,
        context: &crate::local::ChatContext,
    ) -> Result<Option<Self>> {
        if group_connection_id(runtime)?.as_deref() != Some(connection_id) {
            return Ok(None);
        }
        let mut recording = Self::new(runtime, "viking://~/memories", context.scope_id())?;
        recording.id = recording.scoped_session_id(context, false);
        recording.id.insert_str("rein-".len(), "group-");
        recording.group = true;
        Ok(Some(recording))
    }

    pub(crate) fn scoped_session_id(
        &self,
        context: &crate::local::ChatContext,
        legacy: bool,
    ) -> String {
        fn name(title: &str, id: &str, legacy: bool) -> String {
            let translated;
            let title = if legacy {
                title
            } else {
                translated = deunicode::deunicode_with_tofu(title, "").to_ascii_lowercase();
                &translated
            };
            let mut segment = String::new();
            for ch in title.chars() {
                if ch.is_ascii_alphanumeric() || (legacy && ch.is_alphanumeric()) {
                    if segment.len() + ch.len_utf8() > 24 {
                        break;
                    }
                    segment.push(ch);
                } else if !segment.is_empty() && !segment.ends_with('-') && segment.len() < 24 {
                    segment.push('-');
                }
            }
            let segment = segment.trim_end_matches('-');
            if segment.is_empty() {
                return id
                    .chars()
                    .filter(char::is_ascii_alphanumeric)
                    .take(12)
                    .collect();
            }
            segment.to_owned()
        }

        let project = name(&context.project_name, &context.project_id, legacy);
        let requirement = name(&context.requirement_title, &context.requirement_id, legacy);
        let suffix = &self.id["rein-".len()..];
        if let Some(spec) = &context.spec_id {
            let spec = name(
                context.spec_title.as_deref().unwrap_or_default(),
                spec,
                legacy,
            );
            format!("rein-p-{project}--r-{requirement}--s-{spec}--{suffix}")
        } else {
            format!("rein-p-{project}--r-{requirement}--{suffix}")
        }
    }

    pub(crate) async fn legacy_session_exists(&self, id: &str) -> Result<bool> {
        let response = Api::request(self.api.http.get(self.api.request_url(
            &format!("api/v1/sessions/{id}"),
            &[("auto_create", "false")],
        )?))
        .await?;
        if matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
        ) {
            return Ok(false);
        }
        let result = Api::decode(response).await?;
        ensure!(
            result["result"]["session_id"] == id,
            "OpenViking 返回了不同的会话 ID"
        );
        Ok(true)
    }

    pub(crate) async fn create(&self) -> Result<()> {
        let path = "api/v1/sessions";
        let payload = json!({
            "session_id": self.id,
            "auto_commit_policy": {
                "idle_timeout_seconds": RECORDING_IDLE_SECONDS,
                "pending_token_threshold": 0,
                "message_count_threshold": 0
            },
            "memory_policy": {
                "self": {"enabled": self.peer.is_none()},
                "peer": {"enabled": self.group || self.peer.is_some()}
            }
        });
        let response = Api::request(
            self.api
                .http
                .post(self.api.request_url(path, &[])?)
                .json(&payload),
        )
        .await?;
        let data = if response.status() == StatusCode::CONFLICT {
            self.api.get(&format!("{path}/{}", self.id), &[]).await?
        } else {
            Api::decode(response).await?
        };
        let session = &data["result"];
        let policy = &session["auto_commit_policy"];
        ensure!(
            session["session_id"] == self.id
                && policy["idle_timeout_seconds"] == RECORDING_IDLE_SECONDS
                && policy["pending_token_threshold"] == 0
                && policy["message_count_threshold"] == 0,
            "OpenViking 未确认会话的闲置提交策略"
        );
        let owner = session["uri"]
            .as_str()
            .and_then(|uri| uri.strip_suffix(&format!("/sessions/{}", self.id)))
            .filter(|uri| uri.starts_with("viking://user/"))
            .context("OpenViking 未返回有效的会话 URI")?;
        let suffix = self.peer.as_ref().map_or_else(
            || "memories".to_owned(),
            |peer| format!("peers/{peer}/memories"),
        );
        ensure!(
            self.directory == format!("{owner}/{suffix}")
                || self.directory == format!("viking://~/{suffix}"),
            "OpenViking 会话与 Agent 的记忆目录不匹配"
        );
        Ok(())
    }

    pub(crate) async fn delete(&self) -> Result<()> {
        let path = format!("api/v1/sessions/{}", self.id);
        let response =
            Api::request(self.api.http.delete(self.api.request_url(&path, &[])?)).await?;
        if response.status() == StatusCode::NOT_FOUND {
            let error: Value = response.json().await.map_err(|error| error.without_url())?;
            ensure!(
                error["error"]["code"] == "NOT_FOUND",
                "OpenViking 未确认会话已删除"
            );
            return Ok(());
        }
        let result = Api::decode(response).await?;
        ensure!(
            result["result"]["session_id"] == self.id,
            "OpenViking 未确认会话已删除"
        );
        Ok(())
    }

    pub(crate) async fn append_turn(
        &self,
        turn_id: &str,
        prompt: &str,
        answer: Option<&str>,
        peer_id: &str,
    ) -> Result<()> {
        let mut messages = vec![json!({"role": "user", "content": prompt, "turn_id": turn_id})];
        if let Some(answer) = answer {
            messages.push(json!({
                "role": "assistant", "content": answer, "turn_id": turn_id, "peer_id": peer_id
            }));
        }
        self.append_messages(messages).await
    }

    pub(crate) async fn append_system(&self, message_id: &str, text: &str) -> Result<()> {
        self.append_messages(vec![json!({
            "role": "assistant", "content": text, "turn_id": message_id, "peer_id": "rein-system"
        })])
        .await
    }

    pub(crate) async fn append_messages(&self, messages: Vec<Value>) -> Result<()> {
        let path = format!("api/v1/sessions/{}/messages/batch", self.id);
        let response = Api::request(
            self.api
                .http
                .post(self.api.request_url(&path, &[])?)
                .json(&json!({"messages": messages})),
        )
        .await?;
        let result = Api::decode(response).await?;
        ensure!(
            result["result"]["added"] == messages.len(),
            "OpenViking 未确认本轮消息全部写入"
        );
        Ok(())
    }
}

async fn scoped_api(runtime: &Path, base_path: &str) -> Result<(Api, String, bool)> {
    let mut directory = memory_directory(base_path);
    validate_base_path(&directory)?;
    let mut config = connection(runtime)?;
    let peer = peer_in_directory(&directory);
    if let Some(peer) = peer {
        config.actor_peer_id = Some(peer.to_owned());
    }
    let peer_scoped = peer.is_some();
    let api = Api::open(config)?;
    if directory.starts_with("viking://~/") {
        let stat = api.get("api/v1/fs/stat", &[("uri", &directory)]).await?;
        directory = stat["result"]["uri"]
            .as_str()
            .filter(|uri| stat["result"]["isDir"] == true && uri.starts_with("viking://user/"))
            .context("OpenViking 未返回有效的记忆目录")?
            .to_owned();
        validate_base_path(&directory)?;
    }
    Ok((api, directory, peer_scoped))
}

fn relative_memory_path<'a>(directory: &str, uri: &'a str) -> Option<&'a str> {
    validate_base_path(uri).ok()?;
    if uri == directory {
        return Some("");
    }
    uri.strip_prefix(directory)?.strip_prefix('/')
}

#[derive(Deserialize)]
struct ContextEntry {
    uri: String,
    category: Option<String>,
    text: Option<String>,
    score: Option<f64>,
}

#[derive(Serialize)]
struct SearchHit {
    uri: String,
    path: String,
    category: Option<String>,
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<f64>,
    content: Option<String>,
    editable: bool,
}

#[derive(Serialize)]
pub(crate) struct SearchResult {
    hits: Vec<SearchHit>,
    partial: bool,
}

async fn context_entries(
    api: &Api,
    directory: &str,
    peer_scoped: bool,
    query: &str,
) -> Result<(Vec<ContextEntry>, bool)> {
    let request = api
        .http
        .post(api.request_url("api/v1/search/search", &[])?)
        .json(&json!({
            "query": query,
            "mode": "context",
            "context_type": "memory",
            "peer_scope": if peer_scoped { "actor" } else { "all" },
            "filter": { "op": "must", "field": "uri", "conds": [directory], "para": "-d=-1" },
            "limit": 10,
            "score_threshold": api.score_threshold,
            "max_tokens": 1600,
            "detail": "abstract",
            "rewrite": false
        }));
    let mut response = Api::decode(Api::request(request).await?).await?;
    let result = &mut response["result"];
    let entries: Vec<ContextEntry> = serde_json::from_value(result["entries"].take())
        .context("OpenViking 未返回有效的语义搜索结果")?;
    let partial = match &result["stats"]["retrieval_errors"] {
        Value::Array(errors) => !errors.is_empty(),
        Value::Object(errors) => !errors.is_empty(),
        Value::Null | Value::Bool(false) => false,
        _ => true,
    };
    Ok((entries, partial))
}

#[derive(Debug, Deserialize, Serialize)]
pub struct MemoryMatches {
    pub hits: Vec<MemoryMatch>,
    pub partial: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct MemoryMatch {
    pub path: String,
    pub text: String,
    pub score: f64,
}

pub(crate) async fn recall(
    runtime: &Path,
    base_path: &str,
    query: &str,
    limit: usize,
) -> Result<MemoryMatches> {
    let query = memory_query(query)?;
    let (api, directory, peer_scoped) = scoped_api(runtime, base_path).await?;
    let (entries, partial) = context_entries(&api, &directory, peer_scoped, query).await?;
    let mut seen = HashSet::new();
    let mut hits = Vec::new();
    for entry in entries {
        let Some(score) = entry.score.filter(|score| *score >= api.score_threshold) else {
            continue;
        };
        let Some(path) =
            relative_memory_path(&directory, &entry.uri).filter(|path| markdown_file(path))
        else {
            continue;
        };
        let Some(text) = entry
            .text
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty() && *text != entry.uri)
        else {
            continue;
        };
        if !seen.insert(path.to_owned()) {
            continue;
        }
        hits.push(MemoryMatch {
            path: path.to_owned(),
            text: text.chars().take(600).collect(),
            score,
        });
        if hits.len() == limit {
            break;
        }
    }
    Ok(MemoryMatches { hits, partial })
}

fn memory_query(query: &str) -> Result<&str> {
    let query = query.trim();
    ensure!(
        !query.is_empty() && query.chars().count() <= 500,
        "请输入 1–500 个字符的搜索词"
    );
    Ok(query)
}

pub(crate) async fn search(runtime: &Path, base_path: &str, query: &str) -> Result<SearchResult> {
    let query = memory_query(query)?;
    let (api, directory, peer_scoped) = scoped_api(runtime, base_path).await?;
    let (entries, mut partial) = context_entries(&api, &directory, peer_scoped, query).await?;
    let mut seen = HashSet::new();
    let mut reads = JoinSet::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let uri = entry.uri.trim_end_matches('/').to_owned();
        let Some(path) = relative_memory_path(&directory, &uri).filter(|path| markdown_file(path))
        else {
            continue;
        };
        if !seen.insert(uri.clone()) {
            continue;
        }
        let path = path.to_owned();
        let api = api.clone();
        reads.spawn(async move {
            let Some((false, editable)) = memory_stat(&api, &uri).await? else {
                return Ok::<_, anyhow::Error>(None);
            };
            let content = file_text(&api, &uri, false).await.ok();
            Ok(Some((
                index,
                SearchHit {
                    uri,
                    path,
                    category: entry.category,
                    text: entry.text,
                    score: entry.score,
                    content,
                    editable,
                },
            )))
        });
    }
    let mut ordered = Vec::new();
    while let Some(result) = reads.join_next().await {
        match result? {
            Ok(Some((index, hit))) => {
                partial |= hit.content.is_none();
                ordered.push((index, hit));
            }
            Ok(None) => {}
            Err(_) => partial = true,
        }
    }
    ordered.sort_unstable_by_key(|(index, _)| *index);
    let hits: Vec<_> = ordered.into_iter().map(|(_, hit)| hit).collect();
    ensure!(
        !partial || !hits.is_empty(),
        "OpenViking 语义检索失败，请重试"
    );
    Ok(SearchResult { hits, partial })
}

#[derive(Serialize)]
pub(crate) struct MemoryContent {
    content: String,
    summary: bool,
    pub(crate) editable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemoryTarget {
    uri: Option<String>,
    path: Option<String>,
}

impl MemoryTarget {
    pub(crate) fn relative(path: String) -> Self {
        Self {
            path: Some(path),
            uri: None,
        }
    }
    fn resolve(&self, directory: &str) -> Result<String> {
        let uri = match (&self.uri, &self.path) {
            (Some(uri), None) => uri.clone(),
            (None, Some(path)) => format!("{directory}/{path}"),
            _ => anyhow::bail!("请指定一条记忆路径"),
        };
        ensure!(
            relative_memory_path(directory, &uri).is_some(),
            "记忆 URI 不在此 Agent 的记忆目录内"
        );
        Ok(uri)
    }
}

async fn memory_stat(api: &Api, uri: &str) -> Result<Option<(bool, bool)>> {
    let url = api.request_url("api/v1/fs/stat", &[("uri", uri)])?;
    let response = Api::request(api.http.get(url)).await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let stat = Api::decode(response).await?;
    ensure!(
        stat["result"]["uri"].as_str() == Some(uri),
        "OpenViking 返回了不同的记忆 URI"
    );
    let is_dir = stat["result"]["isDir"]
        .as_bool()
        .context("OpenViking 未返回记忆记录的类型")?;
    let writable = stat["result"]["access"]
        .as_str()
        .is_none_or(|access| matches!(access, "write" | "manage"));
    Ok(Some((is_dir, writable)))
}

fn markdown_file(uri: &str) -> bool {
    let name = uri.rsplit('/').next().unwrap_or_default();
    !name.starts_with('.')
        && name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("md"))
}

async fn file_text(api: &Api, uri: &str, raw: bool) -> Result<String> {
    // A positive limit keeps the sanitized read without evaluating live context tools.
    let url = api.request_url(
        "api/v1/content/read",
        &[
            ("uri", uri),
            ("limit", &i32::MAX.to_string()),
            ("raw", if raw { "true" } else { "false" }),
        ],
    )?;
    let request = api.http.get(url).header(header::CACHE_CONTROL, "no-cache");
    let response = Api::decode(Api::request(request).await?).await?;
    content_result(response)
}

fn content_result(mut response: Value) -> Result<String> {
    serde_json::from_value(response["result"].take()).context("OpenViking 未返回记忆内容")
}

pub(crate) async fn read(
    runtime: &Path,
    base_path: &str,
    target: &MemoryTarget,
) -> Result<MemoryContent> {
    let (api, directory, _) = scoped_api(runtime, base_path).await?;
    let uri = target.resolve(&directory)?;
    let (is_dir, writable) = memory_stat(&api, &uri)
        .await?
        .context("此记忆记录已不存在")?;
    let response = if is_dir {
        let request = api
            .http
            .get(api.request_url("api/v1/content/overview", &[("uri", &uri)])?);
        let response = Api::request(request).await?;
        if response.status() == StatusCode::NOT_FOUND {
            api.get("api/v1/content/abstract", &[("uri", &uri)]).await?
        } else {
            Api::decode(response).await?
        }
    } else {
        return Ok(MemoryContent {
            content: file_text(&api, &uri, false).await?,
            summary: uri.ends_with("/.abstract.md") || uri.ends_with("/.overview.md"),
            editable: writable && markdown_file(&uri),
        });
    };
    Ok(MemoryContent {
        content: content_result(response)?,
        summary: true,
        editable: false,
    })
}

async fn markdown_target(
    runtime: &Path,
    base_path: &str,
    target: &MemoryTarget,
) -> Result<(Api, String, String, bool)> {
    let (api, directory, _) = scoped_api(runtime, base_path).await?;
    let uri = target.resolve(&directory)?;
    let path = relative_memory_path(&directory, &uri).context("记忆路径无效")?;
    ensure!(
        !path.is_empty() && markdown_file(path),
        "请选择普通 Markdown 记忆文件"
    );
    let stat = memory_stat(&api, &uri).await?;
    if let Some((is_dir, writable)) = stat {
        ensure!(!is_dir, "请选择普通 Markdown 记忆文件");
        ensure!(writable, "此记忆文件没有写入权限");
    }
    Ok((api, path.to_owned(), uri, stat.is_some()))
}

fn markdown_body(raw: &str) -> &str {
    let footer = raw.rsplit_once("\n<!-- MEMORY_FIELDS").or_else(|| {
        raw.strip_prefix("<!-- MEMORY_FIELDS")
            .map(|fields| ("", fields))
    });
    if let Some((body, fields)) = footer
        && let Some(json) = fields.trim_end().strip_suffix("-->")
        && serde_json::from_str::<serde_json::Map<String, Value>>(json.trim()).is_ok()
    {
        return body.trim_end_matches(['\r', '\n']);
    }
    raw
}

fn revision(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.as_bytes()))
}

fn same_markdown(raw: &str, submitted: &str) -> bool {
    markdown_body(raw)
        .trim_end()
        .lines()
        .eq(submitted.trim_end().lines())
}

async fn confirm_memory_write(api: &Api, uri: &str, old: &str, submitted: &str) -> Result<()> {
    // A read can briefly return the old body after OpenViking acknowledges the write.
    let mut readback = file_text(api, uri, true).await;
    for delay in [150, 350, 750, 1500] {
        if readback
            .as_ref()
            .is_ok_and(|raw| same_markdown(raw, submitted))
        {
            return Ok(());
        }
        sleep(Duration::from_millis(delay)).await;
        readback = file_text(api, uri, true).await;
    }
    let raw = readback.context("无法回读远程记忆")?;
    if same_markdown(&raw, submitted) {
        return Ok(());
    }
    if same_markdown(&raw, markdown_body(old)) {
        anyhow::bail!("OpenViking 仍返回提交前的正文，已保留草稿，可重试确认");
    }
    anyhow::bail!("OpenViking 回读的新版正文与草稿不同，请核对远程文件");
}

#[derive(Serialize)]
pub(crate) struct MarkdownFile {
    content: String,
    revision: String,
    uri: String,
}

pub(crate) async fn read_file(
    runtime: &Path,
    base_path: &str,
    target: &MemoryTarget,
) -> Result<MarkdownFile> {
    let (api, _, uri, exists) = markdown_target(runtime, base_path, target).await?;
    ensure!(exists, "此记忆文件已不存在");
    let raw = file_text(&api, &uri, true).await?;
    Ok(MarkdownFile {
        content: markdown_body(&raw).to_owned(),
        revision: revision(&raw),
        uri,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FileEdit {
    uri: String,
    content: String,
    revision: String,
}

#[derive(Serialize)]
pub(crate) struct FileChange {
    pub(crate) path: String,
    pub(crate) content: Option<String>,
    pub(crate) removed: bool,
    pub(crate) warning: Option<String>,
}

impl FileEdit {
    pub(crate) async fn from_relative(
        runtime: &Path,
        base: &str,
        path: String,
        content: String,
        revision: Option<&str>,
    ) -> Result<Self> {
        ensure!(!content.trim().is_empty(), "empty memory");
        let (_, directory, _) = scoped_api(runtime, base).await?;
        let uri = MemoryTarget::relative(path).resolve(&directory)?;
        Ok(Self {
            uri,
            content,
            revision: revision.unwrap_or_default().into(),
        })
    }
}

pub(crate) async fn write(
    runtime: &Path,
    base_path: &str,
    edit: &FileEdit,
    create: bool,
) -> Result<FileChange> {
    let target = MemoryTarget {
        uri: Some(edit.uri.clone()),
        path: None,
    };
    let (api, path, uri, exists) = markdown_target(runtime, base_path, &target).await?;
    ensure!(exists || create, "此记忆文件已不存在");
    let raw = if exists {
        file_text(&api, &uri, true).await?
    } else {
        String::new()
    };
    ensure!(
        !create || !exists || same_markdown(&raw, &edit.content),
        "记忆文件已存在，请读取后使用 update"
    );
    let index_pending = if same_markdown(&raw, &edit.content) {
        // The previous request may already have persisted this exact draft.
        true
    } else {
        ensure!(
            create || revision(&raw) == edit.revision,
            "记忆文件已被更新，请复制草稿后重新打开编辑"
        );
        let request = api
            .http
            .post(api.request_url("api/v1/content/write", &[])?)
            .timeout(Duration::from_secs(40))
            .json(&json!({
                "uri": &uri,
                "content": &edit.content,
                "mode": if create {"create"} else {"replace"},
                "wait": true,
            }));
        let result = async { Api::decode(Api::request(request).await?).await }.await;
        if let Err(error) = confirm_memory_write(&api, &uri, &raw, &edit.content).await {
            // An explicit acknowledgement describes the write. Readback only
            // determines whether the local preview can be updated yet.
            if result.as_ref().is_ok_and(|response| {
                response["result"]["uri"].as_str() == Some(uri.as_str())
                    && response["result"]["content_updated"] == true
            }) {
                return Ok(FileChange {
                    path,
                    content: None,
                    removed: false,
                    warning: Some("OpenViking 已保存，预览暂显示刚提交的内容。".into()),
                });
            }
            return Err(result
                .err()
                .unwrap_or(error)
                .context("OpenViking 提交未确认"));
        }
        match &result {
            Ok(response) => response["result"]["vector_status"]
                .as_str()
                .is_some_and(|status| status != "complete"),
            Err(_) => true,
        }
    };
    let mut warning = index_pending.then(|| "正文已保存，搜索索引刷新状态待确认。".to_owned());
    let content = match file_text(&api, &uri, false).await {
        Ok(content) => Some(content),
        Err(_) => {
            let note = warning.get_or_insert_with(|| "正文已保存。".into());
            note.push_str("预览暂显示刚提交的内容。");
            None
        }
    };
    Ok(FileChange {
        path,
        content,
        removed: false,
        warning,
    })
}

pub(crate) async fn saved_memory_preview(
    runtime: &Path,
    base_path: &str,
    edit: &FileEdit,
) -> Result<Option<String>> {
    let (api, directory, _) = scoped_api(runtime, base_path).await?;
    ensure!(
        relative_memory_path(&directory, &edit.uri).is_some(),
        "记忆 URI 不在此 Agent 的记忆目录内"
    );
    let raw = file_text(&api, &edit.uri, true).await?;
    if same_markdown(&raw, &edit.content) {
        return Ok(Some(file_text(&api, &edit.uri, false).await?));
    }
    Ok(None)
}

pub(crate) async fn remove(
    runtime: &Path,
    base_path: &str,
    target: &MemoryTarget,
) -> Result<FileChange> {
    let (api, path, uri, exists) = markdown_target(runtime, base_path, target).await?;
    let mut warning = None;
    if exists {
        let url = api.request_url(
            "api/v1/fs",
            &[("uri", &uri), ("recursive", "false"), ("wait", "true")],
        )?;
        let request = api.http.delete(url).timeout(Duration::from_secs(40));
        let result = async { Api::decode(Api::request(request).await?).await }.await;
        if let Err(error) = result {
            if !matches!(memory_stat(&api, &uri).await, Ok(None)) {
                return Err(error.context("OpenViking 删除未确认"));
            }
            warning = Some("远程文件已删除，搜索索引刷新状态待确认。".into());
        }
    }
    Ok(FileChange {
        path,
        content: None,
        removed: true,
        warning,
    })
}

pub(crate) async fn sync(runtime: &Path, base_path: &str) -> Result<Vec<MemoryEntry>> {
    let api = Api::open(connection(runtime)?)?;
    let directory = memory_directory(base_path);
    let prefix = format!("{directory}/");
    timeout(Duration::from_secs(110), async {
        const PAGE_SIZE: &str = "200";
        let mut offset = 0;
        let mut entries = Vec::new();
        loop {
            let mut response = api
                .get(
                    "api/v1/fs/ls",
                    &[
                        ("uri", &directory),
                        ("recursive", "true"),
                        ("output", "original"),
                        ("include_abstract", "false"),
                        ("limit", PAGE_SIZE),
                        ("node_limit", PAGE_SIZE),
                        ("offset", &offset.to_string()),
                    ],
                )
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
                    if entry.is_dir || !markdown_file(&path) {
                        continue;
                    }
                    let uri = format!("{prefix}{path}");
                    let api = api.clone();
                    reads.spawn(async move {
                        let response = api
                            .get("api/v1/content/read", &[("uri", &uri)])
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
