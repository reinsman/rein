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
    pub options: BTreeMap<String, SessionConfigOptionValue>,
}

impl ConfigOverrides {
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.thought_level.is_none()
            && self.mode.is_none()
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
            self.model = patch.model;
        }
        if patch.thought_level.is_some() {
            self.thought_level = patch.thought_level;
        }
        if patch.mode.is_some() {
            self.mode = patch.mode;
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
