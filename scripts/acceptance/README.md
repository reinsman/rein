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

C verifies the deliberately failing calculator draft, failed review, same-task repair, unique per-criterion Review results, real Handoff files and CLI contents, and final Spec completion. A/B checks capabilities, real same-session model A/B switching and restart, model attribution, and OpenCode execution. Configure `CODEX_MODEL_A`, `CODEX_MODEL_B`, `PI_MODEL_A`, `PI_MODEL_B` for available models. A/B also accepts `GEMINI_ACP_BIN` and `OPENCODE_ACP_BIN` (the latter is an npx executable for `opencode-ai@1.19.6 acp`). If `GEMINI_API_KEY` is missing, A/B reports Gemini as blocked and exits 2 after available assertions pass. An assertion or execution failure exits 1. A complete pass exits 0.

The Inbox regression runs real Codex Steer with a queued follow-up and Pi v1 rejection, Notify, Stop and resume. It verifies the actual recorded v2 insertion receipt, distinct queue Run and linked delivery, and that v1 preserves the queued message until resumed. It uses the same isolated harness and configuration as A/B.
