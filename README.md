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

打开命令输出的 Console 地址，默认是 `http://127.0.0.1:8920`。若默认端口或 `REIND_HTTP_ADDR` 指定的端口已被占用，`reind` 会自动换用空闲端口。运行 `./rein.sh daemon status` 可查看实际地址。服务使用 `~/.rein` 保存本机状态。若要更换目录，请在启动服务和运行 CLI 前设置同一个 `REIND_HOME`。

在 macOS 上可以直接启动[桌面开发版](desktop/README.md)，无需先运行 `./run.sh`。开发窗口通过 Vite 加载前端，修改界面后自动更新。浏览器也可打开终端输出的 Vite 地址。

- `./run-app.sh` 默认复用浏览器模式的后台服务（`~/.rein`，端口 `8920`），未运行时自动启动。Vite 地址为 `http://127.0.0.1:5180`。原来的 `--shared` 参数仍可用。
- `./run-app.sh --isolated` 使用独立的开发数据目录 `~/.rein-dev` 和端口 `8921`。Vite 地址为 `http://127.0.0.1:5181`。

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
- [界面设计规范](docs/design.md) · 浏览器和桌面端的主题、组件与交互
- [CLI 命令](docs/cli.md) · Agent 接入、权限、资源操作与诊断
- [群聊路由](docs/group-routing.md) · 点名、广播、讨论与确认
- [记忆](docs/memory.md) · OpenViking 配置、记录与检索
- [Spec 工作流](docs/spec-workflow.md) · 规划、构建、验收与返修
- [开发说明](docs/development.md) · 构建、调试与真实 Agent 验收
- [桌面发版](desktop/README.md#一键发布到-github) · 自动提交、更新日志、打包与 GitHub Release
- [官网部署](website/README.md) · 部署顺序、下载链接自动更新与验证
- [测试说明](tests/README.md) · Rust 集成测试、模拟 Agent 与 Console 端到端测试
