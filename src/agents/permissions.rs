use super::{AgentConfig, Permissions};
use crate::acp::config::ConfigOverrides;
use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelectOptions,
};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Serialize)]
pub(crate) struct ExecutionPlan {
    pub requested: Permissions,
    pub source: &'static str,
    pub approval: Permissions,
    pub native_mode: Option<String>,
    pub mode_source: &'static str,
    pub bypass: bool,
    pub isolation: &'static str,
    pub lock: &'static str,
    pub blocked_reason: Option<&'static str>,
    #[serde(skip)]
    pub launch_args: Vec<String>,
}

pub(crate) fn bypass_mode(mode: &str) -> bool {
    matches!(
        mode,
        "agent-full-access" | "full-access" | "bypassPermissions" | "auto"
    )
}

fn explicit_bypass(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "--dangerously-skip-permissions"
                | "--dangerously-bypass-approvals-and-sandbox"
                | "--sandbox=false"
                | "--no-sandbox"
                | "--yolo"
                | "--permission-mode=bypassPermissions"
                | "--sandbox=danger-full-access"
        )
    }) || args.windows(2).any(|pair| {
        matches!(
            (pair[0].as_str(), pair[1].as_str()),
            ("--sandbox" | "-s", "danger-full-access" | "false")
                | ("--permission-mode", "bypassPermissions")
        )
    })
}

pub(crate) fn supports_mode(options: &Value, id: &str) -> bool {
    options
        .as_array()
        .into_iter()
        .flatten()
        .filter(|o| o["category"] == "mode")
        .filter_map(|o| o["options"].as_array())
        .flatten()
        .any(|item| {
            item["value"] == id
                || item["options"]
                    .as_array()
                    .is_some_and(|group| group.iter().any(|c| c["value"] == id))
        })
}

fn mode_candidates(policy: Permissions) -> &'static [&'static str] {
    match policy {
        Permissions::AskForApproval => &["workspace-write", "default"],
        Permissions::ApproveForMe => &["agent", "accept-edits"],
        Permissions::FullAccess => &[
            "agent-full-access",
            "full-access",
            "bypassPermissions",
            "auto",
        ],
        Permissions::ReadOnly => &["read-only"],
    }
}

pub(crate) fn native_mode(options: &Value, policy: Permissions) -> Option<String> {
    mode_candidates(policy)
        .iter()
        .find(|id| supports_mode(options, id))
        .map(|id| id.to_string())
}

fn session_options_support_mode(options: &[SessionConfigOption], id: &str) -> bool {
    options
        .iter()
        .filter(|option| option.category == Some(SessionConfigOptionCategory::Mode))
        .any(|option| match &option.kind {
            SessionConfigKind::Select(select) => match &select.options {
                SessionConfigSelectOptions::Ungrouped(items) => {
                    items.iter().any(|item| item.value.to_string() == id)
                }
                SessionConfigSelectOptions::Grouped(groups) => groups
                    .iter()
                    .any(|group| group.options.iter().any(|item| item.value.to_string() == id)),
                _ => false,
            },
            _ => false,
        })
}

pub(crate) fn native_mode_for_session_options(
    options: &[SessionConfigOption],
    policy: Permissions,
) -> Option<String> {
    mode_candidates(policy)
        .iter()
        .find(|id| session_options_support_mode(options, id))
        .map(|id| id.to_string())
}

impl ExecutionPlan {
    pub fn resolve(
        agent: &AgentConfig,
        selected: &ConfigOverrides,
        source: &'static str,
        bypass: Option<&[String]>,
        options: &Value,
    ) -> Self {
        let requested = selected.permissions.unwrap_or_default();
        let full = requested == Permissions::FullAccess;
        let manual_bypass = explicit_bypass(&agent.args);
        let inherited = bypass.filter(|_| full);
        let mut blocked_reason = None;
        if selected.require_file_isolation == Some(true) {
            blocked_reason = Some("当前本机命令无法验证文件隔离，已拒绝强制只读执行");
        } else if !full && manual_bypass {
            blocked_reason = Some("启动参数包含绕过权限检查的选项，请先修改 Agent 启动参数");
        }
        let (native_mode, mode_source) = if requested == Permissions::ReadOnly {
            let required = agent.read_only_mode.as_deref().unwrap_or("read-only");
            if bypass_mode(required) {
                blocked_reason = Some("只读模式与绕过权限的模式冲突");
            }
            (Some(required.to_owned()), "read_only")
        } else if let Some(mode) = selected
            .mode
            .as_ref()
            .filter(|mode| full || !bypass_mode(mode))
        {
            (Some(mode.clone()), "configured")
        } else {
            (native_mode(options, requested), "policy")
        };
        let provider_bypass = if full && inherited.is_none() && !manual_bypass {
            let flags = super::type_defaults::full_access_launch_args(agent);
            (!flags.is_empty()).then_some(flags)
        } else {
            None
        };
        let effective_bypass: &[String] = inherited
            .or(provider_bypass.as_deref())
            .unwrap_or_default();
        let launch_args = super::type_defaults::effective_launch_args(agent, effective_bypass);
        let bypass = full
            && (manual_bypass
                || inherited.is_some()
                || provider_bypass.is_some()
                || native_mode.as_deref().is_some_and(bypass_mode));
        Self {
            requested,
            source,
            approval: requested,
            native_mode,
            mode_source,
            bypass,
            isolation: "unverified",
            lock: "exclusive",
            blocked_reason,
            launch_args,
        }
    }

    pub fn choices(agent: &AgentConfig, options: &Value, bypass: Option<&[String]>) -> Value {
        let mut choices = serde_json::Map::new();
        for policy in [
            Permissions::AskForApproval,
            Permissions::ApproveForMe,
            Permissions::FullAccess,
            Permissions::ReadOnly,
        ] {
            let selected = ConfigOverrides {
                permissions: Some(policy),
                ..Default::default()
            };
            let plan = Self::resolve(agent, &selected, "request", bypass, options);
            let reason = if policy == Permissions::ReadOnly
                && !options.as_array().is_none_or(Vec::is_empty)
                && !supports_mode(options, plan.native_mode.as_deref().unwrap_or_default())
            {
                Some("Agent 未提供只读模式")
            } else {
                plan.blocked_reason
            };
            choices.insert(
                json!(policy).as_str().unwrap().to_owned(),
                json!({
                    "mode":plan.native_mode, "bypass":plan.bypass, "reason":reason
                }),
            );
        }
        Value::Object(choices)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{SessionConfigSelect, SessionConfigSelectOption};
    use std::path::PathBuf;

    fn sample_agent(provider: &str, args: Vec<&str>) -> AgentConfig {
        AgentConfig {
            name: "demo".into(),
            provider: provider.into(),
            enabled: true,
            command: PathBuf::from("/usr/local/bin/agy"),
            args: args.into_iter().map(str::to_owned).collect(),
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
    fn antigravity_full_access_adds_sandbox_bypass_launch_args_by_default() {
        let agent = sample_agent("antigravity", vec!["acp"]);
        let full = ConfigOverrides {
            permissions: Some(Permissions::FullAccess),
            ..Default::default()
        };
        let plan = ExecutionPlan::resolve(&agent, &full, "agent", None, &Value::Null);
        assert!(plan.bypass);
        assert_eq!(
            plan.launch_args,
            vec!["acp", "--sandbox=false", "--dangerously-skip-permissions"]
        );

        let custom = vec!["--custom-bypass".to_owned()];
        let custom_plan = ExecutionPlan::resolve(&agent, &full, "agent", Some(&custom), &Value::Null);
        assert!(custom_plan.bypass);
        assert_eq!(custom_plan.launch_args, vec!["acp", "--custom-bypass"]);

        let ask = ConfigOverrides {
            permissions: Some(Permissions::AskForApproval),
            ..Default::default()
        };
        let ask_plan = ExecutionPlan::resolve(&agent, &ask, "default", None, &Value::Null);
        assert!(!ask_plan.bypass);
        assert_eq!(ask_plan.launch_args, vec!["acp"]);
    }

    #[test]
    fn native_mode_for_session_options_maps_policy_safely() {
        let options = vec![SessionConfigOption::new(
            "mode",
            "Mode",
            SessionConfigKind::Select(SessionConfigSelect::new(
                "agent-full-access",
                vec![
                    SessionConfigSelectOption::new("read-only", "Read-only"),
                    SessionConfigSelectOption::new("workspace-write", "Workspace"),
                    SessionConfigSelectOption::new("agent", "Auto review"),
                    SessionConfigSelectOption::new("agent-full-access", "Full access"),
                ],
            )),
        )
        .category(SessionConfigOptionCategory::Mode)];

        assert_eq!(
            native_mode_for_session_options(&options, Permissions::AskForApproval).as_deref(),
            Some("workspace-write")
        );
        assert_eq!(
            native_mode_for_session_options(&options, Permissions::ApproveForMe).as_deref(),
            Some("agent")
        );
        assert_eq!(
            native_mode_for_session_options(&options, Permissions::FullAccess).as_deref(),
            Some("agent-full-access")
        );
        assert_eq!(
            native_mode_for_session_options(&options, Permissions::ReadOnly).as_deref(),
            Some("read-only")
        );
    }
}
