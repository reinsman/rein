#!/usr/bin/env python3
"""Production ACP Inbox regression for real v1 and v2 transports."""
from local_cli import installed
import os
import shutil
import time
import uuid

from phase87_ab import (
    BIN_DIR, CODEX_BIN, CODEX_MODEL, NODE24_BIN, PI_BIN, PI_MODEL,
    PROXY_VARS, ROOT, WORK_DIR, api, extract_text, log, start_daemon,
    stop_daemon, wait_run,
)


def checked(method, path, body=None):
    status, result = api(method, path, body)
    assert status in (200, 201), f"{method} {path}: {status} {result}"
    return result


def start(agent, prompt, session=None):
    payload = {"agent_id": agent, "prompt": prompt, "request_id": str(uuid.uuid4())}
    if session:
        payload["session_id"] = session
    return checked("POST", "/api/runs", payload)["run"]


def wait_active(run, version):
    deadline = time.monotonic() + 60
    while time.monotonic() < deadline:
        state = checked("GET", f"/api/sessions/{run['session_id']}/state")
        if state["protocol_version"] == version and state["foreground_state"] == "running":
            return
        info = checked("GET", f"/api/runs/{run['run_id']}")["run"]
        assert info["state"] not in ("completed", "failed", "cancelled"), info["state"]
        time.sleep(0.1)
    raise TimeoutError("real ACP Run did not become active")


def send(session, mode, body):
    return checked("POST", f"/api/sessions/{session}/inbox", {
        "delivery_mode": mode, "body": body, "idempotency_key": str(uuid.uuid4()),
    })["message"]


def wait_message(session, message_id, state):
    deadline = time.monotonic() + 120
    while time.monotonic() < deadline:
        inbox = checked("GET", f"/api/sessions/{session}/inbox")
        message = next(m for m in inbox["messages"] if m["id"] == message_id)
        if message["state"] == state:
            return message, [d for d in inbox["deliveries"] if d["message_id"] == message_id]
        assert message["state"] not in ("failed", "uncertain", "withdrawn"), message
        time.sleep(0.2)
    raise TimeoutError(f"message {message_id} did not reach {state}")


def register(name, provider, command, model, extra_env, reasoning=None):
    directory = os.path.join(WORK_DIR, name)
    os.makedirs(directory)
    agent = {
        "name": name, "provider": provider, "command": command, "directory": directory,
        "env": {"PATH": f"{BIN_DIR}:{NODE24_BIN}:/usr/bin:/bin:/usr/local/bin"},
        "env_passthrough": [*extra_env, *PROXY_VARS], "model": model,
    }
    if reasoning:
        agent["reasoning_effort"] = reasoning
    checked("POST", "/api/agents", agent)
    checked("POST", f"/api/agents/{name}/availability", {"enabled": True})
    checked("POST", f"/api/agents/{name}/probe", {})


def stop_and_resume(run, version, marker):
    sid = run["session_id"]
    queued = send(sid, "queue", f"Reply only RESUME_{marker}")
    stopped = checked("POST", f"/api/sessions/{sid}/stop")
    assert stopped["auto_dispatch_paused"] and stopped["preserved_queued"] >= 1
    stopped_run = wait_run(run["run_id"])
    assert stopped_run["run"]["state"] == "cancelled", stopped_run["run"]["state"]
    wait_message(sid, queued["id"], "queued")
    checked("POST", f"/api/sessions/{sid}/inbox/resume")
    _, deliveries = wait_message(sid, queued["id"], "delivered")
    assert len(deliveries) == 1 and bool(deliveries[0]["protocol_message_id"]) == (version == 2)
    queued_run = wait_run(deliveries[0]["run_id"])
    assert queued_run["run"]["state"] == "completed" and f"RESUME_{marker}" in extract_text(queued_run)
    log(f"v{version}", sid, "stopped", run["run_id"], "resumed", deliveries[0]["run_id"], "passed")


def main():
    codex, pi = installed(CODEX_BIN), installed(PI_BIN)
    if not (codex or pi):
        shutil.rmtree(ROOT, ignore_errors=True)
        return
    try:
        start_daemon()
        marker = uuid.uuid4().hex
        slow_prompt = 'Use a shell tool to run exactly python3 -c "import time; time.sleep(6)". After it ends, reply BASE_OK and follow any new message received during the work.'
        if codex:
            register("codex-real", "codex", codex, CODEX_MODEL, [], "low")
            run = start("codex-real", slow_prompt)
            wait_active(run, 2)
            sid = run["session_id"]
            queued = send(sid, "queue", f"Reply only QUEUE_{marker}")
            steered = send(sid, "steer", f"Also include STEER_{marker} in the current response.")
            assert steered["state"] == "accepted" and steered["protocol_message_id"]
            result = wait_run(run["run_id"])
            assert result["run"]["state"] == "completed"
            assert f"STEER_{marker}" in extract_text(result)
            receipts = [e["event"]["receipt"] for e in result["events"] if e["event"]["type"] == "prompt_accepted"]
            assert any(r.get("steer") and r["message_id"] == steered["protocol_message_id"] for r in receipts)
            queued_result, deliveries = wait_message(sid, queued["id"], "delivered")
            assert len(deliveries) == 1 and deliveries[0]["state"] == "acked"
            assert deliveries[0]["protocol_message_id"] == queued_result["protocol_message_id"]
            assert deliveries[0]["run_id"] != run["run_id"]
            queued_run = wait_run(deliveries[0]["run_id"])
            assert queued_run["run"]["state"] == "completed" and f"QUEUE_{marker}" in extract_text(queued_run)
            log("v2", sid, "base", run["run_id"], "steer", steered["id"], steered["protocol_message_id"], "queue", queued["id"], deliveries[0]["run_id"], "accepted and delivered")

            another = start("codex-real", slow_prompt, sid)
            wait_active(another, 2)
            stop_and_resume(another, 2, marker)

        if pi:
            register("pi-real", "pi", pi, PI_MODEL, ["YICLOUD_API_KEY"])
            run = start("pi-real", slow_prompt)
            wait_active(run, 1)
            sid = run["session_id"]
            status, rejection = api("POST", f"/api/sessions/{sid}/inbox", {"delivery_mode": "steer", "body": "unsupported"})
            assert status != 200 and "Queue" in str(rejection)
            notification = send(sid, "notify", f"NOTIFY_{marker}")
            assert notification["state"] == "unread"
            stop_and_resume(run, 1, marker)
            _, notification_deliveries = wait_message(sid, notification["id"], "unread")
            assert not notification_deliveries
            log("v1", sid, "notify", notification["id"], "passed")
    except Exception as exc:
        log("FAILED", type(exc).__name__, str(exc))
        raise SystemExit(1) from None
    finally:
        stop_daemon()
        shutil.rmtree(ROOT, ignore_errors=True)


if __name__ == "__main__":
    main()
