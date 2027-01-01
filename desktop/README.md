# Rein Desktop · macOS 预览版

在仓库根目录安装 [Rein 构建依赖](../README.md)，并准备 Xcode Command Line Tools。下列命令在本机架构上构建。

```sh
cd desktop
npm ci
npm run preview
open target/debug/bundle/macos/Rein.app
```

- `npm run dev` 启动 Vite 和开发窗口。修改 Console 源码后自动更新，无需重启 reind。
- `npm run preview` 打包使用内嵌 Console 的调试版。两种开发方式默认复用浏览器模式的后台（`~/.rein`，`127.0.0.1:8920`），未运行时自动启动。
- `npm run build` 打包本地 release 版到 `target/release/bundle/macos/Rein.app`，默认使用 `~/.rein` 和 `127.0.0.1:8920`。公开分发前还需要配置签名和公证。

内测版和正式版共用一个桌面实例。重复打开会显示并聚焦已有窗口，包括已最小化或隐藏的窗口。开发版与发布版可同时运行。共享开发和隔离开发各允许一个实例，调试预览版默认与共享开发版共用实例。退出 App 不会停止 `reind`。

开发脚本先调用 `rein daemon start --json`，再将 Vite 的 `/api` 请求代理到返回的后台地址。共享模式使用 `http://127.0.0.1:5180`，在仓库根目录执行 `./run-app.sh --isolated` 则使用 `http://127.0.0.1:5181` 和独立后台（`~/.rein-dev`，`127.0.0.1:8921`）。Vite 端口已占用时会尝试其他端口，以终端输出为准。退出开发窗口后，对应的 Vite 服务也会关闭。直接打开后台地址仍会看到编译时内嵌的页面。

内测版和正式版通过 App 内置的 `rein` 连接后台，不启动 Vite。首次启动或版本号改变时执行 `rein daemon restart --json`，以加载随 App 分发的后台和 Console。**重启会中断正在运行的任务**，覆盖安装前请先等待任务完成并退出旧版 App。版本号相同时执行 `rein daemon start --json`，后台仍在运行就复用，否则启动。开发模式和调试预览版不参与版本检查。

后台返回有效地址后，桌面端将版本号保存到 `~/Library/Application Support/com.reinsman.rein/last-app-version`。显式指定后台数据目录时，版本记录保存在该目录下，避免安装验证影响日常使用。默认情况下，显式设置的 `REIND_HOME`、`REIN_HOME` 和 `REIND_HTTP_ADDR` 优先，`--isolated` 会指定独立目录和地址。

窗口只允许在返回的回环地址内导航，仅向主窗口的 Console 地址授予拖动窗口、双击切换最大化、同步快捷键和打开系统目录选择框的权限。macOS 通过初始化标记启用 React 标题栏，普通浏览器保持原布局。新建或编辑项目时，点击“添加工作目录”可选择本机文件夹，点击路径旁的文件夹图标可重新选择。连接旧版服务时需要先更新内嵌 Console。

macOS 菜单栏和系统目录选择框在启动时读取系统语言偏好。菜单支持简体中文、繁体中文、英语、日语、韩语、法语、德语和西班牙语，未匹配时使用英语。系统目录选择框由 macOS 本地化。

首次启动窗口居中，默认尺寸为 1520 × 980，较小屏幕按可用区域的 95% 缩小，最小尺寸为 900 × 600。正常退出时，窗口尺寸、位置和最大化状态保存在 `~/Library/Application Support/com.reinsman.rein/.window-state.json`。下次启动时会根据当前显示器的可用区域调整窗口。开发版和隔离开发版分别在应用标识后追加 `.dev` 和 `.dev.isolated`，各自保留窗口偏好。

退出窗口后服务继续运行。在 desktop 目录下可以检查和停止共享服务或隔离服务，停止前请确认没有正在运行的任务。

```sh
# 共享服务
../rein.sh daemon status
../stop.sh

# 隔离服务
REIND_HOME="$HOME/.rein-dev" ../rein.sh daemon status
REIND_HOME="$HOME/.rein-dev" ../rein.sh daemon stop
```

在准备好两个内置程序后运行桌面端测试。

```sh
bash prepare.sh
cargo test --locked
```

## 命令行工具

首次从 `/Applications/Rein.app` 启动时，桌面端尝试创建 `/usr/local/bin/rein`，指向应用内的 `Contents/MacOS/rein`。系统可能要求管理员授权。取消后可在「配置 → 命令行工具」手动安装、重新安装或卸载。不会覆盖其他文件或链接，也不会修改 Shell 配置。若 PATH 不包含 `/usr/local/bin`，可使用完整路径。移除 App 前可先在配置中卸载命令。

启动新后台时，若默认端口或 `REIND_HTTP_ADDR` 指定的端口已被占用，`reind` 会在同一回环地址上请求系统分配空闲端口。桌面端和 CLI 自动使用实际地址，可用 `rein daemon status` 查看。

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

安装验证会启动本次打包的发布版。验证前请退出已打开的内测版或正式版窗口，开发版和后台服务可保持运行。脚本同步 Rust、Console 和 Desktop 的版本与锁文件，安装依赖，打包并执行安装验证。成功后提交版本文件及校验摘要，一次推送 main 和带注释的标签，再将 DMG 和 SHA-256 文件上传到 GitHub Release。脚本不等待 GitHub CI，自动验证也不覆盖在另一台干净 Mac 上从浏览器下载首次启动的场景。

- 提交前构建或验证失败时，脚本恢复版本文件。解决问题后重新运行。
- 提交后推送或上传失败时，保留本地提交和原始安装包。先检查 GitHub 是否已发布或留下草稿，处理冲突草稿后用 `./release.sh beta --resume` 或 `./release.sh stable --resume` 重试。恢复时核对提交和文件摘要，不再增加版本号。

### 官网与桌面版的发布顺序

可以先发布 GitHub Release，再部署官网。旧官网在更新前仍指向原版本。启用自动查询后，刷新官网即可获取符合条件的 Apple Silicon 安装包（含 Beta），日常发版无需修改下载地址或重新部署官网。若构建时设置了 `VITE_MAC_ARM64_URL`，固定地址会覆盖自动查询。

发布脚本不会部署官网。首次部署、下载验证和异常排查见[官网部署说明](../website/README.md)。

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
