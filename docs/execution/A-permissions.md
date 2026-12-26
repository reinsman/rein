# A · 生效权限、进程复用和目录并发

先读[交接约定](README.md)。目标是用户能知道本轮实际允许什么，调度器、进程和界面采用一致的判断。

## 实现顺序

1. 从 [配置合并](../../src/local.rs#L2020)、[类型默认与启动参数](../../src/agents/type_defaults.rs)、[目录预留](../../src/execution/mod.rs#L79)、[Task 调度](../../src/workflow/task_runtime.rs)画出实际优先顺序。确认队列快照、新会话默认值、旧会话 SQL NULL 和 JSON null 的区别。复现“有 model 但无只读模式”“Ask 加绕过参数”两例。
2. 提取后端统一的执行计划。至少区分请求策略和来源、生效审批策略、原生模式及来源、绕过是否生效、隔离保证、锁范围、阻断原因。CLI 与 API 返回可展示的脱敏摘要。用户界面分别展示“请求审批”和“文件隔离”。禁止回传完整 argv、环境变量或凭据。
3. 无明确授权的新 Agent 默认询问，显式 FullAccess 保留。旧会话不能因升级或更改类型默认而新增绕过。明确询问或只读时排除继承的绕过和已知冲突模式。用户手写参数冲突时提示修改，不私自改写任意命令。未知本机命令的实际文件访问能力标为未验证。
4. 在预留前计算保守锁范围，包括重叠的主目录和附加目录。缓存不能证明只读。只有覆盖相关目录且可验证的只读执行环境才允许共享。无隔离证明时使用独占锁；若用户要求强制只读且无法保证，拒绝并解释。不要为了通过已有共享锁测试，把模式名当作隔离证明。区分只限制审批的策略与强制隔离，若改变旧语义，写明迁移和对应测试。
5. 在[连接配置](../../src/acp/client.rs#L552)按实际协商选项校验并回读，冲突不得发送 prompt。[进程池](../../src/acp/pool.rs#L435)已有签名，补齐影响权限的差异。权限收紧换进程，旧的后台活动不能丢失锁。运行中原生模式漂移时停止继续投递并提示；所有失败路径释放无主预留。
6. [Runtime 审批](../../src/acp/runtime.rs#L809)先判定已明确识别的用户问题，不能自动回答。仅对适配器明确声明的扩展分类，未知选项不得猜测为同意。响应绑定当前 Attempt 和交互 ID。保留 Review 业务令牌和 scoped CLI 限制。
7. [Composer](../../console/src/components/ComposerConfig.tsx)消费后端返回的可选项和原因，删除重复的权限映射。同步 [Agent 设置](../../console/src/components/AgentSettings.tsx)、类型默认说明、[Agent 文档](../agents.md)。把结果字段交给 B、D。

## 验收矩阵

| 编号 | 构造 | 必查结果 |
| --- | --- | --- |
| A1 | 空 provider、无显式权限，再显式选全部 | 初始要求审批，明确放开后才按全权限处理。CLI、Console 和实际回包一致 |
| A2 | 有 model 无 mode、只读被拒、回读仍可写 | 强制只读均在业务 Prompt 前失败。无共享锁、无残留进程占位，给出具体原因 |
| A3 | 类型绕过开启，改为询问或只读。再测旧会话升级和已排队消息 | 对照夹具实际 argv、PID、模式、请求快照。无静默提权，旧快照与新限制冲突时暂停 |
| A4 | 同目录、父子路径、符号链接、附加目录、两个项目 | 写与读写互斥，取消等待可释放。只有已验证隔离可共享。使用临时哨兵文件检查写入，不能用 Fake 自报证明 OS 隔离 |
| A5 | 配置变更、后台仍活跃、权限收紧后再发 | 旧 worker 不处理新权限请求，旧后台未结束前保留保护，队列无死锁 |
| A6 | FullAccess 下明确的用户问题、并发审批、取消后迟到回答 | 问题等用户，选项按真实 ID 回传，旧请求不能影响下一轮。Review 不获得 Coding 提交权限 |

每项在报告中勾验。若当前系统没有可验证的隔离能力，报告降级路径和未覆盖的正向场景。P0 不要求实现通用 OS 沙箱。

```sh
cargo test --locked --lib
cargo test --locked --test cli -- acp_directory_lock_matrix acp_review_ acp_cancellation_resolves agent_type_defaults_apply
(cd console && npm run test:e2e -- acp-config.spec.ts agent-type-config.spec.ts local-console.spec.ts)
```
