use serde_json::{Value, json};
use std::{
    io::Write,
    net::TcpStream,
    os::unix::fs::PermissionsExt,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;
struct Harness(TempDir);
impl Harness {
    fn sql(&self, statement: &str) {
        use sqlx::Connection;
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut connection = sqlx::SqliteConnection::connect_with(
                &sqlx::sqlite::SqliteConnectOptions::new()
                    .filename(self.0.path().join("reind.sqlite")),
            )
            .await
            .unwrap();
            sqlx::query(statement)
                .execute(&mut connection)
                .await
                .unwrap();
            connection.close().await.unwrap();
        });
    }
    fn workflow_agent(&self, provider: &str, name: &str) {
        self.add_native(provider, name);
        let path = self.0.path().join("agents").join(format!("{name}.json"));
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["executable"] = json!(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/workflow_agent.py")
        );
        std::fs::write(path, serde_json::to_vec(&config).unwrap()).unwrap();
    }
    fn workflow(&self) -> Value {
        let mut view = self.api("GET", "/api/specs", Value::Null);
        let tasks = self.api("GET", "/api/tasks?include_superseded=true", Value::Null);
        for (key, field) in [
            ("ready_spec_ids", "ready_for_next_phase"),
            ("pending_spec_plan_ids", "pending_plan_changes"),
        ] {
            view[key] = view["specs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|v| v[field] == true)
                .map(|v| v["id"].clone())
                .collect();
        }
        view.as_object_mut()
            .unwrap()
            .extend(tasks.as_object().unwrap().clone());
        view
    }
    fn requirement(&self, project: Uuid, title: &str) -> Uuid {
        let saved = self.api(
            "POST",
            "/api/requirements",
            json!({"project_id":project,"title":title}),
        );
        saved["requirement"]["id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }
    fn group_post(&self, requirement: Uuid, text: &str, agent: Option<&str>) -> Value {
        let mut parts = vec![json!({"type":"text","text":text})];
        if let Some(agent) = agent {
            parts.insert(0, json!({"type":"mention","agent_id":agent}));
        }
        self.api(
            "POST",
            &format!("/api/requirements/{requirement}/chat"),
            json!({"request_id":Uuid::new_v4(),"parts":parts}),
        )
    }
    fn group_reply(&self, requirement: Uuid, message: &Value) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let group = self.api(
                "GET",
                &format!("/api/requirements/{requirement}/chat"),
                Value::Null,
            );
            if let Some(reply) = group["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|reply| reply["reply_to"] == message["message_id"])
            {
                assert_eq!(reply["kind"], "assistant", "{reply}");
                return reply["record"]["run"].clone();
            }
            assert!(
                Instant::now() < deadline,
                "waiting for group reply: {group}"
            );
            thread::sleep(Duration::from_millis(50));
        }
    }
    fn wait_workflow(&self, predicate: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let state = self.workflow();
            if predicate(&state) {
                return state;
            }
            assert!(Instant::now() < deadline, "workflow timeout: {state}");
            thread::sleep(Duration::from_millis(80));
        }
    }
    fn set_spec_phase(&self, id: &str, phase: &str) {
        let (action, name) = match phase {
            "design" => ("approve", "requirements.md"),
            "tasks" => ("approve", "design.md"),
            "building" => ("build", "tasks.md"),
            _ => panic!("unexpected test phase"),
        };
        let doc: Value =
            serde_json::from_str(&self.ok(&["spec", "document", "get", id, name, "--json"]))
                .unwrap();
        self.ok(&[
            "spec",
            action,
            id,
            "--revision",
            doc["revision"].as_str().unwrap(),
        ]);
        self.wait_workflow(|state| {
            state["specs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|spec| spec["id"] == id && spec["phase"] == phase)
        });
    }
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_rein"))
            .args(args)
            .env("HOME", self.0.path())
            .env("REIND_HOME", self.0.path())
            .env("REIND_HTTP_ADDR", "127.0.0.1:0")
            .env_remove("CODEX_HOME")
            .env_remove("PI_CODING_AGENT_DIR")
            .env(
                "A2ALINKER_TEST_TRACE",
                self.0.path().join("agent-trace.jsonl"),
            )
            .env("A2ALINKER_TEST_CHILD_PID", self.0.path().join("tool.pid"))
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }
    fn url(&self) -> String {
        let endpoint: rein::Endpoint = serde_json::from_slice(
            &std::fs::read(self.0.path().join(rein::ENDPOINT_FILE)).unwrap(),
        )
        .unwrap();
        format!("http://{}", endpoint.address)
    }
    fn token_context(&self, value: Option<&str>) -> (u16, Value) {
        self.token_http("GET", "/api/context", value, Value::Null)
    }
    fn token_http(
        &self,
        method: &str,
        path: &str,
        value: Option<&str>,
        body: Value,
    ) -> (u16, Value) {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let mut request = reqwest::Client::new()
                .request(method.parse().unwrap(), format!("{}{path}", self.url()));
            if let Some(value) = value {
                request = request.header("authorization", value);
            }
            if !body.is_null() {
                request = request.json(&body);
            }
            let response = request.send().await.unwrap();
            (response.status().as_u16(), response.json().await.unwrap())
        })
    }
    fn http(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let url = format!("{}{path}", self.url());
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let client = reqwest::Client::new();
            let mut request = client
                .request(method.parse().unwrap(), url)
                .timeout(Duration::from_secs(30));
            if !body.is_null() {
                request = request.json(&body);
            }
            let response = request.send().await.unwrap();
            let status = response.status().as_u16();
            let text = response.text().await.unwrap();
            (
                status,
                serde_json::from_str(&text).unwrap_or_else(|_| json!({"text":text})),
            )
        })
    }
    fn api(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, body) = self.http(method, path, body);
        assert!(status < 300, "{path}: {status} {body}");
        body
    }
    fn add_native(&self, provider: &str, name: &str) {
        let directory = self.0.path().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let config = self.0.path().join("native-config");
        std::fs::create_dir_all(&config).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../a2alinker/crates/a2alinker/tests/fixtures/fake_agent.py");
        self.ok(&[
            "agent",
            "add",
            provider,
            name,
            "--directory",
            directory.to_str().unwrap(),
            "--executable",
            fixture.to_str().unwrap(),
            "--native-config",
            config.to_str().unwrap(),
        ]);
        let saved: Value = serde_json::from_str(&self.ok(&["agent", "inspect", name])).unwrap();
        assert_eq!(saved["enabled"], false);
        self.ok(&["agent", "up", name]);
    }
    fn start(&self, name: &str, prompt: &str, session: Option<&str>) -> Value {
        self.api("POST","/api/runs",json!({"agent_id":name,"prompt":prompt,"session_id":session,"request_id":Uuid::new_v4()}))["run"].clone()
    }
    fn get(&self, run: &Value) -> Value {
        self.api(
            "GET",
            &format!("/api/runs/{}", run["run_id"].as_str().unwrap()),
            Value::Null,
        )
    }
    fn wait(&self, run: &Value, states: &[&str]) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let record = self.get(run);
            if states.contains(&record["run"]["state"].as_str().unwrap()) {
                return record;
            }
            assert!(
                Instant::now() < deadline,
                "waiting for {states:?}: {record}"
            );
            thread::sleep(Duration::from_millis(30));
        }
    }
    fn control(&self, run: &Value, kind: &str, extra: Value) -> (u16, Value) {
        let mut body = json!({"attempt_id":run["attempt_id"],"command_id":Uuid::new_v4()});
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.http(
            "POST",
            &format!("/api/runs/{}/{kind}", run["run_id"].as_str().unwrap()),
            body,
        )
    }
    fn processes_stopped(&self) {
        let trace = std::fs::read_to_string(self.0.path().join("agent-trace.jsonl")).unwrap();
        let mut pids: std::collections::HashSet<u64> = trace
            .lines()
            .map(|s| {
                serde_json::from_str::<Value>(s).unwrap()["pid"]
                    .as_u64()
                    .unwrap()
            })
            .collect();
        if let Ok(pid) = std::fs::read_to_string(self.0.path().join("tool.pid")) {
            pids.insert(pid.parse().unwrap());
        }
        for pid in pids {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let status = Command::new("ps")
                    .args(["-p", &pid.to_string(), "-o", "stat="])
                    .output()
                    .unwrap();
                let status = String::from_utf8(status.stdout).unwrap();
                if status.trim().is_empty() || status.trim().starts_with('Z') {
                    break;
                }
                assert!(Instant::now() < deadline, "process {pid} remains: {status}");
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}
impl Drop for Harness {
    fn drop(&mut self) {
        let _ = self.run(&["daemon", "stop"]);
    }
}

fn project_fields(mut project: Value) -> Value {
    project.as_object_mut().unwrap().remove("requirements");
    project
}

fn planned_spec(h: &Harness) -> (String, std::path::PathBuf) {
    let project = Uuid::new_v4();
    h.api("POST","/api/projects",json!({"previous":null,"project":{"id":project,"name":"Runtime project","description":"","directories":[h.0.path()],"preferred_directory":h.0.path()}}));
    let requirement = h.requirement(project, "Runtime requirement");
    let spec=h.api("POST","/api/specs",json!({"requirement_id":requirement,"title":"Spec runtime","description":"Sequential implementation and acceptance"}))["spec"].clone();
    let id = spec["id"].as_str().unwrap().to_string();
    let directory =
        h.0.path()
            .join("specs")
            .join(spec["directory"].as_str().unwrap());
    assert_eq!(
        spec["directory"]
            .as_str()
            .unwrap()
            .split('-')
            .next()
            .unwrap()
            .len(),
        12
    );
    for (file, content) in [
        (
            "requirements.md",
            "# Requirements\n\n## Acceptance Criteria\n- AC-01: First behaviour passes\n- AC-02: Second behaviour passes\n",
        ),
        ("design.md", "# Design\nTechnical constraints"),
        (
            "tasks.md",
            "- [ ] T-01 First coding task\n  Implement behaviour one\n  Acceptance: AC-01\n- [ ] T-02 Second coding task\n  Implement behaviour two\n  Acceptance: AC-02\n",
        ),
    ] {
        h.api(
            "POST",
            &format!("/api/artifacts/{id}/{file}"),
            json!({"content":content}),
        );
    }
    h.set_spec_phase(&id, "design");
    h.set_spec_phase(&id, "tasks");
    (id, directory)
}

#[test]
fn native_workspace_defaults_to_type_directory_and_projects_use_their_preferred_directory() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let executable =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workflow_agent.py");
    for provider in ["codex", "pi"] {
        h.ok(&[
            "agent",
            "add",
            provider,
            provider,
            "--executable",
            executable.to_str().unwrap(),
        ]);
        h.ok(&["agent", "up", provider]);
        let agent: Value = serde_json::from_str(&h.ok(&["agent", "inspect", provider])).unwrap();
        assert!(agent["directory"].is_null());
        let run = h.start(provider, "normal", None);
        assert_eq!(
            run["working_directory"],
            json!(
                h.0.path()
                    .join("agents")
                    .join(provider)
                    .canonicalize()
                    .unwrap()
            )
        );
        h.wait(&run, &["completed"]);
    }

    let first = h.0.path().join("first");
    let preferred = h.0.path().join("preferred");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&preferred).unwrap();
    let mut pi: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "pi"])).unwrap();
    pi["directory"] = json!(first);
    h.api("PUT", "/api/agents/pi", pi);
    let standalone = h.start("pi", "normal", None);
    assert_eq!(
        standalone["working_directory"],
        json!(first.canonicalize().unwrap())
    );
    h.wait(&standalone, &["completed"]);
    let mut codex: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "codex"])).unwrap();
    codex["permissions"] = json!("approve_for_me");
    h.api("PUT", "/api/agents/codex", codex);
    let native_root = h.0.path().join("configured-codex-root");
    std::fs::create_dir(&native_root).unwrap();
    let native_root = native_root.canonicalize().unwrap();
    std::fs::write(
        preferred.join(".fixture-codex-config.json"),
        json!({
            "developer_instructions":"Keep the native developer instructions.",
            "sandbox_workspace_write":{"writable_roots":[native_root]}
        })
        .to_string(),
    )
    .unwrap();
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"previous":null,"project":{
            "id":project,"name":"Two workspaces","directories":[first,preferred],
            "preferred_directory":preferred,
            "custom_instructions":"Use the project glossary.\nReport test results."
        }}),
    );
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"codex","coding_agents":["pi"],"automatic":false}),
    );
    let requirement = h.requirement(project, "Workspace test");
    h.group_post(requirement, "添加任务：验证工作目录", None);
    let post = h.group_post(requirement, "讨论工作目录。", Some("codex"));
    let chat = h.group_reply(requirement, &post);
    let expected = json!(preferred.canonicalize().unwrap());
    assert_eq!(chat["working_directory"], expected);
    h.wait(&chat, &["completed"]);

    let workflow = h.workflow();
    let task = workflow["tasks"][0]["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{task}/action"),
        json!({"action":"start"}),
    );
    let done = h.wait_workflow(|state| state["tasks"][0]["status"] == "done");
    let run_id = done["tasks"][0]["last_run_id"].as_str().unwrap();
    assert_eq!(
        h.api("GET", &format!("/api/runs/{run_id}"), Value::Null)["run"]["working_directory"],
        expected
    );
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let entries: Vec<Value> = trace
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect();
    let first = first.canonicalize().unwrap();
    let codex = entries
        .iter()
        .find_map(|entry| {
            let request = &entry["request"];
            (request["method"] == "thread/start" && request["params"]["cwd"] == expected)
                .then_some(&request["params"])
        })
        .unwrap();
    assert_eq!(codex["sandbox"], "workspace-write");
    assert_eq!(codex["approvalPolicy"], "on-request");
    assert_eq!(codex["approvalsReviewer"], "auto_review");
    assert_eq!(
        codex["config"]["sandbox_workspace_write.writable_roots"],
        json!([native_root, first])
    );
    assert!(codex["developerInstructions"].as_str().unwrap().starts_with(
        "Keep the native developer instructions.\n\n## Project custom instructions\nUse the project glossary.\nReport test results."
    ));
    assert!(entries.iter().any(|entry| {
        entry["startup"]["reinSessionInstructions"]
            .as_str()
            .is_some_and(|text| text.contains("Use the project glossary.\nReport test results."))
    }));
    for expected_start in ["You are codex, an addressed Agent", "REIN TASK RUNTIME"] {
        assert!(entries.iter().any(|entry| {
            let request = &entry["request"];
            let text = match request["method"].as_str() {
                Some("turn/start") => request["params"]["input"][0]["text"].as_str(),
                _ => request["message"].as_str(),
            };
            text.is_some_and(|text| {
                text.starts_with("Additional project directories (absolute paths): ")
                    && text.contains(first.to_str().unwrap())
                    && text.contains(&format!("\n\n{expected_start}"))
                    && !text.contains("Use the project glossary.")
            })
        }));
    }
}

#[test]
fn native_chat_forks_resume_at_the_anchor_for_both_providers() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for provider in ["codex", "pi"] {
        h.workflow_agent(provider, provider);
        let first = h.start(provider, "source prompt", None);
        h.wait(&first, &["completed"]);
        let session = first["session_id"].as_str().unwrap();
        let later = h.start(provider, "later main message", Some(session));
        h.wait(&later, &["completed"]);
        let source = first["run_id"].as_str().unwrap();
        if provider == "codex" {
            h.sql(&format!("UPDATE local_runs SET snapshot=json_remove(snapshot,'$.working_directory') WHERE id='{source}'"));
        }
        let submit = format!("/api/runs/{source}/fork");
        let list = format!("/api/sessions/{session}/forks");
        let context = h.api(
            "GET",
            &format!("/api/runs/{source}/fork-context"),
            Value::Null,
        );
        assert_eq!(context["runs"].as_array().unwrap().len(), 1);
        assert_eq!(context["runs"][0]["run"]["run_id"], first["run_id"]);
        assert_eq!(h.api("GET", &list, Value::Null), json!([]));
        assert_eq!(
            h.http(
                "POST",
                &submit,
                json!({"prompt":" ","request_id":Uuid::new_v4()})
            )
            .0,
            400
        );
        assert_eq!(h.api("GET", &list, Value::Null), json!([]));
        let prompt = json!({"prompt":"first fork prompt","request_id":Uuid::new_v4()});
        let created = h.api("POST", &submit, prompt.clone());
        let id = created["fork"]["id"].as_str().unwrap();
        let new_run = &created["run"];
        assert_ne!(id, session);
        assert_eq!(created["fork"]["title"], "first fork prompt");
        let retry: Value = serde_json::from_str(&h.ok(&[
            "chat",
            "fork",
            source,
            "--text",
            "first fork prompt",
            "--request-id",
            prompt["request_id"].as_str().unwrap(),
            "--json",
        ]))
        .unwrap();
        assert_eq!(retry["fork"]["id"], id);
        assert_eq!(retry["run"]["run_id"], new_run["run_id"]);
        let completed = h.wait(new_run, &["completed"]);
        assert!(
            completed["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["event"]["complete"] == true
                    && event["event"]["text"] == "Hello 2")
        );
        let latest = h.start(provider, "main keeps going", Some(session));
        let completed = h.wait(&latest, &["completed"]);
        assert!(
            completed["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["event"]["complete"] == true
                    && event["event"]["text"] == "Hello 3")
        );
        assert_eq!(new_run["working_directory"], first["working_directory"]);
        h.ok(&["daemon", "restart"]);
        let forks = h.api("GET", &list, Value::Null);
        assert_eq!(forks[0]["title"], "first fork prompt");
        assert_eq!(forks[0]["message_count"], 2);
        let history = h.api(
            "GET",
            &format!("/api/agents/{provider}/history"),
            Value::Null,
        );
        assert!(
            history["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["id"] != id)
        );
        h.api("DELETE", &format!("/api/chat-forks/{id}"), Value::Null);
        assert_eq!(
            h.http(
                "POST",
                "/api/runs",
                json!({"agent_id":provider,
            "session_id":id,"prompt":"old ID","request_id":Uuid::new_v4()})
            )
            .0,
            400
        );
        let recreated = h.api(
            "POST",
            &submit,
            json!({"prompt":"new fork","request_id":Uuid::new_v4()}),
        );
        assert_ne!(recreated["fork"]["id"], id);
        h.wait(&recreated["run"], &["completed"]);
    }
}

#[test]
fn project_and_agent_instructions_are_frozen_for_native_session_resume() {
    for provider in ["pi", "codex"] {
        let h = Harness::new();
        h.ok(&["daemon", "start"]);
        h.workflow_agent(provider, provider);
        let mut agent: Value =
            serde_json::from_str(&h.ok(&["agent", "inspect", provider])).unwrap();
        agent["personalization"] = json!("Agent preference A.");
        h.api("PUT", &format!("/api/agents/{provider}"), agent.clone());

        let pid = Uuid::new_v4();
        let mut project = h.api(
            "POST",
            "/api/projects",
            json!({"project":{
                "id":pid,"name":"Session instructions","directories":[h.0.path()],
                "custom_instructions":"Project rules A.",

            }}),
        )["project"]
            .clone();
        h.api(
            "POST",
            "/api/agents/roles",
            json!({"main_agent":provider,"automatic":false}),
        );
        project = project_fields(project);
        let requirement = h.requirement(pid, "First session");
        let other_requirement = h.requirement(pid, "Second session");
        let chat = |requirement: Uuid| {
            let message = h.group_post(requirement, "Continue the discussion.", Some(provider));
            let run = h.group_reply(requirement, &message);
            assert!(
                !h.get(&run)["prompt"]
                    .as_str()
                    .unwrap()
                    .contains("Project rules")
            );
            run
        };
        let first = chat(requirement);
        let session = first["session_id"].as_str().unwrap();
        let previous = project.clone();
        project["custom_instructions"] = json!("Project rules B.");
        h.api(
            "POST",
            "/api/projects",
            json!({"project":project,"previous":previous}),
        );
        agent["personalization"] = json!("Agent preference B.");
        h.api("PUT", &format!("/api/agents/{provider}"), agent);
        h.ok(&["daemon", "restart"]);

        assert_eq!(chat(requirement)["session_id"], session);
        assert_ne!(chat(other_requirement)["session_id"], session);
        let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
        let inputs: Vec<String> = trace
            .lines()
            .filter_map(|line| {
                let entry: Value = serde_json::from_str(line).unwrap();
                let instructions = if provider == "pi" {
                    &entry["startup"]["reinSessionInstructions"]
                } else {
                    &entry["request"]["params"]["developerInstructions"]
                };
                instructions.as_str().map(str::to_owned)
            })
            .collect();
        assert_eq!(inputs.len(), 3, "{inputs:?}");
        assert_eq!(inputs[0], inputs[1]);
        assert!(
            inputs[0].contains("Project rules A.") && inputs[0].contains("Agent preference A.")
        );
        assert!(
            inputs[2].contains("Project rules B.") && inputs[2].contains("Agent preference B.")
        );
        h.sql(&format!(
            "UPDATE local_sessions SET blocked=1 WHERE id='{session}'"
        ));
        assert_eq!(chat(requirement)["session_id"], session);
    }
}

#[test]
fn a_task_waits_when_its_extra_directory_overlaps_an_active_workspace() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let main = h.0.path().join("main");
    let shared = h.0.path().join("shared");
    let nested = shared.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::create_dir(&main).unwrap();
    h.workflow_agent("pi", "holder");
    h.workflow_agent("codex", "coder");
    let mut holder: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "holder"])).unwrap();
    holder["directory"] = json!(nested);
    h.api("PUT", "/api/agents/holder", holder);
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coder","coding_agents":["coder"],"automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api("POST","/api/projects",json!({"project":{"id":project,"name":"Overlapping workspaces","directories":[main,shared]}}));
    let requirement = h.requirement(project, "Workspace test");
    let active = h.start("holder", "slow", None);
    h.wait(&active, &["running"]);
    let group = h.group_post(requirement, "Discuss this project.", Some("coder"));
    let queued = h.api(
        "GET",
        &format!("/api/requirements/{requirement}/chat"),
        Value::Null,
    );
    assert!(queued["executions"][0]["record"].is_null());
    let task = h.api("POST", "/api/tasks", json!({
        "requirement_id":requirement,"title":"Multi-directory task","description":"Use both directories.","role":"coding"
    }))["task"].clone();
    h.api(
        "POST",
        &format!("/api/tasks/{}/action", task["id"].as_str().unwrap()),
        json!({"action":"start"}),
    );
    assert!(h.workflow()["tasks"][0]["run_id"].is_null());
    let explanation: Value =
        serde_json::from_str(&h.ok(&["todo", "explain", task["id"].as_str().unwrap(), "--json"]))
            .unwrap();
    assert_eq!(explanation["blocked_reason"], "DIRECTORY_BUSY");
    assert_eq!(h.control(&active, "cancel", json!({})).0, 200);
    h.wait(&active, &["cancelled"]);
    let done = h.wait_workflow(|state| state["tasks"][0]["status"] == "done");
    assert!(done["tasks"][0]["last_run_id"].is_string());
    h.group_reply(requirement, &group);
}

#[test]
fn native_agents_import_and_share_type_config_with_per_agent_model_and_effort() {
    use sha2::{Digest, Sha256};

    let h = Harness::new();
    let original_dir = h.0.path().join("native-config");
    std::fs::create_dir(&original_dir).unwrap();
    let original = "model = \"fixture-default\"\nnotify = [\"desktop\"]\n[mcp_servers.desktop]\ncommand = \"open\"\n";
    std::fs::write(original_dir.join("config.toml"), original).unwrap();
    std::fs::write(
        original_dir.join("settings.json"),
        r#"{"defaultModel":"pi-default","defaultProvider":"fixture","defaultThinkingLevel":"medium","theme":"dark","packages":["desktop"]}"#,
    )
    .unwrap();
    std::fs::write(
        original_dir.join("models.json"),
        r#"{"providers":{"fixture":{"models":[]}}}"#,
    )
    .unwrap();
    std::fs::write(original_dir.join("auth.json"), "{}").unwrap();
    let native_codex = h.0.path().join(".codex");
    std::fs::create_dir(&native_codex).unwrap();
    std::fs::write(
        native_codex.join("config.toml"),
        "model = \"native-default\"\n",
    )
    .unwrap();
    h.ok(&["daemon", "start"]);
    h.add_native("codex", "fast");
    h.add_native("codex", "deep");
    h.add_native("codex", "unrestricted");
    h.add_native("pi", "helper");
    let default = h.api("GET", "/api/agent-types/codex", Value::Null);
    assert_eq!(default["independent"], false);
    assert_eq!(default["files"], json!([]));
    assert_eq!(default["defaults"]["model"], "native-default");
    assert!(!h.0.path().join("agents/codex/config.toml").exists());
    let default_run = h.start("deep", "normal", None);
    let default_record = h.wait(&default_run, &["completed"]);
    let default_session = default_run["session_id"].as_str().unwrap();
    let files = h.api(
        "PUT",
        "/api/agent-types/codex/config-mode",
        json!({"independent":true}),
    );
    assert_eq!(files["independent"], true);
    let continued = h.start("deep", "normal", Some(default_session));
    let continued = h.wait(&continued, &["completed"]);
    assert_eq!(
        continued["run"]["native_session_id"],
        default_record["run"]["native_session_id"]
    );
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let starts: Vec<Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|entry: &Value| entry["startup"].is_object())
        .collect();
    assert_eq!(starts.len(), 2);
    for entry in starts {
        assert_eq!(
            entry["startup"]["configHome"],
            native_codex.to_str().unwrap()
        );
    }
    let imported = files["files"][0]["content"].as_str().unwrap();
    assert!(imported.contains("fixture-default"));
    assert!(!imported.contains("desktop"));
    let endpoint = "/api/agent-types/codex/config.toml";
    for (previous, content) in [(imported, "invalid ["), ("stale", "")] {
        assert_eq!(
            h.http(
                "PUT",
                endpoint,
                json!({ "previous":previous,"content":content })
            )
            .0,
            400
        );
    }
    let changed = "model = \"shared-edited\"\nmodel_reasoning_effort = \"medium\"\nsandbox_mode = \"read-only\"\napproval_policy = \"never\"\n";
    let saved = h.api(
        "PUT",
        endpoint,
        json!({ "previous":imported,"content":changed }),
    );
    assert_eq!(saved["defaults"]["model"], "shared-edited");
    assert_eq!(saved["defaults"]["reasoning_effort"], "medium");
    assert_eq!(saved["defaults"]["permissions"], "full_access");
    assert_eq!(
        h.api("GET", "/api/agent-types/codex/defaults", Value::Null),
        saved["defaults"]
    );
    assert_eq!(
        h.api("GET", "/api/agent-types/codex", Value::Null)["files"][0]["content"],
        changed
    );
    assert_eq!(
        std::fs::read_to_string(original_dir.join("config.toml")).unwrap(),
        original
    );
    assert_eq!(
        h.api("GET", "/api/agent-types/pi", Value::Null)["independent"],
        false
    );
    let pi = h.api(
        "PUT",
        "/api/agent-types/pi/config-mode",
        json!({"independent":true}),
    );
    assert_eq!(
        serde_json::from_str::<Value>(pi["files"][1]["content"].as_str().unwrap()).unwrap(),
        json!({"defaultModel":"pi-default","defaultProvider":"fixture","defaultThinkingLevel":"medium"})
    );
    assert_eq!(
        pi["defaults"],
        json!({"model":"pi-default","model_provider":"fixture","reasoning_effort":"medium","permissions":"full_access"})
    );
    assert!(
        pi["files"][0]["content"]
            .as_str()
            .unwrap()
            .contains("fixture")
    );
    assert!(!h.0.path().join("agents/pi/auth.json").exists());
    let prior = h.start("deep", "normal", None);
    let prior_native_id = h.wait(&prior, &["completed"])["run"]["native_session_id"].clone();
    let prior_session = prior["session_id"].as_str().unwrap();
    let previous = h.ok(&["agent", "inspect", "deep"]);
    let previous: rein::agents::AgentConfig = serde_json::from_str(&previous).unwrap();
    let base_hash = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&previous).unwrap())
    );
    let old_hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&json!([base_hash, h.0.path().join("agents/codex")])).unwrap()
        )
    );
    h.sql(&format!(
        "UPDATE local_sessions SET config_hash='{old_hash}' WHERE id='{prior_session}'"
    ));
    assert_eq!(
        h.http(
            "PUT",
            "/api/agent-types/pi/permissions",
            json!({"permissions":"approve_for_me"})
        )
        .0,
        400
    );
    h.api(
        "PUT",
        "/api/agent-types/codex/permissions",
        json!({"permissions":"approve_for_me"}),
    );
    h.ok(&["daemon", "restart"]);
    assert_eq!(
        h.api("GET", "/api/agent-types/codex/defaults", Value::Null)["permissions"],
        "approve_for_me"
    );
    for (name, model, effort, permissions, sandbox, approval, reviewer) in [
        (
            "fast",
            "fixture-fast",
            "low",
            Some("workspace_write"),
            "workspace-write",
            "on-request",
            "user",
        ),
        (
            "deep",
            "fixture-deep",
            "high",
            None,
            "workspace-write",
            "on-request",
            "auto_review",
        ),
        (
            "unrestricted",
            "fixture-full",
            "high",
            Some("full_access"),
            "danger-full-access",
            "never",
            "user",
        ),
        ("helper", "pi-model", "medium", None, "", "", ""),
    ] {
        let mut config: Value = serde_json::from_str(&h.ok(&["agent", "inspect", name])).unwrap();
        config["model"] = json!(model);
        config["reasoning_effort"] = json!(effort);
        config["permissions"] = json!(permissions);
        let saved = h.api("PUT", &format!("/api/agents/{name}"), config);
        assert_eq!(
            saved["agent"].get("permissions"),
            permissions.map(|p| json!(p)).as_ref()
        );
        let session = (name == "deep").then_some(prior_session);
        let run = h.start(name, "normal", session);
        let finished = h.wait(&run, &["completed", "failed"]);
        assert_eq!(finished["run"]["state"], "completed", "{finished}");
        if session.is_some() {
            assert_eq!(finished["run"]["native_session_id"], prior_native_id);
        }
        let trace: Vec<Value> = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let last = &trace
            .iter()
            .rev()
            .find(|entry| entry["startup"].is_object())
            .unwrap()["startup"];
        let provider = if name == "helper" { "pi" } else { "codex" };
        assert_eq!(
            std::path::Path::new(last["configHome"].as_str().unwrap())
                .canonicalize()
                .unwrap(),
            h.0.path()
                .join("agents")
                .join(provider)
                .canonicalize()
                .unwrap()
        );
        let args = last["args"].as_array().unwrap();
        if provider == "codex" {
            assert!(args.contains(&json!(format!("model_reasoning_effort=\"{effort}\""))));
            let method = if session.is_some() {
                "thread/resume"
            } else {
                "thread/start"
            };
            let params = &trace
                .iter()
                .rev()
                .find(|entry| entry["request"]["method"] == method)
                .unwrap()["request"]["params"];
            assert_eq!(params["model"], model);
            assert_eq!(params["sandbox"], sandbox);
            assert_eq!(params["approvalPolicy"], approval);
            assert_eq!(params["approvalsReviewer"], reviewer);
        } else {
            assert!(
                args.windows(2)
                    .any(|pair| pair == [json!("--model"), json!(model)])
            );
            assert!(
                args.windows(2)
                    .any(|pair| pair == [json!("--thinking"), json!(effort)])
            );
        }
    }
    let disabled = h.api(
        "PUT",
        "/api/agent-types/codex/config-mode",
        json!({"independent":false}),
    );
    assert_eq!(disabled["files"], json!([]));
    assert_eq!(disabled["independent"], false);
    assert_eq!(disabled["defaults"]["model"], default["defaults"]["model"]);
    assert_eq!(disabled["defaults"]["permissions"], "approve_for_me");
    assert_eq!(
        h.http("PUT", endpoint, json!({"previous":changed,"content":""}))
            .0,
        400
    );
    let continued = h.start("deep", "normal", Some(prior_session));
    assert_eq!(
        h.wait(&continued, &["completed"])["run"]["native_session_id"],
        prior_native_id
    );
    let restored = h.api(
        "PUT",
        "/api/agent-types/codex/config-mode",
        json!({"independent":true}),
    );
    assert_eq!(restored["files"][0]["content"], changed);
    h.api(
        "PUT",
        "/api/agents/deep",
        json!({"name":"deep","provider":"pi"}),
    );
    let (status, error) = h.http(
        "POST", "/api/runs",
        json!({"agent_id":"deep","prompt":"continue","session_id":prior_session,"request_id":Uuid::new_v4()}),
    );
    assert_eq!(status, 400);
    assert!(error.to_string().contains("different execution backend"));
}

#[test]
fn agents_default_to_rein_skills_and_can_opt_into_native_compatibility() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let platform_manifest = h.0.path().join("skills/rein-platform/SKILL.md");
    assert!(platform_manifest.is_file());
    for provider in ["codex", "pi"] {
        h.workflow_agent(provider, provider);
        h.api(
            "PUT",
            &format!("/api/agent-types/{provider}/config-mode"),
            json!({"independent":true}),
        );
        let native =
            h.0.path()
                .join(format!("agents/{provider}/skills/native-only"));
        let project =
            h.0.path()
                .join(provider)
                .join(".agents/skills/project-only");
        let managed = h.0.path().join("skills/rein-only");
        for (root, name) in [
            (&native, "native-only"),
            (&project, "project-only"),
            (&managed, "rein-only"),
        ] {
            std::fs::create_dir_all(root).unwrap();
            std::fs::write(
                root.join("SKILL.md"),
                format!("---\nname: {name}\ndescription: Test skill\n---\nTest"),
            )
            .unwrap();
        }
        let endpoint = format!("/api/agents/{provider}/skills");
        let status = h.api("GET", &endpoint, Value::Null);
        assert_eq!(
            status["names"],
            json!(["rein-only", "rein-platform", "rein-spec"])
        );
        assert_eq!(status["rein_spec_installed"], false);
        let run = h.start(provider, "normal", None);
        h.wait(&run, &["completed"]);
        let trace: Vec<Value> = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if provider == "codex" {
            let params = &trace
                .iter()
                .rev()
                .find(|record| record["request"]["method"] == "thread/start")
                .unwrap()["request"]["params"];
            let selection = params["config"]["skills.config"].as_array().unwrap();
            for (manifest, enabled) in [
                (native.join("SKILL.md"), false),
                (project.join("SKILL.md"), false),
                (managed.join("SKILL.md"), true),
                (platform_manifest.clone(), true),
            ] {
                assert!(
                    selection.iter().any(|skill| std::path::Path::new(
                        skill["path"].as_str().unwrap()
                    )
                    .canonicalize()
                    .unwrap()
                        == manifest.canonicalize().unwrap()
                        && skill["enabled"] == enabled),
                    "{selection:?}"
                );
            }
        } else {
            let args = trace
                .iter()
                .rev()
                .find_map(|record| record["startup"]["args"].as_array())
                .unwrap();
            assert!(args.contains(&json!("--no-skills")));
            assert!(args.contains(&json!(managed.join("SKILL.md").canonicalize().unwrap())));
            assert!(!args.contains(&json!(native.join("SKILL.md").canonicalize().unwrap())));
            assert!(args.contains(&json!(platform_manifest.canonicalize().unwrap())));
        }
        let mut config: Value =
            serde_json::from_str(&h.ok(&["agent", "inspect", provider])).unwrap();
        assert!(config.get("skill_directories").is_none());
        let agent_endpoint = format!("/api/agents/{provider}");
        config["disabled_skills"] = json!([platform_manifest.canonicalize().unwrap()]);
        config = h.api("PUT", &agent_endpoint, config)["agent"].clone();
        assert_eq!(
            config["disabled_skills"],
            json!([platform_manifest.canonicalize().unwrap()])
        );
        config["memory"] = json!({"provider": "openviking"});
        config = h.api("PUT", &agent_endpoint, config)["agent"].clone();
        assert!(config.get("disabled_skills").is_none());
        let status = h.api("GET", &endpoint, Value::Null);
        assert!(
            status["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|skill| { skill["name"] == "rein-platform" && skill["enabled"] == true })
        );
        config["skill_source"] = json!("native");
        config = h.api("PUT", &agent_endpoint, config)["agent"].clone();
        assert_eq!(
            h.api("GET", &endpoint, Value::Null)["names"],
            json!(["native-only", "project-only", "rein-platform"])
        );
        let run = h.start(provider, "fixture-platform-memory", None);
        let enabled = json_agent_reply(&h.wait(&run, &["completed", "failed"]));
        assert!(
            enabled["context"]["allowed_actions"]
                .as_array()
                .unwrap()
                .contains(&json!("memory.search"))
        );
        assert_eq!(enabled["other"]["error"]["code"], "ACCESS_DENIED");
        let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
        assert!(
            trace
                .lines()
                .rev()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .any(|line| {
                    if provider == "codex" {
                        line["request"]["method"] == "skills/extraRoots/set"
                            && line["request"]["params"]["extraRoots"]
                                == json!([platform_manifest
                                    .parent()
                                    .unwrap()
                                    .canonicalize()
                                    .unwrap()])
                    } else {
                        line["startup"]["args"].as_array().is_some_and(|args| {
                            args.contains(&json!(
                                platform_manifest.parent().unwrap().canonicalize().unwrap()
                            ))
                        })
                    }
                })
        );
        config["memory"] = json!({"provider": "disabled"});
        h.api("PUT", &agent_endpoint, config);
        let status = h.api("GET", &endpoint, Value::Null);
        assert_eq!(
            status["names"],
            json!(["native-only", "project-only", "rein-platform"])
        );
        let run = h.start(provider, "fixture-platform-memory", None);
        let disabled = json_agent_reply(&h.wait(&run, &["completed", "failed"]));
        assert_eq!(disabled["context"]["allowed_actions"], json!(["context"]));
        assert_eq!(disabled["own"]["error"]["code"], "ACCESS_DENIED");
        let trace: Vec<Value> = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        if provider == "codex" {
            assert!(
                trace
                    .iter()
                    .rev()
                    .find(|record| record["request"]["method"] == "thread/start")
                    .unwrap()["request"]["params"]
                    .get("config")
                    .is_none()
            );
        } else {
            assert!(
                !trace
                    .iter()
                    .rev()
                    .find_map(|record| record["startup"]["args"].as_array())
                    .unwrap()
                    .contains(&json!("--no-skills"))
            );
        }
    }
}

#[test]
fn native_skill_install_requires_consent_preserves_files_and_reports_shared_skills() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_native("pi", "helper");
    h.add_native("pi", "second");
    h.add_native("codex", "coder");
    let pi = "/api/agents/helper/skills";
    let before = h.api("GET", pi, Value::Null);
    let target = h.0.path().join(".pi/agent/skills/rein-spec");
    assert_eq!(before["install_path"], target.to_str().unwrap());
    assert_eq!(before["rein_spec_installed"], false);
    let source = h.0.path().join("skills/rein-spec");
    assert_eq!(before["source_path"], source.to_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(source.join("SKILL.md")).unwrap(),
        rein::agents::skills::REIN_SPEC
    );
    std::fs::create_dir_all(source.join("references")).unwrap();
    std::fs::write(source.join("references/SKILL.md"), "supporting resource").unwrap();
    for name in ["design-feature.md", "design-bugfix.md"] {
        assert!(source.join("references").join(name).is_file());
    }
    assert!(!target.exists());
    assert_eq!(h.http("POST", pi, json!({"confirmed":false})).0, 400);
    assert!(!target.exists());
    let installed = h.api("POST", pi, json!({"confirmed":true}));
    assert_eq!(installed["rein_spec_installed"], true);
    for name in ["design-feature.md", "design-bugfix.md"] {
        assert_eq!(
            std::fs::read(target.join("references").join(name)).unwrap(),
            std::fs::read(source.join("references").join(name)).unwrap()
        );
    }

    assert_eq!(
        std::fs::read_to_string(target.join("references/SKILL.md")).unwrap(),
        "supporting resource"
    );
    assert_eq!(
        std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
        rein::agents::skills::REIN_SPEC
    );
    assert_eq!(
        h.api("GET", "/api/agents/second/skills", Value::Null)["names"],
        json!(["rein-platform", "rein-spec"])
    );
    std::fs::write(
        target.join("SKILL.md"),
        "---\nname: rein-spec\ndescription: user edit\n---\nUser content",
    )
    .unwrap();
    h.api("POST", pi, json!({"confirmed":true}));
    assert!(
        std::fs::read_to_string(target.join("SKILL.md"))
            .unwrap()
            .contains("User content")
    );

    h.ok(&["agent", "skill", "install", "helper", "--force", "--json"]);
    assert_eq!(
        std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
        rein::agents::skills::REIN_SPEC
    );
    assert!(
        std::fs::read_dir(&target)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("SKILL.rein-backup-")
                    && std::fs::read_to_string(entry.path())
                        .is_ok_and(|body| body.contains("User content"))
            })
    );

    // Codex's current user-level location is shared with Pi.
    std::fs::remove_dir_all(&target).unwrap();
    let edited_source = format!(
        "{}\nLocal source customization\n",
        rein::agents::skills::REIN_SPEC
    );
    std::fs::write(source.join("SKILL.md"), &edited_source).unwrap();
    h.ok(&["daemon", "restart"]);
    assert_eq!(
        std::fs::read_to_string(source.join("SKILL.md")).unwrap(),
        edited_source
    );
    let codex = h.api(
        "POST",
        "/api/agents/coder/skills",
        json!({"confirmed":true}),
    );
    assert_eq!(
        codex["install_path"],
        h.0.path()
            .join(".agents/skills/rein-spec")
            .to_str()
            .unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(h.0.path().join(".agents/skills/rein-spec/SKILL.md")).unwrap(),
        edited_source
    );
    let agents = h.api("GET", "/api/agents", Value::Null);
    assert!(
        agents["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["skills"]["rein_spec_installed"] == true)
    );
}

#[test]
fn skill_install_refuses_existing_incomplete_or_symlinked_skill_directories() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_native("pi", "helper");
    h.api(
        "PUT",
        "/api/agent-types/pi/config-mode",
        json!({"independent":true}),
    );
    let target = h.0.path().join("agents/pi/skills/rein-spec");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::write(target.join("keep.txt"), "do not overwrite").unwrap();
    assert_eq!(
        h.http(
            "POST",
            "/api/agents/helper/skills",
            json!({"confirmed":true})
        )
        .0,
        400
    );
    assert_eq!(
        std::fs::read_to_string(target.join("keep.txt")).unwrap(),
        "do not overwrite"
    );
    std::fs::remove_file(target.join("keep.txt")).unwrap();
    std::fs::remove_dir(&target).unwrap();
    let elsewhere = h.0.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &target).unwrap();
    assert_eq!(
        h.http(
            "POST",
            "/api/agents/helper/skills",
            json!({"confirmed":true})
        )
        .0,
        400
    );
    assert!(!elsewhere.join("SKILL.md").exists());
    std::fs::remove_file(&target).unwrap();
    let resource = h.0.path().join("skills/rein-spec/external");
    std::os::unix::fs::symlink(&elsewhere, &resource).unwrap();
    assert_eq!(
        h.http(
            "POST",
            "/api/agents/helper/skills",
            json!({"confirmed":true})
        )
        .0,
        400
    );
    assert!(
        !target.exists(),
        "failed installs remove only their new directory"
    );
    assert!(!elsewhere.join("SKILL.md").exists());
}

#[test]
fn single_agent_can_plan_code_and_review_sequentially() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "solo");
    let settings = json!({"main_agent":"solo","coding_agents":["solo"],"review_agents":["solo"],"automatic":true});
    h.api("POST", "/api/agents/roles", settings.clone());
    let (id, _) = planned_spec(&h);
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"submit_verification"}),
    );
    let checked = h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_complete");
    assert_eq!(
        h.api("GET", "/api/agents/roles", Value::Null)["settings"],
        settings
    );
    let tasks = checked["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 4);
    assert!(
        tasks
            .iter()
            .all(|t| t["agent_id"] == "solo" && t["status"] == "done" && t["attempt"] == 1)
    );
}

#[test]
fn spec_state_from_agent_controls_phases_without_matching_confirmation_words() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "planner");
    h.api("POST", "/api/agents/roles", json!({"main_agent":"planner","coding_agents":["planner"],"review_agents":["planner"],"automatic":false}));
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"previous":null,"project":{
            "id":project,"name":"Spec Builder","description":"","directories":[h.0.path()],

            "custom_instructions":"Use the product's public terms."
        }}),
    );
    let requirement = h.requirement(project, "Export");
    h.ok(&["agent", "down", "planner"]);
    let spec = h.api("POST", "/api/specs", json!({"requirement_id":requirement,"title":"Export repair","description":"大文件导出崩溃","kind":"bugfix","start":true}))["spec"].clone();
    let id = spec["id"].as_str().unwrap();
    assert_eq!(spec["kind"], "bugfix");
    assert!(spec["error"].as_str().unwrap().contains("agent is down"));
    assert!(spec["agent_id"].is_null());
    h.ok(&["agent", "up", "planner"]);
    let initial = h.api("POST", &format!("/api/specs/{id}/start"), Value::Null)["run"].clone();
    let record = h.wait(&initial, &["completed"]);
    assert!(record["prompt"].as_str().unwrap().contains("BUGFIX:"));
    assert!(
        !record["prompt"]
            .as_str()
            .unwrap()
            .contains("PROJECT CUSTOM INSTRUCTIONS")
    );
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    assert!(trace.lines().any(|line| {
        let entry: Value = serde_json::from_str(line).unwrap();
        entry["startup"]["reinSessionInstructions"]
            .as_str()
            .is_some_and(|instructions| instructions.contains("Use the product's public terms."))
    }));
    assert!(
        record["prompt"]
            .as_str()
            .unwrap()
            .contains("Missing, empty or whitespace-only next documents are not generated yet")
    );
    assert!(
        record["prompt"]
            .as_str()
            .unwrap()
            .contains(&format!("WORKING_DIR: {}", h.0.path().display()))
    );
    assert_eq!(
        h.api("POST", &format!("/api/specs/{id}/start"), Value::Null)["run"]["run_id"],
        initial["run_id"]
    );
    assert!(h.workflow()["specs"][0]["error"].is_null());
    let chat = |prompt: &str, request: Uuid| {
        h.api(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":prompt,"request_id":request}),
        )["run"]
            .clone()
    };
    h.wait(&chat("先澄清", Uuid::new_v4()), &["completed"]);
    let directory =
        h.0.path()
            .join("specs")
            .join(spec["directory"].as_str().unwrap());
    let progress: Value =
        serde_json::from_str(&std::fs::read_to_string(directory.join(".spec-state.json")).unwrap())
            .unwrap();
    assert_eq!(progress["blocking"], "需要保留旧的导出格式吗？");
    h.wait(&chat("同意", Uuid::new_v4()), &["completed"]);
    assert_eq!(
        h.workflow()["specs"][0]["phase"],
        "requirements",
        "an answer to a clarification is not a stage approval"
    );
    let request = Uuid::new_v4();
    h.ok(&["agent", "down", "planner"]);
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":"同意","request_id":request})
        )
        .0,
        400
    );
    assert_eq!(
        h.workflow()["specs"][0]["phase"],
        "requirements",
        "a failed continuation must not confirm the stage"
    );
    h.ok(&["agent", "up", "planner"]);
    std::fs::write(directory.join("hold-planning"), "").unwrap();
    let approved = chat("就按这个方案来吧", request);
    h.wait_workflow(|_| {
        let saved: Value =
            serde_json::from_slice(&std::fs::read(directory.join(".spec-state.json")).unwrap())
                .unwrap();
        saved["phase"] == "design"
    });
    assert_eq!(
        h.workflow()["specs"][0]["phase"],
        "requirements",
        "a still-running turn must not publish its state"
    );
    std::fs::remove_file(directory.join("hold-planning")).unwrap();
    h.wait(&approved, &["completed"]);
    h.wait_workflow(|state| state["specs"][0]["phase"] == "design");
    assert_eq!(
        chat("就按这个方案来吧", request)["run_id"],
        approved["run_id"]
    );
    assert_eq!(
        h.workflow()["specs"][0]["phase"],
        "design",
        "a network retry must not approve the next stage"
    );
    // The fixture records no approval for this wording; the daemon must not interpret it itself.
    h.wait(&chat("确认设计", Uuid::new_v4()), &["completed"]);
    assert_eq!(h.workflow()["specs"][0]["phase"], "design");
    h.wait(
        &chat("同意，但先补充权限要求", Uuid::new_v4()),
        &["completed"],
    );
    assert_eq!(h.workflow()["specs"][0]["phase"], "design");
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":"确认设计","request_id":request})
        )
        .0,
        400
    );
    std::fs::write(directory.join("tasks.md"), " \n\t").unwrap();
    h.wait(
        &chat("这个设计可以，往下做吧", Uuid::new_v4()),
        &["completed"],
    );
    h.wait_workflow(|state| state["specs"][0]["phase"] == "tasks");
    h.wait(
        &chat("按这份任务计划执行吧", Uuid::new_v4()),
        &["completed"],
    );
    let queued = h.wait_workflow(|state| state["tasks"].as_array().unwrap().len() == 1);
    assert_eq!(queued["specs"][0]["phase"], "building");
    assert_eq!(queued["tasks"][0]["status"], "todo");
    let state: Value =
        serde_json::from_slice(&std::fs::read(directory.join(".spec-state.json")).unwrap())
            .unwrap();
    assert_eq!(state["decisions"].as_array().unwrap().len(), 3);
    assert_eq!(state["context"]["template"], "bugfix");
    h.ok(&["daemon", "restart"]);
    assert_eq!(h.workflow()["specs"][0]["kind"], "bugfix");
}

#[test]
fn spec_json_migration_preserves_files_and_rejects_invalid_state_without_dispatch() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let (id, directory) = planned_spec(&h);
    let path = directory.join(".spec-state.json");
    let legacy = directory.join("spec-state.json");
    let original = r#"{"phase":"tasks","awaiting_approval":true,"blocking":null}"#;
    std::fs::write(&legacy, original).unwrap();
    std::fs::remove_file(&path).unwrap();
    h.ok(&["daemon", "restart"]);
    let migrated = h.api(
        "GET",
        &format!("/api/artifacts/{id}/.spec-state.json"),
        Value::Null,
    );
    let mut state: Value = serde_json::from_str(migrated["content"].as_str().unwrap()).unwrap();
    assert_eq!(state["phase"], "tasks");
    assert_eq!(state["blocking"], "User review of tasks.md");
    assert_eq!(state["context"]["template"], "feature");
    assert_eq!(std::fs::read_to_string(&legacy).unwrap(), original);
    state["blocking"] = json!("请确认兼容性要求");
    state["decisions"] = json!([{"document":"design.md","decision":"approved"}]);
    let saved = serde_json::to_string(&state).unwrap();
    std::fs::write(&path, &saved).unwrap();
    h.ok(&["daemon", "restart"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), saved);
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/artifacts/{id}/.spec-state.json"),
            json!({"content":"{}"})
        )
        .0,
        400
    );
    for invalid in [
        "{\"phase\":".to_owned(),
        serde_json::to_string(&json!({"phase":"complete","decisions":[],"blocking":null,"context":{"template":"feature"}})).unwrap(),
        serde_json::to_string(&json!({"phase":"building","decisions":[],"blocking":null,"context":{"template":"bugfix"}})).unwrap(),
    ] {
        std::fs::write(&path, invalid).unwrap();
        let snapshot = h.wait_workflow(|s| s["specs"][0]["error"].as_str().is_some_and(|error| error.starts_with(".spec-state.json:")));
        assert_eq!(snapshot["specs"][0]["phase"], "tasks");
        assert!(snapshot["tasks"].as_array().unwrap().is_empty());
        std::fs::write(&path, &saved).unwrap();
        h.wait_workflow(|s| s["specs"][0]["error"].is_null());
    }
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|s| s["tasks"].as_array().unwrap().len() == 1);
    let published: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(published["phase"], "building");
}

#[test]
fn markdown_tasks_submit_idempotently_and_sync_without_agent_runs() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for (provider, name) in [("pi", "planner"), ("codex", "coder"), ("pi", "reviewer")] {
        h.workflow_agent(provider, name);
    }
    h.api("POST", "/api/agents/roles", json!({"main_agent":"planner","coding_agents":["coder"],"review_agents":["reviewer"],"automatic":false}));
    let (id, directory) = planned_spec(&h);
    assert!(!directory.join("plan.json").exists());
    let submit = format!("/api/specs/{id}/tasks");
    assert_eq!(h.http("POST", &submit, json!({"plan_id":"T-02"})).0, 400);
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|state| state["tasks"].as_array().unwrap().len() == 1);
    let second = h.api("POST", &submit, json!({"plan_id":"T-02"}))["task"].clone();
    assert_eq!(
        h.api("POST", &submit, json!({"plan_id":"T-02"}))["task"]["id"],
        second["id"]
    );
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 2);
    let task_id = second["id"].as_str().unwrap();
    let approved_tasks = std::fs::read_to_string(directory.join("tasks.md")).unwrap();
    std::fs::write(
        directory.join("tasks.md"),
        approved_tasks.replace("Second coding task", "Changed task scope"),
    )
    .unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{task_id}/action"),
        json!({"action":"start"}),
    );
    h.wait_workflow(|state| {
        state["tasks"].as_array().unwrap().iter().any(|task| {
            task["id"] == task_id
                && task["error"]
                    .as_str()
                    .is_some_and(|error| error.contains("approved execution snapshot"))
        })
    });
    std::fs::write(directory.join("tasks.md"), approved_tasks).unwrap();
    std::fs::write(directory.join("require-approval"), "").unwrap();

    h.api(
        "POST",
        &format!("/api/tasks/{task_id}/action"),
        json!({"action":"start"}),
    );
    let waiting = h.wait_workflow(|state| {
        state["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["kind"] == "waiting")
    });
    let notice = waiting["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["kind"] == "waiting")
        .unwrap();
    assert_eq!(notice["agent_id"], "coder");
    assert!(notice["content"].as_str().unwrap().contains("@用户"));
    let task = waiting["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == task_id)
        .unwrap();
    let run_id = task["run_id"].as_str().unwrap();
    let record = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null);
    let prompt = record["prompt"].as_str().unwrap();
    assert!(prompt.contains("Run browser tests headlessly by default"));
    assert!(prompt.contains("connect to the user's running browser"));
    let interaction = record["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"]["type"] == "interaction")
        .unwrap();
    assert!(
        !std::fs::read_to_string(directory.join("tasks.md"))
            .unwrap()
            .contains("[x]")
    );
    h.api("POST", &format!("/api/runs/{run_id}/reply"), json!({"attempt_id":record["run"]["attempt_id"],"interaction_id":interaction["event"]["interaction_id"],"command_id":Uuid::new_v4(),"response":{"decision":"accept"}}));
    h.wait_workflow(|state| {
        state["messages"].as_array().unwrap().iter().any(|m| {
            m["kind"] == "completed" && m["agent_id"] == "coder" && m["update_done"] == true
        })
    });
    let tasks = std::fs::read_to_string(directory.join("tasks.md")).unwrap();
    assert!(tasks.contains("- [x] T-02"));
    assert!(tasks.contains("- [ ] T-01"));
    std::fs::remove_file(directory.join("require-approval")).unwrap();
    let first = h.workflow()["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["plan_id"] == "T-01")
        .unwrap()
        .clone();
    h.api(
        "POST",
        &format!("/api/tasks/{}/action", first["id"].as_str().unwrap()),
        json!({"action":"start"}),
    );
    h.wait_workflow(|state| state["specs"][0]["phase"] == "ready_verification");
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"submit_verification"}),
    );
    h.api("POST", "/api/agents/roles", json!({"main_agent":"planner","coding_agents":["coder"],"review_agents":["reviewer"],"automatic":true}));
    let complete = h.wait_workflow(|state| {
        state["specs"][0]["phase"] == "ready_complete"
            && state["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|message| message["kind"] == "completed")
                .all(|message| message["update_done"] == true)
    });
    let tasks = std::fs::read_to_string(directory.join("tasks.md")).unwrap();
    assert!(tasks.contains("- [x] T-01") && tasks.contains("- [x] T-02"));
    assert!(tasks.contains("- AC-01: passed") && tasks.contains("- AC-02: passed"));
    let messages = complete["messages"].as_array().unwrap();
    assert!(
        messages
            .iter()
            .any(|message| message["kind"] == "completed" && message["agent_id"] == "reviewer")
    );
    assert!(
        messages
            .iter()
            .any(|message| message["kind"] == "document_updated"
                && message["agent_id"] == "rein-system"
                && message["run_id"].is_null())
    );
    let keys: std::collections::HashSet<_> = messages
        .iter()
        .map(|message| message["event_key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), messages.len());
    h.ok(&["daemon", "restart"]);
    assert_eq!(h.workflow()["messages"], complete["messages"]);
}

#[test]
fn spec_chat_revisions_rewind_and_require_a_choice_for_existing_next_documents() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "planner");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"planner","coding_agents":[],"review_agents":[],"automatic":false}),
    );
    let (id, directory) = planned_spec(&h);
    let original_tasks = std::fs::read_to_string(directory.join("tasks.md")).unwrap();
    let chat = |prompt: &str, options: Value| {
        let run = h.api(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":prompt,"request_id":Uuid::new_v4(),"options":options}),
        )["run"]
            .clone();
        h.wait(&run, &["completed"]);
        run
    };
    chat("fixture-edit-design", json!({}));
    h.wait_workflow(|s| s["specs"][0]["phase"] == "design");
    chat("确认设计，拆分任务", json!({}));
    let progress: Value =
        serde_json::from_str(&std::fs::read_to_string(directory.join(".spec-state.json")).unwrap())
            .unwrap();
    assert_eq!(progress["phase"], "design");
    assert!(
        progress["blocking"]
            .as_str()
            .unwrap()
            .starts_with("Choose next document:")
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("tasks.md")).unwrap(),
        original_tasks
    );
    chat("保留现有文档", json!({}));
    h.wait_workflow(|s| s["specs"][0]["phase"] == "tasks");
    chat("fixture-edit-requirements", json!({}));
    h.wait_workflow(|s| s["specs"][0]["phase"] == "requirements");
    chat("确认需求，继续设计", json!({"next_document":"modify"}));
    h.wait_workflow(|s| s["specs"][0]["phase"] == "design");
    assert!(
        std::fs::read_to_string(directory.join("design.md"))
            .unwrap()
            .contains("重新生成的设计")
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("tasks.md")).unwrap(),
        original_tasks
    );
    std::fs::write(directory.join("violate-keep-once"), "").unwrap();
    chat("确认设计，拆分任务", json!({"next_document":"keep"}));
    let rejected = h.wait_workflow(|s| {
        s["specs"][0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("未按保留要求"))
    });
    assert_eq!(rejected["specs"][0]["phase"], "design");
    assert!(rejected["tasks"].as_array().unwrap().is_empty());
}

#[test]
fn spec_edits_preserve_execution_standards_and_document_confirmation_versions() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    h.workflow_agent("codex", "reviewer");
    let settings = json!({"main_agent":"coder","coding_agents":["coder"],"review_agents":["reviewer"],"automatic":false});
    h.api("POST", "/api/agents/roles", settings.clone());
    let (id, directory) = planned_spec(&h);
    let artifact = |name: &str| format!("/api/artifacts/{id}/{name}");
    assert_eq!(
        h.api("GET", &artifact("requirements.md"), Value::Null)["confirmed"],
        true
    );
    assert_eq!(
        h.api("GET", &artifact("design.md"), Value::Null)["confirmed"],
        true
    );
    assert_eq!(
        h.api("GET", &artifact("tasks.md"), Value::Null)["confirmed"],
        false
    );
    h.set_spec_phase(&id, "building");
    let frozen = h.workflow()["specs"][0]["plan"].clone();
    let original = std::fs::read_to_string(directory.join("requirements.md")).unwrap();
    let edited = original.replace(
        "First behaviour passes",
        "Document-only new acceptance wording",
    );
    h.api(
        "POST",
        &artifact("requirements.md"),
        json!({"content":edited,"previous":original}),
    );
    assert_eq!(h.workflow()["specs"][0]["plan"], frozen);
    assert_eq!(
        h.api("GET", &artifact("requirements.md"), Value::Null)["confirmed"],
        false
    );
    assert_eq!(
        h.http(
            "POST",
            &artifact("requirements.md"),
            json!({"content":"conflicting editor","previous":original})
        )
        .0,
        400
    );
    let mut automatic = settings.clone();
    automatic["automatic"] = true.into();
    h.api("POST", "/api/agents/roles", automatic);
    h.wait_workflow(|state| state["specs"][0]["phase"] == "ready_verification");
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"submit_verification"}),
    );
    let verified = h.wait_workflow(|state| state["specs"][0]["phase"] == "ready_complete");
    assert!(verified["tasks"].as_array().unwrap().iter().any(|task| task["role"] == "review" && task["description"] == "First behaviour passes"));
    assert_eq!(verified["specs"][0]["plan"], frozen);
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"complete"}),
    );
    let pending = h.workflow();
    assert_eq!(pending["pending_spec_plan_ids"], json!([id]));
    assert!(
        pending["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|message| message["kind"] == "completed")
            .all(|message| message["update_done"] == false)
    );
    for name in ["design.md", "tasks.md"] {
        let previous = std::fs::read_to_string(directory.join(name)).unwrap();
        h.api(
            "POST",
            &artifact(name),
            json!({"content":format!("{previous}\nManual document note\n"),"previous":previous}),
        );
    }
    assert_eq!(h.workflow()["specs"][0]["phase"], "complete");
    let tasks = h.workflow()["tasks"].clone();
    let chat = |prompt: &str, options: Value, request_id: Uuid| {
        h.api(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":prompt,"request_id":request_id,"options":options}),
        )["run"]
            .clone()
    };
    let run = chat(
        "审阅手动保存的需求",
        json!({"edited_document":"requirements.md"}),
        Uuid::new_v4(),
    );
    h.wait(&run, &["completed"]);
    h.wait_workflow(|state| state["specs"][0]["document_run_id"] == run["run_id"]);
    let progress: Value =
        serde_json::from_str(&std::fs::read_to_string(directory.join(".spec-state.json")).unwrap())
            .unwrap();
    assert_eq!(progress["phase"], "requirements");
    let design_before = std::fs::read_to_string(directory.join("design.md")).unwrap();
    let keep_id = Uuid::new_v4();
    let keep = chat(
        "确认需求，继续设计",
        json!({"next_document":"keep"}),
        keep_id,
    );
    h.wait(&keep, &["completed"]);
    h.wait_workflow(|state| state["specs"][0]["document_run_id"] == keep["run_id"]);
    assert_eq!(
        chat(
            "确认需求，继续设计",
            json!({"next_document":"keep"}),
            keep_id
        )["run_id"],
        keep["run_id"]
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("design.md")).unwrap(),
        design_before
    );
    let modify = chat(
        "确认设计，拆分任务",
        json!({"next_document":"modify"}),
        Uuid::new_v4(),
    );
    h.wait(&modify, &["completed"]);
    let after = h.wait_workflow(|state| state["specs"][0]["document_run_id"] == modify["run_id"]);
    assert_eq!(after["specs"][0]["phase"], "complete");
    assert_eq!(after["specs"][0]["plan"], frozen);
    assert_eq!(after["tasks"], tasks);
    assert_eq!(
        std::fs::read_to_string(directory.join("requirements.md")).unwrap(),
        edited
    );
    assert!(
        std::fs::read_to_string(directory.join("tasks.md"))
            .unwrap()
            .contains("修订实现")
    );
    assert_eq!(
        h.api("GET", &artifact("tasks.md"), Value::Null)["confirmed"],
        false
    );
    h.ok(&["daemon", "restart"]);
    assert_eq!(h.workflow()["specs"][0]["plan"], frozen);
    assert_eq!(
        h.api("GET", &artifact("tasks.md"), Value::Null)["confirmed"],
        false
    );
}

#[test]
fn applying_a_spec_revision_preserves_runs_and_reconciles_pending_tasks() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("codex", "coder");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coder","coding_agents":["coder"],"automatic":false}),
    );
    let (id, dir) = planned_spec(&h);
    let artifact = format!("/api/artifacts/{id}/tasks.md");
    let submit = format!("/api/specs/{id}/tasks");
    let changes = format!("/api/specs/{id}/plan-changes");
    let initial = std::fs::read_to_string(dir.join("tasks.md")).unwrap()
        + "- [ ] T-04 Obsolete task\n  Acceptance: AC-02\n";
    h.api("POST", &artifact, json!({"content":initial}));
    h.set_spec_phase(&id, "building");
    let snapshot = h.wait_workflow(|state| !state["tasks"].as_array().unwrap().is_empty());
    let first = snapshot["tasks"][0]["id"].as_str().unwrap().to_string();
    let revision = snapshot["specs"][0]["execution_revision"].as_str().unwrap();
    let second = h.api("POST", &submit, json!({"plan_id":"T-02"}))["task"]["id"].clone();
    let obsolete = h.api("POST", &submit, json!({"plan_id":"T-04"}))["task"]["id"].clone();
    std::fs::write(dir.join("require-approval"), "").unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{first}/action"),
        json!({"action":"start"}),
    );
    let waiting =
        h.wait_workflow(|state| state["tasks"][0]["execution_state"] == "waiting_approval");
    let run_id = waiting["tasks"][0]["run_id"].as_str().unwrap();
    let record = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null);
    assert!(
        record["prompt"]
            .as_str()
            .unwrap()
            .contains(&format!("revisions/{revision}/tasks.md"))
    );
    let interaction = record["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"]["type"] == "interaction")
        .unwrap();
    let draft = "- [ ] T-01 Updated first\n  Acceptance: AC-01\n- [ ] T-02 Updated second\n  Acceptance: AC-02\n- [ ] T-03 New task\n  Acceptance: AC-02\n";
    h.api(
        "POST",
        &artifact,
        json!({"content":draft,"previous":initial}),
    );
    let preview = h.api("GET", &changes, Value::Null);
    let diff: Value =
        serde_json::from_str(&h.ok(&["spec", "plan", "diff", &id, "--json"])).unwrap();
    assert_eq!(diff["changes"], preview);
    let plan: Value = serde_json::from_str(&h.ok(&["spec", "plan", "get", &id, "--json"])).unwrap();
    assert_eq!(plan["plan"], snapshot["specs"][0]["plan"]);
    assert_eq!(preview["running"], json!(["First coding task"]));
    assert_eq!(preview["tasks"].as_array().unwrap().len(), 4);
    assert_eq!(h.workflow()["tasks"][0]["title"], "First coding task");
    let revised = draft.replace("New task", "New task after review");
    h.api(
        "POST",
        &artifact,
        json!({"content":revised,"previous":draft}),
    );
    assert_eq!(
        h.http("POST", &changes, json!({"token":preview["token"]}))
            .0,
        400
    );
    let preview = h.api("GET", &changes, Value::Null);
    assert!(
        !h.run(&[
            "spec",
            "plan",
            "apply",
            &id,
            "--token",
            diff["changes"]["token"].as_str().unwrap()
        ])
        .status
        .success()
    );
    h.ok(&[
        "spec",
        "plan",
        "apply",
        &id,
        "--token",
        preview["token"].as_str().unwrap(),
    ]);
    let applied = h.workflow();
    let applied_tasks = applied["tasks"].as_array().unwrap();
    assert_eq!(applied_tasks[0]["id"], first);
    assert_eq!(applied_tasks[0]["status"], "running");
    assert_eq!(applied_tasks[0]["superseded"], true);
    assert_eq!(applied_tasks[0]["paused"], false);
    assert_eq!(
        applied_tasks
            .iter()
            .find(|task| task["id"] == second)
            .unwrap()["title"],
        "Updated second"
    );
    assert_eq!(
        applied_tasks
            .iter()
            .find(|task| task["id"] == obsolete)
            .unwrap()["superseded"],
        true
    );
    assert!(h.api("GET", &changes, Value::Null).is_null());
    std::fs::remove_file(dir.join("require-approval")).unwrap();
    h.api(
        "POST",
        &format!("/api/runs/{run_id}/reply"),
        json!({
            "attempt_id":record["run"]["attempt_id"],
            "interaction_id":interaction["event"]["interaction_id"],
            "command_id":Uuid::new_v4(),"response":{"decision":"accept"}
        }),
    );
    let resumed = h.wait_workflow(|state| {
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["title"] == "Updated first" && task["superseded"] == false)
    });
    let old = resumed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == first)
        .unwrap();
    assert_eq!(old["status"], "done");
    assert_eq!(old["result"]["outcome"], "passed");
    assert_eq!(old["last_run_id"], run_id);
    assert!(
        std::fs::read_to_string(dir.join("revisions").join(revision).join("tasks.md"))
            .unwrap()
            .contains("First coding task")
    );
    let replacement = resumed["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["title"] == "Updated first")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    std::fs::write(dir.join("require-approval"), "").unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{replacement}/action"),
        json!({"action":"start"}),
    );
    h.wait_workflow(|state| {
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["id"] == replacement && task["execution_state"] == "waiting_approval")
    });
    let previous = std::fs::read_to_string(dir.join("tasks.md")).unwrap();
    h.api(
        "POST",
        &artifact,
        json!({"previous":previous,"content":previous.replace("Updated first","Final first")}),
    );
    let preview = h.api("GET", &changes, Value::Null);
    h.api(
        "POST",
        &changes,
        json!({"token":preview["token"],"stop_running":true}),
    );
    let stopped = h.workflow();
    assert!(stopped["tasks"].as_array().unwrap().iter().any(|task| {
        task["id"] == replacement && task["superseded"] == true && task["paused"] == true
    }));
    let latest = h.wait_workflow(|state| {
        state["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| task["title"] == "Final first" && task["superseded"] == false)
    });
    assert!(
        latest["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|task| { task["id"] == replacement && task["execution_state"] == "cancelled" })
    );
}

#[test]
fn workflow_roles_sequence_handoffs_and_responsible_task_repair() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    h.workflow_agent("codex", "reviewer");
    let (id, directory) = planned_spec(&h);
    let settings = json!({"main_agent":"coder","coding_agents":["coder"],"review_agents":["reviewer"],"automatic":false});
    h.api("POST", "/api/agents/roles", settings.clone());
    assert_eq!(
        h.http(
            "POST",
            "/api/agents/roles",
            json!({"coding_agents":["coder","coder"],"review_agents":["coder"],"automatic":true})
        )
        .0,
        400
    );
    h.set_spec_phase(&id, "building");
    let state = h.wait_workflow(|s| s["tasks"].as_array().unwrap().len() == 1);
    assert_eq!(state["tasks"][0]["status"], "todo");
    assert!(state["tasks"][0]["agent_id"].is_null());
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/specs/{id}/action"),
            json!({"action":"build"})
        )
        .0,
        400
    );
    let mut enabled = settings;
    enabled["automatic"] = json!(true);
    h.api("POST", "/api/agents/roles", enabled);
    let built = h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
    assert_eq!(built["tasks"].as_array().unwrap().len(), 2);
    assert!(
        built["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["status"] == "done" && t["agent_id"] == "coder")
    );
    let first_id = built["tasks"][0]["id"].clone();
    std::fs::write(directory.join("review-fail-once"), "").unwrap();
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"submit_verification"}),
    );
    let checked = h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_complete");
    let tasks = checked["tasks"].as_array().unwrap();
    let coding: Vec<_> = tasks.iter().filter(|t| t["role"] == "coding").collect();
    assert_eq!(coding.len(), 2);
    let repaired = coding.iter().find(|t| t["id"] == first_id).unwrap();
    assert_eq!(repaired["attempt"], 2);
    assert!(
        repaired["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["kind"] == "repair")
    );
    assert_eq!(checked["specs"][0]["round"], 2);
    assert!(
        tasks
            .iter()
            .filter(|t| t["role"] == "review")
            .all(|t| t["agent_id"] == "reviewer")
    );
    for task in tasks {
        for handoff in task["handoffs"].as_array().unwrap() {
            assert!(directory.join(handoff["file"].as_str().unwrap()).is_file());
        }
    }
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"complete"}),
    );
    h.ok(&["daemon", "restart"]);
    assert_eq!(h.workflow()["specs"][0]["phase"], "complete");
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), tasks.len());
}

#[test]
fn workflow_unlinked_acceptance_failure_creates_one_repair_task() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    h.workflow_agent("codex", "reviewer");
    let (id, directory) = planned_spec(&h);
    let tasks_path = directory.join("tasks.md");
    let tasks = std::fs::read_to_string(&tasks_path)
        .unwrap()
        .replace("  Acceptance: AC-01\n", "");
    std::fs::write(tasks_path, tasks).unwrap();
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"coding_agents":["coder"],"review_agents":["reviewer"],"automatic":true}),
    );
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
    std::fs::write(directory.join("review-fail-unlinked-once"), "").unwrap();
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"submit_verification"}),
    );
    let state = h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_complete");
    let coding: Vec<_> = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["role"] == "coding")
        .collect();
    assert_eq!(coding.len(), 3);
    let fix = coding.iter().find(|t| t["plan_id"].is_null()).unwrap();
    assert_eq!(fix["status"], "done");
    assert!(
        fix["handoffs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["kind"] == "repair")
    );
}

#[test]
fn workflow_artifact_conflicts_and_requirement_chat_creation_are_safe() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    let (id, directory) = planned_spec(&h);
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/specs/{id}/action"),
            json!({"action":"submit_verification"})
        )
        .0,
        400
    );
    let confirmed_requirements =
        std::fs::read_to_string(directory.join("requirements.md")).unwrap();
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/artifacts/{id}/requirements.md"),
            json!({"content":format!("{confirmed_requirements}\nManual document note\n"),"previous":confirmed_requirements})
        )
        .0,
        200
    );
    let original = h.api("GET", &format!("/api/artifacts/{id}/tasks.md"), Value::Null)["content"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::write(directory.join("tasks.md"), "Agent's newer draft").unwrap();
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/artifacts/{id}/tasks.md"),
            json!({"content":"stale editor write","previous":original})
        )
        .0,
        400
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("tasks.md")).unwrap(),
        "Agent's newer draft"
    );
    let outside = h.0.path().join("outside.md");
    std::fs::write(&outside, "private outside content").unwrap();
    std::os::unix::fs::symlink(&outside, directory.join("symlink.md")).unwrap();
    assert_eq!(
        h.http(
            "GET",
            &format!("/api/artifacts/{id}/symlink.md"),
            Value::Null
        )
        .0,
        400
    );
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coder","coding_agents":["coder"],"automatic":false}),
    );
    let requirement = h.workflow()["specs"][0]["requirement_id"]
        .as_str()
        .unwrap()
        .to_string();
    let request = Uuid::new_v4().to_string();
    let (status, _) = h.http(
        "POST",
        &format!("/api/requirements/{requirement}/chat"),
        json!({
            "parts":[{"type":"mention","agent_id":"missing"},{"type":"text","text":"添加任务：未知 Agent"}],
            "request_id":Uuid::new_v4()
        }),
    );
    assert_eq!(status, 400);
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 0);
    let body = json!({"parts":[{"type":"text","text":"添加任务：需求对话中的直接任务"}],"request_id":request});
    let first = h.api(
        "POST",
        &format!("/api/requirements/{requirement}/chat"),
        body.clone(),
    );
    let second = h.api(
        "POST",
        &format!("/api/requirements/{requirement}/chat"),
        body,
    );
    assert_eq!(first["message_id"], second["message_id"]);
    let state = h.workflow();
    assert_eq!(state["tasks"].as_array().unwrap().len(), 1);
    assert!(state["tasks"][0]["spec_id"].is_null());
    assert_eq!(state["tasks"][0]["status"], "todo");
    h.ok(&["daemon", "restart"]);
    let history = h.api(
        "GET",
        &format!("/api/requirements/{requirement}/chat"),
        Value::Null,
    );
    assert_eq!(history["messages"].as_array().unwrap().len(), 1);
    assert_eq!(history["messages"][0]["id"], first["message_id"]);
}

#[test]
fn workflow_missing_handoff_manual_retry_pause_and_restart_do_not_skip_work() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    let (id, directory) = planned_spec(&h);
    std::fs::write(directory.join("missing-handoff-once"), "").unwrap();
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"coding_agents":["coder"],"automatic":true}),
    );
    h.set_spec_phase(&id, "building");
    let failed = h.wait_workflow(|s| s["tasks"][0]["error"].is_string());
    assert_eq!(failed["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(failed["tasks"][0]["status"], "todo");
    h.ok(&["daemon", "restart"]);
    let state = h.workflow();
    assert_eq!(state["tasks"][0]["paused"], true);
    let task = state["tasks"][0]["id"].as_str().unwrap();
    std::fs::write(directory.join("hold-running"), "").unwrap();
    h.ok(&["todo", "retry", task, "--json"]);
    h.wait_workflow(|s| s["tasks"][0]["run_id"].is_string());
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"pause"}),
    );
    let stopped = h.wait_workflow(|s| s["tasks"][0]["status"] == "todo");
    assert_eq!(stopped["specs"][0]["paused"], true);
    assert_eq!(stopped["tasks"].as_array().unwrap().len(), 1);
    std::fs::remove_file(directory.join("hold-running")).unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{task}/action"),
        json!({"action":"start"}),
    );
    h.wait_workflow(|s| s["tasks"][0]["status"] == "done");
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 1);
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"resume"}),
    );
    h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
}

#[test]
fn workflow_dispatch_artifact_error_returns_to_pending_instead_of_leaving_a_false_running_claim() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    let (id, directory) = planned_spec(&h);
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"coding_agents":["coder"],"automatic":false}),
    );
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|s| s["tasks"].as_array().unwrap().len() == 1);
    let moved = directory.with_extension("moved");
    std::fs::rename(&directory, &moved).unwrap();
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"coding_agents":["coder"],"automatic":true}),
    );
    let state = h.wait_workflow(|s| s["tasks"][0]["error"].is_string());
    assert_eq!(state["tasks"][0]["status"], "todo");
    assert_eq!(state["tasks"][0]["paused"], true);
    assert!(state["tasks"][0]["run_id"].is_null());
    std::fs::rename(moved, &directory).unwrap();
    let task = state["tasks"][0]["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{task}/action"),
        json!({"action":"start"}),
    );
    h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
}

#[test]
fn workflow_stop_finds_execution_even_when_persisting_the_run_link_failed() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "coder");
    let (id, directory) = planned_spec(&h);
    std::fs::write(directory.join("hold-running"), "").unwrap();
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"coding_agents":["coder"],"automatic":false}),
    );
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|s| s["tasks"].as_array().unwrap().len() == 1);
    h.sql("CREATE TRIGGER fail_task_link BEFORE UPDATE ON workflow_tasks WHEN new.run_id IS NOT NULL BEGIN SELECT RAISE(ABORT,'injected run-link failure'); END");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"coding_agents":["coder"],"automatic":true}),
    );
    let state = h.wait_workflow(|s| {
        s["tasks"][0]["request_id"].is_string() && s["tasks"][0]["run_id"].is_null()
    });
    let task = state["tasks"][0]["id"].as_str().unwrap();
    let (status, _) = h.http("DELETE", &format!("/api/tasks/{task}"), Value::Null);
    assert!(
        status >= 400,
        "active run with missing task link must block deletion"
    );

    h.api(
        "POST",
        &format!("/api/tasks/{task}/action"),
        json!({"action":"stop"}),
    );
    let run = h.api("GET", "/api/agents/coder/history", Value::Null)["runs"][0]["run"].clone();
    assert!(run["run_id"].is_string());
    h.wait(&run, &["cancelled"]);
    h.sql("DROP TRIGGER fail_task_link");
    let stopped = h.wait_workflow(|s| s["tasks"][0]["status"] == "todo");
    assert_eq!(stopped["tasks"][0]["paused"], true);
    assert_eq!(stopped["tasks"].as_array().unwrap().len(), 1);
    let document = std::fs::read(directory.join("tasks.md")).unwrap();
    let history = h.api("GET", "/api/agents/coder/history", Value::Null);
    h.api("DELETE", &format!("/api/tasks/{task}"), Value::Null);
    h.ok(&["daemon", "restart"]);
    thread::sleep(Duration::from_millis(900));
    let deleted = h.workflow();
    assert!(deleted["tasks"].as_array().unwrap().is_empty());
    assert_eq!(deleted["specs"][0]["paused"], true);
    assert_eq!(std::fs::read(directory.join("tasks.md")).unwrap(), document);
    assert_eq!(
        h.api("GET", "/api/agents/coder/history", Value::Null),
        history
    );
    assert!(directory.exists());
}

#[test]
fn local_cli_lifecycle_files_and_console_are_real() {
    let h = Harness::new();
    let help = h.ok(&["--help"]);
    assert!(help.contains("agent") && help.contains("daemon"));
    for old in [
        "register", "native", "login", "workflow", "task", "runs", "sessions", "a2a", "up", "down",
        "ls", "agents",
    ] {
        assert!(
            !h.run(&[old]).status.success(),
            "old command {old} still exposed"
        );
    }
    assert!(!h.run(&["agent", "add", "pi"]).status.success());
    assert!(!h.run(&["agent", "add", "other", "coder"]).status.success());
    assert!(h.ok(&["daemon", "status"]).contains("stopped"));
    assert!(
        h.ok(&["daemon", "start"])
            .contains("Console: http://127.0.0.1:")
    );
    assert!(h.ok(&["daemon", "start"]).contains("already running"));
    assert_eq!(h.ok(&["agent", "ls"]).trim(), "[]");
    assert_eq!(h.http("GET", "/", Value::Null).0, 200);
    assert_eq!(h.http("GET", "/api/daemon", Value::Null).0, 200);
    let api_agent = h.api(
        "POST",
        "/api/agents",
        json!({
            "name":"api-agent", "provider":"pi", "directory":h.0.path(), "enabled":true
        }),
    );
    assert_eq!(
        api_agent["agent"]["enabled"], false,
        "add must not bring an agent online even when requested by an API client"
    );
    assert_eq!(
        h.http(
            "POST",
            "/api/runs",
            json!({"agent_id":"api-agent","prompt":"hi","request_id":Uuid::new_v4()})
        )
        .0,
        400
    );
    h.ok(&["agent", "rm", "api-agent"]);
    h.add_native("pi", "helper");
    assert!(
        !h.0.path().join("agent-trace.jsonl").exists(),
        "up must not start an idle process"
    );
    let path = h.0.path().join("agents/helper.json");
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(h.0.path()).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!h.run(&["agent", "add", "pi", "helper"]).status.success());
    let mut config: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert!(config.get("a2a").is_none());
    config["a2a"] = Value::Null;
    config["future_option"] = json!({"nested":true});
    config["model"] = json!("manual-model");
    std::fs::write(&path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&h.ok(&["agent", "inspect", "helper"])).unwrap()["model"],
        "manual-model"
    );
    h.ok(&["agent", "down", "helper"]);
    assert_eq!(
        h.http(
            "POST",
            "/api/runs",
            json!({"agent_id":"helper","prompt":"hi","request_id":Uuid::new_v4()})
        )
        .0,
        400
    );
    h.ok(&["agent", "up", "helper"]);
    h.ok(&["agent", "add", "codex", "second"]);
    for flag in ["--a2a", "-a2a", "--token-env"] {
        assert!(
            !h.run(&["agent", "add", "codex", "remote", flag, "value"])
                .status
                .success()
        );
    }
    assert!(
        !h.run(&["agent", "add", "codex", "../unsafe"])
            .status
            .success()
    );
    h.ok(&["daemon", "restart"]);
    assert_eq!(
        serde_json::from_str::<Value>(&h.ok(&["agent", "inspect", "helper"])).unwrap()["enabled"],
        true
    );
    assert_eq!(
        serde_json::from_str::<Value>(&h.ok(&["agent", "inspect", "second"])).unwrap()["enabled"],
        false
    );
    assert_eq!(
        serde_json::from_str::<Value>(&h.ok(&["agent", "ls"]))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        2
    );
    h.ok(&["agent", "rm", "helper"]);
    assert!(!path.exists());
    h.ok(&["daemon", "stop"]);
    assert!(!h.0.path().join(rein::ENDPOINT_FILE).exists());
}

#[test]
fn native_streams_resume_after_restart_and_idempotency() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for provider in ["pi", "codex"] {
        h.add_native(provider, provider);
        let key = Uuid::new_v4();
        let body = json!({"agent_id":provider,"prompt":"hello","request_id":key});
        let run = h.api("POST", "/api/runs", body.clone())["run"].clone();
        assert_eq!(
            h.api("POST", "/api/runs", body)["run"]["run_id"],
            run["run_id"]
        );
        assert_eq!(
            h.http(
                "POST",
                "/api/runs",
                json!({"agent_id":provider,"prompt":"changed","request_id":key})
            )
            .0,
            400
        );
        let record = h.wait(&run, &["completed", "failed"]);
        assert_eq!(record["run"]["state"], "completed", "{record}");
        assert!(record["run"]["finished_at"].as_u64().is_some());
        let events = record["events"].as_array().unwrap();
        for (i, event) in events.iter().enumerate() {
            assert_eq!(event["sequence"], i + 1);
        }
        assert!(
            events
                .iter()
                .any(|e| e["event"]["type"] == "text" && e["event"]["complete"] == false)
        );
        assert!(
            events
                .iter()
                .any(|e| e["event"]["text"] == "Hello 1" && e["event"]["complete"] == true)
        );
        assert_eq!(events.last().unwrap()["event"]["execution_stopped"], true);
        let mut config: Value =
            serde_json::from_str(&h.ok(&["agent", "inspect", provider])).unwrap();
        config["model"] = json!("next-model");
        h.api("PUT", &format!("/api/agents/{provider}"), config);
        h.ok(&["daemon", "restart"]);
        assert_eq!(h.get(&run)["events"], record["events"]);
        assert_eq!(
            h.get(&run)["run"]["finished_at"],
            record["run"]["finished_at"]
        );
        let next = h.start(provider, "again", Some(run["session_id"].as_str().unwrap()));
        let next = h.wait(&next, &["completed", "failed"]);
        assert_eq!(next["run"]["state"], "completed", "{next}");
        assert_eq!(
            next["run"]["native_session_id"],
            record["run"]["native_session_id"]
        );
        assert!(
            next["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["event"]["text"] == "Hello 2")
        );
        let history = h.api(
            "GET",
            &format!("/api/agents/{provider}/history"),
            Value::Null,
        );
        assert_eq!(history["runs"].as_array().unwrap().len(), 2);
        if provider == "codex" {
            let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
            for method in ["thread/start", "thread/resume"] {
                let request = trace
                    .lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap())
                    .find(|entry| entry["request"]["method"] == method)
                    .unwrap()["request"]
                    .clone();
                assert_eq!(request["params"]["sandbox"], "danger-full-access");
                assert_eq!(request["params"]["approvalPolicy"], "never");
                if method == "thread/resume" {
                    assert_eq!(request["params"]["model"], "next-model");
                }
            }
        }
    }
    h.processes_stopped();
}

#[test]
fn native_approvals_allow_concurrent_http_requests() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for provider in ["pi", "codex"] {
        h.add_native(provider, provider);
        let run = h.start(provider, "approval", None);
        let record = h.wait(&run, &["waiting_input", "waiting_approval"]);
        assert!(!h.run(&["agent", "rm", provider]).status.success());
        assert!(!h.run(&["agent", "down", provider]).status.success());
        let start = Instant::now();
        let mut partial = TcpStream::connect(h.url().strip_prefix("http://").unwrap()).unwrap();
        partial
            .write_all(b"POST /api/projects HTTP/1.1\r\n")
            .unwrap();
        assert!(h.ok(&["daemon", "status"]).contains("running"));
        assert!(start.elapsed() < Duration::from_secs(1));
        let interaction = record["events"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["event"]["type"] == "interaction")
            .unwrap()["event"]
            .clone();
        let response = if provider == "pi" {
            json!({"confirmed":true})
        } else {
            json!({"decision":"accept"})
        };
        for extra in [
            json!({"attempt_id":"stale","interaction_id":interaction["interaction_id"],"response":response}),
            json!({"interaction_id":"wrong","response":response}),
            json!({"interaction_id":interaction["interaction_id"],"response":{}}),
        ] {
            assert_eq!(h.control(&run, "reply", extra).0, 400);
        }
        let command_id = Uuid::new_v4().to_string();
        let response = response.to_string();
        let args = [
            "run",
            "reply",
            record["run"]["run_id"].as_str().unwrap(),
            "--attempt-id",
            record["run"]["attempt_id"].as_str().unwrap(),
            "--interaction-id",
            interaction["interaction_id"].as_str().unwrap(),
            "--command-id",
            &command_id,
            "--response",
            &response,
            "--json",
        ];
        let first = h.ok(&args);
        assert_eq!(h.ok(&args), first);
        assert_eq!(
            h.wait(&run, &["completed", "failed"])["run"]["state"],
            "completed"
        );
    }
}

#[test]
fn cancellation_shutdown_and_protocol_errors_clean_up_children() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for provider in ["pi", "codex"] {
        h.add_native(provider, provider);
        for prompt in [
            "execution",
            "crash",
            "crash-with-child",
            "malformed",
            "fail",
        ] {
            let run = h.start(provider, prompt, None);
            let record = h.wait(&run, &["completed", "failed"]);
            if prompt == "execution" {
                assert_eq!(record["run"]["state"], "completed");
                assert!(
                    record["events"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|e| e["event"]["type"] == "tool")
                );
                assert!(
                    record["events"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|e| e["event"]["reasoning"] == true)
                );
            } else {
                assert_eq!(record["run"]["state"], "failed");
                assert!(record["run"]["error"].is_string());
            }
        }
        let run = h.start(provider, "slow", None);
        h.wait(&run, &["running"]);
        assert_eq!(
            h.control(&run, "cancel", json!({"attempt_id":"stale"})).0,
            400
        );
        h.ok(&[
            "run",
            "stop",
            run["run_id"].as_str().unwrap(),
            "--command-id",
            &Uuid::new_v4().to_string(),
        ]);
        let record = h.wait(&run, &["cancelled", "failed"]);
        assert_eq!(record["run"]["state"], "cancelled");
        assert_eq!(record["run"]["cancel_requested"], true);
    }
    let run = h.start("codex", "hang-ack", None);
    h.wait(&run, &["running"]);
    assert_eq!(h.control(&run, "cancel", json!({})).0, 200);
    assert_eq!(
        h.wait(&run, &["cancelled", "failed"])["run"]["state"],
        "cancelled"
    );
    let active = h.start("pi", "slow", None);
    h.wait(&active, &["running"]);
    h.ok(&["daemon", "stop"]);
    h.processes_stopped();
    h.ok(&["daemon", "start"]);
    assert_eq!(h.get(&active)["run"]["state"], "cancelled");
}

#[test]
fn projects_are_files_conflicting_edits_are_rejected_and_origins_are_checked() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let id = Uuid::new_v4();
    let project = json!({"id":id,"name":"本机项目","description":"persisted","directories":[],"preferred_directory":null});
    assert_eq!(
        h.http(
            "POST",
            "/api/projects",
            json!({"project":{"id":id,"name":"Bad","requirements":[]}})
        )
        .0,
        400
    );
    h.api("POST", "/api/projects", json!({"project":project}));
    let rid = h.requirement(id, "需求");
    let mut changed = project.clone();
    changed["name"] = json!("changed");
    changed["custom_instructions"] = json!("回复使用中文。\n验证后记录结果。");
    h.api(
        "POST",
        "/api/projects",
        json!({"project":changed,"previous":project}),
    );
    assert_eq!(
        h.http(
            "POST",
            "/api/projects",
            json!({"project":project,"previous":project})
        )
        .0,
        400
    );
    changed["requirements"] = json!([{"id":rid,"title":"需求","description":""}]);
    let disk: Value = serde_json::from_slice(
        &std::fs::read(h.0.path().join(format!("projects/{id}.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(disk["custom_instructions"], changed["custom_instructions"]);
    h.ok(&["daemon", "restart"]);
    assert_eq!(
        h.api("GET", "/api/projects", Value::Null)["projects"][0],
        changed
    );
    let query = |args: &[&str]| serde_json::from_str::<Value>(&h.ok(args)).unwrap();
    let project_id = id.to_string();
    let requirement = &changed["requirements"][0];
    let requirement_id = requirement["id"].as_str().unwrap();
    let project_entry = json!({"id":id,"name":"changed"});
    assert_eq!(
        query(&["project", "list", "--json"])["projects"],
        json!([project_entry])
    );
    assert_eq!(
        query(&["project", "get", &project_id, "--json"])["project"],
        changed
    );
    assert_eq!(
        query(&["requirement", "list", "--project", &project_id, "--json"])["requirements"],
        json!([{"id":requirement_id,"title":"需求","project_id":id,"project_name":"changed"}])
    );
    assert_eq!(
        query(&["requirement", "get", requirement_id, "--json"]),
        json!({"requirement":requirement,"project":project_entry})
    );
    let spec = h.api(
        "POST",
        "/api/specs",
        json!({"requirement_id":requirement_id,"title":"交付方案","description":"验收范围"}),
    )["spec"]
        .clone();
    let spec_id = spec["id"].as_str().unwrap();
    let specs = query(&["spec", "list", "--requirement", requirement_id, "--json"]);
    assert_eq!(specs["specs"].as_array().unwrap().len(), 1);
    assert_eq!(specs["specs"][0]["id"], spec["id"]);
    let detail = query(&["spec", "get", spec_id, "--json"]);
    assert_eq!(detail["spec"]["description"], "验收范围");
    assert_eq!(detail["spec"]["phase"], "requirements");
    assert_eq!(detail["spec"]["ready_for_next_phase"], false);
    let missing = h.run(&["requirement", "get", "unknown", "--json"]);
    assert!(!missing.status.success());
    let error: Value = serde_json::from_slice(&missing.stderr).unwrap();
    assert_eq!(error["error"]["code"], "NOT_FOUND");
    let url = h.url();
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let client = reqwest::Client::new();
        for (name, value) in [
            ("Origin", "https://evil.example"),
            ("Host", "evil.example"),
            ("Sec-Fetch-Site", "cross-site"),
        ] {
            assert_eq!(
                client
                    .get(format!("{url}/api/agents"))
                    .header(name, value)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                403
            );
        }
        let response = client
            .get(format!("{url}/api/agents"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        assert!(response.headers().contains_key("content-security-policy"));
    });
}

#[test]
fn console_state_sse_sends_snapshots_changes_and_recovers_agent_file_errors() {
    async fn next_event(response: &mut reqwest::Response, buffer: &mut Vec<u8>) -> (String, Value) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Some(end) = buffer.windows(2).position(|bytes| bytes == b"\n\n") {
                    let bytes: Vec<_> = buffer.drain(..end + 2).collect();
                    let frame = std::str::from_utf8(&bytes).unwrap();
                    let name = frame.lines().find_map(|line| line.strip_prefix("event: "));
                    let data = frame.lines().find_map(|line| line.strip_prefix("data: "));
                    if let (Some(name), Some(data)) = (name, data) {
                        return (name.to_string(), serde_json::from_str(data).unwrap());
                    }
                } else {
                    buffer.extend_from_slice(&response.chunk().await.unwrap().expect("SSE closed"));
                }
            }
        })
        .await
        .expect("SSE event timeout")
    }

    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_native("pi", "helper");
    let url = h.url();
    let path = h.0.path().join("agents/helper.json");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let client = reqwest::Client::new();
        let mut response = client.get(format!("{url}/api/events")).send().await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        let mut buffer = Vec::new();
        let (name, agents) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "agents");
        assert_eq!(agents["agents"][0]["name"], "helper");
        let (name, workflow) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "roles");
        assert!(workflow["settings"]["main_agent"].is_null());
        let (name, projects) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name,"projects");
        assert_eq!(projects["projects"],json!([]));
        for event in ["spec-index","task-index","chat-mentions"] {
            let (name,body)=next_event(&mut response,&mut buffer).await;
            assert_eq!(name,event);
            assert!(body.get("tasks").is_none() && body.get("specs").is_none());
        }
        assert!(tokio::time::timeout(
            Duration::from_millis(1200),
            next_event(&mut response, &mut buffer),
        ).await.is_err(), "unchanged snapshots must not be resent");

        h.ok(&["project","create","--name","Live"]);
        let (name, projects) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "projects");
        assert_eq!(projects["projects"][0]["name"],"Live");

        client.post(format!("{url}/api/agents/helper/availability"))
            .json(&json!({"enabled": false})).send().await.unwrap().error_for_status().unwrap();
        let (name, agents) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "agents");
        assert_eq!(agents["agents"][0]["enabled"], false);

        let saved = std::fs::read(&path).unwrap();
        std::fs::write(&path, "invalid JSON").unwrap();
        let (name, error) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "agents");
        assert!(error["error"].as_str().unwrap().contains("parse"));
        std::fs::write(&path, saved).unwrap();
        let (name, recovered) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "agents");
        assert_eq!(recovered, agents);

        client.post(format!("{url}/api/agents/roles"))
            .json(&json!({"main_agent": "helper", "coding_agents": ["helper"], "review_agents": [], "automatic": false}))
            .send().await.unwrap().error_for_status().unwrap();
        let (name, workflow) = next_event(&mut response, &mut buffer).await;
        assert_eq!(name, "roles");
        assert_eq!(workflow["settings"]["main_agent"], "helper");
        assert_eq!(workflow["settings"]["automatic"], false);

        drop(response);
        let mut response = client.get(format!("{url}/api/events")).send().await.unwrap();
        buffer.clear();
        assert_eq!(next_event(&mut response, &mut buffer).await, ("agents".into(), agents));
        assert_eq!(next_event(&mut response, &mut buffer).await, ("roles".into(), workflow));
    });
}

#[test]
fn startup_recovers_stale_http_endpoint() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let pid = h.api("GET", "/api/daemon", Value::Null)["pid"]
        .as_u64()
        .unwrap();
    Command::new("kill")
        .args(["-KILL", &pid.to_string()])
        .status()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = h.run(&["daemon", "status"]);
        if status.status.success() && String::from_utf8_lossy(&status.stdout).contains("stopped") {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(30));
    }
    h.ok(&["daemon", "start"]);
    assert!(h.ok(&["daemon", "status"]).contains("running"));
}

#[test]
fn retired_remote_agent_keeps_history_and_cannot_execute() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_native("codex", "former-remote");
    let old_run = h.start("former-remote", "old remote turn", None);
    let record = h.wait(&old_run, &["completed"]);
    let session = old_run["session_id"].as_str().unwrap();
    let run_id = old_run["run_id"].as_str().unwrap();
    h.sql(&format!(
        "UPDATE local_sessions SET native_id=NULL,context_id='old-context' WHERE id='{session}'"
    ));
    h.sql(&format!(
        "UPDATE local_runs SET snapshot=json_set(snapshot,'$.native',json('false'),'$.native_session_id',NULL) WHERE id='{run_id}'"
    ));
    let legacy = json!({
        "name":"former-remote","provider":"codex","enabled":true,
        "a2a":{"url":"http://127.0.0.1:1","token_env":"LEGACY_TOKEN"},
        "future_option":42
    });
    let path = h.0.path().join("agents/former-remote.json");
    let legacy_file = serde_json::to_vec(&legacy).unwrap();
    std::fs::write(&path, &legacy_file).unwrap();
    h.ok(&["daemon", "restart"]);
    let agents = h.api("GET", "/api/agents", Value::Null);
    let retired = &agents["agents"][0];
    assert_eq!(retired["name"], "former-remote");
    assert_eq!(retired["provider"], "codex");
    assert_eq!(retired["retired_remote"], true);
    assert_eq!(retired["enabled"], false);
    assert!(retired.get("a2a").is_none());
    assert!(retired["skills"]["install_path"].is_null());
    assert!(!h.run(&["agent", "up", "former-remote"]).status.success());
    h.ok(&["agent", "down", "former-remote"]);
    assert_eq!(std::fs::read(&path).unwrap(), legacy_file);
    assert_eq!(
        h.http(
            "PUT",
            "/api/agents/former-remote",
            json!({"name":"former-remote","provider":"codex"})
        )
        .0,
        400
    );
    assert_eq!(
        h.http(
            "POST",
            "/api/agents",
            json!({"name":"new-remote","provider":"pi","a2a":legacy["a2a"]})
        )
        .0,
        400
    );
    let history_url = "/api/agents/former-remote/history";
    let history = h.api("GET", history_url, Value::Null);
    assert_eq!(history["runs"][0]["events"], record["events"]);
    assert_eq!(history["runs"][0]["run"]["native"], false);
    let trace = std::fs::read(h.0.path().join("agent-trace.jsonl")).unwrap();
    let (status, error) = h.http(
        "POST",
        "/api/runs",
        json!({"agent_id":"former-remote","prompt":"do not run","request_id":Uuid::new_v4()}),
    );
    assert_eq!(status, 400);
    assert!(error.to_string().contains("只能查看历史"));

    // Even explicit removal and recreation under the same name cannot resume a remote session.
    h.ok(&["agent", "rm", "former-remote"]);
    h.add_native("codex", "former-remote");
    let (status, error) = h.http(
        "POST", "/api/runs",
        json!({"agent_id":"former-remote","session_id":session,"prompt":"do not resume","request_id":Uuid::new_v4()}),
    );
    assert_eq!(status, 400);
    assert!(error.to_string().contains("旧远程会话"));
    assert_eq!(h.api("GET", history_url, Value::Null), history);
    assert_eq!(
        std::fs::read(h.0.path().join("agent-trace.jsonl")).unwrap(),
        trace
    );
}

#[test]
fn project_directories_default_to_first_validate_and_survive_restart() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let first = h.0.path().join("repo-a");
    let second = h.0.path().join("repo-b");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let input = json!({"id":Uuid::new_v4(),"name":"multiple directories","description":"","directories":[first,second]});
    let saved = h.api("POST", "/api/projects", json!({"project":input}))["project"].clone();
    assert_eq!(saved["preferred_directory"], json!(first));
    assert_eq!(saved["directories"], json!([first, second]));
    let mut changed = saved.clone();
    changed["preferred_directory"] = json!(second);
    let edited = h.api(
        "POST",
        "/api/projects",
        json!({"project":project_fields(changed),"previous":project_fields(saved)}),
    )["project"]
        .clone();
    assert_eq!(edited["preferred_directory"], json!(second));
    for paths in [
        json!(["relative/path"]),
        json!([h.0.path().join("missing")]),
        json!([first, first]),
    ] {
        let mut invalid = edited.clone();
        invalid["directories"] = paths;
        invalid["preferred_directory"] = Value::Null;
        assert_eq!(
            h.http(
                "POST",
                "/api/projects",
                json!({"project":project_fields(invalid),"previous":project_fields(edited.clone())})
            )
            .0,
            400
        );
    }
    let mut invalid = edited.clone();
    invalid["preferred_directory"] = json!(h.0.path());
    assert_eq!(
        h.http(
            "POST",
            "/api/projects",
            json!({"project":project_fields(invalid),"previous":project_fields(edited.clone())})
        )
        .0,
        400
    );
    h.ok(&["daemon", "restart"]);
    assert_eq!(
        h.api("GET", "/api/projects", Value::Null)["projects"][0],
        edited
    );

    let legacy =
        json!({"id":Uuid::new_v4(),"name":"legacy project","description":"","requirements":[]});
    let path =
        h.0.path()
            .join(format!("projects/{}.json", legacy["id"].as_str().unwrap()));
    std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let listing = h.api("GET", "/api/projects", Value::Null);
    let restored = listing["projects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == legacy["id"])
        .unwrap();
    assert_eq!(restored["directories"], json!([]));
    assert_eq!(restored["preferred_directory"], Value::Null);
    assert_eq!(
        serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap(),
        legacy
    );
    let mut updated = legacy.clone();
    updated["description"] = json!("still editable");
    assert_eq!(
        h.api(
            "POST",
            "/api/projects",
            json!({"project":project_fields(updated),"previous":project_fields(legacy)})
        )["project"]["description"],
        "still editable"
    );
}

#[test]
fn project_config_has_no_tasks_and_cannot_overwrite_sqlite_tasks() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let (spec_id, directory) = planned_spec(&h);
    let project = h.api("GET", "/api/projects", Value::Null)["projects"][0].clone();
    assert!(project["requirements"][0].get("tasks").is_none());
    let task = h.api("POST", "/api/tasks", json!({"requirement_id":project["requirements"][0]["id"],"title":"SQLite task","role":"coding"}));
    let workflow = h.workflow();
    let document = std::fs::read(directory.join("tasks.md")).unwrap();
    let mut invalid = project.clone();
    invalid["requirements"][0]["tasks"] = json!([]);
    assert!(
        h.http(
            "POST",
            "/api/projects",
            json!({"project":invalid,"previous":project})
        )
        .0 >= 400
    );
    let mut edited = project.clone();
    edited["requirements"][0]["description"] = json!("updated requirement");
    assert_eq!(
        h.http(
            "POST",
            "/api/projects",
            json!({"project":edited,"previous":project})
        )
        .0,
        400
    );
    h.api(
        "PATCH",
        &format!(
            "/api/requirements/{}",
            project["requirements"][0]["id"].as_str().unwrap()
        ),
        json!({"description":"updated requirement"}),
    );
    let saved = h.api("GET", "/api/projects", Value::Null)["projects"][0].clone();
    assert_eq!(saved, edited);
    assert!(saved["requirements"][0].get("tasks").is_none());
    let disk: Value = serde_json::from_slice(
        &std::fs::read(
            h.0.path()
                .join("projects")
                .join(format!("{}.json", saved["id"].as_str().unwrap())),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(disk, saved);
    assert_eq!(h.workflow()["tasks"], workflow["tasks"]);
    assert_eq!(h.workflow()["tasks"][0]["id"], task["task"]["id"]);
    assert_eq!(std::fs::read(directory.join("tasks.md")).unwrap(), document);
    assert_eq!(h.workflow()["specs"][0]["id"], spec_id);
}

#[test]
fn agent_settings_persist_validate_isolate_and_reach_native_launch() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_native("codex", "settings-codex");
    h.add_native("pi", "settings-pi");
    let original: Value =
        serde_json::from_str(&h.ok(&["agent", "inspect", "settings-codex"])).unwrap();
    let pi: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "settings-pi"])).unwrap();
    let skill_root = h.0.path().join("extra-skills");
    std::fs::create_dir_all(skill_root.join("review")).unwrap();
    let manifest = skill_root.join("review/SKILL.md");
    std::fs::write(
        &manifest,
        "---\nname: review\ndescription: Review code\n---\nReview",
    )
    .unwrap();
    let mut next = original.clone();
    next["permissions"] = json!("full_access");
    next["reasoning_effort"] = json!("high");
    next["model"] = json!("test-model");
    let personalization = "回复简洁。\n附上验证结果。";
    next["personalization"] = json!(personalization);
    next["skill_directories"] = json!([skill_root]);
    next["disabled_skills"] = json!([manifest]);
    next["enabled"] = json!(false);
    let saved = h.api("PUT", "/api/agents/settings-codex", next.clone());
    assert_eq!(saved["agent"]["enabled"], true);
    assert_eq!(saved["agent"]["reasoning_effort"], "high");
    assert_eq!(saved["agent"]["personalization"], personalization);
    let disk: Value = serde_json::from_slice(
        &std::fs::read(h.0.path().join("agents/settings-codex.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(disk["personalization"], personalization);
    assert_eq!(
        serde_json::from_str::<Value>(&h.ok(&["agent", "inspect", "settings-pi"])).unwrap(),
        pi
    );
    let skills = h.api("GET", "/api/agents/settings-codex/skills", Value::Null);
    assert!(
        skills["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|skill| skill["name"] == "review" && skill["enabled"] == false)
    );
    let run = h.start("settings-codex", "normal", None);
    h.wait(&run, &["completed"]);
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    assert!(
        trace.contains("\"sandbox\": \"danger-full-access\""),
        "{trace}"
    );
    assert!(
        trace.contains("model_reasoning_effort=\\\"high\\\""),
        "{trace}"
    );
    assert!(trace.contains("skills.config="), "{trace}");
    assert!(trace.contains("test-model"), "{trace}");
    let mut invalid = next.clone();
    invalid["reasoning_effort"] = json!("injected; command");
    assert!(h.http("PUT", "/api/agents/settings-codex", invalid).0 >= 400);
    let mut invalid = next.clone();
    invalid["name"] = json!("renamed");
    assert!(h.http("PUT", "/api/agents/settings-codex", invalid).0 >= 400);
    let run = h.start("settings-codex", "slow", None);
    h.wait(&run, &["running"]);
    assert!(h.http("PUT", "/api/agents/settings-codex", next.clone()).0 >= 400);
    h.control(&run, "cancel", json!({}));
    h.wait(&run, &["cancelled"]);
    next["permissions"] = json!("read_only");
    next.as_object_mut().unwrap().remove("personalization");
    h.api("PUT", "/api/agents/settings-codex", next);
    h.ok(&["daemon", "restart"]);
    let persisted: Value =
        serde_json::from_str(&h.ok(&["agent", "inspect", "settings-codex"])).unwrap();
    assert_eq!(persisted["permissions"], "read_only");
    assert_eq!(persisted["model"], "test-model");
    assert_eq!(persisted["personalization"], personalization);
    let run = h.start("settings-codex", "normal", None);
    h.wait(&run, &["completed"]);
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    assert!(trace.contains("\"sandbox\": \"read-only\""), "{trace}");
    let mut cleared = persisted;
    cleared["personalization"] = json!("");
    assert_eq!(
        h.api("PUT", "/api/agents/settings-codex", cleared)["agent"]["personalization"],
        ""
    );
    let mut invalid_pi = pi.clone();
    invalid_pi["permissions"] = json!("read_only");
    assert!(h.http("PUT", "/api/agents/settings-pi", invalid_pi).0 >= 400);
    let mut pi = pi;
    pi["reasoning_effort"] = json!("medium");
    pi["skill_directories"] = json!([skill_root]);
    pi["disabled_skills"] = json!([manifest]);
    std::fs::create_dir_all(skill_root.join("testing")).unwrap();
    std::fs::write(
        skill_root.join("testing/SKILL.md"),
        "---\nname: testing\ndescription: Test code\n---\nTest",
    )
    .unwrap();
    h.api("PUT", "/api/agents/settings-pi", pi);
    let run = h.start("settings-pi", "normal", None);
    h.wait(&run, &["completed"]);
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let args = trace
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter_map(|record| record["startup"]["args"].as_array().cloned())
        .find(|args| args.iter().any(|arg| arg == "--mode"))
        .unwrap();
    assert!(args.contains(&json!("--no-skills")));
    assert!(args.contains(&json!("--thinking")));
    assert!(args.contains(&json!("medium")));
    assert!(args.contains(&json!(
        skill_root.join("testing/SKILL.md").canonicalize().unwrap()
    )));
    assert!(!args.contains(&json!(manifest.canonicalize().unwrap())));
}

#[test]
fn spec_next_phase_status_requires_review_ready_documents_even_when_automatic_execution_is_paused()
{
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let (id, directory) = planned_spec(&h);
    assert_eq!(h.workflow()["ready_spec_ids"], json!([id]));
    let path = directory.join(".spec-state.json");
    let mut state: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(state["blocking"], "User review of tasks.md");
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"pause"}),
    );
    let snapshot = h.workflow();
    assert_eq!(snapshot["specs"][0]["paused"], true);
    assert_eq!(snapshot["ready_spec_ids"], json!([id]));
    let tasks = std::fs::read(directory.join("tasks.md")).unwrap();
    std::fs::write(directory.join("tasks.md"), "").unwrap();
    assert!(
        h.workflow()["ready_spec_ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    std::fs::write(directory.join("tasks.md"), tasks).unwrap();
    state["blocking"] = json!("Please clarify the acceptance criteria");
    std::fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(
        h.workflow()["ready_spec_ids"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn removed_project_knowledge_is_ignored_in_legacy_configs_and_runs() {
    let h = Harness::new();
    std::fs::write(h.0.path().join("knowledge.json"), "obsolete config").unwrap();
    h.ok(&["daemon", "start"]);

    let project = Uuid::new_v4();
    let requirement = Uuid::new_v4();
    let note = Uuid::new_v4();
    let collection = format!("/api/projects/{project}/knowledge");
    let item = format!("{collection}/{note}?requirement_id={requirement}");
    for (method, path) in [
        ("GET", collection.clone()),
        ("POST", format!("{collection}?requirement_id={requirement}")),
        ("PUT", item.clone()),
        ("DELETE", item),
        ("POST", "/api/knowledge/rebuild".into()),
    ] {
        assert_eq!(h.http(method, &path, Value::Null).0, 404, "{method} {path}");
    }

    h.add_native("pi", "helper");
    let run = h.start("helper", "hello", None);
    h.wait(&run, &["completed"]);
    let run_id = run["run_id"].as_str().unwrap();
    h.sql(&format!(
        "UPDATE local_runs SET snapshot=json_set(snapshot,'$.knowledge',
          json_array(json_object('id','legacy','revision',1,'title','Old note','source','')))
          WHERE id='{run_id}'"
    ));
    let historical = h.get(&run);
    assert_eq!(historical["run"]["state"], "completed");
    assert!(historical["run"].get("knowledge").is_none());
    let memory = h.api("GET", "/api/agents/helper/memory", Value::Null);
    assert_eq!(memory["sessions"][0]["run_id"], run_id);
    assert!(memory.get("knowledge").is_none());
}

fn json_agent_reply(record: &Value) -> Value {
    assert_eq!(record["run"]["state"], "completed", "{record}");
    record["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find_map(|event| {
            let event = &event["event"];
            (event["complete"] == true)
                .then(|| serde_json::from_str(event["text"].as_str()?).ok())
                .flatten()
        })
        .unwrap_or_else(|| panic!("missing platform receipt: {record}"))
}

#[test]
fn platform_commands_follow_the_turn_and_restrict_worker_access() {
    for provider in ["pi", "codex"] {
        let h = Harness::new();
        h.ok(&["daemon", "start"]);
        h.workflow_agent(provider, "coordinator");
        h.add_native(provider, "target");
        h.ok(&["agent", "down", "target"]);
        let work = tempfile::tempdir().unwrap();
        let project = Uuid::new_v4();
        let other_project = Uuid::new_v4();
        for (name, id) in [("Refunds", project), ("Admin", other_project)] {
            h.api(
                "POST",
                "/api/projects",
                json!({"project":{"id":id,"name":name,"directories":[work.path()]}}),
            );
        }
        let requirement = h.requirement(project, "Refunds");
        let sibling = h.requirement(project, "Refund history");
        let other = h.requirement(other_project, "Admin");
        let own_spec = h.api(
            "POST",
            "/api/specs",
            json!({"requirement_id":requirement,"title":"Refund Spec","description":"Refund plan"}),
        )["spec"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let other_spec = h.api(
            "POST",
            "/api/specs",
            json!({"requirement_id":sibling,"title":"History Spec","description":"History plan"}),
        )["spec"]["id"]
            .as_str()
            .unwrap()
            .to_string();
        let file = h.0.path().join("agents/coordinator.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let work_arg = work.path().to_str().unwrap().replace('\'', "'\\''");
        config["prepare"] = json!(format!(
            "unset A2ALINKER_TEST_TRACE; export PI_CODING_AGENT_DIR='{work_arg}' CODEX_HOME='{work_arg}' REIN_TEST_OTHER_REQUIREMENT={other} REIN_TEST_OTHER_PROJECT={other_project} REIN_TEST_SIBLING_REQUIREMENT={sibling} REIN_TEST_OWN_SPEC={own_spec} REIN_TEST_OTHER_SPEC={other_spec}"
        ));
        std::fs::write(&file, serde_json::to_vec(&config).unwrap()).unwrap();
        h.api(
            "POST",
            "/api/agents/roles",
            json!({"main_agent":"coordinator","automatic":false}),
        );
        let chat = h.start("coordinator", "fixture-platform-system", None);
        let system = json_agent_reply(&h.wait(&chat, &["completed", "failed"]));
        assert_eq!(system["context"]["role"], "system");
        assert_eq!(system["projects"]["projects"].as_array().unwrap().len(), 2);
        assert_eq!(system["specs"]["specs"].as_array().unwrap().len(), 2);
        assert_eq!(
            system["requirements"]["requirements"]
                .as_array()
                .unwrap()
                .len(),
            3
        );
        assert_eq!(system["agent"]["enabled"], true);
        assert_eq!(system["diagnostics"]["name"], "target");
        assert!(
            system["all_agents"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item.get("prepare").is_none() && item.get("executable").is_none())
        );
        for key in ["private", "runs"] {
            assert_eq!(system[key]["error"]["code"], "ACCESS_DENIED");
        }
        assert_eq!(system["directory"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(system["created"]["project"]["name"], "CLI project");
        assert_eq!(system["settings"]["coding_agents"], json!(["coordinator"]));
        assert_eq!(system["main_change"]["error"]["code"], "ACCESS_DENIED");

        let message = h.group_post(requirement, "fixture-platform-queue", Some("coordinator"));
        let response = h.group_reply(requirement, &message);
        let group = json_agent_reply(&h.get(&response));
        assert_eq!(group["context"]["role"], "group_coordinator");
        assert_eq!(group["context"]["source_message_id"], message["message_id"]);
        assert_eq!(
            group["projects"]["projects"],
            json!([{"id":project,"name":"Refunds"}])
        );
        assert_eq!(
            group["project"]["project"]["requirements"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            group["requirements"]["requirements"],
            json!([{
                "id":requirement,"title":"Refunds","project_id":project,"project_name":"Refunds"
            }])
        );
        assert_eq!(group["other_project"]["error"]["code"], "NOT_FOUND");
        assert_eq!(group["sibling"]["error"]["code"], "NOT_FOUND");
        assert_eq!(group["specs"]["specs"].as_array().unwrap().len(), 1);
        assert_eq!(group["specs"]["specs"][0]["id"], own_spec);
        assert_eq!(group["spec"]["spec"]["phase"], "requirements");
        assert_eq!(group["other_spec"]["error"]["code"], "NOT_FOUND");
        assert_eq!(group["other_doc"]["error"]["code"], "NOT_FOUND");
        assert_eq!(group["other_edit"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(group["edit"]["requirement"]["description"], "Revised");
        assert_eq!(group["first"], group["retry"]);
        assert_eq!(group["first"]["task"]["requirement_id"], json!(requirement));
        assert_eq!(group["conflict"]["error"]["code"], "REQUEST_CONFLICT");
        assert_eq!(group["other_scope"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(group["count"], json!({"total":2,"groups":{"todo":2}}));
        assert_eq!(group["full_specs"]["specs"].as_array().unwrap().len(), 1);
        assert!(group["full_specs"]["specs"][0].get("directory").is_none());
        assert_eq!(group["system"]["error"]["code"], "ACCESS_DENIED");
        for key in ["approval", "other_history"] {
            assert_eq!(group[key]["error"]["code"], "ACCESS_DENIED");
        }
        let posted = &group["group_post"]["message_id"];
        assert!(posted.is_string());
        assert!(
            group["group_history"]["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == *posted
                    && m["kind"] == "assistant"
                    && m["agent_id"] == "coordinator"
                    && m.get("record").is_none())
        );
        assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 2);
        let task = group["first"]["task"]["id"].as_str().unwrap();
        h.api(
            "POST",
            &format!("/api/tasks/{task}/action"),
            json!({"action":"start"}),
        );
        let workflow = h.wait_workflow(|state| {
            state["tasks"].as_array().unwrap().iter().any(|row| {
                row["id"] == task && (row["status"] == "done" || row["error"].is_string())
            })
        });
        let finished = workflow["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == task)
            .unwrap();
        assert_eq!(finished["status"], "done", "{finished}");
        let worker = json_agent_reply(&h.api(
            "GET",
            &format!("/api/runs/{}", finished["last_run_id"].as_str().unwrap()),
            Value::Null,
        ));
        assert_eq!(worker["context"]["role"], "coding");
        assert_eq!(worker["context"]["task_id"], task);
        assert_eq!(worker["requirements"], group["requirements"]);
        assert_eq!(worker["sibling"]["error"]["code"], "NOT_FOUND");
        assert_eq!(worker["specs"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(worker["own_tasks"]["tasks"].as_array().unwrap().len(), 1);
        assert_eq!(worker["system"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(worker["new_task"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(worker["edit"]["error"]["code"], "ACCESS_DENIED");
        assert_eq!(worker["project_write"]["error"]["code"], "ACCESS_DENIED");
        let target: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "target"])).unwrap();
        assert_eq!(target["enabled"], true);
        let actual: Value = serde_json::from_str(&h.ok(&["todo", "get", task, "--json"])).unwrap();
        assert_eq!(actual["task"]["result"]["outcome"], "passed");
        let file = actual["task"]["handoffs"][0]["file"].as_str().unwrap();
        let handoff: Value =
            serde_json::from_str(&h.ok(&["todo", "handoff", task, file, "--json"])).unwrap();
        assert!(!handoff["content"].as_str().unwrap().is_empty());
    }
}

#[test]
fn resource_routes_scope_lists_and_preserve_cli_views() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for (method, path) in [
        ("GET", "/api/workflow"),
        ("POST", "/api/workflow/settings"),
        ("POST", "/api/workflow/chat-mentions/read"),
    ] {
        assert_eq!(h.http(method, path, Value::Null).0, 404);
    }
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Resources","directories":[h.0.path()]}}),
    );
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let first = h.requirement(project, "First").to_string();
    let second = h.requirement(project, "Second").to_string();
    for rid in [&first, &second] {
        h.api(
            "POST",
            "/api/specs",
            json!({"requirement_id":rid,"title":"Scoped","description":"details"}),
        );
        h.api(
            "POST",
            "/api/tasks",
            json!({"requirement_id":rid,"title":"Scoped","description":"task","role":"coding"}),
        );
    }
    for (resource, singular, command) in [("specs", "spec", "spec"), ("tasks", "task", "todo")] {
        let path = format!("/api/{resource}");
        let listing = h.api(
            "GET",
            &format!("{path}?requirement_id={first}"),
            Value::Null,
        );
        let rows = listing[resource].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["requirement_id"], first);
        assert!(listing.get("settings").is_none());
        assert!(
            listing
                .get(if resource == "tasks" {
                    "specs"
                } else {
                    "tasks"
                })
                .is_none()
        );
        let id = rows[0]["id"].as_str().unwrap();
        let detail = h.api("GET", &format!("{path}/{id}"), Value::Null);
        assert_eq!(rows[0], detail[singular]);
        let cli_detail = cli(&[command, "get", id, "--full", "--json"]);
        for (field, value) in cli_detail[singular].as_object().unwrap() {
            assert_eq!(&detail[singular][field], value, "{resource} {field}");
        }
        assert_eq!(
            h.http("GET", &format!("{path}/missing"), Value::Null).0,
            404
        );
        assert_eq!(
            h.http(
                "GET",
                &format!("{path}?requirement_id=missing"),
                Value::Null
            )
            .0,
            404
        );
    }
    assert_eq!(
        h.http(
            "POST",
            &format!("/api/requirements/{first}/chat/mentions/read"),
            json!(["mention:[\"task-message\",\"unknown\"]"])
        )
        .0,
        400
    );
}

#[test]
fn requirement_http_and_cli_share_atomic_project_edits() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let project = cli(&["project", "create", "--name", "Shop", "--full"])["project"].clone();
    let pid = project["id"].as_str().unwrap();
    let created = h.api(
        "POST",
        "/api/requirements",
        json!({"project_id":pid,"title":"  Refund  "}),
    );
    let rid = created["requirement"]["id"].as_str().unwrap();
    let path = format!("/api/requirements/{rid}");
    assert_eq!(created["project_id"], pid);
    assert_eq!(created["requirement"]["title"], "Refund");
    assert_eq!(created["requirement"]["description"], "");
    assert_eq!(
        cli(&["requirement", "get", rid, "--full"])["requirement"],
        created["requirement"]
    );
    let stale = h.api("GET", "/api/projects", Value::Null)["projects"][0].clone();
    cli(&["requirement", "update", rid, "--description", "from CLI"]);
    let patch = h.api("PATCH", &path, json!({"title":"Revised"}));
    assert_eq!(patch["requirement"]["description"], "from CLI");
    let mut renamed = stale.clone();
    renamed["name"] = json!("New Shop");
    let saved = h.api(
        "POST",
        "/api/projects",
        json!({"project":project_fields(renamed),"previous":project_fields(stale)}),
    );
    assert_eq!(saved["project"]["requirements"][0], patch["requirement"]);
    let detail = h.api("GET", &path, Value::Null);
    assert_eq!(detail["requirement"], patch["requirement"]);
    assert_eq!(detail["project"]["id"], pid);
    let other = cli(&["project", "create", "--name", "Other"])["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.api(
        "POST",
        "/api/requirements",
        json!({"project_id":other,"title":"Revised"}),
    );
    let list = h.api(
        "GET",
        &format!("/api/requirements?project_id={pid}"),
        Value::Null,
    );
    assert_eq!(
        list["requirements"],
        cli(&["requirement", "list", "--project", pid, "--full"])["requirements"]
    );
    assert_eq!(list["requirements"].as_array().unwrap().len(), 1);
    assert_eq!(
        h.http(
            "POST",
            "/api/requirements",
            json!({"project_id":pid,"title":" Revised "})
        )
        .0,
        409
    );
    assert_eq!(
        h.http("GET", "/api/requirements/missing", Value::Null).0,
        404
    );
    assert_eq!(
        h.http(
            "POST",
            "/api/requirements",
            json!({"project_id":"unknown","title":"x"})
        )
        .0,
        404
    );
    for bad in [
        json!({}),
        json!({"project_id":other}),
        json!({"title":" "}),
        json!({"description":"x".repeat(12001)}),
    ] {
        assert!(h.http("PATCH", &path, bad).0 >= 400);
    }
    assert_eq!(h.api("GET", &path, Value::Null), detail);
    let before = project_fields(saved["project"].clone());
    let mut edit = before.clone();
    edit["description"] = json!("Concurrent project");
    std::thread::scope(|scope| {
        scope.spawn(|| {
            h.api(
                "POST",
                "/api/projects",
                json!({"project":edit,"previous":before}),
            )
        });
        scope.spawn(|| h.api("PATCH", &path, json!({"title":"Concurrent"})));
        cli(&[
            "requirement",
            "update",
            rid,
            "--description",
            "Concurrent description",
        ]);
    });
    assert_eq!(
        cli(&["project", "get", pid])["project"]["description"],
        "Concurrent project"
    );
    let final_value = h.api("GET", &path, Value::Null);
    assert_eq!(final_value["requirement"]["title"], "Concurrent");
    assert_eq!(
        final_value["requirement"]["description"],
        "Concurrent description"
    );
}

#[test]
fn cli_project_requirement_spec_and_todo_share_console_state() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let work = tempfile::tempdir().unwrap();
    let project = cli(&[
        "project",
        "create",
        "--name",
        "Shop",
        "--directory",
        work.path().to_str().unwrap(),
    ]);
    let pid = project["project"]["id"].as_str().unwrap();
    let requirement = cli(&[
        "requirement",
        "create",
        "--project",
        pid,
        "--title",
        "Refund",
    ]);
    let rid = requirement["requirement"]["id"].as_str().unwrap();
    assert!(
        !h.run(&[
            "requirement",
            "create",
            "--project",
            pid,
            "--title",
            "Refund"
        ])
        .status
        .success()
    );
    cli(&["requirement", "update", rid, "--description", "revised"]);
    let updated = cli(&["project", "update", pid, "--name", "Payment", "--full"]);
    assert_eq!(
        updated["project"]["requirements"][0]["description"],
        "revised"
    );
    let spec = cli(&[
        "spec",
        "create",
        "--requirement",
        rid,
        "--title",
        "Fix refund",
        "--kind",
        "bugfix",
        "--description",
        "Refresh status",
    ]);
    let sid = spec["spec"]["id"].as_str().unwrap();
    assert_eq!(h.workflow()["specs"][0]["id"], sid);
    assert_eq!(
        cli(&["spec", "document", "get", sid, "tasks.md"])["content"],
        ""
    );
    assert!(
        !h.run(&["spec", "document", "get", sid, ".spec-state.json"])
            .status
            .success()
    );
    assert_eq!(cli(&["spec", "plan", "diff", sid])["changes"], Value::Null);
    cli(&["agent", "role", "set", "--automatic", "false"]);
    let task = cli(&[
        "todo",
        "create",
        "--requirement",
        rid,
        "--title",
        "Check cache",
    ]);
    let id = task["task"]["id"].as_str().unwrap();
    assert_eq!(
        cli(&["todo", "explain", id])["blocked_reason"],
        "AUTOMATIC_DISABLED"
    );
    let status = cli(&["todo", "status", "--json"]);
    assert_eq!(status["tasks"], json!([cli(&["todo", "explain", id])]));
    cli(&["todo", "update", id, "--description", "Check headers"]);
    assert_eq!(h.workflow()["tasks"][0]["description"], "Check headers");
    cli(&["todo", "start", id]);
    assert_eq!(
        cli(&["todo", "explain", id])["blocked_reason"],
        "ROLE_UNASSIGNED"
    );
    cli(&["todo", "stop", id]);
    assert_eq!(
        cli(&["todo", "explain", id])["blocked_reason"],
        "TASK_PAUSED"
    );
    assert!(!h.run(&["todo", "retry", id]).status.success());
    h.workflow_agent("codex", "planner");
    cli(&[
        "agent",
        "role",
        "set",
        "--main-agent",
        "planner",
        "--automatic",
        "false",
    ]);

    let run = cli(&["spec", "start", sid]);
    assert_eq!(cli(&["spec", "start", sid])["run_id"], run["run_id"]);
}

#[test]
fn platform_cli_document_revisions_and_plan_submission() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let (id, dir) = planned_spec(&h);
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let read = || cli(&["spec", "document", "get", &id, "tasks.md", "--json"]);
    let old = read();
    let file = dir.join("edited.md");
    std::fs::write(
        &file,
        std::fs::read_to_string(dir.join("tasks.md"))
            .unwrap()
            .replace("First coding", "Edited coding"),
    )
    .unwrap();
    let rev = old["revision"].as_str().unwrap();
    let change = [
        "spec",
        "document",
        "update",
        &id,
        "tasks.md",
        "--file",
        file.to_str().unwrap(),
        "--revision",
        rev,
        "--json",
    ];
    assert_eq!(cli(&change)["revision"], read()["revision"]);
    assert!(!h.run(&change).status.success());
    assert!(
        !h.run(&["spec", "build", &id, "--revision", rev])
            .status
            .success()
    );
    h.ok(&["spec", "reopen", &id]);
    h.set_spec_phase(&id, "design");
    h.set_spec_phase(&id, "tasks");
    let path = dir.join(".spec-state.json");
    let original = std::fs::read(&path).unwrap();
    let mut forged: Value = serde_json::from_slice(&original).unwrap();
    forged["phase"] = json!("building");
    forged["blocking"] = Value::Null;
    std::fs::write(&path, serde_json::to_vec(&forged).unwrap()).unwrap();
    h.wait_workflow(|s| s["specs"][0]["error"].is_string());
    assert_eq!(h.workflow()["specs"][0]["phase"], "tasks");
    std::fs::write(&path, original).unwrap();
    h.set_spec_phase(&id, "building");
    h.ok(&["spec", "pause", &id]);
    let submit = ["spec", "task", "submit", &id, "--item", "T-01", "--json"];
    assert_eq!(cli(&submit)["task"]["id"], cli(&submit)["task"]["id"]);
    h.ok(&["spec", "resume", &id]);
    assert!(!h.run(&["spec", "reopen", &id]).status.success());
    assert_eq!(
        h.workflow()["specs"][0]["approvals"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

#[test]
fn platform_cli_chat_runs_and_diagnostics() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("codex", "coder");
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    assert_eq!(
        cli(&["agent", "update", "coder", "--effort", "high", "--json"])["effort"],
        "high"
    );
    h.ok(&["agent", "model", "list", "coder"]);
    h.ok(&["agent", "skill", "list", "coder"]);
    h.ok(&["agent", "skill", "disable", "coder", "rein-spec"]);
    h.ok(&["agent", "skill", "enable", "coder", "rein-spec"]);
    h.ok(&["agent", "model", "set", "coder", "default"]);
    h.ok(&["doctor", "agent", "coder"]);
    h.ok(&["doctor", "todo"]);
    let key = Uuid::new_v4().to_string();
    let send = [
        "chat",
        "send",
        "--agent",
        "coder",
        "--request-id",
        &key,
        "--text",
        "normal",
        "--json",
    ];
    let run = cli(&send)["run"].clone();
    h.wait(&run, &["completed"]);
    assert_eq!(cli(&send)["run"]["run_id"], run["run_id"]);
    let rid = run["run_id"].as_str().unwrap();
    assert_eq!(cli(&["run", "get", rid, "--json"])["run"]["run_id"], rid);
    assert_eq!(
        cli(&["run", "list", "--agent", "coder", "--json"])["runs"][0]["run_id"],
        rid
    );
    h.ok(&["chat", "list", "--agent", "coder"]);
    h.ok(&[
        "chat",
        "get",
        run["session_id"].as_str().unwrap(),
        "--agent",
        "coder",
    ]);
    planned_spec(&h);
    let req = h.workflow()["specs"][0]["requirement_id"]
        .as_str()
        .unwrap()
        .to_string();
    let key = Uuid::new_v4().to_string();
    let mention = [
        "chat",
        "mention",
        "--requirement",
        &req,
        "--agent",
        "coder",
        "--request-id",
        &key,
        "--text",
        "normal",
        "--json",
    ];
    let message = cli(&mention);
    assert_eq!(message["message_id"], cli(&mention)["message_id"]);
    let mut conflict = mention;
    conflict[9] = "changed";
    assert!(!h.run(&conflict).status.success());
    h.group_reply(req.parse().unwrap(), &message);
    assert!(
        cli(&["chat", "history", "--requirement", &req, "--json"])["messages"]
            .as_array()
            .unwrap()
            .len()
            >= 2
    );
}

#[test]
fn platform_cli_bound_reports_and_verification() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("codex", "coder");
    let (id, dir) = planned_spec(&h);
    h.ok(&["spec", "reopen", &id]);
    for file in ["requirements.md", "tasks.md"] {
        let path = dir.join(file);
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("First", "fixture-cli-report");
        std::fs::write(&path, text).unwrap();
    }
    h.set_spec_phase(&id, "design");
    h.set_spec_phase(&id, "tasks");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coder","coding_agents":["coder"],"review_agents":["coder"],"automatic":true}),
    );
    let system = h.start("coder", "fixture-platform-system", None);
    h.wait(&system, &["completed"]);
    h.set_spec_phase(&id, "building");
    h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
    h.ok(&["spec", "verify", &id]);
    let state = h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_complete");
    for role in ["coding", "review"] {
        assert!(
            state["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|task| task["role"] == role && task["result"]["summary"] == "CLI report"),
            "{role}"
        );
    }
    h.ok(&["spec", "complete", &id]);
    let receipts: Value = serde_json::from_str(&h.ok(&[
        "audit", "list", "--agent", "coder", "--limit", "100", "--json",
    ]))
    .unwrap();
    let entries = receipts["entries"].as_array().unwrap();
    for (role, action) in [
        ("system", "context"),
        ("coding", "todo.result.submit"),
        ("review", "todo.review.submit"),
    ] {
        assert!(
            entries.iter().any(|entry| entry["role"] == role
                && entry["action"] == action
                && entry["outcome"] == "ok"),
            "{role}"
        );
    }
}

#[test]
fn cli_output_modes_filter_count_and_continue_with_stable_keys() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let (sid, _) = planned_spec(&h);
    let spec = h.workflow()["specs"][0].clone();
    let req = spec["requirement_id"].as_str().unwrap();
    let project = spec["project_id"].as_str().unwrap();
    let mut ids = Vec::new();
    for (title, role) in [
        ("Check", "review"),
        ("Implement", "coding"),
        ("Ship", "coding"),
    ] {
        let task = cli(&[
            "todo",
            "create",
            "--title",
            title,
            "--description",
            "technical details",
            "--role",
            role,
            "--requirement",
            req,
        ]);
        assert!(task["task"].get("description").is_none());
        ids.push(task["task"]["id"].as_str().unwrap().to_owned());
    }
    ids.sort();
    let count = cli(&[
        "todo",
        "list",
        "--requirement",
        req,
        "--count",
        "--group-by",
        "role",
    ]);
    assert_eq!(count, json!({"total":3,"groups":{"review":1,"coding":2}}));
    assert_eq!(
        cli(&["doctor", "todo", "--count", "--role", "coding"])["total"],
        2
    );
    assert_eq!(
        cli(&["todo", "status", "--status", "running", "--count"])["total"],
        0
    );
    assert_eq!(
        cli(&[
            "todo",
            "list",
            "--requirement",
            req,
            "--agent",
            "missing",
            "--count"
        ])["total"],
        0
    );
    let list = cli(&[
        "--brief",
        "todo",
        "list",
        "--requirement",
        req,
        "--limit",
        "1",
        "--json",
    ]);
    assert_eq!(list["tasks"][0]["id"], ids[0]);
    assert!(list["tasks"][0].get("description").is_none());
    let cursor = list["pagination"]["next_cursor"].as_str().unwrap();
    let detail = cli(&["todo", "get", &ids[0]]);
    assert_eq!(detail["task"]["description"], "technical details");
    assert!(
        cli(&["todo", "get", &ids[0], "--brief"])["task"]
            .get("description")
            .is_none()
    );
    for extra in [
        vec!["--status", "todo"],
        vec!["--role", "review"],
        vec!["--count"],
    ] {
        let mut args = vec!["todo", "list", "--requirement", req, "--cursor", cursor];
        args.extend(extra);
        assert!(!h.run(&args).status.success());
    }
    let bad = h.run(&["spec", "list", "--cursor", cursor, "--json"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&bad.stderr).unwrap()["error"]["code"],
        "INVALID_CURSOR"
    );
    let other = cli(&[
        "requirement",
        "create",
        "--project",
        project,
        "--title",
        "other",
    ]);
    assert!(
        !h.run(&[
            "todo",
            "list",
            "--requirement",
            other["requirement"]["id"].as_str().unwrap(),
            "--cursor",
            cursor
        ])
        .status
        .success()
    );
    h.ok(&["todo", "delete", &ids[0]]);
    let last = cli(&[
        "todo",
        "list",
        "--cursor",
        cursor,
        "--requirement",
        req,
        "--full",
    ]);
    assert_eq!(last["tasks"][0]["id"], ids[1]);
    assert_eq!(last["tasks"][1]["description"], "technical details");
    assert_eq!(
        last["pagination"],
        json!({"limit":20,"returned":2,"has_more":false,"next_cursor":null})
    );
    assert_eq!(
        cli(&[
            "spec",
            "list",
            "--phase",
            "tasks",
            "--count",
            "--group-by",
            "kind"
        ])["groups"]["feature"],
        1
    );
    assert!(cli(&["spec", "list", "--full"])["specs"][0]["description"].is_string());
    assert!(
        cli(&["spec", "get", &sid, "--brief"])["spec"]
            .get("plan")
            .is_none()
    );
    assert!(
        cli(&["spec", "plan", "get", &sid, "--brief"])["plan"]["tasks"][0]
            .get("description")
            .is_none()
    );
    assert!(cli(&["project", "list", "--full"])["projects"][0]["requirements"].is_array());
    for args in [
        vec!["--brief", "todo", "status", "--full"],
        vec!["--full", "todo", "status", "--brief"],
        vec!["todo", "status", "--limit", "0"],
        vec!["todo", "status", "--limit", "101"],
        vec!["todo", "status", "--cursor", "broken"],
        vec!["todo", "status", "--group-by", "role"],
        vec!["project", "list", "--limit", "1"],
        vec!["spec", "list", "--phase", "unknown"],
        vec!["todo", "status", "--count", "--group-by", "directory"],
    ] {
        assert!(!h.run(&args).status.success(), "{args:?}");
    }
}

#[test]
fn cli_output_pages_group_history_across_new_messages() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    planned_spec(&h);
    let req: Uuid = h.workflow()["specs"][0]["requirement_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let id = req.to_string();
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let long = "你".repeat(160);
    h.group_post(req, "first", None);
    h.group_post(req, "second", None);
    h.group_post(req, &long, None);
    let page = cli(&["chat", "history", "--requirement", &id, "--limit", "2"]);
    assert_eq!(page["messages"][0]["content"], "second");
    assert_eq!(
        page["messages"][1]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        121
    );
    assert!(page["messages"][1].get("parts").is_none());
    h.group_post(req, "fourth", None);
    let cursor = page["pagination"]["next_cursor"].as_str().unwrap();
    let more = cli(&["chat", "history", "--requirement", &id, "--cursor", cursor]);
    assert_eq!(more["messages"].as_array().unwrap().len(), 1);
    assert_eq!(more["messages"][0]["content"], "first");
    let full = cli(&["chat", "history", "--requirement", &id, "--full"]);
    assert_eq!(full["messages"][2]["content"], long);
    assert_eq!(
        cli(&[
            "chat",
            "history",
            "--requirement",
            &id,
            "--count",
            "--group-by",
            "kind"
        ])["groups"]["user"],
        4
    );
}

#[test]
fn cli_output_counts_sessions_runs_skills_and_agents() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("codex", "author");
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let first = h.start("author", "first session", None);
    h.wait(&first, &["completed"]);
    let second = h.start("author", "next session", None);
    h.wait(&second, &["completed"]);
    let again = h.start(
        "author",
        "another message",
        Some(first["session_id"].as_str().unwrap()),
    );
    h.wait(&again, &["completed"]);
    assert_eq!(
        cli(&[
            "run",
            "list",
            "--agent",
            "author",
            "--state",
            "completed",
            "--count",
            "--group-by",
            "agent"
        ]),
        json!({"total":3,"groups":{"author":3}})
    );
    assert_eq!(
        cli(&["run", "list", "--state", "failed", "--count"])["total"],
        0
    );
    assert_eq!(
        cli(&["chat", "list", "--agent", "author", "--count"])["total"],
        2
    );
    let sessions = cli(&["chat", "list", "--agent", "author", "--limit", "1"]);
    assert_eq!(sessions["sessions"][0]["title"], "next session");
    assert!(sessions["sessions"][0].get("prompt").is_none());
    let next = sessions["pagination"]["next_cursor"].as_str().unwrap();
    assert_eq!(
        cli(&[
            "chat", "list", "--agent", "author", "--cursor", next, "--full"
        ])["sessions"][0]["prompt"],
        "first session"
    );
    let runs = cli(&["run", "list", "--limit", "1"]);
    assert_eq!(runs["runs"][0]["run_id"], again["run_id"]);
    assert!(runs["runs"][0].get("attempt_id").is_none());
    let next = runs["pagination"]["next_cursor"].as_str().unwrap();
    let more = cli(&["run", "list", "--cursor", next, "--full"]);
    assert_eq!(more["runs"][0]["attempt_id"], second["attempt_id"]);
    assert_eq!(more["runs"][1]["run_id"], first["run_id"]);
    assert!(
        cli(&["run", "get", first["run_id"].as_str().unwrap(), "--brief"])
            .get("events")
            .is_none()
    );
    let agents = cli(&["agent", "ls", "--enabled", "true"]);
    assert_eq!(agents[0]["busy"], false);
    assert!(agents[0].get("executable").is_none());
    assert!(cli(&["agent", "ls", "--full"])[0]["executable"].is_string());
    assert_eq!(
        cli(&["agent", "ls", "--count", "--group-by", "provider"])["groups"]["codex"],
        1
    );
    h.ok(&["agent", "skill", "disable", "author", "rein-spec"]);
    let skills = cli(&["agent", "skill", "list", "author", "--enabled", "false"]);
    assert_eq!(
        skills["entries"],
        json!([{"name":"rein-spec","enabled":false}])
    );
    assert_eq!(
        cli(&[
            "agent",
            "skill",
            "list",
            "author",
            "--count",
            "--group-by",
            "enabled"
        ])["groups"]["false"],
        1
    );
    assert!(cli(&["agent", "skill", "list", "author", "--full"])["entries"][0]["path"].is_string());
}

#[test]
fn cli_memory_pages_omit_bodies_and_count_beyond_default_limit() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("codex", "writer");
    let dir = h.0.path().join("agents");
    let base = "viking://user/default/peers/writer";
    let cfg = dir.join("writer.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&cfg).unwrap()).unwrap();
    config["memory"] = json!({"provider":"openviking","base_path":base,"last_synced_at":123});
    std::fs::write(cfg, serde_json::to_vec(&config).unwrap()).unwrap();
    std::fs::create_dir_all(dir.join(".memory")).unwrap();
    let entries: Vec<_> = (0..23)
        .rev()
        .map(|n| json!({"path":format!("notes/{n:02}.md"),"content":"secret draft ".repeat(300)}))
        .collect();
    std::fs::write(
        dir.join(".memory/writer-123.json"),
        serde_json::to_vec(&json!({"base_path":base,"entries":entries})).unwrap(),
    )
    .unwrap();
    let list = ["memory", "list", "--agent", "writer", "--json"];
    let brief = h.ok(&list);
    let page: Value = serde_json::from_str(&brief).unwrap();
    assert_eq!(page["pagination"]["returned"], 20);
    assert_eq!(page["entries"][0], json!({"path":"notes/00.md"}));
    assert!(!brief.contains("secret draft"));
    let next = page["pagination"]["next_cursor"].as_str().unwrap();
    let full = h.ok(&[&list[..], &["--full"]].concat());
    assert!(full.len() > brief.len() * 20);
    let rest: Value =
        serde_json::from_str(&h.ok(&[&list[..], &["--cursor", next, "--full"]].concat())).unwrap();
    assert_eq!(rest["entries"][0]["path"], "notes/20.md");
    assert_eq!(rest["pagination"]["returned"], 3);
    let count: Value = serde_json::from_str(&h.ok(&[&list[..], &["--count"]].concat())).unwrap();
    assert_eq!(count, json!({"total":23}));
}

#[test]
fn http_credentials_are_run_scoped_and_never_downgrade() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_native("codex", "principal");
    h.ok(&["agent", "skill", "disable", "principal", "rein-platform"]);
    let config_path = h.0.path().join("agents/principal.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["prepare"] = json!(r#"printf '%s' "$REIN_RUN_ACCESS" > "$REIND_HOME/test-run-token""#);
    std::fs::write(config_path, config.to_string()).unwrap();
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"principal"}),
    );
    assert_eq!(h.token_context(None).1["role"], "local_user");
    for bad in [
        "",
        "Bearer",
        "Basic abc",
        "Bearer invalid",
        &format!("Bearer {}", Uuid::new_v4()),
    ] {
        assert_eq!(h.token_context(Some(bad)).0, 401);
    }
    for invalid in [None, Some(""), Some("invalid")] {
        let mut cli = Command::new(env!("CARGO_BIN_EXE_rein"));
        cli.env("REIND_HOME", h.0.path())
            .env("REIN_AGENT_NAME", "principal")
            .env_remove("REIN_RUN_ACCESS");
        if let Some(value) = invalid {
            cli.env("REIN_RUN_ACCESS", value);
        }
        let result = cli.args(["context", "--json"]).output().unwrap();
        assert!(!result.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&result.stderr).unwrap()["error"]["code"],
            "ACCESS_DENIED"
        );
    }
    let file = h.0.path().join("test-run-token");
    let first = h.start("principal", "slow", None);
    h.wait(&first, &["running"]);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !file.is_file() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let token = format!("Bearer {}", std::fs::read_to_string(&file).unwrap());
    let (status, ctx) = h.token_context(Some(&token));
    assert_eq!(status, 200);
    assert_eq!(ctx["role"], "system");
    assert_eq!(ctx["run_id"], first["run_id"]);
    let created = h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":Uuid::new_v4(),"name":"HTTP token scope"}}),
    );
    let project = &created["project"]["id"];
    let (status, requirement) = h.token_http(
        "POST",
        "/api/requirements",
        Some(&token),
        json!({"project_id":project,"title":"Authorized"}),
    );
    assert_eq!(status, 200, "{requirement}");
    let requirement = requirement["requirement"]["id"].as_str().unwrap();
    let updated: Value = serde_json::from_str(&h.ok(&[
        "requirement",
        "update",
        requirement,
        "--title",
        "Shared",
        "--json",
    ]))
    .unwrap();
    assert_eq!(updated["requirement"]["title"], "Shared");
    let path = format!("/api/requirements/{requirement}");
    let (status, response) = h.token_http("GET", &path, Some(&token), Value::Null);
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["requirement"]["title"], "Shared", "{response}");
    assert_eq!(
        h.token_http("GET", &path, Some("Bearer invalid"), Value::Null)
            .0,
        401
    );

    assert_eq!(h.control(&first, "cancel", json!({})).0, 200);
    assert_eq!(h.token_context(Some(&token)).0, 401);
    h.wait(&first, &["cancelled"]);
    let second = h.start("principal", "normal", None);
    h.wait(&second, &["completed"]);
    let token2 = format!("Bearer {}", std::fs::read_to_string(&file).unwrap());
    assert_ne!(token, token2);
    assert_eq!(h.token_context(Some(&token2)).0, 401);
    std::fs::remove_file(&file).unwrap();
    let third = h.start("principal", "slow", None);
    h.wait(&third, &["running"]);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !file.is_file() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let token3 = format!("Bearer {}", std::fs::read_to_string(&file).unwrap());
    assert_eq!(h.token_context(Some(&token3)).0, 200);
    h.ok(&["daemon", "restart"]);
    assert_eq!(h.token_context(Some(&token3)).0, 401);
    let audit: Value =
        serde_json::from_str(&h.ok(&["audit", "list", "--agent", "principal", "--json"])).unwrap();
    assert_eq!(audit["entries"][0]["action"], "context");
    assert!(
        !audit
            .to_string()
            .contains(token.trim_start_matches("Bearer "))
    );
}

#[test]
fn followup_commands_use_resource_apis_and_wait_contract() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("codex", "planner");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"planner","automatic":false}),
    );
    let (id, _) = planned_spec(&h);
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let run = cli(&[
        "spec",
        "chat",
        &id,
        "--text",
        "normal",
        "--request-id",
        &Uuid::new_v4().to_string(),
    ])["run"]
        .clone();
    let wait = cli(&[
        "run",
        "wait",
        run["run_id"].as_str().unwrap(),
        "--timeout",
        "5",
    ]);
    assert_eq!(wait["timed_out"], false);
    h.wait(&run, &["completed"]);
    let sessions = cli(&["spec", "session", "list", &id]);
    assert_eq!(sessions["sessions"][0]["id"], run["session_id"]);
    let history = cli(&[
        "spec",
        "session",
        "get",
        &id,
        run["session_id"].as_str().unwrap(),
    ]);
    assert_eq!(history["runs"][0]["run"]["run_id"], run["run_id"]);
    let permission = cli(&["agent", "permission", "get", "planner"]);
    assert_eq!(permission["main_agent"], true);
    assert!(permission["effective_permissions"].is_string());
    assert_eq!(
        cli(&["doctor", "permissions"])["transport"],
        "loopback_http"
    );
    assert!(cli(&["chat", "forks", run["session_id"].as_str().unwrap()])["forks"].is_array());
    let req: Uuid = h.workflow()["specs"][0]["requirement_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let post = h.group_post(req, "Normal mention", Some("planner"));
    let mentions = cli(&["chat", "mentions", "--requirement", &req.to_string()]);
    assert_eq!(mentions["mentions"][0]["message_id"], post["message_id"]);
    let task = cli(&[
        "todo",
        "create",
        "--requirement",
        &req.to_string(),
        "--title",
        "Queued",
    ]);
    let waited = cli(&[
        "todo",
        "wait",
        task["task"]["id"].as_str().unwrap(),
        "--timeout",
        "1",
    ]);
    assert_eq!(waited["timed_out"], true);
}

#[test]
fn cli_delete_failure_preserves_project_and_requirement() {
    let h = Harness::new();
    h.ok(&["init"]);
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    let project = cli(&["project", "create", "--name", "Deletion test"]);
    let pid = project["project"]["id"].as_str().unwrap();
    let requirement = cli(&[
        "requirement",
        "create",
        "--project",
        pid,
        "--title",
        "Requirement",
    ]);
    let rid = requirement["requirement"]["id"].as_str().unwrap();
    let spec = cli(&[
        "spec",
        "create",
        "--requirement",
        rid,
        "--title",
        "Spec",
        "--description",
        "Test deletion",
        "--kind",
        "bugfix",
    ]);
    let sid = spec["spec"]["id"].as_str().unwrap();
    let preview = cli(&["project", "delete", pid, "--dry-run"]);
    assert_eq!(preview["specs"], json!([sid]));
    h.sql("CREATE TRIGGER fail_delete BEFORE DELETE ON workflow_specs BEGIN SELECT RAISE(ABORT,'injected failure'); END");
    for args in [["requirement", "delete", rid], ["project", "delete", pid]] {
        assert!(!h.run(&args).status.success());
        cli(&["project", "get", pid]);
        cli(&["requirement", "get", rid]);
        cli(&["spec", "get", sid]);
    }
    h.sql("DROP TRIGGER fail_delete");
    cli(&["requirement", "delete", rid]);
    assert!(!h.run(&["requirement", "get", rid]).status.success());
    h.ok(&["daemon", "restart"]);
    assert!(!h.run(&["spec", "get", sid]).status.success());
    // A committed deletion intent must be replayed after a crash before file cleanup.
    h.sql(&format!(
        "INSERT INTO pending_project_deletions VALUES('project','{pid}')"
    ));
    h.ok(&["daemon", "restart"]);
    assert!(!h.run(&["project", "get", pid]).status.success());
}

#[test]
fn cli_json_lifecycle_and_parse_errors_are_structured() {
    let h = Harness::new();
    let status: Value = serde_json::from_str(&h.ok(&["daemon", "status", "--json"])).unwrap();
    assert_eq!(status["state"], "stopped");
    let bad = h.run(&["run", "wait", "unknown", "--timeout", "121", "--json"]);
    assert_eq!(bad.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&bad.stderr).unwrap();
    assert_eq!(error["error"]["code"], "INVALID_ARGUMENT");
    let daemon_missing = h.run(&["project", "list", "--json"]);
    assert_eq!(daemon_missing.status.code(), Some(7));
    let status: Value = serde_json::from_str(&h.ok(&["init", "--json"])).unwrap();
    assert_eq!(status["state"], "running");
    let status: Value = serde_json::from_str(&h.ok(&["daemon", "restart", "--json"])).unwrap();
    assert_eq!(status["state"], "running");
    let status: Value = serde_json::from_str(&h.ok(&["daemon", "stop", "--json"])).unwrap();
    assert_eq!(status["state"], "stopped");
}

#[test]
fn agent_coordination_defers_spec_and_delivers_delegation_result() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "planner");
    h.workflow_agent("codex", "worker");
    h.ok(&[
        "agent",
        "role",
        "set",
        "--main-agent",
        "planner",
        "--coding-agent",
        "worker",
        "--review-agent",
        "worker",
        "--automatic",
        "true",
    ]);
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Coordination","directories":[h.0.path()]}}),
    );
    let requirement = h.requirement(project, "Coordination requirement");
    let message = h.group_post(requirement, "fixture-coordination-start", Some("planner"));
    let run = h.group_reply(requirement, &message);
    let receipt = json_agent_reply(&h.get(&run));
    assert_eq!(receipt["first"]["queued"], true, "{receipt}");
    assert_eq!(receipt["second"]["queued"], true);
    assert_eq!(receipt["delegated"], receipt["duplicate"]);
    let id = receipt["delegated"]["delegation"]["id"].as_str().unwrap();
    let spec = receipt["spec"].as_str().unwrap();

    let deadline = Instant::now() + Duration::from_secs(25);
    let completed = loop {
        let result: Value =
            serde_json::from_str(&h.ok(&["delegation", "get", id, "--json"])).unwrap();
        let spec_state: Value =
            serde_json::from_str(&h.ok(&["spec", "get", spec, "--json"])).unwrap();
        if result["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["state"] == "completed")
            && spec_state["spec"]["coordination"]["state"] == "started"
        {
            break result;
        }
        assert!(
            Instant::now() < deadline,
            "delegation={result}, spec={spec_state}"
        );
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(completed["delegation"]["status"], "done");
    assert_eq!(completed["delegation"]["result"]["outcome"], "passed");
    let events = completed["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{completed}");
    let event_id = events[0]["event_id"].as_str().unwrap();
    assert!(!h.run(&["coordination", "retry", event_id]).status.success());
    let run_id = events[0]["run_id"].as_str().unwrap();
    let record = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null);
    let wake = json_agent_reply(&record);
    assert_eq!(wake["context"]["role"], "group_coordinator");
    assert_eq!(wake["context"]["requirement_id"], requirement.to_string());
    assert_eq!(
        wake["context"]["source_message_id"],
        receipt["context"]["source_message_id"]
    );
    assert_eq!(wake["outside"]["error"]["code"], "ACCESS_DENIED");
    assert_eq!(wake["delegation"]["delegation"]["id"], id);
    h.ok(&["daemon", "restart"]);
    let after: Value = serde_json::from_str(&h.ok(&["delegation", "get", id, "--json"])).unwrap();
    assert_eq!(after["events"], completed["events"]);
    h.wait_workflow(|state| {
        state["specs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == spec && item["ready_for_next_phase"] == true)
    });
    h.set_spec_phase(spec, "design");
    h.api(
        "POST",
        &format!("/api/artifacts/{spec}/design.md"),
        json!({"content":"# Design\nFollow the existing architecture."}),
    );
    h.set_spec_phase(spec, "tasks");
    h.api(
        "POST",
        &format!("/api/artifacts/{spec}/tasks.md"),
        json!({"content":"# Tasks\n- [ ] T-01 Implement the behaviour\n  Acceptance: AC-01\n"}),
    );
    h.ok(&["agent", "role", "set", "--automatic", "false"]);
    h.set_spec_phase(spec, "building");
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let detail: Value = serde_json::from_str(&h.ok(&["spec", "get", spec, "--json"])).unwrap();
        if detail["spec"]["coordination"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["event"] == "blocked" && event["state"] == "completed")
        {
            break;
        }
        assert!(Instant::now() < deadline, "{detail}");
        thread::sleep(Duration::from_millis(100));
    }
    h.ok(&["agent", "role", "set", "--automatic", "true"]);
    // Verification is now requested by the woken coordinator, without a user verify command.
    h.wait_workflow(|state| {
        state["specs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == spec && item["phase"] == "ready_complete")
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let detail: Value = serde_json::from_str(&h.ok(&["spec", "get", spec, "--json"])).unwrap();
        let events = detail["spec"]["coordination"]["events"].as_array().unwrap();
        if events.iter().any(|event| {
            event["event"]["event"] == "ready_complete" && event["state"] == "completed"
        }) {
            assert!(
                events
                    .iter()
                    .any(|event| event["event"]["event"] == "ready_verification"
                        && event["state"] == "completed")
            );
            assert_eq!(detail["spec"]["phase"], "ready_complete");
            break;
        }
        assert!(Instant::now() < deadline, "{detail}");
        thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn delegation_blockers_and_cancellation_are_persistent() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.workflow_agent("pi", "planner");
    h.ok(&[
        "agent",
        "role",
        "set",
        "--main-agent",
        "planner",
        "--automatic",
        "false",
    ]);
    h.ok(&["agent", "down", "planner"]);
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Blocked","directories":[h.0.path()]}}),
    );
    let requirement = h.requirement(project, "Blocked work").to_string();
    let created: Value = serde_json::from_str(&h.ok(&[
        "delegation",
        "create",
        "--requirement",
        &requirement,
        "--title",
        "Pending",
        "--description",
        "Check blocker",
        "--request-id",
        "blocked",
        "--json",
    ]))
    .unwrap();
    let id = created["delegation"]["id"].as_str().unwrap();
    let result: Value = serde_json::from_str(&h.ok(&[
        "doctor",
        "blockers",
        "--requirement",
        &requirement,
        "--json",
    ]))
    .unwrap();
    assert!(
        result["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == id && item["code"] == "AUTOMATIC_DISABLED")
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    let queued = loop {
        let result: Value =
            serde_json::from_str(&h.ok(&["delegation", "get", id, "--json"])).unwrap();
        if result["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["state"] == "queued")
        {
            break result;
        }
        assert!(Instant::now() < deadline, "{result}");
        thread::sleep(Duration::from_millis(100));
    };
    h.ok(&["daemon", "restart"]);
    let recovered: Value =
        serde_json::from_str(&h.ok(&["delegation", "get", id, "--json"])).unwrap();
    assert_eq!(recovered["events"], queued["events"]);
    let event = recovered["events"][0]["event_id"].as_str().unwrap();
    // Inject a failed dispatch receipt to exercise explicit, scope-preserving recovery.
    h.sql(&format!("UPDATE coordination_events SET state='failed',error='injected dispatch failure' WHERE event_key='{event}'"));
    let retry: Value =
        serde_json::from_str(&h.ok(&["coordination", "retry", event, "--json"])).unwrap();
    assert_eq!(retry["state"], "queued");
    assert_eq!(retry["event_id"], event);

    h.ok(&["delegation", "cancel", id, "--json"]);
    h.ok(&["agent", "up", "planner"]);
    h.ok(&["daemon", "restart"]);
    let result: Value = serde_json::from_str(&h.ok(&["delegation", "get", id, "--json"])).unwrap();
    assert_eq!(result["delegation"]["delegation"]["cancelled"], true);
    assert!(
        result["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|event| event["state"] != "queued")
    );
    assert!(!h.run(&["todo", "start", id]).status.success());
}
