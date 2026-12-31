# Rein Desktop · macOS 预览版

在仓库根目录安装 [Rein 构建依赖](../README.md)，并准备 Xcode Command Line Tools。下列命令在本机架构上构建。

```sh
cd desktop
npm ci
npm run preview
open target/debug/bundle/macos/Rein.app
```

- `npm run dev` 直接启动开发窗口。Console 由 reind 内嵌，修改 Console 或后端后需停止开发服务并重新构建。
- `npm run preview` 打包调试版。两种开发方式默认使用 `~/.rein-dev` 和 `127.0.0.1:8921`。
- `npm run build` 打包本地 release 版到 `target/release/bundle/macos/Rein.app`，默认使用 `~/.rein` 和 `127.0.0.1:8920`。公开分发前还需要配置签名和公证。

启动时由同目录的 `rein daemon start --json` 复用或启动独立的 reind。显式设置的 `REIND_HOME`、`REIN_HOME` 和 `REIND_HTTP_ADDR` 优先于开发默认值。窗口只允许在返回的回环地址内导航，仅向主窗口的 Console 地址授予拖动窗口和双击切换最大化的权限。macOS 通过初始化标记启用 React 标题栏，普通浏览器保持原布局。连接旧版服务时需要先更新内嵌 Console。

退出窗口后服务继续运行。在 desktop 目录下可以检查和停止默认开发服务，停止前请确认没有正在运行的任务。

```sh
REIND_HOME="$HOME/.rein-dev" ../rein.sh daemon status
REIND_HOME="$HOME/.rein-dev" ../rein.sh daemon stop
```

在准备好两个内置程序后运行桌面端测试。

```sh
bash prepare.sh
cargo test --locked
```
