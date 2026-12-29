# ACP 发布回归

[路线图](../roadmap.md)决定优先级。以 `6bb7b9a` 为修复前基线，下表收录 G、S、Q 的 17 个回归场景。与[既有 33 项](regression.md)分别记录，测试数量不等于验收编号数。

| 检查表 | 浏览器入口 | 服务端检查 |
|---|---|---|
| [G1–G5 群聊](G-group.md) | [group-intent](../../console/tests/review/group-intent.spec.ts) | 群聊重放、跨需求校验、重启与 R1–R5 |
| [S1–S6 普通发送](S-send.md) | [direct-recovery](../../console/tests/review/direct-recovery.spec.ts) | 提交与放弃竞争、Fork、Spec、任务、B2–B4 |
| [Q1–Q6 队列](Q-queue.md) | [queue-mutation](../../console/tests/review/queue-mutation.spec.ts) | 版本冲突、旧库、领取、暂停与 B1–B7 |

先记录 HEAD 和工作树差异。执行[完整检查](../development.md)。定向复查可运行以下命令。

```sh
cargo test --locked --test cli user_request_discard_races_and_group_receipts_survive_restart
cargo test --locked inbox
npm --prefix console run test:e2e -- review/ task-session.spec.ts
```

升级前停止 daemon 并备份数据目录。启动时添加[请求记录与触发器](../../migrations/0013_chat_requests.sql)，[存储初始化](../../src/store.rs)为旧 Inbox 行补 revision 1。重复启动保留现有版本。同步升级 CLI 与 Console。旧版无法执行新版本检查，回退时停服并恢复对应备份，先核对升级后的未完成投递，避免重复执行。

## 共同约束

- **区分未提交、已受理、送达未知、已完成**。网络错误或查无记录都不足以断定旧请求不会再到达。仅服务端的持久化裁决可以宣告放弃。绝不自动重发未知投递或复用旧审批。
- **区分逻辑操作与正文**。重试原操作保留 ID、原始目标和显式配置。主动再发分配新 ID。实例、会话、需求或任务切换后，旧回调不得改写当前输入。临时草稿按标签页隔离，确认后清理，不保存访问凭据。
- **建立可操作的失败状态**。保留新输入并给出恢复方式。窄屏 390px、桌面 1440px 和键盘操作都能完成。显示可理解的原因与下一步，避免把内部状态码直接当提示。检查中文输入法组合、回车连按和焦点。
- **避免重复测试计数**。Playwright 使用独立临时 reind，默认独占 18920。按 [fixtures](../../console/tests/review/fixtures.ts) 构造审批屏障，用请求拦截控制先后，按唯一正文标记统计 Fake 的 `session/prompt` 增量。每例结束释放审批、路由拦截和暂停队列。CLI 串行复跑单列。

## 交付格式

每个编号报告候选提交、工作树差异、执行命令、匹配测试数、预期、实测、结论、脱敏证据位置。记录数据库迁移和回退限制。跨端用例附界面状态、请求与业务记录的对应关系。状态使用通过、失败、环境阻塞、跳过、未测。没有匹配测试属于未测。只验收本机已安装 CLI，禁止下载补齐矩阵。已安装但执行失败须列明原因。
