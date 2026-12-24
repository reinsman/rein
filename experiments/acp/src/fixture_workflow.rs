//! Deterministic business behavior used by the repository's ACP integration tests.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn call(args: &[&str]) -> Result<Value> {
    let output = Command::new("rein")
        .args(args)
        .arg("--json")
        .output()
        .context("execute fixture Rein CLI")?;
    serde_json::from_slice(if output.status.success() {
        &output.stdout
    } else {
        &output.stderr
    })
    .with_context(|| format!("fixture CLI returned invalid JSON for {args:?}"))
}
fn value<'a>(entry: &'a Value, key: &str) -> Result<&'a str> {
    entry[key]
        .as_str()
        .with_context(|| format!("missing {key}"))
}
fn env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("missing fixture environment {name}"))
}
fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn write_json(path: &Path, data: &Value) -> Result<()> {
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(data)?)?;
    fs::rename(temporary, path)?;
    Ok(())
}

pub fn platform_receipt(prompt: &str) -> Result<Option<Value>> {
    macro_rules! c {($($arg:expr),*$(,)?)=>{call(&[$($arg),*])?}}
    if prompt == "fixture-platform-memory" {
        let context = c!("context");
        let mut answer = json!({"context":context,"other":c!("memory","search","--agent","another","--query","history")});
        if !context["allowed_actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|action| action == "memory.search"))
        {
            answer["own"] = c!(
                "memory",
                "search",
                "--agent",
                &env("REIN_AGENT_NAME")?,
                "--query",
                "history"
            );
        }
        return Ok(Some(answer));
    }
    if prompt.ends_with("fixture-coordination-start") {
        let context = c!("context");
        let spec = c!(
            "spec",
            "create",
            "--title",
            "Deferred spec",
            "--description",
            "Plan the requested feature"
        );
        let sid = value(&spec["spec"], "id")?;
        let first = c!("spec", "start", sid);
        let second = c!("spec", "start", sid);
        let args = [
            "delegation",
            "create",
            "--title",
            "Delegated check",
            "--description",
            "fixture-cli-report",
            "--request-id",
            "delegated-1",
        ];
        let delegated = call(&args)?;
        return Ok(Some(
            json!({"context":context,"spec":sid,"first":first,"second":second,"delegated":delegated,"duplicate":call(&args)?}),
        ));
    }
    if prompt.contains("REIN COORDINATION EVENT") {
        let context = c!("context");
        let event: Value = serde_json::from_str(
            prompt
                .rsplit_once('\n')
                .context("missing coordination payload")?
                .1,
        )?;
        let mut answer = json!({"context":context,"event":event,"outside":c!("project","create","--name","Unauthorized"),"blockers":c!("doctor","blockers")});
        if event["kind"] == "delegation" {
            answer["delegation"] = c!("delegation", "get", value(&event, "id")?);
        }
        if event["event"] == "ready_verification" {
            answer["verify"] = c!("spec", "verify", value(&event, "id")?);
        }
        return Ok(Some(answer));
    }
    if prompt.ends_with("fixture-platform-system") {
        return Ok(Some(json!({
            "context":c!("context"),"projects":c!("project","list"),"requirements":c!("requirement","list"),"specs":c!("spec","list"),
            "directory":c!("project","create","--name","Unexpected","--directory","/"),"created":c!("project","create","--name","CLI project"),
            "agent":c!("agent","up","target"),"diagnostics":c!("doctor","agent","target"),"all_agents":c!("agent","ls","--full"),
            "private":c!("chat","list","--agent","target"),"runs":c!("run","list"),"settings":c!("agent","role","set","--coding-agent","coordinator","--automatic","false"),
            "main_change":c!("agent","role","set","--main-agent","target")
        })));
    }
    if prompt.ends_with("fixture-platform-queue") {
        let context = c!("context");
        let first = [
            "todo",
            "create",
            "--title",
            "First repair",
            "--description",
            "fixture-platform-work",
            "--agent",
            "coordinator",
            "--request-id",
            "task-1",
        ];
        let first_result = call(&first)?;
        let second = c!(
            "todo",
            "create",
            "--title",
            "Second repair",
            "--request-id",
            "task-2"
        );
        let second_id = value(&second["task"], "id")?;
        let reassigned = c!(
            "todo",
            "configure",
            second_id,
            "--agent",
            "coordinator",
            "--full"
        );
        return Ok(Some(json!({
            "context":context,"projects":c!("project","list"),"project":c!("project","get",value(&context,"project_id")?),
            "requirements":c!("requirement","list"),"other_project":c!("requirement","list","--project",&env("REIN_TEST_OTHER_PROJECT")?),
            "sibling":c!("requirement","get",&env("REIN_TEST_SIBLING_REQUIREMENT")?),"specs":c!("spec","list"),"spec":c!("spec","get",&env("REIN_TEST_OWN_SPEC")?),
            "other_spec":c!("spec","get",&env("REIN_TEST_OTHER_SPEC")?),"other_doc":c!("spec","document","get",&env("REIN_TEST_OTHER_SPEC")?,"tasks.md"),
            "other_edit":c!("requirement","update",&env("REIN_TEST_SIBLING_REQUIREMENT")?,"--title","Unexpected"),
            "edit":c!("requirement","update",value(&context,"requirement_id")?,"--description","Revised","--full"),
            "first":first_result,"retry":call(&first)?,"second":second,"reassigned":reassigned,
            "conflict":c!("todo","create","--title","Different content","--request-id","task-1"),
            "other_scope":c!("todo","list","--requirement",&env("REIN_TEST_OTHER_REQUIREMENT")?,"--full","--count"),
            "count":c!("todo","list","--count","--group-by","status"),"full_specs":c!("spec","list","--full"),"system":c!("agent","role","get"),
            "group_post":c!("chat","send","--text","添加任务：仅作说明","--request-id","note"),"group_history":c!("chat","history"),
            "members":c!("chat","members"),"unseen":c!("chat","history","--unseen"),"again":c!("chat","history","--unseen"),
            "other_history":c!("chat","history","--requirement",&env("REIN_TEST_OTHER_REQUIREMENT")?),
            "approval":c!("spec","approve",&env("REIN_TEST_OWN_SPEC")?,"--revision","invalid")
        })));
    }
    if prompt.starts_with("REIN TASK RUNTIME") && prompt.contains("fixture-platform-work") {
        return Ok(Some(json!({
            "context":c!("context"),"requirements":c!("requirement","list"),"sibling":c!("requirement","get",&env("REIN_TEST_SIBLING_REQUIREMENT")?),
            "specs":c!("spec","list"),"own_tasks":c!("todo","list"),"system":c!("agent","down","target"),
            "edit":c!("requirement","update",&env("REIN_TEST_SIBLING_REQUIREMENT")?,"--title","Unexpected"),
            "project_write":c!("project","create","--name","Unexpected"),"new_task":c!("todo","create","--title","Unexpected","--request-id","task-3")
        })));
    }
    if prompt == "按我的习惯审查代码" {
        return Ok(Some(c!(
            "memory",
            "search",
            "--agent",
            &env("REIN_AGENT_NAME")?,
            "--query",
            "代码审查输出偏好"
        )));
    }
    if prompt.contains("\nUSER MESSAGE:\n") && prompt.ends_with("fixture-chat-references")
        || prompt == "fixture-chat-references"
    {
        let directory = std::env::current_dir()?;
        let parent = directory.parent().unwrap_or(&directory);
        return Ok(Some(Value::String(format!(
            "@Haibin 与 @codex，请看 [清单](file://{}/src/preview.txt#L2)。\n\n相对位置：src/preview.txt:2。\n\n[目录外]({}/secret-outside.txt) · [符号链接](src/linked.txt)\n\n`@code`，email@Haibin.example",
            directory.display(),
            parent.display()
        ))));
    }
    Ok(None)
}

pub fn task_directory(prompt: &str) -> Result<Option<PathBuf>> {
    if !prompt.starts_with("REIN TASK RUNTIME") {
        return Ok(None);
    }
    let context = call(&["context"])?;
    let task = call(&["todo", "get", value(&context, "task_id")?])?;
    let task = &task["task"];
    let dir = PathBuf::from(env("REIND_HOME")?)
        .join(if task["spec_id"].is_null() {
            "tasks"
        } else {
            "specs"
        })
        .join(value(task, "directory")?);
    Ok(Some(dir))
}

pub fn planning_fixture(prompt: &str) -> Result<Option<PathBuf>> {
    if !prompt.starts_with("Use the installed rein-spec skill.") {
        return Ok(None);
    }
    let directory = PathBuf::from(
        prompt
            .split_once("\nSPEC_DIR: ")
            .context("missing Spec directory")?
            .1
            .lines()
            .next()
            .context("missing Spec path")?,
    );
    let message: Value = serde_json::from_str(
        prompt
            .rsplit_once("\nREIN_SPEC_USER_MESSAGE:\n")
            .context("missing Spec user message")?
            .1,
    )?;
    let user = value(&message, "text")?;
    let state_path = directory.join(".spec-state.json");
    let mut state = read_json(&state_path)?;
    let mut edited = message["edited_document"].as_str().map(str::to_owned);
    if matches!(
        user,
        "fixture-edit-requirements" | "fixture-edit-design" | "fixture-edit-tasks"
    ) {
        let filename = format!("{}.md", user.trim_start_matches("fixture-edit-"));
        let path = directory.join(&filename);
        fs::write(
            &path,
            format!("{}\nFixture chat revision.\n", fs::read_to_string(&path)?),
        )?;
        edited = Some(filename);
    }
    if let Some(edited) = edited {
        state["phase"] = json!(edited.trim_end_matches(".md"));
        state["decisions"]
            .as_array_mut()
            .context("invalid decisions")?
            .push(json!({"document":edited,"decision":"revision_requested","message":user}));
    }
    let mut phase = value(&state, "phase")?.to_owned();
    if !matches!(phase.as_str(), "requirements" | "design" | "tasks") || user == "fixture-no-state"
    {
        return Ok(Some(directory));
    }
    if user == "fixture-truncated-state" {
        fs::write(&state_path, "{\"phase\":")?;
        return Ok(Some(directory));
    }
    let choice = match user {
        "保留现有文档" => Some("keep"),
        "修改现有文档" => Some("modify"),
        _ => message["next_document"].as_str(),
    };
    let approved = matches!(
        user,
        "同意"
            | "确认需求，继续设计"
            | "确认设计，拆分任务"
            | "确认任务，开始构建"
            | "就按这个方案来吧"
            | "这个设计可以，往下做吧"
            | "按这份任务计划执行吧"
            | "保留现有文档"
            | "修改现有文档"
    );
    let document = format!("{phase}.md");
    let mut awaiting = false;
    if approved
        && (state["blocking"] == format!("User review of {document}")
            || state["blocking"]
                .as_str()
                .is_some_and(|text| text.starts_with("Choose next document:")))
    {
        let next = match phase.as_str() {
            "requirements" => "design",
            "design" => "tasks",
            _ => "building",
        };
        let target = directory.join(format!("{next}.md"));
        let exists = next != "building"
            && fs::read_to_string(&target).is_ok_and(|text| !text.trim().is_empty());
        if exists && choice.is_none() {
            state["blocking"] = json!(format!("Choose next document: {next}.md — modify or keep?"));
            awaiting = true;
        } else {
            let revisions: Value = serde_json::from_str(
                prompt
                    .split_once("\nDOCUMENT_REVISIONS: ")
                    .context("missing document revisions")?
                    .1
                    .lines()
                    .next()
                    .context("missing revision map")?,
            )?;
            state["decisions"].as_array_mut().context("invalid decisions")?.push(json!({"document":document,"decision":"approved","message":user,"revision":revisions[&document]}));
            phase = next.into();
            state["phase"] = json!(phase);
            if exists && choice == Some("modify") {
                fs::write(
                    &target,
                    if phase == "design" {
                        "# 重新生成的设计\n依据最新需求修订。"
                    } else {
                        "# 重新生成的任务\n- [ ] T-01 修订实现\n  Acceptance: AC-01\n"
                    },
                )?;
            }
            if exists && choice == Some("keep") && directory.join("violate-keep-once").exists() {
                fs::remove_file(directory.join("violate-keep-once"))?;
                fs::write(
                    &target,
                    format!("{}\nUnexpected rewrite.\n", fs::read_to_string(&target)?),
                )?;
            }
        }
    }
    let bugfix = state["context"]["template"] == "bugfix";
    if phase == "requirements"
        && fs::read_to_string(directory.join("requirements.md"))?
            .trim()
            .is_empty()
    {
        fs::write(
            directory.join("requirements.md"),
            if bugfix {
                "# 导出修复需求\n\n## Acceptance Criteria\n- AC-01: 大文件导出不会崩溃，保留现有导出格式。"
            } else {
                "# 需求\n\n## Acceptance Criteria\n- AC-01: 实现用户要求的行为。"
            },
        )?;
    } else if phase == "design"
        && fs::read_to_string(directory.join("design.md"))?
            .trim()
            .is_empty()
    {
        fs::write(
            directory.join("design.md"),
            if bugfix {
                "# 导出修复设计\n\n分析内存占用的根因，采用分批导出并验证兼容性。"
            } else {
                "# 设计\n\n沿用现有项目配置。"
            },
        )?;
    } else if phase == "tasks"
        && fs::read_to_string(directory.join("tasks.md"))?
            .trim()
            .is_empty()
    {
        fs::write(
            directory.join("tasks.md"),
            format!(
                "# 任务\n\n- [ ] T-01 {}\n  Acceptance: AC-01\n",
                if bugfix {
                    "修复大文件导出"
                } else {
                    "实现用户要求的行为"
                }
            ),
        )?;
    }
    if !awaiting {
        state["blocking"] = if user == "先澄清" {
            json!("需要保留旧的导出格式吗？")
        } else if phase == "building" {
            Value::Null
        } else {
            json!(format!("User review of {phase}.md"))
        };
    }
    write_json(&state_path, &state)?;
    Ok(Some(directory))
}

pub async fn wait_marker(directory: &Path, marker: &str, cancel: &AtomicBool) -> bool {
    while directory.join(marker).exists() {
        if cancel.load(Ordering::SeqCst) {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    true
}

pub fn submit_task(prompt: &str, directory: &Path) -> Result<()> {
    let context = call(&["context"])?;
    let role = value(&context, "role")?;
    if directory.join("missing-handoff-once").exists() {
        fs::remove_file(directory.join("missing-handoff-once"))?;
        return Ok(());
    }
    let mut outcome = "passed";
    let mut responsible = None;
    for mode in ["review-fail-once", "review-fail-unlinked-once"] {
        let marker = directory.join(mode);
        if role == "review" && marker.exists() {
            fs::remove_file(marker)?;
            outcome = "failed";
            if mode == "review-fail-once" {
                let tasks = call(&["todo", "list", "--full"])?;
                responsible = tasks["tasks"]
                    .as_array()
                    .and_then(|tasks| tasks.iter().find(|task| task["role"] == "coding"))
                    .and_then(|task| task["id"].as_str())
                    .map(str::to_owned);
            }
            break;
        }
    }
    let temp = std::env::temp_dir().join(format!(
        "rein-fixture-handoff-{}-{}.md",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    fs::write(&temp, "# CLI Handoff\nVerified from the current attempt.")?;
    let result = (|| -> Result<()> {
        let command = if role == "review" { "review" } else { "result" };
        let wrong = if role == "review" { "result" } else { "review" };
        let body = temp.to_str().context("invalid handoff path")?;
        let summary =
            if prompt.contains("fixture-cli-report") || prompt.contains("fixture-platform-work") {
                "CLI report"
            } else if outcome == "failed" {
                "Fixture acceptance failed; correct the associated behaviour."
            } else {
                "Fixture task completed."
            };
        let evidence = if summary == "CLI report" {
            "fixture assertion".into()
        } else {
            format!("Deterministic fixture assertion: {outcome}")
        };
        let mut args = vec![
            "todo",
            command,
            "submit",
            "--outcome",
            outcome,
            "--summary",
            summary,
            "--evidence",
            &evidence,
            "--handoff",
            body,
        ];
        if let Some(id) = &responsible {
            args.extend(["--responsible-task", id]);
        }
        if summary == "CLI report" {
            let mut invalid = args.clone();
            invalid[1] = wrong;
            ensure!(
                !Command::new("rein")
                    .args(invalid)
                    .arg("--json")
                    .output()?
                    .status
                    .success(),
                "wrong task role accepted"
            );
        }
        for _ in 0..2 {
            let receipt = call(&args)?;
            ensure!(
                receipt["submitted"] == true,
                "fixture result was rejected: {receipt}"
            );
        }
        Ok(())
    })();
    let _ = fs::remove_file(temp);
    result
}

pub async fn prepare(prompt: &str, cancel: Arc<AtomicBool>) -> Result<(Option<PathBuf>, bool)> {
    let owned = prompt.to_owned();
    let (planning, task) = tokio::task::spawn_blocking(move || {
        Ok::<_, anyhow::Error>((planning_fixture(&owned)?, task_directory(&owned)?))
    })
    .await??;
    if let Some(directory) = planning
        && !wait_marker(&directory, "hold-planning", &cancel).await
    {
        return Ok((None, false));
    }
    if let Some(directory) = task {
        if directory.join("crash-execution").exists() {
            std::process::exit(23);
        }
        if !wait_marker(&std::env::current_dir()?, "hold-task", &cancel).await
            || !wait_marker(&directory, "hold-running", &cancel).await
        {
            return Ok((None, false));
        }
        return Ok((Some(directory), true));
    }
    Ok((None, true))
}
