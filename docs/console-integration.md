# 单机 Console 集成

本机模式由 reind 提供 Console 和 API。启动见 [README](../README.md)，开发步骤见 [开发与验证](development.md)，模块和数据存储见 [架构](architecture.md)。

- CLI 通过本机 HTTP 管理 daemon、Agent 和业务对象。
- Console 经同源 HTTP 发起执行、审批、取消及项目保存。SSE 提供事件更新。
- Agent 配置从 `<REIND_HOME>/agents/*.json` 读取，项目保存在 `<REIND_HOME>/projects/`（默认根目录 `~/.reind-acp`）；未绑定外部目录的项目在首次执行时自动使用托管工作区 `<REIND_HOME>/workspaces/projects/<project-id>/`。
- SQLite 保存对话、事件、执行恢复数据和工作流状态。
- 通用 ACP Agent 由 reind 的 SessionPool 启动为独立子进程，通过官方 ACP SDK 协商 v2/v1。Console 的模型选择、运行状态和消息操作均使用服务端归一化的能力、Session 状态及 Inbox 接口。

`cargo test` 验证 daemon 和 ACP 执行链路；`console` 中的 Playwright 测试验证真实 reind 页面及桌面/移动端布局。原 Hub 集成留在 main 分支。

## 需求 API

Console 通过同源检查，Agent CLI 通过 HTTP Bearer 令牌按轮授权。两者共用 reind 的需求查询、校验和写入逻辑。侧栏仍通过 `GET /api/projects` 和 SSE 读取项目树。

| HTTP | CLI | 参数 |
| --- | --- | --- |
| `GET /api/requirements` | `rein requirement list` | 可用 `?project_id=ID` 限定项目 |
| `GET /api/requirements/{id}` | `rein requirement get ID` | 返回需求和所属项目摘要 |
| `POST /api/requirements` | `rein requirement create` | 提交 `project_id`、`title`，可选 `description`。服务端生成 ID |
| `PATCH /api/requirements/{id}` | `rein requirement update ID` | 只提交改动的 `title` 或 `description`，可用空字符串清空描述 |
| `DELETE /api/requirements/{id}` | `rein requirement delete ID` | 仅限本机用户，无活跃执行时删除需求及其关联 Spec/任务 |
| `DELETE /api/projects/{id}` | `rein project delete ID` | 仅限本机用户，无活跃执行时删除项目及下属需求/Spec/任务 |

新增和更新返回 `project_id` 与 `requirement`。找不到项目或需求返回 404，同一项目内标题重复返回 409。需求保存在项目 JSON 中。reind 在锁内读取最新内容并应用变更，不同字段的修改会合并，同一字段以最后一次写入为准。

项目创建和更新的 `project` 以及更新时的 `previous` 只接受项目自身字段。携带 `requirements` 会被拒绝。保存项目时，reind 在同一把写锁下比较项目字段并保留最新需求列表。

## Spec、Todo、角色和提醒

| HTTP | 用途 |
| --- | --- |
| `GET /api/specs?requirement_id=ID`、`GET /api/specs/{id}`、`DELETE /api/specs/{id}` | 查询 Spec 列表/详情，或在无活跃执行时删除 Spec |
| `GET /api/tasks?requirement_id=ID`、`GET /api/tasks/{id}` | 查询 Todo 列表或单项详情。列表附带对应的任务消息、文档同步结果和会话关联 |
| `GET /api/agents/roles`、`POST /api/agents/roles` | 读取或保存角色配置。单一主 Agent 兼任系统管理和 Spec 规划 |
| `GET /api/requirements/{id}/chat/mentions` | 查询该需求的群聊提及和已读标记 |
| `POST /api/requirements/{id}/chat/mentions/read` | 每次提交最多 128 个属于该需求的提及键 |
| `GET /api/maintenance/info`、`POST /api/maintenance/prune` | 查看本机数据目录与 SQLite/日志体积，或按保留天数清理历史运行、事件和审计记录 |

打开需求时，Console 按需求加载 Spec 和 Todo。Agent 记忆页通过 `agent_id` 限定关联记录。Todo 默认隐藏已被替代且不再运行的任务，可用 `include_superseded=true` 查询历史。任务续聊通过单项详情确认当前执行。

`GET /api/events` 在同一条 SSE 连接上分别推送 `agents`、`projects`、`roles`、`spec-index`、`task-index` 和 `chat-mentions`。侧栏使用状态摘要展示执行、等待审批、失败和未读提示。只有当前范围的资源版本变化时才重新加载相应列表。计划正文、交接内容和任务消息不随侧栏事件发送。

## 对话与待处理事项

共享 SSE 通过 `POST /api/events/subscriptions` 更新当前连接的 `agents`、`sessions`、`specs` 和 `groups`。选中的会话和活跃执行独立于最近列表。订阅成功后补读快照，增量按 Run 版本、尝试和序号合并。断线、窗口重新显示和订阅失败后会重新同步。遇到缺口时按 Run ID 补读。待处理事件 `pending-actions` 包含审批、用户提问、群聊确认和 Spec 验收，关闭或已处理的条目随状态更新移除。侧栏仅显示工具审批、用户提问和群聊确认，Spec 验收保留在详情中。

在会话执行中，Queue、Steer 和 Notify 使用 `POST /api/sessions/{id}/inbox`。首次提交生成 `idempotency_key`，网络中断时可通过 `GET /api/sessions/{id}/inbox/intent/{key}` 查找本机用户的原消息。浏览器在当前标签页按本机实例和会话保留请求标识、摘要和待确认正文。私聊和任务聊天在选择发送方式前先查询待确认意图，即使原轮次已结束。确认原消息后清空匹配的草稿，保留新输入。

刷新后自动核对待确认记录。若未查到消息或查询失败，仅在输入框为空时恢复原稿，不自动发送。点击「放弃待确认消息」调用 `DELETE /api/sessions/{id}/inbox/intent/{key}`。服务端将放弃与入箱串行处理。已入箱时返回原消息，否则持久化该会话下的放弃记录，拒绝同键迟到请求。网络失败保留待确认项。

普通发送在 POST 前按 `GET /api/instance` 返回的实例 ID 与草稿范围，在当前标签页的 sessionStorage 暂存请求 ID、原稿、目标和配置。重试先查询 `GET /api/run-requests/{id}`，既有会话已受理的请求不会改投 Queue。需要重发时复用原 ID。待确认内容在确认后移除，关闭标签页后不保证恢复。

待确认时可查结果、重试原消息或放弃未提交消息。普通发送、任务、Spec 和 Fork 共用 `GET /api/run-requests/{id}`。群聊使用 `GET /api/requirements/{id}/chat/requests/{key}`。同路径 DELETE 只裁决未提交请求，不会停止已受理执行。

- `missing` 表示尚未找到，不能排除在途提交。`discarded` 表示服务端已持久化放弃，后续同键提交被拒绝。`accepted` 表示已受理，普通发送返回原 Run 和会话标识，不代表 Agent 已完成。
- 普通发送同键重放校验入口、目标、正文与显式配置。不同意图返回 409。旧记录缺摘要时返回 `legacy`，新记录已删除时返回 `deleted`，均不得自动重发。Console 提交 Spec 前通过 `GET /api/specs/{id}/chat` 取得 revision，重试沿用原值，阶段或材料变化后需重新核对。
- 队列编辑 PATCH 正文中传 `body` 和整数 `revision`，撤回用 `DELETE /api/sessions/{sid}/inbox/{id}?revision=N`。两者仅接受当前版本的 queued 消息。冲突返回 409，重新读取后核对，不能自动覆盖。撤回正文以服务端为准，输入框有新稿时单独提供复制。操作回包丢失后先查询状态。

## Spec 面板与需求群聊的 SSE

群聊 `POST /api/requirements/{id}/chat` 提交 `request_id`、`parts`、`routing: "auto"` 和可选 `reply_to_message_id`。引用必须属于同一需求，重发时引用也参与幂等校验。历史中的 `reply_to` 指向被引用消息或答复对应的用户消息。任务详情用 Session Inbox 或 `POST /api/tasks/{id}/chat` 继续对话。旧客户端仍可提交显式 `target`。
使用 `{"type":"all"}` 选择所有可用成员。直接点名和明确讨论邀请按[群聊路由规则](group-routing.md)派发。启用决策后，其余新版普通消息先持久化，再异步评估并执行增强路由。决策设置 `GET/PUT /api/decision/settings` 返回 `enabled` 与 `require_confirmation`（默认 `false`，即写操作直接执行无需再次确认；开启后需手动确认）。带显式目标或 ACP 配置覆盖的消息仍按指定目标发送。

群聊历史新增 `routes`、`discussion` 和 `decision_enabled`，SSE revision 包含这些变化。用户可通过以下接口控制本条消息或讨论，所有写操作均核验需求及当前状态。

| 接口 | 功能 |
| --- | --- |
| `POST /api/requirements/{id}/chat/routes/{message}` | `{"command":"confirm"}`、`confirm_start`、`fallback`、`cancel` |
| `POST /api/requirements/{id}/chat/discussions/{discussion}` | `continue`、`continue_with_input`、`summarize`、`stop` |
| `GET /api/requirements/{id}/chat/decision-audit` | 获取结构化判断、最终动作、收件人、降级及延迟统计 |
| `POST /api/requirements/{id}/chat` | 显式 `target: {"type":"discussion"}`，parts 中选择至少两位成员或所有人 |
| `GET /api/requirements/{id}/chat/delivery/{message}` | 读取该需求内用户消息的路由依据、实际派发记录和讨论成员 |

普通讨论每位成员发言一次，智能讨论的发言预算为 4 与参与人数中的较大值，另计一次总结。角色设置 `max_discussion_members` 为 0 或省略时允许所有可用成员，其他取值至少为 2。讨论成员和总结者均使用普通群聊角色。模型判断不改变 TaskRun 或其他角色权限。


| 浏览器订阅 | 触发更新的变化 | 收到事件后的读取 |
| --- | --- | --- |
| `GET /api/specs/{id}/events` | 规划文档、`.spec-state.json`、Spec 状态或规划会话执行状态变化 | 读取文档、规划状态和 `GET /api/specs/{id}/plan` |
| `GET /api/requirements/{id}/chat/events` | 新消息、活跃执行变化或项目和需求名称变化 | 按消息游标读取 `GET /api/requirements/{id}/chat?after=…` |

两个订阅都会发送初始版本，之后只发送变化。浏览器断线后自动重连，关闭面板时释放连接。reind 在服务端按已订阅对象检查状态，空闲面板无需反复请求正文。Agent 直接写入文件也能触发 Spec 刷新，用户正在编辑的草稿保留到保存或取消。群聊向上翻历史仍使用 `before` 游标。首次读取接口、历史分页以及 Agent CLI 的命令和权限继续沿用。
