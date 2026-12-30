# 架构与本机数据

## 进程与调用关系

Rein 是面向本机项目的多 Agent 协作与工作流系统。`reind` 是唯一的后台服务进程，统一管理会话、执行状态、业务工作流及本机数据。`rein` CLI 与内嵌 Web Console 是它的两个交互入口；外部 Agent 是可独立安装、注册的 ACP 执行进程。

```mermaid
flowchart TD
  subgraph Entry[交互层]
    CLI[rein CLI]
    UI[Web Console]
  end
  subgraph Daemon[reind 本机服务]
    API[HTTP API / SSE / Agent 业务授权]
    WF[Workflow · Spec / Todo / 群聊 / 角色]
    Local[LocalRuntime · Session / Run / 恢复 / 审批]
    Inbox[Session Inbox · Queue / Steer / Notify]
    Dispatcher[Inbox Dispatcher · watch / 定期扫描]
    Recovery[恢复与投递一致性检查]
    Scheduler[ExecutionManager · 容量 / 目录锁]
    Runtime[AcpRuntime · 生命周期 / 配置 / 事件]
    Pool[SessionPool / ProbePool · 进程与连接]
    SDK[官方 ACP SDK · v2 / v1]
    Store[LocalStore / SQLite]
    Context[Context Builder / Checkpoint / Handoff]
    Memory[OpenViking 集成]
    API --> Requests[请求去重与回执]
    Requests --> Store
    WF --> Decision[群聊规则与可选 System One 决策]
    WF --> Coordination[委派与异步跟进]
    WF --> Memory
    API --> WF
    API --> Local
    WF --> Local
    Local <--> Inbox
    Inbox --> Dispatcher
    Dispatcher --> Local
    Recovery --> Inbox
    Recovery --> Store
    Runtime -.状态变化.-> Dispatcher
    Local --> Scheduler
    Local --> Runtime
    Local --> Context
    Runtime --> Pool
    Pool --> SDK
    WF --> Store
    Inbox --> Store
    Local --> Store
    Local --> Memory
  end
  CLI -->|回环 HTTP| API
  UI <-->|同源 HTTP / SSE| API
  SDK <-->|ACP stdio| Agents[外部 ACP Agent · Codex / Pi / OpenCode / Gemini 等]
  Agents -->|按轮授权的 Rein CLI| API
  Context --> Files[REIND_HOME 下的 Spec / Handoff 等文件]
  WF --> Files
  Agents --> Workspace[项目工作目录]
  Memory <--> OV[可选 OpenViking 服务]
```

### 启动与关闭

[`reind`](../src/bin/reind.rs) 调用 [daemon](../src/daemon.rs)，按数据目录持有 `daemon.lock`。启动时打开 SQLite 并补齐表结构，依次初始化 `LocalRuntime` 和 `Workflow`，绑定回环 HTTP 地址。Todo、Spec 和群聊各有后台循环。服务写入 `daemon-http.json` 后启动 Inbox 派发器。收到停止请求、SIGTERM 或 SIGINT 后，服务通知各循环退出，关闭运行时和 HTTP 服务，移除端点文件并释放锁。

### 入口与授权

- [CLI](../src/bin/rein.rs) 通过 [HTTP 客户端](../src/lib.rs) 读取端点，[http_cli](../src/http_cli.rs) 映射资源路由和 CLI 回执。[Console](../console/src) 由 [Axum 服务](../src/web.rs) 提供静态资源、同源 API 和 SSE。
- 无 Agent 凭证的本机请求按用户身份处理。Rein 启动的 Agent 通过令牌文件获取当前轮次的 Bearer 令牌。[业务授权](../src/agent_access.rs) 校验运行状态、角色和资源范围。工具审批由执行策略处理。进程的文件访问能力取决于操作系统和 Agent。
- [平台命令](../src/platform.rs) 连接资源操作、会话控制与诊断。[异步协调](../src/workflow/coordination.rs) 保存 Agent 发起的 Spec 启动请求和任务委派，跟踪阻塞、完成及重试。[群聊路由](group-routing.md) 处理成员、协调者、任务会话和讨论，必要时调用可选的 [System One](../src/decision.rs)。

## 核心对象与状态归属

| 对象 | 生命周期和用途 |
| --- | --- |
| Agent | 可注册的 ACP 启动配置、权限、能力与账户范围，一个 Agent 可以承担不同业务角色 |
| Project / Requirement | 项目的工作目录与说明，需求提供 Spec、Todo 和群聊的协作范围 |
| Spec / Revision | 从需求、设计、任务到验证与完成的阶段状态；Revision 固化执行依据 |
| Todo / Task | 一个 Coding 或 Review 业务任务，可独立属于需求，也可关联 Spec；重试保留历史 |
| Rein Session | 逻辑对话及关联历史，绑定 Agent 和工作上下文；ACP Session ID 可随连接恢复情况变化 |
| Run / Attempt / Turn | Run 是执行请求，Attempt 记录执行尝试，Turn 是前台执行周期；v2 一轮可接受多条消息，也支持 Agent 自主执行 |
| Inbox Message / Delivery | 独立编号的输入或通知，与实际 Run、Attempt、Turn 及协议消息 ID 关联，保存投递状态及配置快照 |
| Receipt / Handoff | Coding 或 Review 的业务结果与证据、交接文件，由服务端验证并关联任务执行记录 |
| Checkpoint | Rein 保存的阶段性上下文，供恢复或跨 Agent 接力使用 |

Spec 中的 `phase`、Todo 的 `status`/`result`、Run 的 `state`、Session 的前后台状态和 Inbox 的投递状态各有自己的含义。一次 Review 执行可以正常结束并提交业务 `outcome=failed`，由 Workflow 发起返修；一个 v2 Prompt 获得 `messageId` 只代表消息已经插入。Console 和 CLI 从这些记录组合展示进度。

## 核心执行脉络

### 普通会话与消息

空闲会话可直接创建 Run。运行中的会话可通过 Inbox 追加输入。客户端断线时，先用原标识查询服务端记录，再决定是否重试。三种提交路径分别记录受理状态。

| 提交路径 | 重试标识与查询接口 | 持久化依据 |
| --- | --- | --- |
| 直接发送、分叉、Spec 等本机请求 | `request_id` · `GET /api/run-requests/{id}` | `direct_requests` 绑定范围与请求摘要，结合 `local_runs` 返回原执行。删除会话后保留已受理记录 |
| 需求群聊 | `request_id` · `GET /api/requirements/{id}/chat/requests/{key}` | `group_messages`、派发记录和 `group_user_discards` |
| Session Inbox | `idempotency_key` · `GET /api/sessions/{id}/inbox/intent/{key}` | `acp_inbox_messages`、`acp_message_deliveries` 和 `acp_discarded_user_intents` |

[请求处理器](../src/web/requests.rs) 对同一直接请求串行处理，目标或内容冲突会被拒绝。已受理的执行需要单独停止。再次发送相同文字作为新消息时应生成新标识。

- **Queue** 按 FIFO 持久化等待，当前前台空闲且满足投递约束时派发。
- **Steer** 在已经验证支持 v2 的活跃连接中追加消息，关联当前实际执行周期。
- **Notify** 作为待主动读取的通知保存，不触发自动执行。
- **Stop** 取消执行并暂停自动派发，保留待发消息；明确恢复或处理不确定投递后才继续。

### 派发、并发隔离与恢复

Workflow 恢复且 HTTP 端点就绪后，daemon 启动 Inbox Dispatcher，在启动、watch 版本变化及每秒补偿扫描时检查 SQLite。关闭服务时 daemon 等待派发循环退出。TaskRun 由 Workflow 检查 Receipt、Attempt 和任务状态后使用相同的事务准入与 FIFO 领取函数。两条路径均要求前台 Idle、Replay 结束、会话未暂停、无 Delivering 或 Uncertain 消息。TaskRun 还等待上一个 Run 的内存控制记录移除后再结算。

```mermaid
flowchart TD
  A[入队 / Run 结束 / 自主 Turn Idle / Resume] --> W[watch 通知]
  B[daemon 启动 / 每秒扫描] --> D[普通 Inbox Dispatcher]
  W --> D
  W --> T[Workflow Task Tick]
  T --> P{Receipt / Attempt / 任务状态}
  P -->|允许继续| G
  D --> G{统一事务准入}
  G -->|Idle 且无未决投递| C[FIFO 领取]
  G -->|暂时阻塞| H[等待状态变化]
  C --> R[创建 Run 与 Delivery 的事务]
  R --> E[ExecutionManager / AcpRuntime]
  E --> F[Run 与 Queue 终态同一事务]
  F --> W
  R -->|启动失败| Q[事务重新排队并暂停]
```

Steer 在 Workflow 锁内校验授权与任务范围，确认活动 Turn 后在一个 SQLite 事务内预留 Message 与 Delivery。释放锁后等待 ACP 回执，Worker generation 校验确保请求只进入原执行周期。HTTP 请求断开后后台投递仍完成持久化。明确的协议回执记录 Accepted，无法确认的请求进入 Uncertain 并暂停派发。

Run Control 的指导命令仍绑定当前 Run，保留 `instruction_id`、Interrupt 和命令回执语义。当前 Run 的内部指导先完成，再领取下一条 Session Queue。普通与任务会话的后续 Inbox 派发使用同一准入规则。

任务会话通过 `local_sessions.task_id` 持久化归属。历史会话可从 Inbox、用量或收据追溯归属。重试后旧会话拒绝新投递。若追加 Run 已提交但 Workflow 快照写入中断，下一次 Tick 按同一 Session、任务和 Attempt 的 Delivery 找回最新 Run，再核对收据。删除会话时同步清理消息、投递和会话状态。

v2 Worker 在复用连接时等待自主 Turn 回到 Idle，再分配新 Run 的授权令牌。配置 RPC 结束后、发出 Prompt 前再次核对前台状态与回放边界。

恢复先执行进程 Ledger 回收，再将遗留的非 Idle 前台状态转换为 Idle 并暂停自动派发，等待用户确认。已持久化终态的 Run 可据此修复旧投递记录。Run 和 Attempt 同时处于 queued 的容量等待消息退回队列，原投递记为 cancelled，会话暂停等待 Resume。其余未确认的在途投递进入 Uncertain，用户确认或丢弃后显式 Resume。运行中每秒检查遗留的终态投递，并将超过 60 秒且无有效 Delivery 的领取记录标记为 Uncertain。Queue 的领取、启动失败回滚及 Run 结算均使用事务。

### Spec 与跨 Agent 协作

```mermaid
flowchart TD
  A[主 Agent：需求 / 设计 / 任务规划] --> B[用户确认 · 固定 Spec Revision]
  B --> C[Coding Todo · 逐项执行]
  C --> D[有效业务收据与 Handoff]
  D --> E[用户或获授权的主 Agent 提交验证]
  E --> F[Review Todo · 每项验收标准]
  F --> G{本轮验收结果}
  G -->|失败| H[关联责任 Coding 任务或新增修复任务]
  H --> I[读取 Review Handoff · Coding 返修]
  I -->|新一轮逐项复验| F
  G -->|全部通过| J[ready_complete]
  J -->|用户确认完成| K[complete]
```

主 Agent 负责规划和协调，Coding 实现与返修，Review 独立验证。Agent 使用 `rein` 业务命令提交结果；服务端校验角色、任务、运行令牌，持久化报告与 Handoff。Workflow 根据有效收据与消息投递状态结算 Todo，按验收条目与 round 推进 Spec。第一轮失败后第二轮会重新检查全部验收条目；连续自动返修超过流程配置的限制时暂停等待人工处理。任务关联的 Revision 及历史 Review 记录保留。直接 Todo 可以独立执行，不需要 Spec。

### 会话与进程

- ACP 是唯一执行协议。官方 `agent-client-protocol` Rust SDK 5.9.0 优先协商 v2，按 Agent 返回版本选择 v1 或 v2。仅协议协商触发降级；SDK 重新调用传输工厂时先回收旧进程组，再在原容量名额内启动替代进程。
- 单个活跃 Session 独享进程，默认空闲 TTL 1800 秒（30 分钟），可通过 Agent 的 `timeouts.idle_ttl_seconds` 覆盖；进程池满时可以提前回收空闲进程。全局 `[runtime].max_processes` 默认 100，`max_probe_processes` 默认 2，均须为正整数。会话进程按需启动，运行中与空闲保活的进程共享容量。Probe 与业务执行独立限流，同配置、目录及授权范围合并探测。待执行请求按可运行顺序等待容量和目录锁，可取消等待。
- v2 使用 `session/prompt` 的 `messageId` 确认消息插入，以 `state_update` 的 idle 和停止原因判定前台结束；后台状态独立跟踪，非空快照阻止普通回收。v1 串行执行 Prompt，使用最终响应停止原因，不提供独立插入回执。
- 优先复用 Live Session，v2 支持 `session/resume` 和回放边界 `ReplayComplete`，v1 按能力 `session/resume` / `session/load`。缺失会话或恢复能力时通过本地历史、Checkpoint、Handoff 和 Spec Revision 重建上下文。工作区检查由 Agent 执行，Rein 不调用 Git 或扫描工作区生成快照。
- [本机调度器](../src/execution/mod.rs) 对主工作目录及附加目录统一使用独占锁，包括只读策略。重叠路径会阻塞其他会话。Review 允许按 Agent 策略进行验证、生成报告，Coding 负责修复；服务端按任务范围、角色和有效令牌校验业务提交。
- SQLite 使用 WAL（`synchronous=NORMAL`、4 连接池）。流式 Text/Reasoning 增量在 120ms（上限 32 KiB）窗口内合并落库。任务通过 `rein todo result submit` / `rein todo review submit` 持久化收据；协议结束和消息确认不单独决定业务结算。
- 流式文本保留 ACP 提供的消息 ID（包括 v2 到统一事件的转换）。没有消息 ID 的 v1 流按连续文本、思考和工具操作的边界分段。Console 将结束前的最终回复与执行过程分别展示，并可从旧记录的流式增量恢复被合并的回复。
- 工具调用保留 ACP 的参数、内容及结果。对于 Pi 等通过已识别终端扩展发送的 Agent 自管终端，Runtime 根据工具调用及终端 ID 归并命令标题、输出增量和退出码；展示字段独立于业务权限校验。历史事件缺少参数或结果时，Console 显示未上报状态。

额度通过 ACP 的 quota 能力读取，按账户授权范围隔离。上下文占用与轮次 Token 独立，数据缺失显示未知。Session 累计费用保留币种，用量按 Turn 记录。

### Console 实时更新

`LocalRuntime` 与 `Workflow` 通过 `tokio::sync::watch` 唤醒调度循环、等待命令和 SSE 推送。Console 根据版本和事件序号合并更新，发现缺口时按 Run 补读，重连后同步历史和 Inbox。[展示层](../src/acp/presentation.rs) 统一能力、错误和文件变更。会话的 `available_actions` 显示当前可执行的操作，提交时服务端再次校验。

## 数据布局

默认目录为 `~/.reind-acp`，可通过 `REIND_HOME` 修改。所有本机命令使用同一状态目录，`REIN_HOME` 为兼容别名。

```text
~/.reind-acp/
  config.toml      全局 Runtime 配置（可选）
  agent-type-defaults.json  新会话使用的类型默认配置
  decision.json    可选的群聊决策配置
  memory.json      可选的 OpenViking 连接配置
  agents/          通用 ACP Agent JSON 配置
  projects/        项目及所属需求的 JSON 配置
  skills/          Rein 内置的 rein-platform / rein-spec Skill
  specs/           Spec Markdown、规划状态、已应用的文档版本及交接产物
  tasks/           直接 Todo 的交接产物
  workspaces/      托管工作区：独立私聊默认在 workspaces/<agent>/，未配目录的项目默认在 workspaces/projects/<project-id>/
  reind.sqlite     会话、执行事件、ACP 能力/配置/Attempt/Turn/Inbox/Checkpoint、额度与用量、工作流和审计
  daemon.lock      保证同一个数据目录只运行一个 reind
  daemon-http.json 运行实例的回环地址和进程 ID
  daemon.log       后台守护进程日志（超过 10 MiB 时自动轮转为 daemon.log.1）
```

## 持久化分工

[LocalStore](../src/store.rs) 在打开数据库时执行[建表脚本](../migrations)和兼容升级。备份时先停止服务，保存整个数据目录。外部项目目录需单独备份。[OpenViking 记忆](memory.md)由外部服务管理。

| 数据 | 权威位置 |
| --- | --- |
| Agent 注册、项目与需求配置 | `agents/*.json`、`projects/*.json` |
| Spec 文档、已应用 Revision、交接文件 | `specs/<spec.directory>/`（包括 `revisions/`），直接 Todo 的交接文件在 `tasks/<task.directory>/` |
| Session、Run、事件、群聊与协作关系 | `local_*`、`group_*` 等 SQLite 表 |
| Spec、Todo、审批及业务进度 | `workflow_*` 表；报告另存 `acp_task_reports` |
| ACP 会话状态、配置、Attempt、Turn、Checkpoint | `acp_session_state`、`acp_session_config`、`acp_attempts`、`acp_turns`、`acp_checkpoints` |
| 持久消息与实际投递 | `acp_inbox_messages`、`acp_message_deliveries` |
| 能力、额度、上下文及用量 | `acp_agent_capabilities`、`acp_agent_quota`、`acp_session_context`、`acp_turn_usage` |
| Live Session、当前控制句柄、执行许可 | daemon 内存，由持久状态、进程管理及恢复逻辑协调 |
| 实际源码、测试与工作区产物 | 项目指定工作目录，由 Agent 操作 |
