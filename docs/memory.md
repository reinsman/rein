# Agent 记忆

在 **系统设置 → 记忆 → OpenViking** 中设置远程服务的 API URL、API Key 和相关性阈值。阈值默认为 `0.60`，范围为 `0` 到 `1`，用于聊天右栏和 CLI 的记忆搜索。共享配置保存在 `<REIND_HOME>/memory.json`，其中 `REIND_HOME` 默认为 `~/.reind`。

在 **Agent 设置 → 记忆 → OpenViking 托管** 中填写该 Agent 的记忆基础路径。聊天右栏支持手动搜索，点击碎片区右上角的 **同步记忆** 后可以浏览记忆片段。`reind` 启动时在 `<REIND_HOME>/skills/rein-platform/` 发布统一技能。默认的 Rein 技能来源可以发现它。使用原生技能来源的 Agent 接入记忆后，Rein 也会为该 Agent 提供统一技能。

接入 OpenViking 后，`rein context --json` 会为该 Agent 显示 `memory.search`。关闭记忆后，该动作从本轮能力列表中移除。Agent 在任务需要旧偏好、历史决策或之前的工作记录时自行搜索。Rein 将用户消息原样发送，旧的 `inject_on_new_chat` 配置在升级后忽略。CLI 通过本地 socket 读取目标 Agent 的 OpenViking 配置，返回最多三条达标摘要以及来源和分数。手动调用时显式填写 Agent 名称，Skill 调用时使用 Rein 提供的 `REIN_AGENT_NAME`。

Codex 使用工作区写入沙箱时，本地 socket 连接可能需要按该 Agent 的审批策略授权。

私聊和 Spec 在对应 Agent 启用 OpenViking 时写入各自的 OV session。成功结束的对话轮次在后台追加用户消息和最终回复，Spec 会话 ID 包含项目、需求和 Spec 的 ASCII 名称片段。中文名称转为拼音，无法转写的片段使用对象 ID。OV 从最近一次追加起闲置 30 分钟后自行提交，托管端需开启闲置自动提交。

系统设置中配置 OpenViking 后，需求群聊的公开时间线写入一个以 `rein-group-` 开头的 OV session。Agent 的群聊回复沿用其私聊的 `peer_id`，系统消息使用 `rein-system`。群内执行会话和上下文提示词保存在本地。升级前导入的历史记录可在群聊中查看。

```sh
rein memory search --agent Chris --query '代码审查输出偏好' --json
```

OpenViking 服务端在 `ov.conf` 中管理以下检索开关。默认值以 [OpenViking v0.5.5 配置文档](https://github.com/volcengine/OpenViking/blob/v0.5.5/docs/zh/guides/01-configuration.md) 为准。

- `retrieval.enable_intent` 默认 `true`。请求带有含消息或摘要的 OpenViking `session_id`，且服务有可用的查询规划模型时，才进行意图分析和查询扩展。Rein 直接以检索词搜索，省略 `session_id`。
- `retrieval.apply_rerank_to_context` 默认 `false`。开启并配置可用的 `rerank` 模型后，OpenViking 可以对 Rein 使用的 `context` 模式进行重排。相关性阈值应用于 OpenViking 最终使用的分数。
