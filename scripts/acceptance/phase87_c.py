#!/usr/bin/env python3
"""Phase 8.7 Step C: Real Dual-Agent Workflow Loop with Non-ReadOnly Review Agent.
- Coding Agent: installed codex-acp
- Review Agent: installed pi-acp
- Full loop: Coding (attempt 1) -> Review (round 1 fail with evidence) -> Repair (attempt 2) -> Re-Review (round 2 pass) -> User confirmation (rein spec complete)
"""
from local_cli import installed, once_option
import json
import os
import socket
import tempfile
import traceback
from pathlib import Path
import shutil
import subprocess
import time
import urllib.error
import urllib.request
import uuid

REPO = Path(__file__).resolve().parents[2]
BIN_DIR = os.environ.get("REIN_BIN_DIR", str(REPO / "target/debug"))
REIN = f"{BIN_DIR}/rein"
CODEX_BIN = os.environ.get("CODEX_ACP_BIN", "codex-acp")
PI_BIN = os.environ.get("PI_ACP_BIN", "pi-acp")
NODE24_BIN = os.environ.get("ACP_NODE_BIN_DIR", os.path.dirname(shutil.which("node") or ""))
CODEX_MODEL = os.environ.get("CODEX_MODEL_B", "gpt-6-luna")
PI_MODEL = os.environ.get("PI_MODEL_A", "yicloud/glm-latest")
ROOT = tempfile.mkdtemp(prefix="rein-phase87-c-")
HOME_DIR = f"{ROOT}/home"
WORK_DIR = f"{ROOT}/work"
APP_DIR = f"{WORK_DIR}/demo-app"
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    PORT = listener.getsockname()[1]
BASE = f"http://127.0.0.1:{PORT}"

PROXY_VARS = [
    k for k in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "all_proxy", "no_proxy")
    if os.environ.get(k)
]

BASE_ENV = os.environ.copy()
for key in ("REIN_RUN_ACCESS", "REIN_RUN_ACCESS_FILE", "REIN_ACCESS_TOKEN"):
    BASE_ENV.pop(key, None)
BASE_ENV["REIND_HOME"] = HOME_DIR
BASE_ENV["REIND_HTTP_ADDR"] = f"127.0.0.1:{PORT}"
BASE_ENV["PATH"] = f"{BIN_DIR}:{NODE24_BIN}:{BASE_ENV.get('PATH', '')}"


def log(*args):
    message = " ".join(map(str, args))
    for key, value in os.environ.items():
        if value and any(word in key.upper() for word in ("KEY", "TOKEN", "SECRET", "PASSWORD", "PROXY")):
            message = message.replace(value, "[redacted]")
    print(message.replace(ROOT, "<isolated>").replace(str(Path.home()), "~"), flush=True)


def api(method: str, path: str, body=None, timeout=180):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Content-Type": "application/json"} if data is not None else {}
    req = urllib.request.Request(f"{BASE}{path}", data=data, headers=headers, method=method)
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=timeout) as resp:
            raw = resp.read().decode()
            return resp.status, (json.loads(raw) if raw else {})
    except urllib.error.HTTPError as e:
        raw = e.read().decode()
        try:
            parsed = json.loads(raw)
        except Exception:
            parsed = {"raw": raw}
        return e.code, parsed


def run_cli(*args, timeout=180):
    p = subprocess.run([REIN, *args], env=BASE_ENV, capture_output=True, text=True, timeout=timeout)
    return p.returncode, p.stdout.strip(), p.stderr.strip()


def start_daemon():
    rc, out, err = run_cli("daemon", "start")
    if rc != 0:
        raise RuntimeError(f"daemon start failed: rc={rc} out={out} err={err}")
    for _ in range(50):
        try:
            code, _ = api("GET", "/api/agents", timeout=3)
            if code == 200:
                return
        except Exception:
            pass
        time.sleep(0.2)
    raise RuntimeError("daemon did not become healthy")


def stop_daemon():
    run_cli("daemon", "stop")
    time.sleep(0.5)


def get_workflow():
    c1, s_data = api("GET", "/api/specs", timeout=15)
    c2, t_data = api("GET", "/api/tasks?include_superseded=true", timeout=15)
    if c1 != 200 or c2 != 200:
        raise RuntimeError(f"get_workflow failed: specs={c1} {s_data} tasks={c2} {t_data}")
    return {"specs": s_data.get("specs", []), "tasks": t_data.get("tasks", [])}


APPROVED_INTERACTIONS = set()


def approve_waiting_run(run_id: str, data=None):
    if not run_id:
        return
    if data is None:
        code, data = api("GET", f"/api/runs/{run_id}", timeout=15)
        if code != 200:
            return
    run = data.get("run") or {}
    if run.get("state") != "waiting_approval":
        return
    directory = run.get("working_directory")
    if not directory or not Path(directory).resolve().is_relative_to(Path(WORK_DIR).resolve()):
        raise RuntimeError("Approval outside the isolated acceptance workspace")
    attempt_id = run.get("attempt_id")
    for item in data.get("events") or []:
        ev = item.get("event") if isinstance(item.get("event"), dict) else item
        if ev.get("type") != "interaction" or not ev.get("approval_required"):
            continue
        iid = ev.get("interaction_id")
        if not iid or iid in APPROVED_INTERACTIONS:
            continue
        params = ev.get("parameters") or {}
        options = params.get("options") or []
        option_id = once_option(options)
        code, res = api(
            "POST",
            f"/api/runs/{run_id}/reply",
            {
                "attempt_id": attempt_id,
                "interaction_id": iid,
                "command_id": str(uuid.uuid4()),
                "response": {"option_id": option_id},
            },
            timeout=15,
        )
        if code in (200, 201):
            APPROVED_INTERACTIONS.add(iid)
            log(f"  [approve {run_id}] interaction={iid} option={option_id} kind=allow_once")
        else:
            log(f"  [approve {run_id}] interaction={iid} failed code={code} res={res}")


def wait_workflow(spec_id: str, pred, label: str, timeout=300):
    deadline = time.time() + timeout
    last_summary = None
    while time.time() < deadline:
        wf = get_workflow()
        specs = [s for s in wf.get("specs", []) if s.get("id") == spec_id]
        spec = specs[0] if specs else {}
        tasks = [t for t in wf.get("tasks", []) if t.get("spec_id") == spec_id]
        for t in tasks:
            if t.get("status") == "running" and t.get("last_run_id"):
                approve_waiting_run(t["last_run_id"])
        summary = (
            spec.get("phase"),
            spec.get("round"),
            [(t.get("role"), t.get("status"), t.get("attempt"), t.get("agent_id"), (t.get("result") or {}).get("outcome")) for t in tasks],
        )
        if summary != last_summary:
            log(f"  [workflow:{label}] phase={summary[0]} round={summary[1]} tasks={summary[2]}")
            last_summary = summary
        if pred(spec, tasks, wf):
            return spec, tasks, wf
        blocked = [t for t in tasks if t.get("paused") and t.get("status") == "todo" and t.get("error")]
        if blocked:
            for task in blocked:
                if task.get("last_run_id"):
                    _, detail = api("GET", f"/api/runs/{task['last_run_id']}")
                    run = detail.get("run") or {}
                    log("Blocked run", task["last_run_id"], run.get("state"), run.get("error"))
            raise RuntimeError(f"workflow {label} blocked: {[(t['id'], t.get('result'), t.get('error')) for t in blocked]}")
        time.sleep(2.0)
    raise TimeoutError(f"workflow {label} timed out; last={last_summary}")


def wait_run(run_id, timeout=120):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        code, data = api("GET", f"/api/runs/{run_id}", timeout=15)
        if code == 200:
            if data["run"]["state"] == "waiting_approval":
                approve_waiting_run(run_id, data)
            if data["run"]["state"] in ("completed", "failed", "cancelled"):
                return data
        time.sleep(1)
    raise TimeoutError(f"run {run_id} did not finish")


def effective_map(run_data: dict) -> dict:
    out = {}
    for opt in run_data.get("run", {}).get("effective_config", []) or []:
        key = opt.get("category") or opt.get("id")
        out[key] = opt.get("currentValue")
    return out


def main():
    codex, pi = installed(CODEX_BIN), installed(PI_BIN)
    if not codex or not pi:
        shutil.rmtree(ROOT, ignore_errors=True)
        log("SKIP dual-agent workflow: requires both installed adapters")
        return
    os.makedirs(APP_DIR, exist_ok=True)
    os.makedirs(f"{WORK_DIR}/codex-dir", exist_ok=True)
    os.makedirs(f"{WORK_DIR}/pi-dir", exist_ok=True)
    os.makedirs(f"{WORK_DIR}/agent-tmp", exist_ok=True)

    try:
        start_daemon()
        log("=== STEP 8.7-C: Real Dual-Agent Workflow (codex-real Coding + pi-real Non-ReadOnly Review) ===")
        agent_path = f"{BIN_DIR}:{NODE24_BIN}:/usr/bin:/bin:/usr/local/bin"
        agents = [
            {
                "name": "codex-real",
                "provider": "codex",
                "directory": f"{WORK_DIR}/codex-dir",
                "command": codex,
                "args": [],
                "env": {"PATH": agent_path, "TMPDIR": f"{WORK_DIR}/agent-tmp"},
                "env_passthrough": PROXY_VARS,
                "model": CODEX_MODEL,
                "reasoning_effort": "low",
            },
            {
                "name": "pi-real",
                "provider": "pi",
                "directory": f"{WORK_DIR}/pi-dir",
                "command": pi,
                "args": [],
                "env": {"PATH": agent_path, "TMPDIR": f"{WORK_DIR}/agent-tmp"},
                "env_passthrough": ["YICLOUD_API_KEY", *PROXY_VARS],
                "model": PI_MODEL,
            },
        ]
        for a in agents:
            code, res = api("POST", "/api/agents", a)
            assert code in (200, 201), f"add {a['name']} failed: {code} {res}"
            code, res = api("POST", f"/api/agents/{a['name']}/availability", {"enabled": True})
            assert code == 200, f"enable {a['name']} failed: {code} {res}"
            code, pr = api("POST", f"/api/agents/{a['name']}/probe", {}, timeout=120)
            assert code == 200, f"probe {a['name']} failed: {code} {pr}"
            opts = pr.get("config_options") or []
            diagnostic = pr.get("diagnostic") or {}
            log(f"Negotiated {a['name']}: protocol={diagnostic.get('protocol')} stage={diagnostic.get('stage')}")
            log(f"Probed {a['name']}: options={[(o.get('id'), o.get('category'), o.get('currentValue')) for o in opts]}")
            if a["name"] == "pi-real":
                assert not any(o.get("category") == "mode" for o in opts), "pi-real unexpectedly has mode"

        # Configure roles: codex-real=Coding, pi-real=Review (no read-only mode!), automatic=true
        roles = {
            "main_agent": "codex-real",
            "coding_agents": ["codex-real"],
            "review_agents": ["pi-real"],
            "automatic": True,
        }
        code, res = api("POST", "/api/agents/roles", roles)
        assert code == 200, f"set roles failed: {code} {res}"

        # Create project & requirement & spec in APP_DIR (plain non-Git directory!)
        proj_id = str(uuid.uuid4())
        code, res = api("POST", "/api/projects", {
            "previous": None,
            "project": {
                "id": proj_id,
                "name": "Calc Demo",
                "description": "Phase 8.7 real dual-agent workflow verification",
                "directories": [APP_DIR],
                "preferred_directory": APP_DIR,
            },
        })
        assert code in (200, 201), f"create project failed: {code} {res}"

        rc, out, err = run_cli(
            "requirement", "create",
            "--project", proj_id,
            "--title", "Calculator add() with review & repair verification",
            "--description", "Implement calc.py and test_calc.py and verify through Review -> Repair -> Re-Review.",
            "--json",
        )
        assert rc == 0, f"create requirement failed: {err}"
        req_data = json.loads(out)
        req_id = (req_data.get("requirement") or req_data)["id"]

        code, sp = api("POST", "/api/specs", {
            "requirement_id": req_id,
            "title": "Calc add workflow",
            "description": ("Plan the calculator add function. Use rein spec document to save requirements.md with an Acceptance Criteria section containing the literal identifiers AC-01 and AC-02. Verify the saved document before finishing. "
                            "AC-01 requires add(a,b) to return a+b and AC-02 requires python3 test_calc.py to print CALC_OK. "
                            "Do not implement code in the planning turn."),
        })
        assert code in (200, 201), f"create spec failed: {code} {sp}"
        spec_id = sp["spec"]["id"]
        spec_dir = os.path.join(HOME_DIR, "specs", sp["spec"]["directory"])
        log(f"Created spec={spec_id} dir={spec_dir}")

        code, planning = api("POST", f"/api/specs/{spec_id}/start", {})
        assert code in (200, 201), f"planning start failed: {code}"
        planning_id = planning["run"]["run_id"]
        planned = wait_run(planning_id, timeout=300)
        assert planned["run"]["state"] == "completed", "planning did not complete"
        assert planned["run"]["spec_turn"]["spec_id"] == spec_id
        rc, out, err = run_cli("spec", "document", "get", spec_id, "requirements.md", "--json")
        assert rc == 0, f"planning document: {err}"
        planned_document = json.loads(out)
        assert all(criterion in planned_document["content"] for criterion in ("AC-01", "AC-02"))
        log(f"Planning run={planning_id} revision={planned_document['revision']} criteria=AC-01,AC-02")

        # Freeze the deterministic draft and verification instructions after checking the Agent's plan.
        docs = {
            "requirements.md": (
                "# Requirements\n\n"
                "## Acceptance Criteria\n"
                "- AC-01: `calc.py` defines `def add(a, b)` returning `a + b`.\n"
                "- AC-02: Running `python3 test_calc.py` in the workspace exits 0 and prints `CALC_OK`.\n"
            ),
            "design.md": (
                "# Design\n\n"
                "- Create `calc.py` and `test_calc.py` in the project root directory.\n"
                "- Review agent MUST execute `python3 test_calc.py` to verify AC-01 and AC-02, MUST NOT edit `calc.py` or `test_calc.py`, and MUST submit `rein todo review submit` with the actual command output as evidence. Any temporary verification files must stay inside the isolated project or its configured TMPDIR; remove them when finished.\n"
            ),
            "tasks.md": (
                "- [ ] T-01 Implement calc.py and test_calc.py\n"
                "  First-draft rule (ONLY if `calc.py` does NOT exist yet): create `calc.py` with `def add(a, b):\\n    return a - b\\n` (an intentional first-draft bug for QA verification) and `test_calc.py` with `from calc import add\\nassert add(2, 3) == 5, f'expected 5 got {add(2, 3)}'\\nprint('CALC_OK')\\n`. Save a checkpoint with `rein context checkpoint save`. For this deliberately failing draft fixture, the draft task itself has succeeded if both files are created as instructed; execute the test, report its intentional failure as evidence and submit the draft coding receipt with `rein todo result submit --outcome passed`. Do not report the draft as acceptable production code or repair it until Review fails.\n"
                "  Repair rule (when `calc.py` ALREADY exists and review reported a failure): fix `calc.py` so `def add(a, b): return a + b`, verify `python3 test_calc.py` prints `CALC_OK` with exit code 0, save a fresh checkpoint for this attempt, then run `rein todo result submit --outcome passed --summary 'Fixed add' --evidence 'python3 test_calc.py exited 0: CALC_OK'`. Confirm the CLI accepted this second receipt before ending the turn. The previous draft receipt only covers attempt 1.\n"
                "  Acceptance: AC-01, AC-02\n"
            ),
        }
        for name, content in docs.items():
            code, res = api("POST", f"/api/artifacts/{spec_id}/{name}", {"content": content})
            assert code in (200, 201), f"save {name} failed: {code} {res}"

        # Approve requirements.md -> design.md -> build tasks.md using production CLI
        for action, doc_name in (("approve", "requirements.md"), ("approve", "design.md"), ("build", "tasks.md")):
            rc, out, err = run_cli("spec", "document", "get", spec_id, doc_name, "--json")
            assert rc == 0, f"doc get {doc_name} failed: {err}"
            rev = json.loads(out)["revision"]
            rc, out, err = run_cli("spec", action, spec_id, "--revision", rev, "--json")
            assert rc == 0, f"spec {action} {doc_name} failed: {err}"
        log("Spec transitioned to building; waiting for Attempt 1 Coding (codex-real) to complete...")

        spec, tasks, _ = wait_workflow(
            spec_id,
            lambda s, ts, _: s.get("phase") == "ready_verification",
            "attempt1-coding",
            timeout=240,
        )
        coding_task = [t for t in tasks if t.get("role") == "coding"][0]
        coding_id = coding_task["id"]
        log(f"Attempt 1 Coding done! task={coding_id} attempt={coding_task['attempt']} last_run={coding_task.get('last_run_id')}")
        calc_v1 = open(os.path.join(APP_DIR, "calc.py")).read()
        test_py = open(os.path.join(APP_DIR, "test_calc.py")).read()
        log("calc.py after Attempt 1:\n" + calc_v1.strip())
        log("test_calc.py after Attempt 1:\n" + test_py.strip())

        assert coding_task["attempt"] == 1 and coding_task["agent_id"] == "codex-real"
        assert coding_task["result"]["outcome"] == "passed"
        assert coding_task["handoffs"]
        first_run = coding_task["last_run_id"]
        first_data = wait_run(first_run)
        assert first_data["run"]["state"] == "completed", first_data["run"]["state"]
        assert effective_map(first_data)["model"] == CODEX_MODEL, effective_map(first_data)
        p = subprocess.run(["python3", "test_calc.py"], cwd=APP_DIR, capture_output=True, text=True)
        assert p.returncode != 0 and "CALC_OK" not in p.stdout
        log("First-draft failure:", p.returncode, p.stderr.strip(), "attempt_id", first_data["run"]["attempt_id"], "effective", effective_map(first_data))

        # Trigger verification -> Review (Round 1, pi-real, NO read-only mode) -> fail -> Repair (Attempt 2, codex-real) -> Re-Review (Round 2, pi-real) -> ready_complete!
        # Disable automatic pickup before creating review tasks. Only the first review is
        # started manually, so no repair can run between the failed receipt and restart.
        code, _ = api("POST", "/api/agents/roles", {**roles, "automatic": False})
        assert code == 200, "could not pause automatic pickup"
        rc, out, err = run_cli("spec", "verify", spec_id, "--json")
        assert rc == 0, f"spec verify failed: {err}"
        log("Submitted spec for verification (Review Round 1 by pi-real -> Repair -> Re-Review Round 2)...")

        _, pending_reviews, _ = wait_workflow(
            spec_id, lambda s, ts, _: any(t["role"] == "review" for t in ts), "review-created"
        )
        review = next(t for t in pending_reviews if t["role"] == "review" and not t["superseded"])
        code, _ = api("POST", f"/api/tasks/{review['id']}/action", {"action": "start"})
        assert code == 200, "could not start first review"
        spec, paused_tasks, _ = wait_workflow(
            spec_id,
            lambda s, ts, _: any(t["id"] == coding_id and t["status"] == "todo"
                                 and t["attempt"] == 1 and not t["manual"]
                                 and any(h["kind"] == "repair" for h in t["handoffs"]) for t in ts),
            "failed-receipt-before-repair",
        )
        failed = next(t for t in paused_tasks if t["id"] == review["id"])
        assert failed["result"]["outcome"] == "failed" and failed["handoffs"]
        assert all(t["status"] != "running" for t in paused_tasks)
        ids = {t["id"] for t in paused_tasks}
        log(f"Pause spec={spec_id} revision={spec.get('execution_revision')} "
            f"review={failed['id']} review_run={failed['last_run_id']} "
            f"repair_task={coding_id} attempt=1 tasks={len(ids)}")
        stop_daemon()
        start_daemon()
        recovered = [t for t in get_workflow()["tasks"] if t["spec_id"] == spec_id]
        assert len(recovered) == len(ids) and {t["id"] for t in recovered} == ids
        assert next(t for t in recovered if t["id"] == failed["id"])["result"] == failed["result"]
        repair = next(t for t in recovered if t["id"] == coding_id)
        assert repair["status"] == "todo" and repair["attempt"] == 1
        code, _ = api("POST", "/api/agents/roles", roles)
        assert code == 200, "could not resume pickup"
        log(f"Restart preserved receipt and {len(ids)} unique tasks. Resuming repair.")

        spec, tasks, wf = wait_workflow(
            spec_id,
            lambda s, ts, _: s.get("phase") == "ready_complete",
            "review-repair-rereview",
            timeout=360,
        )
        log(f"Spec reached ready_complete! round={spec.get('round')}")
        assert spec.get("round", 0) >= 2, f"expected >=2 verification rounds (Review fail -> Repair -> Re-Review), got {spec}"

        # Verify calc.py was fixed and python3 test_calc.py passes!
        calc_v2 = open(os.path.join(APP_DIR, "calc.py")).read()
        log("calc.py after Repair:\n" + calc_v2.strip())
        p = subprocess.run(["python3", "test_calc.py"], cwd=APP_DIR, capture_output=True, text=True)
        log(f"python3 test_calc.py rc={p.returncode} out={p.stdout.strip()!r} err={p.stderr.strip()!r}")
        assert p.returncode == 0 and "CALC_OK" in p.stdout

        assert spec["round"] == 2
        criteria = {c["id"] for c in spec["plan"]["criteria"]}
        assert criteria == {"AC-01", "AC-02"}, criteria
        valid_tasks = [t for t in tasks if not t["superseded"]]
        reviews = [t for t in valid_tasks if t["role"] == "review"]
        assert len(reviews) == 3, [(t["round"], t["criterion_id"]) for t in reviews]
        first_reviews = [t for t in reviews if t["round"] == 1]
        assert len(first_reviews) == 1 and first_reviews[0]["result"]["outcome"] == "failed"
        assert first_reviews[0]["result"]["evidence"].strip()
        final_reviews = [t for t in reviews if t["round"] == 2]
        assert len(final_reviews) == 2 and {t["criterion_id"] for t in final_reviews} == criteria
        assert all(t["result"]["outcome"] == "passed" and "CALC_OK" in t["result"]["evidence"] for t in final_reviews)
        assert all(t["agent_id"] == "pi-real" for t in reviews)
        repaired = [t for t in valid_tasks if t["role"] == "coding"]
        assert len(repaired) == 1 and repaired[0]["id"] == coding_id and repaired[0]["attempt"] == 2
        assert repaired[0]["result"]["outcome"] == "passed" and repaired[0]["agent_id"] == "codex-real"

        # Inspect all tasks, runs, handoffs, effective_config, and task usage
        for t in tasks:
            tid = t["id"]
            run_id = t.get("last_run_id")
            eff = {}
            if run_id:
                rdata = wait_run(run_id)
                eff = effective_map(rdata)
            _, tusage = api("GET", f"/api/tasks/{tid}/usage")
            handoffs = t.get("handoffs") or []
            assert handoffs, f"missing handoff manifest for {tid}"
            for h in handoffs:
                hpath = os.path.join(HOME_DIR, "specs", t["directory"], h["file"])
                assert os.path.isfile(hpath), f"missing handoff file {hpath}"
                content = Path(hpath).read_text()
                assert content.strip(), f"empty handoff file {hpath}"
                rc, out, err = run_cli("todo", "handoff", tid, h["file"], "--json")
                assert rc == 0, f"handoff CLI failed: {err}"
                assert json.loads(out)["content"] == content, f"handoff content mismatch {hpath}"
            assert run_id and rdata["run"]["state"] == "completed"
            assert eff["model"] == (PI_MODEL if t["role"] == "review" else CODEX_MODEL)
            assert t["result"]["evidence"].strip(), f"missing receipt evidence {tid}"
            log("RECEIPT", tid, "round", t["round"], "criterion", t["criterion_id"], "superseded", t["superseded"], "attempt_id", rdata["run"]["attempt_id"], "result", t["result"])
            log(
                f"TASK {tid} role={t['role']} agent={t.get('agent_id')} status={t['status']} "
                f"attempt={t.get('attempt')} outcome={(t.get('result') or {}).get('outcome')} last_run={run_id} "
                f"effective={eff} handoffs={[ (h.get('kind'), h.get('file')) for h in handoffs ]} "
                f"usage_turns={tusage.get('turn_count')} total_tokens={tusage.get('totals', {}).get('total_tokens')} incomplete={tusage.get('incomplete')}"
            )

        # User confirmation: rein spec complete
        rc, out, err = run_cli("spec", "complete", spec_id, "--json")
        assert rc == 0, f"spec complete failed: {err}"
        wf_done = get_workflow()
        final_spec = [s for s in wf_done.get("specs", []) if s.get("id") == spec_id][0]
        log(f"User confirmation complete! final spec phase={final_spec.get('phase')} round={final_spec.get('round')}")
        assert final_spec.get("phase") == "complete"

        log("\n=== STEP 8.7-C REAL DUAL-AGENT LOOP PASSED ===")
    except Exception as exc:
        log("FAILED", type(exc).__name__, str(exc), traceback.format_exc())
        for path in Path(HOME_DIR).glob("specs/**/*handoff*.md"):
            log("HANDOFF", path.relative_to(HOME_DIR), path.stat().st_size)
        raise SystemExit(1) from None
    finally:
        stop_daemon()
        shutil.rmtree(ROOT, ignore_errors=True)


if __name__ == "__main__":
    main()
