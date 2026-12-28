# Rein

Rein 是本机的 Agent 工作台。通过浏览器 Console 管理项目、需求、Spec 和 Todo，用支持 ACP 的本机 Agent 执行任务。

- 需求、设计和任务计划以 Markdown 保存。开始构建后仍可编辑，并预览和应用计划变更。
- 在项目需求群里协调 Agent，跟踪开发、验收和返修。
- CLI 支持查询和操作 Rein，Agent 的能力由本轮角色和项目范围决定。

![在 Spec 工作区预览并确认任务计划变更](docs/images/spec-plan-preview.png)

## 快速开始

需要 Rust 1.89+、Node.js 22.12+ 和 npm。使用前准备好 ACP 启动命令和对应凭据。下例假设已安装并配置好 `codex-acp`。使用 npx、Pi 或其他命令时，参见 [Agent 接入](docs/agents.md)。

```sh
./build.sh
./run.sh
```

通用 ACP 命令可省略 `--provider`。注册时先核对本机可执行文件、工作目录、参数与继承配置。默认请求审批，进程的文件隔离未经验证。以下命令使用已安装的 ACP 入口，路径替换为实际命令。

```sh
rein agent add local-agent --command /path/to/agent --directory /path/to/workspace
rein agent permission get local-agent --json
rein agent up local-agent
rein agent probe local-agent --json
```

探测验证协议和建会话，完成后由用户发出首条消息。通过 Console 的 Agent 设置或再次查看能力记录确认首次回复。失败时按诊断提示检查路径、参数、协议或外部登录状态。

打开输出的 Console 地址，默认是 `http://127.0.0.1:8920`。注册并上线一个 Agent 后，可在 Console 建项目和需求，进入对话或创建 Spec。

```sh
./rein.sh agent add coder --provider codex --command codex-acp --directory "$PWD"
./rein.sh agent up coder
./rein.sh agent role set --main-agent coder --coding-agent coder --review-agent coder
./rein.sh project list --json
```

也可在 Console 的「Agent 角色」为 Spec 选择主 Agent、Coding Agent 和 Review Agent。

## 文档

[当前路线图与验收条件](docs/roadmap.md)

[架构和模块](docs/architecture.md) · [Spec 与 Todo](docs/spec-workflow.md) · [产品与界面设计](docs/README.md) · [CLI](docs/cli.md) · [开发与验证](docs/development.md)
