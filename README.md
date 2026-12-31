# Rein

Rein 是本机多 Agent 工作台。用浏览器 Console 或 `rein` 命令行管理项目和需求，在需求群里分派工作，或把 Spec 拆成可验收的 Todo。后台服务 `reind` 负责调度本机 ACP Agent、保存历史并跟踪交付结果。

<p align="center">
  <img src="website/rein.svg" alt="Rein 产品图标" width="128" height="128">
</p>

## 快速开始

在 macOS 或 Linux 上准备 Rust 1.89+、Node.js 22.12+ 和 npm。在仓库根目录运行以下命令。

```sh
./build.sh
./run.sh
```

打开命令输出的 Console 地址，默认是 `http://127.0.0.1:8920`。服务使用 `~/.rein` 保存本机状态。若要更换目录，请在启动服务和运行 CLI 前设置同一个 `REIND_HOME`。

以下示例使用已安装并完成认证的 `codex-acp`。请在可信的工作目录中运行，Agent 可以按自身权限访问本机文件。

```sh
./rein.sh agent add coder --provider codex --command codex-acp --directory "$PWD"
./rein.sh agent up coder
./rein.sh agent probe coder --json
./rein.sh agent role set --main-agent coder --coding-agent coder --review-agent coder
```

探测成功后，在 Console 发一条私聊消息验证实际回复。创建项目和需求后，可在需求群里点名成员，也可以创建 Spec，依次确认需求、设计和任务计划。示例由同一个 Agent 依次承担三个角色。用 `./rein.sh daemon status` 查看服务地址，用 `./stop.sh` 停止服务。

## 文档

- [当前架构](docs/architecture.md) · 进程、消息、执行调度与数据存储
- [CLI 命令](docs/cli.md) · Agent 接入、权限、资源操作与诊断
- [群聊路由](docs/group-routing.md) · 点名、广播、讨论与确认
- [记忆](docs/memory.md) · OpenViking 配置、记录与检索
- [Spec 工作流](docs/spec-workflow.md) · 规划、构建、验收与返修
- [开发说明](docs/development.md) · 构建、调试与真实 Agent 验收
- [测试说明](tests/README.md) · Rust 集成测试、模拟 Agent 与 Console 端到端测试
