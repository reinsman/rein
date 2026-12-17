# 开发与验证

## 构建和本机服务

需要 Rust 1.89+、Node.js 22.12+ 和 npm；开发时并排检出 `../proto`、`../a2alinker`。原生 Agent 的二进制及模型凭据由用户自行安装配置。

```sh
./build.sh
./rein.sh daemon start
# Console: http://127.0.0.1:8920
```

打开输出地址即可使用 Console。Rust 构建（`build.rs`）会自动检测 `console/package-lock.json` 变化并安装依赖、构建前端并将资源编入二进制，运行时无需 Node 或单独的静态服务器。后端纯开发迭代时如已有 `console/dist/index.html`，可设置 `REIN_SKIP_CONSOLE_BUILD=1` 跳过重复前端构建。`rein` 与 `reind` 需放在同一目录。也可 `cargo install --path . --locked`。仓库内置 `.github/workflows/ci.yml` 用于 Console 与可选全量 Rust/E2E 回归检查。

Console 在当前浏览器记住最近选择的需求、Agent 或 Spec，以及 Spec 标签页、任务详情页签和移动端面板；刷新后根据最新数据恢复，已删除的对象回退到可用页面。未保存的输入草稿不在恢复范围内。

默认仅监听 `127.0.0.1:8920`。可在启动前用 `REIND_HTTP_ADDR=127.0.0.1:端口` 修改；端口 `0` 自动分配，`daemon start/status` 输出实际地址。reind 将地址写入 `REIND_HOME/daemon-http.json`，CLI 从这里发现当前实例。Console 请求须通过同源检查。

```sh
rein daemon start
rein daemon status
rein daemon stop
rein daemon restart
```

`run.sh` / `stop.sh` 等价于 daemon start / stop。start 提供并打印地址，不自动启动浏览器。队列任务默认要求 Agent 无窗口运行浏览器测试和截图，不连接用户正在使用的浏览器；只有用户明确要求时才打开窗口。这个约束写在任务指令中，不改变原生 Agent 的权限或工具配置。


## 前端和测试

后续前端只修改本仓库的 `console/`：

```sh
cd console
npm ci
npm run dev
# Vite 将 /api 代理到 http://127.0.0.1:8920
# 自定义后端地址：REIND_URL=http://127.0.0.1:其他端口 npm run dev
```

```sh
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
npm run lint --prefix console
npm run typecheck --prefix console
# 先构建当前二进制；测试会独立启动临时 reind，不使用个人数据
npm run test:e2e --prefix console
```

集成测试使用确定性的 Pi/Codex 子进程，覆盖 HTTP 凭证、角色切换、续聊、审批、取消、持久化和来源校验。浏览器测试验证空闲 Spec 和群聊无需重复请求，以及直接写文件和收到群聊消息时能够刷新。测试无须调用付费模型。
