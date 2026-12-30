# Agent 记忆

Rein 把会话历史、执行记录和 Checkpoint 保存在本机。可选的 OpenViking 服务负责跨会话记忆。启用前请确认哪些对话可以发送到该服务，尤其要留意需求群聊的共享配置。

## 配置

1. 在「系统设置 → 记忆 → OpenViking」填写 API URL、API Key 和相关性阈值，测试连接并保存。阈值范围为 0 到 1，默认 `0.60`。共享配置保存在数据目录的 `memory.json`，默认路径为 `~/.reind-acp/memory.json`。
2. 在「Agent 设置 → 记忆」启用 OpenViking 托管。基础路径留空时使用 `viking://user/default/peers/<Agent 名称>`。Rein 在其 `memories/` 子目录操作，已带该后缀时不会重复追加。
3. 在聊天右栏搜索，或点击「同步记忆」更新可浏览的片段列表。使用 CLI 时将下面的 `coder` 换成已配置的 Agent 名称。

```sh
rein memory status
rein memory sync --agent coder
rein memory list --agent coder --json
rein memory search --agent coder --query '代码审查输出偏好' --limit 5 --json
```

## 哪些内容会上传

| 范围 | 条件与内容 |
| --- | --- |
| 私聊、Spec 规划 | 对应 Agent 开启托管后，成功轮次按会话顺序在后台追加用户消息和可用的最终非推理回复。Spec 会话标识包含项目、需求和 Spec 信息 |
| 需求群聊 | 配好系统级连接后，按需求和连接记录同步进度，将标记为可同步的公开消息追加到 `rein-group-` 会话。群内执行提示词留在本机 |
| 工具与执行历史 | 由本机运行记录保存。查看工具调用、审批、失败和重试时查 Run 与事件 |

关闭单个 Agent 的托管不会关闭系统级群聊同步。对话追加与记忆提取是两个步骤，提取和提交时机取决于 OpenViking 服务配置。上传异常可检查 `daemon.log`。实现见[会话上传](../src/local_memory_recording.rs)和[群聊同步](../src/workflow/group_chat.rs)。

## 检索与编辑

启用后，Agent 可在 `rein context --json` 的能力清单中看到 `memory.search`，按需要主动检索。搜索词去除首尾空白后应为 1–500 个字符。CLI 默认返回 3 条达标摘要，可用 `--limit` 指定 1–10 条。检查返回的路径和分数，若有 `partial` 标记，结果可能不完整。

路径相对当前 Agent 的记忆目录。新建使用 `save`，修改前用 `read` 获取正文与版本，再用 `update --revision` 提交。发生冲突时重新读取。Agent 只能访问自身已启用的记忆，删除仅限本机用户。完整命令见 [CLI](cli.md#agent-配置会话配置与记忆)，检索与路径校验见[记忆模块](../src/agents/memory.rs)。
