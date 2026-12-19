# Phase 1 ACP protocol experiments

Independent crate for validating the official Rust SDK before integrating it into Rein. SDK 5.9.0, ACP v1, Tokio multithread. The fake is deterministic and requires no model credentials.

From the repository root:

```sh
cargo test --locked --manifest-path experiments/acp/Cargo.toml
cargo build --locked --manifest-path experiments/acp/Cargo.toml
experiments/acp/target/debug/probe "hello" experiments/acp/target/debug/fake-acp-agent
REIN_ACP_PROBE_CONFIG=model=small experiments/acp/target/debug/probe "hello" experiments/acp/target/debug/fake-acp-agent
```

Real Codex ACP (requires existing authentication):

```sh
experiments/acp/target/debug/probe "Reply with exactly ACP_OK. Do not use tools." npm exec --yes --package=@agentclientprotocol/codex-acp@2.16.1 -- codex-acp
```

`REIN_ACP_PROBE_CONFIG` accepts comma-separated select option IDs and values. `REIN_ACP_PROBE_CANCEL_MS` optionally sends cancel during the prompt. The prototype rejects permission requests and has an overall 120-second timeout. It emits diagnostic protocol records to stdout and should be run with a disposable session and without sensitive prompts. It does not yet implement production authorization or process supervision.

See [the roadmap](../../docs/acp-roadmap.md) for the remaining verification tasks.

`REIN_ACP_PROBE_RESTORE=load:ID` and `resume:ID` restore an existing ACP session when supported. The probe calls negotiated session/close before exiting. `REIN_ACP_PROBE_FOLLOW_UP` sends another prompt in the same session. `REIN_ACP_PROBE_TIMEOUT_MS` overrides the overall diagnostic timeout.
