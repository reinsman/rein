# Phase 8.7 production acceptance

These scripts call the current production `rein` CLI and `reind` daemon, with real ACP agents. They need existing agent authentication and can consume account quota. Each invocation uses a new temporary Rein home, project directory and loopback port. The scripts stop their own daemon and remove their temporary data. Capture stdout and the exit code to retain acceptance evidence. The failure path reports workflow progress and the relative Handoff inventory without copying database contents or agent logs.

Build the current candidate first, including embedded Console assets:

```bash
(cd console && npm ci --no-audit --no-fund && npm run build)
cargo +1.89.0 build --locked --bins
```

Set `CODEX_ACP_BIN` and `PI_ACP_BIN` to the installed ACP entry points (absolute paths recommended), and `ACP_NODE_BIN_DIR` to the compatible Node binary directory. `REIN_BIN_DIR` defaults to this checkout's `target/debug`. Pi uses the existing `YICLOUD_API_KEY` environment configuration. The scripts allow the existing proxy environment through ACP agent registration. Do not put credentials in arguments or commit them.

```bash
python3 scripts/acceptance/phase87_c.py
python3 scripts/acceptance/phase87_ab.py
PYTHONDONTWRITEBYTECODE=1 python3 scripts/acceptance/phase852_inbox.py
```

C checks the planning Agent’s acceptance criteria, freezes the deterministic fixture, starts the first review manually, restarts the isolated daemon with automatic pickup disabled after the failed receipt and before repair, and verifies the deliberately failing calculator draft, failed review, same-task repair, unique per-criterion Review results, real Handoff files and CLI contents, and final Spec completion. A/B checks capabilities, real same-session model A/B switching and restart, model attribution, and OpenCode execution. Configure `CODEX_MODEL_A`, `CODEX_MODEL_B`, `PI_MODEL_A`, `PI_MODEL_B` for available models.

Only installed executable paths or names on PATH are used. Set `AGY_ACP_BIN`, `GEMINI_ACP_BIN` or `OPENCODE_ACP_BIN` to the actual binaries if needed. The scripts supply `acp` to agy and OpenCode and `--acp` to Gemini. No package runner is required. A/B can use an isolated Pi model catalog via `PI_CODING_AGENT_DIR`. Configure two distinct models supported by both the adapter and the provider.

Missing executables produce SKIP. C needs both adapters. Exit 0 means that the checks which ran succeeded. Record skips separately. A failed probe, missing authorization or failed assertion for an installed agent is a failure. C only selects an explicit `allow_once` option in its temporary workspace. Checking the Run directory does not provide filesystem isolation. Use a disposable environment for untrusted agents.

The Inbox regression checks v2 Steer and the insertion receipt, a distinct queued Run, v1 Steer rejection and Notify, and Stop followed by queue recovery on both transports.

Run the credential-free acceptance harness tests with `python3 -B -m unittest discover -s scripts/acceptance -v`.
