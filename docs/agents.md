# Agent 配置

必须同时指定类型和名字。类型决定适配器和 Console 图标，名字作为本机标识。

```sh
rein agent add codex coder --directory /absolute/path/to/project
rein agent add pi helper --directory /absolute/path/to/project
rein agent up coder
rein agent up helper
rein agent ls
rein agent inspect coder
rein agent down coder
rein agent up coder
rein agent rm coder
```

add 只保存配置，初始下线；执行 `rein agent up <名称>` 上线后才接受新消息。上线只表示允许接收任务，本地 Agent 进程在发送消息时按需启动，每轮结束后退出，不保持空闲进程。`down` 停止接受新消息，保留配置和历史。下线和删除会拒绝正在执行的 Agent，请先在 Console 停止或完成执行。rm 只删除配置，保留历史；同名重新添加会再次关联这些历史。

可选原生参数包括 `--executable`、`--native-config`、`--model` 和 `--prepare`。独立对话默认在 `<REIND_HOME>/agents/<类型>/` 启动，可用 `--directory` 或 `--workspace` 设置覆盖值。项目内的任务与对话使用项目首选目录；从任务历史续聊沿用该次执行记录的目录。CLI 相对路径按调用位置解析为绝对路径。

本地 Agent 对象仍保存在 `<REIND_HOME>/agents/<名称>.json`。默认使用原生 CLI 配置。开启独立配置后，同类 Agent 的新会话共用 `agents/codex/config.toml` 或 `agents/pi/settings.json` 和 `agents/pi/models.json`。首次开启会导入模型和提供商相关配置，`--native-config` 可指定导入来源。已有共享文件和原生登录状态保存在各自目录，Codex 的独立目录可能需要单独登录。切换只影响新会话，已有会话继续使用创建时的配置目录。

系统配置的「Agent 配置」可按类型切换配置来源。开启独立配置后可查看和编辑共享文件。「Agent 角色」负责角色与调度。每个 Agent 的「模型与思考」可覆盖当前类型配置的默认值。

侧栏每个 Agent 的齿轮打开独立配置弹窗，沿用系统配置样式。可在「基本设置」直接切换 Agent 上线/下线状态或删除空闲 Agent，并保存权限、模型 ID、思考强度、默认技能来源、附加技能目录和技能启停，也可修改本地运行参数；运行中的 Agent 拒绝修改或下线。保存写入本机 Agent JSON，下次运行时读取，包括续聊。名称关联历史，不能通过编辑改名。

系统配置的「Agent 配置」可设置 Codex 的默认权限模式。请求审批（`workspace_write`，也接受 `ask_for_approval`）使用工作区写入沙箱，需要额外权限时由用户审批。帮我审批（`approve_for_me`）使用同样的沙箱和 `on-request` 策略，由 Codex 自动审查符合条件的请求。完全访问（`full_access`）使用 `danger-full-access` 和 `never`，也是 Rein 的初始默认值。已有的 `read_only` 配置继续使用只读沙箱，直到用户更改模式。Agent JSON 中省略 `permissions` 即继承类型默认值，显式填写则覆盖。有效权限在下一轮执行时应用。Pi 固定显示完全访问，按启动账户和运行环境的权限执行。模型和 `reasoning_effort` 留空时沿用 CLI 配置，具体组合由原生 CLI 校验。

技能默认使用 Rein 管理的 `<REIND_HOME>/skills`（通常为 `~/.reind/skills`），不自动加载原生用户或项目技能目录；Agent 设置的 SKILL 配置显示来源选项和只读的实际默认目录。`skill_source` 默认为 `rein`，保存时可省略；选择 `native` 可恢复原生用户／项目目录发现，同时仍会自动发现 Rein 提供的统一平台技能 `rein-platform`。`skill_directories` 只保存附加绝对目录，默认留空，运行时添加管理目录不会写回该字段。`disabled_skills` 为禁用技能的绝对 `SKILL.md` 路径，仅对当前 Agent 的执行生效，不修改共享技能文件或用户级 CLI 配置。默认模式下 Pi 只显式加载已启用的文件技能，Codex 通过额外目录发现和会话级技能配置筛选。Pi 筛选覆盖发现的文件技能，包和扩展技能需通过原生配置管理。

```sh
rein agent add pi helper --directory "$PWD" \
  --prepare 'source "$HOME/.nvm/nvm.sh" --no-use && nvm use --silent 24'
```

prepare 在启动前通过 Bash 设置子进程环境，失败后不启动 Agent。

如果 Codex 需要代理，可在 Rein 仓库目录执行以下命令。示例假设代理的 HTTP / Mixed 端口为 `7890`，请替换为实际端口：

```sh
./rein.sh agent add codex Chris \
  --directory "$PWD" \
  --prepare 'export HTTP_PROXY=http://127.0.0.1:7897 HTTPS_PROXY=http://127.0.0.1:7897'

./rein.sh agent up Chris
```

`coder` 是 Agent 名称，可自行修改；`--directory` 指定 Codex 的工作目录。代理变量会在每次启动 Codex 前设置，仅影响这个 Agent 的子进程环境，无需重启 daemon。

私聊与历史使用 `rein chat`，运行详情、补充指令与停止使用 `rein run`。原生执行审批仍在 Console 处理。模型、技能、角色池和记忆操作见 [CLI 说明](cli.md)。


## 配置文件与工作目录

Agent 配置示例：

```json
{
  "name": "coder",
  "provider": "codex",
  "enabled": false,
  "directory": "/Users/you/project",
  "executable": null,
  "native_config": null,
  "model": null,
  "prepare": null
}
```

`enabled` 保存是否允许接收任务（上线/下线），不代表进程正在运行。配置按请求从磁盘重新读取，无需重启。文件名必须匹配 name；名字支持 1–64 个中英文、数字、`-` 和 `_`。重名 add 不覆盖已有文件。切换 Agent 类型时，需要开始新对话。项目保存会检查当前版本，拒绝覆盖其他页面或手工编辑产生的变动。

旧本地 Agent 文件中的 `a2a: null` 和其他未知字段可以继续读取。旧远程 Agent 会显示为已停用，可查看已保存的对话和执行记录。若角色仍指向旧远程 Agent，请在「Agent 角色」中改选本地 Agent。

项目创建与编辑沿用 Agent 设置的弹窗、侧栏分类、配置行和底部操作样式，分为「基本设置」「工作目录」和「自定义指令」，显式保存到本机。项目可关联多个已存在的本机绝对路径工作目录，保留添加顺序；首个目录默认为首选，也可在编辑项目时切换首选。工作目录和自定义指令保存在 `<REIND_HOME>/projects/<项目 ID>.json` 的 `directories`、`preferred_directory` 和 `custom_instructions` 字段。Agent 的「个性化设置」保存在对应 Agent JSON 的 `personalization` 字段。项目列表只在页面加载、创建和编辑项目后读取，不参与 Agent 状态轮询。

项目内执行以首选目录为工作目录，同时将其他项目目录告知本地 Agent。Codex 使用工作区写入沙箱时会合并这些路径与原生可写目录，审批模式沿用 Agent 配置。Pi 使用启动账户的文件权限。新会话保存项目自定义指令和 Agent 个性化，续聊时重用同一份文本。侧边分叉继承原会话的指令，升级前的旧会话在首次续聊时保存当时的设置。


## Spec Skill

选择主 Agent 时，reind 按该 Agent 的默认来源及附加目录检查已启用的 `rein-spec`；Rein 管理目录中已启用时无需复制到原生目录。原生兼容模式缺少该技能或已安装版本低于当前内置版本（`rein_spec_outdated`）时，Console 保留来源、安装目标和确认弹窗，并支持在 Agent 设置的「原生目录备用安装」中一键安装或更新。只有点击“允许安装”或“更新 rein-spec”才将 `~/.reind/skills/rein-spec/` 的内容写入原生默认技能目录：Pi 使用 `~/.pi/agent/skills/`（跟随 `native_config` 或 `PI_CODING_AGENT_DIR`），Codex 使用 `~/.agents/skills/`。`REIND_HOME` 会改变技能源目录。reind 通过 `.bundled-digests.json` 追踪未改动的内置技能摘要，自动升级未修改的内置源文件并保留用户自定义编辑。共用技能目录的 Agent 会共享安装结果，下次原生执行时发现技能。

技能标签来自所选来源及附加目录中的技能文件，表示已发现；是否启用以该 Agent 的技能开关为准，不代表原生 CLI 的完整技能清单，也不包含插件技能。检查使用 reind 的用户环境，不执行 `prepare`；若 `prepare` 改写 HOME 或技能目录，需自行核对原生实际加载位置。
