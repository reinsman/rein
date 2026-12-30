"""One isolated Rein home and daemon per acceptance script process."""
import json
import os
import re
import shlex
import tempfile
from pathlib import Path
import subprocess
import time
import urllib.error
import urllib.request

from local_cli import installed

REPO = Path(__file__).resolve().parents[2]
BIN_DIR = os.environ.get("REIN_BIN_DIR", str(REPO / "target/debug"))
REIN = f"{BIN_DIR}/rein"
# Keys also define the environment variable prefix for each adapter.
ADAPTERS = {
    "codex": ("codex-acp", []),
    "pi": ("pi-acp", []),
    "opencode": ("opencode", ["acp"]),
    "agy": ("agy", ["acp"]),
    "gemini": ("gemini", ["--acp"]),
}
_runtime = tempfile.TemporaryDirectory(prefix="rein-acceptance-")
ROOT = _runtime.name
HOME_DIR = f"{ROOT}/home"
WORK_DIR = f"{ROOT}/work"
PROXY_VARS = [
    k for k in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "NO_PROXY", "http_proxy", "https_proxy", "all_proxy", "no_proxy")
    if os.environ.get(k)
]

BASE_ENV = os.environ.copy()
for key in ("REIN_RUN_ACCESS", "REIN_RUN_ACCESS_FILE", "REIN_ACCESS_TOKEN"):
    BASE_ENV.pop(key, None)
BASE_ENV["REIND_HOME"] = HOME_DIR
BASE_ENV["REIND_HTTP_ADDR"] = "127.0.0.1:0"
BASE_ENV["PATH"] = os.pathsep.join(filter(None, (
    BIN_DIR, os.environ.get("ACP_NODE_BIN_DIR"), BASE_ENV.get("PATH"),
)))


def agent_spec(adapter):
    default_command, default_args = ADAPTERS[adapter]
    prefix = adapter.upper()
    command = installed(os.environ.get(f"{prefix}_ACP_BIN", default_command))
    if not command:
        return None
    args = os.environ.get(f"{prefix}_ACP_ARGS")
    extra = os.environ.get(f"{prefix}_ACP_ENV", "").split(",")
    passthrough = PROXY_VARS.copy()
    for key in (item.strip() for item in extra if item.strip()):
        if not re.fullmatch(r"[A-Za-z_][A-Za-z_0-9]*", key):
            raise ValueError(f"{prefix}_ACP_ENV expects comma-separated variable names")
        passthrough.append(key)
    if adapter == "pi" and os.environ.get("PI_CODING_AGENT_DIR"):
        passthrough.append("PI_CODING_AGENT_DIR")
    directory = Path(WORK_DIR) / adapter
    directory.mkdir(parents=True, exist_ok=True)
    spec = {
        "name": f"{adapter}-real",
        "provider": "antigravity" if adapter == "agy" else adapter,
        "command": command,
        "args": default_args if args is None else shlex.split(args),
        "directory": str(directory),
        "env": {"PATH": BASE_ENV["PATH"]},
        "env_passthrough": list(dict.fromkeys(passthrough)),
    }
    for field, suffix in (("model", "MODEL"), ("reasoning_effort", "REASONING_EFFORT")):
        value = os.environ.get(f"{prefix}_{suffix}", "").strip()
        if value:
            spec[field] = value
    return spec


def model_pair(adapter):
    prefix = adapter.upper()
    a, b = (os.environ.get(f"{prefix}_MODEL_{key}", "").strip() for key in ("A", "B"))
    if not a and not b:
        return None
    if not a or not b or a == b:
        raise ValueError(f"Set {prefix}_MODEL_A and {prefix}_MODEL_B to two distinct model IDs")
    return a, b


def log(*args):
    message = " ".join(map(str, args))
    for key, value in os.environ.items():
        if value and any(word in key.upper() for word in ("KEY", "TOKEN", "SECRET", "PASSWORD", "PROXY")):
            message = message.replace(value, "[redacted]")
    print(message.replace(ROOT, "<isolated>").replace(str(Path.home()), "~"), flush=True)


def api(method: str, path: str, body=None, timeout=180):
    data = json.dumps(body).encode() if body is not None else None
    headers = {"Content-Type": "application/json"} if data is not None else {}
    # A restart may bind a different ephemeral port.
    address = json.loads((Path(HOME_DIR) / "daemon-http.json").read_text())["address"]
    if not re.fullmatch(r"127\.0\.0\.1:[0-9]+", address):
        raise ValueError("Invalid acceptance daemon endpoint")
    req = urllib.request.Request(f"http://{address}{path}", data=data, headers=headers, method=method)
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
