# Rein ACP 架构重构计划

## 目标与范围

开发分支为 `acp`，稳定基线为 `main`（a87b09a）。ACP 是唯一执行协议，使用官方 Rust SDK。产品和 Runtime 按 ACP v2 生命周期设计，执行层同时支持 v1 和 v2，每条连接优先协商 v2。允许重写执行层和数据库，开发使用独立数据目录，保留原数据备份。无需多协议 Adapter Registry、旧配置升级、原生会话兼容或自定义执行通信协议。

| 保留并适配 | 重构 | 删除 |
| --- | --- | --- |
| Project、Requirement、Spec、Todo、Delegation、Coordination、Memory、Audit、CLI、Console | Agent Registry、Session、Inbox、Run、Attempt、Turn、事件、审批、配置界面、账户额度与用量统计、Chat Fork | a2alinker、NativeBackend、NativeControl、execution/proto.rs、原生 fork、Codex/Pi 私有协议、原生会话文件解析、Provider 配置托管、外部测试仓库 |

当前可靠性改进见 [Phase 9](#phase-9-可靠性与调度收敛)，发布验收见 [Phase 8](#phase-8-review-角色调整与发布验收)。Phase 1–7 保留当时的实现与验收记录，只读 Review、工作区快照和旧版模式回退均为历史方案。现行要求以本页架构、Phase 8 和 Phase 9 为准。

## 架构

Phase 8 收尾后的实际模块分层、核心对象、执行与持久化脉络见 [当前架构总览](architecture.md)。本节保留 ACP 重构的架构原则及协议约束。

```mermaid
flowchart TD
    UI[Console / Rein CLI] --> API[Rein API / Platform]
    API --> O[Orchestrator]
    O --> R[统一 Runtime / v2 生命周期]
    O --> I[Session Inbox / SQLite]
    I --> D[Dispatcher]
    D --> R
    O -. Stop .-> R
    R --> A[Agent Registry]
    R --> S[Session Manager]
    R --> C[Context Builder / Checkpoint / Handoff]
    R --> E[Event Store]
    R --> P[Authorization / Permission Policy]
    R --> M[Session Configuration]
    R --> V[Process Supervisor]
    R <--> X[官方 ACP SDK / 版本协商]
    X <-->|优先 v2| Y[External ACP Agent]
    X <-->|协商为 v1| Y
    V --> Y
    X <--> T[Optional Client Services]
    T --> P
    Y -. scoped business commands .-> UI
```

Rein Session 是逻辑会话与业务历史的权威记录。ACP Session 标识与 Agent、工作目录、授权范围绑定。Console、CLI、Inbox 和 Workflow 共用同一套消息与执行状态，协议版本差异由执行层处理。

### 双版本协商与执行生命周期

- 探测和执行均通过官方 Rust SDK 发起 `initialize(protocolVersion=2)`，按 Agent 返回的版本为该连接选择 v2 或 v1。记录实际版本和能力，重连时重新协商。无共同版本时明确报错，认证、网络或执行失败不触发协议降级。参见 [ACP 版本协商](https://agentclientprotocol.com/protocol/v2/migration)。
- 使用官方 SDK 的双版本连接器，对齐可无损转换的初始化参数。协商至 v1 时优先复用原连接。若 SDK 再次调用传输工厂，保留原容量名额，确认旧进程组已回收后才可启动替代进程。
- Run 表示业务执行请求，Attempt 表示一次尝试。保留 Turn 作为 Rein 内部的前台执行周期。一个周期可以接收多条消息，也可以由 Agent 自主发起。Inbox 消息独立编号，按实际投递关联执行记录，允许无新消息的周期，不为后台更新虚构用户输入。
- Runtime 分别跟踪消息投递、前台状态（`running`、`requires_action`、`idle`、`unknown`）和后台活动。Console 与 CLI 分开展示。等待操作、状态未知或仍有未确认投递时不得按空闲自动派发。前台空闲时仍可能有后台工作，进程回收前须检查后台活动。
- v2 的 `background` 缺省或为 null 表示未上报，空数组表示确认无后台工作。前台已空闲且无待确认投递时，从未上报后台状态的会话可按普通 TTL 回收。非空快照阻止普通回收，若后续漏报，保留最近活动记录并标记异常。后台工作受独立超时和显式停止管理，超时后记录原因并按取消、终止、回收流程释放容量。
- v2 以 `session/prompt` 返回的 `messageId` 确认消息已插入，以 `state_update` 中的 `idle` 和停止原因判断前台周期如何结束。投递回执和状态更新可先后到达，分别处理。业务任务仍按 Workflow 规则与提交收据判定完成。
- v1 同一会话串行发送 Prompt。执行层根据请求、审批、工具事件与最终响应映射统一状态，保留停止原因。v1 没有独立的插入回执，不伪造接收时间、后台状态或运行中指导能力。

### 生命周期与恢复

- 单个活跃 Session 独享进程，有限期保活。当前默认空闲 TTL 为 1800 秒（30 分钟），初始建议为 300 秒。启动和初始化各 30 秒、取消宽限 10 秒、退出宽限 5 秒，单轮和审批超时可配置。Agent 可通过 `timeouts` 覆盖默认值。
- 每个 `reind` 实例通过全局配置 `[runtime].max_processes` 限制 ACP 会话进程总数。所有项目和 Agent 共享上限，运行中与空闲保活进程均计入。配置值须为正整数，未配置时默认 100，进程按需启动。
- 探测进程单独受 `[runtime].max_probe_processes` 限制，建议默认 2，须为正整数。两类受管 ACP 进程合计不得超过两个上限之和。相同 Agent、工作目录、启动配置指纹和授权范围的并发探测共用一次请求。配置或凭证引用变化使相关缓存失效，旧响应不得覆盖新配置。探测建议限时 30 秒，使用临时会话时按能力关闭并回收进程组，不创建业务 Run 或消费 Inbox。
- 优先复用本会话的可用进程。需要新进程且达到上限时，先回收空闲进程。调度器统一检查目录锁和进程容量，按可执行请求到达顺序调度。等待时不占用另一项资源，目录冲突不阻塞无关项目，保留原排队顺序以防饥饿。等待期间可查询状态和取消，取消后不得启动。进程容量等待与 Session Inbox 分开管理。
- 配置、目录、身份或授权变化时重新建立执行环境。Unix 独立进程组，消费 stdout/stderr，正常取消，超时终止进程组并回收子进程，验证后代残留限制。
- 优先复用存活会话。v2 使用 `session/resume`，需要回放时指定 `replayFrom`。v1 按能力依次选择 `session/resume`、`session/load`。仅会话缺失或能力缺失等可恢复条件触发重建，认证、网络和权限错误明确报告。
- Loading、Resuming、Opening、Prompting、Cancelling 分离。加载历史允许更新会话元数据，禁止重复消息、用量、审批、@mention、派发和完成事件。业务事件幂等消费。
- v2 请求回放时，以 `ReplayComplete` 为回放结束边界。回放期间暂停 Inbox 自动投递，恢复最新前台状态并核对未决投递后才允许继续。
- Stop 是独立的执行控制操作，不进入 Inbox。用户停止执行时暂停该会话的自动投递，保留未发消息，待用户恢复。Steer 不触发 Stop，不取消当前工具调用或审批。
- Chat Fork 由 Rein 创建新逻辑会话，继承截至指定消息的历史和有效配置，重新建立 ACP Session。记录父会话与消息 ID，独立令牌、审批、锁；提示工作区未回退。

### 统一 Inbox 与消息投递

每个 Rein 逻辑 Session 拥有独立的 Inbox，复用 SQLite。Console、CLI 和后续 Agent 通信共用同一条消息投递路径。Inbox 管理存储、顺序、去重和撤回，Dispatcher 根据会话状态、投递方式与协商的协议版本决定发送时机。Workflow、Delegation 和 Coordination 继续管理业务状态、协作关系和唤醒规则。

消息来源（User、Agent、Workflow、System）与投递方式分别记录。每条消息保存唯一 ID、发送方、目标 Session、会话内顺序、内容、状态和时间，可关联任务与回复对象。服务端验证发送方身份和目标范围，接收方按自身权限执行。

| 投递方式 | 行为 |
| --- | --- |
| Queue（排队发送） | 保存提交时的配置快照。当前工作正常结束且允许继续时，按入队顺序逐条投递。发送前可编辑或撤回。异常中断后暂停，等待用户确认。 |
| Steer（运行中追加指导） | 在已验证的 [ACP v2](https://agentclientprotocol.com/protocol/v2/prompt-lifecycle) 连接上，运行中直接发送 `session/prompt`，由 Agent 决定何时吸收。不得通过取消再重发模拟指导。v1 或能力未验证时禁用 Steer，提示可选 Queue，不静默转换。 |
| Notify（通知） | 保存供接收方主动读取，不自动发起 Prompt 或唤醒 Agent。 |

两版共用 Inbox。界面分别展示已入箱、投递中、可确认的投递结果和业务任务状态。Rein 消息 ID 与协议消息 ID 分开保存。重启后恢复未发消息和暂停状态，投递结果不明的消息标记为待确认，禁止盲目重发。

#### TaskRun 结算

同一任务尝试的入队、领取投递和结算须在 SQLite 中串行校验任务状态与 Attempt 身份。入队和结算竞争时，已接受的消息可追踪，已关闭的尝试拒绝新消息。前台结束和投递确认分别处理，收据决定业务结果。

| 条件 | 调度与结算 |
| --- | --- |
| 已有有效最终收据 | 停止领取新消息，按 Workflow 规则结算。剩余消息保留并提示，禁止自动转入下一次 Attempt。 |
| 无收据，用户 Stop 或执行异常 | 暂停自动投递，按停止或失败路径处理，保留未发消息。 |
| 投递未决或结果不明 | 等待回执或人工确认，不重复发送，不提前判缺失收据。 |
| 正常结束，无收据，仍有可投递 Queue | 按序继续发送，暂缓缺失收据判定。配置失效时暂停并提示重新选择。 |
| 正常结束，无收据且 Queue 已清空 | 按缺失收据处理。Notify 不阻止结算。 |

### Agent Registry 与配置

启动配置包含 name、command、args、directory、env、env_passthrough、secret_refs、enabled。provider 仅作展示与启动模板。业务配置包含 personalization、memory、permission_policy、mcp_servers、timeouts 和 session defaults。能力缓存记录 Agent 版本、启动配置指纹、探测时间、工作目录、错误、initialize 与 session 选项，运行时实际协商优先。

- 支持任意标准 ACP Agent，无需 Provider 业务分支。
- 显式环境白名单和凭证引用，CLI/API/Console/日志脱敏，限制进程凭证和 MCP 认证信息的暴露，Agent inspect 权限不可读取其他 Agent 的秘密。
- 动态配置统一使用官方 ACP Rust SDK，以 Agent 返回的 `configOptions` 为唯一选项来源，保留原始选项 ID、分类、类型、可选值、描述和当前值。移除旧版 `modes` 转换和 `session/set_mode` 回退，不接入 `session/set_model` 或 Provider 私有配置分支。
- Agent 未提供某项配置时，Console 隐藏对应控件，未指定该项的任务沿用 Agent 默认行为。若用户显式指定了不可用的配置，CLI 和 Console 均明确报错，不静默替换或忽略。
- Agent 自身默认 → Rein Agent default → Session override → Run override。Session 状态分别保存 available、desired、effective、revision。Run/Attempt/Turn 留存请求及确认配置，队列消息保存提交时快照。
- 支持时使用 session/options 提前获取选项，初始化时应用配置或通过 session/set_config_option 修改，处理 config_option_update。模型变化后按返回选项验证 thought_level。显式配置不可用时提示用户，禁止静默换模型。
- 配置修改在轮次之间生效，运行中的 Steer 沿用当前有效配置，Queue 保持提交时快照。恢复和分叉重新验证，跨 Agent 接力使用接手 Agent 自身配置。
- Steer 不接受与当前 Turn 冲突的配置。编辑 Queue 正文默认保留配置快照，恢复后显式选择不可用时暂停并提示。配置通知不得改写已结束的执行记录。

### 账户额度、上下文与执行用量

仅使用官方 ACP SDK 和 Agent 实际上报的数据。按连接协商能力，不读取私有 Session 文件、不调用 Provider 专属接口、不额外索取密钥。区分未支持、未上报、过期、查询失败和真实零值。

| 范围 | 数据来源与处理 |
| --- | --- |
| 账户额度（Quota） | 仅在声明实验性 `quota` 能力后调用 `quota/status`，接收 `quota/status_update`。响应和通知均按完整快照替换，空池列表表示无数据。按池和计量项保存状态、已用比例、已用量、上限、剩余量、单位、周期、重置时间及更新时间。 |
| 会话上下文与费用 | 读取 `usage_update`，展示当前上下文占用与窗口大小，以及可选的会话累计金额和币种。上下文占用不计入累计 Token 消耗。 |
| 执行用量（Usage） | 按协议版本读取可用的轮次用量，记录输入、输出、总量、思考、缓存读取与写入 Token。按实际 Turn 关联 Attempt、Run 和 Task，保留模型与数据来源。 |

- 额度快照按授权范围隔离，多个 Agent 可能共用账户，不跨 Agent 累加额度。查询失败不阻塞执行，过期数据标注时间。实际执行遇到额度耗尽时提示原因与已知重置时间，保留上下文和队列，不自动切换 Agent 或模型。
- 按执行标识幂等记录用量，回放、重连、重复通知和分叉继承历史均不得重复计费。总量优先使用上报值，不将思考与缓存明细重复相加。缺失数据标为未知，汇总不完整时明确标注。
- 会话累计费用只更新快照。仅在有直接报告或同一会话、同币种且可明确归属的连续差额时展示执行费用，注明计算来源。累计值重置、归属不明或缺少基线时不推算，不跨币种合计。

### 权限、Context 与业务

- Skill 指导角色行为。Review 可按需运行构建与测试、编写临时验证脚本、生成报告或截图并提交审查结论。Skill 要求保留被审查的业务代码，将修复交回 Coding。
- Rein 分配角色、编排任务，并在服务端校验令牌、任务范围、结果类型与状态流转。Review 可提交本任务的审查结果与 Handoff，不能代替 Coding 提交实现结果。FullAccess 不能越过业务权限。
- Agent 自行管理沙箱、文件读写、命令执行及工具权限。Rein 尊重用户显式配置和 Agent 默认策略，不按 Review 角色强制或推断 read-only，不要求 Agent 提供 mode 或通过只读沙箱认证。用户仍可主动选择可用的只读模式。
- Workflow 调度预检和 Runtime 实际加锁共用同一规则。仅有效权限策略明确为 `Permissions::ReadOnly` 时使用共享目录锁，其余使用独占锁。Review、Spec、Coding 均不按角色放宽目录锁，也不从 Agent 的 mode 名称推断。
- ACP 动态 permission options 按原始 option_id 回复，自动策略优先一次性授权，风险不明确时人工审批或拒绝，取消返回 Cancelled。普通用户输入与审批分别建模。
- 文件与终端工具由 Agent 执行。Rein 仅声明已实现的 ACP Client Services，负责自身传递的环境变量、凭证和令牌。
- Context Builder 统一组装 Rein 平台指令、角色、个性化、项目指令、Rein Skills、Memory、历史及当前任务。首轮结构化 Prompt 引导 rein-platform/rein-spec；保留 Rein Skills，取消第三方 Skills 禁用和私有注入配置。业务权限由服务端强制。
- Checkpoint 保存 Agent 主动报告的进度、剩余工作、决策、变更说明、验证结果、风险与下一步。Rein 关联 Agent、Session、Run、Attempt、业务 ID、Spec Revision 和时间。Handoff 用于交接任务结果、验证证据和后续建议。两者均可在未安装 Git 的环境中使用。
- 工作区由 Agent 自行检查。Rein 在任务启动、保存进度、恢复与接力时不自动执行 Git 命令、不扫描工作目录、不采集工作区快照或比较文件基线。恢复时，Rein 提供工作目录路径、任务要求、相关 Checkpoint 和 Handoff，核对 Spec Revision 并提示需求变化。Skill 指导 Agent 按需检查现有成果并保留用户改动。
- 统一使用 rein context checkpoint save/get/list 和 rein todo result/review submit，取消内部 handoff/result 文件直写兜底；提交失败可恢复，不能据文件存在推断成功。
- 业务闭环为需求 → 主 Agent → Spec → 规划确认 → Coding → Checkpoint/Result → Review → 修复或主 Agent 唤醒 → 用户确认。

### Console 与 CLI 产品要求

- Agent 设置负责新会话默认模型、思考强度、模式、凭证、能力和启动模板。删除第三方 config.toml/settings.json 编辑能力。
- 私聊、群聊、侧边分叉、Spec 规划及 TaskRun 共用输入框底部工具栏。模型（`model`）和思考强度（`thought_level`）直接显示当前选值，点击即可切换。Agent 提供 `mode` 时按其返回的名称和选项动态展示，不统一解释为权限。其余配置收进「更多」菜单，支持描述、搜索、分组和恢复默认。
- 打开私聊时自动获取配置能力，首条消息发送前即可选择模型和思考强度，无需手动探测。优先读取已有会话选项或有效的 Agent 能力缓存，缺失或过期时自动刷新。加载中显示占位，失败显示原因并提供重试，只有确认不支持时才隐藏对应控件。
- 动态联动模型与强度，展示实际生效与下一轮待生效值，配置失败提示，缺失能力隐藏或禁用，历史执行显示实际配置。支持键盘操作及窄窗口。
- 群聊明确单个目标时展示其配置，多 Agent 各自使用配置；规划配置独立；Coding/Review 分配分别选择 Agent、模型和强度；分叉继承配置后独立修改。
- CLI 提供 agent add/probe/capabilities/inspect/up/down、Agent defaults、session config get/set/reset、run 单次覆盖及 checkpoint/result 操作，和 Console 共用授权、状态和事件接口。
- Agent 列表与设置页显示额度、周期、重置时间和刷新入口。输入框附近显示上下文占用，展开查看会话用量与费用。TaskRun、任务详情和历史按执行展示消耗。CLI 提供对应查询与结构化输出，遵循相同授权和未知值语义。
- 文件、图片等附件保留输入框扩展位置，实际支持以 ACP 协商能力为准。

## 执行进度

每阶段结束应恢复可编译、可测试状态，阶段内允许临时编译失败。保留现有 67 项测试的业务断言及授权约束，维护迁移对应关系。真实模型验证与常规无密钥 CI 分开。

### Phase 1 · 官方 SDK 技术验证与 Fake ACP Agent

状态：已完成核心技术验证（第二种真实 Agent 的认证与业务验收在 Phase 7 跟踪）

- [x] 锁定 SDK 版本，验证 Rust MSRV、Tokio 并发和线程边界（按锁定版本确定 Send/LocalSet）。
- [x] 独立验证 stdio、initialize、能力协商、session/new、流式消息、工具调用、审批、取消、异常与超时。
- [x] 验证 load 回放、resume、缺失恢复能力和会话丢失。
- [x] 验证模型列表、thought_level、mode、session/options、configOptions、动态修改、联动、主动通知、错误与恢复后的配置。
- [x] 验证环境、真实 Rein CLI 调用、Agent 文件与执行边界。
- [x] 纯 Rust Fake ACP Agent（官方 Agent SDK），模拟上述协议、流式、审批、忽略取消、崩溃、挂起、子进程、历史回放、多轮、配置变化与缺失能力，并补充畸形协议测试。
- [x] 真实 Codex ACP 对话、流式与取消验证，尽早探测第二种真实 Agent。
- [x] 记录真实能力矩阵，依据结果确定 Runtime 边界。

### Phase 2 · 一次性切换与独立构建

状态：已完成（原业务回归按迁移表在 Phase 3–6 继续）

- [x] 删除 a2alinker、NativeBackend/NativeControl、proto、原生 fork/session 解析、Provider 私有协议配置托管与外部测试依赖。
- [x] 通用 Agent Registry、数据结构与 ACP Runtime 骨架，切换 local/web 与业务执行入口。
- [x] SQLite Agent/能力/Session/Run/Attempt/Turn/队列配置结构及版本。
- [x] 测试基础设施切换 Fake Agent，记录未迁移测试。见 [测试迁移表](acp-test-migration.md)。
- [x] CI 监听 acp，移除外部 checkout 与 ENABLE_FULL_CI 门槛。
- [x] 独立 checkout 能运行 cargo check --all-targets、cargo test --no-run、基础 ACP 测试及 Console build。

### Phase 3 · Runtime、Registry、Authorization 与配置

状态：核心实现完成，继续补充回归及 Phase 7 真实隔离验收

- [x] Agent CRUD、启停、探测与缓存。
- [x] Session/Run/Attempt/Turn、进程 TTL/容量、回收与异常、恢复与回放隔离。
- [x] 原有排队与中断后继续机制（Phase 8.5.2 将调整消息投递）、动态审批、权限与令牌、密钥脱敏、目录锁及 Review 边界。
- [x] 按 Phase 1 结果提供必要 Client Services。
- [x] 模型、思考强度、模式、通用选项、配置联动与通知、版本、快照与并发隔离。
- [x] Fake ACP Runtime 契约测试覆盖全部核心不变量。

### Phase 4 · Context、Checkpoint、恢复与分叉

状态：已完成（自动化验证通过）

- [x] Context Builder、Skills、Personalization、Project Instructions、OpenViking Memory。
- [x] Checkpoint CLI、Handoff、Spec Revision。原有工作区状态采集将在 Phase 8.5 移除。
- [x] Context Rebuild、服务重启、多场景恢复、跨 Agent 接力（Fake ACP 自动化验证）。
- [x] Soft Fork 与配置继承、隔离、恢复验证。
- [x] 验证缺失 load 能力、会话丢失、异常接力和历史事件去重。

### Phase 5 · Workflow 与 CLI 业务闭环

状态：已完成（60 项 CLI/API 回归通过）

- [x] Project、Requirement、Spec、Todo、Delegation、Coordination、主 Agent 唤醒、Coding/Review/Repair、Memory/Audit。
- [x] 移除内部结果直写，恢复 CLI 业务及授权回归测试。
- [x] CLI Agent/Session/Run 配置查询与修改，任务级配置、重试规则、费用及配置授权、实际配置记录。
- [x] Fake Agent 完成业务全流程，建立原测试迁移对应表（见 [测试迁移表](acp-test-migration.md)）。

### Phase 6 · Console 与 E2E

状态：已完成（55 项 Playwright E2E 全部通过）

- [x] 通用 Agent 管理、启动模板、默认配置与探测、凭证、诊断。
- [x] 可复用输入框模型/思考强度/模式/更多选项，动态和实际生效状态、失败、下轮生效、恢复默认、键盘和窄窗口。
- [x] 私聊、群聊、Spec 规划、TaskRun、分叉、Coding/Review 分配、历史记录。
- [x] 动态审批（拒绝在左、允许在右）、排队（`COMMAND_ACK_STATE_RECEIVED` / `COMMAND_ACK_STATE_APPLIED`）、中断、恢复、Checkpoint/Handoff、可选 Usage。
- [x] Playwright 使用 Fake ACP Agent，覆盖模型切换、强度联动、能力缺失、配置失败、多会话/分叉/队列隔离、刷新恢复、CLI 同步和完整业务闭环。

### Phase 7 · 多真实 Agent 验收与清理

状态：已完成（全部自动化与真实双 Agent 闭环验收通过）

- [x] 真实 Codex ACP 2.16.1 与 Pi ACP 均已通过生产 `reind` 注册、探测与 Run 执行验证（显式白名单环境变量传递）。
- [x] 至少一种真实 Agent（Codex ACP）已验证动态切换模型、思考强度与只读模式；输入框配置同步已通过 Playwright 验证。
- [x] 不支持配置/恢复/mode 能力的 Agent 正常执行并记录能力缺口；实际探测显示 `pi-acp` 也通过标准选项暴露了 `model` / `thought_level` / `mode`（该版本的 `mode` 映射思考档位）。
- [x] 审查角色权限、凭证脱敏/白名单隔离、Review 字面 CLI 白名单，仓库彻底移除 `a2alinker`、`NativeBackend`、`NativeControl`、`execution::proto`、`native_session_id` 与 Console `retired_remote` 死代码。
- [x] 全量 Rust（14 单元 + 2 ACP Client + 60 CLI/API + 10 `experiments/acp`）、`clippy --all-targets --locked -- -D warnings`、Console（`oxlint` 0 error / 0 warning、`tsc -b` 0 error、`vite build`）、Playwright（55/55）全部通过，无外部测试仓库及模型密钥依赖。
- [x] 更新架构、配置、CLI、开发和 CLI 验证文档。

### Phase 8 Review 角色调整与发布验收

状态：8.1–8.6.1 的可执行部分、8.7-C 双 Agent 闭环、8.7-B 双版本模型切换和 8.8 本地发布复核均已验证。8.5.2 与 8.7-A 仍因 Gemini CLI 缺少认证保持未完成。详见文末最终候选验收。发布条件尚未全部满足。

- [x] **8.1 复现基线**：在独立 checkout 验证新增模块、迁移与测试夹具完整，记录 Rust、ACP 实验、CLI/API、Console 和 Playwright 回归结果。
  - [x] 预检四个真实入口的版本、认证、候选模型与额度可见性，填写下方能力矩阵。提前准备 v1、v2 各两个可用模型。未上报额度不代表额度不足，预检不能替代 8.7。
- [x] **8.2 解除角色与执行模式的绑定**：移除运行时按 Review 强制只读、自动拒绝工具或限制 Agent 选择的逻辑。保留显式配置、用户审批与取消路径。检查新建、恢复、重试及配置覆盖行为。
  - [x] 同步移除 Review 与 Spec 按角色申请共享锁的路径。验证显式只读时受限的 Rein CLI 仍能按授权提交本任务的 Checkpoint 和 Review 收据，需审批时尊重拒绝，不扩大通用命令权限。
- [x] **8.3 对齐 Skill 与业务授权**：更新 Review 指令、CLI 帮助和 Console 提示。允许按 Agent 策略用文件或内联文本提交 Handoff。验证越权提交 Coding 结果、跨任务操作及失效令牌均被服务端拒绝。
- [x] **8.4 验证 Review 行为**：用 Fake Agent 覆盖无 mode、非只读 mode、显式只读和审批拒绝。验证允许写入时可运行测试、生成报告并提交收据，限制执行时能报告验证缺口且不自动提权。
  - [x] 验证同目录两个可写 Review、Review 与 Spec 互斥，两个显式只读任务可共享。覆盖跨项目目录冲突、取消释放与调度预检一致性。
- [x] **8.5 实现全局进程容量配置与自动排队，验证运行与恢复**
  - [x] 用全局配置替换硬编码的 `MAX_PROCESSES`，验证默认值、自定义上限、非法值和跨项目共享容量。
  - [x] 验证会话池满载时探测仍可完成，同范围请求合并、不同授权隔离、超时和失败后进程回收。验证两个上限及合计上限，目录冲突时无关项目可前进，取消后不遗留锁或容量。
  - [x] 将上限设为 2，保持两个会话忙碌，依次提交另外三个会话并取消中间一个。验证等待状态可见、其余两个按顺序自动启动、已取消请求不执行，会话进程数始终不超过 2。
  - [x] 验证空闲保活进程可及时回收，任务完成、取消、超时或进程异常退出后能继续调度。检查重启后的队列状态，避免重复执行。
  - [x] 移除 Rein 自动调用 Git、扫描工作目录、保存工作区基线和向恢复上下文注入工作区快照的逻辑。取消工作区基线比较，更新接力 Skill，让 Agent 自行核查文件。
  - [x] 验证任务启动、Checkpoint 保存、恢复和跨 Agent 交接均不触发 Rein 的 Git 调用或目录扫描。在无 Git 环境中验证 Checkpoint 可保存和读取、Handoff 可提交和获取、Spec Revision 变化仍有提示。
- [x] **8.5.1 按 v2 生命周期重构 Runtime，执行层同时支持 v1 和 v2**
  - [x] 先为 8.5.1 与 8.5.2 统一设计一份 SQLite 迁移，覆盖 Inbox 消息、配置快照、投递记录、Turn 关联、唯一约束与恢复状态。Runtime 与 Dispatcher 分步实现、分别验收。
  - [x] 用官方 SDK 和两版 Fake Agent 验证优先协商 v2、选择 v1、无共同版本、重连及认证失败。验证两种版本的会话可以同时运行，业务层无需按 Provider 分支。
  - [x] 用 Fake Agent 覆盖 v1 原连接复用与 SDK 二次调用工厂两条路径，核对进程组清理与峰值容量。验证后台未上报、空列表、非空、异常漏报、超时和停止，以及回放完成前禁止派发。
  - [x] 分离 SQLite 消息与执行记录。验证同一 Turn 多条消息、Agent 自主启动、回执与状态乱序、历史回放去重，以及消息接收或前台空闲均不会提前完成业务任务。
  - [x] 覆盖两版的流式输出、审批、停止、失败、恢复、配置和 CLI/Console 状态一致性。验证 v2 等待用户、状态未知、前台空闲但后台仍运行时的派发和回收行为。
- [ ] **8.5.2 统一 Session Inbox，分离 Queue、Steer 与 Stop**
  - [x] 梳理现有 Console 草稿、后端指导、Coordination、Delegation 和主 Agent 唤醒路径。复用现有 Session 与 SQLite，统一消息 ID、状态与投递接口，避免前后端重复发送。
  - [x] 将私聊和 TaskRun 的 Queue 从前端内存迁入 Inbox。验证 CLI 与 Console 状态同步、刷新恢复、顺序、配置快照、编辑撤回、重复提交和重启时投递结果不明的处理。
  - [x] 按 TaskRun 结算表覆盖收据先到、排队补充后提交、仅 Notify、Stop、失败、迟到回执和入队与结算并发。验证未发消息不会丢失或跨 Attempt 自动执行。
  - [x] 通过生产 Runtime 复验 Codex、Pi、OpenCode 的协商和会话执行。用 Fake Agent 和支持 v2 的真实 Agent 验证运行中追加消息、延迟插入和接收确认；v1 验证 Queue、Notify、Stop 可用且 Steer 禁用。
  - [ ] 第四个入口 Gemini CLI 缺少 `GEMINI_API_KEY`，认证可用后补验生产协商及会话执行。
  - [x] 用协议日志和 Playwright 验证 Steer 不发送 `session/cancel`，不撤销审批或抢走已排队消息。验证显式 Stop 暂停投递，恢复后继续，覆盖执行恰好结束的情况。
  - [x] 为 Agent 间通信预留发送方、目标 Session、任务与回复关联。用两个测试会话验证授权投递、越权拒绝、隔离、去重和 Notify 不唤醒。后续逐步接入协作通知，本阶段保留现有业务收据与唤醒规则。
- [x] **8.6 统一 ACP 动态配置与 Console 展示**（真实切换证据见文末 8.7 复核记录）
  - [x] Playwright 从未探测、无缓存的新 Agent 开始，不预先调用探测接口。打开私聊后直接在输入框底部选择模型和思考强度，验证首条消息按所选配置执行。
  - [x] 覆盖已有会话选项缺失、缓存过期、自动加载失败及重试。验证刷新能力不会覆盖用户已有的选择，切换 Agent 后不显示上一位 Agent 的选项。
  - [x] 验证有 `mode` 时按 Agent 返回的名称与选项展示，无 `mode` 时隐藏。其他配置仅在「更多」菜单中展示，窄屏仍能直接操作模型和思考强度。
  - [x] 探测、新建和恢复会话均通过官方 SDK 读取 `configOptions`。动态修改统一调用 `session/set_config_option`，移除旧版模式转换及回退路径，不引入 Provider 私有分支。
  - [x] 用仅返回旧版 `modes` 和完全不提供配置选项的 Agent 验证默认执行、控件隐藏及显式指定不支持选项时报错。
  - [x] 验证模型、思考强度和模式联动。切换模型或收到 `config_option_update` 后，根据 Agent 最新返回的选项重新校验其余配置，提示失效的选择。
  - [x] ACP v1、v2 分别通过 Rein 生产 Runtime 验证真实模型动态切换。同一会话内第一轮使用模型 A，待前台工作正常结束后，通过 Console 或 CLI 切换到不同的模型 B，再完成第二轮。以 Agent 返回的 `configOptions` 和 Rein 记录的 `effective_config` 核对两轮实际模型。仅改变思考强度、模型自述或仅收到配置请求成功响应均不足以通过。
  - [x] 验证第二轮能引用第一轮约定的随机标记，历史记录仍显示第一轮使用 A、第二轮使用 B。核对模型 B 可用的思考强度与模式，恢复会话后重新确认生效配置。用 Fake Agent 补测不支持的模型、联动选项失效和静默替换防护。
  - [x] 验证排队消息保留提交时的配置快照。核对 Run、Attempt、Turn 的请求值与 Agent 确认的实际值，确保 CLI、Console 和历史记录一致，明确区分当前生效与下一轮待生效的配置。
  - [x] 验证 Steer 配置冲突、编辑 Queue 保留快照、恢复后选项失效暂停，以及主动配置通知不改写历史。
  - [x] 验证更多选项的搜索、分组、恢复默认及窄屏显示。
- [x] **8.6.1 账户额度、用量与费用**
  - [x] 核对锁定 SDK 的 `unstable_quota`、`unstable_end_turn_token_usage` 与 `unstable_protocol_v2`，分别验证 v1/v2 的额度查询、通知、上下文、费用和轮次用量，记录实际字段与缺口。
  - [x] 用 Fake Agent 覆盖多池、多周期、重置、空快照、缺失字段、零值、刷新失败、无能力及额度耗尽。验证无额外凭证依赖，不支持或查询失败时普通执行正常。
  - [x] 验证多消息同一 Turn、模型切换、重试、恢复、回放和分叉下的去重与归属。覆盖部分统计、累计费用重置及不同币种。
  - [x] 用 CLI 与 Playwright 核对额度刷新、输入框上下文、会话费用、执行明细与任务汇总，验证授权隔离、窄屏和未知状态。
- [ ] **8.7 真实双 Agent 闭环与双版本模型切换验收**
  - [ ] 用生产 Runtime 复核四入口能力矩阵，记录脱敏样例、未支持项与阻塞原因。额度不可见时仍按实际模型调用结果验收。
  - [x] 安排无只读模式的 Agent 承担 Review，完成 Coding → Review → Repair → 复审 → 用户确认，记录测试产物、收据和实际配置。
  - [x] ACP v1：优先使用 Pi 或其他可用两个不同模型的真实 Agent，确认生产 `reind` 连接实际协商为 v1，完成 8.6 的同会话 A → B 验收。
  - [x] ACP v2：优先使用 Codex ACP，确认生产 `reind` 连接实际协商为 v2，完成相同验收。按 `state_update` 的 `idle` 和停止原因确认两轮正常结束，不能用 `messageId` 代替执行完成。
  - [x] 两版分别留存脱敏证据，包括 Agent 名称与版本、协商版本、会话与两轮执行标识、请求和实际模型 ID、配置联动、上下文连续性及恢复结果。若协商降级、无第二个可用模型或额度不足，记录对应版本未通过的原因并待复验。独立 SDK 实验和 Fake Agent 测试不能替代真实验收。
- [x] **8.8 发布复核**：最终候选独立全量回归通过，独立 ACP 实验测试已纳入 CI，文档和实测证据已同步。外部 Gemini 验收仍受阻，发布条件未完全满足。

### 收尾执行计划

接手基线为本地 `acp` 分支的 `760132f` 加未提交工作区。**不要直接从该提交另建干净目录开始开发**，否则会遗漏 Phase 8 实现。先核实实际 HEAD 和工作区，按以下顺序执行。外部阻塞只暂停依赖它的验证，继续其余工作。

#### 1. 保存现场，补齐专项测试

- [x] 检查 `git status --short`、已暂存及未暂存差异和新增文件。逐项确认迁移、夹具、前后端源码与文档已纳入本地快照，排除密钥、临时数据与无关改动。记录本地提交号，不重置或覆盖用户工作。
- [x] 为 `src/acp/usage.rs` 的多池判定增加直接断言。覆盖主池可用且附加池耗尽、全部耗尽、空池、未知状态、单池多周期。检查原始池状态和重置提示，避免用整体状态推断特定模型可用。复跑文末三项测试。
- [ ] 认证可用后，在隔离环境补验 8.5.2 与 8.7 的 Gemini CLI 生产执行，更新矩阵。区分握手、探测与完成 Run，禁止以握手替代。

#### 2. 重跑 8.7-C 双 Agent 闭环

- [x] 参考原交接目录的 `scratch/phase87_c.py`，在仓库 `scripts/acceptance/` 保存参数化、脱敏的真实验收脚本和运行说明。沿用 A/B 可复现步骤。每次创建独立临时 `REIND_HOME`、项目及端口，使用本次构建的生产二进制。失败时保留脱敏诊断和脚本退出码，关闭自建 daemon，仅清理本次创建的资源。
- [x] 修正脚本第 211 行的根目录。按 `REIND_HOME/specs/<task.directory>/<handoff.file>` 检查每个预期交接文件，断言清单非空、文件存在且内容有效，并用 `rein todo handoff` 交叉验证。保留原断言，不为迁就脚本修改存储路径。
- [x] Codex 首稿 → 无只读模式的 Pi 审查失败 → Codex 返修 → Pi 逐项复审。记录每个任务的 ID、round、criterion_id、superseded、Attempt、Run、实际配置、收据及 `result.outcome`。按当前 Spec 的有效任务检查每轮每个条件仅创建一次 Review，区分重试和新任务。首轮首项失败、第二轮两项通过时，三个 Review 符合预期。
- [x] 验证首稿失败证据、修复后测试退出码 0 和 `CALC_OK`、两项验收条件均通过、交接可读及 `ready_complete`。只对隔离测试 Spec 执行 `rein spec complete`，重新读取确认 `phase=complete`。任一断言失败保留未完成状态，定位后重跑。

#### 3. 执行 8.8 全量回归和独立审查

- [x] 将独立 ACP 实验测试加入 CI。对照 CI 默认并发方式与本地串行结果，定位并修复失败，不删除、跳过或放宽原有断言。
- [x] 审查进程容量与目录锁获取顺序、降级重建、子进程回收、后台超时、审批取消、凭证与任务令牌隔离。
- [x] 审查 Inbox 在 Stop、Steer、队列领取、收据提交和重启间的竞争，验证未知投递不重发、历史回放无副作用、返修与复审结算幂等。
- [x] 审查配置快照、实际模型与历史一致性、额度授权隔离、用量去重及费用归属。每个确认的缺陷先记录复现与影响，再补回归测试、修复并复验。
- [x] 同步 `docs/` 下的 architecture、agents、cli、development、cli-testing 和 acp-test-migration 文档。将修复分批提交至本地 acp，在最终候选提交的独立 checkout 中重新执行下列命令。Console 构建后重建内嵌静态资源的 reind，确认 E2E 使用该版本。

```bash
set -e
export npm_config_cache="$(mktemp -d)"
(cd console && npm ci --no-audit --no-fund && npm run lint && npm run typecheck && npm run build)
cargo +1.89.0 check --all-targets --locked
cargo +1.89.0 clippy --all-targets --locked -- -D warnings
cargo +1.89.0 build --locked --bins
cargo +1.89.0 test --locked
cargo +1.89.0 test --locked --test cli -- --test-threads=1
cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml
(cd console && npx playwright install chromium && npm run test:e2e)
```

#### 4. 出具验收结论

- [x] 每项验收后更新本页，记录候选提交、命令、通过/失败/跳过数、真实运行标识、缺陷修复与阻塞原因。串行复跑不重复计入用例总数。影响真实执行路径的修复须重跑对应真实场景。
- [x] 分开报告本地回归、远端 CI、真实 Agent 验收和未解决风险。核对发布条件后给出能否合并的结论。未验证项保留 `[ ]`，不合并 main、不推送、不发布。

## 验收与记录

### 双版本握手基线

独立 stdio 探测结果如下。仅执行 `initialize`，未验证模型调用、Steer 或完整 Runtime 生命周期。版本以每次实际连接协商为准。

| 入口 | 请求 v2 返回 | 请求 v1 返回 |
| --- | --- | --- |
| @agentclientprotocol/codex-acp 2.16.1 | v2 | v1 |
| pi-acp 0.0.36 | v1 | v1 |
| OpenCode 1.19.6 | v1 | v1 |
| Gemini CLI 0.74.1 | v1 | v1 |

### 额度与用量能力矩阵

2026-12-19 生产复核中，Codex 主池可用、附加池耗尽，Pi 仅上报上下文，OpenCode 上报轮次用量和 USD 0.0。Gemini 的 v1 来自握手基线，本轮生产探测因缺少认证返回 400，额度查询失败，不能据此推断账户额度。

8.1 预检，8.6.1 和 8.7 复核。记录实测日期、版本、协商结果和脱敏证据。分别标记已验证、明确不支持、未上报或受阻待复验。仅握手成功不能证明数据可用。

| 入口 | 实际协议 | 额度查询 / 推送 | Turn Token | 上下文 | 会话费用 | 双模型候选 |
| --- | --- | --- | --- | --- | --- | --- |
| Codex ACP (`@agentclientprotocol/codex-acp` 2.16.1) | 已验证 v2 | 查询已验证（`quota/status` 返回 `codex` PT5H/P7D 池 + `credits` 池）；推送能力已声明，短提示未触发 | 已验证（v2 `state_update(idle).usage` 上报 `total`/`input`/`output`/`cachedRead`/`cachedWrite`/`thought`） | 已验证（`usage_update`: `used`/`size`） | 未上报 | 已验证：`gpt-6.3-astra`、`gpt-6-luna`（另有 `gpt-6.2-sol` 等） |
| Pi ACP (`pi-acp` 0.0.36 + `pi` 1.4.0, Node 24.20.0) | 已验证 v1 | 明确不支持（未声明 `quota`） | 未上报（v1 `PromptResponse` 仅返回 `stopReason`） | 已验证（`usage_update`: `used`/`size`） | 未上报 | 已验证：`yicloud/DeepSeek-V4.1-Flash`、`yicloud/Kimi-K3`（注：`yicloud/GLM-5.3` 上游返回 400） |
| OpenCode (`opencode-ai` 1.19.6) | 已验证 v1 | 明确不支持（未声明 `quota`） | 已验证（v1 `PromptResponse.usage` 上报 `input`/`output`/`total`/`thought`/`cachedRead`） | 已验证（`usage_update`: `used`/`size`） | 已验证（`usage_update.cost`: `amount: 0, currency: USD`） | 已验证：`opencode/big-pickle`、`opencode/deepseek-v4.1-flash-free`（另有 8 个免费模型） |
| Gemini CLI (`@google/gemini-cli` 0.74.1) | 已验证 v1 | 明确不支持（未声明 `quota`） | 受阻待复验（缺 `GEMINI_API_KEY` 认证） | 受阻待复验（缺认证） | 受阻待复验（缺认证） | 受阻待复验（`session/new` 返回 `Gemini API key is missing or not configured.`） |

### 发布条件

Phase 1–7 为原始基线，当前发布须完成 Phase 8 验收。实际运行结果、测试命令和失败原因按阶段记录；能力未实测保持待验证。验收包括独立可构建、唯一 ACP 协议、通用 Agent 注册、真实双 Agent 运行、可靠恢复和接力、统一业务状态、真实生效的输入框配置、安全权限、额度与用量统计及自动化回归。外部 Agent 可不提供额度、用量或费用，但必须验证缺失时的行为并记录能力边界。v1 和 v2 的真实双模型切换仍须分别通过。

| 日期 | 阶段 | 结果与证据 |
| --- | --- | --- |
| 初始 | 计划 | 合并两轮架构评审与输入框配置需求，启动 Phase 1 |
| 2026-12-19 | Phase 1–7 | 完成 ACP 架构重构、清理死代码与全部 lint/clippy 警告、通过全部 Rust/Console/Playwright 自动化回归及真实 Pi + Codex 完整闭环验收 |

### Phase 1 实测记录

| 验证项 | 结果 |
| --- | --- |
| 官方 Rust SDK | 锁定 5.9.0，SDK 声明 MSRV 1.88；Cargo 按 Rust 1.89 解析依赖；本机 Rust 1.94 实际编译通过。Rust 1.89.0 实际编译与测试通过。 |
| Tokio 多线程 | 独立实验使用多线程 Runtime，SDK Client/Agent 双端编译运行成功，无 LocalSet。 |
| Fake ACP | stdio、initialize、session/new、分段流式输出、end_turn、配置联动与非法选项拒绝通过。 |
| 真实 Codex ACP | @agentclientprotocol/codex-acp 2.16.1 初始化成功，返回 ACP v1，真实输出 ACP_OK（分两段），end_turn。 |
| 模型/思考强度 | Codex 返回标准 category=model、thought_level、mode、speed。实际通过 session/set_config_option 将模型由 gpt-6.2-sol 改为 gpt-6-luna，将 reasoning_effort 从 medium 改为 low，并切换 read-only 模式，响应确认生效。 |
| 真实取消 | 200ms 后发送 session/cancel，Agent 返回 stopReason=cancelled。 |
| Resume/Load | Codex load 与 resume 实际恢复成功，load 重放历史，resume 未重放。 |
| 可选扩展 | SDK 5.9.0 将 session/options 作为 unstable_session_options feature，当前探测的 Agent 未宣告该能力。使用 session/new 回传配置；Codex 宣告 systemPrompt/additionalDirectories，具体宿主策略随 Runtime 实现验证。 |
| 第二种 Agent | Gemini CLI 0.74.1 initialize 成功，session/new 缺乏认证；第二种真实对话是 Phase 7 验收项。 |
| 自动化 | cargo test --locked --manifest-path experiments/acp/Cargo.toml：10 项契约测试通过。 |

实验代码位于 `experiments/acp/`。Phase 1 核心技术验证完成，真实多 Agent 验收及生产级隔离继续在后续阶段跟踪。

#### Phase 1 续测

- [x] Rust 1.89.0 实际安装并执行独立 crate 的测试，SDK 5.9.0 编译通过，原 2 项契约测试通过。
- [x] Fake ACP 双向权限回调按照动态 option_id 选择 reject_once，工具调用事件及结果正常。
- [x] Fake ACP Prompt 在 SDK connection.spawn 中执行，使 cancel 通知可以在 Prompt 未返回时处理；真实返回 cancelled。
- [x] Codex session/resume 实测恢复成功，回复正确的上一轮随机代码词 REIN_ORBIT，未重放历史消息。
- [x] Codex 发现 session/close 相关生命周期约束：未显式关闭的早期实验会话收到 thread_active_writer 错误，关闭后新的实验会话顺利恢复。此错误不得作为自动重建条件，Runtime 在清理前优先执行已协商支持的 session/close。
- [x] Codex session/load 实测成功，返回前历史消息被重新流式发送，后续 Prompt 再次正确回复 REIN_ORBIT。确认 Loading 阶段必须隔离回放。
- [x] Codex 真实工具调用：在临时目录的 read-only 会话使用 shell 执行本仓库真实 rein --help，退出码 0。
- [x] Codex 真实权限回调：read-only 中尝试仅写入实验临时文件，Agent 返回 allow_once/allow_always/reject_once，Probe 选择 reject_once，工具失败、Prompt cancelled，确认目标文件未生成。
- [x] 第二种真实 Agent 能力探测：Gemini CLI 0.74.1 初始化成功，支持 load、close、image/audio、embeddedContext、HTTP/SSE MCP。session/new 返回 Authentication required (Gemini API key missing)，因此实际对话尚未通过，Phase 7 继续寻找已认证第二种 Agent。
- [x] Fake ACP 配置主动通知、进程环境、异常退出、挂起、缺失能力、会话不存在、畸形 stdio、多轮、派生进程超时终止全部经过自动化验证，Rust 1.89.0 共 10 项测试通过。
- [x] Fake ACP 调用真实 rein --help 返回 0。
- [x] Runtime 传输边界确定：SDK AcpAgent 自带进程组回收但默认继承完整宿主环境，生产实现使用 SDK ByteStreams + Rein 自己的 env_clear、进程组及回收机制，保留官方 ACP 类型和 RPC。

### Phase 2 进度

- [x] ACP transport：引入官方 SDK 与受控环境进程管理模块，Rust 1.89.0 编译通过。
- [x] SDK ByteStreams 连接、初始化、流式输出、动态配置、反向审批的 2 项根 crate 契约测试通过。
- [x] local/web 的执行入口切换至 AcpRuntime；删除旧协议、旧原生适配、Provider 私有配置托管、第三方 Skills 管理和外部 Fake Agent 依赖；Cargo.lock 已解除 a2alinker。
- [x] 新通用 Agent 注册命令、启动参数、环境白名单、凭证引用、配置输出脱敏；默认数据目录调整为 .reind-acp（显式 REIND_HOME 仍优先）。
- [x] SQLite 结构新增 ACP 能力缓存、Session 配置版本、Attempt、Turn、队列配置快照，执行开始及配置事件写入对应记录。
- [x] cargo +1.89.0 check --all-targets --locked 通过，现有测试源码仍保留。
- [x] CI 已加入 acp push 触发，移除外部 checkout 和 ENABLE_FULL_CI 门槛。
- [x] 记录业务回归 fixture 迁移与完整 CI 测试：原 Python 行为场景保留为迁移参考；运行入口已切换仓库内官方 SDK Rust Fake ACP Agent。原有测试仍待按映射迁移。
- [x] cargo +1.89.0 test --locked --no-run 通过，Console npm run build 通过。
- [x] 13 项根 crate 单元测试、2 项 ACP Client 契约测试、通用 ACP 注册与配置快照端到端测试及 CLI 生命周期回归通过。原 CLI 全量行为尚未验收。



### Phase 3 进度

- [x] Agent Probe、Capabilities、Models 标准 CLI 与 Web API；能力和会话配置快照持久化，启动配置变更指纹及 stale 标记。
- [x] Session config get/set/reset、Run 单次覆盖和 Web 配置 API 共用后端；模型、思考强度、mode 和原始 configId 支持 ACP 配置值及生效校验。
- [x] 真实执行后的配置快照持久化，多会话隔离、单次覆盖及默认恢复、CLI/HTTP 同步测试通过。
- [x] 历史实现（不作为 Steer 方案）：运行中指导默认排队、显式 interrupt（取消当前 Prompt 后继续），指导持久化、每条指导使用提交时的配置快照，Turn 独立状态及 ID；Fake ACP 端到端测试通过。
- [x] Session 进程保活和授权周期：独立 Session 进程池（Phase 3 实现时默认 300 秒 TTL、容量 4，现已调整为 1800 秒、容量 100）；每轮原子授权租约文件（0600），旧令牌立即失效，真实 CLI 读取当前令牌。带生命周期验证的 2 轮复用端到端测试通过。
- [x] 审批动态选项、并发 HTTP/CLI、重复提交、取消挂起审批、只读模式强制校验与自动拒绝；新增契约测试通过。
- [x] 进程组回收：修复直接 Agent 崩溃但派生进程持有 stdout 导致协议阻塞的问题，Process Supervisor 同步监听直接进程退出，立即清理进程组；原进程清理回归通过。
- [x] MCP 配置透传、HTTP/SSE 能力检查和凭证脱敏；支持可选 session/options 协商。当时实现的 session/set_mode 回退将在 Phase 8.6 移除。
- 历史要求已取消：Review 只读准入由 Phase 8 的角色与业务授权验收取代。未宣告任何 fs/terminal Client Services，现有已验证 Agent 自行执行工具。
- [x] Rust 1.89.0：当前 6 项 ACP CLI/API 端到端测试及重写后的进程清理回归通过。


### Phase 4 进度

- [x] 新 Context 模块与 CLI Checkpoint save/get/list，SQLite 结构、任务或 Spec Scope 权限校验；已通过全目标编译，Checkpoint CLI/API 及角色作用域端到端测试通过。
- [x] 历史实现（Phase 8.5 待移除）：采集 Git 状态或非 Git 目录摘要，Run 开始保存基线并在恢复时提供工作区快照。
- [x] 协商支持的 ACP systemPrompt append、标准恢复、缺失恢复能力或 ResourceNotFound 时 Context Rebuild；历史、Checkpoint 与 Spec Revision 组装。
- [x] Soft Fork 父会话/锚点与配置继承，服务 SIGKILL 后所属进程组回收，Session load/rebuild 与历史事件去重，Fake 工作流接力回归通过。真实生产进程验证继续在 Phase 7 跟踪。
- [x] 第二种真实 Agent 完成对话：pi-acp 0.0.36 + Pi Coding Agent 1.10.0，使用 Node 22.22.0（本机 22.13.1 低于 Pi 所需的 22.19）。ACP v1 初始化、Session、真实流式 ACP_PI_OK、end_turn 均成功；提供 model、thought_level 和 loadSession、close，未提供 mode。该次探测未验证 Pi 的 Review 流程。


### Phase 5 进度

- [x] Coding/Review 通过 scoped Rein CLI 提交结果和 Handoff，SQLite 收据决定完成状态。
- [x] Rust Fake ACP Agent 迁移原业务验证场景，完整 60 项 CLI/API 回归通过，包含授权、业务状态、任务返修、委派、Memory、进程重启和配置隔离。
- [ ] Spec 规划的文档提案提交、任务级配置分配和真实多 Agent 闭环验收继续推进。

### Phase 6 进度

- [x] Console 通用 Agent 类型、命令、启动参数、环境白名单与默认配置界面已调整，首次 Console 构建通过。
- [ ] 私聊、Spec、分叉及 TaskRun 的 ACP 协商配置选择器已接入，需继续完成群聊、配置联动、UI 历史和 Playwright 验收。
- [x] 输入框模型、强度、模式选项接入 Fake ACP Agent；浏览器验证 small 模型、low 强度联动、刷新持久化、390px 窄窗口下选择器无横向溢出，通过 1 项新增 Playwright 测试。
- [ ] 现有 55 项 Console 浏览器测试全量回归已启动，包含旧原生配置界面及旧 Fake Agent 输出的断言，继续迁移。


### Phase 7 进度

- [x] 真实 Pi ACP 通过生产 Rein daemon 的注册、能力探测与 Run 执行，流式回复 REIN_REAL_PI_OK，Run completed；Pi 的 YICLOUD_API_KEY 与代理环境通过显式白名单传递。
- [x] 第二轮全量 Rust 回归：13 项单元、2 项 ACP Client 契约与 60 项 CLI/API 全部通过。
- [ ] 全量 Playwright 初轮：7 项通过，10 项失败后达到试跑的失败上限。其余 38 项尚未执行。正在迁移 Fake Agent 输出与旧原生配置断言。
- [x] 真实 Codex ACP 2.16.1 通过生产 Runtime 注册、探测、只读 mode 配置、真实 Shell 调用 rein --help 并回复 REIN_REAL_CLI_OK，Run completed；代理环境显式白名单传递。
- [x] 第三轮全量回归（初步收口）：
  - Rust：`cargo +1.89.0 test --locked --lib`（14/14）、`--test acp_client`（2/2）、`--test cli -- --test-threads=1`（60/60）全部通过。
  - Console：`oxlint`（0 error / 7 warning）、`tsc -b`（0 error）、`vite build` 通过。
  - Playwright E2E（本机 Google Chrome + `fake-acp-agent`）：53/55 + 修复最后 2 处旧 Handoff 文本断言后复测通过，合计 **55/55** 全部通过。
  - 修复并收口的关键问题：排队指导 `turn_started` 后同步更新 `local_commands.ack` 为 `COMMAND_ACK_STATE_APPLIED`；前端 `instructionError` 与聊天气泡区分 `RECEIVED` / `APPLIED`；ACP 动态审批按钮按拒绝在左、允许在右（`Allow once` 居最右）排序；`ComposerConfig` 切换模型清理草稿 `thought_level` 并展示当前实际生效值；`GroupComposer` 切换需求时恢复 `@` 单目标对象；`test-server.mjs` 改用 `env_passthrough` 传递 `REIN_FAKE_CONSOLE` / `REIN_FAKE_TRACE` 避免脱敏克隆丢失；`fake-acp-agent` 补齐 `fixture-chat-references`。
  - 遗留依赖审查：`Cargo.toml`、`Cargo.lock`、`src/`、`tests/`、`console/`、`.github/` 已无 `a2alinker`、`NativeBackend`、`NativeControl`、`execution::proto`、`native_session_id` 引用，`git diff --check` 通过。
  - 文档同步：已更新 `docs/architecture.md`、`docs/agents.md`、`docs/cli.md`、`docs/development.md`、`docs/cli-testing.md` 与 `docs/acp-test-migration.md`。
- [x] 第四轮最终收尾与真实多 Agent 验收（2026-12-19）：
  - 死代码与警告清零：移除 `console/src/` 全部 `retired_remote` 类型守卫与死分支；将 `AgentChat.tsx`、`GroupComposer.tsx`、`ComposerConfig.tsx`、`TaskDetails.tsx` 中同步 `setState-in-effect` 改为 keyed/derived state，`oxlint` **0 error / 0 warning**；修复 `src/`、`tests/`、`experiments/acp/` 中全部 Clippy 警告，`cargo +1.89.0 clippy --all-targets --locked -- -D warnings` 通过。
  - 原型锁文件同步：`cargo update --offline --manifest-path experiments/acp/Cargo.toml` 后，`cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml` **10/10 通过**。
  - 真实多 Agent 隔离验收（临时 `REIND_HOME` + 临时 Git 仓库 + 缓存的真实 `codex-acp` / `pi-acp`）：
    - 探测：`codex-real`（`loadSession: true`，`model=gpt-6.2-sol`，`reasoning_effort=medium`，`fast-mode=off`，`mode=agent-full-access`，`collaboration_mode=default`）；`pi-real`（`loadSession: true`，`model=yicloud/DeepSeek-V4.1-Flash`，`thought_level=high`，`mode=high`）。
    - 真实 Coding 任务（`pi-real`）：创建 `hello.txt`（内容 `REIN_CROSS_AGENT_OK`），调用 `rein context checkpoint save`（记录 `pi-real` / `created hello.txt`），调用 `rein todo result submit` 返回 `status=done, state=completed`。
    - 真实动态配置与 Review 任务（`codex-real`）：强制启用 `mode=read-only`；`rein session config set --thought-level low` 将 `thought_level` 从 `medium` 切换为 `low` 且在 `effective_config` 中确认生效；Review 与对话轮次因上游账号额度耗尽（提示 `3:44 PM` 后重试）返回 `failed`，验证了 Rein 正确透传上游错误、不静默重建且不篡改工作区（`git status` 仅见 `?? hello.txt`）；`rein daemon stop` 干净退出。
    - 真实 Codex 只读 Review 与动态思考强度闭环复验（2026-12-19 16:03，37s 全部通过）：
      - `pi-real` Coding：`status=done, state=completed, outcome=passed`，写入 `hello.txt`（`REIN_CROSS_AGENT_OK`），Checkpoint（`pi-real` / `created hello.txt`）已保存。
      - `codex-real` 只读 Review：`status=done, state=completed, outcome=passed`，提交收据并生成 `task-3d48526f-f74a-44c8-aa84-2c6a3f4e5143-a1-review-handoff.md`，`git status` 仅见 `?? hello.txt`（未修改工作区）。
      - `codex-real` 动态配置：`CHAT_T1`（`completed`, `gpt-6.2-sol`, `thought_level=medium`, `mode=read-only`, 回复 `'REAL_T1'`）→ `rein session config set --thought-level low` → `CHAT_T2`（`completed`, `gpt-6.2-sol`, `thought_level=low`, `mode=read-only`, 回复 `'REAL_T2'`）；`rein daemon stop` 干净退出。
  - 最终单次全量回归：
    - `cargo +1.89.0 test --locked --lib`：**14/14 通过**
    - `cargo +1.89.0 test --locked --test acp_client`：**2/2 通过**
    - `cargo +1.89.0 test --locked --test cli -- --test-threads=1`：**60/60 通过**
    - Console `oxlint`（**0 error / 0 warning**）、`tsc -b`（**0 error**）、`vite build` 通过
    - Playwright E2E（本机 Google Chrome + `fake-acp-agent`）：**55/55 全部通过（2.4m）**

### Phase 8 执行记录

#### 2026-12-19 · Phase 8.1 复现基线与四入口预检

- **基线固化与独立 checkout**：将 Phase 1–7 工作区全部 87 个变更/新增文件（含 `src/acp/`、`src/context/`、`migrations/0005_acp.sql`、`migrations/0006_group_config.sql`、`experiments/acp/`、`console/tests/acp-config.spec.ts` 等）固化到本地 `acp` 分支提交 `760132f`（未合并 `main`、未推送远程）。随后克隆到独立临时目录 `/tmp/rein-p81-checkout` 执行全量验证。
- **测试命令与结果（独立 checkout）**：
  - Console `npm ci --no-audit --no-fund && npm run lint && npm run typecheck && npm run build`：`oxlint` **0 error / 0 warning**，`tsc -b` **0 error**，`vite build` 通过。
  - `cargo +1.89.0 check --all-targets --locked`：通过。
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过。
  - `cargo +1.89.0 test --locked --lib`：**14 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test acp_client`：**2 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test cli -- --test-threads=1`：**60 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml`：**10 passed, 0 failed, 0 skipped**。
  - Console `npm run test:e2e`（本机 Google Chrome + `fake-acp-agent`）：**55 passed, 0 failed, 0 skipped**（2.5m）。
- **四入口真实预检（隔离临时工作目录，仅握手与最小单轮探针，不替代 8.7 生产验收）**：
  - `@agentclientprotocol/codex-acp` 2.16.1：协商 **ACP v2**；`quota/status` 返回实时 `codex`（5h 0%、7d 45%）与 `credits` 池；`configOptions` 含 `model`/`reasoning_effort`/`fast-mode`/`mode`/`collaboration_mode`；v2 `state_update(idle)` 上报完整 `usage`（含 cachedRead/thought），`usage_update` 上报上下文（`used`/`size`），未上报费用；已确认双候选模型 `gpt-6.3-astra` 与 `gpt-6-luna` 均可用。
  - `pi-acp` 0.0.36 + `pi` 1.4.0（Node 24.20.0）：协商 **ACP v1**；未声明 `quota`；`configOptions` 含 `model` 与 `thought_level`（无标准 `mode`，仅 legacy `modes` 映射思考档位）；`usage_update` 上报上下文（`used`/`size`），未上报 Turn Token 与费用；已确认双候选模型 `yicloud/DeepSeek-V4.1-Flash` 与 `yicloud/Kimi-K3` 均可用（`yicloud/GLM-5.3` 上游返回 400）。
  - `OpenCode` 1.19.6（`opencode-ai@1.19.6 acp`）：协商 **ACP v1**；未声明 `quota`；`configOptions` 含 `model`（10 个免费模型）与 `mode`（`build`/`plan`）；v1 `PromptResponse.usage` 上报 Turn Token，`usage_update` 上报上下文与 `cost: { amount: 0, currency: "USD" }`；已确认双候选模型 `opencode/big-pickle` 与 `opencode/deepseek-v4.1-flash-free` 均可用。
  - `Gemini CLI` 0.74.1（`gemini --acp`）：协商 **ACP v1**；未声明 `quota`；`session/new` 因缺失 `GEMINI_API_KEY` 报错受阻，留待配置认证后复验。
- **发现的问题与环境说明**：本机用户 `~/.npm/_cacache` 存在权限受限子目录，独立 checkout 使用隔离 `npm_config_cache` 后 `npm ci` 正常完成。
- **下一阶段**：执行 Phase 8.2（解除 Review 角色与执行模式/共享锁的绑定）。

#### 2026-12-19 · Phase 8.2 / 8.3 / 8.4 Review 解耦、Skill/业务授权对齐与目录锁矩阵验证

- **主要代码修改**：
  - `src/execution/mod.rs`：新增统一规则 `directory_lock_mode(Option<Permissions>)`，仅显式 `Permissions::ReadOnly` 返回 `Shared`，其余（含 Review、Spec、Coding）均返回 `Exclusive`。
  - `src/local.rs` 与 `src/workflow/task_runtime.rs`：移除按 `RunRole::Review` / `RunRole::Spec` 强制只读、强制 `required_mode` 与共享锁降级；Workflow 调度预检与 Runtime 实际加锁共用 `directory_lock_mode`；`configuration` 指纹在显式 `ReadOnly` 下纳入 `read_only_mode`。
  - `src/acp/runtime.rs`：显式 `Permissions::ReadOnly` 下继续仅放行字面受限 `rein` 命令（补充 `checkpoint get|list` 并在单测断言拒绝 `todo result submit`、`cargo test` 与 shell 注入）。
  - `src/workflow/task_runtime.rs`、`src/platform.rs`、`skills/rein-platform/SKILL.md`、`src/agents/skills.rs`、`console/src/components/AgentSettings.tsx`、`console/src/components/WorkflowSettings.tsx`：对齐 Review 角色指令、CLI `--handoff-text` 帮助、Console 提示（移除"Review 只读模式"与"验收/规划共享锁"旧文案）；`platform.rs` 对 `todo result submit` / `todo review submit` 增加显式角色纵深校验。
  - `experiments/acp/src/bin/fake-acp-agent.rs` 与 `tests/cli.rs`：支持 `REIN_FAKE_NO_MODE` 与 Review 行为/授权测试夹具，新增 3 项集成测试（`acp_review_role_decoupled_covers_no_mode_writable_explicit_readonly_and_approval_denial`、`acp_review_business_auth_rejects_coding_submit_cross_task_and_expired_token`、`acp_directory_lock_matrix_for_writable_review_spec_readonly_cross_project_and_cancel`）。
- **测试命令与结果**：
  - `cargo +1.89.0 test --locked --lib`：**14 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test cli -- --test-threads=1`（含新增 3 项后合计 63 项：先跑全量 60/60，再跑新增 3/3）：**63 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过。
  - `cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml`：**10 passed, 0 failed, 0 skipped**。
  - Console `npm run lint && npm run typecheck && npm run build`：`oxlint` **0 error / 0 warning**，`tsc -b` **0 error**，`vite build` 通过。
- **发现的问题与修复**：验证失效令牌时确认 Rein 代理令牌环境变量为 `REIN_RUN_ACCESS` / `REIN_RUN_ACCESS_FILE`（已同时覆盖直传和租约文件两种失效路径均被服务端拒绝）。
- **下一阶段**：执行 Phase 8.5（全局进程容量配置、自动排队、独立 Probe 限流合并，以及彻底移除 Rein 自动 Git/工作区扫描与基线比较）。

#### 2026-12-19 · Phase 8.5 全局进程容量、自动排队、独立 Probe 池与移除自动 Git/目录扫描

- **主要代码修改**：
  - `src/lib.rs`：新增 `GlobalConfig` / `RuntimeConfig`，从 `<REIND_HOME>/config.toml` 加载 `[runtime].max_processes`（当时默认 4，现为 100）与 `[runtime].max_probe_processes`（默认 2），启动时严格校验正整数（拒绝 0、负数与非法类型）。
  - `src/execution/mod.rs`：重构 `ExecutionManager` 为统一目录锁与进程容量 FIFO 调度器（`reserve_or_queue` / `try_reserve` / `cancel_queued`），等待时不占用另一项资源，目录冲突时不阻塞无关项目并保留原排队顺序防饥饿，取消后立即释放。
  - `src/acp/pool.rs` 与 `src/acp/client.rs`：替换硬编码 `MAX_PROCESSES`，支持 LRU 空闲保活进程回收；新增独立 `ProbePool`（受 `max_probe_processes` 限制、按 `(agent_id, cwd, config_fingerprint, auth_scope)` 合并并发探测、超时/失败时强制回收进程组）。
  - `src/local.rs` 与 `src/workflow/{task_runtime,group_chat,coordination}.rs`：接入全局容量配置与自动排队（直接执行可见 `queued` 状态并支持排队期取消，工作流轮询维持 `fail_fast_if_busy` 与 `todo explain` 一致）；`probe_agent` 不再在异步探测期间占用 `operations` 锁，写缓存前复核配置指纹防止旧响应覆盖新配置；重启时清理中断队列避免重复执行。
  - 删除 `src/context/workspace.rs`，更新 `src/context/checkpoint.rs`、`src/local.rs`、`skills/rein-platform/SKILL.md`：彻底移除 Rein 自动 Git 调用、目录扫描、`workspace_baseline` 与 `workspace_snapshot` 采集；Checkpoint 新增可选 `--changes` 由 Agent 主动报告变更；恢复上下文仅传递 `working_directory`、历史、Checkpoint、Handoff 与 `spec_revision_matches`。
  - 新增单测（`global_runtime_config_defaults_custom_and_rejects_invalid_values`、`unified_scheduler_queues_fifo_skips_dir_conflict_without_starvation_and_cancels`）与集成测试（`acp_capacity_queue_orders_cancels_evicts_idle_and_probes_independently`、`acp_no_auto_git_or_workspace_scan_and_non_git_checkpoint_handoff_spec_revision`）。
- **测试命令与结果**：
  - `cargo +1.89.0 test --locked --lib`：**16 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test acp_client`：**2 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test cli -- --test-threads=1`：**65 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml`：**10 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过。
- **下一阶段**：执行 Phase 8.5.1（先统一设计 8.5.1 + 8.5.2 的 SQLite 迁移，再按 ACP v2 生命周期重构 Runtime 并同时支持官方 SDK 双版本 v2/v1 协商）。

#### 2026-12-19 · Phase 8.5.1 ACP v2 生命周期 Runtime 与官方 SDK 双版本协商

- **主要代码修改**：
  - `Cargo.toml` 与 `experiments/acp/Cargo.toml`：在锁定官方 SDK `agent-client-protocol = "=5.9.0"` 上启用 `unstable_protocol_v2`、`unstable_quota`、`unstable_end_turn_token_usage` 并同步离线 `Cargo.lock`。
  - `migrations/0007_v2_inbox.sql` 与 `src/store.rs`：一次性设计并落地 8.5.1 + 8.5.2 统一 SQLite 迁移，新增 `acp_session_state`、`acp_inbox_messages`（含 `(session_id, seq)` 与 `(session_id, idempotency_key)` 唯一约束）与 `acp_message_deliveries`（含 `(message_id, attempt_id)` 唯一约束），扩展 `acp_turns`（`session_id`/`protocol_version`/`origin`/`stop_reason`/`started_at`/`finished_at`）与 `acp_attempts`（`protocol_version`/`stop_reason`）。
  - `src/acp/protocol.rs`、`src/acp/client.rs`、`src/acp/pool.rs`、`src/acp/process.rs`、`src/acp/runtime.rs`：使用官方 SDK `Client.protocol_connector().with_v2(...).with_v1(...)` 实现双版本协商；对齐 v1 初始化能力 `session.configOptions.boolean` 使无损降级至 v1 优先复用原连接（`spawn_count == 1`）；新增 `ManagedSlot` / `ManagedTransport` 在 SDK 二次调用传输工厂时先强杀回收旧进程组再启动替代进程（`spawn_count == 2`）；实现 v2 `run_turn_v2`（支持 `PromptResponse.message_id` 与 `StateUpdate(Idle)` 乱序到达、运行中非阻塞并发 `Steer` RPC、独立后台状态机 `Unreported`/`Empty`/`Active`/`Anomalous`、后台超时与显式停止进程组清理、`ReplayComplete` 回放门控与 `BackgroundSessionEvent` 自主轮次观测）。
  - `src/local.rs`、`src/web.rs`、`src/execution/{events,mod}.rs`：持久化 `acp_session_state` 与自主轮次（`origin='autonomous'`、空 `prompt`、不虚构用户消息），新增 `GET /api/sessions/{id}/state` 并在 `session_config` 中返回 `session_state` 保持 CLI/API/Console 一致。
  - `experiments/acp/src/v2_agent.rs`、`experiments/acp/src/bin/fake-acp-agent.rs`、`tests/acp_client.rs`、`tests/cli.rs`：为 Fake ACP Agent 补充完整 `Agent.v2()` 模式与故障/后台/乱序/Steer/回放/自主轮次/无收据夹具，新增 3 项契约测试与 1 项生产 `reind` 集成测试。
- **测试命令与结果**：
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过（0 warning）。
  - `cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml`：**10 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --lib`：**17 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test acp_client`：**5 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test cli -- --test-threads=1`：**66 passed, 0 failed, 0 skipped**。
- **发现的问题与修复**：
  - 初测发现 SDK `ClientProtocolConnector` 降级至 v1 时 `spawn_count == 2`，排查 SDK `normalize_v2_initialize_params_for_v1` 确认其自动附带 `session.configOptions.boolean`，在 `Launch::v1_initialize_request` 对齐该能力后实现 `spawn_count == 1` 原连接复用。
  - 修复 `open_session_v2` 中 `ReplayComplete` 早于 `shared.turn` 注册导致未发出 `ReplayBoundary { replaying: false }` 的竞态。
- **下一阶段**：执行 Phase 8.5.2（统一 Session Inbox，分离 Queue / Steer / Notify / Stop 与 TaskRun SQLite 串行结算，迁移 Console 队列并做真机 v2/v1 验证）。

#### 2026-12-19 · Phase 8.5.2 统一 Session Inbox、Queue/Steer/Stop 分离与 TaskRun 结算

- **主要代码修改**：
  - `src/acp/inbox.rs` 与 `src/acp/mod.rs`：实现基于 `acp_inbox_messages` / `acp_message_deliveries` / `acp_session_state` 的统一 Session Inbox（`Queue` / `Steer` / `Notify`、幂等键去重、编辑保留 `config_snapshot`、撤回、重启时 `delivering`/`sending` 自动标为 `uncertain` 并暂停自动投递、人工确认/放弃解锁）以及严格按 Roadmap 五条规则执行的串行 SQLite `evaluate_task_settlement` 引擎。
  - `src/local.rs`、`src/workflow/task_runtime.rs`、`src/web.rs`、`src/platform.rs`、`src/http_cli.rs`：新增 `/api/sessions/{id}/inbox`（GET/POST/PATCH/DELETE/read/resolve/resume）与 `/api/sessions/{id}/stop` 接口及 `rein session inbox` / `rein session stop` / `rein session state` CLI；严格限制 `Steer` 仅允许在已验证的活跃 ACP v2 连接执行且拒绝冲突配置、绝不发送 `session/cancel` 或静默转为 Queue；显式 `Stop` 暂停自动投递并保留未发队列；`Workflow::send_session_inbox` 串行校验 TaskRun 状态/Attempt 身份与 Agent 间通信发送方及需求作用域授权。
  - `console/src/services/localService.ts`、`console/src/components/sessionInbox.ts`、`console/src/components/SessionInboxPanel.tsx`、`console/src/components/AgentChat.tsx`、`console/src/components/TaskRun.tsx`：将私聊与 TaskRun 的 Queue 迁入后端 Inbox，支持刷新恢复、CLI 同步、在线编辑/撤回、`uncertain` 确认、Stop 暂停与「恢复投递」按钮；v1 禁用 Steer 并提示改用 Queue，v2 运行中启用 Steer。
  - 新增单测（`acp::inbox::tests`）、2 项生产 CLI/API 集成测试（`acp_inbox_queue_steer_notify_stop_resume_edit_withdraw_restart_and_a2a_auth`、`acp_taskrun_inbox_settlement_matrix_receipt_queue_notify_stop_and_no_cross_attempt`）与 Playwright E2E（`console/tests/inbox-v2.spec.ts`），同步更新 `local-console.spec.ts` / `task-session.spec.ts` 中旧的 Stop 自动发送与 v1 Steer 断言。
- **测试命令与结果**：
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过（0 warning）。
  - `cargo +1.89.0 test --locked --lib`：**18 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test acp_client`：**5 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test cli acp_inbox_queue_steer_notify` & `acp_taskrun_inbox_settlement`：**2 passed, 0 failed, 0 skipped**。
  - Console `npm run lint && npm run typecheck && npm run build`：`oxlint` **0 error / 0 warning**，`tsc -b` **0 error**，`vite build` 通过。
  - Playwright E2E（`inbox-v2.spec.ts` + `task-session.spec.ts` + `local-console.spec.ts`）：**22 passed, 0 failed, 0 skipped**（协议日志确认 v2 Steer 零 `session/cancel`）。
- **四入口真实 Agent 生产 `reind` 验证（隔离临时 `REIND_HOME` + 临时目录）**：
  - `codex-real`（`@agentclientprotocol/codex-acp` 2.16.1）：协商 **v2**；运行中实时 `Steer` 成功返回 `state=accepted` 与独立协议 `protocol_message_id`（与 Rein 消息 UUID 分离），Run 正常 `completed`（`stop_reason=end_turn`）。
  - `pi-real`（`pi-acp` 0.0.36 + Node 24.20.0）：协商 **v1**；`Steer` 被拒绝并提示改用 Queue，`Notify` 持久为 `unread` 且不唤醒，`Queue` 正常投递完成，`Stop` 设置 `auto_dispatch_paused=true`。
  - `opencode-real`（`opencode-ai` 1.19.6）：协商 **v1**，生产 Run 正常 `completed`。
  - `gemini-real`（`@google/gemini-cli` 0.74.1）：因缺少 `GEMINI_API_KEY` 认证在探测阶段报错受阻，留待外部配置后复验。
- **下一阶段**：执行 Phase 8.6（移除全部 legacy `modes`/`session/set_mode` 回退、实现未探测新 Agent 打开私聊自动加载能力、重构输入框工具栏与「更多」搜索/分组/恢复默认及配置联动校验）。

#### 2026-12-19 · Phase 8.6 统一 ACP 动态配置与 Console 展示（自动化与 UI 收口）

- **主要代码修改**：
  - `src/acp/client.rs`：彻底删除 `legacy_mode`、`legacy_mode_option` 与 `SetSessionModeRequest` 回退路径；探测、新建与恢复均以官方 SDK `configOptions` 为唯一配置来源。
  - `src/acp/config.rs`：强化 `ConfigOverrides::validate_available`，对每个 Select 选项校验请求值是否仍在最新可选集合内，确保联动选项失效时立即拒绝或暂停排队投递，绝不静默替换。
  - `console/src/components/ComposerConfig.tsx`：打开私聊或会话选项缺失/缓存过期时自动触发探测（显示「正在加载配置能力…」占位、失败显示原因与「重试」按钮、刷新不覆盖用户草稿、切换 Agent 立即清理上一 Agent 选项）；工具栏直接展示 `model`/`thought_level` 及按 Agent 名称动态展示/隐藏的 `mode`；其余选项收进「更多配置」Popover（含搜索、描述、`<optgroup>` 分组与「恢复默认」）；联动失效时显式告警。
  - `experiments/acp/src/bin/fake-acp-agent.rs`、`tests/cli.rs`、`console/tests/acp-config.spec.ts`：新增 `REIN_FAKE_LEGACY_MODES_ONLY`、`REIN_FAKE_NO_CONFIG_OPTIONS`、`REIN_FAKE_SILENT_SWAP`、`REIN_FAKE_EXTRA_OPTIONS` 夹具及 Rust/Playwright 自动化测试。
- **测试命令与结果**：
  - Console `npm run lint && npm run typecheck && npm run build`：`oxlint` **0 error / 0 warning**，`tsc -b` **0 error**，`vite build` 通过。
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过（0 warning）。
  - `cargo +1.89.0 test --locked --test cli acp_config_removes_legacy_modes`：**1 passed, 0 failed, 0 skipped**。
  - Playwright `tests/acp-config.spec.ts`：**2 passed, 0 failed, 0 skipped**（覆盖未探测新 Agent 自动加载、失败重试、更多搜索/分组、无 `mode` 隐藏、仅 legacy `modes` 隐藏且默认可执行、Agent 切换隔离与 390px 窄屏）。
- **待在 8.7 完成的项**：ACP v1/v2 生产 Runtime 同会话真实模型 A → B 动态切换留待 8.7 统一执行并留存脱敏证据后勾选。
- **下一阶段**：执行 Phase 8.6.1（账户额度 Quota、会话上下文与费用、轮次 Token 用量去重与归属，以及 Console/CLI 展示）。

#### 2026-12-19 · Phase 8.6.1 账户额度、用量与费用

- **SDK 5.9.0 能力核对与字段缺口**：
  - `unstable_quota`：`quota/status` 返回 `QuotaSnapshot { pools: Vec<QuotaPool>, updated_at }`（含 `pool_id`/`label`/`state`/`meters`：`meter_id`/`label`/`window`/`used_percent`/`used`/`limit`/`remaining`/`unit`/`resets_at`）；同时支持 `quota/updated` 推送通知；按 `auth_scope` 隔离缓存与整份快照替换，缺口：仅 Codex 2.16.1 宣告支持，Pi/OpenCode/Gemini 均未声明，且无跨 Provider 统一重置文案（收到 `-32003` 时保留原始 `quota_reset_hint`）。
  - `unstable_end_turn_token_usage`（v1）与 `unstable_protocol_v2`（v2）：v1 通过 `PromptResponse.usage` 上报单轮 Token，v2 通过 `StateUpdate(Idle).usage` 上报单轮 Token；`Usage::new(total_tokens, input_tokens, output_tokens)` 附带可选 `thought_tokens`/`cached_read_tokens`/`cached_write_tokens`；会话上下文与累计费用通过 `SessionUpdate::UsageUpdate { used, size, cost }` 上报，不将上下文占用计入轮次累计 Token；v2 `StopReason::Error` 无对应 v1 变体，Runtime 改按 `stop_reason_label.starts_with("error")` 显式判定 `RunState::Failed` 并保留错误文本。
- **主要代码修改**：
  - `migrations/0008_quota_usage.sql` 与 `src/store.rs`：新增 `acp_agent_quota`、`acp_session_context`、`acp_turn_usage` 三张持久化表。
  - `src/acp/usage.rs`、`src/acp/{client,pool,runtime}.rs`、`src/execution/{events,mod}.rs`：实现整份快照替换与 `auth_scope` 变更标 `stale`、同币种单调累计费用差额（不外推、跨币种分列、重置后仅计增量）、按 `turn_id` 幂等归属去重（防回放/重连/分叉重复统计、`incomplete` 标记部分缺失）、`-32003` 额度耗尽状态与普通执行解耦。
  - `src/local.rs`、`src/web.rs`、`src/platform.rs`、`src/http_cli.rs`：新增 `/api/agents/{name}/quota`（GET + `/refresh`）、`/api/sessions/{id}/usage`、`/api/tasks/{id}/usage` 与 `rein agent quota`、`rein session usage`、`rein todo usage` CLI。
  - `console/src/components/UsageIndicator.tsx`、`AgentSettings.tsx`、`AgentChat.tsx`、`TaskRun.tsx`、`localService.ts`：新增账户额度面板与刷新按钮、输入框上下文占用按钮与可展开弹窗（会话累计 Token、部分统计告警、会话费用、逐轮执行明细、任务汇总），支持事件与状态变化实时刷新。
  - `experiments/acp/src/{v2_agent.rs,bin/fake-acp-agent.rs}`、`tests/cli.rs`、`console/tests/quota-usage.spec.ts`：新增多池/空快照/零值/刷新失败/无能力/额度耗尽、USD/EUR/重置/缺轮次用量夹具与端到端测试。
- **测试命令与结果**：
  - `cargo +1.89.0 clippy --all-targets --locked -- -D warnings`：通过（0 warning）。
  - `cargo +1.89.0 test --locked --lib acp::usage`：**1 passed, 0 failed, 0 skipped**。
  - `cargo +1.89.0 test --locked --test cli acp_quota_context_turn_usage`：**1 passed, 0 failed, 0 skipped**。
  - Console `npm run lint && npm run typecheck && npm run build`：`oxlint` **0 error / 0 warning**，`tsc -b` **0 error**，`vite build` 通过。
  - Playwright `tests/quota-usage.spec.ts`：**1 passed, 0 failed, 0 skipped**（覆盖额度刷新、多池展示、上下文占用、累计 Token、费用、执行明细、390px 窄屏与不支持/未知降级）。
- **发现的问题与修复**：
  - 发现 `AgentChat.tsx` / `TaskRun.tsx` 中 `<SessionUsageBadge>` 传入 `tick={visible.length}` 在首轮 Run 由 `RUNNING` 转为 `COMPLETED` 时未变化导致未重拉用量，改为基于运行状态与事件数的组合 key 后即时刷新。
- **下一阶段**：执行 Phase 8.7（通过生产 `reind` 复核四入口能力矩阵、无只读模式 Agent 承担 Review 的完整双 Agent 闭环，以及 ACP v1 与 v2 同会话真实模型 A → B 动态切换验收）。

#### 2026-12-19 · Phase 8.7 生产验收与交接复核

以下真实运行由 Gemini 执行，Codex 复核脚本、输出和源码。原始交接位于本机 `~/.gemini/antigravity/brain/1ef6fea0-c068-48c7-a70d-989bbe7eb9e4/`。参考 `handoff-phase8.md`、`scratch/phase87_ab.py`、`.system_generated/steps/1193/output.txt` 和 `.system_generated/tasks/task-1223.log`。后续验收应在仓库保存脱敏证据，避免依赖本机目录。

- **8.7-A** 见能力矩阵。三个入口完成生产执行，Gemini CLI 缺少 `GEMINI_API_KEY`，四入口完整验收待复验。
- **8.7-B** 两版均由 CLI 在同一会话切换，首两轮共用进程。下表按执行顺序列出 Run ID 前缀。请求与生效模型一致，第二轮及重启 reind 后第三轮均复述首轮标记，历史归属为 A/B/B。原脚本使用固定标记，后续每次复跑生成新标记。

| Agent / 协议 | Session | Run 前缀（A / B / 恢复） | 请求与实际模型、配置联动 |
| --- | --- | --- | --- |
| Pi ACP 0.0.36 / v1 | `4870e8cf-d642-4430-85bf-f2b4c22522f7` | `local-6ddf218a` / `local-1e786974` / `local-04f6bc7e` | `yicloud/DeepSeek-V4.1-Flash` → `yicloud/Kimi-K3`，high → medium，无 mode |
| Codex ACP 2.16.1 / v2 | `a0a2479a-bf83-4c38-88c2-0536cb7428fe` | `local-68ef436f` / `local-42bdf5db` / `local-855ea745` | `gpt-6.3-astra` → `gpt-6-luna`，思考选项 7 → 5，保持 low 与 agent-full-access，三轮均 idle / end_turn |

- **8.7-C 未通过** 流程到达第二轮 `ready_complete`，测试输出 `CALC_OK`。脚本从项目目录检查交接文件而失败，未执行最终确认。原临时目录已清理，无法追溯文件实况。依据 `src/workflow/mod.rs` 的 `task_dir` 及 `spec_runtime.rs` 的逐条件调度规则，路径错误已定位，三个 Review 尚需按轮次和条件核实。
- **Codex 专项复跑** 额度聚合由任一池耗尽改为全部池耗尽后，以下命令各通过 1 项，均无失败。仅代表筛选测试结果，未覆盖完整多池组合及全量回归。

```bash
cargo +1.89.0 test --locked --lib acp::usage
cargo +1.89.0 test --locked --test cli acp_quota_context_turn_usage
cargo +1.89.0 test --locked --test cli workflow_roles_sequence_handoffs_and_responsible_task_repair
```

#### Phase 8 收尾第一步 · 现场快照与额度专项

- 本地 `acp` 原 HEAD `760132f`，无暂存修改。核对 39 个已跟踪变更和 11 个新文件，包含两份 SQLite 迁移、SDK 夹具、Rust/Console 源码与测试。忽略的构建产物、依赖目录和测试输出未纳入；检查变更中的凭证引用与常见密钥格式，未发现密钥实值。`git diff --cached --check` 通过；完整现场本地提交 `b2484e3`（50 文件）。
- 新增 `quota_status_preserves_independent_pools_and_meter_cycles`，直接验证混合池、全部耗尽、未知池、空池、单池多周期、原始快照和重置时间。整体 `ok` 表示未确认全部池耗尽，不能据此推断特定模型可用。
- Rust 1.89.0 锁定依赖专项：`cargo +1.89.0 test --locked --lib acp::usage` 2 passed；`cargo +1.89.0 test --locked --test cli acp_quota_context_turn_usage` 1 passed；`cargo +1.89.0 test --locked --test cli workflow_roles_sequence_handoffs_and_responsible_task_repair` 1 passed。均 0 failed / 0 ignored；筛选外用例留待全量回归。
- 当前环境 `YICLOUD_API_KEY` 存在，`GEMINI_API_KEY` 缺失（只检查变量是否存在）。Gemini CLI 生产验收继续受阻，剩余真实双 Agent 验收可执行。

#### Phase 8 收尾第二步 · 真实双 Agent 闭环通过

- 生产 `reind`（`cargo +1.89.0 build --locked --bins`），随机端口、独立临时 `REIND_HOME` 和非 Git 项目。源码确认 `Workflow::task_dir` 使用 `REIND_HOME/specs/<task.directory>`，修改脚本而无须改动服务端。新增脚本检查每个任务 Handoff 清单非空、文件存在、内容非空及 `rein todo handoff --json` 内容一致。
- 第一次、第二次复跑退出 1：新增实际模型断言暴露原脚本 `default_model` / `default_thought_level` 字段不属于 `AgentConfig`，实际 Codex 使用默认模型。改为 `model` / `reasoning_effort`，并在检查业务收据之后等待 Run 终态。两次失败均保存脱敏诊断、停止隔离 daemon 并清理临时目录。第三次退出 0。
- Spec `c216a782-c231-41a6-bf32-2c1b9562f7f3`，Coding 使用 Codex `gpt-6-luna` / low / agent-full-access；Review 使用 Pi `yicloud/DeepSeek-V4.1-Flash` / high，探测确认无 mode。首稿独立测试退出 1，`expected 5 got -1`；返修后退出 0，`CALC_OK`。

| 角色与轮次 / 条件 | Task ID | Attempt ID | Run ID | 结果 |
| --- | --- | --- | --- | --- |
| Coding 首稿 attempt 1 | `ef4c9665-1218-4298-b62b-4b26bd6ec12b` | `068d6662-0004-499f-9ec3-2a22d4bc0685` | `local-86beaf8e-07a2-4155-9ae6-feeb9adf0740` | passed（故意错误的首稿） |
| Review round 1 AC-01 | `e78053a7-7784-4ec6-8f3b-f62778e1b752` | `6e9a4260-93ef-4dd4-a430-39cfcbde926f` | `local-0cac14a9-71c8-48f4-99ba-c9a776d45cbe` | failed，退出 1，责任任务为原 Coding |
| Coding 返修 attempt 2 | `ef4c9665-1218-4298-b62b-4b26bd6ec12b` | `d28f081c-6ea7-4e29-8032-b7ba4a55c1a2` | `local-be454d1d-418f-4aec-9995-e5514f764ea9` | passed，退出 0 CALC_OK |
| Review round 2 AC-01 | `90a1fca5-e3de-4fd9-8dbb-a34cbd6e4ac6` | `53bc8807-f999-44b8-934d-cb223ff25446` | `local-38e8c552-f94a-41fb-a4b4-fae0da5aaa0f` | passed，AST + CALC_OK |
| Review round 2 AC-02 | `2e46b04a-246e-453f-9b7a-7e712b44f667` | `f28c63ec-28cb-47b4-af73-9fbfe281b035` | `local-90e5e961-f4d5-41ef-bc40-ff04dede5d5c` | passed，退出 0 CALC_OK |

- 三个 Review 均 `superseded=false`，每轮每条件唯一，第一轮首项失败后停止继续审查，第二轮两项通过，符合 `spec_runtime.rs` 调度规则。原 Coding 的两份 coding 和一份 repair Handoff、三份 Review Handoff 共 6 份全部通过文件和 CLI 内容校验。`rein spec complete --json` 成功，重新查询最终 `phase=complete, round=2`。
- 真实运行脚本 `scripts/acceptance/phase87_c.py` 已完成；同目录 A/B 脚本已参数化，待复跑验证。Gemini 认证仍缺失。

- A/B 参数化脚本复跑退出 2（可用入口断言全部通过，Gemini 缺认证保留阻塞）。随机标记、同会话 A/B、重启恢复、轮次模型归属及 v2 `idle/end_turn` 均通过。Codex 额度主池 available（5h 20%、7d 48%）、credits exhausted，整体 `ok`；Pi/OpenCode `unsupported`；Gemini probe 400 / quota query_failed。

| 入口 | Session ID | Run ID 前缀 A/B/恢复 | 实测 |
| --- | --- | --- | --- |
| Pi v1 | `21a206c7-c98d-4918-acce-57b1017fe948` | `local-f38f3ea8` / `local-252b42a7` / `local-e49e815d` | DeepSeek-V4.1-Flash → Kimi-K3，high → medium；三轮上下文连续，用量未知 |
| Codex v2 | `9aed5fd3-7fa9-4953-9a49-3dc755ee2afe` | `local-63deb7c7` / `local-3717bf71` / `local-401acc57` | gpt-6.3-astra → gpt-6-luna，思考选项 7 → 5，medium；三轮 Token 14903 / 24365 / 24489，历史 A/B/B |
| OpenCode v1 | `13053ab5-5c28-425f-a4cd-cb2f873fa750` | `local-8ca8f717` | OPENCODE_PROD_OK，total 8392，上下文 8385/200000，累计费用 USD 0.0 |

- 8.7-C 脱敏脚本及记录提交 `e538051`。A/B 已复跑验证其可执行性，8.7 整体仍保留 `[ ]`（Gemini 缺密钥）。

#### Phase 8 收尾第三、四步 · 首轮全量回归与独立审查

首轮使用生产构建产物，先构建 Console 再构建 Rust。所有命令使用本仓库夹具及隔离测试目录。

| 命令 | 实际结果 |
| --- | --- |
| Console `npm ci --no-audit --no-fund && npm run lint && npm run typecheck && npm run build` | 通过，lint 0 error / 0 warning；Vite 有 bundle 大小提示 |
| `cargo +1.89.0 check --all-targets --locked` | 通过 |
| `cargo +1.89.0 clippy --all-targets --locked -- -D warnings` | 通过 |
| `cargo +1.89.0 build --locked --bins` | 通过 |
| `cargo +1.89.0 test --locked` | lib 20/20，ACP Client 5/5，CLI 69 passed / 1 failed / 0 ignored |
| `cargo +1.89.0 test --locked --test cli -- --test-threads=1` | 70 passed / 0 failed / 0 ignored |
| `cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml` | 10 passed / 0 failed / 0 ignored |
| `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=<local Chrome> npm run test:e2e`（Console） | 58 passed / 0 failed / 0 skipped |

独立源码审查及专项复验：

- `7d640a0`：并发 CLI 的 A2A Notify 返回 SQLite `database is locked`。WAL 下延迟读事务升级写事务会遇到快照竞争。Inbox 及累计用量写事务改用 `BEGIN IMMEDIATE`，新增 48 个并发写入者的顺序和幂等专项 1/1 通过，原 CLI Inbox 场景复验通过。
- `576a63f`：Probe 首个等待者取消会丢失结果发布者并遗留在途合并条目；改为池持有独立执行任务与容量 Permit，取消调用者回归通过。SessionPool 关闭时保持容量锁直至进程组回收，调度 Permit 发送竞争失败不再在持锁状态下递归锁定。
- 同提交：后台活动计入调度容量和目录锁，允许同会话复用，明确停止及超时释放；新增调度单元、生产 daemon Fake ACP 背景容量 CLI 专项各 1/1 通过。回放缺少 `ReplayComplete` 时拒绝继续 Prompt，增加回放边界断言；迟到 Steer 绑定当前轮次，拒绝进入下一轮，实际 ACP Client 7/7 通过。
- 同提交：Queue 的一条投递在 Run 持久化事务内绑定实际 Attempt，按 v2 初始插入回执记录协议消息 ID，区分 Steer；计入实际 Turn，不在后续回执后重复插入。Stop 与领取后的 Run 创建串行校验暂停状态，重启继续保留不明消息；队列默认配置快照也不再被后来 desired 覆盖。CLI Inbox 和 TaskRun 矩阵专项复验通过。
- 同提交：允许显式 `task_id` 伪造目标 Session 关联会绕过跨需求 A2A 权限判断。用实际目标 Session 的业务关联校验 caller 指定的任务，并增加持有效令牌伪造跨需求任务的拒绝断言；已通过。任务已有数据库最终收据但 Handoff 物化失败时保留已接受的 Queue 和 Run 关联，恢复存储后重试物化，新增 CLI 1/1 通过。已重新核对 Review/Coding 收据的角色、当前 run、状态与责任任务检查。
- 同提交：Probe/Quota 原授权 ID 仅包含环境变量名，值变化可能显示上一账号数据；改为基于实际环境及引用的指纹，校验迟到 Probe 及运行额度推送授权范围，重置提示限定授权。累计费用初次上报缺少基线及同一轮次币种变化不能推算执行费用，补充零值基线夹具、未知归属及不同币种断言。额度及费用专项（3 个 usage 单元、1 个 CLI）通过。
- 同提交：历史 Run 未持久化 Spec Revision，应用新计划后手动保存旧 Run 的 Checkpoint 会误标为新版本。保存 Run 的执行版本，Queue 同任务接力携带版本，历史缺字段保持未知，并在计划修订集成测试中核对旧版本 Checkpoint；1/1 通过。
- `48f4023`：技术文档同步 architecture、agents、cli、development、cli-testing、acp-test-migration；CI 加入独立 ACP 实验测试。`3fab2b7`：真实验收日志进一步脱敏本机路径。
- 下一步：以最终候选提交的独立 checkout 执行全量回归，复跑真实 8.7-C 及 A/B（Gemini 仍缺认证）。重复执行用例不计入独立测试数。

- `fa93d55` 独立 checkout 首轮并发验证：lib 23/23，ACP Client 7/7，CLI 71/72。失败为旧的生命周期场景在断言 anomalous 后试图马上启动另一同目录 Session，新的后台目录锁正确将其阻塞。旧场景的启动前置条件已补强为断言 queued，显式 Stop 异常后台后继续原自主轮次与业务收据断言；专项复测 1/1 通过。
- Console 独立审查：实际界面此前没有分别呈现前台与后台状态，无法在无前台 Run 时显式停止后台，未展示 Notify，Steer 未决显示缺口。新增前后台及协议状态、后台停止、通知读取、未决 Steer 和暂停恢复入口；额度面板 Agent 切换使用独立组件实例，版本检查避免迟到查询覆盖新结果，Inbox 查询失败提示可见。Playwright `tests/inbox-v2.spec.ts tests/quota-usage.spec.ts` 3/3 通过（含 390px）。最终代码变更后再从新候选提交独立全量复验。

#### Phase 8.8 候选复验过程

- `fa93d55` 独立 checkout 串行 CLI 同一后台场景 71/72，已按上文补强前置条件。独立 ACP 实验 10/10。Playwright 下载独立 Chromium 成功后 57/58，角色配置用例在窗口缩放及截图后 Escape 未关闭仍在前台的设置 Dialog。保持 Escape 操作与原角色标签断言，先显式聚焦实际关闭按钮并断言聚焦，Escape 后确认 Dialog 已关闭。
- 新候选 `a0e34eb` 独立 checkout：Console lint/typecheck/build、Rust check/clippy/build 通过；锁定 Rust 并发全量 lib 23/23、ACP Client 7/7、CLI 72/72。串行 CLI 71/72，失败为容量/Probe 测试共享 Trace 的 initialize 计数 2（期望 3）。夹具此前通过多段 `writeln!` 写一条 JSON，多个 Agent 共同 append 时可能交错；Run 的 `running` 也先于实际握手。改为先序列化完整 JSON 再追加，明确等待两个活跃连接实际协商 v1，先断言已有两次握手再验证并发 Probe 第三次握手。专项 1/1 复验通过，保留原精确计数断言。独立 ACP 实验 10/10。
- `a0e34eb` 生产 `reind` 8.7-C 再次真实通过（脚本退出 0），Spec `3c0b9ea0-55d5-411a-9084-5b5fd012c53c`。首稿 `expected 5 got -1` 退出 1，Repair 后 `CALC_OK` 退出 0，两个条件复审、六份 Handoff 文件与 CLI 内容和最后 `phase=complete, round=2` 全部断言通过。
- 8.7-A/B 再次真实通过可用入口（退出 2 仅表示 Gemini 缺认证）：Codex v2 Session `e64adea0-5198-417f-b19e-289fe53567b5`，Run `local-8fcfa258` / `local-3827c109` / `local-18402ec9`，gpt-6.3-astra → gpt-6-luna，A/B/B，Token 14903 / 24339 / 24439，三轮 idle/end_turn。OpenCode v1 Session `43de5d7d-0507-498e-8734-d3732f953a2c` Run `local-d33dd58e`，total 8522、上下文 8378/200000，累计 USD 0.0；未确认轮次费用基线时执行费用未知，符合费用归属要求。Pi v1 恢复与切换断言亦通过。
- `859f433`：补充真实 8.5.2 回归脚本 `scripts/acceptance/phase852_inbox.py`，使用 `a0e34eb` 独立候选的生产 `reind`（退出 0）。Codex v2 Session `805a4cd9-bcc9-4a33-8bf0-12e34e14daf8`，base `local-93c6cb1c`，Steer Rein `4d70203c` / 协议 `10c234c0`，回执标记 steer 并在当前 Run 输出验证标记，Queue `2d56ef65` / 独立 Run `local-5df130a4` 完成且仅一份 acked 投递。Pi v1 Session `f777aebd-124c-43d5-a90f-1efbbc5838bd`，拒绝 Steer，Notify `feba4599` 保持 unread 无投递，Stop Run `local-eee35482` cancelled，Queue `f2d62034` 保留，恢复后 Run `local-826d5a94` completed。
- 上述真实回归之后的改动仅涉及测试夹具、测试操作及本页记录，生产 Rust/Console 源码保持与 `a0e34eb` 一致；最终候选仍须完整独立复跑以确认所有自动化在同一提交通过。

- `8afb82d` 独立 checkout 全量实际通过：Rust 1.89.0 check/clippy/build（0 warning）；lib 23/23、ACP Client 7/7、并发 CLI 72/72、串行 CLI 72/72、独立 ACP 实验 10/10；隔离 Chromium 安装及 Playwright 59/59。容量回归再连续执行 3 次均通过。所有测试 0 failed / 0 ignored / 0 skipped。
- 独立审查继续核对前台周期之间的 `ConfigOptionUpdate`：v1/v2 原回调只处理当前 Turn，空闲配置通知被直接丢弃，可能造成后续配置实际值与显示不一致。修复将通知限定在实际会话，同步更新 live options；持久化仅更新 Session effective/revision，用当前连接轮次校验防止迟到通知覆盖新 Run，Agent Probe 缓存保持独立。自主 Turn 保存当时有效配置，实际用量按模型归属，并正确识别 error/cancelled/未知停止原因。新增 v1/v2 空闲配置通知 CLI 及自主轮次模型用量断言，Rust 1.89.0 Clippy 和 2 项专项测试均通过。此生产路径修改需要再执行最终候选全量及真实验收。
- 真实 C 复验曾产生独立临时校验文件，已核对内容与运行时间后定向清理。脚本显式配置隔离 `TMPDIR`，并在验证设计中要求临时校验文件限于本次测试目录。


#### 2026-12-20 · Phase 8.8 最终候选质量报告

**本地生产候选 `fd260f92b05e3e551c01e46a1892cadcfa2f1e88`。** 从该提交建立独立 detached checkout，使用 Rust 1.89.0（`29483883e`）、隔离 npm 缓存及独立 Chromium 下载目录。先 Console 构建、再 Rust 嵌入资源构建，Playwright 使用该 checkout 的生产 `reind` 和仓库内夹具。`ea791b8` 只修正真实验收脚本，生产 Rust/Console 与自动化测试源文件相对候选无变动，真实 C 重跑使用同一候选二进制。下述结果来自这轮完整验收，未混用前轮通过计数。

| 最终命令 | 通过 | 失败 | 跳过 / ignored | 说明 |
| --- | ---: | ---: | ---: | --- |
| `npm ci --no-audit --no-fund`（console） | 1 | 0 | 0 | 独立安装 266 个包 |
| `npm run lint && npm run typecheck && npm run build`（console） | 3 | 0 | 0 | lint 0 error / 0 warning，TypeScript 0 error，Vite 有原有 bundle 大小提示 |
| `cargo +1.89.0 check --all-targets --locked` | 1 | 0 | 0 | 通过 |
| `cargo +1.89.0 clippy --all-targets --locked -- -D warnings` | 1 | 0 | 0 | 0 warning |
| `cargo +1.89.0 build --locked --bins` | 1 | 0 | 0 | Console 之后重建 |
| `cargo +1.89.0 test --locked` · lib | 23 | 0 | 0 | 单元测试 |
| 同上 · `acp_client` | 7 | 0 | 0 | 双版本 SDK 契约 |
| 同上 · `cli` | 73 | 0 | 0 | 默认并发 CLI/API |
| `cargo +1.89.0 test --locked --test cli -- --test-threads=1` | 73 | 0 | 0 | 串行复验，69.53s，不重复计入总数 |
| `cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml` | 10 | 0 | 0 | 独立协议实验 |
| `npx playwright install chromium`（console） | 1 | 0 | 0 | Chromium Headless Shell 156.0.8078.4 / Playwright v1248 |
| `npm run test:e2e`（console） | 59 | 0 | 0 | 2.4m，全量浏览器测试 |

共 **172 项不同自动化测试**（Rust 103 + 独立 ACP 实验 10 + Playwright 59），全部通过。串行 CLI 73 项单独复验通过。构建、静态检查和浏览器安装单独列出，不计为测试用例。远端 GitHub Actions 未触发（用户约束禁止推送）；本地已运行同 CI 命令，`.github/workflows/ci.yml` 已加入独立协议实验。

**最终真实生产验收。** 8.7-C 首次运行 `32f4bf8b-383f-4110-9447-9cae88e24585` 到达 Coding，Agent 将故意失败的首稿提交为 `outcome=failed`，Rein 正确暂停，未进入 Review。确认 SQLite/业务结果显示首稿已生成且测试故意失败后，结束隔离 daemon，修正脚本首稿 fixture 的收据语义（`ea791b8`）。首稿应完成故意失败的任务夹具并如实报告测试失败，实际验收由 Review 判定。未修改 Rein 的结算逻辑或文件断言。重跑退出 0，Spec `28255f1b-c3d0-44cd-9211-3bdee34bf762`，首稿退出 1（`expected 5 got -1`），返修后退出 0（`CALC_OK`）。编码实际模型 `gpt-6-luna` / low，Review 实际模型 `yicloud/DeepSeek-V4.1-Flash` / high，Pi 无 mode。如下所有有效 Review `superseded=false`，第一轮 AC-01 唯一任务失败并指向原 Coding，第二轮 AC-01/AC-02 各一项通过。六份 Handoff 的清单、文件、内容及 CLI 读取一致，最终 `rein spec complete` 后 `phase=complete, round=2`。

| 任务/轮次 | Task ID | Attempt ID | Run ID | 收据 |
| --- | --- | --- | --- | --- |
| Coding attempt 1 | `d74eb376-77d3-4ac9-827b-a7f00e02fb21` | `b1cbaf33-f2e1-45a1-831c-2f7a3a9c6130` | `local-9706ccd2-f2d8-4846-b3d4-b81014f339d2` | passed（夹具首稿本身完成，测试故意不通过） |
| Review round 1 AC-01 | `b0d2acd4-a9c4-4d50-9ae4-a82232750287` | `02bcbfbb-049a-4e3b-8f3b-f0208293dcc8` | `local-33c683a9-c2ee-49a1-9be5-4c9378918418` | failed，退出 1，责任任务为原 Coding |
| Coding attempt 2 | `d74eb376-77d3-4ac9-827b-a7f00e02fb21` | `25590b33-16b7-4b6d-8ff0-c46f49f999f2` | `local-164a1835-e6dd-48e4-a4f3-8f11b96144ea` | passed，CALC_OK |
| Review round 2 AC-01 | `6c31b82a-48b1-4ef6-8ba8-30f5e9c15935` | `60b6f8e9-91f5-40c9-b280-d9579d41c6d6` | `local-82e9c0ec-1493-4a12-81bd-ae1956a661cd` | passed，源码、编译、多个输入与 CALC_OK |
| Review round 2 AC-02 | `ad5c8bc8-6a07-40fe-85a3-ad25281fbf62` | `b9460639-40e6-4461-873a-8480b42887a5` | `local-c026a92c-91b8-41ce-a258-5330aca6b56b` | passed，新解释器退出 0，CALC_OK |

8.7-A/B 生产脚本退出 2，三个已认证入口和模型切换全部断言通过，退出 2 专门表示 Gemini 认证缺失。每次新随机标记，模型实际生效与历史 A/B/B 一致，首两轮进程复用，重启仍能引用首轮标记。Codex 主池 available（5h 24%、P7D 4%）、credits exhausted，整体 status=ok；Pi/OpenCode 额度 unsupported，OpenCode 会话累计 USD 0.0、缺轮次费用基线故该执行费用未知。

| 真实入口 | Session ID | Run ID 前缀 A/B/恢复 | 实际配置与用量 |
| --- | --- | --- | --- |
| Pi ACP 0.0.36 / v1 | `c304daa0-9015-4b0d-a2c9-dbf8ea5ca23c` | `local-1bbdcc0e` / `local-44c1d37b` / `local-60af474c` | DeepSeek-V4.1-Flash/high → Kimi-K3/medium，三轮 completed，2283/250000，上游未上报 Turn Token |
| Codex ACP 2.16.1 / v2 | `1a8ff816-49a3-42d5-942c-8a10d478fec9` | `local-cfde79b5` / `local-3c49f4fe` / `local-038aea89` | gpt-6.3-astra → gpt-6-luna，配置联动、三轮 idle/end_turn，Token 14899 / 24333 / 24398 |
| OpenCode 1.19.6 / v1 | `f1055b88-c803-414d-b396-3a2a18767a74` | `local-665088a0` | OPENCODE_PROD_OK，total 8352，context 8345/200000，USD 0.0 |
| Gemini CLI 0.74.1 | — | — | probe HTTP 400，quota query_failed，缺 `GEMINI_API_KEY`，真实 Run 未执行 |

8.5.2 真实 Inbox 生产回归退出 0。v2 Codex Session `59ac8ee1-d5d2-46ff-970b-7e2b17c9b1a0`，首轮 `local-cbfb254d`，Steer Rein `a400a79e` / 协议 `e5683739` 独立 ID，当前 Run 确认接收并实际输出随机标记；Queue `5093c921` 独立 Run `local-99487ffe`，一份 acked 投递且协议 ID 关联。v1 Pi Session `86186b3e-e6da-4fc3-8dd4-6b2960d920ba`，Steer 明确拒绝，Notify `430484a6` unread、无投递；Stop `local-ba1f5ca1` cancelled，保留 Queue `60ca5781`，resume 后 `local-cae339f1` completed。实际 v2 Steer 与 Queue 不互抢，v1 不伪造协议插入回执，Notify 不唤醒。

**发布复核结论。** 已实现、回归通过的本地检查项全部收口。Phase 8 历史执行记录中 Phase 5–7 的试跑未完成勾选保留历史语义，对应业务及 Console 回归已由后续执行记录覆盖。当前实际未完成项为 8.5.2/8.7-A 的 Gemini CLI 生产执行，缺少认证，不能以 initialize 握手或 Fake Agent 替代。真实 Codex quota 推送能力已声明，短真实请求未触发通知；自动化覆盖整份快照推送、授权隔离与额度/用量边界。远程 CI 未执行，因本地提交约束未推送。本地 `acp` 分支工作已固化；候选完整自动化及上述可用真实场景均通过。**暂不建议合并 main**，发布条件要求第四个真实入口生产执行完成后方可确认。未合并、未推送、未发布版本。不修改 main，保留 Gemini 待验收标记。


## Phase 9 可靠性与调度收敛

延续 Phase 8 的 ACP v1/v2 生命周期与业务 Receipt 规则，收口五项 P1。

| 编号 | 修复 | 回归验收 |
| --- | --- | --- |
| P1-01 | Steer 授权与 Message/Delivery 预留在 Workflow 锁内完成，ACP 回执等待移至锁外并由独立任务完成。通过 generation 绑定当前 Worker 执行周期。 | 延迟 Steer ACK 期间其他 Workflow 查询正常返回 |
| P1-02 | daemon 启动 Inbox Dispatcher，监听状态通知并每秒扫描可投递队列。 | 自主 Turn 进入 Idle 后自动派发，重启时扫描既有 Queue |
| P1-03 | 进程 Ledger 回收后重置遗留前台与 replay 状态并暂停，未决投递进入 Uncertain。Resolve 与 Resume 后恢复派发。 | 模拟 unknown/replay 崩溃边界，Resume 后队列继续 |
| P1-04 | Steer 预留、Queue 失败回滚与 Run 终态对应 Delivery 采用事务，定期修复无主领取和遗留终态投递。 | 事务回滚后 Delivery 保持原状态，提交后重启不会将成功消息标记 Uncertain |
| P1-05 | 普通 Inbox 与 TaskRun 共用事务准入和 FIFO 领取，任务 Receipt 与 Attempt 由 Workflow 裁决。 | running、unknown、requires_action、replay 状态均阻止两条路径派发 |

派发以 SQLite 的 Queue 和 Delivery 为持久化依据。普通 Inbox 由 Dispatcher 驱动，TaskRun 由 Workflow Tick 驱动，二者复用同一准入函数。显式 Run Control 指令保留当前 Run 内有序执行及 Interrupt 行为。故障恢复保持已接受消息的事实及人工确认边界。

架构和生命周期图见 [当前架构](architecture.md#派发并发隔离与恢复)。

自动化验收使用 v1/v2 Fake Agent 与 SQLite 故障边界模拟，真实 Agent 发布验收延续 Phase 8 的独立要求。

复查补充了以下边界。

- Stop 和执行完成并发时，同一 Attempt 的迟到取消可幂等确认，过期 Attempt 仍会被拒绝。测试 Agent 读取工作目录的 hold-task 标记，确保测试在任务运行中发出控制请求。

- HTTP 端点就绪后启动派发器，关闭时等待其退出。v2 Worker 在发放令牌前等待自主轮次结束，发出 Prompt 前再次核对状态。
- 进程回收后清除遗留清理锁，恢复尚在等容量的 Queue，已开始且缺少确认的投递保持人工确认。
- 持久化任务会话归属，拒绝重试后的旧会话投递。按同一任务尝试的 Delivery 修复快照中断导致的 Run 关联丢失。删除会话时一并清理 Inbox。

新增回归 `late_stop_is_idempotent_only_for_the_finished_attempt`、`recovery_distinguishes_capacity_waiters_from_started_deliveries`、`live_autonomous_turn_gates_next_prompt_before_observer_persistence`、`shared_dispatch_gate_recovery_and_transactional_settlement` 与 `acp_inbox_dispatch_recovers_and_slow_steer_does_not_lock_workflow` 覆盖共享准入、事务回滚、过期领取、自主轮次和恢复，以及回执等待期间的业务隔离。`cargo test --locked` 全量 Rust 测试通过 112 项（27 项单元测试、8 项 ACP Client 集成测试、77 项 CLI/daemon 集成测试）。独立 ACP 实验 `cargo test --locked --manifest-path experiments/acp/Cargo.toml` 通过 10 项。

### Phase 10 — 统一 Agent 能力和展示接口

- [x] Agent API 返回统一的 `capabilities`，覆盖 Steer、会话恢复、Quota、配置类别和队列能力。
- [x] Session API 返回 `available_actions`，由后端判断运行中指导、停止后台工作与恢复自动投递的可用性。
- [x] 前端移除协议版本与 Worker 生命周期的操作判断，使用能力与操作可用性展示界面。
- [x] 后端统一会话历史缺失错误码 `session_history_missing`，前端展示 API 的错误消息。
- [x] 在 API 读取边界合并部分工具更新，统一文件变更数据及旧的 Shell 调用描述，前端仅渲染。
- 回归覆盖 v1/v2 能力与操作状态、未知能力、历史工具更新、Diff 行号及错误分类，保留已有 ACP 流程回归。

验收记录：

- `cargo test --locked -- --test-threads=4`：31 项单元、8 项 ACP Client、77 项 CLI/daemon 回归。
- `cargo test --locked --manifest-path experiments/acp/Cargo.toml`：10 项协议回归。
- Console TypeScript 类型检查和 5 项相关 Playwright 回归（ACP 配置能力、动态模式、历史工具及文件变更）。
