# B · 消息持久化、去重与 Spec 派发

先读[交接约定](README.md)。用户看到“已排队”时，关闭浏览器不应影响发送。相同意图重试只入箱一次，结果未知不盲目重发。

## 代码入口与实施步骤

1. 对照 [AgentChat.send](../../console/src/components/AgentChat.tsx#L618)、[queueFollowup](../../console/src/components/chatDraft.ts#L76)、[Inbox 入口](../../src/web.rs#L1657)、[Workflow 授权](../../src/workflow/task_runtime.rs#L935)、[普通派发](../../src/local.rs#L1180)与 [Spec chat_with_options_for](../../src/workflow/spec_chat.rs#L510)。目前普通派发以通用 RunContext 启动，不能直接代替 SpecTurn。
2. 将一次点击作为一个发送意图。首次提交前生成稳定 ID，冻结发送模式、目标、正文和配置。网络失败后保留 ID 并查询原结果。刷新后用最少的本地待确认元数据恢复查询，按本机实例和会话隔离，完成即清理。没有服务端结果时显示“提交待确认”，保留可恢复的草稿。不要只按正文去重，也不要把原始凭据写入浏览器存储。
3. 复用 [SQLite 去重事务](../../src/acp/inbox.rs#L320)。限定会话、发送者、投递模式和业务范围。对同键不同原始内容或显式配置返回明确冲突。区分初次提交参数、服务端计算的默认值和后来编辑的内容，重试不能覆盖已编辑消息或复活撤回项。查询原结果也必须验证访问范围。
4. 设计可持久化的 Spec 投递绑定。最少包含 spec_id、session_id、预期主 Agent、阶段、相关文档 revision、适用的规划选项和请求 ID。任务消息另保留 task_id 与 attempt_id。业务字段由服务端核实。若需新表或列，参照 [Inbox 迁移](../../migrations/0007_v2_inbox.sql)和 [Store](../../src/store.rs)，验证旧库升级、重启和中断恢复。缺失关键绑定的旧消息暂停，不猜测当前目标。
5. 让 Spec 专属派发和普通派发互斥领取。复用现有 FIFO、暂停、Delivery 和事务，避免两个 worker 消费同一条。派发前重验会话、阶段、主 Agent、授权、配置和文档版本。沿用规划期 32 KiB 限制、文档选择及 [Spec 结算](../../src/workflow/spec_runtime.rs#L85)。不得让普通 Inbox API 绕过这些校验。目标变化要给出差异及撤回、重新确认入口。确认新目标创建可追踪的新意图。
6. Queue 等空闲，Steer 只在当前可用的 v2 执行周期发送，拒绝时提示可排队且不自动切换。Notify 不唤醒。Stop 暂停并保留队列。协议发送后没有回执时沿用 uncertain 处置，传输等待不持有全局 Workflow 锁。任务最终收据优先，旧消息不得转入新 Attempt。
7. Console 在持久化成功后才清空原草稿，发送过程中输入的新内容保留。Spec 复用 [Inbox 面板](../../console/src/components/SessionInboxPanel.tsx)和 available_actions。完成迁移后删除旧浏览器等待发送、重复 Steer 判定及无调用者的服务方法，保留其他仍使用的 Run Control 和输入历史。

## 必测故障点

| 编号 | 操作 | 断言 |
| --- | --- | --- |
| B1 | 让 Fake 保持首轮，Spec 排队两条，关页面，释放首轮 | 无浏览器时按序派发。SpecTurn 和配置正确，重新打开可见结果。阶段改变则走 B4 |
| B2 | 后端完成入箱后丢弃 HTTP 响应，分别在刷新后和切换至空闲后重试，再主动发送同文。另阻断 POST 和首次查询后刷新，放弃后再放行迟到 POST。普通发送丢响应后等 SSE 转为运行中，分别直接重试和刷新重试 | 第一次仅一个 Inbox ID 和一次实际接收，第二次主动发送有新 ID。并发双击、编辑和撤回后重试不复活。无记录时恢复原稿，放弃后迟到请求被拒。普通发送仅一次接收且不转入 Queue。查询失败保留待确认项和新草稿 |
| B3 | 分别在提交前、入箱后未领取、领取后未确定发送、已确认后杀掉隔离 daemon | 未提交可重试，未发可恢复。可能已送达时要求人工处理，已确认不重发。核对实际投递证据 |
| B4 | 排队后改文档、推进阶段、换主 Agent、切换会话、删除 Spec 或修改模型可用性 | 无错误目标收到 Prompt。显示原因与下一步，无自动重复领取，无永远阻塞的空队列 |
| B5 | v1 Steer、v2 ACK 迟到、Stop 与 ACK 竞争、Notify | 无伪指导、无取消重发、无跨轮泄漏。其他 Workflow 查询可返回 |
| B6 | 任务结算与领取竞争、重试任务、跨需求投递、伪造发送者 | 仅当前授权 Attempt 可接收，旧收据和越权消息被拒绝，不影响新任务 |
| B7 | 旧库有未决和已撤回消息，升级两次后重启 | 无重复迁移或投递。已撤回仍为终态，未知消息保持可解释 |

用 Fake 屏障控制时序，记录 request_id、Inbox ID、Delivery、Run、Attempt 和可用的协议 ID。分开统计启动和 Prompt 次数。不要用固定 sleep 证明只发送一次。

```sh
cargo test --locked --lib inbox
cargo test --locked --test acp_client
cargo test --locked --test cli -- acp_inbox_ acp_taskrun_inbox spec_chat_revisions acp_final_receipt
(cd console && npm run test:e2e -- inbox-v2.spec.ts workflow.spec.ts task-session.spec.ts tests/review)
```
