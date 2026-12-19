# 架构与本机数据

`reind` 是本机服务进程，提供内嵌 Console、ACP Agent 执行和工作流调度。浏览器通过 loopback HTTP 访问 Console，CLI 也通过回环 HTTP 调用资源接口。CLI 表示层保留原有回执、过滤和游标，浏览器继续使用 Console 的响应结构。两类请求使用相同的监听地址与业务状态。

```mermaid
flowchart LR
  Human[本机 CLI] -->|回环 HTTP| Reind[reind]
  Browser[浏览器 Console] -->|同源 HTTP 和 SSE| Reind
  Agent[任意 ACP Agent] -->|回环 HTTP 与按轮令牌| Reind
  Reind -->|ACP v2/v1 stdio| Agent
  Reind --> DB[(SQLite)]
  Reind --> Files[项目与 Agent 配置及 Spec 产物]
  Reind --> Memory[可选 OpenViking]
```

## 模块

| 模块 | 职责 |
| --- | --- |
| [`src/bin/rein.rs`](../src/bin/rein.rs)、[`src/lib.rs`](../src/lib.rs) 和 [`src/daemon.rs`](../src/daemon.rs) | CLI 参数、HTTP 客户端和服务生命周期 |
| [`src/http_cli.rs`](../src/http_cli.rs) | CLI 操作到 HTTP 资源的映射、回执封装与执行入口 |
| [`src/agent_access.rs`](../src/agent_access.rs) | 按轮识别角色和资源范围，校验 Agent HTTP 请求 |
| [`src/acp`](../src/acp) | 官方 ACP Rust SDK（`5.9.0`）客户端、进程组管理、会话池与动态配置覆盖 |
| [`src/context`](../src/context) | Checkpoint、会话历史截取与接力上下文 |
| [`src/execution`](../src/execution) | 内部业务执行事件定义与工作目录读写锁与全局执行调度 |
| [`src/web.rs`](../src/web.rs) 和 [`console/src`](../console/src) | 同源 HTTP、SSE、内嵌 Console 和浏览器交互 |
| [`src/local.rs`](../src/local.rs) 和 [`src/agents`](../src/agents) | 通用 ACP Agent 注册、能力探测、会话与恢复、审批及事件 |
| [`src/workflow`](../src/workflow) | Spec 阶段、计划修订、需求群聊、Todo 调度、验收和返修 |
| [`src/store.rs`](../src/store.rs) 和 [`migrations`](../migrations) | SQLite 初始化、ACP 会话/Inbox/配置/Attempt/Turn/Checkpoint/额度与用量及工作流状态 |
| [`src/openviking.rs`](../src/openviking.rs) 和 [`src/agents/memory.rs`](../src/agents/memory.rs) | OpenViking 连接、召回、同步和记忆操作 |

## 本机访问与实时更新

reind 只监听回环地址。无 Agent 凭证的请求按本机用户处理。Rein 启动的 Agent 使用原子令牌文件（`0600`）获取当前轮次的 Bearer 令牌，服务端检查运行状态、角色和目标资源；每轮结束、取消或服务重启后旧令牌立即失效。子进程环境默认清空，仅传递基本变量、`env_passthrough` 白名单、显式 `env` 和 `secret_refs`。

Console 通过全局 SSE 接收侧栏资源摘要。打开 Spec 或需求群聊时，浏览器再订阅对应资源的 SSE。`LocalRuntime` 与 `Workflow` 在状态写入后通过内存 `tokio::sync::watch` 通道即时唤醒后台工作流协程、`todo wait` / `run wait` 以及各路 SSE 推送；只有收到初始版本或版本变化后，浏览器才读取相应正文或消息，详情见 [Console 集成](console-integration.md)。

## 数据布局

默认目录为 `~/.reind-acp`（保留原有 `~/.reind` 稳定数据不受影响），可通过 `REIND_HOME` 修改。所有本机命令使用同一状态目录。

```text
~/.reind-acp/
  agents/          通用 ACP Agent JSON 配置
  projects/        项目及所属需求的 JSON 配置
  skills/          Rein 内置的 rein-platform / rein-spec Skill
  specs/           Spec Markdown、规划状态、已应用的文档版本及交接产物
  tasks/           直接 Todo 的交接产物
  workspaces/      未指定目录时的默认 Agent 工作区
  reind.sqlite     会话、执行事件、ACP 能力/配置/Attempt/Turn/Inbox/Checkpoint、额度与用量、工作流和审计
  daemon.lock      保证同一个数据目录只运行一个 reind
  daemon-http.json 运行实例的回环地址和进程 ID
  daemon.log       后台守护进程日志（超过 10 MiB 时自动轮转为 daemon.log.1）
```

## 会话生命周期与恢复

- ACP 是唯一执行协议。官方 `agent-client-protocol` Rust SDK 5.9.0 优先协商 v2，按 Agent 返回版本选择 v1 或 v2。仅协议协商触发降级；SDK 重新调用传输工厂时先回收旧进程组，再在原容量名额内启动替代进程。
- 单个活跃 Session 独享进程，默认空闲 TTL 300 秒。全局 `[runtime].max_processes` 默认 4，`max_probe_processes` 默认 2，均须为正整数。Probe 与业务执行独立限流，同配置、目录及授权范围合并探测。待执行请求按可运行顺序等待容量和目录锁，可取消等待。
- v2 使用 `session/prompt` 的 `messageId` 确认消息插入，以 `state_update` 的 idle 和停止原因判定前台结束；后台状态独立跟踪，非空快照阻止普通回收。v1 串行执行 Prompt，使用最终响应停止原因，不提供独立插入回执。
- 优先复用 Live Session，v2 支持 `session/resume` 和回放边界 `ReplayComplete`，v1 按能力 `session/resume` / `session/load`。缺失会话或恢复能力时通过本地历史、Checkpoint、Handoff 和 Spec Revision 重建上下文。工作区检查由 Agent 执行，Rein 不调用 Git 或扫描工作区生成快照。
- 仅显式 `Permissions::ReadOnly` 使用共享目录锁，其余执行角色使用独占锁。Review 允许按 Agent 策略进行验证、生成报告，Coding 负责修复；服务端按任务范围、角色和有效令牌校验业务提交。
- SQLite 使用 WAL（`synchronous=NORMAL`、4 连接池）。流式 Text/Reasoning 增量在 120ms（上限 32 KiB）窗口内合并落库。任务通过 `rein todo result submit` / `rein todo review submit` 持久化收据；协议结束和消息确认不单独决定业务结算。

## 消息与用量

Session Inbox 持久化 Queue、Steer 和 Notify 消息及配置快照。Queue 在前台空闲、无未决投递时按序执行；Steer 仅在已验证 ACP v2 的活跃连接中追加；Notify 等待主动读取。Stop 单独暂停自动投递，保留未发消息。重启后未确认投递标为 uncertain，需明确确认或丢弃后恢复。任务尝试结算由业务收据和投递状态共同决定，未发消息绑定原尝试。

额度只通过 ACP 声明的 quota 能力读取，按账户授权范围隔离。上下文占用与轮次 Token 独立，数据缺失显示未知。Session 累计费用保留币种，实际轮次用量按 Turn 即时记录，汇总时避免重复计算。详见 [ACP Roadmap](acp-roadmap.md)。
