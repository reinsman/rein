# Rein 路线图

本页决定优先级。[执行交接](execution/README.md)给出实现边界、复现方法与验收编号。[架构](architecture.md)、[Agent 配置](agents.md)和 [Console 集成](console-integration.md)描述当前行为。

## 当前判断

ACP 负责执行通道，Rein 管理消息身份、工作流权限和故障恢复。通用本地命令、ACP v1/v2、默认询问、目录互斥、服务端 Inbox、断线补读及跨 Agent 返修继续按[常规回归](execution/regression.md)检查。

## 已修复的 P0 与发布检查

`acp@6bb7b9a` 上复现的三类问题均已实现修复。以下行为一旦回退就阻止发布。具体注入方法与逐项要求见各组检查表。

| 范围 | 当前行为 | 回归判据 |
|---|---|---|
| [G 群聊](execution/G-group.md) | 标签页保留结构化原稿、引用和请求 ID。切页或刷新后先查证 | 丢回执重试每个目标只收一次，主动再发同文使用新键 |
| [S 普通发送](execution/S-send.md) | 可查结果、重试原消息、放弃未提交消息。已受理首轮可找回会话 | 放弃胜出后迟到请求不能执行。受理胜出时返回原结果，变更目标或配置不得重放 |
| [Q 队列](execution/Q-queue.md) | 编辑和撤回校验版本。冲突保留本地稿，撤回正文与新输入分开 | 拒绝过期写入，不覆盖新稿，不重复派发 |

查无记录时原请求仍可能在途。只有服务端确认放弃后才能排除迟到提交。已进入 Agent 且结果未知的投递仍须人工核实。

## 端侧取舍

对照范围为 Orca 和 T3 Code 的公开提交及本地 Orca 源码，未运行两款客户端。以下只引用各提交涉及的交互。Rein 的优先级由本机复现与损失程度决定。

| 用户任务 | 参考实现与演进 | Rein 的决定 |
|---|---|---|
| 离开会话后继续发送 | T3 从[离开线程后队列不发送](https://github.com/pingdotgg/t3code/pull/13764)到[延迟回执不阻塞后续输入](https://github.com/pingdotgg/t3code/commit/dc2391ad5e03d13704ec624f504da16ce8b2987b)。Orca [重连后核对已确认消息](https://github.com/stablyai/orca/pull/28993) | 保留服务端 FIFO。G/S 解决提交身份跨页面丢失。允许继续编辑，不把敲回车解释成授权重发旧稿 |
| 撤回、修改、恢复输入 | T3 [草稿容量不足时保留退回内容](https://github.com/pingdotgg/t3code/commit/a23742aca439c86a33304266b1e505f1bd3a0afc)，Orca [队列按钮反馈对应动作](https://github.com/stablyai/orca/commit/100b6b1efe1508d6a2c70945417e4fd8e4a26d23) | Q 保住新旧两份内容，冲突时给出比较和恢复入口。单纯增加动画无法避免数据丢失 |
| 停止、等待与接管 | T3 [Stop 收尾时处理新回答](https://github.com/pingdotgg/t3code/commit/66e6c4f3064bf894a6072e6e87a9e8d3b0734731)，Orca [区分队列被阻塞和正在工作](https://github.com/stablyai/orca/commit/b53c1b39e71c1db3a331dc031a8835cb53fec6cc)、[统一待用户操作卡片](https://github.com/stablyai/orca/commit/c2358b0e792f32c28a4c15e9a14d9c9a395f48fd) | 保留审批、提问、路由确认与 Review 的独立权限。暂停队列与显式新发分开展示 |
| 切换 Agent 与诊断 | Orca [切换后首条消息采用新 Agent 模型](https://github.com/stablyai/orca/commit/da3ca121fe9ee96a7a73c81dc71839f68f109ee7)，T3 [指出 ACP 拒绝 MCP 的具体原因](https://github.com/pingdotgg/t3code/commit/c36acf6adfafc6421c925b7b77b79b0778e4b626) | S 固定旧请求配置和目标。新请求读取新目标的有效配置。保持通用能力协商，禁止在业务层通过品牌猜能力 |

## P1 与范围

- **暂停时的发送选择**。实测 Stop 保留队首，显式 POST 普通 Run 仍可执行，新消息实收 1 次，旧消息仍为 queued。当前 Stop 在仍有排队或未决投递时暂停自动派发。给输入框标明“立即新发”与“恢复排队”的顺序影响，不默认替用户恢复。若发现未操作就自动派发，按 B5 回归失败阻止发布。
- **交接可核对**。从收据打开目录、Handoff、验证输出，区分 Agent 报告与工作区实际差异。优先提供查看和复制，再考虑 worktree 与回滚。
- **接入体验**。展示本次实际模型、身份、可选能力拒绝原因与重新探测入口。区分锁与文件隔离。附件、命令菜单和批量队列操作后移。
- **暂缓** 新增品牌直连、商店和自动安装、完整 Git 客户端与移动端。缺少 ACP 的 Agent 优先通过外部适配器验证，不能以品牌开关跳过协议或权限检查。

按[交付要求](execution/README.md)分别记录候选、实测证据、跳过与未测场景。
