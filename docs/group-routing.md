# 群聊路由与确认

每个需求有一条公开时间线。协调者、普通成员和任务执行可以使用不同的会话，即使对应同一个 Agent。引用任务只提供上下文。要跟进具体执行，请选择任务会话或在任务详情中发消息。服务端会核对任务所属需求和最新执行会话，目标变化时需要重新选择。

## 选择收件人

| Console 输入 | 处理方式 |
| --- | --- |
| `Annie 别闲着，你也来验证` | 识别开头直接点名的 Annie，发给她。普通正文中提及名字不会自动邀请该成员 |
| `@所有人 请分别给出意见` | 发送给提交时已启用的每位成员，各自回复 |
| `所有人开始讨论一个问题`、`大家讨论一下上线方案` | 邀请全部可用成员轮流发言，最后由主 Agent 或可用成员总结 |
| `Annie 和 Peter 一起讨论方案` | 邀请这两位成员讨论。也可以用 @ 选中至少两人，再点「发起讨论」 |

将鼠标移到自己发出的消息，再悬停下方的纸飞机图标，可查看收件人、回复状态和路由依据。点击图标固定提示，再次点击或点击外部关闭。讨论分轮派发，等待发言的成员会单独列出。待确认的操作不会显示为已经投递。

[群聊处理器](../src/workflow/group_chat.rs)按消息结构选择路径。

1. 显式选择协调者、成员或任务会话时按目标派发。引用回复普通 Agent 消息且未另选收件人时，默认回复原发言者。带引用的消息跳过开头点名和自然语言讨论识别。
2. 自动路由会识别开头点名、全员广播和讨论。输入 `添加任务：检查退款缓存` 或 `新建任务：检查退款缓存` 可直接创建 Coding 任务，适用于无收件人、无引用回复且未指定目标或指定协调者的用户消息。
3. 未命中上述规则的自动路由消息，在启用 System One、没有引用回复且未覆盖执行配置时可进入异步决策。基础路由优先使用选中的成员，其次使用主 Agent。未设置主 Agent 时，只有一名可用成员就交给该成员，否则提示选择。指定成员不可用时需重新选择。

CLI 的 `chat send --requirement` 交给主 Agent，未配置时仅记录消息。`chat mention` 使用显式收件人。这两种调用都不请求自动分类。

「设置 → Agent 角色 → 讨论人数上限」默认允许所有可用成员参加。可设置至少 2 人的上限，超出时需重新选人或调整设置。此上限只约束讨论，独立广播不受影响。已发出的消息和讨论保留原成员列表。

## 群聊决策

[System One 设置](../src/decision.rs)默认关闭。启用后，普通消息可以进入异步决策，显式目标仍按指定目标发送。决策可涉及外部服务，启用前应确认消息内容适合发送。讨论轮次和总结由[讨论模块](../src/workflow/group_discussion.rs)管理。

| 设置 | 对进入待确认状态的任务操作的影响 |
| --- | --- |
| `require_confirmation = false`（默认） | [路由处理器](../src/workflow/group_routing.rs)自动确认。建单采用 `confirm_start`，会申请启动任务，其他动作采用 `confirm` |
| `require_confirmation = true` | 等待用户确认。操作时仍需校验目标和状态 |

例如，想让系统识别自然语言派单、但希望先检查执行人和任务内容，应同时启用决策和手动确认。自动确认发出启动请求后，还可能等待可用 Agent 或目录。

## 确认的范围

群聊确认只处理当前路由动作。Agent 调用工具时的请求由 [ACP 审批策略](cli.md#agent-接入与权限)处理。任务是否完成由[工作流和收据](spec-workflow.md)决定，不能用群聊发送成功或 Agent 空闲代替。

设置接口为 `GET/PUT /api/decision/settings`。旧字段 `shadow` 会导致 HTTP 422。编辑设置时只提交可写字段，保留原凭据时省略 `api_key`。更换 URL 会清除旧凭据。要清空密钥可传空字符串。

手动确认时，“仅创建”使用 `confirm`，任务保持暂停。“创建并执行”使用 `confirm_start`，任务进入调度。确认时会重新校验执行人是否仍在角色池中。重复确认已处理的消息会返回原动作。重试同一条群聊消息时沿用原 `request_id` 和消息内容。

## 消息重试

同一标签页在切页或刷新后保留待确认的 request_id、消息片段、目标、引用和配置。通过 `GET /api/requirements/{id}/chat/requests/{key}` 查询回执，已受理时复用原派发。查询失败可再查，未提交时可重试原稿或放弃。放弃不会取消已受理的派发。主动再发同文使用新 ID。关闭标签页后不保证恢复临时稿。

## 回归验证

从仓库根目录运行以下命令。Rust 用例使用独立临时目录和本地模拟服务，分别检查关闭决策、手动确认、工具审批和自动确认。Console 用例检查刷新后确认卡片、处理后的按钮及设置恢复。

```sh
cargo test --locked --test cli group_addresses
cargo test --locked --test cli system_one_ -- --test-threads=1 --nocapture
(cd console && npm run test:e2e -- workflow.spec.ts -g 'System One|group delivery icon')
```

查看[集成测试](../tests/cli.rs)中的 `system_one_disabled_uses_basic_routes_and_rejects_unknown_settings`、`system_one_manual_confirmation_and_discussion_use_durable_group_routes`、`system_one_confirm_start_requires_separate_tool_approval` 和 `system_one_auto_confirms_and_starts_once_after_replay_and_restart`。自动确认用例核对请求、任务、Run、分类次数和实际 Prompt 次数。

真实服务用例 `system_one_live_synthetic_group_smoke` 默认忽略。仅在获准调用真实服务时指定 `REIN_DECISION_SMOKE_CONFIG` 为本地配置文件路径，运行下列命令。用例只在临时副本上启用手动确认。

```sh
cargo test --locked --test cli system_one_live_synthetic_group_smoke -- --ignored
```
