#!/usr/bin/env python3
"""Probe installed ACP agents, verify replies, model switching and session recovery."""
import json
import sqlite3
import uuid

from acceptance_runtime import (
    ADAPTERS, HOME_DIR, agent_spec, model_pair, api, log, start_daemon, stop_daemon,
    effective_map, extract_text, run_cli, wait_run,
)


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


def check_switch(name, version, models):
    first, second = models
    marker = uuid.uuid4().hex
    log(name, "switch and restore", first, "->", second)

    def turn(prompt, session=None, model=None):
        payload = {
            "agent_id": name, "prompt": prompt + " Do not use tools.",
            "request_id": str(uuid.uuid4()),
        }
        if session:
            payload["session_id"] = session
        if model:
            payload["session_config"] = {"model": model}
        code, result = api("POST", "/api/runs", payload)
        assert code in (200, 201), (code, result)
        run = result["run"]
        if session:
            assert run["session_id"] == session
        data = wait_run(run["run_id"])
        assert data["run"]["state"] == "completed", data["run"]["state"]
        effective = effective_map(data)
        assert effective.get("model") == (model or second), effective
        code, state = api("GET", f"/api/sessions/{run['session_id']}/state")
        assert code == 200 and state["protocol_version"] == version, state
        if version == 2:
            assert state["foreground_state"] == "idle" and state["stop_reason"] == "end_turn", state
        if session:
            assert marker in extract_text(data), "Agent did not recall the marker"
        return run["session_id"]

    sid = turn(f"Remember this verification token: {marker}. Reply only ACK.", model=first)
    rc, _, err = run_cli("session", "config", "set", sid, "--model", second, "--json")
    assert rc == 0, err
    turn("Repeat the exact verification token from the previous message.", sid)
    stop_daemon()
    start_daemon()
    turn("After reconnect, repeat the verification token from the first message.", sid)
    code, usage = api("GET", f"/api/sessions/{sid}/usage")
    assert code == 200, usage
    assert [turn["model"] for turn in usage["turns"]] == [first, second, second]
    log(name, "usage", usage, "SQLite turns", db_turns_for_session(sid))


def check_reply(name, adapter):
    marker = "ACP_OK_" + uuid.uuid4().hex[:10]
    code, result = api("POST", "/api/runs", {
        "agent_id": name, "request_id": str(uuid.uuid4()),
        "prompt": f"Reply with exactly {marker}. Do not use tools.",
    })
    assert code in (200, 201), (code, result)
    run = wait_run(result["run"]["run_id"])
    assert run["run"]["state"] == "completed" and marker in extract_text(run)
    sid = run["run"]["session_id"]
    code, state = api("GET", f"/api/sessions/{sid}/state")
    assert code == 200 and state["protocol_version"] in (1, 2)
    log(name, "first reply", run["run"]["run_id"], "protocol", state["protocol_version"])
    if adapter == "opencode":
        assert state["protocol_version"] == 1
        code, usage = api("GET", f"/api/sessions/{sid}/usage")
        assert code == 200, usage
        log(name, "usage", usage)


def main():
    started = False
    try:
        specs = {}
        for adapter in ADAPTERS:
            spec = agent_spec(adapter)
            if not spec:
                continue
            specs[adapter] = spec
        if not specs:
            log("SKIP no installed ACP entry points")
            return
        versions = {"pi": 1, "codex": 2}
        pairs = {key: model_pair(key) for key in specs if key in versions}
        started = True
        start_daemon()
        for spec in specs.values():
            code, res = api("POST", "/api/agents", spec)
            assert code in (200, 201), f"add {spec['name']} failed: {code} {res}"
            code, res = api("POST", f"/api/agents/{spec['name']}/availability", {"enabled": True})
            assert code == 200, f"enable {spec['name']} failed: {code} {res}"

        for spec in specs.values():
            name = spec["name"]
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

        for adapter, spec in specs.items():
            name = spec["name"]
            if pairs.get(adapter):
                check_switch(name, versions[adapter], pairs[adapter])
            else:
                if adapter in versions:
                    log("SKIP", name, "model switching and restore: no model pair configured")
                check_reply(name, adapter)
        log("PASSED configured checks", sorted(specs))
    except Exception as exc:
        log("FAILED", type(exc).__name__, str(exc))
        raise SystemExit(1) from None
    finally:
        if started:
            stop_daemon()


if __name__ == "__main__":
    main()
