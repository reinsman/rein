# R · 修复群聊决策测试与现行接口的偏差

先读[交接约定](README.md)。只修改失效的测试、夹具和相应说明。若按现行契约仍失败，提供独立复现，再定位产品缺陷。

## 起点与实现

- [Rust 用例](../../tests/cli.rs#L8248) 向 PUT /api/decision/settings 发送 shadow，在评审工作树返回 422。另查同文件真实 smoke 配置、[Console 用例](../../console/tests/workflow.spec.ts#L1676) 的设置与 finally，及所有 mock。先保留原始失败输出。
- 以 [Decision 配置](../../src/decision.rs)和[路由处理](../../src/workflow/group_routing.rs#L559) 为准。enabled 控制是否启用决策，require_confirmation 控制待确认动作是否自动执行。旧 shadow 表示只记录建议，两者不能逐字替换。不要给生产接口重新加 shadow。
- 拆出独立场景或独立需求，模拟决策服务统计请求。手动确认场景显式设置 true。自动确认配置显式设置 false，另用全新设置验证默认值。保存并还原可写设置，确认清理请求成功，避免回写脱敏凭据。真实 smoke 只能修改临时配置副本。保留既有查询、讨论、降级和权限断言。
- 若重命名测试，更新[群聊说明](../group-routing.md)和过滤命令。路由确认与 ACP 工具审批分开验证。

## 验收

- [ ] R1 新环境决策关闭，普通消息按基础路由发送，模拟服务收到零次，未因分类创建任务。
- [ ] R2 开启且手动确认，发送明确派单。待确认期间任务数不变，拒绝或取消后仍不变。另一条确认两次只创建一个任务，无重复协调派发。分别覆盖 confirm 与 confirm_start 的启动差异。
- [ ] R3 开启且自动确认，唯一明确建单触发一次创建和启动申请，无二次点击。观察任务、目标 Agent、Run 和路由审计，避免把等待容量误判为未申请。相同 request_id 重放及 daemon 重启后无重复任务。
- [ ] R4 显式指定目标、无效分类响应、普通成员讨论不绕过业务权限。前端刷新待确认卡片仍可操作，已处理动作不可重复执行。
- [ ] R5 设置与清理均成功。若测试未知字段，明确断言 422。正向用例不存在依赖 shadow 的请求。

```sh
rg -n '\bshadow\b|require_confirmation' tests/cli.rs console/tests src/decision.rs
cargo test --locked --test cli system_one_shadow_confirmed_actions_and_discussion_use_durable_group_routes
(cd console && npm run test:e2e -- workflow.spec.ts -g 'System One')
```

上面是原用例名。交付时按新用例名列出三种配置的覆盖证据。真实服务 smoke 单列，不能替代确定性 mock。
