# 群聊路由与确认

需求群聊、成员会话和任务执行会话各有独立的投递目标。群聊中引用任务提供上下文，在任务详情里发消息才会直接跟进对应执行。指定成员时使用结构化 @ 提及。见[群聊处理](../src/workflow/group_chat.rs)和[接口说明](console-integration.md)。

## 群聊决策

[System One 设置](../src/decision.rs)默认关闭。启用后，普通消息可以进入异步决策，显式目标仍按指定目标发送。决策可涉及外部服务，启用前应确认消息内容适合发送。讨论轮次和总结由[讨论模块](../src/workflow/group_discussion.rs)管理。

| 设置 | 对进入待确认状态的任务操作的影响 |
| --- | --- |
| `require_confirmation = false`（默认） | [路由处理器](../src/workflow/group_routing.rs#L559)自动确认。建单采用 `confirm_start`，会申请启动任务，其他动作采用 `confirm` |
| `require_confirmation = true` | 等待用户确认。操作时仍需校验目标和状态 |

例如，想让系统识别自然语言派单、但希望先检查执行人和任务内容，应同时启用决策和手动确认。自动确认发出启动请求后，还可能等待可用 Agent 或目录。

## 确认的范围

群聊确认只处理当前路由动作。Agent 调用工具时的请求由 [ACP 审批策略](agents.md)处理。任务是否完成由[工作流和收据](spec-workflow.md)决定，不能用群聊发送成功或 Agent 空闲代替。

设置接口为 `GET/PUT /api/decision/settings`。相关集成测试见 [tests/cli.rs](../tests/cli.rs)，可按 `system_one_shadow_confirmed_actions_and_discussion_use_durable_group_routes` 筛选。
