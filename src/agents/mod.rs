//! Small, editable agent configurations. Execution history belongs in SQLite.
pub mod codex;
pub mod memory;
pub mod pi;
pub mod skills;
pub mod type_config;

use crate::execution::native::NativeRunOptions;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum AgentType {
    Pi,
    Codex,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permissions {
    #[default]
    FullAccess,
    #[serde(rename = "workspace_write", alias = "ask_for_approval")]
    AskForApproval,
    ApproveForMe,
    ReadOnly,
}
impl AgentType {
    fn validate_permissions(self, permissions: Permissions) -> Result<()> {
        ensure!(
            self != Self::Pi || permissions == Permissions::FullAccess,
            "Pi has no native permission sandbox; only full_access is supported"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    #[default]
    Rein,
    Native,
}
impl SkillSource {
    fn is_rein(&self) -> bool {
        *self == Self::Rein
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    pub name: String,
    pub provider: AgentType,
    #[serde(default)]
    pub enabled: bool,
    #[serde(
        default,
        alias = "a2a",
        deserialize_with = "read_retired_remote",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub retired_remote: bool,
    #[serde(default)]
    pub directory: Option<PathBuf>,
    #[serde(default)]
    pub executable: Option<PathBuf>,
    #[serde(default)]
    pub native_config: Option<PathBuf>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub prepare: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personalization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<memory::MemoryConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<Permissions>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skill_directories: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "SkillSource::is_rein")]
    pub skill_source: SkillSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub disabled_skills: Vec<PathBuf>,
}
fn read_retired_remote<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<bool, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(!matches!(
        value,
        serde_json::Value::Null | serde_json::Value::Bool(false)
    ))
}

impl AgentConfig {
    pub(crate) fn memory_enabled(&self) -> bool {
        matches!(self.memory, Some(memory::MemoryConfig::Openviking { .. }))
    }

    pub(crate) fn ensure_native(&self) -> Result<()> {
        ensure!(!self.retired_remote, "此远程 Agent 已停用，只能查看历史");
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.name.is_empty()
                && self.name.chars().count() <= 64
                && self
                    .name
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_'),
            "agent name must contain 1–64 letters, digits, '-' or '_'"
        );
        if let Some(memory::MemoryConfig::Openviking { base_path, .. }) = &self.memory {
            memory::validate_base_path(base_path)?;
        }
        if !self.retired_remote {
            self.provider
                .validate_permissions(self.permissions.unwrap_or_default())?;
            if let Some(effort) = &self.reasoning_effort {
                let allowed: &[&str] = match self.provider {
                    AgentType::Codex => &["none", "minimal", "low", "medium", "high", "xhigh"],
                    AgentType::Pi => &["off", "minimal", "low", "medium", "high", "xhigh", "max"],
                };
                ensure!(
                    allowed.contains(&effort.as_str()),
                    "unsupported reasoning_effort for this provider"
                );
            }
            for path in &self.skill_directories {
                ensure!(
                    path.is_absolute() && path.is_dir(),
                    "skill directory must be an existing absolute directory"
                );
            }
            for path in &self.disabled_skills {
                ensure!(
                    path.is_absolute() && path.file_name().is_some_and(|name| name == "SKILL.md"),
                    "disabled skill must be an absolute SKILL.md path"
                );
            }
            ensure!(
                self.directory
                    .as_ref()
                    .is_none_or(|p| p.is_absolute() && p.is_dir()),
                "directory must be an existing absolute directory"
            );
            ensure!(
                self.native_config.as_ref().is_none_or(|p| p.is_absolute()),
                "native_config must be an absolute file or directory"
            );
            ensure!(
                self.executable
                    .as_ref()
                    .is_none_or(|p| p.components().count() == 1 || p.is_absolute()),
                "executable must be a command name or an absolute path"
            );
        }
        Ok(())
    }
    pub fn native_options(&self, directory: &Path) -> Result<NativeRunOptions> {
        self.ensure_native()?;
        self.validate()?;
        let mut options = match self.provider {
            AgentType::Pi => pi::options(self),
            AgentType::Codex => codex::options(self),
        };
        options.skill_directories = self.skill_directories.clone();
        options.only_explicit_skills = self.skill_source == SkillSource::Rein;
        if options.only_explicit_skills {
            options
                .skill_directories
                .insert(0, directory.join("skills"));
        }
        let memory_enabled = self.memory_enabled();
        let discover_skills = !memory_enabled
            || (self.provider == AgentType::Pi
                && (options.only_explicit_skills || !self.disabled_skills.is_empty()));
        let discovered = if discover_skills {
            skills::discover(self, directory)?
        } else {
            Vec::new()
        };
        let memory_blocked =
            |skill: &skills::SkillEntry| !memory_enabled && skill.name == skills::REIN_MEMORY_NAME;
        match self.provider {
            AgentType::Codex => {
                for root in &mut options.skill_directories {
                    *root = root.canonicalize()?;
                }
                if let Some(effort) = &self.reasoning_effort {
                    options.args.extend([
                        "-c".into(),
                        format!("model_reasoning_effort={}", serde_json::to_string(effort)?),
                    ]);
                }
                let disabled: BTreeSet<_> = self
                    .disabled_skills
                    .iter()
                    .map(|path| path.canonicalize().unwrap_or_else(|_| path.clone()))
                    .chain(
                        discovered
                            .iter()
                            .filter(|skill| memory_blocked(skill))
                            .map(|skill| skill.path.clone()),
                    )
                    .collect();
                let entries = disabled
                    .iter()
                    .map(|path| {
                        Ok(format!(
                            "{{path={},enabled=false}}",
                            serde_json::to_string(path)?
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                if !entries.is_empty() {
                    options.args.extend([
                        "-c".into(),
                        format!("skills.config=[{}]", entries.join(",")),
                    ]);
                }
            }
            AgentType::Pi => {
                if let Some(effort) = &self.reasoning_effort {
                    options.args.extend(["--thinking".into(), effort.clone()]);
                }
                if options.only_explicit_skills
                    || !self.disabled_skills.is_empty()
                    || discovered.iter().any(memory_blocked)
                {
                    options.args.push("--no-skills".into());
                    options.skill_directories.clear();
                    for skill in discovered {
                        if skill.enabled {
                            options
                                .args
                                .extend(["--skill".into(), skill.path.to_string_lossy().into()]);
                        }
                    }
                }
            }
        }
        Ok(options)
    }
}

#[derive(Clone)]
pub struct AgentFiles(pub PathBuf);
impl AgentFiles {
    pub fn list(&self) -> Result<Vec<AgentConfig>> {
        let mut configs = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "json") {
                let mut config: AgentConfig = read_json(&path)?;
                if config.retired_remote {
                    config.enabled = false;
                }
                config
                    .validate()
                    .with_context(|| format!("invalid agent config {}", path.display()))?;
                ensure!(
                    path.file_stem().and_then(|s| s.to_str()) == Some(&config.name),
                    "config filename must match agent name: {}",
                    path.display()
                );
                configs.push(config);
            }
        }
        configs.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(configs)
    }
    pub fn get(&self, name: &str) -> Result<AgentConfig> {
        self.list()?
            .into_iter()
            .find(|a| a.name == name)
            .context("agent not found")
    }
    pub fn add(&self, config: &AgentConfig) -> Result<()> {
        config.ensure_native()?;
        config.validate()?;
        let path = self.0.join(format!("{}.json", config.name));
        let temp = self.0.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        write_json(&temp, config)?;
        // An exclusive hard link publishes the whole file without replacing a saved agent.
        let result = fs::hard_link(&temp, &path)
            .with_context(|| format!("create {}; agent may already exist", path.display()));
        fs::remove_file(&temp)?;
        result?;
        fs::File::open(&self.0)?.sync_all()?;
        Ok(())
    }
    pub fn set_enabled(&self, name: &str, enabled: bool) -> Result<AgentConfig> {
        let mut config = self.get(name)?;
        if config.retired_remote && !enabled {
            return Ok(config);
        }
        config.ensure_native()?;
        config.enabled = enabled;
        self.write(&config)?;
        Ok(config)
    }
    pub fn update(&self, name: &str, mut config: AgentConfig) -> Result<AgentConfig> {
        let previous = self.get(name)?;
        previous.ensure_native()?;
        config.ensure_native()?;
        ensure!(
            config.name == name,
            "agent name cannot change; history uses this identity"
        );
        config.enabled = previous.enabled;
        config.memory = memory::configure(&config.name, config.memory, previous.memory.as_ref());
        if config.memory_enabled() && !previous.memory_enabled() {
            config
                .disabled_skills
                .retain(|path| !skills::is_memory_manifest(path));
        }
        if config.personalization.is_none() {
            config.personalization = previous.personalization;
        }
        config.validate()?;
        self.write(&config)?;
        if memory::synced_at(previous.memory.as_ref()) != memory::synced_at(config.memory.as_ref())
        {
            self.remove_memory_snapshot(name, previous.memory.as_ref());
        }
        Ok(config)
    }
    fn write(&self, config: &AgentConfig) -> Result<()> {
        write_json(&self.0.join(format!("{}.json", config.name)), config)
    }
    pub fn remove(&self, name: &str) -> Result<()> {
        let config = self.get(name)?;
        fs::remove_file(self.0.join(format!("{}.json", name)))?;
        self.remove_memory_snapshot(name, config.memory.as_ref());
        Ok(())
    }
}
pub(crate) fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&fs::read(path).with_context(|| format!("read {}", path.display()))?)
        .with_context(|| format!("parse {}", path.display()))
}
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut contents = serde_json::to_vec_pretty(value)?;
    contents.push(b'\n');
    write_file(path, &contents, true)
}

fn write_file(path: &Path, contents: &[u8], replace: bool) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        if replace {
            fs::rename(&tmp, path)?;
        } else if let Err(error) = fs::hard_link(&tmp, path)
            && error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        fs::File::open(path.parent().context("missing parent")?)?.sync_all()?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}
