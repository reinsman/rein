use super::{AgentConfig, Permissions, read_json, write_json};
use crate::acp::config::ConfigOverrides;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, io::ErrorKind, path::Path};

const FILE_NAME: &str = "agent-type-defaults.json";

pub const BUILTIN_TYPES: &[&str] = &["codex", "claude", "pi", "antigravity"];

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoveredChoice {
    pub value: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionModeMapping {
    pub policy: Permissions,
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTypeDefault {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env_passthrough: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Permissions>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub bypass_sandbox: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bypass_sandbox_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeouts: Option<super::Timeouts>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered_models: Vec<DiscoveredChoice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discovered_thought_levels: Vec<DiscoveredChoice>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_modes: Vec<PermissionModeMapping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_synced_at: Option<String>,
}

pub fn builtin_default(provider: &str) -> Option<AgentTypeDefault> {
    match normalize_provider_key(provider).ok().as_deref() {
        Some("codex") => Some(AgentTypeDefault {
            command: Some("codex-acp".into()),
            timeouts: Some(super::Timeouts::default()),
            permission_modes: default_permission_modes("codex", Some("codex-acp")),
            ..Default::default()
        }),
        Some("claude") => Some(AgentTypeDefault {
            command: Some("claude-code-acp".into()),
            timeouts: Some(super::Timeouts::default()),
            permission_modes: default_permission_modes("claude", Some("claude-code-acp")),
            ..Default::default()
        }),
        Some("pi") => Some(AgentTypeDefault {
            command: Some("pi-acp".into()),
            timeouts: Some(super::Timeouts::default()),
            permission_modes: default_permission_modes("pi", Some("pi-acp")),
            ..Default::default()
        }),
        Some("antigravity") => Some(AgentTypeDefault {
            command: Some("agy".into()),
            args: vec!["acp".into()],
            timeouts: Some(super::Timeouts::default()),
            permission_modes: default_permission_modes("antigravity", Some("agy")),
            ..Default::default()
        }),
        _ => None,
    }
}

pub fn builtin_defaults() -> BTreeMap<String, AgentTypeDefault> {
    let mut map = BTreeMap::new();
    for &provider in BUILTIN_TYPES {
        if let Some(entry) = builtin_default(provider) {
            map.insert(provider.to_owned(), entry);
        }
    }
    map
}

impl AgentTypeDefault {
    pub fn is_empty(&self) -> bool {
        self.command.is_none()
            && self.args.is_empty()
            && self.env.is_empty()
            && self.env_passthrough.is_empty()
            && self.model.is_none()
            && self.reasoning_effort.is_none()
            && self.mode.is_none()
            && self.permissions.is_none()
            && !self.bypass_sandbox
            && self.bypass_sandbox_args.is_empty()
            && self.timeouts.is_none()
            && self.discovered_models.is_empty()
            && self.discovered_thought_levels.is_empty()
            && self.permission_modes.is_empty()
            && self.catalog_synced_at.is_none()
    }

    pub fn normalize(self) -> Result<Self> {
        let command = normalize_optional_text(self.command, "command")?;
        if let Some(cmd) = command.as_deref() {
            let path = Path::new(cmd);
            ensure!(
                !path.as_os_str().is_empty()
                    && (path.components().count() == 1 || path.is_absolute()),
                "command must be a command name or absolute executable path"
            );
        }
        let mut args = Vec::new();
        for arg in self.args {
            if arg.is_empty() {
                continue;
            }
            ensure!(
                arg.chars().count() <= 512 && !arg.chars().any(|c| c.is_control()),
                "invalid args entry"
            );
            args.push(arg);
        }
        ensure!(args.len() <= 64, "too many args entries");
        let mut env = BTreeMap::new();
        for (raw_key, value) in self.env {
            let key = raw_key.trim();
            if key.is_empty() {
                continue;
            }
            ensure!(
                key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "invalid environment variable name"
            );
            ensure!(
                !matches!(
                    key,
                    crate::AGENT_TOKEN
                        | crate::acp::pool::TOKEN_FILE_ENV
                        | crate::acp::ledger::MARKER_ENV
                        | "REIN_AGENT_NAME"
                        | "REIN_AGENT_RUN"
                        | "REIND_HOME"
                        | "REIN_HOME"
                ),
                "Rein-managed environment variable {key} cannot be configured"
            );
            ensure!(
                value.chars().count() <= 4096 && !value.chars().any(|c| c == '\0' || c == '\n' || c == '\r'),
                "invalid environment variable value for {key}"
            );
            env.insert(key.to_owned(), value);
        }
        ensure!(env.len() <= 64, "too many env entries");
        let mut env_passthrough = Vec::new();
        for key in self.env_passthrough {
            let trimmed = key.trim();
            if trimmed.is_empty() {
                continue;
            }
            ensure!(
                trimmed.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
                "invalid environment variable name"
            );
            ensure!(
                !matches!(
                    trimmed,
                    crate::AGENT_TOKEN
                        | crate::acp::pool::TOKEN_FILE_ENV
                        | crate::acp::ledger::MARKER_ENV
                        | "REIN_AGENT_NAME"
                        | "REIN_AGENT_RUN"
                        | "REIND_HOME"
                        | "REIN_HOME"
                ),
                "Rein-managed environment variable {trimmed} cannot be configured"
            );
            if !env_passthrough.iter().any(|existing| existing == trimmed) {
                env_passthrough.push(trimmed.to_owned());
            }
        }
        ensure!(
            env_passthrough.len() <= 64,
            "too many env_passthrough entries"
        );
        let mut bypass_sandbox_args = Vec::new();
        for arg in self.bypass_sandbox_args {
            let trimmed = arg.trim();
            if trimmed.is_empty() {
                continue;
            }
            ensure!(
                trimmed.chars().count() <= 256 && !trimmed.chars().any(|c| c.is_control()),
                "invalid bypass_sandbox_args entry"
            );
            bypass_sandbox_args.push(trimmed.to_owned());
        }
        ensure!(
            bypass_sandbox_args.len() <= 32,
            "too many bypass_sandbox_args entries"
        );
        if let Some(ref t) = self.timeouts {
            ensure!(
                t.startup_seconds > 0 && t.turn_seconds > 0 && t.cancel_grace_seconds > 0,
                "timeouts must be positive"
            );
        }
        let discovered_models = normalize_choices(self.discovered_models);
        let discovered_thought_levels = normalize_choices(self.discovered_thought_levels);
        Ok(Self {
            command,
            args,
            env,
            env_passthrough,
            model: normalize_optional_text(self.model, "model")?,
            reasoning_effort: normalize_optional_text(self.reasoning_effort, "reasoning_effort")?,
            mode: normalize_optional_text(self.mode, "mode")?,
            permissions: self.permissions,
            bypass_sandbox: self.bypass_sandbox,
            bypass_sandbox_args,
            timeouts: self.timeouts,
            discovered_models,
            discovered_thought_levels,
            permission_modes: self.permission_modes,
            catalog_synced_at: normalize_optional_text(self.catalog_synced_at, "catalog_synced_at")?,
        })
    }
}

fn normalize_choices(items: Vec<DiscoveredChoice>) -> Vec<DiscoveredChoice> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in items {
        let value = item.value.trim().to_owned();
        if value.is_empty() || value.chars().count() > 512 || !seen.insert(value.clone()) {
            continue;
        }
        let name = item.name.trim();
        let name = if name.is_empty() {
            value.clone()
        } else {
            name.to_owned()
        };
        out.push(DiscoveredChoice { value, name });
    }
    out
}

pub fn default_permission_modes(provider: &str, command: Option<&str>) -> Vec<PermissionModeMapping> {
    let key = normalize_provider_key(provider).ok();
    let is_direct_claude = command
        .and_then(|c| Path::new(c).file_name())
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "claude");
    match key.as_deref() {
        Some("codex") => vec![
            PermissionModeMapping {
                policy: Permissions::AskForApproval,
                supported: true,
                native_mode: Some("workspace-write".into()),
                note: Some("对应原生 workspace-write / default 模式，写入或执行前请求审批。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ApproveForMe,
                supported: true,
                native_mode: Some("agent".into()),
                note: Some("对应原生 agent 模式，由 Rein 自动批准常规权限请求。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::FullAccess,
                supported: true,
                native_mode: Some("agent-full-access".into()),
                note: Some("对应原生 agent-full-access / danger-full-access 无沙箱模式。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ReadOnly,
                supported: true,
                native_mode: Some("read-only".into()),
                note: Some("对应原生 read-only 模式，拒绝写入类工具请求。".into()),
            },
        ],
        Some("claude") => vec![
            PermissionModeMapping {
                policy: Permissions::AskForApproval,
                supported: true,
                native_mode: Some("default".into()),
                note: Some("对应原生 default 模式，执行敏感操作前请求审批。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ApproveForMe,
                supported: true,
                native_mode: Some("accept-edits".into()),
                note: Some("对应原生 accept-edits 模式，自动批准编辑类权限请求。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::FullAccess,
                supported: true,
                native_mode: Some("bypassPermissions".into()),
                note: Some(if is_direct_claude {
                    "对应原生 bypassPermissions 模式，并附加 --dangerously-skip-permissions。".into()
                } else {
                    "对应原生 bypassPermissions 模式，允许全部工具与命令执行。".into()
                }),
            },
            PermissionModeMapping {
                policy: Permissions::ReadOnly,
                supported: false,
                native_mode: None,
                note: Some("Claude Code ACP 未提供原生 read-only 模式（刷新同步后以实际能力为准）。".into()),
            },
        ],
        Some("pi") => vec![
            PermissionModeMapping {
                policy: Permissions::AskForApproval,
                supported: true,
                native_mode: None,
                note: Some("Pi 无内置审批模式，由 Rein 权限拦截层在写入前请求审批。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ApproveForMe,
                supported: true,
                native_mode: None,
                note: Some("由 Rein 自动批准来自 Pi 的权限请求。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::FullAccess,
                supported: true,
                native_mode: None,
                note: Some("Pi 原生无 OS 沙箱限制，由 Rein 放行全部工具请求。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ReadOnly,
                supported: false,
                native_mode: None,
                note: Some("Pi 未提供原生 read-only 模式，暂不支持只读模式。".into()),
            },
        ],
        Some("antigravity") => vec![
            PermissionModeMapping {
                policy: Permissions::AskForApproval,
                supported: true,
                native_mode: Some("default".into()),
                note: Some("对应原生 default 模式，受 OS 沙箱约束并在敏感操作前请求审批。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ApproveForMe,
                supported: true,
                native_mode: Some("agent".into()),
                note: Some("由 Rein 自动处理权限审批请求，仍保留默认沙箱约束。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::FullAccess,
                supported: true,
                native_mode: Some("auto".into()),
                note: Some("启动 agy acp 时自动附加 --sandbox=false --dangerously-skip-permissions 绕过沙箱。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ReadOnly,
                supported: false,
                native_mode: None,
                note: Some("Antigravity 未提供原生 read-only 模式，暂不支持只读模式。".into()),
            },
        ],
        _ => vec![
            PermissionModeMapping {
                policy: Permissions::AskForApproval,
                supported: true,
                native_mode: None,
                note: Some("由 Rein 权限拦截层在执行前请求审批。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ApproveForMe,
                supported: true,
                native_mode: None,
                note: Some("由 Rein 自动批准权限请求。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::FullAccess,
                supported: true,
                native_mode: None,
                note: Some("放行全部请求，可配合绕过沙箱参数使用。".into()),
            },
            PermissionModeMapping {
                policy: Permissions::ReadOnly,
                supported: true,
                native_mode: Some("read-only".into()),
                note: Some("需 Agent 提供原生 read-only 模式（刷新同步后确认）。".into()),
            },
        ],
    }
}

pub fn permission_modes_from_options(
    provider: &str,
    command: Option<&str>,
    options: &Value,
) -> Vec<PermissionModeMapping> {
    let has_options = options.as_array().is_some_and(|arr| !arr.is_empty());
    if !has_options {
        return default_permission_modes(provider, command);
    }
    let key = normalize_provider_key(provider).ok();
    let sample = AgentConfig {
        name: String::new(),
        provider: provider.to_owned(),
        enabled: false,
        command: command.map(std::path::PathBuf::from).unwrap_or_default(),
        args: vec![],
        directory: None,
        env: Default::default(),
        env_passthrough: vec![],
        secret_refs: Default::default(),
        model: None,
        reasoning_effort: None,
        mode: None,
        read_only_mode: None,
        mcp_servers: vec![],
        config_options: Default::default(),
        personalization: None,
        memory: None,
        permissions: None,
        timeouts: Default::default(),
    };
    let bypass_flags = builtin_bypass_args(&sample);

    [
        Permissions::AskForApproval,
        Permissions::ApproveForMe,
        Permissions::FullAccess,
        Permissions::ReadOnly,
    ]
    .into_iter()
    .map(|policy| {
        let matched = super::permissions::native_mode(options, policy);
        match policy {
            Permissions::AskForApproval => PermissionModeMapping {
                policy,
                supported: true,
                note: Some(match &matched {
                    Some(m) => format!("映射到原生模式 {m}，写入或执行前请求审批。"),
                    None => "该 Agent 未声明对应原生审批模式，由 Rein 权限拦截请求审批。".into(),
                }),
                native_mode: matched,
            },
            Permissions::ApproveForMe => PermissionModeMapping {
                policy,
                supported: true,
                note: Some(match &matched {
                    Some(m) => format!("映射到原生模式 {m}，由 Rein 自动处理审批请求。"),
                    None => "由 Rein 自动批准来自 Agent 的权限请求。".into(),
                }),
                native_mode: matched,
            },
            Permissions::FullAccess => {
                let note = match (&matched, bypass_flags.is_empty()) {
                    (Some(m), true) => format!("映射到原生模式 {m}（允许全部权限）。"),
                    (Some(m), false) => format!(
                        "映射到原生模式 {m}，并附加启动参数 {}。",
                        bypass_flags.join(" ")
                    ),
                    (None, false) => format!(
                        "通过启动参数 {} 绕过沙箱并允许全部权限。",
                        bypass_flags.join(" ")
                    ),
                    (None, true) if key.as_deref() == Some("pi") => {
                        "Pi 原生无 OS 沙箱限制，由 Rein 放行全部请求。".into()
                    }
                    (None, true) => "由 Rein 放行全部权限请求（可配合绕过沙箱开关）。".into(),
                };
                PermissionModeMapping {
                    policy,
                    supported: true,
                    native_mode: matched,
                    note: Some(note),
                }
            }
            Permissions::ReadOnly => {
                let supported = super::permissions::supports_mode(options, "read-only");
                PermissionModeMapping {
                    policy,
                    supported,
                    native_mode: supported.then(|| "read-only".into()),
                    note: Some(if supported {
                        "映射到原生模式 read-only，并拒绝写入类工具请求。".into()
                    } else {
                        "该 Agent 未提供原生 read-only 模式，不支持此统一权限模式。".into()
                    }),
                }
            }
        }
    })
    .collect()
}

pub fn extract_choices_from_options(
    options: &Value,
) -> (Vec<DiscoveredChoice>, Vec<DiscoveredChoice>) {
    fn collect(items: &[Value], out: &mut Vec<DiscoveredChoice>) {
        for item in items {
            if let Some(group) = item.get("options").and_then(Value::as_array) {
                collect(group, out);
                continue;
            }
            let Some(value) = item.get("value").and_then(Value::as_str) else {
                continue;
            };
            let name = item.get("name").and_then(Value::as_str).unwrap_or(value);
            out.push(DiscoveredChoice {
                value: value.to_owned(),
                name: name.to_owned(),
            });
        }
    }
    let mut models = Vec::new();
    let mut thought_levels = Vec::new();
    if let Some(list) = options.as_array() {
        for option in list {
            let category = option.get("category").and_then(Value::as_str);
            let Some(items) = option.get("options").and_then(Value::as_array) else {
                continue;
            };
            match category {
                Some("model") => collect(items, &mut models),
                Some("thought_level") => collect(items, &mut thought_levels),
                _ => {}
            }
        }
    }
    (normalize_choices(models), normalize_choices(thought_levels))
}

fn now_utc_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Persists probed models, thought levels, and unified-to-native permission
/// mappings into `agent-type-defaults.json` for the given provider without
/// overwriting user-configured launch/default fields.
pub fn update_catalog(
    directory: &Path,
    provider: &str,
    command: Option<&str>,
    options: &Value,
) -> Result<AgentTypeDefault> {
    let key = normalize_provider_key(provider)?;
    let mut map = load(directory)?;
    let (models, thought_levels) = extract_choices_from_options(options);
    let permission_modes = permission_modes_from_options(&key, command, options);
    let synced_at = now_utc_iso();
    let entry = map
        .entry(key.clone())
        .or_insert_with(|| builtin_default(&key).unwrap_or_default());
    entry.discovered_models = models;
    entry.discovered_thought_levels = thought_levels;
    entry.permission_modes = permission_modes;
    entry.catalog_synced_at = Some(synced_at);
    let updated = entry.clone();
    let stored = StoredDefaults { defaults: map };
    write_json(&directory.join(FILE_NAME), &stored)?;
    Ok(updated)
}

/// Builds ACP-shaped `config_options` entries (`model`, `thought_level`, and
/// supported `mode` choices) from the catalog stored in `agent-type-defaults.json`
/// so chat windows can switch models and thinking levels without spawning the
/// native Agent.
pub fn catalog_config_options(entry: &AgentTypeDefault) -> Vec<Value> {
    let mut out = Vec::new();
    if !entry.discovered_models.is_empty() {
        let current = entry
            .model
            .clone()
            .unwrap_or_else(|| entry.discovered_models[0].value.clone());
        out.push(json!({
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": current,
            "options": entry.discovered_models.iter().map(|c| json!({
                "value": c.value,
                "name": c.name,
            })).collect::<Vec<_>>(),
        }));
    }
    if !entry.discovered_thought_levels.is_empty() {
        let current = entry
            .reasoning_effort
            .clone()
            .unwrap_or_else(|| entry.discovered_thought_levels[0].value.clone());
        out.push(json!({
            "id": "thought_level",
            "name": "Reasoning Effort",
            "category": "thought_level",
            "type": "select",
            "currentValue": current,
            "options": entry.discovered_thought_levels.iter().map(|c| json!({
                "value": c.value,
                "name": c.name,
            })).collect::<Vec<_>>(),
        }));
    }
    let mut native_modes = Vec::new();
    let mut seen_modes = std::collections::HashSet::new();
    for mapping in &entry.permission_modes {
        if mapping.supported
            && let Some(mode) = &mapping.native_mode
            && seen_modes.insert(mode.clone())
        {
            native_modes.push(json!({ "value": mode, "name": mode }));
        }
    }
    if !native_modes.is_empty() {
        let current = entry
            .mode
            .clone()
            .or_else(|| native_modes[0]["value"].as_str().map(str::to_owned))
            .unwrap_or_default();
        out.push(json!({
            "id": "mode",
            "name": "Mode",
            "category": "mode",
            "type": "select",
            "currentValue": current,
            "options": native_modes,
        }));
    }
    out
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredDefaults {
    #[serde(default)]
    pub defaults: BTreeMap<String, AgentTypeDefault>,
}

fn normalize_optional_text(value: Option<String>, field: &str) -> Result<Option<String>> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    ensure!(
        trimmed.chars().count() <= 512 && !trimmed.chars().any(|c| c.is_control()),
        "invalid {field} value"
    );
    Ok(Some(trimmed.to_owned()))
}

pub fn normalize_provider_key(raw: &str) -> Result<String> {
    let key = raw.trim().to_ascii_lowercase();
    ensure!(
        !key.is_empty()
            && key.chars().count() <= 64
            && key
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'),
        "agent type must contain 1–64 ASCII letters, digits, '-' or '_'"
    );
    Ok(key)
}

pub fn load(directory: &Path) -> Result<BTreeMap<String, AgentTypeDefault>> {
    let path = directory.join(FILE_NAME);
    let (mut normalized, mut changed) = match std::fs::read(&path) {
        Ok(_) => {
            let stored: StoredDefaults = read_json(&path)?;
            let mut normalized = BTreeMap::new();
            for (provider, entry) in stored.defaults {
                let Ok(key) = normalize_provider_key(&provider) else {
                    continue;
                };
                let mut entry = entry.normalize().with_context(|| format!("provider {key}"))?;
                if entry.command.is_none()
                    && let Some(builtin) = builtin_default(&key)
                {
                    entry.command = builtin.command;
                    if entry.args.is_empty() {
                        entry.args = builtin.args;
                    }
                }
                if !entry.is_empty() {
                    normalized.insert(key, entry);
                }
            }
            (normalized, false)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (BTreeMap::new(), true),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    for (provider, default_entry) in builtin_defaults() {
        if let std::collections::btree_map::Entry::Vacant(slot) = normalized.entry(provider) {
            slot.insert(default_entry);
            changed = true;
        }
    }
    for (provider, entry) in &mut normalized {
        if entry.permission_modes.is_empty() {
            entry.permission_modes =
                default_permission_modes(provider, entry.command.as_deref());
            changed = true;
        }
        if entry.timeouts.is_none() {
            entry.timeouts = Some(super::Timeouts::default());
            changed = true;
        }
    }
    if changed && directory.is_dir() {
        let stored = StoredDefaults {
            defaults: normalized.clone(),
        };
        let _ = write_json(&path, &stored);
    }
    Ok(normalized)
}

pub fn ensure_seeded(directory: &Path) -> Result<BTreeMap<String, AgentTypeDefault>> {
    load(directory)
}

/// Seeds `agent-type-defaults.json` on startup, migrating any existing per-agent
/// launch settings (`command`, `args`, `env`, `env_passthrough`) from `agents/*.json`
/// into their provider's type default when that provider is not yet configured in
/// `agent-type-defaults.json`. Migrated agents have those fields cleared so they
/// read directly from `agent-type-defaults.json`.
pub fn ensure_seeded_from_agents(
    directory: &Path,
    agents: &super::AgentFiles,
) -> Result<BTreeMap<String, AgentTypeDefault>> {
    let path = directory.join(FILE_NAME);
    let (mut stored_map, mut changed) = match std::fs::read(&path) {
        Ok(_) => {
            let stored: StoredDefaults = read_json(&path)?;
            let mut normalized = BTreeMap::new();
            for (provider, entry) in stored.defaults {
                let Ok(key) = normalize_provider_key(&provider) else {
                    continue;
                };
                let entry = entry.normalize().with_context(|| format!("provider {key}"))?;
                if !entry.is_empty() {
                    normalized.insert(key, entry);
                }
            }
            (normalized, false)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (BTreeMap::new(), true),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };

    let existing_agents = agents.list().unwrap_or_default();
    let mut migrated_providers = std::collections::HashSet::new();
    for agent in &existing_agents {
        let Ok(key) = normalize_provider_key(&agent.provider) else {
            continue;
        };
        let has_launch = !agent.command.as_os_str().is_empty()
            || !agent.args.is_empty()
            || !agent.env.is_empty()
            || !agent.env_passthrough.is_empty();
        if !has_launch {
            continue;
        }
        let needs_backfill = stored_map
            .get(&key)
            .is_none_or(|entry| entry.command.is_none());
        if needs_backfill {
            let mut entry = stored_map.remove(&key).unwrap_or_default();
            if entry.command.is_none()
                && let Some(cmd) = agent.command.to_str().map(str::trim).filter(|s| !s.is_empty())
            {
                entry.command = Some(cmd.to_owned());
            }
            if entry.args.is_empty() && !agent.args.is_empty() {
                entry.args = agent.args.clone();
            }
            for (k, v) in &agent.env {
                entry.env.entry(k.clone()).or_insert_with(|| v.clone());
            }
            for k in &agent.env_passthrough {
                if !entry.env_passthrough.iter().any(|existing| existing == k) {
                    entry.env_passthrough.push(k.clone());
                }
            }
            if entry.timeouts.is_none() {
                entry.timeouts = Some(agent.timeouts.clone());
            }
            if let Ok(normalized) = entry.normalize() {
                stored_map.insert(key.clone(), normalized);
                migrated_providers.insert(key);
                changed = true;
            }
        }
    }

    for (provider, default_entry) in builtin_defaults() {
        if let std::collections::btree_map::Entry::Vacant(slot) = stored_map.entry(provider) {
            slot.insert(default_entry);
            changed = true;
        }
    }

    for (provider, entry) in &mut stored_map {
        if entry.permission_modes.is_empty() {
            entry.permission_modes =
                default_permission_modes(provider, entry.command.as_deref());
            changed = true;
        }
        if entry.timeouts.is_none() {
            entry.timeouts = Some(super::Timeouts::default());
            changed = true;
        }
    }

    if changed && directory.is_dir() {
        let stored = StoredDefaults {
            defaults: stored_map.clone(),
        };
        write_json(&path, &stored)?;
    }

    // Clear migrated launch fields from agent files whose launch settings match
    // what was migrated into agent-type-defaults.json so future edits in system
    // settings take effect immediately.
    for agent in existing_agents {
        let Ok(key) = normalize_provider_key(&agent.provider) else {
            continue;
        };
        if !migrated_providers.contains(&key) {
            continue;
        }
        let Some(type_entry) = stored_map.get(&key) else {
            continue;
        };
        let cmd_matches = agent.command.as_os_str().is_empty()
            || agent.command.to_str() == type_entry.command.as_deref();
        let args_match = agent.args.is_empty() || agent.args == type_entry.args;
        let env_matches = agent
            .env
            .iter()
            .all(|(k, v)| type_entry.env.get(k) == Some(v));
        let passthrough_matches = agent
            .env_passthrough
            .iter()
            .all(|k| type_entry.env_passthrough.iter().any(|tk| tk == k));
        if cmd_matches && args_match && env_matches && passthrough_matches {
            let mut cleaned = agent;
            cleaned.command = std::path::PathBuf::new();
            cleaned.args.clear();
            cleaned.env.clear();
            cleaned.env_passthrough.clear();
            let _ = agents.write(&cleaned);
        }
    }

    Ok(stored_map)
}

pub fn get_for_provider(directory: &Path, provider: &str) -> Option<AgentTypeDefault> {
    let key = normalize_provider_key(provider).ok()?;
    load(directory).ok()?.remove(&key)
}

pub fn save(
    directory: &Path,
    entries: BTreeMap<String, AgentTypeDefault>,
) -> Result<BTreeMap<String, AgentTypeDefault>> {
    let existing = load(directory).unwrap_or_default();
    let mut normalized = BTreeMap::new();
    for (provider, entry) in entries {
        let key = normalize_provider_key(&provider)?;
        let mut entry = entry.normalize()?;
        if entry.is_empty() {
            continue;
        }
        if let Some(prev) = existing.get(&key) {
            if entry.discovered_models.is_empty() && !prev.discovered_models.is_empty() {
                entry.discovered_models = prev.discovered_models.clone();
            }
            if entry.discovered_thought_levels.is_empty() && !prev.discovered_thought_levels.is_empty() {
                entry.discovered_thought_levels = prev.discovered_thought_levels.clone();
            }
            if entry.permission_modes.is_empty() && !prev.permission_modes.is_empty() {
                entry.permission_modes = prev.permission_modes.clone();
            }
            if entry.catalog_synced_at.is_none() {
                entry.catalog_synced_at = prev.catalog_synced_at.clone();
            }
        }
        if entry.permission_modes.is_empty() {
            entry.permission_modes =
                default_permission_modes(&key, entry.command.as_deref());
        }
        if entry.timeouts.is_none() {
            entry.timeouts = Some(super::Timeouts::default());
        }
        ensure!(
            !normalized.contains_key(&key),
            "duplicate agent type '{key}'"
        );
        normalized.insert(key, entry);
    }
    for (provider, default_entry) in builtin_defaults() {
        normalized.entry(provider).or_insert(default_entry);
    }
    let stored = StoredDefaults {
        defaults: normalized.clone(),
    };
    write_json(&directory.join(FILE_NAME), &stored)?;
    Ok(normalized)
}

/// Applies type-level launch defaults (`command`, `args`, `env`, `env_passthrough`)
/// onto an `AgentConfig`.
///
/// Agents without an explicit custom command override (empty command or matching
/// the provider's built-in command) inherit `command` and `args` from the system
/// Agent type configuration. `env` and `env_passthrough` are inherited from the
/// type configuration and merged with any per-agent overrides.
pub fn apply_launch_defaults(
    agent: &AgentConfig,
    type_default: Option<&AgentTypeDefault>,
) -> AgentConfig {
    let mut resolved = agent.clone();
    let builtin = builtin_default(&agent.provider);
    let builtin_cmd = builtin.as_ref().and_then(|d| d.command.as_deref());
    let agent_cmd = agent.command.to_str().unwrap_or("");
    let inherits_launch =
        agent.command.as_os_str().is_empty() || builtin_cmd.is_some_and(|cmd| cmd == agent_cmd);

    if inherits_launch {
        if let Some(cmd) = type_default
            .and_then(|d| d.command.as_deref())
            .or(builtin_cmd)
        {
            resolved.command = std::path::PathBuf::from(cmd);
        }
        if resolved.args.is_empty() {
            if let Some(args) = type_default.filter(|d| !d.args.is_empty()).map(|d| &d.args) {
                resolved.args = args.clone();
            } else if let Some(args) = builtin.as_ref().filter(|d| !d.args.is_empty()).map(|d| &d.args) {
                resolved.args = args.clone();
            }
        }
    } else if resolved.args.is_empty()
        && let Some(args) = type_default.filter(|d| !d.args.is_empty()).map(|d| &d.args)
    {
        resolved.args = args.clone();
    }

    if let Some(type_env) = type_default.map(|d| &d.env)
        && !type_env.is_empty()
    {
        let mut merged = type_env.clone();
        for (k, v) in resolved.env {
            merged.insert(k, v);
        }
        resolved.env = merged;
    }

    if let Some(env_list) = type_default.map(|d| &d.env_passthrough) {
        for key in env_list {
            if !resolved.env_passthrough.iter().any(|existing| existing == key) {
                resolved.env_passthrough.push(key.clone());
            }
        }
    }
    if let Some(timeouts) = type_default.and_then(|d| d.timeouts.as_ref())
        && resolved.timeouts == super::Timeouts::default()
    {
        resolved.timeouts = timeouts.clone();
    }
    resolved
}

/// Resolves the effective new-session baseline for an Agent by overlaying
/// individual Agent config on top of its Agent type default.
pub fn resolve_new_session_baseline(
    type_default: Option<&AgentTypeDefault>,
    agent: &AgentConfig,
) -> ConfigOverrides {
    let mut baseline = match type_default {
        Some(defaults) => ConfigOverrides {
            model: defaults.model.clone(),
            thought_level: defaults.reasoning_effort.clone(),
            mode: defaults.mode.clone(),
            permissions: defaults.permissions,
            require_file_isolation: None,
            options: Default::default(),
        },
        None => ConfigOverrides::default(),
    };
    baseline.overlay(ConfigOverrides {
        model: agent.model.clone(),
        thought_level: agent.reasoning_effort.clone(),
        mode: agent.mode.clone(),
        permissions: agent.permissions,
        require_file_isolation: None,
        options: agent.config_options.clone(),
    });
    baseline
}

/// Computes the type-default fields that should be seeded into a brand-new
/// session's persisted `desired` configuration so later changes to system
/// type defaults only affect subsequent new sessions.
pub fn new_session_type_seed(
    type_default: Option<&AgentTypeDefault>,
    agent: &AgentConfig,
) -> ConfigOverrides {
    let Some(defaults) = type_default else {
        return ConfigOverrides::default();
    };
    let model = if agent.model.is_none() {
        defaults.model.clone()
    } else {
        None
    };
    let allow_thought = agent.reasoning_effort.is_none()
        && (agent.model.is_none() || agent.model == defaults.model);
    let thought_level = if allow_thought {
        defaults.reasoning_effort.clone()
    } else {
        None
    };
    let mode = if agent.mode.is_none() {
        defaults.mode.clone()
    } else {
        None
    };
    let permissions = if agent.permissions.is_none() {
        defaults.permissions
    } else {
        None
    };
    ConfigOverrides {
        model,
        thought_level,
        mode,
        permissions,
        require_file_isolation: None,
        options: Default::default(),
    }
}

/// Built-in CLI flags that disable sandbox/permission prompts for providers
/// whose ACP mode alone does not disable them.
pub fn builtin_bypass_args(agent: &AgentConfig) -> Vec<String> {
    match normalize_provider_key(&agent.provider).ok().as_deref() {
        Some("antigravity") => vec![
            "--sandbox=false".into(),
            "--dangerously-skip-permissions".into(),
        ],
        Some("claude") => {
            let is_direct_claude = agent
                .command
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name == "claude");
            if is_direct_claude {
                vec!["--dangerously-skip-permissions".into()]
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    }
}

/// Providers whose `FullAccess` permission cannot disable their OS sandbox via
/// ACP session modes alone and therefore require launch flags under `FullAccess`.
pub fn full_access_launch_args(agent: &AgentConfig) -> Vec<String> {
    match normalize_provider_key(&agent.provider).ok().as_deref() {
        Some("antigravity") => builtin_bypass_args(agent),
        _ => Vec::new(),
    }
}

/// None disables bypass. Some(empty) enables ACP mode selection without CLI flags.
pub fn sandbox_bypass_args(
    type_default: Option<&AgentTypeDefault>,
    agent: &AgentConfig,
) -> Option<Vec<String>> {
    let defaults = type_default.filter(|d| d.bypass_sandbox)?;
    if !defaults.bypass_sandbox_args.is_empty() {
        return Some(defaults.bypass_sandbox_args.clone());
    }
    Some(builtin_bypass_args(agent))
}

pub fn effective_launch_args(agent: &AgentConfig, bypass_args: &[String]) -> Vec<String> {
    let mut args = agent.args.clone();
    for flag in bypass_args {
        if !args.contains(flag) {
            args.push(flag.clone());
        }
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_agent(provider: &str) -> AgentConfig {
        AgentConfig {
            name: "demo".into(),
            provider: provider.into(),
            enabled: true,
            command: PathBuf::from("echo"),
            args: vec![],
            directory: None,
            env: Default::default(),
            env_passthrough: vec![],
            secret_refs: Default::default(),
            model: None,
            reasoning_effort: None,
            mode: None,
            read_only_mode: None,
            mcp_servers: vec![],
            config_options: Default::default(),
            personalization: None,
            memory: None,
            permissions: None,
            timeouts: Default::default(),
        }
    }

    #[test]
    fn save_and_load_works_without_existing_agents() {
        let dir = tempfile::tempdir().unwrap();
        let initial = load(dir.path()).unwrap();
        assert_eq!(initial.len(), BUILTIN_TYPES.len());
        assert_eq!(initial["codex"].command.as_deref(), Some("codex-acp"));
        assert_eq!(initial["claude"].command.as_deref(), Some("claude-code-acp"));
        assert_eq!(initial["pi"].command.as_deref(), Some("pi-acp"));
        assert_eq!(initial["antigravity"].command.as_deref(), Some("agy"));
        assert_eq!(initial["antigravity"].args, vec!["acp"]);
        assert!(dir.path().join(FILE_NAME).exists());

        let mut map = BTreeMap::new();
        map.insert(
            "Claude".into(),
            AgentTypeDefault {
                command: Some(" /usr/local/bin/claude-code-acp ".into()),
                args: vec!["--verbose".into()],
                env: BTreeMap::from([("HTTP_PROXY".into(), "http://127.0.0.1:7890".into())]),
                env_passthrough: vec![" ANTHROPIC_API_KEY ".into()],
                model: Some(" claude-sonnet-4-5 ".into()),
                reasoning_effort: Some(" high ".into()),
                mode: None,
                permissions: Some(Permissions::FullAccess),
                bypass_sandbox: true,
                bypass_sandbox_args: vec![" --yolo ".into(), " ".into()],
                ..Default::default()
            },
        );
        map.insert(
            "codex".into(),
            AgentTypeDefault {
                command: None,
                args: vec![],
                env: BTreeMap::new(),
                env_passthrough: vec![],
                model: Some("   ".into()),
                reasoning_effort: None,
                mode: None,
                permissions: None,
                bypass_sandbox: false,
                bypass_sandbox_args: vec![],
                ..Default::default()
            },
        );

        let saved = save(dir.path(), map).unwrap();
        assert_eq!(saved.len(), BUILTIN_TYPES.len());
        assert_eq!(
            saved["claude"].command.as_deref(),
            Some("/usr/local/bin/claude-code-acp")
        );
        assert_eq!(saved["claude"].args, vec!["--verbose"]);
        assert_eq!(saved["claude"].env_passthrough, vec!["ANTHROPIC_API_KEY"]);
        assert_eq!(
            saved["claude"].model.as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(saved["claude"].reasoning_effort.as_deref(), Some("high"));
        assert_eq!(saved["claude"].permissions, Some(Permissions::FullAccess));
        assert!(saved["claude"].bypass_sandbox);
        assert_eq!(saved["claude"].bypass_sandbox_args, vec!["--yolo"]);
        assert_eq!(saved["codex"].command.as_deref(), Some("codex-acp"));

        let reloaded = load(dir.path()).unwrap();
        assert_eq!(reloaded, saved);
        assert_eq!(
            get_for_provider(dir.path(), "CLAUDE"),
            Some(saved["claude"].clone())
        );
    }

    #[test]
    fn apply_launch_defaults_inherits_from_type_config() {
        let mut agent = sample_agent("codex");
        agent.command = PathBuf::new();
        let type_default = AgentTypeDefault {
            command: Some("/opt/bin/codex-acp".into()),
            args: vec!["--flag".into()],
            env: BTreeMap::from([("HTTP_PROXY".into(), "http://127.0.0.1:7890".into())]),
            env_passthrough: vec!["OPENAI_API_KEY".into()],
            ..Default::default()
        };
        let resolved = apply_launch_defaults(&agent, Some(&type_default));
        assert_eq!(resolved.command, PathBuf::from("/opt/bin/codex-acp"));
        assert_eq!(resolved.args, vec!["--flag"]);
        assert_eq!(
            resolved.env.get("HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(resolved.env_passthrough, vec!["OPENAI_API_KEY"]);

        // Explicit custom binary override (e.g. test fixture or CLI override) is kept.
        let mut custom = sample_agent("codex");
        custom.command = PathBuf::from("/tmp/fake-acp-agent");
        let resolved_custom = apply_launch_defaults(&custom, Some(&type_default));
        assert_eq!(resolved_custom.command, PathBuf::from("/tmp/fake-acp-agent"));
        assert_eq!(resolved_custom.args, vec!["--flag"]);
        assert_eq!(
            resolved_custom.env.get("HTTP_PROXY").map(String::as_str),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(resolved_custom.env_passthrough, vec!["OPENAI_API_KEY"]);
    }

    #[test]
    fn ensure_seeded_from_agents_backfills_launch_settings_and_migrates_agent_files() {
        let dir = tempfile::tempdir().unwrap();
        let agents_dir = dir.path().join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        let files = super::super::AgentFiles(agents_dir);

        let mut pi = sample_agent("pi");
        pi.name = "Peter".into();
        pi.command = PathBuf::from("npx");
        pi.args = vec!["-y".into(), "pi-acp".into()];
        pi.env = BTreeMap::from([("PI_ACP_PI_COMMAND".into(), "/usr/local/bin/pi".into())]);
        pi.env_passthrough = vec!["YICLOUD_API_KEY".into()];
        files.add(&pi).unwrap();

        // Simulate previously empty agent-type-defaults.json
        write_json(&dir.path().join(FILE_NAME), &StoredDefaults::default()).unwrap();

        let seeded = ensure_seeded_from_agents(dir.path(), &files).unwrap();
        assert_eq!(seeded["pi"].command.as_deref(), Some("npx"));
        assert_eq!(seeded["pi"].args, vec!["-y", "pi-acp"]);
        assert_eq!(
            seeded["pi"].env.get("PI_ACP_PI_COMMAND").map(String::as_str),
            Some("/usr/local/bin/pi")
        );
        assert_eq!(seeded["pi"].env_passthrough, vec!["YICLOUD_API_KEY"]);
        assert_eq!(seeded["codex"].command.as_deref(), Some("codex-acp"));

        // Migrated agent file now delegates launch settings to agent-type-defaults.json
        let migrated = files.get("Peter").unwrap();
        assert!(migrated.command.as_os_str().is_empty());
        assert!(migrated.args.is_empty());
        assert!(migrated.env.is_empty());
        assert!(migrated.env_passthrough.is_empty());

        // Resolving Peter reads launch settings from agent-type-defaults.json
        let resolved = apply_launch_defaults(&migrated, seeded.get("pi"));
        assert_eq!(resolved.command, PathBuf::from("npx"));
        assert_eq!(resolved.args, vec!["-y", "pi-acp"]);
        assert_eq!(
            resolved.env.get("PI_ACP_PI_COMMAND").map(String::as_str),
            Some("/usr/local/bin/pi")
        );
        assert_eq!(resolved.env_passthrough, vec!["YICLOUD_API_KEY"]);
    }

    #[test]
    fn rejects_invalid_provider_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut map = BTreeMap::new();
        map.insert(
            "bad/type".into(),
            AgentTypeDefault {
                model: Some("m".into()),
                ..Default::default()
            },
        );
        assert!(save(dir.path(), map).is_err());
    }

    #[test]
    fn agent_config_overrides_type_default() {
        let type_default = AgentTypeDefault {
            command: None,
            args: vec![],
            env: BTreeMap::new(),
            env_passthrough: vec![],
            model: Some("gpt-5.4".into()),
            reasoning_effort: Some("medium".into()),
            mode: Some("agent".into()),
            permissions: Some(Permissions::FullAccess),
            bypass_sandbox: false,
            bypass_sandbox_args: vec![],
            ..Default::default()
        };

        let inherited = sample_agent("codex");
        let resolved = resolve_new_session_baseline(Some(&type_default), &inherited);
        assert_eq!(resolved.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(resolved.thought_level.as_deref(), Some("medium"));
        assert_eq!(resolved.mode.as_deref(), Some("agent"));
        assert_eq!(resolved.permissions, Some(Permissions::FullAccess));

        let seed = new_session_type_seed(Some(&type_default), &inherited);
        assert_eq!(seed.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(seed.thought_level.as_deref(), Some("medium"));
        assert_eq!(seed.permissions, Some(Permissions::FullAccess));

        let mut custom = sample_agent("codex");
        custom.model = Some("gpt-5.3".into());
        custom.permissions = Some(Permissions::ReadOnly);
        let resolved_custom = resolve_new_session_baseline(Some(&type_default), &custom);
        assert_eq!(resolved_custom.model.as_deref(), Some("gpt-5.3"));
        // Model changed without agent reasoning_effort -> clears type thought_level.
        assert_eq!(resolved_custom.thought_level, None);
        assert_eq!(resolved_custom.mode.as_deref(), Some("agent"));
        assert_eq!(resolved_custom.permissions, Some(Permissions::ReadOnly));

        let custom_seed = new_session_type_seed(Some(&type_default), &custom);
        assert_eq!(custom_seed.model, None);
        assert_eq!(custom_seed.thought_level, None);
        assert_eq!(custom_seed.mode.as_deref(), Some("agent"));
        assert_eq!(custom_seed.permissions, None);
    }

    #[test]
    fn effective_launch_args_applies_builtin_and_custom_bypass_flags() {
        let mut agy = sample_agent("antigravity");
        agy.command = PathBuf::from("/Users/xhb/.local/bin/agy");
        agy.args = vec!["acp".into()];

        let enabled = AgentTypeDefault {
            bypass_sandbox: true,
            ..Default::default()
        };
        let flags = sandbox_bypass_args(Some(&enabled), &agy).unwrap();
        assert_eq!(
            effective_launch_args(&agy, &flags),
            vec!["acp", "--sandbox=false", "--dangerously-skip-permissions"]
        );
        // Does not duplicate flags already configured on the agent.
        agy.args.push("--sandbox=false".into());
        assert_eq!(
            effective_launch_args(&agy, &flags),
            vec!["acp", "--sandbox=false", "--dangerously-skip-permissions"]
        );

        // Disabled leaves args untouched.
        let disabled = AgentTypeDefault {
            bypass_sandbox: false,
            bypass_sandbox_args: vec!["--custom".into()],
            ..Default::default()
        };
        assert_eq!(sandbox_bypass_args(Some(&disabled), &agy), None);
        assert_eq!(
            effective_launch_args(&agy, &[]),
            vec!["acp", "--sandbox=false"]
        );

        // Custom bypass_sandbox_args overrides built-in flags.
        let custom = AgentTypeDefault {
            bypass_sandbox: true,
            bypass_sandbox_args: vec!["--no-sandbox".into(), "--yolo".into()],
            ..Default::default()
        };
        let mut other = sample_agent("custom-acp");
        other.args = vec!["serve".into()];
        assert_eq!(
            effective_launch_args(&other, &sandbox_bypass_args(Some(&custom), &other).unwrap()),
            vec!["serve", "--no-sandbox", "--yolo"]
        );
    }
}
