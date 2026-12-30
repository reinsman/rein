# 命令行

使用 `./rein.sh` 调用仓库内已构建的 CLI。`rein help` 查看命令，`--json` 用于程序化调用。

```sh
rein init # 初始化本地运行目录并启动 daemon
rein daemon start
rein daemon status
rein daemon stop
rein daemon restart
rein daemon prune --days 30 --json
```

`run.sh` / `stop.sh` 等价于 daemon start / stop。`daemon status` 与 `daemon stop` 在 `daemon-http.json` 缺失时也会检测 `daemon.lock`（及旧版 `reind.sock`），避免误报已停止。`daemon start` 与 `daemon prune` 在 `daemon.log` 超过 10 MiB 时自动将其轮转为 `daemon.log.1`。`daemon prune --days N` 清理超过指定天数的已结束运行记录、事件、审计日志、已同步的工作流通知以及无引用的历史已替代（`superseded`）任务。start 提供并打印地址，不自动启动浏览器。队列任务默认要求 Agent 无窗口运行浏览器测试和截图，不连接用户正在使用的浏览器；只有用户明确要求时才打开窗口。这个约束写在任务指令中，不改变原生 Agent 的权限或工具配置。


## 输出、分页和统计

`--brief` 和 `--full` 是互斥的全局选项，在子命令前后都可使用。只影响这次调用。列表和常用写入回执默认精简，`get`、`inspect`、文档读取和计划差异默认详细。两种模式均受当前角色及对象范围约束。加 `--json` 输出紧凑的 JSON。服务管理命令默认输出人类可读文本，使用 `--json` 时输出状态对象。参数错误和执行错误在 stderr 输出 JSON 错误对象；退出码 0 表示成功、1 通用错误、2 参数错误、3 资源不存在、4 权限不足、5 状态冲突、6 超时、7 daemon 不可用（已分类的错误）。

```sh
rein --brief todo list --requirement "$REQ" --role coding --limit 5 --json
rein todo list --requirement "$REQ" --role coding --cursor "$CURSOR" --limit 5 --json
rein todo list --requirement "$REQ" --count --group-by status --json
rein todo get "$TASK" --brief --json
rein todo get "$TASK" --json
rein spec list --phase building --count --group-by requirement --json
rein agent ls --enabled true --json
rein run list --state failed --limit 5 --json
```

分页默认每页 20 条，`--limit` 范围为 1 至 100。读取 `pagination.has_more`，为真时原样传递 `pagination.next_cursor`。可以更改页大小和详细程度，保持命令、身份范围、筛选条件以及显式指定的 `--before` 一致。末页 `next_cursor` 为 null。切换条件或收到 `INVALID_CURSOR` 时从第一页重新查询。即使指定 `--full` 也只返回一页。

`--count` 统计符合筛选条件的所有可见记录，返回 `{"total":3}`。追加 `--group-by status` 后还会返回类似 `"groups":{"todo":2,"running":1}` 的分组。空关联用 `(none)` 表示。统计不与 `--limit`、`--cursor` 同用。

| 命令 | 游标 | 范围与筛选 | 可分组字段 |
|---|---|---|---|
| `project list` | 否 | 当前可见项目 | 仅计数 |
| `requirement list` | 是 | `--project` | project |
| `spec list` | 是 | `--requirement`、`--phase`、`--kind` | phase、kind、requirement |
| `todo list`、`todo status`、`doctor todo` | 是 | `--requirement`、`--status todo\|running\|done`、`--role coding\|review`、`--agent`、`--spec` | status、role、agent、spec、requirement |
| `agent ls` | 否 | `--enabled true\|false` | enabled、provider |
| `agent skill list NAME` | 是 | `--enabled true\|false` | enabled |
| `agent model list [NAME]` | 否 | Agent 名称 | provider、model |
| `memory list` | 是 | `--agent` | 仅计数 |
| `chat list` | 是 | `--agent` | 仅计数 |
| `chat history` | 是 | `--requirement`、`--before`、`--before-id`、`--after`、`--task`、`--discussion`、`--unseen` | kind、agent |
| `run list` | 是 | `--agent`、`--state` | state、agent、provider |

需求、Spec 和 Todo 按不可变 ID 升序，记忆与 Skill 按路径升序。会话按首次运行、运行按写入顺序从新到旧。群聊从最新一页向前查询，页内按时间正序。游标记录排序位置，每次读取最新状态，翻页期间新增或改变筛选归属的对象可能需要刷新首屏才能看到。

- `memory list` 默认只给路径，`memory search` 按相关度返回摘要，可传 `--limit 1` 到 `10`，默认 3，无游标。需要原文时用 `memory read`。
- `chat list` 精简为会话摘要，`chat history` 精简为消息预览，正文预览最多 120 个字符。查看完整内容时指定 `--full`。
- `spec plan get --brief` 保留任务编号、标题与验收关联。`spec plan diff --brief` 展示变更计数及影响范围。应用前读取完整差异取得 token。文档摘要不能替代审阅全文。
- `doctor` 默认聚焦异常项，`doctor --full` 查看完整诊断。任务详情用 `todo get`，交接索引用 `todo artifacts ID --brief`。


## 业务对象与角色权限

在 Console 的「系统设置 → Agent 角色」选择主 Agent。主 Agent 默认可在私聊中管理项目和系统配置，在需求群中接收默认对话并安排和跟踪任务，在 Spec 会话中负责规划。升级时优先保留原 Spec 主责人，未设置时沿用原系统负责人。每轮的权限取决于会话和任务身份，可用 `rein context --json` 查看 `allowed_actions` 和绑定的 ID。

| 场景 | 可执行的业务操作 |
| --- | --- |
| 主 Agent 独立私聊 | 跨项目查询，创建和更新项目与需求，创建和启动 Spec，管理 Todo，调整角色池、自动领取和 Agent 上下线 |
| 需求群内的主 Agent | 更新当前需求，创建和启动该需求的 Spec，管理当前需求的 Todo |
| 需求群内的普通 Agent | 查询当前需求的项目、需求、Spec、Todo |
| 主 Agent 在 Spec 会话中 | 查询当前 Spec 及其关联的任务，更新当前 Spec 文档 |
| Coding、Review | 查询本轮任务、交接文件和关联的 Spec，提交各自的执行或验收证据 |

## 项目与需求

在终端中，将下列示例的环境变量替换为上一步返回的 ID。独立私聊中同样需要明确目标。需求群可以省略当前需求的 `--requirement`。

```sh
rein project list --json
rein project create --name 商城 --json                                    # 未指定目录时自动使用托管工作区 <REIND_HOME>/workspaces/projects/<project-id>/
rein project create --name 商城 --directory "$PWD" --json                 # 可重复传入 --directory 绑定本机目录，第一个为首选
rein project get "$PROJECT_ID" --json
rein project update "$PROJECT_ID" --name 商城平台 --description '管理订单和退款' --json
rein project delete "$PROJECT_ID" --dry-run --json
rein project delete "$PROJECT_ID" --json
rein requirement list --project "$PROJECT_ID" --json
rein requirement create --project "$PROJECT_ID" --title 退款 --json
rein requirement get "$REQUIREMENT_ID" --json
rein requirement update "$REQUIREMENT_ID" --title 退款进度 --description '展示最新退款状态' --json
rein requirement delete "$REQUIREMENT_ID" --dry-run --json
rein requirement delete "$REQUIREMENT_ID" --json
```

`project create` 支持 `--name`、`--description` 与可选的 `--directory`（仅本机用户可传入，可重复指定绝对路径，第一个为首选目录）；未传 `--directory` 时，Rein 会在首次执行时自动创建并使用项目托管工作区 `<REIND_HOME>/workspaces/projects/<project-id>/`，该项目下的群聊、Spec 与任务中的全部 Agent 共享该目录。`project update` 用于更新 `--name` 和 `--description`（绑定或调整外部工作目录请在 Console 的「编辑项目 → 工作目录」操作；若清空外部目录，则自动回退到项目托管工作区）。需求可更新 `--title` 和 `--description`，同一项目内需求标题唯一。主 Agent 可以创建未绑定外部目录的项目。`project delete`、`requirement delete`、`spec delete` 仅限本机用户执行，要求目标下没有活跃中的运行或群聊回复；删除项目时会清理其托管工作区，但绝不删除用户绑定的外部工作目录。

## Spec 规划与文档

```sh
rein spec list --requirement "$REQUIREMENT_ID" --json
rein spec create --requirement "$REQUIREMENT_ID" --title 刷新退款进度 --description '修复详情页状态滞后' --kind bugfix --json
rein spec start "$SPEC_ID" --json
rein spec get "$SPEC_ID" --json
rein spec document get "$SPEC_ID" requirements.md --json
rein spec plan get "$SPEC_ID" --json
rein spec plan diff "$SPEC_ID" --json
rein spec delete "$SPEC_ID" --json
```

`create` 创建 Spec，默认类型为 `feature`。`start` 发起首次规划对话，启动失败时复用原 Spec ID 重试。主 Agent 忙碌时需等该轮结束。文档可选 `requirements.md`、`design.md`、`tasks.md`。`plan get` 在规划期读取草稿，构建后返回当前执行计划。`plan diff` 预览待应用变更，确认和应用见 [Spec 工作流](spec-workflow.md)。

## Todo 与执行角色

```sh
rein agent role get --json
rein agent role set --main-agent planner --coding-agent coder --review-agent reviewer --automatic true --max-repair-rounds 3 --json
rein todo status --json
rein todo list --requirement "$REQUIREMENT_ID" --json
rein todo create --requirement "$REQUIREMENT_ID" --title 检查退款缓存 --json
rein todo get "$TASK_ID" --json
rein todo update "$TASK_ID" --description '核对退款成功后的缓存失效时间' --json
rein todo explain "$TASK_ID" --json
rein todo start "$TASK_ID" --json
rein todo stop "$TASK_ID" --json
rein todo retry "$TASK_ID" --json
rein todo handoff "$TASK_ID" "$FILE" --json
```

角色池按提供的参数整体替换，同一参数可以重复指定。`--max-repair-rounds`（范围 `1..=20`，默认 `3`）限制同一 Spec 连续自动返修的最大轮数，超限后自动暂停 Spec 与返修任务并通知用户。自动领取开启后任务可能立即开始。手动 `start` 可跳过自动领取开关、Spec 暂停和计划顺序，仍受角色可用性及目录占用限制。`stop` 暂停领取并请求取消运行，`retry` 用于失败或中断的任务。执行状态以 `get` 返回值为准。

`todo create` 在需求下创建独立任务，支持 `--role coding|review`、`--agent NAME` 指定角色池内执行者、`--description` 或 `--description-stdin`。Agent 建单必须传 `--request-id`，同一条消息的同一操作重试时复用该 ID 和参数。内容冲突会报错。主 Agent 可以用 `todo configure ID --agent NAME` 在授权需求内改派待执行任务；执行模型等设置仍由用户管理。`update` 只编辑待开始的独立任务说明。修改 Spec 计划项时，在 Spec 中预览和应用变更。

`todo status` 汇总可见范围内运行中和待开始的任务，可传 `--requirement` 限定需求。每项与 `todo explain` 返回相同的字段。

`explain` 返回当前首个领取阻塞原因 `blocked_reason`，例如自动领取关闭、前置任务未完成、角色池为空、Agent 忙碌、目录冲突或执行容量已满。值为空时结合 `status`、`execution_state` 判断是否在等待输入或审批。`handoff` 的文件名来自 `get` 返回的 `task.handoffs[].file`。

## Spec 确认与执行

先读 `spec document get` 的正文和 `revision`。下面各个版本值分别取自对应文档的最新审阅结果。更新后需要重新阅读，版本冲突时保留本地草稿，核对差异。

```sh
rein spec document update "$SPEC_ID" requirements.md --file ./requirements.md --revision "$REV" --json
rein spec approve "$SPEC_ID" --revision "$REQUIREMENTS_REV"
rein spec approve "$SPEC_ID" --revision "$DESIGN_REV"
rein spec build "$SPEC_ID" --revision "$TASKS_REV"
rein spec task submit "$SPEC_ID" --item T-01
rein spec pause "$SPEC_ID"
rein spec resume "$SPEC_ID"
rein spec verify "$SPEC_ID"
rein spec complete "$SPEC_ID"
```

`approve` 依据当前阶段确认需求或设计，下一份文档可由主 Agent 或用户撰写。`build` 确认任务文档，冻结执行计划。程序校验上游版本和任务关联，重复提交同一计划项返回原 Todo。暂停控制自动领取。所有开发任务通过后才能提交验收，验收通过后才能完成。用 `spec get` 查看阶段、审批记录 `approvals` 和待应用变更。

- 未构建时，`rein spec reopen "$SPEC_ID"` 回到需求审阅，清除当前确认，保留历史。
- 构建后，先用 `rein spec plan diff "$SPEC_ID" --json` 审阅草稿，确认后用 `rein spec plan apply "$SPEC_ID" --token "$TOKEN"` 提交 `changes.token`。可加 `--stop-running` 请求停止受影响的运行。草稿变更后必须重新预览。未应用的草稿不改变当前验收依据。
- CLI 的 approve、build、complete、reopen 和 plan apply 仅限本机用户。Spec Agent 可更新当前文档。主 Agent 和群协调者可在授权范围内暂停、恢复、提交计划项和发起验收。

## Agent 接入与权限

使用已安装的 ACP stdio 命令。通用适配器可省略 `--provider`，需要多个启动参数时重复传入 `--arg`。注册只保存配置，上线后按需启动进程。探测用于确认协议与能力，实际回复还取决于适配器的认证和模型配置。

```sh
rein agent add NAME --command /path/to/agent --directory "$PWD"
rein agent ls --json
rein agent inspect NAME --json
rein agent up NAME
rein agent probe NAME --json
rein agent permission get NAME --json
rein agent down NAME   # 空闲时下线，保留配置和历史
rein agent rm NAME     # 删除空闲 Agent 的配置，保留历史
```

`execution_plan` 显示有效审批策略、来源、原生模式、绕过参数和阻塞原因。工具审批与 Rein 业务授权分开检查。目录锁用于协调并发，文件访问能力取决于 Agent 和操作系统。

| 策略 | ACP 请求处理 |
| --- | --- |
| `workspace_write`（默认） | 交由用户选择审批选项 |
| `approve_for_me` | 自动批准符合条件的工作区只读或搜索请求，其余交给用户 |
| `full_access` | 自动选择一次性允许，仍受业务角色限制 |
| `read_only` | 默认拒绝，允许受限的 Review 报告命令 |

## Agent 配置、会话配置与记忆

OpenViking 的服务配置和数据范围见[记忆说明](memory.md)。

```sh
rein agent capabilities NAME
rein agent models NAME
rein agent update NAME --model MODEL --thought-level high --mode MODE
rein agent model list [NAME]
rein agent model set NAME MODEL
rein agent skill list NAME
rein session config get SESSION_ID
rein session config set SESSION_ID [--model MODEL] [--thought-level LEVEL] [--mode MODE] [--option KEY=VALUE]
rein session config reset SESSION_ID
rein agent quota NAME [--refresh] --json
rein session state SESSION_ID --json
rein session usage SESSION_ID --json
rein todo usage TASK_ID --json
rein todo configure TASK_ID --agent NAME [--model MODEL] [--thought-level LEVEL] [--mode MODE]
rein context checkpoint save --file PATH   # 支持本地 Markdown 文件，或 --file - 从 stdin 读取（上限 64 KiB）
rein context checkpoint get ID
rein context checkpoint list [--session ID] [--task ID]
rein memory status
rein memory sync --agent NAME
rein memory list --agent NAME
rein memory search --agent NAME --query '代码审查'
rein memory save --agent NAME --path preferences/review.md --content '按严重程度排序'
rein memory read --agent NAME --path preferences/review.md --json
rein memory update --agent NAME --path preferences/review.md --revision "$REV" --content '先列高风险问题'
rein memory delete --agent NAME --path preferences/review.md
```

配置变更要求目标 Agent 空闲（会话配置可在运行中提交，下一轮生效）。`probe` / `capabilities` / `models` 通过 ACP v2/v1 协商或读取 SQLite 中的能力快照。Rein 仅管理内置工作流技能（`rein-platform` / `rein-spec`），不支持启停第三方 Agent 技能。Agent 只能操作本人已启用的记忆，路径相对其记忆目录。写入仅支持普通 Markdown 文件，`save` 防止覆盖已有内容，`update` 使用 `read` 返回的版本。删除仅限本机用户。

更新 Agent 可执行文件或外部适配器后，Rein 会根据启动配置、可执行文件身份及缓存时间识别过期能力。能力快照超过五分钟标记为 `stale`。打开新对话或没有存活 ACP 进程的旧会话时，Console 会重新探测过期目录。可点击模型菜单标题旁常驻的「刷新模型」图标更新候选列表，或运行 `rein agent probe NAME` 后重新打开会话。存活进程仍使用本会话实际协商的配置。刷新不会自动改选模型，也不会改写历史执行记录。

### 注册时指定环境变量

`rein agent add` 支持重复传入 `--env KEY=VALUE`，将变量保存到 Agent 配置的 `env` 字段，启动 ACP 子进程时生效，与 Console 配置环境变量共用同一机制。值可以包含空格、等号或为空字符串；同名键以最后一次指定为准。`--env-passthrough KEY` 则从 reind 的进程环境读取白名单变量。配置遵循现有环境变量名称与 Rein 保留变量校验规则，CLI 和 API 返回的 `env` 值会脱敏。

```sh
rein agent add codex \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp@2.16.1 \
  --env CODEX_PATH="$HOME/.local/bin/codex"

rein agent add pi \
  --command npx \
  --arg=-y \
  --arg=pi-acp@0.0.36 \
  --env PI_ACP_PI_COMMAND="$(which pi)"

rein agent add antigravity \
  --provider antigravity \
  --command "$(command -v agy)" \
  --arg=acp \
  --env-passthrough HTTP_PROXY \
  --env-passthrough HTTPS_PROXY \
  --env-passthrough NO_PROXY

rein agent up codex
rein agent up pi
rein agent up antigravity
```

`--env` 的值以明文保存到本机 Agent JSON 配置。认证凭证可使用 `--env-passthrough` 或 Agent 配置中的 `secret_refs`。

## 会话、运行与诊断

```sh
rein chat list --agent NAME
rein chat get SESSION_ID --agent NAME [--before CURSOR]
rein chat send --agent NAME [--session SESSION_ID] --text TEXT --request-id UUID
rein chat fork RUN_ID --text TEXT --request-id UUID
rein chat members --requirement ID
rein chat message MESSAGE_ID --requirement ID
rein chat history --requirement ID [--before SEQUENCE | --before-id MESSAGE_ID | --after MESSAGE_ID]
rein chat history --unseen --limit 10 --json
rein chat send --requirement ID --text TEXT --request-id UUID
rein chat mention --requirement ID --agent NAME [--agent OTHER] --text TEXT --request-id UUID
rein run list [--agent NAME]
rein run get RUN_ID
rein run instruct RUN_ID --text TEXT --command-id UUID
rein run stop RUN_ID --command-id UUID
rein todo instruct TASK_ID --text TEXT --command-id UUID
rein todo artifacts TASK_ID
rein todo delete TASK_ID
rein doctor
rein doctor agent NAME
rein doctor memory
rein doctor todo [--requirement ID]
```

群聊消息 ID 用于定位，排序使用 `sequence`。`--after` 从锚点之后正序读取，`--before-id` 向前翻页，均排除锚点。分页时保留查询条件并传入 `pagination.next_cursor`。默认每页 20 条，最多 100 条。Agent 自动使用当前需求，`rein context --json` 返回当前消息元数据和引用 ID。

`--unseen` 仅供 Agent 使用，按 Session 保存已返回的连续位置，以当前群聊消息为上界，跳过已投递给该 Session 的消息和对应答复。此模式返回全文，读取后推进位置。需要重读时用消息 ID 或普通分页。

用户的需求群聊 `chat send` 默认由主 Agent 响应；未配置主 Agent 时仅记录消息。`chat mention` 显式邀请指定 Agent 在群中发言。Console 支持开头点名、`@所有人` 和自然语言讨论邀请。用 `rein agent role set --max-discussion-members 5` 可把讨论人数限制为 5，设为 0 恢复全部可用成员。详见[群聊路由](group-routing.md)。可选 System One 增强只作用于新版 Console 的自然消息，CLI 的显式 `chat send` / `chat mention` 保持原行为。

方括号表示可选参数。新操作使用新 UUID，同一次重试复用 ID 和内容。私聊、分叉、直接控制运行和删除 Todo 仅限本机用户。群内协调者可以发消息、@ 其他 Agent、指导当前任务。Agent 发言保留身份，不能以用户名义派单。运行指令发给当前尝试，停止请求的最终结果用 `run get` 查看。

Coding 和 Review 在各自的任务进程内提交证据，任务与运行 ID 由 Rein 绑定。以下两种命令按角色选用。失败时用 `failed`，验收失败且有依据时可追加 `--responsible-task TASK_ID`。

```sh
rein todo result submit --outcome passed --summary TEXT --evidence TEXT --handoff ./handoff.md
rein todo review submit --outcome passed --summary TEXT --evidence TEXT --handoff ./handoff.md
```

程序校验运行结果与交接物后更新 Todo 和任务文档。`doctor` 汇总本机服务、项目、角色池、Agent 和记忆连接的诊断。`doctor todo` 返回当前可见的运行和排队阻塞情况。

## 运行环境

CLI 从 `REIND_HOME/daemon-http.json` 发现本机 HTTP 地址。Rein 启动的 Agent 使用当前轮次的 Bearer 令牌。缺失、格式错误或已失效的 Agent 凭证会被拒绝。继续会话会签发新令牌。无凭证的本机请求使用用户身份。项目工作区和本机资源的进程级访问由操作系统和原生 Agent 权限控制。

## 权限、审计与工作跟进

```sh
rein context --full --json
rein agent permission get NAME --json
rein doctor permissions --json
rein audit list --agent NAME --limit 20 --json
rein audit get ID --json
rein spec chat SPEC --text TEXT --request-id UUID
rein spec session list SPEC --json
rein spec session get SPEC SESSION --json
rein todo chat TODO --run RUN --text TEXT --request-id UUID
rein todo wait TODO --timeout 15 --json
rein run wait RUN --timeout 15 --json
rein run get RUN --json
rein run reply RUN --attempt-id ATTEMPT --interaction-id INTERACTION --command-id UUID --response '{"decision":"accept"}' --json
rein todo sync retry MESSAGE_ID
rein chat mentions --requirement ID --json
rein chat forks SESSION --json
```

审计按本轮 Agent 记录操作、资源、范围和结果，省略请求正文与令牌。审计查询仅供本机用户。等待最长 120 秒，返回 `timed_out`，遇到等待审批或输入的状态也会返回。群协调者可等待范围内的 Todo，Spec 主 Agent 可读当前 Spec 会话。本机用户负责发送 Spec 用户消息、对已结束的任务续聊、等待任意运行及读取私聊分叉。

主 Agent 可由本机用户通过 `agent role set --main-agent NAME` 配置，或使用 `--clear-main-agent` 清除。执行中的 Agent 不可变更主 Agent 归属。

`run reply` 使用 `run get` 返回的 attempt 和 interaction ID，响应 JSON 使用 ACP Agent 返回的动态 `option_id`，例如 `{"option_id":"allow"}` 或 `{"option_id":"deny"}`。同一次回复重试复用 command ID 和响应内容。

`run instruct` 保留当前尝试的兼容指导命令，`--interrupt` 会取消当前轮后继续执行指导。统一 Inbox 新入口如下。

```sh
rein session inbox list SESSION_ID --json
rein session inbox send SESSION_ID '下一轮执行' --mode queue --idempotency-key UUID
rein session inbox send SESSION_ID '补充当前指导' --mode steer
rein session inbox send SESSION_ID '状态通知' --mode notify
rein session inbox edit SESSION_ID MESSAGE_ID '修改后的正文' --revision 1
rein session inbox withdraw SESSION_ID MESSAGE_ID --revision 2
rein session inbox read SESSION_ID MESSAGE_ID
rein session inbox resolve SESSION_ID MESSAGE_ID --action confirmed
rein session stop SESSION_ID
rein session inbox resume SESSION_ID
```

排队消息由服务端持久保存。重试请沿用原 `idempotency_key`、正文、发送模式和显式配置。按 `GET /api/sessions/{id}/inbox/intent/{key}` 查询原消息，未找到时返回 `message: null`。编辑、撤回后重放原请求会读取当前状态。编辑和撤回必须传入刚读取的消息 revision（示例从 1 编辑到 2），不能使用排序号 seq。每次修改版本加一。旧客户端缺版本时写入失败，冲突后重新列出消息，核对当前正文与状态后再决定是否提交。明确再发同文时使用新键。派发和恢复时均会检查当前执行计划。收紧权限或要求文件隔离后，旧快照与当前约束冲突时保留原消息并暂停，查看 Inbox 的 pause_reason 后撤回并重新确认。Spec 队列在派发前核对主 Agent、会话、阶段和文档版本。变更后请撤回旧消息，检查新目标后重新发送。结果未知时先确认送达情况，再恢复队列。


Queue 保存提交时配置快照；Steer 只在已验证的活跃 v2 连接发送追加 Prompt，不中断当前工作。Notify 保留为未读通知，不唤醒 Agent。停止或执行失败时，只暂停有排队消息或未决投递的会话。投递结果未知时，先用 `resolve` 确认或丢弃。如仍有排队消息，使用 `resume` 继续或逐条撤回。队列清空后自动解除投递暂停，服务启动时也会清理历史空队列的暂停状态。

Rein 仅管理内置工作流技能，运行 `rein agent skill install NAME` 可在不覆盖用户自定义编辑的前提下初始化/刷新内置 `rein-spec` / `rein-platform` 目录。


## Agent 异步协调与委派

主 Agent 在独立私聊或需求群中调用 `spec start ID` 时，Rein 持久化启动请求，返回 `state=queued` 或 `started`。当前轮次结束且资源可用后启动规划，重复调用使用同一 Spec ID。通过 `spec get ID --json` 中的 `coordination` 查看状态、错误和后续协调事件。本机用户直接启动 Spec 的原有行为保持不变。

```sh
rein delegation create --requirement ID --title '验证退款' --description '检查成功和失败路径' --role review --request-id refund-review --json
rein delegation list --requirement ID --limit 20 --json
rein delegation get TASK_ID --json
rein delegation cancel TASK_ID --json
rein doctor blockers --requirement ID --json
rein coordination retry EVENT_ID --json
```

委派复用现有角色池、Todo、运行状态、交接物和结果校验。Agent 在原始用户消息范围内使用稳定 request ID；相同参数重试返回原任务，参数冲突报错。列表按 ID 升序分页，使用 `pagination.next_cursor` 继续。取消委派会暂停领取并取消正在执行的尝试，后续不再安排该委派的协调轮次。

委派完成、失败、等待人工交互或遇到可处理的领取阻塞时，Rein 记录持久化协调事件。Agent 发起的 Spec 到达待验收、待完成、熔断或执行异常时同样记录事件。协调轮次在主 Agent 空闲后执行，并继承原始消息 ID、限制在对应需求范围内。结果回到需求群；主 Agent 已变更、对象已取消或事件不再适用时跳过。事件使用固定请求 UUID 防止重启重复派发。`delegation get` 和 `spec get` 可查看相关执行回执。

`doctor blockers` 汇总任务领取限制、执行异常、等待审批、Spec 阶段阻塞及协调失败等问题，返回机器可读的 `code` 和建议 `action`。协调尝试失败时可用 `coordination retry` 按原授权范围恢复，事件 ID 来自回执。主 Agent 可以在用户已确认构建的计划范围内继续发起验收。需求、设计、构建、计划变更、最终完成及原生权限审批仍由用户确认。
