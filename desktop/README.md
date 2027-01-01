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

## 一键发布到 GitHub

可让 Codex 使用 [rein-release](../rein-release/SKILL.md) 分析历史并撰写中文更新说明。例如“用 $rein-release 准备下一版 Beta 的更新日志”只生成并预览说明。“用 $rein-release 发布下一版 Beta”会先审查、测试并自动提交当前开发变更，再根据新提交生成更新日志，单独提交说明，一起推送并等待 CI 通过后发布。无需手动提交。仅预览或恢复已有发布时不自动提交开发变更。Beta 从最近一次发布开始比较，正式版从上一个正式版开始比较，没有基线时覆盖全部历史。

手工准备时先运行 `./release.sh beta --dry-run` 确认目标版本，再在根目录 [CHANGELOG.md](../CHANGELOG.md) 中添加同名二级标题（例如 `## v0.1.0-beta.2`），正文使用三级标题或列表。用 `./release.sh beta --notes` 预览并确认后提交、推送。发布脚本只提取该节正文，附加安装说明和适用的 Beta 公证提示。章节缺失、重复或为空时会在构建前退出。脚本不调用 AI。

在 Apple Silicon Mac 的图形桌面会话中运行。准备好上述开发环境，安装 GitHub CLI 并用 `gh auth login` 登录有推送和发布权限的账号。先确认待发布提交的 CI 通过，本地 `main` 无未提交文件且与 `origin/main` 一致。以下命令在仓库根目录运行，每次选择一条。

```sh
./release.sh beta --dry-run   # 只预览版本和路径，不检查环境、不构建
./release.sh beta --notes     # 只预览最终 GitHub Release 正文
./release.sh beta             # 立即发布 GitHub Pre-release
./release.sh stable           # 立即发布正式版，需要下文的签名和公证配置
```

Beta 序号逐次加一。发布正式版时去掉 Beta 后缀。当前为正式版时，下一次发布递增补丁号，内测从 beta.1 开始。

脚本同步 Rust、Console 和 Desktop 的版本与锁文件，安装依赖，打包并执行安装验证。成功后提交版本文件及校验摘要，一次推送 main 和带注释的标签，再将 DMG 和 SHA-256 文件上传到 GitHub Release。脚本不等待 GitHub CI，自动验证也不覆盖在另一台干净 Mac 上从浏览器下载首次启动的场景。

- 提交前构建或验证失败时，脚本恢复版本文件。解决问题后重新运行。
- 提交后推送或上传失败时，保留本地提交和原始安装包。先检查 GitHub 是否已发布或留下草稿，处理冲突草稿后用 `./release.sh beta --resume` 或 `./release.sh stable --resume` 重试。恢复时核对提交和文件摘要，不再增加版本号。
- 官网部署这次改动后，会在访问时从 GitHub Releases 读取最新可用的 Apple Silicon 版（含 Beta）。请求失败时链接到发布列表。设置 `VITE_MAC_ARM64_URL` 可固定下载地址。脚本不部署官网。

## 手动构建 macOS DMG

在 desktop 目录运行 `npm ci` 后，按当前 Mac 架构打包。产物位于 `target/release/bundle/dmg/`，版本号来自桌面应用的 Cargo.toml。DMG 内含应用、Applications 快捷方式和安装说明。Agent 需自行安装和认证。

### 本地测试

```sh
npm run dmg
bash verify-dmg.sh target/release/bundle/dmg/Rein-0.1.0-beta.1-macos-arm64-local.dmg
```

带 `-local` 的文件使用 ad hoc 签名，仅供本机测试。验证脚本检查 SHA-256，挂载只读磁盘，复制并检查签名，用临时目录、随机端口和精简 PATH 启动客户端，检查 CLI、Console 和项目 API 后停止测试服务。此测试需要图形桌面会话。

### GitHub Beta 内测

仅在版本为 `X.Y.Z-beta.N` 时使用 `npm run beta`，随后运行 `bash verify-dmg.sh target/release/bundle/dmg/Rein-0.1.0-beta.1-macos-arm64.dmg`。此模式使用 ad hoc 签名，磁盘内含 BETA.txt。发布为 Pre-release，在发布说明中注明未经 Apple 公证、支持的架构和首次启动限制。

### Developer ID 签名发布

在构建机的钥匙串中配置带私钥的 Developer ID Application 证书，并通过 `xcrun notarytool store-credentials rein-notary` 交互式保存公证凭据。避免将密钥提交到仓库。运行以下命令时使用钥匙串中显示的完整证书名称。

```sh
security find-identity -v -p codesigning
export REIN_SIGNING_IDENTITY='Developer ID Application: 公司名 (团队 ID)'
export REIN_NOTARY_PROFILE=rein-notary
npm run release
bash verify-dmg.sh target/release/bundle/dmg/Rein-0.1.0-macos-arm64.dmg
```

发布命令会把应用和磁盘映像提交给 Apple 公证并附加公证票据。仅在命令成功、安装验证通过并在干净的目标 Mac 上测试下载启动后，发布本次生成的无 `-local` 后缀的 DMG 和同名 `.sha256`。单独执行 desktop 下的 npm 命令不会上传 GitHub Release，也不会自动发布官网。
