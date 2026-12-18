# Rein

Rein 是本机的 Agent 工作台。通过浏览器 Console 管理项目、需求、Spec 和 Todo，用 Pi 或 Codex 执行任务。

- 需求、设计和任务计划以 Markdown 保存。开始构建后仍可编辑，并预览和应用计划变更。
- 在项目需求群里协调 Agent，跟踪开发、验收和返修。
- CLI 支持查询和操作 Rein，Agent 的能力由本轮角色和项目范围决定。

![在 Spec 工作区预览并确认任务计划变更](docs/images/spec-plan-preview.png)

## 快速开始

需要 Rust 1.89+、Node.js 22.12+ 和 npm。开发检出需与 `../a2alinker` 同级。使用前安装 Pi 或 Codex，并配置对应模型凭据。

```sh
./build.sh
./run.sh
```

打开输出的 Console 地址，默认是 `http://127.0.0.1:8920`。注册并上线一个 Agent 后，可在 Console 建项目和需求，进入对话或创建 Spec。

```sh
./rein.sh agent add codex coder --directory "$PWD"
./rein.sh agent up coder
./rein.sh agent role set --main-agent coder --coding-agent coder --review-agent coder
./rein.sh project list --json
```

也可在 Console 的「Agent 角色」为 Spec 选择主 Agent、Coding Agent 和 Review Agent。

## 文档

[架构和模块](docs/architecture.md) · [Spec 与 Todo](docs/spec-workflow.md) · [产品与界面设计](docs/README.md) · [CLI](docs/cli.md) · [开发与验证](docs/development.md)
