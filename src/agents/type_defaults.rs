use super::{AgentConfig, Permissions, read_json, write_json};
use crate::acp::config::ConfigOverrides;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::ErrorKind, path::Path};

const FILE_NAME: &str = "agent-type-defaults.json";

pub const BUILTIN_TYPES: &[&str] = &["codex", "claude", "pi", "antigravity"];

fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTypeDefault {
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
}

impl AgentTypeDefault {
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.reasoning_effort.is_none()
            && self.mode.is_none()
            && self.permissions.is_none()
            && !self.bypass_sandbox
            && self.bypass_sandbox_args.is_empty()
    }

    pub fn normalize(self) -> Result<Self> {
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
        Ok(Self {
            model: normalize_optional_text(self.model, "model")?,
            reasoning_effort: normalize_optional_text(self.reasoning_effort, "reasoning_effort")?,
            mode: normalize_optional_text(self.mode, "mode")?,
            permissions: self.permissions,
            bypass_sandbox: self.bypass_sandbox,
            bypass_sandbox_args,
        })
    }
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
    match std::fs::read(&path) {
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
            Ok(normalized)
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

pub fn get_for_provider(directory: &Path, provider: &str) -> Option<AgentTypeDefault> {
    let key = normalize_provider_key(provider).ok()?;
    load(directory).ok()?.remove(&key)
}

pub fn save(
    directory: &Path,
    entries: BTreeMap<String, AgentTypeDefault>,
) -> Result<BTreeMap<String, AgentTypeDefault>> {
    let mut normalized = BTreeMap::new();
    for (provider, entry) in entries {
        let key = normalize_provider_key(&provider)?;
        let entry = entry.normalize()?;
        if entry.is_empty() {
            continue;
        }
        ensure!(
            !normalized.contains_key(&key),
            "duplicate agent type '{key}'"
        );
        normalized.insert(key, entry);
    }
    let stored = StoredDefaults {
        defaults: normalized.clone(),
    };
    write_json(&directory.join(FILE_NAME), &stored)?;
    Ok(normalized)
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
        assert!(load(dir.path()).unwrap().is_empty());

        let mut map = BTreeMap::new();
        map.insert(
            "Claude".into(),
            AgentTypeDefault {
                model: Some(" claude-sonnet-4-5 ".into()),
                reasoning_effort: Some(" high ".into()),
                mode: None,
                permissions: Some(Permissions::FullAccess),
                bypass_sandbox: true,
                bypass_sandbox_args: vec![" --yolo ".into(), " ".into()],
            },
        );
        map.insert(
            "codex".into(),
            AgentTypeDefault {
                model: Some("   ".into()),
                reasoning_effort: None,
                mode: None,
                permissions: None,
                bypass_sandbox: false,
                bypass_sandbox_args: vec![],
            },
        );

        let saved = save(dir.path(), map).unwrap();
        assert_eq!(saved.len(), 1);
        assert!(saved.contains_key("claude"));
        assert_eq!(
            saved["claude"].model.as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(saved["claude"].reasoning_effort.as_deref(), Some("high"));
        assert_eq!(saved["claude"].permissions, Some(Permissions::FullAccess));
        assert!(saved["claude"].bypass_sandbox);
        assert_eq!(saved["claude"].bypass_sandbox_args, vec!["--yolo"]);

        let reloaded = load(dir.path()).unwrap();
        assert_eq!(reloaded, saved);
        assert_eq!(
            get_for_provider(dir.path(), "CLAUDE"),
            Some(saved["claude"].clone())
        );
        assert_eq!(get_for_provider(dir.path(), "codex"), None);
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
            model: Some("gpt-5.4".into()),
            reasoning_effort: Some("medium".into()),
            mode: Some("agent".into()),
            permissions: Some(Permissions::FullAccess),
            bypass_sandbox: false,
            bypass_sandbox_args: vec![],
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
