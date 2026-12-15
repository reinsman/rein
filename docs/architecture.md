# 架构与本机数据

`reind` 是本机服务进程，提供内嵌 Console、Agent 执行和工作流调度。浏览器通过 loopback HTTP 访问 Console，CLI 通过 Unix socket 发送请求。

```mermaid
flowchart LR
  Human[本机 CLI] -->|控制 socket| Reind[reind]
  Browser[浏览器 Console] -->|同源 HTTP 和 SSE| Reind
  Agent[Pi / Codex] -->|按轮授权的 Agent socket| Reind
  Reind -->|原生协议| Agent
  Reind --> DB[(SQLite)]
  Reind --> Files[项目和 Agent 配置及 Spec 产物]
  Reind --> Memory[可选 OpenViking]
```

## 模块

| 模块 | 职责 |
| --- | --- |
| [`src/bin/rein.rs`](../src/bin/rein.rs) 和 [`src/daemon.rs`](../src/daemon.rs) | CLI 参数、Unix socket 协议和服务生命周期 |
| [`src/agent_access.rs`](../src/agent_access.rs) 和 [`src/agent_isolation.rs`](../src/agent_isolation.rs) | 按轮识别角色和资源范围，限制受管原生进程的本机管理入口 |
| [`src/web.rs`](../src/web.rs) 和 [`console/src`](../console/src) | 同源 HTTP、SSE、内嵌 Console 和浏览器交互 |
| [`src/local.rs`](../src/local.rs)、[`src/agents`](../src/agents) 和 [`src/execution`](../src/execution) | Agent 配置、会话与续接、Pi / Codex 原生执行、审批及事件 |
| [`src/workflow`](../src/workflow) | Spec 阶段、计划修订、需求群聊、Todo 调度、验收和返修 |
| [`src/store.rs`](../src/store.rs) 和 [`migrations`](../migrations) | SQLite 初始化、会话、事件和工作流状态 |
| [`src/openviking.rs`](../src/openviking.rs) 和 [`src/agents/memory.rs`](../src/agents/memory.rs) | OpenViking 连接、召回、同步和记忆操作 |

## 数据布局

默认目录为 `~/.reind`，可通过 `REIND_HOME` 修改。所有本机命令使用同一状态目录。

```text
~/.reind/
  agents/          Agent 配置、原生共享配置
  projects/        项目及所属需求的 JSON 配置
  skills/          Rein 管理的 Skill
  specs/           Spec Markdown、规划状态、已应用的文档版本及交接产物
  tasks/           直接 Todo 的交接产物
  reind.sqlite     会话、执行事件、命令回执、Spec 状态和 Todo
  reind.sock       本机 CLI 控制 socket
  agent.sock       按轮授权的 Agent socket
```

Spec 的正文和审批草稿以文件保存。SQLite 中的 `workflow_state` 保存已应用的计划、阶段、按文档版本记录的审批、队列和结果。Rein 校验交接物与进程状态，再将任务进度同步到 Markdown。Spec 和需求 Todo 使用同一份任务记录。具体流转见 [Spec 与 Todo](spec-workflow.md)。

Pi 和 Codex 通过 `a2alinker::native` 按需启动。全局最多四个原生执行，同一个 Agent 或工作目录重叠的执行会串行。会话引用和历史跨重启保存。关闭服务时会取消活动执行，异常中断的任务须显式重试。
