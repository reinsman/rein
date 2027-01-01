mod support;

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
    // Keep dispatch gated while staging a message. Stop intentionally no longer
    // holds future messages when invoked before the first enqueue.
    fn hold_inbox_for_enqueue(&self, sid: &str) {
        self.sql(&format!(
            "UPDATE acp_session_state SET replaying=1 WHERE session_id='{sid}'"
        ));
    }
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
            json!({"request_id":Uuid::new_v4(),"parts":parts,"target":agent.map(|name|json!({"type":"agent","agent_id":name}))}),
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
            .env("REIN_FAKE_TRACE", self.0.path().join("agent-trace.jsonl"))
            .env("REIN_FAKE_CHILD_PID", self.0.path().join("tool.pid"))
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
    fn crash_and_restart(&self) {
        let endpoint: rein::Endpoint = serde_json::from_slice(
            &std::fs::read(self.0.path().join(rein::ENDPOINT_FILE)).unwrap(),
        )
        .unwrap();
        let pid = rustix::process::Pid::from_raw(endpoint.pid as i32).unwrap();
        rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
        // A successful kill only delivers the signal. Wait for the OS to release
        // the daemon lock before starting a new process on the same database.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.0.path().join("daemon.lock"))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("daemon lock after SIGKILL: {error}"),
            }
        }
        drop(lock);
        let result = self.run(&["daemon", "start"]);
        assert!(
            result.status.success(),
            "restart: {}. daemon: {}",
            String::from_utf8_lossy(&result.stderr),
            std::fs::read_to_string(self.0.path().join("daemon.log")).unwrap_or_default()
        );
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
    fn add_acp(&self, provider: &str, name: &str) {
        let directory = self.0.path().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        self.ok(&[
            "agent",
            "add",
            name,
            "--provider",
            provider,
            "--directory",
            directory.to_str().unwrap(),
            "--command",
            support::fake_agent(),
            "--env-passthrough",
            "REIN_FAKE_TRACE",
            "--env-passthrough",
            "REIN_FAKE_CHILD_PID",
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
fn group_conversation_targets_keep_coordinator_agent_and_task_sessions_distinct() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coordinator");
    h.add_acp("fixture", "worker");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coordinator","coding_agents":["worker"],"automatic":false}),
    );
    let work = h.0.path().join("worker");
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Group targets","directories":[work]}}),
    );
    let requirement = h.requirement(project, "Discussion");
    let path = format!("/api/requirements/{requirement}/chat");
    let post = h.api("POST", &path, json!({"request_id":Uuid::new_v4(),"parts":[{"type":"mention","agent_id":"worker"},{"type":"text","text":" do the work"}]}));
    let main = h.group_reply(requirement, &post);
    let main_record = h.get(&main);
    assert_eq!(main_record["agent_id"], "coordinator");
    assert!(
        main_record["prompt"]
            .as_str()
            .unwrap()
            .ends_with("@worker do the work")
    );
    let direct = h.group_reply(
        requirement,
        &h.group_post(requirement, "Discuss directly", Some("worker")),
    );
    assert_eq!(h.get(&direct)["agent_id"], "worker");
    assert_ne!(main["session_id"], direct["session_id"]);
    let auto = h.api("POST", &path, json!({"request_id":Uuid::new_v4(),"routing":"auto","parts":[{"type":"mention","agent_id":"worker"},{"type":"text","text":" direct question"}]}));
    let reply = h.group_reply(requirement, &auto);
    assert_eq!(h.get(&reply)["agent_id"], "worker");
    assert_eq!(reply["session_id"], direct["session_id"]);


    let original = h.api("GET", &path, Value::Null)["messages"].as_array().unwrap().iter()
        .find(|item| item["record"]["run"]["run_id"] == direct["run_id"]).unwrap().clone();
    let quote = json!({"request_id":Uuid::new_v4(),"routing":"auto","reply_to_message_id":original["id"],
        "parts":[{"type":"mention","agent_id":"coordinator","label":"Chris"},{"type":"text","text":"  details?\n"}]});
    let quoted = h.api("POST", &path, quote.clone());
    let response = h.group_reply(requirement,&quoted);
    assert_eq!(h.get(&response)["prompt"], "@Chris  details?\n");
    assert_eq!(response["session_id"], main["session_id"]);
    let mut changed = quote.clone();
    changed["reply_to_message_id"] = post["message_id"].clone();
    assert_ne!(h.http("POST", &path, changed).0, 200);

    let task: Value = serde_json::from_str(&h.ok(&[
        "todo",
        "create",
        "--requirement",
        &requirement.to_string(),
        "--title",
        "Specific task",
        "--agent",
        "worker",
        "--json",
        "--full",
    ]))
    .unwrap();
    let task_id = task["task"]["id"].as_str().unwrap();
    assert_eq!(task["task"]["preferred_agent"], "worker");
    std::fs::write(work.join("hold-task"), "1").unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{task_id}/action"),
        json!({"action":"start"}),
    );
    let running = h.wait_workflow(|state| state["tasks"][0]["run_id"].is_string());
    let run_id = running["tasks"][0]["run_id"].as_str().unwrap();
    let task_run = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null)["run"].clone();
    let session = task_run["session_id"].as_str().unwrap();
    assert_ne!(task_run["session_id"], direct["session_id"]);
    let target = json!({"type":"task","task_id":task_id,"run_id":run_id});
    let group = h.api("GET", &path, Value::Null);
    assert_eq!(group["task_targets"][0]["session_id"], session);
    let foreign = h.requirement(project, "Other discussion");
    let mut outside = quote;
    outside["request_id"] = json!(Uuid::new_v4());
    assert_ne!(h.http("POST", &format!("/api/requirements/{foreign}/chat"), outside).0, 200);
    assert_ne!(h.http("POST", &format!("/api/requirements/{foreign}/chat"), json!({"request_id":Uuid::new_v4(),"parts":[{"type":"text","text":"outside"}],"target":target})).0, 200);
    let question = json!({"request_id":Uuid::new_v4(),"parts":[{"type":"text","text":"How did you implement this?"}],"target":target});
    let queued = h.api("POST", &path, question.clone());
    assert_eq!(queued, h.api("POST", &path, question));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let inbox = h.api(
            "GET",
            &format!("/api/sessions/{session}/inbox"),
            Value::Null,
        );
        if inbox["messages"].as_array().unwrap().iter().any(|entry| {
            entry["body"]
                .as_str()
                .is_some_and(|text| text.ends_with("How did you implement this?"))
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "group question did not enter TaskRun inbox: {inbox}"
        );
        thread::sleep(Duration::from_millis(50));
    }
    std::fs::remove_file(work.join("hold-task")).unwrap();
    let response = h.group_reply(requirement, &queued);
    assert_eq!(response["session_id"], session);
    let followup = h.api("POST", &path, json!({"request_id":Uuid::new_v4(),"parts":[{"type":"text","text":"Another question"}],"target":target}));
    assert_eq!(h.group_reply(requirement, &followup)["session_id"], session);
    h.api("POST", "/api/agents/roles", json!({"main_agent":null,"coding_agents":["worker"],"automatic":false}));
    let plain = json!({"request_id":Uuid::new_v4(),"routing":"auto","parts":[{"type":"text","text":"who will answer?"}]});
    assert_ne!(h.http("POST", &path, plain.clone()).0, 200);
    let mention = h.api("POST", &path, json!({"request_id":Uuid::new_v4(),"routing":"auto","parts":[{"type":"mention","agent_id":"worker"},{"type":"text","text":"answer directly"}]}));
    assert_eq!(h.get(&h.group_reply(requirement, &mention))["agent_id"], "worker");

}

#[test]
fn acp_workspace_defaults_and_project_preferred_directory() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for name in ["coder", "reviewer"] {
        h.ok(&[
            "agent",
            "add",
            name,
            "--command",
            support::fake_agent(),
            "--env-passthrough",
            "REIN_FAKE_TRACE",
        ]);
        h.ok(&["agent", "up", name]);
        let run = h.start(name, "normal", None);
        assert_eq!(
            run["working_directory"],
            json!(
                h.0.path()
                    .join("workspaces")
                    .join(name)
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
    let mut config: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    config["directory"] = json!(first);
    h.api("PUT", "/api/agents/coder", config);
    let standalone = h.start("coder", "normal", None);
    assert_eq!(
        standalone["working_directory"],
        json!(first.canonicalize().unwrap())
    );
    h.wait(&standalone, &["completed"]);
    let project = Uuid::new_v4();
    h.api("POST","/api/projects",json!({"project":{"id":project,"name":"Two workspaces","directories":[first,preferred],"preferred_directory":preferred,"custom_instructions":"Use the project glossary."}}));
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"reviewer","coding_agents":["coder"],"automatic":false}),
    );
    let requirement = h.requirement(project, "Workspace test");
    h.group_post(requirement, "添加任务：验证工作目录", None);
    let post = h.group_post(requirement, "讨论工作目录。", Some("reviewer"));
    let run = h.group_reply(requirement, &post);
    assert_eq!(
        run["working_directory"],
        json!(preferred.canonicalize().unwrap())
    );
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
        json!(preferred.canonicalize().unwrap())
    );
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    assert!(
        trace.lines().any(|line| {
            let entry: Value = serde_json::from_str(line).unwrap();
            entry["method"] == "session/new"
                && entry["details"]["cwd"] == json!(preferred.canonicalize().unwrap())
                && entry["details"]["additional_directories"]
                    .as_array()
                    .is_some_and(|roots| roots.contains(&json!(first.canonicalize().unwrap())))
        }),
        "{trace}"
    );
}

#[test]
fn project_without_directories_uses_shared_managed_workspace_and_cleans_up_on_delete() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for name in ["coder", "reviewer"] {
        h.ok(&[
            "agent",
            "add",
            name,
            "--command",
            support::fake_agent(),
        ]);
        h.ok(&["agent", "up", name]);
    }
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"reviewer","coding_agents":["coder"],"automatic":false}),
    );

    let created: Value = serde_json::from_str(&h.ok(&[
        "project",
        "create",
        "--name",
        "Managed Workspace",
        "--json",
    ]))
    .unwrap();
    let project_id = created["project"]["id"].as_str().unwrap().to_string();
    let project_uuid = Uuid::parse_str(&project_id).unwrap();
    let managed =
        h.0.path()
            .join("workspaces")
            .join("projects")
            .join(&project_id);
    assert!(
        !managed.exists(),
        "managed workspace should be lazily created"
    );

    let list = h.api("GET", "/api/projects", Value::Null);
    assert_eq!(
        list["managed_workspace_root"],
        json!(h.0.path().join("workspaces").join("projects"))
    );
    assert_eq!(list["projects"][0]["directories"], json!([]));
    assert_eq!(list["projects"][0]["preferred_directory"], Value::Null);

    let doctor: Value = serde_json::from_str(&h.ok(&["doctor", "--full", "--json"])).unwrap();
    assert_eq!(doctor["projects_missing_directory"], json!([]));

    let requirement = h.requirement(project_uuid, "Managed workspace req");
    let post_coder = h.group_post(requirement, "检查默认工作区。", Some("coder"));
    let run_coder = h.group_reply(requirement, &post_coder);
    let post_reviewer = h.group_post(requirement, "也检查默认工作区。", Some("reviewer"));
    let run_reviewer = h.group_reply(requirement, &post_reviewer);
    assert!(
        managed.is_dir(),
        "managed workspace should exist after first run"
    );
    let expected = json!(managed.canonicalize().unwrap());
    assert_eq!(run_coder["working_directory"], expected);
    assert_eq!(run_reviewer["working_directory"], expected);

    h.group_post(requirement, "添加任务：在托管工作区执行任务", None);
    let workflow = h.workflow();
    let task_id = workflow["tasks"][0]["id"].as_str().unwrap().to_string();
    h.api(
        "POST",
        &format!("/api/tasks/{task_id}/action"),
        json!({"action":"start"}),
    );
    let done = h.wait_workflow(|state| state["tasks"][0]["status"] == "done");
    let task_run_id = done["tasks"][0]["last_run_id"].as_str().unwrap();
    assert_eq!(
        h.api("GET", &format!("/api/runs/{task_run_id}"), Value::Null)["run"]["working_directory"],
        expected
    );

    h.ok(&["project", "delete", &project_id, "--json"]);
    assert!(
        !managed.exists(),
        "deleting project should remove its managed workspace"
    );
}

#[test]
fn acp_chat_fork_survives_restart_and_deletes_independently() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for agent in ["coder", "reviewer"] {
        h.add_acp("fixture", agent);
        let first = h.start(agent, "anchor", None);
        let first = h.wait(&first, &["completed"]);
        let session = first["run"]["session_id"].as_str().unwrap();
        let second = h.start(agent, "later parent", Some(session));
        h.wait(&second, &["completed"]);
        let endpoint = format!(
            "/api/runs/{}/fork",
            first["run"]["run_id"].as_str().unwrap()
        );
        let refused = Uuid::new_v4();
        h.api(
            "DELETE",
            &format!("/api/run-requests/{refused}"),
            Value::Null,
        );
        assert_eq!(
            h.http(
                "POST",
                &endpoint,
                json!({"prompt":"late","request_id":refused})
            )
            .0,
            409
        );
        assert_eq!(
            h.api(
                "GET",
                &format!("/api/sessions/{session}/forks"),
                Value::Null
            ),
            json!([])
        );
        let payload = json!({"prompt":"branch","request_id":Uuid::new_v4()});
        let fork = h.api("POST", &endpoint, payload.clone());
        let branch = h.wait(&fork["run"], &["completed"]);
        let fork_id = branch["run"]["session_id"].as_str().unwrap();
        assert_ne!(fork_id, session);
        h.ok(&["daemon", "restart"]);
        let replay = h.api("POST", &endpoint, payload.clone());
        assert_eq!(replay["fork"]["id"], fork_id);
        assert_eq!(replay["run"]["run_id"], fork["run"]["run_id"]);
        let next = h.start(agent, "branch continuation", Some(fork_id));
        let next = h.wait(&next, &["completed"]);
        assert_eq!(
            next["run"]["acp_session_id"],
            branch["run"]["acp_session_id"]
        );
        let forks = h.api(
            "GET",
            &format!("/api/sessions/{session}/forks"),
            Value::Null,
        );
        assert!(forks.to_string().contains(fork_id));
        h.api("DELETE", &format!("/api/chat-forks/{fork_id}"), Value::Null);
        assert_ne!(h.http("POST", &endpoint, payload).0, 200);
        assert!(
            !h.api(
                "GET",
                &format!("/api/sessions/{session}/forks"),
                Value::Null
            )
            .to_string()
            .contains(fork_id)
        );
        assert_eq!(h.get(&first["run"])["run"]["state"], "completed");
    }
}

#[test]
fn private_chat_instructions_make_rein_context_conditional() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("pi", "chat-agent");
    h.add_acp("pi", "main-agent");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"main-agent","automatic":false}),
    );
    for name in ["chat-agent", "main-agent"] {
        let run = h.start(name, "hello", None);
        assert_eq!(
            h.wait(&run, &["completed", "failed"])["run"]["state"],
            "completed"
        );
    }
    let traces = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let prompts: Vec<Value> = traces
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| entry["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    for (prompt, role) in prompts.iter().zip(["Chat", "System"]) {
        let blocks = prompt["details"]["prompt"].as_array().unwrap();
        assert_eq!(blocks.last().unwrap()["text"], "hello");
        let instructions = blocks[0]["text"].as_str().unwrap();
        assert!(instructions.contains(&format!("Rein execution role: {role}")));
        assert!(instructions.contains("Respond directly to ordinary conversation."));
        assert!(instructions.contains("Only when the user's request needs a Rein operation or saved memory, run rein context --json"));
        assert!(!instructions.contains("Use the scoped rein CLI and run rein context --json"));
        assert_eq!(
            instructions.contains("rein-platform skill"),
            role == "System"
        );
    }
}

#[test]
fn project_and_agent_instructions_are_frozen_for_acp_session_rebuild() {
    for provider in ["pi", "codex"] {
        let h = Harness::new();
        h.ok(&["daemon", "start"]);
        h.add_acp(provider, provider);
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
        let prompt_entries: Vec<Value> = trace
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|entry| entry["method"] == "session/prompt")
            .collect();
        assert_eq!(prompt_entries.len(), 3);
        assert!(
            prompt_entries[0]["details"]["prompt"]
                .to_string()
                .contains("Project rules A.")
        );
        assert!(
            prompt_entries[0]["details"]["prompt"]
                .to_string()
                .contains("Agent preference A.")
        );
        assert!(
            prompt_entries[2]["details"]["prompt"]
                .to_string()
                .contains("Project rules B.")
        );
        assert!(
            prompt_entries[2]["details"]["prompt"]
                .to_string()
                .contains("Agent preference B.")
        );
        h.sql(&format!(
            "UPDATE local_sessions SET acp_id=NULL,blocked=0 WHERE id='{session}'"
        ));
        assert_eq!(chat(requirement)["session_id"], session);
        let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
        let last = trace
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .rfind(|entry| entry["method"] == "session/prompt")
            .unwrap();
        assert!(
            last["details"]["prompt"]
                .to_string()
                .contains("Project rules A.")
        );
        assert!(
            last["details"]["prompt"]
                .to_string()
                .contains("Agent preference A.")
        );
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
    h.add_acp("pi", "holder");
    h.add_acp("codex", "coder");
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
fn acp_agent_defaults_are_independent_of_provider_and_verified_on_execution() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for agent in ["fast", "deep"] {
        h.add_acp("arbitrary", agent);
        h.ok(&["agent", "probe", agent]);
    }
    h.ok(&[
        "agent", "update", "fast", "--model", "small", "--effort", "low",
    ]);
    h.ok(&[
        "agent", "update", "deep", "--model", "large", "--effort", "high",
    ]);
    for (agent, model, thought) in [("fast", "small", "low"), ("deep", "large", "high")] {
        let run = h.start(agent, "normal", None);
        let result = h.wait(&run, &["completed", "failed"]);
        assert_eq!(result["run"]["state"], "completed", "{result}");
        assert_eq!(result["run"]["effective_config"][0]["currentValue"], model);
        assert_eq!(
            result["run"]["effective_config"][1]["currentValue"],
            thought
        );
    }
    h.ok(&["agent", "update", "fast", "--effort", "high"]);
    let invalid = h.start("fast", "invalid configuration", None);
    assert_eq!(
        h.wait(&invalid, &["failed", "completed"])["run"]["state"],
        "failed"
    );
    let deep = h.start("deep", "unchanged", None);
    assert_eq!(
        h.wait(&deep, &["completed"])["run"]["effective_config"][0]["currentValue"],
        "large"
    );
    assert_eq!(
        h.http("GET", "/api/agent-types/arbitrary", Value::Null).0,
        404
    );
}

#[test]
fn agent_type_defaults_apply_only_to_new_rein_sessions() {
    let h = Harness::new();
    let home = h.0.path();
    let native_config = home.join(".codex/config.toml");
    std::fs::create_dir_all(native_config.parent().unwrap()).unwrap();
    let original = "model = \"native\"\n";
    std::fs::write(&native_config, original).unwrap();
    let launcher = home.join("codex");
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$REIND_HOME/launches\"\nexec \"{}\"\n",
            support::fake_agent()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    h.ok(&["daemon", "start"]);
    h.ok(&[
        "agent",
        "add",
        "coder",
        "--provider",
        "codex",
        "--command",
        launcher.to_str().unwrap(),
    ]);
    h.ok(&["agent", "up", "coder"]);
    let save = |defaults: Value| {
        h.api(
            "PUT",
            "/api/agent-type-defaults",
            json!({"defaults":{"codex":defaults}}),
        );
    };
    let run = |session: Option<&str>| {
        let run = h.start("coder", "hello", session);
        let result = h.wait(&run, &["completed", "failed"]);
        assert_eq!(result["run"]["state"], "completed", "{result}");
        result["run"].clone()
    };
    save(json!({
        "model":"small", "reasoning_effort":"low", "permissions":"workspace_write",
        "bypass_sandbox":true, "bypass_sandbox_args":["--session-only"]
    }));
    let first = run(None);
    let session = first["session_id"].as_str().unwrap();
    save(json!({"model":"large", "reasoning_effort":"high", "permissions":"read_only"}));
    h.ok(&["daemon", "stop"]);
    h.ok(&["daemon", "start"]);
    h.sql(&format!("UPDATE acp_session_config SET sandbox_bypass=NULL WHERE session_id='{session}'"));
    let resumed = run(Some(session));
    let fresh = run(None);
    for old in [&first, &resumed] {
        assert_eq!(old["effective_config"][0]["currentValue"], "small");
        assert_eq!(old["effective_config"][1]["currentValue"], "low");
        assert_eq!(old["requested_config"]["permissions"], "workspace_write");
    }
    assert_eq!(fresh["effective_config"][0]["currentValue"], "large");
    assert_eq!(fresh["effective_config"][1]["currentValue"], "high");
    assert_eq!(fresh["requested_config"]["permissions"], "read_only");
    let launches = std::fs::read_to_string(home.join("launches")).unwrap();
    assert_eq!(
        launches.lines().collect::<Vec<_>>(),
        ["", "", ""]
    );
    assert_eq!(std::fs::read_to_string(native_config).unwrap(), original);
}

#[test]
fn acp_agents_expose_only_bundled_rein_skills() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("anything", "coder");
    let custom = h.0.path().join("coder/.agents/skills/third-party");
    std::fs::create_dir_all(&custom).unwrap();
    std::fs::write(
        custom.join("SKILL.md"),
        "---\nname: third-party\ndescription: external skill\n---\n",
    )
    .unwrap();
    let skills = h.api("GET", "/api/agents/coder/skills", Value::Null);
    let names = skills["names"].as_array().unwrap();
    assert!(names.contains(&json!("rein-platform")) && names.contains(&json!("rein-spec")));
    assert!(!names.contains(&json!("third-party")));
    assert!(
        !h.run(&["agent", "skill", "disable", "coder", "rein-spec"])
            .status
            .success()
    );
    assert!(custom.join("SKILL.md").is_file());
}

#[test]
fn bundled_skill_refresh_preserves_customized_manifest_and_uses_consent() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let path = h.0.path().join("skills/rein-spec/SKILL.md");
    let custom = "---\nname: rein-spec\ndescription: User customization\n---\nCustom text";
    std::fs::write(&path, custom).unwrap();
    let api = "/api/agents/coder/skills";
    assert_eq!(h.http("POST", api, json!({"confirmed":false})).0, 400);
    h.api("POST", api, json!({"confirmed":true}));
    h.ok(&["daemon", "restart"]);
    assert_eq!(std::fs::read_to_string(path).unwrap(), custom);
    assert_eq!(h.api("GET", api, Value::Null)["rein_spec_installed"], true);
}

#[test]
fn bundled_skills_refuse_symlinked_directories_and_preserve_incomplete_files() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let root = h.0.path().join("skills/rein-spec");
    std::fs::write(root.join("SKILL.md"), "user draft").unwrap();
    h.api(
        "POST",
        "/api/agents/coder/skills",
        json!({"confirmed":true}),
    );
    assert_eq!(
        std::fs::read_to_string(root.join("SKILL.md")).unwrap(),
        "user draft"
    );
    assert_eq!(
        h.api("GET", "/api/agents/coder/skills", Value::Null)["rein_spec_installed"],
        false
    );
    let external = tempfile::tempdir().unwrap();
    std::fs::remove_dir_all(root.join("references")).unwrap();
    std::os::unix::fs::symlink(external.path(), root.join("references")).unwrap();
    assert_eq!(
        h.http(
            "POST",
            "/api/agents/coder/skills",
            json!({"confirmed":true})
        )
        .0,
        400
    );
    assert!(std::fs::read_dir(external.path()).unwrap().next().is_none());
}

#[test]
fn single_agent_can_plan_code_and_review_sequentially() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("pi", "solo");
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
    h.add_acp("pi", "planner");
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
    assert_eq!(record["prompt"], "大文件导出崩溃");
    assert_eq!(record["run"]["spec_turn"]["kind"], "bugfix");
    assert_eq!(record["run"]["spec_turn"]["phase"], "requirements");
    assert_eq!(record["run"]["working_directory"], h.0.path().canonicalize().unwrap().to_str().unwrap());
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    assert!(trace.lines().any(|line| {
        let entry: Value = serde_json::from_str(line).unwrap();
        entry["details"]["prompt"]
            .to_string()
            .contains("Use the product's public terms.")
    }));
    let delivered: Vec<Value> = trace.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|entry| entry["method"] == "session/prompt")
        .collect();
    assert_eq!(delivered[0]["details"]["prompt"].as_array().unwrap().last().unwrap()["text"], record["prompt"]);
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
    let endpoint = format!("/api/specs/{id}/chat");
    let revision = h.api("GET", &endpoint, Value::Null)["revision"].clone();
    assert!(revision.is_string());
    for _ in 0..8 {
        assert_eq!(h.api("GET", &endpoint, Value::Null)["revision"], revision);
    }
    let first = h.api(
        "POST",
        &endpoint,
        json!({"prompt":"先澄清","request_id":Uuid::new_v4(),"revision":revision}),
    );
    h.wait(&first["run"], &["completed"]);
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
    assert_ne!(h.api("GET", &endpoint, Value::Null)["revision"], revision);
    let stale = h.http(
        "POST",
        &endpoint,
        json!({"prompt":"stale","revision":revision,"request_id":Uuid::new_v4()}),
    );
    assert_eq!(stale.0, 400);
    assert!(
        stale.1["error"].as_str().unwrap().contains("Spec 阶段"),
        "{stale:?}"
    );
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
        409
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
        h.add_acp(provider, name);
    }
    let coder_path = h.0.path().join("agents/coder.json");
    let mut coder_cfg: Value =
        serde_json::from_slice(&std::fs::read(&coder_path).unwrap()).unwrap();
    coder_cfg["permissions"] = json!("workspace_write");
    std::fs::write(&coder_path, coder_cfg.to_string()).unwrap();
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
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let instructions = trace.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|event| event["method"] == "session/prompt"
            && event["details"]["session_id"] == record["run"]["acp_session_id"])
        .unwrap()["details"]["prompt"].to_string();
    assert!(instructions.contains("Run browser tests headlessly by default"));
    assert!(instructions.contains("connect to the user's running browser"));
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
    h.api("POST", &format!("/api/runs/{run_id}/reply"), json!({"attempt_id":record["run"]["attempt_id"],"interaction_id":interaction["event"]["interaction_id"],"command_id":Uuid::new_v4(),"response":{"option_id":"allow"}}));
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
fn spec_recovers_from_codex_writer_conflict_before_sending_the_prompt() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("codex", "planner");
    let config_path = h.0.path().join("agents/planner.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
    config["env"]["REIN_FAKE_ACP_VERSION"] = json!("2");
    config["env"]["REIN_FAKE_ACTIVE_WRITER"] = json!("1");
    std::fs::write(config_path, config.to_string()).unwrap();
    h.api("POST", "/api/agents/roles", json!({"main_agent":"planner"}));
    let (id, _) = planned_spec(&h);
    let chat = |prompt: &str| {
        let run = h.api(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":prompt,"request_id":Uuid::new_v4()}),
        );
        let result = h.wait(&run["run"], &["completed", "failed"]);
        assert_eq!(result["run"]["state"], "completed", "{result}");
        result
    };
    let first = chat("比较四套草稿");
    h.ok(&["daemon", "restart"]);
    let second = chat("四套都要");
    assert_eq!(first["run"]["session_id"], second["run"]["session_id"]);
    assert_ne!(first["run"]["acp_session_id"], second["run"]["acp_session_id"]);
    assert!(second["events"].as_array().unwrap().iter().any(|e| {
        e["event"]["type"] == "session_recovery" && e["event"]["method"] == "rebuild"
    }));
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let prompts: Vec<Value> = trace.lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|e| e["method"] == "session/prompt")
        .collect();
    assert_eq!(prompts.len(), 2);
    let blocks = &prompts[1]["details"]["blocks"];
    assert!(blocks.to_string().contains("比较四套草稿"));
    assert_eq!(blocks.to_string().matches("四套都要").count(), 1);
    assert_eq!(prompts[1]["details"]["prompt"], "四套都要");
}

#[test]
fn spec_chat_revisions_rewind_and_require_a_choice_for_existing_next_documents() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("pi", "planner");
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
    h.add_acp("pi", "coder");
    h.add_acp("codex", "reviewer");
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
    h.add_acp("codex", "coder");
    let coder_path = h.0.path().join("agents/coder.json");
    let mut coder_cfg: Value =
        serde_json::from_slice(&std::fs::read(&coder_path).unwrap()).unwrap();
    coder_cfg["permissions"] = json!("workspace_write");
    std::fs::write(&coder_path, coder_cfg.to_string()).unwrap();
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
    assert_eq!(record["run"]["spec_revision"], revision);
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
    assert_ne!(applied["specs"][0]["execution_revision"], revision);
    let historical_file = h.0.path().join("historical-checkpoint.md");
    std::fs::write(
        &historical_file,
        "# Historical task evidence\n\nSaved via --file.\n",
    )
    .unwrap();
    let historical_checkpoint: Value = serde_json::from_str(&h.ok(&[
        "context",
        "checkpoint",
        "save",
        "--run",
        run_id,
        "--file",
        historical_file.to_str().unwrap(),
        "--json",
    ]))
    .unwrap();
    assert_eq!(
        historical_checkpoint["checkpoint"]["spec_revision"],
        revision
    );
    assert!(
        historical_checkpoint["checkpoint"]["content"]
            .as_str()
            .unwrap()
            .contains("Historical task evidence")
    );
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
            "command_id":Uuid::new_v4(),"response":{"option_id":"allow"}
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
    h.add_acp("pi", "coder");
    h.add_acp("codex", "reviewer");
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
    let first_task = state["tasks"][0]["id"].as_str().unwrap();
    h.ok(&[
        "todo",
        "configure",
        first_task,
        "--agent",
        "coder",
        "--model",
        "small",
        "--thought-level",
        "low",
        "--json",
    ]);
    let configured = h.api("GET", &format!("/api/tasks/{first_task}"), Value::Null);
    assert_eq!(configured["task"]["preferred_agent"], "coder");
    assert_eq!(configured["task"]["config"]["model"], "small");
    let mut enabled = settings;
    enabled["automatic"] = json!(true);
    h.api("POST", "/api/agents/roles", enabled.clone());
    let built = h.wait_workflow(|s| s["specs"][0]["phase"] == "ready_verification");
    assert_eq!(built["tasks"].as_array().unwrap().len(), 2);
    assert!(
        built["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["status"] == "done" && t["agent_id"] == "coder")
    );
    let configured_run = built["tasks"][0]["last_run_id"].as_str().unwrap();
    let execution = h.api("GET", &format!("/api/runs/{configured_run}"), Value::Null);
    assert_eq!(
        execution["run"]["effective_config"][0]["currentValue"],
        "small"
    );
    assert_eq!(
        execution["run"]["effective_config"][1]["currentValue"],
        "low"
    );
    let first_id = built["tasks"][0]["id"].clone();
    std::fs::write(
        directory.join("review-fail-once"),
        first_id.as_str().unwrap(),
    )
    .unwrap();
    enabled["automatic"] = json!(false);
    h.api("POST", "/api/agents/roles", enabled.clone());
    h.api(
        "POST",
        &format!("/api/specs/{id}/action"),
        json!({"action":"submit_verification"}),
    );
    let pending = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["role"] == "review")
    });
    let review = pending["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["role"] == "review")
        .unwrap();
    let rid = review["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{rid}/action"),
        json!({"action":"start"}),
    );
    let paused = h.wait_workflow(|s| {
        s["tasks"].as_array().unwrap().iter().any(|t| {
            t["id"] == first_id
                && t["status"] == "todo"
                && t["attempt"] == 1
                && t["handoffs"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|h| h["kind"] == "repair")
        })
    });
    let failed = paused["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == rid)
        .unwrap();
    assert_eq!(failed["result"]["outcome"], "failed");
    let repair = paused["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == first_id)
        .unwrap();
    assert_eq!(repair["manual"], false);
    assert!(
        directory
            .join(
                repair["handoffs"].as_array().unwrap().last().unwrap()["file"]
                    .as_str()
                    .unwrap()
            )
            .is_file()
    );
    h.crash_and_restart();
    let recovered = h.workflow();
    assert_eq!(recovered["tasks"], paused["tasks"]);
    eprintln!(
        "spec={id} review={rid} review_run={} repair_task={first_id} attempt=1 task_count={}",
        failed["last_run_id"],
        recovered["tasks"].as_array().unwrap().len()
    );
    enabled["automatic"] = json!(true);
    h.api("POST", "/api/agents/roles", enabled);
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
    h.add_acp("pi", "coder");
    h.add_acp("codex", "reviewer");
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
    h.add_acp("pi", "coder");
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
    h.add_acp("pi", "coder");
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
    h.add_acp("pi", "coder");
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
    h.add_acp("pi", "coder");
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
            "name":"api-agent", "provider":"pi", "command":support::fake_agent(), "directory":h.0.path(), "enabled":true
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
    h.add_acp("pi", "helper");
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
    assert!(
        !h.run(&[
            "agent",
            "add",
            "helper",
            "--command",
            support::fake_agent()
        ])
        .status
        .success()
    );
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
    h.ok(&[
        "agent",
        "add",
        "second",
        "--provider",
        "codex",
        "--command",
        support::fake_agent(),
    ]);
    for flag in ["--a2a", "-a2a", "--token-env"] {
        assert!(
            !h.run(&["agent", "add", "codex", "remote", flag, "value"])
                .status
                .success()
        );
    }
    assert!(
        !h.run(&[
            "agent",
            "add",
            "../unsafe",
            "--command",
            support::fake_agent()
        ])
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
fn acp_streams_resume_after_restart_and_idempotency() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for provider in ["pi", "codex"] {
        h.add_acp(provider, provider);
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
            409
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
                .any(|e| e["event"]["text"] == "fake response" && e["event"]["complete"] == true)
        );
        assert_eq!(events.last().unwrap()["event"]["execution_stopped"], true);
        let mut config: Value =
            serde_json::from_str(&h.ok(&["agent", "inspect", provider])).unwrap();
        config["model"] = json!("small");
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
            next["run"]["acp_session_id"],
            record["run"]["acp_session_id"]
        );
        assert!(
            next["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["event"]["text"] == "fake response")
        );
        let history = h.api(
            "GET",
            &format!("/api/agents/{provider}/history"),
            Value::Null,
        );
        assert_eq!(history["runs"].as_array().unwrap().len(), 2);
        assert_eq!(next["run"]["effective_config"][0]["currentValue"], "small");
        assert!(
            next["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["event"]["type"] == "session_recovery"
                    && event["event"]["method"] == "resume")
        );
    }
    h.ok(&["daemon", "stop"]);
    h.processes_stopped();
}

#[test]
fn acp_approvals_allow_concurrent_http_requests() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for provider in ["pi", "codex"] {
        h.add_acp(provider, provider);
        let path = h.0.path().join(format!("agents/{provider}.json"));
        let mut cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        cfg["permissions"] = json!("workspace_write");
        std::fs::write(&path, cfg.to_string()).unwrap();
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
        assert_eq!(interaction["method"], "session/request_permission");
        let response = json!({"option_id":"allow"});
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
        h.add_acp(provider, provider);
        let path = h.0.path().join("agents").join(format!("{provider}.json"));
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["timeouts"]["cancel_grace_seconds"] = json!(1);
        std::fs::write(path, config.to_string()).unwrap();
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
fn turn_timeout_terminates_the_agent_and_its_descendant() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let mut config: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    config["timeouts"]["turn_seconds"] = json!(1);
    config["timeouts"]["cancel_grace_seconds"] = json!(1);
    h.api("PUT", "/api/agents/coder", config);
    let run = h.start("coder", "child", None);
    let record = h.wait(&run, &["failed", "completed", "cancelled"]);
    assert!(h.0.path().join("tool.pid").is_file(), "{record}");
    assert_eq!(record["run"]["state"], "failed", "{record}");
    h.processes_stopped();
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

#[test]
fn console_sse_keeps_old_active_run_and_subscribed_session_after_21_new_runs() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "worker");
    let gate = h.0.path().join("before-approval");
    std::fs::write(&gate, "").unwrap();
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "worker"])).unwrap();
    cfg["env"]["REIN_FAKE_APPROVAL_BARRIER"] = json!(gate);
    h.api("PUT", "/api/agents/worker", cfg);
    let run = h.start("worker", "approval", None);
    let active = h.wait(&run, &["running"]);
    let id = run["run_id"].as_str().unwrap();
    let session = run["session_id"].as_str().unwrap();
    h.sql(&format!("INSERT INTO local_runs(id,request_id,agent_id,session_id,prompt,snapshot,version)
        SELECT 'new-'||n,'request-'||n,agent_id,'session-'||n,'new',
        json_set(snapshot,'$.state','completed','$.run_id','new-'||n,'$.session_id','session-'||n,'$.last_sequence',0),1
        FROM local_runs, (WITH RECURSIVE nums(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM nums WHERE n<21) SELECT n FROM nums)
        WHERE id='{id}'"));
    let url = h.url();
    let client_id = Uuid::new_v4();
    h.api(
        "POST",
        "/api/events/subscriptions",
        json!({"client_id":client_id,"agents":["worker"],"sessions":[session]}),
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let mut response = runtime.block_on(async {
        reqwest::get(format!("{url}/api/events?client_id={client_id}"))
            .await
            .unwrap()
    });
    let mut buffer = Vec::new();
    let mut seen = false;
    loop {
        let (name, event) = runtime.block_on(next_event(&mut response, &mut buffer));
        if name != "agent_update" {
            continue;
        }
        let record = &event["record"];
        if record["run"]["run_id"] == id {
            assert_eq!(record["run"]["state"], "running");
            assert!(
                record["run"]["last_sequence"].as_u64() >= active["run"]["last_sequence"].as_u64()
            );
            seen = true;
        }
        if record["run"]["run_id"] == "new-21" {
            break;
        }
    }
    assert!(seen, "active Run was evicted by recent history");
    // A reconnect may open the new stream before the old connection finishes cleanup.
    let mut replacement = runtime.block_on(async {
        reqwest::get(format!("{url}/api/events?client_id={client_id}"))
            .await
            .unwrap()
    });
    drop(response);
    buffer.clear();
    std::fs::remove_file(gate).unwrap();
    let pending = h.wait(&run, &["waiting_approval"]);
    let mut approval_seen = false;
    loop {
        let (name, event) = runtime.block_on(next_event(&mut replacement, &mut buffer));
        let record = &event["record"];
        if name != "agent_update" || record["run"]["run_id"] != id {
            continue;
        }
        // Interaction and state changes can be delivered in separate deltas.
        approval_seen |= record["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["event"]["type"] == "interaction");
        if record["run"]["state"] == "waiting_approval" {
            assert_eq!(
                record["run"]["last_sequence"],
                pending["run"]["last_sequence"]
            );
            assert!(approval_seen);
            break;
        }
    }
    let interaction = &pending["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "interaction")
        .unwrap()["event"];
    assert_eq!(
        h.control(
            &run,
            "reply",
            json!({"interaction_id":interaction["interaction_id"],"response":{"option_id":"allow"}})
        )
        .0,
        200
    );
    let done = h.wait(&run, &["completed"]);
    assert!(
        done["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["event"]["type"] == "text")
    );
    loop {
        let (name, event) = runtime.block_on(next_event(&mut replacement, &mut buffer));
        if name == "agent_update"
            && event["record"]["run"]["run_id"] == id
            && event["record"]["run"]["state"] == "completed"
        {
            assert_eq!(
                event["record"]["run"]["last_sequence"],
                done["run"]["last_sequence"]
            );
            eprintln!(
                "run={id} approval_sequence={} terminal_sequence={} state=completed",
                pending["run"]["last_sequence"], done["run"]["last_sequence"]
            );
            break;
        }
    }
}

#[test]
fn console_state_sse_sends_snapshots_changes_and_recovers_agent_file_errors() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("pi", "helper");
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
fn default_data_directory_preserves_legacy_data() {
    let home = tempfile::tempdir().unwrap();
    let stable = home.path().join(".reind");
    std::fs::create_dir_all(&stable).unwrap();
    std::fs::write(stable.join("stable-data"), "preserve").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rein"))
            .args(args)
            .env("HOME", home.path())
            .env_remove("REIND_HOME")
            .env_remove("REIN_HOME")
            .env("REIND_HTTP_ADDR", "127.0.0.1:0")
            .output()
            .unwrap()
    };
    let start = run(&["daemon", "start"]);
    assert!(
        start.status.success(),
        "{}",
        String::from_utf8_lossy(&start.stderr)
    );
    assert!(home.path().join(".rein/daemon-http.json").is_file());
    assert!(!stable.join("daemon-http.json").exists());
    assert!(run(&["daemon", "stop"]).status.success());
    assert_eq!(
        std::fs::read_to_string(stable.join("stable-data")).unwrap(),
        "preserve"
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
fn acp_agent_settings_persist_validate_and_protect_credentials() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for name in ["first", "second"] {
        h.add_acp("custom", name);
    }
    let mut config: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "first"])).unwrap();
    config["env"] = json!({"REIN_FAKE_SENTINEL":"private-fixture"});
    config["personalization"] = json!("Follow fixture conventions");
    config["model"] = json!("small");
    config["reasoning_effort"] = json!("low");
    let saved = h.api("PUT", "/api/agents/first", config.clone());
    assert_eq!(saved["agent"]["env"]["REIN_FAKE_SENTINEL"], "[redacted]");
    let mut invalid = saved["agent"].clone();
    invalid["command"] = json!("relative/path");
    assert_eq!(h.http("PUT", "/api/agents/first", invalid).0, 400);
    let mut invalid = saved["agent"].clone();
    invalid["env"]["REIN_RUN_ACCESS"] = json!("unauthorized");
    assert_eq!(h.http("PUT", "/api/agents/first", invalid).0, 400);
    h.api("PUT", "/api/agents/first", saved["agent"].clone());
    h.ok(&["daemon", "restart"]);
    let first = h.start("first", "normal", None);
    let first = h.wait(&first, &["completed"]);
    assert_eq!(first["run"]["effective_config"][0]["currentValue"], "small");
    let second = h.start("second", "normal", None);
    let second = h.wait(&second, &["completed"]);
    assert_eq!(
        second["run"]["effective_config"][0]["currentValue"],
        "large"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&h.ok(&["agent", "inspect", "first"])).unwrap()["personalization"],
        "Follow fixture conventions"
    );
    assert!(!h.ok(&["agent", "ls", "--full"]).contains("private-fixture"));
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

    h.add_acp("pi", "helper");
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
        h.add_acp(provider, "coordinator");
        h.add_acp(provider, "target");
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
        config["env"] = json!({"REIN_TEST_OTHER_REQUIREMENT":other.to_string(),"REIN_TEST_OTHER_PROJECT":other_project.to_string(),
            "REIN_TEST_SIBLING_REQUIREMENT":sibling.to_string(),"REIN_TEST_OWN_SPEC":own_spec,"REIN_TEST_OTHER_SPEC":other_spec});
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

        let original = h.group_post(requirement, "Original context", Some("target"));
        let message = h.api("POST", &format!("/api/requirements/{requirement}/chat"), json!({
            "request_id":Uuid::new_v4(),"routing":"auto","reply_to_message_id":original["message_id"],
            "parts":[{"type":"text","text":"fixture-platform-queue"}]
        }));
        let response = h.group_reply(requirement, &message);
        let group = json_agent_reply(&h.get(&response));
        assert_eq!(group["context"]["role"], "group_coordinator");
        assert_eq!(group["context"]["message"]["reply_to"], original["message_id"]);
        assert_eq!(group["context"]["message"]["id"], message["message_id"]);
        assert!(group["context"]["message"].get("content").is_none());
        assert!(group["members"]["members"].as_array().unwrap().iter().any(|m|m["id"]=="coordinator"));
        assert!(group["unseen"]["messages"].as_array().unwrap().iter().any(|m|m["id"]==original["message_id"]), "{}", group["unseen"]);
        assert_eq!(group["again"]["messages"],json!([]));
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
        assert_eq!(
            group["reassigned"]["task"]["preferred_agent"],
            "coordinator"
        );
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
        assert_eq!(worker["own_tasks"]["tasks"].as_array().unwrap().len(), 2);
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
    h.add_acp("codex", "planner");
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
    h.add_acp("codex", "coder");
    let cli = |args: &[&str]| -> Value { serde_json::from_str(&h.ok(args)).unwrap() };
    assert_eq!(
        cli(&["agent", "update", "coder", "--effort", "high", "--json"])["effort"],
        "high"
    );
    h.ok(&["agent", "model", "list", "coder"]);
    h.ok(&["agent", "skill", "list", "coder"]);
    h.ok(&["agent", "probe", "coder"]);
    h.ok(&["agent", "capabilities", "coder"]);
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
    h.add_acp("codex", "coder");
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
    // URL-safe base64 cursors can begin with a dash. They must reach the
    // daemon's scope check instead of being parsed as an extra CLI option.
    let bad = h.run(&["spec", "list", "--cursor", "-OYj2cmzAivNqmiqcHPKZjI", "--json"]);
    assert_eq!(
        serde_json::from_slice::<Value>(&bad.stderr).unwrap()["error"]["code"],
        "INVALID_CURSOR"
    );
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
    let first = h.group_post(req, "first", None);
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
    let anchor = first["message_id"].as_str().unwrap();
    let forward = cli(&["chat", "history", "--requirement", &id, "--after", anchor, "--limit", "1"]);
    assert_eq!(forward["messages"][0]["content"], "second");
    let next = forward["pagination"]["next_cursor"].as_str().unwrap();
    let rest = cli(&["chat", "history", "--requirement", &id, "--after", anchor, "--cursor", next]);
    assert_eq!(rest["messages"][1]["content"], "fourth");
    assert_eq!(cli(&["chat","message",anchor,"--requirement",&id])["message"]["content"], "first");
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
    h.add_acp("codex", "author");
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
    assert!(agents[0].get("command").is_none());
    assert!(cli(&["agent", "ls", "--full"])[0]["command"].is_string());
    assert_eq!(
        cli(&["agent", "ls", "--count", "--group-by", "provider"])["groups"]["codex"],
        1
    );
    let skills = cli(&["agent", "skill", "list", "author", "--enabled", "true"]);
    assert_eq!(skills["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        cli(&[
            "agent",
            "skill",
            "list",
            "author",
            "--count",
            "--group-by",
            "enabled"
        ])["groups"]["true"],
        2
    );
    assert!(cli(&["agent", "skill", "list", "author", "--full"])["entries"][0]["path"].is_string());
}

#[test]
fn cli_memory_pages_omit_bodies_and_count_beyond_default_limit() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("codex", "writer");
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
    h.add_acp("codex", "principal");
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
    let read_token = || {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(entries) = std::fs::read_dir(h.0.path().join("acp-leases")) {
                for entry in entries.flatten() {
                    if entry.path().extension().is_some_and(|ext| ext == "token") {
                        return format!(
                            "Bearer {}",
                            std::fs::read_to_string(entry.path()).unwrap()
                        );
                    }
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    };
    let first = h.start("principal", "slow", None);
    h.wait(&first, &["running"]);
    let token = read_token();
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
    let second = h.start("principal", "slow", None);
    h.wait(&second, &["running"]);
    let token2 = read_token();
    assert_ne!(token, token2);
    h.wait(&second, &["completed"]);
    assert_eq!(h.token_context(Some(&token2)).0, 401);
    let third = h.start("principal", "slow", None);
    h.wait(&third, &["running"]);
    let token3 = read_token();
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
    h.add_acp("codex", "planner");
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
    h.add_acp("pi", "planner");
    h.add_acp("codex", "worker");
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
    let message = h.group_post(requirement, "fixture-coordination-start", None);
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
    h.add_acp("pi", "planner");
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

#[test]
fn agent_add_accepts_repeatable_environment_assignments() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let response = h.ok(&[
        "agent",
        "add",
        "with-env",
        "--command",
        support::fake_agent(),
        "--env",
        "REIN_FAKE_SENTINEL=old-value",
        "--env",
        "CODEX_PATH=/path with spaces/codex",
        "--env=EMPTY_VALUE=",
        "--env",
        "REIN_FAKE_SENTINEL=fixture=value with spaces",
        "--env-passthrough",
        "REIN_FAKE_TRACE",
        "--json",
        "--full",
    ]);
    let registered: Value = serde_json::from_str(&response).unwrap();
    let redacted = json!({
        "REIN_FAKE_SENTINEL": "[redacted]",
        "CODEX_PATH": "[redacted]",
        "EMPTY_VALUE": "[redacted]"
    });
    assert_eq!(registered["env"], redacted);
    assert_eq!(registered["enabled"], false);
    let saved: Value =
        serde_json::from_slice(&std::fs::read(h.0.path().join("agents/with-env.json")).unwrap())
            .unwrap();
    assert_eq!(
        saved["env"],
        json!({
            "REIN_FAKE_SENTINEL": "fixture=value with spaces",
            "CODEX_PATH": "/path with spaces/codex",
            "EMPTY_VALUE": ""
        })
    );
    assert_eq!(saved["env_passthrough"], json!(["REIN_FAKE_TRACE"]));
    let inspected: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "with-env"])).unwrap();
    assert_eq!(inspected["env"], redacted);

    for (assignment, error) in [
        ("missing-equals", "--env must be KEY=VALUE"),
        ("=value", "invalid environment variable name"),
        ("BAD-KEY=value", "invalid environment variable name"),
        ("REIND_HOME=value", "cannot be configured"),
    ] {
        let output = h.run(&[
            "agent",
            "add",
            "invalid-env",
            "--command",
            "fake-acp-agent",
            "--env",
            assignment,
        ]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains(error));
        assert!(!h.0.path().join("agents/invalid-env.json").exists());
    }

    h.ok(&["agent", "up", "with-env"]);
    let run = h.start("with-env", "env", None);
    let record = h.wait(&run, &["completed", "failed"]);
    assert_eq!(record["run"]["state"], "completed", "{record}");
    assert!(record["events"].as_array().unwrap().iter().any(|event| {
        event["event"]["text"]
            .as_str()
            .is_some_and(|text| text.contains("fixture=value with spaces"))
    }));
}

#[test]
fn acp_agent_registration_runs_streams_and_persists_configuration() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let agent = h.api(
        "POST",
        "/api/agents",
        json!({
            "name": "arbitrary", "provider": "custom-provider",
            "command": support::fake_agent(),
            "directory": h.0.path(),
            "model": "small",
            "env": {"REIN_FAKE_SENTINEL": "private-test-value"}
        }),
    );
    assert_eq!(agent["agent"]["env"]["REIN_FAKE_SENTINEL"], "[redacted]");
    let inspected: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "arbitrary"])).unwrap();
    assert_eq!(inspected["env"]["REIN_FAKE_SENTINEL"], "[redacted]");
    h.ok(&["agent", "up", "arbitrary"]);
    let run = h.start("arbitrary", "hello", None);
    let record = h.wait(&run, &["completed", "failed"]);
    assert_eq!(record["run"]["state"], "completed", "{record}");
    assert!(
        record["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "text"
                && event["event"]["text"] == "fake response"
                && event["event"]["complete"] == true),
        "{record}"
    );
    assert_eq!(
        record["run"]["effective_config"][0]["currentValue"],
        "small"
    );
    assert_eq!(record["run"]["effective_config"][1]["currentValue"], "low");
    let session = record["run"]["session_id"].as_str().unwrap();
    let next = h.start("arbitrary", "hello again", Some(session));
    let next = h.wait(&next, &["completed", "failed"]);
    assert_eq!(next["run"]["state"], "completed", "{next}");
    assert_eq!(
        record["run"]["acp_session_id"],
        next["run"]["acp_session_id"]
    );
}

#[test]
fn acp_probe_stages_distinguish_launch_initialize_and_session_failures() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let no_exec = h.0.path().join("not executable");
    std::fs::write(&no_exec, "fixture").unwrap();
    let missing = h.0.path().join("missing command");
    let executable = std::path::Path::new(support::fake_agent());
    for (name, command, env, stage, reason) in [
        (
            "missing",
            missing.as_path(),
            json!({}),
            "command",
            "command_missing",
        ),
        (
            "no-exec",
            no_exec.as_path(),
            json!({}),
            "command",
            "not_executable",
        ),
        (
            "argument",
            executable,
            json!({"REIN_FAKE_BAD_ARGUMENT":"1"}),
            "initialize",
            "arguments",
        ),
        (
            "version",
            executable,
            json!({"REIN_FAKE_UNSUPPORTED_VERSION":"1"}),
            "initialize",
            "protocol",
        ),
        (
            "timeout",
            executable,
            json!({"REIN_FAKE_PROBE_HANG":"1"}),
            "initialize",
            "timeout",
        ),
        (
            "auth",
            executable,
            json!({"REIN_FAKE_AUTH_FAIL_SESSION":"1"}),
            "session_new",
            "authentication",
        ),
    ] {
        h.api("POST","/api/agents",json!({"name":name,"command":command,"args":["invalid-option"],"env":env,"timeouts":{"startup_seconds":1}}));
        let response = h.http("POST", &format!("/api/agents/{name}/probe"), Value::Null);
        assert_eq!(response.0, 400, "{name}");
        let cap = h.api(
            "GET",
            &format!("/api/agents/{name}/capabilities"),
            Value::Null,
        );
        assert_eq!(cap["diagnostic"]["failure_stage"], stage, "{name}");
        assert_eq!(cap["diagnostic"]["reason"], reason, "{name}: {cap}");
        if name == "argument" {
            assert_eq!(cap["diagnostic"]["argument_index"], 0, "{cap}");
            let output = h.run(&["agent", "probe", name, "--json"]);
            assert!(!output.status.success());
            let error: Value = serde_json::from_slice(&output.stderr).unwrap();
            assert_eq!(error["error"]["code"], "ACP_PROBE_ARGUMENTS");
            assert!(
                error["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("第 1 个启动参数")
            );
        }
        assert!(cap["diagnostic"]["next_step"].is_string());
        assert!(cap["config_options"].as_array().unwrap().is_empty());
    }
    let mut auth: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "auth"])).unwrap();
    auth["env"] = json!({});
    h.api("PUT", "/api/agents/auth", auth);
    let ready = h.api("POST", "/api/agents/auth/probe", Value::Null);
    assert_eq!(ready["diagnostic"]["stage"], "session_new");
    assert!(ready["diagnostic"]["failure_stage"].is_null());
}

#[test]
fn acp_probe_generic_command_and_first_reply_have_distinct_stages() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let launcher = h.0.path().join("agent with spaces");
    std::fs::write(
        &launcher,
        format!(
            r#"#!/bin/sh
test "$1" = "two words" || exit 2
exec "{}"
"#,
            support::fake_agent()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
    h.ok(&[
        "agent",
        "add",
        "generic",
        "--command",
        launcher.to_str().unwrap(),
        "--arg",
        "two words",
        "--env",
        "REIN_FAKE_NO_CONFIG_OPTIONS=1",
    ]);
    h.ok(&["agent", "up", "generic"]);
    let path = "/api/agents/generic/capabilities";
    assert_eq!(
        h.api("GET", path, Value::Null)["diagnostic"]["stage"],
        "registered"
    );
    let probe: Value =
        serde_json::from_str(&h.ok(&["agent", "probe", "generic", "--json"])).unwrap();
    assert_eq!(probe["diagnostic"]["stage"], "session_new");
    assert_eq!(probe["diagnostic"]["protocol"], 1);
    assert_eq!(probe["config_options"], json!([]));
    let run = h.start("generic", "hello", None);
    assert_eq!(
        h.wait(&run, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    assert_eq!(
        h.api("GET", path, Value::Null)["diagnostic"]["stage"],
        "first_reply"
    );
    assert_eq!(
        h.api("POST", "/api/agents/generic/probe", Value::Null)["diagnostic"]["stage"],
        "first_reply"
    );
}

#[test]
fn acp_probe_superseded_result_cannot_restore_stale_capabilities() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let gate = h.0.path().join("probe-gate");
    std::fs::write(&gate, "").unwrap();
    let cwd = h.0.path().join("second-workspace");
    std::fs::create_dir(&cwd).unwrap();
    let mut cfg = json!({
        "name":"slow", "command":support::fake_agent(),
        "env":{"REIN_FAKE_PROBE_BARRIER":gate}
    });
    h.api("POST", "/api/agents", cfg.clone());
    let probe = "/api/agents/slow/probe";
    let capabilities = "/api/agents/slow/capabilities";
    thread::scope(|scope| {
        let old = scope.spawn(|| h.api("POST", probe, Value::Null));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !gate.with_extension("ready").exists() {
            assert!(Instant::now() < deadline, "old probe never initialized");
            thread::sleep(Duration::from_millis(10));
        }
        cfg["env"] = json!({"REIN_FAKE_NO_CONFIG_OPTIONS":"1","FIXTURE_ACCOUNT":"second"});
        cfg["directory"] = json!(cwd);
        h.api("PUT", "/api/agents/slow", cfg.clone());
        let current = h.api("POST", probe, Value::Null);
        assert_eq!(current["config_options"], json!([]));
        assert_eq!(
            current["diagnostic"]["directory"],
            json!(cwd.canonicalize().unwrap())
        );
        std::fs::remove_file(&gate).unwrap();
        assert_eq!(old.join().unwrap()["stale"], true);
        assert_eq!(h.api("GET", capabilities, Value::Null), current);
    });
    std::fs::remove_dir(&cwd).unwrap();
    assert_eq!(h.http("POST", probe, Value::Null).0, 400);
    let diagnostic = h.api("GET", capabilities, Value::Null);
    assert_eq!(diagnostic["diagnostic"]["reason"], "directory");
    assert!(!cwd.exists());
}

#[test]
fn acp_probe_cache_expires_after_binary_upgrade_or_catalog_age() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let old = h.0.path().join("old-agent");
    let new = h.0.path().join("new-agent");
    let executable = support::fake_agent();
    for path in [&old, &new] {
        std::fs::write(path, format!("#!/bin/sh\nexec '{executable}' \"$@\"\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let launcher = h.0.path().join("launcher");
    let binary_override = h.0.path().join("binary-override");
    std::os::unix::fs::symlink(&old, &launcher).unwrap();
    std::os::unix::fs::symlink(&old, &binary_override).unwrap();
    h.api(
        "POST",
        "/api/agents",
        json!({
            "name": "upgrade-cache", "command": launcher,
            "env": {"CODEX_PATH": binary_override}
        }),
    );
    let probe = || h.api("POST", "/api/agents/upgrade-cache/probe", Value::Null);
    let capabilities = || h.api("GET", "/api/agents/upgrade-cache/capabilities", Value::Null);
    assert_eq!(probe()["stale"], false);

    // A versioned symlink can change without modifying any Agent JSON fields.
    std::fs::remove_file(&binary_override).unwrap();
    std::os::unix::fs::symlink(&new, &binary_override).unwrap();
    assert_eq!(capabilities()["stale"], true);
    assert_eq!(probe()["stale"], false);

    std::fs::remove_file(&launcher).unwrap();
    std::os::unix::fs::symlink(&new, &launcher).unwrap();
    assert_eq!(capabilities()["stale"], true);
    assert_eq!(probe()["stale"], false);

    h.sql("UPDATE acp_agent_capabilities SET probed_at='2000-01-01T00:00:00Z' WHERE agent_id='upgrade-cache'");
    assert_eq!(capabilities()["stale"], true);
    assert_eq!(probe()["stale"], false);
}

#[test]
fn acp_probe_and_session_config_share_console_and_cli_state() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("custom", "coder");
    let initial: Value =
        serde_json::from_str(&h.ok(&["agent", "probe", "coder", "--json"])).unwrap();
    assert_eq!(initial["initialized"]["protocolVersion"], 1);
    assert_eq!(initial["config_options"][0]["category"], "model");
    let cached = h.api("GET", "/api/agents/coder/capabilities", Value::Null);
    assert_eq!(cached["config_options"], initial["config_options"]);
    let models: Value =
        serde_json::from_str(&h.ok(&["agent", "models", "coder", "--json"])).unwrap();
    assert_eq!(models["options"][0]["category"], "model");
    let first = h.start("coder", "hello", None);
    let first = h.wait(&first, &["completed", "failed"]);
    assert_eq!(first["run"]["state"], "completed", "{first}");
    let session = first["run"]["session_id"].as_str().unwrap();
    let set: Value = serde_json::from_str(&h.ok(&[
        "session", "config", "set", session, "--model", "small", "--json",
    ]))
    .unwrap();
    assert_eq!(set["desired"]["model"], "small");
    let second = h.start("coder", "next", Some(session));
    let second = h.wait(&second, &["completed", "failed"]);
    assert_eq!(second["run"]["state"], "completed", "{second}");
    assert_eq!(
        second["run"]["effective_config"][0]["currentValue"],
        "small"
    );
    assert_eq!(second["run"]["effective_config"][1]["currentValue"], "low");
    let separate = h.start("coder", "another session", None);
    let separate = h.wait(&separate, &["completed", "failed"]);
    assert_eq!(
        separate["run"]["effective_config"][0]["currentValue"],
        "large"
    );
    let current = h.api(
        "GET",
        &format!("/api/sessions/{session}/config"),
        Value::Null,
    );
    assert_eq!(current["desired"]["model"], "small");
    assert_eq!(current["effective"][0]["currentValue"], "small");
    let overridden: Value = serde_json::from_str(&h.ok(&[
        "run",
        "start",
        "coder",
        "once",
        "--session",
        session,
        "--model",
        "large",
        "--json",
    ]))
    .unwrap();
    let overridden = h.wait(&overridden["run"], &["completed", "failed"]);
    assert_eq!(
        overridden["run"]["effective_config"][0]["currentValue"],
        "large"
    );
    let unchanged = h.api(
        "GET",
        &format!("/api/sessions/{session}/config"),
        Value::Null,
    );
    assert_eq!(unchanged["desired"]["model"], "small");
    h.ok(&["session", "config", "reset", session]);
    let reset = h.api(
        "GET",
        &format!("/api/sessions/{session}/config"),
        Value::Null,
    );
    assert!(reset["desired"]["model"].is_null());
}

#[test]
fn acp_guidance_queues_and_interrupts_with_durable_turn_configuration() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    for (prompt, interrupt) in [("slow", false), ("cancel", true)] {
        let run = h.start("coder", prompt, None);
        h.wait(&run, &["running"]);
        let session = run["session_id"].as_str().unwrap();
        h.api(
            "PUT",
            &format!("/api/sessions/{session}/config"),
            json!({"config":{"model":"small"}}),
        );
        let (status, ack) = h.control(
            &run,
            "instruction",
            json!({"instruction":"follow up","interrupt":interrupt}),
        );
        assert_eq!(status, 200, "{ack}");
        h.api(
            "PUT",
            &format!("/api/sessions/{session}/config"),
            json!({"config":{"model":"large"}}),
        );
        let completed = h.wait(&run, &["completed", "failed", "cancelled"]);
        assert_eq!(completed["run"]["state"], "completed", "{completed}");
        let turns: Vec<_> = completed["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|event| event["event"]["type"] == "turn_finished")
            .collect();
        assert_eq!(turns.len(), 2);
        assert_eq!(
            turns[0]["event"]["turn"]["state"],
            if interrupt { "cancelled" } else { "completed" }
        );
        assert_eq!(turns[1]["event"]["turn"]["state"], "completed");
        assert_eq!(
            completed["run"]["effective_config"][0]["currentValue"],
            "small"
        );
    }
}

#[test]
fn acp_reuses_scoped_process_without_reusing_execution_token() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let read_token = || {
        let dir = h.0.path().join("acp-leases");
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    if entry.path().extension().is_some_and(|ext| ext == "token") {
                        assert_eq!(
                            entry.metadata().unwrap().permissions().mode() & 0o777,
                            0o600
                        );
                        return std::fs::read_to_string(entry.path()).unwrap();
                    }
                }
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
    };
    let first = h.start("coder", "slow", None);
    h.wait(&first, &["running"]);
    let first_token = format!("Bearer {}", read_token());
    let (status, ctx) = h.token_context(Some(&first_token));
    assert_eq!(status, 200);
    assert_eq!(ctx["run_id"], first["run_id"]);
    h.wait(&first, &["completed"]);
    assert_eq!(h.token_context(Some(&first_token)).0, 401);
    assert_eq!(
        std::fs::read_dir(h.0.path().join("acp-leases"))
            .unwrap()
            .count(),
        0
    );
    let session = first["session_id"].as_str().unwrap();
    let next = h.start("coder", "slow", Some(session));
    h.wait(&next, &["running"]);
    let second_token = format!("Bearer {}", read_token());
    assert_ne!(first_token, second_token);
    assert_eq!(h.token_context(Some(&first_token)).0, 401);
    assert_eq!(
        h.token_context(Some(&second_token)).1["run_id"],
        next["run_id"]
    );
    h.wait(&next, &["completed"]);
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let records: Vec<Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        records.iter().filter(|r| r["method"] == "session/new").count(),
        1,
        "{trace}"
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["method"] == "initialize")
            .count(),
        1,
        "{trace}"
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["method"] == "session/prompt")
            .count(),
        2,
        "{trace}"
    );
    h.ok(&["agent", "down", "coder"]);
    h.processes_stopped();
}

#[test]
fn acp_directory_aliases_block_unverified_read_only_writes() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "writer");
    h.add_acp("fixture", "reader");
    let root = h.0.path().join("writer");
    let child = root.join("sub");
    std::fs::create_dir_all(&child).unwrap();
    let alias = h.0.path().join("alias");
    std::os::unix::fs::symlink(&child, &alias).unwrap();
    let sentinel = child.join("sentinel");
    std::fs::write(&sentinel, "original").unwrap();
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "reader"])).unwrap();
    cfg["directory"] = json!(alias);
    cfg["permissions"] = json!("read_only");
    h.api("PUT", "/api/agents/reader", cfg);
    let first = h.start("writer", "approval", None);
    h.wait(&first, &["waiting_approval"]);
    let second = h.start("reader", "fixture-direct-write", None);
    assert_eq!(second["state"], "queued");
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "original");
    assert_eq!(h.control(&second, "cancel", json!({})).0, 200);
    h.wait(&second, &["cancelled"]);
    assert_eq!(h.control(&first, "cancel", json!({})).0, 200);
    h.wait(&first, &["cancelled"]);
    let third = h.start("reader", "fixture-direct-write", None);
    assert_eq!(
        h.wait(&third, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    assert_eq!(std::fs::read_to_string(&sentinel).unwrap(), "written");
}

#[test]
fn acp_native_mode_drift_stops_turn_before_further_delivery() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    cfg["permissions"] = json!("read_only");
    h.api("PUT", "/api/agents/coder", cfg);
    let run = h.start("coder", "fixture-mode-drift", None);
    let result = h.wait(&run, &["failed", "cancelled", "completed"]);
    assert_eq!(result["run"]["state"], "failed");
    assert!(
        result["run"]["error"]
            .as_str()
            .unwrap()
            .contains("模式已变化")
    );
}

#[test]
fn acp_permission_downgrade_restarts_worker_and_clears_inherited_flags() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("codex", "coder");
    let launcher = h.0.path().join("launcher");
    std::fs::write(
        &launcher,
        format!(
            r#"#!/bin/sh
printf '%s:%s\n' "$$" "$*" >> "$REIND_HOME/launches"
exec "{}"
"#,
            support::fake_agent()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    cfg["command"] = json!(launcher);
    h.api("PUT", "/api/agents/coder", cfg);
    h.api("PUT", "/api/agent-type-defaults", json!({"defaults":{"codex":{
        "permissions":"full_access","bypass_sandbox":true,"bypass_sandbox_args":["--session-only"]
    }}}));
    let first = h.start("coder", "permission", None);
    assert_eq!(
        h.wait(&first, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let sid = first["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/config");
    let changed = h.api(
        "PUT",
        &path,
        json!({"config":{"permissions":"workspace_write"}}),
    );
    assert_eq!(changed["execution_plan"]["bypass"], false);
    let second = h.start("coder", "permission", Some(sid));
    assert_eq!(
        h.wait(&second, &["waiting_approval", "completed"])["run"]["state"],
        "waiting_approval"
    );
    let launches = std::fs::read_to_string(h.0.path().join("launches")).unwrap();
    let processes: Vec<_> = launches
        .lines()
        .map(|line| line.split_once(':').unwrap())
        .collect();
    assert_eq!(processes.len(), 2);
    assert_ne!(processes[0].0, processes[1].0);
    assert_eq!(processes[0].1, "--session-only");
    assert_eq!(processes[1].1, "");
    h.control(&second, "cancel", json!({}));
    h.wait(&second, &["cancelled"]);
    h.sql(&format!(
        "UPDATE acp_session_config SET sandbox_bypass=NULL WHERE session_id='{sid}'"
    ));
    let third = h.start("coder", "hello", Some(sid));
    assert_eq!(
        h.wait(&third, &["completed", "failed"])["run"]["execution_plan"]["bypass"],
        false
    );
    let launches = std::fs::read_to_string(h.0.path().join("launches")).unwrap();
    assert_eq!(launches.matches("--session-only").count(), 1);
}

#[test]
fn acp_readonly_without_native_mode_never_sends_prompt() {
    for feature in ["REIN_FAKE_NO_MODE", "REIN_FAKE_IGNORE_MODE"] {
        let h = Harness::new();
        h.ok(&["daemon", "start"]);
        h.add_acp("fixture", "coder");
        let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
        cfg["env"][feature] = json!("1");
        cfg["permissions"] = json!("read_only");
        h.api("PUT", "/api/agents/coder", cfg);
        let caps = h.api("POST", "/api/agents/coder/probe", json!({}));
        assert!(
            caps["config_options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o["category"] == "model")
        );
        let run = h.start("coder", "hello", None);
        let record = h.wait(&run, &["completed", "failed"]);
        let trace =
            std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap_or_default();
        let count = trace
            .lines()
            .filter(|line| line.contains("session/prompt"))
            .count();
        assert_eq!(
            (record["run"]["state"].as_str().unwrap(), count),
            ("failed", 0)
        );
        assert!(record["run"]["error"].is_string());
        let state = h.api(
            "GET",
            &format!(
                "/api/sessions/{}/state",
                run["session_id"].as_str().unwrap()
            ),
            Value::Null,
        );
        assert_ne!(state["live_worker"]["active"], true);
    }
}

#[test]
fn acp_default_permissions_require_approval_and_full_access_is_explicit() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("", "coder");
    let caps = h.api("GET", "/api/agents/coder/capabilities", Value::Null);
    assert_eq!(caps["permissions"], "workspace_write");
    assert_eq!(caps["execution_plan"]["source"], "default");
    assert_eq!(caps["execution_plan"]["isolation"], "unverified");
    let run = h.start("coder", "permission", None);
    let pending = h.wait(&run, &["waiting_approval"]);
    assert_eq!(
        pending["run"]["execution_plan"]["approval"],
        "workspace_write"
    );
    assert_eq!(pending["run"]["execution_plan"]["lock"], "exclusive");
    assert_eq!(h.control(&run, "cancel", json!({})).0, 200);
    h.wait(&run, &["cancelled"]);
    let path = h.0.path().join("agents/coder.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["permissions"] = json!("full_access");
    std::fs::write(&path, config.to_string()).unwrap();
    let run = h.start("coder", "permission", None);
    let finished = h.wait(&run, &["completed", "failed"]);
    assert_eq!(finished["run"]["state"], "completed", "{finished}");
    assert!(
        !finished["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "interaction"),
        "Explicit FullAccess should auto-approve without waiting for user interaction: {finished}"
    );
}

#[test]
fn acp_full_access_never_answers_user_question() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    cfg["permissions"] = json!("full_access");
    h.api("PUT", "/api/agents/coder", cfg);
    let run = h.start("coder", "fixture-question", None);
    let record = h.wait(&run, &["waiting_input", "completed", "failed"]);
    assert_eq!(record["run"]["state"], "waiting_input");
    let event = &record["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "interaction")
        .unwrap()["event"];
    assert_eq!(event["approval_required"], false);
    let reply = json!({"interaction_id":event["interaction_id"],"response":{"option_id":"deny"}});
    assert_eq!(h.control(&run, "reply", reply.clone()).0, 200);
    assert_eq!(
        h.wait(&run, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    assert_eq!(h.control(&run, "reply", reply).0, 400);
}

#[test]
fn acp_rejects_unverified_isolation_and_manual_bypass() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let send = |config: Value| {
        h.http("POST", "/api/runs", json!({
        "agent_id":"coder","prompt":"hello","request_id":Uuid::new_v4(),"session_config":config
    }))
    };
    let (status, error) = send(json!({"require_file_isolation":true}));
    assert_eq!(status, 400);
    assert!(error["error"].as_str().unwrap().contains("文件隔离"));
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    cfg["args"] = json!(["--dangerously-skip-permissions"]);
    h.api("PUT", "/api/agents/coder", cfg);
    let (status, error) = send(json!({"permissions":"workspace_write"}));
    assert_eq!(status, 400);
    assert!(error["error"].as_str().unwrap().contains("启动参数"));
    assert!(!h.0.path().join("agent-trace.jsonl").exists());
}

#[test]
fn acp_cancellation_resolves_pending_approval_and_enforces_read_only_mode() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let path = h.0.path().join("agents/coder.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["permissions"] = json!("workspace_write");
    std::fs::write(&path, config.to_string()).unwrap();
    let run = h.start("coder", "permission", None);
    let pending = h.wait(&run, &["waiting_approval"]);
    let interaction = pending["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "interaction")
        .unwrap()["event"]["interaction_id"]
        .clone();
    assert_eq!(h.control(&run, "cancel", json!({})).0, 200);
    let cancelled = h.wait(&run, &["cancelled", "failed"]);
    assert_eq!(cancelled["run"]["state"], "cancelled", "{cancelled}");
    assert_eq!(
        h.control(
            &run,
            "reply",
            json!({"interaction_id":interaction,"response":{"option_id":"allow"}})
        )
        .0,
        400
    );

    let path = h.0.path().join("agents/coder.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["permissions"] = json!("read_only");
    std::fs::write(&path, config.to_string()).unwrap();
    let run = h.start("coder", "permission", None);
    let result = h.wait(&run, &["completed", "failed"]);
    assert_eq!(result["run"]["state"], "completed", "{result}");
    assert_eq!(
        result["run"]["effective_config"]
            .as_array()
            .unwrap()
            .iter()
            .find(|option| option["category"] == "mode")
            .unwrap()["currentValue"],
        "read-only"
    );
    assert!(
        !result["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "interaction")
    );
    assert!(
        result["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "tool" && event["event"]["output"] == "deny")
    );
    let response=h.api("POST","/api/runs",json!({"agent_id":"coder","prompt":"hello","request_id":Uuid::new_v4(),"config":{"mode":"workspace-write"}}));
    let denied = h.wait(&response["run"], &["failed", "completed"]);
    assert_eq!(denied["run"]["state"], "failed", "{denied}");
}

#[test]
fn acp_restores_by_load_or_rebuild_without_replaying_business_events() {
    for (feature, expected) in [
        ("REIN_FAKE_NO_RESTORE", "rebuild"),
        ("REIN_FAKE_MISSING_SESSION", "rebuild"),
        ("REIN_FAKE_LOAD_ONLY", "load"),
    ] {
        let h = Harness::new();
        h.ok(&["daemon", "start"]);
        h.add_acp("fixture", "coder");
        let path = h.0.path().join("agents/coder.json");
        let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        config["env"][feature] = json!("1");
        config["timeouts"]["idle_ttl_seconds"] = json!(0);
        std::fs::write(&path, config.to_string()).unwrap();
        let first = h.start("coder", "original context unique", None);
        let first = h.wait(&first, &["completed", "failed"]);
        assert_eq!(first["run"]["state"], "completed", "{first}");
        let second = h.start(
            "coder",
            "follow-up",
            Some(first["run"]["session_id"].as_str().unwrap()),
        );
        let second = h.wait(&second, &["completed", "failed"]);
        assert_eq!(second["run"]["state"], "completed", "{second}");
        assert!(
            second["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["event"]["type"] == "session_recovery"
                    && event["event"]["method"] == expected),
            "{second}"
        );
        assert!(
            !second["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|event| event["event"]["text"] == "historical response")
        );
        let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
        let records: Vec<Value> = trace
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let second_prompt = records
            .iter()
            .rfind(|entry| entry["method"] == "session/prompt")
            .unwrap()["details"]["prompt"]
            .to_string();
        if expected == "rebuild" {
            assert_ne!(
                first["run"]["acp_session_id"],
                second["run"]["acp_session_id"]
            );
            assert!(
                second_prompt.contains("original context unique"),
                "{second_prompt}"
            );
        } else {
            assert_eq!(
                first["run"]["acp_session_id"],
                second["run"]["acp_session_id"]
            );
            assert!(
                !second_prompt.contains("original context unique"),
                "{second_prompt}"
            );
        }
    }
}

#[test]
fn acp_soft_fork_copies_anchor_context_and_effective_configuration() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let response=h.api("POST","/api/runs",json!({"agent_id":"coder","prompt":"anchor message unique","request_id":Uuid::new_v4(),"session_config":{"model":"small"}}));
    let anchor = h.wait(&response["run"], &["completed", "failed"]);
    assert_eq!(anchor["run"]["state"], "completed", "{anchor}");
    let session = anchor["run"]["session_id"].as_str().unwrap();
    h.api(
        "PUT",
        &format!("/api/sessions/{session}/config"),
        json!({"config":{"model":"large"}}),
    );
    let later = h.start("coder", "later message excluded", Some(session));
    h.wait(&later, &["completed"]);
    let branch = h.api(
        "POST",
        &format!(
            "/api/runs/{}/fork",
            anchor["run"]["run_id"].as_str().unwrap()
        ),
        json!({"prompt":"branch question","request_id":Uuid::new_v4()}),
    );
    let branch = h.wait(&branch["run"], &["completed", "failed"]);
    assert_eq!(branch["run"]["state"], "completed", "{branch}");
    assert_ne!(branch["run"]["session_id"], anchor["run"]["session_id"]);
    assert_ne!(
        branch["run"]["acp_session_id"],
        anchor["run"]["acp_session_id"]
    );
    assert_eq!(
        branch["run"]["effective_config"][0]["currentValue"],
        "small"
    );
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    let records: Vec<Value> = trace
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let prompt = records
        .iter()
        .rfind(|entry| entry["method"] == "session/prompt")
        .unwrap()["details"]["prompt"]
        .to_string();
    assert!(prompt.contains("anchor message unique"), "{prompt}");
    assert!(!prompt.contains("later message excluded"), "{prompt}");
    let parent = h.api(
        "GET",
        &format!("/api/sessions/{session}/config"),
        Value::Null,
    );
    assert_eq!(parent["desired"]["model"], "large");
}

#[test]
fn acp_checkpoint_cli_records_workspace_state_and_scopes_agent_access() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let workspace = h.0.path().join("coder");
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(&workspace)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(workspace.join("untracked.txt"), "checkpoint-test").unwrap();
    let run = h.start("coder", "checkpoint", None);
    let finished = h.wait(&run, &["completed", "failed"]);
    assert_eq!(finished["run"]["state"], "completed", "{finished}");
    let list: Value =
        serde_json::from_str(&h.ok(&["context", "checkpoint", "list", "--json"])).unwrap();
    let checkpoint = &list["checkpoints"][0];
    assert_eq!(checkpoint["run_id"], finished["run"]["run_id"]);
    assert_eq!(checkpoint["summary"], "fixture completed");
    assert!(
        checkpoint.get("content").is_none(),
        "list should return summary without full markdown body: {checkpoint}"
    );
    assert!(
        checkpoint.get("workspace_snapshot").is_none(),
        "Rein must not capture workspace snapshots or call git: {checkpoint}"
    );
    assert!(
        checkpoint["working_directory"]
            .as_str()
            .unwrap()
            .ends_with("coder")
    );
    let fetched = h.api(
        "GET",
        &format!(
            "/api/context/checkpoints/{}",
            checkpoint["id"].as_str().unwrap()
        ),
        Value::Null,
    )["checkpoint"]
        .clone();
    assert_eq!(fetched["id"], checkpoint["id"]);
    assert_eq!(fetched["summary"], "fixture completed");
    assert!(
        fetched["content"]
            .as_str()
            .unwrap()
            .contains("edited app.rs")
    );

    // Reject oversized (> 64 KiB) checkpoint markdown
    let big_file = h.0.path().join("too-big.md");
    std::fs::write(&big_file, "x".repeat(65 * 1024)).unwrap();
    let too_big = h.run(&[
        "context",
        "checkpoint",
        "save",
        "--run",
        finished["run"]["run_id"].as_str().unwrap(),
        "--file",
        big_file.to_str().unwrap(),
    ]);
    assert!(
        !too_big.status.success(),
        "oversized checkpoint should be rejected"
    );
}

#[test]
fn acp_daemon_crash_recovers_only_owned_processes_and_rebuilds_session() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let run = h.start("coder", "child", None);
    h.wait(&run, &["running"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !h.0.path().join("tool.pid").is_file() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    h.crash_and_restart();
    h.processes_stopped();
    let interrupted = h.get(&run);
    assert_eq!(interrupted["run"]["state"], "failed");
    let next = h.start(
        "coder",
        "after restart",
        Some(run["session_id"].as_str().unwrap()),
    );
    let next = h.wait(&next, &["completed", "failed"]);
    assert_eq!(next["run"]["state"], "completed", "{next}");
    assert!(
        next["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|event| event["event"]["type"] == "session_recovery"
                && event["event"]["method"] == "context_rebuild")
    );
}

#[test]
fn acp_review_role_decoupled_covers_no_mode_writable_explicit_readonly_and_approval_denial() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let workspace = h.0.path().join("review-workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(
        workspace.join("app.rs"),
        "pub fn original() -> i32 { 42 }\n",
    )
    .unwrap();

    // 1. Agent with NO mode configOption
    h.add_acp("pi", "no-mode-reviewer");
    let mut cfg: Value =
        serde_json::from_str(&h.ok(&["agent", "inspect", "no-mode-reviewer"])).unwrap();
    cfg["env"]["REIN_FAKE_NO_MODE"] = json!("1");
    h.api("PUT", "/api/agents/no-mode-reviewer", cfg);

    // 2. Agent with non-read-only mode (workspace-write)
    h.add_acp("codex", "writable-reviewer");

    // 3. Agent with explicit Permissions::ReadOnly
    h.add_acp("codex", "readonly-reviewer");
    let path = h.0.path().join("agents/readonly-reviewer.json");
    let mut ro_cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    ro_cfg["permissions"] = json!("read_only");
    std::fs::write(&path, ro_cfg.to_string()).unwrap();

    // 4. Agent with AskForApproval (workspace_write) for approval rejection
    h.add_acp("codex", "approval-reviewer");
    let approval_path = h.0.path().join("agents/approval-reviewer.json");
    let mut approval_cfg: Value =
        serde_json::from_slice(&std::fs::read(&approval_path).unwrap()).unwrap();
    approval_cfg["permissions"] = json!("workspace_write");
    std::fs::write(&approval_path, approval_cfg.to_string()).unwrap();

    h.api(
        "POST",
        "/api/agents/roles",
        json!({
            "main_agent": "writable-reviewer",
            "coding_agents": ["writable-reviewer"],
            "review_agents": ["no-mode-reviewer", "writable-reviewer", "readonly-reviewer", "approval-reviewer"],
            "automatic": false
        }),
    );

    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Review Matrix","directories":[workspace]}}),
    );
    let requirement = h.requirement(project, "Verify decoupled review");

    // Case A: No-mode agent runs writable Review, generates report file, preserves business code
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"writable-reviewer","coding_agents":["writable-reviewer"],"review_agents":["no-mode-reviewer"],"automatic":false}),
    );
    let t1 = h.api(
        "POST",
        "/api/tasks",
        json!({
            "requirement_id": requirement,
            "title": "Review without mode",
            "description": "fixture-review-writable",
            "role": "review"
        }),
    )["task"]
        .clone();
    let t1_id = t1["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{t1_id}/action"),
        json!({"action":"start"}),
    );
    let state = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == t1_id && t["status"] == "done")
    });
    let t1_done = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == t1_id)
        .unwrap();
    assert_eq!(t1_done["result"]["outcome"], "passed");
    let r1 = h.api(
        "GET",
        &format!("/api/runs/{}", t1_done["last_run_id"].as_str().unwrap()),
        Value::Null,
    );
    assert!(
        !r1["run"]["effective_config"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["category"] == "mode"),
        "no-mode agent should have no mode option: {r1}"
    );
    assert!(workspace.join("review-report.md").is_file());
    assert_eq!(
        std::fs::read_to_string(workspace.join("app.rs")).unwrap(),
        "pub fn original() -> i32 { 42 }\n"
    );

    // Case B: Non-read-only mode agent is NOT forced into read-only
    std::fs::remove_file(workspace.join("review-report.md")).unwrap();
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"writable-reviewer","coding_agents":["writable-reviewer"],"review_agents":["writable-reviewer"],"automatic":false}),
    );
    let t2 = h.api(
        "POST",
        "/api/tasks",
        json!({
            "requirement_id": requirement,
            "title": "Review in workspace-write mode",
            "description": "fixture-review-writable",
            "role": "review"
        }),
    )["task"]
        .clone();
    let t2_id = t2["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{t2_id}/action"),
        json!({"action":"start"}),
    );
    let state = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == t2_id && t["status"] == "done")
    });
    let t2_done = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == t2_id)
        .unwrap();
    let r2 = h.api(
        "GET",
        &format!("/api/runs/{}", t2_done["last_run_id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(
        r2["run"]["effective_config"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["category"] == "mode")
            .unwrap()["currentValue"],
        "workspace-write",
        "Review must not force read-only mode: {r2}"
    );

    // Case C: Explicit Permissions::ReadOnly enforces read-only, allows scoped checkpoint & review submit, rejects general commands
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"writable-reviewer","coding_agents":["writable-reviewer"],"review_agents":["readonly-reviewer"],"automatic":false}),
    );
    let t3 = h.api(
        "POST",
        "/api/tasks",
        json!({
            "requirement_id": requirement,
            "title": "Explicit read-only review",
            "description": "fixture-review-readonly-cli",
            "role": "review"
        }),
    )["task"]
        .clone();
    let t3_id = t3["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{t3_id}/action"),
        json!({"action":"start"}),
    );
    let state = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == t3_id && t["status"] == "done")
    });
    let t3_done = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == t3_id)
        .unwrap();
    assert_eq!(t3_done["result"]["outcome"], "passed");
    assert_eq!(
        t3_done["result"]["evidence"],
        "ckpt=allow,forbidden=deny,review=allow"
    );
    assert!(!workspace.join("forbidden.txt").exists());
    let r3 = h.api(
        "GET",
        &format!("/api/runs/{}", t3_done["last_run_id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(
        r3["run"]["effective_config"]
            .as_array()
            .unwrap()
            .iter()
            .find(|o| o["category"] == "mode")
            .unwrap()["currentValue"],
        "read-only"
    );
    let checkpoints: Value =
        serde_json::from_str(&h.ok(&["context", "checkpoint", "list", "--task", t3_id, "--json"]))
            .unwrap();
    assert_eq!(checkpoints["checkpoints"][0]["summary"], "ro checkpoint");

    // Case D: Approval rejection respects Deny and reports verification gap without escalating privileges
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"writable-reviewer","coding_agents":["writable-reviewer"],"review_agents":["approval-reviewer"],"automatic":false}),
    );
    let t4 = h.api(
        "POST",
        "/api/tasks",
        json!({
            "requirement_id": requirement,
            "title": "Review approval denied",
            "description": "fixture-review-approval-denied",
            "role": "review"
        }),
    )["task"]
        .clone();
    let t4_id = t4["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{t4_id}/action"),
        json!({"action":"start"}),
    );
    let waiting = h.wait_workflow(|s| {
        s["tasks"].as_array().unwrap().iter().any(|t| {
            t["id"] == t4_id
                && t["execution_state"] == "waiting_approval"
                && t["run_id"].is_string()
        })
    });
    let run_id = waiting["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == t4_id)
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let pending = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null);
    let interaction_id = pending["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "interaction")
        .unwrap()["event"]["interaction_id"]
        .clone();
    assert_eq!(
        h.control(
            &pending["run"],
            "reply",
            json!({"interaction_id": interaction_id, "response": {"option_id": "deny"}})
        )
        .0,
        200
    );
    let state = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == t4_id && t["status"] == "done")
    });
    let t4_done = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == t4_id)
        .unwrap();
    assert_eq!(t4_done["result"]["outcome"], "failed");
    assert!(
        t4_done["result"]["evidence"]
            .as_str()
            .unwrap()
            .contains("verification gap")
    );
}

#[test]
fn acp_review_business_auth_rejects_coding_submit_cross_task_and_expired_token() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let workspace = h.0.path().join("auth-workspace");
    std::fs::create_dir_all(&workspace).unwrap();
    let token_capture = h.0.path().join("captured-review.token");

    h.add_acp("codex", "full-reviewer");
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Auth Test","directories":[workspace]}}),
    );
    let requirement = h.requirement(project, "Verify review business auth");

    let other_task = h.api(
        "POST",
        "/api/tasks",
        json!({
            "requirement_id": requirement,
            "title": "Other coding task",
            "description": "fixture-cli-report",
            "role": "coding"
        }),
    )["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Give reviewer FullAccess permissions AND pass env vars for probing cross-task & token capture
    let path = h.0.path().join("agents/full-reviewer.json");
    let mut cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    cfg["permissions"] = json!("full_access");
    cfg["env"]["REIN_FAKE_CAPTURE_TOKEN"] = json!(token_capture);
    cfg["env"]["REIN_TEST_OTHER_TASK"] = json!(other_task);
    std::fs::write(&path, cfg.to_string()).unwrap();

    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"full-reviewer","coding_agents":["full-reviewer"],"review_agents":["full-reviewer"],"automatic":false}),
    );

    let review_task = h.api(
        "POST",
        "/api/tasks",
        json!({
            "requirement_id": requirement,
            "title": "Review auth probe",
            "description": "fixture-review-auth-probe",
            "role": "review"
        }),
    )["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.api(
        "POST",
        &format!("/api/tasks/{review_task}/action"),
        json!({"action":"start"}),
    );
    let state = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == review_task && t["status"] == "done")
    });
    let done = state["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == review_task)
        .unwrap();
    let run_id = done["last_run_id"].as_str().unwrap();
    let run_detail = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null);
    let message = run_detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["event"]["type"] == "text" && e["event"]["complete"] == true)
        .and_then(|e| e["event"]["text"].as_str())
        .unwrap_or_default();
    let probe: Value = serde_json::from_str(message).expect("auth probe JSON");
    assert_eq!(
        probe["coding_submit"]["ok"], false,
        "FullAccess review must not submit coding result: {probe}"
    );
    assert_eq!(
        probe["cross_task_stop"]["ok"], false,
        "Review must not stop other task: {probe}"
    );
    assert_eq!(
        probe["cross_task_create"]["ok"], false,
        "Review must not create tasks: {probe}"
    );
    assert_eq!(
        probe["valid_review"]["ok"], true,
        "Review must submit own review receipt: {probe}"
    );

    // Verify expired run token is rejected after run finishes (both direct env and lease file)
    let expired_token = std::fs::read_to_string(&token_capture).expect("captured token");
    let expired_out = Command::new(env!("CARGO_BIN_EXE_rein"))
        .env("REIND_HOME", h.0.path())
        .env("REIN_RUN_ACCESS", expired_token.trim())
        .args(["context", "--json"])
        .output()
        .unwrap();
    assert!(
        !expired_out.status.success(),
        "expired run token must be rejected: stdout={} stderr={}",
        String::from_utf8_lossy(&expired_out.stdout),
        String::from_utf8_lossy(&expired_out.stderr)
    );
    let expired_submit = Command::new(env!("CARGO_BIN_EXE_rein"))
        .env("REIND_HOME", h.0.path())
        .env("REIN_RUN_ACCESS_FILE", &token_capture)
        .args([
            "todo",
            "review",
            "submit",
            "--outcome",
            "passed",
            "--summary",
            "late",
            "--evidence",
            "late",
            "--handoff-text",
            "# late",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        !expired_submit.status.success(),
        "expired run lease file must be rejected"
    );
}

#[test]
fn acp_directory_lock_matrix_for_writable_review_spec_readonly_cross_project_and_cancel() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let shared_dir = h.0.path().join("shared-lock-dir");
    std::fs::create_dir_all(&shared_dir).unwrap();

    for name in ["planner", "w-rev-1", "w-rev-2", "ro-rev-1", "ro-rev-2"] {
        h.add_acp("codex", name);
    }
    for ro in ["ro-rev-1", "ro-rev-2"] {
        let path = h.0.path().join(format!("agents/{ro}.json"));
        let mut cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        cfg["permissions"] = json!("read_only");
        std::fs::write(&path, cfg.to_string()).unwrap();
    }
    h.api(
        "POST",
        "/api/agents/roles",
        json!({
            "main_agent": "planner",
            "coding_agents": ["w-rev-1"],
            "review_agents": ["w-rev-1", "w-rev-2", "ro-rev-1", "ro-rev-2"],
            "automatic": false
        }),
    );

    let project_a = Uuid::new_v4();
    let project_b = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project_a,"name":"Lock Project A","directories":[shared_dir]}}),
    );
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project_b,"name":"Lock Project B","directories":[shared_dir]}}),
    );
    let req_a = h.requirement(project_a, "Req A");
    let req_b = h.requirement(project_b, "Req B");

    // 1. Two writable Reviews in the same directory are mutually exclusive (and cross-project too)
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"planner","coding_agents":["w-rev-1"],"review_agents":["w-rev-1","w-rev-2"],"automatic":false}),
    );
    let r1 = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"Writable R1","description":"fixture-cli-report","role":"review"}),
    )["task"]
        .clone();
    let r2 = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"Writable R2","description":"fixture-cli-report","role":"review"}),
    )["task"]
        .clone();
    let r_other_proj = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_b,"title":"Cross-project R3","description":"fixture-cli-report","role":"review"}),
    )["task"]
        .clone();
    let r1_dir =
        h.0.path()
            .join("tasks")
            .join(r1["directory"].as_str().unwrap());
    std::fs::write(r1_dir.join("hold-running"), "").unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{}/action", r1["id"].as_str().unwrap()),
        json!({"action":"start"}),
    );
    h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == r1["id"] && t["execution_state"] == "running")
    });

    // Both same-project r2 and cross-project r_other_proj must report DIRECTORY_BUSY in pre-check AND fail to start concurrently
    for blocked in [&r2, &r_other_proj] {
        let id = blocked["id"].as_str().unwrap();
        h.api(
            "POST",
            &format!("/api/tasks/{id}/action"),
            json!({"action":"start"}),
        );
        let explain: Value =
            serde_json::from_str(&h.ok(&["todo", "explain", id, "--json"])).unwrap();
        assert_eq!(explain["blocked_reason"], "DIRECTORY_BUSY", "{explain}");
        let wf = h.workflow();
        let entry = wf["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .unwrap();
        assert!(
            entry["run_id"].is_null(),
            "blocked task must not acquire lock: {entry}"
        );
    }

    // Cancel r1 -> releases exclusive lock -> r2 and r_other_proj can run and complete sequentially
    h.api(
        "POST",
        &format!("/api/tasks/{}/action", r1["id"].as_str().unwrap()),
        json!({"action":"stop"}),
    );
    std::fs::remove_file(r1_dir.join("hold-running")).unwrap();
    h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == r2["id"] && t["status"] == "done")
            && s["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"] == r_other_proj["id"] && t["status"] == "done")
    });

    // 2. Writable Review and Spec in the same directory are mutually exclusive
    let spec = h.api(
        "POST",
        "/api/specs",
        json!({"requirement_id":req_a,"title":"Lock Spec","description":"Check lock","kind":"feature"}),
    )["spec"]
        .clone();
    let spec_id = spec["id"].as_str().unwrap();
    let spec_dir =
        h.0.path()
            .join("specs")
            .join(spec["directory"].as_str().unwrap());
    std::fs::write(spec_dir.join("hold-planning"), "").unwrap();
    h.api("POST", &format!("/api/specs/{spec_id}/start"), json!({}));
    let spec_started = h.wait_workflow(|s| {
        s["execution_runs"][spec_id]
            .as_array()
            .is_some_and(|runs| runs.iter().any(|r| r["state"] == "running"))
    });
    let spec_run_id = spec_started["execution_runs"][spec_id][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let spec_run = h.api("GET", &format!("/api/runs/{spec_run_id}"), Value::Null)["run"].clone();
    h.wait(&spec_run, &["running"]);

    let rev_vs_spec = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"Review vs Spec","description":"fixture-cli-report","role":"review"}),
    )["task"]
        .clone();
    let rev_vs_spec_id = rev_vs_spec["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{rev_vs_spec_id}/action"),
        json!({"action":"start"}),
    );
    let explain: Value =
        serde_json::from_str(&h.ok(&["todo", "explain", rev_vs_spec_id, "--json"])).unwrap();
    assert_eq!(explain["blocked_reason"], "DIRECTORY_BUSY", "{explain}");
    assert_eq!(h.control(&spec_run, "cancel", json!({})).0, 200);
    h.wait(&spec_run, &["cancelled"]);
    let _ = std::fs::remove_file(spec_dir.join("hold-planning"));
    h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == rev_vs_spec_id && t["status"] == "done")
    });

    // 3. ReadOnly restricts approvals but cannot prove isolation.
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"planner","coding_agents":["w-rev-1"],"review_agents":["ro-rev-1","ro-rev-2"],"automatic":false}),
    );
    let ro1 = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"RO1","description":"fixture-review-readonly-cli","role":"review"}),
    )["task"]
        .clone();
    let ro2 = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"RO2","description":"fixture-review-readonly-cli","role":"review"}),
    )["task"]
        .clone();
    let ro1_dir =
        h.0.path()
            .join("tasks")
            .join(ro1["directory"].as_str().unwrap());
    let ro2_dir =
        h.0.path()
            .join("tasks")
            .join(ro2["directory"].as_str().unwrap());
    std::fs::write(ro1_dir.join("hold-running"), "").unwrap();
    std::fs::write(ro2_dir.join("hold-running"), "").unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{}/action", ro1["id"].as_str().unwrap()),
        json!({"action":"start"}),
    );
    h.api(
        "POST",
        &format!("/api/tasks/{}/action", ro2["id"].as_str().unwrap()),
        json!({"action":"start"}),
    );
    h.wait_workflow(|s| s["tasks"].as_array().unwrap().iter()
        .any(|t| t["id"] == ro1["id"] && t["execution_state"] == "running"));
    let id = ro2["id"].as_str().unwrap();
    let explain: Value = serde_json::from_str(&h.ok(&["todo", "explain", id, "--json"])).unwrap();
    assert_eq!(explain["blocked_reason"], "DIRECTORY_BUSY");
    assert!(h.workflow()["tasks"].as_array().unwrap().iter()
        .any(|t| t["id"] == ro2["id"] && t["run_id"].is_null()));
    std::fs::remove_file(ro1_dir.join("hold-running")).unwrap();
    h.wait_workflow(|s| s["tasks"].as_array().unwrap().iter()
        .any(|t| t["id"] == ro2["id"] && t["execution_state"] == "running"));
    std::fs::remove_file(ro2_dir.join("hold-running")).unwrap();
    h.wait_workflow(|s| {
        let tasks = s["tasks"].as_array().unwrap();
        tasks
            .iter()
            .any(|t| t["id"] == ro1["id"] && t["status"] == "done")
            && tasks
                .iter()
                .any(|t| t["id"] == ro2["id"] && t["status"] == "done")
    });
}

#[test]
fn acp_background_occupies_capacity_until_explicit_stop_then_queued_run_starts() {
    let h = Harness::new();
    std::fs::write(
        h.0.path().join("config.toml"),
        "[runtime]\nmax_processes = 1\n",
    )
    .unwrap();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "background");
    h.add_acp("fixture", "queued");
    let path = h.0.path().join("agents/background.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["env"]["REIN_FAKE_ACP_VERSION"] = json!("2");
    config["env"]["REIN_BACKGROUND_TIMEOUT_MS"] = json!("10000");
    std::fs::write(&path, config.to_string()).unwrap();
    let first = h.start("background", "bg-active", None);
    assert_eq!(
        h.wait(&first, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let session = first["session_id"].as_str().unwrap();
    let state = h.api(
        "GET",
        &format!("/api/sessions/{session}/state"),
        Value::Null,
    );
    assert_eq!(state["background_state"], "active");
    let next = h.start("queued", "hello", None);
    assert_eq!(next["state"], "queued");
    assert_eq!(next["wait_reason"],"CAPACITY_REACHED");
    h.ok(&["session", "stop", session, "--json"]);
    assert_eq!(
        h.wait(&next, &["completed", "failed"])["run"]["state"],
        "completed"
    );
}

#[test]
fn acp_background_permission_change_keeps_original_directory_reserved() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "background");
    h.add_acp("fixture", "contender");
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "background"])).unwrap();
    cfg["env"]["REIN_FAKE_ACP_VERSION"] = json!("2");
    cfg["permissions"] = json!("full_access");
    let original = cfg["directory"].clone();
    h.api("PUT", "/api/agents/background", cfg);
    let mut contender: Value =
        serde_json::from_str(&h.ok(&["agent", "inspect", "contender"])).unwrap();
    contender["directory"] = original;
    h.api("PUT", "/api/agents/contender", contender);
    let first = h.start("background", "bg-active", None);
    h.wait(&first, &["completed"]);
    let sid = first["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}");
    h.api(
        "PUT",
        &format!("{path}/config"),
        json!({"config":{"permissions":"workspace_write"}}),
    );
    let second = h.start("background", "replacement", Some(sid));
    assert_eq!(
        h.wait(&second, &["completed", "failed"])["run"]["state"],
        "failed"
    );
    let waiting = h.start("contender", "after-stop", None);
    assert_eq!(waiting["state"], "queued");
    assert_eq!(waiting["wait_reason"], "DIRECTORY_BUSY");
    let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
    assert!(!trace.contains("replacement"));
    h.api("POST", &format!("{path}/stop"), Value::Null);
    assert_eq!(
        h.wait(&waiting, &["completed", "failed"])["run"]["state"],
        "completed"
    );
}

#[test]
fn acp_capacity_queue_orders_cancels_evicts_idle_and_probes_independently() {
    let h = Harness::new();
    // Invalid config.toml must be rejected on daemon start
    std::fs::write(
        h.0.path().join("config.toml"),
        "[runtime]\nmax_processes = 0\n",
    )
    .unwrap();
    let bad_start = Command::new(env!("CARGO_BIN_EXE_rein"))
        .env("REIND_HOME", h.0.path())
        .args(["daemon", "start"])
        .output()
        .unwrap();
    assert!(
        !bad_start.status.success(),
        "max_processes=0 must fail startup"
    );

    // Configure global max_processes = 2, max_probe_processes = 2
    std::fs::write(
        h.0.path().join("config.toml"),
        "[runtime]\nmax_processes = 2\nmax_probe_processes = 2\n",
    )
    .unwrap();
    h.ok(&["daemon", "start"]);

    let trace = h.0.path().join("capacity-trace.jsonl");
    for name in ["a1", "a2", "a3", "a4", "a5", "prober"] {
        h.add_acp("fixture", name);
        let path = h.0.path().join(format!("agents/{name}.json"));
        let mut cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        cfg["env"]["REIN_FAKE_TRACE"] = json!(trace);
        if name == "prober" {
            cfg["env"]["REIN_FAKE_PROBE_DELAY_MS"] = json!("300");
        }
        std::fs::write(&path, cfg.to_string()).unwrap();
    }

    // Keep 2 sessions busy (filling max_processes = 2)
    let r1 = h.start("a1", "cancel", None);
    let r2 = h.start("a2", "cancel", None);
    h.wait(&r1, &["running"]);
    h.wait(&r2, &["running"]);

    // The Run state changes before the ACP process has necessarily initialized.
    // Observe both real protocol handshakes before counting the coalesced probe.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let active = [&r1, &r2].iter().all(|run| {
            let sid = run["session_id"].as_str().unwrap();
            let state = h.api("GET", &format!("/api/sessions/{sid}/state"), Value::Null);
            state["live_worker"]["protocol_version"] == 1 && state["live_worker"]["active"] == true
        });
        if active {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "both busy ACP sessions must initialize before the probe"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::fs::read_to_string(&trace)
            .unwrap()
            .lines()
            .filter(|line| line.contains("\"method\":\"initialize\""))
            .count(),
        2
    );

    // While session pool is 100% full (2/2), two concurrent identical probes MUST still succeed AND coalesce into 1 process!
    let home = h.0.path().to_path_buf();
    let (p1, p2) = std::thread::scope(|s| {
        let h1 = home.clone();
        let h2 = home.clone();
        let t1 = s.spawn(move || {
            let out = Command::new(env!("CARGO_BIN_EXE_rein"))
                .env("REIND_HOME", h1)
                .args(["agent", "probe", "prober", "--json"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        });
        let t2 = s.spawn(move || {
            let out = Command::new(env!("CARGO_BIN_EXE_rein"))
                .env("REIND_HOME", h2)
                .args(["agent", "probe", "prober", "--json"])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        });
        (t1.join().unwrap(), t2.join().unwrap())
    });
    assert!(
        p1["config_options"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "{p1}"
    );
    assert!(
        p2["config_options"]
            .as_array()
            .is_some_and(|a| !a.is_empty()),
        "{p2}"
    );
    let probe_inits = std::fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .filter(|l| l.contains("\"method\":\"initialize\""))
        .count();
    // 2 busy sessions + 1 coalesced probe = 3 total initialize calls (NOT 4!)
    assert_eq!(
        probe_inits, 3,
        "concurrent identical probes must coalesce into 1 process"
    );

    // Submit 3 more sessions sequentially: r3, r4, r5 -> all must show visible "queued" state
    let r3 = h.start("a3", "hello-3", None);
    let r4 = h.start("a4", "hello-4", None);
    let r5 = h.start("a5", "hello-5", None);
    assert_eq!(r3["state"], "queued", "{r3}");
    assert_eq!(r4["state"], "queued", "{r4}");
    assert_eq!(r5["state"], "queued", "{r5}");
    assert_eq!(h.get(&r3)["run"]["state"], "queued");
    assert_eq!(h.get(&r4)["run"]["state"], "queued");
    assert_eq!(h.get(&r5)["run"]["state"], "queued");

    // Cancel middle queued session r4 -> must transition to cancelled and NEVER execute!
    assert_eq!(h.control(&r4, "cancel", json!({})).0, 200);
    let r4_done = h.wait(&r4, &["cancelled", "completed", "failed"]);
    assert_eq!(r4_done["run"]["state"], "cancelled", "{r4_done}");

    // Free r1 -> r3 must start automatically while r5 stays queued (capacity still 2: r2 + r3)
    assert_eq!(h.control(&r1, "cancel", json!({})).0, 200);
    h.wait(&r1, &["cancelled"]);
    let r3_done = h.wait(&r3, &["completed", "failed"]);
    assert_eq!(r3_done["run"]["state"], "completed", "{r3_done}");
    // Once r3 finishes (slot freed), r5 starts automatically and completes (evicting idle r3 worker!)
    let r5_done = h.wait(&r5, &["completed", "failed"]);
    assert_eq!(r5_done["run"]["state"], "completed", "{r5_done}");
    assert_eq!(h.control(&r2, "cancel", json!({})).0, 200);
    h.wait(&r2, &["cancelled"]);

    // Verify r4 NEVER sent session/prompt, and r3 executed before r5
    let lines: Vec<Value> = std::fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect();
    let prompts: Vec<&str> = lines
        .iter()
        .filter(|e| e["method"] == "session/prompt")
        .filter_map(|e| e["details"]["prompt"].as_array()?.last()?["text"].as_str())
        .collect();
    assert!(
        !prompts.iter().any(|p| p.contains("hello-4")),
        "cancelled r4 must never execute: {prompts:?}"
    );
    let pos3 = prompts
        .iter()
        .position(|p| p.contains("hello-3"))
        .expect("r3 ran");
    let pos5 = prompts
        .iter()
        .position(|p| p.contains("hello-5"))
        .expect("r5 ran");
    assert!(pos3 < pos5, "r3 must start before r5: {prompts:?}");

    // Probe timeout reaps hung process group cleanly
    let prober_path = h.0.path().join("agents/prober.json");
    let mut prober_cfg: Value =
        serde_json::from_slice(&std::fs::read(&prober_path).unwrap()).unwrap();
    prober_cfg["env"]["REIN_FAKE_PROBE_HANG"] = json!("1");
    prober_cfg["timeouts"]["startup_seconds"] = json!(1);
    std::fs::write(&prober_path, prober_cfg.to_string()).unwrap();
    let failed_probe = Command::new(env!("CARGO_BIN_EXE_rein"))
        .env("REIND_HOME", h.0.path())
        .args(["agent", "probe", "prober"])
        .output()
        .unwrap();
    assert!(!failed_probe.status.success(), "hung probe must time out");

    // Restart daemon while a run is queued -> queued run is marked failed, never duplicated
    let b1 = h.start("a1", "cancel", None);
    let b2 = h.start("a2", "cancel", None);
    h.wait(&b1, &["running"]);
    h.wait(&b2, &["running"]);
    let q_restart = h.start("a3", "never-after-restart", None);
    assert_eq!(q_restart["state"], "queued");
    h.ok(&["daemon", "stop"]);
    h.ok(&["daemon", "start"]);
    let after = h.get(&q_restart);
    assert_eq!(after["run"]["state"], "cancelled", "{after}");
    let lines_after = std::fs::read_to_string(&trace).unwrap();
    assert!(
        !lines_after.contains("never-after-restart"),
        "queued run must not execute after restart"
    );
}

#[test]
fn acp_no_auto_git_or_workspace_scan_and_non_git_checkpoint_handoff_spec_revision() {
    let h = Harness::new();
    // Create a fake `git` trap binary that writes a marker if Rein ever calls git
    let trap_bin = h.0.path().join("trap-bin");
    let trap_marker = h.0.path().join("git-was-called");
    std::fs::create_dir_all(&trap_bin).unwrap();
    let fake_git = trap_bin.join("git");
    std::fs::write(
        &fake_git,
        format!(
            "#!/bin/sh\necho called > \"{}\"\nexit 99\n",
            trap_marker.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_git, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let trap_path = format!(
        "{}:{}",
        trap_bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let start_out = Command::new(env!("CARGO_BIN_EXE_rein"))
        .env("HOME", h.0.path())
        .env("REIND_HOME", h.0.path())
        .env("REIND_HTTP_ADDR", "127.0.0.1:0")
        .env("PATH", &trap_path)
        .args(["daemon", "start"])
        .output()
        .unwrap();
    assert!(start_out.status.success(), "{start_out:?}");

    // Non-git workspace directory
    let non_git_dir = h.0.path().join("plain-dir");
    std::fs::create_dir_all(&non_git_dir).unwrap();
    std::fs::write(non_git_dir.join("notes.txt"), "user work").unwrap();

    h.add_acp("codex", "coder");
    let path = h.0.path().join("agents/coder.json");
    let mut cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    cfg["directory"] = json!(non_git_dir);
    cfg["env"]["REIN_FAKE_NO_RESTORE"] = json!("1");
    cfg["timeouts"]["idle_ttl_seconds"] = json!(0);
    std::fs::write(&path, cfg.to_string()).unwrap();

    // 1. Checkpoint save & get in non-git directory
    let ckpt_run = h.start("coder", "checkpoint", None);
    let ckpt_done = h.wait(&ckpt_run, &["completed", "failed"]);
    assert_eq!(ckpt_done["run"]["state"], "completed", "{ckpt_done}");
    let ckpts: Value =
        serde_json::from_str(&h.ok(&["context", "checkpoint", "list", "--json"])).unwrap();
    assert_eq!(ckpts["checkpoints"][0]["summary"], "fixture completed");
    assert!(ckpts["checkpoints"][0].get("workspace_snapshot").is_none());
    let ckpt_detail: Value = serde_json::from_str(&h.ok(&[
        "context",
        "checkpoint",
        "get",
        ckpts["checkpoints"][0]["id"].as_str().unwrap(),
        "--json",
    ]))
    .unwrap();
    assert!(
        ckpt_detail["checkpoint"]["content"]
            .as_str()
            .unwrap()
            .contains("edited app.rs")
    );

    // 2. Context rebuild in non-git directory does not inject workspace_snapshot or invoke git
    let rebuild = h.start(
        "coder",
        "after-rebuild",
        Some(ckpt_run["session_id"].as_str().unwrap()),
    );
    let rebuild_done = h.wait(&rebuild, &["completed", "failed"]);
    assert_eq!(rebuild_done["run"]["state"], "completed", "{rebuild_done}");

    // 3. Task handoff in non-git directory works cleanly
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coder","coding_agents":["coder"],"review_agents":["coder"],"automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Non-Git Project","directories":[non_git_dir]}}),
    );
    let req = h.requirement(project, "Non-Git Req");
    let task = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"Non-Git Task","description":"fixture-cli-report","role":"coding"}),
    )["task"]
        .clone();
    let tid = task["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid}/action"),
        json!({"action":"start"}),
    );
    let done = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid && t["status"] == "done")
    });
    let done_task = done["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid)
        .unwrap();
    let handoff_file = done_task["handoffs"][0]["file"].as_str().unwrap();
    let handoff: Value =
        serde_json::from_str(&h.ok(&["todo", "handoff", tid, handoff_file, "--json"])).unwrap();
    assert!(handoff["content"].as_str().unwrap().contains("CLI Handoff"));

    // Assert Rein NEVER called git anywhere during start, checkpoint, rebuild, or handoff!
    assert!(
        !trap_marker.exists(),
        "Rein must NEVER invoke git automatically!"
    );
}

#[test]
fn acp_idle_config_notifications_update_session_without_rewriting_finished_runs() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    for (agent, version) in [("idle-v1", "1"), ("idle-v2", "2")] {
        h.add_acp("fixture", agent);
        let path = h.0.path().join(format!("agents/{agent}.json"));
        let mut cfg: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        cfg["env"]["REIN_FAKE_ACP_VERSION"] = json!(version);
        std::fs::write(&path, cfg.to_string()).unwrap();
        let probe = h.api("POST", &format!("/api/agents/{agent}/probe"), json!({}));
        let first = h.start(agent, "idle-config-change", None);
        let done = h.wait(&first, &["completed", "failed"]);
        assert_eq!(done["run"]["state"], "completed");
        assert_eq!(done["run"]["effective_config"][0]["currentValue"], "large");
        let sid = first["session_id"].as_str().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let config = h.api("GET", &format!("/api/sessions/{sid}/config"), Value::Null);
            if config["effective"][0]["currentValue"] == "small" {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "idle config update not reflected: {config}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(
            h.get(&first)["run"]["effective_config"][0]["currentValue"],
            "large"
        );
        assert_eq!(
            h.api(
                "GET",
                &format!("/api/agents/{agent}/capabilities"),
                Value::Null
            )["config_options"],
            probe["config_options"]
        );
        let next = h.api("POST", "/api/runs", json!({"agent_id":agent,"session_id":sid,"request_id":Uuid::new_v4(),"prompt":"hello","config":{"model":"large","thought_level":"high"}}))["run"].clone();
        let done = h.wait(&next, &["completed", "failed"]);
        assert_eq!(done["run"]["state"], "completed", "{done}");
        assert_eq!(done["run"]["effective_config"][0]["currentValue"], "large");
        assert_eq!(done["run"]["effective_config"][1]["currentValue"], "high");
    }
}

#[test]
fn acp_v2_and_v1_run_concurrently_persist_session_state_autonomous_turn_and_never_complete_task_without_receipt()
 {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);

    let dir_v2 = h.0.path().join("proj-v2");
    let dir_v1 = h.0.path().join("proj-v1");
    std::fs::create_dir_all(&dir_v2).unwrap();
    std::fs::create_dir_all(&dir_v1).unwrap();

    // Register two generic ACP agents: one v2 and one v1 (zero Provider branching)
    h.add_acp("codex", "agent-v2");
    let p2 = h.0.path().join("agents/agent-v2.json");
    let mut c2: Value = serde_json::from_slice(&std::fs::read(&p2).unwrap()).unwrap();
    c2["directory"] = json!(dir_v2);
    c2["env"]["REIN_FAKE_ACP_VERSION"] = json!("2");
    c2["timeouts"]["idle_ttl_seconds"] = json!(30);
    std::fs::write(&p2, c2.to_string()).unwrap();

    h.add_acp("codex", "agent-v1");
    let p1 = h.0.path().join("agents/agent-v1.json");
    let mut c1: Value = serde_json::from_slice(&std::fs::read(&p1).unwrap()).unwrap();
    c1["directory"] = json!(dir_v1);
    c1["timeouts"]["idle_ttl_seconds"] = json!(30);
    std::fs::write(&p1, c1.to_string()).unwrap();

    // 1. Probe both: verify negotiated protocolVersion recorded cleanly
    let probe_v2 = h.api("POST", "/api/agents/agent-v2/probe", json!({}));
    assert_eq!(probe_v2["initialized"]["protocolVersion"], 2, "{probe_v2}");
    let probe_v1 = h.api("POST", "/api/agents/agent-v1/probe", json!({}));
    assert_eq!(probe_v1["initialized"]["protocolVersion"], 1, "{probe_v1}");
    assert_eq!(probe_v1["capabilities"]["steer"], false);
    assert_eq!(probe_v2["capabilities"]["steer"], true);
    assert_eq!(probe_v2["capabilities"]["known"], true);

    // 2. Run v2 and v1 concurrently side-by-side
    let run_v2 = h.start("agent-v2", "hello", None);
    let run_v1 = h.start("agent-v1", "hello", None);
    let done_v2 = h.wait(&run_v2, &["completed", "failed"]);
    let done_v1 = h.wait(&run_v1, &["completed", "failed"]);
    assert_eq!(done_v2["run"]["state"], "completed", "{done_v2}");
    assert_eq!(done_v1["run"]["state"], "completed", "{done_v1}");

    let sid_v2 = run_v2["session_id"].as_str().unwrap();
    let sid_v1 = run_v1["session_id"].as_str().unwrap();

    // Check API & CLI state consistency for both sessions
    let st_v2 = h.api("GET", &format!("/api/sessions/{sid_v2}/state"), Value::Null);
    let st_v1 = h.api("GET", &format!("/api/sessions/{sid_v1}/state"), Value::Null);
    assert_eq!(st_v2["protocol_version"], 2, "{st_v2}");
    assert_eq!(st_v2["foreground_state"], "idle", "{st_v2}");
    assert_eq!(st_v2["stop_reason"], "end_turn", "{st_v2}");
    assert_eq!(st_v1["protocol_version"], 1, "{st_v1}");
    assert_eq!(st_v1["foreground_state"], "idle", "{st_v1}");
    assert_eq!(st_v1["available_actions"]["steer"]["reason"], "unsupported");
    assert_eq!(st_v2["available_actions"]["steer"]["enabled"], false);
    // Historic split tool updates are normalized at the API boundary without a storage migration.
    let run_id = run_v1["run_id"].as_str().unwrap();
    let attempt_id = run_v1["attempt_id"].as_str().unwrap();
    for (sequence, event) in [
        (
            10001,
            json!({"type":"tool","name":"edit","call_id":"legacy-edit","complete":false,"input":{"path":"example.rs"}}),
        ),
        (
            10002,
            json!({"type":"tool","name":"edit","call_id":"legacy-edit","complete":true,"output":{"details":{"diff":"- 2 old\n+ 2 new"}}}),
        ),
        (
            10003,
            json!({"type":"error","code":"execution","message":"Codex rejected thread/resume: no rollout found for thread id"}),
        ),
    ] {
        let payload =
            json!({"sequence":sequence,"run_id":run_id,"attempt_id":attempt_id,"event":event});
        h.sql(&format!(
            "INSERT INTO local_events(run_id,sequence,payload) VALUES('{run_id}',{sequence},'{}')",
            payload.to_string().replace("\u{27}", "''")
        ));
    }
    let history = h.get(&run_v1);
    let events = history["events"].as_array().unwrap();
    let change = events.iter().find(|e| e["sequence"] == 10002).unwrap();
    assert_eq!(change["event"]["file_changes"][0]["path"], "example.rs");
    assert_eq!(change["event"]["file_changes"][0]["lines"][1]["next"], 2);
    let error = events.iter().find(|e| e["sequence"] == 10003).unwrap();
    assert_eq!(error["event"]["code"], "session_history_missing");
    assert!(
        !error["event"]["message"]
            .as_str()
            .unwrap()
            .contains("Codex")
    );

    let cli_cfg_v2: Value =
        serde_json::from_str(&h.ok(&["session", "config", "get", sid_v2, "--json"])).unwrap();
    assert_eq!(cli_cfg_v2["session_state"]["protocol_version"], 2);
    assert_eq!(cli_cfg_v2["session_state"]["foreground_state"], "idle");

    // 3. v2 anomalous background omission persists background_state=anomalous & last_known snapshot
    let anom_run = h.start("agent-v2", "bg-omit-after-active", Some(sid_v2));
    let anom_done = h.wait(&anom_run, &["completed", "failed"]);
    assert_eq!(anom_done["run"]["state"], "completed", "{anom_done}");
    let st_anom = h.api("GET", &format!("/api/sessions/{sid_v2}/state"), Value::Null);
    assert_eq!(st_anom["background_state"], "anomalous", "{st_anom}");
    assert_eq!(
        st_anom["background_snapshot"].as_array().map(Vec::len),
        Some(1),
        "{st_anom}"
    );

    // 4. Autonomous turn after Idle records origin='autonomous' with empty prompt and NO fabricated user message
    let auto_run = h.start("agent-v2", "autonomous-after-idle", None);
    assert_eq!(
        auto_run["state"], "queued",
        "anomalous background retains the directory lock"
    );
    h.ok(&["session", "stop", sid_v2, "--json"]);
    let auto_done = h.wait(&auto_run, &["completed", "failed"]);
    assert_eq!(auto_done["run"]["state"], "completed", "{auto_done}");
    let auto_sid = auto_run["session_id"].as_str().unwrap();
    // Wait briefly for the autonomous post-idle cycle to persist via observer
    let db_path = h.0.path().join("reind.sqlite");
    let mut saw_autonomous = false;
    for _ in 0..40 {
        let out = std::process::Command::new("sqlite3")
            .arg(&db_path)
            .arg(format!(
                "SELECT origin, prompt, state FROM acp_turns WHERE session_id='{auto_sid}' ORDER BY rowid;"
            ))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        if text.contains("autonomous||completed") {
            saw_autonomous = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(
        saw_autonomous,
        "autonomous v2 turn must be recorded in acp_turns with origin='autonomous' and empty prompt"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let usage = loop {
        let usage = h.api(
            "GET",
            &format!("/api/sessions/{auto_sid}/usage"),
            Value::Null,
        );
        if usage["turns"].as_array().unwrap().len() == 2 {
            break usage;
        }
        assert!(
            Instant::now() < deadline,
            "autonomous usage must be persisted: {usage}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(usage["turns"][1]["model"], "large");
    assert_eq!(usage["turns"][1]["total_tokens"], 9);
    let user_msg_count_out = std::process::Command::new("sqlite3")
        .arg(&db_path)
        .arg(format!(
            "SELECT COUNT(*) FROM local_runs WHERE session_id='{auto_sid}';"
        ))
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&user_msg_count_out.stdout).trim(),
        "1",
        "autonomous turn must NOT fabricate a second user Run/message"
    );

    // 5. v2 TaskRun without CLI receipt: PromptResponse.message_id + StateUpdate::Idle MUST NOT complete business task!
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"agent-v2","coding_agents":["agent-v2"],"review_agents":["agent-v2"],"automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"V2 Task Project","directories":[dir_v2]}}),
    );
    let req = h.requirement(project, "V2 No Receipt Req");
    let task = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"V2 Missing Receipt","description":"no-receipt-task","role":"coding"}),
    )["task"]
        .clone();
    let tid = task["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid}/action"),
        json!({"action":"start"}),
    );
    let settled = h.wait_workflow(|s| {
        s["tasks"].as_array().unwrap().iter().any(|t| {
            t["id"] == tid && !matches!(t["status"].as_str(), Some("pending" | "in_progress"))
        })
    });
    let final_task = settled["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid)
        .unwrap();
    assert_ne!(
        final_task["status"], "done",
        "v2 messageId + idle MUST NOT complete business TaskRun without CLI receipt: {final_task}"
    );
    assert_ne!(
        final_task["status"], "review",
        "v2 messageId + idle MUST NOT advance TaskRun to review without CLI receipt: {final_task}"
    );
}

#[test]
fn acp_inbox_empty_failure_stop_and_legacy_restart_allow_next_delivery() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("pi", "empty-queue");
    let failed = h.start("empty-queue", "fail", None);
    h.wait(&failed, &["failed"]);
    let sid = failed["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}");
    let check_ready = || {
        let state = h.api("GET", &format!("{path}/state"), Value::Null);
        assert_eq!(state["auto_dispatch_paused"], false, "{state}");
        assert_eq!(state["pause_reason"], Value::Null);
        assert_eq!(state["available_actions"]["resume_dispatch"]["enabled"], false);
    };
    check_ready();
    let active = h.start("empty-queue", "cancel", Some(sid));
    h.wait(&active, &["running"]);
    let stop = h.api("POST", &format!("{path}/stop"), Value::Null);
    assert_eq!(stop["auto_dispatch_paused"], false, "{stop}");
    assert_eq!(stop["session_state"]["auto_dispatch_paused"], false);
    h.wait(&active, &["cancelled"]);
    check_ready();

    h.ok(&["daemon", "stop"]);
    h.sql(&format!(
        "UPDATE acp_session_state SET auto_dispatch_paused=1,pause_reason='execution_failed' WHERE session_id='{sid}'"
    ));
    h.ok(&["daemon", "start"]);
    check_ready();
    let inbox = format!("{path}/inbox");
    let posted = h.api("POST", &inbox, json!({"delivery_mode":"queue","body":"next message"}));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snapshot = h.api("GET", &inbox, Value::Null);
        if snapshot["messages"][0]["state"] == "delivered" {
            assert_eq!(snapshot["messages"][0]["id"], posted["message"]["id"]);
            break;
        }
        assert!(Instant::now() < deadline, "{snapshot}");
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn acp_inbox_spec_queue_keeps_planning_context_and_pauses_on_revision_change() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "planner");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"planner","automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Planning","directories":[h.0.path()]}}),
    );
    let requirement = h.requirement(project, "Planning");
    let spec = h.api(
        "POST",
        "/api/specs",
        json!({"requirement_id":requirement,"title":"Queue","description":"Plan"}),
    )["spec"]
        .clone();
    let id = spec["id"].as_str().unwrap();
    let directory =
        h.0.path()
            .join("specs")
            .join(spec["directory"].as_str().unwrap());
    let initial = h.api("POST", &format!("/api/specs/{id}/start"), Value::Null)["run"].clone();
    h.wait(&initial, &["completed"]);
    let sid = initial["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/inbox");
    let hold = directory.join("hold-planning");
    let start = || {
        std::fs::write(&hold, "").unwrap();
        let run = h.api(
            "POST",
            &format!("/api/specs/{id}/chat"),
            json!({"prompt":"先澄清","request_id":Uuid::new_v4()}),
        )["run"]
            .clone();
        h.wait(&run, &["running"]);
        run
    };
    let busy = start();
    let send = |text: &str| {
        h.api("POST",&path,json!({"delivery_mode":"queue","body":text,"idempotency_key":Uuid::new_v4(),"config_snapshot":{"model":"small"}}))["message"].clone()
    };
    let one = send("信息已补充");
    let two = send("请继续说明");
    std::fs::remove_file(&hold).unwrap();
    h.wait(&busy, &["completed"]);
    let deadline = Instant::now() + Duration::from_secs(15);
    let snapshot = loop {
        let snapshot = h.api("GET", &path, Value::Null);
        if snapshot["messages"][1]["state"] == "delivered" {
            break snapshot;
        }
        assert!(Instant::now() < deadline, "queue stopped: {snapshot}");
        thread::sleep(Duration::from_millis(30));
    };
    for (index, message) in [one, two].iter().enumerate() {
        let delivery = &snapshot["deliveries"][index];
        assert_eq!(delivery["message_id"], message["id"]);
        let run = h.api(
            "GET",
            &format!("/api/runs/{}", delivery["run_id"].as_str().unwrap()),
            Value::Null,
        );
        assert_eq!(run["run"]["spec_turn"]["spec_id"], id);
        assert_eq!(run["run"]["effective_config"][0]["currentValue"], "small");
        assert_eq!(run["prompt"], message["body"]);
        eprintln!(
            "request={} inbox={} delivery={} run={} attempt={}",
            message["idempotency_key"],
            message["id"],
            delivery["id"],
            delivery["run_id"],
            delivery["attempt_id"]
        );
    }
    let busy = start();
    let stale = send("旧版本");
    std::fs::write(directory.join("requirements.md"), "# Updated requirements").unwrap();
    std::fs::remove_file(&hold).unwrap();
    h.wait(&busy, &["completed"]);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let snapshot = h.api("GET", &path, Value::Null);
        if snapshot["session_state"]["auto_dispatch_paused"] == true {
            assert_eq!(snapshot["messages"][2]["id"], stale["id"]);
            assert_eq!(snapshot["messages"][2]["state"], "queued");
            assert_eq!(snapshot["deliveries"].as_array().unwrap().len(), 2);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "changed Spec was not paused: {snapshot}"
        );
        thread::sleep(Duration::from_millis(30));
    }
    h.api(
        "DELETE",
        &format!("{path}/{}?revision=1", stale["id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(
        h.api("GET", &path, Value::Null)["session_state"]["auto_dispatch_paused"],
        false
    );
}

#[test]
fn acp_inbox_spec_target_changes_pause_without_delivering() {
    for change in ["phase", "agent", "session", "delete"] {
        let h = Harness::new();
        h.ok(&["daemon", "start"]);
        h.add_acp("fixture", "planner");
        h.add_acp("fixture", "other");
        let roles = |main: &str| {
            h.api(
                "POST",
                "/api/agents/roles",
                json!({"main_agent":main,"automatic":false}),
            );
        };
        roles("planner");
        let project = Uuid::new_v4();
        h.api(
            "POST",
            "/api/projects",
            json!({"project":{"id":project,"name":"Planning","directories":[h.0.path()]}}),
        );
        let requirement = h.requirement(project, "Planning");
        let spec = h.api(
            "POST",
            "/api/specs",
            json!({"requirement_id":requirement,"title":"Queue","description":"Plan"}),
        )["spec"]
            .clone();
        let id = spec["id"].as_str().unwrap();
        let first = h.api("POST", &format!("/api/specs/{id}/start"), Value::Null)["run"].clone();
        h.wait(&first, &["completed"]);
        let sid = first["session_id"].as_str().unwrap();
        let path = format!("/api/sessions/{sid}/inbox");
        h.hold_inbox_for_enqueue(sid);
        let message = h.api(
            "POST",
            &path,
            json!({"delivery_mode":"queue","body":"target-check","idempotency_key":Uuid::new_v4()}),
        );
        h.api("POST", &format!("/api/sessions/{sid}/stop"), Value::Null);
        let expected = match change {
            "phase" => {
                let file =
                    h.0.path()
                        .join("specs")
                        .join(spec["directory"].as_str().unwrap())
                        .join(".spec-state.json");
                let mut progress: Value =
                    serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
                progress["phase"] = json!("design");
                std::fs::write(file, progress.to_string()).unwrap();
                "阶段"
            }
            "agent" => {
                roles("other");
                "主 Agent"
            }
            "session" => {
                let switched = h.api(
                    "POST",
                    &format!("/api/specs/{id}/sessions"),
                    json!({"session_id":null}),
                );
                assert_ne!(switched["session_id"], sid);
                "会话"
            }
            "delete" => {
                h.api("DELETE", &format!("/api/specs/{id}"), Value::Null);
                "已删除"
            }
            _ => unreachable!(),
        };
        h.api("POST", &format!("{path}/resume"), Value::Null);
        let deadline = Instant::now() + Duration::from_secs(10);
        let paused = loop {
            let inbox = h.api("GET", &path, Value::Null);
            if inbox["session_state"]["auto_dispatch_paused"] == true {
                break inbox;
            }
            assert!(Instant::now() < deadline, "{change}: {inbox}");
            thread::sleep(Duration::from_millis(20));
        };
        assert!(
            paused["session_state"]["pause_reason"]
                .as_str()
                .unwrap()
                .contains(expected),
            "{change}: {paused}"
        );
        assert_eq!(paused["messages"][0]["state"], "queued");
        assert_eq!(paused["deliveries"], json!([]));
        let trace = std::fs::read_to_string(h.0.path().join("agent-trace.jsonl")).unwrap();
        assert!(!trace.contains("target-check"));
        let msg = message["message"]["id"].as_str().unwrap();
        h.api("DELETE", &format!("{path}/{msg}?revision=1"), Value::Null);
        assert_eq!(
            h.api("GET", &path, Value::Null)["session_state"]["auto_dispatch_paused"],
            false
        );
        eprintln!("changed={change} inbox={msg} delivered=0");
    }
}

#[test]
fn acp_inbox_intent_replay_checks_original_body_and_explicit_config() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let run = h.start("coder", "approval", None);
    h.wait(&run, &["waiting_approval"]);
    let sid = run["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/inbox");
    let key = Uuid::new_v4();
    let body = json!({"delivery_mode":"queue","body":"original","idempotency_key":key,"config_snapshot":{"model":"small"}});
    let first = h.api("POST", &path, body.clone());
    let mut conflict = body.clone();
    conflict["config_snapshot"]["model"] = json!("large");
    assert_eq!(h.http("POST", &path, conflict).0, 400);
    let id = first["message"]["id"].as_str().unwrap();
    let item = format!("{path}/{id}");
    assert_eq!(first["message"]["revision"], 1);
    assert_eq!(h.http("PATCH", &item, json!({"body":"old client"})).0, 422);
    assert_eq!(h.http("DELETE", &item, Value::Null).0, 400);
    let edit = h.api("PATCH", &item, json!({"body":"edited","revision":1}));
    assert_eq!(edit["message"]["revision"], 2);
    assert_eq!(
        h.http("PATCH", &item, json!({"body":"stale","revision":1}))
            .0,
        409
    );
    assert_eq!(
        h.http("DELETE", &format!("{item}?revision=1"), Value::Null)
            .0,
        409
    );
    let replay = h.api("POST", &path, body.clone());
    assert_eq!(replay["created"], false);
    assert_eq!(replay["message"]["body"], "edited");
    h.api("DELETE", &format!("{path}/{id}?revision=2"), Value::Null);
    let replay = h.api("POST", &path, body.clone());
    assert_eq!(replay["message"]["state"], "withdrawn");
    assert_eq!(
        h.api("GET", &format!("{path}/intent/{key}"), Value::Null)["message"]["id"],
        id
    );
    let mut second = body;
    second["idempotency_key"] = json!(Uuid::new_v4());
    assert_ne!(h.api("POST", &path, second)["message"]["id"], id);
    h.control(&run, "cancel", json!({}));
}

#[test]
fn acp_inbox_crash_recovery_and_permission_change_preserve_original_intent() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    let trace = h.0.path().join("delivery-trace");
    cfg["env"]["REIN_FAKE_TRACE"] = json!(trace);
    cfg["permissions"] = json!("full_access");
    h.api("PUT", "/api/agents/coder", cfg);
    let initial = h.start("coder", "start", None);
    h.wait(&initial, &["completed"]);
    let sid = initial["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/inbox");
    let body =
        json!({"delivery_mode":"queue","body":"once-only", "idempotency_key":Uuid::new_v4()});
    h.crash_and_restart();
    let key = body["idempotency_key"].as_str().unwrap().to_owned();
    let lookup = format!("{path}/intent/{key}");
    assert!(h.api("GET", &lookup, Value::Null)["message"].is_null());
    h.hold_inbox_for_enqueue(sid);
    let first = h.api("POST", &path, body.clone());
    h.api("POST", &format!("/api/sessions/{sid}/stop"), Value::Null);
    h.crash_and_restart();
    let replay = h.api("POST", &path, body.clone());
    assert_eq!(replay["created"], false);
    assert_eq!(first["message"]["id"], replay["message"]["id"]);
    assert_eq!(replay["message"]["state"], "queued");
    h.api("POST", &format!("{path}/resume"), Value::Null);
    let deadline = Instant::now() + Duration::from_secs(10);
    let delivered = loop {
        let inbox = h.api("GET", &path, Value::Null);
        if inbox["messages"][0]["state"] == "delivered" {
            break inbox;
        }
        assert!(Instant::now() < deadline, "{inbox}");
        thread::sleep(Duration::from_millis(20));
    };
    h.crash_and_restart();
    assert_eq!(h.api("POST", &path, body)["message"]["state"], "delivered");
    assert_eq!(
        h.api("GET", &path, Value::Null)["deliveries"],
        delivered["deliveries"]
    );
    let records = std::fs::read_to_string(&trace).unwrap();
    let prompts = records
        .lines()
        .filter(|line| line.contains("session/prompt"))
        .count();
    assert_eq!(prompts, 2);
    assert_eq!(records.matches("once-only").count(), 1);
    let delivery = &delivered["deliveries"][0];
    eprintln!(
        "request={key} inbox={} delivery={} run={} attempt={} prompts={prompts}",
        first["message"]["id"], delivery["id"], delivery["run_id"], delivery["attempt_id"]
    );
    for (body, patch, reason) in [
        ("old permissions", json!({"permissions":"workspace_write"}), "审批策略"),
        ("old native mode", json!({"mode":"read-only"}), "权限模式"),
        ("old isolation", json!({"require_file_isolation":true}), "文件隔离"),
    ] {
        h.hold_inbox_for_enqueue(sid);
        let queued = h.api(
            "POST",
            &path,
            json!({"delivery_mode":"queue","body":body,"config_snapshot":{"require_file_isolation":false}}),
        );
        let id = queued["message"]["id"].as_str().unwrap();
        h.api("POST", &format!("/api/sessions/{sid}/stop"), Value::Null);
        if body == "old permissions" {
            assert_eq!(queued["message"]["config_snapshot"]["permissions"], "full_access");
        }
        h.api(
            "PUT",
            &format!("/api/sessions/{sid}/config"),
            json!({"config":patch}),
        );
        h.api("POST", &format!("{path}/resume"), Value::Null);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let inbox = h.api("GET", &path, Value::Null);
            if inbox["session_state"]["auto_dispatch_paused"] == true {
                assert!(inbox["session_state"]["pause_reason"].as_str().unwrap().contains(reason), "{inbox}");
                assert_eq!(inbox["messages"].as_array().unwrap().last().unwrap()["state"], "queued");
                assert_eq!(inbox["deliveries"], delivered["deliveries"]);
                break;
            }
            assert!(Instant::now() < deadline, "{inbox}");
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!std::fs::read_to_string(&trace).unwrap().contains(body));
        h.api("DELETE", &format!("{path}/{id}?revision=1"), Value::Null);
    }
}

#[test]
fn acp_inbox_crash_after_steer_receive_before_ack_never_resends() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let gate = h.0.path().join("hold-ack");
    std::fs::write(&gate, "").unwrap();
    let trace = h.0.path().join("steer-trace");
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    cfg["env"] = json!({
        "REIN_FAKE_ACP_VERSION":"2", "REIN_FAKE_TRACE":trace,
        "REIN_FAKE_STEER_BARRIER":gate, "REIN_FAKE_STEER_WINDOW_MS":"15000"
    });
    h.api("PUT", "/api/agents/coder", cfg);
    let run = h.start("coder", "steer-window", None);
    let sid = run["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/inbox");
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.api("GET", &path, Value::Null)["session_state"]["available_actions"]["steer"]["enabled"]
        != true
    {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let key = Uuid::new_v4();
    let intent = json!({"delivery_mode":"steer","body":"awaiting-ack","idempotency_key":key});
    thread::scope(|scope| {
        let pending = scope.spawn(|| {
            let response = tokio::runtime::Runtime::new().unwrap().block_on(async {
                reqwest::Client::new()
                    .post(format!("{}{path}", h.url()))
                    .json(&intent)
                    .send()
                    .await
            });
            assert!(response.is_err(), "expected interrupted HTTP response");
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .contains("awaiting-ack")
        {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let before = h.api("GET", &path, Value::Null);
        assert_eq!(before["messages"][0]["state"], "delivering");
        assert_eq!(before["deliveries"][0]["state"], "sending");
        h.crash_and_restart();
        // The original connection can close before an HTTP status is returned.
        pending.join().unwrap();
    });
    let replay = h.api("POST", &path, intent);
    assert_eq!(replay["created"], false);
    assert_eq!(replay["message"]["state"], "uncertain");
    let after = h.api("GET", &path, Value::Null);
    assert_eq!(after["session_state"]["auto_dispatch_paused"], true);
    assert_eq!(after["deliveries"][0]["state"], "uncertain");
    assert_eq!(
        h.http("POST", &format!("{path}/resume"), Value::Null).0,
        400
    );
    assert_eq!(
        std::fs::read_to_string(trace)
            .unwrap()
            .matches("awaiting-ack")
            .count(),
        1
    );
    let delivery = &after["deliveries"][0];
    eprintln!(
        "request={key} inbox={} delivery={} run={} attempt={} state=uncertain receives=1",
        replay["message"]["id"], delivery["id"], delivery["run_id"], delivery["attempt_id"]
    );
}

#[test]
fn acp_inbox_stop_while_steer_ack_is_pending_preserves_queue_and_prevents_replay() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coder");
    let gate = h.0.path().join("hold-ack");
    std::fs::write(&gate, "").unwrap();
    let trace = h.0.path().join("steer-trace");
    let mut cfg: Value = serde_json::from_str(&h.ok(&["agent", "inspect", "coder"])).unwrap();
    cfg["env"] = json!({
        "REIN_FAKE_ACP_VERSION":"2", "REIN_FAKE_TRACE":trace,
        "REIN_FAKE_STEER_BARRIER":gate, "REIN_FAKE_STEER_WINDOW_MS":"15000"
    });
    h.api("PUT", "/api/agents/coder", cfg);
    let run = h.start("coder", "steer-window", None);
    let sid = run["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/inbox");
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.api("GET", &path, Value::Null)["session_state"]["available_actions"]["steer"]["enabled"]
        != true
    {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    let key = Uuid::new_v4();
    let intent = json!({"delivery_mode":"steer","body":"race-ack","idempotency_key":key});
    h.api(
        "POST",
        &path,
        json!({"delivery_mode":"queue","body":"hold-queue"}),
    );
    thread::scope(|scope| {
        let pending = scope.spawn(|| h.http("POST", &path, intent.clone()));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .contains("race-ack")
        {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        let stopped =
            scope.spawn(|| h.api("POST", &format!("/api/sessions/{sid}/stop"), Value::Null));
        let deadline = Instant::now() + Duration::from_secs(5);
        while h.api("GET", &path, Value::Null)["session_state"]["auto_dispatch_paused"] != true {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
        }
        std::fs::remove_file(&gate).unwrap();
        stopped.join().unwrap();
        let status = pending.join().unwrap().0;
        assert!(matches!(status, 200 | 400));
    });
    let after = h.api("GET", &path, Value::Null);
    assert_eq!(after["session_state"]["auto_dispatch_paused"], true);
    assert_eq!(after["messages"][0]["state"], "queued");
    assert!(matches!(
        after["messages"][1]["state"].as_str(),
        Some("accepted" | "uncertain")
    ));
    let replay = h.api("POST", &path, intent);
    assert_eq!(replay["created"], false);
    assert_eq!(replay["message"]["id"], after["messages"][1]["id"]);
    let records = std::fs::read_to_string(&trace).unwrap();
    assert_eq!(records.matches("race-ack").count(), 1);
    assert!(!records.contains("hold-queue"));
    let delivery = &after["deliveries"][0];
    eprintln!(
        "request={key} inbox={} delivery={} run={} attempt={} state={} receives=1",
        replay["message"]["id"],
        delivery["id"],
        delivery["run_id"],
        delivery["attempt_id"],
        replay["message"]["state"]
    );
}

#[test]
fn acp_inbox_dispatch_recovers_and_slow_steer_does_not_lock_workflow() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("codex", "recover-v2");
    let path = h.0.path().join("agents/recover-v2.json");
    let trace = h.0.path().join("recover-v2.trace");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    config["env"]["REIN_FAKE_ACP_VERSION"] = json!("2");
    config["env"]["REIN_FAKE_STEER_DELAY_MS"] = json!("1200");
    config["env"]["REIN_FAKE_STEER_WINDOW_MS"] = json!("4000");
    config["env"]["REIN_FAKE_AUTONOMOUS_MS"] = json!("1200");
    config["env"]["REIN_FAKE_TRACE"] = json!(trace);
    config["timeouts"]["idle_ttl_seconds"] = json!(30);
    std::fs::write(&path, config.to_string()).unwrap();

    let run = h.start("recover-v2", "steer-window", None);
    h.wait(&run, &["running"]);
    let sid = run["session_id"].as_str().unwrap();
    let state_path = format!("/api/sessions/{sid}/state");
    let inbox_path = format!("/api/sessions/{sid}/inbox");
    let deadline = Instant::now() + Duration::from_secs(10);
    while h.api("GET", &state_path, Value::Null)["active_turn_id"].is_null() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(20));
    }
    let steer = json!({"delivery_mode":"steer","body":"delayed ack","idempotency_key":Uuid::new_v4()});
    thread::scope(|scope| {
        let pending = scope.spawn(|| {
            h.api(
                "POST",
                &inbox_path,
                steer.clone(),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&trace)
            .unwrap_or_default()
            .contains("delayed ack")
        {
            assert!(Instant::now() < deadline, "Steer did not reach agent");
            thread::sleep(Duration::from_millis(10));
        }
        let start = Instant::now();
        h.api("GET", "/api/tasks", Value::Null);
        assert!(
            start.elapsed() < Duration::from_millis(900),
            "Workflow blocked by Steer"
        );
        assert_eq!(pending.join().unwrap()["message"]["state"], "accepted");
    });
    assert_eq!(
        h.wait(&run, &["completed", "failed"])["run"]["state"],
        "completed"
    );

    let replay = h.api("POST",&inbox_path,steer);
    assert_eq!(replay["created"],false);
    assert_eq!(std::fs::read_to_string(&trace).unwrap().matches("delayed ack").count(),1);

    let auto_run = h.start("recover-v2", "autonomous-after-idle", Some(sid));
    assert_eq!(
        h.wait(&auto_run, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while h.api("GET", &state_path, Value::Null)["foreground_state"] != "running" {
        assert!(Instant::now() < deadline, "autonomous turn did not start");
        thread::sleep(Duration::from_millis(10));
    }
    let queued = h.api(
        "POST",
        &inbox_path,
        json!({"delivery_mode":"queue","body":"after autonomous"}),
    );
    let id = queued["message"]["id"].as_str().unwrap();
    let wait_delivered = |id: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let inbox = h.api("GET", &inbox_path, Value::Null);
            if inbox["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == id && m["state"] == "delivered")
            {
                break;
            }
            assert!(Instant::now() < deadline, "queue stranded: {inbox}");
            thread::sleep(Duration::from_millis(30));
        }
    };
    wait_delivered(id);

    // Simulate persisted state at a crash boundary after the old process is gone.
    h.ok(&["daemon", "stop"]);
    h.sql(&format!(
        "UPDATE local_sessions SET blocked=1 WHERE id='{sid}'"
    ));
    h.sql(&format!("UPDATE acp_session_state SET foreground_state='unknown',replaying=1 WHERE session_id='{sid}'"));
    h.sql(&format!("INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,delivery_mode,body,state) VALUES('restart-queue','{sid}',100,'user','queue','after restart','queued')"));
    h.ok(&["daemon", "start"]);
    let recovered = h.api("GET", &state_path, Value::Null);
    assert_eq!(recovered["foreground_state"], "idle");
    assert_eq!(recovered["auto_dispatch_paused"], true);
    h.api("POST", &format!("{inbox_path}/resume"), Value::Null);
    wait_delivered("restart-queue");

    h.ok(&["daemon", "stop"]);
    h.sql(&format!("INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,delivery_mode,body,state) VALUES('startup-queue','{sid}',101,'user','queue','startup scan','queued')"));
    h.ok(&["daemon", "start"]);
    wait_delivered("startup-queue");
}

#[test]
fn acp_inbox_queue_steer_notify_stop_resume_edit_withdraw_restart_and_a2a_auth() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);

    let dir_v1 = h.0.path().join("inbox-v1");
    let dir_v2 = h.0.path().join("inbox-v2");
    std::fs::create_dir_all(&dir_v1).unwrap();
    std::fs::create_dir_all(&dir_v2).unwrap();
    let trace_v1 = h.0.path().join("inbox-v1.trace");
    let trace_v2 = h.0.path().join("inbox-v2.trace");

    h.add_acp("codex", "v1-inbox");
    let p1 = h.0.path().join("agents/v1-inbox.json");
    let mut c1: Value = serde_json::from_slice(&std::fs::read(&p1).unwrap()).unwrap();
    c1["directory"] = json!(dir_v1);
    c1["env"]["REIN_FAKE_TRACE"] = json!(trace_v1);
    c1["timeouts"]["idle_ttl_seconds"] = json!(30);
    std::fs::write(&p1, c1.to_string()).unwrap();

    h.add_acp("codex", "v2-inbox");
    let p2 = h.0.path().join("agents/v2-inbox.json");
    let mut c2: Value = serde_json::from_slice(&std::fs::read(&p2).unwrap()).unwrap();
    c2["directory"] = json!(dir_v2);
    c2["env"]["REIN_FAKE_ACP_VERSION"] = json!("2");
    c2["env"]["REIN_FAKE_TRACE"] = json!(trace_v2);
    c2["timeouts"]["idle_ttl_seconds"] = json!(30);
    std::fs::write(&p2, c2.to_string()).unwrap();

    // 1. v1: Steer MUST be disabled (rejected with Queue guidance, no cancel); Queue/Notify/Edit/Withdraw/Stop/Resume work!
    let run1 = h.start("v1-inbox", "cancel", None);
    h.wait(&run1, &["running"]);
    let sid1 = run1["session_id"].as_str().unwrap();

    // Steer on v1 fails explicitly and advises Queue
    let (steer_status, steer_body) = h.http(
        "POST",
        &format!("/api/sessions/{sid1}/inbox"),
        json!({"delivery_mode":"steer","body":"should fail on v1"}),
    );
    assert_ne!(steer_status, 200, "Steer MUST fail on v1: {steer_body}");
    assert!(
        steer_body.to_string().contains("Queue"),
        "v1 Steer rejection must guide user to Queue: {steer_body}"
    );

    // Notify persists unread and never wakes agent
    let notify_res: Value = serde_json::from_str(&h.ok(&[
        "session", "inbox", "send", sid1, "fyi note", "--mode", "notify", "--json",
    ]))
    .unwrap();
    assert_eq!(notify_res["message"]["state"], "unread");
    let notify_id = notify_res["message"]["id"].as_str().unwrap();
    let read_res: Value =
        serde_json::from_str(&h.ok(&["session", "inbox", "read", sid1, notify_id, "--json"]))
            .unwrap();
    assert_eq!(read_res["message"]["state"], "read");

    // Set session config to small, enqueue msg1 with idempotency key, then change config to large
    h.api(
        "PUT",
        &format!("/api/sessions/{sid1}/config"),
        json!({"config":{"model":"small"}}),
    );
    let q1: Value = serde_json::from_str(&h.ok(&[
        "session",
        "inbox",
        "send",
        sid1,
        "first queued",
        "--mode",
        "queue",
        "--idempotency-key",
        "k-q1",
        "--json",
    ]))
    .unwrap();
    let q1_id = q1["message"]["id"].as_str().unwrap();
    assert_eq!(q1["message"]["config_snapshot"]["model"], "small");
    // Idempotent duplicate returns same message ID
    let q1_dup: Value = serde_json::from_str(&h.ok(&[
        "session",
        "inbox",
        "send",
        sid1,
        "first queued",
        "--mode",
        "queue",
        "--idempotency-key",
        "k-q1",
        "--json",
    ]))
    .unwrap();
    assert_eq!(q1_dup["message"]["id"], q1_id);
    assert_eq!(q1_dup["created"], false);

    // Change session desired config back to large, then edit q1 body -> config_snapshot MUST remain small!
    h.api(
        "PUT",
        &format!("/api/sessions/{sid1}/config"),
        json!({"config":{"model":"large"}}),
    );
    let q1_edited: Value = serde_json::from_str(&h.ok(&[
        "session",
        "inbox",
        "edit",
        sid1,
        q1_id,
        "first queued edited",
        "--revision",
        "1",
        "--json",
    ]))
    .unwrap();
    assert_eq!(q1_edited["message"]["body"], "first queued edited");
    assert_eq!(q1_edited["message"]["config_snapshot"]["model"], "small");

    // Enqueue q2 (to withdraw) and q3
    let q2: Value = serde_json::from_str(&h.ok(&[
        "session",
        "inbox",
        "send",
        sid1,
        "withdraw me",
        "--mode",
        "queue",
        "--json",
    ]))
    .unwrap();
    let q2_id = q2["message"]["id"].as_str().unwrap();
    h.ok(&[
        "session",
        "inbox",
        "withdraw",
        sid1,
        q2_id,
        "--revision",
        "1",
        "--json",
    ]);
    let q3: Value = serde_json::from_str(&h.ok(&[
        "session",
        "inbox",
        "send",
        sid1,
        "third queued",
        "--mode",
        "queue",
        "--json",
    ]))
    .unwrap();
    let q3_id = q3["message"]["id"].as_str().unwrap();

    h.ok(&["session", "config", "reset", sid1, "--json"]);
    let queued_default = h.api(
        "POST",
        &format!("/api/sessions/{sid1}/inbox"),
        json!({"delivery_mode":"queue","body":"queued with default model"}),
    );
    let default_id = queued_default["message"]["id"].as_str().unwrap();
    assert!(queued_default["message"]["config_snapshot"]["model"].is_null());
    h.api(
        "PUT",
        &format!("/api/sessions/{sid1}/config"),
        json!({"config":{"model":"small"}}),
    );

    // Explicit Stop: cancels active run, pauses auto-dispatch, preserves q1 & q3 as queued!
    let stopped: Value = serde_json::from_str(&h.ok(&["session", "stop", sid1, "--json"])).unwrap();
    assert_eq!(stopped["auto_dispatch_paused"], true, "{stopped}");
    assert_eq!(stopped["preserved_queued"], 3, "{stopped}");
    h.wait(&run1, &["cancelled", "completed", "failed"]);
    std::thread::sleep(Duration::from_millis(200));
    let inbox_after_stop: Value =
        serde_json::from_str(&h.ok(&["session", "inbox", "list", sid1, "--json"])).unwrap();
    assert_eq!(
        inbox_after_stop["session_state"]["auto_dispatch_paused"], true,
        "{inbox_after_stop}"
    );
    assert_eq!(
        inbox_after_stop["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["state"] == "queued")
            .count(),
        3,
        "Stop must preserve queued messages without auto-sending: {inbox_after_stop}"
    );

    // Resume auto-dispatch -> q1 runs first with model=small, then q3 runs in FIFO order; q2 never runs!
    h.ok(&["session", "inbox", "resume", sid1, "--json"]);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let list = h.api("GET", &format!("/api/sessions/{sid1}/inbox"), Value::Null);
        let msgs = list["messages"].as_array().unwrap();
        let m1_done = msgs
            .iter()
            .any(|m| m["id"] == q1_id && m["state"] == "delivered");
        let m3_done = msgs
            .iter()
            .any(|m| m["id"] == q3_id && m["state"] == "delivered");
        let default_done = msgs
            .iter()
            .any(|m| m["id"] == default_id && m["state"] == "delivered");
        if m1_done && m3_done && default_done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "queued messages did not drain after resume: {list}"
        );
        std::thread::sleep(Duration::from_millis(80));
    }
    let history = h.api(
        "GET",
        &format!("/api/agents/v1-inbox/history?session_id={sid1}"),
        Value::Null,
    );
    let runs = history["runs"].as_array().unwrap();
    let prompts: Vec<&str> = runs.iter().map(|r| r["prompt"].as_str().unwrap()).collect();
    assert!(prompts.contains(&"first queued edited"), "{prompts:?}");
    assert!(prompts.contains(&"third queued"), "{prompts:?}");
    assert!(!prompts.contains(&"withdraw me"), "{prompts:?}");
    let q1_run = runs
        .iter()
        .find(|r| r["prompt"] == "first queued edited")
        .unwrap();
    assert_eq!(
        q1_run["run"]["effective_config"][0]["currentValue"], "small",
        "queued message must honor saved config_snapshot: {q1_run}"
    );

    let default_run = runs
        .iter()
        .find(|r| r["prompt"] == "queued with default model")
        .unwrap();
    assert_eq!(
        default_run["run"]["effective_config"][0]["currentValue"], "large",
        "an omitted queued override must not acquire a later desired config"
    );

    // 2. v2 Steer: live mid-turn prompt with NO session/cancel, rejects conflicting config, never steals Queue!
    let run2 = h.start("v2-inbox", "steer-window", None);
    h.wait(&run2, &["running"]);
    let sid2 = run2["session_id"].as_str().unwrap();

    // Enqueue a Queue message while v2 is running
    let v2_queued = h.api(
        "POST",
        &format!("/api/sessions/{sid2}/inbox"),
        json!({"delivery_mode":"queue","body":"queued-after-v2-steer"}),
    );
    let v2_q_id = v2_queued["message"]["id"].as_str().unwrap().to_owned();

    // Steer with conflicting config (model=small while Turn runs large) MUST be rejected!
    let (conflict_status, conflict_body) = h.http(
        "POST",
        &format!("/api/sessions/{sid2}/inbox"),
        json!({"delivery_mode":"steer","body":"bad cfg","config_snapshot":{"model":"small"}}),
    );
    assert_ne!(
        conflict_status, 200,
        "conflicting Steer config must be rejected: {conflict_body}"
    );

    // Valid Steer on v2 succeeds with protocol_message_id distinct from Rein message ID!
    let steer_ok = h.api(
        "POST",
        &format!("/api/sessions/{sid2}/inbox"),
        json!({"delivery_mode":"steer","body":"live-v2-steer"}),
    );
    assert_eq!(steer_ok["message"]["state"], "accepted", "{steer_ok}");
    assert!(
        steer_ok["message"]["protocol_message_id"]
            .as_str()
            .is_some_and(
                |p| p.starts_with("v2-steer-") && p != steer_ok["message"]["id"].as_str().unwrap()
            ),
        "Rein ID and protocol messageId must be tracked separately: {steer_ok}"
    );

    let done2 = h.wait(&run2, &["completed", "failed"]);
    assert_eq!(done2["run"]["state"], "completed", "{done2}");
    let out2: String = done2["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["event"]["type"] == "text" && e["event"]["complete"] == true)
        .filter_map(|e| e["event"]["text"].as_str())
        .collect();
    assert!(
        out2.contains("steered=live-v2-steer"),
        "v2 Turn must absorb Steer in-place: {out2}"
    );
    // Protocol trace MUST contain ZERO session/cancel!
    let v2_trace = std::fs::read_to_string(&trace_v2).unwrap();
    assert!(
        !v2_trace.contains("\"session/cancel\""),
        "v2 Steer MUST NOT send session/cancel: {v2_trace}"
    );
    // Queued message was NOT stolen by Steer and delivers cleanly after Turn 1 finishes!
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let list = h.api("GET", &format!("/api/sessions/{sid2}/inbox"), Value::Null);
        if list["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == v2_q_id && m["state"] == "delivered")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "v2 queued message did not deliver after Steer turn: {list}"
        );
        std::thread::sleep(Duration::from_millis(80));
    }

    let v2_inbox = h.api("GET", &format!("/api/sessions/{sid2}/inbox"), Value::Null);
    let queue_message = v2_inbox["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|message| message["id"] == v2_q_id)
        .unwrap();
    assert!(
        queue_message["protocol_message_id"]
            .as_str()
            .is_some_and(|mid| mid.starts_with("v2-msg-"))
    );
    let deliveries: Vec<_> = v2_inbox["deliveries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|delivery| delivery["message_id"] == v2_q_id)
        .collect();
    assert_eq!(
        deliveries.len(),
        1,
        "each queued attempt has exactly one linked delivery"
    );
    assert_eq!(deliveries[0]["state"], "acked");
    assert_eq!(
        deliveries[0]["protocol_message_id"],
        queue_message["protocol_message_id"]
    );
    assert_eq!(deliveries[0]["turn_id"], queue_message["turn_id"]);
    assert!(deliveries[0]["run_id"].is_string());

    // 3. Restart recovery: in-flight `delivering` message becomes `uncertain` (never blindly resent!)
    let db_path = h.0.path().join("reind.sqlite");
    std::process::Command::new("sqlite3")
        .arg(&db_path)
        .arg(format!(
            "INSERT INTO acp_inbox_messages(id,session_id,seq,sender_kind,sender_id,delivery_mode,body,config_snapshot,state) VALUES('inflight-msg-1','{sid1}',999,'user','','queue','in flight before crash','{{}}','delivering');"
        ))
        .status()
        .unwrap();
    h.ok(&["daemon", "stop"]);
    h.ok(&["daemon", "start"]);
    let after_restart = h.api("GET", &format!("/api/sessions/{sid1}/inbox"), Value::Null);
    let recovered = after_restart["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == "inflight-msg-1")
        .unwrap();
    assert_eq!(recovered["state"], "uncertain", "{after_restart}");
    assert_eq!(after_restart["session_state"]["auto_dispatch_paused"], true);
    // Resume blocked until uncertain delivery is explicitly resolved
    assert_ne!(
        h.http(
            "POST",
            &format!("/api/sessions/{sid1}/inbox/resume"),
            Value::Null
        )
        .0,
        200
    );
    h.ok(&[
        "session",
        "inbox",
        "resolve",
        sid1,
        "inflight-msg-1",
        "--action",
        "confirmed",
        "--json",
    ]);
    h.ok(&["session", "inbox", "resume", sid1, "--json"]);

    // 4. Agent-to-agent authorization: authorized same-requirement Notify succeeds without wakeup; cross-scope & spoofed sender rejected!
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"v1-inbox","coding_agents":["v1-inbox"],"review_agents":["v2-inbox"],"automatic":false}),
    );
    let proj = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":proj,"name":"A2A Proj","directories":[dir_v1]}}),
    );
    let req_a = h.requirement(proj, "Req A");
    let req_b = h.requirement(proj, "Req B");
    // Create a Spec session under Req A (peer) and another under Req B (foreign)
    let spec_a = h.api(
        "POST",
        "/api/specs",
        json!({"requirement_id":req_a,"title":"Spec A","description":"peer spec"}),
    )["spec"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let spec_b = h.api(
        "POST",
        "/api/specs",
        json!({"requirement_id":req_b,"title":"Spec B","description":"foreign spec"}),
    )["spec"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let peer_chat = h.api(
        "POST",
        &format!("/api/specs/{spec_a}/sessions"),
        json!({"session_id":null}),
    );
    let peer_sid = peer_chat["session_id"].as_str().unwrap();
    let foreign_chat = h.api(
        "POST",
        &format!("/api/specs/{spec_b}/sessions"),
        json!({"session_id":null}),
    );
    let foreign_sid = foreign_chat["session_id"].as_str().unwrap();

    // Start a task under Req A to capture its scoped agent bearer token
    let tok_file = h.0.path().join("a2a.token");
    let mut c1_tok: Value = serde_json::from_slice(&std::fs::read(&p1).unwrap()).unwrap();
    c1_tok["env"]["REIN_FAKE_CAPTURE_TOKEN"] = json!(tok_file);
    std::fs::write(&p1, c1_tok.to_string()).unwrap();
    let task_a = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"A2A Task","description":"fixture-review-auth-probe","role":"review"}),
    )["task"]
        .clone();
    // Run directly on v1-inbox as a task with hold-task so token stays live while we test A2A HTTP!
    std::fs::write(dir_v1.join("hold-task"), "1").unwrap();
    let task_live = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req_a,"title":"Live A2A","description":"fixture-cli-report","role":"coding"}),
    )["task"]
        .clone();
    let _ = task_a;
    let live_tid = task_live["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{live_tid}/action"),
        json!({"action":"start"}),
    );
    let running_wf = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == live_tid && t["run_id"].is_string())
    });
    let live_rid = running_wf["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == live_tid)
        .unwrap()["run_id"]
        .as_str()
        .unwrap();
    // Wait for lease file to appear in acp-leases
    let lease_dir = h.0.path().join("acp-leases");
    let mut bearer = String::new();
    let tok_deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < tok_deadline {
        if let Ok(entries) = std::fs::read_dir(&lease_dir) {
            for e in entries.flatten() {
                if let Ok(t) = std::fs::read_to_string(e.path())
                    && !t.trim().is_empty()
                {
                    bearer = t.trim().to_owned();
                    break;
                }
            }
        }
        if !bearer.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !bearer.is_empty(),
        "expected active scoped bearer token for {live_rid}"
    );
    let base = h.url();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let client = reqwest::Client::new();

    // Same-requirement Notify succeeds with dedup and does NOT wake target session
    let (ok_status, a2a_json): (u16, Value) = rt.block_on(async {
        let resp = client
            .post(format!("{base}/api/sessions/{peer_sid}/inbox"))
            .header("Authorization", format!("Bearer {bearer}"))
            .json(&json!({"delivery_mode":"notify","body":"peer status update","idempotency_key":"a2a-1"}))
            .send()
            .await
            .unwrap();
        (resp.status().as_u16(), resp.json().await.unwrap())
    });
    assert_eq!(ok_status, 200, "{a2a_json}");
    assert_eq!(a2a_json["message"]["sender_kind"], "agent");
    assert_eq!(a2a_json["message"]["sender_id"], "v1-inbox");
    assert_eq!(a2a_json["message"]["state"], "unread");

    // Cross-requirement target MUST be rejected!
    let cross_status = rt.block_on(async {
        client
            .post(format!("{base}/api/sessions/{foreign_sid}/inbox"))
            .header("Authorization", format!("Bearer {bearer}"))
            .json(&json!({"delivery_mode":"notify","body":"cross-scope leak"}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    });
    assert_ne!(
        cross_status, 200,
        "cross-requirement A2A inbox delivery must be denied"
    );

    // Supplying an in-scope task_id cannot grant access to a foreign target session.
    let forged_task_status =
        rt.block_on(async {
            client.post(format!("{base}/api/sessions/{foreign_sid}/inbox"))
            .header("Authorization", format!("Bearer {bearer}"))
            .json(&json!({"delivery_mode":"notify","body":"forged target task","task_id":live_tid}))
            .send().await.unwrap().status().as_u16()
        });
    assert_ne!(
        forged_task_status, 200,
        "caller-supplied task_id must not authorize a foreign session"
    );

    // Spoofed sender_id MUST be rejected!
    let spoof_status = rt.block_on(async {
        client
            .post(format!("{base}/api/sessions/{peer_sid}/inbox"))
            .header("Authorization", format!("Bearer {bearer}"))
            .json(&json!({"delivery_mode":"notify","sender_id":"forged-agent","body":"spoof"}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    });
    assert_ne!(spoof_status, 200, "spoofed sender_id must be denied");

    let _ = std::fs::remove_file(dir_v1.join("hold-task"));
    let _ = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == live_tid && t["status"] == "done")
    });
}

#[test]
fn acp_final_receipt_preserves_queue_when_handoff_materialization_temporarily_fails() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "worker");
    let work = h.0.path().join("worker");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"worker","coding_agents":["worker"],"automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Receipt Project","directories":[work]}}),
    );
    let requirement = h.requirement(project, "Receipt Recovery");
    std::fs::write(work.join("hold-task"), "1").unwrap();
    let task = h.api("POST", "/api/tasks", json!({"requirement_id":requirement,"title":"Receipt","description":"no-receipt-task","role":"coding"}))["task"].clone();
    let tid = task["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid}/action"),
        json!({"action":"start"}),
    );
    let workflow = h.wait_workflow(|s| s["tasks"][0]["run_id"].is_string());
    let rid = workflow["tasks"][0]["run_id"].as_str().unwrap();
    let run = h.api("GET", &format!("/api/runs/{rid}"), Value::Null)["run"].clone();
    let sid = run["session_id"].as_str().unwrap();
    let queued = h.api(
        "POST",
        &format!("/api/sessions/{sid}/inbox"),
        json!({"delivery_mode":"queue","body":"must stay queued"}),
    );
    let handoff_path =
        h.0.path()
            .join("tasks")
            .join(task["directory"].as_str().unwrap())
            .join(format!("task-{tid}-a1-coding-handoff.md"));
    std::fs::create_dir(&handoff_path).unwrap();
    // Simulate a durable receipt whose artifact is temporarily blocked by a filesystem error.
    h.sql(&format!("INSERT INTO acp_task_reports(run_id,task_id,result,handoff_body) VALUES('{rid}','{tid}','{{\"outcome\":\"passed\",\"summary\":\"done\",\"evidence\":\"verified\",\"responsible_task_id\":null}}','Receipt handoff')"));
    std::fs::remove_file(work.join("hold-task")).unwrap();
    h.wait(&run, &["completed", "failed"]);
    let pending = h.wait_workflow(|s| {
        s["tasks"][0]["error"]
            .as_str()
            .is_some_and(|error| error.contains("handoff materialization failed"))
    });
    assert_eq!(pending["tasks"][0]["run_id"], rid);
    let inbox = h.api("GET", &format!("/api/sessions/{sid}/inbox"), Value::Null);
    assert_eq!(inbox["messages"][0]["id"], queued["message"]["id"]);
    assert_eq!(inbox["messages"][0]["state"], "queued");
    assert_ne!(
        h.http(
            "POST",
            &format!("/api/sessions/{sid}/inbox"),
            json!({"delivery_mode":"queue","body":"late"})
        )
        .0,
        200
    );
    std::fs::remove_dir(&handoff_path).unwrap();
    let settled = h.wait_workflow(|s| s["tasks"][0]["status"] == "done");
    assert_eq!(settled["tasks"][0]["result"]["outcome"], "passed");
    assert_eq!(
        std::fs::read_to_string(handoff_path).unwrap(),
        "Receipt handoff"
    );
}

#[test]
fn acp_taskrun_inbox_settlement_matrix_receipt_queue_notify_stop_and_no_cross_attempt() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    let work = h.0.path().join("task-settle");
    std::fs::create_dir_all(&work).unwrap();

    h.add_acp("codex", "worker");
    let p = h.0.path().join("agents/worker.json");
    let mut cfg: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
    cfg["directory"] = json!(work);
    cfg["timeouts"]["idle_ttl_seconds"] = json!(30);
    std::fs::write(&p, cfg.to_string()).unwrap();

    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"worker","coding_agents":["worker"],"review_agents":["worker"],"automatic":false}),
    );
    let proj = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":proj,"name":"Settle Proj","directories":[work]}}),
    );
    let req = h.requirement(proj, "Settlement Req");

    // Case A: Queued follow-up runs on SAME attempt before missing-receipt judgment, then submits receipt -> Done!
    std::fs::write(work.join("hold-task"), "1").unwrap();
    let task_a = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"Queue Submits Receipt","description":"no-receipt-first","role":"coding"}),
    )["task"]
        .clone();
    let tid_a = task_a["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid_a}/action"),
        json!({"action":"start"}),
    );
    let wf_a = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_a && t["run_id"].is_string())
    });
    let rid_a = wf_a["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_a)
        .unwrap()["run_id"]
        .as_str()
        .unwrap();
    let sid_a = h.api("GET", &format!("/api/runs/{rid_a}"), Value::Null)["run"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Enqueue a follow-up that will actually call rein todo result submit!
    let q_a = h.api(
        "POST",
        &format!("/api/sessions/{sid_a}/inbox"),
        json!({"delivery_mode":"queue","body":"submit-coding-receipt"}),
    );
    assert_eq!(q_a["message"]["task_id"], tid_a);
    assert_eq!(q_a["message"]["attempt_id"], format!("{tid_a}:a1"));
    std::fs::remove_file(work.join("hold-task")).unwrap();
    let settled_a = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_a && t["status"] == "done")
    });
    let done_a = settled_a["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_a)
        .unwrap();
    assert_eq!(
        done_a["attempt"], 1,
        "queued follow-up must complete within same attempt a1"
    );
    assert_eq!(done_a["result"]["outcome"], "passed");
    assert_eq!(
        done_a["result"]["summary"],
        "Queued follow-up submitted receipt"
    );

    // Simulate loss of the workflow snapshot update after the follow-up committed.
    h.ok(&["daemon", "stop"]);
    h.sql(&format!(
        "UPDATE workflow_tasks SET run_id='{rid_a}',
         data=json_set(data,'$.run_id','{rid_a}','$.last_run_id','{rid_a}',
                       '$.status','running','$.result',NULL)
         WHERE id='{tid_a}'"
    ));
    h.ok(&["daemon", "start"]);
    h.wait_workflow(|state| {
        state["tasks"].as_array().unwrap().iter().any(|task| {
            task["id"] == tid_a
                && task["status"] == "done"
                && task["last_run_id"] == done_a["last_run_id"]
        })
    });

    // Enqueueing onto already-settled task attempt MUST be rejected!
    let (closed_status, _) = h.http(
        "POST",
        &format!("/api/sessions/{sid_a}/inbox"),
        json!({"delivery_mode":"queue","body":"too late"}),
    );
    assert_ne!(
        closed_status, 200,
        "closed/settled task attempt must reject new enqueue"
    );

    // Case B: Receipt arrives first while a queued message is waiting -> settles Done & preserves queued message (NOT dispatched!)
    std::fs::write(work.join("hold-task"), "1").unwrap();
    let task_b = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"Receipt First","description":"fixture-cli-report","role":"coding"}),
    )["task"]
        .clone();
    let tid_b = task_b["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid_b}/action"),
        json!({"action":"start"}),
    );
    let wf_b = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_b && t["run_id"].is_string())
    });
    let rid_b = wf_b["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_b)
        .unwrap()["run_id"]
        .as_str()
        .unwrap();
    let sid_b = h.api("GET", &format!("/api/runs/{rid_b}"), Value::Null)["run"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let q_b = h.api(
        "POST",
        &format!("/api/sessions/{sid_b}/inbox"),
        json!({"delivery_mode":"queue","body":"do not dispatch after receipt"}),
    );
    let q_b_id = q_b["message"]["id"].as_str().unwrap().to_owned();
    std::fs::remove_file(work.join("hold-task")).unwrap();
    h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_b && t["status"] == "done")
    });
    let inbox_b = h.api("GET", &format!("/api/sessions/{sid_b}/inbox"), Value::Null);
    let preserved = inbox_b["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == q_b_id)
        .unwrap();
    assert_eq!(
        preserved["state"], "queued",
        "queued message after valid receipt must be preserved, not dispatched: {inbox_b}"
    );

    // Case C: Notify alone NEVER blocks missing-receipt settlement
    std::fs::write(work.join("hold-task"), "1").unwrap();
    let task_c = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"Notify Only","description":"no-receipt-task","role":"coding"}),
    )["task"]
        .clone();
    let tid_c = task_c["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid_c}/action"),
        json!({"action":"start"}),
    );
    let wf_c = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_c && t["run_id"].is_string())
    });
    let rid_c = wf_c["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_c)
        .unwrap()["run_id"]
        .as_str()
        .unwrap();
    let sid_c = h.api("GET", &format!("/api/runs/{rid_c}"), Value::Null)["run"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.api(
        "POST",
        &format!("/api/sessions/{sid_c}/inbox"),
        json!({"delivery_mode":"notify","body":"just a note"}),
    );
    std::fs::remove_file(work.join("hold-task")).unwrap();
    let settled_c = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_c && t["status"] == "todo" && t["paused"] == true)
    });
    let task_c_final = settled_c["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_c)
        .unwrap();
    assert!(
        task_c_final["error"]
            .as_str()
            .is_some_and(|e| e.contains("artifacts are invalid")),
        "Notify must not block missing-receipt settlement: {task_c_final}"
    );

    // Case D: Stop preserves queued messages & retry attempt a2 MUST NOT auto-forward a1's preserved message!
    std::fs::write(work.join("hold-task"), "1").unwrap();
    let task_d = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"Stop No Cross Attempt","description":"no-receipt-stop","role":"coding"}),
    )["task"]
        .clone();
    let tid_d = task_d["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid_d}/action"),
        json!({"action":"start"}),
    );
    let wf_d = h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_d && t["run_id"].is_string())
    });
    let rid_d = wf_d["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_d)
        .unwrap()["run_id"]
        .as_str()
        .unwrap();
    let sid_d = h.api("GET", &format!("/api/runs/{rid_d}"), Value::Null)["run"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let q_d = h.api(
        "POST",
        &format!("/api/sessions/{sid_d}/inbox"),
        json!({"delivery_mode":"queue","body":"submit-coding-receipt"}),
    );
    let q_d_id = q_d["message"]["id"].as_str().unwrap().to_owned();
    // Explicitly stop the task
    h.api(
        "POST",
        &format!("/api/tasks/{tid_d}/action"),
        json!({"action":"stop"}),
    );
    let _ = std::fs::remove_file(work.join("hold-task"));
    h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid_d && t["status"] == "todo" && t["paused"] == true)
    });
    // Start attempt a2 (which will run without receipt) -> MUST NOT auto-claim a1's preserved message!
    h.api(
        "POST",
        &format!("/api/tasks/{tid_d}/action"),
        json!({"action":"start"}),
    );
    let wf_d2 = h.wait_workflow(|s| {
        s["tasks"].as_array().unwrap().iter().any(|t| {
            t["id"] == tid_d && t["attempt"] == 2 && t["status"] == "todo" && t["paused"] == true
        })
    });
    let task_d2 = wf_d2["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == tid_d)
        .unwrap();
    assert_ne!(
        task_d2["status"], "done",
        "attempt a2 must NOT auto-forward attempt a1's preserved queued message: {task_d2}"
    );
    let (status, error) = h.http(
        "POST",
        &format!("/api/sessions/{sid_d}/inbox"),
        json!({"delivery_mode":"queue","body":"late input for attempt one"}),
    );
    assert!(
        status >= 400,
        "old attempt accepted as ordinary chat: {error}"
    );
    let inbox_d = h.api("GET", &format!("/api/sessions/{sid_d}/inbox"), Value::Null);
    assert_eq!(
        inbox_d["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == q_d_id)
            .unwrap()["state"],
        "queued"
    );
}

#[test]
fn acp_config_removes_legacy_modes_rejects_unsupported_and_silent_swap_and_pauses_invalid_queue() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);

    let make_agent = |name: &str, extra_env: Value| {
        let dir = h.0.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        h.add_acp("codex", name);
        let p = h.0.path().join(format!("agents/{name}.json"));
        let mut cfg: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        cfg["directory"] = json!(dir);
        cfg["timeouts"]["idle_ttl_seconds"] = json!(30);
        if let Some(obj) = extra_env.as_object() {
            for (k, v) in obj {
                cfg["env"][k] = v.clone();
            }
        }
        std::fs::write(&p, cfg.to_string()).unwrap();
    };

    // 1. Legacy-modes-only Agent: NO legacy modes conversion, default run works, explicit --mode fails!
    make_agent("legacy-only", json!({"REIN_FAKE_LEGACY_MODES_ONLY": "1"}));
    let legacy_probe = h.api("POST", "/api/agents/legacy-only/probe", json!({}));
    assert_eq!(
        legacy_probe["config_options"].as_array().unwrap().len(),
        0,
        "legacy modes must NOT be converted to configOptions: {legacy_probe}"
    );
    let legacy_ok = h.start("legacy-only", "hello", None);
    assert_eq!(
        h.wait(&legacy_ok, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let legacy_explicit = h.api(
        "POST",
        "/api/runs",
        json!({
            "agent_id": "legacy-only",
            "prompt": "hello",
            "request_id": Uuid::new_v4().to_string(),
            "config": {"mode": "legacy-plan"}
        }),
    )["run"]
        .clone();
    let legacy_fail = h.wait(&legacy_explicit, &["completed", "failed"]);
    assert_eq!(
        legacy_fail["run"]["state"], "failed",
        "explicit unsupported mode on legacy-only agent must fail: {legacy_fail}"
    );

    // 2. No-config-options Agent: default run works, explicit --model fails!
    make_agent("no-cfg", json!({"REIN_FAKE_NO_CONFIG_OPTIONS": "1"}));
    let no_cfg_ok = h.start("no-cfg", "hello", None);
    assert_eq!(
        h.wait(&no_cfg_ok, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let no_cfg_explicit = h.api(
        "POST",
        "/api/runs",
        json!({
            "agent_id": "no-cfg",
            "prompt": "hello",
            "request_id": Uuid::new_v4().to_string(),
            "config": {"model": "small"}
        }),
    )["run"]
        .clone();
    let no_cfg_fail = h.wait(&no_cfg_explicit, &["completed", "failed"]);
    assert_eq!(no_cfg_fail["run"]["state"], "failed", "{no_cfg_fail}");

    // 3. Silent-swap protection: Agent ignoring requested model change MUST fail!
    make_agent("silent-swap", json!({"REIN_FAKE_SILENT_SWAP": "1"}));
    let swap_run = h.api(
        "POST",
        "/api/runs",
        json!({
            "agent_id": "silent-swap",
            "prompt": "hello",
            "request_id": Uuid::new_v4().to_string(),
            "config": {"model": "small"}
        }),
    )["run"]
        .clone();
    let swap_done = h.wait(&swap_run, &["completed", "failed"]);
    assert_eq!(
        swap_done["run"]["state"], "failed",
        "silent model substitution must be rejected: {swap_done}"
    );

    // 4. ConfigOptionUpdate does NOT rewrite finished Turn history, and invalid queued config pauses instead of silently swapping!
    make_agent("dyn-cfg", json!({}));
    let r1 = h.start("dyn-cfg", "hello", None);
    let r1_done = h.wait(&r1, &["completed", "failed"]);
    assert_eq!(r1_done["run"]["state"], "completed");
    let sid = r1["session_id"].as_str().unwrap();
    // Turn 2 triggers agent-initiated ConfigOptionUpdate narrowing model=small & thought=[low]
    let r2 = h.start("dyn-cfg", "config-update", Some(sid));
    let r2_done = h.wait(&r2, &["completed", "failed"]);
    assert_eq!(r2_done["run"]["state"], "completed");
    // Turn 1's finished record MUST still show model=large (never rewritten by Turn 2's ConfigOptionUpdate!)
    let r1_after = h.api(
        "GET",
        &format!("/api/runs/{}", r1["run_id"].as_str().unwrap()),
        Value::Null,
    );
    assert_eq!(
        r1_after["run"]["effective_config"][0]["currentValue"], "large",
        "ConfigOptionUpdate must never rewrite finished run history: {r1_after}"
    );
    // Queue a message whose saved config snapshot asks for thought_level=high (now invalid under small!)
    let bad_q = h.api(
        "POST",
        &format!("/api/sessions/{sid}/inbox"),
        json!({
            "delivery_mode": "queue",
            "body": "should pause on invalid config",
            "config_snapshot": {"thought_level": "high"}
        }),
    );
    let bad_q_id = bad_q["message"]["id"].as_str().unwrap();
    // Wait briefly for dispatcher to check and pause session
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = h.api("GET", &format!("/api/sessions/{sid}/state"), Value::Null);
        if st["auto_dispatch_paused"] == true
            && st["pause_reason"]
                .as_str()
                .is_some_and(|r| r.contains("config invalid"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "invalid queued config must pause session: {st}"
        );
        std::thread::sleep(Duration::from_millis(60));
    }
    let inbox = h.api("GET", &format!("/api/sessions/{sid}/inbox"), Value::Null);
    assert_eq!(
        inbox["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == bad_q_id)
            .unwrap()["state"],
        "queued",
        "invalid queued message must be preserved in queued state after pause: {inbox}"
    );
}

#[test]
fn acp_quota_context_turn_usage_cost_dedup_fork_exhausted_and_cli() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);

    let make_agent = |name: &str, extra_env: Value| {
        let dir = h.0.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        h.add_acp("codex", name);
        let p = h.0.path().join(format!("agents/{name}.json"));
        let mut cfg: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        cfg["directory"] = json!(dir);
        cfg["timeouts"]["idle_ttl_seconds"] = json!(30);
        if let Some(obj) = extra_env.as_object() {
            for (k, v) in obj {
                cfg["env"][k] = v.clone();
            }
        }
        std::fs::write(&p, cfg.to_string()).unwrap();
    };

    // 1. v2 multi-pool quota + live push + quota-exhausted hint + USD context/cost + fork dedup
    make_agent(
        "q-multi",
        json!({"REIN_FAKE_ACP_VERSION": "2", "REIN_FAKE_QUOTA": "multi", "REIN_FAKE_USAGE_MODE": "cost_usd"}),
    );
    let q_multi: Value =
        serde_json::from_str(&h.ok(&["agent", "quota", "q-multi", "--refresh", "--json"])).unwrap();
    assert_eq!(q_multi["status"], "ok", "{q_multi}");
    assert_eq!(q_multi["pools"].as_array().unwrap().len(), 2, "{q_multi}");
    assert_eq!(q_multi["pools"][0]["meters"].as_array().unwrap().len(), 2);

    // Run turn 1 triggering quota/status_update push -> full snapshot replacement!
    let r1 = h.start("q-multi", "quota-push", None);
    let r1_done = h.wait(&r1, &["completed", "failed"]);
    assert_eq!(r1_done["run"]["state"], "completed", "{r1_done}");
    let q_pushed: Value =
        serde_json::from_str(&h.ok(&["agent", "quota", "q-multi", "--json"])).unwrap();
    assert_eq!(q_pushed["pools"].as_array().unwrap().len(), 1, "{q_pushed}");
    assert_eq!(q_pushed["pools"][0]["meters"][0]["usedPercent"], 80.0);

    let sid = r1["session_id"].as_str().unwrap();
    let s_usage: Value = serde_json::from_str(&h.ok(&["session", "usage", sid, "--json"])).unwrap();
    assert_eq!(s_usage["context"]["used"], 4096, "{s_usage}");
    assert_eq!(s_usage["context"]["size"], 128000, "{s_usage}");
    assert_eq!(s_usage["totals"]["total_tokens"], 20, "{s_usage}");
    assert_eq!(s_usage["session_cost"]["currency"], "USD");
    assert!((s_usage["cost_by_currency"]["USD"].as_f64().unwrap() - 0.05).abs() < 1e-6);

    // Soft Fork from r1: forked child session MUST NOT double-count parent's turn usage!
    let forked = h.api(
        "POST",
        &format!("/api/runs/{}/fork", r1["run_id"].as_str().unwrap()),
        json!({"prompt": "hello fork", "request_id": Uuid::new_v4().to_string()}),
    );
    let fork_run = forked["run"].clone();
    assert_eq!(
        h.wait(&fork_run, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let fork_sid = fork_run["session_id"].as_str().unwrap();
    let fork_usage: Value =
        serde_json::from_str(&h.ok(&["session", "usage", fork_sid, "--json"])).unwrap();
    assert_eq!(
        fork_usage["turn_count"], 1,
        "forked session must only count its own turns, never parent history: {fork_usage}"
    );

    // Quota-exhausted (-32003): surfaces known resetsAt hint & does NOT auto-switch agent/model!
    let r_ex = h.start("q-multi", "quota-exhausted", Some(sid));
    let r_ex_done = h.wait(&r_ex, &["completed", "failed"]);
    assert_eq!(r_ex_done["run"]["state"], "failed", "{r_ex_done}");
    assert!(
        r_ex_done["run"]["error"]
            .as_str()
            .is_some_and(|e| e.contains("2026-12-20T02:00:00Z")),
        "quota-exhausted error must include known reset hint: {r_ex_done}"
    );

    // 2. Empty snapshot -> unreported; Real zero -> ok; Query failure -> query_failed (normal run still succeeds!); Unsupported -> unsupported (normal run still succeeds!)
    make_agent(
        "q-empty",
        json!({"REIN_FAKE_ACP_VERSION": "2", "REIN_FAKE_QUOTA": "empty"}),
    );
    let qe: Value =
        serde_json::from_str(&h.ok(&["agent", "quota", "q-empty", "--refresh", "--json"])).unwrap();
    assert_eq!(qe["status"], "unreported", "{qe}");

    make_agent(
        "q-zero",
        json!({"REIN_FAKE_ACP_VERSION": "2", "REIN_FAKE_QUOTA": "zero"}),
    );
    let qz: Value =
        serde_json::from_str(&h.ok(&["agent", "quota", "q-zero", "--refresh", "--json"])).unwrap();
    assert_eq!(qz["status"], "ok", "{qz}");
    assert_eq!(qz["pools"][0]["meters"][0]["used"], 0.0);

    // Changing a credential value while retaining its key invalidates the previous account snapshot.
    let zero_agent_path = h.0.path().join("agents/q-zero.json");
    let mut zero_agent: Value =
        serde_json::from_slice(&std::fs::read(&zero_agent_path).unwrap()).unwrap();
    zero_agent["env"]["REIN_FAKE_QUOTA"] = json!("multi");
    std::fs::write(&zero_agent_path, zero_agent.to_string()).unwrap();
    let rotated = h.api("GET", "/api/agents/q-zero/quota", Value::Null);
    assert_eq!(rotated["status"], "stale");
    assert_eq!(rotated["pools"], json!([]));
    let refreshed = h.api("POST", "/api/agents/q-zero/quota/refresh", json!({}));
    assert_eq!(refreshed["status"], "ok");
    assert_eq!(refreshed["pools"].as_array().unwrap().len(), 2);

    make_agent(
        "q-fail",
        json!({"REIN_FAKE_ACP_VERSION": "2", "REIN_FAKE_QUOTA": "fail"}),
    );
    let qf: Value =
        serde_json::from_str(&h.ok(&["agent", "quota", "q-fail", "--refresh", "--json"])).unwrap();
    assert_eq!(qf["status"], "query_failed", "{qf}");
    // Quota query failure MUST NOT block normal execution!
    let qf_run = h.start("q-fail", "hello", None);
    assert_eq!(
        h.wait(&qf_run, &["completed", "failed"])["run"]["state"],
        "completed"
    );

    make_agent("q-unsup", json!({"REIN_FAKE_USAGE_MODE": "no_turn_usage"}));
    let qu: Value =
        serde_json::from_str(&h.ok(&["agent", "quota", "q-unsup", "--refresh", "--json"])).unwrap();
    assert_eq!(qu["status"], "unsupported", "{qu}");
    let qu_run = h.start("q-unsup", "hello", None);
    assert_eq!(
        h.wait(&qu_run, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let qu_usage: Value = serde_json::from_str(&h.ok(&[
        "session",
        "usage",
        qu_run["session_id"].as_str().unwrap(),
        "--json",
    ]))
    .unwrap();
    assert_eq!(qu_usage["incomplete"], true, "{qu_usage}");

    // 3. Cost reset protection: Turn 1 (0.10 USD) -> Turn 2 (0.03 USD reset) -> Turn 2 cost_delta is null!
    make_agent(
        "q-reset",
        json!({"REIN_FAKE_ACP_VERSION": "2", "REIN_FAKE_USAGE_MODE": "cost_reset"}),
    );
    let cr1 = h.start("q-reset", "hello", None);
    assert_eq!(
        h.wait(&cr1, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let cr_sid = cr1["session_id"].as_str().unwrap();
    let cr2 = h.start("q-reset", "hello", Some(cr_sid));
    assert_eq!(
        h.wait(&cr2, &["completed", "failed"])["run"]["state"],
        "completed"
    );
    let cr_usage: Value =
        serde_json::from_str(&h.ok(&["session", "usage", cr_sid, "--json"])).unwrap();
    assert_eq!(cr_usage["turns"].as_array().unwrap().len(), 2, "{cr_usage}");
    assert!(
        cr_usage["turns"][1]["cost_delta"].is_null(),
        "cumulative cost reset must not extrapolate per-turn delta: {cr_usage}"
    );

    // 4. Task-level usage aggregation via `rein todo usage <tid> --json`
    make_agent("q-task", json!({"REIN_FAKE_USAGE_MODE": "cost_usd"}));
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"q-task","coding_agents":["q-task"],"review_agents":["q-task"],"automatic":false}),
    );
    let proj = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":proj,"name":"Usage Proj","directories":[h.0.path().join("q-task")]}}),
    );
    let req = h.requirement(proj, "Usage Req");
    let task = h.api(
        "POST",
        "/api/tasks",
        json!({"requirement_id":req,"title":"Usage Task","description":"fixture-cli-report","role":"coding"}),
    )["task"]
        .clone();
    let tid = task["id"].as_str().unwrap();
    h.api(
        "POST",
        &format!("/api/tasks/{tid}/action"),
        json!({"action":"start"}),
    );
    h.wait_workflow(|s| {
        s["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["id"] == tid && t["status"] == "done")
    });
    let t_usage: Value = serde_json::from_str(&h.ok(&["todo", "usage", tid, "--json"])).unwrap();
    assert_eq!(t_usage["totals"]["total_tokens"], 150, "{t_usage}");
    assert_eq!(t_usage["totals"]["thought_tokens"], 20, "{t_usage}");
    assert_eq!(t_usage["totals"]["cached_read_tokens"], 30, "{t_usage}");
    assert!((t_usage["cost_by_currency"]["USD"].as_f64().unwrap() - 0.04).abs() < 1e-6);
}

struct SystemOneFixture {
    _runtime: tokio::runtime::Runtime,
    h: Harness,
    requirement: Uuid,
    path: String,
    url: String,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    saved: Value,
}

impl SystemOneFixture {
    fn prompts(&self) -> Vec<Value> {
        std::fs::read_to_string(self.h.0.path().join("agent-trace.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|entry| entry["method"] == "session/prompt")
            .map(|entry| entry["details"]["prompt"].clone())
            .collect()
    }

    fn calls(&self) -> usize {
        self.calls.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn configure(&self, enabled: bool, require_confirmation: bool) {
        let settings = self.h.api(
            "PUT",
            "/api/decision/settings",
            json!({
                "enabled": enabled,
                "require_confirmation": require_confirmation,
                "url": self.url,
                "api_key": "mock"
            }),
        );
        assert_eq!(settings["enabled"], enabled);
        assert_eq!(settings["require_confirmation"], require_confirmation);
    }

    fn restore(&self) {
        let mut settings = self.saved.clone();
        settings.as_object_mut().unwrap().remove("api_key_hint");
        settings["api_key"] = json!("");
        assert_eq!(
            self.h.api("PUT", "/api/decision/settings", settings),
            self.saved
        );
        assert_eq!(
            self.h.api("GET", "/api/decision/settings", Value::Null),
            self.saved
        );
    }

    fn post(&self, content: &str) -> Value {
        self.h.api("POST", &self.path, system_one_message(content))
    }

    fn wait_route(&self, message: &Value, status: &str) -> Value {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let group = self.h.api("GET", &self.path, Value::Null);
            if let Some(route) = group["routes"].as_array().unwrap().iter().find(|route| {
                route["message_id"] == message["message_id"] && route["status"] == status
            }) {
                return route.clone();
            }
            assert!(Instant::now() < deadline, "waiting for {status}: {group}");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn control(&self, message: &Value, command: &str) -> Value {
        self.h
            .api("POST", &self.endpoint(message), json!({"command": command}))
    }

    fn endpoint(&self, message: &Value) -> String {
        format!(
            "{}/routes/{}",
            self.path,
            message["message_id"].as_str().unwrap()
        )
    }
}

fn system_one_message(content: &str) -> Value {
    json!({
        "request_id": Uuid::new_v4(),
        "routing": "auto",
        "parts": [{"type":"mention","agent_id":"worker"},{"type":"text","text":content}]
    })
}

async fn system_one_answers(body: &Value) -> Value {
    let message = body["state"]["message"].as_str().unwrap_or("");
    if message.contains("slow route") {
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    if message.contains("invalid response") {
        return json!({"answers":{}});
    }
    let create = message.contains("create login")
        || message.contains("实现登录") && !message.contains("多久") && !message.contains("先别");
    let mut answers = serde_json::Map::new();
    for (key, question) in body["questions"].as_object().unwrap() {
        let criteria = question["criteria"].as_object().unwrap();
        let selected = match key.as_str() {
            "intent" if create => "create_task",
            "intent" if message.contains("plan speak") => "plan",
            "intent" if message.contains("status of login") => "task_status",
            "intent" if message.contains("discuss topic") => "discuss",
            "intent" => "consult",
            "atomic" if create => "yes",
            "atomic" => "no",
            "interaction" if message.contains("discuss topic") => "discussion",
            "interaction" => "single",
            "continuity" if message.contains("那性能呢") => "continue",
            "continuity" => "new",
            "recipient" if message.contains("那性能呢") => criteria
                .iter()
                .find(|(_, value)| **value == "worker")
                .map(|(key, _)| key.as_str())
                .unwrap_or("none"),
            "state" => "summary",
            "discussion_context" if message.contains("补充约束") => "continue",
            _ => "none",
        };
        assert!(criteria.contains_key(selected), "{key} {selected}");
        let probabilities: serde_json::Map<String, Value> = criteria
            .keys()
            .map(|option| {
                (
                    option.clone(),
                    json!(if option == selected { 1.0 } else { 0.0 }),
                )
            })
            .collect();
        let confidence = if key == "intent" && message.contains("那性能呢") {
            0.82
        } else {
            0.99
        };
        answers.insert(key.clone(), json!({
            "type":"choice", "choice":selected, "confidence":confidence, "probabilities":probabilities
        }));
    }
    json!({"answers":answers})
}

fn system_one_fixture() -> SystemOneFixture {
    use axum::{Json, Router, routing::post};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    runtime.spawn(async move {
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        let router = Router::new().route(
            "/systemone",
            post(
                move |headers: axum::http::HeaderMap, Json(body): Json<Value>| {
                    assert_eq!(headers["authorization"], "Bearer mock");
                    assert_eq!(headers["ark-beta-systemone-api"], "true");
                    counted.fetch_add(1, Ordering::SeqCst);
                    async move { Json(system_one_answers(&body).await) }
                },
            ),
        );
        axum::serve(listener, router).await.unwrap();
    });

    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coordinator");
    h.add_acp("fixture", "worker");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coordinator","coding_agents":["worker"],"automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api("POST","/api/projects",json!({"project":{"id":project,"name":"Decision test","directories":[h.0.path().join("worker")]}}));
    let requirement = h.requirement(project, "Group decisions");
    let path = format!("/api/requirements/{requirement}/chat");
    let saved = h.api("GET", "/api/decision/settings", Value::Null);
    assert_eq!(saved["enabled"], false);
    assert_eq!(saved["require_confirmation"], false);
    assert!(saved["api_key_hint"].is_null());
    SystemOneFixture {
        _runtime: runtime,
        h,
        requirement,
        path,
        url: format!("http://{address}/systemone"),
        calls,
        saved,
    }
}

#[test]
fn group_addresses_broadcast_and_discussion_have_durable_receipts() {
    let f = system_one_fixture();
    let h = &f.h;
    h.add_acp("fixture", "Annie");
    h.add_acp("fixture", "Peter");
    h.add_acp("fixture", "offline");
    h.api("POST", "/api/agents/offline/availability", json!({"enabled":false}));
    f.configure(true, false);
    let send = |text: &str| json!({
        "routing":"auto", "request_id":Uuid::new_v4(),
        "parts":[{"type":"text","text":text}]
    });
    let details = |post: &Value| h.api("GET", &format!("{}/delivery/{}", f.path, post["request_id"].as_str().unwrap()), Value::Null);
    assert_eq!(h.http("POST", &f.path, send("offline 请处理")).0, 400);
    let named = send("Annie 别闲着，你也来验证");
    h.api("POST", &f.path, named.clone());
    let receipt = details(&named);
    assert_eq!(receipt["rule"], "named");
    assert_eq!(receipt["deliveries"][0]["agent_id"], "Annie");
    assert_eq!(receipt["deliveries"].as_array().unwrap().len(), 1);
    let all = send("@所有人 请分别回复");
    h.api("POST", &f.path, all.clone());
    assert_eq!(details(&all)["deliveries"].as_array().unwrap().len(), 4);
    let settings = |limit| json!({"main_agent":"coordinator","max_discussion_members":limit});
    assert_eq!(h.http("POST","/api/agents/roles",settings(1)).0,400);
    h.api("POST","/api/agents/roles",settings(3));
    let topic = send("所有人开始讨论一个问题");
    let (status, reason) = h.http("POST", &f.path, topic.clone());
    assert_eq!(status,400,"{reason}");
    assert!(reason.to_string().contains("最多允许 3 人"));
    h.api("POST","/api/agents/roles",settings(4));
    h.api("POST", &f.path, topic.clone());
    h.api("POST", &f.path, topic.clone());
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let receipt = details(&topic);
        assert_eq!(receipt["members"].as_array().unwrap().len(),4);
        if receipt["discussion"] == "done" {
            let deliveries = receipt["deliveries"].as_array().unwrap();
            assert_eq!(deliveries.len(),5,"{receipt}");
            for member in receipt["members"].as_array().unwrap() {
                assert!(deliveries.iter().any(|d| d["agent_id"] == *member && d["summary"] == false && d["state"] == "replied"));
            }
            assert_eq!(deliveries[4]["summary"],true);
            break;
        }
        assert!(Instant::now()<deadline,"{receipt}");
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(f.calls(),0);
    h.ok(&["daemon","restart"]);
    assert_eq!(details(&topic)["deliveries"].as_array().unwrap().len(),5);
    assert_eq!(h.api("GET","/api/agents/roles",Value::Null)["settings"]["max_discussion_members"],4);
    assert_eq!(details(&named)["rule"],"named");
}

#[test]
fn system_one_disabled_uses_basic_routes_and_rejects_unknown_settings() {
    let fixture = system_one_fixture();
    let h = &fixture.h;
    let (status, error) = h.http(
        "PUT",
        "/api/decision/settings",
        json!({"url":fixture.url, "enabled":true, "shadow":false}),
    );
    assert_eq!(status, 422);
    assert!(
        error["text"]
            .as_str()
            .unwrap()
            .contains("unknown field `shadow`")
    );
    assert_eq!(
        h.api("GET", "/api/decision/settings", Value::Null),
        fixture.saved
    );
    let message = fixture.post("create login");
    let run = h.group_reply(fixture.requirement, &message);
    assert_eq!(h.get(&run)["agent_id"], "worker");
    assert_eq!(fixture.prompts().len(), 1);
    assert_eq!(fixture.calls(), 0);
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());
    let defaults = h.api(
        "PUT",
        "/api/decision/settings",
        json!({"url":fixture.url, "enabled":true, "api_key":"mock"}),
    );
    assert_eq!(defaults["require_confirmation"], false);
    fixture.restore();
}

#[test]
fn system_one_plan_intent_never_hijacks_explicit_non_main_mention() {
    let fixture = system_one_fixture();
    let h = &fixture.h;
    fixture.configure(true, false);
    let mentioned = h.api(
        "POST",
        &fixture.path,
        json!({
            "request_id": Uuid::new_v4(),
            "routing": "auto",
            "parts": [
                {"type": "mention", "agent_id": "worker", "label": "worker"},
                {"type": "text", "text": " plan speak"}
            ]
        }),
    );
    let route = fixture.wait_route(&mentioned, "dispatched");
    assert_eq!(route["recipients"], json!(["worker"]));
    let reply = h.group_reply(fixture.requirement, &mentioned);
    assert_eq!(h.get(&reply)["agent_id"], "worker");

    let unmentioned = h.api(
        "POST",
        &fixture.path,
        json!({
            "request_id": Uuid::new_v4(),
            "routing": "auto",
            "parts": [{"type": "text", "text": "plan speak"}]
        }),
    );
    let plan_route = fixture.wait_route(&unmentioned, "dispatched");
    assert_eq!(plan_route["action"]["kind"], "plan");
    assert_eq!(plan_route["action"]["agent_id"], "coordinator");
    fixture.restore();
}

#[test]
fn group_unseen_uses_recent_tail_for_fresh_session_and_advances_after_reply() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "coordinator");
    h.add_acp("fixture", "worker");
    h.api(
        "POST",
        "/api/agents/roles",
        json!({"main_agent":"coordinator","coding_agents":["worker"],"automatic":false}),
    );
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Unseen","directories":[h.0.path().join("worker")]}}),
    );
    let requirement = h.requirement(project, "Unseen cursor");

    // Seed several earlier turns with coordinator before worker ever speaks.
    let mut seeded = Vec::new();
    for i in 1..=3 {
        let msg = h.group_post(requirement, &format!("seed {i}"), Some("coordinator"));
        let _ = h.group_reply(requirement, &msg);
        seeded.push(msg["message_id"].as_str().unwrap().to_owned());
    }

    // Fresh worker session calling --unseen --limit 2 gets the 2 most recent messages, not seq 1..2.
    let first = h.group_post(requirement, "fixture-unseen-tail", Some("worker"));
    let first_reply = json_agent_reply(&h.get(&h.group_reply(requirement, &first)));
    let unseen_first = first_reply["unseen"]["messages"].as_array().unwrap();
    assert_eq!(unseen_first.len(), 2, "{first_reply}");
    assert!(
        unseen_first[0]["sequence"].as_i64().unwrap()
            < unseen_first[1]["sequence"].as_i64().unwrap(),
        "unseen tail should remain chronological: {first_reply}"
    );
    assert!(
        unseen_first
            .iter()
            .any(|m| m["id"] == seeded[2] || m["reply_to"] == seeded[2]),
        "fresh session should see latest messages instead of seq 1..2: {first_reply}"
    );
    assert_eq!(first_reply["again"]["messages"], json!([]));

    // Now have coordinator speak a turn without calling --unseen, then worker speaks again.
    // Coordinator's prior reply must have advanced coordinator's group_read_sequence so
    // coordinator only sees messages posted AFTER its own last reply.
    let between = h.group_post(requirement, "between turns", Some("worker"));
    let _ = h.group_reply(requirement, &between);

    let coord_check = h.group_post(requirement, "fixture-unseen-tail", Some("coordinator"));
    let coord_reply = json_agent_reply(&h.get(&h.group_reply(requirement, &coord_check)));
    let coord_page1 = coord_reply["unseen"]["messages"].as_array().unwrap();
    let coord_page2 = coord_reply["again"]["messages"].as_array().unwrap();
    assert_eq!(coord_page1.len(), 2, "{coord_reply}");
    assert_eq!(coord_page2.len(), 2, "{coord_reply}");
    assert!(
        coord_page1
            .iter()
            .chain(coord_page2.iter())
            .all(|m| m["id"] != seeded[0] && m["id"] != seeded[1] && m["id"] != seeded[2]),
        "coordinator must not replay messages from before its last reply: {coord_reply}"
    );
    assert!(
        coord_page1
            .iter()
            .any(|m| m["id"] == first["message_id"] || m["reply_to"] == first["message_id"]),
        "page 1 should start right after coordinator's last reply: {coord_reply}"
    );
    assert!(
        coord_page2
            .iter()
            .any(|m| m["id"] == between["message_id"] || m["reply_to"] == between["message_id"]),
        "page 2 should continue smoothly to subsequent messages: {coord_reply}"
    );
    assert_eq!(coord_reply["unseen"]["pagination"]["has_more"], true);
    assert_eq!(coord_reply["again"]["pagination"]["has_more"], false);
}

#[test]
fn system_one_auto_confirms_and_starts_once_after_replay_and_restart() {
    let fixture = system_one_fixture();
    let h = &fixture.h;
    fixture.configure(true, false);
    let body = system_one_message("create login");
    let message = h.api("POST", &fixture.path, body.clone());
    let route = fixture.wait_route(&message, "dispatched");
    assert_eq!(route["action"]["task_id"], message["message_id"]);
    assert_eq!(route["action"]["agent_id"], "worker");
    assert_eq!(route["recipients"], json!([]));
    let done = h.wait_workflow(|state| state["tasks"][0]["status"] == "done");
    let task = &done["tasks"][0];
    assert_eq!(task["id"], message["message_id"]);
    assert_eq!(task["preferred_agent"], "worker");
    assert_eq!(task["attempt"], 1);
    let run = task["last_run_id"].as_str().unwrap();
    assert_eq!(
        h.api("GET", &format!("/api/runs/{run}"), Value::Null)["agent_id"],
        "worker"
    );
    for restart in [false, true] {
        if restart {
            h.ok(&["daemon", "stop"]);
            h.ok(&["daemon", "start"]);
        }
        assert_eq!(h.api("POST", &fixture.path, body.clone()), message);
        let tasks = h.workflow()["tasks"].clone();
        assert_eq!(tasks.as_array().unwrap().len(), 1);
        assert_eq!(tasks[0]["attempt"], 1);
        assert_eq!(tasks[0]["last_run_id"], run);
        let audit = h.api(
            "GET",
            &format!("{}/decision-audit", fixture.path),
            Value::Null,
        );
        assert_eq!(audit["entries"].as_array().unwrap().len(), 1);
        let entry = &audit["entries"][0];
        assert_eq!(entry["message_id"], message["message_id"]);
        assert_eq!(entry["status"], "dispatched");
        assert_eq!(entry["action"]["task_id"], task["id"]);
        assert_eq!(
            entry["decision"]["answers"]["intent"]["choice"],
            "create_task"
        );
        assert_eq!(fixture.calls(), 1);
        assert_eq!(fixture.prompts().len(), 1);
    }
    eprintln!(
        "request={} task={} run={run} attempts=1 calls=1 prompts=1",
        body["request_id"], task["id"]
    );
    fixture.restore();
}

#[test]
fn system_one_manual_confirmation_and_discussion_use_durable_group_routes() {
    let fixture = system_one_fixture();
    let h = &fixture.h;
    let path = &fixture.path;
    let requirement = fixture.requirement;
    fixture.configure(true, true);
    let direct = h.group_post(requirement, "create login", Some("worker"));
    let member = h.group_reply(requirement, &direct);
    assert_eq!(h.get(&member)["agent_id"], "worker");
    let prompts = fixture.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(
        prompts[0][0]["text"]
            .as_str()
            .unwrap()
            .contains("Rein execution role: Group.")
    );
    assert_eq!(fixture.calls(), 0);
    let cancelled = fixture.post("create login to cancel");
    fixture.wait_route(&cancelled, "awaiting_confirmation");
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());
    fixture.control(&cancelled, "cancel");
    fixture.wait_route(&cancelled, "cancelled");
    assert_eq!(
        h.http(
            "POST",
            &fixture.endpoint(&cancelled),
            json!({"command":"confirm"})
        )
        .0,
        400
    );
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());

    let outsider = h.api("POST", path, json!({
        "request_id": Uuid::new_v4(), "routing":"auto",
        "parts":[{"type":"mention","agent_id":"coordinator"},{"type":"text","text":"create login"}]
    }));
    let route = fixture.wait_route(&outsider, "dispatched");
    assert_ne!(route["action"]["kind"], "create_task");
    assert_eq!(
        h.get(&h.group_reply(requirement, &outsider))["agent_id"],
        "coordinator"
    );
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());
    assert_eq!(fixture.calls(), 2);
    assert_eq!(fixture.prompts().len(), 2);

    let stale = fixture.post("create login with changed roles");
    fixture.wait_route(&stale, "awaiting_confirmation");
    let roles = h.api("GET", "/api/agents/roles", Value::Null)["settings"].clone();
    let mut changed = roles.clone();
    changed["coding_agents"] = json!([]);
    h.api("POST", "/api/agents/roles", changed);
    let (status, error) = h.http(
        "POST",
        &fixture.endpoint(&stale),
        json!({"command":"confirm_start"}),
    );
    assert_eq!(status, 400);
    assert!(
        error["error"].as_str().unwrap().contains("执行人不在角色池"),
        "{error}"
    );
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());
    fixture.control(&stale, "cancel");
    h.api("POST", "/api/agents/roles", roles);

    let create = fixture.post("create login");
    let route = fixture.wait_route(&create, "awaiting_confirmation");
    assert_eq!(route["action"]["agent_id"], "worker");
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());
    let receipt = fixture.control(&create, "confirm");
    assert_eq!(receipt["status"], "dispatched");
    assert_eq!(fixture.control(&create, "confirm"), receipt);
    assert_eq!(fixture.control(&create, "confirm_start"), receipt);
    let workflow = h.workflow();
    let tasks = workflow["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["preferred_agent"], "worker");
    assert_eq!(tasks[0]["paused"], true);
    assert_eq!(tasks[0]["attempt"], 0);
    assert!(tasks[0]["last_run_id"].is_null());
    assert_eq!(
        fixture.wait_route(&create, "dispatched")["recipients"],
        json!([])
    );
    assert_eq!(fixture.calls(), 4);
    assert_eq!(fixture.prompts().len(), 2);
    let task_id = tasks[0]["id"].as_str().unwrap();
    assert_eq!(tasks[0]["id"], create["message_id"]);
    let query = h.api(
        "POST",
        path,
        json!({
            "request_id": Uuid::new_v4(), "routing":"auto",
            "parts": [
                {"type":"reference","kind":"task","id":task_id,"label":"login"},
                {"type":"text","text":" status of login"}
            ]
        }),
    );
    assert_eq!(
        fixture.wait_route(&query, "dispatched")["action"]["kind"],
        "task_status"
    );
    let fallback = fixture.post("invalid response");
    assert_eq!(
        fixture.wait_route(&fallback, "dispatched")["fallback"],
        true
    );
    assert_eq!(
        h.get(&h.group_reply(requirement, &fallback))["agent_id"],
        "worker"
    );
    let consult = fixture.post("how long would login take?");
    fixture.wait_route(&consult, "dispatched");
    h.group_reply(requirement, &consult);
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 1);

    for text in ["实现登录需要多久？", "先别实现登录"] {
        let message = fixture.post(text);
        fixture.wait_route(&message, "dispatched");
        h.group_reply(requirement, &message);
    }
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 1);
    let continued = h.api(
        "POST",
        path,
        json!({
            "request_id": Uuid::new_v4(), "routing":"auto",
            "parts": [{"type":"text","text":"那性能呢？"}]
        }),
    );
    assert_eq!(
        fixture.wait_route(&continued, "dispatched")["action"]["kind"],
        "continue"
    );
    assert_eq!(
        h.get(&h.group_reply(requirement, &continued))["agent_id"],
        "worker"
    );
    let cancel = fixture.post("slow route create login");
    fixture.control(&cancel, "cancel");
    fixture.wait_route(&cancel, "cancelled");
    let restart = fixture.post("slow route consult");
    h.ok(&["daemon", "stop"]);
    h.ok(&["daemon", "start"]);
    fixture.wait_route(&restart, "dispatched");
    h.group_reply(requirement, &restart);
    let history = h.api("GET", path, Value::Null);
    assert_eq!(
        history["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["reply_to"] == cancel["message_id"])
            .count(),
        0
    );
    assert_eq!(
        history["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["reply_to"] == restart["message_id"])
            .count(),
        1
    );
    fixture.configure(false, true);
    let stopped = h.api(
        "POST",
        path,
        json!({
            "request_id": Uuid::new_v4(), "target":{"type":"discussion"},
            "parts": [
                {"type":"mention","agent_id":"worker"},
                {"type":"mention","agent_id":"coordinator"},
                {"type":"text","text":" stop this discussion"}
            ]
        }),
    );
    let stop_path = format!(
        "{path}/discussions/{}",
        stopped["message_id"].as_str().unwrap()
    );
    h.api("POST", &stop_path, json!({"command":"stop"}));
    h.api("POST", &stop_path, json!({"command":"stop"}));
    assert!(h.api("GET", path, Value::Null)["discussion"].is_null());
    let discussed = h.api(
        "POST",
        path,
        json!({
            "request_id": Uuid::new_v4(), "target":{"type":"discussion"},
            "parts": [
                {"type":"mention","agent_id":"worker"},
                {"type":"mention","agent_id":"coordinator"},
                {"type":"text","text":" explicit discussion"}
            ]
        }),
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let history = h.api("GET", path, Value::Null);
        if history["discussion"].is_null() {
            let messages = history["messages"].as_array().unwrap();
            let first = messages
                .iter()
                .find(|m| m["reply_to"] == discussed["message_id"] && m["kind"] == "assistant")
                .unwrap();
            let second = messages
                .iter()
                .find(|m| m["reply_to"] == first["id"] && m["kind"] == "assistant")
                .unwrap();
            assert_eq!(first["agent_id"], "worker");
            assert_eq!(first["record"]["run"]["session_id"], member["session_id"]);
            assert_ne!(first["agent_id"], second["agent_id"]);
            assert!(
                messages
                    .iter()
                    .any(|m| m["reply_to"] == second["id"] && m["kind"] == "assistant")
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "discussion did not finish: {history}"
        );
        thread::sleep(Duration::from_millis(100));
    }
    fixture.configure(true, true);
    let smart = h.api(
        "POST",
        path,
        json!({
            "request_id": Uuid::new_v4(), "routing":"auto",
            "parts": [
                {"type":"mention","agent_id":"worker"},
                {"type":"mention","agent_id":"coordinator"},
                {"type":"text","text":" discuss topic"}
            ]
        }),
    );
    assert_eq!(
        fixture.wait_route(&smart, "dispatched")["action"]["kind"],
        "discussion"
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let history = h.api("GET", path, Value::Null);
        if history["discussion"].is_null() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "smart discussion did not finish: {history}"
        );
        thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(h.workflow()["tasks"][0]["attempt"], 0);
    let audit = h.api("GET", &format!("{path}/decision-audit"), Value::Null);
    assert!(
        audit["discussion_decisions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|turn| {
                turn["discussion_id"] == smart["message_id"]
                    && turn["decision"]["answers"]["state"]["choice"] == "summary"
            })
    );
    eprintln!(
        "task={task_id} attempts=0 calls={} discussion_decisions={}",
        fixture.calls(),
        audit["discussion_decisions"].as_array().unwrap().len()
    );
    fixture.restore();
}

#[test]
fn system_one_confirm_start_requires_separate_tool_approval() {
    let fixture = system_one_fixture();
    let h = &fixture.h;
    let worker = h.0.path().join("agents/worker.json");
    let mut config: Value = serde_json::from_slice(&std::fs::read(&worker).unwrap()).unwrap();
    config["permissions"] = json!("workspace_write");
    std::fs::write(&worker, config.to_string()).unwrap();
    fixture.configure(true, true);
    let start = fixture.post("create login and execute");
    fixture.wait_route(&start, "awaiting_confirmation");
    assert!(h.workflow()["tasks"].as_array().unwrap().is_empty());
    let id = start["message_id"].as_str().unwrap();
    let directory = h.0.path().join("tasks").join(id);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("require-approval"), "").unwrap();
    let receipt = fixture.control(&start, "confirm_start");
    assert_eq!(receipt["status"], "dispatched");
    let waiting =
        h.wait_workflow(|state| state["tasks"][0]["execution_state"] == "waiting_approval");
    let task = &waiting["tasks"][0];
    assert_eq!(task["id"], id);
    assert_eq!(task["agent_id"], "worker");
    assert_eq!(task["attempt"], 1);
    let run_id = task["run_id"].as_str().unwrap();
    let record = h.api("GET", &format!("/api/runs/{run_id}"), Value::Null);
    let interaction = &record["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|event| event["event"]["type"] == "interaction")
        .unwrap()["event"];
    assert_eq!(interaction["method"], "session/request_permission");
    assert_eq!(fixture.control(&start, "confirm_start"), receipt);
    assert_eq!(h.get(&record["run"])["run"]["state"], "waiting_approval");
    assert_eq!(
        h.control(
            &record["run"],
            "reply",
            json!({
                "interaction_id": interaction["interaction_id"], "response":{"option_id":"allow"}
            })
        )
        .0,
        200
    );
    let done = h.wait_workflow(|state| state["tasks"][0]["status"] == "done");
    assert_eq!(done["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(done["tasks"][0]["attempt"], 1);
    assert_eq!(done["tasks"][0]["last_run_id"], run_id);
    assert_eq!(fixture.calls(), 1);
    assert_eq!(fixture.prompts().len(), 1);
    eprintln!("task={id} run={run_id} attempts=1 prompts=1 tool_approvals=1");
    fixture.restore();
}
#[test]
#[ignore = "uses the configured live System One API with synthetic messages"]
fn system_one_live_synthetic_group_smoke() {
    let source = std::env::var_os("REIN_DECISION_SMOKE_CONFIG")
        .expect("set REIN_DECISION_SMOKE_CONFIG to a local decision.json");
    let mut config: Value =
        serde_json::from_slice(&std::fs::read(source).expect("read decision settings"))
            .expect("valid decision settings");
    let url = reqwest::Url::parse(
        config["url"]
            .as_str()
            .unwrap_or("https://ark.cn-beijing.volces.com/api/v1/systemone"),
    )
    .unwrap();
    assert_eq!(url.scheme(), "https");
    assert_eq!(url.host_str(), Some("ark.cn-beijing.volces.com"));
    assert_eq!(url.path().trim_end_matches('/'), "/api/v1/systemone");
    config["enabled"] = json!(true);
    config.as_object_mut().unwrap().remove("shadow");
    config["require_confirmation"] = json!(true);
    let h = Harness::new();
    let settings = h.0.path().join("decision.json");
    std::fs::write(&settings, serde_json::to_vec(&config).unwrap()).unwrap();
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o600)).unwrap();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "Chris");
    h.add_acp("fixture", "Peter");
    h.add_acp("fixture", "Alice");
    h.api("POST","/api/agents/roles",json!({"main_agent":"Chris","coding_agents":["Peter"],"review_agents":["Alice"],"automatic":false}));
    let project = Uuid::new_v4();
    h.api("POST","/api/projects",json!({"project":{"id":project,"name":"Synthetic System One test","directories":[h.0.path().join("Peter")]}}));
    let requirement = h.requirement(project, "Synthetic login example");
    let path = format!("/api/requirements/{requirement}/chat");
    let post = |text: &str| {
        h.api("POST",&path,json!({"request_id":Uuid::new_v4(),"routing":"auto","parts":[{"type":"mention","agent_id":"Peter"},{"type":"text","text":text}]}))
    };
    let wait = |message: &Value| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let history = h.api("GET", &path, Value::Null);
            if let Some(route) = history["routes"].as_array().unwrap().iter().find(|route| {
                route["message_id"] == message["message_id"] && route["status"] != "pending"
            }) {
                break route.clone();
            }
            assert!(Instant::now() < deadline, "live route timed out");
            thread::sleep(Duration::from_millis(50));
        }
    };
    let request = post(" 实现登录功能");
    let route = wait(&request);
    assert_eq!(
        route["status"], "awaiting_confirmation",
        "synthetic route outcome: {route}"
    );
    assert_eq!(route["action"]["kind"], "create_task");
    assert_eq!(route["action"]["agent_id"], "Peter");
    h.api(
        "POST",
        &format!("{path}/routes/{}", request["message_id"].as_str().unwrap()),
        json!({"command":"confirm"}),
    );
    let tasks = h.workflow()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["preferred_agent"], "Peter");
    let query = post(" 你觉得实现登录功能需要多久？");
    assert_eq!(wait(&query)["status"], "dispatched");
    h.group_reply(requirement, &query);
    assert_eq!(h.workflow()["tasks"].as_array().unwrap().len(), 1);
    let audit = h.api("GET", &format!("{path}/decision-audit"), Value::Null);
    assert_eq!(audit["fallback_count"], 0);
    eprintln!(
        "live synthetic routes verified, p50={}ms p95={}ms",
        audit["p50_ms"], audit["p95_ms"]
    );
}

#[test]
fn user_request_discard_races_and_group_receipts_survive_restart() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "worker");
    let project = Uuid::new_v4();
    h.api(
        "POST",
        "/api/projects",
        json!({"project":{"id":project,"name":"Receipts","directories":[h.0.path()]}}),
    );
    let req = h.requirement(project, "first");
    let other = h.requirement(project, "second");
    let path = format!("/api/requirements/{req}/chat");
    let group = Uuid::new_v4();
    let receipt = format!("{path}/requests/{group}");
    let payload = json!({"request_id":group,"routing":"auto","parts":[{"type":"mention","agent_id":"worker"},{"type":"text","text":" group receipt"}]});
    let posted = h.api("POST", &path, payload.clone());
    h.group_reply(req, &posted);
    assert_eq!(h.api("DELETE", &receipt, Value::Null)["state"], "accepted");
    assert_eq!(
        h.http(
            "GET",
            &format!("/api/requirements/{other}/chat/requests/{group}"),
            Value::Null
        )
        .0,
        409
    );
    let mut changed = payload.clone();
    changed["config"] = json!({"model":"large"});
    assert_ne!(h.http("POST", &path, changed).0, 200);
    let discarded = Uuid::new_v4();
    let dropped = format!("{path}/requests/{discarded}");
    assert_eq!(h.api("DELETE", &dropped, Value::Null)["state"], "discarded");
    let direct = Uuid::new_v4();
    let deleted = format!("/api/run-requests/{direct}");
    assert_eq!(h.api("DELETE", &deleted, Value::Null)["state"], "discarded");
    h.ok(&["daemon", "restart"]);
    assert_eq!(
        h.api("POST", &path, payload.clone())["message_id"],
        posted["message_id"]
    );
    assert_eq!(h.api("GET", &receipt, Value::Null)["state"], "accepted");
    let mut delayed = payload;
    delayed["request_id"] = json!(discarded);
    assert_ne!(h.http("POST", &path, delayed).0, 200);
    assert_eq!(h.api("GET", &dropped, Value::Null)["state"], "discarded");
    assert_eq!(h.api("DELETE", &deleted, Value::Null)["state"], "discarded");
    assert_eq!(
        h.http(
            "POST",
            "/api/runs",
            json!({"agent_id":"worker","request_id":direct,"prompt":"late"})
        )
        .0,
        409
    );
    for _ in 0..4 {
        let id = Uuid::new_v4();
        let status = format!("/api/run-requests/{id}");
        let data = json!({"request_id":id,"agent_id":"worker","prompt":"race receipt"});
        thread::scope(|scope| {
            let submit = scope.spawn(|| h.http("POST", "/api/runs", data.clone()));
            let decision = h.api("DELETE", &status, Value::Null);
            let (code, body) = submit.join().unwrap();
            let state = h.api("GET", &status, Value::Null);
            assert_eq!(decision, state);
            match code {
                200 => {
                    assert_eq!(state["state"], "accepted");
                    assert_eq!(state["run"]["id"], body["run"]["run_id"]);
                    h.wait(&body["run"], &["completed"]);
                }
                409 => assert_eq!(state["state"], "discarded"),
                _ => panic!("{code}: {body}"),
            }
        })
    }
}

#[test]
fn acp_detached_session_refreshes_models_without_rewriting_history() {
    let h = Harness::new();
    h.ok(&["daemon", "start"]);
    h.add_acp("fixture", "catalog");
    let run = h.start("catalog", "first", None);
    h.wait(&run, &["completed"]);
    let sid = run["session_id"].as_str().unwrap();
    let path = format!("/api/sessions/{sid}/config");
    h.ok(&["daemon", "restart"]);
    h.sql(&format!(
        "UPDATE acp_session_config SET effective=json_set(effective,
          '$[0].currentValue','retired',
          '$[0].options',json('[{{\"name\":\"Retired\",\"value\":\"retired\"}}]')),
          desired=json_set(desired,'$.model','small') WHERE session_id='{sid}'"
    ));
    h.sql("UPDATE acp_agent_capabilities SET probed_at='2000-01-01' WHERE agent_id='catalog'");
    let old = h.api("GET", &path, Value::Null);
    assert_eq!(old["catalog_stale"], true);
    let probe = h.api("POST", "/api/agents/catalog/probe", json!({}));
    let fresh = h.api("GET", &path, Value::Null);
    assert_eq!(fresh["catalog_stale"], false);
    assert_eq!(fresh["available"][0], probe["config_options"][0]);
    assert_eq!(fresh["effective"][0]["currentValue"], "retired");
    assert_eq!(fresh["available"][1], old["available"][1]);
    assert_eq!(fresh["desired"]["model"], "small");
    assert_eq!(fresh["revision"], old["revision"]);
    let next = h.start("catalog", "next", Some(sid));
    let done = h.wait(&next, &["completed", "failed"]);
    assert_eq!(done["run"]["state"], "completed");
    assert_eq!(done["run"]["effective_config"][0]["currentValue"], "small");
}

#[test]
fn daemon_falls_back_when_requested_port_is_busy() {
    let h = Harness::new();
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let requested = occupied.local_addr().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rein"))
        .env("HOME", h.0.path())
        .env("REIND_HOME", h.0.path())
        .env("REIND_HTTP_ADDR", requested.to_string())
        .args(["daemon", "start", "--json"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let started: Value = serde_json::from_slice(&output.stdout).unwrap();
    let endpoint: rein::Endpoint =
        serde_json::from_slice(&std::fs::read(h.0.path().join(rein::ENDPOINT_FILE)).unwrap())
            .unwrap();
    assert_eq!(endpoint.address.ip(), requested.ip());
    assert_ne!(endpoint.address.port(), requested.port());
    assert_ne!(endpoint.address.port(), 0);
    assert_eq!(
        started["console_url"],
        format!("http://{}", endpoint.address)
    );
    for action in ["status", "start"] {
        let status: Value = serde_json::from_str(&h.ok(&["daemon", action, "--json"])).unwrap();
        assert_eq!(status["console_url"], started["console_url"]);
        assert_eq!(status["pid"], started["pid"]);
    }
}
