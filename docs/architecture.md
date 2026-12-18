# 架构与本机数据

`reind` 是本机服务进程，提供内嵌 Console、Agent 执行和工作流调度。浏览器通过 loopback HTTP 访问 Console，CLI 也通过回环 HTTP 调用资源接口。CLI 表示层保留原有回执、过滤和游标，浏览器继续使用 Console 的响应结构。两类请求使用相同的监听地址与业务状态。

```mermaid
flowchart LR
  Human[本机 CLI] -->|回环 HTTP| Reind[reind]
  Browser[浏览器 Console] -->|同源 HTTP 和 SSE| Reind
  Agent[Pi / Codex] -->|回环 HTTP 与按轮令牌| Reind
  Reind -->|原生协议| Agent
  Reind --> DB[(SQLite)]
  Reind --> Files[项目和 Agent 配置及 Spec 产物]
  Reind --> Memory[可选 OpenViking]
```

## 模块

| 模块 | 职责 |
| --- | --- |
| [`src/bin/rein.rs`](../src/bin/rein.rs)、[`src/lib.rs`](../src/lib.rs) 和 [`src/daemon.rs`](../src/daemon.rs) | CLI 参数、HTTP 客户端和服务生命周期 |
| [`src/http_cli.rs`](../src/http_cli.rs) | CLI 操作到 HTTP 资源的映射、回执封装与执行入口 |
| [`src/agent_access.rs`](../src/agent_access.rs) | 按轮识别角色和资源范围，校验 Agent HTTP 请求 |
| [`src/web.rs`](../src/web.rs) 和 [`console/src`](../console/src) | 同源 HTTP、SSE、内嵌 Console 和浏览器交互 |
| [`src/local.rs`](../src/local.rs)、[`src/agents`](../src/agents) 和 [`src/execution`](../src/execution) | Agent 配置、会话与续接、Pi / Codex 原生执行、审批及事件 |
| [`src/workflow`](../src/workflow) | Spec 阶段、计划修订、需求群聊、Todo 调度、验收和返修 |
| [`src/store.rs`](../src/store.rs) 和 [`migrations`](../migrations) | SQLite 初始化、会话、事件和工作流状态 |
| [`src/openviking.rs`](../src/openviking.rs) 和 [`src/agents/memory.rs`](../src/agents/memory.rs) | OpenViking 连接、召回、同步和记忆操作 |

## 本机访问与实时更新

reind 只监听回环地址。无 Agent 凭证的请求按本机用户处理。Rein 启动的 Agent 使用当前轮次的 Bearer 令牌，服务端检查运行状态、角色和目标资源。令牌在该轮结束、取消或服务重启后失效。进程对文件和网络的访问由操作系统和原生 Agent 运行环境控制。

Console 通过全局 SSE 接收侧栏资源摘要。打开 Spec 或需求群聊时，浏览器再订阅对应资源的 SSE。`LocalRuntime` 与 `Workflow` 在状态写入后通过内存 `tokio::sync::watch` 通道即时唤醒后台工作流协程、`todo wait` / `run wait` 以及各路 SSE 推送（辅以低频兜底检查文件外部修改）；只有收到初始版本或版本变化后，浏览器才读取相应正文或消息，详情见 [Console 集成](console-integration.md)。

## 数据布局

默认目录为 `~/.reind`，可通过 `REIND_HOME` 修改。所有本机命令使用同一状态目录。

```text
~/.reind/
  agents/          Agent 配置、原生共享配置
  projects/        项目及所属需求的 JSON 配置
  skills/          Rein 管理的 Skill
  specs/           Spec Markdown、规划状态、已应用的文档版本及交接产物
  tasks/           直接 Todo 的交接产物
  reind.sqlite     会话、执行事件、命令回执、Spec 状态、Todo 和 Agent 操作审计
  daemon.lock      保证同一个数据目录只运行一个 reind
  daemon-http.json 运行实例的回环地址和进程 ID
  daemon.log       后台守护进程日志（超过 10 MiB 时自动轮转为 daemon.log.1）
```

Spec 的正文和审批草稿以文件保存。SQLite 中的正规化工作流表（`workflow_settings`、`workflow_specs`、`workflow_tasks`、`workflow_conversations`、`workflow_messages`，启动时自动从旧版单行 `workflow_state` 无损迁移）按行增量保存已应用的计划、阶段、按文档版本记录的审批、队列和结果。Rein 校验交接物与进程状态，再将任务进度同步到 Markdown。Spec 和需求 Todo 使用同一份任务记录。具体流转见 [Spec 与 Todo](spec-workflow.md)。

Pi 和 Codex 通过 `a2alinker::native` 按需启动，内部执行协议与事件定义内聚在 [`src/execution/proto.rs`](../src/execution/proto.rs)。全局最多四个原生执行；工作目录锁区分共享读（`ReadOnly` Agent、`Review` 验收与 `Spec` 规划对话可并发）与独占写（`Coding` 等写入执行与重叠目录互斥）。流式 `Text` / `Reasoning` 增量在 120ms（上限 32 KiB）窗口内合并落库并汇总 `LocalRun.usage` Token 统计；SQLite 使用 WAL 模式（`synchronous=NORMAL`、4 连接池及活跃运行部分索引）降低写入争用。会话引用和历史跨重启保存。关闭服务时会取消活动执行，异常中断的任务须显式重试。
