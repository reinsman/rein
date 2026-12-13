# 命令行

使用 `./rein.sh` 调用仓库内已构建的 CLI。`rein help` 查看命令，`--json` 用于程序化调用。

```sh
rein daemon start
rein daemon status
rein daemon stop
rein daemon restart
```

`run.sh` / `stop.sh` 等价于 daemon start / stop。start 提供并打印地址，不自动启动浏览器。队列任务默认要求 Agent 无窗口运行浏览器测试和截图，不连接用户正在使用的浏览器；只有用户明确要求时才打开窗口。这个约束写在任务指令中，不改变原生 Agent 的权限或工具配置。


## 系统主 Agent 与业务命令

在 Console 的「系统设置 → Agents 编排」指定系统主 Agent。系统主 Agent 和 Spec 主 Agent 可以由同一个 Agent 担任。系统主 Agent 在独立私聊中可以按用户指令查询 Agent、上线或下线、调整 Coding 和 Review 的角色池、开关自动领取。在需求群 @ 系统主 Agent 可以安排 Todo 和查看进度。执行 Agent 在任务内可以查看自己负责的任务和提交任务产物。

```sh
rein context --json
rein project list --json
rein project get <项目ID> --json
rein requirement list --project <项目ID> --json
rein requirement get <需求ID> --json
rein spec list --requirement <需求ID> --json
rein spec get <SpecID> --json
rein task list --requirement <需求ID> --json
rein task create --requirement <需求ID> --title '修复退款状态' --json
rein task get <任务ID> --json
rein workflow settings get --json
rein workflow settings set --coding-agent coder --review-agent reviewer --automatic true --json
```

从终端可以用 `project list` 找项目 ID，再用 `requirement list --project` 查该项目的需求。省略 `--project` 时返回所有可见需求。系统主 Agent 在私聊里可以按相同方式查找。需求群、Spec 和任务会话中的 Agent 只可查询本轮绑定的项目和需求。

`spec list` 返回可见 Spec，可用 `--requirement` 按需求筛选。`spec get` 返回阶段、暂停状态、是否可进入下一阶段，以及运行时已记录的计划。需求群可以查看该需求的 Spec。Spec 会话和关联任务只可查看各自绑定的 Spec。

需求群中的 Agent 通过本轮绑定使用默认需求。它创建任务时传 `--request-id`，同一条群消息或私聊输入中的同一个操作在重试时复用该 ID。重复请求返回原建单回执，内容发生变化时返回冲突。建单回执记录需求和任务 ID。长描述可通过 `--description-stdin` 传入。角色池设置中的 `--coding-agent` 和 `--review-agent` 可重复传入，用于替换对应角色池。自动未开启时可从 Console 手动开始任务。

系统主 Agent 目前通过 macOS 的进程隔离启用。启用后，Rein 启动的原生进程使用按轮授权的 Agent socket，进程隔离限制其直连 Console 端口、控制 socket 和修改 Rein 状态，任务和 Spec 仍能写入该轮允许的产物。切换系统主 Agent 前需结束活动会话。Codex 的原生权限模式仍然生效。配置的本地代理或开发服务若占用 Console 端口，请为 Console 选择不同端口。


Agent 注册、上线和本机配置示例见 [Agent 配置](agents.md)。
