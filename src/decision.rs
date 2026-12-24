use crate::agents::{read_json, write_json};
use anyhow::{Context, Result, ensure};
use reqwest::{Client, StatusCode, Url, header, redirect};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const SETTINGS: &str = "decision.json";
pub const DEFAULT_SYSTEMONE_URL: &str = "https://ark.cn-beijing.volces.com/api/v1/systemone";
pub const DEFAULT_SYSTEMONE_MODEL: &str = "doubao-seed-2-1-lite-260915";
pub const DEFAULT_BETA_HEADER_NAME: &str = "ark-beta-systemone-api";
pub const DEFAULT_BETA_HEADER_VALUE: &str = "true";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeaderEntry {
    pub name: String,
    pub value: String,
}

fn default_headers() -> Vec<HeaderEntry> {
    vec![HeaderEntry {
        name: DEFAULT_BETA_HEADER_NAME.into(),
        value: DEFAULT_BETA_HEADER_VALUE.into(),
    }]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    require_confirmation: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    headers: Option<Vec<HeaderEntry>>,
}

impl Default for StoredConfig {
    fn default() -> Self {
        Self {
            enabled: Some(false),
            require_confirmation: Some(false),
            url: Some(DEFAULT_SYSTEMONE_URL.into()),
            api_key: None,
            model: Some(DEFAULT_SYSTEMONE_MODEL.into()),
            headers: Some(default_headers()),
        }
    }
}

impl StoredConfig {
    fn enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }

    fn require_confirmation(&self) -> bool {
        self.require_confirmation.unwrap_or(false)
    }

    fn url(&self) -> &str {
        self.url
            .as_deref()
            .unwrap_or(DEFAULT_SYSTEMONE_URL)
            .trim()
            .trim_end_matches('/')
    }

    fn model(&self) -> &str {
        let model = self
            .model
            .as_deref()
            .unwrap_or(DEFAULT_SYSTEMONE_MODEL)
            .trim();
        if model.is_empty() {
            DEFAULT_SYSTEMONE_MODEL
        } else {
            model
        }
    }

    fn headers(&self) -> Vec<HeaderEntry> {
        self.headers.clone().unwrap_or_else(default_headers)
    }

    fn key_hint(&self) -> Option<String> {
        self.api_key
            .as_deref()
            .filter(|key| !key.is_empty())
            .map(|key| {
                let count = (key.chars().count() / 2).min(4);
                let suffix = key
                    .char_indices()
                    .rev()
                    .nth(count)
                    .map_or("", |(index, ch)| &key[index + ch.len_utf8()..]);
                format!("••••{suffix}")
            })
    }

    fn public_value(&self) -> Value {
        json!({
            "enabled": self.enabled(),
            "require_confirmation": self.require_confirmation(),
            "url": self.url(),
            "api_key_hint": self.key_hint(),
            "model": self.model(),
            "headers": self.headers(),
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ConnectionEdit {
    enabled: Option<bool>,
    require_confirmation: Option<bool>,
    url: String,
    api_key: Option<String>,
    model: Option<String>,
    headers: Option<Vec<HeaderEntry>>,
}

#[derive(Debug, Serialize)]
struct ConnectionCheck {
    request: String,
    http_status: Option<u16>,
    output: String,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ConnectionTest {
    healthy: bool,
    checks: Vec<ConnectionCheck>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

fn validate_endpoint_url(value: &str) -> Result<Url> {
    let value = value.trim();
    ensure!(!value.is_empty(), "请填写火山 SystemOne API URL");
    let url = Url::parse(value).context("火山 SystemOne API URL 无效")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none(),
        "火山 SystemOne API URL 必须是有效的 HTTP 或 HTTPS 地址"
    );
    Ok(url)
}

fn validate_headers(entries: Vec<HeaderEntry>) -> Result<Vec<HeaderEntry>> {
    let mut normalized = Vec::with_capacity(entries.len());
    for entry in entries {
        let name = entry.name.trim();
        let value = entry.value.trim();
        ensure!(!name.is_empty(), "自定义请求头名称不能为空");
        header::HeaderName::from_bytes(name.as_bytes())
            .with_context(|| format!("自定义请求头名称无效：{name}"))?;
        header::HeaderValue::from_str(value)
            .with_context(|| format!("自定义请求头 {name} 的值无效"))?;
        normalized.push(HeaderEntry {
            name: name.to_owned(),
            value: value.to_owned(),
        });
    }
    Ok(normalized)
}

fn load_config(directory: &Path) -> Result<StoredConfig> {
    let path = directory.join(SETTINGS);
    match read_json::<StoredConfig>(&path) {
        Ok(config) => Ok(config),
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|io| io.kind() == ErrorKind::NotFound) =>
        {
            Ok(StoredConfig::default())
        }
        Err(error) => Err(error),
    }
}

fn edited_connection(directory: &Path, edit: ConnectionEdit) -> Result<StoredConfig> {
    let url = edit.url.trim().trim_end_matches('/');
    validate_endpoint_url(url)?;
    let mut config = load_config(directory)?;
    if let Some(enabled) = edit.enabled {
        config.enabled = Some(enabled);
    }
    if let Some(require_confirmation) = edit.require_confirmation {
        config.require_confirmation = Some(require_confirmation);
    }
    if url != config.url() {
        config.api_key = None;
    }
    config.url = Some(url.to_owned());

    if let Some(model) = edit.model {
        let model = model.trim();
        ensure!(!model.is_empty(), "请填写模型名称");
        config.model = Some(model.to_owned());
    } else if config.model.is_none() {
        config.model = Some(DEFAULT_SYSTEMONE_MODEL.to_owned());
    }

    if let Some(key) = edit.api_key {
        let key = key.trim();
        if !key.is_empty() {
            header::HeaderValue::from_str(key).context("火山 SystemOne API Key 格式无效")?;
        }
        config.api_key = (!key.is_empty()).then(|| key.to_owned());
    }

    if let Some(headers) = edit.headers {
        config.headers = Some(validate_headers(headers)?);
    } else if config.headers.is_none() {
        config.headers = Some(default_headers());
    }

    Ok(config)
}

pub(crate) fn settings(directory: &Path) -> Result<Value> {
    let config = load_config(directory)?;
    Ok(config.public_value())
}

pub(crate) fn save_settings(directory: &Path, edit: ConnectionEdit) -> Result<Value> {
    let config = edited_connection(directory, edit)?;
    write_json(&directory.join(SETTINGS), &config)?;
    decision_health()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(directory);
    Ok(config.public_value())
}

fn check_http_status(status: StatusCode) -> Result<()> {
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        anyhow::bail!("火山 SystemOne API 拒绝访问，请检查 API Key 和权限");
    }
    if status == StatusCode::NOT_FOUND {
        anyhow::bail!("火山 SystemOne API 地址不存在，请检查 URL");
    }
    ensure!(
        status.is_success(),
        "火山 SystemOne API 请求失败（HTTP {status}）"
    );
    Ok(())
}

fn decision_client(config: &StoredConfig, timeout: Duration) -> Result<Client> {
    let api_key = config.api_key.as_ref().filter(|key| !key.is_empty());
    let custom_headers = validate_headers(config.headers())?;

    let mut headers = header::HeaderMap::new();
    let mut has_auth_header = false;
    for entry in custom_headers {
        let name = header::HeaderName::from_bytes(entry.name.as_bytes())?;
        if name == header::AUTHORIZATION {
            has_auth_header = true;
        }
        let mut value = header::HeaderValue::from_str(&entry.value)?;
        if name == header::AUTHORIZATION {
            value.set_sensitive(true);
        }
        headers.append(name, value);
    }
    if !has_auth_header && let Some(key) = api_key {
        let mut value = header::HeaderValue::from_str(&format!("Bearer {key}"))
            .context("火山 SystemOne API Key 格式无效")?;
        value.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, value);
    }

    let client = Client::builder()
        .redirect(redirect::Policy::none())
        .default_headers(headers)
        .timeout(timeout)
        .build()?;

    Ok(client)
}

pub(crate) fn enabled(directory: &Path) -> bool {
    load_config(directory).is_ok_and(|config| config.enabled())
}

pub(crate) fn require_confirmation(directory: &Path) -> bool {
    load_config(directory).is_ok_and(|config| config.require_confirmation())
}

pub(crate) fn choice(instructions: &str, criteria: Value) -> Value {
    json!({"type":"choice","instructions":instructions,"criteria":criteria})
}

#[derive(Default)]
struct DecisionHealth {
    failures: usize,
    retry_after: Option<Instant>,
}
fn decision_health() -> &'static Mutex<HashMap<PathBuf, DecisionHealth>> {
    static HEALTH: OnceLock<Mutex<HashMap<PathBuf, DecisionHealth>>> = OnceLock::new();
    HEALTH.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) async fn evaluate(directory: &Path, state: Value, questions: Value) -> Result<Value> {
    if !enabled(directory) {
        anyhow::bail!("decision disabled")
    }
    {
        let health = decision_health()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        ensure!(
            !health
                .get(directory)
                .and_then(|entry| entry.retry_after)
                .is_some_and(|until| until > Instant::now()),
            "decision temporarily unavailable"
        );
    }
    let result = evaluate_request(directory, state, questions).await;
    let mut health = decision_health()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if result.is_ok() {
        health.remove(directory);
    } else {
        let entry = health.entry(directory.to_path_buf()).or_default();
        entry.failures += 1;
        if entry.failures >= 3 {
            entry.retry_after = Some(Instant::now() + Duration::from_secs(15));
        }
    }
    result
}

async fn evaluate_request(directory: &Path, state: Value, questions: Value) -> Result<Value> {
    let config = load_config(directory)?;
    ensure!(config.enabled(), "decision disabled");
    let started = std::time::Instant::now();
    let client = decision_client(&config, Duration::from_secs(2))?;
    let mut response = client
        .post(validate_endpoint_url(config.url())?)
        .json(&json!({"model":config.model(),"state":state,"questions":questions}))
        .send()
        .await
        .map_err(|error| error.without_url())?;
    check_http_status(response.status())?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            body.len() + chunk.len() <= 64 * 1024,
            "decision response too large"
        );
        body.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&body)?;
    let mut answers = serde_json::Map::new();
    for (key, question) in questions.as_object().context("invalid questions")? {
        let answer = &value["answers"][key];
        let criteria = question["criteria"]
            .as_object()
            .context("invalid criteria")?;
        ensure!(answer["type"] == "choice", "invalid choice type");
        let selected = answer["choice"].as_str().context("missing choice")?;
        let distribution = answer["probabilities"]
            .as_object()
            .context("missing probabilities")?;
        ensure!(
            criteria.contains_key(selected) && distribution.len() == criteria.len(),
            "invalid candidate"
        );
        let mut sum = 0.0;
        let mut maximum = 0.0_f64;
        for candidate in criteria.keys() {
            let p = distribution
                .get(candidate)
                .and_then(Value::as_f64)
                .context("missing probability")?;
            ensure!((0.0..=1.0).contains(&p), "invalid probability");
            sum += p;
            if candidate != selected {
                maximum = maximum.max(p);
            }
        }
        let p = distribution[selected].as_f64().unwrap();
        let confidence = answer["confidence"]
            .as_f64()
            .context("missing confidence")?;
        ensure!(
            (0.0..=1.0).contains(&confidence) && (sum - 1.0).abs() < 0.03 && p >= maximum,
            "invalid probability distribution"
        );
        answers.insert(key.clone(), json!({"choice":selected,"confidence":confidence,"probabilities":distribution,"accepted": selected != "none" && p >= 0.85 && confidence >= 0.85 && p-maximum >= 0.20}));
    }
    let current = load_config(directory)?;
    ensure!(
        current.enabled() && serde_json::to_value(&config)? == serde_json::to_value(&current)?,
        "decision configuration changed"
    );
    Ok(
        json!({"model":config.model(),"elapsed_ms":started.elapsed().as_millis(),"answers":answers,"input_tokens":value["usage"]["input_tokens"].as_u64().or_else(||value["usage"]["prompt_tokens"].as_u64())}),
    )
}

pub(crate) fn accepted<'a>(decision: &'a Value, key: &str) -> Option<&'a str> {
    let answer = &decision["answers"][key];
    if answer["accepted"] == true {
        answer["choice"].as_str()
    } else {
        None
    }
}

pub(crate) async fn test_connection(
    directory: &Path,
    edit: Option<ConnectionEdit>,
) -> Result<ConnectionTest> {
    let config = match edit {
        Some(edit) => edited_connection(directory, edit)?,
        None => load_config(directory)?,
    };
    let url = validate_endpoint_url(config.url())?;
    let model = config.model().to_owned();
    let api_key = config.api_key.clone().filter(|key| !key.is_empty());
    let client = decision_client(&config, Duration::from_secs(15))?;

    let payload = json!({
        "model": model,
        "state": "connectivity test",
        "questions": {
            "ping": {
                "type": "noul",
                "instructions": "This is a connectivity test. Answer whether the input is readable."
            }
        }
    });

    let mut check = ConnectionCheck {
        request: format!("POST {url}"),
        http_status: None,
        output: String::new(),
        error: None,
    };

    let result = async {
        let mut response = client
            .post(url)
            .json(&payload)
            .send()
            .await
            .map_err(|error| error.without_url())
            .context("无法连接火山 SystemOne API")?;
        let status = response.status();
        check.http_status = Some(status.as_u16());
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .context("无法读取火山 SystemOne 响应")?
        {
            ensure!(
                body.len() + chunk.len() <= 16 * 1024,
                "火山 SystemOne 响应正文超过 16 KB"
            );
            body.extend_from_slice(&chunk);
        }
        let json = serde_json::from_slice::<Value>(&body);
        check.output = match &json {
            Ok(value) => serde_json::to_string_pretty(value)?,
            Err(_) => String::from_utf8_lossy(&body).into_owned(),
        };
        if let Some(key) = api_key.as_deref() {
            let escaped = serde_json::to_string(key)?;
            check.output = check
                .output
                .replace(&escaped[1..escaped.len() - 1], "[已隐藏]")
                .replace(key, "[已隐藏]");
        }
        check_http_status(status)?;
        let _value = json.context("火山 SystemOne API 未返回有效 JSON")?;
        Ok(())
    }
    .await;

    check.error = result.err().map(|error| format!("{error:#}"));
    let healthy = check.error.is_none();
    Ok(ConnectionTest {
        healthy,
        checks: vec![check],
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, body::Bytes, http::HeaderMap, routing::post};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[test]
    fn default_settings_include_volcengine_systemone_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let value = settings(dir.path()).unwrap();
        assert_eq!(value["enabled"], false);
        assert_eq!(value["url"], DEFAULT_SYSTEMONE_URL);
        assert_eq!(value["model"], DEFAULT_SYSTEMONE_MODEL);
        assert!(value["api_key_hint"].is_null());
        assert_eq!(
            value["headers"],
            json!([{ "name": "ark-beta-systemone-api", "value": "true" }])
        );
    }

    #[test]
    fn save_settings_masks_key_preserves_on_edit_and_clears_on_url_change() {
        let dir = tempfile::tempdir().unwrap();
        let saved = save_settings(
            dir.path(),
            ConnectionEdit {
                enabled: Some(true),
                require_confirmation: None,
                url: format!("{DEFAULT_SYSTEMONE_URL}/"),
                api_key: Some("secret-key-123456".into()),
                model: Some("doubao-seed-2-1-lite-260915".into()),
                headers: Some(vec![
                    HeaderEntry {
                        name: "ark-beta-systemone-api".into(),
                        value: "true".into(),
                    },
                    HeaderEntry {
                        name: "x-custom-tag".into(),
                        value: "rein".into(),
                    },
                ]),
            },
        )
        .unwrap();
        assert_eq!(saved["enabled"], true);
        assert_eq!(saved["url"], DEFAULT_SYSTEMONE_URL);
        assert_eq!(saved["api_key_hint"], "••••3456");
        assert_eq!(saved["headers"].as_array().unwrap().len(), 2);

        // Editing model without sending api_key keeps saved key and enabled flag.
        let updated = save_settings(
            dir.path(),
            ConnectionEdit {
                enabled: None,
                require_confirmation: None,
                url: DEFAULT_SYSTEMONE_URL.into(),
                api_key: None,
                model: Some("custom-model".into()),
                headers: None,
            },
        )
        .unwrap();
        assert_eq!(updated["enabled"], true);
        assert_eq!(updated["api_key_hint"], "••••3456");
        assert_eq!(updated["model"], "custom-model");

        // Changing URL clears saved key.
        let switched = save_settings(
            dir.path(),
            ConnectionEdit {
                enabled: None,
                require_confirmation: None,
                url: "https://example.com/api/v1/systemone".into(),
                api_key: None,
                model: None,
                headers: None,
            },
        )
        .unwrap();
        assert!(switched["api_key_hint"].is_null());
    }

    #[tokio::test]
    async fn test_connection_sends_headers_auth_and_redacts_secret() {
        let captured = Arc::new(Mutex::new((HeaderMap::new(), Value::Null)));
        let captured_clone = Arc::clone(&captured);
        let app = Router::new().route(
            "/api/v1/systemone",
            post(move |headers: HeaderMap, body: Bytes| {
                let captured = Arc::clone(&captured_clone);
                async move {
                    let parsed: Value = serde_json::from_slice(&body).unwrap();
                    *captured.lock().unwrap() = (headers.clone(), parsed);
                    if headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer good-secret-9999")
                    {
                        (
                            StatusCode::OK,
                            axum::Json(json!({ "ok": true, "echo": "good-secret-9999" })),
                        )
                    } else {
                        (
                            StatusCode::UNAUTHORIZED,
                            axum::Json(json!({ "error": "bad key bad-secret-1111" })),
                        )
                    }
                }
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let url = format!("http://{addr}/api/v1/systemone");

        // Unauthorized case
        let fail = test_connection(
            dir.path(),
            Some(ConnectionEdit {
                enabled: None,
                require_confirmation: None,
                url: url.clone(),
                api_key: Some("bad-secret-1111".into()),
                model: Some("doubao-seed-2-1-lite-260915".into()),
                headers: Some(vec![HeaderEntry {
                    name: "ark-beta-systemone-api".into(),
                    value: "true".into(),
                }]),
            }),
        )
        .await
        .unwrap();
        assert!(!fail.healthy);
        assert_eq!(fail.checks[0].http_status, Some(401));
        assert!(!fail.checks[0].output.contains("bad-secret-1111"));
        assert!(fail.checks[0].output.contains("[已隐藏]"));

        // Success case
        let ok = test_connection(
            dir.path(),
            Some(ConnectionEdit {
                enabled: None,
                require_confirmation: None,
                url: url.clone(),
                api_key: Some("good-secret-9999".into()),
                model: Some("doubao-seed-2-1-lite-260915".into()),
                headers: Some(vec![
                    HeaderEntry {
                        name: "ark-beta-systemone-api".into(),
                        value: "true".into(),
                    },
                    HeaderEntry {
                        name: "x-test-header".into(),
                        value: "abc".into(),
                    },
                ]),
            }),
        )
        .await
        .unwrap();
        assert!(ok.healthy);
        assert_eq!(ok.checks[0].http_status, Some(200));
        assert!(!ok.checks[0].output.contains("good-secret-9999"));
        assert!(ok.checks[0].output.contains("[已隐藏]"));

        let (headers, body) = captured.lock().unwrap().clone();
        assert_eq!(headers.get("ark-beta-systemone-api").unwrap(), "true");
        assert_eq!(headers.get("x-test-header").unwrap(), "abc");
        assert_eq!(body["model"], "doubao-seed-2-1-lite-260915");
        assert_eq!(body["questions"]["ping"]["type"], "noul");
    }
    #[tokio::test]
    async fn runtime_questions_validate_probabilities_timeout_and_configuration_changes() {
        use axum::{Json, http::StatusCode};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener,Router::new().route("/decision",post(move |Json(body):Json<Value>|{
            let counter=counter.clone();
            async move {
                counter.fetch_add(1,Ordering::SeqCst);
                let state=body["state"].as_str().unwrap_or("");
                if state=="timeout" {tokio::time::sleep(Duration::from_secs(3)).await;}
                if state=="hot_disable" {tokio::time::sleep(Duration::from_millis(150)).await;}
                let answer=match state {
                    "missing"=>json!({}),
                    "unknown"=>json!({"type":"choice","choice":"other","confidence":0.9,"probabilities":{"yes":0.9,"none":0.1}}),
                    "invalid"=>json!({"type":"choice","choice":"yes","confidence":0.9,"probabilities":{"yes":1.1,"none":-0.1}}),
                    "uncertain"=>json!({"type":"choice","choice":"yes","confidence":0.6,"probabilities":{"yes":0.6,"none":0.4}}),
                    _=>json!({"type":"choice","choice":"yes","confidence":0.97,"probabilities":{"yes":0.98,"none":0.02}})
                };
                (if state=="limited"{StatusCode::TOO_MANY_REQUESTS}else{StatusCode::OK},Json(json!({"answers":{"route":answer}})))
            }
        }))).await.unwrap();
        });
        let directory = tempfile::tempdir().unwrap();
        let edit = |enabled| ConnectionEdit {
            enabled: Some(enabled),
            require_confirmation: Some(false),
            url: format!("http://{address}/decision"),
            api_key: None,
            model: None,
            headers: None,
        };
        let questions = json!({"route":choice("Test",json!({"yes":"Yes","none":"Unclear"}))});
        save_settings(directory.path(), edit(false)).unwrap();
        assert!(
            evaluate(directory.path(), json!("valid"), questions.clone())
                .await
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        save_settings(directory.path(), edit(true)).unwrap();
        let valid = evaluate(directory.path(), json!("valid"), questions.clone())
            .await
            .unwrap();
        assert_eq!(accepted(&valid, "route"), Some("yes"));
        let uncertain = evaluate(directory.path(), json!("uncertain"), questions.clone())
            .await
            .unwrap();
        assert_eq!(accepted(&uncertain, "route"), None);
        for state in ["missing", "unknown", "invalid"] {
            assert!(
                evaluate(directory.path(), json!(state), questions.clone())
                    .await
                    .is_err()
            );
        }
        let before = calls.load(Ordering::SeqCst);
        assert!(
            evaluate(directory.path(), json!("valid"), questions.clone())
                .await
                .is_err()
        );
        assert_eq!(calls.load(Ordering::SeqCst), before);
        save_settings(directory.path(), edit(true)).unwrap();
        assert!(
            evaluate(directory.path(), json!("limited"), questions.clone())
                .await
                .is_err()
        );
        assert!(
            evaluate(directory.path(), json!("timeout"), questions.clone())
                .await
                .is_err()
        );
        save_settings(directory.path(), edit(true)).unwrap();
        let request = evaluate(directory.path(), json!("hot_disable"), questions.clone());
        let disable = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            save_settings(directory.path(), edit(false)).unwrap();
        };
        let (result, ()) = tokio::join!(request, disable);
        assert!(result.is_err());
    }
}
