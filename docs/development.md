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
export npm_config_cache="$(mktemp -d)"
(cd console && npm ci --no-audit --no-fund && npm run lint && npm run typecheck && npm run build)
cargo +1.89.0 check --all-targets --locked
cargo +1.89.0 clippy --all-targets --locked -- -D warnings
cargo +1.89.0 build --locked --bins
cargo +1.89.0 test --locked
cargo +1.89.0 test --locked --test cli -- --test-threads=1
cargo +1.89.0 test --locked --manifest-path experiments/acp/Cargo.toml
python3 -B -m unittest discover -s scripts/acceptance -v
(cd console && npx playwright install chromium && npm run test:e2e)
```

`experiments/acp/` 提供独立协议验证脚本（`fake-acp-agent` 已作为根 crate 二进制 `[[bin]]` 纳入常规构建与测试）。

CI（`.github/workflows/ci.yml`）已默认在 `acp` 分支运行独立 Rust 构建、测试、Console 检查及 Playwright E2E，无需外部 checkout 或 `ENABLE_FULL_CI`。

Console 构建后重新构建 Rust 二进制，确保 `reind` 内嵌本次生成的 `console/dist`。真实 Agent 验收与无密钥 CI 分开运行，参见 [验收脚本](../scripts/acceptance/README.md)。

全局配置 `<REIND_HOME>/config.toml` 的 `[runtime]` 下，`max_processes` 默认 100、`max_probe_processes` 默认 2，两项均为正整数，可按机器资源覆盖。会话进程按需启动，运行中和空闲保活的进程共享 `max_processes` 容量；容量不足时优先回收最近最少使用的空闲进程。进程容量和探测容量相互独立，业务等待可通过执行状态查询和 Stop 控制。
