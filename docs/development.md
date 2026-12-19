# 开发与验证

需要 Rust 1.89+、Node.js 22.12+ 和 npm。独立检出 Rein 仓库即可构建与测试，不再依赖 `a2alinker` 或任何外部测试仓库。

## 构建和本机服务

```sh
./build.sh
./rein.sh daemon start
# Console: http://127.0.0.1:8920
```

打开输出地址即可使用 Console。Rust 构建（`build.rs`）会自动检测 `console/package-lock.json` 变化并安装依赖、构建前端并将资源编入二进制，运行时无需 Node 或单独的静态服务器。后端纯开发迭代时如已有 `console/dist/index.html`，可设置 `REIN_SKIP_CONSOLE_BUILD=1` 跳过重复前端构建。`rein` 与 `reind` 需放在同一目录。也可 `cargo install --path . --locked`。

默认数据目录为 `~/.reind-acp`（可通过 `REIND_HOME` 覆盖），默认监听 `127.0.0.1:8920`（可通过 `REIND_HTTP_ADDR` 覆盖）。

```sh
rein daemon start
rein daemon status
rein daemon stop
rein daemon restart
```

## 前端和测试

前端位于 `console/`：

```sh
cd console
npm ci
npm run dev
# Vite 将 /api 代理到 http://127.0.0.1:8920
# 自定义后端地址：REIND_URL=http://127.0.0.1:其他端口 npm run dev
```

完整验证命令（全部使用仓库内纯 Rust `fake-acp-agent`，无需模型 API Key）：

```sh
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
npm run lint --prefix console
npm run typecheck --prefix console
npm run build --prefix console
npm run test:e2e --prefix console
```

`experiments/acp/` 保留 Phase 1 独立协议验证脚本（`fake-acp-agent` 已作为根 crate 二进制 `[[bin]]` 纳入常规构建与测试）。

CI（`.github/workflows/ci.yml`）已默认在 `acp` 分支运行独立 Rust 构建、测试、Console 检查及 Playwright E2E，无需外部 checkout 或 `ENABLE_FULL_CI`。
