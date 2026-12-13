# 单机 Console 集成

当前 `local` 分支由 reind 提供 Console 和 API，不再经过 Hub。启动见 [README](../README.md)，开发步骤见 [开发与验证](development.md)，模块和数据存储见 [架构](architecture.md)。

- CLI 通过 Unix socket 管理 daemon、Agent 和业务对象。
- Console 经同源 HTTP 发起执行、审批、取消及项目保存；SSE 提供事件更新。
- Agent 配置每次从 `.reind/agents/*.json` 读取，项目保存在 `.reind/projects/`。
- SQLite 保存对话、事件、执行恢复数据和工作流状态。
- 原生 Pi/Codex 由 reind 内嵌的 a2alinker 库启动。

`cargo test` 验证完整 daemon 和原生执行闭环；`console` 中的 Playwright 测试验证真实 reind 页面及桌面/移动端布局。原 Hub 集成留在 main 分支。
