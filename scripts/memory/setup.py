#!/usr/bin/env python3
"""Start a local OpenViking server for development and provision a data API key."""
import argparse
import hashlib
import json
import os
import secrets
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.error import URLError
from urllib.request import Request, urlopen


def load(path):
    return json.loads(path.read_text())


def save(path, value):
    with tempfile.NamedTemporaryFile(mode="w", dir=path.parent, delete=False) as file:
        temporary = Path(file.name)
        try:
            json.dump(value, file, indent=2)
            file.flush()
            temporary.replace(path)
        finally:
            temporary.unlink(missing_ok=True)


def pi_model(directory):
    settings = load(directory / "settings.json")
    model = settings["defaultModel"]
    provider = load(directory / "models.json")["providers"][settings["defaultProvider"]]
    if provider["api"] != "openai-completions":
        raise SystemExit("Pi's selected provider must use openai-completions for this setup")
    key = provider["apiKey"]
    if key.startswith("$"):
        key = os.environ[key[1:]]
    elif key in os.environ:
        key = os.environ[key]
    if key.startswith("!"):
        raise SystemExit("Use an environment variable or a literal API key in the local Pi configuration")
    return {"provider": "openai", "model": model, "api_base": provider["baseUrl"], "api_key": key}


def request(base, path, key=None, payload=None):
    headers = {"X-API-Key": key} if key else {}
    if payload is not None:
        headers["Content-Type"] = "application/json"
    with urlopen(Request(base + path, json.dumps(payload).encode() if payload is not None else None, headers), timeout=5) as response:
        return json.load(response)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pi-llm", type=Path, help="optional Pi agent config directory with an OpenAI-compatible default model")
    parser.add_argument("--port", type=int, default=1933)
    parser.add_argument("--model-port", type=int, default=1934)
    parser.add_argument("action", choices=("up", "stop"), default="up", nargs="?")
    args = parser.parse_args()
    home = Path(os.environ.get("REIND_HOME") or os.environ.get("REIN_HOME") or Path.home() / ".reind").resolve()
    directory = home / "openviking"
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    config_file = directory / "ov.conf"
    client_file = directory / "client.json"
    data = directory / "data"
    fresh_index = not data.exists() or not any(data.iterdir())
    models = f"http://host.docker.internal:{args.model_port}/v1"
    base = f"http://127.0.0.1:{args.port}"
    compose = ["docker", "compose", "-p", "rein-memory-" + hashlib.sha256(os.fsencode(directory)).hexdigest()[:10],
               "-f", str(Path(__file__).with_name("compose.yaml").resolve())]
    env = dict(os.environ, REIN_MEMORY_DIR=str(directory), REIN_MEMORY_PORT=str(args.port))
    if args.action == "stop":
        subprocess.run(compose + ["stop"], check=True, env=env)
        return
    client = load(client_file) if client_file.exists() else None
    if client is not None and client["url"].rstrip("/") != base:
        raise SystemExit("Use a separate REIND_HOME for the development OpenViking server")
    legacy_client_file = home / "knowledge.json"
    if client is None and not fresh_index and legacy_client_file.exists():
        legacy_client = load(legacy_client_file)
        if legacy_client["url"].rstrip("/") == base:
            client = legacy_client
    request(f"http://127.0.0.1:{args.model_port}", "/health")
    root = load(config_file)["server"]["root_api_key"] if config_file.exists() else secrets.token_urlsafe(32)
    config = {
        "server": {"host": "0.0.0.0", "port": 1933, "root_api_key": root},
        "storage": {"workspace": "/app/.openviking/data", "vectordb": {"backend": "local"}},
        "embedding": {"dense": {"provider": "openai", "model": "Qwen3-Embedding-0.6B", "api_base": models, "api_key": "local", "dimension": 1024}},
        "retrieval": {"enable_intent": False},
    }
    if args.pi_llm:
        config["vlm"] = pi_model(args.pi_llm)
    if not config_file.exists() or load(config_file) != config:
        save(config_file, config)
        # The file is atomically replaced, so recreate its bind mount.
        flags = ["--force-recreate"]
    else:
        flags = ["--force-recreate"] if fresh_index and client is not None else []
    subprocess.run(compose + ["up", "-d"] + flags, check=True, env=env)
    deadline = time.monotonic() + 90
    while True:
        try:
            request(base, "/ready")
            break
        except (URLError, TimeoutError, ConnectionError):
            if time.monotonic() >= deadline:
                raise SystemExit("OpenViking did not become ready. Check its Docker logs.")
            time.sleep(1)
    if client is not None and not fresh_index:
        key = client["api_key"]
    else:
        result = request(base, "/api/v1/admin/accounts", root,
                         {"account_id": "rein", "admin_user_id": "rein"})["result"]
        key = result["user_key"]
    settings = {"url": base, "api_key": key}
    if not client_file.exists() or client != settings:
        save(client_file, settings)
    request(base, "/api/v1/fs/ls?uri=viking%3A%2F%2Fresources", key)
    print(f"OpenViking is ready at {base}. Client credentials are in {client_file}.")


if __name__ == "__main__":
    main()
