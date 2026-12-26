# Rein 路线图

这里统一维护当前目标、优先级和验收条件。实现见[架构](architecture.md)，操作见[Agent 配置](agents.md)和[CLI](cli.md)，验证命令见[开发与验证](development.md)。完成后把稳定行为写回相应文档，结果记录在对应提交或 CI。过往计划、测试次数和一次性的环境限制不作为当前发布条件。

实现步骤、并行分工、故障用例与交付模板见 [ACP 执行交接](execution/README.md)。

## 当前目标

让一个未在 Rein 中预置的标准 ACP Agent 能完成注册、对话、审批、停止和恢复，并在权限允许时参与 Spec 的执行、验收与交接。用户离开 Console 后，已接受的工作仍可追踪。缺少某项可选能力时，只限制依赖它的操作。

| 已有基础 | 本轮要验证的边界 |
| --- | --- |
| [ACP Client](../src/acp/client.rs) 与[进程池](../src/acp/pool.rs)支持双版本协商、复用和回收 | 进程复用后权限、目录和账号仍与本轮请求一致 |
| [Inbox](../src/acp/inbox.rs) 持久化投递，[Workflow](../src/workflow/mod.rs) 管理业务结果 | 各入口都能在断线、重试和阶段切换后还原用户意图 |
| [会话接口](../src/local.rs)提供能力和可用操作，Console 有实时订阅 | 当前会话、待审批和后台任务不会因分页而丢失状态 |
| [群聊路由](group-routing.md)支持可选决策服务 | 路由确认、工具审批、Agent 提问和 Spec 验收各自独立 |

## 已复现的回归失败

在 `acp` 的 `4e74a1e` 加评审时工作树上，运行 `cargo test --locked --test cli system_one_shadow_confirmed_actions_and_discussion_use_durable_group_routes` 返回 HTTP 422。[测试请求](../tests/cli.rs#L8317)仍提交已移除的 `shadow` 字段。[Console 测试](../console/tests/workflow.spec.ts#L1738)也有旧字段，本次未运行。

验收时分别覆盖决策关闭、开启后自动确认、开启后手动确认。验证任务实际创建和启动次数，重启后不重复派发。`shadow` 与 `require_confirmation` 语义不同，不能直接替换字段名。此失败发生在设置请求，尚不能据此判断路由执行有缺陷。

## 建议优先级

以下四项为待验证或修复的 P0。具体风险来自代码审查，完成以可重复测试为准。优先处理权限和消息投递，再处理实时恢复和接入验收。

### P0-1 先确定执行权限，再允许并发

- [本地执行](../src/local.rs#L2303) 在能力快照有配置却没有只读选项时，可能令 required_mode 为空。[客户端](../src/acp/client.rs#L552) 此时可沿用 baseline 模式。[目录锁](../src/execution/mod.rs#L79) 已按 ReadOnly 放宽。[本地审批](../src/acp/runtime.rs#L809) 只约束发到 Rein 的请求。没有证据说明这样的进程不能直接写入。
- [权限默认值](../src/agents/mod.rs#L15) 是 FullAccess。[设置](../console/src/components/AgentSettings.tsx#L283) 将 provider 描述为展示标签，但[类型默认值](../src/agents/type_defaults.rs#L223) 可以据此加入跳过权限检查的参数。开启绕过后，AskForApproval 也可能携带这些参数。用户切回询问时应明确提示并重建进程，清除旧的扩大权限参数。无法验证则阻止执行。
- 把启动参数、Agent 原生 mode、Rein 审批规则和目录隔离分别记录。后端一次计算生效结果，CLI、Console 和调度共用。删掉 [Composer 的第二套 mode 映射](../console/src/components/ComposerConfig.tsx#L20)。未知 Agent 默认询问，说明本机进程的信任范围。不能把询问承诺为文件隔离。需要硬只读保证时使用受限执行环境，否则拒绝该要求。只允许已验证隔离的执行共享目录。
- 验收用有 model 无 mode、默认可写、启动参数绕过后调低权限、复用旧 worker、模式中途变化五种情况。检查实际 argv、模式回读、目录锁和临时目录写入结果，不能只断言下拉框文案。

### P0-2 让已排队成为服务端承诺

- [AgentChat](../console/src/components/AgentChat.tsx#L561) 按是否为 Spec 选择两条路径。Spec 的 [queueFollowup](../console/src/components/chatDraft.ts#L76) 清空草稿后在 React Map 中等待，刷新可丢失尚未 POST 的消息。Spec 运行中指导还走 instruct，跳过普通私聊的 canSteer 判断。不能把“下一轮发送”显示成“本轮已指导”。
- [私聊 Queue](../console/src/components/AgentChat.tsx#L640) 每次请求新建 UUID。SQLite 已有去重，但提交成功后断网再点发送会换键。一次用户意图生成一次 ID，收到明确结果前持久保留，支持按 ID 查询。用户明确再次发送相同文字应生成新 ID。
- 保留 Spec 的业务准入与阶段裁决，让服务端持久化待发项，绑定 session、阶段、revision 和适用的 attempt。派发前重验，目标已变就暂停并展示差异。迁移后删除浏览器等待发送和重复的能力判定。短期无法迁移时先隐藏该入口并保留草稿。
- 验收用刷新、关闭浏览器、daemon 重启、响应丢失后重试、排队期间改 Spec、v1 运行中指导。核对 Inbox 行数和 Agent 实收次数。协议投递未知时保留人工确认，不能承诺跨进程恰好执行一次。

### P0-3 当前会话不能被其他会话挤出实时更新

- [共享 SSE](../src/web.rs#L2370) 按 Agent 查询最近 20 个非群聊 Run。[聊天订阅](../console/src/components/AgentChat.tsx#L429) 记录 streamCursor，重连 onOpen 清错误，共享订阅未按该游标补齐当前会话。旧 Run 仍在执行时可能看不到新的审批或终态。增大 20 只能推迟问题。
- 最小修复是订阅显式携带当前 session，独立覆盖活跃和待审批 Run，重连、回到前台时按版本拉快照，按 run_id 和 sequence 合并。历史列表可以分页。待处理入口显示项目、目录、动作、等待时间，点击定位到相应会话。审批失效时撤掉旧按钮。
- 验收让 A 持续运行，同一 Agent 在其他目录启动 21 个新 Run，A 再要求审批。断网期间从 CLI 审批，重连后检查两个窗口与 CLI 一致。重复事件不得重复弹窗。

### P0-4 新 Agent 从注册到第一轮可诊断

从[快速开始](../README.md)走通已安装的本地命令，再以空 provider 注册测试 Agent。检查缺少命令、参数错误、未登录时能否给出可操作的下一步。

保留已有 [Probe 池与缓存](../src/local.rs#L442)。按“命令可执行 → 握手成功 → 当前目录可建会话 → 首次真实回复”显示最后一次到达的阶段。把缺凭据、协议不兼容、参数错误和超时分开，给出重新检测或外部登录说明。不要自动发起计费 Prompt。检查实际启动参数与探测是否一致，切换账号、目录或二进制后重新验证。首次接入明确展示本机执行的命令、目录、授权和继承的类型默认值。

## 验收方式

按能力选择样本。某一品牌缺凭据只说明该组合未验证。若本次明确承诺支持该组合，就需要单独给出实测证据。

| 场景 | 最低可观察结果 |
| --- | --- |
| 真实 v1 和 v2 各一条路径 | 首轮真实回复、停止、再发、重连后历史连续。仅已验证 v2 可 Steer，v1 明示可排队 |
| 无预置类型的本地命令 | 无需改代码即可对话。缺模式、额度或恢复能力时说明限制，不伪造可用值 |
| 两个不同 Agent 协作 | A 产出交接，B 按相同 Spec 版本验收，失败可返修。旧 Attempt 的迟到收据不能结算新任务 |
| 故障注入 | 断网、进程退出、响应丢失、审批过期可重复模拟。核对 SQLite、Agent 实收和界面，不自动重发结果未知的消息 |

每次候选验证记录提交及工作树差异、Agent 与适配器版本、实际协议、场景、结果及脱敏证据。将“通过、失败、环境阻塞、未测”分开。可复用[现有验收脚本](../scripts/acceptance/README.md)，脚本特定的账号依赖只适用于对应场景。

## 后续与范围

- **P1** 让用户从任务收据定位工作目录、文件变化和验证结果。区分 Agent 上报的 Diff 与实际工作区差异。再按需求增加可选 worktree、附件、斜杠命令和交接预览。
- **保持边界** 业务层使用统一能力和会话状态。标准 ACP 为默认路径，已知差异集中在启动参数、能力解释和事件转换。每条兼容规则附适用版本、回归用例与移除条件。
- **本轮暂缓** 扩展决策路由、品牌开关、自动安装、原生历史导入、完整 Git 客户端和移动端。

## 对照 Git 历史后的取舍

| 项目 | 历史观察 | 对 Rein 的决定 |
| --- | --- | --- |
| T3 Code 发送 | 9 月 [浏览器排队](https://github.com/pingdotgg/t3code/pull/11673) 和 [Queue/Steer](https://github.com/pingdotgg/t3code/pull/11964)，9/26 [修复离开线程不发送](https://github.com/pingdotgg/t3code/pull/13764)，10 月 [恢复暂停的队列](https://github.com/pingdotgg/t3code/pull/21473)。[现有交互](https://github.com/pingdotgg/t3code/blob/41d71e9a9237f83795810c5610ff0e04af84fbb6/docs/user/composer.md)将在线队列放在服务端 | 优先消除 Spec 浏览器队列。快捷键、排序和批量操作后移 |
| T3 Code 接入 | 10/5 [本地命令](https://github.com/pingdotgg/t3code/pull/16021)，11/25 [按线程目录处理审批](https://github.com/pingdotgg/t3code/pull/43046)，12/1 [Grok 转 SDK](https://github.com/pingdotgg/t3code/pull/46363)，12/23 [移动端 Registry 与手动注册](https://github.com/pingdotgg/t3code/pull/64206)。[接入文档](https://github.com/pingdotgg/t3code/blob/41d71e9a9237f83795810c5610ff0e04af84fbb6/docs/user/providers-acp.md)区分原生沙箱和客户端审批 | 通用接入先做本地命令。暂缓商店、自动下载和原生协议。若未来必须覆盖没有 ACP 的 Agent，优先外置桥接并明确缺失能力 |
| Orca 接入 | 10/5 [独立 ACP 层](https://github.com/stablyai/orca/pull/24990)，随后 [Grok](https://github.com/stablyai/orca/pull/25225)、[OpenCode](https://github.com/stablyai/orca/pull/25845) 和 [Antigravity](https://github.com/stablyai/orca/pull/28595)。另有 [Pi RPC](https://github.com/stablyai/orca/pull/25851) | 允许少量版本化兼容规则，限制在启动模板、能力解释和事件转换。未知 Agent 走标准路径，业务层不得按品牌分支 |
| Orca 正确性 | [用户提问不自动审批](https://github.com/stablyai/orca/pull/28449)、[旧主机不得放宽权限](https://github.com/stablyai/orca/pull/29442)、[分页重连后结算已确认消息](https://github.com/stablyai/orca/pull/28993)、[修正工作中状态](https://github.com/stablyai/orca/pull/30134) | 对声明使用扩展的 Agent，先区分审批和用户问题。用户问题不得自动作答。区分等待目录、等待容量、已送达、运行、等人、后台活动、任务有收据。只在确实需要人时提醒 |

参考范围为 Orca `04ce3d3891` 与 T3 Code `41d71e9a9` 的仓库记录和文档，未对两个客户端做实机对测。
