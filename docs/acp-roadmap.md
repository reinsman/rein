# Rein ACP 架构重构计划

## 目标与范围

开发分支为 `acp`，稳定基线为 `main`（a87b09a）。ACP 是唯一执行协议，使用官方 Rust SDK。产品和 Runtime 按 ACP v2 生命周期设计，执行层同时支持 v1 和 v2，每条连接优先协商 v2。允许重写执行层和数据库，开发使用独立数据目录，保留原数据备份。无需多协议 Adapter Registry、旧配置升级、原生会话兼容或自定义执行通信协议。

| 保留并适配 | 重构 | 删除 |
| --- | --- | --- |
| Project、Requirement、Spec、Todo、Delegation、Coordination、Memory、Audit、CLI、Console | Agent Registry、Session、Inbox、Run、Attempt、Turn、事件、审批、配置界面、账户额度与用量统计、Chat Fork | a2alinker、NativeBackend、NativeControl、execution/proto.rs、原生 fork、Codex/Pi 私有协议、原生会话文件解析、Provider 配置托管、外部测试仓库 |

当前计划见 [Phase 8](#phase-8-review-角色调整与发布验收)。Phase 1–7 保留当时的实现与验收记录，只读 Review、工作区快照和旧版模式回退均为历史方案。现行要求以本页架构和 Phase 8 为准。

## 架构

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

- 单个活跃 Session 独享进程，有限期保活。初始建议空闲 TTL 300 秒、启动和初始化各 30 秒、取消宽限 10 秒、退出宽限 5 秒，单轮和审批超时可配置。实际值由 Phase 1 校准。
- 每个 `reind` 实例通过全局配置 `[runtime].max_processes` 限制 ACP 会话进程总数。所有项目和 Agent 共享上限，运行中与空闲保活进程均计入。配置值须为正整数，未配置时沿用 4。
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

状态：待实施。以下项目按执行顺序排列。

- [ ] **8.1 复现基线**：在独立 checkout 验证新增模块、迁移与测试夹具完整，记录 Rust、ACP 实验、CLI/API、Console 和 Playwright 回归结果。
  - [ ] 预检四个真实入口的版本、认证、候选模型与额度可见性，填写下方能力矩阵。提前准备 v1、v2 各两个可用模型。未上报额度不代表额度不足，预检不能替代 8.7。
- [ ] **8.2 解除角色与执行模式的绑定**：移除运行时按 Review 强制只读、自动拒绝工具或限制 Agent 选择的逻辑。保留显式配置、用户审批与取消路径。检查新建、恢复、重试及配置覆盖行为。
  - [ ] 同步移除 Review 与 Spec 按角色申请共享锁的路径。验证显式只读时受限的 Rein CLI 仍能按授权提交本任务的 Checkpoint 和 Review 收据，需审批时尊重拒绝，不扩大通用命令权限。
- [ ] **8.3 对齐 Skill 与业务授权**：更新 Review 指令、CLI 帮助和 Console 提示。允许按 Agent 策略用文件或内联文本提交 Handoff。验证越权提交 Coding 结果、跨任务操作及失效令牌均被服务端拒绝。
- [ ] **8.4 验证 Review 行为**：用 Fake Agent 覆盖无 mode、非只读 mode、显式只读和审批拒绝。验证允许写入时可运行测试、生成报告并提交收据，限制执行时能报告验证缺口且不自动提权。
  - [ ] 验证同目录两个可写 Review、Review 与 Spec 互斥，两个显式只读任务可共享。覆盖跨项目目录冲突、取消释放与调度预检一致性。
- [ ] **8.5 实现全局进程容量配置与自动排队，验证运行与恢复**
  - [ ] 用全局配置替换硬编码的 `MAX_PROCESSES`，验证默认值、自定义上限、非法值和跨项目共享容量。
  - [ ] 验证会话池满载时探测仍可完成，同范围请求合并、不同授权隔离、超时和失败后进程回收。验证两个上限及合计上限，目录冲突时无关项目可前进，取消后不遗留锁或容量。
  - [ ] 将上限设为 2，保持两个会话忙碌，依次提交另外三个会话并取消中间一个。验证等待状态可见、其余两个按顺序自动启动、已取消请求不执行，会话进程数始终不超过 2。
  - [ ] 验证空闲保活进程可及时回收，任务完成、取消、超时或进程异常退出后能继续调度。检查重启后的队列状态，避免重复执行。
  - [ ] 移除 Rein 自动调用 Git、扫描工作目录、保存工作区基线和向恢复上下文注入工作区快照的逻辑。取消工作区基线比较，更新接力 Skill，让 Agent 自行核查文件。
  - [ ] 验证任务启动、Checkpoint 保存、恢复和跨 Agent 交接均不触发 Rein 的 Git 调用或目录扫描。在无 Git 环境中验证 Checkpoint 可保存和读取、Handoff 可提交和获取、Spec Revision 变化仍有提示。
- [ ] **8.5.1 按 v2 生命周期重构 Runtime，执行层同时支持 v1 和 v2**
  - [ ] 先为 8.5.1 与 8.5.2 统一设计一份 SQLite 迁移，覆盖 Inbox 消息、配置快照、投递记录、Turn 关联、唯一约束与恢复状态。Runtime 与 Dispatcher 分步实现、分别验收。
  - [ ] 用官方 SDK 和两版 Fake Agent 验证优先协商 v2、选择 v1、无共同版本、重连及认证失败。验证两种版本的会话可以同时运行，业务层无需按 Provider 分支。
  - [ ] 用 Fake Agent 覆盖 v1 原连接复用与 SDK 二次调用工厂两条路径，核对进程组清理与峰值容量。验证后台未上报、空列表、非空、异常漏报、超时和停止，以及回放完成前禁止派发。
  - [ ] 分离 SQLite 消息与执行记录。验证同一 Turn 多条消息、Agent 自主启动、回执与状态乱序、历史回放去重，以及消息接收或前台空闲均不会提前完成业务任务。
  - [ ] 覆盖两版的流式输出、审批、停止、失败、恢复、配置和 CLI/Console 状态一致性。验证 v2 等待用户、状态未知、前台空闲但后台仍运行时的派发和回收行为。
- [ ] **8.5.2 统一 Session Inbox，分离 Queue、Steer 与 Stop**
  - [ ] 梳理现有 Console 草稿、后端指导、Coordination、Delegation 和主 Agent 唤醒路径。复用现有 Session 与 SQLite，统一消息 ID、状态与投递接口，避免前后端重复发送。
  - [ ] 将私聊和 TaskRun 的 Queue 从前端内存迁入 Inbox。验证 CLI 与 Console 状态同步、刷新恢复、顺序、配置快照、编辑撤回、重复提交和重启时投递结果不明的处理。
  - [ ] 按 TaskRun 结算表覆盖收据先到、排队补充后提交、仅 Notify、Stop、失败、迟到回执和入队与结算并发。验证未发消息不会丢失或跨 Attempt 自动执行。
  - [ ] 通过生产 Runtime 复验四个真实入口的协商和会话执行。用 Fake Agent 和支持 v2 的真实 Agent 验证运行中追加消息、延迟插入和接收确认；v1 验证 Queue、Notify、Stop 可用且 Steer 禁用。
  - [ ] 用协议日志和 Playwright 验证 Steer 不发送 `session/cancel`，不撤销审批或抢走已排队消息。验证显式 Stop 暂停投递，恢复后继续，覆盖执行恰好结束的情况。
  - [ ] 为 Agent 间通信预留发送方、目标 Session、任务与回复关联。用两个测试会话验证授权投递、越权拒绝、隔离、去重和 Notify 不唤醒。后续逐步接入协作通知，本阶段保留现有业务收据与唤醒规则。
- [ ] **8.6 统一 ACP 动态配置与 Console 展示**
  - [ ] Playwright 从未探测、无缓存的新 Agent 开始，不预先调用探测接口。打开私聊后直接在输入框底部选择模型和思考强度，验证首条消息按所选配置执行。
  - [ ] 覆盖已有会话选项缺失、缓存过期、自动加载失败及重试。验证刷新能力不会覆盖用户已有的选择，切换 Agent 后不显示上一位 Agent 的选项。
  - [ ] 验证有 `mode` 时按 Agent 返回的名称与选项展示，无 `mode` 时隐藏。其他配置仅在「更多」菜单中展示，窄屏仍能直接操作模型和思考强度。
  - [ ] 探测、新建和恢复会话均通过官方 SDK 读取 `configOptions`。动态修改统一调用 `session/set_config_option`，移除旧版模式转换及回退路径，不引入 Provider 私有分支。
  - [ ] 用仅返回旧版 `modes` 和完全不提供配置选项的 Agent 验证默认执行、控件隐藏及显式指定不支持选项时报错。
  - [ ] 验证模型、思考强度和模式联动。切换模型或收到 `config_option_update` 后，根据 Agent 最新返回的选项重新校验其余配置，提示失效的选择。
  - [ ] ACP v1、v2 分别通过 Rein 生产 Runtime 验证真实模型动态切换。同一会话内第一轮使用模型 A，待前台工作正常结束后，通过 Console 或 CLI 切换到不同的模型 B，再完成第二轮。以 Agent 返回的 `configOptions` 和 Rein 记录的 `effective_config` 核对两轮实际模型。仅改变思考强度、模型自述或仅收到配置请求成功响应均不足以通过。
  - [ ] 验证第二轮能引用第一轮约定的随机标记，历史记录仍显示第一轮使用 A、第二轮使用 B。核对模型 B 可用的思考强度与模式，恢复会话后重新确认生效配置。用 Fake Agent 补测不支持的模型、联动选项失效和静默替换防护。
  - [ ] 验证排队消息保留提交时的配置快照。核对 Run、Attempt、Turn 的请求值与 Agent 确认的实际值，确保 CLI、Console 和历史记录一致，明确区分当前生效与下一轮待生效的配置。
  - [ ] 验证 Steer 配置冲突、编辑 Queue 保留快照、恢复后选项失效暂停，以及主动配置通知不改写历史。
  - [ ] 验证更多选项的搜索、分组、恢复默认及窄屏显示。
- [ ] **8.6.1 账户额度、用量与费用**
  - [ ] 核对锁定 SDK 的 `unstable_quota`、`unstable_end_turn_token_usage` 与 `unstable_protocol_v2`，分别验证 v1/v2 的额度查询、通知、上下文、费用和轮次用量，记录实际字段与缺口。
  - [ ] 用 Fake Agent 覆盖多池、多周期、重置、空快照、缺失字段、零值、刷新失败、无能力及额度耗尽。验证无额外凭证依赖，不支持或查询失败时普通执行正常。
  - [ ] 验证多消息同一 Turn、模型切换、重试、恢复、回放和分叉下的去重与归属。覆盖部分统计、累计费用重置及不同币种。
  - [ ] 用 CLI 与 Playwright 核对额度刷新、输入框上下文、会话费用、执行明细与任务汇总，验证授权隔离、窄屏和未知状态。
- [ ] **8.7 真实双 Agent 闭环与双版本模型切换验收**
  - [ ] 用生产 Runtime 复核四入口能力矩阵，记录脱敏样例、未支持项与阻塞原因。额度不可见时仍按实际模型调用结果验收。
  - [ ] 安排无只读模式的 Agent 承担 Review，完成 Coding → Review → Repair → 复审 → 用户确认，记录测试产物、收据和实际配置。
  - [ ] ACP v1：优先使用 Pi 或其他可用两个不同模型的真实 Agent，确认生产 `reind` 连接实际协商为 v1，完成 8.6 的同会话 A → B 验收。
  - [ ] ACP v2：优先使用 Codex ACP，确认生产 `reind` 连接实际协商为 v2，完成相同验收。按 `state_update` 的 `idle` 和停止原因确认两轮正常结束，不能用 `messageId` 代替执行完成。
  - [ ] 两版分别留存脱敏证据，包括 Agent 名称与版本、协商版本、会话与两轮执行标识、请求和实际模型 ID、配置联动、上下文连续性及恢复结果。若协商降级、无第二个可用模型或额度不足，记录对应版本未通过的原因并待复验。独立 SDK 实验和 Fake Agent 测试不能替代真实验收。
- [ ] **8.8 发布复核**：复跑全量回归，将独立 ACP 实验测试纳入 CI，核对文档与实测证据，记录剩余限制。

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

8.1 预检，8.6.1 和 8.7 复核。记录实测日期、版本、协商结果和脱敏证据。分别标记已验证、明确不支持、未上报或受阻待复验。仅握手成功不能证明数据可用。

| 入口 | 实际协议 | 额度查询 / 推送 | Turn Token | 上下文 | 会话费用 | 双模型候选 |
| --- | --- | --- | --- | --- | --- | --- |
| Codex ACP | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 |
| Pi ACP | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 |
| OpenCode | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 |
| Gemini CLI | 待测 | 待测 | 待测 | 待测 | 待测 | 待测 |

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
- [x] Session 进程保活和授权周期：独立 Session 进程池，默认 300 秒 TTL，容量 4；每轮原子授权租约文件（0600），旧令牌立即失效，真实 CLI 读取当前令牌。带生命周期验证的 2 轮复用端到端测试通过。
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
