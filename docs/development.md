# 开发与验证

## 构建和运行

开发环境使用 macOS 或 Linux、Rust 1.89+、Node.js 22.12+ 和 npm。以下命令从仓库根目录运行。

```sh
./build.sh
./run.sh
./rein.sh daemon status
./stop.sh
```

`./build.sh` 执行 `cargo build --bins --locked`。[build.rs](../build.rs) 检查依赖和锁文件，运行 Console 构建，将 `console/dist` 编入二进制。部署时把 `rein` 和 `reind` 放在同一目录。仅修改后端且已有 `console/dist/index.html` 时，可用 `REIN_SKIP_CONSOLE_BUILD=1 cargo build --bins --locked`。更新内嵌页面时需重新执行正常构建并重启服务。

在 macOS 上运行 `./run-app.sh` 可用 Vite 调试桌面端和浏览器端。浏览器打开 `http://127.0.0.1:5180`，两端共用后台，首选端口为 8920。使用 `--isolated` 时，Vite 使用 5181，后台首选 8921。若后台端口已占用，`reind` 自动换用空闲端口，并将实际地址写入数据目录的 `daemon-http.json`。仅修改前端时直接保存即可。

开发时可设置独立的数据目录和回环端口。以下示例在同一终端中使用独立实例。

```sh
export REIND_HOME="$(mktemp -d)"
export REIND_HTTP_ADDR=127.0.0.1:18921
./run.sh
export REIND_URL="$(./rein.sh daemon status --json | node -p 'JSON.parse(require("fs").readFileSync(0)).console_url')"
(cd console && npm run dev)
# 退出 Vite 后停止这个实例
./stop.sh
```

Vite 将 `/api` 代理给 `REIND_URL`，默认指向 `http://127.0.0.1:8920`。数据目录包含配置、凭证、历史及托管工作区。删除临时目录前请确认没有需要保留的数据。全局进程限制和目录结构见[当前架构](architecture.md)。

## 代码入口

| 修改内容 | 入口与配套检查 |
| --- | --- |
| CLI 参数、返回值、角色权限 | [CLI](../src/bin/rein.rs)、[输出](../src/output.rs)、[HTTP 映射](../src/http_cli.rs)、[授权](../src/agent_access.rs)。检查本机用户和 Agent 两种身份 |
| 消息、会话与 ACP | [LocalRuntime](../src/local.rs)、[执行调度](../src/execution)、[协议和进程](../src/acp)、[上下文](../src/context)。检查重放、取消、重启和重复提交 |
| 群聊、Spec 与 Todo | [workflow](../src/workflow)、[内置技能](../skills)。检查阶段、授权范围及业务收据 |
| 存储与兼容 | [LocalStore](../src/store.rs)、[SQL](../migrations)。覆盖新建、旧库升级和重复打开 |
| Console | [React 源码](../console/src)、[HTTP 与 SSE](../src/web.rs)、[端到端测试](../console/tests) |

`skills/` 中的清单和设计模板由 [skills.rs](../src/agents/skills.rs) 在编译时嵌入，启动时发布到数据目录。更新时检查已有用户自定义内容是否保留。

## 无需模型凭证的检查

```sh
(cd console && npm ci --no-audit --no-fund && npm run lint && npm run typecheck && npm run build)
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
python3 -B -m unittest discover -s scripts/acceptance -v
(cd console && npx playwright install chromium && npm run test:e2e)
```

[CI](../.github/workflows/ci.yml) 使用 Rust 1.89 和 Node.js 22.12。Rust 依赖和版本锁统一由根目录管理。`cargo test --locked` 同时运行单元测试、[ACP 客户端测试](../tests/acp_client.rs)和 [CLI 集成测试](../tests/cli.rs)，并生成 Playwright 依赖的服务和模拟 Agent。Python 单元测试只检查验收工具本身，不会调用真实模型。

单独运行 Console 测试前，执行 `cargo build --locked --bins --example fake-acp-agent`，确保 18920 端口可用。常规 `./build.sh` 只生成 `rein` 和 `reind`。按场景选择测试和调试模拟 Agent 的方法见[测试说明](../tests/README.md)。

## 真实 Agent 验收

在仓库根目录执行 `./build.sh`，准备好已安装并完成认证的 ACP 适配器。以下脚本会向真实模型发送请求，可能消耗额度。每次运行使用临时 Rein 数据目录、工作区和系统分配的回环端口，退出时清理临时目录。Agent 仍能按自身权限访问本机文件，请在可信环境中运行。

| 命令 | 验证范围 |
| --- | --- |
| `python3 -B scripts/acceptance/agent_capabilities.py` | 探测所有可用适配器的能力、额度和实际回复。配置模型对后，检查同会话切换、重启恢复及用量归属 |
| `python3 -B scripts/acceptance/inbox.py` | Codex v2 的 Steer、Pi v1 的 Notify 和 Steer 拒绝，以及排队、停止和恢复。可单独运行任一已安装适配器的场景 |
| `python3 -B scripts/acceptance/spec_workflow.py` | 需要 Codex 和 Pi。以计算器为例，检查规划、故意失败的初稿、验收、重启、返修、复验及交接 |

### 适配器配置

默认在 PATH 查找程序。公共配置在 [acceptance_runtime.py](../scripts/acceptance/acceptance_runtime.py)。`REIN_BIN_DIR` 默认指向仓库的 `target/debug`，可用 `ACP_NODE_BIN_DIR` 指定 Node 所在目录。脚本把这两个目录放在原 PATH 前面。

| 环境变量前缀 | 默认启动命令 |
| --- | --- |
| `CODEX` | `codex-acp` |
| `PI` | `pi-acp` |
| `OPENCODE` | `opencode acp` |
| `AGY` | `agy acp` |
| `GEMINI` | `gemini --acp` |

以下变量以 Pi 为例，其他适配器替换前缀即可。

- `PI_ACP_BIN` 指定可执行文件路径或命令名。`PI_ACP_ARGS` 覆盖全部启动参数，支持引号分组，空字符串清空默认参数。
- `PI_MODEL` 和 `PI_REASONING_EFFORT` 分别指定模型和推理强度，未设置时沿用适配器默认值。Inbox 和 Spec 验收也使用这两个选项。
- `PI_ACP_ENV` 填写额外透传的环境变量名，用逗号分隔。例如已有凭证保存在 `MY_PROVIDER_KEY` 时，设置 `export PI_ACP_ENV=MY_PROVIDER_KEY`。凭证值留在原环境中。代理变量和已有的 `PI_CODING_AGENT_DIR` 会自动透传给对应适配器。

### 验证模型切换

仅能力脚本使用 `CODEX_MODEL_A`、`CODEX_MODEL_B` 和 `PI_MODEL_A`、`PI_MODEL_B`。每组填写两个不同且当前账户可用的模型 ID。第一轮用 A，第二轮切到 B，重启服务后继续用 B，并核对会话记忆与用量。只填一项或两项相同会报错。两项都未填时仍验证首条回复，切换和恢复标记为 `SKIP`。

缺少可执行文件的场景也会输出 `SKIP`。请结合日志判断实际覆盖范围，全部跳过时退出码也可能为 0。

## Console 图标来源

[Claude](https://claude.ai/favicon.svg) 和 [Pi](https://pi.dev/logo-auto.svg) 使用各自站点的图标。[Codex](https://github.com/lobehub/lobe-icons/blob/master/packages/static-svg/icons/codex.svg) 和 [Antigravity](https://github.com/lobehub/lobe-icons/blob/master/packages/static-svg/icons/antigravity-color.svg) 来自 Lobe Icons，保留其 [MIT 许可](../console/public/providers/lobe-icons-LICENSE)。头像统一了尺寸，Pi 图标裁剪了显示区域。
