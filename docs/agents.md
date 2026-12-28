# Agent 配置

Rein 使用通用 ACP Agent 注册模型，不限定 Codex / Pi 固定类型。`provider` 是可选类型标识，参与新会话默认配置和沙箱绕过参数选择；运行能力（模型、思考强度、运行模式、恢复能力等）通过官方 SDK 优先协商 ACP v2，并按连接结果支持 v1。

## 推荐接入方式

已安装 Codex 或 Pi 的用户可以通过 `npx` 启动对应的 ACP 适配器。首次启动时 npm 可下载适配器及其依赖，后续启动可以利用 npm 缓存。Rein 不需要全局安装适配器。确认 `node`、`npx` 和已有 Agent 程序可用后，注册如下。

### Codex

```sh
rein agent add codex \
  --provider codex \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp \
  --env CODEX_PATH="$(command -v codex)"
```

`CODEX_PATH` 是 Codex ACP 适配器的环境变量，用来指定已有的 Codex 可执行文件。省略时，适配器会使用 npm 包提供的兼容 Codex 依赖。详见 [Codex ACP](https://github.com/agentclientprotocol/codex-acp)。

### Pi

```sh
rein agent add pi \
  --provider pi \
  --command npx \
  --arg=-y \
  --arg=pi-acp \
  --env PI_ACP_PI_COMMAND="$(command -v pi)"
```

`PI_ACP_PI_COMMAND` 指定本机 Pi 的可执行路径。`pi-acp 0.0.36` 也可以从 `PATH` 查找 Pi，因此 daemon 的 `PATH` 已包含目标 Pi 时可以省略该参数。详见 [Pi ACP](https://www.npmjs.com/package/pi-acp)。

以上命令按 npm 解析的版本启动适配器。需要固定版本时，可将包参数改为 `@agentclientprotocol/codex-acp@2.16.1` 或 `pi-acp@0.0.36`。ACP 协议版本由 Rein 自动协商。

如果 Node.js 通过 nvm 管理，daemon 启动时继承的 `PATH` 可能与当前终端不同，也可以在注册命令中追加 `--env PATH="$(dirname "$(command -v node)"):$PATH"`，确保适配器使用当前选定的 Node.js 版本。Pi 的 Node.js 版本需要满足所安装 Pi 及适配器的要求。

### Antigravity CLI

Antigravity CLI（`agy`）官方原生内置 ACP v1 stdio Server（`agy acp`），无需额外 npx 适配器，直接注册即可：

```sh
rein agent add antigravity \
  --provider antigravity \
  --command "$(command -v agy)" \
  --arg=acp \
  --env-passthrough HTTP_PROXY \
  --env-passthrough HTTPS_PROXY \
  --env-passthrough NO_PROXY

rein agent probe antigravity
rein agent up antigravity
```

- **认证**：默认复用本机 `agy` 登录凭据（`~/.gemini/antigravity-cli`）；首次登录可先在终端执行 `agy` 或 `agy acp --login`。若使用 API Key，可追加 `--env-passthrough GEMINI_API_KEY`。
- **网络代理**：Rein 启动子进程默认执行 `env_clear()`，需要代理访问 Google 服务时保留上述 `--env-passthrough` 参数（或改为 `--env HTTP_PROXY=... --env HTTPS_PROXY=... --env NO_PROXY=localhost,127.0.0.1`）；直连环境可省略代理参数。
- **已验证能力**：ACP v1、动态 `configOptions`（`model`、`thought_level`、`mode` 及模型联动）、`session/resume` / `session/load` / `session/close`、`additionalDirectories`、`mcpCapabilities.http`、流式工具调用与标准 ACP `diff` 文件变更、权限审批、`usage_update` 上下文占用及轮次 Token 用量。详见 [Antigravity ACP Server](https://antigravity.google/docs/cli/acp/)。

### CLI 参数与生命周期

`--command` 指定一个可执行程序，`--arg` 逐项传递启动参数（可重复），`--env KEY=VALUE` 为 Agent 子进程设置环境变量（可重复）。`--provider` 可省略或使用自定义类型标签。

```sh
rein agent probe codex
rein agent capabilities codex
rein agent models codex
rein agent up codex
rein agent probe pi
rein agent up pi
rein agent probe antigravity
rein agent up antigravity
rein agent ls
rein agent inspect codex
rein agent down codex
rein agent rm codex
```

`add` 只保存配置，初始下线；执行 `rein agent up <名称>` 上线后才接受新消息。`down` 停止接受新消息，保留配置和历史。下线和删除会拒绝正在执行的 Agent。`rm` 只删除配置，保留历史；同名重新添加会再次关联这些历史。

## 环境变量与代理

需要代理时，在注册命令中追加以下参数，端口按实际代理设置填写。

```sh
rein agent add codex \
  --provider codex \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp \
  --env CODEX_PATH="$(command -v codex)" \
  --env HTTP_PROXY=http://127.0.0.1:7890 \
  --env HTTPS_PROXY=http://127.0.0.1:7890 \
  --env NO_PROXY=localhost,127.0.0.1
```

`NO_PROXY` 用于让支持这些环境变量的客户端绕过代理访问本机 Rein API。代理变量同样适用于 Pi，是否使用代理取决于适配器、npm、Agent 和模型客户端各自的实现。

也可以用 `--env-passthrough HTTP_PROXY --env-passthrough HTTPS_PROXY --env-passthrough NO_PROXY` 从 daemon 的环境继承变量。认证密钥宜使用已有的环境变量白名单或 `secret_refs`，避免直接写入注册命令。

## 自定义启动脚本

如需在启动 ACP 适配器前初始化环境，可以使用一个独立的 shell 脚本，例如 `~/start-codex-acp.sh`。

```bash
#!/bin/bash
set -e
source "$HOME/setup-codex.sh" >&2
exec npx -y @agentclientprotocol/codex-acp "$@"
```

```sh
rein agent add codex \
  --provider codex \
  --command /bin/bash \
  --arg="$HOME/start-codex-acp.sh" \
  --env CODEX_PATH="$(command -v codex)"
```

如果仅需要在启动 Codex 本体前执行初始化，则创建 `~/start-codex.sh`。

```bash
#!/bin/bash
set -e
source "$HOME/setup-codex.sh" >&2
exec "$HOME/.local/bin/codex" "$@"
```

```sh
chmod +x "$HOME/start-codex.sh"
rein agent add codex \
  --provider codex \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp \
  --env CODEX_PATH="$HOME/start-codex.sh"
```

Pi 同样可以用 `--command /bin/bash` 启动 ACP 包装脚本，或通过 `--env PI_ACP_PI_COMMAND=/absolute/path/to/start-pi.sh` 指定 Pi 本体的可执行包装脚本。脚本应使用 `exec` 启动目标程序、原样传递 `"$@"`，初始化日志输出到 `stderr`，以免干扰通过 `stdout` 传输的协议数据。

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
  "permissions": "workspace_write"
}
```

- `timeouts` 为可选配置，省略整个对象或其中的字段时使用以下默认值（单位为秒）：

  | 字段 | 默认值 | 含义 |
  | --- | --- | --- |
  | `startup_seconds` | 30 | ACP 启动及会话初始化超时 |
  | `turn_seconds` | 1800 | 单轮执行超时 |
  | `cancel_grace_seconds` | 10 | 取消后的等待宽限时间 |
  | `idle_ttl_seconds` | 1800 | ACP 进程空闲保活时间（30 分钟）；超时后回收进程，下次消息恢复原会话。当进程池达到容量上限时，空闲进程可能提前被回收。 |

- 启动子进程默认执行 `env_clear()`，仅传递 `HOME`/`PATH`/`LANG`/`LC_ALL`/`TMPDIR`、`env_passthrough` 白名单、显式 `env` 和 `secret_refs`。
- API、CLI 和日志输出会自动将 `env` 值与 MCP 认证头/环境变量脱敏为 `[redacted]`。更新 Agent 时传入 `[redacted]` 会保留已保存的值。
- Rein 管理的环境变量（`REIN_AGENT_NAME`、`REIN_AGENT_RUN`、`REIND_HOME`、`REIN_HOME`、令牌及标记变量）禁止在配置中覆盖。

## 能力探测与动态配置

配置分层优先级：`Run 显式覆盖` → `Session 配置` → `Agent 默认配置` → `ACP Agent 自身默认配置`。

- 使用 `rein agent probe <name>` 探测 Agent 的 `initialize` 能力与可用 `configOptions`（缓存于 SQLite，记录启动配置指纹与过期状态 `stale`）。
- 私聊打开后自动读取会话选项或有效能力缓存，缺失或过期自动探测。配置统一使用 `configOptions` 和 `session/set_config_option`，模型变化后重新验证思考强度。显式选择不可用时提示错误。
- 对话输入框附近（私聊、分叉、TaskRun、群聊所选对话对象）提供基于 ACP 协商结果的模型、思考强度、模式及更多配置选择器。
- 需求群聊没有常驻对话对象选择器。`@Agent` 点名成员，`@任务` 和 `@Spec` 附带上下文。未点名时默认交给主 Agent，未配置主 Agent 时可选择成员，或由唯一可用成员回答。通过 + 菜单直接创建并指派任务。引用消息保存原消息 ID，明确点名优先。引用普通答复且未点名时，默认由原作者回答。
- 可选的火山 System One 支持语义路由、续聊、任务操作建议及多轮讨论。决策默认关闭。启用后如需手动确认任务操作，请开启 `require_confirmation`，详见[群聊路由与确认](group-routing.md)。讨论中的 Agent 使用普通 Group 权限。
- 在任务详情的工作会话中继续对话。运行中的任务通过 Session Inbox Queue 收到提问；任务结束后继续追问使用同一执行会话。重试开启新的执行会话。
- 群聊按需求、Agent 和角色复用 Session。协调与普通讨论各自保存系统指令。任务首次执行保存本次任务说明和工作目录。ACP 支持系统提示词时使用原生字段，否则在初始化时附加独立文本块。
- 修改默认作用于当前 Session；若当前有任务执行，修改将在下一轮生效，已排队消息保留提交时的配置快照。派发前按当前会话重新核对执行计划。若审批策略、原生权限模式或身份发生冲突，或者新的文件隔离要求无法满足，队列会暂停并显示原因。恢复投递时会重新校验。请撤回冲突消息，核对当前设置后重新发送。
- CLI 也提供一致接口：

```sh
rein session config get <session-id>
rein session config set <session-id> --model <id> --thought-level <id> --mode <id>
rein session config reset <session-id>
rein todo configure <task-id> --agent <name> --model <id> --thought-level <id> --mode <id>
```

## 接入诊断

在 Agent 设置的“模型与思考”页点击“探测能力”，或运行 `rein agent probe NAME --json`。能力接口 `GET /api/agents/{name}/capabilities` 返回 `diagnostic`，包括命令、目录、参数个数、协议、上次成功阶段、失败阶段、采样时间和下一步。探测通过 ACP initialize 和 session/new 验证当前目录，缺少可选配置也可以成功。首条回复由用户主动发送消息后记录。切换命令、目录或认证环境后重新探测。

探测失败时，CLI 的 JSON 错误码以 `ACP_PROBE_` 开头，消息包含失败阶段和下一步。只有 Agent 提供有效的参数位置时才显示参数序号。命令缺失或不可执行时检查路径与权限。握手失败时检查版本和参数。建会话需要登录时，先按 Agent 提供的方式在外部登录。超时后可重试。服务端对未知故障保留通用提示，避免把外部错误内容当作操作指令。

## 权限与审批

当本轮、会话、Agent 和类型默认值均未指定权限时，执行层默认使用 `workspace_write`，等待用户审批。显式设置的 `full_access` 继续生效。类型默认值只在明确允许全部时附加绕过参数。收紧策略时清除继承的绕过参数并重建进程。手写绕过参数与限制策略冲突时，先修改启动参数。升级前没有绕过快照的会话按关闭处理。

以下策略控制 Rein 如何响应 ACP 的 `session/request_permission`。进程直接访问本机文件的能力取决于实际启动方式和执行环境。

| 策略 | 行为 |
| --- | --- |
| `workspace_write`（别名 `ask_for_approval`） | 将动态审批选项交给用户 |
| `approve_for_me` | 自动批准工作区内只读/搜索请求，其余交给用户 |
| `full_access` | 自动选择一次性允许（不能越过 Rein 业务角色权限） |
| `read_only` | 自动拒绝，仅放行 Review 所需的字面 scoped `rein` CLI 命令 |

`read_only_mode` 在显式选择 `read_only` 权限策略时指定 Agent 支持的只读模式 ID。Review 可在 Agent 默认或用户指定策略下运行测试、编写临时验证脚本并提交报告；业务代码修复交回 Coding。服务端校验任务范围、令牌和提交结果类型。当前本机进程的文件隔离未经验证，主目录和附加目录都使用独占锁，父子路径和符号链接按规范路径检测冲突。原生只读模式必须协商成功并回读一致。需要强制文件隔离时，发送配置 `require_file_isolation: true`，当前环境会在启动前拒绝。

`rein agent permission get NAME --json`、能力接口、会话配置与运行记录提供 `execution_plan`。其中 `requested`、`source` 和 `approval` 表示策略及来源，`native_mode` 和 `mode_source` 表示原生模式，`bypass`、`isolation`、`lock` 和 `blocked_reason` 表示启动限制。实际协商结果见 `effective_config`。适配器显式声明 `_meta["rein.user_question"] = true` 时，Rein 等待用户选择原始选项 ID，即使当前策略允许全部。

## 内置 Skills

Rein 仅管理内置工作流技能（`<REIND_HOME>/skills/rein-platform` 与 `rein-spec`），通过 Context Builder / ACP `systemPrompt` 注入或提示路径。第三方 Agent 的私有配置文件（如 `config.toml`、`models.json`）及第三方 Skills 目录不再由 Rein 托管或修改。通过 `rein-spec` 更新接口刷新时，会保留用户已修改的文件，并拒绝符号链接目录。

## 账户额度与用量

`rein agent quota NAME --refresh --json` 查询 Agent 声明的 ACP quota 能力。额度按池、计量项、周期和重置时间展示。Console 支持刷新额度和查看输入框旁的上下文占用，`rein session usage ID --json` / `rein todo usage ID --json` 查询实际轮次 Token 与费用。缺失上报、查询失败、未知和零值分别显示，费用按币种记录。
