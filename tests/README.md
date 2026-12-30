# Rein 测试

从仓库根目录执行 `cargo test --locked`。默认测试使用本机模拟 Agent，无需模型账号。Rust 单元测试、集成测试和模拟 Agent 共用根目录的 [Cargo.toml](../Cargo.toml) 和 [Cargo.lock](../Cargo.lock)。

## 选择测试入口

| 测试范围 | 命令 |
| --- | --- |
| Rust 模块内部逻辑 | `cargo test --locked --lib` |
| ACP 握手、配置、事件、权限、取消与恢复 | `cargo test --locked --test acp_client` |
| CLI、守护进程、HTTP、持久化及业务工作流 | `cargo test --locked --test cli` |
| 单独验证超时后回收子进程 | `cargo test --locked --test cli turn_timeout_terminates` |
| 验收工具自身的配置、跳过和审批逻辑 | `python3 -B -m unittest discover -s scripts/acceptance -v` |

[客户端测试](acp_client.rs)直接调用 Rein 的 ACP 客户端。检查协议事件时使用这一层，可以断言配置不兼容或会话无法恢复时没有发送 Prompt。

[CLI 集成测试](cli.rs)通过临时数据目录和独立回环端口启动 `reind`。检查跨轮次状态、重启恢复、进程清理或业务结果时使用这一层。例如，客户端关心协议流里的分片，CLI 关心持久化的完整回复及重放是否产生重复消息。

## 模拟 Agent

[模拟程序](fixtures/fake-acp-agent.rs)默认使用 ACP v1，设置 `REIN_FAKE_ACP_VERSION=2` 时进入 [v2 实现](fixtures/v2_agent.rs)。两者共用 [工作流模拟逻辑](fixtures/workflow.rs)。需要检查调用顺序时，可在测试的子进程环境中设置 `REIN_FAKE_TRACE`，指向独立的 JSONL 文件。

模拟程序是 Cargo 的 `example` 目标。完整的 `cargo test` 会构建它，普通 `cargo build --bins` 和 `cargo install --path .` 只构建或安装产品命令。单独运行集成测试时，[测试辅助模块](support/mod.rs)会在程序缺失时补建。修改模拟程序后，若只运行单个测试或 Console 测试，先显式构建。

```sh
cargo build --locked --bins --example fake-acp-agent
(cd console && npx playwright install chromium && npm run test:e2e)
```

[Console 测试服务](../console/scripts/test-server.mjs)使用默认的 `target/debug/reind` 和 `target/debug/examples/fake-acp-agent`，端口为 18920。真实模型验收需另外运行，具体配置和费用提示见[开发说明](../docs/development.md#真实-agent-验收)。
