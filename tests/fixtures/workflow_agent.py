#!/usr/bin/env python3
"""Legacy business scenarios retained as a migration reference for the ACP fixture."""
import json
import os
import re
import subprocess
from pathlib import Path


def platform_receipt(prompt):
    def call(*args):
        result = subprocess.run(
            ["rein", *args, "--json"], capture_output=True, text=True, timeout=10
        )
        return json.loads(result.stdout if result.returncode == 0 else result.stderr)

    if prompt == "fixture-platform-memory":
        from os import environ

        context = call("context")
        answer = {"context": context, "other": call("memory", "search", "--agent", "another", "--query", "history")}
        if "memory.search" not in context["allowed_actions"]:
            answer["own"] = call("memory", "search", "--agent", environ["REIN_AGENT_NAME"], "--query", "history")
        return answer

    if prompt.endswith("fixture-coordination-start"):
        context = call("context")
        spec = call("spec", "create", "--title", "Deferred spec", "--description", "Plan the requested feature")
        sid = spec["spec"]["id"]
        first = call("spec", "start", sid)
        second = call("spec", "start", sid)
        args = ("delegation", "create", "--title", "Delegated check",
                "--description", "fixture-cli-report", "--request-id", "delegated-1")
        delegated = call(*args)
        return {"context": context, "spec": sid, "first": first, "second": second,
                "delegated": delegated, "duplicate": call(*args)}

    if "REIN COORDINATION EVENT" in prompt:
        context = call("context")
        event = json.loads(prompt.rsplit("\n", 1)[1])
        answer = {"context": context, "event": event,
                  "outside": call("project", "create", "--name", "Unauthorized"),
                  "blockers": call("doctor", "blockers")}
        if event["kind"] == "delegation":
            answer["delegation"] = call("delegation", "get", event["id"])
        if event["event"] == "ready_verification":
            answer["verify"] = call("spec", "verify", event["id"])
        return answer

    if prompt.endswith("fixture-platform-system"):
        return {
            "context": call("context"),
            "projects": call("project", "list"),
            "requirements": call("requirement", "list"),
            "specs": call("spec", "list"),
            "directory": call("project", "create", "--name", "Unexpected", "--directory", "/"),
            "created": call("project", "create", "--name", "CLI project"),
            "agent": call("agent", "up", "target"),
            "diagnostics": call("doctor", "agent", "target"),
            "all_agents": call("agent", "ls", "--full"),
            "private": call("chat", "list", "--agent", "target"),
            "runs": call("run", "list"),
            "settings": call("agent", "role", "set", "--coding-agent", "coordinator", "--automatic", "false"),
            "main_change": call("agent", "role", "set", "--main-agent", "target"),
        }
    if prompt.endswith("fixture-platform-queue"):
        first = ("todo", "create", "--title", "First repair", "--description", "fixture-platform-work",
                 "--request-id", "task-1")
        context = call("context")
        return {
            "context": context,
            "projects": call("project", "list"),
            "project": call("project", "get", context["project_id"]),
            "requirements": call("requirement", "list"),
            "other_project": call("requirement", "list", "--project", os.environ["REIN_TEST_OTHER_PROJECT"]),
            "sibling": call("requirement", "get", os.environ["REIN_TEST_SIBLING_REQUIREMENT"]),
            "specs": call("spec", "list"),
            "spec": call("spec", "get", os.environ["REIN_TEST_OWN_SPEC"]),
            "other_spec": call("spec", "get", os.environ["REIN_TEST_OTHER_SPEC"]),
            "other_doc": call("spec", "document", "get", os.environ["REIN_TEST_OTHER_SPEC"], "tasks.md"),
            "other_edit": call("requirement", "update", os.environ["REIN_TEST_SIBLING_REQUIREMENT"], "--title", "Unexpected"),
            "edit": call("requirement", "update", context["requirement_id"], "--description", "Revised","--full"),
            "first": call(*first),
            "retry": call(*first),
            "second": call("todo", "create", "--title", "Second repair", "--request-id", "task-2"),
            "conflict": call("todo", "create", "--title", "Different content", "--request-id", "task-1"),
            "other_scope": call("todo", "list", "--requirement", os.environ["REIN_TEST_OTHER_REQUIREMENT"], "--full", "--count"),
            "count": call("todo", "list", "--count", "--group-by", "status"),
            "full_specs": call("spec", "list", "--full"),
            "system": call("agent", "role", "get"),
            "group_post": call("chat", "send", "--text", "添加任务：仅作说明", "--request-id", "note"),
            "group_history": call("chat", "history"),
            "other_history": call("chat", "history", "--requirement", os.environ["REIN_TEST_OTHER_REQUIREMENT"]),
            "approval": call("spec", "approve", os.environ["REIN_TEST_OWN_SPEC"], "--revision", "invalid"),
        }
    if prompt.startswith("REIN TASK RUNTIME") and "fixture-platform-work" in prompt:
        return {
            "context": call("context"),
            "requirements": call("requirement", "list"),
            "sibling": call("requirement", "get", os.environ["REIN_TEST_SIBLING_REQUIREMENT"]),
            "specs": call("spec", "list"),
            "own_tasks": call("todo", "list"),
            "system": call("agent", "down", "target"),
            "edit": call("requirement", "update", os.environ["REIN_TEST_SIBLING_REQUIREMENT"], "--title", "Unexpected"),
            "project_write": call("project", "create", "--name", "Unexpected"),
            "new_task": call("todo", "create", "--title", "Unexpected", "--request-id", "task-3"),
        }


def workflow_artifacts(prompt, cancel):
    if prompt.startswith("Use the installed rein-spec skill."):
        directory = Path(prompt.split("\nSPEC_DIR: ", 1)[1].split("\n", 1)[0])
        message = json.loads(prompt.rsplit("\nREIN_SPEC_USER_MESSAGE:\n", 1)[1])
        user = message["text"]
        state_path = directory / ".spec-state.json"
        state = json.loads(state_path.read_text())
        edited = message.get("edited_document")
        if user in ["fixture-edit-requirements", "fixture-edit-design", "fixture-edit-tasks"]:
            edited = user.removeprefix("fixture-edit-") + ".md"
            file = directory / edited
            file.write_text(file.read_text() + "\nFixture chat revision.\n")
        if edited:
            state["phase"] = edited.removesuffix(".md")
            state["decisions"].append({"document":edited,"decision":"revision_requested","message":user})
        phase = state["phase"]
        if phase not in ["requirements", "design", "tasks"]:
            return True
        if user == "fixture-no-state":
            return True
        if user == "fixture-truncated-state":
            state_path.write_text('{"phase":')
            return True
        # Simulated model decisions belong only in the fixture; production never classifies text.
        choice = message.get("next_document")
        if user == "保留现有文档": choice = "keep"
        if user == "修改现有文档": choice = "modify"
        approved = user in ["同意", "确认需求，继续设计", "确认设计，拆分任务", "确认任务，开始构建", "就按这个方案来吧", "这个设计可以，往下做吧", "按这份任务计划执行吧", "保留现有文档", "修改现有文档"]
        document = phase + ".md"
        awaiting_choice = False
        if approved and (state["blocking"] == "User review of " + document or str(state["blocking"]).startswith("Choose next document:")):
            next_phase = {"requirements":"design", "design":"tasks", "tasks":"building"}[phase]
            target = directory / (next_phase + ".md")
            exists = next_phase != "building" and target.exists() and target.read_text().strip()
            if exists and not choice:
                state["blocking"] = "Choose next document: " + target.name + " — modify or keep?"
                awaiting_choice = True
            else:
                revisions = json.loads(prompt.split("\nDOCUMENT_REVISIONS: ", 1)[1].split("\n", 1)[0])
                state["decisions"].append({"document":document,"decision":"approved","message":user,"revision":revisions[document]})
                phase = next_phase
                state["phase"] = phase
                if exists and choice == "modify":
                    target.write_text("# 重新生成的设计\n依据最新需求修订。" if phase == "design" else "# 重新生成的任务\n- [ ] T-01 修订实现\n  Acceptance: AC-01\n")
                if exists and choice == "keep" and (directory / "violate-keep-once").exists():
                    (directory / "violate-keep-once").unlink()
                    target.write_text(target.read_text() + "\nUnexpected rewrite.\n")
        bugfix = state["context"]["template"] == "bugfix"
        if phase == "requirements" and not (directory / "requirements.md").read_text().strip():
            (directory / "requirements.md").write_text("# 导出修复需求\n\n## Acceptance Criteria\n- AC-01: 大文件导出不会崩溃，保留现有导出格式。" if bugfix else "# 需求\n\n## Acceptance Criteria\n- AC-01: 实现用户要求的行为。")
        elif phase == "design" and not (directory / "design.md").read_text().strip():
            (directory / "design.md").write_text("# 导出修复设计\n\n分析内存占用的根因，采用分批导出并验证兼容性。" if bugfix else "# 设计\n\n沿用现有项目配置。")
        elif phase == "tasks" and not (directory / "tasks.md").read_text().strip():
            title = "修复大文件导出" if bugfix else "实现用户要求的行为"
            (directory / "tasks.md").write_text("# 任务\n\n- [ ] T-01 " + title + "\n  Acceptance: AC-01\n")
        if not awaiting_choice:
            state["blocking"] = "需要保留旧的导出格式吗？" if user == "先澄清" else "User review of " + phase + ".md" if phase != "building" else None
        temporary = state_path.with_suffix(".tmp")
        temporary.write_text(json.dumps(state))
        temporary.replace(state_path)
        while (directory / "hold-planning").exists():
            if cancel.wait(0.01):
                return False
    marker = "ARTIFACT_OUTPUT_JSON: "
    if marker not in prompt:
        return True
    output = json.loads(prompt.rsplit(marker, 1)[1].strip())
    directory = Path(output["result"]).parent
    if (directory / "crash-execution").exists():
        os._exit(23)
    if (directory / "hold-running").exists() and cancel.wait(20):
        return False
    outcome, responsible = "passed", None
    for mode in ["review-fail-once", "review-fail-unlinked-once"]:
        failure = directory / mode
        if output["role"] == "review" and failure.exists():
            failure.unlink()
            outcome = "failed"
            if mode == "review-fail-once":
                responsible = json.loads((directory / "task-index.json").read_text())[0]["id"]
            break
    if "fixture-cli-report" in prompt or "fixture-platform-work" in prompt:
        command = "review" if output["role"] == "review" else "result"
        handoff = Path(output["handoff"])
        handoff.write_text("# CLI Handoff\nVerified from the current attempt.")
        args = ["rein", "todo", command, "submit", "--outcome", outcome,
                "--summary", "CLI report", "--evidence", "fixture assertion",
                "--handoff", str(handoff), "--json"]
        wrong = args.copy()
        wrong[2] = "result" if command == "review" else "review"
        assert subprocess.run(wrong, capture_output=True).returncode != 0
        for _ in range(2):
            receipt = subprocess.run(args, check=True, capture_output=True, text=True)
            assert json.loads(receipt.stdout)["submitted"]
        return True
    missing = directory / "missing-handoff-once"
    if missing.exists():
        missing.unlink()
    else:
        Path(output["handoff"]).write_text("# Task Handoff\n\n" + "本次按照任务范围完成实现检查，记录实际测试证据，保留无关修改；交接后由下一位执行者核对验收标准。" * 3)
    Path(output["result"]).write_text(json.dumps({
        "outcome": outcome,
        "summary": "Fixture acceptance failed; correct the associated behaviour." if outcome == "failed" else "Fixture task completed.",
        "evidence": "Deterministic fixture assertion: " + outcome,
        "responsible_task_id": responsible,
    }))
    return True
