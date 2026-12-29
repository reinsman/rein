# 架构与本机数据

## 当前架构概览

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

## 分层与职责边界

| 层 | 核心组件 | 负责的状态和决策 |
| --- | --- | --- |
| 交互 | CLI、Console | 参数与界面、用户操作、流式展示、资源查询；两者共享服务端状态 |
| API 与授权 | `web.rs`、`http_cli.rs`、`agent_access.rs` | 资源路由、CLI 回执映射、同源与 Agent 业务权限检查 |
| 业务编排 | `Workflow` | Project / Requirement 下的 Spec、Todo、群聊、角色、计划审批、验收、返修与完成 |
| 会话与消息 | `LocalRuntime`、Session Inbox、Inbox Dispatcher、Context Builder | 逻辑 Session、Run 及历史，消息投递准入、队列扫描、配置快照、审批、恢复与跨 Agent 接力 |
| 执行协调 | `ExecutionManager`、`AcpRuntime` | 执行准入、目录锁、取消、前台与后台生命周期、协议事件的归一化 |
| 协议与进程 | `SessionPool`、`ProbePool`、ACP SDK | Agent 子进程、容量、探测合并、v2/v1 协商、连接保活和回收 |
| 持久化与外部集成 | `LocalStore`、本机文件、OpenViking | 权威记录、文档和配置、可选长期记忆 |

层次是职责划分，实际 Rust 模块通过共享的 `LocalRuntime`、`LocalStore` 和工作流实例协作。daemon 初始化顺序为 SQLite → LocalRuntime → Workflow → HTTP 路由。协议层把不同 Agent 的能力和事件映射为统一执行语义，业务层依据自身规则推进 Spec 与 Todo。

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

```mermaid
sequenceDiagram
  participant User as Console / CLI
  participant API as HTTP / LocalRuntime
  participant Inbox as Session Inbox / SQLite
  participant Dispatcher as Inbox Dispatcher
  participant Runtime as AcpRuntime / 调度
  participant Agent as 外部 ACP Agent
  User->>API: 发送消息和配置
  API->>Inbox: 持久化 Inbox 消息与配置快照
  Inbox->>Dispatcher: watch 唤醒 / 定期扫描
  Dispatcher->>Inbox: 事务准入与 FIFO 领取
  Dispatcher->>API: 建立 Run / Delivery
  API->>Runtime: 校验执行准入
  Runtime->>Agent: 复用、恢复或建立 ACP Session
  Runtime->>Agent: Prompt
  Agent-->>Runtime: 消息回执与执行事件（按协议版本）
  Runtime-->>API: 归一化事件、前后台状态和用量
  API->>Inbox: Run 与 Queue 投递终态事务提交
  API->>Dispatcher: 状态变化唤醒
  API-->>User: HTTP / SSE / 历史记录
```

空闲 Session 可以直接接收新执行请求；已在执行的 Session 使用 Inbox 表达后续操作。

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
  D --> E[用户提交验证]
  E --> F[Review Todo · 每项验收标准]
  F --> G{本轮验收结果}
  G -->|失败| H[关联责任 Coding 任务或新增修复任务]
  H --> I[读取 Review Handoff · Coding 返修]
  I -->|新一轮逐项复验| F
  G -->|全部通过| J[ready_complete]
  J -->|用户确认完成| K[complete]
```

主 Agent 负责规划和协调，Coding 实现与返修，Review 独立验证。Agent 使用 `rein` 业务命令提交结果；服务端校验角色、任务、运行令牌，持久化报告与 Handoff。Workflow 根据有效收据与消息投递状态结算 Todo，按验收条目与 round 推进 Spec。第一轮失败后第二轮会重新检查全部验收条目；连续自动返修超过流程配置的限制时暂停等待人工处理。任务关联的 Revision 及历史 Review 记录保留。直接 Todo 可以独立执行，不需要 Spec。

### 历史与恢复

同一逻辑 Session 尽量使用 Live Session；连接丢失后按协商能力恢复 ACP 会话，缺少可恢复会话时由 Rein 自有历史、Checkpoint、Handoff、已确认的 Spec Revision 构造上下文。Rein 不读取第三方 Agent 私有 Session 文件。跨 Agent 通过业务交接与已保存上下文继续工作。daemon 重启时根据 SQLite 恢复工作流、消息及执行历史，对状态不明确的投递要求确认，对残留进程按进程管理记录回收。

## 模块

| 模块 | 职责 |
| --- | --- |
| [`src/bin/rein.rs`](../src/bin/rein.rs)、[`src/lib.rs`](../src/lib.rs) 和 [`src/daemon.rs`](../src/daemon.rs) | CLI 参数、HTTP 客户端和服务生命周期 |
| [`src/http_cli.rs`](../src/http_cli.rs) | CLI 操作到 HTTP 资源的映射、回执封装与执行入口 |
| [`src/agent_access.rs`](../src/agent_access.rs) | 按轮识别角色和资源范围，校验 Agent HTTP 请求 |
| [`src/acp`](../src/acp) | `client` / `protocol` 负责 SDK 5.9.0 双版本接入与事件映射，`runtime` 负责执行控制，`pool` / `process` / `ledger` 负责会话、探测及进程回收，`config` / `inbox` / `usage` 负责配置、消息与用量 |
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

默认目录为 `~/.reind-acp`（保留原有 `~/.reind` 稳定数据不受影响），可通过 `REIND_HOME` 修改。所有本机命令使用同一状态目录，`REIN_HOME` 为兼容别名。

```text
~/.reind-acp/
  config.toml      全局 Runtime 配置（可选）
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

## 会话生命周期与恢复

- ACP 是唯一执行协议。官方 `agent-client-protocol` Rust SDK 5.9.0 优先协商 v2，按 Agent 返回版本选择 v1 或 v2。仅协议协商触发降级；SDK 重新调用传输工厂时先回收旧进程组，再在原容量名额内启动替代进程。
- 单个活跃 Session 独享进程，默认空闲 TTL 1800 秒（30 分钟），可通过 Agent 的 `timeouts.idle_ttl_seconds` 覆盖；进程池满时可以提前回收空闲进程。全局 `[runtime].max_processes` 默认 100，`max_probe_processes` 默认 2，均须为正整数。会话进程按需启动，运行中与空闲保活的进程共享容量。Probe 与业务执行独立限流，同配置、目录及授权范围合并探测。待执行请求按可运行顺序等待容量和目录锁，可取消等待。
- v2 使用 `session/prompt` 的 `messageId` 确认消息插入，以 `state_update` 的 idle 和停止原因判定前台结束；后台状态独立跟踪，非空快照阻止普通回收。v1 串行执行 Prompt，使用最终响应停止原因，不提供独立插入回执。
- 优先复用 Live Session，v2 支持 `session/resume` 和回放边界 `ReplayComplete`，v1 按能力 `session/resume` / `session/load`。缺失会话或恢复能力时通过本地历史、Checkpoint、Handoff 和 Spec Revision 重建上下文。工作区检查由 Agent 执行，Rein 不调用 Git 或扫描工作区生成快照。
- 仅显式 `Permissions::ReadOnly` 使用共享目录锁，其余执行角色使用独占锁。Review 允许按 Agent 策略进行验证、生成报告，Coding 负责修复；服务端按任务范围、角色和有效令牌校验业务提交。
- SQLite 使用 WAL（`synchronous=NORMAL`、4 连接池）。流式 Text/Reasoning 增量在 120ms（上限 32 KiB）窗口内合并落库。任务通过 `rein todo result submit` / `rein todo review submit` 持久化收据；协议结束和消息确认不单独决定业务结算。
- 流式文本保留 ACP 提供的消息 ID（包括 v2 到统一事件的转换）。没有消息 ID 的 v1 流按连续文本、思考和工具操作的边界分段。Console 将结束前的最终回复与执行过程分别展示，并可从旧记录的流式增量恢复被合并的回复。
- 工具调用保留 ACP 的参数、内容及结果。对于 Pi 等通过已识别终端扩展发送的 Agent 自管终端，Runtime 根据工具调用及终端 ID 归并命令标题、输出增量和退出码；展示字段独立于业务权限校验。历史事件缺少参数或结果时，Console 显示未上报状态。

## 消息与用量

已进入 Session Inbox 的消息由服务端持久化，包括 Queue、Steer 和 Notify 消息及配置快照。Queue 在前台空闲、无未决投递时按序执行；Steer 仅在已验证 ACP v2 的活跃连接中追加；Notify 等待主动读取。停止或失败只暂停有排队或未决投递的会话。服务启动和最后一条消息处理完毕时，自动清除空队列的投递暂停，不改变任务状态。重启后未确认投递标为 uncertain，需明确确认或丢弃后恢复。任务尝试结算由业务收据和投递状态共同决定，未发消息绑定原尝试。

Console 的 Spec 对话使用 [Session Inbox](../console/src/components/sessionInbox.ts)。服务端确认后清除已发送草稿。关闭页面后，工作流根据持久化的目标、阶段与文档版本继续派发。

额度只通过 ACP 声明的 quota 能力读取，按账户授权范围隔离。上下文占用与轮次 Token 独立，数据缺失显示未知。Session 累计费用保留币种，实际轮次用量按 Turn 即时记录，汇总时避免重复计算。

## 相关文档

- [当前路线图与验收条件](roadmap.md)
- [群聊路由与确认](group-routing.md)
- [Agent 注册、配置、权限与额度](agents.md)
- [Spec、Todo、验收与返修](spec-workflow.md)
- [Console 与 API、SSE 集成](console-integration.md)
- [CLI 命令与资源操作](cli.md)
- [开发与测试](development.md)

### ACP 能力与展示接口

ACP v1/v2 的协议协商仍由后端负责。API 在原始协商数据之外返回统一的 `capabilities`，其中尚未探测的协议能力为 `null`，配置选项能力来自标准 `config_options`。Session 状态通过 `available_actions` 描述当前 Steer、停止后台工作和恢复队列投递的可用性。执行请求仍在后端校验当前状态，避免使用过期的 UI 状态。

```mermaid
flowchart TB
    Agent["ACP Adapter (v1 / v2)"] --> Runtime["ACP Runtime / WorkerPool"]
    Runtime --> Store["Run / Event / Inbox"]
    Runtime --> Capability["能力发现与操作可用性"]
    Store --> Normalize["事件、错误与文件变更标准化"]
    Capability --> API["统一 API"]
    Normalize --> API
    API --> Console["Console：展示和交互"]
    Console --> API
```

- `src/acp/presentation.rs` 统一能力视图、错误分类及文件变更行信息。历史工具事件按调用 ID 合并部分更新，原始输入输出仍可供详情展示。
- `src/local.rs` 根据真实连接和持久化会话状态返回操作可用性，Steer 入口复用该判断。恢复请求仍校验未确认的 Delivery。
- 前端使用 `available_actions` 和标准配置选项渲染操作，文件变更展示直接使用后端返回的行号与变更类型。
- 历史兼容在 API 读取边界完成，保留原始事件存储，无需迁移旧会话数据库。


## Console 实时恢复

共享事件流订阅当前会话和 Agent。最近 Run 列表独立分页，活跃 Run、待审批和所选会话最后一轮单独推送。按 Run 版本和事件序号合并，缺口按 Run 补读。重连和重新显示页面时同步历史与 Inbox。派发前和持有启动锁时核对当前执行计划，若存在权限冲突或强制隔离无法满足，重新排队并记录暂停原因。Console 在区分排队与普通对话前查询待确认意图，刷新后允许核实并显式放弃未入箱的提交。Run 快照、事件和命令回执在同一个 SQLite 读事务中读取，兼容旧历史中的非连续序号。排队中的 Run 返回 wait_reason，区分目录冲突和容量不足。侧栏待处理列表显示工具审批、用户问题与群聊确认，点击可定位到对应入口。Spec 验收在 Spec 详情中处理。订阅失败会自动重试，手动重试也会重新提交订阅。

数据库升级通过 `0010_inbox_intents.sql` 添加原始意图摘要、Spec 绑定、本机实例标识和待确认路由索引，通过 `0011_agent_diagnostics.sql` 保存接入阶段。旧记录保留，缺少绑定的 Spec 消息暂停。回退前停止 daemon，备份数据目录并处理未决消息。旧版本无法识别新投递绑定，回退时应使用升级前的备份。
