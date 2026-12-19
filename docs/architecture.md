# 架构与本机数据

`reind` 是本机服务进程，提供内嵌 Console、ACP Agent 执行和工作流调度。浏览器通过 loopback HTTP 访问 Console，CLI 也通过回环 HTTP 调用资源接口。CLI 表示层保留原有回执、过滤和游标，浏览器继续使用 Console 的响应结构。两类请求使用相同的监听地址与业务状态。

```mermaid
flowchart LR
  Human[本机 CLI] -->|回环 HTTP| Reind[reind]
  Browser[浏览器 Console] -->|同源 HTTP 和 SSE| Reind
  Agent[任意 ACP Agent] -->|回环 HTTP 与按轮令牌| Reind
  Reind -->|ACP v1 stdio| Agent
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
| [`src/context`](../src/context) | Checkpoint、会话历史截取与 Git/非 Git 工作区快照 |
| [`src/execution`](../src/execution) | 内部业务执行事件定义与工作目录读写锁 |
| [`src/web.rs`](../src/web.rs) 和 [`console/src`](../console/src) | 同源 HTTP、SSE、内嵌 Console 和浏览器交互 |
| [`src/local.rs`](../src/local.rs) 和 [`src/agents`](../src/agents) | 通用 ACP Agent 注册、能力探测、会话与恢复、审批及事件 |
| [`src/workflow`](../src/workflow) | Spec 阶段、计划修订、需求群聊、Todo 调度、验收和返修 |
| [`src/store.rs`](../src/store.rs) 和 [`migrations`](../migrations) | SQLite 初始化、ACP 会话/配置/Attempt/Turn/Checkpoint 与工作流状态 |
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
  reind.sqlite     会话、执行事件、ACP 能力/配置/Attempt/Turn/队列/Checkpoint、工作流与审计
  daemon.lock      保证同一个数据目录只运行一个 reind
  daemon-http.json 运行实例的回环地址和进程 ID
  daemon.log       后台守护进程日志（超过 10 MiB 时自动轮转为 daemon.log.1）
```

## 会话生命周期与恢复

- ACP v1 是唯一执行协议，直接接入官方 `agent-client-protocol` Rust SDK 5.9.0，通过 `ByteStreams` 与受控子进程 stdio 通信，Unix 独立进程组负责取消与超时回收（直接子进程退出后立即清理进程组）。
- 单个活跃 ACP Session 独享进程，默认空闲保活 TTL 300 秒、并发容量 4；授权或配置变化时重新建立执行环境。关闭前优先调用协商支持的 `session/close`。
- 恢复顺序为：Live Session → 协商支持的 `session/resume` → `session/load`（隔离历史回放）→ Context Rebuild（从 Rein 本地历史、Checkpoint 与当前工作区快照重建）。仅会话不存在或能力缺失触发重建，认证/权限/网络错误明确报告。
- 工作目录锁区分共享读（`ReadOnly` Agent、`Review` 验收与 `Spec` 规划对话可并发）与独占写（`Coding` 等写入执行与重叠目录互斥）。
- SQLite 使用 WAL 模式（`synchronous=NORMAL`、4 连接池及活跃运行部分索引）。流式 `Text` / `Reasoning` 增量在 120ms（上限 32 KiB）窗口内合并落库；Token Usage 可选，缺失时显示未知。
- 任务结果与 Handoff 统一通过 `rein todo result submit` / `rein todo review submit` 提交并写入 `acp_task_reports` 收据表，数据库收据决定任务完成状态。
