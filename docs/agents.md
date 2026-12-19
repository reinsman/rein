# Agent 配置

Rein 使用通用 ACP Agent 注册模型，不限定 Codex / Pi 固定类型。`provider` 仅为可选展示标签与启动模板；运行能力（模型、思考强度、运行模式、恢复能力等）通过官方 SDK 优先协商 ACP v2，并按连接结果支持 v1。

```sh
rein agent add coder --command codex-acp --provider codex --directory /absolute/path/to/project
rein agent add reviewer --command claude-agent-acp --provider claude --directory /absolute/path/to/project
rein agent probe coder
rein agent capabilities coder
rein agent models coder
rein agent up coder
rein agent ls
rein agent inspect coder
rein agent down coder
rein agent rm coder
```

`add` 只保存配置，初始下线；执行 `rein agent up <名称>` 上线后才接受新消息。`down` 停止接受新消息，保留配置和历史。下线和删除会拒绝正在执行的 Agent。`rm` 只删除配置，保留历史；同名重新添加会再次关联这些历史。

## 配置文件

Agent 配置保存在 `<REIND_HOME>/agents/<名称>.json`：

```json
{
  "name": "coder",
  "provider": "codex",
  "enabled": false,
  "command": "codex-acp",
  "args": [],
  "directory": "/Users/you/project",
  "env": {},
  "env_passthrough": ["OPENAI_API_KEY"],
  "secret_refs": {},
  "model": null,
  "reasoning_effort": null,
  "mode": null,
  "read_only_mode": "read-only",
  "mcp_servers": [],
  "config_options": {},
  "personalization": null,
  "memory": null,
  "permissions": "workspace_write",
  "timeouts": {
    "startup_seconds": 30,
    "turn_seconds": 1800,
    "cancel_grace_seconds": 10,
    "idle_ttl_seconds": 300
  }
}
```

- 启动子进程默认执行 `env_clear()`，仅传递 `HOME`/`PATH`/`LANG`/`LC_ALL`/`TMPDIR`、`env_passthrough` 白名单、显式 `env` 和 `secret_refs`。
- API、CLI 和日志输出会自动将 `env` 值与 MCP 认证头/环境变量脱敏为 `[redacted]`。更新 Agent 时传入 `[redacted]` 会保留已保存的值。
- Rein 管理的环境变量（`REIN_AGENT_NAME`、`REIN_AGENT_RUN`、`REIND_HOME`、`REIN_HOME`、令牌及标记变量）禁止在配置中覆盖。

## 能力探测与动态配置

配置分层优先级：`Run 显式覆盖` → `Session 配置` → `Agent 默认配置` → `ACP Agent 自身默认配置`。

- 使用 `rein agent probe <name>` 探测 Agent 的 `initialize` 能力与可用 `configOptions`（缓存于 SQLite，记录启动配置指纹与过期状态 `stale`）。
- 私聊打开后自动读取会话选项或有效能力缓存，缺失或过期自动探测。配置统一使用 `configOptions` 和 `session/set_config_option`，模型变化后重新验证思考强度。显式选择不可用时提示错误。
- 对话输入框附近（私聊、分叉、TaskRun、群聊单个明确 `@目标`）提供基于 ACP 协商结果的模型、思考强度、模式及更多配置选择器。
- 修改默认作用于当前 Session；若当前有任务执行，修改将在下一轮生效，已排队消息保留提交时的配置快照。
- CLI 也提供一致接口：

```sh
rein session config get <session-id>
rein session config set <session-id> --model <id> --thought-level <id> --mode <id>
rein session config reset <session-id>
rein todo configure <task-id> --agent <name> --model <id> --thought-level <id> --mode <id>
```

## 权限与审批

审批策略控制 Rein 如何响应 ACP 的 `session/request_permission`：

| 策略 | 行为 |
| --- | --- |
| `workspace_write`（别名 `ask_for_approval`） | 将动态审批选项交给用户 |
| `approve_for_me` | 自动批准工作区内只读/搜索请求，其余交给用户 |
| `full_access` | 自动选择一次性允许（不能越过 Rein 业务角色权限） |
| `read_only` | 自动拒绝，仅放行 Review 所需的字面 scoped `rein` CLI 命令 |

`read_only_mode` 在显式选择 `read_only` 权限策略时指定 Agent 支持的只读模式 ID。Review 可在 Agent 默认或用户指定策略下运行测试、编写临时验证脚本并提交报告；业务代码修复交回 Coding。服务端校验任务范围、令牌和提交结果类型。目录锁只按显式权限策略决定。

## 内置 Skills

Rein 仅管理内置工作流技能（`<REIND_HOME>/skills/rein-platform` 与 `rein-spec`），通过 Context Builder / ACP `systemPrompt` 注入或提示路径。第三方 Agent 的私有配置文件（如 `config.toml`、`models.json`）及第三方 Skills 目录不再由 Rein 托管或修改。通过 `rein-spec` 更新接口刷新时，会保留用户已修改的文件，并拒绝符号链接目录。

## 账户额度与用量

`rein agent quota NAME --refresh --json` 查询 Agent 声明的 ACP quota 能力。额度按池、计量项、周期和重置时间展示。Console 支持刷新额度和查看输入框旁的上下文占用，`rein session usage ID --json` / `rein todo usage ID --json` 查询实际轮次 Token 与费用。缺失上报、查询失败、未知和零值分别显示，费用按币种记录。
