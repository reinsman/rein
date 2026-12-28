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

## 群聊决策回归

在 `acp` 的 `196c779` 上，Rust 和 Console 的旧用例都因提交已移除的 `shadow` 字段收到 HTTP 422。Console 清理设置也失败。现行用例通过 `enabled` 和 `require_confirmation` 分别控制决策开关与确认策略，并单独验证旧字段被拒绝。

按[群聊回归验证](group-routing.md#回归验证)运行三种设置，检查任务创建、启动次数、工具审批、消息重放和重启后的派发记录。

## P0 实现与验收边界

### P0-1 先确定执行权限，再允许并发

[执行计划](../src/agents/permissions.rs)记录权限来源、审批、原生模式、绕过、隔离和锁。新 Agent 默认请求审批。继承的绕过参数只适用于显式全权限，收紧策略需要更换进程。原生模式由实际会话协商和回读，运行中发生漂移会停止投递。未验证隔离的本机进程独占关联目录，强制隔离请求在启动前被拒绝。验收应核对实际启动参数、进程身份、审批回包和临时文件写入。

### P0-2 让已排队成为服务端承诺

[Inbox](../src/acp/inbox.rs)以会话和原始意图去重。浏览器保留待确认请求的 ID 与摘要，断线或切换至空闲后按原键查询。刷新后可核实并放弃未入箱的提交。Spec 投递绑定会话、主 Agent、阶段、文档版本和规划选项，任务投递绑定当前尝试。派发前重新校验，目标变化时暂停。协议结果未知时等待人工确认。验收应对照请求、入箱、实际接收、Run 和业务收据。

### P0-3 当前会话不能被其他会话挤出实时更新

[共享事件流](../src/web.rs)单独覆盖活跃 Run 和选中会话，最近列表保留分页。浏览器按版本和事件序号合并，断线和页面重新可见时同步快照。待处理入口按业务 ID 定位审批、提问、群聊确认和 Spec 验收。验收应让旧 Run 在 21 条新记录之后发起审批并完成，核对两个窗口和 CLI。

### P0-4 新 Agent 从注册到第一轮可诊断

[接入诊断](agents.md#接入诊断)区分注册、启动、握手、建会话和首次回复。Probe 只验证连接和建会话，用户发送消息后再记录首次回复。命令、目录、参数、身份和二进制变化会影响缓存。真实 Agent 的协议、恢复能力与业务交接须在授权环境中单独实测。[验收脚本](../scripts/acceptance/README.md)只运行已安装的 CLI，跳过项单列。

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
