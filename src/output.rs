//! Per-call CLI output policy. Authorization and scope resolution precede pagination.
use crate::{
    Request, Response,
    agent_access::{AgentContext, error},
    platform::*,
};
use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub brief: Option<bool>,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
    pub count: bool,
    pub group_by: Option<String>,
    pub filters: BTreeMap<String, String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum List {
    Projects,
    Requirements,
    Specs,
    Tasks,
    Status,
    Agents,
    Models,
    Skills,
    Memories,
    Search,
    Sessions,
    Messages,
    Runs,
}

impl List {
    pub fn paged(self) -> bool {
        !matches!(
            self,
            Self::Projects | Self::Agents | Self::Models | Self::Search
        )
    }
    pub fn filters(self) -> &'static [&'static str] {
        match self {
            Self::Tasks | Self::Status => &["status", "role", "agent", "spec"],
            Self::Specs => &["phase", "kind"],
            Self::Agents | Self::Skills => &["enabled"],
            Self::Runs => &["state"],
            _ => &[],
        }
    }
    pub fn groups(self) -> &'static [&'static str] {
        match self {
            Self::Tasks | Self::Status => &["status", "role", "agent", "spec", "requirement"],
            Self::Specs => &["phase", "kind", "requirement"],
            Self::Requirements => &["project"],
            Self::Agents => &["enabled", "provider"],
            Self::Skills => &["enabled"],
            Self::Models => &["provider", "model"],
            Self::Runs => &["state", "agent", "provider"],
            Self::Messages => &["kind", "agent"],
            _ => &[],
        }
    }
    fn of(request: &Request) -> Option<Self> {
        use Operation::*;
        Some(match request {
            Request::ProjectList => Self::Projects,
            Request::RequirementList { .. } => Self::Requirements,
            Request::SpecList { .. } => Self::Specs,
            Request::TaskList { .. } => Self::Tasks,
            Request::TaskStatus { .. } => Self::Status,
            Request::AgentsList => Self::Agents,
            Request::SearchAgentMemory { .. } => Self::Search,
            Request::Platform { operation } => match operation {
                Agent(AgentOps::Skill(SkillOps::List { .. })) => Self::Skills,
                Agent(AgentOps::Model(ModelOps::List { .. })) => Self::Models,
                Memory(MemoryOps::List { .. }) => Self::Memories,
                Chat(ChatOps::List { .. }) => Self::Sessions,
                Chat(ChatOps::History { .. }) => Self::Messages,
                Run(RunOps::List { .. }) => Self::Runs,
                Doctor(Some(Diagnostic::Todo { .. })) => Self::Status,
                _ => return None,
            },
            _ => return None,
        })
    }
    fn field(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Requirements => "requirements",
            Self::Specs => "specs",
            Self::Tasks | Self::Status => "tasks",
            Self::Agents | Self::Models => "agents",
            Self::Skills | Self::Memories => "entries",
            Self::Sessions => "sessions",
            Self::Messages => "messages",
            Self::Runs => "runs",
            Self::Search => "hits",
        }
    }
}

fn column(name: &str) -> &str {
    match name {
        "agent" => "agent_id",
        "spec" => "spec_id",
        "requirement" => "requirement_id",
        "project" => "project_id",
        other => other,
    }
}

pub(crate) struct View {
    list: Option<List>,
    pub brief: bool,
    options: Options,
    scope: [u8; 32],
    after: Option<String>,
    forward: bool,
}

fn default_brief(r: &Request) -> bool {
    use Operation::*;
    match r {
        Request::Platform { operation } => matches!(
            operation,
            Doctor(None)
                | Todo(TodoOps::Delete { .. } | TodoOps::Instruct { .. })
                | Spec(_)
                | Chat(ChatOps::Send { .. } | ChatOps::Mention { .. } | ChatOps::Fork { .. })
                | Agent(AgentOps::Skill(
                    SkillOps::Enable { .. } | SkillOps::Disable { .. }
                ))
                | Memory(MemoryOps::Save { .. } | MemoryOps::Update { .. })
        ),
        Request::ProjectCreate { .. }
        | Request::ProjectUpdate { .. }
        | Request::RequirementCreate { .. }
        | Request::RequirementUpdate { .. }
        | Request::TaskCreate { .. }
        | Request::TaskAction { .. }
        | Request::TaskConfigure { .. }
        | Request::SpecCreate { .. }
        | Request::AddAgent { .. }
        | Request::SetAgentEnabled { .. } => true,
        _ => false,
    }
}

impl View {
    pub fn new(options: Options, request: &Request, agent: Option<&AgentContext>) -> Result<Self> {
        let list = List::of(request);
        let paged = list.is_some_and(List::paged);
        let search = list == Some(List::Search);
        let unseen = matches!(
            request,
            Request::Platform {
                operation: Operation::Chat(ChatOps::History { unseen: true, .. })
            }
        );
        let brief = options
            .brief
            .unwrap_or(!unseen && (list.is_some() || default_brief(request)));
        ensure!(
            !options.count
                || (list.is_some()
                    && !search
                    && options.cursor.is_none()
                    && options.limit.is_none()),
            "count is incompatible with pagination or this command"
        );
        if let Some(group) = &options.group_by {
            ensure!(
                options.count && list.is_some_and(|l| l.groups().contains(&group.as_str())),
                "invalid group for this command"
            );
        }
        if let Some(limit) = options.limit {
            ensure!(
                (paged || search) && (1..=if search { 10 } else { 100 }).contains(&limit),
                "invalid limit"
            );
        }
        for (key, value) in &options.filters {
            ensure!(
                list.is_some_and(|l| l.filters().contains(&key.as_str()))
                    && !value.trim().is_empty(),
                "unsupported filter {key}"
            );
            let allowed: &[&str] = match key.as_str() {
                "enabled" => &["true", "false"],
                "status" => &["todo", "running", "done"],
                "role" => &["coding", "review"],
                "phase" => &[
                    "requirements",
                    "design",
                    "tasks",
                    "building",
                    "ready_verification",
                    "verifying",
                    "repairing",
                    "ready_complete",
                    "complete",
                ],
                "kind" => &["feature", "bugfix"],
                "state" => &[
                    "queued",
                    "dispatched",
                    "running",
                    "waiting_input",
                    "waiting_approval",
                    "completed",
                    "failed",
                    "cancelled",
                    "unspecified",
                ],
                _ => &[],
            };
            ensure!(
                allowed.is_empty() || allowed.contains(&value.as_str()),
                "invalid {key}: {value}"
            );
        }
        let mut view = Self {
            list,
            brief,
            options,
            scope: [0; 32],
            after: None,
            forward: unseen
                || matches!(
                    request,
                    Request::Platform {
                        operation: Operation::Chat(ChatOps::History { after: Some(_), .. })
                    }
                ),
        };
        if paged {
            // Include bound IDs when the caller omits an implicit requirement.
            let identity = agent.map(|a| {
                (
                    &a.agent_id,
                    &a.role,
                    &a.project_id,
                    &a.requirement_id,
                    &a.spec_id,
                    &a.task_id,
                    unseen.then_some(&a.run_id),
                )
            });
            view.scope = Sha256::digest(serde_json::to_vec(&(
                "v1",
                request,
                &view.options.filters,
                identity,
            ))?)
            .into();
        }
        if let Some(cursor) = &view.options.cursor {
            ensure!(paged, "cursor not supported");
            let invalid = || error("INVALID_CURSOR", "invalid cursor or query scope changed");
            let bytes = B64.decode(cursor).map_err(|_| invalid())?;
            let key =
                std::str::from_utf8(bytes.get(16..).ok_or_else(invalid)?).map_err(|_| invalid())?;
            if key.is_empty() || view.encode(key) != *cursor {
                return Err(invalid());
            }
            view.after = Some(key.into());
        }
        Ok(view)
    }
    fn encode(&self, key: &str) -> String {
        let checksum = Sha256::new()
            .chain_update(self.scope)
            .chain_update(key)
            .finalize();
        B64.encode([&checksum[..16], key.as_bytes()].concat())
    }
    pub fn limit(&self) -> usize {
        self.options
            .limit
            .unwrap_or(if self.list == Some(List::Search) {
                3
            } else {
                20
            })
    }
    pub fn after_position(&self) -> Result<i64> {
        Ok(self
            .after
            .as_deref()
            .map(str::parse)
            .transpose()?
            .unwrap_or_default())
    }
    pub fn before(&self) -> Result<i64> {
        Ok(self
            .after
            .as_deref()
            .map(str::parse)
            .transpose()?
            .unwrap_or(i64::MAX))
    }
    pub fn fetch_limit(&self) -> i64 {
        self.limit() as i64 + 1
    }
    pub fn grouping(&self) -> Option<&str> {
        self.options.group_by.as_deref()
    }
    // SQL-backed lists aggregate before fetching prompts, message bodies or run snapshots.
    pub fn counts(&self, rows: Vec<(String, i64)>) -> Value {
        let total: i64 = rows.iter().map(|(_, n)| *n).sum();
        if self.grouping().is_some() {
            json!({"total":total,"groups":rows.into_iter().collect::<BTreeMap<_,_>>()})
        } else {
            json!({"total":total})
        }
    }
    pub fn counting(&self) -> bool {
        self.options.count
    }
    pub fn filter(&self, key: &str) -> Option<&str> {
        self.options.filters.get(key).map(String::as_str)
    }
    // Select the visible window before serializing handoffs or computing pickup blockers.
    pub fn task_window<'a>(
        &self,
        tasks: impl Iterator<Item = &'a crate::workflow::QueueTask>,
    ) -> Vec<&'a crate::workflow::QueueTask> {
        let mut rows: Vec<_> = tasks
            .filter(|t| {
                self.after.as_ref().is_none_or(|key| t.id > *key)
                    && self
                        .filter("agent")
                        .is_none_or(|id| t.agent_id.as_deref() == Some(id))
                    && self
                        .filter("spec")
                        .is_none_or(|id| t.spec_id.as_deref() == Some(id))
                    && self.filter("role").is_none_or(|role| json!(t.role) == role)
                    && self
                        .filter("status")
                        .is_none_or(|status| json!(t.status) == status)
            })
            .collect();
        if !self.counting() {
            rows.sort_unstable_by_key(|t| &t.id);
            rows.truncate(self.limit() + 1);
        }
        rows
    }
    fn matches(&self, row: &Value) -> bool {
        self.options.filters.iter().all(|(k, v)| {
            let cell = &row[column(k)];
            cell.as_str() == Some(v.as_str()) || cell.as_bool().is_some_and(|b| b.to_string() == *v)
        })
    }
    fn page(&self, kind: List, mut data: Value) -> Result<Value> {
        if self.counting() && matches!(kind, List::Sessions | List::Messages | List::Runs) {
            return Ok(data);
        }
        let field = kind.field();
        let mut rows = match if kind == List::Agents {
            data.take()
        } else {
            data[field].take()
        } {
            Value::Array(rows) => rows,
            _ => anyhow::bail!("expected {field} list"),
        };
        if kind == List::Models && self.counting() {
            for row in &mut rows {
                summary(kind, row);
            }
        }
        if kind == List::Skills && self.brief {
            let mut names = BTreeMap::new();
            for row in &rows {
                *names.entry(row["name"].to_string()).or_insert(0usize) += 1;
            }
            for row in &mut rows {
                if names[&row["name"].to_string()] > 1 {
                    row["ambiguous"] = json!(true);
                }
            }
        }
        if !matches!(kind, List::Tasks | List::Status | List::Runs) {
            rows.retain(|r| self.matches(r));
        }
        if self.counting() {
            let mut result = json!({"total":rows.len()});
            if let Some(group) = &self.options.group_by {
                let mut counts = BTreeMap::new();
                for row in rows {
                    let name = match &row[column(group)] {
                        Value::Null => "(none)".into(),
                        Value::String(s) => s.clone(),
                        v => v.to_string(),
                    };
                    *counts.entry(name).or_insert(0usize) += 1;
                }
                result["groups"] = json!(counts);
            }
            return Ok(result);
        }
        if kind.paged() {
            let key = match kind {
                List::Status => "task_id",
                List::Skills | List::Memories => "path",
                List::Messages | List::Sessions | List::Runs => "_position",
                _ => "id",
            };
            // SQLite lists already use descending keyset queries with one extra row.
            if !matches!(
                kind,
                List::Tasks | List::Status | List::Runs | List::Messages | List::Sessions
            ) {
                rows.sort_unstable_by(|a, b| a[key].as_str().cmp(&b[key].as_str()));
                if let Some(after) = self.after.as_deref() {
                    rows.retain(|r| r[key].as_str().is_some_and(|id| id > after));
                }
            }
            let more = rows.len() > self.limit();
            rows.truncate(self.limit());
            let next = more.then(|| {
                let last = &rows.last().unwrap()[key];
                match last.as_str() {
                    Some(key) => self.encode(key),
                    None => self.encode(&last.to_string()),
                }
            });
            for r in &mut rows {
                r.as_object_mut().unwrap().remove("_position");
            }
            if kind == List::Messages && !self.forward {
                rows.reverse();
            }
            data["pagination"] = json!({"limit":self.limit(),"returned":rows.len(),"has_more":more,"next_cursor":next});
        }
        if kind == List::Skills {
            if self.brief {
                data.as_object_mut()
                    .unwrap()
                    .retain(|k, _| matches!(k.as_str(), "pagination" | "error"));
            } else {
                data["names"] = json!(rows.iter().map(|r| &r["name"]).collect::<Vec<_>>());
            }
        }
        if self.brief {
            for r in &mut rows {
                summary(kind, r)
            }
        }
        if kind == List::Agents {
            return Ok(Value::Array(rows));
        }
        data[field] = Value::Array(rows);
        Ok(data)
    }
    pub fn render(&self, response: Response) -> Result<Response> {
        let mut data = match response {
            Response::AgentMemoryMatches { mut result } => {
                if self.brief {
                    for hit in &mut result.hits {
                        hit.text = preview(&hit.text);
                    }
                }
                return Ok(Response::AgentMemoryMatches { result });
            }
            Response::Data { data } => data,
            Response::LocalAgents { agents } => json!(agents),
            Response::LocalAgent { agent } => json!(agent),
            other => return Ok(other),
        };
        if let Some(list) = self.list {
            data = self.page(list, data)?;
        } else if self.brief {
            detail(&mut data)
        }
        Ok(Response::Data { data })
    }
}

fn keep(row: &mut Value, fields: &[&str]) {
    if let Some(map) = row.as_object_mut() {
        map.retain(|k, _| fields.contains(&k.as_str()));
    }
}
pub(crate) fn preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut short: String = chars.by_ref().take(120).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}
fn summary(list: List, row: &mut Value) {
    match list {
        List::Projects => keep(row, &["id", "name"]),
        List::Requirements => keep(row, &["id", "title", "project_id", "project_name"]),
        List::Specs => keep(
            row,
            &[
                "id",
                "title",
                "kind",
                "project_id",
                "requirement_id",
                "phase",
                "paused",
                "pending_plan_changes",
                "ready_for_next_phase",
            ],
        ),
        List::Tasks => {
            if let Some(outcome) = row["result"]["outcome"].as_str() {
                row["outcome"] = json!(outcome);
            }
            if !row["error"].is_null() {
                row["has_error"] = json!(true);
            }
            keep(
                row,
                &[
                    "id",
                    "requirement_id",
                    "title",
                    "status",
                    "agent_id",
                    "role",
                    "spec_id",
                    "plan_id",
                    "paused",
                    "execution_state",
                    "outcome",
                    "has_error",
                    "superseded",
                ],
            );
        }
        List::Status => {
            if row["error"].is_string() {
                row["error"] = json!(preview(row["error"].as_str().unwrap()));
            }
        }
        List::Agents => keep(row, &["name", "provider", "enabled", "busy"]),
        List::Models => {
            if row["model"].is_null() {
                row["model"] = row["default_model"].take();
            }
            if row["effort"].is_null() {
                row["effort"] = row["default_effort"].take();
            }
            keep(row, &["name", "provider", "model", "effort"]);
        }
        List::Skills => {
            if row["ambiguous"] != true {
                keep(row, &["name", "enabled"]);
            }
        }
        List::Memories => keep(row, &["path"]),
        List::Runs => keep(
            row,
            &[
                "run_id",
                "agent_id",
                "session_id",
                "state",
                "created_at",
                "finished_at",
            ],
        ),
        List::Sessions => {
            row["title"] = json!(preview(row["prompt"].as_str().unwrap_or_default()));
            keep(row, &["id", "agent_id", "title", "created_at"]);
        }
        List::Messages => {
            row["content"] = json!(preview(row["content"].as_str().unwrap_or_default()));
            keep(
                row,
                &[
                    "id",
                    "sequence",
                    "agent_id",
                    "kind",
                    "created_at",
                    "content",
                    "run_id",
                    "reply_to",
                ],
            );
        }
        List::Search => {}
    }
}
fn detail(data: &mut Value) {
    if !data.is_object() {
        return;
    }
    for (field, kind) in [
        ("project", List::Projects),
        ("requirement", List::Requirements),
        ("spec", List::Specs),
        ("task", List::Tasks),
        ("run", List::Runs),
    ] {
        if data[field].is_object() {
            summary(kind, &mut data[field]);
        }
    }
    if data["provider"].is_string() && data["enabled"].is_boolean() && data.get("issues").is_none()
    {
        summary(List::Agents, data);
    }
    if let Some(plan) = data.get_mut("plan") {
        if let Some(tasks) = plan["tasks"].as_array_mut() {
            for task in tasks {
                keep(task, &["id", "title", "acceptance_ids"]);
            }
        }
        if let Some(criteria) = plan["criteria"].as_array_mut() {
            for item in criteria {
                keep(item, &["id"]);
            }
        }
    }
    if let Some(changes) = data.get_mut("changes").filter(|v| v.is_object()) {
        let mut counts = BTreeMap::new();
        if let Some(tasks) = changes["tasks"].as_array_mut() {
            for task in tasks {
                *counts
                    .entry(task["kind"].as_str().unwrap_or_default().to_owned())
                    .or_insert(0usize) += 1;
                keep(task, &["id", "title", "kind", "status", "followup"]);
            }
        }
        changes["counts"] = json!(counts);
        if let Some(criteria) = changes["criteria"].as_array_mut() {
            for item in criteria {
                keep(item, &["id"]);
            }
        }
        changes.as_object_mut().unwrap().remove("token");
    }
    if let Some(handoffs) = data.get_mut("handoffs").and_then(Value::as_array_mut) {
        for h in handoffs {
            keep(h, &["file", "kind"]);
        }
        keep(&mut data["result"], &["outcome"]);
    }
    if let Some(text) = data["content"].as_str().map(str::to_owned) {
        data["content"] = json!(preview(&text));
        data["truncated"] = json!(text.chars().count() > 120);
    }
    if let Some(rows) = data.get_mut("runs").and_then(Value::as_array_mut) {
        for row in rows {
            summary(List::Runs, &mut row["run"]);
            keep(row, &["run"]);
        }
    }
    if let Some(rows) = data.get_mut("sessions").and_then(Value::as_array_mut) {
        for row in rows {
            summary(List::Sessions, row);
        }
    }
    if data["run"].is_object() {
        keep(data, &["run", "fork"]);
    }
    if data["daemon"].is_string() {
        let agents = data["agents"].as_array_mut().unwrap();
        agents.retain(|a| a["issues"].as_array().is_some_and(|v| !v.is_empty()));
        let count = agents
            .iter()
            .map(|a| a["issues"].as_array().map_or(0, Vec::len))
            .sum::<usize>()
            + data["projects_missing_directory"]
                .as_array()
                .map_or(0, Vec::len)
            + usize::from(data["memory"]["healthy"] == false);
        data["healthy"] = json!(count == 0);
        data["issue_count"] = json!(count);
        keep(
            data,
            &[
                "daemon",
                "healthy",
                "issue_count",
                "agents",
                "projects_missing_directory",
                "memory",
            ],
        );
    }
    if data["entries"].is_array() && data["source_path"].is_string() {
        keep(data, &["names", "error", "rein_spec_installed"]);
    }
}
