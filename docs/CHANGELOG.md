# Changelog

本文件记录 Rein 的重要功能演进、性能优化、缺陷修复与工程改进。

## [Unreleased] - 2026-12-18

### Agent 自主协作闭环（CLI P0）

- **异步 Spec 启动**。Agent 调用 `spec start` 时持久化启动意图，待主 Agent 空闲后自动执行。重复请求复用 Spec ID，重启恢复队列，主 Agent 归属变更时取消旧请求。
- **任务委派与结果回收**。新增 `delegation create/list/get/cancel`，复用 Todo 角色调度及交接协议，提供分页、稳定请求 ID、取消和结构化结果。
- **持久化协调事件**。委派结果、执行异常、人工交互和 Spec 关键阶段唤醒协调 Agent。沿用原始消息身份并限制在需求范围内，完成后向需求群发布结果；保留用户对阶段审批及执行权限的控制。
- **统一阻塞诊断**。新增 `doctor blockers`，返回任务、Spec、协调执行的阻塞代码和建议操作；协调失败和待输入均可查询，新增 `coordination retry` 允许重试已失败的协调轮次。
- **上一轮 CLI P0**。补齐主 Agent 本地配置、`init`、`run reply`、JSON 错误与退出码；修复跨文件数据库删除一致性和 Skill 自定义内容覆盖，并新增删除预览和恢复测试。


### 架构演进与高优稳定性（第二轮 P0）
- **移除 `rein-proto`（`../proto`）与 `prost` 依赖**（`src/execution/proto.rs`、`Cargo.toml`、`Cargo.lock`、`.github/workflows/ci.yml`）：
  - 在 `src/execution/proto.rs` 内聚全部原生执行协议数据结构与状态枚举，控制指令序列化改为 JSON，彻底移除对外部并排仓库 `../proto` 及 `prost`/`tonic` 依赖树的编译耦合。
- **自动返修熔断保护、Token 用量聚合与日志轮转**（`src/workflow/mod.rs`、`src/workflow/spec_runtime.rs`、`src/local.rs`、`src/lib.rs`、`src/bin/rein.rs`、`console/src/components/WorkflowSettings.tsx`）：
  - 新增 `max_repair_rounds` 自动返修熔断上限（默认 3 轮，范围 `1..=20`，支持 Console「Agent 角色」与 `rein agent role set --max-repair-rounds` 配置）。当同一 Spec 连续验收失败自动返修超过阈值时，自动暂停 Spec 与返修任务并向需求群发送 `@用户` 熔断通知，避免无人值守死循环消耗 Token；点击“继续流程”、重新提交验收或应用计划变更时自动清零计数。
  - `LocalRun` 新增 `usage`（`RunUsage`）字段，在运行事件落库时自动聚合模型名称与 `input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_write_tokens`。
  - 新增 `rotate_daemon_log`（10 MiB 阈值），在 `daemon start` 与 `daemon prune` 时自动将超限的 `daemon.log` 轮转为 `daemon.log.1`。
- **工作流状态正规化拆表、流式增量合并与事件驱动唤醒**（`migrations/0004_local.sql`、`src/workflow/*`、`src/local.rs`、`src/web.rs`、`src/platform.rs`）：
  - 将单行全量 JSON 表 `workflow_state(id=1)` 拆分为 `workflow_settings`、`workflow_specs`、`workflow_tasks`、`workflow_conversations`、`workflow_messages` 五张正规化表，启动时自动从旧版 `workflow_state` 无损迁移并清理旧表，提交时通过 `Workflow::write_diff` 仅对变更行执行增量 `INSERT`/`UPDATE`/`DELETE`；`daemon prune` 同步清理过期已同步的 `workflow_messages` 及无引用的 `superseded` 旧任务。
  - `LocalRuntime::execute` 对同一输出项的连续流式 `Text` / `Reasoning` 增量引入 120ms / 32 KiB 窗口合并，保持落库 `sequence` 严格连续并在非增量事件到达时立即刷盘，显著降低高频流式输出时的 SQLite 写入放大。
  - 为 `LocalRuntime` 与 `Workflow` 引入 `tokio::sync::watch` 状态广播通道，全面接入 `spec_runtime`、`task_runtime`、`group_chat`、`todo wait` / `run wait` 及各路 SSE 端点，实现状态变更即时推送并收敛空闲轮询频率。

### 性能与存储优化
- **SQLite 并发与写入优化**（`src/store.rs`、`migrations/0004_local.sql`）：
  - WAL 模式下将同步策略由 `SqliteSynchronous::Full` 调整为 `SqliteSynchronous::Normal`，并增加 `busy_timeout(5s)` 与 4 连接读/写池，消除流式输出期间逐增量 `fsync` 导致的单连接阻塞。
  - 为 `local_runs` 新增活跃运行部分索引 `local_runs_active`，避免后台调度与 SSE 高频查询退化为全表 JSON 解析扫描。
- **工作流轮询去重**（`src/workflow/mod.rs`、`src/workflow/spec_runtime.rs`、`src/workflow/task_runtime.rs`）：
  - 为 `Snapshot` 及相关状态结构实现 `PartialEq`，用内存结构比对替代 `edit` / `spec_tick` / `task_tick` 中每 400ms 的双次全量 `serde_json::to_vec` 序列化比对。
  - `spec_tick` 跳过无活跃会话且无错误的 `Phase::Complete` 历史 Spec，空列表时直接早退。

### 缺陷修复与升级兼容
- **修复原生技能来源丢失 `rein-platform` 技能**（`src/agents/mod.rs`、`src/agents/skills.rs`）：
  - 移除 `SkillSource::Native` 下对 `memory_enabled()` 的多余限制，未启用 OpenViking 的原生模式 Agent 也可正常发现和启用 `rein-platform` 统一技能。
- **修复 `daemon status` / `daemon stop` 忽略 `daemon.lock` 误报已停止**（`src/lib.rs`、`src/bin/rein.rs`）：
  - 当 `daemon-http.json` 缺失或不可达时额外检测 `daemon.lock` 与旧版 `reind.sock`，明确提示旧版实例或锁冲突，防止升级或异常状态下误报“已停止”。
- **支持内置技能摘要追踪与原生 `rein-spec` 更新**（`src/agents/skills.rs`、`console/src/components/AgentSettings.tsx`）：
  - 在 `~/.reind/skills/.bundled-digests.json` 追踪未改动的内置技能摘要，自动升级未自定义的内置技能并保留用户修改。
  - `SkillStatus` 新增 `rein_spec_outdated` 字段，支持在 Console Agent 设置中一键更新原生目录中过期的 `rein-spec`。

### 工作流并发与对象生命周期管理
- **工作目录读写锁分级**（`src/execution/mod.rs`、`src/local.rs`、`src/workflow/task_runtime.rs`）：
  - 引入 `DirectoryLockMode::Shared`（共享读）与 `DirectoryLockMode::Exclusive`（独占写）。`ReadOnly` Agent、`Review` 验收与 `Spec` 规划对话使用共享读锁可彼此并发，`Coding` 等写入执行继续持有独占写锁保护工作区。
- **补齐 Project / Requirement / Spec 删除与历史数据清理**（`src/workflow/mod.rs`、`src/local.rs`、`src/web.rs`、`src/http_cli.rs`、`src/bin/rein.rs`）：
  - 新增本机用户专属接口与 CLI：`DELETE /api/projects/{id}`（`rein project delete`）、`DELETE /api/requirements/{id}`（`rein requirement delete`）、`DELETE /api/specs/{id}`（`rein spec delete`），删除前校验无活跃执行与群聊回复。
  - 新增维护接口与 CLI：`GET /api/maintenance/info`、`POST /api/maintenance/prune`（`rein daemon prune --days N`），支持查看数据目录及库/日志体积并按天数清理历史运行、事件和审计记录。

### Console 产品闭环与清理
- **补齐浏览器端管理能力**（`console/src/components/AgentSettings.tsx`、`EntityDialog.tsx`、`SpecPanel.tsx`）：
  - 在 Agent 设置中新增在线/下线切换开关与删除 Agent 操作；在项目/需求编辑弹窗及 Spec 工作区新增删除入口。
- **接入真实浏览器桌面通知与提示音**（`console/src/components/Settings.tsx`、`console/src/components/NodeStatus.tsx`）：
  - 「通知」设置改为调用真实浏览器 `Notification.requestPermission()`，任务或 Spec 出现等待回复、异常或完成时按偏好推送桌面通知与提示音。
- **清理早期 Demo 残留**（`console/src/App.tsx`、`Settings.tsx`、`reinService.ts`、`preferences.ts`）：
  - 移除单机模式下无意义的假登录页（`Login.tsx`）与“退出登录”菜单，持久化本机用户昵称。
  - 更新过时的“帮助”弹窗文案；将“数据与隐私”改造为展示真实 `REIND_HOME` 路径、SQLite/日志大小及真实过期记录清理，移除 `reinService` 中未使用的演示死代码。

### 工程化与构建
- **优化 `build.rs` 与新增 GitHub Actions CI**（`build.rs`、`.github/workflows/ci.yml`）：
  - `build.rs` 基于 `console/package-lock.json` 内容印记自动触发 `npm ci`，并支持 `REIN_SKIP_CONSOLE_BUILD=1` 加速后端开发编译。
  - 新增 `.github/workflows/ci.yml`，覆盖 Console lint/typecheck/build 及可选全量 Rust/Playwright E2E 检查。
