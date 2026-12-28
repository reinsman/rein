//! Desired execution settings. Values and IDs stay in the ACP schema.
use agent_client_protocol::v1::schema::{
    SessionConfigOption, SessionConfigOptionCategory, SessionConfigOptionValue,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ConfigOverrides {
    pub model: Option<String>,
    pub thought_level: Option<String>,
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<crate::agents::Permissions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub require_file_isolation: Option<bool>,
    pub options: BTreeMap<String, SessionConfigOptionValue>,
}

impl ConfigOverrides {
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.thought_level.is_none()
            && self.mode.is_none()
            && self.permissions.is_none()
            && self.require_file_isolation.is_none()
            && self.options.is_empty()
    }

    pub fn from_options(options: &[SessionConfigOption]) -> Self {
        use agent_client_protocol::v1::schema::SessionConfigKind;
        let mut selected = Self::default();
        for option in options {
            let value = match &option.kind {
                SessionConfigKind::Select(select) => {
                    SessionConfigOptionValue::value_id(select.current_value.clone())
                }
                SessionConfigKind::Boolean(boolean) => {
                    SessionConfigOptionValue::boolean(boolean.current_value)
                }
                _ => continue,
            };
            match option.category {
                Some(SessionConfigOptionCategory::Model) => {
                    selected.model = value.as_value_id().map(ToString::to_string)
                }
                Some(SessionConfigOptionCategory::ThoughtLevel) => {
                    selected.thought_level = value.as_value_id().map(ToString::to_string)
                }
                Some(SessionConfigOptionCategory::Mode) => {
                    selected.mode = value.as_value_id().map(ToString::to_string)
                }
                _ => {
                    selected.options.insert(option.id.to_string(), value);
                }
            }
        }
        selected
    }

    pub fn overlay(&mut self, patch: Self) {
        if patch.model.is_some() {
            if patch.model != self.model && patch.thought_level.is_none() {
                self.thought_level = None;
            }
            self.model = patch.model;
        }
        if patch.thought_level.is_some() {
            self.thought_level = patch.thought_level;
        }
        if patch.mode.is_some() {
            self.mode = patch.mode;
        }
        if patch.permissions.is_some() {
            self.permissions = patch.permissions;
        }
        if patch.require_file_isolation.is_some() {
            self.require_file_isolation = patch.require_file_isolation;
        }
        self.options.extend(patch.options);
    }

    pub fn value_for(&self, option: &SessionConfigOption) -> Option<SessionConfigOptionValue> {
        if let Some(value) = self.options.get(&option.id.to_string()) {
            return Some(value.clone());
        }
        let value = match option.category {
            Some(SessionConfigOptionCategory::Model) => self.model.as_ref(),
            Some(SessionConfigOptionCategory::ThoughtLevel) => self.thought_level.as_ref(),
            Some(SessionConfigOptionCategory::Mode) => self.mode.as_ref(),
            _ => None,
        }?;
        Some(SessionConfigOptionValue::value_id(value.clone()))
    }

    pub fn validate_available(&self, options: &[SessionConfigOption]) -> anyhow::Result<()> {
        for (category, desired) in [
            (SessionConfigOptionCategory::Model, &self.model),
            (
                SessionConfigOptionCategory::ThoughtLevel,
                &self.thought_level,
            ),
            (SessionConfigOptionCategory::Mode, &self.mode),
        ] {
            if desired.is_some() {
                anyhow::ensure!(
                    options
                        .iter()
                        .any(|option| option.category.as_ref() == Some(&category)),
                    "agent does not expose requested configuration category {category:?}"
                );
            }
        }
        for id in self.options.keys() {
            anyhow::ensure!(
                options.iter().any(|option| option.id.to_string() == *id),
                "configuration option {id} is unavailable"
            );
        }
        for option in options {
            if let Some(wanted) = self.value_for(option)
                && let agent_client_protocol::v1::schema::SessionConfigKind::Select(select) =
                    &option.kind
            {
                let wanted_id = wanted.as_value_id().map(ToString::to_string);
                let allowed = match &select.options {
                    agent_client_protocol::v1::schema::SessionConfigSelectOptions::Ungrouped(
                        items,
                    ) => items
                        .iter()
                        .any(|i| Some(i.value.to_string()) == wanted_id),
                    agent_client_protocol::v1::schema::SessionConfigSelectOptions::Grouped(
                        groups,
                    ) => groups.iter().any(|g| {
                        g.options
                            .iter()
                            .any(|i| Some(i.value.to_string()) == wanted_id)
                    }),
                    _ => true,
                };
                anyhow::ensure!(
                    allowed,
                    "configuration value {:?} is not available for option {}",
                    wanted_id.unwrap_or_default(),
                    option.id
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_clears_stale_thought_level_when_model_changes_without_explicit_level() {
        let mut config = ConfigOverrides {
            model: Some("gemini-4-carbon".into()),
            thought_level: Some("medium".into()),
            mode: Some("default".into()),
            ..Default::default()
        };
        config.overlay(ConfigOverrides {
            model: Some("gemini-pro-orchestrator-neon".into()),
            ..Default::default()
        });
        assert_eq!(config.model.as_deref(), Some("gemini-pro-orchestrator-neon"));
        assert_eq!(config.thought_level, None);
        assert_eq!(config.mode.as_deref(), Some("default"));
    }

    #[test]
    fn overlay_keeps_thought_level_for_same_model_or_explicit_override() {
        let mut same_model = ConfigOverrides {
            model: Some("gemini-4-carbon".into()),
            thought_level: Some("medium".into()),
            ..Default::default()
        };
        same_model.overlay(ConfigOverrides {
            model: Some("gemini-4-carbon".into()),
            ..Default::default()
        });
        assert_eq!(same_model.thought_level.as_deref(), Some("medium"));

        let mut explicit = ConfigOverrides {
            model: Some("gemini-4-carbon".into()),
            thought_level: Some("medium".into()),
            ..Default::default()
        };
        explicit.overlay(ConfigOverrides {
            model: Some("gemini-4-neon".into()),
            thought_level: Some("xhigh".into()),
            ..Default::default()
        });
        assert_eq!(explicit.model.as_deref(), Some("gemini-4-neon"));
        assert_eq!(explicit.thought_level.as_deref(), Some("xhigh"));
    }

    #[test]
    fn overlay_preserves_and_overrides_permissions() {
        use crate::agents::Permissions;
        let mut config = ConfigOverrides {
            model: Some("gemini-4-hydrogen".into()),
            permissions: Some(Permissions::AskForApproval),
            ..Default::default()
        };
        config.overlay(ConfigOverrides {
            permissions: Some(Permissions::FullAccess),
            ..Default::default()
        });
        assert_eq!(config.permissions, Some(Permissions::FullAccess));
        config.overlay(ConfigOverrides {
            model: Some("gemini-4-carbon".into()),
            ..Default::default()
        });
        assert_eq!(config.permissions, Some(Permissions::FullAccess));
    }
}
