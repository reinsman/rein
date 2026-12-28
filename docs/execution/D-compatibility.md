# D · 任意 ACP Agent 接入和集成验收

先读[交接约定](README.md)。分两次交付，先做通用接入、验证工具和失败诊断，再在 R/A/B/C 合入的同一候选上验收。没有真实账号时继续完成无凭据部分。

## 接入实现

1. 从 [CLI AddAgent](../../src/bin/rein.rs#L364)、[Console 设置](../../console/src/components/AgentSettings.tsx#L419)走到 [probe_agent_scoped](../../src/local.rs#L442)、[ProbePool](../../src/acp/pool.rs#L99)和[实际连接](../../src/acp/client.rs)。列出现有 API 已返回的字段。空 provider、任意标签和已知模板共用标准路径。不得要求给新命令添加品牌枚举。
2. 把注册成功、命令可启动、initialize 成功、当前目录 session/new 成功、首次真实响应分开显示。记录上次成功阶段、失败阶段、协议、可用能力、采样时间和下步操作。最后一项来自用户明确发送的请求，不在设置页自动消耗模型额度。缺少配置选项也可能是成功。
3. 服务端统一错误分类，保留脱敏原因。命令不存在或不可执行提示检查路径，参数错误显示参数位置，认证失败提示按 Agent 支持方式登录后重试，目录不可用提示重选，版本不兼容给出协商信息，超时可重试。无法可靠分类时保留未知。错误提示不能把未验证的 stderr 当作可执行指令。
4. 比较探测与执行的命令、参数、目录、身份范围和 A 的权限计划。配置变化、二进制替换、认证变化后不复用过期成功。并发请求有合并，旧探测晚到不覆盖新结果，失败能重试。实际会话能力优先。未知、明确不支持、支持但暂不可用要区分。
5. 首次启动前说明命令、工作目录、继承配置和权限风险。CLI 结构化结果和 Console 共享原因与能力判定。日志、快照、测试报告不能泄露 env、认证 URL 中的敏感参数或 token。同步[快速开始](../../README.md)和[配置文档](../agents.md)。
6. 扩展[现有夹具](../../experiments/acp/src/bin/fake-acp-agent.rs)与[客户端测试](../../tests/acp_client.rs)。用明确开关构造下列差异。每条特例说明版本、标准路径为何失败、回归用例和退出条件。避免增加第二套 Runtime。

## 无凭据验收

| ID | 输入或故障 | 验收结果 |
| --- | --- | --- |
| D1 | 空 provider，自定义名称，路径或参数含空格，命令无可选配置 | CLI、Console 均可注册、创建会话和收到回复，参数保持原样，不出现虚构的型号或用量 |
| D2 | 文件缺失、无执行权限、错误参数、无共同版本、握手挂起 | 失败阶段正确，进程与 Probe 容量回收。普通启动或认证错误不触发协议降级 |
| D3 | initialize 成功但建会话要求认证，修复凭据后再探测 | 先显示未就绪，再可建会话，无虚假首轮成功、无旧凭据输出 |
| D4 | 同名命令换版本、换目录、切换身份、慢旧探测晚返回 | 旧结果不覆盖新能力，身份间不共享配额或凭据。已排队的失效配置可解释地暂停 |
| D5 | v1 无 Steer，v2 回执与空闲倒序，缺恢复或额度能力 | 操作状态与实际协商一致。无恢复能力时明确上下文重建，业务命令不重放，未知额度不显示为零 |
| D6 | 换 Agent 接力，旧 Attempt 迟到提交，任务无最终收据 | 交接范围正确，拒绝旧提交，idle 不会单独结算成功。中途重启后无重复派单 |

```sh
cargo test --locked --test acp_client
cargo test --locked --test cli -- acp_probe_ acp_agent_defaults acp_restores_ workflow_roles_sequence workflow_missing_handoff
cargo test --locked --manifest-path experiments/acp/Cargo.toml
(cd console && npm run test:e2e -- acp-config.spec.ts agent-type-config.spec.ts quota-usage.spec.ts)
```

## 真实验收与交付

按[验收脚本说明](../../scripts/acceptance/README.md)准备临时项目、已授权账号和当前构建。先阅读脚本实际覆盖范围，以下三条独立运行并分别记录退出码。

```sh
python3 scripts/acceptance/phase87_ab.py
PYTHONDONTWRITEBYTECODE=1 python3 scripts/acceptance/phase852_inbox.py
python3 scripts/acceptance/phase87_c.py
```

- [ ] D7 至少分别记录真实协商到 v1、v2 的路径。逐一验证探测、首轮、停止、再次发送和恢复。v1 验证 Queue 和拒绝 Steer，v2 验证回执、指导和后台状态。按实测协议归类，禁止按品牌预填。某项可选能力缺失时验证不可用提示。
- [ ] D8 在临时项目让规划角色产出带验收条目的 Spec，开发角色提交有明确缺陷的初稿，验收角色逐条判失败。记录 Spec 版本、任务、交接与收据。关闭浏览器，在失败收据落库后、返修开始前用可控暂停点重启 daemon。恢复后返修同一任务，再验收通过。至少两种真实 Agent 参与，注明是否复用角色。验证迟到提交不覆盖结果、没有重复任务、Handoff 内容可读取。现有脚本未覆盖的重启点要补测。
- [ ] D9 对同一候选执行[完整检查](../development.md)，收齐 R1–R5、A1–A6、B1–B7、C1–C6 和 D1–D8 的报告。只使用本机已有的 CLI。单列 SKIP，退出 0 时也要核对实际运行的场景。已安装但认证或执行失败须记录失败。双角色脚本只可在临时工作目录选择明确的单次允许。未承诺的品牌不单独成为通用接入门槛。

### 兼容性报告表头

| 候选与环境 | Agent / 适配器版本 | 实际协议 | 用例 ID | 结果与观察值 | 脱敏证据 | 未覆盖原因 |
| --- | --- | --- | --- | --- | --- | --- |
| 待填 | 待填 | 未测 | D7 | 未测 | 待填 | 待填 |

结论分别说明通用路径是否满足、哪些组合已验证、哪些风险仍阻断、哪些依赖外部环境。附一条从全新注册到首次回复的复现路径，供下一种 Agent 直接复用。
