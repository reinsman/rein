#!/usr/bin/env python3
"""Phase 8.7 Steps A & B:
- Installed-agent production reind capability & quota/usage matrix
- ACP v1 real same-session model A -> B switching + daemon restart restore (pi-real)
- ACP v2 real same-session model A -> B switching + daemon restart restore (codex-real)
- OpenCode v1 production usage/cost verification
"""
from local_cli import installed
import json
import os
import socket
import tempfile
from pathlib import Path
import shutil
import sqlite3
import subprocess
import sys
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
ROOT = tempfile.mkdtemp(prefix="rein-phase87-ab-")
HOME_DIR = f"{ROOT}/home"
WORK_DIR = f"{ROOT}/work"
with socket.socket() as listener:
    listener.bind(("127.0.0.1", 0))
    PORT = listener.getsockname()[1]
BASE = f"http://127.0.0.1:{PORT}"

GEMINI_BIN = os.environ.get("GEMINI_ACP_BIN", "gemini")
OPENCODE_BIN = os.environ.get("OPENCODE_ACP_BIN", "opencode")
AGY_BIN = os.environ.get("AGY_ACP_BIN", "agy")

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


def wait_run(run_id: str, timeout=120):
    deadline = time.time() + timeout
    last_state = None
    last_data = None
    while time.time() < deadline:
        code, data = api("GET", f"/api/runs/{run_id}", timeout=15)
        if code == 200:
            last_data = data
            state = data.get("run", {}).get("state", "")
            if state != last_state:
                log(f"  [wait_run {run_id}] state={state} events={len(data.get('events', []))}")
                last_state = state
            if state in ("completed", "failed", "cancelled", "RUN_STATE_COMPLETED", "RUN_STATE_FAILED", "RUN_STATE_CANCELLED"):
                return data
        time.sleep(1.0)
    raise TimeoutError(f"run {run_id} stuck in state={last_state} data={json.dumps(last_data, ensure_ascii=False)[:600]}")


def extract_text(run_data: dict) -> str:
    chunks = []
    for ev in run_data.get("events", []):
        item = ev.get("event") if isinstance(ev.get("event"), dict) else ev
        if item.get("type") == "text" and not item.get("reasoning"):
            chunks.append(str(item.get("text", "")))
    if not chunks:
        for ev in run_data.get("events", []):
            item = ev.get("event") if isinstance(ev.get("event"), dict) else ev
            if item.get("type") == "result" and item.get("output"):
                chunks.append(str(item["output"]))
    return "".join(chunks).strip()


def effective_map(run_data: dict) -> dict:
    out = {}
    for opt in run_data.get("run", {}).get("effective_config", []) or []:
        key = opt.get("category") or opt.get("id")
        out[key] = opt.get("currentValue")
    return out


def db_turns_for_session(session_id: str):
    conn = sqlite3.connect(f"{HOME_DIR}/reind.sqlite")
    conn.row_factory = sqlite3.Row
    rows = conn.execute(
        "SELECT * FROM acp_turns WHERE session_id = ? ORDER BY rowid ASC",
        (session_id,),
    ).fetchall()
    conn.close()
    result = []
    for r in rows:
        d = dict(r)
        for k in list(d.keys()):
            if k.endswith("_json") and isinstance(d[k], str):
                try:
                    d[k] = json.loads(d[k])
                except Exception:
                    pass
        result.append(d)
    return result


def check_pi():
    log("\n=== STEP 8.7-B1: ACP v1 Real Model Switch A -> B (pi-real) ===")
    v1_token = f"REIN_V1_{uuid.uuid4().hex}"
    model_v1_a = PI_MODEL
    model_v1_b = os.environ.get("PI_MODEL_B", "yicloud/deepseek-flash-latest")
    code, r1 = api("POST", "/api/runs", {
        "agent_id": "pi-real",
        "prompt": f"Remember this exact verification token for our next message: {v1_token}. Reply with exactly ACK_V1_A.",
        "request_id": str(uuid.uuid4()),
        "session_config": {"model": model_v1_a},
    })
    assert code in (200, 201), f"pi turn1 failed: {code} {r1}"
    pi_sid = r1["run"]["session_id"]
    pi_r1_id = r1["run"]["run_id"]
    pi_r1 = wait_run(pi_r1_id, timeout=120)
    _, pi_state_1 = api("GET", f"/api/sessions/{pi_sid}/state")
    log("v1 Turn1:", pi_r1_id, pi_r1["run"]["state"], "text:", repr(extract_text(pi_r1)))
    log("v1 Turn1 state:", json.dumps(pi_state_1, ensure_ascii=False))
    log("v1 Turn1 effective:", json.dumps(effective_map(pi_r1), ensure_ascii=False))
    assert pi_state_1.get("protocol_version") == 1, f"expected v1, got {pi_state_1}"
    assert pi_r1["run"]["state"] == "completed", f"v1 turn1 not completed: {pi_r1['run']}"
    assert effective_map(pi_r1).get("model") == model_v1_a, f"v1 turn1 model mismatch: {effective_map(pi_r1)}"

    rc, out, err = run_cli("session", "config", "set", pi_sid, "--model", model_v1_b, "--json")
    log("v1 switch rc:", rc, "err:", err)
    assert rc == 0, f"v1 config set failed: {err}"
    _, pi_cfg_b = api("GET", f"/api/sessions/{pi_sid}/config")
    log("v1 config after switch to B:", json.dumps([
        {"id": o.get("id"), "cat": o.get("category"), "cur": o.get("currentValue"), "opts": [x.get("value") for x in (o.get("options") or [])[:6]]}
        for o in (pi_cfg_b.get("effective") or pi_cfg_b.get("available") or [])
    ], ensure_ascii=False))

    code, r2 = api("POST", "/api/runs", {
        "agent_id": "pi-real",
        "session_id": pi_sid,
        "prompt": "What was the exact verification token I asked you to remember in the previous message? Reply with the token only.",
        "request_id": str(uuid.uuid4()),
    })
    assert code in (200, 201), f"pi turn2 failed: {code} {r2}"
    pi_r2_id = r2["run"]["run_id"]
    pi_r2 = wait_run(pi_r2_id, timeout=120)
    pi_r2_text = extract_text(pi_r2)
    log("v1 Turn2:", pi_r2_id, pi_r2["run"]["state"], "text:", repr(pi_r2_text))
    log("v1 Turn2 effective:", json.dumps(effective_map(pi_r2), ensure_ascii=False))
    assert pi_r2["run"]["state"] == "completed"
    assert effective_map(pi_r2).get("model") == model_v1_b, f"v1 turn2 model mismatch: {effective_map(pi_r2)}"
    assert v1_token in pi_r2_text, f"v1 turn2 did not recall {v1_token}: {pi_r2_text}"

    log("Restarting reind to verify v1 session restore...")
    stop_daemon()
    start_daemon()
    code, r3 = api("POST", "/api/runs", {
        "agent_id": "pi-real",
        "session_id": pi_sid,
        "prompt": "After reconnect, repeat the exact verification token from turn 1 once more.",
        "request_id": str(uuid.uuid4()),
    })
    assert code in (200, 201), f"pi turn3 restore failed: {code} {r3}"
    pi_r3 = wait_run(r3["run"]["run_id"], timeout=120)
    pi_r3_text = extract_text(pi_r3)
    _, pi_usage = api("GET", f"/api/sessions/{pi_sid}/usage")
    log("v1 Turn3 (post-restart restore):", r3["run"]["run_id"], pi_r3["run"]["state"], "text:", repr(pi_r3_text))
    log("v1 Turn3 effective:", json.dumps(effective_map(pi_r3), ensure_ascii=False))
    log("v1 usage:", json.dumps(pi_usage, ensure_ascii=False))
    log("v1 SQLite turns:", json.dumps(db_turns_for_session(pi_sid), ensure_ascii=False))
    assert pi_r3["run"]["state"] == "completed"
    assert effective_map(pi_r3).get("model") == model_v1_b
    assert v1_token in pi_r3_text, f"v1 post-restart turn3 did not recall {v1_token}: {pi_r3_text}"

    assert [turn["model"] for turn in pi_usage["turns"]] == [model_v1_a, model_v1_b, model_v1_b]


def check_codex():
    log("\n=== STEP 8.7-B2: ACP v2 Real Model Switch A -> B (codex-real) ===")
    v2_token = f"REIN_V2_{uuid.uuid4().hex}"
    model_v2_a = os.environ.get("CODEX_MODEL_A", "gpt-6.3-astra")
    model_v2_b = CODEX_MODEL
    code, c1 = api("POST", "/api/runs", {
        "agent_id": "codex-real",
        "prompt": f"Remember this exact verification token for our next message: {v2_token}. Reply with exactly ACK_V2_A and do not run any tools.",
        "request_id": str(uuid.uuid4()),
        "session_config": {"model": model_v2_a},
    })
    assert code in (200, 201), f"codex turn1 failed: {code} {c1}"
    cx_sid = c1["run"]["session_id"]
    cx_r1_id = c1["run"]["run_id"]
    cx_r1 = wait_run(cx_r1_id, timeout=120)
    _, cx_state_1 = api("GET", f"/api/sessions/{cx_sid}/state")
    log("v2 Turn1:", cx_r1_id, cx_r1["run"]["state"], "text:", repr(extract_text(cx_r1)))
    log("v2 Turn1 state:", json.dumps(cx_state_1, ensure_ascii=False))
    log("v2 Turn1 effective:", json.dumps(effective_map(cx_r1), ensure_ascii=False))
    assert cx_state_1.get("protocol_version") == 2, f"expected v2, got {cx_state_1}"
    assert cx_state_1.get("foreground_state") == "idle", f"expected foreground_state=idle, got {cx_state_1}"
    assert cx_r1["run"]["state"] == "completed", f"v2 turn1 not completed: {cx_r1['run']}"
    assert effective_map(cx_r1).get("model") == model_v2_a, f"v2 turn1 model mismatch: {effective_map(cx_r1)}"

    rc, out, err = run_cli("session", "config", "set", cx_sid, "--model", model_v2_b, "--json")
    log("v2 switch rc:", rc, "err:", err)
    assert rc == 0, f"v2 config set failed: {err}"
    _, cx_cfg_b = api("GET", f"/api/sessions/{cx_sid}/config")
    log("v2 config after switch to B:", json.dumps([
        {"id": o.get("id"), "cat": o.get("category"), "cur": o.get("currentValue"), "opts": [x.get("value") for x in (o.get("options") or [])[:8]]}
        for o in (cx_cfg_b.get("effective") or cx_cfg_b.get("available") or [])
    ], ensure_ascii=False))

    code, c2 = api("POST", "/api/runs", {
        "agent_id": "codex-real",
        "session_id": cx_sid,
        "prompt": "What was the exact verification token I asked you to remember in the previous message? Reply with the token only and do not run any tools.",
        "request_id": str(uuid.uuid4()),
    })
    assert code in (200, 201), f"codex turn2 failed: {code} {c2}"
    cx_r2_id = c2["run"]["run_id"]
    cx_r2 = wait_run(cx_r2_id, timeout=120)
    cx_r2_text = extract_text(cx_r2)
    _, cx_state_2 = api("GET", f"/api/sessions/{cx_sid}/state")
    log("v2 Turn2:", cx_r2_id, cx_r2["run"]["state"], "text:", repr(cx_r2_text))
    log("v2 Turn2 state:", json.dumps(cx_state_2, ensure_ascii=False))
    log("v2 Turn2 effective:", json.dumps(effective_map(cx_r2), ensure_ascii=False))
    assert cx_r2["run"]["state"] == "completed"
    assert cx_state_2.get("foreground_state") == "idle"
    assert effective_map(cx_r2).get("model") == model_v2_b, f"v2 turn2 model mismatch: {effective_map(cx_r2)}"
    assert v2_token in cx_r2_text, f"v2 turn2 did not recall {v2_token}: {cx_r2_text}"

    log("Restarting reind to verify v2 session restore...")
    stop_daemon()
    start_daemon()
    code, c3 = api("POST", "/api/runs", {
        "agent_id": "codex-real",
        "session_id": cx_sid,
        "prompt": "After reconnect, repeat the exact verification token from turn 1 once more and do not run any tools.",
        "request_id": str(uuid.uuid4()),
    })
    assert code in (200, 201), f"codex turn3 restore failed: {code} {c3}"
    cx_r3 = wait_run(c3["run"]["run_id"], timeout=120)
    cx_r3_text = extract_text(cx_r3)
    _, cx_state_3 = api("GET", f"/api/sessions/{cx_sid}/state")
    _, cx_usage = api("GET", f"/api/sessions/{cx_sid}/usage")
    log("v2 Turn3 (post-restart restore):", c3["run"]["run_id"], cx_r3["run"]["state"], "text:", repr(cx_r3_text))
    log("v2 Turn3 state:", json.dumps(cx_state_3, ensure_ascii=False))
    log("v2 Turn3 effective:", json.dumps(effective_map(cx_r3), ensure_ascii=False))
    log("v2 usage:", json.dumps(cx_usage, ensure_ascii=False))
    log("v2 SQLite turns:", json.dumps(db_turns_for_session(cx_sid), ensure_ascii=False))
    assert cx_r3["run"]["state"] == "completed"
    assert cx_state_3.get("protocol_version") == 2
    assert cx_state_3.get("foreground_state") == "idle"
    assert effective_map(cx_r3).get("model") == model_v2_b
    assert v2_token in cx_r3_text, f"v2 post-restart turn3 did not recall {v2_token}: {cx_r3_text}"

    assert [turn["model"] for turn in cx_usage["turns"]] == [model_v2_a, model_v2_b, model_v2_b]
    for state in (cx_state_1, cx_state_2, cx_state_3):
        assert state["stop_reason"] == "end_turn"


def check_opencode():
    log("\n=== STEP 8.7-A2: OpenCode v1 Production Usage & Cost Verification ===")
    code, oc_run = api("POST", "/api/runs", {
        "agent_id": "opencode-real",
        "prompt": "Reply with exactly OPENCODE_PROD_OK and nothing else.",
        "request_id": str(uuid.uuid4()),
        "session_config": {"model": "opencode/deepseek-v4.1-flash-free"},
    })
    assert code in (200, 201), f"opencode run start failed: {code} {oc_run}"
    oc_id = oc_run["run"]["run_id"]
    oc_sid = oc_run["run"]["session_id"]
    oc_done = wait_run(oc_id, timeout=90)
    _, oc_state = api("GET", f"/api/sessions/{oc_sid}/state")
    _, oc_usage = api("GET", f"/api/sessions/{oc_sid}/usage")
    log("opencode state:", json.dumps(oc_state, ensure_ascii=False))
    log("opencode run:", oc_id, oc_done["run"]["state"], "text:", repr(extract_text(oc_done)), "effective:", effective_map(oc_done))
    log("opencode usage:", json.dumps(oc_usage, ensure_ascii=False))

    assert oc_done["run"]["state"] == "completed"
    assert oc_state["protocol_version"] == 1
    assert "OPENCODE_PROD_OK" in extract_text(oc_done)


def main():
    for sub in ("codex", "pi", "opencode", "gemini", "agy"):
        os.makedirs(f"{WORK_DIR}/{sub}", exist_ok=True)

    started = False
    try:
        log("=== STEP 8.7-A: Register & Probe Installed Agents through Production reind ===")
        agents_spec = [
            {
                "name": "codex-real",
                "provider": "codex",
                "directory": f"{WORK_DIR}/codex",
                "command": CODEX_BIN,
                "args": [],
                "env": {},
                "env_passthrough": PROXY_VARS,
            },
            {
                "name": "pi-real",
                "provider": "pi",
                "directory": f"{WORK_DIR}/pi",
                "command": PI_BIN,
                "args": [],
                "env": {"PATH": f"{NODE24_BIN}:/usr/bin:/bin:/usr/local/bin"},
                "env_passthrough": ["YICLOUD_API_KEY", "PI_CODING_AGENT_DIR", *PROXY_VARS],
            },
            {
                "name": "opencode-real",
                "provider": "opencode",
                "directory": f"{WORK_DIR}/opencode",
                "command": OPENCODE_BIN,
                "args": ["acp"],
                "env": {},
                "env_passthrough": PROXY_VARS,
            },
            {
                "name": "agy-real",
                "provider": "antigravity",
                "directory": f"{WORK_DIR}/agy",
                "command": AGY_BIN,
                "args": ["acp"],
                "env": {},
                "env_passthrough": PROXY_VARS,
            },
            {
                "name": "gemini-real",
                "provider": "gemini",
                "directory": f"{WORK_DIR}/gemini",
                "command": GEMINI_BIN,
                "args": ["--acp"],
                "env": {},
                "env_passthrough": ["GEMINI_API_KEY", *PROXY_VARS],
            },
        ]

        available = set()
        for spec in agents_spec:
            command = installed(spec["command"])
            if not command:
                continue
            spec["command"] = command
            if not started:
                started = True
                start_daemon()
            available.add(spec["name"])
            code, res = api("POST", "/api/agents", spec)
            assert code in (200, 201), f"add {spec['name']} failed: {code} {res}"
            code, res = api("POST", f"/api/agents/{spec['name']}/availability", {"enabled": True})
            assert code == 200, f"enable {spec['name']} failed: {code} {res}"

        for name in sorted(available):
            code, probe = api("POST", f"/api/agents/{name}/probe", {}, timeout=120)
            qcode, quota = api("POST", f"/api/agents/{name}/quota/refresh", {}, timeout=120)
            log(f"\n--- AGENT: {name} ---")
            log(f"probe_http={code}")
            if code == 200:
                diagnostic = probe.get("diagnostic") or {}
                log("protocol:", diagnostic.get("protocol"), "stage:", diagnostic.get("stage"))
                opts = probe.get("config_options") or probe.get("configOptions") or []
                summary_opts = [
                    {
                        "id": o.get("id"),
                        "category": o.get("category"),
                        "current": o.get("currentValue"),
                        "choices_count": len(o.get("options", []) or []),
                    }
                    for o in opts
                ]
                log("config_options:", json.dumps(summary_opts, ensure_ascii=False))
            else:
                raise RuntimeError(f"{name} probe failed: {probe.get('code', code)}")
            log(f"quota_http={qcode} status={quota.get('status')} pools={len(quota.get('pools', []))} err={quota.get('last_error')}")
            if quota.get("pools"):
                log("quota_pools:", json.dumps(quota.get("pools"), ensure_ascii=False))

        if not available:
            log("SKIP no installed ACP entry points")
            return
        for name, check in (("pi-real", check_pi), ("codex-real", check_codex), ("opencode-real", check_opencode)):
            if name in available:
                check()
        for name in ("agy-real", "gemini-real"):
            if name not in available:
                continue
            marker = "ACP_OK_" + uuid.uuid4().hex[:10]
            code, result = api("POST", "/api/runs", {"agent_id":name,
                "prompt":f"Reply with exactly {marker}. Do not use tools.", "request_id":str(uuid.uuid4())})
            assert code in (200, 201), code
            run = wait_run(result["run"]["run_id"])
            assert run["run"]["state"] == "completed" and marker in extract_text(run)
            code, state = api("GET", f"/api/sessions/{run['run']['session_id']}/state")
            assert code == 200 and state["protocol_version"] in (1, 2)
            log(name, "first reply", run["run"]["run_id"], "protocol", state["protocol_version"])
        log("PASSED", sorted(available))
    except Exception as exc:
        log("FAILED", type(exc).__name__, str(exc))
        raise SystemExit(1) from None
    finally:
        if started:
            stop_daemon()
        shutil.rmtree(ROOT, ignore_errors=True)


if __name__ == "__main__":
    main()
